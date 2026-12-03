//! `process_flow` and `level_link` (flow.ts).
//!
//! `packages/core/test` has no file for flow.ts. Two tests of `recursion-via.test.ts` assert on
//! `processFlow`; their flow halves are ported here, and their validation halves belong to the port of
//! `validate.ts`. The rest compares with TypeScript: flow and sequence views of every shape
//! (`tests/golden/model.cases.json`) and the views of the committed explainers.

mod common;

use common::{assert_same_json, sequence_view, stored};
use serde_json::{json, Value};
use xpl_core::{
    level_link, process_flow, ExplainerModel, FlowLinkKind, SequenceStep, SequenceViewType,
    StepKind,
};

const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
const QUEUE: &str = "file:src/queue.ts";

/// TypeScript's `flow(steps)` of `recursion-via.test.ts`, as the view: each entry of `steps` is put over a
/// step `walk:<n>`. The anchors of the steps are left out (only validation reads them).
fn flow(over: Value) -> Value {
    let steps: Vec<SequenceStep> = (1..=over.as_array().expect("steps").len())
        .map(|n| SequenceStep {
            id: format!("walk:{n}"),
            from: DISPATCH.to_string(),
            to: DISPATCH.to_string(),
            label: format!("Stage {n}"),
            kind: StepKind::Call,
            edge: None,
            anchors: Vec::new(),
            summary: None,
            shape: None,
            next: None,
        })
        .collect();
    let mut view = sequence_view("view:walk", &[DISPATCH, QUEUE], steps);
    view.r#type = SequenceViewType::Flow;
    let mut view = stored(&view);
    for (n, over) in over.as_array().expect("steps").iter().enumerate() {
        for (key, value) in over.as_object().expect("a step") {
            view["steps"][n][key] = value.clone();
        }
    }
    view
}

type Transition = (String, Option<String>, Option<FlowLinkKind>);

fn transitions(view: &Value) -> Vec<Transition> {
    process_flow(view)
        .expect("no frame is null")
        .transitions
        .into_iter()
        .map(|transition| (transition.from, transition.to, transition.kind))
        .collect()
}

fn transition(from: &str, to: Option<&str>, kind: Option<FlowLinkKind>) -> Transition {
    (from.to_string(), to.map(str::to_string), kind)
}

// ─── flow: recurse and return links (recursion-via.test.ts) ─────────────────────────────────────

#[test]
fn are_transitions_with_their_kind_a_step_with_only_a_recurse_link_still_goes_on() {
    let recursive = flow(json!([
        {
            "shape": "decision",
            "next": [
                { "step": "walk:2", "label": "yes" },
                { "step": "walk:4", "label": "no" },
            ],
        },
        { "next": [{ "step": "walk:1", "kind": "recurse", "label": "the child" }] },
        { "shape": "terminal", "next": [{ "step": "walk:2", "kind": "return", "label": "found" }] },
        { "shape": "terminal" },
    ]));
    assert_eq!(
        transitions(&recursive),
        [
            transition("walk:1", Some("walk:2"), None),
            transition("walk:1", Some("walk:4"), None),
            transition("walk:2", Some("walk:1"), Some(FlowLinkKind::Recurse)),
            transition("walk:2", Some("walk:3"), None),
            transition("walk:3", Some("walk:2"), Some(FlowLinkKind::Return)),
        ]
    );
    // a recurse link and one way on is not a choice
    assert_eq!(process_flow(&recursive).unwrap().stages[1].shape, "stage");
}

#[test]
fn a_return_may_leave_out_its_step_back_to_the_caller() {
    let back = flow(json!([
        { "next": [{ "step": "walk:1", "kind": "recurse" }] },
        { "shape": "terminal", "next": [{ "kind": "return", "label": "found" }] },
    ]));
    assert_eq!(
        transitions(&back),
        [
            transition("walk:1", Some("walk:1"), Some(FlowLinkKind::Recurse)),
            transition("walk:1", Some("walk:2"), None),
            transition("walk:2", None, Some(FlowLinkKind::Return)),
        ]
    );
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// `{ throws: message }` when TypeScript threw where this answer would be.
fn thrown(answer: &Value) -> Option<&str> {
    answer.as_object()?.get("throws")?.as_str()
}

fn check_flow(view: &Value, answer: &Value, what: &str) {
    match process_flow(view) {
        Ok(flow) => assert_same_json(&serde_json::to_value(&flow).unwrap(), &answer["flow"], what),
        // a frame that is `null`: the message of TypeScript's TypeError
        Err(error) => assert_eq!(
            Some(error.message.as_str()),
            thrown(&answer["flow"]),
            "{what}"
        ),
    }
}

#[test]
fn views_of_every_shape_become_the_flow_typescript_makes() {
    let views = common::model_cases("views");
    let mut stages = 0;
    let mut thrown_for_null = 0;
    for answer in &views {
        let view = &answer["input"];
        check_flow(view, answer, &view["id"].to_string());
        match process_flow(view) {
            Ok(flow) => stages += flow.stages.len(),
            Err(_) => thrown_for_null += 1,
        }
    }
    assert!(stages >= 40, "{stages} stages");
    assert_eq!(thrown_for_null, 1, "the view with a null frame");
}

/// A sequence view has no links: its flow is its steps in order (`projected`). Each fixture explainer has
/// one; xpl's own explainer, compared where `regenerate.sh` built its index, has flow views too.
#[test]
fn the_views_of_the_committed_explainers_become_the_flow_typescript_makes() {
    let mut projected = 0;
    for golden in common::golden_models() {
        let model = ExplainerModel::new(&golden.explainer, &golden.index);
        let views = model.views().iter().filter(|view| view["type"] != "graph");
        let answers = golden.answers["sequence"].as_array().expect("sequence");
        for (view, answer) in views.zip(answers) {
            assert_eq!(view["id"], answer["view"]);
            check_flow(view, answer, &format!("{}: {}", golden.name, view["id"]));
            if process_flow(view).unwrap().projected {
                projected += 1;
            }
        }
    }
    assert!(projected >= 3, "{projected} sequence views");
}

#[test]
fn level_links_are_recurse_and_return() {
    let cases = common::model_cases("loose").remove(0);
    for case in cases["levelLink"].as_array().expect("levelLink") {
        // `null` stands for `undefined`; any other entry is JSON text
        let link: Option<Value> = case[0]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap());
        assert_eq!(level_link(link.as_ref()), case[1], "{case}");
    }
}
