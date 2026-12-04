//! Port of `packages/core/src/sequence.ts`.
//!
//! Small helpers for sequence views (used by the viewer): step and participant lookups, frames
//! resolved to step index ranges with their nesting depth, and participant labels.
//!
//! A view, a frame and a step are the stored JSON (`&Value`): validation calls these on views it has not
//! accepted yet, so every field is read as loosely as the TypeScript reads it.

use serde::Serialize;
use serde_json::Value;

use crate::ids::{parse_id, ParsedId};
use crate::index_model::base_name;
use crate::model::ExplainerModel;
use crate::schema::ElementId;
use crate::util::{arr, js_strict_equal, js_string};
use crate::Error;

fn steps(view: &Value) -> &[Value] {
    arr(view.get("steps"))
}

/// Position of a step in `view.steps`, or `None` (TypeScript: -1).
pub fn step_index(view: &Value, step_id: &str) -> Option<usize> {
    steps(view)
        .iter()
        .position(|step| step.get("id").and_then(Value::as_str) == Some(step_id))
}

/// `stepIndex` for an id read from a frame or an arm, which can be anything: `step?.id === stepId`. A
/// missing id (`None`) finds the first step that has none.
fn step_position(view: &Value, step_id: Option<&Value>) -> Option<usize> {
    steps(view)
        .iter()
        .position(|step| js_strict_equal(step.get("id"), step_id))
}

/// A frame with the step positions it spans and how deeply it is nested.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedFrame<'a> {
    pub frame: &'a Value,
    /// Index (into `view.steps`) of the first step inside the frame.
    pub from: usize,
    /// Index of the last step inside the frame (inclusive).
    pub to: usize,
    /// 0 = outermost. A frame is nested in every frame whose step range contains its own.
    pub depth: usize,
    /// The arms of an `alt` frame, top to bottom; [] when it has none, or when they do not split its steps.
    pub arms: Vec<ResolvedArm>,
}

/// An arm of an `alt` frame with the step positions it spans (inclusive).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedArm {
    pub label: String,
    pub from: usize,
    pub to: usize,
}

/// The arms of a frame that spans the steps `from`..`to`, as step positions: [] when it has none, else the arms,
/// or what is wrong with them (validation reports it; the diagram then draws the frame without lines). Arms
/// belong to an `alt` frame, two or more, and split its steps top to bottom with no gap and no overlap.
///
/// `Err` is the text TypeScript returns in place of the list.
pub fn frame_arms(
    view: &Value,
    frame: &Value,
    from: usize,
    to: usize,
) -> Result<Vec<ResolvedArm>, String> {
    let Some(arms) = frame.get("arms") else {
        return Ok(Vec::new());
    };
    let text = |value: &Value, field: &str| js_string(value.get(field));
    if frame.get("kind").and_then(Value::as_str) != Some("alt") {
        return Err(format!(
            "only an alt frame has arms ({} is a {})",
            text(frame, "id"),
            text(frame, "kind")
        ));
    }
    let Some(arms) = arms.as_array() else {
        return Err("arms must be an array".to_string());
    };
    if arms.len() < 2 {
        return Err("an alt frame has two or more arms (with one, it is an opt frame)".to_string());
    }
    let mut out: Vec<ResolvedArm> = Vec::new();
    for (n, arm) in arms.iter().enumerate() {
        let which = format!("arm {} of {}", n + 1, text(frame, "id"));
        let Some(label) = arm.get("label").and_then(Value::as_str) else {
            return Err(format!(
                "{which} must be an object {{label, fromStep, toStep}}"
            ));
        };
        let start = step_position(view, arm.get("fromStep"));
        let end = step_position(view, arm.get("toStep"));
        let (Some(start), Some(end)) = (start, end) else {
            let missing = if start.is_none() {
                format!("fromStep \"{}\"", text(arm, "fromStep"))
            } else {
                format!("toStep \"{}\"", text(arm, "toStep"))
            };
            return Err(format!(
                "{which}: {missing} is not a step of {}",
                text(view, "id")
            ));
        };
        let last = n == arms.len() - 1;
        let expected = match out.last() {
            Some(before) => before.to + 1,
            None => from,
        };
        if start != expected || end < start || (last && end != to) {
            // `steps(view)[expected]?.id ?? "a step inside the frame"`
            let first = match steps(view).get(expected).and_then(|step| step.get("id")) {
                None | Some(Value::Null) => "a step inside the frame".to_string(),
                id => js_string(id),
            };
            let mut message = format!(
                "{which} runs {}..{}: the arms split the frame's steps ({}..{}) top to bottom, with no gap \
                 and no overlap, so it must start at {first}",
                text(arm, "fromStep"),
                text(arm, "toStep"),
                text(frame, "fromStep"),
                text(frame, "toStep"),
            );
            if last {
                message.push_str(&format!(" and end at {}", text(frame, "toStep")));
            }
            return Err(message);
        }
        out.push(ResolvedArm {
            label: label.to_string(),
            from: start,
            to: end,
        });
    }
    Ok(out)
}

