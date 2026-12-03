//! Port of `packages/core/test/model.test.ts`, then the model compared with TypeScript: over explainers with
//! malformed entries (`tests/golden/model.cases.json`) and over the committed explainers
//! (`tests/golden/<name>.model.json`).

mod common;

use std::collections::HashSet;
use std::sync::LazyLock;

use common::{
    assert_same_json, concept, edge, explainer_with, graph_view, group, jobrunner, llm,
    sequence_view, stored, user, World,
};
use serde_json::{json, Value};
use xpl_core::util::{js_strict_equal, js_string, js_truthy};
use xpl_core::{
    default_label, parse_id, Concept, Edge, EdgeKind, ElementRef, ElementType, Explainer,
    ExplainerModel, IndexModel, Node, NodeKind, ParsedId, Range, SequenceStep, StepKind,
    SymbolKind, STACK_OVERFLOW_MESSAGE,
};
use xpl_core::{symbol_label, CodeLocation};

static W: LazyLock<World> = LazyLock::new(jobrunner);
const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
const POP: &str = "sym:src/queue.ts#Queue.pop";

fn derived() -> String {
    format!("edge:calls:{DISPATCH}->{POP}")
}

fn step(id: &str, label: &str) -> SequenceStep {
    SequenceStep {
        id: id.to_string(),
        from: DISPATCH.to_string(),
        to: "file:src/queue.ts".to_string(),
        label: label.to_string(),
        kind: StepKind::Call,
        edge: None,
        anchors: Vec::new(),
        summary: None,
        shape: None,
        next: None,
    }
}

/// TypeScript's `build(over)`. A test keeps its explainer until the process ends.
fn build(over: Value) -> ExplainerModel<'static> {
    let mut parts = json!({
        "nodes": [
            stored(&group("grp:scheduling", &["file:src/runner.ts", "file:src/queue.ts"])),
            stored(&group("grp:core", &["grp:scheduling", "file:src/worker.ts"])),
            {
                "id": DISPATCH,
                "kind": "symbol",
                "parent": "file:src/runner.ts",
                "label": "Dispatch loop",
                "summary": "The hot loop.",
                "detail": "Longer text",
                // what `makeAnchor` stores for line 4 of the method; the model does not read it
                "anchors": [{
                    "file": "src/runner.ts",
                    "symbol": "Runner.dispatch",
                    "span": { "from": 4, "to": 4 },
                    "role": "call-site",
                    "hash": "sha256-v2:000000000000",
                }],
                "provenance": { "origin": "llm", "userFields": ["summary"], "commit": "c1" },
            },
            {
                "id": "file:src/queue.ts",
                "kind": "file",
                "parent": "dir:src",
                "label": "",
                "anchors": [],
                "provenance": stored(&llm()),
            },
            {
                "id": "file:src/gone.ts",
                "kind": "file",
                "parent": "dir:src",
                "label": "Gone",
                "anchors": [],
                "provenance": stored(&llm()),
            },
        ],
        "edges": [
            stored(&Edge {
                label: "job.completed".to_string(),
                summary: Some("event".to_string()),
                ..edge("edge:job-completed", "file:src/worker.ts", "file:src/metrics.ts", vec![])
            }),
            stored(&Edge {
                kind: EdgeKind::Calls,
                label: "take next".to_string(),
                ..edge(&derived(), DISPATCH, POP, vec![])
            }),
        ],
        "concepts": [stored(&Concept {
            related: Some(vec![DISPATCH.to_string()]),
            ..concept("concept:retry", vec![])
        })],
        "views": [
            stored(&graph_view("view:overview", &["grp:scheduling"])),
            stored(&sequence_view(
                "view:dispatch",
                &[DISPATCH, "file:src/queue.ts"],
                vec![step("dispatch:1", "pop()"), step("dispatch:2", "ack()")],
            )),
        ],
        "tours": [{ "id": "tour:intro", "title": "Intro", "steps": [] }],
    });
    if let (Value::Object(parts), Value::Object(over)) = (&mut parts, over) {
        parts.extend(over);
    }
    let explainer: &'static Explainer = Box::leak(Box::new(explainer_with(parts)));
    ExplainerModel::new(explainer, &W.model)
}

/// vitest's `toMatchObject`: every key of `part` is in `whole` with a matching value.
#[track_caller]
fn assert_matches(whole: &Value, part: Value) {
    fn matches(whole: &Value, part: &Value) -> bool {
        match (whole, part) {
            (Value::Object(whole), Value::Object(part)) => part
                .iter()
                .all(|(key, value)| whole.get(key).is_some_and(|have| matches(have, value))),
            _ => whole == part,
        }
    }
    assert!(matches(whole, &part), "{whole} does not match {part}");
}

#[track_caller]
fn node_value(m: &ExplainerModel<'_>, id: &str) -> Value {
    m.node(id)
        .unwrap_or_else(|| panic!("{id} is a node"))
        .to_value()
}

