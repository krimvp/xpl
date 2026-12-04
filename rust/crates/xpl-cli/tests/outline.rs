//! Port of `packages/cli/test/outline.test.ts`.
//!
//! The indexes are built by the TypeScript CLI until `xpl index` is ported (`common::build_index`), and so is
//! the one `xpl new` (`common::xpl_ts`).

mod common;

use std::sync::LazyLock;

use common::{
    clone_dir, index_dir, indexed_copy, is_match, lines, make_temp_dir_named, write_file, xpl,
    xpl_json, xpl_ts,
};
use regex::Regex;
use serde_json::{json, Value};

static DIR: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

fn dir() -> &'static str {
    DIR.as_str()
}

fn find<'a>(node: &'a Value, id: &str) -> Option<&'a Value> {
    if node["id"] == id {
        return Some(node);
    }
    node["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|child| find(child, id))
}

fn child_ids(node: &Value) -> Vec<&str> {
    node["children"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|child| child["id"].as_str())
        .collect()
}

fn number(value: &Value) -> i64 {
    value.as_i64().expect("a number")
}

// ─── xpl outline ────────────────────────────────────────────────────────────────────────────────

#[test]
fn prints_dirs_and_files_two_levels_below_the_repo_by_default() {
    let result = xpl(dir(), &["outline"]);
    assert_eq!(result.code, 0);
    let out = &result.out;
    assert!(is_match(
        lines(out)[0],
        r"^repo {2}\S+ {2}12 files, \d+ symbols$"
    ));
    assert!(is_match(
        out,
        r"(?m)^ {2}dir:src {2}dir {2}7 files {2}in=\d+ out=\d+$"
    ));
    assert!(is_match(
        out,
        r"(?m)^ {4}file:src/runner\.ts {2}typescript {2}1-110 {2}in=\d+ out=\d+ {2}\[\+4\]$"
    ));
    // depth 2 stops at files: symbols are not listed
    assert!(!out.contains("sym:src/runner.ts#Runner"));
    assert!(out.contains("[+n]: n children below the depth limit"));
}

#[test]
fn shows_code_files_by_default_in_a_maven_layout_one_row_for_a_chain_of_single_folders_deeper_until_code_shows(
) {
    let maven = make_temp_dir_named("xpl-outline-maven-");
    write_file(
        &maven,
        "src/main/java/app/A.java",
        "package app;\nclass A { void a() {} }\n",
    );
    write_file(
        &maven,
        "src/main/java/app/B.java",
        "package app;\nclass B {}\n",
    );
    write_file(
        &maven,
        "src/test/java/app/ATest.java",
        "package app;\nclass ATest {}\n",
    );
    // a file at the top that is not code does not stop the search for code
    write_file(&maven, "README.md", "# app\n");
    index_dir(&maven);
    let result = xpl(&maven, &["outline"]);
    assert_eq!(result.code, 0);
    let cut = Regex::new(r"(\S) {2}.*$").expect("a pattern");
    let ids: Vec<String> = lines(&result.out)
        .iter()
        .map(|line| cut.replace(line, "$1").into_owned())
        .collect();
    assert_eq!(
        ids,
        [
            "repo",
            "  dir:src",
            "    dir:src/main/java/app",
            "      file:src/main/java/app/A.java",
            "      file:src/main/java/app/B.java",
            "    dir:src/test/java/app",
            "      file:src/test/java/app/ATest.java",
            "  file:README.md",
            "",
            "[+n]: n children below the depth limit (raise --depth, or --under <id> to open one)",
        ]
    );
    // --json reports the depth it showed, not the default it started from
    assert_eq!(xpl_json(&maven, &["outline"]).json["depth"], 3);
    // an explicit depth is kept as asked
    let two = xpl(&maven, &["outline", "--depth", "2"]);
    assert!(is_match(
        &two.out,
        r"(?m)^ {4}dir:src/main/java/app {2}dir {2}2 files {2}in=0 out=0 {2}\[\+2\]$"
    ));
    assert!(!two.out.contains("file:src"));
}

