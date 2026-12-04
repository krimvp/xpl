//! Port of `packages/core/src/model.ts`.
//!
//! `ExplainerModel` (ARCHITECTURE.md section 4.3): the explainer merged with the index. Derived
//! structural nodes (repo / dir / file / symbol) overlaid by stored nodes with the same id, stored
//! groups, edges, concepts, views, tours and sequence steps, plus the structural parent chain.
//!
//! # How the Rust model differs in shape (PORTING.md, Decision 9)
//!
//! - The model borrows the explainer and the index (`ExplainerModel<'a>`); it does not copy either.
//! - A stored entry (an edge, a concept, a view, a tour, a step) comes back as `&'a Value`: the JSON as the
//!   file holds it, which may be anything in a file that validation has not accepted (Decision 1).
//! - A node comes back as a [`ModelNode`] built on the spot: its computed fields are typed, the fields a
//!   stored node passes through are read from the stored entry by its accessors. TypeScript keeps the built
//!   nodes in a cache and returns the same object twice; here `has_node`, `parent` and `element_type` answer
//!   without building one.
//! - Every lookup returns. Where the TypeScript recursion does not end (two stored groups that name each
//!   other as `parent`, or index symbols that do), these methods walk the chain once and stop at the first
//!   repeat; [`ExplainerModel::stack_overflow`] says whether TypeScript would have thrown (Decision 7).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use indexmap::IndexSet;
use serde_json::{json, Value};

use crate::ids::{dir_id, file_id, parse_id, sym_id, DerivedEdgeKind, ParsedId, REPO_ID};
use crate::index_model::{base_name, dir_of, IndexModel};
use crate::languages::symbol_kind_word;
use crate::schema::{ElementId, Explainer, NodeKind, NodeRole, Range, SymbolKind};
use crate::string_enum;
use crate::util::{arr, cmp, js_string, js_truthy, set_field, str_field};
use crate::Error;

/// A node as the model sees it: derived from the index and/or stored, overlay applied.
///
/// TypeScript's `ModelNode extends Node`. The fields here are the ones the model computes. What a stored
/// node adds (`summary`, `detail`, `role`, `tech`, `opens`, `anchors`, `provenance`, a group's `sketch`) is
/// read from the stored entry by the methods below, each of which gives the value only when it has the
/// type a valid file gives it. [`ModelNode::to_value`] is the whole object as TypeScript builds it, for a
/// caller that needs a malformed value as it is, or a field by its name.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelNode<'a> {
    pub id: ElementId,
    pub kind: NodeKind,
    /// The stored label, or the default one of a structural node. A stored group's label that is not a
    /// string (validation reports it) reads as JavaScript prints it: `"undefined"` when it is missing. So
    /// does a `repo.name` that is not a string; `to_value` writes that one as it is stored.
    pub label: String,
    /// `None` only for `repo`.
    pub parent: Option<ElementId>,
    /// For symbol nodes: the indexed symbol's kind.
    pub symbol_kind: Option<SymbolKind>,
    /// The reader's word for `symbol_kind` when it differs from it: "struct" (Go), "field" (`symbol_kind_word`).
    pub kind_word: Option<&'static str>,
    /// A stored node with this id exists in the explainer (a group, or an overlay on a structural node).
    pub stored: bool,
    /// The node is derived from the index (repo, dir, file, symbol); false for stored groups.
    pub structural: bool,
    /// The stored node with this id, when there is one.
    entry: Option<&'a Value>,
    /// The label when it is not a string and not a stored one: a `repo.name` that is a number, say.
    raw_label: Option<&'a Value>,
}

