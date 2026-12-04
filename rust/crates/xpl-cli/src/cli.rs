//! Port of `packages/cli/src/cli.ts`: the command table, help, dispatch and error printing.

use std::sync::{LazyLock, Mutex};

use serde_json::Value;
use xpl_core::util::{is_js_whitespace, json_stringify_pretty_map, set_field, JsonMap};

use crate::args::{
    edit_distance, global_options, parse_args, parse_command_args, ArgValue, OptionDef, Token,
};
use crate::command::CommandSpec;
use crate::commands;
use crate::context::{create_ctx, process_env, CtxOptions, Io};
use crate::embedded::VERSION;
use crate::errors::{CliError, CliResult};
use crate::node_path;

static COMMANDS: LazyLock<Vec<CommandSpec>> = LazyLock::new(|| {
    vec![
        commands::build_index::index_command(),
        commands::outline::outline_command(),
        commands::show::show_command(),
        commands::refs::refs_command(),
        commands::search::search_command(),
        commands::guides::guides_command(),
        commands::start::start_command(),
        commands::update::update_command(),
        commands::live::live_command(),
        commands::new::new_command(),
        commands::apply::apply_command(),
        commands::validate::validate_command(),
        commands::anchors::anchors_command(),
        commands::resolve::resolve_command(),
        commands::status::status_command(),
        commands::feedback::feedback_command(),
        commands::revise::revise_command(),
        commands::lint::lint_command(),
        commands::ready::ready_command(),
        commands::health::health_command(),
        commands::change::change_command(),
        commands::pr::pr_command(),
        commands::draft::draft_command(),
        commands::view::view_command(),
        commands::service::service_command(),
        commands::bundle::bundle_command(),
        commands::stage::stage_command(),
        commands::doctor::doctor_command(),
        commands::skill::skill_command(),
        commands::completion::completion_command(),
    ]
});

/// `COMMANDS`: the commands of ARCHITECTURE.md §5, in the order of its table (`lint`, `health`, `change` and
/// `draft` added after `status`).
pub fn commands() -> &'static [CommandSpec] {
    &COMMANDS
}

// ─── Help ───────────────────────────────────────────────────────────────────────────────────────

const DOCS_URL: &str = "https://krimvp.github.io/xpl/docs/reference/";

const HELP_WIDTH: usize = 110;

// Help text is cut and padded by `String.length`, which counts UTF-16 units. The functions below work on
// units (`Vec<u16>`) for that reason.

const SPACE: u16 = b' ' as u16;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `\s` for one UTF-16 unit.
fn is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_js_whitespace)
}

/// `\w` for one UTF-16 unit.
fn is_word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn trim_end(line: &[u16]) -> &[u16] {
    let end = line
        .iter()
        .rposition(|unit| !is_space(*unit))
        .map_or(0, |i| i + 1);
    &line[..end]
}

fn trim_start(line: &[u16]) -> &[u16] {
    let start = line
        .iter()
        .position(|unit| !is_space(*unit))
        .unwrap_or(line.len());
    &line[start..]
}

/// `/^ */.exec(line)[0].length`.
fn indent_of(line: &[u16]) -> usize {
    line.iter().take_while(|unit| **unit == SPACE).count()
}

/// `/^ *\S(?:\S| (?! ))* {2,}/.exec(line)?.[0].length`: the width of the first column of a table row
/// (`  --flag <x>  text`, `  name  text`), with the two or more spaces that end it.
fn table_column(line: &[u16]) -> Option<usize> {
    let mut i = indent_of(line);
    if !line.get(i).is_some_and(|unit| !is_space(*unit)) {
        return None;
    }
    i += 1;
    loop {
        match line.get(i) {
            Some(unit) if !is_space(*unit) => i += 1,
            Some(&SPACE) if line.get(i + 1) != Some(&SPACE) => i += 1,
            _ => break,
        }
    }
    let spaces = line[i..].iter().take_while(|unit| **unit == SPACE).count();
    (spaces >= 2).then_some(i + spaces)
}

/// `/^ *(?:xpl |\$ )/.test(line)`.
fn is_command_line(line: &[u16]) -> bool {
    let rest = &line[indent_of(line)..];
    rest.starts_with(&units("xpl ")) || rest.starts_with(&units("$ "))
}

