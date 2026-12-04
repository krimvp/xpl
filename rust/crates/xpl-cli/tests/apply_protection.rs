//! Port of `packages/cli/test/apply-protection.test.ts`.

mod common;

use std::sync::LazyLock;

use common::{
    apply_stdin, clone_dir, indexed_copy, invoke, is_match, patch_path, read_json, xpl,
    InvokeOptions,
};
use serde_json::{json, Value};

const EXPLAINER: &str = ".explainer/demo.explainer.json";
const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&indexed_copy("ts-jobrunner"));
    assert_eq!(
        xpl(&demo, &["new", "demo", "--title", "Job runner"]).code,
        0
    );
    assert_eq!(xpl(&demo, &["apply", "demo", &patch_path()]).code, 0);
    demo
});

/// The demo explainer after the user rewrote the summary of Runner.dispatch and curated view:overview.
static OWNED: LazyLock<String> = LazyLock::new(|| {
    let owned = clone_dir(&DEMO);
    let edit = apply_stdin(
        &owned,
        &json!({
            "nodes": [{ "id": DISPATCH, "summary": "Mine: the loop." }],
            "views": [{
                "id": "view:overview",
                "type": "graph",
                "include": ["grp:scheduling", "file:src/worker.ts", "file:src/metrics.ts", "file:src/bus.ts"],
            }],
        }),
        &["--actor", "user"],
    );
    assert_eq!(edit.code, 0, "{}", edit.out);
    let explainer = read_json(&owned, EXPLAINER);
    let overview = explainer["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "view:overview")
        .unwrap();
    assert_eq!(overview["provenance"]["userFields"], json!(["include"]));
    owned
});

/// `label: undefined` of the TypeScript patch: `JSON.stringify` leaves it out.
fn rewrite() -> Value {
    json!({
        "nodes": [{ "id": DISPATCH, "summary": "Claude's rewrite." }],
        "views": [{ "id": "view:overview", "type": "graph", "include": ["grp:scheduling", "file:src/worker.ts"] }],
    })
}

fn mixed() -> Value {
    json!({
        "nodes": [{ "id": DISPATCH, "summary": "Claude's rewrite.", "detail": "Claude's longer text." }],
        "concepts": [{ "id": "concept:new", "label": "New", "summary": "Something new." }],
    })
}

// ─── apply when everything is protected ─────────────────────────────────────────────────────────

#[test]
fn exits_1_and_names_the_protected_ids_and_what_to_do() {
    let dir = clone_dir(&OWNED);
    let before = read_json(&dir, EXPLAINER).to_string();
    let result = apply_stdin(&dir, &rewrite(), &[]);
    assert_eq!(result.code, 1);
    assert_eq!(result.err, "");
    let out = &result.out;
    assert!(out.contains(&format!(
        "nothing was applied to .explainer/demo.explainer.json (patch from stdin): everything this patch would change is owned by the user (skipped as protected): {DISPATCH}, view:overview"
    )), "{out}");
    // the individual warnings follow, then the advice
    assert!(out.contains(&format!(
        "summary of {DISPATCH} was edited by the user and is kept as it is"
    )));
    assert!(out.contains("include of view:overview was edited by the user and is kept as it is"));
    assert!(out.contains("what to do:"));
    assert!(out.contains("NEW view"));
    assert!(out.contains("`includeAdd`"));
    assert!(out.contains("ask the user"));
    assert!(!is_match(out, "(?m)^applied to"));
    assert_eq!(read_json(&dir, EXPLAINER).to_string(), before);
}

#[test]
fn json_ok_false_no_change_the_ids_and_an_error_string() {
    let result = apply_stdin(&clone_dir(&OWNED), &rewrite(), &["--json"]);
    let json: Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(result.code, 1);
    assert_eq!(json["ok"], false);
    assert_eq!(json["applied"], false);
    assert_eq!(json["changed"], json!([]));
    assert_eq!(json["protectedIds"], json!([DISPATCH, "view:overview"]));
    assert!(json["error"]
        .as_str()
        .unwrap()
        .contains("everything this patch would change is owned by the user"));
    let protected = json["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["code"] == "protected")
        .count();
    assert_eq!(protected, 2);
}

#[test]
fn dry_run_says_the_same() {
    let result = apply_stdin(&clone_dir(&OWNED), &rewrite(), &["--dry-run"]);
    assert_eq!(result.code, 1);
    assert!(result.out.contains("nothing was applied"));
}

#[test]
fn covers_removal_of_an_element_that_carries_user_fields_and_include_remove() {
    let remove = apply_stdin(&clone_dir(&OWNED), &json!({ "remove": [DISPATCH] }), &[]);
    assert_eq!(remove.code, 1);
    assert!(remove.out.contains(&format!(
        "{DISPATCH} has fields edited by the user (summary); an llm patch cannot remove it (skipped)"
    )));
    let include_remove = apply_stdin(
        &clone_dir(&OWNED),
        &json!({ "views": [{ "id": "view:overview", "type": "graph", "includeRemove": ["file:src/bus.ts"] }] }),
        &[],
    );
    assert_eq!(include_remove.code, 1);
    assert!(include_remove
        .out
        .contains("includeRemove of view:overview was skipped"));
    assert!(include_remove
        .out
        .contains("owned by the user (skipped as protected): view:overview"));
}

#[test]
fn an_actor_user_patch_is_not_refused() {
    let dir = clone_dir(&OWNED);
    let result = apply_stdin(&dir, &rewrite(), &["--actor", "user"]);
    assert_eq!(result.code, 0);
    assert!(result.out.contains("applied to"));
}

// ─── apply with some of the patch protected ─────────────────────────────────────────────────────

#[test]
fn stays_exit_0_and_ends_with_the_skipped_ids() {
    let dir = clone_dir(&OWNED);
    let result = apply_stdin(&dir, &mixed(), &[]);
    assert_eq!(result.code, 0);
    let lines: Vec<&str> = result.out.split('\n').collect();
    assert_eq!(
        lines[0],
        "applied to .explainer/demo.explainer.json (actor llm): 2 ids changed"
    );
    assert!(result.out.contains("issues (0 errors, 1 warning):"));
    // the last thing printed is the summary of what was left alone
    let last = lines[lines.len() - 1];
    assert!(is_match(
        last,
        r"^skipped as protected \(sym:src/runner\.ts#Runner\.dispatch\): "
    ));
    assert!(last.contains("not an error and not something to work around"));
    assert!(last.contains("includeAdd"));
    // and what was allowed did happen
    let explainer = read_json(&dir, EXPLAINER);
    let node = explainer["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == DISPATCH)
        .unwrap();
    assert_eq!(node["summary"], "Mine: the loop.");
    assert_eq!(node["detail"], "Claude's longer text.");
    assert!(explainer["concepts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == "concept:new"));
}

#[test]
fn json_lists_the_ids_too() {
    let result = apply_stdin(&clone_dir(&OWNED), &mixed(), &["--json"]);
    let json: Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(result.code, 0);
    assert_eq!(json["ok"], true);
    assert_eq!(json["applied"], true);
    assert_eq!(json["protectedIds"], json!([DISPATCH]));
}

#[test]
fn no_summary_line_when_nothing_was_protected_a_plain_no_op_is_still_exit_0() {
    let dir = clone_dir(&DEMO);
    let patch = json!({ "concepts": [{ "id": "concept:x", "label": "X" }] });
    let fine = apply_stdin(&dir, &patch, &[]);
    assert_eq!(fine.code, 0);
    assert!(!fine.out.contains("skipped as protected"));
    let noop = apply_stdin(&dir, &patch, &[]);
    assert_eq!(noop.code, 0);
    assert!(noop.out.contains("no changes"));
}

// ─── xpl apply --help ───────────────────────────────────────────────────────────────────────────

#[test]
fn says_how_a_patch_merges_and_points_at_the_skills_reference_not_at_the_source() {
    for argv in [["apply", "--help"], ["help", "apply"]] {
        let result = invoke(&argv, InvokeOptions::default());
        assert_eq!(result.code, 0);
        for text in [
            "Usage: xpl apply <explainer> <patch.json|-> [--actor llm|user] [--dry-run]",
            "merge by id",
            "Arrays and objects replace wholesale",
            "null clears an optional field",
            "protected",
            "reference/patch-format.md in the code-explainer skill",
            "Exit codes",
            "--dry-run",
        ] {
            assert!(result.out.contains(text), "{text}");
        }
        assert!(!result.out.contains("packages/core"));
        assert!(!result.out.contains("patch.ts"));
        // compact: the details are in patch-format.md
        assert!(result.out.split('\n').count() < 30);
    }
}
