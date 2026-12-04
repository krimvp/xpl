//! Port of `packages/cli/src/commands/change.ts`: `xpl change`.
//!
//! The change a guide already records is stored JSON (Decision 21). `xpl change <guide>` without a range reads
//! it into a `ChangeRecord` to analyse it, and prints the stored JSON itself under `--json`, as TypeScript does.
//! One answer differs: a stored record that does not have the shape of a `ChangeRecord` (a hand-edited file)
//! makes TypeScript fail somewhere inside the analysis with a `TypeError`; Rust says that the record is not
//! a change record.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};
use xpl_core::util::{json_stringify, utf16_len, JsonMap};
use xpl_core::{
    analyze_change, change_head_text, change_matches_index, change_omissions, collect_anchors,
    describe_change, is_base_anchor, resolve_with, short_sha, AnchorStatus, CallerEntry,
    ChangeAnalysis, ChangeOmission, ChangeRecord, ChangeStatus, ChangedSymbol, Explainer, GetText,
    Resolution, SymbolChange, SymbolKind, TestEntry, TestVia,
};
use xpl_indexer::{file_exclusion, is_work_tree_clean, text_exclusion};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::plural;
use crate::fsutil::{atomic_write, with_file_lock};
use crate::git::{
    compute_change, git_line_count, is_git_work_tree, merge_base, resolve_commit, worktree_files,
};
use crate::repo::{
    load_explainer, only_explainer_name, open_workspace, resolve_explainer_path, LoadedExplainer,
    OpenOptions, Workspace,
};

/// Callers and tests printed per changed symbol; `--json` lists all of them.
const MAX_LISTED: usize = 8;

/// What [`parse_range`] returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedRange {
    pub base: String,
    pub head: Option<String>,
    pub merge_base: bool,
}

/// `<base>..<head>`, `<base>...<head>` (from their merge base), `<base>..` or `<base>` (head: the index commit).
pub fn parse_range(text: &str) -> CliResult<ParsedRange> {
    let three = text.find("...");
    let two = text.find("..");
    let (sep, width) = match three {
        Some(three) => (Some(three), 3),
        None => (two, 2),
    };
    let base = match sep {
        Some(sep) => &text[..sep],
        None => text,
    };
    let head = match sep {
        Some(sep) => &text[sep + width..],
        None => "",
    };
    if base.is_empty() || base.starts_with('-') || head.starts_with('-') || head.contains("..") {
        return Err(CliError::usage(format!(
            "the change must look like <base>..<head> (e.g. main..HEAD or 2284ff0^..2284ff0), or <base> alone for <base>..<index commit>; got \"{text}\""
        )));
    }
    Ok(ParsedRange {
        base: base.to_string(),
        head: (!head.is_empty()).then(|| head.to_string()),
        merge_base: three.is_some(),
    })
}

/// `373, 384, 387-390`: sorted line numbers with runs collapsed.
pub fn lines_list(lines: &[i64]) -> String {
    let mut sorted: Vec<i64> = lines.to_vec();
    sorted.sort();
    sorted.dedup();
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let mut j = i;
        while j + 1 < sorted.len() && sorted[j + 1] == sorted[j] + 1 {
            j += 1;
        }
        parts.push(if i == j {
            sorted[i].to_string()
        } else {
            format!("{}-{}", sorted[i], sorted[j])
        });
        i = j + 1;
    }
    parts.join(", ")
}

fn status_letter(status: ChangeStatus) -> &'static str {
    match status {
        ChangeStatus::Added => "A",
        ChangeStatus::Modified => "M",
        ChangeStatus::Deleted => "D",
        ChangeStatus::Renamed => "R",
    }
}

fn changed_word(changed: Option<SymbolChange>) -> Option<&'static str> {
    changed.map(|changed| {
        if changed == SymbolChange::New {
            "new"
        } else {
            "changed"
        }
    })
}

