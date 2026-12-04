//! Port of `packages/core/src/user-edits.ts`.
//!
//! Bounded field edits and conditional inverses. Undo is another user patch, never an artifact replacement.
//!
//! What differs from TypeScript in shape:
//!
//! - **Edits are JSON.** `apply_user_edits` takes the edits as the viewer sends them (any value; it checks
//!   them at the trust boundary) and returns the inverse edits as JSON, `{ collection, id, before, after }`.
//!   `make_user_edit` and `make_graph_edits` return [`UserEdit`]s; `UserEdit::to_value` is the JSON to send.
//! - **What TypeScript throws is an `Err`.** [`UserEditFailure::Edit`] is a `UserEditError` (a refusal: the
//!   server answers 409 when `conflict`, else 400); [`UserEditFailure::Thrown`] is anything else TypeScript
//!   throws: what `applyPatch` and `deriveGraph` throw, and V8's `TypeError`s for a stored view whose
//!   `include`, `hidden` or `layout` is not what its type says.
//! - TypeScript checks the collection of an edit with `String(raw.collection)`, so `["nodes"]` passes the
//!   check; such an edit then looks its id up as a concept and patches `nodes`. That is reproduced: the
//!   collection is compared as TypeScript compares it everywhere it does.

use serde_json::{json, Value};

use crate::anchors::TextCache;
use crate::apply::{apply_patch, Actor, ApplyOptions};
use crate::graph::{derive_graph, DeriveOptions};
use crate::ids::{parse_id, ParsedId};
use crate::index_model::IndexModel;
use crate::model::ExplainerModel;
use crate::schema::{Explainer, NodeKind};
use crate::string_enum;
use crate::util::{
    cmp, deep_equal, is_record, js_entries, js_strict_equal, js_string, js_trim, set_field,
    utf16_len, JsonMap,
};
use crate::validate::IssueSeverity;
use crate::Error;

string_enum! {
    /// `UserEdit["collection"]`.
    pub enum EditCollection {
        Nodes = "nodes",
        Edges = "edges",
        Concepts = "concepts",
        Views = "views",
        Groups = "groups",
    }
}

/// One bounded edit: the fields it changes, as they were and as they become. Missing optional fields are
/// represented by null, matching the patch contract.
#[derive(Clone, Debug, PartialEq)]
pub struct UserEdit {
    pub collection: EditCollection,
    pub id: String,
    pub before: JsonMap,
    pub after: JsonMap,
}

impl UserEdit {
    /// The edit as the viewer sends it: `{ collection, id, before, after }`.
    pub fn to_value(&self) -> Value {
        json!({
            "collection": self.collection.as_str(),
            "id": self.id,
            "before": self.before,
            "after": self.after,
        })
    }
}

/// TypeScript's `UserEditError`: an edit refused at the boundary or by a conflict with a newer artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserEditError {
    pub message: String,
    pub conflict: bool,
}

/// What `applyUserEdits`, `makeUserEdit` and `makeGraphEdits` throw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserEditFailure {
    /// A `UserEditError`.
    Edit(UserEditError),
    /// Anything else TypeScript throws (its message).
    Thrown(Error),
}

impl UserEditFailure {
    pub fn message(&self) -> &str {
        match self {
            UserEditFailure::Edit(error) => &error.message,
            UserEditFailure::Thrown(error) => &error.message,
        }
    }
}

impl From<Error> for UserEditFailure {
    fn from(error: Error) -> UserEditFailure {
        UserEditFailure::Thrown(error)
    }
}

fn refuse<T>(message: impl Into<String>) -> Result<T, UserEditFailure> {
    Err(UserEditFailure::Edit(UserEditError {
        message: message.into(),
        conflict: false,
    }))
}

fn conflict<T>(message: impl Into<String>) -> Result<T, UserEditFailure> {
    Err(UserEditFailure::Edit(UserEditError {
        message: message.into(),
        conflict: true,
    }))
}

