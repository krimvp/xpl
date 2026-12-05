//! The graph half of one test of `packages/core/test/sketch.test.ts`: the map marks sketch boxes
//! (`Node.sketch`), and an arrow between two of them is drawn.
//!
//! The TypeScript tests build their explainer with `applyPatch`. Until apply.rs is ported, the applied
//! explainer comes from `tests/golden/graph.cases.json` ("applied"), where the TypeScript recorder stores what
//! `applyPatch` made of the same patch.
//!
//! Left for the ports of apply.ts and validate.ts: that the patch and the explainer have no issues (the
//! first lines of the test below), "hold no members or anchors: a box that is code is not a sketch", "are
//! groups only" and "an arrow from a sketch box to code still needs evidence at the code end".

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