fn caller_line(entry: &CallerEntry) -> String {
    let where_ = format!("{}:{}", entry.file, lines_list(&entry.lines));
    let mut notes: Vec<String> = Vec::new();
    if let Some(word) = changed_word(entry.changed) {
        notes.push(word.to_string());
    }
    if entry.kinds.iter().any(|kind| kind.as_str() != "call") {
        notes.push(
            entry
                .kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>()
                .join("/"),
        );
    }
    if entry.resolution == Resolution::Heuristic {
        notes.push("heuristic".to_string());
    }
    format!(
        "{}  ({where_}{})",
        entry.id,
        if notes.is_empty() {
            String::new()
        } else {
            format!("; {}", notes.join(", "))
        }
    )
}

fn test_line(entry: &TestEntry) -> String {
    let mut notes: Vec<String> = Vec::new();
    if let Some(word) = changed_word(entry.changed) {
        notes.push(word.to_string());
    }
    match (entry.via, &entry.through) {
        (Some(TestVia::Class), _) => notes.push("calls its class".to_string()),
        (Some(TestVia::Instance), _) => notes.push("builds its class; a guess".to_string()),
        (Some(TestVia::Call), Some(through)) if !through.is_empty() => {
            notes.push(format!("through {through}"))
        }
        _ => {}
    }
    format!(
        "{}{}",
        entry.id,
        if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        }
    )
}

fn list_block(title: &str, lines: &[String], indent: &str) -> Vec<String> {
    if lines.is_empty() {
        return Vec::new();
    }
    let shown = &lines[..lines.len().min(MAX_LISTED)];
    let mut out = vec![format!("{indent}{title}:")];
    out.extend(shown.iter().map(|line| format!("{indent}  {line}")));
    if lines.len() > shown.len() {
        out.push(format!(
            "{indent}  ... {} more (--json lists all)",
            lines.len() - shown.len()
        ));
    }
    out
}

fn symbol_block(sym: &ChangedSymbol) -> Vec<String> {
    let head = format!(
        "{}  ({}, lines {}-{})  {}",
        sym.id,
        sym.kind,
        sym.range.start_line,
        sym.range.end_line,
        if sym.status == SymbolChange::New {
            "new".to_string()
        } else {
            format!("changed at {}", lines_list(&sym.lines))
        }
    );
    let mut out = vec![format!("  {head}")];
    // `slice(lastIndexOf(".") + 1)`: the whole id when there is no dot
    let name = match sym.symbol_id.rfind('.') {
        Some(dot) => &sym.symbol_id[dot + 1..],
        None => sym.symbol_id.as_str(),
    };
    if sym.callers.is_empty() {
        out.push(
            if sym.kind == SymbolKind::Method || sym.kind == SymbolKind::Function {
                "    callers: none found in the index (it may be called through a variable, a callback or a framework)"
            } else {
                "    callers: none found in the index"
            }
            .to_string(),
        );
    } else {
        out.extend(list_block(
            &format!("callers outside tests ({})", sym.callers.len()),
            &sym.callers.iter().map(caller_line).collect::<Vec<_>>(),
            "    ",
        ));
    }
    if !sym.indirect_calls.paths.is_empty() {
        out.extend(list_block(
            &format!(
                "call paths through one intermediate function ({})",
                sym.indirect_calls.paths.len()
            ),
            &sym.indirect_calls
                .paths
                .iter()
                .map(|(first, second)| {
                    format!(
                        "{} --[{}, {}]--> {} --[{}, {}]--> {}",
                        first.from,
                        first.site.start_line,
                        first.resolution,
                        first.to,
                        second.site.start_line,
                        second.resolution,
                        second.to
                    )
                })
                .collect::<Vec<_>>(),
            "    ",
        ));
    }
    if sym.indirect_calls.truncated {
        out.push("    indirect calls truncated: at most 100 paths and 1000 inspected references per changed symbol (also in --json)".to_string());
    }
    if !sym.via_instance.is_empty() {
        out.extend(list_block(
            &format!(
                "callers via instance ({}; a guess: these build the class, and {name} runs when the instance is called)",
                sym.via_instance.len()
            ),
            &sym.via_instance.iter().map(caller_line).collect::<Vec<_>>(),
            "    ",
        ));
    }
    if sym.tests.is_empty() {
        out.push("    tests: no indexed test reference found".to_string());
    } else {
        out.extend(list_block(
            &format!("tests ({})", sym.tests.len()),
            &sym.tests.iter().map(test_line).collect::<Vec<_>>(),
            "    ",
        ));
    }
    out
}

