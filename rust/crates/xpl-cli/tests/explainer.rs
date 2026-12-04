//! Port of `packages/cli/test/explainer.test.ts`: `xpl new`, `apply`, `validate`, `resolve` and `status` on the
//! TS fixture.
//!
//! `xpl index` and `xpl bundle` are not ported yet: they run in the TypeScript CLI.

mod common;

use std::sync::LazyLock;

use common::{
    build_index, clone_dir, edit_file, indexed_copy, invoke, is_match, make_temp_dir, patch_path,
    read_file, read_json, write_file, xpl, xpl_json, xpl_ts, InvokeOptions,
};
use serde_json::{json, Value};

const EXPLAINER: &str = ".explainer/demo.explainer.json";

static INDEXED: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

/// An explainer with the handoff example applied.
static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&INDEXED);
    assert_eq!(
        xpl(&demo, &["new", "demo", "--title", "Job runner"]).code,
        0
    );
    let applied = xpl(&demo, &["apply", "demo", &patch_path()]);
    assert_eq!(applied.err, "");
    assert_eq!(applied.code, 0);
    demo
});

fn reindex(dir: &str) {
    let result = build_index(dir, &[]);
    assert_eq!(result.code, 0, "{}", result.err);
}

fn stdin(dir: &str, argv: &[&str], patch: &Value) -> common::Invocation {
    invoke(
        argv,
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(patch.to_string()),
            ..InvokeOptions::default()
        },
    )
}

fn find<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap()
}

/// `expect(actual).toMatchObject(expected)`.
fn assert_matches(actual: &Value, expected: &Value) {
    match (actual, expected) {
        (Value::Object(found), Value::Object(wanted)) => {
            for (key, value) in wanted {
                assert_matches(
                    found
                        .get(key)
                        .unwrap_or_else(|| panic!("no {key} in {actual}")),
                    value,
                );
            }
        }
        (Value::Array(found), Value::Array(wanted)) => {
            assert_eq!(found.len(), wanted.len(), "{actual}");
            for (found, wanted) in found.iter().zip(wanted) {
                assert_matches(found, wanted);
            }
        }
        _ => assert_eq!(actual, expected),
    }
}

fn requeue_edit(text: &str) -> String {
    text.replacen(
        "await this.queue.requeue(",
        "await this.queue.requeueLater(",
        1,
    )
}

// ─── xpl new ────────────────────────────────────────────────────────────────────────────────────

#[test]
fn creates_an_empty_explainer_bound_to_the_index() {
    let dir = clone_dir(&INDEXED);
    let result = xpl(&dir, &["new", "job-runner"]);
    assert_eq!(result.code, 0);
    assert!(result
        .out
        .contains("created .explainer/job-runner.explainer.json"));
    assert!(result.out.contains("title \"Job runner\""));
    assert!(result
        .out
        .contains("next: `xpl draft path|repo|map|data|... job-runner -o <file>`"));
    let explainer = read_json(&dir, ".explainer/job-runner.explainer.json");
    assert_matches(
        &explainer,
        &json!({
            "schema": "code-explainer@0",
            "title": "Job runner",
            "nodes": [],
            "edges": [],
            "concepts": [],
            "views": [],
            "tours": [],
        }),
    );
    assert!(is_match(
        explainer["index"]["path"].as_str().unwrap(),
        r"^\.explainer/index-wt-[0-9a-f]{10}\.json$"
    ));
    assert_eq!(explainer["index"]["commit"], explainer["repo"]["commit"]);
}

#[test]
fn title_sets_the_title_json_describes_the_file() {
    let dir = clone_dir(&INDEXED);
    let result = xpl_json(&dir, &["new", "second", "--title", "How retries work"]);
    assert_eq!(result.code, 0);
    assert_matches(
        &result.json,
        &json!({ "path": ".explainer/second.explainer.json", "name": "second", "title": "How retries work" }),
    );
    assert_eq!(
        read_json(&dir, ".explainer/second.explainer.json")["title"],
        "How retries work"
    );
}