#[test]
fn under_with_depth_lists_symbols_with_kind_and_line_range() {
    let result = xpl(
        dir(),
        &["outline", "--under", "file:src/runner.ts", "--depth", "2"],
    );
    assert_eq!(result.code, 0);
    let out = &result.out;
    assert!(is_match(
        out,
        r"^file:src/runner\.ts {2}typescript {2}1-110 "
    ));
    assert!(is_match(
        out,
        r"(?m)^ {2}sym:src/runner\.ts#Runner {2}class {2}12-93 "
    ));
    assert!(is_match(
        out,
        r"(?m)^ {4}sym:src/runner\.ts#Runner\.dispatch {2}method {2}42-88 {2}in=\d+ out=\d+$"
    ));
    assert!(is_match(
        out,
        r"(?m)^ {2}sym:src/runner\.ts#backoffDelay {2}function {2}108-110 "
    ));
}

#[test]
fn accepts_loose_ids_for_under() {
    let by_path = xpl_json(dir(), &["outline", "--under", "src/runner.ts"]);
    assert_eq!(by_path.json["tree"]["id"], "file:src/runner.ts");
    let by_symbol = xpl_json(dir(), &["outline", "--under", "src/runner.ts#Runner"]);
    assert_eq!(by_symbol.json["tree"]["id"], "sym:src/runner.ts#Runner");
    assert!(child_ids(&by_symbol.json["tree"]).contains(&"sym:src/runner.ts#Runner.dispatch"));
    let by_dir = xpl_json(dir(), &["outline", "--under", "src/", "--depth", "1"]);
    assert_eq!(by_dir.json["tree"]["id"], "dir:src");
}

#[test]
fn fan_in_and_fan_out_count_the_references_crossing_the_subtree_boundary() {
    let result = xpl_json(dir(), &["outline", "--depth", "4"]);
    let tree = &result.json["tree"];
    // main.ts wires everything together and nobody references it
    let main = find(tree, "file:src/main.ts").expect("main.ts");
    assert_eq!(main["fanIn"], 0);
    assert!(number(&main["fanOut"]) > 0);
    // queue.ts is used by others and uses nothing outside itself
    let queue = find(tree, "file:src/queue.ts").expect("queue.ts");
    assert!(number(&queue["fanIn"]) > 0);
    assert_eq!(queue["fanOut"], 0);
    // the requeue method is called from Runner.dispatch and from the test's RecordingQueue
    assert_eq!(
        find(tree, "sym:src/queue.ts#Queue.requeue").expect("requeue")["fanIn"],
        2
    );
    // directories: src is used by test/, and everything main.ts does stays inside src
    let src = find(tree, "dir:src").expect("src");
    let test = find(tree, "dir:test").expect("test");
    assert!(number(&src["fanIn"]) > 0);
    assert_eq!(src["fanOut"], 0);
    assert_eq!(test["fanOut"], src["fanIn"]);
}

#[test]
fn agrees_with_xpl_refs_a_classs_fan_out_is_its_outgoing_references_internal_ones_excluded() {
    let outline = xpl_json(dir(), &["outline", "--under", "sym:src/runner.ts#Runner"]);
    let refs = xpl_json(
        dir(),
        &[
            "refs",
            "sym:src/runner.ts#Runner",
            "--out",
            "--in",
            "--limit",
            "0",
        ],
    );
    let out = refs.json["out"].as_array().expect("out");
    let incoming = refs.json["in"].as_array().expect("in");
    assert_eq!(out.len() as i64, number(&outline.json["tree"]["fanOut"]));
    assert_eq!(
        incoming.len() as i64,
        number(&outline.json["tree"]["fanIn"])
    );
    // Runner.dispatch -> Runner.log stays inside the class: not among the class's outgoing refs
    assert!(!out
        .iter()
        .any(|r| r["id"] == "sym:src/runner.ts#Runner.log"));
}

#[test]
fn hides_config_keys_unless_keys_is_given() {
    let hidden = xpl(
        dir(),
        &[
            "outline",
            "--under",
            "file:config/default.yaml",
            "--depth",
            "3",
        ],
    );
    assert!(hidden.out.contains("[16 keys hidden]"));
    assert!(!hidden.out.contains("retry.maxRetries"));
    assert!(hidden.out.contains("--keys lists them"));

    let shown = xpl(
        dir(),
        &[
            "outline",
            "--under",
            "file:config/default.yaml",
            "--depth",
            "3",
            "--keys",
        ],
    );
    assert!(is_match(
        &shown.out,
        r"(?m)^ {2}sym:config/default\.yaml#retry {2}key {2}13-16 "
    ));
    assert!(is_match(
        &shown.out,
        r"(?m)^ {4}sym:config/default\.yaml#retry\.maxRetries {2}key {2}14-14 "
    ));
    assert!(!shown.out.contains("keys hidden"));
}

