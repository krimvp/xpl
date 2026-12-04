//! Port of `packages/core/test/focus.test.ts`: one test per `it(...)`, with the same literals.
//!
//! `tests/focus_golden.rs` compares focus, reverse lookup, related files and source files with TypeScript on
//! the committed explainers.

mod common;

use common::{
    anchor, concept, edge_json, explainer_with, file, group_json, jobrunner, make_world, stored,
    text_with, view_json, World, WorldDecl,
};
use serde_json::{json, Value};
use xpl_core::{
    build_reverse_index, code_focus, derive_graph, derived_edge_map, merge_focus_by_file,
    view_candidates, Anchor, AnchorRole, AnchorStatus, DeriveOptions, EdgeAnchor, Explainer,
    ExplainerModel, FocusOptions, FocusRange, Range, MAX_DIR_FOCUS_FILES,
};

const RUNNER: &str = "file:src/runner.ts";
const QUEUE: &str = "file:src/queue.ts";
const WORKER: &str = "file:src/worker.ts";
const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
const REQUEUE: &str = "sym:src/queue.ts#Queue.requeue";

fn call_site(w: &World) -> Anchor {
    anchor(
        w,
        json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 34, "to": 36 }, "role": "call-site" }),
    )
}

fn requeue_def(w: &World) -> Anchor {
    anchor(
        w,
        json!({ "file": "src/queue.ts", "symbol": "Queue.requeue", "role": "definition" }),
    )
}

/// An anchor as stored JSON, with the keys of `over` put over it.
fn anchor_json(anchor: &Anchor, over: Value) -> Value {
    common::with_over(stored(anchor), over)
}

/// The anchor with its cached status changed.
fn with_status(anchor: &Anchor, status: &str) -> Value {
    let mut resolved = stored(anchor.resolved.as_ref().expect("a resolved anchor"));
    resolved["status"] = json!(status);
    anchor_json(anchor, json!({ "resolved": resolved }))
}

/// `{ ...requeueDef, symbol: "Gone", resolved: { ..., status: "missing" } }`.
fn missing(anchor: &Anchor) -> Value {
    anchor_json(
        anchor,
        json!({ "symbol": "Gone", "resolved": { "commit": "c0", "range": { "startLine": 3, "endLine": 4 }, "status": "missing" } }),
    )
}

/// The anchor without its cached resolution.
fn bare(anchor: &Anchor) -> Value {
    anchor_json(anchor, json!({ "resolved": null }))
}

fn concept_json(id: &str, anchors: Vec<Value>) -> Value {
    common::with_over(
        stored(&concept(id, Vec::new())),
        json!({ "anchors": anchors }),
    )
}

fn brief(ranges: &[FocusRange]) -> Vec<String> {
    ranges
        .iter()
        .map(|r| {
            format!(
                "{}:{}-{}:{}:{}",
                r.file,
                r.range.start_line,
                r.range.end_line,
                r.role.map_or("undefined", |role| role.as_str()),
                r.element_id
            )
        })
        .collect()
}

#[track_caller]
fn focus(ids: &[&str], m: &ExplainerModel<'_>) -> Vec<FocusRange> {
    code_focus(ids, m, &FocusOptions::default()).expect("no loop in the groups")
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("JSON")
}

// ─── codeFocus: anchors ─────────────────────────────────────────────────────────────────────────

fn anchors_explainer(w: &World) -> Explainer {
    let (call, def) = (stored(&call_site(w)), stored(&requeue_def(w)));
    explainer_with(json!({
        "concepts": [concept_json("concept:retry", vec![call.clone(), def.clone()]), concept_json("concept:empty", vec![])],
        "views": [common::with_over(
            stored(&common::sequence_view("view:d", &[DISPATCH, QUEUE], vec![])),
            json!({ "steps": [{ "id": "d:1", "from": DISPATCH, "to": QUEUE, "label": "requeue", "kind": "call", "anchors": [call, def] }] }),
        )],
    }))
}