fn type_error<T>(message: impl Into<String>) -> Result<T, UserEditFailure> {
    Err(UserEditFailure::Thrown(Error::new(message)))
}

/// The collection of an edit as TypeScript holds it: `name` is `String(collection)`, and `exact` says
/// whether the value is that string (`collection === name`), which is what every comparison asks.
#[derive(Clone, Debug)]
struct Collection {
    name: EditCollection,
    exact: bool,
    raw: Value,
}

impl Collection {
    fn of(name: EditCollection) -> Collection {
        Collection {
            name,
            exact: true,
            raw: Value::String(name.as_str().to_string()),
        }
    }

    /// `collection === name`.
    fn is(&self, name: EditCollection) -> bool {
        self.exact && self.name == name
    }
}

fn keys(value: &Value) -> Vec<&str> {
    match value {
        Value::Object(map) => js_entries(map)
            .into_iter()
            .map(|(key, _)| key.as_str())
            .collect(),
        _ => Vec::new(),
    }
}

/// `Object.keys(value).sort().join(",")`.
fn sorted_keys(value: &Value) -> String {
    let mut names = keys(value);
    names.sort_by(|a, b| cmp(a, b));
    names.join(",")
}

fn fields(
    value: &Value,
    collection: &Collection,
    group_snapshot: bool,
) -> Result<(), UserEditFailure> {
    let Value::Object(map) = value else {
        return refuse("An edit needs changed fields.");
    };
    if map.is_empty() {
        return refuse("An edit needs changed fields.");
    }
    if collection.is(EditCollection::Groups) {
        if keys(value).join(",") != "node" {
            return refuse("A group existence edit needs only node.");
        }
        let node = &value["node"];
        if !node.is_null() {
            fields(node, &Collection::of(EditCollection::Nodes), true)?;
            let good = is_record(node)
                && node["label"].is_string()
                && node["parent"].is_string()
                && node["members"].is_array()
                && node["anchors"].is_array();
            if !good {
                return refuse("A group needs label, parent, members and anchors.");
            }
        }
        return Ok(());
    }
    for (name, field) in js_entries(map) {
        let name = name.as_str();
        if collection.is(EditCollection::Views) {
            if name == "layout" && (field.is_null() || is_layout(field)) {
                continue;
            }
            if (name == "include" || name == "hidden")
                && ((name == "hidden" && field.is_null()) || string_ids(field))
            {
                continue;
            }
            return refuse(format!("Invalid or unsupported graph edit field: {name}."));
        }
        if name == "anchors"
            && field
                .as_array()
                .is_some_and(|list| list.len() <= 64 && list.iter().all(is_record))
        {
            continue;
        } else if name == "related" && collection.is(EditCollection::Concepts) {
            if field.is_null()
                || field
                    .as_array()
                    .is_some_and(|list| list.iter().all(Value::is_string))
            {
                continue;
            }
        } else if ["label", "summary", "detail"].contains(&name) {
            if field.is_null() && name != "label" {
                continue;
            }
            if field.is_string() {
                continue;
            }
        } else if collection.is(EditCollection::Nodes) {
            if name == "members" && string_ids(field) {
                continue;
            }
            if group_snapshot
                && ["parent", "role", "tech", "opens"].contains(&name)
                && field.is_string()
            {
                continue;
            }
        }
        return refuse(format!("Invalid or unsupported edit field: {name}."));
    }
    Ok(())
}

/// A layout: at most 10000 positions, each exactly `{ x, y }` with numbers.
fn is_layout(field: &Value) -> bool {
    let Value::Object(positions) = field else {
        return false;
    };
    positions.len() <= 10000
        && positions.values().all(|pos| {
            is_record(pos)
                && sorted_keys(pos) == "x,y"
                && pos["x"].is_number()
                && pos["y"].is_number()
        })
}

fn string_ids(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|list| list.len() <= 10000 && list.iter().all(Value::is_string))
}

