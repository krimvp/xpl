//! Port of `packages/core/src/patch.ts`.
//!
//! Patch-side types (ARCHITECTURE.md sections 2 and 4.7). Never stored: `applyPatch` turns a patch into
//! stored elements. What Claude writes carries `AnchorInput`s (no hashes, no line numbers from memory);
//! `applyPatch` validates them against the index and fills in hash and `resolved`.
//!
//! A patch that arrives from outside (a file, stdin, the viewer) is a `serde_json::Value`: `applyPatch`
//! checks every key and type itself and reports each problem by path, so it cannot be read into these
//! structs first (PORTING.md, Decisions 1). The structs are for code that *writes* a patch (the drafts, user
//! edits): build one, then `serde_json::to_value`. Their fields come out in the order declared here, which
//! is the order of a stored element; where the TypeScript prints a patch with its keys in another order,
//! build that JSON by hand.
//!
//! Merge semantics (see `applyPatch` in apply.ts):
//!
//! - Elements, views and tours are upserted by `id`.
//! - An id that exists: the patch is shallow-merged onto it. Fields absent from the patch keep their
//!   values, arrays and nested objects (`members`, `include`, `steps`, `layout`, `scope`, ...) are
//!   replaced wholesale, and `null` clears an optional field (`summary` of an element or a tour, `detail`,
//!   `members`, `role`, `tech`, `opens`, `related`, `via`, `edgeKinds`, `hidden`, `excludeFiles`, `stubs`, `boxText`,
//!   `render`, `layout`, `frames`). In particular a sequence view's `steps` are sent whole (keep every step id: tours
//!   and frames point at them; `remove` deletes single steps), and so are its `frames`, with the `arms` of each `alt`.
//! - A graph view's `include` can also be edited incrementally, with `includeAdd` and `includeRemove` (patch-only
//!   fields, never stored). They apply after `include` (when that is given too): the ids in `includeRemove` leave
//!   the list, the ids in `includeAdd` that are not in it yet are appended. Ids are checked like `include`
//!   entries (an `includeRemove` id may name something that no longer exists in the index: that is how a
//!   vanished node is dropped), and an id in both lists is an error. They are how `expand` grows a view.
//! - A sequence view's steps can also be edited one by one, with `stepsUpdate` (a patch-only field, never stored): a
//!   list of `{ id, ...fields }` whose fields are shallow-merged into the existing steps with those ids (`anchors`
//!   are `AnchorInput`s and replace the step's anchors wholesale; `null` clears `summary`, `edge`, `shape` or
//!   `next`; `id` is the key, so it cannot change). It applies after `steps` when both are sent. An id that
//!   is not a step of the view is an error that names the view's steps. Like `steps`, it is skipped (with a
//!   `protected` warning) for an `llm` patch when the user edited the view's `steps`. It is how one summary is
//!   fixed without resending them all.
//! - A tour's steps can be edited one by one too, with the tour's `stepsUpdate`: `[{ id, ...fields }]` merged into the
//!   tour's steps with those ids (`view`, `focus`, `note`, `code` as `AnchorInput`s, `editor`; `null` clears `note`,
//!   `code` or `editor`). Same rules as for a sequence view: after `steps`, an unknown id is an error naming the
//!   tour's steps, protected like `steps`, only for an existing tour. `changed` names such a step `<tour id>/<step id>`.
//! - Anchors may point at the code before the change (`at: "base"`, with `find` or a `span` from line 1 of the base
//!   file; no `symbol`) when the explainer has a change record. The record itself (`change`) is not part of a patch.
//! - `review` is user-only: a complete record input including the fingerprint of the inspected scope.
//!   The fingerprint must match the merged content and current evidence. `sourceCommit` is filled by apply.
//!   `review: null` removes it. Any LLM patch carrying `review` is rejected; omitting it preserves the record.
//! - User ownership (`provenance.userFields`, see `applyPatch`): an `llm` patch never replaces or shrinks a
//!   field the user edited, so `include` (sent whole) and `includeRemove` are skipped with a `protected` warning
//!   when the user edited the view's `include`. `includeAdd` is the exception: it only adds, so an `llm` patch
//!   may use it to grow a view whose `include` the user curated. (`remove` follows the same protection: an
//!   `llm` patch cannot remove an element or view that carries `userFields`, nor single steps of a sequence
//!   view whose `steps` the user edited.)
//! - A new id: the fields that cannot be inferred must be present. Required when creating:
//!   - node: `label` (except for `dir:`/`file:`/`sym:` overlays, whose default label is used) and, for a
//!     group, `members` (or a `role`). `kind` is inferred from the id, `parent` defaults to the structural parent
//!     (`repo` for groups), `anchors` to `[]`.
//!   - edge: `from`, `to`, `kind` and `label` (for an id of the derived form `edge:<kind>:<a>-><b>`
//!     they come from the id and `label` may be omitted).
//!   - concept: `label`.
//!   - graph view: `type`, `title`, `include` (or `includeAdd`). Sequence view: `type`, `title`, `participants`,
//!     `steps`.
//!     `scope` defaults to `{ root: "repo", depth: 1 }`.
//!   - tour: `title`, `steps` (`summary` is optional).
//! - `provenance` is optional. New elements (and tours) get `{ origin: <actor>, commit: <index commit> }` unless
//!   given; on existing elements it is managed by `applyPatch` (an `llm` patch cannot change it). Tours follow the
//!   same ownership rules as elements: an `llm` patch skips a tour with `origin: "user"`, keeps the `userFields` of
//!   one the user edited (`title`, `summary`, `steps`) and does not remove it; a tour without provenance counts as `llm`.

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::schema::{
    AnchorAt, AnchorRole, BoxText, EdgeKind, ElementId, FilePath, FlowLink, GraphViewType, Hash,
    NodeKind, NodeRole, Origin, Position, Render, ReviewFingerprint, ReviewScope, Scope,
    SequenceFrame, SequenceLayout, SequenceViewType, Span, StepKind, StepShape, StubPolicy,
    SymbolPath, TourEditor, True,
};

