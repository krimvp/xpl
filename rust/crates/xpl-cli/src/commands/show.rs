//! Port of `packages/cli/src/commands/show.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};
use xpl_core::util::{
    arr, js_integer, js_string, js_trim, js_trim_end, js_truthy, str_field, utf16_len, JsonMap,
};
use xpl_core::{base_file_of, base_path_of, describe_change, describe_no_base, short_sha, Range};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::{head_units, kind_word, plural, range_text};
use crate::outline_tree::{build_outline, outline_json, render_outline, OutlineOptions};
use crate::ref_data::{
    collect_refs, count_by_kind, group_by_kind, ref_entry_line, ref_needs_from, via_interface_refs,
    RefDirection, RefEntry,
};
use crate::repo::{
    load_explainer, load_repository_guides, open_workspace, LoadedExplainer, OpenOptions, Workspace,
};
use crate::repo_name::detect_repo_name;
use crate::target::{resolve_target, Target};

/// Code lines printed before `show` cuts a symbol or file (`--max-lines 0` prints everything).
pub const DEFAULT_MAX_LINES: i64 = 400;
/// Longer lines are cut in the text output (minified files); `--json` keeps them whole.
const MAX_LINE_CHARS: usize = 400;
/// References printed per direction by `show --refs`.
const MAX_REF_LINES: usize = 100;

struct ShownLine {
    line: i64,
    /// 0-based offset from the symbol's first line (what spans use); `None` for context lines.
    offset: Option<i64>,
    text: String,
}

impl ShownLine {
    fn to_json(&self) -> Value {
        json!({ "line": self.line, "offset": self.offset, "text": self.text })
    }
}

/// `--lines`: both ends are JavaScript numbers (`Number("40")`), so a run of digits of any length is one.
#[derive(Clone, Copy)]
struct LineSelection {
    from: f64,
    to: f64,
}

/// `/^(\d+)(?:(?:-|\.\.)(\d+))?$/`.
static LINE_SELECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]+)(?:(?:-|\.\.)([0-9]+))?$").expect("a valid pattern"));

fn parse_line_selection(value: &str) -> CliResult<LineSelection> {
    let number = |digits: &str| digits.parse::<f64>().unwrap_or(f64::INFINITY);
    let selection = LINE_SELECTION.captures(js_trim(value)).map(|found| {
        let from = number(&found[1]);
        LineSelection {
            from,
            to: found.get(2).map_or(from, |to| number(to.as_str())),
        }
    });
    match selection {
        Some(selection) if selection.from >= 1.0 && selection.to >= selection.from => Ok(selection),
        _ => Err(CliError::usage(format!(
            "--lines must look like 40 or 40-80 (absolute file lines), got \"{value}\""
        ))),
    }
}

/// `Math.max(low, selection.from)` and `Math.min(high, selection.to)`: the part of `low..high` the selection
/// names, or `None` when it names none of it (`shownFrom > shownTo`).
fn select_lines(selection: LineSelection, low: i64, high: i64) -> Option<(i64, i64)> {
    let from = selection.from.max(low as f64);
    let to = selection.to.min(high as f64);
    // both lie in `low..=high` now, so they are whole numbers an i64 holds
    (from <= to).then_some((from as i64, to as i64))
}

/// `text.length > MAX_LINE_CHARS ? `${text.slice(0, MAX_LINE_CHARS)}…[+${rest} chars]` : text`.
fn cut_long_line(text: &str) -> String {
    let length = utf16_len(text);
    if length > MAX_LINE_CHARS {
        format!(
            "{}…[+{} chars]",
            head_units(text, MAX_LINE_CHARS),
            length - MAX_LINE_CHARS
        )
    } else {
        text.to_string()
    }
}

/// `String(Math.max(floor, ...numbers)).length`.
fn width_of(floor: i64, numbers: impl Iterator<Item = i64>) -> usize {
    numbers.fold(floor, i64::max).to_string().len()
}