/// `explainer[list].find((e) => e.id === id)`, with V8's errors for a list that is not one and an entry
/// that is `null`.
fn find_stored<'e>(
    explainer: &'e Explainer,
    list: &str,
    id: &str,
) -> Result<Option<&'e Value>, UserEditFailure> {
    match explainer.0.get(list) {
        Some(Value::Array(entries)) => {
            for entry in entries {
                if entry.is_null() {
                    return type_error("Cannot read properties of null (reading 'id')");
                }
                if entry.get("id").and_then(Value::as_str) == Some(id) {
                    return Ok(Some(entry));
                }
            }
            Ok(None)
        }
        None => type_error("Cannot read properties of undefined (reading 'find')"),
        Some(Value::Null) => type_error("Cannot read properties of null (reading 'find')"),
        Some(_) => type_error(format!("explainer.{list}.find is not a function")),
    }
}

/// Existence preconditions inspect the whole group, so undo cannot erase later enrichment.
fn group_value(explainer: &Explainer, id: &str) -> Result<Value, UserEditFailure> {
    if !matches!(parse_id(id), ParsedId::Group { .. }) {
        return refuse("Only group nodes support existence edits.");
    }
    let Some(node) = find_stored(explainer, "nodes", id)? else {
        return Ok(Value::Null);
    };
    let mut out = JsonMap::new();
    for (key, value) in entries_of(node)? {
        if !["id", "kind", "provenance"].contains(&key.as_str()) {
            let value = edit_value(&key, &value)?;
            set_field(&mut out, &key, value);
        }
    }
    Ok(Value::Object(out))
}

/// `Object.entries(value)`: an object's own entries (in JavaScript's order), a string's characters under
/// their UTF-16 index, a list's items under theirs, nothing for a number or a boolean; `null` throws.
fn entries_of(value: &Value) -> Result<Vec<(String, Value)>, UserEditFailure> {
    Ok(match value {
        Value::Object(map) => js_entries(map)
            .into_iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        Value::String(text) => {
            let mut out = Vec::new();
            let mut at = 0;
            for ch in text.chars() {
                out.push((at.to_string(), Value::String(ch.to_string())));
                at += ch.len_utf16();
            }
            out
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(at, item)| (at.to_string(), item.clone()))
            .collect(),
        Value::Null => return type_error("Cannot convert undefined or null to object"),
        _ => Vec::new(),
    })
}

/// `Object.fromEntries(entries)`: a later entry with the same key replaces the value, in the first one's place.
fn from_entries(entries: Vec<(String, Value)>) -> Value {
    let mut out = JsonMap::new();
    for (key, value) in entries {
        set_field(&mut out, &key, value);
    }
    // an object with integer-like keys lists them first, as JavaScript does
    let ordered: JsonMap = js_entries(&out)
        .into_iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Value::Object(ordered)
}

/// Resolution is a cache, not an author edit; keep every evidence hash and coordinate.
fn edit_value(name: &str, value: &Value) -> Result<Value, UserEditFailure> {
    match (name, value) {
        ("anchors", Value::Array(anchors)) => {
            let mut out = Vec::new();
            for anchor in anchors {
                let kept = entries_of(anchor)?
                    .into_iter()
                    .filter(|(key, _)| key != "resolved")
                    .collect();
                out.push(from_entries(kept));
            }
            Ok(Value::Array(out))
        }
        _ => Ok(value.clone()),
    }
}

/// The item an edit changes, as an object: `item[name]` is `value.get(name)`.
fn target(
    explainer: &Explainer,
    index: &IndexModel,
    collection: &Collection,
    id: &str,
) -> Result<Value, UserEditFailure> {
    let model = ExplainerModel::new(explainer, index);
    let item = if collection.is(EditCollection::Nodes) {
        model.node(id).map(|node| node.to_value())
    } else if collection.is(EditCollection::Edges) {
        find_stored(explainer, "edges", id)?.cloned()
    } else if collection.is(EditCollection::Views) {
        model.view(id).cloned()
    } else {
        model.concept(id).cloned()
    };
    let Some(item) = item else {
        return conflict(format!(
            "Cannot edit missing {} item {id}.",
            js_string(Some(&collection.raw))
        ));
    };
    if collection.is(EditCollection::Views)
        && item.get("type").and_then(Value::as_str) != Some("graph")
    {
        return refuse("Only stored graph views support graph edits.");
    }
    Ok(item)
}

