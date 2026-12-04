//! Port of `packages/cli/test/cli.test.ts`.
//!
//! One test needs a command that is not ported yet and is `#[ignore]`d with its name: take the attribute
//! away when the command is there. (Three more were: `xpl outline` is ported, and their index is built by
//! `common::indexed_copy` until `xpl index` is.)

mod common;

use std::sync::LazyLock;

use common::{indexed_copy, invoke, make_temp_dir, xpl, InvokeOptions};
use regex::Regex;
use serde_json::Value;
use xpl_cli::cli::{commands, on_big_stack};
use xpl_core::util::utf16_len;

fn run(argv: &[&str]) -> common::Invocation {
    invoke(argv, InvokeOptions::default())
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

fn fancy(pattern: &str) -> fancy_regex::Regex {
    fancy_regex::Regex::new(pattern).expect("a valid pattern")
}

/// `expect.soft`: every failure of a test is collected and shown at its end.
fn soft(failures: &mut Vec<String>, ok: bool, message: impl FnOnce() -> String) {
    if !ok {
        failures.push(message());
    }
}

fn no_failures(failures: &[String]) {
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn help_describes_commands_and_global_options() {
    let result = run(&["--help"]);
    assert_eq!(result.code, 0);
    let out = result.out;
    assert!(out.contains("Usage: xpl <command> [options]"));
    assert!(out.contains("Docs: https://krimvp.github.io/xpl/docs/reference/"));
    assert!(!out.contains("docs/ARCHITECTURE.md"));
    assert!(re(r"feedback\s+Import, list or export reader requests").is_match(&out));
    assert!(out.contains("--root"));
    assert!(out.contains("--json"));
    assert!(out.contains("--index"));
    assert!(!out.contains("__smoke"));
    assert!(!out.contains("not implemented"));
}

#[test]
fn no_command_prints_the_help_on_stderr_and_exits_2() {
    let result = run(&[]);
    assert_eq!(result.code, 2);
    assert_eq!(result.out, "");
    assert!(result.err.contains("Usage: xpl <command>"));
}

#[test]
fn version_prints_the_version() {
    let result = run(&["--version"]);
    assert_eq!(result.code, 0);
    assert!(re(r"^\d+\.\d+\.\d+").is_match(&result.out));
}

#[test]
fn command_help_and_help_command_print_that_commands_options() {
    let via_flag = run(&["show", "--help"]);
    assert_eq!(via_flag.code, 0);
    assert!(via_flag
        .out
        .contains("Usage: xpl show <id> [--refs] [--context <n>]"));
    assert!(via_flag.out.contains("--context <n>"));
    assert!(via_flag.out.contains("--root <dir>"));
    assert!(via_flag.out.ends_with(
        "\nMore: the skill's reference/cli.md (\"xpl show\"), or https://krimvp.github.io/xpl/docs/reference/"
    ));
    assert!(!via_flag.out.contains("docs/ARCHITECTURE.md"));
    let via_help = run(&["help", "apply"]);
    assert!(via_help.out.contains("--dry-run"));
    assert!(via_help.out.contains("--actor llm|user"));
    assert_eq!(run(&["help", "nope"]).code, 2);
}

#[test]
fn an_unknown_command_is_a_usage_error_that_suggests_the_closest_one() {
    let result = run(&["frobnicate"]);
    assert_eq!(result.code, 2);
    assert!(result.err.contains("unknown command \"frobnicate\""));
    let typo = run(&["indx"]);
    assert_eq!(typo.code, 2);
    assert_eq!(
        typo.err.trim(),
        "error: unknown command \"indx\". Did you mean: index? Run \"xpl --help\" for the list of commands."
    );
}

#[test]
fn an_unknown_option_names_the_closest_option_of_the_command() {
    let typo = run(&["outline", "--depht", "3"]);
    assert_eq!(typo.code, 2);
    assert!(typo
        .err
        .contains("unknown option --depht. Did you mean: --depth?"));
    assert!(!typo.err.contains("goes after"));
}

#[test]
fn every_help_page_wraps_at_110_columns_names_every_option_in_its_usage_line_and_orders_precise_one_way(
) {
    let mut failures = Vec::new();
    let mut pages = vec![run(&["--help"]).out];
    for command in commands() {
        let help = run(&[command.name, "--help"]).out;
        let usage = help.split("\n\n").next().unwrap_or("").to_string();
        pages.push(help);
        for def in &command.options {
            let named = re(&format!(r"--{}(?-u:\b)", regex::escape(&def.name))).is_match(&usage);
            let short = def
                .short
                .is_some_and(|short| re(&format!(r"(^|[\s\[|])-{short}(?-u:\b)")).is_match(&usage));
            soft(&mut failures, named || short, || {
                format!("xpl {}: usage omits --{}", command.name, def.name)
            });
        }
    }
    let indent = |text: &str| text.len() - text.trim_start_matches(' ').len();
    let starts_prose = re(r"^ *[a-z(`]");
    let table_row = fancy(r"^ *\S(?:\S| (?! ))* {2,}");
    let command_line = re(r"^ *(xpl|\$) ");
    let prose = |text: &str| {
        starts_prose.is_match(text)
            && !table_row.is_match(text).expect("a match")
            && !command_line.is_match(text)
    };
    let open_end = re(r"[a-z,]$");
    for page in &pages {
        let lines: Vec<&str> = page.split('\n').collect();
        for (i, line) in lines.iter().enumerate() {
            soft(&mut failures, utf16_len(line) <= 110, || {
                format!("longer than 110 columns: {line}")
            });
            // a paragraph wraps as a whole: no short line that stops inside a sentence before more of it
            let next = lines.get(i + 1).copied().unwrap_or("");
            let ragged = utf16_len(line) < 70
                && open_end.is_match(line)
                && prose(line)
                && prose(next)
                && indent(next) == indent(line);
            soft(&mut failures, !ragged, || {
                format!("ragged help paragraph:\n{line}\n{next}")
            });
        }
        soft(&mut failures, !page.contains("off|auto|require"), || {
            "a page orders --precise as off|auto|require".to_string()
        });
    }
    no_failures(&failures);
}

/// `text.split(/(?<=[.!?:])\s+|\n(?= {2})|(?<=(?:^|\n) {2}[^\n]*)\n/)`: a sentence ends at . ! ? or :, and
/// each row of a table (an indented line) is one.
fn sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let is_space = |i: usize| {
        chars
            .get(i)
            .is_some_and(|c| xpl_core::util::is_js_whitespace(*c))
    };
    let indented_line = |i: usize| {
        let start = chars[..i]
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |at| at + 1);
        chars.get(start) == Some(&' ') && chars.get(start + 1) == Some(&' ') && start + 2 <= i
    };
    let mut pieces = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < chars.len() {
        let after_end = i > 0 && ".!?:".contains(chars[i - 1]) && is_space(i);
        let end = if after_end {
            let mut end = i;
            while is_space(end) {
                end += 1;
            }
            end
        } else if chars[i] == '\n'
            && ((chars.get(i + 1) == Some(&' ') && chars.get(i + 2) == Some(&' '))
                || indented_line(i))
        {
            i + 1
        } else {
            i += 1;
            continue;
        };
        pieces.push(chars[start..i].iter().collect());
        start = end;
        i = end;
    }
    pieces.push(chars[start..].iter().collect());
    pieces
}