/// What Claude writes. `applyPatch` turns it into a stored Anchor (hash + resolved filled in).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorInput {
    pub file: FilePath,
    /// The symbol's path inside `file` (`Runner.dispatch`), not a symbol id (`src/runner.ts#Runner.dispatch`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<SymbolPath>,
    pub role: AnchorRole,
    /// 0-based line offsets relative to the symbol's start (or file line 1), inclusive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// Alternative to span (give one of them): text that occurs exactly once in the symbol (or file);
    /// may be multi-line. Matched exactly first, then ignoring whitespace differences.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub find: Option<String>,
    /// `"base"`: the code before the change (the base commit of `Explainer.change`) instead of the current code. Only
    /// with `find` or a `span` counted from line 1 of the base file, never `symbol`; only in a changed file that has
    /// a base version (modified, renamed, deleted; a renamed file may be named by its old or new path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<AnchorAt>,
    /// Optional; if given it must equal the current hash (catches stale drafts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<Hash>,
}

impl AnchorInput {
    /// `{ file, role }`: the whole file. Set the other fields with struct update syntax.
    pub fn new(file: impl Into<FilePath>, role: AnchorRole) -> AnchorInput {
        AnchorInput {
            file: file.into(),
            symbol: None,
            role,
            span: None,
            find: None,
            at: None,
            hash: None,
        }
    }
}

/// A field of a patch that may be absent, `null` or a value: TypeScript's `PatchFields<T>` on a field that
/// is optional in `T`. Absent keeps the existing value, `null` clears it.
///
/// On a struct field, always with `#[serde(default, skip_serializing_if = "PatchField::is_keep")]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PatchField<T> {
    /// The key is absent: the existing value stays.
    #[default]
    Keep,
    /// The key is `null`: the field is cleared.
    Clear,
    /// The key has a value: the field is set to it.
    Set(T),
}

impl<T> PatchField<T> {
    pub fn is_keep(&self) -> bool {
        matches!(self, PatchField::Keep)
    }

    /// The value to set, when there is one.
    pub fn value(&self) -> Option<&T> {
        match self {
            PatchField::Set(value) => Some(value),
            _ => None,
        }
    }
}