/// The fields `before` of an edit that sets `after`: the item's own values, `null` where it has none.
fn make_edit(
    explainer: &Explainer,
    index: &IndexModel,
    collection: &Collection,
    id: &str,
    after: &Value,
) -> Result<JsonMap, UserEditFailure> {
    fields(after, collection, false)?;
    if collection.is(EditCollection::Groups) {
        let mut before = JsonMap::new();
        before.insert("node".to_string(), group_value(explainer, id)?);
        return Ok(before);
    }
    let item = target(explainer, index, collection, id)?;
    if collection.is(EditCollection::Nodes)
        && after.get("members").is_some()
        && !matches!(parse_id(id), ParsedId::Group { .. })
    {
        return refuse("Structural graph fields can only edit groups.");
    }
    let mut before = JsonMap::new();
    for name in keys(after) {
        let value = match item.get(name) {
            Some(value) if !value.is_null() => value,
            _ => &Value::Null,
        };
        let value = edit_value(name, value)?;
        set_field(&mut before, name, value);
    }
    Ok(before)
}

/// Capture the effective fields shown to the author, including defaults of structural nodes.
pub fn make_user_edit(
    explainer: &Explainer,
    index: &IndexModel,
    collection: EditCollection,
    id: &str,
    after: &JsonMap,
) -> Result<UserEdit, UserEditFailure> {
    let after_value = Value::Object(after.clone());
    let before = make_edit(
        explainer,
        index,
        &Collection::of(collection),
        id,
        &after_value,
    )?;
    Ok(UserEdit {
        collection,
        id: id.to_string(),
        before,
        after: after.clone(),
    })
}

/// What `applyUserEdits` returns: the explainer and, for undo, the inverse edits as JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct AppliedUserEdits {
    pub explainer: Explainer,
    pub inverse: Vec<Value>,
}

const COLLECTIONS: [EditCollection; 5] = [
    EditCollection::Nodes,
    EditCollection::Edges,
    EditCollection::Concepts,
    EditCollection::Views,
    EditCollection::Groups,
];

