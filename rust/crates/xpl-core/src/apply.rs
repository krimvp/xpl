//! Port of `packages/core/src/apply.ts`.
//!
//! Patches (ARCHITECTURE.md section 4.7): `applyPatch` merges what Claude (or the viewer, as `user`)
//! writes into an explainer, atomically. Nothing is mutated: on any error the input explainer is
//! returned untouched. The merge rules are documented in patch.ts.
//!
//! One wave of errors: a patch is judged whole, so that one `apply` shows everything that is wrong with it. An
//! element whose anchors fail is still merged, without the failed anchors, so that the references it carries
//! (a tour's `focus`, a concept's `related`, a step's ends) are checked in the same pass; an element that cannot
//! be built at all (a wrong field, a missing one) is left out and the ids it would have had are assumed to exist,
//! so that its failure does not become a second error at every reference to it. What depends on an anchor that
//! failed (the evidence an llm edge needs) is not checked until the anchor is fixed.
//!
//! Validation after the merge is strict, but only what the patch introduced or touched can reject it:
//! errors that were already in the explainer, on elements the patch did not change, become one
//! summary warning. Otherwise a single drifted anchor on a user-owned concept would block every later
//! patch. One more exception: an `llm` patch that changes an element whose anchors the user owns
//! (`anchors` in `userFields`) is not rejected for the drift of those anchors, which it cannot
//! repair; the problem is kept as a warning.
//!
//! What differs from TypeScript in shape (PORTING.md, Decisions 1, 9 and 25):
//!
//! - **The patch is a `serde_json::Value`** and the explainer an [`Explainer`]: both are read field by field
//!   with JavaScript's rules, and the result keeps the key order TypeScript writes.
//! - **`apply_patch` returns `Result`.** `Err` is what TypeScript throws instead of returning a result:
//!   - what `validateExplainer` throws (the `RangeError` of group parents that loop, and its `TypeError`s);
//!   - `TypeError: Cannot read properties of null (reading 'id')` when a list the patch searches holds `null`
//!     before the entry it looks for (review note C8), and `(reading 'origin')` when an element whose
//!     `provenance` is `null` is changed;
//!   - `TypeError: type.includes is not a function` or `type.map is not a function` for a patch field named
//!     like a member of `Object.prototype` (`constructor`, `toString`, `__proto__`; review note C4);
//!   - V8's messages for a stored `provenance.userFields` that cannot be iterated, and for a stored
//!     `provenance` that is text, a number or a boolean when a user patch changes the element.
//! - **The actor is an enum.** TypeScript's check of an actor that is neither `llm` nor `user` has no port.
//! - **On failure `explainer` is a copy of the input** (TypeScript returns the same object).
//! - **The working model is built over the input** (Decision 9): `applyPatch` asks it only about structural ids.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Value};

use crate::anchors::{
    base_lines, describe_anchor, make_anchor, stored_symbol_hints, MakeAnchorOptions, TextCache,
};
use crate::constants::{EXPLAINER_SCHEMA, NODE_ROLES};
use crate::ids::{list_ids, node_kind_of_id, parse_id, suggest_ids, IdType, ParsedId, EDGE_KINDS};
use crate::index_model::{IndexModel, SymbolHint};
use crate::model::{default_label, ExplainerModel};
use crate::review::{check_review, review_shape_issues, ReviewStatus};
use crate::schema::{
    Anchor, AnchorAt, Explainer, ExplainerData, ExplainerIndex, ExplainerRepo, NodeKind,
};
use crate::string_enum;
use crate::util::{
    deep_equal, delete_field, is_record, js_entries, js_strict_equal, js_string, js_trim,
    json_stringify, set_field, str_field, JsonMap,
};
use crate::validate::{
    validate_explainer, Issue, IssueCode, IssueSeverity, ValidateMode, ValidateOptions,
};
use crate::Error;

string_enum! {
    /// `ApplyOptions.actor`: who is writing. `llm` never modifies or removes `user` elements and keeps
    /// `userFields`.
    pub enum Actor {
        Llm = "llm",
        User = "user",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApplyOptions {
    /// Who is writing. `llm` never modifies or removes `user` elements and keeps `userFields`.
    pub actor: Actor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApplyResult {
    /// No error. When false, `explainer` is the input, untouched, and nothing was applied.
    pub ok: bool,
    pub explainer: Explainer,
    pub issues: Vec<Issue>,
    /// Ids of the elements, views, tours and steps the patch added, changed or removed (in patch order;
    /// upserts that change nothing are not listed), plus `"title"`, `"scope"` and `"review"` when changed.
    pub changed: Vec<String>,
}

/// The options of [`create_explainer`].
#[derive(Clone, Copy, Debug)]
pub struct CreateExplainerOptions<'a> {
    pub title: &'a str,
    pub repo_name: &'a str,
    pub repo_url: Option<&'a str>,
    pub index: &'a IndexModel,
    /// Repo-root-relative path of the index file, e.g. `.explainer/index-a1b2c3d.json`.
    pub index_path: &'a str,
}

/// A new, empty explainer bound to an index.
pub fn create_explainer(opts: CreateExplainerOptions<'_>) -> Explainer {
    let commit = opts.index.commit().to_string();
    Explainer::from_data(&ExplainerData {
        schema: EXPLAINER_SCHEMA.to_string(),
        title: opts.title.to_string(),
        repo: ExplainerRepo {
            name: opts.repo_name.to_string(),
            url: opts.repo_url.map(str::to_string),
            commit: commit.clone(),
        },
        index: ExplainerIndex {
            path: opts.index_path.to_string(),
            commit,
        },
        ..ExplainerData::default()
    })
}

// ─── Field specs (what a patch may contain) ─────────────────────────────────────────────────────

#[derive(Clone, Debug)]
enum FieldType {
    String,
    StringList,
    Number,
    Boolean,
    Object,
    Array,
    OneOf(Vec<&'static str>),
}

struct Spec {
    fields: Vec<(&'static str, FieldType)>,
    /// Optional fields that `null` clears.
    nullable: &'static [&'static str],
}

impl Spec {
    fn new(fields: Vec<(&'static str, FieldType)>, nullable: &'static [&'static str]) -> Spec {
        Spec { fields, nullable }
    }

    fn get(&self, key: &str) -> Option<&FieldType> {
        self.fields
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, ty)| ty)
    }

    fn keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.fields.iter().map(|(name, _)| *name)
    }
}

use FieldType as T;

const ORIGINS: [&str; 3] = ["static", "llm", "user"];
const NODE_KINDS: [&str; 5] = ["repo", "dir", "file", "symbol", "group"];

static NODE_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("kind", T::OneOf(NODE_KINDS.to_vec())),
            ("label", T::String),
            ("summary", T::String),
            ("detail", T::String),
            ("parent", T::String),
            ("members", T::StringList),
            (
                "role",
                T::OneOf(NODE_ROLES.iter().map(|role| role.as_str()).collect()),
            ),
            ("tech", T::String),
            ("opens", T::String),
            ("sketch", T::Boolean),
            ("anchors", T::Array),
            ("provenance", T::Object),
        ],
        &[
            "summary", "detail", "members", "role", "tech", "opens", "sketch",
        ],
    )
});
static EDGE_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("from", T::String),
            ("to", T::String),
            (
                "kind",
                T::OneOf(EDGE_KINDS.iter().map(|kind| kind.as_str()).collect()),
            ),
            ("label", T::String),
            ("summary", T::String),
            ("detail", T::String),
            ("anchors", T::Array),
            ("via", T::StringList),
            ("provenance", T::Object),
        ],
        &["summary", "detail", "via"],
    )
});
static CONCEPT_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("label", T::String),
            ("summary", T::String),
            ("detail", T::String),
            ("anchors", T::Array),
            ("related", T::StringList),
            ("provenance", T::Object),
        ],
        &["summary", "detail", "related"],
    )
});
static GRAPH_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("type", T::OneOf(vec!["graph"])),
            ("title", T::String),
            ("scope", T::Object),
            ("provenance", T::Object),
            ("include", T::StringList),
            ("includeAdd", T::StringList),
            ("includeRemove", T::StringList),
            ("edgeKinds", T::Array),
            ("hidden", T::StringList),
            ("excludeFiles", T::StringList),
            ("stubs", T::Object),
            ("boxText", T::String),
            ("render", T::String),
            ("layout", T::Object),
        ],
        &[
            "edgeKinds",
            "hidden",
            "excludeFiles",
            "stubs",
            "boxText",
            "render",
            "layout",
        ],
    )
});
static SEQUENCE_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("type", T::OneOf(vec!["sequence", "flow"])),
            ("title", T::String),
            ("scope", T::Object),
            ("provenance", T::Object),
            ("participants", T::StringList),
            ("steps", T::Array),
            ("stepsUpdate", T::Array),
            ("frames", T::Array),
            ("layout", T::OneOf(vec!["code-first", "diagram"])),
        ],
        &["frames", "layout"],
    )
});
static TOUR_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("title", T::String),
            ("summary", T::String),
            ("steps", T::Array),
            ("stepsUpdate", T::Array),
            ("provenance", T::Object),
        ],
        &["summary"],
    )
});
static STEP_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("from", T::String),
            ("to", T::String),
            ("label", T::String),
            ("kind", T::OneOf(vec!["call", "return", "async"])),
            ("shape", T::OneOf(vec!["stage", "decision", "terminal"])),
            ("next", T::Array),
            ("edge", T::String),
            ("anchors", T::Array),
            ("summary", T::String),
        ],
        // only `stepsUpdate` clears them (a step sent whole leaves them out instead)
        &["summary", "edge", "shape", "next"],
    )
});
static FRAME_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("id", T::String),
            ("kind", T::OneOf(vec!["loop", "alt", "opt", "par"])),
            ("label", T::String),
            ("fromStep", T::String),
            ("toStep", T::String),
            ("arms", T::Array),
        ],
        &[],
    )
});
static ARM_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("label", T::String),
            ("fromStep", T::String),
            ("toStep", T::String),
        ],
        &[],
    )
});
fn tour_step_fields() -> Vec<(&'static str, FieldType)> {
    vec![
        ("id", T::String),
        ("view", T::String),
        ("focus", T::StringList),
        ("code", T::Array),
        ("note", T::String),
        ("editor", T::Object),
    ]
}
static TOUR_STEP_SPEC: LazyLock<Spec> = LazyLock::new(|| Spec::new(tour_step_fields(), &[]));
/// An entry of a tour's `stepsUpdate`: the fields of a tour step, `null` clearing the optional ones.
static TOUR_STEP_UPDATE_SPEC: LazyLock<Spec> =
    LazyLock::new(|| Spec::new(tour_step_fields(), &["note", "code", "editor"]));
static SCOPE_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("root", T::String),
            ("depth", T::Number),
            ("question", T::String),
            ("entryPoints", T::StringList),
        ],
        &[],
    )
});
static EDITOR_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("dimOthers", T::Boolean),
            ("hideFileTree", T::Boolean),
            ("primary", T::String),
        ],
        &[],
    )
});
static PROVENANCE_SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        vec![
            ("origin", T::OneOf(ORIGINS.to_vec())),
            ("userFields", T::StringList),
            ("commit", T::String),
        ],
        &[],
    )
});
const PATCH_KEYS: [&str; 9] = [
    "title", "scope", "nodes", "edges", "concepts", "views", "tours", "remove", "review",
];

/// The names a plain object literal inherits from `Object.prototype`: TypeScript's `spec.fields[key]` finds
/// them (review note C4).
const PROTOTYPE_KEYS: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

fn matches(value: &Value, ty: &FieldType) -> bool {
    match ty {
        T::OneOf(options) => value.as_str().is_some_and(|text| options.contains(&text)),
        T::String => value.is_string(),
        T::StringList => value
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string)),
        T::Number => value.is_number(),
        T::Boolean => value.is_boolean(),
        T::Object => is_record(value),
        T::Array => value.is_array(),
    }
}

