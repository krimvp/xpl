//! Port of the `xpl resolve` tests of `packages/cli/test/status-resolve.test.ts`, and of the ones that mix
//! `status`, `apply` and `resolve`. The tests there that check `xpl status` alone are in `status_resolve.rs`.
//!
//! `xpl index` is not ported yet: the starting state is indexed by the TypeScript CLI.

mod common;

use std::sync::LazyLock;

use common::{
    apply_stdin, build_index, clone_dir, edit_file, indexed_copy, invoke, patch_path, read_file,
    read_json, xpl, xpl_json, InvokeOptions,
};
use serde_json::json;

const EXPLAINER: &str = ".explainer/demo.explainer.json";

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = indexed_copy("ts-jobrunner");
    assert_eq!(
        xpl(&demo, &["new", "demo", "--title", "Job runner"]).code,
        0
    );
    assert_eq!(xpl(&demo, &["apply", "demo", &patch_path()]).code, 0);
    demo
});

fn reindex(dir: &str) {
    let result = build_index(dir, &[]);
    assert_eq!(result.code, 0, "{}", result.err);
}

/// The skill's flow after the code changed: index, then resolve --write (status reads what that saved).
fn regenerate(dir: &str) {
    reindex(dir);
    let result = xpl(dir, &["resolve", "demo", "--write"]);
    assert_eq!(result.code, 0, "{}", result.err);
}

fn requeue_edit(text: &str) -> String {
    text.replacen(
        "await this.queue.requeue(",
        "await this.queue.requeueLater(",
        1,
    )
}

// ─── xpl status: drifted steps name their view ──────────────────────────────────────────────────

#[test]
fn status_and_resolve_print_dispatch_3_step_in_view_dispatch() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", requeue_edit);
    regenerate(&dir);
    for command in ["status", "resolve"] {
        let out = xpl(&dir, &[command, "demo"]).out;
        assert!(
            out.contains("  dispatch:3  (step in view:dispatch)"),
            "{command}: {out}"
        );
    }
    let json = xpl_json(&dir, &["resolve", "demo"]).json;
    let drifted = json["drifted"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["elementId"] == "dispatch:3")
        .unwrap();
    assert_eq!(drifted["view"], "view:dispatch");
}

// ─── a renamed symbol: Runner.dispatch becomes Runner.run ───────────────────────────────────────

static RENAMED: LazyLock<String> = LazyLock::new(|| {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", |text| {
        text.replacen("async dispatch(", "async run(", 1)
    });
    regenerate(&dir);
    dir
});

#[test]
fn resolve_validate_and_status_all_suggest_runner_run_as_an_id_and_as_anchor_fields() {
    let dir = clone_dir(&RENAMED);
    let both =
        r#"sym:src/runner.ts#Runner.run (anchor: file: "src/runner.ts", symbol: "Runner.run""#;
    // the anchor of the overlay is a whole symbol: found by its size
    let resolve = xpl(&dir, &["resolve", "demo"]);
    assert!(
        resolve.out.contains(&format!("Did you mean: {both})")),
        "{}",
        resolve.out
    );
    // the anchors that were spans: found by their text, with the offsets they have in Runner.run
    assert!(resolve.out.contains(&format!(
        "the anchored lines now sit in {both}, span: {{from: 34, to: 36}})"
    )));
    let validate = xpl(&dir, &["validate", "demo"]);
    assert_eq!(validate.code, 1);
    assert!(validate.out.contains(both));
    // the ids that pointed at the old symbol (participants, step ends, the overlay) get the id form
    let status = xpl(&dir, &["status", "demo"]);
    assert!(status.out.contains("broken references"));
    assert!(status
        .out
        .contains("Did you mean: sym:src/runner.ts#Runner.run?"));
    assert!(status.out.contains(both));
    // and it is the first candidate everywhere
    let json = xpl_json(&dir, &["status", "demo"]).json;
    for issue in json["broken"].as_array().unwrap() {
        assert!(
            issue["message"].as_str().unwrap().contains("Runner.run"),
            "{}",
            issue["path"]
        );
    }
}