impl<'a> ModelNode<'a> {
    /// The stored node this one was built from (`explainer.nodes[i]`), as the file holds it.
    pub fn entry(&self) -> Option<&'a Value> {
        self.entry
    }

    fn text(&self, field: &str) -> Option<&'a str> {
        self.entry.and_then(|entry| str_field(entry, field))
    }

    /// `node.summary` when it is a string.
    pub fn summary(&self) -> Option<&'a str> {
        self.text("summary")
    }

    /// `node.detail` when it is a string.
    pub fn detail(&self) -> Option<&'a str> {
        self.text("detail")
    }

    /// `node.role` when it is one of the roles.
    pub fn role(&self) -> Option<NodeRole> {
        self.text("role").and_then(NodeRole::parse)
    }

    /// `node.tech` when it is a string.
    pub fn tech(&self) -> Option<&'a str> {
        self.text("tech")
    }

    /// `node.opens` when it is a string: the id of the view that shows what is inside the box.
    pub fn opens(&self) -> Option<&'a str> {
        self.text("opens")
    }

    /// `node.sketch === true`. Only a group can be a sketch: a structural node does not take the field over.
    pub fn sketch(&self) -> bool {
        !self.structural
            && self.entry.and_then(|entry| entry.get("sketch")) == Some(&Value::Bool(true))
    }

    /// The strings of `node.members`: a group's members; for a structural node what its stored overlay lists.
    pub fn members(&self) -> Vec<&'a str> {
        arr(self.entry.and_then(|entry| entry.get("members")))
            .iter()
            .filter_map(Value::as_str)
            .collect()
    }

    /// `node.anchors`: the stored anchors, `[]` without a stored node. The entries can be anything.
    pub fn anchors(&self) -> &'a [Value] {
        arr(self.entry.and_then(|entry| entry.get("anchors")))
    }

    /// `node.provenance`: the stored one, `{ origin: "static" }` without (or when it is `null`).
    pub fn provenance(&self) -> &'a Value {
        match self.entry.and_then(|entry| entry.get("provenance")) {
            None | Some(Value::Null) => &STATIC,
            Some(provenance) => provenance,
        }
    }

    /// The node as the object TypeScript builds, with its keys in that order: a group is its stored entry
    /// with `kind`, `parent`, `members`, `anchors`, `provenance`, `stored` and `structural` set; a
    /// structural node is `id, kind, label, parent, anchors, provenance, stored, structural`, then the
    /// stored `summary, detail, members, role, tech, opens` that exist (whatever their type), then
    /// `symbolKind` and `kindWord`. `value.get(name)` is TypeScript's `node[name]`.
    pub fn to_value(&self) -> Value {
        let parent = match &self.parent {
            Some(parent) => Value::String(parent.clone()),
            None => Value::Null,
        };
        let anchors = Value::Array(self.anchors().to_vec());
        let provenance = self.provenance().clone();
        if !self.structural {
            let mut node = match self.entry {
                Some(Value::Object(entry)) => entry.clone(),
                _ => serde_json::Map::new(),
            };
            set_field(&mut node, "kind", json!(self.kind.as_str()));
            set_field(&mut node, "parent", parent);
            set_field(&mut node, "members", json!(self.members()));
            set_field(&mut node, "anchors", anchors);
            set_field(&mut node, "provenance", provenance);
            set_field(&mut node, "stored", Value::Bool(true));
            set_field(&mut node, "structural", Value::Bool(false));
            return Value::Object(node);
        }
        let mut node = serde_json::Map::new();
        set_field(&mut node, "id", json!(self.id));
        set_field(&mut node, "kind", json!(self.kind.as_str()));
        set_field(
            &mut node,
            "label",
            self.raw_label.cloned().unwrap_or_else(|| json!(self.label)),
        );
        set_field(&mut node, "parent", parent);
        set_field(&mut node, "anchors", anchors);
        set_field(&mut node, "provenance", provenance);
        set_field(&mut node, "stored", Value::Bool(self.stored));
        set_field(&mut node, "structural", Value::Bool(true));
        for field in ["summary", "detail", "members", "role", "tech", "opens"] {
            if let Some(value) = self.entry.and_then(|entry| entry.get(field)) {
                set_field(&mut node, field, value.clone());
            }
        }
        if let Some(kind) = self.symbol_kind {
            set_field(&mut node, "symbolKind", json!(kind.as_str()));
        }
        if let Some(word) = self.kind_word {
            set_field(&mut node, "kindWord", json!(word));
        }
        Value::Object(node)
    }
}

/// What an element id refers to.
#[derive(Clone, Debug, PartialEq)]
pub enum ElementRef<'a> {
    Node {
        id: ElementId,
        node: ModelNode<'a>,
    },
    /// A stored edge (llm / user), including a stored overlay on a derived edge id.
    Edge {
        id: ElementId,
        edge: &'a Value,
    },
    /// A derived edge id (`edge:<kind>:<a>-><b>`) with no stored overlay; both ends are nodes.
    DerivedEdge {
        id: ElementId,
        kind: DerivedEdgeKind,
        from: ElementId,
        to: ElementId,
    },
    Concept {
        id: ElementId,
        concept: &'a Value,
    },
    Step {
        id: ElementId,
        step: &'a Value,
        view: &'a Value,
        index: usize,
    },
}

string_enum! {
    /// `ElementRef["type"]`.
    pub enum ElementType {
        Node = "node",
        Edge = "edge",
        DerivedEdge = "derived-edge",
        Concept = "concept",
        Step = "step",
    }
}

impl ElementRef<'_> {
    /// `ref.type`.
    pub fn element_type(&self) -> ElementType {
        match self {
            ElementRef::Node { .. } => ElementType::Node,
            ElementRef::Edge { .. } => ElementType::Edge,
            ElementRef::DerivedEdge { .. } => ElementType::DerivedEdge,
            ElementRef::Concept { .. } => ElementType::Concept,
            ElementRef::Step { .. } => ElementType::Step,
        }
    }

    /// `ref.id`.
    pub fn id(&self) -> &str {
        match self {
            ElementRef::Node { id, .. }
            | ElementRef::Edge { id, .. }
            | ElementRef::DerivedEdge { id, .. }
            | ElementRef::Concept { id, .. }
            | ElementRef::Step { id, .. } => id,
        }
    }
}

