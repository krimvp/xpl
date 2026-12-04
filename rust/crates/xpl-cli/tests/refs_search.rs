//! Port of `packages/cli/test/refs-search.test.ts`.
//!
//! The indexes are built by the TypeScript CLI until `xpl index` is ported (`common::build_index`).

mod common;

use std::sync::LazyLock;

use common::{
    clone_dir, index_dir, indexed_copy, is_match, lines, make_temp_dir_named, strings, write_file,
    xpl, xpl_json,
};
use regex::Regex;
use serde_json::{json, Value};

static DIR: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

fn dir() -> &'static str {
    DIR.as_str()
}

const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
const REQUEUE: &str = "sym:src/queue.ts#Queue.requeue";

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

fn number(value: &Value) -> i64 {
    value.as_i64().expect("a number")
}

/// The distinct values of a field, sorted.
fn distinct<'a>(list: &'a Value, field: &str) -> Vec<&'a str> {
    let mut out: Vec<&str> = items(list).iter().map(|item| text(&item[field])).collect();
    out.sort();
    out.dedup();
    out
}

// ─── xpl refs ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn lists_what_a_symbol_calls_one_line_per_reference_site_in_source_order() {
    let result = xpl(dir(), &["refs", DISPATCH]);
    assert_eq!(result.code, 0);
    let out = &result.out;
    let shown = lines(out);
    assert_eq!(shown[0], format!("{DISPATCH} (method) src/runner.ts:42-88"));
    assert!(is_match(shown[1], r"^out \(\d+\):$")); // (how many depends on what the heuristic resolver sees)
                                                    // Queue.requeue: lines 76-78, offsets 34..36 (what a call-site anchor's span uses)
    assert!(out.contains(&format!(
        "  call  {REQUEUE}  (src/runner.ts:76-78, heuristic)  +34..36"
    )));
    assert!(out.contains("  call  sym:src/queue.ts#Queue.pop  (src/runner.ts:46, heuristic)  +4"));
    let site = Regex::new(r"src/runner\.ts:(\d+)").expect("a pattern");
    let sites: Vec<i64> = shown[2..]
        .iter()
        .filter(|l| l.starts_with("  "))
        .map(|l| {
            site.captures(l).expect("a site")[1]
                .parse()
                .expect("a line")
        })
        .collect();
    let mut sorted = sites.clone();
    sorted.sort();
    assert_eq!(sites, sorted);
}

#[test]
fn in_lists_the_callers_with_the_site_offset_inside_each_caller() {
    let result = xpl(dir(), &["refs", REQUEUE, "--in"]);
    let out = &result.out;
    assert_eq!(
        lines(out)[0],
        format!("{REQUEUE} (method) src/queue.ts:87-90")
    );
    assert!(out.contains(&format!(
        "  call  {DISPATCH}  (src/runner.ts:76-78, heuristic)  +34..36"
    )));
    assert!(out.contains("sym:test/retry.test.ts#RecordingQueue.requeue"));
    assert!(is_match(out, r"(?m)^in \(2\):$"));
}

#[test]
fn in_out_prints_both_directions() {
    let result = xpl(
        dir(),
        &["refs", "sym:src/runner.ts#Runner.log", "--in", "--out"],
    );
    assert!(is_match(&result.out, r"(?m)^out \(\d+\):$"));
    assert!(is_match(&result.out, r"(?m)^in \(\d+\):$"));
    assert!(result.out.contains("sym:src/runner.ts#Runner.dispatch"));
}