/// Validate at the trust boundary, check touched fields, then use core's normal provenance and validation.
pub fn apply_user_edits(
    explainer: &Explainer,
    input: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
) -> Result<AppliedUserEdits, UserEditFailure> {
    let raws = match input {
        Value::Array(raws) if !raws.is_empty() && raws.len() <= 32 => raws,
        _ => return refuse("Expected between 1 and 32 bounded edits."),
    };
    let mut patch = JsonMap::new();
    // (collection, id, before: the fields of raw.after, after: what they were)
    let mut inverse: Vec<(Collection, String, Value, JsonMap)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in raws {
        let name = raw
            .get("collection")
            .map(|c| js_string(Some(c)))
            .unwrap_or_else(|| "undefined".to_string());
        let collection = COLLECTIONS.into_iter().find(|c| c.as_str() == name);
        let id = raw.get("id").and_then(Value::as_str);
        let (Some(collection), Some(id), true) = (collection, id, is_record(raw)) else {
            return refuse("Expected only collection, id, before and after for each edit.");
        };
        if sorted_keys(raw) != "after,before,collection,id" || utf16_len(id) > 200 {
            return refuse("Expected only collection, id, before and after for each edit.");
        }
        let collection = Collection {
            name: collection,
            exact: raw["collection"].is_string(),
            raw: raw["collection"].clone(),
        };
        let (before, after) = (&raw["before"], &raw["after"]);
        fields(before, &collection, false)?;
        fields(after, &collection, false)?;
        if collection.is(EditCollection::Groups)
            && before["node"].is_null() == after["node"].is_null()
        {
            return refuse("A group existence edit must create or remove one group.");
        }
        if sorted_keys(before) != sorted_keys(after) {
            return refuse("Before and after must name the same fields.");
        }
        let key = format!("{}:{id}", collection.name.as_str());
        if seen.contains(&key) {
            return refuse(format!("Duplicate edit target: {id}."));
        }
        seen.push(key);
        let current = make_edit(explainer, index, &collection, id, after)?;
        for name in keys(before) {
            let given = edit_value(name, &before[name])?;
            if !current.get(name).is_some_and(|now| deep_equal(now, &given)) {
                return conflict(format!(
                    "{id}: {name} changed since this edit. Reload and inspect it before saving."
                ));
            }
        }
        // The bounded fields were checked above; applyPatch checks their schema and reference semantics.
        if collection.is(EditCollection::Groups) {
            if after["node"].is_null() {
                push(&mut patch, "remove", json!(id));
            } else {
                push(&mut patch, "nodes", with_id(id, None, &after["node"]));
            }
        } else if collection.is(EditCollection::Views) {
            push(&mut patch, "views", with_id(id, Some("graph"), after));
        } else {
            push(
                &mut patch,
                collection.name.as_str(),
                with_id(id, None, after),
            );
        }
        inverse.push((collection, id.to_string(), after.clone(), current));
    }
    let opts = ApplyOptions { actor: Actor::User };
    let result = apply_patch(explainer, &Value::Object(patch), index, texts, &opts)?;
    if !result.ok {
        let first = result
            .issues
            .iter()
            .find(|issue| issue.severity == IssueSeverity::Error);
        return refuse(first.map_or("Edit rejected.", |issue| issue.message.as_str()));
    }
    let mut edits = Vec::new();
    for (collection, id, before, after) in inverse {
        // find/base-path normalization and generated hashes belong to the actual stored result.
        let before = make_edit(&result.explainer, index, &collection, &id, &before)?;
        let mut edit = JsonMap::new();
        edit.insert("collection".to_string(), collection.raw);
        edit.insert("id".to_string(), Value::String(id));
        edit.insert("before".to_string(), Value::Object(before));
        edit.insert("after".to_string(), Value::Object(after));
        edits.push(Value::Object(edit));
    }
    Ok(AppliedUserEdits {
        explainer: result.explainer,
        inverse: edits,
    })
}

/// `(patch[list] ??= []).push(entry)`.
fn push(patch: &mut JsonMap, list: &str, entry: Value) {
    match patch.get_mut(list) {
        Some(Value::Array(entries)) => entries.push(entry),
        _ => {
            patch.insert(list.to_string(), Value::Array(vec![entry]));
        }
    }
}

/// `{ id, type?, ...fields }`.
fn with_id(id: &str, view_type: Option<&str>, fields: &Value) -> Value {
    let mut out = JsonMap::new();
    out.insert("id".to_string(), json!(id));
    if let Some(view_type) = view_type {
        out.insert("type".to_string(), json!(view_type));
    }
    if let Value::Object(map) = fields {
        for (key, value) in js_entries(map) {
            set_field(&mut out, key, value.clone());
        }
    }
    Value::Object(out)
}

/// `GraphEdit`: an explicit author action on a stored map.
#[derive(Clone, Debug, PartialEq)]
pub enum GraphEdit {
    Group {
        id: String,
        label: String,
        members: Vec<String>,
    },
    Ungroup {
        id: String,
    },
    Hide {
        ids: Vec<String>,
    },
    Restore {
        ids: Vec<String>,
    },
    /// `position` is `{ x, y }` as the viewer sends it.
    Pin {
        id: String,
        position: Value,
    },
    Reset {
        ids: Option<Vec<String>>,
    },
}

