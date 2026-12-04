//! Port of `packages/core/src/flow.ts`.
//!
//! A view and its steps are the stored JSON (`&Value`); a flow is worked out for views that validation has
//! not accepted too, so fields are read as loosely as the TypeScript reads them.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::{json, Value};

use crate::schema::FlowLinkKind;
use crate::sequence::resolve_frames;
use crate::util::{arr, js_string, js_truthy, str_field};
use crate::Error;

/// A stage of a `ProcessFlow`.
///
/// Field order: as `processFlow` writes it (`shape` before `frames`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FlowStage<'a> {
    pub step: &'a Value,
    /// `"stage"`, `"decision"` or `"terminal"`: the step's stored `shape` when it has one (as stored, so
    /// anything in a view that is not valid), else worked out from its links.
    pub shape: Value,
    pub frames: Vec<String>,
}

/// A transition of a `ProcessFlow`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FlowTransition {
    pub id: String,
    pub from: String,
    /// Absent for a `return` link without a step: back up one level, to whoever made the call.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The link's stored `label`: a string in a valid view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<Value>,
    /// A transition that changes the level of a recursive function (`FlowLink.kind`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<FlowLinkKind>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProcessFlow<'a> {
    pub stages: Vec<FlowStage<'a>>,
    pub transitions: Vec<FlowTransition>,
    pub projected: bool,
}

fn link_kind(link: &Value) -> Option<FlowLinkKind> {
    str_field(link, "kind").and_then(FlowLinkKind::parse)
}

/// A link that changes the level of a recursion (`recurse`, `return`): see `FlowLink.kind`.
pub fn level_link(link: Option<&Value>) -> bool {
    link.is_some_and(|link| link_kind(link).is_some())
}

/// `Err` only where `resolve_frames` gives one (a frame that is `null`).
pub fn process_flow(view: &Value) -> Result<ProcessFlow<'_>, Error> {
    // `step && typeof step.id === "string"`
    let steps: Vec<(&Value, &str)> = arr(view.get("steps"))
        .iter()
        .filter_map(|step| Some((step, str_field(step, "id")?)))
        .collect();
    let known: HashSet<&str> = steps.iter().map(|(_, id)| *id).collect();
    let frames = resolve_frames(view)?;
    let stages = steps
        .iter()
        .enumerate()
        .map(|(index, (step, _))| FlowStage {
            step,
            // a step is a choice when it has more than one way on at its own level
            shape: match step.get("shape") {
                None | Some(Value::Null) => {
                    let ways = arr(step.get("next"))
                        .iter()
                        .filter(|link| !level_link(Some(link)))
                        .count();
                    json!(if ways > 1 { "decision" } else { "stage" })
                }
                Some(shape) => shape.clone(),
            },
            frames: frames
                .iter()
                .filter(|frame| frame.from <= index && index <= frame.to)
                .map(|resolved| {
                    let text = |field: &str| js_string(resolved.frame.get(field));
                    format!("{}: {}", text("kind"), text("label"))
                })
                .collect(),
        })
        .collect();
    let mut transitions: Vec<FlowTransition> = Vec::new();
    for (index, (step, id)) in steps.iter().enumerate() {
        // the next step in the list, as a link `{ step }`
        let following = steps
            .get(index + 1)
            .map(|(_, next)| json!({ "step": next }));
        let given = step.get("next").and_then(Value::as_array);
        let is = |link: &Value, kind: FlowLinkKind| link_kind(link) == Some(kind);
        let terminal = str_field(step, "shape") == Some("terminal");
        // a terminal ends its path at this level; the call may still return to its caller
        let mut next: Vec<&Value> = given
            .into_iter()
            .flatten()
            .filter(|link| !terminal || is(link, FlowLinkKind::Return))
            .collect();
        // a step without links goes on to the next one. A recursive call does not end the step either:
        // with nothing else, it goes on to the next one
        let goes_on = !terminal
            && given.is_none_or(|given| {
                !given.is_empty() && given.iter().all(|link| is(link, FlowLinkKind::Recurse))
            });
        if goes_on {
            next.extend(following.as_ref());
        }
        let targets = next.into_iter().filter(|target| {
            js_truthy(Some(target))
                && match target.get("step") {
                    None => is(target, FlowLinkKind::Return),
                    Some(to) => to.as_str().is_some_and(|to| known.contains(to)),
                }
        });
        for (i, target) in targets.enumerate() {
            let to = str_field(target, "step");
            transitions.push(FlowTransition {
                id: format!("{id}->{}:{i}", to.unwrap_or("caller")),
                from: id.to_string(),
                to: to.map(str::to_string),
                label: target.get("label").cloned(),
                kind: link_kind(target),
            });
        }
    }
    Ok(ProcessFlow {
        stages,
        transitions,
        projected: str_field(view, "type") == Some("sequence"),
    })
}