/// `text.padEnd(width)`, counting UTF-16 units.
fn pad_end(text: &str, width: usize) -> String {
    format!(
        "{text}{}",
        " ".repeat(width.saturating_sub(utf16_len(text)))
    )
}

/// The text report of an analysis (what `xpl change` prints after the header).
pub fn render_analysis(analysis: &ChangeAnalysis, omissions: &[ChangeOmission]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let name_of = |path: &str, old_path: Option<&str>| match old_path.filter(|old| !old.is_empty())
    {
        Some(old) => format!("{path} <- {old}"),
        None => path.to_string(),
    };
    let width = analysis
        .files
        .iter()
        .map(|f| utf16_len(&name_of(&f.path, f.old_path.as_deref())))
        .max()
        .unwrap_or(0);
    out.push(format!("files ({}):", analysis.files.len()));
    for file in &analysis.files {
        let name = name_of(&file.path, file.old_path.as_deref());
        let mut notes: Vec<&str> = Vec::new();
        if file.test {
            notes.push("test");
        }
        if file.status != ChangeStatus::Deleted && !file.indexed {
            notes.push("not indexed");
        }
        out.push(format!(
            "  {}  {}  +{} -{}{}",
            status_letter(file.status),
            pad_end(&name, width),
            file.added,
            file.removed,
            if notes.is_empty() {
                String::new()
            } else {
                format!("  ({})", notes.join(", "))
            }
        ));
    }
    out.push("Impact limit: two indexed call edges; dynamic callbacks, runtime middleware wiring and instance guesses are not followed. Paths show possible reachability, not guaranteed execution.".to_string());
    let outside: Vec<_> = analysis
        .files
        .iter()
        .filter(|f| !f.outside.is_empty() && !f.test)
        .collect();
    out.push(String::new());
    out.push(if analysis.symbols.is_empty() {
        "changed symbols: none outside tests".to_string()
    } else {
        format!(
            "changed symbols outside tests ({}):",
            analysis.symbols.len()
        )
    });
    for sym in &analysis.symbols {
        out.extend(symbol_block(sym));
    }
    if !outside.is_empty() {
        out.push("changed lines outside any symbol (imports, module-level code):".to_string());
        out.extend(
            outside
                .iter()
                .map(|f| format!("  {}: {}", f.path, lines_list(&f.outside))),
        );
    }
    let test_files: Vec<_> = analysis.files.iter().filter(|f| f.test).collect();
    if !test_files.is_empty() {
        out.push(String::new());
        out.push(format!(
            "test files the change touches ({}):",
            test_files.len()
        ));
        for file in test_files {
            let symbols: Vec<_> = analysis
                .test_symbols
                .iter()
                .filter(|s| s.file == file.path)
                .collect();
            let news = symbols
                .iter()
                .filter(|s| s.status == SymbolChange::New)
                .count();
            out.push(format!(
                "  {}  +{} -{}{}",
                file.path,
                file.added,
                file.removed,
                if symbols.is_empty() {
                    String::new()
                } else {
                    format!(
                        "  ({}: {news} new, {} changed)",
                        plural(symbols.len(), "test symbol"),
                        symbols.len() - news
                    )
                }
            ));
            for sym in symbols.iter().take(MAX_LISTED) {
                out.push(format!("    {}  {}", sym.id, sym.status));
            }
            if symbols.len() > MAX_LISTED {
                out.push(format!(
                    "    ... {} more (--json lists all)",
                    symbols.len() - MAX_LISTED
                ));
            }
        }
    }
    out.push(String::new());
    out.push(if analysis.untested.is_empty() {
        "every changed symbol has an indexed test reference".to_string()
    } else {
        format!(
            "No indexed test reference found for {}: {}",
            plural(analysis.untested.len(), "changed symbol"),
            analysis.untested.join(", ")
        )
    });
    out.push("Direct callers and two-edge call paths come from the index; unindexed dynamic wiring is not inferred. Tests count when they reference the symbol, call one of its callers or build its class; check what they assert.".to_string());
    if !omissions.is_empty() {
        out.push(String::new());
        out.push("Not checked:".to_string());
        for item in omissions {
            out.push(format!("  {}", item.text));
            out.extend(item.files.iter().map(|file| format!("    {file}")));
        }
    }
    out
}