#[test]
fn asking_for_a_config_key_shows_its_children_without_keys() {
    let result = xpl(dir(), &["outline", "--under", "config/default.yaml#retry"]);
    assert!(result
        .out
        .contains("sym:config/default.yaml#retry.maxRetries"));
}

#[test]
fn depth_0_prints_only_the_root_json_nests_the_tree() {
    let zero = xpl(dir(), &["outline", "--under", "dir:src", "--depth", "0"]);
    assert_eq!(
        lines(&zero.out)
            .iter()
            .filter(|l| l.starts_with("dir:src") || l.starts_with("file:"))
            .count(),
        1
    );
    assert!(zero.out.contains("[+7]"));

    let result = xpl_json(dir(), &["outline", "--under", "dir:src", "--depth", "3"]);
    let json = &result.json;
    assert_eq!(json["depth"], 3);
    assert!(json["commit"]
        .as_str()
        .expect("a commit")
        .starts_with("wt-"));
    let runner = find(&json["tree"], "file:src/runner.ts").expect("runner.ts");
    assert_eq!(runner["type"], "file");
    assert_eq!(runner["kind"], "typescript");
    // as `wc -l` counts: the final newline ends line 110 and starts none
    assert_eq!(runner["range"], json!({ "startLine": 1, "endLine": 110 }));
    let dispatch = find(&json["tree"], "sym:src/runner.ts#Runner.dispatch").expect("dispatch");
    assert_eq!(dispatch["type"], "symbol");
    assert_eq!(dispatch["kind"], "method");
    assert_eq!(dispatch["range"], json!({ "startLine": 42, "endLine": 88 }));
}

#[test]
fn limit_cuts_the_text_output_not_json_and_says_how_to_see_the_rest() {
    let result = xpl(dir(), &["outline", "--depth", "3", "--limit", "5"]);
    let shown = lines(&result.out);
    assert!(shown[..5]
        .iter()
        .all(|l| is_match(l, r"^ *(repo|dir:|file:|sym:)")));
    assert!(is_match(
        shown[5],
        r"^\.\.\. \d+ more lines; narrow it with --under <id>"
    ));
    let all = xpl(dir(), &["outline", "--depth", "3", "--limit", "0"]);
    assert!(lines(&all.out).len() > 50);
    let json = xpl_json(dir(), &["outline", "--depth", "4", "--limit", "5"]);
    assert!(find(&json.json["tree"], "sym:src/runner.ts#Runner.dispatch").is_some());
}

#[test]
fn labels_the_repo_with_the_name_xpl_new_records_not_the_directorys() {
    // `xpl new` writes into the directory: a copy, so the other tests keep theirs
    let dir = clone_dir(dir());
    let result = xpl(&dir, &["outline", "--depth", "1"]);
    // the fixture's package.json says ts-jobrunner; the temp directory it was copied to is called otherwise
    assert!(is_match(
        lines(&result.out)[0],
        r"^repo {2}ts-jobrunner {2}12 files, \d+ symbols$"
    ));
    let json = xpl_json(&dir, &["outline", "--depth", "0"]);
    assert_eq!(json.json["tree"]["label"], "ts-jobrunner");
    let named = xpl_ts(&dir, &["new", "labelled"]);
    assert!(named.out.contains("repo: ts-jobrunner (package.json)"));
    // an explainer's `--repo` does not change what outline says: it is the same detection `new` runs
    let show = xpl_json(&dir, &["show", "repo"]);
    assert_eq!(show.json["tree"]["label"], "ts-jobrunner");
}

// ─── --kind ─────────────────────────────────────────────────────────────────────────────────────

/// The id and the kind of every symbol line.
fn symbols(out: &str) -> Vec<Vec<String>> {
    lines(out)
        .iter()
        .filter(|l| is_match(l, r"^ *sym:"))
        .map(|l| l.trim().split("  ").take(2).map(str::to_string).collect())
        .collect()
}