fn ids(nodes: &[Value]) -> Vec<&str> {
    nodes
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect()
}

// ─── ExplainerModel nodes ───────────────────────────────────────────────────────────────────────

#[test]
fn derives_structural_nodes_with_default_labels() {
    let m = build(json!({}));
    assert_matches(
        &node_value(&m, "repo"),
        json!({
            "id": "repo",
            "kind": "repo",
            "label": "acme/jobrunner",
            "parent": null,
            "stored": false,
            "structural": true,
            "anchors": [],
            "provenance": { "origin": "static" },
        }),
    );
    assert_matches(
        &node_value(&m, "dir:src/util"),
        json!({ "kind": "dir", "label": "util", "parent": "dir:src" }),
    );
    assert_matches(&node_value(&m, "dir:src"), json!({ "parent": "repo" }));
    assert_matches(
        &node_value(&m, "file:src/worker.ts"),
        json!({ "kind": "file", "label": "worker.ts", "parent": "dir:src" }),
    );
    assert_matches(
        &node_value(&m, "sym:src/queue.ts#Queue.pop"),
        json!({
            "kind": "symbol",
            "label": "Queue.pop", // methods keep Class.method
            "symbolKind": "method",
            "parent": "sym:src/queue.ts#Queue",
        }),
    );
    assert_matches(
        &node_value(&m, "sym:src/runner.ts#backoffDelay"),
        json!({ "label": "backoffDelay", "parent": "file:src/runner.ts" }),
    );
    assert_matches(
        &node_value(&m, "sym:config/default.yaml#retry.maxRetries"),
        json!({
            "label": "maxRetries",
            "symbolKind": "key",
            "parent": "sym:config/default.yaml#retry",
        }),
    );
    assert_matches(
        &node_value(&m, "sym:src/runner.ts#Runner"),
        json!({ "label": "Runner", "symbolKind": "class" }),
    );
    // the typed fields say the same
    let pop = m.node(POP).unwrap();
    assert_eq!(pop.kind, NodeKind::Symbol);
    assert_eq!(pop.label, "Queue.pop");
    assert_eq!(pop.symbol_kind, Some(SymbolKind::Method));
    assert_eq!(pop.parent.as_deref(), Some("sym:src/queue.ts#Queue"));
    assert_eq!(m.node("repo").unwrap().parent, None);
}

#[test]
fn overlays_a_stored_node_on_the_derived_one() {
    let m = build(json!({}));
    let n = m.node(DISPATCH).unwrap();
    assert_matches(
        &n.to_value(),
        json!({
            "label": "Dispatch loop",
            "summary": "The hot loop.",
            "detail": "Longer text",
            "stored": true,
            "structural": true,
            "kind": "symbol",
            "symbolKind": "method",
            "parent": "sym:src/runner.ts#Runner", // structure wins over the stored parent
            "provenance": { "origin": "llm", "userFields": ["summary"], "commit": "c1" },
        }),
    );
    assert_eq!(n.anchors().len(), 1);
    assert_eq!(n.summary(), Some("The hot loop."));
    assert_eq!(n.detail(), Some("Longer text"));
    assert!(n.stored && n.structural);
}

#[test]
fn falls_back_to_the_default_label_when_the_overlays_label_is_empty() {
    let m = build(json!({}));
    assert_matches(
        &node_value(&m, "file:src/queue.ts"),
        json!({ "label": "queue.ts", "stored": true }),
    );
}

#[test]
fn does_not_return_overlays_of_things_that_are_gone_from_the_index() {
    let m = build(json!({}));
    assert_eq!(m.node("file:src/gone.ts"), None);
    assert!(!m.has_node("file:src/gone.ts"));
    assert_eq!(m.node("sym:src/runner.ts#Nope"), None);
    assert_eq!(m.node("dir:nope"), None);
    assert_eq!(m.node("concept:retry"), None);
    assert_eq!(m.node("nonsense"), None);
}

#[test]
fn returns_stored_groups_parent_defaults_to_repo() {
    let m = build(json!({}));
    assert_matches(
        &node_value(&m, "grp:scheduling"),
        json!({
            "kind": "group",
            "parent": "repo",
            "stored": true,
            "structural": false,
            "members": ["file:src/runner.ts", "file:src/queue.ts"],
        }),
    );
    let odd = build(json!({
        "nodes": [
            stored(&Node { parent: Some("dir:nope".to_string()), ..group("grp:x", &[]) }),
            stored(&Node { parent: Some("grp:y".to_string()), ..group("grp:y", &[]) }),
        ],
    }));
    assert_eq!(odd.node("grp:x").unwrap().parent.as_deref(), Some("repo"));
    assert_eq!(odd.parent("grp:y").as_deref(), Some("repo"));
    let in_dir = build(json!({
        "nodes": [stored(&Node { parent: Some("dir:src".to_string()), ..group("grp:x", &[]) })],
    }));
    assert_eq!(in_dir.parent("grp:x").as_deref(), Some("dir:src"));
    assert_eq!(in_dir.node("grp:zzz"), None);
}