/// A sequence step with its view and its position in that view: what `ExplainerModel::step` returns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepRef<'a> {
    pub step: &'a Value,
    pub view: &'a Value,
    pub index: usize,
}

/// Where code is, for [`ExplainerModel::contains_code`]: TypeScript's `{ file, symbol?, range? }`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodeLocation<'w> {
    pub file: &'w str,
    pub symbol: Option<&'w str>,
    pub range: Option<Range>,
}

static STATIC: LazyLock<Value> = LazyLock::new(|| json!({ "origin": "static" }));

/// The message of the `RangeError` Node throws when a recursion does not end.
pub const STACK_OVERFLOW_MESSAGE: &str = "Maximum call stack size exceeded";

/// Label of a symbol: its last path segment; methods keep `Class.method`. A Ruby singleton method
/// (`Jobrunner.self.run`) reads as it is called, `Jobrunner.run`.
///
/// TypeScript takes `{ path, kind }` of a symbol.
pub fn symbol_label(path: &str, kind: SymbolKind) -> String {
    let mut segments: Vec<&str> = path.split('.').collect();
    let method = kind == SymbolKind::Method;
    if method && segments.len() >= 3 && segments[segments.len() - 2] == "self" {
        segments.remove(segments.len() - 2);
    }
    let keep = if method { 2 } else { 1 };
    segments[segments.len().saturating_sub(keep)..].join(".")
}

/// Default label of a structural id (section 4.3): the repo name, a directory's or file's base name,
/// a symbol's last path segment (methods keep `Class.method`). Other ids: the id itself.
pub fn default_label(id: &str, index: &IndexModel, repo_name: &str) -> String {
    match parse_id(id) {
        ParsedId::Repo => repo_name.to_string(),
        ParsedId::Dir { path } | ParsedId::File { path } => base_name(path).to_string(),
        ParsedId::Symbol {
            path, symbol_id, ..
        } => match index.symbol(symbol_id) {
            Some(sym) => symbol_label(&sym.path, sym.kind),
            None => symbol_label(path, SymbolKind::Other),
        },
        _ => id.to_string(),
    }
}

/// A stored group: its entry and the strings of its `members`.
struct Group<'a> {
    entry: &'a Value,
    members: Vec<&'a str>,
}

pub struct ExplainerModel<'a> {
    pub explainer: &'a Explainer,
    pub index: &'a IndexModel,

    // The maps are looked up by key and never iterated, so a `HashMap` cannot change an order.
    stored_nodes: HashMap<&'a str, &'a Value>,
    group_nodes: HashMap<&'a str, Group<'a>>,
    edge_map: HashMap<&'a str, &'a Value>,
    concept_map: HashMap<&'a str, &'a Value>,
    view_map: HashMap<&'a str, &'a Value>,
    tour_map: HashMap<&'a str, &'a Value>,
    step_map: HashMap<&'a str, StepRef<'a>>,
    groups_by_member: HashMap<&'a str, Vec<&'a str>>,

    /// The lists TypeScript filters on every read (`records(explainer.edges)`): made once, the explainer
    /// cannot change while the model borrows it.
    stored_edges: Vec<&'a Value>,
    concepts: Vec<&'a Value>,
    views: Vec<&'a Value>,
    tours: Vec<&'a Value>,
    /// Stored groups, sorted by id.
    groups: Vec<&'a Value>,
    /// Groups whose `parent` chain runs in a loop, sorted by id (see `stack_overflow`).
    looping_groups: Vec<&'a str>,

    /// Structural chain per id, built on first use: views and the viewer ask for the same chains a lot.
    ancestor_cache: Mutex<HashMap<ElementId, Arc<IndexSet<ElementId>>>>,
    reach_cache: Mutex<HashMap<&'a str, Arc<HashSet<&'a str>>>>,
}

