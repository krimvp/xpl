//! The tests of `packages/core/test/recursion-via.test.ts` ("edges: via") that need no validation and no
//! patch: what `hopRefs` finds for a hop, and how an edge with `via` is drawn and focused.
//!
//! Elsewhere: the flow halves of "are transitions with their kind; a step with only a recurse link still
//! goes on" and "a return may leave out its step (back to the caller); no other link may" are in `flow.rs`.
//!
//! Left for the ports of validate.ts and apply.ts (they assert on `validateExplainer` or `applyPatch`):
//! "validates, and a terminal may return to its caller", "rejects an unknown kind and other links out of a
//! terminal", "rejects a link to a step that is not in the view", "warns when a recurse link points
//! forward", "are accepted by a patch, also in stepsUpdate", "takes code-first or diagram", "warns when the
//! first anchor is not in the step's from, naming the participant that holds it", "is quiet for an answer
//! that comes back to the part whose code it is", "is quiet when the code is in from, and in a sequence
//! view", "needs anchors at both ends of a hop the index does not show", "must name nodes that exist, other
//! than the ends", "is accepted by a patch, and cleared by null", and the validation halves of the two flow
//! tests and of "needs no anchors when the index shows every hop".

mod common;

use common::{by_id, edge_json, explainer_with, graph_of, jobrunner, view_json};
use serde_json::{json, Value};
use xpl_core::{hop_refs, Explainer, ExplainerModel};

const START: &str = "sym:src/runner.ts#Runner.start";
const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
const POP: &str = "sym:src/queue.ts#Queue.pop";

/// TypeScript's `via()`: `Runner.start` reaches `Queue.pop` through `Runner.dispatch`.
fn via() -> Explainer {
    explainer_with(json!({
        "edges": [edge_json("edge:start-pops", START, POP, vec![], json!({ "kind": "calls", "via": [DISPATCH] }))],
        "views": [view_json("view:map", &[START, POP], json!({}))],
    }))
}

/// The validation half (`errors(via())` is empty) belongs to the port of validate.ts.
#[test]
fn needs_no_anchors_when_the_index_shows_every_hop() {
    let w = jobrunner();
    let ex = via();
    assert_eq!(
        hop_refs(&ExplainerModel::new(&ex, &w.model), START, DISPATCH).len(),
        1
    );
}

#[test]
fn is_drawn_as_one_arrow_that_knows_what_it_passes_through_its_code_the_hops_references() {
    let w = jobrunner();
    let ex = via();
    let model = ExplainerModel::new(&ex, &w.model);
    let graph = graph_of(model.views()[0], &model, &Default::default());
    let arrow = by_id(&graph["edges"], "edge:start-pops").unwrap();
    assert_eq!(
        arrow["via"],
        json!([{ "id": DISPATCH, "label": model.label(DISPATCH) }])
    );
    let code: Vec<Value> = arrow["anchors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| json!([a["file"], a["symbol"], a["role"]]))
        .collect();
    assert!(code.contains(&json!(["src/runner.ts", "Runner.start", "call-site"])));
    // the references through Runner.dispatch are the arrow, not stubs to a ghost Runner.dispatch
    assert!(graph["stubs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| !s["ghost"].as_str().unwrap().contains("Runner.dispatch")));
}