fn refs_section(
    title: &str,
    direction: RefDirection,
    subject: &str,
    entries: &[RefEntry],
    hint: &str,
    via: &[RefEntry],
) -> Vec<String> {
    let plus = if via.is_empty() {
        String::new()
    } else {
        format!(", plus {} via interface", via.len())
    };
    if entries.is_empty() && via.is_empty() {
        return vec![format!("{title}: none")];
    }
    let ordered = group_by_kind(entries.to_vec());
    let shown = &ordered[..ordered.len().min(MAX_REF_LINES)];
    let mut lines = vec![if entries.is_empty() {
        format!("{title}: none{plus}")
    } else {
        format!(
            "{title}: {} ({}){plus}",
            entries.len(),
            count_by_kind(entries)
        )
    }];
    for entry in shown {
        lines.push(format!(
            "  {}",
            ref_entry_line(entry, ref_needs_from(entry, direction, subject))
        ));
    }
    if ordered.len() > shown.len() {
        lines.push(format!(
            "  ... {} more; {hint}",
            ordered.len() - shown.len()
        ));
    }
    for entry in group_by_kind(via.to_vec()).iter().take(MAX_REF_LINES) {
        lines.push(format!(
            "  {} via {}",
            ref_entry_line(entry, false),
            entry.to
        ));
    }
    lines
}

/// `{ out, in }` of `--refs`, and for code `viaInterface`.
struct Refs {
    out: Vec<RefEntry>,
    incoming: Vec<RefEntry>,
    via_interface: Option<Vec<RefEntry>>,
}

impl Refs {
    fn to_json(&self) -> Value {
        let mut refs = JsonMap::new();
        refs.insert("out".to_string(), json!(self.out));
        refs.insert("in".to_string(), json!(self.incoming));
        if let Some(via_interface) = &self.via_interface {
            refs.insert("viaInterface".to_string(), json!(via_interface));
        }
        Value::Object(refs)
    }

    /// The two sections of the text output, each after an empty line.
    fn sections(&self, id: &str) -> Vec<String> {
        let mut lines = vec![String::new()];
        lines.extend(refs_section(
            "outgoing refs",
            RefDirection::Out,
            id,
            &self.out,
            &format!("xpl refs {id} --out --limit 0"),
            &[],
        ));
        lines.push(String::new());
        lines.extend(refs_section(
            "incoming refs",
            RefDirection::In,
            id,
            &self.incoming,
            &format!("xpl refs {id} --in --limit 0"),
            self.via_interface.as_deref().unwrap_or(&[]),
        ));
        lines
    }
}