#[test]
fn every_commands_help_is_short_usage_at_most_8_lines_of_prose_one_line_per_option_then_where_to_read_more(
) {
    let mut failures = Vec::new();
    let more = re(r#"^More: the skill's reference/cli\.md \("xpl \S+"\), or https:"#);
    let code_span = re(r"`[^`]*`");
    let word = re(r"(?-u:\w)");
    for command in commands() {
        let help = run(&[command.name, "--help"]).out;
        let lines: Vec<&str> = help.split('\n').collect();
        let name = format!("xpl {}", command.name);
        soft(
            &mut failures,
            more.is_match(lines.last().copied().unwrap_or("")),
            || format!("{name}: the last line is not the More line"),
        );
        let options = lines.iter().position(|line| *line == "Options:");
        let global = lines
            .iter()
            .position(|line| *line == "Global options:")
            .expect("the global options");
        let option_lines = options.map_or(0, |options| global - 1 - (options + 1));
        soft(&mut failures, option_lines == command.options.len(), || {
            format!("{name}: one line per option")
        });
        // the prose: after the usage and the summary, before the options; a row of a choice table (`  path  ...`)
        // is one line of its own and does not count
        let choices: Vec<&str> = command
            .positionals
            .first()
            .map_or(Vec::new(), |first| first.name.split('|').collect());
        let start = (1..lines.len())
            .find(|i| lines[i - 1].is_empty() && !lines[*i].is_empty())
            .expect("a summary")
            + 2;
        let prose: Vec<&str> = lines[start.min(lines.len())..options.unwrap_or(global)]
            .iter()
            .copied()
            .filter(|line| !line.is_empty())
            .filter(|line| {
                !choices
                    .iter()
                    .any(|c| choices.len() > 1 && line.starts_with(&format!("  {c} ")))
            })
            .collect();
        soft(&mut failures, prose.len() <= 8, || {
            format!("{name}: lines of prose\n{}", prose.join("\n"))
        });
        let mut parts = vec![command.summary.to_string(), command.details.join("\n")];
        parts.extend(command.options.iter().map(|def| def.desc.clone()));
        let text = code_span.replace_all(&parts.join(". "), "x").into_owned();
        for sentence in sentences(&text) {
            let words = sentence
                .split(xpl_core::util::is_js_whitespace)
                .filter(|w| word.is_match(w))
                .count();
            soft(&mut failures, words <= 25, || format!("{name}: {sentence}"));
        }
    }
    no_failures(&failures);
}

#[test]
fn xpl_draft_kind_help_shows_the_row_of_that_kind_not_the_other_kinds() {
    let help = run(&["draft", "path", "--help"]).out;
    assert!(help.contains("  path [explainer] <entry>"));
    assert!(!re(r"(?m)^ {2}(?:change|repo|map|class|states) \[").is_match(&help));
    assert!(help.contains("Exit codes:"));
    assert!(re(r"(?m)^ {2}states \[").is_match(&run(&["draft", "--help"]).out));
    // the usage and the sentences are those of the kind asked for
    let repo = run(&["draft", "repo", "--help"]).out;
    let repo_lines: Vec<&str> = repo.split('\n').collect();
    assert_eq!(
        repo_lines[0],
        "Usage: xpl draft repo [explainer] [--audience <reader>] [--question <question>] [-o <file>]"
    );
    assert_eq!(
        repo_lines[2],
        "Print a patch skeleton with TODOs to write: a system map, a map of each service's parts, a tour of at most 7"
    );
    assert!(!repo.contains("Several path entries"));
    assert!(repo.contains("Exit codes: 0 ok, 1 nothing to draft, 2 usage error."));
    assert!(help.contains("Several path entries make one tour."));
}

#[test]
fn usage_errors_missing_argument_unknown_option_bad_value_extra_argument() {
    let missing = run(&["show"]);
    assert_eq!(missing.code, 2);
    assert!(missing.err.contains("missing <id>"));
    assert!(missing.err.contains("usage: xpl show <id>"));

    let unknown = run(&["outline", "--frobnicate"]);
    assert_eq!(unknown.code, 2);
    assert!(unknown.err.contains("unknown option --frobnicate"));

    assert_eq!(
        unknown.err.split('\n').next(),
        Some("error: unknown option --frobnicate")
    );

    // a negative number for a number option: xpl's words, not Node's, and no hint to a form that fails too
    let dashed = run(&["outline", "--limit", "-1"]);
    assert_eq!(dashed.code, 2);
    assert_eq!(
        dashed.err.split('\n').next(),
        Some("error: --limit must be a non-negative integer (got \"-1\")")
    );
    // a value that starts with "-" for a text option
    let text = run(&["new", "demo", "--title", "-x"]);
    assert_eq!(
        text.err.split('\n').next(),
        Some("error: --title needs a value (got \"-x\"; a value that starts with \"-\" is written --title=-x)")
    );

    let extra = run(&["validate", "a", "b"]);
    assert_eq!(extra.code, 2);
    assert!(extra.err.contains("unexpected argument \"b\""));

    let root = run(&["outline", "--root", "/definitely/not/a/dir"]);
    assert_eq!(root.code, 2);
    assert!(root.err.contains("not a directory"));
}

/// In TypeScript this is one more step of the test above. It is the only one the command itself answers.
// (port/clia) `xpl outline` is ported: no `#[ignore]`
#[test]
fn usage_errors_a_bad_value_of_an_option() {
    let bad = run(&["outline", "--depth", "abc"]);
    assert_eq!(bad.code, 2);
    assert!(bad
        .err
        .contains("--depth must be a non-negative integer (got \"abc\")"));
}

#[test]
fn usage_errors_are_json_with_json() {
    let result = run(&["show", "--json"]);
    assert_eq!(result.code, 2);
    assert_eq!(result.err, "");
    let json: Value = serde_json::from_str(&result.out).expect("JSON on stdout");
    assert_eq!(json["ok"], false);
    assert!(json["error"]
        .as_str()
        .is_some_and(|e| e.contains("missing <id>")));
    assert!(json["usage"]
        .as_str()
        .is_some_and(|u| u.contains("xpl show")));
}

// (port/clia) `xpl outline` is ported: no `#[ignore]`
#[test]
fn commands_without_an_index_say_how_to_build_one() {
    let empty = make_temp_dir();
    let result = xpl(&empty, &["outline"]);
    assert_eq!(result.code, 1);
    assert!(result.err.contains("no symbol index found"));
    assert!(result.err.contains("xpl index"));
}

// (port/clia) `xpl outline` is ported: no `#[ignore]`. The index is built by the TypeScript CLI until
// `xpl index` is ported; then this is `indexed_fixture` again.
static INDEXED: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

#[test]
fn global_options_work_before_and_after_the_command() {
    let dir = INDEXED.as_str();
    let at_root = |argv: &[&str]| {
        invoke(
            argv,
            InvokeOptions {
                cwd: Some("/".to_string()),
                ..InvokeOptions::default()
            },
        )
    };
    let json = |text: &str| serde_json::from_str::<Value>(text).expect("JSON on stdout");
    let before = at_root(&["--root", dir, "--json", "outline", "--depth", "1"]);
    let after = at_root(&["outline", "--depth", "1", "--json", "--root", dir]);
    assert_eq!(before.code, 0);
    assert_eq!(json(&before.out), json(&after.out));
    // --root=<dir> spelling
    let equals = at_root(&["outline", &format!("--root={dir}"), "--depth=1", "--json"]);
    assert_eq!(json(&equals.out), json(&after.out));
}

#[test]
#[ignore = "until the indexer is ported: `xpl __smoke` parses with its grammars"]
fn the_hidden_smoke_command_parses_a_snippet_with_every_grammar() {
    let result = xpl("/", &["__smoke"]);
    assert!(re(r"ok\s+typescript").is_match(&result.out));
    assert!(re(r"ok\s+json").is_match(&result.out));
    assert_eq!(result.code, 0);
}

/// Not in TypeScript, where a deep recursion is a `RangeError` someone can catch. In Rust it would end the
/// process, so `main` and `invoke` run a command with a large stack (PORTING.md, "The big-stack thread").
#[test]
fn a_command_has_room_for_recursion_far_deeper_than_an_ordinary_thread_allows() {
    // each call keeps 1 KiB on the stack: 64 MiB in all, where a thread gets 2 MiB and `main` 8 MiB
    fn deep(n: u64) -> u64 {
        let frame = std::hint::black_box([n; 128]);
        if n == 0 {
            0
        } else {
            deep(n - 1) + frame[0].min(1)
        }
    }
    assert_eq!(on_big_stack(|| deep(64 * 1024)).ok(), Some(64 * 1024));
}