#[test]
fn refuses_to_overwrite_an_existing_explainer() {
    let dir = clone_dir(&DEMO);
    let before = read_file(&dir, EXPLAINER);
    let result = xpl(&dir, &["new", "demo"]);
    assert_eq!(result.code, 1);
    assert!(result.err.contains("already exists"));
    assert!(result.err.contains("not overwriting"));
    assert_eq!(read_file(&dir, EXPLAINER), before);
    // the .explainer.json spelling is the same name
    assert_eq!(xpl(&dir, &["new", "demo.explainer.json"]).code, 1);
}

#[test]
fn rejects_names_that_are_not_file_name_safe() {
    let dir = clone_dir(&INDEXED);
    for name in ["../evil", "a/b", ".hidden", "sp ace"] {
        let result = xpl(&dir, &["new", name]);
        assert_eq!(result.code, 2, "{name}");
        assert!(result.err.contains("invalid guide name"));
    }
}

#[test]
fn needs_an_index_and_says_how_to_build_one() {
    let result = xpl(&make_temp_dir(), &["new", "x"]);
    assert_eq!(result.code, 1);
    assert!(result.err.contains("xpl index"));
}

// ─── xpl apply ──────────────────────────────────────────────────────────────────────────────────

#[test]
fn applies_the_handoff_example_appendix_b_and_validate_is_clean() {
    let dir = clone_dir(&INDEXED);
    xpl(&dir, &["new", "demo"]);
    let applied = xpl(&dir, &["apply", "demo", &patch_path()]);
    assert_eq!(applied.code, 0);
    assert_eq!(applied.err, "");
    assert!(applied
        .out
        .contains("applied to .explainer/demo.explainer.json (actor llm): 8 ids changed"));
    for id in [
        "grp:scheduling",
        "sym:src/runner.ts#Runner.dispatch",
        "edge:job-completed",
        "concept:retry-policy",
        "view:overview",
        "view:dispatch",
        "tour:intro",
        "title", // "Demo" (the default) -> "Job runner"
    ] {
        assert!(applied.out.contains(&format!("  {id}")), "{id}");
    }

    let validated = xpl(&dir, &["validate", "demo"]);
    assert_eq!(validated.code, 0);
    assert!(is_match(&validated.out, "^ok: .*no errors, no warnings$"));
    assert_eq!(validated.err, "");

    let explainer = read_json(&dir, EXPLAINER);
    assert_eq!(explainer["title"], "Job runner");
    let views: Vec<&Value> = explainer["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| &v["id"])
        .collect();
    assert_eq!(views, [&json!("view:overview"), &json!("view:dispatch")]);
    // anchors got their hashes and resolved ranges from the index: dispatch:3's call site is lines 76-78
    let step = find(&explainer["views"][1]["steps"], "dispatch:3");
    assert_matches(
        &step["anchors"][0],
        &json!({
            "file": "src/runner.ts",
            "symbol": "Runner.dispatch",
            "span": { "from": 34, "to": 36 },
            "role": "call-site",
            "resolved": { "status": "ok", "range": { "startLine": 76, "endLine": 78 } },
        }),
    );
    assert!(is_match(
        step["anchors"][0]["hash"].as_str().unwrap(),
        "^sha256-v2:[0-9a-f]{12}$"
    ));
    // new elements are llm-owned, stamped with the index commit
    assert_eq!(
        explainer["concepts"][0]["provenance"],
        json!({ "origin": "llm", "commit": explainer["index"]["commit"] })
    );
}

#[test]
fn applying_the_same_patch_again_changes_nothing() {
    let dir = clone_dir(&DEMO);
    let before = read_file(&dir, EXPLAINER);
    let result = xpl(&dir, &["apply", "demo", &patch_path()]);
    assert_eq!(result.code, 0);
    assert!(result.out.contains("no changes"));
    assert_eq!(read_file(&dir, EXPLAINER), before);
}

#[test]
fn rejects_a_bad_symbol_prints_the_suggestion_and_path_and_writes_nothing() {
    let dir = clone_dir(&DEMO);
    let before = read_file(&dir, EXPLAINER);
    let patch = json!({
        "concepts": [{
            "id": "concept:oops",
            "label": "Oops",
            "summary": "Anchors a symbol that does not exist.",
            "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispach", "role": "definition" }],
        }],
    });
    let result = stdin(&dir, &["apply", "demo", "-"], &patch);
    assert_eq!(result.code, 1);
    assert_eq!(result.err, "");
    assert!(result
        .out
        .contains("rejected: 1 error, nothing was applied to .explainer/demo.explainer.json"));
    assert!(result.out.contains("concepts[0].anchors[0]"));
    assert!(result
        .out
        .contains("symbol \"Runner.dispach\" not found in src/runner.ts"));
    // both forms: the id, and what an anchor takes (its symbol is only the part after the "#")
    assert!(result.out.contains(
        "Did you mean: sym:src/runner.ts#Runner.dispatch (anchor: file: \"src/runner.ts\", symbol: \"Runner.dispatch\")?"
    ));
    assert_eq!(read_file(&dir, EXPLAINER), before);
}