#[test]
fn kind_filters_by_reference_kind_edge_kind_spellings_and_lists_work_too() {
    let types = xpl(dir(), &["refs", DISPATCH, "--kind", "type-ref"]);
    assert!(types.out.contains("type-ref  sym:src/worker.ts#RunResult"));
    assert!(!types.out.contains("call "));
    let some = xpl_json(dir(), &["refs", DISPATCH, "--kind", "calls,writes"]);
    assert_eq!(distinct(&some.json["out"], "kind"), ["call", "write"]);
    let repeated = xpl_json(
        dir(),
        &["refs", DISPATCH, "--kind", "call", "--kind", "write"],
    );
    assert_eq!(
        items(&repeated.json["out"]).len(),
        items(&some.json["out"]).len()
    );
    let none = xpl(dir(), &["refs", DISPATCH, "--kind", "extends"]);
    assert!(none.out.contains("out: none (kind extends)"));
    let bad = xpl(dir(), &["refs", DISPATCH, "--kind", "calls-to"]);
    assert_eq!(bad.code, 2);
    assert!(bad.err.contains("unknown reference kind \"calls-to\""));
}

#[test]
fn depth_expands_a_call_hierarchy_once_per_element_and_marks_repeats() {
    let result = xpl(dir(), &["refs", DISPATCH, "--depth", "2", "--kind", "call"]);
    let shown = lines(&result.out);
    // Worker.run is expanded: its own calls follow, indented one level deeper
    let run = shown
        .iter()
        .position(|l| l.contains("sym:src/worker.ts#Worker.run  "))
        .expect("Worker.run");
    assert!(run > 0);
    assert!(is_match(
        shown[run + 1],
        r"^ {4}call {2}sym:src/worker\.ts#withTimeout "
    ));
    // Runner.log is called three times; only the first is expanded
    let logs: Vec<&&str> = shown
        .iter()
        .filter(|l| l.contains("sym:src/runner.ts#Runner.log  "))
        .collect();
    assert_eq!(logs.len(), 3);
    assert_eq!(
        logs.iter()
            .filter(|l| l.contains("(expanded above)"))
            .count(),
        2
    );
}

#[test]
fn marks_cycles_instead_of_looping() {
    let result = xpl(
        dir(),
        &[
            "refs",
            "sym:src/runner.ts#Runner.start",
            "--depth",
            "4",
            "--kind",
            "call",
        ],
    );
    assert_eq!(result.code, 0);
    assert!(lines(&result.out).len() < 200);
}

#[test]
fn files_and_directories_report_the_references_that_cross_their_boundary() {
    let file = xpl_json(
        dir(),
        &["refs", "file:src/queue.ts", "--in", "--kind", "import"],
    );
    assert!(!items(&file.json["in"]).is_empty());
    for reference in items(&file.json["in"]) {
        assert!(text(&reference["to"]).starts_with("sym:src/queue.ts#"));
    }
    // references between files of the same directory are not crossing the directory
    let src = xpl_json(dir(), &["refs", "dir:src", "--out", "--in", "--limit", "0"]);
    assert_eq!(items(&src.json["out"]).len(), 0);
    assert!(items(&src.json["in"]).iter().all(|r| {
        let from = text(&r["from"]);
        from.starts_with("sym:test/") || from.starts_with("file:test/")
    }));
}

#[test]
fn limit_cuts_long_trees_and_says_so() {
    let result = xpl(dir(), &["refs", DISPATCH, "--limit", "3"]);
    assert_eq!(
        lines(&result.out)
            .iter()
            .filter(|l| is_match(l, r"^ {2}\S") && !l.contains("... cut"))
            .count(),
        3
    );
    assert!(result.out.contains("... cut after 3 lines; use --limit 0"));
    let all = xpl(dir(), &["refs", DISPATCH, "--limit", "0"]);
    assert!(!all.out.contains("cut after"));
}

#[test]
fn names_the_referencing_symbol_when_the_subject_is_a_class_or_file_not_for_methods() {
    let cls = xpl(
        dir(),
        &["refs", "sym:src/runner.ts#Runner", "--kind", "type-ref"],
    );
    assert!(cls.out.contains(
        "  type-ref  sym:src/queue.ts#Queue  (src/runner.ts:14, heuristic)  +0 in sym:src/runner.ts#Runner.queue"
    ));
    let file = xpl(dir(), &["refs", "file:src/runner.ts", "--kind", "call"]);
    assert!(file.out.contains(&format!(
        "  call  {REQUEUE}  (src/runner.ts:76-78, heuristic)  +34..36 in {DISPATCH}"
    )));
    // a method is the referencing symbol itself, and for --in the printed id is the caller
    assert!(!xpl(dir(), &["refs", DISPATCH]).out.contains(" in sym:"));
    assert!(!xpl(dir(), &["refs", REQUEUE, "--in"])
        .out
        .contains(" in sym:"));
}