#[test]
fn is_the_union_of_the_elements_resolved_anchors_with_role_element_and_status() {
    let w = jobrunner();
    let ex = anchors_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        to_json(&focus(&["concept:retry"], &m)),
        json!([
            {
                "file": "src/runner.ts",
                "range": { "startLine": 76, "endLine": 78 },
                "role": "call-site",
                "elementId": "concept:retry",
                "status": "ok",
            },
            {
                "file": "src/queue.ts",
                "range": { "startLine": 17, "endLine": 30 },
                "role": "definition",
                "elementId": "concept:retry",
                "status": "ok",
            },
        ])
    );
}

#[test]
fn works_for_sequence_steps_and_keeps_the_order_of_ids() {
    let w = jobrunner();
    let ex = anchors_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["d:1", "concept:retry"], &m)),
        [
            "src/runner.ts:76-78:call-site:d:1",
            "src/queue.ts:17-30:definition:d:1",
            "src/runner.ts:76-78:call-site:concept:retry",
            "src/queue.ts:17-30:definition:concept:retry",
        ]
    );
}

#[test]
fn has_no_focus_for_a_concept_without_anchors_unknown_ids_and_render_only_ids() {
    let w = jobrunner();
    let ex = anchors_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    let ids = [
        "concept:empty",
        "concept:nope",
        "ghost:file:src/queue.ts",
        "stub:in:a->ghost:b",
        "nonsense",
    ];
    assert_eq!(focus(&ids, &m), []);
}

#[test]
fn lists_an_element_once_even_if_its_id_is_repeated() {
    let w = jobrunner();
    let ex = anchors_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(focus(&["concept:retry", "concept:retry"], &m).len(), 2);
}

#[test]
fn passes_anchor_statuses_through_and_excludes_missing_anchors() {
    let w = jobrunner();
    let moved = with_status(&call_site(&w), "moved");
    let drifted = with_status(&requeue_def(&w), "drifted");
    let gone = missing(&requeue_def(&w));
    let ex = explainer_with(
        json!({ "concepts": [concept_json("concept:c", vec![moved, drifted, gone])] }),
    );
    let m = ExplainerModel::new(&ex, &w.model);
    let statuses: Vec<AnchorStatus> = focus(&["concept:c"], &m).iter().map(|r| r.status).collect();
    assert_eq!(statuses, [AnchorStatus::Moved, AnchorStatus::Drifted]);
}

#[test]
fn computes_a_range_for_anchors_that_were_never_resolved_from_the_index() {
    let w = jobrunner();
    let bare_span = bare(&call_site(&w));
    let bare_def = bare(&requeue_def(&w));
    let bare_file = json!({ "file": "src/worker.ts", "role": "config", "hash": "sha256:x" });
    let bare_gone = json!({ "file": "src/gone.ts", "role": "config", "hash": "sha256:x" });
    let bare_no_sym =
        json!({ "file": "src/queue.ts", "symbol": "Nope", "role": "config", "hash": "sha256:x" });
    let file_span = json!({ "file": "src/worker.ts", "span": { "from": 2, "to": 4 }, "role": "usage", "hash": "sha256:x" });
    let ex = explainer_with(json!({ "concepts": [concept_json(
        "concept:c",
        vec![bare_span, bare_def, bare_file, bare_gone, bare_no_sym, file_span],
    )] }));
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["concept:c"], &m)),
        [
            "src/runner.ts:76-78:call-site:concept:c",
            "src/queue.ts:17-30:definition:concept:c",
            "src/worker.ts:1-40:config:concept:c",
            "src/worker.ts:3-5:usage:concept:c",
        ]
    );
}