/// The record with `excluded` on each changed file the index leaves out, saying why (the rules of `xpl index`):
/// a file at head that the index lacks, read from the working tree (the head is the index commit); a deleted
/// file, from its text at base.
fn mark_excluded(ctx: &Ctx, change: ChangeRecord, ws: &Workspace) -> ChangeRecord {
    let base = change.base.clone();
    let files = change
        .files
        .into_iter()
        .map(|mut file| {
            let excluded = if file.status == ChangeStatus::Deleted {
                ws.texts()
                    .text_at(&base, &file.path)
                    .and_then(|text| text_exclusion(&file.path, text.as_str()))
            } else if !ws.model.has_file(&file.path) {
                file_exclusion(&ctx.root, &file.path)
            } else {
                None
            };
            if excluded.is_some() {
                file.excluded = excluded;
            }
            file
        })
        .collect();
    ChangeRecord { files, ..change }
}

static SHORT_SHA_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-fA-F]{7,}$").expect("a valid pattern"));

/// The change from `base` (a full SHA) to the working tree the index `ws` was built from, or `None` when the tree
/// is the code of the base. When the index is of a clean commit (its id is a short SHA), it is the change of two
/// commits; otherwise the head is the index commit id, with `worktree: true`. The texts must be those of the
/// index.
pub fn worktree_change(ctx: &Ctx, ws: &Workspace, base: &str) -> CliResult<Option<ChangeRecord>> {
    let files = worktree_files(&ctx.root, base, &|path| ws.model.has_file(path), &|path| {
        ws.texts()
            .text(path)
            .map(|text| git_line_count(text.as_str()))
    })?;
    if files.is_empty() {
        return Ok(None);
    }
    let commit = &ws.index().commit;
    let head = if SHORT_SHA_RE.is_match(commit) {
        resolve_commit(&ctx.root, commit)
    } else {
        None
    };
    let record = match head {
        Some(head) => ChangeRecord {
            base: base.to_string(),
            head,
            worktree: None,
            files,
        },
        None => ChangeRecord {
            base: base.to_string(),
            head: commit.clone(),
            worktree: Some(xpl_core::True),
            files,
        },
    };
    Ok(Some(mark_excluded(ctx, record, ws)))
}

/// How many base anchors of the explainer do not resolve (ok or moved) against this change record.
fn broken_base_anchors(
    explainer: &Explainer,
    change: &ChangeRecord,
    ws: &Workspace,
) -> CliResult<usize> {
    let change = serde_json::to_value(change).unwrap_or(Value::Null);
    let mut broken = 0;
    for site in collect_anchors(explainer) {
        if !is_base_anchor(site.anchor) {
            continue;
        }
        let status = resolve_with(site.anchor, &ws.model, ws.texts(), Some(&change))?.status;
        if status != AnchorStatus::Ok && status != AnchorStatus::Moved {
            broken += 1;
        }
    }
    Ok(broken)
}

