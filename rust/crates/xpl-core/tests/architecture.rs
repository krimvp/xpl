//! The tests of `packages/core/test/architecture.test.ts` that derive a graph: "the system map" (2), and the
//! graph half of "adds the boxes of the view it opens to this one, without changing the view", whose other
//! half is in `levels.rs` with the three other tests about levels.
//!
//! The TypeScript tests build their explainer with `applyPatch`. Until apply.rs is ported, the applied
//! explainer comes from `tests/golden/model.cases.json` ("applied"), as in `levels.rs`.
//!
//! Left for the ports of apply.ts and validate.ts, the five tests of "role, tech and opens":
//! "are stored, and a box with a role needs no members", "go on a box of code too, and null clears them",
//! "reject an unknown role and an opens that names no view", "still ask a plain group for members, and warn
//! about a box that points at no code", "let an llm arrow end at an outside system: its anchors are the
//! evidence at that end".

mod common;

use common::{assert_match, by_id, graph_of, jobrunner};
use indexmap::IndexSet;
use serde_json::{json, Value};
use xpl_core::{expand_in_place, Explainer, ExplainerModel};

const RUNNER: &str = "file:src/runner.ts";
const QUEUE: &str = "file:src/queue.ts";
const WORKER: &str = "file:src/worker.ts";
const METRICS: &str = "file:src/metrics.ts";

/// TypeScript's `applied(PATCH)`.
fn applied() -> Explainer {
    let cases = common::model_cases("applied");
    let case = cases
        .iter()
        .find(|case| case["name"] == "PATCH")
        .expect("the applied PATCH");
    Explainer::from_value(case["explainer"].clone()).expect("an object")
}

fn stored(graph: &Value) -> Vec<&Value> {
    graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["stored"] == true)
        .collect()
}

// ─── the system map ─────────────────────────────────────────────────────────────────────────────

#[test]
fn shows_the_service_as_one_box_with_one_arrow_for_the_arrows_of_its_parts() {
    let w = jobrunner();
    let ex = applied();
    let model = ExplainerModel::new(&ex, &w.model);
    let system = model.view("view:system").expect("the system view");
    let graph = graph_of(system, &model, &Default::default());
    let boxes: Vec<Value> = graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| json!([n["id"], n["role"], n["tech"], n["opens"]]))
        .collect();
    assert_eq!(
        boxes,
        [
            json!(["grp:app", "service", "TypeScript", "view:inside"]),
            json!(["grp:db", "database", "PostgreSQL", null]),
        ]
    );
    let stored = stored(&graph);
    assert_eq!(stored.len(), 1);
    assert_match(
        stored[0],
        &json!({ "from": "grp:app", "to": "grp:db", "count": 2 }),
    );
    // two different labels make none; both arrows' anchors are kept
    assert_eq!(stored[0].get("label"), None);
    let mut files: Vec<&str> = stored[0]["anchors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["file"].as_str().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["src/queue.ts", "src/worker.ts"]);
}

#[test]
fn shows_each_parts_own_arrow_on_the_map_of_the_inside() {
    let w = jobrunner();
    let ex = applied();
    let model = ExplainerModel::new(&ex, &w.model);
    let inside = model.view("view:inside").expect("the inside view");
    let graph = graph_of(inside, &model, &Default::default());
    let arrows: Vec<Value> = stored(&graph)
        .iter()
        .map(|e| json!([e["from"], e["to"], e["label"]]))
        .collect();
    assert_eq!(
        arrows,
        [
            json!([QUEUE, "grp:db", "stores jobs"]),
            json!([WORKER, "grp:db", "reads jobs"]),
        ]
    );
}

// ─── opening a box in place ─────────────────────────────────────────────────────────────────────

/// The graph half of the TypeScript test; `levels.rs` has what it says about the view.
#[test]
fn adds_the_boxes_of_the_view_it_opens_to_this_one_without_changing_the_view() {
    let w = jobrunner();
    let ex = applied();
    let model = ExplainerModel::new(&ex, &w.model);
    let system = model.view("view:system").expect("the system view");
    let expanded: IndexSet<String> = IndexSet::from(["grp:app".to_string()]);
    let opened = expand_in_place(system, &model, &expanded);
    assert_eq!(
        opened["include"],
        json!(["grp:app", "grp:db", RUNNER, QUEUE, WORKER, METRICS])
    );
    // the parts are members of the service: drawn inside its box, their arrows cross its border
    let graph = graph_of(&opened, &model, &Default::default());
    assert_eq!(by_id(&graph["nodes"], QUEUE).unwrap()["parent"], "grp:app");
    assert_eq!(
        by_id(&graph["nodes"], "grp:app").unwrap()["container"],
        true
    );
    let arrows: Vec<Value> = stored(&graph)
        .iter()
        .map(|e| json!([e["from"], e["to"]]))
        .collect();
    assert_eq!(
        arrows,
        [json!([QUEUE, "grp:db"]), json!([WORKER, "grp:db"])]
    );
    // the derived graph says which boxes can be opened in place
    let plain = graph_of(system, &model, &Default::default());
    assert_eq!(
        by_id(&plain["nodes"], "grp:app").unwrap()["expandable"],
        true
    );
}