/// Frames resolved to inclusive step index ranges. Frames whose steps are unknown, or whose
/// `fromStep` comes after `toStep`, are dropped. Sorted by start (then longer first, then stored
/// order). Of two frames with the same range, the one stored first is the outer.
///
/// `Err` for a frame that is `null`: TypeScript reads `frame.fromStep` and throws this `TypeError`
/// (`validateExplainer` on `frames: [null]` ends that way).
pub fn resolve_frames(view: &Value) -> Result<Vec<ResolvedFrame<'_>>, Error> {
    struct Entry<'a> {
        frame: &'a Value,
        from: usize,
        to: usize,
        order: usize,
        arms: Vec<ResolvedArm>,
    }
    let mut resolved: Vec<Entry<'_>> = Vec::new();
    for (order, frame) in arr(view.get("frames")).iter().enumerate() {
        if frame.is_null() {
            return Err(Error::new(
                "Cannot read properties of null (reading 'fromStep')",
            ));
        }
        let from = step_position(view, frame.get("fromStep"));
        let to = step_position(view, frame.get("toStep"));
        let (Some(from), Some(to)) = (from, to) else {
            continue;
        };
        if from > to {
            continue;
        }
        let arms = frame_arms(view, frame, from, to).unwrap_or_default();
        resolved.push(Entry {
            frame,
            from,
            to,
            order,
            arms,
        });
    }
    let contains = |outer: &Entry<'_>, inner: &Entry<'_>| {
        outer.order != inner.order
            && outer.from <= inner.from
            && inner.to <= outer.to
            && (outer.from < inner.from || outer.to > inner.to || outer.order < inner.order)
    };
    let depths: Vec<usize> = resolved
        .iter()
        .map(|entry| {
            resolved
                .iter()
                .filter(|other| contains(other, entry))
                .count()
        })
        .collect();
    let mut entries: Vec<(Entry<'_>, usize)> = resolved.into_iter().zip(depths).collect();
    entries.sort_by(|(a, _), (b, _)| {
        a.from
            .cmp(&b.from)
            .then(b.to.cmp(&a.to))
            .then(a.order.cmp(&b.order))
    });
    Ok(entries
        .into_iter()
        .map(|(entry, depth)| ResolvedFrame {
            frame: entry.frame,
            from: entry.from,
            to: entry.to,
            depth,
            arms: entry.arms,
        })
        .collect())
}

/// A lifeline's id and its display label: an entry of what `participant_labels` returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ParticipantLabel {
    pub id: ElementId,
    pub label: String,
}

/// Display labels of the lifelines, left to right. Two participants with the same label get a
/// qualifier (a file: its last two path segments; a symbol: its file's name) so they can be told apart.
///
/// A participant that is not a string is left out. TypeScript throws a `TypeError` on most of them (a
/// number, `null`, an object); only the viewer calls this, on a view it shows.
pub fn participant_labels(view: &Value, model: &ExplainerModel<'_>) -> Vec<ParticipantLabel> {
    let ids: Vec<&str> = arr(view.get("participants"))
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let labels: Vec<String> = ids.iter().map(|id| model.label(id)).collect();
    let duplicated = |label: &str| labels.iter().filter(|other| *other == label).count() > 1;
    ids.iter()
        .zip(&labels)
        .map(|(id, label)| {
            let label = if !duplicated(label) {
                label.clone()
            } else {
                match parse_id(id) {
                    ParsedId::File { path } | ParsedId::Dir { path } => {
                        let parts: Vec<&str> = path.split('/').collect();
                        parts[parts.len().saturating_sub(2)..].join("/")
                    }
                    ParsedId::Symbol { file, .. } => format!("{label} ({})", base_name(file)),
                    _ => id.to_string(),
                }
            };
            ParticipantLabel {
                id: id.to_string(),
                label,
            }
        })
        .collect()
}