/// The full SHA of the commit the index was built from: the index commit when it is a short SHA; for an index of
/// a root below the git top level (always `wt-<hash>`), HEAD when the files under the root are those of HEAD
/// (nothing changed, and the index matches the working tree).
fn index_commit_sha(ctx: &Ctx, ws: &Workspace) -> CliResult<String> {
    let commit = &ws.index().commit;
    if SHORT_SHA_RE.is_match(commit) {
        if let Some(sha) = resolve_commit(&ctx.root, commit) {
            return Ok(sha);
        }
        return Err(CliError::new(format!(
            "the index commit {commit} ({}) is not a commit of this repository. Check out the head of the change, run `xpl index`, then run `xpl change` again.",
            ws.index_rel
        )));
    }
    if ws.stale.is_none() && is_work_tree_clean(&ctx.root, None)? {
        if let Some(head) = resolve_commit(&ctx.root, "HEAD") {
            return Ok(head);
        }
    }
    Err(CliError::new(format!(
        "the index {commit} ({}) was built from files that are not committed, so it matches no commit. Check out the head of the change with no uncommitted changes, run `xpl index`, then run `xpl change` again.",
        ws.index_rel
    )))
}

fn header(
    loaded: &LoadedExplainer,
    change: &dyn xpl_core::ChangeEnds,
    analysis: &ChangeAnalysis,
    ws: &Workspace,
) -> String {
    format!(
        "change {}: {} ({}, +{} -{}), index {}",
        loaded.name,
        describe_change(change),
        plural(analysis.totals.files, "file"),
        analysis.totals.added,
        analysis.totals.removed,
        ws.index().commit
    )
}

/// Does `arg` name an existing guide (by name or path)?
fn names_explainer(ctx: &Ctx, arg: &str) -> bool {
    resolve_explainer_path(ctx, arg).is_ok()
}

pub fn change_command() -> CommandSpec {
    CommandSpec::new(
        "change",
        "xpl change [explainer] [<base>..<head> | <base> --worktree]",
        "Record the change a guide is about (from git) and print its analysis",
        run,
    )
    .details([
        "Records the change between two commits in the guide (from `git diff -M`), then prints what it touches.",
        "It lists the changed files and symbols, their direct callers outside tests, and the tests that reference them.",
        "A missing test reference does not mean the behavior has no test.",
        "<base>..<head> takes git revisions (main..HEAD); <base>...<head> starts at their merge base.",
        "The head must be the commit of the index: check it out and run `xpl index` first.",
        "<base> --worktree ends at the working tree, untracked files the index holds included: index it first.",
        "Without a range, it prints the change already recorded. One argument is a range when no guide has its name.",
        "Exit codes: 0 ok; 1 no git, an unknown revision, a head that is not the index commit, or no change; 2 usage.",
    ])
    .option(OptionDef::boolean("worktree", "End the change at the working tree the index was built from, not at a commit"))
    .positional(PositionalSpec::optional("explainer"))
    .positional(PositionalSpec::optional("base..head"))
}