#[test]
fn kind_lists_only_symbols_of_those_kinds_what_contains_a_match_stays_for_context() {
    let result = xpl(
        dir(),
        &[
            "outline",
            "--under",
            "file:src/runner.ts",
            "--kind",
            "method",
            "--depth",
            "3",
        ],
    );
    assert_eq!(result.code, 0);
    let out = &result.out;
    assert_eq!(
        symbols(out),
        [
            ["sym:src/runner.ts#Runner", "class"], // context: it holds methods
            ["sym:src/runner.ts#Runner.constructor", "method"],
            ["sym:src/runner.ts#Runner.start", "method"],
            ["sym:src/runner.ts#Runner.stop", "method"],
            ["sym:src/runner.ts#Runner.dispatch", "method"],
            ["sym:src/runner.ts#Runner.log", "method"],
            ["sym:src/runner.ts#RunnerStats", "class"],
            ["sym:src/runner.ts#RunnerStats.record", "method"],
        ]
    );
    // no properties, no top-level function, no type alias
    assert!(!out.contains("Runner.queue"));
    assert!(!out.contains("backoffDelay"));
    assert!(!out.contains("#Logger"));
    assert!(
        out.contains("--kind method: only symbols of these kinds, plus the dirs, files and parent")
    );
    // without a filter they are all there
    assert!(xpl(
        dir(),
        &["outline", "--under", "file:src/runner.ts", "--depth", "3"]
    )
    .out
    .contains("backoffDelay"));
}

#[test]
fn kind_takes_several_kinds_repeated_or_comma_separated_and_finds_them_across_the_repo() {
    let commas = xpl_json(
        dir(),
        &["outline", "--kind", "class,function", "--depth", "4"],
    );
    let repeated = xpl_json(
        dir(),
        &[
            "outline", "--kind", "class", "--kind", "function", "--depth", "4",
        ],
    );
    assert_eq!(commas.json["kinds"], json!(["class", "function"]));
    assert_eq!(repeated.json["tree"], commas.json["tree"]);
    fn walk(node: &Value, kinds: &mut Vec<String>) {
        if node["type"] == "symbol" {
            let kind = node["kind"].as_str().expect("a kind").to_string();
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, kinds);
        }
    }
    let mut kinds = Vec::new();
    let tree = &commas.json["tree"];
    walk(tree, &mut kinds);
    kinds.sort();
    assert_eq!(kinds, ["class", "function"]);
    // a class or function is where it is: under its dir and file
    assert!(find(tree, "sym:src/queue.ts#Queue").is_some());
    assert!(find(tree, "sym:src/config.ts#loadConfig").is_some());
    // directories and files without a match are not listed
    assert!(find(tree, "dir:config").is_none());
    assert!(find(tree, "file:README.md").is_none());
    assert!(find(tree, "file:src/runner.ts").is_some());
}

// `--kind enum,type` names the candidates `draft states` points at, at any depth
#[test]
fn kind_searches_every_level_when_no_depth_is_given() {
    let result = xpl(dir(), &["outline", "--kind", "type"]);
    assert_eq!(result.code, 0);
    assert!(symbols(&result.out).contains(&vec![
        "sym:src/bus.ts#Listener".to_string(),
        "type".to_string()
    ]));
    assert!(!result.out.contains("[+"));
}

#[test]
fn kind_counts_only_what_matches_in_plus_n() {
    // depth 2 from the repo stops at the files: src/queue.ts holds one class and no other match
    let result = xpl(dir(), &["outline", "--kind", "class", "--depth", "2"]);
    assert!(is_match(
        &result.out,
        r"(?m)^ {4}file:src/queue\.ts {2}typescript {2}1-103 .* \[\+1\]$"
    ));
    assert!(is_match(
        &result.out,
        r"(?m)^ {4}file:src/runner\.ts {2}typescript .* \[\+2\]$"
    ));
    assert!(!result.out.contains("keys hidden"));
}

#[test]
fn kind_key_shows_the_config_keys_without_keys_no_match_says_so() {
    let keys = xpl(
        dir(),
        &[
            "outline",
            "--under",
            "file:config/default.yaml",
            "--kind",
            "key",
            "--depth",
            "2",
        ],
    );
    assert!(keys.out.contains("sym:config/default.yaml#retry  key"));
    // the root is the match itself
    let itself = xpl(
        dir(),
        &[
            "outline",
            "--under",
            "sym:src/runner.ts#Runner.dispatch",
            "--kind",
            "method",
        ],
    );
    assert!(is_match(
        lines(&itself.out)[0],
        r"^sym:src/runner\.ts#Runner\.dispatch {2}method "
    ));
    assert!(itself
        .out
        .contains("--kind method: only symbols of these kinds"));
    assert!(!itself.out.contains("no symbol of kind"));
    let none = xpl(
        dir(),
        &["outline", "--under", "file:README.md", "--kind", "class"],
    );
    assert_eq!(none.code, 0);
    assert!(none
        .out
        .contains("no symbol of kind class under file:README.md"));
}