/// `/[^.:;!?]$/.test(line)`: the line stops inside a sentence.
fn ends_open(line: &[u16]) -> bool {
    line.last()
        .is_some_and(|unit| !".:;!?".encode_utf16().any(|end| end == *unit))
}

/// Does this line continue the text of the line before it? Not an option, a bullet, a table row, a command
/// or the exit codes.
fn continuation(line: Option<&Vec<u16>>) -> bool {
    let Some(line) = line else {
        return false;
    };
    let rest = &line[indent_of(line)..];
    // /^ *(?:[^\s-]|--?\w)/
    let dash = b'-' as u16;
    let starts_text = match rest.first() {
        Some(unit) if *unit == dash => {
            let after = if rest.get(1) == Some(&dash) { 2 } else { 1 };
            rest.get(after).is_some_and(|unit| is_word(*unit))
                // `-x` also reads as `-` then a word character when the second dash is none
                || rest.get(1).is_some_and(|unit| is_word(*unit))
        }
        Some(unit) => !is_space(*unit),
        None => false,
    };
    starts_text
        && !(rest.starts_with(&units("Exit code:")) || rest.starts_with(&units("Exit codes:")))
        && !is_command_line(line)
        && table_column(line).is_none()
}

/// Wraps one help line at HELP_WIDTH columns. A continuation lines up under the text it continues: the
/// second column of a table row (`  --flag <x>  text`, `  name  text`), the text of a `- ` bullet, or the
/// line's own indent.
fn wrap_help_line(line: &[u16], hang: Option<usize>) -> Vec<Vec<u16>> {
    if line.len() <= HELP_WIDTH {
        return vec![line.to_vec()];
    }
    let column = table_column(line).filter(|column| *column <= 60);
    let bullet = {
        let indent = indent_of(line);
        line[indent..]
            .starts_with(&units("- "))
            .then_some(indent + 2)
    };
    let indent = hang.or(column).or(bullet).unwrap_or(indent_of(line));
    let mut lines = Vec::new();
    let mut rest = line.to_vec();
    while rest.len() > HELP_WIDTH {
        // `rest.lastIndexOf(" ", HELP_WIDTH)`
        let Some(cut) = rest[..=HELP_WIDTH].iter().rposition(|unit| *unit == SPACE) else {
            break;
        };
        if cut <= indent {
            break;
        }
        lines.push(trim_end(&rest[..cut]).to_vec());
        let mut next = vec![SPACE; indent];
        next.extend_from_slice(trim_start(&rest[cut + 1..]));
        rest = next;
    }
    lines.push(rest);
    lines
}

/// Wraps hand-wrapped help paragraphs: what does not fit on a line moves to the start of the next line when
/// that one continues the same text (same indent, not an option, a bullet or a table row), so a paragraph
/// reflows instead of leaving one word on a line of its own.
fn wrap_help<S: AsRef<str>>(lines: &[S]) -> Vec<String> {
    let mut out: Vec<Vec<u16>> = Vec::new();
    let mut todo: Vec<Vec<u16>> = lines.iter().map(|line| units(line.as_ref())).collect();
    let mut i = 0;
    while i < todo.len() {
        let mut line = todo[i].clone();
        // a line that stops inside a sentence takes the rest of its paragraph, so the paragraph wraps as a whole
        // (no short line in the middle, no word left alone on a line)
        while ends_open(&line)
            && !is_command_line(&line)
            && continuation(todo.get(i + 1))
            && indent_of(&todo[i + 1]) == indent_of(&line)
            && !line[indent_of(&line)..].starts_with(&units("- "))
        {
            let next = todo.remove(i + 1);
            line.push(SPACE);
            line.extend_from_slice(trim_start(&next));
        }
        let next = todo.get(i + 1);
        // `Head: text` over indented lines that continue it: wrap the head under that indent too.
        let hang = next
            .filter(|next| continuation(Some(next)) && indent_of(next) > indent_of(&line))
            .map(|next| indent_of(next));
        let mut pieces = wrap_help_line(&line, hang);
        let last = pieces.last().cloned().unwrap_or_default();
        // the end of a wrapped line moves onto the next line of its paragraph when it ends inside a sentence, or when
        // it is too short to stand alone; a full sentence ending keeps its own line
        let continues = pieces.len() > 1
            && continuation(next)
            && next.is_some_and(|next| indent_of(next) == indent_of(&last))
            && (ends_open(&last) || trim_start(trim_end(&last)).len() < 40);
        if continues {
            let mut joined = last;
            joined.push(SPACE);
            joined.extend_from_slice(trim_start(&todo[i + 1]));
            todo[i + 1] = joined;
            pieces.pop();
        }
        out.extend(pieces);
        i += 1;
    }
    out.iter().map(|line| text(line)).collect()
}