/// TypeScript returns the same object twice. The Rust model builds a node on each call (PORTING.md,
/// Decision 9), so what is left of this test is that two calls give equal nodes.
#[test]
fn memoises_nodes() {
    let m = build(json!({}));
    assert_eq!(m.node("dir:src"), m.node("dir:src"));
}

// ─── ExplainerModel structure ───────────────────────────────────────────────────────────────────

#[test]
fn walks_parents_and_ancestors_along_the_structural_chain() {
    let m = build(json!({}));
    assert_eq!(m.parent("repo"), None);
    assert_eq!(m.parent("dir:src").as_deref(), Some("repo"));
    assert_eq!(
        m.parent("file:test/retry.test.ts").as_deref(),
        Some("dir:test")
    );
    assert_eq!(
        m.parent("sym:src/queue.ts#Queue").as_deref(),
        Some("file:src/queue.ts")
    );
    assert_eq!(
        m.parent("sym:src/queue.ts#Queue.pop").as_deref(),
        Some("sym:src/queue.ts#Queue")
    );
    assert_eq!(m.parent("concept:retry"), None);
    assert_eq!(
        m.ancestors("sym:src/util/sleep.ts#sleep"),
        ["file:src/util/sleep.ts", "dir:src/util", "dir:src", "repo"]
    );
    assert!(m.ancestors("repo").is_empty());
    assert!(m.ancestors("dir:nope").is_empty());
    assert_eq!(m.ancestors("grp:scheduling"), ["repo"]);
}

#[test]
fn lists_structural_children_in_order() {
    let m = build(json!({}));
    assert_eq!(m.children("repo"), ["dir:config", "dir:src", "dir:test"]);
    assert_eq!(
        m.children("dir:src"),
        [
            "dir:src/util",
            "file:src/metrics.ts",
            "file:src/queue.ts",
            "file:src/runner.ts",
            "file:src/worker.ts",
        ]
    );
    assert_eq!(
        m.children("file:src/runner.ts"),
        ["sym:src/runner.ts#Runner", "sym:src/runner.ts#backoffDelay"]
    );
    assert_eq!(
        m.children("sym:src/runner.ts#Runner"),
        [
            "sym:src/runner.ts#Runner.start",
            "sym:src/runner.ts#Runner.stop",
            "sym:src/runner.ts#Runner.dispatch",
            "sym:src/runner.ts#Runner.log",
        ]
    );
    assert!(m.children("sym:src/runner.ts#backoffDelay").is_empty());
    assert!(m.children("grp:scheduling").is_empty()); // groups list members, not children
    assert!(m.children("dir:nope").is_empty());
    assert_eq!(
        m.members("grp:core"),
        ["grp:scheduling", "file:src/worker.ts"]
    );
    assert!(m.members("file:src/worker.ts").is_empty());
}

#[test]
fn finds_the_groups_that_contain_an_element_sorted_by_id() {
    let m = build(json!({}));
    let two = build(json!({
        "nodes": [
            stored(&group("grp:b", &["file:src/queue.ts"])),
            stored(&group("grp:a", &["file:src/queue.ts"])),
        ],
    }));
    let containing = |m: &ExplainerModel<'_>, id: &str| -> Vec<String> {
        m.groups_containing(id).into_iter().map(|g| g.id).collect()
    };
    assert_eq!(containing(&two, "file:src/queue.ts"), ["grp:a", "grp:b"]);
    assert_eq!(
        two.group_ids_containing("file:src/queue.ts"),
        ["grp:a", "grp:b"]
    );
    assert!(two.groups_containing("file:src/runner.ts").is_empty());
    assert_eq!(containing(&m, "grp:scheduling"), ["grp:core"]);
}

#[test]
fn subtree_contains_structural_chain_groups_and_their_members_self() {
    let m = build(json!({}));
    assert!(m.subtree_contains("dir:src", "sym:src/queue.ts#Queue.pop"));
    assert!(m.subtree_contains("file:src/queue.ts", "sym:src/queue.ts#Queue.pop"));
    assert!(m.subtree_contains("sym:src/queue.ts#Queue", "sym:src/queue.ts#Queue.pop"));
    assert!(m.subtree_contains("repo", "file:src/queue.ts"));
    assert!(m.subtree_contains("file:src/queue.ts", "file:src/queue.ts"));
    assert!(!m.subtree_contains("sym:src/queue.ts#Queue.pop", "sym:src/queue.ts#Queue"));
    assert!(!m.subtree_contains("dir:test", "file:src/queue.ts"));
    assert!(!m.subtree_contains("file:src/queue.ts", "file:src/runner.ts"));
    // a group's subtree is its members' subtrees, nested groups included
    assert!(m.subtree_contains("grp:scheduling", "sym:src/queue.ts#Queue.pop"));
    assert!(m.subtree_contains("grp:core", "sym:src/queue.ts#Queue.pop"));
    assert!(m.subtree_contains("grp:core", "sym:src/worker.ts#Worker"));
    assert!(!m.subtree_contains("grp:scheduling", "file:src/worker.ts"));
    assert!(!m.subtree_contains("dir:nope", "file:src/queue.ts"));
    assert!(!m.subtree_contains("file:src/queue.ts", "dir:nope"));
}

