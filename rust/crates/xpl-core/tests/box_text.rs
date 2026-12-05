//! On a view whose boxes carry their summary (`GraphView.boxText: "summary"`), the derived graph hands each
//! box its summary.
//!
//! The applied explainer comes from `tests/golden/graph.cases.json` ("applied"): what `applyPatch` made of
//! the patch. `validate_waiting.rs` checks the patch itself.

mod common;

use common::{graph_of, jobrunner};
use serde_json::{json, Value};
use xpl_core::{Explainer, ExplainerModel};

#[test]
fn gives_each_box_of_a_summary_view_its_summary_and_none_on_other_views() {
    let w = jobrunner();
    let cases = common::golden_list("graph.cases.json", "applied");
    let case = cases
        .iter()
        .find(|case| case["name"] == "box-text")
        .unwrap();
    let ex = Explainer::from_value(case["explainer"].clone()).expect("an object");
    let model = ExplainerModel::new(&ex, &w.model);
    let nodes_of = |id: &str| -> Vec<Value> {
        graph_of(model.view(id).expect("a view"), &model, &Default::default())["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| json!([n["id"], n["summary"]]))
            .collect()
    };
    assert_eq!(
        nodes_of("view:cards"),
        [
            json!(["file:src/queue.ts", "Holds the jobs waiting to run."]),
            json!(["file:src/worker.ts", null]),
        ]
    );
    assert_eq!(
        nodes_of("view:plain"),
        [
            json!(["file:src/queue.ts", null]),
            json!(["file:src/worker.ts", null]),
        ]
    );
}
