//! Port of `packages/core/src/levels.ts`.
//!
//! Levels of an architecture explainer (ARCHITECTURE.md §2, amendment 19): a box with `opens` leads to the
//! view that shows what is inside it (a system map -> the inside of one service -> its code). These helpers
//! find the way down and the way back up.
//!
//! A view is the stored JSON (`&Value`), as the model returns it (PORTING.md, Decisions 1 and 9).

use std::borrow::Cow;

use indexmap::IndexSet;
use serde_json::Value;

use crate::model::ExplainerModel;
use crate::schema::ElementId;
use crate::util::{arr, set_field, str_field};

/// One level above a view: the view that shows a box, and the box that opens the level below.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoomLevel<'a> {
    pub view: &'a Value,
    /// The box in `view` whose `opens` leads one level down.
    pub r#box: ElementId,
}

/// The view a box opens, when the box says and the view exists.
pub fn opens_view<'a>(model: &ExplainerModel<'a>, id: &str) -> Option<&'a Value> {
    model.view(model.node(id)?.opens()?)
}

/// The graph view one level up from `view_id`: the first one (in file order) with a box that opens it.
pub fn parent_level<'a>(model: &ExplainerModel<'a>, view_id: &str) -> Option<ZoomLevel<'a>> {
    for view in model.views() {
        if str_field(view, "type") != Some("graph") || str_field(view, "id") == Some(view_id) {
            continue;
        }
        let opens = |id: &&str| {
            model
                .node(id)
                .is_some_and(|node| node.opens() == Some(view_id))
        };
        let included = arr(view.get("include")).iter().filter_map(Value::as_str);
        if let Some(found) = included.into_iter().find(opens) {
            return Some(ZoomLevel {
                view,
                r#box: found.to_string(),
            });
        }
    }
    None
}

/// The levels above `view_id`, top first ("System map", then "Inside the API service"); empty for a view no
/// box opens. Stops at a cycle (two views that open each other).
pub fn zoom_trail<'a>(model: &ExplainerModel<'a>, view_id: &str) -> Vec<ZoomLevel<'a>> {
    let mut trail: Vec<ZoomLevel<'a>> = Vec::new();
    let mut seen: IndexSet<&str> = IndexSet::from([view_id]);
    let mut level = parent_level(model, view_id);
    while let Some(found) = level {
        // a view the model lists has a string id
        let Some(id) = str_field(found.view, "id") else {
            break;
        };
        if !seen.insert(id) {
            break;
        }
        trail.insert(0, found);
        level = parent_level(model, id);
    }
    trail
}

/// A graph view with some of its boxes opened in place: for each box in `expanded` that the view shows and
/// that opens a graph view, the boxes of that view join this one. The parts of a service (its members, or the
/// folders under it) are then drawn inside the service's box, and their arrows cross its border. A box that is
/// shown only because another was opened can be opened too. The view itself is not changed; nothing is stored.
///
/// `Cow::Borrowed` is TypeScript returning the view it was given: nothing was opened.
pub fn expand_in_place<'v>(
    view: &'v Value,
    model: &ExplainerModel<'_>,
    expanded: &IndexSet<ElementId>,
) -> Cow<'v, Value> {
    let own = arr(view.get("include"));
    if expanded.is_empty() {
        return Cow::Borrowed(view);
    }
    let mut include: Vec<Value> = own.to_vec();
    let mut shown: IndexSet<String> = own
        .iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    let mut opened: IndexSet<String> = IndexSet::new();
    let mut i = 0;
    while i < include.len() {
        let id = include[i].as_str().map(str::to_string);
        i += 1;
        let Some(id) = id else { continue };
        if !expanded.contains(&id) || !opened.insert(id.clone()) {
            continue;
        }
        let Some(inner) = opens_view(model, &id) else {
            continue;
        };
        // `inner.id === view.id`: a view the model lists has a string id
        if str_field(inner, "type") != Some("graph") || inner.get("id") == view.get("id") {
            continue;
        }
        for part in arr(inner.get("include")).iter().filter_map(Value::as_str) {
            if shown.insert(part.to_string()) {
                include.push(Value::String(part.to_string()));
            }
        }
    }
    if include.len() == own.len() {
        return Cow::Borrowed(view);
    }
    // `{ ...view, include }`: `include` was a list in the view, so the key keeps its place
    let mut out = view.clone();
    if let Value::Object(fields) = &mut out {
        set_field(fields, "include", Value::Array(include));
    }
    Cow::Owned(out)
}

/// True when the box opens a graph view whose boxes can be shown inside it (`expand_in_place`).
pub fn can_expand_in_place(model: &ExplainerModel<'_>, id: &str) -> bool {
    opens_view(model, id).is_some_and(|view| str_field(view, "type") == Some("graph"))
}