#[test]
fn subtree_contains_survives_group_cycles() {
    let cyc = build(json!({
        "nodes": [stored(&group("grp:a", &["grp:b"])), stored(&group("grp:b", &["grp:a"]))],
    }));
    assert!(!cyc.subtree_contains("grp:a", "file:src/queue.ts"));
    assert!(cyc.subtree_contains("grp:a", "grp:b"));
    assert_eq!(cyc.ancestors("grp:a"), ["repo"]);
    // asked again (cached): the same answers
    assert!(cyc.subtree_contains("grp:a", "grp:b"));
    assert!(cyc.subtree_contains("grp:b", "grp:a"));
    assert!(!cyc.subtree_contains("grp:a", "file:src/queue.ts"));
}

/// The TypeScript test also counts the calls of `parent` by replacing the method, which only that
/// implementation allows. Ported: asked a thousand times, the answer is the same, and the returned list is
/// the caller's to change.
#[test]
fn ancestors_are_worked_out_once_per_element() {
    let fresh = build(json!({}));
    for _ in 0..1000 {
        assert!(!fresh.subtree_contains("dir:test", POP));
        fresh.ancestors(POP);
    }
    fresh.ancestors(POP).push("x".to_string());
    assert_eq!(
        fresh.ancestors(POP),
        [
            "sym:src/queue.ts#Queue",
            "file:src/queue.ts",
            "dir:src",
            "repo"
        ]
    );
}

#[test]
fn contains_code_does_code_at_file_symbol_lie_inside_an_element() {
    let m = build(json!({}));
    let at = |id: &str, file: &str, symbol: Option<&str>, range: Option<(i64, i64)>| {
        let range = range.map(|(start, end)| Range::lines(start, end));
        m.contains_code(
            id,
            &CodeLocation {
                file,
                symbol,
                range,
            },
        )
    };
    assert!(at("repo", "x", None, None));
    assert!(at("dir:src", "src/queue.ts", None, None));
    assert!(!at("dir:src", "srcx/queue.ts", None, None));
    assert!(at("file:src/queue.ts", "src/queue.ts", None, None));
    assert!(!at("file:src/queue.ts", "src/worker.ts", None, None));
    assert!(at(
        "sym:src/queue.ts#Queue",
        "src/queue.ts",
        Some("Queue.pop"),
        None
    ));
    assert!(!at(
        "sym:src/queue.ts#Queue.pop",
        "src/queue.ts",
        Some("Queue"),
        None
    ));
    assert!(at(
        "sym:src/queue.ts#Queue.pop",
        "src/queue.ts",
        Some("Queue.pop"),
        None
    ));
    assert!(!at(
        "sym:src/queue.ts#Queue.pop",
        "src/queue.ts",
        None,
        None
    )); // no symbol, no range
    assert!(at(
        "sym:src/queue.ts#Queue.pop",
        "src/queue.ts",
        None,
        Some((6, 9))
    ));
    assert!(!at(
        "sym:src/queue.ts#Queue.pop",
        "src/queue.ts",
        None,
        Some((6, 30))
    ));
    assert!(at(
        "grp:scheduling",
        "src/queue.ts",
        Some("Queue.pop"),
        None
    ));
    assert!(at("grp:core", "src/worker.ts", None, None));
    assert!(!at("grp:scheduling", "src/worker.ts", None, None));
    assert!(!at("concept:retry", "src/queue.ts", None, None));
}

// ─── ExplainerModel elements ────────────────────────────────────────────────────────────────────

#[test]
fn tags_each_kind_of_element() {
    let m = build(json!({}));
    let type_of = |id: &str| m.element(id).map(|element| element.element_type());
    assert_eq!(type_of("repo"), Some(ElementType::Node));
    assert_eq!(type_of("grp:scheduling"), Some(ElementType::Node));
    assert_eq!(type_of("sym:src/queue.ts#Queue"), Some(ElementType::Node));
    match m.element("edge:job-completed") {
        Some(ElementRef::Edge { edge, .. }) => assert_eq!(edge["kind"], "emits"),
        other => panic!("not an edge: {other:?}"),
    }
    assert_eq!(type_of("concept:retry"), Some(ElementType::Concept));
    match m.element("dispatch:2") {
        Some(ElementRef::Step {
            index, step, view, ..
        }) => {
            assert_eq!(index, 1);
            assert_eq!(step["label"], "ack()");
            assert_eq!(view["id"], "view:dispatch");
        }
        other => panic!("not a step: {other:?}"),
    }
}

