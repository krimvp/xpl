//! Port of the tests of `packages/cli/test/change.test.ts` that are about `xpl change` ("parses ranges and prints
//! line lists", "xpl change", "xpl change --worktree", and the first test of "changed files the index leaves
//! out"). The git parsing tests are in `git.rs`, the `show --at base` ones in `show_at_base.rs`; the tests of
//! `apply`, `anchors`, `validate`, `bundle`, `draft` and the server come with those commands.
//!
//! `xpl new`, `resolve`, `validate` and `draft` are not ported yet: they run in the TypeScript CLI
//! (`common::xpl_ts`) where a test needs them.

mod common;

use std::sync::LazyLock;

use common::{
    clone_dir, git, invoke, make_temp_dir_named, read_json, write_file, xpl, xpl_json, xpl_ts,
};
use serde_json::{json, Value};
use xpl_cli::commands::change::{lines_list, parse_range, ParsedRange};

const APP_V1: &str = "class App:
    def __init__(self, name):
        self.name = name

    def __call__(self, scope):
        return self.handle(scope)

    def handle(self, scope):
        return \"old\"


def make_app():
    return App(\"demo\")
";

const APP_V2: &str = "import os


class App:
    def __init__(self, name):
        self.name = name

    def __call__(self, scope):
        return self.handle(scope)

    def handle(self, scope):
        if scope:
            return helper(scope)
        return \"new\"


def helper(scope):
    return os.fspath(scope)


def make_app():
    return App(\"demo\")
";

const SERVER: &str = "from app import App, make_app


def serve():
    app = make_app()
    return app({})


def build():
    return App(\"x\")
";

const TEST_V1: &str = "from app import App


def test_app():
    assert App(\"t\")({}) == \"old\"
";

const TEST_V2: &str = "from app import App, helper


def test_app():
    assert App(\"t\")({}) == \"new\"


def test_helper():
    assert helper(\"p\") == \"p\"
";

fn ok(result: common::Invocation) -> common::Invocation {
    assert_eq!(result.code, 0, "{}\n{}", result.err, result.out);
    result
}

/// A git repo: commit 1 (base), commit 2 (head: app.py edited, old.py deleted, util.py renamed to tools.py,
/// new.py added).
fn make_repo() -> String {
    let dir = make_temp_dir_named("xpl-change-");
    write_file(&dir, "app.py", APP_V1);
    write_file(&dir, "server.py", SERVER);
    write_file(&dir, "old.py", "def gone():\n    return 1\n");
    write_file(
        &dir,
        "util.py",
        "def tool():\n    return 'tool'\n\n\ndef other():\n    return 2\n",
    );
    write_file(&dir, "tests/test_app.py", TEST_V1);
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    write_file(&dir, "app.py", APP_V2);
    write_file(&dir, "tests/test_app.py", TEST_V2);
    std::fs::remove_file(format!("{dir}/old.py")).unwrap();
    std::fs::rename(format!("{dir}/util.py"), format!("{dir}/tools.py")).unwrap();
    write_file(&dir, "new.py", "def fresh():\n    return 3\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    ok(xpl(&dir, &["index", "--precise", "off"]));
    ok(xpl_ts(&dir, &["new", "demo"]));
    dir
}

/// `beforeAll`: the repository, its base and its head.
static REPO: LazyLock<(String, String, String)> = LazyLock::new(|| {
    let repo = make_repo();
    let base = git(&repo, &["rev-parse", "HEAD~1"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    (repo, base, head)
});

fn repo() -> &'static str {
    &REPO.0
}
fn base() -> &'static str {
    &REPO.1
}
fn head() -> &'static str {
    &REPO.2
}

const GUIDE: &str = ".explainer/demo.explainer.json";

fn ids(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect()
}

// ─── git parsing ────────────────────────────────────────────────────────────────────────────────

#[test]
fn parses_ranges_and_prints_line_lists() {
    let range = |base: &str, head: Option<&str>, merge_base: bool| ParsedRange {
        base: base.to_string(),
        head: head.map(str::to_string),
        merge_base,
    };
    assert_eq!(
        parse_range("main..HEAD").unwrap(),
        range("main", Some("HEAD"), false)
    );
    assert_eq!(
        parse_range("main...topic").unwrap(),
        range("main", Some("topic"), true)
    );
    assert_eq!(parse_range("abc^").unwrap(), range("abc^", None, false));
    assert_eq!(parse_range("abc..").unwrap(), range("abc", None, false));
    assert!(parse_range("..HEAD")
        .unwrap_err()
        .message
        .contains("<base>..<head>"));
    assert_eq!(lines_list(&[5, 3, 4, 9, 11, 10]), "3-5, 9-11");
}

// ─── xpl change ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn counts_a_test_that_calls_a_caller_of_the_changed_code_and_labels_a_changed_test_apart() {
    let dir = make_temp_dir_named("xpl-change-integration-");
    write_file(
        &dir,
        "src/engine.py",
        "def normalize(value):\n    return value\n\n\ndef trim(value):\n    return value\n",
    );
    write_file(
        &dir,
        "src/service.py",
        "from engine import normalize\n\ndef handle(request):\n    return normalize(request['value'])\n",
    );
    write_file(
        &dir,
        "tests/test_service.py",
        "from service import handle\n\ndef test_request():\n    assert handle({'value': 'old'}) == 'old'\n",
    );
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    write_file(
        &dir,
        "src/engine.py",
        "def normalize(value):\n    return value.upper()\n\n\ndef trim(value):\n    return value.strip()\n",
    );
    write_file(
        &dir,
        "tests/test_service.py",
        "from service import handle\n\ndef test_request():\n    assert handle({'value': 'new'}) == 'NEW'\n",
    );
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    assert_eq!(xpl(&dir, &["index", "--precise", "off"]).code, 0);
    assert_eq!(xpl_ts(&dir, &["new", "demo"]).code, 0);

    let change = xpl(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    assert_eq!(change.code, 0);
    // the test calls handle, which calls normalize: one call between them, as for the call paths of callers
    assert!(change.out.contains(
        "    tests (1):\n      sym:tests/test_service.py#test_request  (changed, through sym:src/service.py#handle)"
    ));
    assert!(change
        .out
        .contains("No indexed test reference found for 1 changed symbol: sym:src/engine.py#trim"));
    assert!(change
        .out
        .contains("test files the change touches (1):\n  tests/test_service.py"));
    let structured = xpl_json(&dir, &["change", "demo"]).json;
    assert_eq!(
        structured["analysis"]["untested"],
        json!(["sym:src/engine.py#trim"])
    );
    let test_file = structured["analysis"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["test"] == true)
        .unwrap();
    assert_eq!(test_file["path"], "tests/test_service.py");
    assert_eq!(
        ids(&structured["analysis"]["testSymbols"]),
        vec!["sym:tests/test_service.py#test_request"]
    );

    let help = invoke(&["change", "--help"], Default::default());
    assert!(help
        .out
        .contains("A missing test reference does not mean the behavior has no test"));

    let drafted = xpl_ts(&dir, &["draft", "change", "demo", "--json"]);
    assert_eq!(drafted.code, 0);
    let patch = &serde_json::from_str::<Value>(&drafted.out).unwrap()["patch"];
    let tour = &patch["tours"][0];
    let test_step = tour["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| {
            step["note"]
                .as_str()
                .is_some_and(|note| note.contains("indexed test"))
        })
        .unwrap();
    let note = test_step["note"].as_str().unwrap();
    assert!(note.contains("No indexed test reference found for `trim`"));
    assert!(note.contains("check whether tests of other code exercise these symbols"));
    assert!(note.contains("whether the new branches are tested"));
    assert!(tour["summary"]
        .as_str()
        .unwrap()
        .contains("no indexed test reference found for 1 changed symbol"));
}

#[test]
fn records_the_change_with_full_shas_statuses_and_hunks_and_prints_the_analysis() {
    let dir = clone_dir(repo());
    let r = xpl(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    assert_eq!(r.err, "");
    assert_eq!(r.code, 0);
    let guide = read_json(&dir, GUIDE);
    let change = &guide["change"];
    assert_eq!(change["base"], base());
    assert_eq!(change["head"], head());
    assert_eq!(
        change["files"],
        json!([
            {
                "path": "app.py",
                "status": "modified",
                "hunks": [
                    { "oldStart": 0, "oldLines": 0, "newStart": 1, "newLines": 3 },
                    { "oldStart": 9, "oldLines": 1, "newStart": 12, "newLines": 7 },
                ],
            },
            {
                "path": "new.py",
                "status": "added",
                "hunks": [{ "oldStart": 0, "oldLines": 0, "newStart": 1, "newLines": 2 }],
            },
            {
                "path": "old.py",
                "status": "deleted",
                "hunks": [{ "oldStart": 1, "oldLines": 2, "newStart": 0, "newLines": 0 }],
            },
            {
                "path": "tests/test_app.py",
                "status": "modified",
                "hunks": [
                    { "oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1 },
                    { "oldStart": 5, "oldLines": 1, "newStart": 5, "newLines": 5 },
                ],
            },
            { "path": "tools.py", "status": "renamed", "oldPath": "util.py", "hunks": [] },
        ])
    );
    // the change sits next to the index binding in the file
    let keys: Vec<&String> = guide.as_object().unwrap().keys().take(5).collect();
    assert_eq!(keys, vec!["schema", "title", "repo", "index", "change"]);
    let out = &r.out;
    assert!(out.contains(&format!(
        "change demo: {}..{} (5 files",
        &base()[..7],
        &head()[..7]
    )));
    assert!(out.contains("M  app.py"));
    assert!(out.contains("R  tools.py <- util.py"));
    assert!(out.contains("sym:app.py#helper  (function, lines 17-18)  changed"));
    assert!(out.contains("sym:app.py#App.handle  (method, lines 11-14)  changed at 12-14"));
    assert!(out.contains("sym:tests/test_app.py#test_app  (changed, builds its class; a guess)"));
    assert!(out.contains("No indexed test reference found for 1 changed symbol: sym:new.py#fresh"));
    assert!(
        out.contains("changed lines outside any symbol (imports, module-level code):\n  app.py: 1")
    );
    assert!(out.contains(
        "app.py#App.__call__ --[9, heuristic]--> app.py#App.handle --[13, heuristic]--> app.py#helper"
    ));
    assert!(out.contains(
        "dynamic callbacks, runtime middleware wiring and instance guesses are not followed"
    ));
    assert!(out.contains(
        "Not checked:\n  1 removed file was not analyzed: the index holds the code after the change only.\n    old.py"
    ));
}

#[test]
fn json_gives_the_record_and_the_analysis_callers_tests_callers_via_instance() {
    let dir = clone_dir(repo());
    let range = format!("{}..{}", base(), head());
    let result = xpl_json(&dir, &["change", "demo", &range]);
    let json = &result.json;
    assert_eq!(result.code, 0);
    assert_eq!(json["written"], true);
    assert!(json["omissions"].as_array().unwrap().contains(&json!(
        "1 removed file was not analyzed: the index holds the code after the change only."
    )));
    let symbols = json["analysis"]["symbols"].as_array().unwrap();
    let find = |id: &str| symbols.iter().find(|s| s["id"] == id).unwrap();
    let helper = find("sym:app.py#helper");
    assert_eq!(ids(&helper["callers"]), vec!["sym:app.py#App.handle"]);
    assert_eq!(helper["callers"][0]["changed"], "changed");
    assert_eq!(
        ids(&helper["tests"]),
        vec!["sym:tests/test_app.py#test_helper"]
    );
    let test_symbols: Vec<(&str, &str)> = json["analysis"]["testSymbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        test_symbols,
        vec![
            ("sym:tests/test_app.py#test_app", "changed"),
            ("sym:tests/test_app.py#test_helper", "changed"),
        ]
    );
    // handle is reached through the instance: the code that builds App is a guess, test files that build it count
    let handle = find("sym:app.py#App.handle");
    assert_eq!(ids(&handle["callers"]), vec!["sym:app.py#App.__call__"]);
    let pairs = |list: &Value| -> Vec<(String, String)> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap().to_string(),
                    c["via"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    assert_eq!(
        pairs(&handle["viaInstance"]),
        vec![
            ("sym:app.py#make_app".to_string(), "instance".to_string()),
            ("sym:server.py#build".to_string(), "instance".to_string()),
        ]
    );
    assert_eq!(
        pairs(&handle["tests"]),
        vec![(
            "sym:tests/test_app.py#test_app".to_string(),
            "instance".to_string()
        )]
    );
}

#[test]
fn without_a_range_re_prints_the_recorded_change_the_same_range_twice_writes_nothing() {
    let dir = clone_dir(repo());
    let none = xpl(&dir, &["change", "demo"]);
    assert_eq!(none.code, 1);
    assert!(none.err.contains("has no change recorded yet"));
    assert_eq!(xpl(&dir, &["change", "demo", "HEAD~1"]).code, 0); // head: the index commit
    let again = xpl(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    assert!(again
        .out
        .contains("unchanged: .explainer/demo.explainer.json already records this change"));
    let shown = xpl(&dir, &["change", "demo"]);
    assert_eq!(shown.code, 0);
    assert!(shown
        .out
        .contains("recorded in .explainer/demo.explainer.json"));
    assert!(shown.out.contains("sym:app.py#helper"));
    let shown_json = xpl_json(&dir, &["change", "demo"]);
    assert!(shown_json.json["omissions"]
        .as_array()
        .unwrap()
        .contains(&json!(
            "1 removed file was not analyzed: the index holds the code after the change only."
        )));
}

#[test]
fn with_one_guide_takes_the_range_as_the_only_argument_and_records_the_change_in_that_guide() {
    let dir = clone_dir(repo());
    let none = xpl(&dir, &["change"]);
    assert!(none.err.contains("using demo"));
    assert!(none.err.contains("has no change recorded yet"));
    let recorded = xpl(&dir, &["change", "HEAD~1..HEAD"]);
    assert_eq!(recorded.code, 0, "{}", recorded.err);
    assert!(recorded.err.contains("using demo"));
    assert_eq!(read_json(&dir, GUIDE)["change"]["head"], head());
    // a lone argument that names a guide is the guide, not a revision
    assert!(xpl(&dir, &["change", "demo"])
        .out
        .contains("recorded in .explainer/demo.explainer.json"));
    assert_eq!(xpl_ts(&dir, &["new", "other"]).code, 0);
    let several = xpl(&dir, &["change", "HEAD~1..HEAD"]);
    assert_eq!(several.code, 2);
    assert!(several.err.contains("demo, other"));
}

#[test]
fn marks_omissions_from_a_reused_index_as_observations_about_that_index() {
    let dir = clone_dir(repo());
    assert_eq!(xpl(&dir, &["change", "demo", "HEAD~1..HEAD"]).code, 0);
    let mut ex = read_json(&dir, GUIDE);
    ex["change"]["head"] = json!(base());
    write_file(&dir, GUIDE, &ex.to_string());
    let shown = xpl_json(&dir, &["change", "demo"]);
    assert_eq!(shown.code, 0);
    assert_eq!(
        shown.json["omissions"][0],
        format!(
            "The index is of commit {}, not of the change's last commit {}: what it says about the changed code may be out of date.",
            &head()[..7],
            &base()[..7]
        )
    );
}

#[test]
fn refuses_a_head_that_is_not_the_index_commit_unknown_revisions_and_empty_ranges() {
    let dir = clone_dir(repo());
    let wrong_head = xpl(&dir, &["change", "demo", "HEAD~1..HEAD~1"]);
    assert_eq!(wrong_head.code, 1);
    assert!(wrong_head
        .err
        .contains("is not the commit the index was built from"));
    assert!(wrong_head.err.contains("run `xpl index`"));
    let unknown = xpl(&dir, &["change", "demo", "nope..HEAD"]);
    assert_eq!(unknown.code, 1);
    assert!(unknown
        .err
        .contains("\"nope\" is not a commit of this repository"));
    let same = xpl(&dir, &["change", "demo", "HEAD..HEAD"]);
    assert!(same.err.contains("there is no change"));
    let usage = xpl(&dir, &["change", "demo", "..HEAD"]);
    assert_eq!(usage.code, 2);
    assert!(read_json(&dir, GUIDE).get("change").is_none());
}

#[test]
fn works_for_a_root_below_the_git_top_level_its_index_is_named_wt_head_is_head_when_nothing_changed(
) {
    let top = make_temp_dir_named("xpl-change-sub-");
    write_file(&top, "README.md", "top\n");
    write_file(&top, "pkg/app.py", APP_V1);
    git(&top, &["init", "-q", "-b", "main"]);
    git(&top, &["add", "-A"]);
    git(&top, &["commit", "-q", "-m", "base"]);
    write_file(&top, "pkg/app.py", APP_V2);
    git(&top, &["commit", "-qam", "head"]);
    let pkg = format!("{top}/pkg");
    assert_eq!(xpl(&pkg, &["index", "--precise", "off"]).code, 0);
    assert_eq!(xpl_ts(&pkg, &["new", "demo"]).code, 0);
    let r = xpl_json(&pkg, &["change", "demo", "HEAD~1..HEAD"]);
    assert_eq!(r.code, 0);
    let paths: Vec<&str> = r.json["change"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["app.py"]); // relative to the root
    let shown = xpl(&pkg, &["show", "--at", "base", "app.py", "--lines", "9-9"]);
    assert!(shown.out.contains("9 8│-        return \"old\""));
    assert!(xpl_ts(&pkg, &["validate", "demo"])
        .out
        .contains("no errors, no warnings"));
}

#[test]
fn needs_git_a_plain_directory_gets_a_clear_error() {
    let dir = clone_dir(repo());
    std::fs::remove_dir_all(format!("{dir}/.git")).unwrap();
    let r = xpl(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("xpl change needs git"));
}

// ─── xpl change --worktree ──────────────────────────────────────────────────────────────────────

#[test]
fn records_the_change_from_a_commit_to_the_working_tree_edits_deletions_and_untracked_files_the_index_holds(
) {
    let dir = clone_dir(repo());
    write_file(
        &dir,
        "server.py",
        &SERVER.replace("    return app({})\n", "    return app({'a': 1})\n"),
    );
    std::fs::remove_file(format!("{dir}/new.py")).unwrap();
    write_file(
        &dir,
        "extra.py",
        "def more():\n    return 4\n\n\ndef most():\n    return 5\n",
    );
    write_file(&dir, "notes.bin", "\0\0\0"); // untracked, but not in the index
    assert_eq!(xpl(&dir, &["index", "--precise", "off"]).code, 0);
    let index_commit = read_json(&dir, GUIDE)["index"]["commit"].clone();
    let r = xpl_json(&dir, &["change", "demo", "HEAD", "--worktree"]);
    assert_eq!(r.err, "");
    assert_eq!(r.code, 0);
    let change = read_json(&dir, GUIDE)["change"].clone();
    assert_eq!(change, r.json["change"]);
    assert_eq!(change["base"], head());
    assert_eq!(change["worktree"], true);
    let change_head = change["head"].as_str().unwrap();
    assert!(common::is_match(change_head, r"^wt-[0-9a-f]{10}$"));
    assert_ne!(change["head"], index_commit); // the guide was on the index of the clean tree
    assert_eq!(
        change["files"],
        json!([
            {
                "path": "extra.py",
                "status": "added",
                "hunks": [{ "oldStart": 0, "oldLines": 0, "newStart": 1, "newLines": 6 }],
            },
            {
                "path": "new.py",
                "status": "deleted",
                "hunks": [{ "oldStart": 1, "oldLines": 2, "newStart": 0, "newLines": 0 }],
            },
            {
                "path": "server.py",
                "status": "modified",
                "hunks": [{ "oldStart": 6, "oldLines": 1, "newStart": 6, "newLines": 1 }],
            },
        ])
    );
    assert_eq!(xpl_ts(&dir, &["resolve", "demo", "--write"]).code, 0);
    let shown = xpl(&dir, &["change", "demo"]);
    assert_eq!(
        shown.out.split('\n').next().unwrap(),
        format!(
            "change demo: {}..working tree (3 files, +7 -3), index {change_head}",
            &head()[..7]
        )
    );
    assert_eq!(shown.err, "");
}

#[test]
fn a_clean_tree_at_a_later_commit_records_two_commits_no_difference_at_all_is_no_change() {
    let dir = clone_dir(repo());
    let r = xpl_json(&dir, &["change", "demo", "HEAD~1", "--worktree"]);
    assert_eq!(r.code, 0);
    assert_eq!(r.json["change"]["head"], head());
    assert!(r.json["change"].get("worktree").is_none());
    let none = xpl(&dir, &["change", "demo", "HEAD", "--worktree"]);
    assert_eq!(none.code, 1);
    assert!(none.err.contains(&format!(
        "the working tree is the code of {}: there is no change",
        &head()[..7]
    )));
}

#[test]
fn refuses_an_index_that_does_not_match_the_working_tree_and_a_range_with_a_head() {
    let dir = clone_dir(repo());
    write_file(&dir, "extra.py", "def more():\n    return 4\n");
    let stale = xpl(&dir, &["change", "demo", "HEAD", "--worktree"]);
    assert_eq!(stale.code, 1);
    assert!(stale.err.contains("does not match the working tree"));
    assert!(stale.err.contains("run `xpl index`"));
    let range = xpl(&dir, &["change", "demo", "HEAD~1..HEAD", "--worktree"]);
    assert_eq!(range.code, 2);
    assert!(read_json(&dir, GUIDE).get("change").is_none());
}

// ─── changed files the index leaves out ─────────────────────────────────────────────────────────

#[test]
fn xpl_change_records_why_and_says_it_per_reason_with_the_files() {
    // over the 1 MB limit of `xpl index`, as the showcase pages of xpl's own site are
    let big_v1 = "<p>one</p>\n".repeat(100_000);
    let big_v2 = "<p>two</p>\n".repeat(100_000);
    let dir = make_temp_dir_named("xpl-change-excluded-");
    write_file(&dir, "app.py", APP_V1);
    write_file(&dir, "site/page.html", &big_v1);
    write_file(&dir, "site/old.html", &big_v1);
    write_file(&dir, "yarn.lock", "a@1\n");
    write_file(&dir, "gone.py", "def gone():\n    return 1\n");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    write_file(&dir, "app.py", APP_V2);
    write_file(&dir, "site/page.html", &big_v2);
    write_file(&dir, "yarn.lock", "a@2\n");
    std::fs::remove_file(format!("{dir}/site/old.html")).unwrap();
    std::fs::remove_file(format!("{dir}/gone.py")).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    ok(xpl(&dir, &["index", "--precise", "off"]));
    ok(xpl_ts(&dir, &["new", "demo"]));
    ok(xpl(&dir, &["change", "demo", "HEAD~1..HEAD"]));

    let ex = read_json(&dir, GUIDE);
    let files: Vec<(String, String, Value)> = ex["change"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_string(),
                f["status"].as_str().unwrap().to_string(),
                f.get("excluded").cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    let row = |path: &str, status: &str, excluded: Value| {
        (path.to_string(), status.to_string(), excluded)
    };
    assert_eq!(
        files,
        vec![
            row("app.py", "modified", Value::Null),
            row("gone.py", "deleted", Value::Null),
            row("site/old.html", "deleted", json!("oversized")),
            row("site/page.html", "modified", json!("oversized")),
            row("yarn.lock", "modified", json!("lockfile")),
        ]
    );
    let r = xpl(&dir, &["change", "demo"]);
    let from = r.out.find("Not checked:").unwrap();
    assert_eq!(
        &r.out[from..],
        [
            "Not checked:",
            "  1 file listing pinned dependency versions (lockfiles) was not analyzed.",
            "    yarn.lock",
            "  1 file over the 1 MB size limit was not analyzed.",
            "    site/page.html",
            "  2 removed files were not analyzed: the index holds the code after the change only.",
            "    gone.py",
            "    site/old.html",
            "  python report: calls, imports, inheritance, type references, reads, writes partial; 1 of 1 changed paths in its scope analyzed. Reported limit: References matched by name are hints; some can be missing.",
            "  python report: implementations unsupported; 0 of 1 changed paths in its scope analyzed. Reported limit: No references are found in these files.",
        ]
        .join("\n")
    );
    let json = xpl_json(&dir, &["change", "demo"]);
    assert_eq!(
        json.json["omissions"].as_array().unwrap()[..3],
        [
            json!("1 file listing pinned dependency versions (lockfiles) was not analyzed."),
            json!("1 file over the 1 MB size limit was not analyzed."),
            json!("2 removed files were not analyzed: the index holds the code after the change only."),
        ]
    );
}