/// `Usage: xpl x ...`, one alternative (`a | xpl x b`) per line, each wrapped under its arguments and
/// never inside a `[...]` or `<...>` group.
fn usage_lines(usage: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, form) in usage.split(" | xpl ").enumerate() {
        let form = if i == 0 {
            form.to_string()
        } else {
            format!("xpl {form}")
        };
        let mut words: Vec<String> = Vec::new();
        let mut depth: i64 = 0;
        for part in form.split(' ') {
            match words.last_mut() {
                Some(last) if depth > 0 => {
                    last.push(' ');
                    last.push_str(part);
                }
                _ => words.push(part.to_string()),
            }
            let count = |open: [char; 2]| part.chars().filter(|c| open.contains(c)).count() as i64;
            depth += count(['[', '<']) - count([']', '>']);
        }
        let head = if i == 0 { "Usage:" } else { "      " };
        let len = |word: Option<&String>| word.map_or(0, |word| units(word).len());
        // Continuations line up under the first argument: after `xpl <command> `.
        let hang = " ".repeat(head.len() + len(words.first()) + len(words.get(1)) + 3);
        let mut rest = words.into_iter();
        let first = rest.next().unwrap_or_default();
        let second = rest.next().unwrap_or_default();
        let mut lines = vec![text(trim_end(&units(&format!("{head} {first} {second}"))))];
        for word in rest {
            let current = lines.len() - 1;
            let line = format!("{} {word}", lines[current]);
            if units(&line).len() <= HELP_WIDTH {
                lines[current] = line;
            } else {
                lines.push(format!("{hang}{word}"));
            }
        }
        out.extend(lines);
    }
    out
}

/// `text.padEnd(width)`.
fn pad_end(text: &str, width: usize) -> String {
    let length = units(text).len();
    format!("{text}{}", " ".repeat(width.saturating_sub(length)))
}

fn option_rows(options: &[OptionDef]) -> Vec<String> {
    let rows: Vec<(String, &str)> = options
        .iter()
        .map(|def| {
            let short = def
                .short
                .map_or(String::new(), |short| format!("-{short}, "));
            let arg = def
                .arg
                .as_deref()
                .filter(|arg| !arg.is_empty())
                .map_or(String::new(), |arg| format!(" {arg}"));
            (format!("{short}--{}{arg}", def.name), def.desc.as_str())
        })
        .collect();
    let width = rows
        .iter()
        .map(|(flag, _)| units(flag).len())
        .max()
        .unwrap_or(0);
    let lines: Vec<String> = rows
        .iter()
        .map(|(flag, desc)| format!("  {}  {desc}", pad_end(flag, width)))
        .collect();
    wrap_help(&lines)
}

fn help_text() -> String {
    let width = commands()
        .iter()
        .map(|command| units(command.name).len())
        .max()
        .unwrap_or(0);
    let rows: Vec<String> = commands()
        .iter()
        .map(|command| format!("  {}  {}", pad_end(command.name, width), command.summary))
        .collect();
    let mut lines = vec![
        format!("xpl {VERSION} - code explainer"),
        String::new(),
        "Usage: xpl <command> [options]".to_string(),
        String::new(),
        "Commands:".to_string(),
    ];
    lines.extend(wrap_help(&rows));
    lines.extend([String::new(), "Global options:".to_string()]);
    lines.extend(option_rows(global_options()));
    lines.extend(
        [
            "",
            "<id> arguments accept sym:..., file:..., dir:..., src/a.ts#A.b and src/a.ts.",
            "<explainer> arguments name a guide: <name> for the file .explainer/<name>.explainer.json.",
            "Environment: XPL_VIEWER_HTML=<file> sets the viewer page. XPL_SKIP_STALE_CHECK=1 skips the check of the",
            "index against the working tree. The CLI reference describes the other XPL_ variables.",
            "Setup: xpl skill install; xpl doctor --agent claude. Offline indexing: xpl index --precise off.",
            "First guide: xpl start <name> --question <question> --audience <reader>; then xpl view <name>.",
            "Repeat use: xpl index; xpl outline; xpl show <id> --refs; xpl new <name>; xpl apply <name> patch.json;",
            "xpl lint <name>; xpl view <name>. Exit codes: 0 ok, 1 rejected or failed, 2 usage error.",
        ]
        .map(str::to_string),
    );
    lines.push(format!("Docs: {DOCS_URL}"));
    lines.push("Run \"xpl <command> --help\" for a command's options.".to_string());
    lines.join("\n")
}

