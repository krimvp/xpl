//! The map marks sketch boxes (`Node.sketch`), and an arrow between two of them is drawn.
//!
//! The applied explainer comes from `tests/golden/graph.cases.json` ("applied"): what `applyPatch` made of
//! the patch. `validate_waiting.rs` checks the patch and the explainer.

mod common;

use common::{graph_of, jobrunner};
use serde_json::{json, Value};
use xpl_core::{Explainer, ExplainerModel};

#[test]
fn need_no_code_and_neither_does_an_arrow_between_two_of_them_the_map_marks_them() {
    let w = jobrunner();
    let cases = common::golden_list("graph.cases.json", "applied");
    let case = cases.iter().find(|case| case["name"] == "sketch").unwrap();
    let ex = Explainer::from_value(case["explainer"].clone()).expect("an object");
    let model = ExplainerModel::new(&ex, &w.model);
    let graph = graph_of(model.views()[0], &model, &Default::default());
    let list = |part: &str, key: &str| -> Vec<Value> {
        graph[part]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| json!([entry["id"], entry[key]]))
            .collect()
    };
    assert_eq!(
        list("nodes", "sketch"),
        [json!(["grp:client", true]), json!(["grp:runner", true])]
    );
    assert_eq!(
        list("edges", "resolution"),
        [json!(["edge:submits", "llm"])]
    );
}