impl<T> From<T> for PatchField<T> {
    fn from(value: T) -> PatchField<T> {
        PatchField::Set(value)
    }
}

impl<T: Serialize> Serialize for PatchField<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PatchField::Set(value) => value.serialize(serializer),
            // `Keep` is skipped by the field's `skip_serializing_if`
            PatchField::Keep | PatchField::Clear => serializer.serialize_unit(),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PatchField<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // an absent key never gets here: the field's `default` makes it `Keep`
        Ok(match Option::<T>::deserialize(deserializer)? {
            Some(value) => PatchField::Set(value),
            None => PatchField::Clear,
        })
    }
}

/// Provenance in a patch: any subset. Only honoured for new elements and for `user` patches.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchProvenance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_fields: Option<Vec<String>>,
}

/// A Node as written in a patch: anchors are inputs; `id` is the only required field for an existing node.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchNode {
    pub id: ElementId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NodeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub summary: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub detail: PatchField<String>,
    /// `Clear` is the value `null` here (the repo node has no parent), not a cleared field.
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub parent: PatchField<ElementId>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub members: PatchField<Vec<ElementId>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub role: PatchField<NodeRole>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub tech: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub opens: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub sketch: PatchField<True>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<Vec<AnchorInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<PatchProvenance>,
}

/// An Edge as written in a patch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchEdge {
    pub id: ElementId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<EdgeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub summary: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub detail: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub via: PatchField<Vec<ElementId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<Vec<AnchorInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<PatchProvenance>,
}

/// A Concept as written in a patch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchConcept {
    pub id: ElementId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub summary: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub detail: PatchField<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<Vec<AnchorInput>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub related: PatchField<Vec<ElementId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<PatchProvenance>,
}

/// A GraphView as written in a patch (`type` is required so the union can be told apart).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchGraphView {
    pub id: String,
    pub r#type: GraphViewType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<Vec<ElementId>>,
    /// Nodes to append to the view's `include` (those already in it are ignored). Additive, so it is allowed
    /// for an `llm` patch even when the user edited `include`: this is how `expand` grows a user-curated view.
    /// Never stored; a new view may use it instead of `include`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_add: Option<Vec<ElementId>>,
    /// Nodes to remove from the view's `include`. Follows the protection of `include`: skipped (with a
    /// `protected` warning) for an `llm` patch when the user edited the view's `include`. Never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_remove: Option<Vec<ElementId>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub edge_kinds: PatchField<Vec<EdgeKind>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub hidden: PatchField<Vec<ElementId>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub exclude_files: PatchField<Vec<String>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub stubs: PatchField<StubPolicy>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub box_text: PatchField<BoxText>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub render: PatchField<Render>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub layout: PatchField<IndexMap<ElementId, Position>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<PatchProvenance>,
}

impl PatchGraphView {
    /// `{ id, type: "graph" }`. Set the other fields with struct update syntax.
    pub fn new(id: impl Into<String>) -> PatchGraphView {
        PatchGraphView {
            id: id.into(),
            r#type: GraphViewType::Graph,
            title: None,
            scope: None,
            include: None,
            include_add: None,
            include_remove: None,
            edge_kinds: PatchField::Keep,
            hidden: PatchField::Keep,
            exclude_files: PatchField::Keep,
            stubs: PatchField::Keep,
            box_text: PatchField::Keep,
            render: PatchField::Keep,
            layout: PatchField::Keep,
            provenance: None,
        }
    }
}

/// A SequenceStep as written in a patch. Step ids are kept and never renumbered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchSequenceStep {
    pub id: String,
    pub from: ElementId,
    pub to: ElementId,
    pub label: String,
    pub kind: StepKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<StepShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Vec<FlowLink>>,
    /// The edge this message instantiates, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<ElementId>,
    /// Default `[]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<Vec<AnchorInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// What `stepsUpdate` says about one step: its `id` and the fields to change (any of the step's; `anchors` are