/// A detail line that starts with `[kind,kind] ` belongs to those kinds of a command whose first argument is a
/// choice; `[all] ` marks a line only the help of the whole command shows. The tag is never printed.
/// Returns the tags and the line without them (`/^\[([a-z,]+)\] /`).
fn tagged(line: &str) -> Option<(Vec<&str>, &str)> {
    let rest = line.strip_prefix('[')?;
    let (tags, rest) = rest.split_once("] ")?;
    let lower = !tags.is_empty() && tags.bytes().all(|b| b.is_ascii_lowercase() || b == b',');
    lower.then(|| (tags.split(',').collect(), rest))
}

/// The lines of `details` for one topic (a kind), or for the whole command (`topic` is `None`), without tags.
fn for_topic(details: &[String], topic: Option<&str>) -> Vec<String> {
    details
        .iter()
        .filter_map(|line| match tagged(line) {
            None => Some(line.clone()),
            Some((tags, rest)) => tags
                .contains(&topic.unwrap_or("all"))
                .then(|| rest.to_string()),
        })
        .collect()
}

/// The kinds of a command whose first argument is a choice (`change|repo|path`), else nothing.
fn choices(command: &CommandSpec) -> Vec<&str> {
    command
        .positionals
        .first()
        .map_or(Vec::new(), |first| first.name.split('|').collect())
}

/// The topic of `xpl <command> <kind> --help`, when the command's first argument is a choice of kinds.
fn help_topic<'a>(command: &CommandSpec, topic: Option<&'a str>) -> Option<&'a str> {
    let choices = choices(command);
    topic.filter(|topic| choices.len() > 1 && choices.contains(topic))
}

/// `/^ {2}([a-z]+)\b/.exec(line)?.[1]`: the kind a table row is for.
fn row_of(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("  ")?;
    let end = rest
        .bytes()
        .position(|b| !b.is_ascii_lowercase())
        .unwrap_or(rest.len());
    let boundary = !rest[end..]
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
    (end > 0 && boundary).then(|| &rest[..end])
}