/// `target`: the repo or a directory.
fn show_listing(ctx: &Ctx, ws: &Workspace, target: &Target<'_>, args: &Args) -> CliResult {
    let repo_name = detect_repo_name(&ctx.root).name;
    let tree = build_outline(
        &ws.model,
        target.id(),
        &OutlineOptions {
            depth: 1,
            keys: false,
            repo_name: &repo_name,
            kinds: None,
            file_lines: None,
        },
    );
    let refs = args.flag("refs").then(|| Refs {
        out: group_by_kind(collect_refs(&ws.model, target, RefDirection::Out, None)),
        incoming: group_by_kind(collect_refs(&ws.model, target, RefDirection::In, None)),
        via_interface: None,
    });
    if ctx.json {
        let mut data = JsonMap::new();
        data.insert("id".to_string(), json!(target.id()));
        data.insert("type".to_string(), json!(target.type_name()));
        data.insert("tree".to_string(), outline_json(&tree));
        if let Some(refs) = &refs {
            data.insert("refs".to_string(), refs.to_json());
        }
        ctx.emit(Value::Object(data));
        return Ok(0);
    }
    let header = match target {
        Target::Repo => format!(
            "repo (repo) {} files, {} symbols",
            tree.files.unwrap_or(0),
            tree.symbols.unwrap_or(0)
        ),
        _ => format!(
            "{} (dir) {}",
            target.id(),
            plural(tree.files.unwrap_or(0), "file")
        ),
    };
    let children: Vec<String> = tree
        .children
        .iter()
        .map(|child| format!("  {}", render_outline(child)[0]))
        .collect();
    let max_lines = args.int("max-lines")?.unwrap_or(DEFAULT_MAX_LINES);
    let shown_children = if max_lines > 0 {
        &children[..children
            .len()
            .min(usize::try_from(max_lines).unwrap_or(usize::MAX))]
    } else {
        &children[..]
    };
    let mut lines = vec![header];
    lines.extend(shown_children.iter().cloned());
    if children.is_empty() {
        lines.push("  (empty)".to_string());
    }
    if shown_children.len() < children.len() {
        lines.push(format!(
            "  ... {} more; use --max-lines 0",
            children.len() - shown_children.len()
        ));
    }
    if let Some(refs) = &refs {
        lines.extend(refs.sections(target.id()));
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}

struct CodeOptions {
    selection: Option<LineSelection>,
    selection_text: Option<String>,
    max_lines: i64,
    context: i64,
    refs: bool,
}

fn code_options(args: &Args) -> CliResult<CodeOptions> {
    let selection_text = args.str("lines");
    Ok(CodeOptions {
        selection: selection_text.map(parse_line_selection).transpose()?,
        selection_text: selection_text.map(str::to_string),
        max_lines: args.int("max-lines")?.unwrap_or(DEFAULT_MAX_LINES),
        context: args.int("context")?.unwrap_or(0),
        refs: args.flag("refs"),
    })
}

/// `{ startLine, endLine }`.
fn lines_json(start: i64, end: i64) -> Value {
    json!({ "startLine": start, "endLine": end })
}

/// `target`: a file or a symbol.
fn show_code(ctx: &Ctx, ws: &Workspace, target: &Target<'_>, options: &CodeOptions) -> CliResult {
    let (whole, file, kind, range, indexed_hash) = match target {
        Target::File { path, file, .. } => (
            true,
            path.as_str(),
            file.language.as_str(),
            Range {
                start_line: 1,
                start_col: None,
                end_line: file.lines,
                end_col: None,
            },
            file.hash.as_str(),
        ),
        Target::Symbol { symbol, .. } => (
            false,
            symbol.file.as_str(),
            symbol.kind.as_str(),
            Range {
                start_line: symbol.range.start_line,
                start_col: None,
                end_line: symbol.range.end_line,
                end_col: None,
            },
            symbol.hash.as_str(),
        ),
        // `run` sends the repo and directories to `show_listing`
        Target::Repo | Target::Dir { .. } => return show_listing_only(target),
    };
    let id = target.id();

    let Some(lines) = ws.texts().lines(file) else {
        return Err(CliError::new(format!(
            "cannot read {file} from the working tree (deleted since it was indexed?). Run `xpl index`."
        )));
    };
    let line_count = lines.line_count() as i64;
    let start = range.start_line;
    // What the index hashed: every line of the file (`IndexedFile.hash`, the trailing empty line after a final
    // newline included), or the full lines of the symbol. Compared before the display drops that empty line.
    let current_hash = if whole {
        lines.hash_lines(0, line_count)
    } else {
        lines.hash_lines(start - 1, range.end_line.min(line_count))
    };
    let mut end = range.end_line.min(line_count);
    // A file ending in a newline has an empty last "line" that is not code.
    if whole && end > 1 && lines.line(end as usize - 1) == Some("") {
        end -= 1;
    }
    if start > end {
        return Err(CliError::new(format!(
            "{id} starts at line {start} but {file} has only {line_count} lines: the index is out of date. Run `xpl index`."
        )));
    }
    if current_hash != indexed_hash {
        ctx.warn(&format!(
            "the text of {id} changed since it was indexed (indexed {indexed_hash}, now {current_hash}); \
             lines and offsets follow the index and may be off. Run `xpl index`."
        ));
    }

    let mut shown_from = start;
    let mut shown_to = end;
    let max_lines = options.max_lines;
    if let Some(selection) = options.selection {
        let Some((from, to)) = select_lines(selection, start, end) else {
            return Err(CliError::new(format!(
                "--lines {} is outside {id}, which spans lines {start}-{end}",
                options.selection_text.as_deref().unwrap_or("")
            )));
        };
        shown_from = from;
        shown_to = to;
    }
    let mut cut = false;
    if max_lines > 0 && shown_to - shown_from + 1 > max_lines {
        shown_to = shown_from + max_lines - 1;
        cut = true;
    }

    // Context lines lie outside the symbol, so they have no offset; only where the view touches its edge.
    let context = if whole { 0 } else { options.context };
    let before_from = if shown_from == start {
        (start.saturating_sub(context)).max(1)
    } else {
        shown_from
    };
    let after_to = if shown_to == end {
        line_count.min(end.saturating_add(context))
    } else {
        shown_to
    };
    let text_of = |line: i64| -> String {
        usize::try_from(line - 1)
            .ok()
            .and_then(|at| lines.line(at))
            .unwrap_or("")
            .to_string()
    };
    let mut shown: Vec<ShownLine> = Vec::new();
    for line in before_from..shown_from {
        shown.push(ShownLine {
            line,
            offset: None,
            text: text_of(line),
        });
    }
    for line in shown_from..=shown_to {
        shown.push(ShownLine {
            line,
            offset: Some(line - start),
            text: text_of(line),
        });
    }
    for line in shown_to + 1..=after_to {
        shown.push(ShownLine {
            line,
            offset: None,
            text: text_of(line),
        });
    }
    let has_context = shown.iter().any(|s| s.offset.is_none());

    let refs = if options.refs {
        Some(Refs {
            out: group_by_kind(collect_refs(&ws.model, target, RefDirection::Out, None)),
            incoming: group_by_kind(collect_refs(&ws.model, target, RefDirection::In, None)),
            via_interface: Some(group_by_kind(via_interface_refs(&ws.model, target)?)),
        })
    } else {
        None
    };

    if ctx.json {
        let mut data = JsonMap::new();
        data.insert("id".to_string(), json!(id));
        data.insert("type".to_string(), json!(target.type_name()));
        data.insert("kind".to_string(), json!(kind));
        data.insert("file".to_string(), json!(file));
        data.insert(
            "range".to_string(),
            lines_json(range.start_line, range.end_line),
        );
        data.insert("hash".to_string(), json!(indexed_hash));
        data.insert(
            "lines".to_string(),
            Value::Array(shown.iter().map(ShownLine::to_json).collect()),
        );
        if cut || options.selection.is_some() {
            data.insert("shown".to_string(), lines_json(shown_from, shown_to));
            data.insert("total".to_string(), lines_json(start, end));
        }
        if let Some(refs) = &refs {
            data.insert("refs".to_string(), refs.to_json());
        }
        ctx.emit(Value::Object(data));
        return Ok(0);
    }

    let abs_width = width_of(i64::MIN, shown.iter().map(|s| s.line));
    let offset_width = width_of(0, shown.iter().map(|s| s.offset.unwrap_or(0)));
    let word = match target {
        Target::Symbol { symbol, .. } => kind_word(&ws.model, symbol),
        _ => kind,
    };
    // a file's header ends at its last line, as `wc -l` counts it (the `--json` range keeps the index's)
    let header_range = if whole {
        Range {
            start_line: 1,
            start_col: None,
            end_line: end,
            end_col: None,
        }
    } else {
        range
    };
    let mut out = vec![format!(
        "{id} ({word}) {file}:{} {indexed_hash}",
        range_text(&header_range)
    )];
    for s in &shown {
        let off = match s.offset {
            None => " ".repeat(offset_width),
            Some(offset) => format!("{offset:>offset_width$}"),
        };
        let line = format!(
            "{:>abs_width$} {off}{} {}",
            s.line,
            if s.offset.is_none() { "┆" } else { "│" },
            cut_long_line(&s.text)
        );
        out.push(js_trim_end(&line).to_string());
    }
    if cut {
        let next = shown_to + 1;
        out.push(format!(
            "... {} more lines ({next}-{end}); use --lines {next}-{}, --max-lines 0, or open a member: xpl outline --under {id}",
            end - shown_to,
            end.min(next + max_lines - 1)
        ));
    }
    if has_context {
        out.push("(┆ marks context lines outside the symbol; they have no offset)".to_string());
    }
    if let Some(refs) = &refs {
        out.extend(refs.sections(id));
    }
    ctx.out(&out.join("\n"));
    Ok(0)
}

/// Not reached: `show_code` is called with a file or a symbol.
fn show_listing_only(target: &Target<'_>) -> CliResult {
    Err(CliError::other(format!(
        "{} is not a file or a symbol",
        target.id()
    )))
}

/// `xpl show --at base <path>`: the code of a changed file before the change (its base version, read with
/// `git show <base>:<path>`), with the offsets a base anchor's `span` uses (0-based from line 1). Which change: the
/// explainer's record (`--explainer`, else the only explainer that has one).
fn show_base(ctx: &Ctx, args: &Args, options: &CodeOptions) -> CliResult {
    let input = args.positional(0).unwrap_or("");
    let explainer_name = args.str("explainer");
    let loaded: LoadedExplainer = match explainer_name {
        Some(explainer_name) => load_explainer(ctx, explainer_name)?,
        None => {
            let mut with_change: Vec<LoadedExplainer> = Vec::new();
            for entry in load_repository_guides(ctx)? {
                let candidate = entry.loaded.map_err(CliError::new)?;
                if candidate.explainer.0.contains_key("change") {
                    with_change.push(candidate);
                }
            }
            if with_change.is_empty() {
                return Err(CliError::new(
                    "no guide here records a change, so there is no code before it: run `xpl change <name> <base>..<head>` first",
                ));
            }
            if with_change.len() > 1 {
                let names: Vec<&str> = with_change.iter().map(|c| c.name.as_str()).collect();
                return Err(CliError::usage(format!(
                    "several guides record a change ({}): pick one with --explainer <name>",
                    names.join(", ")
                )));
            }
            with_change.remove(0)
        }
    };
    let Some(change) = loaded
        .explainer
        .0
        .get("change")
        .filter(|change| js_truthy(Some(change)))
    else {
        return Err(CliError::new(format!(
            "{} records no change, so there is no code before it: run `xpl change {} <base>..<head>` first",
            loaded.rel, loaded.name
        )));
    };
    // `file:src/a.py`, `src/a.py`, `./src/a.py` all name the file; a symbol is not available in the base
    let path = input.strip_prefix("file:").unwrap_or(input);
    let path = path.strip_prefix("./").unwrap_or(path);
    if let Some((before, _)) = path.split_once('#') {
        return Err(CliError::usage(format!(
            "--at base shows whole files (there is no index of the base commit): give the path, e.g. xpl show --at base {before} --lines 40-80"
        )));
    }
    let Some(changed) = base_file_of(Some(change), path) else {
        return Err(CliError::new(describe_no_base(change, path)));
    };
    let path = js_string(changed.get("path"));
    let base_path = base_path_of(changed);
    let base = str_field(change, "base").unwrap_or("");
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            skip_freshness_check: true,
            ..OpenOptions::default()
        },
    )?;
    let Some(lines) = ws.texts().lines_at(base, base_path) else {
        return Err(CliError::new(format!(
            "cannot read {base_path} at the base commit {} (`git show {}:{base_path}` failed)",
            short_sha(base),
            short_sha(base)
        )));
    };
    let mut end = lines.line_count() as i64;
    if end > 1 && lines.line(end as usize - 1) == Some("") {
        end -= 1;
    }
    let mut shown_from = 1;
    let mut shown_to = end;
    let max_lines = options.max_lines;
    if let Some(selection) = options.selection {
        let Some((from, to)) = select_lines(selection, 1, end) else {
            return Err(CliError::new(format!(
                "--lines {} is outside {base_path} at base, which has lines 1-{end}",
                options.selection_text.as_deref().unwrap_or("")
            )));
        };
        shown_from = from;
        shown_to = to;
    }
    let mut cut = false;
    if max_lines > 0 && shown_to - shown_from + 1 > max_lines {
        shown_to = shown_from + max_lines - 1;
        cut = true;
    }
    let shown: Vec<ShownLine> = (shown_from..=shown_to)
        .map(|line| ShownLine {
            line,
            offset: Some(line - 1),
            text: lines.line(line as usize - 1).unwrap_or("").to_string(),
        })
        .collect();
    let hunks = arr(changed.get("hunks"));
    if ctx.json {
        let mut data = JsonMap::new();
        data.insert("at".to_string(), json!("base"));
        data.insert("file".to_string(), json!(path));
        if base_path != path {
            data.insert("basePath".to_string(), json!(base_path));
        }
        if let Some(status) = changed.get("status") {
            data.insert("status".to_string(), status.clone());
        }
        if let Some(base) = change.get("base") {
            data.insert("commit".to_string(), base.clone());
        }
        data.insert("explainer".to_string(), json!(loaded.rel));
        data.insert("range".to_string(), lines_json(1, end));
        data.insert(
            "lines".to_string(),
            Value::Array(shown.iter().map(ShownLine::to_json).collect()),
        );
        data.insert("hunks".to_string(), Value::Array(hunks.to_vec()));
        if cut || options.selection.is_some() {
            data.insert("shown".to_string(), lines_json(shown_from, shown_to));
            data.insert("total".to_string(), lines_json(1, end));
        }
        ctx.emit(Value::Object(data));
        return Ok(0);
    }
    // lines the change removes or replaces are marked `-` (the hunks' old side)
    let mut removed: HashSet<i64> = HashSet::new();
    for hunk in hunks {
        let old_start = hunk.get("oldStart").and_then(js_integer).unwrap_or(0);
        let old_lines = hunk.get("oldLines").and_then(js_integer).unwrap_or(0);
        removed.extend(old_start..old_start.saturating_add(old_lines));
    }
    let abs_width = width_of(1, shown.iter().map(|s| s.line));
    let offset_width = width_of(0, shown.iter().map(|s| s.offset.unwrap_or(0)));
    let mut out = vec![format!(
        "{path}{} before the change {} ({}, base {}): lines 1-{end}; spans count from line 1",
        if base_path != path {
            format!(" (was {base_path})")
        } else {
            String::new()
        },
        describe_change(change),
        js_string(changed.get("status")),
        short_sha(base)
    )];
    for s in &shown {
        let mark = if removed.contains(&s.line) { "-" } else { " " };
        let line = format!(
            "{:>abs_width$} {:>offset_width$}│{mark}{}",
            s.line,
            s.offset.unwrap_or(0),
            cut_long_line(&s.text)
        );
        out.push(js_trim_end(&line).to_string());
    }
    if cut {
        let next = shown_to + 1;
        out.push(format!(
            "... {} more lines ({next}-{end}); use --lines {next}-{} or --max-lines 0",
            end - shown_to,
            end.min(next + max_lines - 1)
        ));
    }
    if !removed.is_empty() {
        out.push("(- marks lines the change removes or rewrites)".to_string());
    }
    ctx.out(&out.join("\n"));
    Ok(0)
}