fn omission_texts(omissions: &[ChangeOmission]) -> Vec<String> {
    omissions.iter().map(|item| item.text.clone()).collect()
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    // One argument names a guide when one has that name; else it is the range for the only guide.
    let first = args.positional(0);
    let second = args.positional(1);
    let lone = second.is_none() && first.is_none_or(|first| !names_explainer(ctx, first));
    let name = if lone {
        only_explainer_name(ctx, "change")?
    } else {
        first.unwrap_or_default().to_string()
    };
    let range_text = if lone { first } else { second };
    let range = match range_text {
        Some(text) => Some(parse_range(text)?),
        None => None,
    };
    let path = resolve_explainer_path(ctx, &name)?;

    let Some(range) = range else {
        let loaded = load_explainer(ctx, &name)?;
        let stored = loaded
            .explainer
            .0
            .get("change")
            .filter(|change| xpl_core::util::js_truthy(Some(change)))
            .cloned();
        let Some(stored) = stored else {
            return Err(CliError::new(format!(
                "{} has no change recorded yet: run `xpl change {} <base>..<head>` (e.g. main..HEAD)",
                loaded.rel, loaded.name
            )));
        };
        let ws = open_workspace(
            ctx,
            OpenOptions {
                explainer: Some(&loaded),
                ..OpenOptions::default()
            },
        )?;
        let commit = &ws.index().commit;
        if !change_matches_index(&stored, commit) {
            let then = if xpl_core::ChangeEnds::worktree(&stored) {
                format!(
                    "Run `xpl index` and record the change again (`xpl change {} <base> --worktree`).",
                    loaded.name
                )
            } else {
                format!(
                    "Check out {} and run `xpl index`, or record the change again.",
                    short_sha(xpl_core::ChangeEnds::head(&stored))
                )
            };
            ctx.warn(&format!(
                "the recorded change ends at {}, but the index is {commit}: the symbols, callers and tests below are those of {commit}. {then}",
                change_head_text(&stored)
            ));
        }
        let change: ChangeRecord = serde_json::from_value(stored.clone()).map_err(|_| {
            CliError::other(format!(
                "the change recorded in {} is not a change record (base, head and files)",
                loaded.rel
            ))
        })?;
        let get_text = |file: &str| ws.texts().text(file).map(|text| text.as_str().to_string());
        let analysis = analyze_change(&change, &ws.model, Some(&get_text as &GetText));
        let omissions = change_omissions(&change, ws.index());
        if ctx.json {
            ctx.emit(json!({
                "path": loaded.rel,
                "written": false,
                "change": stored,
                "analysis": analysis,
                "omissions": omission_texts(&omissions),
            }));
            return Ok(0);
        }
        let mut lines = vec![
            header(&loaded, &stored, &analysis, &ws),
            format!("recorded in {}", loaded.rel),
            String::new(),
        ];
        lines.extend(render_analysis(&analysis, &omissions));
        ctx.out(&lines.join("\n"));
        return Ok(0);
    };

    let range_text = range_text.unwrap_or_default();
    let worktree = args.flag("worktree");
    if worktree && (range.head.is_some() || range.merge_base) {
        return Err(CliError::usage(format!(
            "--worktree ends the change at the working tree: give the base alone (e.g. `xpl change {name} main --worktree`), not {range_text}"
        )));
    }
    if !is_git_work_tree(&ctx.root) {
        return Err(CliError::new(format!(
            "xpl change needs git: {} is not inside a git work tree, so there is no history to compare.",
            ctx.root
        )));
    }
    let Some(mut base) = resolve_commit(&ctx.root, &range.base) else {
        return Err(CliError::new(format!(
            "\"{}\" is not a commit of this repository (`git rev-parse {}` found nothing)",
            range.base, range.base
        )));
    };
    let loaded_first = load_explainer(ctx, &name)?;
    if worktree {
        // the index of the working tree as it is now, not the guide's own (that is the index it was last moved to)
        let ws = open_workspace(
            ctx,
            OpenOptions {
                explainer: Some(&loaded_first),
                skip_explainer_index: true,
                defer_stale_warning: true,
                ..OpenOptions::default()
            },
        )?;
        if let Some(stale) = &ws.stale {
            return Err(CliError::new(format!(
                "{}. A working-tree change ends at the code of the index: run `xpl index`, then run this again.",
                stale.head
            )));
        }
        let Some(change) = worktree_change(ctx, &ws, &base)? else {
            return Err(CliError::new(format!(
                "the working tree is the code of {}: there is no change. Give an earlier base, e.g. {}^",
                short_sha(&base),
                short_sha(&base)
            )));
        };
        return record(ctx, &path, &name, change, &ws);
    }
    let ws_first = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded_first),
            ..OpenOptions::default()
        },
    )?;
    let index_sha = index_commit_sha(ctx, &ws_first)?;
    let mut head = index_sha.clone();
    if let Some(range_head) = &range.head {
        let Some(given) = resolve_commit(&ctx.root, range_head) else {
            return Err(CliError::new(format!(
                "\"{range_head}\" is not a commit of this repository (`git rev-parse {range_head}` found nothing)"
            )));
        };
        if given != index_sha {
            let commit = &ws_first.index().commit;
            return Err(CliError::new(format!(
                "the head {range_head} ({}) is not the commit the index was built from ({commit}). Check out {}, run `xpl index`, then run this again; or leave out the head to end the change at {commit}.",
                short_sha(&given),
                short_sha(&given)
            )));
        }
        head = given;
    }
    if range.merge_base {
        let Some(from) = merge_base(&ctx.root, &base, &head) else {
            return Err(CliError::new(format!(
                "{} and {} have no common ancestor, so {range_text} has no base",
                range.base,
                short_sha(&head)
            )));
        };
        base = from;
    }
    if base == head {
        let short = short_sha(&head);
        return Err(CliError::new(format!(
            "the base and the head are the same commit ({short}): there is no change. Give the commit before it, e.g. {short}^..{short}"
        )));
    }
    let change = compute_change(&ctx.root, &base, &head, None)?;
    let change = mark_excluded(ctx, change, &ws_first);
    record(ctx, &path, &name, change, &ws_first)
}