#[test]
fn says_how_many_references_there_are_when_it_cuts_the_list() {
    let cut = xpl(dir(), &["refs", DISPATCH, "--limit", "3"]);
    let json = xpl_json(dir(), &["refs", DISPATCH, "--limit", "3"]);
    let total = number(&json.json["totals"]["out"]);
    assert!(total > 3);
    assert!(cut.out.contains(&format!("out ({total}, first 3 shown):")));
    assert_eq!(json.json["truncated"], true);
}

#[test]
fn json_returns_the_tree_with_anchor_ready_offsets() {
    let result = xpl_json(
        dir(),
        &["refs", DISPATCH, "--depth", "2", "--max-children", "0"],
    );
    let json = &result.json;
    assert_eq!(json["id"], DISPATCH);
    let requeue = items(&json["out"])
        .iter()
        .find(|r| r["id"] == REQUEUE)
        .expect("the call");
    assert_eq!(requeue["kind"], "call");
    assert_eq!(requeue["from"], DISPATCH);
    assert_eq!(requeue["file"], "src/runner.ts");
    // `toMatchObject`: the site holds these (and its columns)
    assert_eq!(requeue["site"]["startLine"], 76);
    assert_eq!(requeue["site"]["endLine"], 78);
    assert_eq!(requeue["offset"], json!({ "from": 34, "to": 36 }));
    assert_eq!(requeue["resolution"], "heuristic");
    assert!(items(&json["out"]).iter().any(|r| r["children"].is_array()));
}

#[test]
fn unknown_ids_are_reported_with_suggestions() {
    let result = xpl(dir(), &["refs", "src/queue.ts#Queue.requeu"]);
    assert_eq!(result.code, 1);
    assert!(result
        .err
        .contains("Did you mean: sym:src/queue.ts#Queue.requeue?"));
}

// ─── xpl search ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn reports_missing_indexed_source_separately_from_no_matches_and_labels_the_searched_snapshot() {
    let copy = clone_dir(dir());
    std::fs::remove_file(format!("{copy}/src/queue.ts")).expect("the file goes");
    let result = xpl_json(&copy, &["search", "no-such-text"]);
    assert_eq!(result.code, 0);
    let json = &result.json;
    assert_eq!(json["total"], 0);
    assert_eq!(json["scope"]["textOrigin"], "working-tree");
    assert_eq!(json["scope"]["unavailableFiles"], json!(["src/queue.ts"]));
    assert!(
        strings(&json["warnings"]).contains(&"source unavailable for 1 indexed file: src/queue.ts")
    );
}

#[test]
fn finds_text_with_the_enclosing_symbol_and_the_lines_offset_inside_it() {
    let result = xpl(dir(), &["search", "job.completed"]);
    assert_eq!(result.code, 0);
    let out = &result.out;
    // Worker.run offset 21 is the job.completed emit
    assert!(out.contains(
        "src/worker.ts:51  sym:src/worker.ts#Worker.run +21  this.bus.emit(\"job.completed\", {"
    ));
    assert!(out.contains(
        "src/metrics.ts:23  sym:src/metrics.ts#registerMetrics +1  bus.on<JobCompleted>"
    ));
    // hits outside every symbol name the file, offset = line - 1
    assert!(out.contains("README.md:15  file:README.md +14  "));
}

#[test]
fn finds_the_requeue_call_at_offset_34_of_runner_dispatch() {
    let result = xpl(dir(), &["search", "this.queue.requeue"]);
    assert_eq!(
        result.out,
        "src/runner.ts:76  sym:src/runner.ts#Runner.dispatch +34  await this.queue.requeue("
    );
}