#[test]
fn knows_derivable_edge_ids_when_both_ends_are_nodes() {
    let m = build(json!({}));
    let id = "edge:calls:file:src/runner.ts->file:src/queue.ts";
    assert_eq!(
        m.element(id),
        Some(ElementRef::DerivedEdge {
            id: id.to_string(),
            kind: EdgeKind::Calls,
            from: "file:src/runner.ts".to_string(),
            to: "file:src/queue.ts".to_string(),
        })
    );
    assert!(!m.has_element("edge:calls:file:src/runner.ts->file:src/nope.ts"));
    assert!(m.has_element("edge:calls:grp:scheduling->file:src/worker.ts"));
}

#[test]
fn prefers_a_stored_overlay_on_a_derived_id() {
    let m = build(json!({}));
    match m.element(&derived()) {
        Some(ElementRef::Edge { edge, .. }) => assert_eq!(edge["label"], "take next"),
        other => panic!("not a stored edge: {other:?}"),
    }
}

#[test]
fn returns_undefined_for_unknown_malformed_and_render_only_ids() {
    let m = build(json!({}));
    for id in [
        "nope",
        "concept:missing",
        "edge:missing",
        "dispatch:9",
        "ghost:file:src/queue.ts",
        "view:overview",
        "tour:intro",
    ] {
        assert_eq!(m.element(id), None, "{id}");
        assert_eq!(m.element_type(id), None, "{id}");
    }
}

#[test]
fn looks_up_edges_concepts_views_tours_and_steps() {
    let m = build(json!({}));
    assert_eq!(
        m.edge("edge:job-completed").unwrap()["label"],
        "job.completed"
    );
    assert_eq!(m.edge("edge:nope"), None);
    assert_eq!(
        m.concept("concept:retry").unwrap()["related"],
        json!([DISPATCH])
    );
    assert_eq!(m.view("view:overview").unwrap()["type"], "graph");
    assert_eq!(m.tour("tour:intro").unwrap()["title"], "Intro");
    assert_eq!(m.step("dispatch:1").map(|step| step.index), Some(0));
    assert_eq!(m.step_view_id("dispatch:2"), Some("view:dispatch"));
    assert_eq!(m.step_view_id("nope:1"), None);
    assert_eq!(m.stored_edges().len(), 2);
    assert_eq!(m.concepts().len(), 1);
    assert_eq!(m.views().len(), 2);
    assert_eq!(m.tours().len(), 1);
    let groups: Vec<Value> = m.groups().iter().map(|&group| group.clone()).collect();
    assert_eq!(ids(&groups), ["grp:core", "grp:scheduling"]);
}

#[test]
fn labels_any_element() {
    let m = build(json!({}));
    assert_eq!(m.label(DISPATCH), "Dispatch loop");
    assert_eq!(m.label("edge:job-completed"), "job.completed");
    assert_eq!(m.label(&derived()), "take next");
    assert_eq!(
        m.label("edge:calls:file:src/runner.ts->file:src/queue.ts"),
        "calls"
    );
    assert_eq!(m.label("concept:retry"), "retry");
    assert_eq!(m.label("dispatch:1"), "pop()");
    assert_eq!(m.label("who-knows"), "who-knows");
    let unlabeled = build(json!({
        "edges": [stored(&Edge {
            label: String::new(),
            kind: EdgeKind::Custom,
            ..edge("edge:x", "repo", "repo", vec![])
        })],
    }));
    assert_eq!(unlabeled.label("edge:x"), "custom");
}

#[test]
fn keeps_the_first_of_duplicated_ids() {
    let dup = build(json!({
        "concepts": [
            stored(&Concept { label: "first".to_string(), ..concept("concept:a", vec![]) }),
            stored(&Concept { label: "second".to_string(), ..concept("concept:a", vec![]) }),
        ],
    }));
    assert_eq!(dup.concept("concept:a").unwrap()["label"], "first");
}

#[test]
fn tolerates_a_hand_edited_explainer_with_missing_arrays() {
    let explainer = explainer_with(json!({ "nodes": null, "views": null }));
    assert_eq!(explainer.get("nodes"), None);
    let partial = ExplainerModel::new(&explainer, &W.model);
    assert_eq!(partial.node("repo").unwrap().label, "acme/jobrunner");
    assert!(partial.groups().is_empty());
    assert!(partial.views().is_empty());
}

/// In Rust the model takes an `IndexModel`; a raw `SymbolIndex` becomes one with `IndexModel::new`.
#[test]
fn accepts_a_raw_symbol_index() {
    let explainer = explainer_with(json!({}));
    let index = IndexModel::new(W.index.clone());
    let raw = ExplainerModel::new(&explainer, &index);
    assert_eq!(raw.node("file:src/queue.ts").unwrap().label, "queue.ts");
}