/// `list.includes(item)` on a stored value: a list by SameValueZero, a string by substring; anything else
/// throws as V8 does, naming the expression `what`.
fn js_includes(list: Option<&Value>, item: &str, what: &str) -> Result<bool, UserEditFailure> {
    match list {
        Some(Value::Array(items)) => Ok(items.iter().any(|x| x.as_str() == Some(item))),
        Some(Value::String(text)) => Ok(text.contains(item)),
        None => type_error("Cannot read properties of undefined (reading 'includes')"),
        Some(Value::Null) => type_error("Cannot read properties of null (reading 'includes')"),
        Some(_) => type_error(format!("{what}.includes is not a function")),
    }
}

/// `[...value]`: a list's items, a string's characters; anything else throws V8's message, which names the
/// expression `what`.
fn js_spread_items(value: &Value, what: &str) -> Result<Vec<Value>, UserEditFailure> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(text) => Ok(text
            .chars()
            .map(|ch| Value::String(ch.to_string()))
            .collect()),
        _ => type_error(format!("{what} is not iterable")),
    }
}

/// `[...new Set(values)]`: an object or a list is only ever equal to itself.
fn set_of(values: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for value in values {
        let primitive = !(value.is_object() || value.is_array());
        if primitive
            && out
                .iter()
                .any(|seen| js_strict_equal(Some(seen), Some(&value)))
        {
            continue;
        }
        out.push(value);
    }
    out
}

fn after_of(field: &str, value: Value) -> JsonMap {
    let mut after = JsonMap::new();
    after.insert(field.to_string(), value);
    after
}