#[test]
fn json_describes_a_rejection_as_data() {
    let dir = clone_dir(&DEMO);
    let result = stdin(
        &dir,
        &["apply", "demo", "-", "--json"],
        &json!({ "nodes": [{ "id": "sym:src/queue.ts#Queue.pup", "label": "x" }] }),
    );
    let json: Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(result.code, 1);
    assert_eq!(json["ok"], false);
    assert_eq!(json["applied"], false);
    assert_eq!(json["error"], "patch rejected: 1 error, nothing applied");
    assert_matches(
        &json["issues"][0],
        &json!({ "severity": "error", "path": "nodes[0].id" }),
    );
}

#[test]
fn dry_run_checks_the_patch_and_writes_nothing() {
    let dir = clone_dir(&INDEXED);
    xpl(&dir, &["new", "demo"]);
    let before = read_file(&dir, EXPLAINER);
    let result = xpl(&dir, &["apply", "demo", &patch_path(), "--dry-run"]);
    assert_eq!(result.code, 0);
    assert!(result
        .out
        .contains("dry run: the patch is valid and would change 8 ids"));
    assert_eq!(read_file(&dir, EXPLAINER), before);
    let bad = stdin(
        &dir,
        &["apply", "demo", "-", "--dry-run"],
        &json!({ "edges": [{ "id": "edge:x" }] }),
    );
    assert_eq!(bad.code, 1);
    assert!(bad.out.contains("needs"));
}

#[test]
fn reads_the_patch_from_stdin_with_dash_and_explains_json_syntax_errors() {
    let dir = clone_dir(&INDEXED);
    xpl(&dir, &["new", "demo"]);
    let ok = stdin(
        &dir,
        &["apply", "demo", "-"],
        &json!({ "title": "From stdin" }),
    );
    assert_eq!(ok.code, 0);
    assert_eq!(read_json(&dir, EXPLAINER)["title"], "From stdin");

    let broken = invoke(
        &["apply", "demo", "-"],
        InvokeOptions {
            cwd: Some(dir.clone()),
            stdin: Some("{\"nodes\": [".to_string()),
            ..InvokeOptions::default()
        },
    );
    assert_eq!(broken.code, 1);
    assert!(broken.err.contains("the patch on stdin is not valid JSON"));

    write_file(&dir, "bad.json", "{ nodes: [] }");
    let file = xpl(&dir, &["apply", "demo", "bad.json"]);
    assert_eq!(file.code, 1);
    assert!(file.err.contains("patch bad.json is not valid JSON"));

    let missing = xpl(&dir, &["apply", "demo", "nope.json"]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.contains("cannot read patch file"));
}

#[test]
fn names_the_explainers_that_exist_when_the_name_is_wrong() {
    let result = xpl(&DEMO, &["apply", "demmo", &patch_path()]);
    assert_eq!(result.code, 1);
    assert!(result.err.contains("no guide \"demmo\""));
    assert!(result.err.contains("Guides here: demo"));
}

#[test]
fn finds_the_explainer_by_name_file_name_or_path() {
    let absolute = format!("{}/{EXPLAINER}", *DEMO);
    for reference in [
        "demo",
        "demo.explainer.json",
        ".explainer/demo.explainer.json",
        absolute.as_str(),
    ] {
        assert_eq!(xpl(&DEMO, &["validate", reference]).code, 0, "{reference}");
    }
}