// ─── default labels ─────────────────────────────────────────────────────────────────────────────

#[test]
fn names_symbols_by_their_last_path_segment_methods_by_the_last_two() {
    assert_eq!(
        symbol_label("Runner.dispatch", SymbolKind::Method),
        "Runner.dispatch"
    );
    assert_eq!(
        symbol_label("NS.Runner.dispatch", SymbolKind::Method),
        "Runner.dispatch"
    );
    assert_eq!(symbol_label("outer.inner", SymbolKind::Function), "inner");
    assert_eq!(symbol_label("workers.0.name", SymbolKind::Key), "name");
    assert_eq!(symbol_label("solo", SymbolKind::Function), "solo");
    assert_eq!(symbol_label("foo~2", SymbolKind::Function), "foo~2");
    // a Ruby singleton method (`def self.run` in `module Jobrunner`) is named as it is called
    assert_eq!(
        symbol_label("Jobrunner.self.run", SymbolKind::Method),
        "Jobrunner.run"
    );
    assert_eq!(
        symbol_label("A.Jobrunner.self.run", SymbolKind::Method),
        "Jobrunner.run"
    );
}

#[test]
fn default_label_handles_every_structural_id_and_falls_back_to_the_id() {
    assert_eq!(default_label("repo", &W.model, "acme/x"), "acme/x");
    assert_eq!(default_label("dir:src/util", &W.model, "r"), "util");
    assert_eq!(
        default_label("file:src/queue.ts", &W.model, "r"),
        "queue.ts"
    );
    assert_eq!(
        default_label("sym:src/queue.ts#Queue.pop", &W.model, "r"),
        "Queue.pop"
    );
    assert_eq!(
        default_label("sym:src/queue.ts#Ghost.gone", &W.model, "r"),
        "gone"
    );
    assert_eq!(default_label("grp:x", &W.model, "r"), "grp:x");
}

// ─── user provenance survives the overlay ───────────────────────────────────────────────────────

#[test]
fn keeps_a_user_authored_overlays_provenance() {
    let m = build(json!({
        "nodes": [{
            "id": "file:src/queue.ts",
            "kind": "file",
            "parent": "dir:src",
            "label": "Q",
            "anchors": [],
            "provenance": stored(&user()),
        }],
    }));
    assert_eq!(
        m.node("file:src/queue.ts").unwrap().provenance(),
        &json!({ "origin": "user" })
    );
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// `Some(message)` when TypeScript threw where this answer would be.
fn thrown(answer: &Value) -> Option<&str> {
    answer.as_object()?.get("throws")?.as_str()
}

fn strings(list: &[impl AsRef<str>]) -> Value {
    json!(list.iter().map(AsRef::as_ref).collect::<Vec<&str>>())
}

fn location(place: &Value) -> CodeLocation<'_> {
    CodeLocation {
        file: place["file"].as_str().expect("a file"),
        symbol: place.get("symbol").and_then(Value::as_str),
        range: place.get("range").map(|range| {
            Range::lines(
                range["startLine"].as_i64().expect("a line"),
                range["endLine"].as_i64().expect("a line"),
            )
        }),
    }
}

