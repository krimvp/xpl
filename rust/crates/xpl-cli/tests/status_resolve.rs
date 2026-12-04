//! Port of the `xpl status` tests of `packages/cli/test/status-resolve.test.ts`. The ones that check `resolve`,
//! alone or with `status` and `apply`, are in `resolve.rs`.
//!
//! `xpl index` is not ported yet: [`build_index`] indexes with the TypeScript CLI.

mod common;

use std::sync::LazyLock;

use common::{
    apply_stdin, build_index, clone_dir, edit_file, indexed_copy, is_match, patch_path, read_json,
    xpl, xpl_json,
};
use serde_json::{json, Value};

const EXPLAINER: &str = ".explainer/demo.explainer.json";

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&indexed_copy("ts-jobrunner"));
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

fn find<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap()
}

fn ids(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item[key].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn keeps_the_pre_catalog_status_all_report_for_a_guide_with_an_empty_title() {
    let dir = indexed_copy("ts-jobrunner");
    assert_eq!(xpl(&dir, &["new", "untitled", "--title", ""]).code, 0);
    let result = xpl_json(&dir, &["status", "--all"]);
    assert_eq!(result.code, 0);
    assert_eq!(
        result.json["guides"],
        json!([{
            "name": "untitled",
            "path": ".explainer/untitled.explainer.json",
            "title": "",
            "attention": false,
            "anchors": {
                "total": 0,
                "counts": { "ok": 0, "moved": 0, "drifted": 0, "missing": 0 },
                "affected": [],
            },
            "drifted": [],
            "driftedOther": [],
            "missing": [],
            "broken": [],
            "errors": [],
        }])
    );
    assert_eq!(
        xpl(&dir, &["status", "--all"]).out,
        format!(
            "repository guides: index {}\nuntitled: unchanged prose; 0 moved, 0 drifted, 0 missing",
            result.json["index"]["commit"].as_str().unwrap()
        )
    );
}

// ─── xpl status: unexplained edges ──────────────────────────────────────────────────────────────

#[test]
fn lists_the_ids_of_the_static_edges_without_a_summary_in_the_text_too() {
    let out = xpl(&DEMO, &["status", "demo"]).out;
    assert!(out.contains(
        "arrows: 2 shown; every stored arrow has text; 1 found in the code without summary (optional): edge:calls:grp:scheduling->file:src/worker.ts"
    ), "{out}");
    // the same ids as --json, ready to become overlays
    let json = xpl_json(&DEMO, &["status", "demo"]).json;
    let overview = find(&json["views"], "view:overview");
    assert_eq!(
        ids(&overview["edges"]["unexplained"], "id"),
        ["edge:calls:grp:scheduling->file:src/worker.ts"]
    );
}

#[test]
fn cuts_a_long_list_and_says_how_many_more_there_are() {
    let dir = clone_dir(&DEMO);
    // every file of src: many derived edges between them
    let all = [
        "file:src/bus.ts",
        "file:src/config.ts",
        "file:src/main.ts",
        "file:src/metrics.ts",
        "file:src/queue.ts",
        "file:src/runner.ts",
        "file:src/worker.ts",
    ];
    let applied = apply_stdin(
        &dir,
        &json!({
            "views": [{
                "id": "view:wide",
                "type": "graph",
                "title": "Wide",
                "include": all,
                "edgeKinds": ["calls", "imports", "references"],
            }],
        }),
        &[],
    );
    assert_eq!(applied.code, 0);
    let out = xpl(&dir, &["status", "demo"]).out;
    assert!(
        is_match(
            &out,
            r"found in the code without summary \(optional\): (edge:\S+, ){8}\.\.\. \+\d+ more \(--json lists all\)"
        ),
        "{out}"
    );
}

// ─── xpl status: drift the user owns ────────────────────────────────────────────────────────────

fn requeue_anchor() -> Value {
    json!([{
        "file": "src/runner.ts",
        "symbol": "Runner.dispatch",
        "find": "await this.queue.requeue(",
        "role": "call-site",
    }])
}

#[test]
fn counts_it_in_the_total_and_again_apart_4_drifted_1_user_owned_ask_the_user() {
    let dir = clone_dir(&DEMO);
    // the user adds a concept of their own, anchored on the requeue call...
    let mine = apply_stdin(
        &dir,
        &json!({
            "concepts": [{ "id": "concept:mine", "label": "Mine", "summary": "The user's note.", "anchors": requeue_anchor() }],
        }),
        &["--actor", "user"],
    );
    assert_eq!(mine.code, 0, "{}", mine.out);
    // ...then the code changes under both the llm's and the user's anchors
    edit_file(&dir, "src/runner.ts", requeue_edit);
    regenerate(&dir);
    let out = xpl(&dir, &["status", "demo"]).out;
    // the dispatch overlay, retry-policy and dispatch:3 are the llm's; concept:mine is the user's
    assert!(
        is_match(
            &out,
            r"(?m)^to do: \d+ with no text, 4 changed code links \(1 user-owned: ask the user\), 0 missing code links, 0 requests$"
        ),
        "{out}"
    );
    let json = xpl_json(&dir, &["status", "demo"]).json;
    assert_eq!(json["todo"]["drifted"], 4);
    assert_eq!(json["todo"]["driftedUserOwned"], 1);
    assert_eq!(ids(&json["driftedOther"], "elementId"), ["concept:mine"]);
}

#[test]
fn an_llm_element_whose_anchors_the_user_rewrote_counts_as_user_owned_too() {
    let dir = clone_dir(&DEMO);
    // the user re-anchors the retry-policy concept: `anchors` becomes one of its userFields
    let edit = apply_stdin(
        &dir,
        &json!({ "concepts": [{ "id": "concept:retry-policy", "anchors": requeue_anchor() }] }),
        &["--actor", "user"],
    );
    assert_eq!(edit.code, 0, "{}", edit.out);
    assert_eq!(
        find(
            &read_json(&dir, EXPLAINER)["concepts"],
            "concept:retry-policy"
        )["provenance"]["userFields"],
        json!(["anchors"])
    );
    edit_file(&dir, "src/runner.ts", requeue_edit);
    regenerate(&dir);
    let json = xpl_json(&dir, &["status", "demo"]).json;
    // still an llm element in the report, but Claude cannot repair its anchors
    assert!(ids(&json["drifted"], "elementId").contains(&"concept:retry-policy".to_string()));
    assert_eq!(json["todo"]["drifted"], 3);
    assert_eq!(json["todo"]["driftedUserOwned"], 1);
    let out = xpl(&dir, &["status", "demo"]).out;
    assert!(is_match(
        &out,
        r", 3 changed code links \(1 user-owned: ask the user\), "
    ));
}

#[test]
fn without_user_owned_drift_the_line_reads_as_before() {
    let clean = clone_dir(&DEMO);
    edit_file(&clean, "src/runner.ts", requeue_edit);
    regenerate(&clean);
    let out = xpl(&clean, &["status", "demo"]).out;
    assert!(is_match(
        &out,
        r"(?m)^to do: \d+ with no text, 3 changed code links, 0 missing code links, 0 requests$"
    ));
    assert!(!out.contains("user-owned"));
}

// ─── xpl status: broken references ──────────────────────────────────────────────────────────────

static BROKEN: LazyLock<String> = LazyLock::new(|| {
    let dir = clone_dir(&DEMO);
    let applied = apply_stdin(
        &dir,
        &json!({
            "nodes": [
                { "id": "sym:src/queue.ts#Queue.pop", "summary": "Takes the next job." },
                { "id": "grp:core", "label": "Core", "members": ["sym:src/queue.ts#Queue.pop", "file:src/bus.ts"] },
            ],
            "concepts": [{
                "id": "concept:queueing",
                "label": "Queueing",
                "summary": "Jobs wait in the queue.",
                "related": ["sym:src/queue.ts#Queue.pop"],
            }],
            "views": [{
                "id": "view:parts",
                "type": "graph",
                "title": "Parts",
                "include": ["grp:core", "sym:src/queue.ts#Queue.pop", "file:src/runner.ts"],
            }],
        }),
        &[],
    );
    assert_eq!(applied.code, 0);
    // the pop method is deleted: an overlay, a group member, an include entry and a related id vanish
    edit_file(&dir, "src/queue.ts", |text| {
        text.replacen("async pop(", "async take(", 1)
    });
    regenerate(&dir);
    dir
});

#[test]
fn lists_the_ids_that_vanished_from_the_index_with_where_they_are_used() {
    let out = xpl(&BROKEN, &["status", "demo"]).out;
    assert!(
        is_match(
            &out,
            r"(?m)^to do: \d+ with no text, \d+ changed code links.*, \d+ missing code links, 0 requests, 4 broken references$"
        ),
        "{out}"
    );
    let section = &out[out.find("broken references (").unwrap()..];
    assert!(section.contains("broken references (4): ids that no longer exist in the index"));
    assert!(section.contains("`includeRemove` drops a stale include entry"));
    for place in [
        "nodes[2].id [sym:src/queue.ts#Queue.pop]", // the overlay of the deleted symbol
        "nodes[3].members[0] [grp:core]",
        "concepts[1].related[0] [concept:queueing]",
        "views[2].include[1] [view:parts]",
    ] {
        assert!(section.contains(place), "{place}");
    }
    // each says what it could not find and offers the id form of the candidates
    assert!(section.contains(r#"symbol "Queue.pop" not found in src/queue.ts"#));
    assert!(section.contains("sym:src/queue.ts#Queue.take"));
}

#[test]
fn json_has_them_as_issues_and_todo_broken_counts_them() {
    let json = xpl_json(&BROKEN, &["status", "demo"]).json;
    let broken = json["broken"].as_array().unwrap();
    assert_eq!(json["todo"]["broken"], broken.len());
    assert_eq!(broken.len(), 4);
    assert!(broken.iter().all(|i| i["code"] == "unknown-id"));
    let paths = ids(&json["broken"], "path");
    for path in ["views[2].include[1]", "concepts[1].related[0]"] {
        assert!(paths.contains(&path.to_string()), "{path}");
    }
}

#[test]
fn a_repaired_explainer_has_none_and_the_to_do_line_does_not_mention_them() {
    let fixed = clone_dir(&BROKEN);
    let applied = apply_stdin(
        &fixed,
        &json!({
            "remove": ["sym:src/queue.ts#Queue.pop"],
            "nodes": [{ "id": "grp:core", "members": ["file:src/bus.ts"] }],
            "concepts": [{ "id": "concept:queueing", "related": null }],
            "views": [{ "id": "view:parts", "type": "graph", "includeRemove": ["sym:src/queue.ts#Queue.pop"] }],
        }),
        &[],
    );
    assert_eq!(applied.code, 0, "{}", applied.out);
    let out = xpl(&fixed, &["status", "demo"]).out;
    assert!(!out.contains("broken references"));
    assert!(!is_match(&out, "broken reference"));
}

// ─── xpl status: stale derived-edge overlays ────────────────────────────────────────────────────

const OVERLAY: &str = "edge:calls:grp:scheduling->file:src/worker.ts";

fn overlay_anchors() -> Value {
    json!([
        { "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 18, "to": 19 }, "role": "call-site" },
        { "file": "src/worker.ts", "symbol": "Worker.run", "role": "definition" },
    ])
}

#[test]
fn warns_about_an_overlay_that_no_graph_view_derives_any_more() {
    let dir = clone_dir(&DEMO);
    // label the derived edge, then make the view show something else at its end
    let labelled = apply_stdin(
        &dir,
        &json!({
            "edges": [{
                "id": OVERLAY,
                "label": "run(job)",
                "summary": "The runner hands each job to the worker.",
                "anchors": overlay_anchors(),
            }],
        }),
        &[],
    );
    assert_eq!(labelled.code, 0);
    let before = xpl(&dir, &["status", "demo"]);
    assert!(!before.out.contains("stale arrow overlays"));

    let moved = apply_stdin(
        &dir,
        &json!({
            "views": [{
                "id": "view:overview",
                "type": "graph",
                "include": ["grp:scheduling", "sym:src/worker.ts#Worker", "file:src/metrics.ts"],
            }],
        }),
        &[],
    );
    assert_eq!(moved.code, 0, "{}", moved.out);
    let out = xpl(&dir, &["status", "demo"]).out;
    assert!(out.contains("warning: stale arrow overlays (1):"));
    assert!(out.contains(&format!("  {OVERLAY}")));
    assert!(out.contains("Write the text again on the current ids"));
    let json = xpl_json(&dir, &["status", "demo"]).json;
    assert_eq!(json["staleOverlays"], json!([OVERLAY]));
    // the current id of that edge is listed for the view, ready for a new overlay
    let overview = find(&json["views"], "view:overview");
    assert!(ids(&overview["edges"]["unexplained"], "id")
        .contains(&"edge:calls:grp:scheduling->sym:src/worker.ts#Worker".to_string()));
}

#[test]
fn an_overlay_on_a_hidden_edge_is_not_stale_hiding_is_the_users_choice() {
    let dir = clone_dir(&DEMO);
    let applied = apply_stdin(
        &dir,
        &json!({
            "edges": [{ "id": OVERLAY, "label": "run(job)", "anchors": overlay_anchors() }],
            "views": [{ "id": "view:overview", "type": "graph", "hidden": [OVERLAY] }],
        }),
        &[],
    );
    assert_eq!(applied.code, 0);
    let json = xpl_json(&dir, &["status", "demo"]).json;
    assert_eq!(json["staleOverlays"], json!([]));
}

#[test]
fn an_explainer_without_derived_edge_overlays_has_no_such_section() {
    let out = xpl(&DEMO, &["status", "demo"]).out;
    assert!(!out.contains("stale arrow overlays"));
    let json = xpl_json(&DEMO, &["status", "demo"]).json;
    assert_eq!(json["staleOverlays"], json!([]));
}