#[test]
fn actor_user_marks_new_elements_as_user_authored_llm_patches_then_leave_them_alone() {
    let dir = clone_dir(&DEMO);
    let mine = json!({
        "concepts": [{
            "id": "concept:mine",
            "label": "Mine",
            "summary": "Written by the user.",
            "anchors": [{ "file": "src/queue.ts", "symbol": "Queue.requeue", "role": "definition" }],
        }],
    });
    assert_eq!(
        stdin(&dir, &["apply", "demo", "-", "--actor", "user"], &mine).code,
        0
    );
    let concept = find(&read_json(&dir, EXPLAINER)["concepts"], "concept:mine").clone();
    assert_eq!(concept["provenance"]["origin"], "user");

    // the patch only touches what the user owns: refused with exit 1, naming the ids (the full refusal is in
    // apply_protection.rs)
    let overwrite = json!({ "concepts": [{ "id": "concept:mine", "label": "Changed by llm" }] });
    let result = stdin(&dir, &["apply", "demo", "-"], &overwrite);
    assert_eq!(result.code, 1);
    assert!(result
        .out
        .contains("nothing was applied to .explainer/demo.explainer.json (patch from stdin)"));
    assert!(result
        .out
        .contains("owned by the user (skipped as protected): concept:mine"));
    assert!(result
        .out
        .contains("concept:mine is user-authored; an llm patch cannot modify it (skipped)"));
    assert_eq!(
        find(&read_json(&dir, EXPLAINER)["concepts"], "concept:mine")["label"],
        "Mine"
    );
    assert_eq!(
        xpl(&dir, &["apply", "demo", &patch_path(), "--actor", "root"]).code,
        2
    );
}

#[test]
fn supports_find_anchors_and_remove() {
    let dir = clone_dir(&DEMO);
    let patch = json!({
        "concepts": [{
            "id": "concept:emit",
            "label": "Emit",
            "summary": "Where the event is published.",
            "anchors": [{ "file": "src/worker.ts", "symbol": "Worker.run", "find": "this.bus.emit(\"job.completed\"", "role": "call-site" }],
        }],
        "remove": ["tour:intro"],
    });
    assert_eq!(stdin(&dir, &["apply", "demo", "-"], &patch).code, 0);
    let explainer = read_json(&dir, EXPLAINER);
    assert_eq!(
        find(&explainer["concepts"], "concept:emit")["anchors"][0]["span"],
        json!({ "from": 21, "to": 21 })
    );
    assert_eq!(explainer["tours"], json!([]));
}

// ─── broken explainer files ─────────────────────────────────────────────────────────────────────

#[test]
fn are_reported_with_what_is_wrong_for_every_explainer_command() {
    let dir = clone_dir(&INDEXED);
    write_file(&dir, ".explainer/junk.explainer.json", "{ nope");
    write_file(&dir, ".explainer/empty.explainer.json", "{}");
    write_file(&dir, ".explainer/list.explainer.json", "[1, 2]");
    for command in ["validate", "status", "resolve", "bundle"] {
        let junk = if command == "bundle" {
            // `xpl bundle` is not ported yet
            xpl_ts(&dir, &[command, "junk", "-o", "x.html"])
        } else {
            xpl(&dir, &[command, "junk"])
        };
        assert_eq!(junk.code, 1, "{command}");
        assert!(
            junk.err.contains("junk.explainer.json is not valid JSON"),
            "{command}"
        );
    }
    let list = xpl(&dir, &["validate", "list"]);
    assert_eq!(list.code, 1);
    assert!(list.err.contains("does not contain a JSON object"));
    // valid JSON that is not an explainer: validate says so, apply refuses to touch it
    let empty = xpl(&dir, &["validate", "empty"]);
    assert_eq!(empty.code, 1);
    assert!(empty.out.contains("schema must be \"code-explainer@0\""));
    let apply = invoke(
        &["apply", "empty", "-"],
        InvokeOptions {
            cwd: Some(dir.clone()),
            stdin: Some("{}".to_string()),
            ..InvokeOptions::default()
        },
    );
    assert_eq!(apply.code, 1);
    assert!(apply.out.contains("repair the file first"));
    assert_eq!(read_file(&dir, ".explainer/empty.explainer.json"), "{}");
}