#[test]
fn keeps_columns_of_ranges_that_carry_them() {
    let w = jobrunner();
    let a = json!({
        "file": "src/runner.ts",
        "role": "call-site",
        "hash": "",
        "resolved": {
            "commit": "c1",
            "range": { "startLine": 46, "endLine": 46, "startCol": 7, "endCol": 30 },
            "status": "ok",
        },
    });
    let ex = explainer_with(json!({ "concepts": [concept_json("concept:c", vec![a])] }));
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        to_json(&focus(&["concept:c"], &m)[0].range),
        json!({ "startLine": 46, "endLine": 46, "startCol": 7, "endCol": 30 })
    );
}

// ─── codeFocus: structural fallbacks ────────────────────────────────────────────────────────────

fn fallbacks_explainer(w: &World) -> Explainer {
    let call = stored(&call_site(w));
    explainer_with(json!({ "nodes": [
        group_json("grp:g", &[RUNNER, REQUEUE], json!({})),
        group_json("grp:outer", &["grp:g", WORKER], json!({})),
        group_json("grp:anchored", &[QUEUE], json!({ "anchors": [call.clone()] })),
        {
            "id": WORKER,
            "kind": "file",
            "parent": "dir:src",
            "label": "W",
            "anchors": [call],
            "provenance": { "origin": "llm" },
        },
    ] }))
}

#[test]
fn symbol_its_range() {
    let w = jobrunner();
    let ex = fallbacks_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        to_json(&focus(&[REQUEUE], &m)),
        json!([{
            "file": "src/queue.ts",
            "range": { "startLine": 17, "endLine": 30 },
            "role": "definition",
            "elementId": REQUEUE,
            "status": "ok",
        }])
    );
}

#[test]
fn file_the_whole_file() {
    let w = jobrunner();
    let ex = fallbacks_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&[QUEUE], &m)),
        ["src/queue.ts:1-60:definition:file:src/queue.ts"]
    );
}

#[test]
fn dir_and_repo_their_files_capped() {
    let w = jobrunner();
    let ex = fallbacks_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["dir:src/util"], &m)),
        ["src/util/sleep.ts:1-5:definition:dir:src/util"]
    );
    let files: Vec<String> = focus(&["dir:src"], &m)
        .into_iter()
        .map(|r| r.file)
        .collect();
    assert_eq!(
        files,
        [
            "src/metrics.ts",
            "src/queue.ts",
            "src/runner.ts",
            "src/util/sleep.ts",
            "src/worker.ts",
        ]
    );
    assert_eq!(focus(&["repo"], &m).len(), 7);
    let many = make_world(WorldDecl {
        files: (0..60)
            .map(|i| file(&format!("lib/f{i:02}.ts")).lines(3))
            .collect(),
        ..Default::default()
    });
    let empty = explainer_with(json!({}));
    let r = focus(&["dir:lib"], &ExplainerModel::new(&empty, &many.model));
    assert_eq!(r.len(), MAX_DIR_FOCUS_FILES);
    assert_eq!(r[0].file, "lib/f00.ts");
}

#[test]
fn group_its_members_focus_attributed_to_the_group() {
    let w = jobrunner();
    let ex = fallbacks_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["grp:g"], &m)),
        [
            "src/runner.ts:1-100:definition:grp:g",
            "src/queue.ts:17-30:definition:grp:g",
        ]
    );
}

#[test]
fn nested_groups_recurse_a_members_own_anchors_win_over_its_fallback() {
    let w = jobrunner();
    let ex = fallbacks_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["grp:outer"], &m)),
        [
            "src/runner.ts:1-100:definition:grp:outer",
            "src/queue.ts:17-30:definition:grp:outer",
            // file:src/worker.ts has a stored overlay with an anchor
            "src/runner.ts:76-78:call-site:grp:outer",
        ]
    );
}

#[test]
fn a_group_with_anchors_uses_them_not_its_members() {
    let w = jobrunner();
    let ex = fallbacks_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["grp:anchored"], &m)),
        ["src/runner.ts:76-78:call-site:grp:anchored"]
    );
}