#[test]
fn the_patch_that_follows_the_rename_is_accepted_and_the_same_patch_with_the_old_name_is_not() {
    let stale = apply_stdin(
        &clone_dir(&RENAMED),
        &json!({
            "concepts": [{
                "id": "concept:retry-policy",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "await this.queue.requeue(", "role": "call-site" }],
            }],
        }),
        &[],
    );
    assert_eq!(stale.code, 1);
    assert!(stale
        .out
        .contains(r#"symbol "Runner.dispatch" not found in src/runner.ts"#));
    assert!(stale
        .out
        .contains("Did you mean: sym:src/runner.ts#Runner.run (anchor: file:"));
    let fixed = apply_stdin(
        &clone_dir(&RENAMED),
        &json!({
            "concepts": [{
                "id": "concept:retry-policy",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.run", "find": "await this.queue.requeue(", "role": "call-site" }],
                // the concept was touched, so the ids it holds must be right too
                "related": ["sym:src/runner.ts#Runner.run", "file:src/queue.ts"],
            }],
        }),
        &[],
    );
    assert_eq!(fixed.code, 0, "{}", fixed.out);
}

// ─── xpl resolve --write on a stale index ───────────────────────────────────────────────────────

/// The demo, with a tree that changed after the index was built. No test runs in it: a command that writes
/// holds a lock in it while it runs, and a copy made then would hold the lock too.
static STALE: LazyLock<String> = LazyLock::new(|| {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", |text| {
        format!("// a header line\n{text}")
    });
    dir
});

/// A copy of [`STALE`] of its own for each test (the TypeScript runs them one after the other in one).
fn stale() -> String {
    clone_dir(&STALE)
}

#[test]
fn refuses_says_to_run_xpl_index_first_and_writes_nothing() {
    let dir = stale();
    let before = read_file(&dir, EXPLAINER);
    let result = xpl(&dir, &["resolve", "demo", "--write"]);
    assert_eq!(result.code, 1);
    assert_eq!(result.out, "");
    for text in [
        "error: refusing to write .explainer/demo.explainer.json",
        "does not match the working tree",
        "1 changed (src/runner.ts)",
        "run `xpl index` first, then `xpl resolve demo --write` again",
        "--allow-stale",
    ] {
        assert!(result.err.contains(text), "{text}: {}", result.err);
    }
    assert_eq!(read_file(&dir, EXPLAINER), before);
}

#[test]
fn json_the_error_and_the_stale_head() {
    let result = invoke(
        &["resolve", "demo", "--write", "--json"],
        InvokeOptions {
            cwd: Some(stale()),
            ..InvokeOptions::default()
        },
    );
    let json: serde_json::Value = serde_json::from_str(&result.out).expect("JSON");
    assert_eq!(result.code, 1);
    assert_eq!(json["ok"], false);
    assert!(json["error"]
        .as_str()
        .is_some_and(|text| text.contains("run `xpl index` first")));
    assert!(json["stale"]
        .as_str()
        .is_some_and(|text| text.contains("does not match the working tree")));
}

#[test]
fn a_report_without_write_still_works_with_the_usual_warning() {
    let result = xpl(&stale(), &["resolve", "demo"]);
    assert_eq!(result.code, 0);
    assert!(result.out.contains("not written: pass --write"));
    assert!(result.err.contains("warning: index"));
    assert!(result.err.contains("does not match the working tree"));
}

#[test]
fn allow_stale_writes_anyway_and_still_warns() {
    let copy = stale();
    let result = xpl(&copy, &["resolve", "demo", "--write", "--allow-stale"]);
    assert_eq!(result.code, 0, "{}", result.err);
    assert!(result
        .out
        .contains("written: .explainer/demo.explainer.json"));
    assert!(result.err.contains("does not match the working tree"));
}

#[test]
fn after_xpl_index_the_write_goes_through_with_no_warning() {
    let copy = stale();
    reindex(&copy);
    let result = xpl(&copy, &["resolve", "demo", "--write"]);
    assert_eq!(result.code, 0, "{}", result.err);
    assert!(result
        .out
        .contains("written: .explainer/demo.explainer.json"));
    assert_eq!(result.err, "");
    let explainer = read_json(&copy, EXPLAINER);
    let index_path = explainer["index"]["path"].as_str().expect("an index path");
    assert_eq!(
        explainer["index"]["commit"],
        read_json(&copy, index_path)["commit"]
    );
}

#[test]
fn xpl_skip_stale_check_1_skips_the_check_and_so_the_refusal() {
    let copy = stale();
    let result = invoke(
        &["resolve", "demo", "--write"],
        InvokeOptions {
            cwd: Some(copy),
            env: vec![("XPL_SKIP_STALE_CHECK".into(), Some("1".into()))],
            ..InvokeOptions::default()
        },
    );
    assert_eq!(result.code, 0, "{}", result.err);
}

#[test]
fn xpl_resolve_help_documents_the_refusal_and_the_override() {
    let result = invoke(&["resolve", "--help"], InvokeOptions::default());
    assert!(result.out.contains("--allow-stale"));
    assert!(result.out.contains("refuses (exit 1)"));
}