fn describe_type(ty: &FieldType) -> String {
    match ty {
        T::OneOf(options) => format!(
            "one of {}",
            options
                .iter()
                .map(|option| format!("\"{option}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        T::StringList => "an array of strings".to_string(),
        T::String => "a string".to_string(),
        T::Number => "a number".to_string(),
        T::Boolean => "a boolean".to_string(),
        T::Object => "a object".to_string(),
        T::Array => "a array".to_string(),
    }
}

/// `deepEqual(stripResolved(a), stripResolved(b))`: equal once the `resolved` cache of anchors is dropped (a
/// re-resolve is not a content change). `None` is `undefined`.
fn same_content(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same_content_value(a, b),
        _ => false,
    }
}

/// A `resolved` key that `stripResolved` drops.
fn stripped(key: &str, value: &Value) -> bool {
    key == "resolved"
        && value
            .as_object()
            .is_some_and(|v| v.contains_key("status") && v.contains_key("range"))
}

fn same_content_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_content_value(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            let kept = |map: &JsonMap| map.iter().filter(|(k, v)| !stripped(k, v)).count();
            kept(x) == kept(y)
                && x.iter().filter(|(k, v)| !stripped(k, v)).all(|(key, p)| {
                    y.get(key)
                        .is_some_and(|q| !stripped(key, q) && same_content_value(p, q))
                })
        }
        _ => deep_equal(a, b),
    }
}

/// `deepEqual(a, b)` of two values that may be `undefined`.
fn deep_equal_opt(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => deep_equal(a, b),
        _ => false,
    }
}

// ─── JavaScript on loose JSON (Rust only) ───────────────────────────────────────────────────────

/// `TypeError: Cannot read properties of null (reading '<name>')`.
fn null_read(name: &str) -> Error {
    Error::new(format!("Cannot read properties of null (reading '{name}')"))
}

/// `list.findIndex((e) => e.id === id)`: an entry that is `null` before the match throws.
fn find_by_id(list: &[Value], id: &str) -> Result<Option<usize>, Error> {
    for (at, entry) in list.iter().enumerate() {
        if entry.is_null() {
            return Err(null_read("id"));
        }
        if str_field(entry, "id") == Some(id) {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

/// `list.map((e) => e.id)` (and `String(e.id)`): an entry that is `null` throws.
fn ids_of(list: &[Value]) -> Result<Vec<Option<&Value>>, Error> {
    list.iter()
        .map(|entry| {
            if entry.is_null() {
                Err(null_read("id"))
            } else {
                Ok(entry.get("id"))
            }
        })
        .collect()
}

/// `items.join(sep)`: `null` items are empty, the rest as `String(item)`.
fn js_join(items: &[Value], sep: &str) -> String {
    items
        .iter()
        .map(|item| match item {
            Value::Null => String::new(),
            other => js_string(Some(other)),
        })
        .collect::<Vec<String>>()
        .join(sep)
}

/// `{ ...value }`: the own entries of an object; a string gives its characters under their UTF-16 index, a
/// list its items under theirs; anything else nothing. (A character above U+FFFF is one entry here, where
/// JavaScript gives its two halves.)
fn js_spread(value: Option<&Value>) -> JsonMap {
    match value {
        Some(Value::Object(map)) => map.clone(),
        Some(Value::String(text)) => {
            let mut out = JsonMap::new();
            let mut at = 0;
            for ch in text.chars() {
                out.insert(at.to_string(), Value::String(ch.to_string()));
                at += ch.len_utf16();
            }
            out
        }
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(at, item)| (at.to_string(), item.clone()))
            .collect(),
        _ => JsonMap::new(),
    }
}

/// The items `new Set(value)` iterates, for a value that is not `null` or `undefined`: a list's items, a string's
/// characters; anything else throws V8's message.
fn set_items(value: &Value) -> Result<Vec<Value>, Error> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(text) => Ok(text
            .chars()
            .map(|ch| Value::String(ch.to_string()))
            .collect()),
        Value::Number(_) | Value::Bool(_) => Err(Error::new(format!(
            "{} {} is not iterable (cannot read property Symbol(Symbol.iterator))",
            if value.is_number() {
                "number"
            } else {
                "boolean"
            },
            js_string(Some(value))
        ))),
        _ => Err(Error::new(
            "object is not iterable (cannot read property Symbol(Symbol.iterator))",
        )),
    }
}

/// `unique(values)`: `Set` semantics, where an object or a list is only ever equal to itself.
fn unique_values(values: Vec<Value>) -> Vec<Value> {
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

fn path_owner(path: &str) -> &str {
    // `path.split("[")[0].replace(/s$/, "")`
    let head = path.split('[').next().unwrap_or("");
    head.strip_suffix('s').unwrap_or(head)
}

/// Where `applyPatch` reads a list of the explainer it changes.
fn list_mut<'w>(work: &'w mut Explainer, name: &str) -> &'w mut Vec<Value> {
    match work.0.get_mut(name) {
        Some(Value::Array(items)) => items,
        // `run` checked that the five lists are lists before anything reads them
        _ => unreachable!("{name} is a list"),
    }
}

fn list_of<'w>(work: &'w Explainer, name: &str) -> &'w [Value] {
    match work.0.get(name) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Node,
    Edge,
    Concept,
    Graph,
    Sequence,
    Flow,
    Tour,
}

/// `includeAdd` / `includeRemove` of a graph view patch (ids, without duplicates).
#[derive(Clone, Debug)]
struct IncludeOps {
    add: Vec<String>,
    remove: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    View,
    Tour,
}

#[derive(Clone, Debug)]
struct StepUpdate {
    id: String,
    fields: Value,
    path: String,
}

/// `stepsUpdate` of a sequence view or tour patch: the entries (checked for shape), with their path in the patch.
#[derive(Clone, Debug)]
struct StepOps {
    /// Whose steps: a sequence (or flow) view's, or a tour's.
    owner: Owner,
    updates: Vec<StepUpdate>,
}

/// What a merge gives: TypeScript's `existing` itself (nothing changed), or the merged copy.
enum Merged {
    Same,
    Changed(Value),
}

/// The fields of a patch element in stored form, and the keys `null` clears.
struct Fields {
    set: JsonMap,
    clear: Vec<String>,
}

// ─── applyPatch ─────────────────────────────────────────────────────────────────────────────────

/// Applies a patch to an explainer.
///
/// - Upsert by id; an existing element is shallow-merged (absent fields keep their values, `null`
///   clears an optional field, arrays replace wholesale); a new id needs its required fields.
/// - Anchors go through `makeAnchor` (hash and `resolved` filled in; unresolvable anchors are errors).
/// - `actor: "llm"` never modifies or removes an element (or view) whose origin is `user` (skipped with
///   a warning) and keeps fields listed in `provenance.userFields`; it does not remove an element or view
///   that carries `userFields`, nor single steps of a view whose `steps` are user fields. The one edit it
///   may still make to a field the user owns is `includeAdd` on a graph view (it only adds; see patch.ts).
///   `actor: "user"` editing an element of another origin adds the changed fields to its `userFields`.
/// - New elements get `provenance = { origin: actor, commit: index.commit }` unless given; a changed
///   `llm` element gets `provenance.commit = index.commit`.
/// - `remove` deletes elements, views, tours and steps by id.
/// - Atomic: any error (in the patch, or introduced by it: see the file header) returns `ok: false`
///   and the input explainer, untouched. Issue paths point into the patch where they can.
///
/// `Err` is what TypeScript throws (the file header lists the cases).
pub fn apply_patch(
    explainer: &Explainer,
    patch: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    opts: &ApplyOptions,
) -> Result<ApplyResult, Error> {
    Applier::new(explainer, index, texts, opts.actor).run(patch)
}

type HintFn<'a> = Box<dyn Fn(&str, &str) -> Option<SymbolHint> + 'a>;

struct Applier<'a, 't> {
    input: &'a Explainer,
    index: &'a IndexModel,
    texts: &'a TextCache<'t>,
    actor: Actor,
    work: Explainer,
    structure: OnceCell<ExplainerModel<'a>>,
    issues: Vec<Issue>,
    changed: Vec<String>,
    /// Touched (added or changed) ids -> their path in the patch.
    touched: IndexMap<String, String>,
    /// Position of each id in `patch.remove`, for issue paths.
    remove_index: HashMap<String, usize>,
    /// `includeAdd` of the graph views the patch edits (view id -> ids), to point issues at the patch.
    include_adds: HashMap<String, Vec<String>>,
    /// Steps changed by `stepsUpdate` (view or tour id -> step id -> its entry's path in the patch), to point
    /// issues at it.
    step_update_paths: IndexMap<String, IndexMap<String, String>>,
    /// Views and tours whose `stepsUpdate` the patch sends without `steps`: their step paths have nothing to map to.
    steps_update_only: IndexSet<String>,
    /// Every step a `stepsUpdate` entry names (step id -> its entry's path), changed or not.
    updated_steps: HashMap<String, String>,
    /// Ids of elements, views and steps that the patch tried to create and failed to: references to them are
    /// not errors (the failure is the error).
    assumed: IndexSet<String>,
    /// Elements with an anchor that failed to build: what depends on their anchors is not judged yet.
    anchor_failures: HashSet<String>,
    hints: OnceCell<HintFn<'a>>,
}

impl<'a, 't> Applier<'a, 't> {
    fn new(
        input: &'a Explainer,
        index: &'a IndexModel,
        texts: &'a TextCache<'t>,
        actor: Actor,
    ) -> Applier<'a, 't> {
        Applier {
            input,
            index,
            texts,
            actor,
            work: input.clone(),
            structure: OnceCell::new(),
            issues: Vec::new(),
            changed: Vec::new(),
            touched: IndexMap::new(),
            remove_index: HashMap::new(),
            include_adds: HashMap::new(),
            step_update_paths: IndexMap::new(),
            steps_update_only: IndexSet::new(),
            updated_steps: HashMap::new(),
            assumed: IndexSet::new(),
            anchor_failures: HashSet::new(),
            hints: OnceCell::new(),
        }
    }