/// The model's lists and what it says about every id, against what TypeScript said.
///
/// Where TypeScript overflowed its stack the Rust model answers, so there is nothing to compare; what is
/// checked instead is that TypeScript throws exactly for the ids that `looping_groups` names.
fn check_model(m: &ExplainerModel<'_>, answers: &Value, name: &str) {
    let lists = answers["lists"].get(0).unwrap_or(&answers["lists"]);
    let list_ids = |entries: &[&Value]| -> Value {
        json!(entries
            .iter()
            .map(|entry| entry["id"].clone())
            .collect::<Vec<Value>>())
    };
    assert_same_json(&list_ids(m.stored_edges()), &lists["storedEdges"], name);
    assert_same_json(&list_ids(m.concepts()), &lists["concepts"], name);
    assert_same_json(&list_ids(m.views()), &lists["views"], name);
    assert_same_json(&list_ids(m.tours()), &lists["tours"], name);
    assert_same_json(&list_ids(m.groups()), &lists["groups"], name);

    let looping: HashSet<&str> = m.looping_groups().iter().copied().collect();
    assert_eq!(m.stack_overflow().is_some(), !looping.is_empty(), "{name}");
    let answers_about = answers["ids"].as_array().expect("ids");
    let mut threw: HashSet<&str> = HashSet::new();
    for answer in answers_about {
        let id = answer["id"].as_str().expect("an id");
        let what = format!("{name}: {id}");
        let in_loop = looping.contains(id);
        // `hasNode(from) && hasNode(to)` of an id that reads as a derived edge and is not a stored one
        let ends_loop = match parse_id(id) {
            ParsedId::DerivedEdge { from, to, .. } if m.edge(id).is_none() => {
                looping.contains(from) || (m.has_node(from) && looping.contains(to))
            }
            _ => false,
        };
        let holder_loops = m
            .group_ids_containing(id)
            .iter()
            .any(|group| looping.contains(group));
        // compares one answer, or checks that TypeScript threw for the reason the Rust model gives
        let check = |field: &str, loops: bool, actual: Value| {
            let expected = &answer[field];
            match thrown(expected) {
                Some(message) => {
                    assert_eq!(message, STACK_OVERFLOW_MESSAGE, "{what}: {field}");
                    assert!(
                        loops,
                        "{what}: {field} throws in TypeScript, no loop in Rust"
                    );
                }
                None => {
                    assert!(!loops, "{what}: {field} does not throw in TypeScript");
                    assert_same_json(&actual, expected, &format!("{what}: {field}"));
                }
            }
        };
        if thrown(&answer["node"]).is_some() {
            threw.insert(id);
        }

        let node = m.node(id);
        assert_eq!(node.is_some(), m.has_node(id), "{what}");
        if let Some(node) = &node {
            assert_eq!(node.parent, m.parent(id), "{what}");
            assert_eq!(node.id, id, "{what}");
        }
        check(
            "node",
            in_loop,
            node.map_or(Value::Null, |node| node.to_value()),
        );
        check(
            "has",
            in_loop || ends_loop,
            json!([m.has_node(id), m.has_element(id)]),
        );
        let element = m.element(id);
        let element_type = element.as_ref().map(ElementRef::element_type);
        assert_eq!(element_type, m.element_type(id), "{what}");
        check(
            "type",
            in_loop || ends_loop,
            element_type.map_or(Value::Null, |t| json!(t.as_str())),
        );
        if thrown(&answer["type"]).is_none() {
            let ends = match &element {
                Some(ElementRef::DerivedEdge { kind, from, to, .. }) => {
                    json!([kind.as_str(), from, to])
                }
                _ => Value::Null,
            };
            assert_same_json(&ends, &answer["derived"], &what);
        }
        check("parent", in_loop, json!(m.parent(id)));
        check("children", false, strings(&m.children(id)));
        check("members", false, strings(m.members(id)));
        check("ancestors", in_loop, strings(&m.ancestors(id)));
        check("groups", false, strings(m.group_ids_containing(id)));
        let containing: Vec<String> = m.groups_containing(id).into_iter().map(|g| g.id).collect();
        check("containing", holder_loops, strings(&containing));
        check("label", in_loop || ends_loop, json!(m.label(id)));
        check("stepView", false, json!(m.step_view_id(id)));
        check("step", false, json!(m.step(id).map(|step| step.index)));
    }
    assert_eq!(
        threw, looping,
        "{name}: the groups TypeScript cannot look up"
    );
}

fn check_subtree_and_code(m: &ExplainerModel<'_>, answers: &Value, wheres: &[Value], name: &str) {
    let looping: HashSet<&str> = m.looping_groups().iter().copied().collect();
    let all: Vec<&str> = answers["ids"]
        .as_array()
        .expect("ids")
        .iter()
        .map(|answer| answer["id"].as_str().expect("an id"))
        .collect();
    let rows = |section: &str| -> (Option<&Value>, &[Value]) {
        let rows = answers[section].as_array().expect("rows");
        match rows.first() {
            Some(first) if first.is_object() => (Some(first), &rows[1..]),
            _ => (None, rows),
        }
    };

    let (head, subtree) = rows("subtree");
    let inside: Vec<&str> = match head {
        Some(head) => common::strings(&head["inside"]),
        None => all.clone(),
    };
    for row in subtree {
        let holder = row[0].as_str().expect("a holder");
        let actual: String = inside
            .iter()
            .map(|&id| {
                // TypeScript works out the ancestors of `id` first, and overflows on a parent loop
                if holder != id && looping.contains(id) {
                    '!'
                } else if m.subtree_contains(holder, id) {
                    '1'
                } else {
                    '0'
                }
            })
            .collect();
        assert_eq!(
            actual,
            row[1].as_str().expect("bits"),
            "{name}: subtree of {holder}"
        );
    }

    let (head, contains) = rows("containsCode");
    let wheres: &[Value] = match head {
        Some(head) => head["wheres"].as_array().expect("wheres"),
        None => wheres,
    };
    for row in contains {
        let holder = row[0].as_str().expect("a holder");
        let actual: String = wheres
            .iter()
            .map(|place| {
                if m.contains_code(holder, &location(place)) {
                    '1'
                } else {
                    '0'
                }
            })
            .collect();
        assert_eq!(
            actual,
            row[1].as_str().expect("bits"),
            "{name}: code in {holder}"
        );
    }
}