/// Explicit author actions patch the stored map; opening another level stays navigation.
pub fn make_graph_edits(
    explainer: &Explainer,
    index: &IndexModel,
    view_id: &str,
    action: &GraphEdit,
) -> Result<Vec<UserEdit>, UserEditFailure> {
    let model = ExplainerModel::new(explainer, index);
    let view = match model.view(view_id) {
        Some(view) if view.get("type").and_then(Value::as_str) == Some("graph") => view,
        _ => return refuse("Choose a stored graph view to edit."),
    };
    let edit =
        |after: JsonMap| make_user_edit(explainer, index, EditCollection::Views, view_id, &after);
    let include = view.get("include");
    match action {
        GraphEdit::Group { id, label, members } => {
            let label = js_trim(label);
            if label.is_empty() {
                return refuse("Name the group.");
            }
            if model.has_element(id) {
                return conflict("This group ID already exists.");
            }
            let mut unique: Vec<&str> = Vec::new();
            for member in members {
                if !unique.contains(&member.as_str()) {
                    unique.push(member);
                }
            }
            // Hidden containers still own their members; hiding only changes their rendered parents.
            let mut shown = view.clone();
            if let Value::Object(map) = &mut shown {
                set_field(map, "hidden", json!([]));
            }
            let graph = derive_graph(&shown, &model, &DeriveOptions::default())?;
            let nodes: Vec<_> = unique
                .iter()
                .map(|id| graph.nodes.iter().find(|node| node.id == *id))
                .collect();
            let mut refused = unique.len() < 2;
            if !refused {
                for node in &nodes {
                    let Some(node) = node else {
                        refused = true;
                        break;
                    };
                    if !js_includes(include, &node.id, "view.include")? {
                        refused = true;
                        break;
                    }
                    let hidden = match view.get("hidden") {
                        None | Some(Value::Null) => false,
                        hidden => js_includes(hidden, &node.id, "view.hidden?")?,
                    };
                    if hidden {
                        refused = true;
                        break;
                    }
                }
            }
            let first_parent = nodes
                .first()
                .copied()
                .flatten()
                .and_then(|node| node.parent.clone());
            if !refused {
                refused = nodes
                    .iter()
                    .any(|node| node.and_then(|node| node.parent.clone()) != first_parent);
            }
            if refused {
                return refuse("Select at least two visible sibling boxes included in this map.");
            }
            let parent = first_parent.unwrap_or_else(|| "repo".to_string());
            let node =
                json!({ "label": label, "parent": parent, "members": unique, "anchors": [] });
            let mut include_after =
                js_spread_items(include.unwrap_or(&Value::Null), "view.include")?;
            include_after.push(json!(id));
            let mut edits = vec![
                make_user_edit(
                    explainer,
                    index,
                    EditCollection::Groups,
                    id,
                    &after_of("node", node),
                )?,
                edit(after_of("include", Value::Array(include_after)))?,
            ];
            if let Some(container) = model
                .node(&parent)
                .filter(|node| node.kind == NodeKind::Group)
            {
                // Keep nested containment through the new group; direct membership would compete with it.
                let mut kept: Vec<Value> = container
                    .members()
                    .into_iter()
                    .filter(|member| !unique.contains(member))
                    .map(|member| json!(member))
                    .collect();
                kept.push(json!(id));
                edits.push(make_user_edit(
                    explainer,
                    index,
                    EditCollection::Nodes,
                    &parent,
                    &after_of("members", Value::Array(kept)),
                )?);
            }
            Ok(edits)
        }
        GraphEdit::Ungroup { id } => {
            let node = model.node(id).filter(|node| node.kind == NodeKind::Group);
            let Some(node) = node else {
                return refuse("Select a group included in this map.");
            };
            if !js_includes(include, &node.id, "view.include")? {
                return refuse("Select a group included in this map.");
            }
            let Some(Value::Array(ids)) = include else {
                return type_error("view.include.flatMap is not a function");
            };
            let mut flat = Vec::new();
            for entry in ids {
                if entry.as_str() == Some(node.id.as_str()) {
                    flat.extend(node.members().into_iter().map(|member| json!(member)));
                } else {
                    flat.push(entry.clone());
                }
            }
            Ok(vec![edit(after_of("include", Value::Array(set_of(flat))))?])
        }
        GraphEdit::Pin { id, position } => {
            if model.node(id).is_none() {
                return refuse("Choose a box to pin.");
            }
            let mut layout = JsonMap::new();
            if let Some(stored) = view.get("layout").filter(|layout| !layout.is_null()) {
                for (key, value) in entries_of(stored)? {
                    set_field(&mut layout, &key, value);
                }
            }
            set_field(&mut layout, id, position.clone());
            Ok(vec![edit(after_of(
                "layout",
                from_entries(layout.into_iter().collect()),
            ))?])
        }
        GraphEdit::Reset { ids } => {
            let stored = match view.get("layout") {
                None | Some(Value::Null) => Vec::new(),
                Some(layout) => entries_of(layout)?,
            };
            let remaining: Vec<(String, Value)> = stored
                .into_iter()
                .filter(|(id, _)| ids.as_ref().is_some_and(|ids| !ids.contains(id)))
                .collect();
            let layout = if remaining.is_empty() {
                Value::Null
            } else {
                from_entries(remaining)
            };
            Ok(vec![edit(after_of("layout", layout))?])
        }
        GraphEdit::Restore { ids } | GraphEdit::Hide { ids } => {
            let hidden = match view.get("hidden") {
                None | Some(Value::Null) => Value::Array(Vec::new()),
                Some(hidden) => hidden.clone(),
            };
            if let GraphEdit::Restore { .. } = action {
                let Value::Array(entries) = &hidden else {
                    return type_error("hidden.filter is not a function");
                };
                let kept = entries
                    .iter()
                    .filter(|entry| {
                        !entry
                            .as_str()
                            .is_some_and(|entry| ids.iter().any(|id| id == entry))
                    })
                    .cloned()
                    .collect();
                return Ok(vec![edit(after_of("hidden", Value::Array(kept)))?]);
            }
            // The viewer may show a transiently opened level. Persist visibility without copying that inclusion.
            // applyUserEdits/applyPatch checks every hidden ID against the index and stored graph references.
            if ids.is_empty() {
                return refuse("Select boxes or arrows to hide.");
            }
            let mut all = js_spread_items(&hidden, "hidden")?;
            all.extend(ids.iter().map(|id| json!(id)));
            Ok(vec![edit(after_of("hidden", Value::Array(set_of(all))))?])
        }
    }
}