#[test]
fn searches_config_files_too_attributing_hits_to_their_key() {
    let result = xpl(dir(), &["search", "maxRetries:"]);
    assert!(result.out.contains(
        "config/default.yaml:14  sym:config/default.yaml#retry.maxRetries +0  maxRetries: 3"
    ));
}

#[test]
fn regex_and_i() {
    let regex = xpl(dir(), &["search", "requeue\\(job", "--regex"]);
    assert!(regex
        .out
        .contains("src/queue.ts:87  sym:src/queue.ts#Queue.requeue +0"));
    assert!(!regex.out.contains("this.queue.requeue(\n"));
    let literal = xpl(dir(), &["search", "requeue\\(job"]);
    assert!(literal.out.contains("no matches"));
    let ci = xpl(dir(), &["search", "QUEUE IS FULL", "-i"]);
    assert!(ci.out.contains("src/queue.ts:52"));
    let cs = xpl(dir(), &["search", "QUEUE IS FULL"]);
    assert!(cs.out.contains("no matches"));
    let bad = xpl(dir(), &["search", "(", "--regex"]);
    assert_eq!(bad.code, 2);
    assert!(bad.err.contains("invalid regular expression"));
}

#[test]
fn limit_shows_the_first_hits_and_counts_the_rest() {
    let result = xpl(dir(), &["search", "queue", "--limit", "2", "-i"]);
    let shown = lines(&result.out);
    assert_eq!(shown.len(), 3);
    assert!(is_match(
        shown[2],
        r"^\.\.\. \d+ more matches \(showing 2 of \d+ in \d+ files\); raise --limit"
    ));
    let unlimited = xpl(dir(), &["search", "queue", "--limit", "0", "-i"]);
    assert!(lines(&unlimited.out).len() > 20);
}

#[test]
fn no_match_is_not_an_error() {
    let result = xpl(dir(), &["search", "zzz-not-there"]);
    assert_eq!(result.code, 0);
    assert_eq!(
        result.out,
        "no matches for \"zzz-not-there\" in 12 indexed files"
    );
}

#[test]
fn json_returns_hits_as_data() {
    let result = xpl_json(dir(), &["search", "job.completed", "--limit", "1"]);
    let json = &result.json;
    assert!(number(&json["total"]) > 1);
    assert_eq!(items(&json["hits"]).len(), 1);
    // code comes first: the first hit is in src/, not in the README
    let first = &json["hits"][0];
    assert_eq!(first["file"], "src/bus.ts");
    assert_eq!(first["line"], 1);
    assert_eq!(first["id"], "file:src/bus.ts");
    assert_eq!(first["offset"], 0);
    assert_eq!(json["searched"], 12);
    let found = xpl_json(dir(), &["search", "emit(\"job.completed\""]);
    let worker = &found.json["hits"][0];
    assert_eq!(worker["file"], "src/worker.ts");
    assert_eq!(worker["line"], 51);
    assert_eq!(worker["id"], "sym:src/worker.ts#Worker.run");
    assert_eq!(worker["offset"], 21);
}

#[test]
fn lists_code_files_before_config_and_docs_so_the_first_hits_are_the_code() {
    let result = xpl(dir(), &["search", "retry", "-i", "--limit", "0"]);
    let mut files: Vec<&str> = Vec::new();
    for line in lines(&result.out) {
        let file = line.split(':').next().unwrap_or("");
        if is_match(file, r"\.(ts|yaml|md)$") && !files.contains(&file) {
            files.push(file);
        }
    }
    let kind = |file: &&str| {
        if file.ends_with(".ts") {
            0
        } else if file.ends_with(".yaml") {
            1
        } else {
            2
        }
    };
    let kinds: Vec<i32> = files.iter().map(kind).collect();
    let mut sorted = kinds.clone();
    sorted.sort();
    assert_eq!(kinds, sorted);
    assert!(files[0].ends_with(".ts"));
    assert_eq!(*files.last().expect("a file"), "README.md");
    // with a limit, the code is what survives
    let two = xpl(dir(), &["search", "retry", "-i", "--limit", "2"]);
    assert!(lines(&two.out)[0].starts_with("src/"));
}