pub fn show_command() -> CommandSpec {
    CommandSpec::new(
        "show",
        "xpl show <id> [--refs] [--context <n>] [--lines <a-b>] [--max-lines <n>] | xpl show --at base <path> [--lines <a-b>] [--explainer <name>]",
        "Print a symbol's code with the offsets a span uses (0-based), and its references",
        run,
    )
    .details([
        "Header: <id> (<kind>) <file>:<first>-<last> <hash>. Then each code line: <line> <offset>│ <code>.",
        "The offset counts from 0 at the symbol's first line: it is what an anchor's span {from, to} uses.",
        "A folder or the repo lists its children. A long symbol stops after 400 lines (--max-lines, --lines).",
        "--refs adds the references out of and into the element, by kind.",
        "Each one's +<offset> counts from the start of the referencing symbol: a call-site anchor's span.",
        "--at base <path> prints a file as it was before the change the guide records.",
        "There, `-` marks the lines that the change removes or rewrites.",
    ])
    .option(OptionDef::boolean("refs", "Append outgoing and incoming references grouped by kind"))
    .option(OptionDef::string("context", "<n>", "Also print n lines before and after a symbol (marked ┆, no offsets)"))
    .option(OptionDef::string("lines", "<a-b>", "Only these absolute file lines (within the element)"))
    .option(OptionDef::string("max-lines", "<n>", format!("Cut after n code lines (default {DEFAULT_MAX_LINES}, 0 = no limit)")))
    .option(OptionDef::string("at", "base", "The file before the change the guide records (see xpl change)"))
    .option(OptionDef::string("explainer", "<name>", "With --at base: the guide whose change to use (default: the only one with a change)"))
    .positional(PositionalSpec::new("id"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let options = code_options(args)?; // usage errors before any work
    let at = args.choice("at", &["base"])?;
    if at == Some("base") {
        if options.refs {
            return Err(CliError::usage(
                "--refs needs the index; the base commit is not indexed",
            ));
        }
        return show_base(ctx, args, &options);
    }
    if args.str("explainer").is_some() {
        return Err(CliError::usage("--explainer goes with --at base"));
    }
    let ws = open_workspace(ctx, OpenOptions::default())?;
    let target = resolve_target(&ws.model, args.positional(0).unwrap_or(""))?;
    match target {
        Target::Repo | Target::Dir { .. } => show_listing(ctx, &ws, &target, args),
        Target::File { .. } | Target::Symbol { .. } => show_code(ctx, &ws, &target, &options),
    }
}