#[test]
fn a_model_over_malformed_entries_answers_as_typescript_does() {
    let index = common::small_index();
    let wheres = common::model_cases("wheres");
    let models = common::model_cases("models");
    assert!(models.len() >= 12);
    for case in &models {
        let name = case["name"].as_str().expect("a name");
        let explainer = Explainer::from_value(case["explainer"].clone()).expect("an object");
        let m = ExplainerModel::new(&explainer, &index);
        check_model(&m, case, name);
        check_subtree_and_code(&m, case, &wheres, name);
    }
}

/// PORTING.md, Decision 7 and 9: where two stored groups name each other as `parent`, TypeScript overflows
/// its stack on every lookup that walks up from them. The Rust model answers, and says which groups those
/// are, so that a caller can give the error TypeScript gives.
#[test]
fn groups_in_a_parent_loop_are_looked_up_without_overflow_and_named() {
    let index = common::small_index();
    let models = common::model_cases("models");
    let case = models
        .iter()
        .find(|case| case["name"] == "groups in each other, as parents")
        .expect("the case");
    let explainer = Explainer::from_value(case["explainer"].clone()).expect("an object");
    let m = ExplainerModel::new(&explainer, &index);
    // a, b: each other's parent; c: under a; x -> y -> z -> x. A group that is its own parent is no loop
    // in TypeScript either (its parent reads as "repo").
    assert_eq!(
        m.looping_groups(),
        ["grp:a", "grp:b", "grp:c", "grp:x", "grp:y", "grp:z"]
    );
    assert_eq!(
        m.stack_overflow().map(|error| error.message),
        Some(STACK_OVERFLOW_MESSAGE.to_string())
    );
    assert!(m.has_node("grp:a"));
    assert_eq!(m.parent("grp:a").as_deref(), Some("grp:b"));
    assert_eq!(m.parent("grp:c").as_deref(), Some("grp:a"));
    // the walk up stops at the first group it has seen
    assert_eq!(m.ancestors("grp:a"), ["grp:b"]);
    assert_eq!(m.ancestors("grp:c"), ["grp:a", "grp:b"]);
    assert_eq!(m.ancestors("grp:x"), ["grp:y", "grp:z"]);
    assert_eq!(m.parent("grp:self").as_deref(), Some("repo"));
    assert_eq!(m.label("grp:c"), "c");
    assert!(m.subtree_contains("grp:b", "grp:c"));
    assert!(!m.subtree_contains("grp:c", "grp:b"));

    let fine = Explainer::from_value(json!({})).expect("an object");
    let fine = ExplainerModel::new(&fine, &index);
    assert!(fine.looping_groups().is_empty());
    assert_eq!(fine.stack_overflow(), None);
}

#[test]
fn the_models_of_the_committed_explainers_answer_as_typescript_does() {
    for golden in common::golden_models() {
        let m = ExplainerModel::new(&golden.explainer, &golden.index);
        assert!(m.looping_groups().is_empty(), "{}", golden.name);
        check_model(&m, &golden.answers, &golden.name);
        check_subtree_and_code(&m, &golden.answers, &[], &golden.name);
    }
}

// ─── JavaScript's conversions of loose JSON (util.rs), default labels ───────────────────────────

/// `null` in the golden file stands for `undefined`; any other entry is JSON text.
fn loose(text: &Value) -> Option<Value> {
    text.as_str()
        .map(|text| serde_json::from_str(text).expect("JSON text"))
}

#[test]
fn loose_values_convert_as_javascript_converts_them() {
    let cases = common::model_cases("loose").remove(0);
    for case in cases["values"].as_array().expect("values") {
        let value = loose(&case[0]);
        assert_eq!(
            js_string(value.as_ref()),
            case[1].as_str().unwrap(),
            "String({})",
            case[0]
        );
        assert_eq!(js_truthy(value.as_ref()), case[2], "Boolean({})", case[0]);
    }
    for case in cases["strictEqual"].as_array().expect("strictEqual") {
        let (a, b) = (loose(&case[0]), loose(&case[1]));
        assert_eq!(
            js_strict_equal(a.as_ref(), b.as_ref()),
            case[2],
            "{} === {}",
            case[0],
            case[1]
        );
    }
}

#[test]
fn default_labels_are_the_ones_typescript_gives() {
    let cases = common::model_cases("loose").remove(0);
    for case in cases["symbolLabel"].as_array().expect("symbolLabel") {
        let kind = SymbolKind::parse(case[1].as_str().unwrap()).expect("a symbol kind");
        assert_eq!(
            symbol_label(case[0].as_str().unwrap(), kind),
            case[2],
            "{case}"
        );
    }
    let index = common::small_index();
    for case in cases["defaultLabel"].as_array().expect("defaultLabel") {
        assert_eq!(
            default_label(case[0].as_str().unwrap(), &index, "acme/small"),
            case[1],
            "{case}"
        );
    }
}