#[test]
fn kind_an_unknown_kind_is_a_usage_error_that_lists_the_kinds() {
    let result = xpl(dir(), &["outline", "--kind", "meth"]);
    assert_eq!(result.code, 2);
    assert!(result.err.contains(
        "unknown symbol kind \"meth\" (expected: class, interface, function, method, type, variable, enum, key, other; Go: struct, field)"
    ));
    assert!(xpl(dir(), &["outline", "--help"])
        .out
        .contains("--kind <k,...>"));
}

#[test]
fn an_unknown_id_fails_with_cores_suggestions() {
    let result = xpl(
        dir(),
        &["outline", "--under", "src/runner.ts#Runner.dispach"],
    );
    assert_eq!(result.code, 1);
    assert!(result
        .err
        .contains("symbol \"Runner.dispach\" not found in src/runner.ts"));
    assert!(result
        .err
        .contains("Did you mean: sym:src/runner.ts#Runner.dispatch?"));
    let file = xpl(dir(), &["outline", "--under", "runner.ts"]);
    assert_eq!(file.code, 1);
    assert!(file.err.contains("Did you mean: file:src/runner.ts"));
    let as_json = xpl_json(dir(), &["outline", "--under", "runner.ts"]);
    assert_eq!(as_json.json["ok"], false);
    assert!(common::strings(&as_json.json["candidates"]).contains(&"file:src/runner.ts"));
}

// ─── xpl outline: recursion ─────────────────────────────────────────────────────────────────────

#[test]
fn marks_a_symbol_that_calls_itself_which_the_fan_counts_leave_out() {
    let dir = make_temp_dir_named("xpl-outline-rec-");
    write_file(
        &dir,
        "a.ts",
        "export function fact(n: number): number { return n ? n * fact(n - 1) : 1; }\nexport function once(): number { return fact(3); }\n",
    );
    index_dir(&dir);
    let result = xpl(&dir, &["outline", "--under", "file:a.ts"]);
    assert!(result
        .out
        .contains("sym:a.ts#fact  function  1-1  in=1 out=0  recursive"));
    assert!(is_match(
        &result.out,
        r"(?m)sym:a\.ts#once  function  2-2  in=0 out=1$"
    ));
    let json = xpl_json(&dir, &["outline", "--under", "file:a.ts"]);
    let children: Vec<(&str, bool)> = json.json["tree"]["children"]
        .as_array()
        .expect("children")
        .iter()
        .map(|c| {
            (
                c["id"].as_str().expect("an id"),
                c["recursive"].as_bool().unwrap_or(false),
            )
        })
        .collect();
    assert_eq!(
        children,
        [("sym:a.ts#fact", true), ("sym:a.ts#once", false)]
    );
}

// ─── xpl outline and show on Go code ────────────────────────────────────────────────────────────

#[test]
fn say_struct_and_field_as_go_does_json_and_kind_keep_the_stored_kinds() {
    let go = make_temp_dir_named("xpl-outline-go-");
    write_file(&go, "go.mod", "module example.com/q\n\ngo 1.22\n");
    write_file(
        &go,
        "q.go",
        "package q\n\ntype Job struct {\n\tID string\n}\n\nvar Default = Job{}\n",
    );
    index_dir(&go);
    let result = xpl(&go, &["outline", "--under", "file:q.go"]);
    let out = &result.out;
    assert!(out.contains("sym:q.go#Job  struct  3-5"));
    assert!(out.contains("sym:q.go#Job.ID  field  4-4"));
    // a package-level variable is still a variable
    assert!(out.contains("sym:q.go#Default  variable"));
    assert!(is_match(
        lines(&xpl(&go, &["show", "sym:q.go#Job"]).out)[0],
        r"^sym:q\.go#Job \(struct\) q\.go:3-5 "
    ));
    let json = xpl_json(
        &go,
        &["outline", "--under", "file:q.go", "--kind", "struct"],
    );
    assert_eq!(
        find(&json.json["tree"], "sym:q.go#Job").expect("Job")["kind"],
        "class"
    );
    assert!(find(&json.json["tree"], "sym:q.go#Default").is_none());
    // the footer names the kind as typed, not the stored one
    let footer = xpl(&go, &["outline", "--under", "file:q.go", "--kind", "field"]);
    assert_eq!(
        *lines(&footer.out).last().expect("a line"),
        "--kind field: only symbols of these kinds, plus the dirs, files and parent symbols that contain them"
    );
}