impl<'a> ExplainerModel<'a> {
    /// TypeScript also takes a raw `SymbolIndex`; here the caller builds the `IndexModel` once
    /// (`IndexModel::new(index)`) and passes it to everything that needs it.
    pub fn new(explainer: &'a Explainer, index: &'a IndexModel) -> ExplainerModel<'a> {
        // The first element wins when an id is (wrongly) repeated; validation reports the duplicates.
        // Entries that are not objects with a string id (hand-edited files) are skipped.
        let mut stored_nodes: HashMap<&'a str, &'a Value> = HashMap::new();
        let mut group_nodes: HashMap<&'a str, Group<'a>> = HashMap::new();
        for (id, node) in records(explainer.nodes()) {
            if stored_nodes.contains_key(id) {
                continue;
            }
            stored_nodes.insert(id, node);
            if matches!(parse_id(id), ParsedId::Group { .. }) {
                let members = arr(node.get("members"))
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                group_nodes.insert(
                    id,
                    Group {
                        entry: node,
                        members,
                    },
                );
            }
        }
        let first_by_id = |list: &'a [Value]| {
            let mut map: HashMap<&'a str, &'a Value> = HashMap::new();
            for (id, entry) in records(list) {
                map.entry(id).or_insert(entry);
            }
            map
        };
        let edge_map = first_by_id(explainer.edges());
        let concept_map = first_by_id(explainer.concepts());
        let tour_map = first_by_id(explainer.tours());
        let view_map = first_by_id(explainer.views());
        let mut step_map: HashMap<&'a str, StepRef<'a>> = HashMap::new();
        for (_, view) in records(explainer.views()) {
            if !matches!(str_field(view, "type"), Some("sequence" | "flow")) {
                continue;
            }
            for (index, step) in arr(view.get("steps")).iter().enumerate() {
                if let Some(id) = step
                    .as_object()
                    .and_then(|step| step.get("id"))
                    .and_then(Value::as_str)
                {
                    step_map.entry(id).or_insert(StepRef { step, view, index });
                }
            }
        }

        let mut group_ids: Vec<&'a str> = group_nodes.keys().copied().collect();
        group_ids.sort_by(|a, b| cmp(a, b));
        let mut groups_by_member: HashMap<&'a str, Vec<&'a str>> = HashMap::new();
        for id in &group_ids {
            for member in &group_nodes[id].members {
                let list = groups_by_member.entry(member).or_default();
                if !list.contains(id) {
                    list.push(id);
                }
            }
        }
        let mut loops: HashMap<&str, bool> = HashMap::new();
        let looping_groups = group_ids
            .iter()
            .copied()
            .filter(|id| parent_chain_loops(&group_nodes, id, &mut loops))
            .collect();

        ExplainerModel {
            explainer,
            index,
            groups: group_ids.iter().map(|id| group_nodes[id].entry).collect(),
            stored_edges: records(explainer.edges()).map(|(_, edge)| edge).collect(),
            concepts: records(explainer.concepts())
                .map(|(_, concept)| concept)
                .collect(),
            views: records(explainer.views()).map(|(_, view)| view).collect(),
            tours: records(explainer.tours()).map(|(_, tour)| tour).collect(),
            stored_nodes,
            group_nodes,
            edge_map,
            concept_map,
            view_map,
            tour_map,
            step_map,
            groups_by_member,
            looping_groups,
            ancestor_cache: Mutex::new(HashMap::new()),
            reach_cache: Mutex::new(HashMap::new()),
        }
    }

    // ─── Lookup ───────────────────────────────────────────────────────────────────────────────────

    /// The node with this id (structural, derived from the index, or a stored group), overlay applied.
    pub fn node(&self, id: &str) -> Option<ModelNode<'a>> {
        let stored = self.stored_nodes.get(id).copied();
        let parent = || Some(self.parent(id).unwrap_or_else(|| REPO_ID.to_string()));
        match parse_id(id) {
            ParsedId::Repo => {
                let mut base = derived(id, NodeKind::Repo, self.repo_name(), None, stored);
                if stored.and_then(stored_label).is_none() {
                    base.raw_label = self.raw_repo_name().filter(|name| !name.is_string());
                }
                Some(base)
            }
            ParsedId::Dir { path } => {
                if !self.index.has_directory(path) {
                    return None;
                }
                let label = base_name(path).to_string();
                Some(derived(id, NodeKind::Dir, label, parent(), stored))
            }
            ParsedId::File { path } => {
                if !self.index.has_file(path) {
                    return None;
                }
                let label = base_name(path).to_string();
                Some(derived(id, NodeKind::File, label, parent(), stored))
            }
            ParsedId::Symbol { symbol_id, .. } => {
                let sym = self.index.symbol(symbol_id)?;
                let label = symbol_label(&sym.path, sym.kind);
                let mut base = derived(id, NodeKind::Symbol, label, parent(), stored);
                base.symbol_kind = Some(sym.kind);
                base.kind_word = symbol_kind_word(
                    self.index
                        .file(&sym.file)
                        .map(|file| file.language.as_str()),
                    sym.kind.as_str(),
                    self.index
                        .parent_symbol(&sym.id)
                        .map(|parent| parent.kind.as_str()),
                );
                Some(base)
            }
            ParsedId::Group { .. } => {
                let group = self.group_nodes.get(id)?;
                Some(ModelNode {
                    id: id.to_string(),
                    kind: NodeKind::Group,
                    label: js_string(group.entry.get("label")),
                    parent: parent(),
                    symbol_kind: None,
                    kind_word: None,
                    stored: true,
                    structural: false,
                    entry: Some(group.entry),
                    raw_label: None,
                })
            }
            _ => None,
        }
    }

    /// `node(id) !== undefined`, without building the node.
    pub fn has_node(&self, id: &str) -> bool {
        match parse_id(id) {
            ParsedId::Repo => true,
            ParsedId::Dir { path } => self.index.has_directory(path),
            ParsedId::File { path } => self.index.has_file(path),
            ParsedId::Symbol { symbol_id, .. } => self.index.symbol(symbol_id).is_some(),
            ParsedId::Group { .. } => self.group_nodes.contains_key(id),
            _ => false,
        }
    }

    /// True when `id` names an element: a node, stored edge, derivable edge, concept or sequence step.
    pub fn has_element(&self, id: &str) -> bool {
        self.element_type(id).is_some()
    }

    /// `element(id)?.type`, without building the element (Rust only).
    pub fn element_type(&self, id: &str) -> Option<ElementType> {
        if self.step_map.contains_key(id) {
            return Some(ElementType::Step);
        }
        if self.concept_map.contains_key(id) {
            return Some(ElementType::Concept);
        }
        if self.edge_map.contains_key(id) {
            return Some(ElementType::Edge);
        }
        match parse_id(id) {
            ParsedId::DerivedEdge { from, to, .. } => {
                (self.has_node(from) && self.has_node(to)).then_some(ElementType::DerivedEdge)
            }
            _ => self.has_node(id).then_some(ElementType::Node),
        }
    }

    /// What an element id refers to: a node, a stored edge, a derived edge (both ends must be nodes),
    /// a concept or a sequence step. `None` when it is none of them.
    pub fn element(&self, id: &str) -> Option<ElementRef<'a>> {
        let owned = || id.to_string();
        if let Some(step) = self.step_map.get(id) {
            return Some(ElementRef::Step {
                id: owned(),
                step: step.step,
                view: step.view,
                index: step.index,
            });
        }
        if let Some(concept) = self.concept_map.get(id) {
            return Some(ElementRef::Concept {
                id: owned(),
                concept,
            });
        }
        if let Some(edge) = self.edge_map.get(id) {
            return Some(ElementRef::Edge { id: owned(), edge });
        }
        match parse_id(id) {
            ParsedId::Repo
            | ParsedId::Dir { .. }
            | ParsedId::File { .. }
            | ParsedId::Symbol { .. }
            | ParsedId::Group { .. } => self
                .node(id)
                .map(|node| ElementRef::Node { id: owned(), node }),
            ParsedId::DerivedEdge { kind, from, to } => (self.has_node(from) && self.has_node(to))
                .then(|| ElementRef::DerivedEdge {
                    id: owned(),
                    kind,
                    from: from.to_string(),
                    to: to.to_string(),
                }),
            _ => None,
        }
    }

    /// Stored edge by id.
    pub fn edge(&self, id: &str) -> Option<&'a Value> {
        self.edge_map.get(id).copied()
    }

    pub fn concept(&self, id: &str) -> Option<&'a Value> {
        self.concept_map.get(id).copied()
    }

    pub fn view(&self, id: &str) -> Option<&'a Value> {
        self.view_map.get(id).copied()
    }

    pub fn tour(&self, id: &str) -> Option<&'a Value> {
        self.tour_map.get(id).copied()
    }

    /// A sequence step by id, with its view and its position in that view.
    pub fn step(&self, id: &str) -> Option<StepRef<'a>> {
        self.step_map.get(id).copied()
    }

    /// The id of the sequence view a step belongs to.
    pub fn step_view_id(&self, step_id: &str) -> Option<&'a str> {
        let step = self.step_map.get(step_id)?;
        str_field(step.view, "id")
    }

    /// Stored edges, in stored order.
    pub fn stored_edges(&self) -> &[&'a Value] {
        &self.stored_edges
    }

    pub fn concepts(&self) -> &[&'a Value] {
        &self.concepts
    }

    pub fn views(&self) -> &[&'a Value] {
        &self.views
    }

    pub fn tours(&self) -> &[&'a Value] {
        &self.tours
    }

    /// Stored groups, sorted by id.
    pub fn groups(&self) -> &[&'a Value] {
        &self.groups
    }

    // ─── Structure ────────────────────────────────────────────────────────────────────────────────

    /// Structural parent: symbol -> its parent symbol or its file; file -> its directory or `repo`; dir
    /// -> its parent directory or `repo`; group -> its stored `parent` (default `repo`). `None` for
    /// `repo` and for ids that are not nodes.
    pub fn parent(&self, id: &str) -> Option<ElementId> {
        let above = |path: &str| {
            let dir = dir_of(path);
            if dir.is_empty() {
                REPO_ID.to_string()
            } else {
                dir_id(dir)
            }
        };
        match parse_id(id) {
            ParsedId::Dir { path } => self.index.has_directory(path).then(|| above(path)),
            ParsedId::File { path } => self.index.has_file(path).then(|| above(path)),
            ParsedId::Symbol { symbol_id, .. } => {
                let sym = self.index.symbol(symbol_id)?;
                Some(match self.index.parent_symbol(&sym.id) {
                    Some(parent) if parent.file == sym.file => sym_id(&parent.file, &parent.path),
                    _ => file_id(&sym.file),
                })
            }
            ParsedId::Group { .. } => {
                let group = self.group_nodes.get(id)?;
                Some(match str_field(group.entry, "parent") {
                    Some(parent) if parent != id && self.has_node(parent) => parent.to_string(),
                    _ => REPO_ID.to_string(),
                })
            }
            _ => None,
        }
    }

    /// Structural children (dir -> subdirectories then files; file -> top-level symbols; symbol -> members). Groups have none: see `members`.
    pub fn children(&self, id: &str) -> Vec<ElementId> {
        let symbols = |list: crate::index_model::Subset<'_, crate::schema::IndexedSymbol>| {
            list.iter()
                .map(|sym| sym_id(&sym.file, &sym.path))
                .collect::<Vec<ElementId>>()
        };
        let parsed = parse_id(id);
        match parsed {
            ParsedId::Repo | ParsedId::Dir { .. } => {
                let path = match parsed {
                    ParsedId::Dir { path } => path,
                    _ => "",
                };
                if !path.is_empty() && !self.index.has_directory(path) {
                    return Vec::new();
                }
                let listed = self.index.dir_children(path);
                let dirs = listed.dirs.iter().map(|dir| dir_id(dir));
                dirs.chain(listed.files.iter().map(|file| file_id(file)))
                    .collect()
            }
            ParsedId::File { path } => symbols(self.index.top_level_symbols(path)),
            ParsedId::Symbol { symbol_id, .. } => symbols(self.index.child_symbols(symbol_id)),
            _ => Vec::new(),
        }
    }

    /// Members of a stored group (empty for anything else).
    pub fn members(&self, id: &str) -> &[&'a str] {
        self.group_nodes
            .get(id)
            .map_or(&[], |group| group.members.as_slice())
    }

    /// Structural chain above `id`: parent, grandparent, ..., `repo`. Empty for `repo` and unknown ids.
    pub fn ancestors(&self, id: &str) -> Vec<ElementId> {
        self.ancestor_set(id).iter().cloned().collect()
    }

    /// `ancestors(id)` as a set, in the same order; cached (the model does not change).
    fn ancestor_set(&self, id: &str) -> Arc<IndexSet<ElementId>> {
        if let Some(known) = lock(&self.ancestor_cache).get(id) {
            return Arc::clone(known);
        }
        let known = Arc::new(self.walk_above(id));
        lock(&self.ancestor_cache).insert(id.to_string(), Arc::clone(&known));
        known
    }

    /// Stored group parents can loop: walk the chain, stopping at the first repeat.
    ///
    /// TypeScript walks like this for groups only, and recurses for folders, files and symbols ("their
    /// chains cannot loop"). Both give the same list; walking also ends on an index whose symbols name each
    /// other as parent, where the recursion overflows the stack.
    fn walk_above(&self, id: &str) -> IndexSet<ElementId> {
        let mut out: IndexSet<ElementId> = IndexSet::new();
        let mut cur = self.parent(id);
        while let Some(at) = cur {
            if at == id || out.contains(&at) {
                break;
            }
            cur = self.parent(&at);
            out.insert(at);
        }
        out
    }

    /// Ids of the stored groups whose `members` list `id`, sorted by id.
    pub fn group_ids_containing(&self, id: &str) -> &[&'a str] {
        self.groups_by_member.get(id).map_or(&[], Vec::as_slice)
    }

    /// Stored groups whose `members` list `id`, sorted by id.
    pub fn groups_containing(&self, id: &str) -> Vec<ModelNode<'a>> {
        self.group_ids_containing(id)
            .iter()
            .filter_map(|gid| self.node(gid))
            .collect()
    }

    /// True when `id` is `ancestor_id` or lies in its subtree: `ancestor_id` is on its structural chain,
    /// or (for a group) it is one of the group's members or lies in a member's subtree.
    pub fn subtree_contains(&self, ancestor_id: &str, id: &str) -> bool {
        if ancestor_id == id {
            return true;
        }
        let above = self.ancestor_set(id);
        if above.contains(ancestor_id) {
            return true;
        }
        // only a group holds more than its structural subtree: its members (nested groups' too), and theirs
        let Some((group, _)) = self.group_nodes.get_key_value(ancestor_id) else {
            return false;
        };
        let reach = self.group_reach(group);
        reach.contains(id) || above.iter().any(|holder| reach.contains(holder.as_str()))
    }

    /// A group's members, and the members of the groups among them, all the way down; cached (cycles end).
    fn group_reach(&self, group: &'a str) -> Arc<HashSet<&'a str>> {
        if let Some(known) = lock(&self.reach_cache).get(group) {
            return Arc::clone(known);
        }
        let mut out: HashSet<&'a str> = HashSet::new();
        let mut stack = vec![group];
        while let Some(at) = stack.pop() {
            for member in self.members(at) {
                if !out.insert(member) {
                    continue;
                }
                if self.group_nodes.contains_key(member) {
                    stack.push(member);
                }
            }
        }
        let known = Arc::new(out);
        lock(&self.reach_cache).insert(group, Arc::clone(&known));
        known
    }

    /// True when code at (`file`, `symbol`?) lies inside the element `id`: `repo` contains everything;
    /// a dir contains the files under it; a file its own code; a symbol itself and its descendants (a
    /// file-relative location without a symbol counts when its `range` lies inside the symbol's range);
    /// a group contains what any member contains. Used by the llm-edge evidence rule.
    ///
    /// TypeScript recurses through the members with a set of the ids it has seen. This walks the same ids
    /// from a list, so a long chain of nested groups cannot overflow the stack; the answer is the same,
    /// because it is "any of them", whatever the order.
    pub fn contains_code(&self, id: &str, at: &CodeLocation<'_>) -> bool {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut todo: Vec<&str> = vec![id];
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            let inside = match parse_id(id) {
                ParsedId::Repo => true,
                ParsedId::Dir { path } => at
                    .file
                    .strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with('/')),
                ParsedId::File { path } => at.file == path,
                ParsedId::Symbol {
                    file,
                    path,
                    symbol_id,
                } => at.file == file && self.symbol_contains(path, symbol_id, at),
                ParsedId::Group { .. } => {
                    todo.extend(self.members(id).iter().rev());
                    self.own_anchors_cover(id, at)
                }
                _ => false,
            };
            if inside {
                return true;
            }
        }
        false
    }

    /// The symbol case of `contains_code`, for a location in the symbol's file.
    fn symbol_contains(&self, path: &str, symbol_id: &str, at: &CodeLocation<'_>) -> bool {
        // `if (where.symbol)`: an empty symbol path is no symbol
        if let Some(symbol) = at.symbol.filter(|symbol| !symbol.is_empty()) {
            return match self.index.symbol_at(at.file, symbol) {
                Some(sym) => self.index.symbol_within(&sym.id, symbol_id),
                None => is_or_is_under(symbol, path),
            };
        }
        let (Some(target), Some(range)) = (self.index.symbol(symbol_id), at.range) else {
            return false;
        };
        range.start_line >= target.range.start_line && range.end_line <= target.range.end_line
    }

    /// A group's own anchors as its code: a box for an outside system (a database) has no members, and the
    /// code that talks to it is what its anchors point at. True when `where` is on, inside or around one of them.
    fn own_anchors_cover(&self, id: &str, at: &CodeLocation<'_>) -> bool {
        let group = self.stored_nodes.get(id);
        arr(group.and_then(|group| group.get("anchors")))
            .iter()
            .any(|anchor| {
                if !anchor.is_object()
                    || str_field(anchor, "at") == Some("base")
                    || str_field(anchor, "file") != Some(at.file)
                {
                    return false;
                }
                // `anchor.resolved?.range`
                let range = anchor
                    .get("resolved")
                    .and_then(|resolved| resolved.get("range"));
                if let (Some(given), true) = (at.range, js_truthy(range)) {
                    let line = |name: &str| js_number(range.and_then(|range| range.get(name)));
                    return (given.start_line as f64) <= line("endLine")
                        && (given.end_line as f64) >= line("startLine");
                }
                let symbol = anchor.get("symbol");
                if let (Some(given), Some(_)) = (at.symbol, symbol) {
                    // `where.symbol === anchor.symbol || where.symbol.startsWith(`${anchor.symbol}.`)`
                    return symbol.and_then(Value::as_str) == Some(given)
                        || given.starts_with(&format!("{}.", js_string(symbol)));
                }
                symbol.is_none() && anchor.get("span").is_none()
            })
    }

    // ─── Labels ───────────────────────────────────────────────────────────────────────────────────

    /// Display label of any element id: a node's label, a stored edge's / concept's / step's label, the
    /// kind of a derived edge, else the id.
    ///
    /// A stored label that is not a string (validation reports it) reads as JavaScript prints it.
    pub fn label(&self, id: &str) -> String {
        match self.element(id) {
            None => id.to_string(),
            Some(ElementRef::Node { node, .. }) => node.label,
            Some(ElementRef::Edge { edge, .. }) => {
                // `ref.edge.label || ref.edge.kind`
                let label = edge.get("label");
                js_string(if js_truthy(label) {
                    label
                } else {
                    edge.get("kind")
                })
            }
            Some(ElementRef::DerivedEdge { kind, .. }) => kind.as_str().to_string(),
            Some(ElementRef::Concept { concept, .. }) => js_string(concept.get("label")),
            Some(ElementRef::Step { step, .. }) => js_string(step.get("label")),
        }
    }

    // ─── Loops (Rust only) ────────────────────────────────────────────────────────────────────────

    /// The stored groups whose `parent` chain runs in a loop (`grp:a` in `grp:b` in `grp:a`, and every
    /// group whose chain leads into such a loop), sorted by id. These are the groups for which the
    /// TypeScript `node`, `hasNode`, `parent`, `element`, `label` and `ancestors` do not return: they throw
    /// `RangeError: Maximum call stack size exceeded`. A group that is its own parent is not one of them
    /// (its parent reads as `repo`).
    ///
    /// Here those lookups return: the group is a node, its parent is the group it names, and its
    /// ancestors stop at the first repeat.
    pub fn looping_groups(&self) -> &[&'a str] {
        &self.looping_groups
    }

    /// The error TypeScript throws as soon as one of `looping_groups` is looked up; `None` for an explainer
    /// without such groups. `validateExplainer` and `applyPatch` look every stored node up, so their ports
    /// return this error where the TypeScript throws (PORTING.md, Decision 7).
    pub fn stack_overflow(&self) -> Option<Error> {
        (!self.looping_groups.is_empty()).then(|| Error::new(STACK_OVERFLOW_MESSAGE))
    }

    // ─── Internals ────────────────────────────────────────────────────────────────────────────────

    /// `this.explainer.repo?.name`, when it is not `null` or `undefined`.
    fn raw_repo_name(&self) -> Option<&'a Value> {
        let name = self.explainer.get("repo")?.get("name")?;
        (!name.is_null()).then_some(name)
    }

    /// `this.explainer.repo?.name ?? "repo"`, as text.
    fn repo_name(&self) -> String {
        match self.raw_repo_name() {
            None => "repo".to_string(),
            name => js_string(name),
        }
    }
}