/// Writes the record into the guide (under its lock, when it differs) and prints its analysis.
fn record(ctx: &Ctx, path: &str, name: &str, change: ChangeRecord, ws: &Workspace) -> CliResult {
    with_file_lock(path, || {
        // the latest file: another writer may have changed it since it was read above
        let loaded = load_explainer(ctx, name)?;
        let change_value = serde_json::to_value(&change).unwrap_or(Value::Null);
        let same = loaded
            .explainer
            .0
            .get("change")
            .is_some_and(|stored| json_stringify(stored) == json_stringify(&change_value));
        if !same {
            let mut next = loaded.explainer.0.clone();
            xpl_core::util::set_field(&mut next, "change", change_value.clone());
            atomic_write(&loaded.abs, &json_file_map(&order_keys(&next)))?;
        }
        let broken = broken_base_anchors(&loaded.explainer, &change, ws)?;
        if broken > 0 {
            ctx.warn(&format!(
                "{} of {} do not match the code before this change: run `xpl validate {}` to see them",
                plural(broken, "base anchor"),
                loaded.rel,
                loaded.name
            ));
        }
        let get_text = |file: &str| ws.texts().text(file).map(|text| text.as_str().to_string());
        let analysis = analyze_change(&change, &ws.model, Some(&get_text as &GetText));
        let omissions = change_omissions(&change, ws.index());
        if ctx.json {
            ctx.emit(json!({
                "path": loaded.rel,
                "written": !same,
                "change": change_value,
                "analysis": analysis,
                "omissions": omission_texts(&omissions),
            }));
            return Ok(0);
        }
        let mut lines = vec![
            header(&loaded, &change, &analysis, ws),
            if same {
                format!("unchanged: {} already records this change", loaded.rel)
            } else {
                format!("written to {}", loaded.rel)
            },
            String::new(),
        ];
        lines.extend(render_analysis(&analysis, &omissions));
        ctx.out(&lines.join("\n"));
        Ok(0)
    })
}

/// `jsonFile(value)` of an object.
fn json_file_map(map: &JsonMap) -> String {
    format!("{}\n", xpl_core::util::json_stringify_pretty_map(map))
}

/// Puts `change` right after `index`, where a reader of the file expects it.
pub fn order_keys(explainer: &JsonMap) -> JsonMap {
    let change = explainer.get("change").cloned();
    let mut out = JsonMap::new();
    for (key, value) in explainer {
        if key == "change" {
            continue;
        }
        out.insert(key.clone(), value.clone());
        if key == "index" {
            // `out.change = explainer.change`: undefined is left out by JSON.stringify
            if let Some(change) = &change {
                out.insert("change".to_string(), change.clone());
            }
        }
    }
    if !out.contains_key("change") {
        if let Some(change) = change {
            out.insert("change".to_string(), change);
        }
    }
    out
}