// ─── xpl validate ───────────────────────────────────────────────────────────────────────────────

#[test]
fn json_reports_errors_and_warnings_as_data() {
    let result = xpl_json(&DEMO, &["validate", "demo"]);
    assert_eq!(result.code, 0);
    assert_matches(
        &result.json,
        &json!({ "ok": true, "mode": "strict", "errors": 0, "warnings": 0, "issues": [] }),
    );
}

#[test]
fn fails_exit_1_on_drifted_anchors_in_strict_mode_passes_with_warnings_when_lenient() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", requeue_edit);
    reindex(&dir);
    assert_eq!(xpl(&dir, &["resolve", "demo", "--write"]).code, 0);

    let strict = xpl(&dir, &["validate", "demo"]);
    assert_eq!(strict.code, 1);
    assert!(is_match(
        &strict.out,
        r"\(strict, index wt-[0-9a-f]+\): [1-9]\d* errors?, 0 warnings"
    ));
    assert!(strict.out.contains("drifted"));
    assert!(strict
        .out
        .contains("anchor src/runner.ts#Runner.dispatch +34..36 drifted"));

    let lenient = xpl(&dir, &["validate", "demo", "--lenient"]);
    assert_eq!(lenient.code, 0);
    assert!(is_match(&lenient.out, r"0 errors, [1-9]\d* warnings?"));
}

// ─── xpl resolve ────────────────────────────────────────────────────────────────────────────────

#[test]
fn reports_moved_anchors_after_lines_were_inserted_above_the_symbol_and_write_saves_them() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", |text| {
        text.replacen(
            "  async dispatch(): Promise<void> {",
            "  // one\n  // two\n  // three\n  async dispatch(): Promise<void> {",
            1,
        )
    });
    reindex(&dir);

    let dry = xpl(&dir, &["resolve", "demo"]);
    assert_eq!(dry.code, 0);
    assert!(is_match(
        &dry.out,
        r"code links: 12 \(ok 7, moved 5, drifted 0, missing 0\)"
    ));
    assert!(dry.out.contains("not written: pass --write"));
    assert_eq!(
        read_json(&dir, EXPLAINER)["views"][1]["steps"][2]["anchors"][0]["resolved"]["range"],
        json!({ "startLine": 76, "endLine": 78 })
    );

    let written = xpl(&dir, &["resolve", "demo", "--write"]);
    assert_eq!(written.code, 0);
    assert!(written
        .out
        .contains("written: .explainer/demo.explainer.json"));
    let explainer = read_json(&dir, EXPLAINER);
    // the requeue call is now 3 lines lower; its span (relative to the symbol) did not change
    let anchor = &explainer["views"][1]["steps"][2]["anchors"][0];
    assert_eq!(anchor["span"], json!({ "from": 34, "to": 36 }));
    assert_matches(
        &anchor["resolved"],
        &json!({ "status": "moved", "range": { "startLine": 79, "endLine": 81 } }),
    );
    assert_eq!(
        explainer["index"]["commit"],
        read_json(&dir, explainer["index"]["path"].as_str().unwrap())["commit"]
    );
    assert_eq!(explainer["repo"]["commit"], explainer["index"]["commit"]);

    let validated = xpl(&dir, &["validate", "demo"]);
    assert_eq!(validated.code, 0);
    assert!(is_match(&validated.out, "^ok:"));
}