    fn structure(&self) -> &ExplainerModel<'a> {
        self.structure
            .get_or_init(|| ExplainerModel::new(self.input, self.index))
    }

    // ─── Reporting ──────────────────────────────────────────────────────────────────────────────

    fn push(
        &mut self,
        severity: IssueSeverity,
        path: String,
        message: String,
        element_id: Option<&str>,
        code: IssueCode,
    ) {
        self.issues.push(Issue {
            severity,
            path,
            element_id: element_id.filter(|id| !id.is_empty()).map(str::to_string),
            message,
            code: Some(code),
            user_locked: None,
        });
    }

    fn error(
        &mut self,
        path: impl Into<String>,
        message: impl Into<String>,
        element_id: Option<&str>,
    ) {
        self.error_code(path, message, element_id, IssueCode::Schema);
    }

    fn error_code(
        &mut self,
        path: impl Into<String>,
        message: impl Into<String>,
        element_id: Option<&str>,
        code: IssueCode,
    ) {
        self.push(
            IssueSeverity::Error,
            path.into(),
            message.into(),
            element_id,
            code,
        );
    }

    fn warn(
        &mut self,
        path: impl Into<String>,
        message: impl Into<String>,
        element_id: Option<&str>,
    ) {
        self.warn_code(path, message, element_id, IssueCode::Schema);
    }

    fn warn_code(
        &mut self,
        path: impl Into<String>,
        message: impl Into<String>,
        element_id: Option<&str>,
        code: IssueCode,
    ) {
        self.push(
            IssueSeverity::Warning,
            path.into(),
            message.into(),
            element_id,
            code,
        );
    }

    fn fail(self) -> ApplyResult {
        ApplyResult {
            ok: false,
            explainer: self.input.clone(),
            issues: self.issues,
            changed: Vec::new(),
        }
    }

    /// `scope` of the explainer: `{audience}` merged in; `null` (for the whole or the field) clears.
    fn set_scope(&mut self, raw: &Value) {
        let before = self.work.get("scope").cloned();
        if raw.is_null() {
            delete_field(&mut self.work, "scope");
        } else if let Some(fields) = raw.as_object() {
            let mut next = js_spread(self.work.get("scope"));
            for (key, value) in js_entries(fields) {
                if key != "audience" {
                    self.error(
                        format!("scope.{key}"),
                        format!("unknown scope field \"{key}\" (allowed: audience)"),
                        None,
                    );
                } else if value.is_null() {
                    delete_field(&mut next, "audience");
                } else if !value.as_str().is_some_and(|text| !js_trim(text).is_empty()) {
                    self.error(
                        "scope.audience",
                        "audience must be a non-empty string (one short line)",
                        None,
                    );
                } else {
                    set_field(&mut next, "audience", value.clone());
                }
            }
            if !next.is_empty() {
                set_field(&mut self.work, "scope", Value::Object(next));
            } else {
                delete_field(&mut self.work, "scope");
            }
        } else {
            self.error(
                "scope",
                "scope must be an object {audience?: string} or null",
                None,
            );
            return;
        }
        if !deep_equal_opt(before.as_ref(), self.work.get("scope")) {
            self.changed.push("scope".to_string());
        }
    }

    // ─── Driver ─────────────────────────────────────────────────────────────────────────────────

    fn set_review(&mut self, raw: &Value) {
        if self.actor != Actor::User {
            self.error_code(
                "review",
                "Only user patches can record or remove a review.",
                None,
                IssueCode::Protected,
            );
            return;
        }
        if raw.is_null() {
            if self.work.contains_key("review") {
                delete_field(&mut self.work, "review");
                self.changed.push("review".to_string());
            }
            return;
        }
        let issues = review_shape_issues(raw, false);
        if !issues.is_empty() {
            for issue in issues {
                self.error_code(issue.path, issue.message, None, IssueCode::Review);
            }
            return;
        }
        let mut record = js_spread(Some(raw));
        set_field(
            &mut record,
            "sourceCommit",
            Value::String(self.index.commit().to_string()),
        );
        let record = Value::Object(record);
        let mut probe = self.work.clone();
        set_field(&mut probe, "review", record.clone());
        if check_review(&probe, self.index, self.texts).status != ReviewStatus::Reviewed {
            self.error_code(
                "review.fingerprint",
                "Reviewed content or evidence changed; inspect the current scope before recording a review.",
                None,
                IssueCode::Review,
            );
            return;
        }
        if !deep_equal_opt(Some(&record), self.work.get("review")) {
            set_field(&mut self.work, "review", record);
            self.changed.push("review".to_string());
        }
    }

    fn run(mut self, patch: &Value) -> Result<ApplyResult, Error> {
        let Some(patch) = patch.as_object() else {
            self.error(
                "",
                "patch must be an object {title?, scope?, nodes?, edges?, concepts?, views?, tours?, remove?, review?}",
                None,
            );
            return Ok(self.fail());
        };
        for (key, _) in js_entries(patch) {
            if key == "change" {
                self.error(
                    key.as_str(),
                    "the change record is not part of a patch: `xpl change <name> <base>..<head>` writes it from git",
                    None,
                );
            } else if !PATCH_KEYS.contains(&key.as_str()) {
                // a plural or singular slip (`node`, `tour`) names the field it meant
                let near = PATCH_KEYS
                    .iter()
                    .find(|known| **known == format!("{key}s") || format!("{known}s") == *key);
                self.error(
                    key.as_str(),
                    format!(
                        "unknown patch field \"{key}\"{} (allowed: {})",
                        near.map_or(String::new(), |near| format!(". Did you mean: {near}?")),
                        PATCH_KEYS.join(", ")
                    ),
                    None,
                );
            }
        }
        let mut corrupt = false;
        for key in ["nodes", "edges", "concepts", "views", "tours"] {
            if !self.work.get(key).is_some_and(Value::is_array) {
                self.error(
                    "",
                    format!("the explainer's {key} is not an array; repair the file first"),
                    None,
                );
                corrupt = true;
            }
        }
        if corrupt {
            return Ok(self.fail());
        }

        let mut seen: HashMap<String, String> = HashMap::new();
        let removals = self.removal_list(patch.get("remove"));
        for name in ["nodes", "edges", "concepts", "views", "tours"] {
            let Some(list) = patch.get(name) else {
                continue;
            };
            let Some(list) = list.as_array() else {
                self.error(name, format!("{name} must be an array"), None);
                continue;
            };
            for (i, raw) in list.iter().enumerate() {
                if let Some(id) = str_field(raw, "id") {
                    if let Some(first) = seen.get(id) {
                        let message = format!(
                            "id \"{id}\" appears twice in the patch (also at {first}); merge the two entries"
                        );
                        self.error_code(
                            format!("{name}[{i}].id"),
                            message,
                            Some(id),
                            IssueCode::DuplicateId,
                        );
                        continue;
                    }
                    seen.insert(id.to_string(), format!("{name}[{i}]"));
                }
                let built = match name {
                    "nodes" => self.upsert_element(Kind::Node, raw, i)?,
                    "edges" => self.upsert_element(Kind::Edge, raw, i)?,
                    "concepts" => self.upsert_element(Kind::Concept, raw, i)?,
                    "views" => self.upsert_view(raw, i)?,
                    _ => self.upsert_tour(raw, i)?,
                };
                if !built {
                    self.assume_failed(raw);
                }
            }
        }
        for id in &removals {
            if let Some(at) = seen.get(id) {
                self.error(
                    "remove",
                    format!("{id} is both upserted ({at}) and removed by this patch"),
                    Some(id),
                );
            }
            if let Some(step) = self.updated_steps.get(id).cloned() {
                self.error(
                    "remove",
                    format!("{id} is both updated ({step}) and removed by this patch"),
                    Some(id),
                );
            }
        }
        if let Some(title) = patch.get("title") {
            match title.as_str() {
                Some(text) if !js_trim(text).is_empty() => {
                    if self.work.get("title") != Some(title) {
                        set_field(&mut self.work, "title", title.clone());
                        self.changed.push("title".to_string());
                    }
                }
                _ => self.error("title", "title must be a non-empty string", None),
            }
        }
        if let Some(scope) = patch.get("scope") {
            self.set_scope(scope);
        }
        self.remove(&removals)?;
        if let Some(review) = patch.get("review") {
            self.set_review(review);
        }
        // Validation runs whatever went wrong above: it is what finds the references that are wrong too.
        self.validate()
    }

    /// An element, view or tour the patch could not build: its id (and the ids of the steps it carries) are
    /// assumed to exist when references are checked, so that the failure is reported once, where it is.
    fn assume_failed(&mut self, raw: &Value) {
        let Some(id) = str_field(raw, "id") else {
            return;
        };
        let mut assume = |id: &str| {
            if matches!(
                parse_id(id).id_type(),
                IdType::Group
                    | IdType::Concept
                    | IdType::Edge
                    | IdType::View
                    | IdType::Tour
                    | IdType::Step
            ) {
                self.assumed.insert(id.to_string());
            }
        };
        assume(id);
        if let Some(steps) = raw.get("steps").and_then(Value::as_array) {
            for step in steps {
                if let Some(id) = str_field(step, "id") {
                    assume(id);
                }
            }
        }
    }

    // ─── Removal ────────────────────────────────────────────────────────────────────────────────

    fn removal_list(&mut self, remove: Option<&Value>) -> Vec<String> {
        let Some(remove) = remove else {
            return Vec::new();
        };
        let ids: Option<Vec<&str>> = remove.as_array().and_then(|items| {
            items
                .iter()
                .map(|id| id.as_str().filter(|id| !id.is_empty()))
                .collect()
        });
        let Some(ids) = ids else {
            self.error(
                "remove",
                "remove must be an array of element / view / tour ids",
                None,
            );
            return Vec::new();
        };
        for (i, id) in ids.iter().enumerate() {
            self.remove_index.entry(id.to_string()).or_insert(i);
        }
        crate::util::unique(ids.into_iter().map(str::to_string))
    }

    /// An llm patch leaves alone what the user owns: user-authored elements, anything carrying userFields
    /// (the user edited part of it, so deleting it would throw that work away), and the steps of a view whose
    /// `steps` the user edited.
    fn protected_owner(
        &mut self,
        provenance: Option<&Value>,
        steps: bool,
        id: &str,
        path: &str,
    ) -> bool {
        if self.actor != Actor::Llm {
            return false;
        }
        let provenance = provenance.filter(|p| !p.is_null());
        let fields: &[Value] = match provenance.and_then(|p| p.get("userFields")) {
            Some(Value::Array(items)) => items,
            _ => &[],
        };
        let why = if provenance
            .and_then(|p| p.get("origin"))
            .and_then(Value::as_str)
            == Some("user")
        {
            Some("is user-authored".to_string())
        } else if steps && fields.iter().any(|field| field.as_str() == Some("steps")) {
            Some("belongs to a view whose steps were edited by the user".to_string())
        } else if !steps && !fields.is_empty() {
            Some(format!(
                "has fields edited by the user ({})",
                js_join(fields, ", ")
            ))
        } else {
            None
        };
        let Some(why) = why else {
            return false;
        };
        self.warn_code(
            path,
            format!("{id} {why}; an llm patch cannot remove it (skipped)"),
            Some(id),
            IssueCode::Protected,
        );
        true
    }

    fn remove(&mut self, ids: &[String]) -> Result<(), Error> {
        'ids: for (n, id) in ids.iter().enumerate() {
            let path = format!(
                "remove[{}]",
                self.remove_index.get(id).copied().unwrap_or(n)
            );
            for list in ["nodes", "edges", "concepts", "views", "tours"] {
                let Some(at) = find_by_id(list_of(&self.work, list), id)? else {
                    continue;
                };
                let provenance = list_of(&self.work, list)[at].get("provenance").cloned();
                if self.protected_owner(provenance.as_ref(), false, id, &path) {
                    continue 'ids;
                }
                list_mut(&mut self.work, list).remove(at);
                self.changed.push(id.clone());
                continue 'ids;
            }
            let views = list_of(&self.work, "views");
            for (v, view) in views.iter().enumerate() {
                let step_at = match view.get("steps") {
                    Some(Value::Array(steps)) => find_by_id(steps, id)?,
                    _ => None,
                };
                let Some(step_at) = step_at else {
                    continue;
                };
                let provenance = view.get("provenance").cloned();
                if self.protected_owner(provenance.as_ref(), true, id, &path) {
                    continue 'ids;
                }
                if let Some(Value::Array(steps)) =
                    list_mut(&mut self.work, "views")[v].get_mut("steps")
                {
                    steps.remove(step_at);
                }
                self.changed.push(id.clone());
                continue 'ids;
            }
            let near = self.did_you_mean(id);
            self.warn(
                path,
                format!("nothing to remove: no element, view, tour or step has the id {id}{near}"),
                Some(id),
            );
        }
        Ok(())
    }

    /// `. Did you mean: a, b?` for an id that names nothing in the explainer; empty when no id is close.
    fn did_you_mean(&self, id: &str) -> String {
        let mut ids: Vec<&str> = Vec::new();
        for list in ["nodes", "edges", "concepts", "views", "tours"] {
            for item in list_of(&self.work, list) {
                if let Some(id) = str_field(item, "id") {
                    ids.push(id);
                }
            }
        }
        for view in list_of(&self.work, "views") {
            if let Some(Value::Array(steps)) = view.get("steps") {
                for step in steps {
                    if let Some(id) = str_field(step, "id") {
                        ids.push(id);
                    }
                }
            }
        }
        let found = suggest_ids(id, ids, 3);
        if found.is_empty() {
            String::new()
        } else {
            format!(". Did you mean: {}?", found.join(", "))
        }
    }

    // ─── Field handling ─────────────────────────────────────────────────────────────────────────

    /// Checks the keys and value types of an object against a spec.
    fn check_fields(
        &mut self,
        obj: &JsonMap,
        spec: &Spec,
        path: &str,
        id: Option<&str>,
        allow_null: bool,
    ) -> Result<bool, Error> {
        let mut ok = true;
        for (key, value) in js_entries(obj) {
            let ty = spec.get(key);
            let inherited = ty.is_none() && PROTOTYPE_KEYS.contains(&key.as_str());
            if ty.is_none() && !inherited {
                self.error(
                    format!("{path}.{key}"),
                    format!(
                        "unknown field \"{key}\" (allowed: {})",
                        spec.keys().collect::<Vec<_>>().join(", ")
                    ),
                    id,
                );
                ok = false;
            } else if value.is_null() {
                if allow_null && spec.nullable.contains(&key.as_str()) {
                    continue;
                }
                let clears = if allow_null && !spec.nullable.is_empty() {
                    format!(" (null clears only: {})", spec.nullable.join(", "))
                } else {
                    String::new()
                };
                self.error(
                    format!("{path}.{key}"),
                    format!("{key} cannot be null{clears}"),
                    id,
                );
                ok = false;
            } else if let Some(ty) = ty {
                if !matches(value, ty) {
                    self.error(
                        format!("{path}.{key}"),
                        format!("{key} must be {}", describe_type(ty)),
                        id,
                    );
                    ok = false;
                }
            } else {
                // `spec.fields[key]` found a function (or `Object.prototype` itself), and `matches` or
                // `describeType` called a method it does not have
                return Err(Error::new(if value.is_string() {
                    "type.includes is not a function"
                } else {
                    "type.map is not a function"
                }));
            }
        }
        Ok(ok)
    }

    /// When an anchor names a symbol that is gone, the stored anchors of the explainer remember how big it was
    /// (a whole-symbol anchor keeps its old range and hash), which helps to find where it went.
    fn anchor_options(&self) -> MakeAnchorOptions<'_> {
        let hints = self
            .hints
            .get_or_init(|| Box::new(stored_symbol_hints(self.input)));
        MakeAnchorOptions {
            symbol_hint: Some(&**hints),
            change: self.input.get("change"),
        }
    }

    /// `AnchorInput[]` -> stored anchors. Every failure is reported and the anchors that did build are returned
    /// (the element is still merged, so that the rest of it is checked in the same pass); `None` when `value`
    /// is not an array.
    fn anchors(&mut self, value: &Value, path: &str, id: &str) -> Option<Vec<Value>> {
        let Some(inputs) = value.as_array() else {
            self.error(
                path,
                "anchors must be an array of {file, symbol?, span?|find?, role}",
                Some(id),
            );
            return None;
        };
        let mut out = Vec::new();
        for (i, input) in inputs.iter().enumerate() {
            let made = make_anchor(input, self.index, self.texts, &self.anchor_options());
            match made {
                Ok(anchor) => {
                    let stored = serde_json::to_value(&anchor).unwrap_or(Value::Null);
                    self.warn_blank_span_edges(
                        input,
                        &anchor,
                        &stored,
                        &format!("{path}[{i}]"),
                        id,
                    );
                    out.push(stored);
                }
                Err(message) => {
                    self.anchor_failures.insert(id.to_string());
                    self.error_code(
                        format!("{path}[{i}]"),
                        message,
                        Some(id),
                        IssueCode::AnchorInvalid,
                    );
                }
            }
        }
        Some(out)
    }

    /// A span written in this patch that starts or ends on a blank line is most likely off by one (the code it
    /// means starts a line later, or ended a line earlier): a warning that says which lines the code is on.
    /// Anchors resent with their `hash` came from an explainer, not from a person counting lines.
    fn warn_blank_span_edges(
        &mut self,
        input: &Value,
        anchor: &Anchor,
        stored: &Value,
        path: &str,
        id: &str,
    ) {
        if input.get("span").is_none() || input.get("hash").is_some() {
            return;
        }
        let Some(span) = anchor.span else {
            return;
        };
        let Some(range) = anchor.resolved.as_ref().map(|resolved| resolved.range) else {
            return;
        };
        let lines = if anchor.at == Some(AnchorAt::Base) {
            base_lines(self.texts, self.input.get("change"), &anchor.file)
        } else {
            self.texts.lines(&anchor.file)
        };
        let Some(lines) = lines else {
            return;
        };
        let blank = |line: i64| -> bool {
            let text = usize::try_from(line - 1)
                .ok()
                .and_then(|i| lines.line(i))
                .unwrap_or("");
            js_trim(text).is_empty()
        };
        let base = range.start_line - span.from;
        let place = describe_anchor(stored);
        if blank(range.start_line) {
            let mut first = range.start_line;
            while first < range.end_line && blank(first) {
                first += 1;
            }
            self.warn_code(
                path,
                format!(
                    "span {place} starts on a blank line (line {}): probably off by one, the code in it starts at line {first} (offset {}); check the offsets with `xpl show` or `xpl anchors`",
                    range.start_line,
                    first - base
                ),
                Some(id),
                IssueCode::AnchorInvalid,
            );
        }
        if blank(range.end_line) {
            let mut last = range.end_line;
            while last > range.start_line && blank(last) {
                last -= 1;
            }
            self.warn_code(
                path,
                format!(
                    "span {place} ends on a blank line (line {}): probably off by one, the code in it ends at line {last} (offset {}); check the offsets with `xpl show` or `xpl anchors`",
                    range.end_line,
                    last - base
                ),
                Some(id),
                IssueCode::AnchorInvalid,
            );
        }
    }

    fn convert_steps(
        &mut self,
        value: &Value,
        path: &str,
        view_id: &str,
    ) -> Result<Option<Vec<Value>>, Error> {
        let Some(items) = value.as_array() else {
            self.error(path, "steps must be an array", Some(view_id));
            return Ok(None);
        };
        let mut ok = true;
        let mut out = Vec::new();
        for (j, raw) in items.iter().enumerate() {
            let at = format!("{path}[{j}]");
            let Some(fields) = raw.as_object() else {
                self.error(
                    at,
                    "step must be an object {id, from, to, label, kind, anchors?}",
                    Some(view_id),
                );
                ok = false;
                continue;
            };
            if !self.check_fields(fields, &STEP_SPEC, &at, Some(view_id), false)? {
                ok = false;
                continue;
            }
            const REQUIRED: [&str; 5] = ["id", "from", "to", "label", "kind"];
            for key in REQUIRED {
                if !fields.contains_key(key) {
                    self.error(
                        format!("{at}.{key}"),
                        format!("step needs \"{key}\""),
                        Some(view_id),
                    );
                    ok = false;
                }
            }
            let anchors = match fields.get("anchors") {
                None => Some(Vec::new()),
                Some(anchors) => {
                    let owner = str_field(raw, "id").unwrap_or(view_id).to_string();
                    self.anchors(anchors, &format!("{at}.anchors"), &owner)
                }
            };
            let Some(anchors) = anchors else {
                ok = false;
                continue;
            };
            if REQUIRED.iter().any(|key| !fields.contains_key(*key)) {
                ok = false;
                continue;
            }
            let mut step = JsonMap::new();
            for key in ["id", "from", "to", "label", "kind"] {
                step.insert(key.to_string(), fields[key].clone());
            }
            if let Some(edge) = fields.get("edge") {
                step.insert("edge".to_string(), edge.clone());
            }
            step.insert("anchors".to_string(), Value::Array(anchors));
            for key in ["summary", "shape", "next"] {
                if let Some(value) = fields.get(key) {
                    step.insert(key.to_string(), value.clone());
                }
            }
            out.push(Value::Object(step));
        }
        Ok(ok.then_some(out))
    }

    fn convert_tour_steps(
        &mut self,
        value: &Value,
        path: &str,
        tour_id: &str,
    ) -> Result<Option<Vec<Value>>, Error> {
        let Some(items) = value.as_array() else {
            self.error(path, "steps must be an array", Some(tour_id));
            return Ok(None);
        };
        let mut ok = true;
        let mut out = Vec::new();
        for (j, raw) in items.iter().enumerate() {
            let at = format!("{path}[{j}]");
            let Some(fields) = raw.as_object() else {
                self.error(
                    at,
                    "tour step must be an object {id, view, focus, code?, note?, editor?}",
                    Some(tour_id),
                );
                ok = false;
                continue;
            };
            if !self.check_fields(fields, &TOUR_STEP_SPEC, &at, Some(tour_id), false)? {
                ok = false;
                continue;
            }
            if let Some(Value::Object(editor)) = fields.get("editor") {
                if !self.check_fields(
                    editor,
                    &EDITOR_SPEC,
                    &format!("{at}.editor"),
                    Some(tour_id),
                    false,
                )? {
                    ok = false;
                    continue;
                }
            }
            for key in ["id", "view", "focus"] {
                if !fields.contains_key(key) {
                    self.error(
                        format!("{at}.{key}"),
                        format!("tour step needs \"{key}\""),
                        Some(tour_id),
                    );
                    ok = false;
                }
            }
            let code = match fields.get("code") {
                None => None,
                Some(code) => self.anchors(code, &format!("{at}.code"), tour_id),
            };
            if (fields.contains_key("code") && code.is_none())
                || !fields.contains_key("id")
                || !fields.contains_key("view")
                || !fields.contains_key("focus")
            {
                ok = false;
                continue;
            }
            let mut step = JsonMap::new();
            for key in ["id", "view", "focus"] {
                step.insert(key.to_string(), fields[key].clone());
            }
            if let Some(code) = code {
                step.insert("code".to_string(), Value::Array(code));
            }
            for key in ["note", "editor"] {
                if let Some(value) = fields.get(key) {
                    step.insert(key.to_string(), value.clone());
                }
            }
            out.push(Value::Object(step));
        }
        Ok(ok.then_some(out))
    }

    fn convert_frames(
        &mut self,
        value: &Value,
        path: &str,
        view_id: &str,
    ) -> Result<Option<Value>, Error> {
        let Some(items) = value.as_array() else {
            self.error(path, "frames must be an array", Some(view_id));
            return Ok(None);
        };
        let mut ok = true;
        for (j, raw) in items.iter().enumerate() {
            let at = format!("{path}[{j}]");
            let Some(fields) = raw.as_object() else {
                self.error(
                    at,
                    "frame must be an object {id, kind, label, fromStep, toStep}",
                    Some(view_id),
                );
                ok = false;
                continue;
            };
            if !self.check_fields(fields, &FRAME_SPEC, &at, Some(view_id), false)? {
                ok = false;
            }
            for key in FRAME_SPEC.keys() {
                if key != "arms" && !fields.contains_key(key) {
                    self.error(
                        format!("{at}.{key}"),
                        format!("frame needs \"{key}\""),
                        Some(view_id),
                    );
                    ok = false;
                }
            }
            // (where they sit, and on which kind of frame, is validation's: `frameArms`)
            let arms: &[Value] = match fields.get("arms") {
                Some(Value::Array(arms)) => arms,
                _ => &[],
            };
            for (k, arm) in arms.iter().enumerate() {
                let arm_at = format!("{at}.arms[{k}]");
                let Some(arm) = arm.as_object() else {
                    self.error(
                        arm_at,
                        "arm must be an object {label, fromStep, toStep}",
                        Some(view_id),
                    );
                    ok = false;
                    continue;
                };
                if !self.check_fields(arm, &ARM_SPEC, &arm_at, Some(view_id), false)? {
                    ok = false;
                }
                for key in ARM_SPEC.keys() {
                    if !arm.contains_key(key) {
                        self.error(
                            format!("{arm_at}.{key}"),
                            format!("arm needs \"{key}\""),
                            Some(view_id),
                        );
                        ok = false;
                    }
                }
            }
        }
        Ok(ok.then(|| value.clone()))
    }

    /// Converts the fields of a patch element into stored form: anchors through `makeAnchor`, steps and
    /// tour steps likewise, everything else copied. `id` and `provenance` are handled separately.
    /// Fields in `protected_keys` are skipped (with a warning). Returns the fields to set and the keys
    /// to clear; `None` when anything failed.
    fn convert_fields(
        &mut self,
        kind: Kind,
        raw: &JsonMap,
        path: &str,
        id: &str,
        protected_keys: &HashSet<String>,
    ) -> Result<Option<Fields>, Error> {
        let mut set = JsonMap::new();
        let mut clear: Vec<String> = Vec::new();
        let mut ok = true;
        for (key, value) in js_entries(raw) {
            let key = key.as_str();
            if key == "id" || key == "provenance" {
                continue;
            }
            if kind == Kind::Graph && (key == "includeAdd" || key == "includeRemove") {
                continue; // see include_ops
            }
            if matches!(kind, Kind::Sequence | Kind::Flow | Kind::Tour) && key == "stepsUpdate" {
                continue; // see step_ops
            }
            if protected_keys.contains(key) {
                self.warn_code(
                    format!("{path}.{key}"),
                    format!("{key} of {id} was edited by the user and is kept as it is"),
                    Some(id),
                    IssueCode::Protected,
                );
                continue;
            }
            if value.is_null() {
                clear.push(key.to_string());
                continue;
            }
            let converted: Option<Value> = if key == "anchors" {
                self.anchors(value, &format!("{path}.anchors"), id)
                    .map(Value::Array)
            } else if key == "steps" && matches!(kind, Kind::Sequence | Kind::Flow) {
                self.convert_steps(value, &format!("{path}.steps"), id)?
                    .map(Value::Array)
            } else if key == "steps" && kind == Kind::Tour {
                self.convert_tour_steps(value, &format!("{path}.steps"), id)?
                    .map(Value::Array)
            } else if key == "frames" {
                self.convert_frames(value, &format!("{path}.frames"), id)?
            } else if key == "scope" {
                let fields = value.as_object().cloned().unwrap_or_default();
                if self.check_fields(
                    &fields,
                    &SCOPE_SPEC,
                    &format!("{path}.scope"),
                    Some(id),
                    false,
                )? {
                    Some(value.clone())
                } else {
                    None
                }
            } else {
                Some(value.clone())
            };
            match converted {
                Some(converted) => {
                    set.insert(key.to_string(), converted);
                }
                None => ok = false,
            }
        }
        Ok(ok.then_some(Fields { set, clear }))
    }

    fn new_provenance(
        &mut self,
        raw: &JsonMap,
        path: &str,
        id: &str,
    ) -> Result<Option<Value>, Error> {
        let mut base = JsonMap::new();
        base.insert("origin".to_string(), json!(self.actor.as_str()));
        base.insert("commit".to_string(), json!(self.index.commit()));
        let Some(given) = raw.get("provenance") else {
            return Ok(Some(Value::Object(base)));
        };
        let Some(given) = given.as_object() else {
            self.error(
                format!("{path}.provenance"),
                "provenance must be {origin?, userFields?, commit?}",
                Some(id),
            );
            return Ok(None);
        };
        if !self.check_fields(
            given,
            &PROVENANCE_SPEC,
            &format!("{path}.provenance"),
            Some(id),
            false,
        )? {
            return Ok(None);
        }
        if self.actor == Actor::Llm
            && str_field(&Value::Object(given.clone()), "origin") == Some("user")
        {
            self.error(
                format!("{path}.provenance.origin"),
                "an llm patch cannot create user-authored elements (origin \"user\")",
                Some(id),
            );
            return Ok(None);
        }
        for (key, value) in js_entries(given) {
            set_field(&mut base, key, value.clone());
        }
        Ok(Some(Value::Object(base)))
    }

    // ─── Elements (nodes, edges, concepts) ──────────────────────────────────────────────────────

    /// True when the element was merged or legitimately skipped (protected); false when it could not be built.
    fn upsert_element(&mut self, kind: Kind, raw: &Value, i: usize) -> Result<bool, Error> {
        let (list_name, word, spec): (&str, &str, &Spec) = match kind {
            Kind::Node => ("nodes", "node", &NODE_SPEC),
            Kind::Edge => ("edges", "edge", &EDGE_SPEC),
            _ => ("concepts", "concept", &CONCEPT_SPEC),
        };
        let path = format!("{list_name}[{i}]");
        let Some(fields) = raw.as_object() else {
            self.error(
                path,
                format!("{word} must be an object with an \"id\""),
                None,
            );
            return Ok(false);
        };
        let Some(id) = str_field(raw, "id").filter(|id| !id.is_empty()) else {
            self.error(
                format!("{path}.id"),
                format!("{word} needs a non-empty string \"id\""),
                None,
            );
            return Ok(false);
        };
        if !self.check_fields(fields, spec, &path, Some(id), true)? {
            return Ok(false);
        }
        let Some(at) = find_by_id(list_of(&self.work, list_name), id)? else {
            let Some(created) = self.create_element(kind, fields, &path, id)? else {
                return Ok(false);
            };
            list_mut(&mut self.work, list_name).push(created);
            self.touched.insert(id.to_string(), path);
            self.changed.push(id.to_string());
            return Ok(true);
        };
        let existing = list_of(&self.work, list_name)[at].clone();
        if self.skip_user_owned(&existing, id, &path) {
            return Ok(true);
        }
        let immutable = (kind == Kind::Node).then_some("kind");
        let Some(merged) =
            self.merge_existing(kind, &existing, fields, &path, id, immutable, None, None)?
        else {
            return Ok(false);
        };
        if let Merged::Changed(merged) = merged {
            list_mut(&mut self.work, list_name)[at] = merged;
            self.touched.insert(id.to_string(), path);
            self.changed.push(id.to_string());
        }
        Ok(true)
    }

    fn skip_user_owned(&mut self, existing: &Value, id: &str, path: &str) -> bool {
        let origin = existing
            .get("provenance")
            .and_then(|p| p.get("origin"))
            .and_then(Value::as_str);
        if self.actor == Actor::Llm && origin == Some("user") {
            self.warn_code(
                path,
                format!("{id} is user-authored; an llm patch cannot modify it (skipped)"),
                Some(id),
                IssueCode::Protected,
            );
            return true;
        }
        false
    }

    /// Shallow-merges the patch onto an existing element (or view / tour). Returns `Merged::Same` when nothing
    /// changed, the merged copy otherwise, `None` on errors.
    #[allow(clippy::too_many_arguments)]
    fn merge_existing(
        &mut self,
        kind: Kind,
        existing: &Value,
        raw: &JsonMap,
        path: &str,
        id: &str,
        immutable_key: Option<&str>,
        include_ops: Option<&IncludeOps>,
        step_ops: Option<&StepOps>,
    ) -> Result<Option<Merged>, Error> {
        if let Some(key) = immutable_key {
            if raw.contains_key(key) && !js_strict_equal(raw.get(key), existing.get(key)) {
                self.error(
                    format!("{path}.{key}"),
                    format!(
                        "cannot change {key} of {id} from \"{}\" to \"{}\"",
                        js_string(existing.get(key)),
                        js_string(raw.get(key))
                    ),
                    Some(id),
                );
                return Ok(None);
            }
        }
        let mut protected_keys: HashSet<String> = HashSet::new();
        if self.actor == Actor::Llm {
            let fields = existing
                .get("provenance")
                .and_then(|p| p.get("userFields"))
                .filter(|fields| !fields.is_null());
            if let Some(fields) = fields {
                for field in set_items(fields)? {
                    if let Value::String(field) = field {
                        protected_keys.insert(field);
                    }
                }
            }
        }
        let Some(fields) = self.convert_fields(kind, raw, path, id, &protected_keys)? else {
            return Ok(None);
        };

        let mut merged: JsonMap = existing.as_object().cloned().unwrap_or_default();
        for (key, value) in &fields.set {
            if Some(key.as_str()) == immutable_key {
                continue;
            }
            set_field(&mut merged, key, value.clone());
        }
        for key in &fields.clear {
            delete_field(&mut merged, key);
        }
        if let Some(ops) = include_ops {
            let locked = protected_keys.contains("include");
            self.apply_include_ops(&mut merged, ops, locked, path, id);
        }
        if let Some(ops) = step_ops {
            let locked = protected_keys.contains("steps");
            if !self.apply_step_updates(&mut merged, ops, locked, path, id)? {
                return Ok(None);
            }
        }
        if self.actor == Actor::User {
            if let Some(Value::Object(given)) = raw.get("provenance") {
                let mut provenance = match merged.get("provenance") {
                    None | Some(Value::Null) => JsonMap::new(),
                    other => js_spread(other),
                };
                for (key, value) in js_entries(given) {
                    set_field(&mut provenance, key, value.clone());
                }
                set_field(&mut merged, "provenance", Value::Object(provenance));
            }
        }
        let existing_map = existing.as_object();
        let merged_value = Value::Object(merged);
        if same_content_value(existing, &merged_value) {
            return Ok(Some(Merged::Same));
        }
        let Value::Object(mut merged) = merged_value else {
            unreachable!("built as an object")
        };
        let old = |key: &str| existing_map.and_then(|map| map.get(key));

        let mut changed_fields: Vec<String> = js_entries(&fields.set)
            .into_iter()
            .map(|(key, _)| key.clone())
            .chain(fields.clear.iter().cloned())
            .filter(|key| {
                Some(key.as_str()) != immutable_key && !same_content(old(key), merged.get(key))
            })
            .collect();
        if include_ops.is_some()
            && !changed_fields.iter().any(|key| key == "include")
            && !same_content(old("include"), merged.get("include"))
        {
            changed_fields.push("include".to_string());
        }
        if step_ops.is_some()
            && !changed_fields.iter().any(|key| key == "steps")
            && !same_content(old("steps"), merged.get("steps"))
        {
            changed_fields.push("steps".to_string());
        }
        // Elements without provenance are static (from the index); a tour without it predates tour provenance
        // and counts as written by the llm.
        if !merged.contains_key("provenance") {
            let origin = if kind == Kind::Tour { "llm" } else { "static" };
            merged.insert("provenance".to_string(), json!({ "origin": origin }));
        }
        let commit = self.index.commit().to_string();
        let actor = self.actor;
        let provenance = merged.get_mut("provenance").expect("set above");
        let origin = match &*provenance {
            Value::Null => return Err(null_read("origin")),
            Value::Object(p) => p.get("origin").cloned(),
            _ => None,
        };
        if actor == Actor::User {
            if origin.as_ref().and_then(Value::as_str) != Some("user") && !changed_fields.is_empty()
            {
                match provenance {
                    Value::Object(p) => {
                        let mut fields = match p.get("userFields") {
                            None | Some(Value::Null) => Vec::new(),
                            Some(Value::Array(items)) => items.clone(),
                            Some(Value::String(text)) => text
                                .chars()
                                .map(|ch| Value::String(ch.to_string()))
                                .collect(),
                            Some(_) => {
                                return Err(Error::new(
                                    "(provenance.userFields ?? []) is not iterable",
                                ))
                            }
                        };
                        fields.extend(changed_fields.into_iter().map(Value::String));
                        set_field(p, "userFields", Value::Array(unique_values(fields)));
                    }
                    // a property set on a list is not written to the file
                    Value::Array(_) => {}
                    other => {
                        let kind = match other {
                            Value::String(_) => "string",
                            Value::Number(_) => "number",
                            _ => "boolean",
                        };
                        return Err(Error::new(format!(
                            "Cannot create property 'userFields' on {kind} '{}'",
                            js_string(Some(other))
                        )));
                    }
                }
            }
        } else if origin.as_ref().and_then(Value::as_str) == Some("llm") {
            if let Value::Object(p) = provenance {
                set_field(p, "commit", Value::String(commit));
            }
        }
        Ok(Some(Merged::Changed(Value::Object(merged))))
    }

    /// `stepsUpdate` of a sequence view patch: the shape of the list (an array of objects with the `id` of a step
    /// and fields the step has) is checked here. `Ok(None)` when the patch has none, `Err(())` after an error.
    fn step_ops(
        &mut self,
        raw: &JsonMap,
        path: &str,
        view_id: &str,
        owner: Owner,
    ) -> Result<Result<Option<StepOps>, ()>, Error> {
        let Some(list) = raw.get("stepsUpdate") else {
            return Ok(Ok(None));
        };
        let spec: &Spec = if owner == Owner::Tour {
            &TOUR_STEP_UPDATE_SPEC
        } else {
            &STEP_SPEC
        };
        let Some(entries) = list.as_array() else {
            self.error(
                format!("{path}.stepsUpdate"),
                "stepsUpdate must be an array of {id, ...fields of the step to change}",
                Some(view_id),
            );
            return Ok(Err(()));
        };
        let mut updates = Vec::new();
        let mut first: HashMap<String, usize> = HashMap::new();
        let mut ok = true;
        for (j, entry) in entries.iter().enumerate() {
            let at = format!("{path}.stepsUpdate[{j}]");
            let Some(fields) = entry.as_object() else {
                self.error(
                    at,
                    "stepsUpdate entry must be an object {id, ...fields to change}",
                    Some(view_id),
                );
                ok = false;
                continue;
            };
            let Some(id) = str_field(entry, "id").filter(|id| !id.is_empty()) else {
                self.error(
                    format!("{at}.id"),
                    "stepsUpdate entry needs the \"id\" of an existing step",
                    Some(view_id),
                );
                ok = false;
                continue;
            };
            if let Some(again) = first.get(id) {
                let message = format!(
                    "step \"{id}\" appears twice in stepsUpdate (also at stepsUpdate[{again}]); merge the two entries"
                );
                self.error_code(
                    format!("{at}.id"),
                    message,
                    Some(view_id),
                    IssueCode::DuplicateId,
                );
                ok = false;
                continue;
            }
            first.insert(id.to_string(), j);
            if !self.check_fields(fields, spec, &at, Some(view_id), true)? {
                ok = false;
                continue;
            }
            if owner == Owner::Tour {
                if let Some(Value::Object(editor)) = fields.get("editor") {
                    if !self.check_fields(
                        editor,
                        &EDITOR_SPEC,
                        &format!("{at}.editor"),
                        Some(view_id),
                        false,
                    )? {
                        ok = false;
                        continue;
                    }
                }
            }
            updates.push(StepUpdate {
                id: id.to_string(),
                fields: entry.clone(),
                path: at,
            });
        }
        Ok(if ok {
            Ok(Some(StepOps { owner, updates }))
        } else {
            Err(())
        })
    }

    /// Why `step_id` is not a step of `view_id` (or of a tour), and what to use instead.
    fn unknown_step(
        &self,
        view_id: &str,
        step_id: &str,
        steps: &[String],
        kind: Owner,
    ) -> Result<String, Error> {
        let listed = if steps.is_empty() {
            "none".to_string()
        } else {
            list_ids(steps, 8)
        };
        let near = suggest_ids(step_id, steps, 3);
        let near = if near.is_empty() {
            String::new()
        } else {
            format!(". Did you mean: {}?", near.join(", "))
        };
        if kind == Owner::Tour {
            return Ok(format!(
                "step {step_id} is not a step of {view_id} (its steps: {listed}){near}. To add a step, send the tour's steps whole"
            ));
        }
        for other in list_of(&self.work, "views") {
            if other.is_null() {
                return Err(null_read("id"));
            }
            if str_field(other, "id") == Some(view_id) {
                continue;
            }
            let Some(Value::Array(other_steps)) = other.get("steps") else {
                continue;
            };
            for step in other_steps {
                if step.is_null() {
                    return Err(null_read("id"));
                }
                if str_field(step, "id") == Some(step_id) {
                    return Ok(format!(
                        "step {step_id} belongs to {}, not to {view_id}",
                        js_string(other.get("id"))
                    ));
                }
            }
        }
        Ok(format!(
            "step {step_id} is not a step of {view_id} (its steps: {listed}){near}"
        ))
    }

    /// Merges the `stepsUpdate` entries into `merged.steps` (after `steps`, when the patch sent both): each entry's
    /// fields go into the step with its id. A sequence step's `anchors` (a tour step's `code`) are built like anywhere
    /// else and replace the step's; `null` clears `summary` or `edge` (a tour step's `note`, `code` or `editor`).
    /// Skipped with a `protected` warning when the user edited the view's (or tour's) steps. False when an entry
    /// names no step or a field is wrong (every problem is reported).
    fn apply_step_updates(
        &mut self,
        merged: &mut JsonMap,
        ops: &StepOps,
        locked: bool,
        path: &str,
        view_id: &str,
    ) -> Result<bool, Error> {
        if locked {
            self.warn_code(
                format!("{path}.stepsUpdate"),
                format!("stepsUpdate of {view_id} was skipped: its steps were edited by the user and are kept as they are"),
                Some(view_id),
                IssueCode::Protected,
            );
            return Ok(true);
        }
        let tour = ops.owner == Owner::Tour;
        let mut steps: Vec<Value> = match merged.get("steps") {
            Some(Value::Array(steps)) => steps.clone(),
            _ => Vec::new(),
        };
        let known: Vec<String> = ids_of(&steps)?.into_iter().map(js_string).collect();
        let mut ok = true;
        for update in &ops.updates {
            let Some(at) = find_by_id(&steps, &update.id)? else {
                let message = self.unknown_step(view_id, &update.id, &known, ops.owner)?;
                self.error_code(
                    format!("{}.id", update.path),
                    message,
                    Some(view_id),
                    IssueCode::UnknownId,
                );
                ok = false;
                continue;
            };
            // tour step ids are only unique inside their tour: they are not tracked for `remove`
            if !tour {
                self.updated_steps
                    .insert(update.id.clone(), update.path.clone());
            }
            let mut next: JsonMap = steps[at].as_object().cloned().unwrap_or_default();
            let fields = update.fields.as_object().cloned().unwrap_or_default();
            for (key, value) in js_entries(&fields) {
                if key == "id" {
                    continue;
                }
                if value.is_null() {
                    delete_field(&mut next, key);
                } else if (!tour && key == "anchors") || (tour && key == "code") {
                    let owner = if tour { view_id } else { update.id.as_str() };
                    match self.anchors(value, &format!("{}.{key}", update.path), owner) {
                        None => ok = false,
                        Some(anchors) => set_field(&mut next, key, Value::Array(anchors)),
                    }
                } else {
                    set_field(&mut next, key, value.clone());
                }
            }
            steps[at] = Value::Object(next);
        }
        set_field(merged, "steps", Value::Array(steps));
        Ok(ok)
    }

    /// After a view was merged: the steps `stepsUpdate` changed are changed ids too, and their issues point at
    /// their entry in the patch.
    fn note_step_updates(
        &mut self,
        view_id: &str,
        before: &Value,
        after: &Value,
        ops: &StepOps,
        has_steps: bool,
    ) -> Result<(), Error> {
        let steps_of = |view: &Value| -> Vec<Value> {
            match view.get("steps") {
                Some(Value::Array(steps)) => steps.clone(),
                _ => Vec::new(),
            }
        };
        let before_steps = steps_of(before);
        let mut old: HashMap<String, Value> = HashMap::new();
        for (step, id) in before_steps.iter().zip(ids_of(&before_steps)?) {
            if let Some(Value::String(id)) = id {
                old.insert(id.clone(), step.clone());
            }
        }
        let after_steps = steps_of(after);
        let mut paths: IndexMap<String, String> = IndexMap::new();
        for update in &ops.updates {
            let Some(now) = find_by_id(&after_steps, &update.id)?.map(|at| &after_steps[at]) else {
                continue;
            };
            if same_content(old.get(&update.id), Some(now)) {
                continue;
            }
            if ops.owner == Owner::Tour {
                // a tour step's id is only unique in its tour: it is named `<tour id>/<step id>`, like its anchors' owner
                self.changed.push(format!("{view_id}/{}", update.id));
            } else {
                self.changed.push(update.id.clone());
                self.touched.insert(update.id.clone(), update.path.clone());
            }
            paths.insert(update.id.clone(), update.path.clone());
        }
        if !paths.is_empty() {
            self.step_update_paths.insert(view_id.to_string(), paths);
        }
        if !has_steps {
            self.steps_update_only.insert(view_id.to_string());
        }
        Ok(())
    }

    /// `includeAdd` / `includeRemove` of a graph view: validated here (types are checked with the other
    /// fields). `Ok(None)` when the patch has neither, `Err(())` after reporting an error.
    fn include_ops(
        &mut self,
        raw: &JsonMap,
        path: &str,
        id: &str,
    ) -> Result<Option<IncludeOps>, ()> {
        if !raw.contains_key("includeAdd") && !raw.contains_key("includeRemove") {
            return Ok(None);
        }
        let strings = |key: &str| -> Vec<String> {
            crate::util::unique(
                crate::util::arr(raw.get(key))
                    .iter()
                    .filter_map(|id| id.as_str().map(str::to_string)),
            )
        };
        let add = strings("includeAdd");
        let remove = strings("includeRemove");
        let mut ok = true;
        for (k, rid) in remove.iter().enumerate() {
            if add.contains(rid) {
                self.error(
                    format!("{path}.includeRemove[{k}]"),
                    format!("{rid} is in both includeAdd and includeRemove of {id}; give it to one of them"),
                    Some(id),
                );
                ok = false;
            }
        }
        if ok {
            Ok(Some(IncludeOps { add, remove }))
        } else {
            Err(())
        }
    }

    /// Applies `includeRemove`, then `includeAdd`, to `merged.include` (see patch.ts for the rules).
    fn apply_include_ops(
        &mut self,
        merged: &mut JsonMap,
        ops: &IncludeOps,
        locked: bool,
        path: &str,
        id: &str,
    ) {
        let mut list: Vec<Value> = match merged.get("include") {
            Some(Value::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        let has =
            |list: &[Value], wanted: &str| list.iter().any(|entry| entry.as_str() == Some(wanted));
        if !ops.remove.is_empty() {
            if locked {
                self.warn_code(
                    format!("{path}.includeRemove"),
                    format!("includeRemove of {id} was skipped: its include was edited by the user and is kept as it is (includeAdd still works)"),
                    Some(id),
                    IssueCode::Protected,
                );
            } else {
                for (k, rid) in ops.remove.iter().enumerate() {
                    if !has(&list, rid) {
                        self.warn(
                            format!("{path}.includeRemove[{k}]"),
                            format!("{rid} is not in the include of {id}; nothing to remove"),
                            Some(id),
                        );
                    }
                }
                list.retain(|entry| {
                    !entry
                        .as_str()
                        .is_some_and(|entry| ops.remove.iter().any(|rid| rid == entry))
                });
            }
        }
        for add in &ops.add {
            if !has(&list, add) {
                list.push(Value::String(add.clone()));
            }
        }
        set_field(merged, "include", Value::Array(list));
    }

    fn create_element(
        &mut self,
        kind: Kind,
        raw: &JsonMap,
        path: &str,
        id: &str,
    ) -> Result<Option<Value>, Error> {
        let fields = self.convert_fields(kind, raw, path, id, &HashSet::new())?;
        let provenance = self.new_provenance(raw, path, id)?;
        let (Some(fields), Some(provenance)) = (fields, provenance) else {
            return Ok(None);
        };
        let f = &fields.set;
        if let Some(first) = fields.clear.first() {
            self.warn(
                format!("{path}.{first}"),
                format!(
                    "{} is null on a new element; ignored",
                    fields.clear.join(", ")
                ),
                Some(id),
            );
        }
        let anchors = f.get("anchors").cloned().unwrap_or_else(|| json!([]));
        let mut out = JsonMap::new();
        let mut put = |key: &str, value: Value| {
            out.insert(key.to_string(), value);
        };
        let opt = |key: &str| f.get(key).cloned();

        if kind == Kind::Node {
            let Some(expected) = node_kind_of_id(id) else {
                self.error_code(
                    format!("{path}.id"),
                    format!("node id \"{id}\" must be \"dir:<path>\", \"file:<path>\", \"sym:<file>#<symbol>\", \"repo\" or \"grp:<slug>\""),
                    Some(id),
                    IssueCode::BadId,
                );
                return Ok(None);
            };
            if let Some(given) = f.get("kind") {
                if given.as_str() != Some(expected.as_str()) {
                    self.error_code(
                        format!("{path}.kind"),
                        format!(
                            "node {id} has kind \"{}\" but its id says \"{}\"",
                            js_string(Some(given)),
                            expected.as_str()
                        ),
                        Some(id),
                        IssueCode::BadId,
                    );
                    return Ok(None);
                }
            }
            let label: Value;
            let parent: Value;
            if expected == NodeKind::Group {
                let Some(given) = opt("label") else {
                    return Ok(self.missing(path, id, "label"));
                };
                // a box with a role (a database, an external API) may stand for no code of the repo at all
                if !f.contains_key("members") && !f.contains_key("role") {
                    return Ok(self.missing(path, id, "members"));
                }
                label = given;
                parent = opt("parent").unwrap_or_else(|| json!(crate::ids::REPO_ID));
            } else {
                if !self.structure().has_node(id) {
                    self.error_code(
                        format!("{path}.id"),
                        format!("{} {id} does not exist in the index; only existing files, directories and symbols can be given a stored overlay", expected.as_str()),
                        Some(id),
                        IssueCode::UnknownId,
                    );
                    return Ok(None);
                }
                label = match opt("label") {
                    Some(label) => label,
                    None => self.default_label_of(id),
                };
                parent = match self.structure().parent(id) {
                    Some(parent) => Value::String(parent),
                    None => Value::Null,
                };
            }
            put("id", json!(id));
            put("kind", json!(expected.as_str()));
            put("label", label);
            for key in ["summary", "detail"] {
                if let Some(value) = opt(key) {
                    put(key, value);
                }
            }
            put("parent", parent);
            if let Some(members) = opt("members") {
                put("members", members);
            } else if expected == NodeKind::Group {
                put("members", json!([]));
            }
            for key in ["role", "tech", "opens", "sketch"] {
                if let Some(value) = opt(key) {
                    put(key, value);
                }
            }
            put("anchors", anchors);
            put("provenance", provenance);
            return Ok(Some(Value::Object(out)));
        }

        if kind == Kind::Edge {
            let parsed = parse_id(id);
            let derived = match parsed {
                ParsedId::Edge { .. } => None,
                ParsedId::DerivedEdge { kind, from, to } => Some((kind, from, to)),
                _ => {
                    self.error_code(
                        format!("{path}.id"),
                        format!("edge id \"{id}\" must start with \"edge:\" (stored edges are \"edge:<slug>\")"),
                        Some(id),
                        IssueCode::BadId,
                    );
                    return Ok(None);
                }
            };
            let from = opt("from").or_else(|| derived.map(|d| json!(d.1)));
            let to = opt("to").or_else(|| derived.map(|d| json!(d.2)));
            let edge_kind = opt("kind").or_else(|| derived.map(|d| json!(d.0.as_str())));
            let label = opt("label").or_else(|| derived.map(|_| json!("")));
            let Some(from) = from else {
                return Ok(self.missing(path, id, "from"));
            };
            let Some(to) = to else {
                return Ok(self.missing(path, id, "to"));
            };
            let Some(edge_kind) = edge_kind else {
                return Ok(self.missing(path, id, "kind"));
            };
            let Some(label) = label else {
                return Ok(self.missing(path, id, "label"));
            };
            put("id", json!(id));
            put("from", from);
            put("to", to);
            put("kind", edge_kind);
            put("label", label);
            for key in ["summary", "detail", "via"] {
                if let Some(value) = opt(key) {
                    put(key, value);
                }
            }
            put("anchors", anchors);
            put("provenance", provenance);
            return Ok(Some(Value::Object(out)));
        }

        let Some(label) = opt("label") else {
            return Ok(self.missing(path, id, "label"));
        };
        put("id", json!(id));
        put("label", label);
        for key in ["summary", "detail"] {
            if let Some(value) = opt(key) {
                put(key, value);
            }
        }
        put("anchors", anchors);
        if let Some(related) = opt("related") {
            put("related", related);
        }
        put("provenance", provenance);
        Ok(Some(Value::Object(out)))
    }

    /// `defaultLabel(id, this.index, this.work.repo?.name ?? "repo")`: the repo's node takes the name as stored.
    fn default_label_of(&self, id: &str) -> Value {
        let name = self
            .work
            .get("repo")
            .filter(|repo| repo.is_object())
            .and_then(|repo| repo.get("name"))
            .filter(|name| !name.is_null());
        match (parse_id(id), name) {
            (ParsedId::Repo, Some(name)) => name.clone(),
            (_, name) => {
                let repo_name = match name {
                    Some(Value::String(text)) => text.clone(),
                    Some(other) => js_string(Some(other)),
                    None => "repo".to_string(),
                };
                Value::String(default_label(id, self.index, &repo_name))
            }
        }
    }

    fn missing<V>(&mut self, path: &str, id: &str, field: &str) -> Option<V> {
        self.error(
            format!("{path}.{field}"),
            format!("new {} {id} needs \"{field}\"", path_owner(path)),
            Some(id),
        );
        None
    }

    // ─── Views and tours ────────────────────────────────────────────────────────────────────────

    fn upsert_view(&mut self, raw: &Value, i: usize) -> Result<bool, Error> {
        let path = format!("views[{i}]");
        let Some(fields) = raw.as_object() else {
            self.error(
                path,
                "view must be an object with an \"id\" and a \"type\"",
                None,
            );
            return Ok(false);
        };
        let Some(id) = str_field(raw, "id").filter(|id| !id.is_empty()) else {
            self.error(
                format!("{path}.id"),
                "view needs a non-empty string \"id\"",
                None,
            );
            return Ok(false);
        };
        let at = find_by_id(list_of(&self.work, "views"), id)?;
        let given = fields.get("type").filter(|ty| !ty.is_null());
        let ty = match (given, at) {
            (Some(ty), _) => Some(ty.clone()),
            (None, Some(at)) => list_of(&self.work, "views")[at].get("type").cloned(),
            (None, None) => None,
        };
        let kind = match ty.as_ref().and_then(Value::as_str) {
            Some("graph") => Kind::Graph,
            Some("sequence") => Kind::Sequence,
            Some("flow") => Kind::Flow,
            _ => {
                let got = fields
                    .get("type")
                    .map_or("undefined".to_string(), json_stringify);
                self.error(
                    format!("{path}.type"),
                    format!("view.type must be \"graph\", \"sequence\" or \"flow\" (got {got})"),
                    Some(id),
                );
                return Ok(false);
            }
        };
        let ty = ty.expect("a known type");
        let spec: &Spec = if kind == Kind::Graph {
            &GRAPH_SPEC
        } else {
            &SEQUENCE_SPEC
        };
        let mut checked = fields.clone();
        set_field(&mut checked, "type", ty.clone());
        if !self.check_fields(&checked, spec, &path, Some(id), true)? {
            return Ok(false);
        }
        let ops = if kind == Kind::Graph {
            match self.include_ops(fields, &path, id) {
                Ok(ops) => ops,
                Err(()) => return Ok(false),
            }
        } else {
            None
        };
        let step_ops = if kind == Kind::Graph {
            None
        } else {
            match self.step_ops(fields, &path, id, Owner::View)? {
                Ok(ops) => ops,
                Err(()) => return Ok(false),
            }
        };

        let Some(at) = at else {
            if step_ops.is_some() {
                self.error(
                    format!("{path}.stepsUpdate"),
                    format!("stepsUpdate changes steps that exist already, and {id} is a new view: send its steps whole"),
                    Some(id),
                );
                return Ok(false);
            }
            let Some(created) = self.create_view(kind, &ty, fields, &path, id, ops.as_ref())?
            else {
                return Ok(false);
            };
            list_mut(&mut self.work, "views").push(created);
            self.touched.insert(id.to_string(), path);
            self.changed.push(id.to_string());
            if let Some(ops) = ops.filter(|ops| !ops.add.is_empty()) {
                self.include_adds.insert(id.to_string(), ops.add);
            }
            return Ok(true);
        };
        let existing = list_of(&self.work, "views")[at].clone();
        if self.skip_user_owned(&existing, id, &path) {
            return Ok(true);
        }
        let before: Vec<Option<Value>> = match existing.get("steps") {
            Some(Value::Array(steps)) => ids_of(steps)?.into_iter().map(|id| id.cloned()).collect(),
            _ => Vec::new(),
        };
        let Some(merged) = self.merge_existing(
            kind,
            &existing,
            fields,
            &path,
            id,
            Some("type"),
            ops.as_ref(),
            step_ops.as_ref(),
        )?
        else {
            return Ok(false);
        };
        let Merged::Changed(merged) = merged else {
            return Ok(true);
        };
        if let Some(ops) = ops.as_ref().filter(|ops| !ops.add.is_empty()) {
            self.include_adds.insert(id.to_string(), ops.add.clone());
        }
        if matches!(kind, Kind::Sequence | Kind::Flow) {
            if let Some(Value::Array(steps)) = merged.get("steps") {
                let after: Vec<Option<&Value>> = steps.iter().map(|step| step.get("id")).collect();
                // `new Set(after).has(sid)`: an id that is no text is a different value after the merge's copy
                let dropped: Vec<Value> = before
                    .iter()
                    .filter(|sid| !after.iter().any(|now| same_value_zero(sid.as_ref(), *now)))
                    .map(|sid| sid.clone().unwrap_or(Value::Null))
                    .collect();
                if !dropped.is_empty() {
                    self.warn_code(
                        format!("{path}.steps"),
                        format!(
                            "steps {} were dropped from {id}; tours may point at step ids, and step ids should never be renumbered",
                            js_join(&dropped, ", ")
                        ),
                        Some(id),
                        IssueCode::Step,
                    );
                }
            }
        }
        list_mut(&mut self.work, "views")[at] = merged.clone();
        self.touched.insert(id.to_string(), path);
        self.changed.push(id.to_string());
        if let Some(step_ops) = &step_ops {
            self.note_step_updates(
                id,
                &existing,
                &merged,
                step_ops,
                fields.contains_key("steps"),
            )?;
        }
        Ok(true)
    }

    fn create_view(
        &mut self,
        kind: Kind,
        ty: &Value,
        raw: &JsonMap,
        path: &str,
        id: &str,
        ops: Option<&IncludeOps>,
    ) -> Result<Option<Value>, Error> {
        let fields = self.convert_fields(kind, raw, path, id, &HashSet::new())?;
        let provenance = self.new_provenance(raw, path, id)?;
        let (Some(fields), Some(provenance)) = (fields, provenance) else {
            return Ok(None);
        };
        let f = &fields.set;
        let Some(title) = f.get("title").cloned() else {
            return Ok(self.missing(path, id, "title"));
        };
        let scope = f
            .get("scope")
            .cloned()
            .unwrap_or_else(|| json!({ "root": crate::ids::REPO_ID, "depth": 1 }));
        if let Some(given) = f.get("scope") {
            if given.get("root").is_none() || given.get("depth").is_none() {
                self.error(
                    format!("{path}.scope"),
                    "scope needs \"root\" and \"depth\" (or omit scope for {root: \"repo\", depth: 1})",
                    Some(id),
                );
                return Ok(None);
            }
        }
        let mut out = JsonMap::new();
        if kind == Kind::Graph {
            // A new view may be given its nodes as `include` or as `includeAdd`.
            if !f.contains_key("include") && ops.is_none_or(|ops| ops.add.is_empty()) {
                return Ok(self.missing(path, id, "include"));
            }
            let mut draft = JsonMap::new();
            draft.insert(
                "include".to_string(),
                f.get("include").cloned().unwrap_or_else(|| json!([])),
            );
            if let Some(ops) = ops {
                self.apply_include_ops(&mut draft, ops, false, path, id);
            }
            out.insert("id".to_string(), json!(id));
            out.insert("type".to_string(), json!("graph"));
            out.insert("title".to_string(), title);
            out.insert("scope".to_string(), scope);
            out.insert("include".to_string(), draft["include"].clone());
            for key in [
                "edgeKinds",
                "hidden",
                "excludeFiles",
                "stubs",
                "boxText",
                "render",
                "layout",
            ] {
                if let Some(value) = f.get(key) {
                    out.insert(key.to_string(), value.clone());
                }
            }
            out.insert("provenance".to_string(), provenance);
            return Ok(Some(Value::Object(out)));
        }
        let Some(participants) = f.get("participants").cloned() else {
            return Ok(self.missing(path, id, "participants"));
        };
        let Some(steps) = f.get("steps").cloned() else {
            return Ok(self.missing(path, id, "steps"));
        };
        out.insert("id".to_string(), json!(id));
        out.insert("type".to_string(), ty.clone());
        out.insert("title".to_string(), title);
        out.insert("scope".to_string(), scope);
        out.insert("participants".to_string(), participants);
        out.insert("steps".to_string(), steps);
        for key in ["frames", "layout"] {
            if let Some(value) = f.get(key) {
                out.insert(key.to_string(), value.clone());
            }
        }
        out.insert("provenance".to_string(), provenance);
        Ok(Some(Value::Object(out)))
    }

    fn upsert_tour(&mut self, raw: &Value, i: usize) -> Result<bool, Error> {
        let path = format!("tours[{i}]");
        let Some(fields) = raw.as_object() else {
            self.error(path, "tour must be an object with an \"id\"", None);
            return Ok(false);
        };
        let Some(id) = str_field(raw, "id").filter(|id| !id.is_empty()) else {
            self.error(
                format!("{path}.id"),
                "tour needs a non-empty string \"id\"",
                None,
            );
            return Ok(false);
        };
        if !self.check_fields(fields, &TOUR_SPEC, &path, Some(id), true)? {
            return Ok(false);
        }
        let at = find_by_id(list_of(&self.work, "tours"), id)?;
        let step_ops = match self.step_ops(fields, &path, id, Owner::Tour)? {
            Ok(ops) => ops,
            Err(()) => return Ok(false),
        };
        let Some(at) = at else {
            if step_ops.is_some() {
                self.error(
                    format!("{path}.stepsUpdate"),
                    format!("stepsUpdate changes steps that exist already, and {id} is a new tour: send its steps whole"),
                    Some(id),
                );
                return Ok(false);
            }
            let converted = self.convert_fields(Kind::Tour, fields, &path, id, &HashSet::new())?;
            let provenance = self.new_provenance(fields, &path, id)?;
            let (Some(converted), Some(provenance)) = (converted, provenance) else {
                return Ok(false);
            };
            for required in ["title", "steps"] {
                if !converted.set.contains_key(required) {
                    let _: Option<()> = self.missing(&path, id, required);
                    return Ok(false);
                }
            }
            let mut tour = JsonMap::new();
            tour.insert("id".to_string(), json!(id));
            tour.insert("title".to_string(), converted.set["title"].clone());
            if let Some(summary) = converted.set.get("summary") {
                tour.insert("summary".to_string(), summary.clone());
            }
            tour.insert("steps".to_string(), converted.set["steps"].clone());
            tour.insert("provenance".to_string(), provenance);
            list_mut(&mut self.work, "tours").push(Value::Object(tour));
            self.touched.insert(id.to_string(), path);
            self.changed.push(id.to_string());
            return Ok(true);
        };
        let existing = list_of(&self.work, "tours")[at].clone();
        if self.skip_user_owned(&existing, id, &path) {
            return Ok(true);
        }
        let Some(merged) = self.merge_existing(
            Kind::Tour,
            &existing,
            fields,
            &path,
            id,
            None,
            None,
            step_ops.as_ref(),
        )?
        else {
            return Ok(false);
        };
        let Merged::Changed(merged) = merged else {
            return Ok(true);
        };
        list_mut(&mut self.work, "tours")[at] = merged.clone();
        self.touched.insert(id.to_string(), path);
        self.changed.push(id.to_string());
        if let Some(step_ops) = &step_ops {
            self.note_step_updates(
                id,
                &existing,
                &merged,
                step_ops,
                fields.contains_key("steps"),
            )?;
        }
        Ok(true)
    }

    // ─── Validation of the result ───────────────────────────────────────────────────────────────

    fn validate(mut self) -> Result<ApplyResult, Error> {
        let before = validate_explainer(
            self.input,
            self.index,
            self.texts,
            &ValidateOptions {
                mode: Some(ValidateMode::Strict),
                assume_ids: Vec::new(),
            },
        )?;
        let after = validate_explainer(
            &self.work,
            self.index,
            self.texts,
            &ValidateOptions {
                mode: Some(ValidateMode::Strict),
                assume_ids: self.assumed.iter().cloned().collect(),
            },
        )?;
        let key = |issue: &Issue| {
            format!(
                "{}|{}|{}",
                issue.code.map_or("", |code| code.as_str()),
                issue.element_id.as_deref().unwrap_or(""),
                issue.message
            )
        };
        let known_before: HashSet<String> = before.iter().map(key).collect();
        let rewrite = self.path_rewriter()?;

        let mut ignored = 0;
        let mut first_ignored: Option<String> = None;
        for issue in after {
            // What an llm edge's evidence needs is an anchor at each end: one that failed to build is reported
            // already, and the edge cannot be judged until it is fixed.
            if issue.code == Some(IssueCode::Evidence)
                && issue
                    .element_id
                    .as_ref()
                    .is_some_and(|id| self.anchor_failures.contains(id))
            {
                continue;
            }
            let touched = issue
                .element_id
                .as_ref()
                .is_some_and(|id| self.touched.contains_key(id));
            let is_new = !known_before.contains(&key(&issue));
            let mut shown = issue.clone();
            shown.path = match self.include_add_path(&issue) {
                Some(path) => path,
                None => rewrite.rewrite(&issue.path),
            };
            if issue.severity == IssueSeverity::Error {
                if self.actor == Actor::Llm && issue.user_locked.is_some() && touched && !is_new {
                    // The patch changed an element whose anchors the user owns and cannot repair them: the problem
                    // stays visible, but it must not block the re-explanation (it would need the user first).
                    shown.severity = IssueSeverity::Warning;
                    self.issues.push(shown);
                } else if is_new || touched {
                    self.issues.push(shown);
                } else {
                    ignored += 1;
                    if first_ignored.is_none() {
                        first_ignored = Some(format!("{}: {}", issue.path, issue.message));
                    }
                }
            } else if is_new || touched || issue.code == Some(IssueCode::Commit) {
                self.issues.push(shown);
            }
        }
        if ignored > 0 {
            self.warn(
                "",
                format!(
                    "{ignored} existing validation error(s) in parts of the explainer this patch did not touch were ignored (first: {}); run `xpl validate` to see them",
                    first_ignored.unwrap_or_default()
                ),
                None,
            );
        }
        if self
            .issues
            .iter()
            .any(|issue| issue.severity == IssueSeverity::Error)
        {
            return Ok(self.fail());
        }
        let changed = crate::util::unique(std::mem::take(&mut self.changed));
        Ok(ApplyResult {
            ok: true,
            explainer: self.work,
            issues: self.issues,
            changed,
        })
    }

    /// An issue on `views[n].include[j]` whose id came from the patch's `includeAdd` points at
    /// `views[i].includeAdd[k]` in the patch; `None` for every other issue.
    fn include_add_path(&self, issue: &Issue) -> Option<String> {
        static INCLUDE_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^views\[([0-9]+)\]\.include\[([0-9]+)\]$").expect("a valid pattern")
        });
        let element_id = issue.element_id.as_ref()?;
        let adds = self.include_adds.get(element_id)?;
        let patch_path = self.touched.get(element_id)?;
        let at = INCLUDE_RE.captures(&issue.path)?;
        let view = at[1]
            .parse::<usize>()
            .ok()
            .and_then(|n| list_of(&self.work, "views").get(n));
        let entry = view
            .filter(|view| !view.is_null())
            .and_then(|view| view.get("include"))
            .filter(|include| !include.is_null())
            .and_then(|include| at[2].parse::<usize>().ok().and_then(|n| include.get(n)));
        let k = adds
            .iter()
            .position(|add| entry.and_then(Value::as_str) == Some(add.as_str()))?;
        Some(format!("{patch_path}.includeAdd[{k}]"))
    }

    /// Maps paths into the merged explainer (`nodes[3]`) back to the patch (`nodes[0]`).
    fn path_rewriter(&self) -> Result<PathRewriter, Error> {
        let mut prefixes: Vec<(String, String)> = Vec::new();
        let mut collapse: Vec<(String, String)> = Vec::new();
        // A step that `stepsUpdate` changed is the entry of that list in the patch, not `steps[j]`; the other steps
        // of a view sent only `stepsUpdate` are not in the patch at all (the message names the step).
        // Where a view or tour sits in the merged explainer: `views[2]` / `tours[0]`, with its steps.
        let locate = |id: &str| -> Result<Option<(String, Option<&Value>)>, Error> {
            for list in ["views", "tours"] {
                let items = list_of(&self.work, list);
                if let Some(at) = find_by_id(items, id)? {
                    return Ok(Some((format!("{list}[{at}]"), items[at].get("steps"))));
                }
            }
            Ok(None)
        };
        for (owner_id, steps) in &self.step_update_paths {
            let Some((prefix, Some(Value::Array(found)))) = locate(owner_id)? else {
                continue;
            };
            for (step_id, patch_path) in steps {
                if let Some(step_at) = find_by_id(found, step_id)? {
                    prefixes.push((format!("{prefix}.steps[{step_at}]"), patch_path.clone()));
                }
            }
        }
        for owner_id in &self.steps_update_only {
            let found = locate(owner_id)?;
            if let (Some((prefix, _)), Some(patch_path)) = (found, self.touched.get(owner_id)) {
                collapse.push((format!("{prefix}.steps["), patch_path.clone()));
            }
        }
        for (id, patch_path) in &self.touched {
            let list = &patch_path[..patch_path.find('[').unwrap_or(patch_path.len())];
            if let Some(at) = find_by_id(list_of(&self.work, list), id)? {
                prefixes.push((format!("{list}[{at}]"), patch_path.clone()));
            }
        }
        Ok(PathRewriter { prefixes, collapse })
    }
}

/// `SameValueZero` of two ids read from different copies: an object or a list is never the same.
fn same_value_zero(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => !(a.is_object() || a.is_array()) && js_strict_equal(Some(a), Some(b)),
        _ => false,
    }
}

struct PathRewriter {
    prefixes: Vec<(String, String)>,
    collapse: Vec<(String, String)>,
}

impl PathRewriter {
    fn rewrite(&self, path: &str) -> String {
        for (from, to) in &self.prefixes {
            if let Some(rest) = path.strip_prefix(from.as_str()) {
                if rest.is_empty() || rest.starts_with('.') || rest.starts_with('[') {
                    return format!("{to}{rest}");
                }
            }
        }
        for (from, to) in &self.collapse {
            if path.starts_with(from.as_str()) {
                return to.clone();
            }
        }
        path.to_string()
    }
}