#[test]
fn survives_group_cycles() {
    let w = jobrunner();
    let ex = explainer_with(json!({ "nodes": [
        group_json("grp:a", &["grp:b", QUEUE], json!({})),
        group_json("grp:b", &["grp:a"], json!({})),
    ] }));
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["grp:a"], &m)),
        ["src/queue.ts:1-60:definition:grp:a"]
    );
}

#[test]
fn falls_back_when_a_nodes_only_anchors_are_missing() {
    let w = jobrunner();
    let ex = explainer_with(json!({ "nodes": [{
        "id": QUEUE,
        "kind": "file",
        "parent": "dir:src",
        "label": "Q",
        "anchors": [missing(&requeue_def(&w))],
        "provenance": { "origin": "llm" },
    }] }));
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&[QUEUE], &m)),
        ["src/queue.ts:1-60:definition:file:src/queue.ts"]
    );
}

#[test]
fn uses_a_stored_overlays_anchors_instead_of_the_fallback() {
    let w = jobrunner();
    let ex = fallbacks_explainer(&w);
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&[WORKER], &m)),
        ["src/runner.ts:76-78:call-site:file:src/worker.ts"]
    );
}

// ─── codeFocus: edges ───────────────────────────────────────────────────────────────────────────

fn files_edge() -> String {
    format!("edge:calls:{RUNNER}->{QUEUE}")
}

fn single_edge() -> String {
    format!("edge:calls:{DISPATCH}->{REQUEUE}")
}