/// `AnchorInput`s). `null` clears `summary` or `edge`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchStepUpdate {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<StepKind>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub shape: PatchField<StepShape>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub next: PatchField<Vec<FlowLink>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub edge: PatchField<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<Vec<AnchorInput>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub summary: PatchField<String>,
}

/// A SequenceView as written in a patch: `steps` (replaced wholesale) carry `AnchorInput`s.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchSequenceView {
    pub id: String,
    pub r#type: SequenceViewType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participants: Option<Vec<ElementId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<PatchSequenceStep>>,
    /// Fields to merge into existing steps by id, applied after `steps` (when that is sent too). An unknown step id is
    /// an error. Skipped with a `protected` warning for an `llm` patch when the user edited the view's `steps`. Never
    /// stored; only for an existing view (a new view sends `steps`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_update: Option<Vec<PatchStepUpdate>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub frames: PatchField<Vec<SequenceFrame>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub layout: PatchField<SequenceLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<PatchProvenance>,
}

impl PatchSequenceView {
    /// `{ id, type }`. Set the other fields with struct update syntax.
    pub fn new(id: impl Into<String>, r#type: SequenceViewType) -> PatchSequenceView {
        PatchSequenceView {
            id: id.into(),
            r#type,
            title: None,
            scope: None,
            participants: None,
            steps: None,
            steps_update: None,
            frames: PatchField::Keep,
            layout: PatchField::Keep,
            provenance: None,
        }
    }
}

/// `PatchGraphView | PatchSequenceView`, told apart by `type`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PatchView {
    Graph(PatchGraphView),
    Sequence(PatchSequenceView),
}

/// A TourStep as written in a patch: the `code` override takes `AnchorInput`s. A stored `Tour` is
/// assignable to `PatchTour`, so patches may also carry stored anchors.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchTourStep {
    pub id: String,
    pub view: String,
    /// Nodes, edges, concepts or sequence steps to highlight.
    pub focus: Vec<ElementId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Vec<AnchorInput>>,
    /// Caption / speaker note, markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<TourEditor>,
}

/// What a tour's `stepsUpdate` says about one step: its `id` and the fields to change (`view`, `focus`, `note`,
/// `code` as `AnchorInput`s, `editor`). `null` clears `note`, `code` or `editor`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchTourStepUpdate {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<Vec<ElementId>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub code: PatchField<Vec<AnchorInput>>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub note: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub editor: PatchField<TourEditor>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchTour {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub summary: PatchField<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<PatchTourStep>>,
    /// Fields to merge into existing steps of the tour by id, applied after `steps` (when that is sent too). An unknown
    /// step id is an error that names the tour's steps. Skipped with a `protected` warning for an `llm` patch when the
    /// user edited the tour's steps. Never stored; only for an existing tour (a new tour sends `steps`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_update: Option<Vec<PatchTourStepUpdate>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<PatchProvenance>,
}

/// `ExplainerPatch.review`: a `ReviewRecord` without `sourceCommit`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchReview {
    pub reviewer: String,
    pub reviewed_at: String,
    pub scope: ReviewScope,
    pub omissions: Vec<String>,
    pub fingerprint: ReviewFingerprint,
}

/// `ExplainerPatch.scope`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchScope {
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub audience: PatchField<String>,
}

/// Elements/views/tours as in the schema, but with every field optional beyond the id, anchors as
/// `AnchorInput` and provenance optional. See the header of this file for the merge rules.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainerPatch {
    /// User inspection of this exact scope; null explicitly removes the record.
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub review: PatchField<PatchReview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Merged into the explainer's `scope`; `null` clears it, and so does `audience: null`.
    #[serde(default, skip_serializing_if = "PatchField::is_keep")]
    pub scope: PatchField<PatchScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<Vec<PatchNode>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edges: Option<Vec<PatchEdge>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concepts: Option<Vec<PatchConcept>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub views: Option<Vec<PatchView>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tours: Option<Vec<PatchTour>>,
    /// Element / view / tour / step ids to remove. `llm` patches cannot remove `user` elements.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove: Option<Vec<String>>,
}