#[test]
fn code_keeps_only_files_in_a_code_language_no_readme_no_yaml() {
    let all = xpl_json(dir(), &["search", "retry", "-i", "--limit", "0"]);
    let code = xpl_json(dir(), &["search", "retry", "-i", "--limit", "0", "--code"]);
    assert!(distinct(&code.json["hits"], "file")
        .iter()
        .all(|f| is_match(f, r"\.tsx?$")));
    let files = distinct(&all.json["hits"], "file");
    assert!(files.contains(&"README.md"));
    assert!(files.contains(&"config/default.yaml"));
    assert!(number(&code.json["total"]) < number(&all.json["total"]));
    assert_eq!(code.json["code"], true);
    let none = xpl(dir(), &["search", "A tiny job runner", "--code"]);
    assert_eq!(
        none.out,
        "no matches for \"A tiny job runner\" in 8 indexed files (code files only)"
    );
}

#[test]
fn under_keeps_the_search_in_a_dir_a_file_a_symbol_or_a_glob_repeatable() {
    let files = |argv: &[&str]| -> Vec<String> {
        let mut all = vec!["search", "retry", "-i", "--limit", "0"];
        all.extend_from_slice(argv);
        let result = xpl_json(dir(), &all);
        distinct(&result.json["hits"], "file")
            .into_iter()
            .map(str::to_string)
            .collect()
    };
    let test = files(&["--under", "test"]);
    assert_eq!(test, ["test/retry.test.ts"]);
    assert_eq!(files(&["--under", "dir:test"]), test);
    assert_eq!(files(&["--under", "test/"]), test);
    assert_eq!(files(&["--under", "file:src/runner.ts"]), ["src/runner.ts"]);
    assert_eq!(files(&["--under", "*.md"]), ["README.md"]);
    let in_src: Vec<String> = files(&["--under", "dir:src"])
        .into_iter()
        .filter(|f| is_match(f, r"^src/[^/]+\.ts$"))
        .collect();
    assert_eq!(files(&["--under", "src/*.ts"]), in_src);
    // several: repeated, or with commas
    assert_eq!(
        files(&["--under", "test", "--under", "*.md"]),
        ["README.md", "test/retry.test.ts"]
    );
    assert_eq!(
        files(&["--under", "test,*.md"]),
        ["README.md", "test/retry.test.ts"]
    );
    // a symbol id keeps the search inside that symbol's lines
    let symbol = xpl_json(
        dir(),
        &[
            "search",
            "queue",
            "--limit",
            "0",
            "--under",
            "sym:src/runner.ts#Runner.dispatch",
        ],
    );
    assert!(!items(&symbol.json["hits"]).is_empty());
    for hit in items(&symbol.json["hits"]) {
        assert_eq!(hit["file"], "src/runner.ts");
        assert!(number(&hit["line"]) >= 42);
        assert!(number(&hit["line"]) <= 88);
    }
    assert_eq!(
        symbol.json["under"],
        json!(["sym:src/runner.ts#Runner.dispatch"])
    );
    // the total and the "more" line count inside the scope
    let scoped = xpl(
        dir(),
        &["search", "retry", "-i", "--under", "test", "--limit", "1"],
    );
    assert!(is_match(
        &scoped.out,
        r"(?m)^\.\.\. \d+ more matches \(showing 1 of \d+ in 1 file\)"
    ));
    // combined with --code
    let both = xpl(
        dir(),
        &["search", "retry", "-i", "--under", "*.md", "--code"],
    );
    assert_eq!(
        both.out,
        "no matches for \"retry\" in 0 indexed files (under *.md, code files only)"
    );
}