#[test]
fn computes_a_derived_edge_from_the_references_between_the_two_subtrees() {
    let w = jobrunner();
    let ex = explainer_with(json!({ "nodes": [group_json("grp:sched", &[RUNNER], json!({}))] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let files = files_edge();
    assert_eq!(
        brief(&focus(&[files.as_str()], &m)),
        [
            format!("src/runner.ts:46-46:call-site:{files}"),
            format!("src/runner.ts:68-68:call-site:{files}"),
            format!("src/runner.ts:76-78:call-site:{files}"),
            format!("src/runner.ts:80-80:call-site:{files}"),
            format!("src/queue.ts:5-15:definition:{files}"),
            format!("src/queue.ts:17-30:definition:{files}"),
            format!("src/queue.ts:32-40:definition:{files}"),
            format!("src/queue.ts:42-55:definition:{files}"),
        ]
    );
    let single = single_edge();
    assert_eq!(
        brief(&focus(&[single.as_str()], &m)),
        [
            format!("src/runner.ts:76-78:call-site:{single}"),
            format!("src/queue.ts:17-30:definition:{single}"),
        ]
    );
    // group endpoints: the subtrees of the members
    let via_group = format!("edge:calls:grp:sched->{WORKER}");
    assert_eq!(
        brief(&focus(&[via_group.as_str()], &m)),
        [
            format!("src/runner.ts:60-61:call-site:{via_group}"),
            format!("src/worker.ts:5-36:definition:{via_group}"),
        ]
    );
}

#[test]
fn uses_the_derived_edges_of_the_view_when_given() {
    let w = jobrunner();
    let view = view_json("view:v", &[RUNNER, QUEUE], json!({}));
    let ex = explainer_with(json!({ "views": [view.clone()] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let graph = derive_graph(&view, &m, &DeriveOptions::default()).unwrap();
    let map = derived_edge_map(&graph);
    assert_eq!(map.len(), graph.edges.len());
    let files = files_edge();
    let via_map = code_focus(
        &[files.as_str()],
        &m,
        &FocusOptions {
            derived_edges: Some(&map),
        },
    )
    .unwrap();
    assert_eq!(via_map, focus(&[files.as_str()], &m));
    // a map entry wins over recomputation
    let mut faked = (*map[files.as_str()]).clone();
    faked.anchors = vec![EdgeAnchor::Derived(call_site(&w))];
    let fake = [(files.as_str(), &faked)].into_iter().collect();
    let r = code_focus(
        &[files.as_str()],
        &m,
        &FocusOptions {
            derived_edges: Some(&fake),
        },
    )
    .unwrap();
    assert_eq!(
        brief(&r),
        [format!("src/runner.ts:76-78:call-site:{files}")]
    );
}

#[test]
fn has_no_focus_for_a_derived_edge_nothing_backs_or_of_a_kind_without_references() {
    let w = jobrunner();
    let ex = explainer_with(json!({}));
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(focus(&[&format!("edge:calls:{QUEUE}->{RUNNER}")], &m), []);
    assert_eq!(
        focus(&[&format!("edge:calls:{RUNNER}->file:src/nope.ts")], &m),
        []
    );
    assert_eq!(focus(&[&format!("edge:imports:{WORKER}->{QUEUE}")], &m), []);
}

#[test]
fn uses_the_anchors_of_a_stored_edge_and_derives_a_bare_overlay_on_a_derived_id() {
    let w = jobrunner();
    let single = single_edge();
    let stored_edge = edge_json(
        "edge:job-completed",
        WORKER,
        QUEUE,
        vec![call_site(&w), requeue_def(&w)],
        json!({}),
    );
    let bare_overlay = edge_json(
        &single,
        DISPATCH,
        REQUEUE,
        vec![],
        json!({ "kind": "calls" }),
    );
    let bare_stored = edge_json("edge:bare", WORKER, QUEUE, vec![], json!({}));
    let ex = explainer_with(json!({ "edges": [stored_edge, bare_overlay, bare_stored] }));
    let m = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        brief(&focus(&["edge:job-completed"], &m)),
        [
            "src/runner.ts:76-78:call-site:edge:job-completed",
            "src/queue.ts:17-30:definition:edge:job-completed",
        ]
    );
    assert_eq!(
        brief(&focus(&[single.as_str()], &m)),
        [
            format!("src/runner.ts:76-78:call-site:{single}"),
            format!("src/queue.ts:17-30:definition:{single}"),
        ]
    );
    assert_eq!(focus(&["edge:bare"], &m), []);
}

// ─── mergeFocusByFile ───────────────────────────────────────────────────────────────────────────

fn r(file: &str, s: i64, e: i64, role: AnchorRole, el: &str) -> FocusRange {
    FocusRange {
        file: file.to_string(),
        range: Range::lines(s, e),
        role: Some(role),
        element_id: el.to_string(),
        status: AnchorStatus::Ok,
    }
}

fn d(file: &str, s: i64, e: i64) -> FocusRange {
    r(file, s, e, AnchorRole::Definition, "x")
}

fn lines_of(ranges: &[xpl_core::MergedRange]) -> Vec<[i64; 2]> {
    ranges
        .iter()
        .map(|x| [x.range.start_line, x.range.end_line])
        .collect()
}

#[test]
fn groups_by_file_in_order_of_first_appearance_and_sorts_the_ranges() {
    let out = merge_focus_by_file(&[d("b.ts", 20, 25), d("a.ts", 5, 6), d("b.ts", 1, 3)]);
    let files: Vec<&str> = out.iter().map(|f| f.file.as_str()).collect();
    assert_eq!(files, ["b.ts", "a.ts"]);
    assert_eq!(lines_of(&out[0].ranges), [[1, 3], [20, 25]]);
}

#[test]
fn merges_overlapping_ranges_keeping_every_role_and_element() {
    let out = merge_focus_by_file(&[
        r("a.ts", 42, 88, AnchorRole::Definition, "A"),
        r("a.ts", 76, 78, AnchorRole::CallSite, "B"),
        r("a.ts", 80, 90, AnchorRole::Usage, "A"),
        r("a.ts", 100, 101, AnchorRole::Test, "C"),
    ]);
    let file = &out[0];
    assert_eq!(file.ranges.len(), 2);
    common::assert_match(
        &to_json(&file.ranges[0]),
        &json!({
            "range": { "startLine": 42, "endLine": 90 },
            "roles": ["definition", "call-site", "usage"],
            "elementIds": ["A", "B"],
        }),
    );
    let sources: Vec<(i64, Option<AnchorRole>)> = file.ranges[0]
        .sources
        .iter()
        .map(|s| (s.range.start_line, s.role))
        .collect();
    assert_eq!(
        sources,
        [
            (42, Some(AnchorRole::Definition)),
            (76, Some(AnchorRole::CallSite)),
            (80, Some(AnchorRole::Usage)),
        ]
    );
    common::assert_match(
        &to_json(&file.ranges[1]),
        &json!({ "range": { "startLine": 100, "endLine": 101 }, "roles": ["test"] }),
    );
}

#[test]
fn merges_ranges_that_share_a_line_but_not_merely_adjacent_ones() {
    let out = merge_focus_by_file(&[d("a.ts", 1, 3), d("a.ts", 3, 5), d("a.ts", 6, 8)]);
    assert_eq!(lines_of(&out[0].ranges), [[1, 5], [6, 8]]);
}

#[test]
fn returns_whole_line_ranges_and_does_not_mutate_its_input() {
    let input = vec![
        FocusRange {
            range: Range {
                start_line: 1,
                start_col: Some(2),
                end_line: 3,
                end_col: Some(4),
            },
            ..d("a.ts", 1, 3)
        },
        d("a.ts", 2, 9),
    ];
    let copy = input.clone();
    let out = merge_focus_by_file(&input);
    assert_eq!(
        to_json(&out[0].ranges[0].range),
        json!({ "startLine": 1, "endLine": 9 })
    );
    assert_eq!(input, copy);
    assert_eq!(merge_focus_by_file(&[]), []);
}

// ─── buildReverseIndex ──────────────────────────────────────────────────────────────────────────

fn anchor_at(w: &World, span: [i64; 2]) -> Value {
    stored(&anchor(
        w,
        json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": span[0], "to": span[1] }, "role": "usage" }),
    ))
}

#[test]
fn returns_the_element_with_the_smallest_span_innermost_wins() {
    let w = jobrunner();
    let ex = explainer_with(json!({ "concepts": [
        concept_json("concept:outer", vec![anchor_at(&w, [0, 40])]), // lines 42-82
        concept_json("concept:inner", vec![anchor_at(&w, [30, 41])]), // lines 72-83
        concept_json("concept:tiny", vec![anchor_at(&w, [34, 36])]), // lines 76-78
    ] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let idx = build_reverse_index(
        &["concept:outer", "concept:inner", "concept:tiny"],
        &m,
        &FocusOptions::default(),
    )
    .unwrap();
    assert_eq!(idx.lookup("src/runner.ts", 77), ["concept:tiny"]);
    assert_eq!(idx.lookup("src/runner.ts", 73), ["concept:inner"]);
    assert_eq!(idx.lookup("src/runner.ts", 82), ["concept:inner"]);
    assert!(idx.lookup("src/runner.ts", 84).is_empty());
    assert_eq!(idx.lookup("src/runner.ts", 45), ["concept:outer"]);
    assert!(idx.lookup("src/runner.ts", 41).is_empty());
    assert!(idx.lookup("src/other.ts", 77).is_empty());
}

#[test]
fn returns_every_element_on_a_tie_in_id_order_whatever_the_candidate_order() {
    let w = jobrunner();
    let ex = explainer_with(json!({ "concepts": [
        concept_json("concept:b", vec![anchor_at(&w, [34, 36])]),
        concept_json("concept:a", vec![anchor_at(&w, [34, 36])]),
        concept_json("concept:c", vec![anchor_at(&w, [10, 44])]),
    ] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let lookup = |ids: &[&str]| {
        build_reverse_index(ids, &m, &FocusOptions::default())
            .unwrap()
            .lookup("src/runner.ts", 77)
    };
    let forward = lookup(&["concept:b", "concept:a", "concept:c"]);
    let backward = lookup(&["concept:c", "concept:a", "concept:b"]);
    assert_eq!(forward, ["concept:a", "concept:b"]);
    assert_eq!(backward, forward);
}

#[test]
fn counts_an_element_with_several_ranges_around_a_line_by_its_smallest_one() {
    let w = jobrunner();
    let ex = explainer_with(json!({ "concepts": [
        concept_json("concept:many", vec![anchor_at(&w, [0, 46]), anchor_at(&w, [34, 36])]),
        concept_json("concept:mid", vec![anchor_at(&w, [30, 41])]),
    ] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let idx = build_reverse_index(
        &["concept:many", "concept:mid"],
        &m,
        &FocusOptions::default(),
    )
    .unwrap();
    // its 3-line range beats mid's 12
    assert_eq!(idx.lookup("src/runner.ts", 77), ["concept:many"]);
    // many only has the 47-line range there
    assert_eq!(idx.lookup("src/runner.ts", 73), ["concept:mid"]);
}

#[test]
fn uses_structural_fallbacks_a_symbol_beats_its_file() {
    let w = jobrunner();
    let ex = explainer_with(json!({}));
    let m = ExplainerModel::new(&ex, &w.model);
    let idx = build_reverse_index(
        &[RUNNER, DISPATCH, "sym:src/runner.ts#Runner"],
        &m,
        &FocusOptions::default(),
    )
    .unwrap();
    assert_eq!(idx.lookup("src/runner.ts", 50), [DISPATCH]);
    assert_eq!(
        idx.lookup("src/runner.ts", 15),
        ["sym:src/runner.ts#Runner"]
    );
    assert_eq!(idx.lookup("src/runner.ts", 5), [RUNNER]);
}

#[test]
fn includes_drifted_ranges_and_excludes_missing_ones() {
    let w = jobrunner();
    let drifted = with_status(&call_site(&w), "drifted");
    let gone = anchor_json(
        &call_site(&w),
        json!({ "symbol": "Gone", "resolved": { "commit": "c0", "range": { "startLine": 76, "endLine": 78 }, "status": "missing" } }),
    );
    let ex = explainer_with(json!({ "concepts": [
        concept_json("concept:d", vec![drifted]),
        concept_json("concept:m", vec![gone]),
    ] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let idx =
        build_reverse_index(&["concept:d", "concept:m"], &m, &FocusOptions::default()).unwrap();
    assert_eq!(idx.lookup("src/runner.ts", 77), ["concept:d"]);
}

#[test]
fn passes_derived_edges_through_to_the_focus_of_derived_edge_candidates() {
    let w = jobrunner();
    let view = view_json("view:v", &[RUNNER, QUEUE], json!({}));
    let ex = explainer_with(json!({ "views": [view.clone()] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let graph = derive_graph(&view, &m, &DeriveOptions::default()).unwrap();
    let cands = view_candidates(&view, &m, Some(&graph)).unwrap();
    let map = derived_edge_map(&graph);
    let idx = build_reverse_index(
        &cands,
        &m,
        &FocusOptions {
            derived_edges: Some(&map),
        },
    )
    .unwrap();
    let files = files_edge();
    // line 77 is inside the requeue call site (3 lines) of the runner->queue edge; the file nodes are bigger
    assert_eq!(
        idx.lookup("src/runner.ts", 77),
        std::slice::from_ref(&files)
    );
    // requeue definition, 14 lines
    assert_eq!(idx.lookup("src/queue.ts", 20), [files]);
    assert_eq!(idx.lookup("src/queue.ts", 58), [QUEUE]);
}

#[test]
fn gives_the_caret_in_a_drawn_boxs_body_to_the_box_not_to_the_arrow_into_it() {
    let w = jobrunner();
    let view = view_json("view:v", &[DISPATCH, REQUEUE], json!({}));
    let ex = explainer_with(json!({ "views": [view.clone()] }));
    let m = ExplainerModel::new(&ex, &w.model);
    let graph = derive_graph(&view, &m, &DeriveOptions::default()).unwrap();
    let into = single_edge();
    let edges: Vec<&str> = graph.edges.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(edges, [into.as_str()]);
    let map = derived_edge_map(&graph);
    let idx = build_reverse_index(
        &view_candidates(&view, &m, Some(&graph)).unwrap(),
        &m,
        &FocusOptions {
            derived_edges: Some(&map),
        },
    )
    .unwrap();
    assert_eq!(idx.lookup("src/queue.ts", 20), [REQUEUE]);
    // the call site is still the arrow's own code
    assert_eq!(idx.lookup("src/runner.ts", 77), [into]);
}

// ─── viewCandidates ─────────────────────────────────────────────────────────────────────────────

fn candidates_parts() -> Value {
    json!({
        "concepts": [concept_json("concept:b", vec![]), concept_json("concept:a", vec![])],
        "edges": [edge_json("edge:e", WORKER, QUEUE, vec![], json!({}))],
    })
}

#[test]
fn graph_views_included_nodes_shown_edges_concepts() {
    let w = jobrunner();
    let view = view_json("view:v", &[RUNNER, QUEUE, WORKER], json!({}));
    let ex = explainer_with(candidates_parts());
    let m = ExplainerModel::new(&ex, &w.model);
    let with_view = explainer_with(common::with_over(
        candidates_parts(),
        json!({ "views": [view.clone()] }),
    ));
    let mv = ExplainerModel::new(&with_view, &w.model);
    let graph = derive_graph(&view, &mv, &DeriveOptions::default()).unwrap();
    let cands = view_candidates(&view, &mv, None).unwrap();
    assert_eq!(cands[..3], [QUEUE, RUNNER, WORKER]);
    assert!(cands.iter().any(|id| id == "edge:e"));
    assert!(cands.contains(&files_edge()));
    assert_eq!(cands[cands.len() - 2..], ["concept:a", "concept:b"]);
    // a precomputed graph is reused
    let mut expected: Vec<String> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    expected.extend(graph.edges.iter().map(|e| e.id.clone()));
    expected.extend(["concept:a".to_string(), "concept:b".to_string()]);
    assert_eq!(view_candidates(&view, &m, Some(&graph)).unwrap(), expected);
}

#[test]
fn sequence_views_participants_steps_concepts() {
    let w = jobrunner();
    let ex = explainer_with(candidates_parts());
    let m = ExplainerModel::new(&ex, &w.model);
    let view = common::with_over(
        stored(&common::sequence_view("view:s", &[DISPATCH, QUEUE], vec![])),
        json!({ "steps": [
            { "id": "s:1", "from": DISPATCH, "to": QUEUE, "label": "a", "kind": "call", "anchors": [] },
            { "id": "s:2", "from": QUEUE, "to": DISPATCH, "label": "b", "kind": "return", "anchors": [] },
        ] }),
    );
    assert_eq!(
        view_candidates(&view, &m, None).unwrap(),
        [DISPATCH, QUEUE, "s:1", "s:2", "concept:a", "concept:b"]
    );
}

#[test]
fn does_not_repeat_ids() {
    let w = jobrunner();
    let ex = explainer_with(candidates_parts());
    let m = ExplainerModel::new(&ex, &w.model);
    let view = stored(&common::sequence_view(
        "view:s",
        &[DISPATCH, DISPATCH],
        vec![],
    ));
    assert_eq!(
        view_candidates(&view, &m, None).unwrap(),
        [DISPATCH, "concept:a", "concept:b"]
    );
}

// ─── focus text helper ──────────────────────────────────────────────────────────────────────────

#[test]
fn text_with_fills_unspecified_lines() {
    assert_eq!(text_with(3, &[(2, "x")]), "// 1\nx\n// 3");
}