#[test]
fn lists_drifted_llm_elements_with_their_anchor_details_when_the_code_changed() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", requeue_edit);
    reindex(&dir);

    let result = xpl(&dir, &["resolve", "demo"]);
    let out = &result.out;
    assert_eq!(result.code, 0);
    assert!(is_match(
        out,
        r"code links: 12 \(ok \d+, moved 0, drifted [1-9]\d*, missing 0\)"
    ));
    assert!(out.contains("drifted llm elements to re-explain"));
    // the step whose call site was edited, with the anchor as it was written
    assert!(out.contains("dispatch:3  (step in view:dispatch)"));
    assert!(out.contains(
        "views[1].steps[2].anchors[0]  src/runner.ts#Runner.dispatch +34..36 [call-site]"
    ));
    assert!(out.contains("now at lines 76-78"));
    // the retry concept covers that code too, and the whole-symbol overlay on dispatch
    assert!(out.contains("concept:retry-policy  (concept)"));
    assert!(out.contains("sym:src/runner.ts#Runner.dispatch  (node)"));
    // other anchors are fine
    assert!(!out.contains("dispatch:1  (step)"));
    assert!(!out.contains("missing anchors"));

    let json = xpl_json(&dir, &["resolve", "demo"]).json;
    assert!(json["counts"]["drifted"].as_i64().unwrap() > 0);
    let drifted: Vec<&str> = json["drifted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["elementId"].as_str().unwrap())
        .collect();
    assert!(drifted.contains(&"dispatch:3"));
    assert!(drifted.contains(&"concept:retry-policy"));
    assert_eq!(json["written"], false);
}

#[test]
fn surfaces_missing_anchors_with_the_reason_and_never_drops_them() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/queue.ts", |text| {
        text.replacen("async pop(", "async take(", 1)
    });
    reindex(&dir);
    let result = xpl(&dir, &["resolve", "demo", "--write"]);
    assert_eq!(result.code, 0);
    assert!(is_match(
        &result.out,
        r"missing code links \(1\): fix or remove each one"
    ));
    assert!(result
        .out
        .contains("dispatch:1  views[1].steps[0].anchors[1]  src/queue.ts#Queue.pop [definition]"));
    assert!(result
        .out
        .contains("symbol Queue.pop is not in src/queue.ts"));
    // still in the file, marked missing
    let anchor = read_json(&dir, EXPLAINER)["views"][1]["steps"][0]["anchors"][1].clone();
    assert_eq!(anchor["symbol"], "Queue.pop");
    assert_eq!(anchor["resolved"]["status"], "missing");
}

#[test]
fn uses_the_newest_index_not_the_explainers_old_one() {
    let dir = clone_dir(&DEMO);
    let old_path = read_json(&dir, EXPLAINER)["index"]["path"].clone();
    edit_file(&dir, "src/runner.ts", |text| format!("// header\n{text}"));
    reindex(&dir);
    let json = xpl_json(&dir, &["resolve", "demo"]).json;
    assert_ne!(json["index"]["path"], old_path);
    assert!(is_match(json["index"]["commit"].as_str().unwrap(), "^wt-"));
    assert!(json["moved"].as_i64().unwrap() > 0);
}

// ─── xpl status ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn lists_visible_elements_without_a_summary_per_view() {
    let result = xpl(&DEMO, &["status", "demo"]);
    let out = &result.out;
    assert_eq!(result.code, 0);
    assert!(is_match(
        out,
        r"(?m)^\.explainer/demo\.explainer\.json: index wt-[0-9a-f]+, 2 views, 1 concept$"
    ));
    assert!(out.contains("view:overview (graph): Overview"));
    assert!(out.contains("boxes without summary (2 of 3): file:src/metrics.ts, file:src/worker.ts"));
    assert!(out.contains("every stored arrow has text"));
    assert!(out.contains("view:dispatch (sequence): How a job is dispatched"));
    assert!(out.contains("steps without summary (3 of 3): dispatch:1, dispatch:2, dispatch:3"));
    assert!(is_match(
        out,
        r"(?m)^to do: 7 with no text, 0 changed code links, 0 missing code links, 0 requests$"
    ));
}