#[test]
fn under_with_an_id_the_index_does_not_know_fails_with_suggestions() {
    let result = xpl(dir(), &["search", "retry", "--under", "tests"]);
    assert_eq!(result.code, 1);
    assert!(result
        .err
        .contains("\"tests\" is not a file, directory or symbol in the index"));
    assert!(result.err.contains("dir:test"));
    let as_json = xpl_json(dir(), &["search", "retry", "--under", "tests"]);
    assert_eq!(as_json.json["ok"], false);
    assert!(strings(&as_json.json["candidates"]).contains(&"dir:test"));
}

#[test]
fn lists_i_and_the_new_options_in_its_usage_and_help() {
    let result = xpl(dir(), &["search", "--help"]);
    let out = &result.out;
    assert!(out.contains(
        "Usage: xpl search <pattern> [--regex] [-i] [--limit <n>] [--under <dir|glob>] [--code]"
    ));
    assert!(out.contains("-i, --ignore-case"));
    assert!(out.contains("--under <dir|glob>"));
    assert!(out.contains("--code"));
}

#[test]
fn an_empty_pattern_is_a_usage_error() {
    let result = xpl(dir(), &["search", ""]);
    assert_eq!(result.code, 2);
    assert!(result.err.contains("pattern is empty"));
}

// ─── xpl refs: recursion ────────────────────────────────────────────────────────────────────────

#[test]
fn lists_a_symbols_own_recursion_but_not_that_of_a_function_nested_in_it_or_in_a_file() {
    let repo = make_temp_dir_named("xpl-refs-rec-");
    write_file(
        &repo,
        "a.ts",
        &[
            "export function outer(d: number): number {",
            "  function inner(x: number): number {",
            "    return x ? inner(x - 1) : 0;",
            "  }",
            "  return inner(d) + (d ? outer(d - 1) : 0);",
            "}",
            "",
        ]
        .join("\n"),
    );
    index_dir(&repo);
    let ids = |args: &[&str], direction: &str| -> Vec<String> {
        let mut argv = vec!["refs"];
        argv.extend_from_slice(args);
        let result = xpl_json(&repo, &argv);
        items(&result.json[direction])
            .iter()
            .map(|r| text(&r["id"]).to_string())
            .collect()
    };
    assert_eq!(ids(&["a.ts#outer", "--in"], "in"), ["sym:a.ts#outer"]);
    assert_eq!(
        ids(&["a.ts#outer.inner", "--in"], "in"),
        ["sym:a.ts#outer.inner", "sym:a.ts#outer"]
    );
    assert!(ids(&["file:a.ts", "--out", "--kind", "call"], "out").is_empty());
}

// ─── xpl refs: base classes ─────────────────────────────────────────────────────────────────────

#[test]
fn lists_the_overrides_under_a_call_of_a_base_method_and_the_base_methods_callers_above_an_override(
) {
    let repo = make_temp_dir_named("xpl-refs-override-");
    write_file(
        &repo,
        "a.ts",
        &[
            "export abstract class Node {",
            "  abstract visit(): number;",
            "  walk(): number {",
            "    return this.visit();",
            "  }",
            "}",
            "export class Leaf extends Node {",
            "  visit(): number {",
            "    return 1;",
            "  }",
            "}",
            "",
        ]
        .join("\n"),
    );
    index_dir(&repo);
    let out = xpl(&repo, &["refs", "a.ts#Node.walk", "--out"]).out;
    assert!(out.contains("  call  sym:a.ts#Node.visit  (a.ts:4, heuristic)  +1"));
    assert!(out.contains("    override  sym:a.ts#Leaf.visit  (a.ts:8-10, heuristic)"));
    let into = xpl(&repo, &["refs", "a.ts#Leaf.visit", "--in"]).out;
    assert!(into.contains("in (0, plus 1 via base class):"));
    assert!(into.contains(
        "  override  sym:a.ts#Node.visit  (a.ts:2, heuristic)  [the base method it overrides; its callers may run this one]"
    ));
    assert!(into.contains("    call  sym:a.ts#Node.walk  (a.ts:4, heuristic)  +1"));
}