/// A structural node from the index, with the stored overlay (label, summary, detail, anchors, provenance) on top.
fn derived<'a>(
    id: &str,
    kind: NodeKind,
    label: String,
    parent: Option<ElementId>,
    stored: Option<&'a Value>,
) -> ModelNode<'a> {
    ModelNode {
        id: id.to_string(),
        kind,
        label: stored.and_then(stored_label).map_or(label, str::to_string),
        parent,
        symbol_kind: None,
        kind_word: None,
        stored: stored.is_some(),
        structural: true,
        entry: stored,
        raw_label: None,
    }
}

/// The label of an overlay, when it is one: `typeof stored.label === "string" && stored.label !== ""`.
fn stored_label(stored: &Value) -> Option<&str> {
    str_field(stored, "label").filter(|label| !label.is_empty())
}

/// The elements of a stored list that are objects with a string id (skips junk in hand-edited files).
fn records(list: &[Value]) -> impl Iterator<Item = (&str, &Value)> {
    list.iter().filter_map(|entry| {
        let id = entry.as_object()?.get("id")?.as_str()?;
        Some((id, entry))
    })
}

/// Does the `parent` chain of this group come back to a group it has passed? The chain goes on while the
/// parent is another stored group: that is where TypeScript's `parent` asks `hasNode`, which builds the
/// parent's node, which asks for its parent.
///
/// Every group on the chain gets the same answer, kept in `known`, so a long chain is walked once.
fn parent_chain_loops<'g>(
    groups: &HashMap<&'g str, Group<'_>>,
    id: &'g str,
    known: &mut HashMap<&'g str, bool>,
) -> bool {
    let mut seen: Vec<&'g str> = vec![id];
    let mut on_chain: HashSet<&'g str> = HashSet::from([id]);
    let mut cur = id;
    let answer = loop {
        if let Some(&answer) = known.get(cur) {
            break answer;
        }
        let Some((&key, group)) = groups.get_key_value(cur) else {
            break false;
        };
        match str_field(group.entry, "parent") {
            Some(parent) if parent != key && groups.contains_key(parent) => {
                let (&parent, _) = groups.get_key_value(parent).expect("checked above");
                if !on_chain.insert(parent) {
                    break true;
                }
                seen.push(parent);
                cur = parent;
            }
            _ => break false,
        }
    };
    for group in seen {
        known.insert(group, answer);
    }
    answer
}

/// `symbol === path || symbol.startsWith(`${path}.`)`.
fn is_or_is_under(symbol: &str, path: &str) -> bool {
    symbol
        .strip_prefix(path)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// A number as `<=` and `>=` read it (`ToNumber`): `undefined` and anything that is not a number, a
/// boolean, `null` or a numeric string is `NaN`, which compares false with everything.
fn js_number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::Null) => 0.0,
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::String(text)) => {
            let text = crate::util::js_trim(text);
            if text.is_empty() {
                0.0
            } else {
                text.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        _ => f64::NAN,
    }
}

/// The caches hold finished values only, so a panic elsewhere while one was locked cannot leave it half written.
fn lock<T>(cache: &Mutex<T>) -> MutexGuard<'_, T> {
    cache.lock().unwrap_or_else(PoisonError::into_inner)
}