/// `new RegExp(`^ {2}${topic}\\b`).test(line)`.
fn is_row_of(line: &str, topic: &str) -> bool {
    line.strip_prefix("  ")
        .and_then(|rest| rest.strip_prefix(topic))
        .is_some_and(|after| {
            !after
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// `/^ {2}(\S+(?: [<[][^ ]+)*)/`: the kind of a row with its arguments (`path [explainer] <entry>`), and what
/// follows it.
fn row_args(row: &str) -> Option<(&str, &str)> {
    let rest = row.strip_prefix("  ")?;
    let mut end = rest
        .char_indices()
        .find(|(_, c)| is_js_whitespace(*c))
        .map_or(rest.len(), |(i, _)| i);
    if end == 0 {
        return None;
    }
    loop {
        let after = &rest[end..];
        let argument = after
            .strip_prefix(" <")
            .or_else(|| after.strip_prefix(" ["));
        match argument {
            Some(argument) => {
                let word = argument.find(' ').unwrap_or(argument.len());
                // `[^ ]+`: the bracket alone is no argument
                if word == 0 {
                    break;
                }
                end += 2 + word;
            }
            None => break,
        }
    }
    Some((&rest[..end], &rest[end..]))
}

/// The details of one kind of a command whose first argument is a choice (`xpl draft path --help`): the lines
/// before the table of kinds, the row of that kind, and the lines after the table. `None` for any other topic.
fn topic_details(command: &CommandSpec, topic: Option<&str>) -> Option<Vec<String>> {
    let choices = choices(command);
    let topic = help_topic(command, topic)?;
    if command.details.is_empty() {
        return None;
    }
    let lines = for_topic(&command.details, Some(topic));
    let is_row = |line: &str| row_of(line).is_some_and(|kind| choices.contains(&kind));
    let first = lines.iter().position(|line| is_row(line))?;
    let mut last = first;
    for (i, line) in lines.iter().enumerate().skip(first) {
        if !line.starts_with("  ") {
            break;
        }
        last = i;
    }
    let mut out: Vec<String> = lines[..first].to_vec();
    out.push(String::new());
    let mut in_row = false;
    for line in &lines[first..=last] {
        if is_row(line) {
            in_row = row_of(line) == Some(topic);
        }
        if in_row {
            out.push(line.clone());
        }
    }
    out.push(String::new());
    out.extend_from_slice(&lines[last + 1..]);
    Some(out)
}

/// The usage of one kind: `xpl draft repo` and the arguments of its row, then the command's options.
fn topic_usage(command: &CommandSpec, topic: &str) -> Option<String> {
    let row = command.details.iter().find(|line| is_row_of(line, topic))?;
    let (args, _) = row_args(row)?;
    let mut parts = vec![format!("xpl {} {args}", command.name)];
    // `command.usage.match(/\[-[^\]]*\]/g)`: the options of the usage line
    let mut rest = command.usage;
    while let Some(start) = rest.find("[-") {
        match rest[start..].find(']') {
            Some(end) => {
                parts.push(rest[start..=start + end].to_string());
                rest = &rest[start + end + 1..];
            }
            None => break,
        }
    }
    Some(parts.join(" "))
}

/// The summary of one kind: the command's summary up to its colon, then what the kind's row says it draws.
fn topic_summary(command: &CommandSpec, topic: &str) -> Option<String> {
    let row = command.details.iter().find(|line| is_row_of(line, topic))?;
    // `.replace(/^ {2}\S+(?: [<[][^ ]+)*\s+/, "")`: the row without its first column, or the whole row
    let text = match row_args(row) {
        Some((_, after)) if after.starts_with(is_js_whitespace) => {
            after.trim_start_matches(is_js_whitespace)
        }
        _ => row.as_str(),
    };
    let lead = command.summary.split(':').next().unwrap_or("");
    (!text.is_empty() && lead != command.summary).then(|| format!("{lead}: {text}"))
}

fn command_help(command: &CommandSpec, topic: Option<&str>) -> String {
    let kind = help_topic(command, topic);
    let details = topic_details(command, kind)
        .or_else(|| (!command.details.is_empty()).then(|| for_topic(&command.details, None)));
    let usage = kind
        .and_then(|kind| topic_usage(command, kind))
        .unwrap_or_else(|| command.usage.to_string());
    let summary = kind
        .and_then(|kind| topic_summary(command, kind))
        .unwrap_or_else(|| command.summary.to_string());
    let mut lines = usage_lines(&usage);
    lines.push(String::new());
    lines.extend(
        wrap_help_line(&units(&summary), None)
            .iter()
            .map(|line| text(line)),
    );
    if let Some(details) = details {
        lines.push(String::new());
        lines.extend(wrap_help(&details));
    }
    if !command.options.is_empty() {
        lines.extend([String::new(), "Options:".to_string()]);
        lines.extend(option_rows(&command.options));
    }
    lines.extend([String::new(), "Global options:".to_string()]);
    lines.extend(option_rows(global_options()));
    lines.push(format!(
        "More: the skill's reference/cli.md (\"xpl {}\"), or {DOCS_URL}",
        command.name
    ));
    lines.join("\n")
}

// ─── Hidden smoke test ──────────────────────────────────────────────────────────────────────────

/// Hidden `xpl __smoke`: parse a tiny snippet with every tree-sitter grammar. Proves the grammars built into
/// the binary work. The first line reads `wasm dir: (built in)` (PORTING.md, "What the binary carries").
fn smoke(io: &Io) -> CliResult {
    use xpl_indexer::wasm::create_parser;
    use xpl_indexer::wasm_files::{GrammarId, GRAMMAR_IDS};
    use xpl_indexer::SyntaxTree;
    let sample = |id: GrammarId| match id {
        GrammarId::Typescript => ("export const a = 1;\n", "program"),
        GrammarId::Tsx => ("const el = <div />;\n", "program"),
        GrammarId::Python => ("x = 1\n", "module"),
        GrammarId::Rust => ("fn main() {}\n", "source_file"),
        GrammarId::Ruby => ("class Runner; end\n", "program"),
        GrammarId::Php => ("<?php class Runner {}\n", "program"),
        GrammarId::Go => ("package main\n", "source_file"),
        GrammarId::Java => ("class Main {}\n", "program"),
        GrammarId::Yaml => ("a: 1\n", "stream"),
        GrammarId::Json => ("{\"a\": 1}\n", "document"),
        GrammarId::Toml => ("a = 1\n", "document"),
    };
    io.out("wasm dir: (built in)");
    let mut failures = 0;
    for &id in GRAMMAR_IDS {
        let (source, root) = sample(id);
        let mut parser = create_parser(id);
        let tree = SyntaxTree::parse(&mut parser, source);
        let actual = tree.as_ref().map(|tree| tree.root_node().kind());
        let ok = actual == Some(root)
            && tree
                .as_ref()
                .is_some_and(|tree| !tree.root_node().has_error());
        io.out(&format!(
            "{} {:<10} root={}",
            if ok { "ok  " } else { "FAIL" },
            id.as_str(),
            actual.unwrap_or("(no tree)")
        ));
        if !ok {
            failures += 1;
        }
    }
    Ok(if failures == 0 { 0 } else { 1 })
}

// ─── Dispatch ───────────────────────────────────────────────────────────────────────────────────

/// Is `--json` among the arguments (before a `--` terminator)? Errors need it before parsing worked.
fn wants_json(argv: &[String]) -> bool {
    argv.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json")
}

fn unknown_command(name: &str) -> CliError {
    let near: Vec<&str> = commands()
        .iter()
        .filter(|c| {
            c.name.starts_with(name) || name.starts_with(c.name) || edit_distance(c.name, name) <= 2
        })
        .map(|c| c.name)
        .collect();
    let mean = if near.is_empty() {
        String::new()
    } else {
        format!(" Did you mean: {}?", near.join(", "))
    };
    CliError::usage(format!(
        "unknown command \"{name}\".{mean} Run \"xpl --help\" for the list of commands."
    ))
}

fn dispatch(argv: &[String], io: &Io) -> CliResult {
    // Pass 1: only the global options, to find the command name and the help/version flags.
    let global_config: Vec<OptionDef> = global_options()
        .iter()
        .map(|def| OptionDef {
            // pass 1 does not know `multiple`
            multiple: false,
            ..def.clone()
        })
        .collect();
    // not strict: nothing is an error yet
    let first = parse_args(argv, &global_config, false).unwrap_or_default();
    let name_token = first.tokens.iter().find_map(|token| match token {
        Token::Positional { index, value } => Some((*index, value.as_str())),
        _ => None,
    });
    let is_true = |name: &str| first.values.get(name) == Some(&ArgValue::Bool(true));

    if is_true("version") {
        io.out(VERSION);
        return Ok(0);
    }
    let Some((name_index, name)) = name_token else {
        if is_true("help") {
            io.out(&help_text());
            return Ok(0);
        }
        io.err(&help_text());
        return Ok(2);
    };
    let topic = first.positionals.get(1).map(String::as_str);
    let find = |name: &str| commands().iter().find(|c| c.name == name);
    if name == "help" {
        let command = match topic {
            None => None,
            Some(topic) => Some(find(topic).ok_or_else(|| unknown_command(topic))?),
        };
        io.out(&command.map_or_else(help_text, |command| command_help(command, None)));
        return Ok(0);
    }
    if name == "__smoke" {
        return smoke(io);
    }
    let command = find(name).ok_or_else(|| unknown_command(name))?;
    if is_true("help") {
        io.out(&command_help(command, topic));
        return Ok(0);
    }

    // Pass 2: the command's own options, strictly.
    let rest: Vec<String> = argv
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != name_index)
        .map(|(_, arg)| arg.clone())
        .collect();
    let args = parse_command_args(&rest, &command.options, &command.positionals)
        .map_err(|error| error.or_usage(command.usage))?;

    let cwd = match &io.cwd {
        Some(cwd) => node_path::resolve("", cwd),
        None => std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .map_err(|error| crate::fsutil::fs_error(&error, "uv_cwd", "").message)
            .map_err(CliError::other)?,
    };
    let root_option = args.str("root");
    let root = node_path::resolve(&cwd, root_option.unwrap_or("."));
    if !std::fs::metadata(&root).is_ok_and(|stat| stat.is_dir()) {
        return Err(CliError::usage(format!(
            "--root {}: {root} is not a directory",
            root_option.unwrap_or(".")
        ))
        .with_usage(command.usage));
    }
    let ctx = create_ctx(
        io,
        CtxOptions {
            root,
            cwd,
            env: io.env.clone().unwrap_or_else(process_env),
            json: args.flag("json"),
            index_option: args.str("index").map(str::to_string),
        },
    );
    (command.run)(&ctx, &args).map_err(|error| error.or_usage(command.usage))
}

/// `error.usage.split(/\s+/)[1] ?? ""`: the command name in a usage line.
fn usage_command(usage: &str) -> &str {
    let mut words = usage
        .split(is_js_whitespace)
        .filter(|word| !word.is_empty());
    if usage.starts_with(is_js_whitespace) {
        // the split has an empty first element, so the second is the first word
        return words.next().unwrap_or("");
    }
    words.nth(1).unwrap_or("")
}

fn report_error(io: &Io, json: bool, error: &CliError) -> i32 {
    if error.is_cli() {
        let usage = error.usage_line().filter(|usage| !usage.is_empty());
        if json {
            let mut object = JsonMap::new();
            object.insert("ok".to_string(), Value::Bool(false));
            object.insert("error".to_string(), Value::from(error.message.as_str()));
            if let Some(usage) = usage {
                object.insert("usage".to_string(), Value::from(usage));
            }
            for (key, value) in &error.extra {
                set_field(&mut object, key, value.clone());
            }
            io.out(&json_stringify_pretty_map(&object));
        } else {
            io.err(&format!("error: {}", error.message));
            if let Some(usage) = usage {
                // wrapped like the Usage of --help
                let lines = usage_lines(usage).join("\n");
                io.err(&match lines.strip_prefix("Usage:") {
                    Some(rest) => format!("usage:{rest}"),
                    None => lines,
                });
                io.err(&format!(
                    "Run \"xpl {} --help\" for details.",
                    usage_command(usage)
                ));
            }
        }
        return error.exit_code;
    }
    if json {
        let mut object = JsonMap::new();
        object.insert("ok".to_string(), Value::Bool(false));
        object.insert("error".to_string(), Value::from(error.message.as_str()));
        io.out(&json_stringify_pretty_map(&object));
    } else {
        io.err(&format!("error: {}", error.message));
        if let Some(stack) = error.stack() {
            io.err(stack);
        }
    }
    1
}

/// Run the CLI; returns the process exit code. `Io::process()` is the `io` of the real command.
pub fn run(argv: &[String], io: &Io) -> i32 {
    match dispatch(argv, io) {
        Ok(code) => code,
        Err(error) => report_error(io, wants_json(argv), &error),
    }
}

/// The stack of the thread a command runs on: 256 MiB (PORTING.md, "The big-stack thread"). Memory is taken
/// only as the stack grows.
pub const STACK_SIZE: usize = 256 * 1024 * 1024;

/// Runs `job` on a thread of its own with [`STACK_SIZE`] of stack, and waits for it: deep recursion over a
/// syntax tree or a JSON document then has room. `Err` when the job panicked.
pub fn on_big_stack<T: Send>(job: impl FnOnce() -> T + Send) -> std::thread::Result<T> {
    let job = Mutex::new(Some(job));
    let run_once = || {
        let job = job.lock().unwrap_or_else(|e| e.into_inner()).take();
        job.map(|job| job())
    };
    let done = std::thread::scope(|scope| {
        let spawned = std::thread::Builder::new()
            .name("xpl".to_string())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, run_once);
        match spawned {
            Ok(thread) => thread.join(),
            // no room for such a stack: the stack of this thread has to do
            Err(_) => Ok(run_once()),
        }
    });
    // `None` cannot happen: the job is taken once, by the thread or by the fallback
    done.and_then(|result| {
        result.ok_or_else(|| Box::new("the job ran twice") as Box<dyn std::any::Any + Send>)
    })
}

/// [`run`] through [`on_big_stack`], which is how `main` and the test helper call it. `Err` when the command
/// panicked.
pub fn run_on_big_stack(argv: Vec<String>, io: Io) -> std::thread::Result<i32> {
    on_big_stack(move || run(&argv, &io))
}