#[test]
fn shrinks_as_summaries_are_added() {
    let dir = clone_dir(&DEMO);
    let steps: Vec<Value> = read_json(&dir, EXPLAINER)["views"][1]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let mut step = s.clone();
            step["summary"] = json!(format!("step {}", s["id"].as_str().unwrap()));
            step
        })
        .collect();
    let patch = json!({
        "nodes": [
            { "id": "file:src/worker.ts", "summary": "Runs one attempt of a job." },
            { "id": "file:src/metrics.ts", "summary": "Counts completed jobs." },
        ],
        "views": [{ "id": "view:dispatch", "type": "sequence", "steps": steps }],
    });
    let applied = stdin(&dir, &["apply", "demo", "-"], &patch);
    assert_eq!(applied.code, 0, "{}", applied.out);
    let json = xpl_json(&dir, &["status", "demo"]).json;
    let overview = find(&json["views"], "view:overview");
    assert_eq!(overview["nodes"]["unexplained"], json!([]));
    let dispatch = find(&json["views"], "view:dispatch");
    assert_eq!(dispatch["steps"]["unexplained"], json!([]));
    // still to do: the participants of the sequence view that are files without summary (queue, runner's symbol has
    // one), and the tour's summary
    assert_eq!(
        json["todo"]["unexplained"],
        dispatch["nodes"]["unexplained"].as_array().unwrap().len() + 1
    );
}

#[test]
fn counts_a_drafts_todo_summary_as_unexplained() {
    let dir = clone_dir(&DEMO);
    let patch = json!({
        "nodes": [
            { "id": "file:src/worker.ts", "summary": "TODO: one line: what this file does." },
            { "id": "file:src/metrics.ts", "summary": "Counts completed jobs." },
        ],
    });
    let applied = stdin(&dir, &["apply", "demo", "-"], &patch);
    assert_eq!(applied.code, 0, "{}", applied.out);
    let out = xpl(&dir, &["status", "demo"]).out;
    assert!(out.contains("boxes without summary (1 of 3): file:src/worker.ts"));
}

#[test]
fn includes_drifted_llm_elements_missing_anchors_and_queued_requests() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", requeue_edit);
    edit_file(&dir, "src/queue.ts", |text| {
        text.replacen("async pop(", "async take(", 1)
    });
    reindex(&dir);
    assert_eq!(xpl(&dir, &["resolve", "demo", "--write"]).code, 0);
    write_file(
        &dir,
        ".explainer/requests.json",
        &json!([
            { "elementId": "sym:src/runner.ts#Runner.dispatch", "note": "why a loop?", "at": "2026-01-01T00:00:00.000Z", "explainer": "demo" },
            { "elementId": "file:src/bus.ts", "at": "2026-01-02T00:00:00.000Z", "explainer": "other" },
        ])
        .to_string(),
    );
    let result = xpl(&dir, &["status", "demo"]);
    let out = &result.out;
    assert_eq!(result.code, 0);
    assert!(
        is_match(
            out,
            r"(?m)to do: \d+ with no text, [1-9]\d* changed code links, 1 missing code links, 1 request$"
        ),
        "{out}"
    );
    assert!(out.contains("drifted llm elements to re-explain"));
    assert!(out.contains("missing code links (1)"));
    assert!(out.contains(
        "2026-01-01T00:00:00.000Z  expand sym:src/runner.ts#Runner.dispatch  \"why a loop?\""
    ));
    // meant for another explainer (the ghost boxes of the overview name bus.ts too, so look for the request itself)
    assert!(!out.contains("2026-01-02T00:00:00.000Z"));
    assert!(!is_match(out, r"(?m)^\s+\S+\s+file:src/bus\.ts$"));
    let json = xpl_json(&dir, &["status", "demo"]).json;
    assert_eq!(json["requests"].as_array().unwrap().len(), 1);
    assert_eq!(json["missing"][0]["elementId"], "dispatch:1");
    assert_eq!(json["todo"]["missing"], 1);
    assert_eq!(json["todo"]["requests"], 1);
}

#[test]
fn warns_about_an_unreadable_request_queue_instead_of_failing() {
    let dir = clone_dir(&DEMO);
    write_file(&dir, ".explainer/requests.json", "{ not json");
    let result = xpl(&dir, &["status", "demo"]);
    assert_eq!(result.code, 0);
    assert!(result.err.contains("is not a valid request queue"));
    assert_eq!(read_file(&dir, ".explainer/requests.json"), "{ not json");
}
