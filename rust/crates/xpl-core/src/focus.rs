//! Port of `packages/core/src/focus.ts`.
//!
//! Code focus and reverse lookup (ARCHITECTURE.md section 4.5): which code ranges an element points
//! at (`code_focus`), how to merge them per file for the editor (`merge_focus_by_file`), and the
//! code -> elements direction (`build_reverse_index`: innermost range wins, ties return all).
//!
//! # How the Rust shapes differ (PORTING.md, Decision 22)
//!
//! - **`code_focus`, `build_reverse_index` and `view_candidates` return `Result`.** `Err` is the
//!   `RangeError` TypeScript throws when it looks up a group whose `parent` chain loops (Decision 9): an id
//!   that is asked for, a member of a group that is, or an end of a derived edge id. `view_candidates`
//!   also hands on what `derive_graph` returns.
//! - **Ids are text.** TypeScript skips an id that is no string; the callers here pass the strings. For a
//!   sequence view `view_candidates` leaves out a participant that is no text, where TypeScript hands it on.
//! - **A `FocusRange` is typed**, so junk in a stored anchor cannot be copied into it. The port decides as
//!   TypeScript does whether an anchor gives a range, and reads the fields as a valid file would hold
//!   them: a `file` that is no text reads as JavaScript prints it; a `role` that is no role is `None` (and
//!   is no entry of `MergedRange::roles`); a cached status that is none of the four reads as `drifted`
//!   (as in anchors.rs); a cached `startLine` or `endLine`, or a `span.from` or `span.to`, that is no whole
//!   number reads as 0, and a cached column that is no whole number is left out. Two ranges of one
//!   element that differ only in such junk are one range here.
//! - **An edge with `via`** whose `from`, `to` or a `via` entry is no text: that hop holds no code, and gives
//!   the `TypeError` TypeScript throws when the index has a reference to test against it.
//! - **`base_anchor_focus`** skips an anchor that is `null`, where TypeScript throws.
//! - **Nested groups are walked from a list**, not by recursion (Decision 7): a chain of groups, each a
//!   member of the one before, gives its ranges however long it is, where TypeScript overflows its stack.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde::Serialize;
use serde_json::Value;

use crate::anchors::is_base_anchor;
use crate::graph::{
    derive_graph, derived_edge_anchors, has_node, hop_refs, overflows, DeriveOptions, DerivedEdge,
    DerivedGraph, EdgeAnchor,
};
use crate::ids::{edge_to_ref_kind, element_id_for_symbol_id, parse_id, ParsedId};
use crate::model::{CodeLocation, ElementRef, ExplainerModel, ModelNode, STACK_OVERFLOW_MESSAGE};
use crate::related_files::end_id;
use crate::schema::{
    Anchor, AnchorAt, AnchorRole, AnchorStatus, EdgeKind, ElementId, FilePath, NodeKind, Range,
    Reference,
};
use crate::util::{arr, cmp, js_integer, js_string, js_truthy, str_field, unique};
use crate::Error;

/// One highlighted range: an element's anchor (or its structural fallback) in one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusRange {
    pub file: FilePath,
    pub range: Range,
    /// `None`: the stored anchor's `role` is no role (a file validation rejects).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<AnchorRole>,
    /// The element (from the `ids` given to `code_focus`) this range belongs to.
    pub element_id: ElementId,
    /// Status of the anchor it comes from (`ok` for structural fallbacks). Never `missing`.
    pub status: AnchorStatus,
}

/// The edges of a derived graph by id: what `derived_edge_map` makes for [`FocusOptions`].
pub type DerivedEdgeMap<'g, 'a> = HashMap<&'g str, &'g DerivedEdge<'a>>;

#[derive(Clone, Copy, Default)]
pub struct FocusOptions<'o, 'a> {
    /// Derived edges of the current view, by id (`derived_edge_map(&derive_graph(...))`). A derived edge id
    /// that is not in the map is computed from the references between the two subtrees (a full scan of the
    /// index's references: pass the map for anything called repeatedly).
    pub derived_edges: Option<&'o DerivedEdgeMap<'o, 'a>>,
}

/// Dirs and the repo fall back to at most this many files.
pub const MAX_DIR_FOCUS_FILES: usize = 50;

/// The edges of a derived graph by id, for `FocusOptions::derived_edges`.
pub fn derived_edge_map<'g, 'a>(graph: &'g DerivedGraph<'a>) -> DerivedEdgeMap<'g, 'a> {
    graph
        .edges
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect()
}

/// The union of the elements' resolved anchors (anchors with status `missing` are excluded), one
/// `FocusRange` per anchor, in the order of `ids`. When an element has no usable anchors:
/// symbol -> its range; file -> the whole file; dir / repo -> its files (at most 50); group -> its
/// members' focus; derived edge (and a stored edge overlaying one, without anchors) -> the derived
/// anchors: the ref sites and the targets' definitions. Concepts, stored edges and steps without
/// anchors have no focus. Unknown ids are skipped.
pub fn code_focus<S: AsRef<str>>(
    ids: &[S],
    model: &ExplainerModel<'_>,
    opts: &FocusOptions<'_, '_>,
) -> Result<Vec<FocusRange>, Error> {
    let mut out: Vec<FocusRange> = Vec::new();
    for id in unique(ids.iter().map(AsRef::as_ref)) {
        // the key TypeScript builds starts with the id, and the ids are distinct: one set per id
        let mut seen: HashSet<(String, Range, Option<AnchorRole>)> = HashSet::new();
        for range in focus_of(id, model, opts)? {
            if seen.insert((range.file.clone(), range.range, range.role)) {
                out.push(range);
            }
        }
    }
    Ok(out)
}

/// TypeScript's `model.element(id)`, which does not return for a group whose `parent` chain loops, nor for
/// a derived edge id that ends in one (PORTING.md, Decision 9).
pub(crate) fn element_of<'a>(
    model: &ExplainerModel<'a>,
    id: &str,
) -> Result<Option<ElementRef<'a>>, Error> {
    let found = model.element(id);
    if matches!(
        found,
        Some(ElementRef::Step { .. } | ElementRef::Concept { .. } | ElementRef::Edge { .. })
    ) {
        return Ok(found); // found by id, before anything is looked up as a node
    }
    match parse_id(id) {
        ParsedId::DerivedEdge { from, to, .. } => {
            if !(has_node(model, from)? && has_node(model, to)?) {
                return Ok(None);
            }
        }
        _ => {
            if overflows(model, id) {
                return Err(Error::new(STACK_OVERFLOW_MESSAGE));
            }
        }
    }
    Ok(found)
}

/// What one element gives: its ranges, or (a group without anchors of its own) the members to ask.
enum Found<'m, 'a> {
    Ranges(Vec<FocusRange>),
    Members(&'m [&'a str]),
}

/// The focus of `id`, each range owned by `id`.
///
/// TypeScript recurses from a group into its members, with the groups it is inside of in `visiting`. This
/// walks the same members in the same order from a list of the groups it is inside of.
fn focus_of<'m, 'a: 'm>(
    id: &'m str,
    model: &'m ExplainerModel<'a>,
    opts: &FocusOptions<'_, '_>,
) -> Result<Vec<FocusRange>, Error> {
    struct Open<'m, 'a> {
        group: &'m str,
        members: &'m [&'a str],
        next: usize,
    }
    let owner = id;
    let mut out: Vec<FocusRange> = Vec::new();
    let mut visiting: HashSet<&'m str> = HashSet::new();
    let mut open: Vec<Open<'m, 'a>> = Vec::new();
    let mut at: Option<&'m str> = Some(id);
    loop {
        if let Some(id) = at.take() {
            if !visiting.contains(id) {
                match own_focus(id, owner, model, opts)? {
                    Found::Ranges(ranges) => out.extend(ranges),
                    Found::Members(members) => {
                        visiting.insert(id);
                        open.push(Open {
                            group: id,
                            members,
                            next: 0,
                        });
                    }
                }
            }
        }
        let Some(group) = open.last_mut() else {
            break;
        };
        match group.members.get(group.next) {
            Some(member) => {
                group.next += 1;
                at = Some(member);
            }
            None => {
                visiting.remove(group.group);
                open.pop();
            }
        }
    }
    Ok(out)
}

/// TypeScript's `focusOf` without its recursion: see [`focus_of`].
fn own_focus<'m, 'a>(
    id: &str,
    owner: &str,
    model: &'m ExplainerModel<'a>,
    opts: &FocusOptions<'_, '_>,
) -> Result<Found<'m, 'a>, Error> {
    let Some(found) = element_of(model, id)? else {
        return Ok(Found::Ranges(Vec::new()));
    };
    Ok(Found::Ranges(match found {
        ElementRef::Node { node, .. } => return Ok(node_focus(&node, owner, model)),
        ElementRef::Edge { edge, .. } => {
            let own = anchor_ranges(arr(edge.get("anchors")), owner, model);
            if !own.is_empty() {
                return Ok(Found::Ranges(own));
            }
            // an edge via code without a box, and no anchors: the references of its hops
            let via = arr(edge.get("via"));
            if !via.is_empty() {
                return Ok(Found::Ranges(
                    match opts.derived_edges.and_then(|edges| edges.get(id)) {
                        Some(known) => edge_anchor_ranges(&known.anchors, owner, model),
                        None => typed_anchor_ranges(&via_anchors_of(edge, model)?, owner, model),
                    },
                ));
            }
            match parse_id(id) {
                ParsedId::DerivedEdge { kind, from, to } => {
                    derived_focus(id, kind, from, to, owner, model, opts)
                }
                _ => Vec::new(),
            }
        }
        ElementRef::DerivedEdge { kind, from, to, .. } => {
            derived_focus(id, kind, &from, &to, owner, model, opts)
        }
        ElementRef::Concept { concept, .. } => {
            anchor_ranges(arr(concept.get("anchors")), owner, model)
        }
        ElementRef::Step { step, .. } => anchor_ranges(arr(step.get("anchors")), owner, model),
    }))
}

/// `viaAnchors(edge, model)` for a stored edge as the file holds it. A hop with an end that is no text holds no
/// code, and throws what TypeScript throws for it (see [`junk_hop`]).
fn via_anchors_of(edge: &Value, model: &ExplainerModel<'_>) -> Result<Vec<Anchor>, Error> {
    let mut path: Vec<Option<&Value>> = vec![edge.get("from")];
    path.extend(arr(edge.get("via")).iter().map(Some));
    path.push(edge.get("to"));
    let mut refs: Vec<&Reference> = Vec::new();
    for hop in path.windows(2) {
        match (
            hop[0].and_then(Value::as_str),
            hop[1].and_then(Value::as_str),
        ) {
            (Some(a), Some(b)) => refs.extend(hop_refs(model, a, b)),
            _ => junk_hop(model, hop[0], hop[1])?,
        }
    }
    Ok(derived_edge_anchors(&refs, model.index))
}

/// What `hopRefs(model, a, b)` throws when `a` or `b` is no text. `containsCode` hands the end to `parseId`,
/// which throws for what has no `indexOf` (a list has one, and contains nothing). It is asked about `a` for
/// every reference from a symbol of a known file, and about `b` only for one whose `from` is inside `a` and
/// whose `to` is in a known file.
fn junk_hop(model: &ExplainerModel<'_>, a: Option<&Value>, b: Option<&Value>) -> Result<(), Error> {
    let index = model.index;
    let refs = index.refs();
    let known = |id: &str| index.file_of_symbol_id(id).is_some();
    let a = match end_id(a) {
        Ok(Some(a)) => a,
        Ok(None) => return Ok(()),
        Err(error) if refs.iter().any(|r| known(&r.from)) => return Err(error),
        Err(_) => return Ok(()),
    };
    let Err(error) = end_id(b) else {
        return Ok(());
    };
    let inside_a = |id: &str| {
        index.file_of_symbol_id(id).is_some_and(|file| {
            let at = CodeLocation {
                file,
                symbol: index.symbol(id).map(|sym| sym.path.as_str()),
                range: None,
            };
            model.contains_code(a, &at)
        })
    };
    if refs.iter().any(|r| inside_a(&r.from) && known(&r.to)) {
        return Err(error);
    }
    Ok(())
}

/// Ranges of stored anchors.
fn anchor_ranges(
    anchors: &[Value],
    element_id: &str,
    model: &ExplainerModel<'_>,
) -> Vec<FocusRange> {
    anchors
        .iter()
        .filter_map(|anchor| anchor_focus(anchor, element_id, model))
        .collect()
}

/// Ranges of anchors computed from the index.
fn typed_anchor_ranges(
    anchors: &[Anchor],
    element_id: &str,
    model: &ExplainerModel<'_>,
) -> Vec<FocusRange> {
    anchors
        .iter()
        .filter_map(|anchor| typed_anchor_focus(anchor, element_id, model))
        .collect()
}

/// Ranges of the anchors of a drawn edge.
fn edge_anchor_ranges(
    anchors: &[EdgeAnchor<'_>],
    element_id: &str,
    model: &ExplainerModel<'_>,
) -> Vec<FocusRange> {
    anchors
        .iter()
        .filter_map(|anchor| match anchor {
            EdgeAnchor::Derived(anchor) => typed_anchor_focus(anchor, element_id, model),
            EdgeAnchor::Stored(anchor) => anchor_focus(anchor, element_id, model),
        })
        .collect()
}

/// The base anchors (`at: "base"`) of a list as ranges of the base version of their file: what a diff view shows
/// on the "before" side. `code_focus` leaves them out, because their lines are lines of the base commit, not of the
/// code the editor shows. `file` is the changed file's path (`ChangedFile.path`; for a renamed file the new path,
/// whose base text is `ViewerBundle.baseFiles[file]`). Missing and never-resolved anchors are skipped.
pub fn base_anchor_focus(anchors: &[Value], element_id: &str) -> Vec<FocusRange> {
    let mut out: Vec<FocusRange> = Vec::new();
    for anchor in anchors {
        if !is_base_anchor(anchor) {
            continue;
        }
        let Some(resolved) = anchor.get("resolved").filter(|r| js_truthy(Some(r))) else {
            continue;
        };
        if str_field(resolved, "status") == Some("missing") {
            continue;
        }
        out.push(cached_focus(anchor, resolved, element_id));
    }
    out
}

/// A stored anchor's cached resolution as a range: `{ file, range: {...resolved.range}, role, status }`.
fn cached_focus(anchor: &Value, resolved: &Value, element_id: &str) -> FocusRange {
    let range = resolved.get("range");
    let line = |key: &str| {
        range
            .and_then(|range| range.get(key))
            .and_then(js_integer)
            .unwrap_or(0)
    };
    let col = |key: &str| range.and_then(|range| range.get(key)).and_then(js_integer);
    FocusRange {
        file: file_of(anchor),
        range: Range {
            start_line: line("startLine"),
            start_col: col("startCol"),
            end_line: line("endLine"),
            end_col: col("endCol"),
        },
        role: role_of(anchor),
        element_id: element_id.to_string(),
        status: str_field(resolved, "status")
            .and_then(AnchorStatus::parse)
            .unwrap_or(AnchorStatus::Drifted),
    }
}

/// `anchor.file`, as text.
fn file_of(anchor: &Value) -> String {
    match anchor.get("file") {
        Some(Value::String(file)) => file.clone(),
        other => js_string(other),
    }
}

/// `anchor.role`, when it is a role.
fn role_of(anchor: &Value) -> Option<AnchorRole> {
    str_field(anchor, "role").and_then(AnchorRole::parse)
}

/// The focus range of one stored anchor: its resolved range, or (never resolved) computed from the index.
fn anchor_focus(
    anchor: &Value,
    element_id: &str,
    model: &ExplainerModel<'_>,
) -> Option<FocusRange> {
    if !anchor.is_object() {
        return None; // an array has no `resolved` and its `file` names no file
    }
    if is_base_anchor(anchor) {
        return None; // lines of the base commit: see `base_anchor_focus`
    }
    if let Some(resolved) = anchor.get("resolved").filter(|r| js_truthy(Some(r))) {
        if str_field(resolved, "status") == Some("missing") {
            return None;
        }
        return Some(cached_focus(anchor, resolved, element_id));
    }
    let path = str_field(anchor, "file")?;
    let file = model.index.file(path)?;
    let mut region = Range::lines(1, file.lines);
    if let Some(symbol) = anchor.get("symbol").filter(|s| js_truthy(Some(s))) {
        let symbol = match symbol {
            Value::String(symbol) => model.index.symbol_at(path, symbol),
            other => model.index.symbol_at(path, &js_string(Some(other))),
        };
        region = symbol?.range;
    }
    let range = match anchor.get("span").filter(|span| js_truthy(Some(span))) {
        Some(span) => {
            let offset = |key: &str| span.get(key).and_then(js_integer).unwrap_or(0);
            Range::lines(
                region
                    .start_line
                    .saturating_add(offset("from"))
                    .min(region.end_line),
                region
                    .start_line
                    .saturating_add(offset("to"))
                    .min(region.end_line),
            )
        }
        None => region,
    };
    Some(FocusRange {
        file: path.to_string(),
        range,
        role: role_of(anchor),
        element_id: element_id.to_string(),
        status: AnchorStatus::Ok,
    })
}

/// [`anchor_focus`] for an anchor computed from the index (`derived_edge_anchors`).
fn typed_anchor_focus(
    anchor: &Anchor,
    element_id: &str,
    model: &ExplainerModel<'_>,
) -> Option<FocusRange> {
    if anchor.at == Some(AnchorAt::Base) {
        return None;
    }
    let focus = |range: Range, status: AnchorStatus| FocusRange {
        file: anchor.file.clone(),
        range,
        role: Some(anchor.role),
        element_id: element_id.to_string(),
        status,
    };
    if let Some(resolved) = &anchor.resolved {
        if resolved.status == AnchorStatus::Missing {
            return None;
        }
        return Some(focus(resolved.range, resolved.status));
    }
    let file = model.index.file(&anchor.file)?;
    let mut region = Range::lines(1, file.lines);
    if let Some(symbol) = anchor.symbol.as_deref().filter(|symbol| !symbol.is_empty()) {
        region = model.index.symbol_at(&anchor.file, symbol)?.range;
    }
    let range = match anchor.span {
        Some(span) => Range::lines(
            region
                .start_line
                .saturating_add(span.from)
                .min(region.end_line),
            region
                .start_line
                .saturating_add(span.to)
                .min(region.end_line),
        ),
        None => region,
    };
    Some(focus(range, AnchorStatus::Ok))
}

fn node_focus<'m, 'a>(
    node: &ModelNode<'a>,
    owner: &str,
    model: &'m ExplainerModel<'a>,
) -> Found<'m, 'a> {
    let own = anchor_ranges(node.anchors(), owner, model);
    if !own.is_empty() {
        return Found::Ranges(own);
    }
    let index = model.index;
    let definition = |file: &str, range: Range| FocusRange {
        file: file.to_string(),
        range,
        role: Some(AnchorRole::Definition),
        element_id: owner.to_string(),
        status: AnchorStatus::Ok,
    };
    let whole_file = |path: &str| -> Option<FocusRange> {
        index
            .file(path)
            .map(|file| definition(path, Range::lines(1, file.lines)))
    };
    Found::Ranges(match node.kind {
        NodeKind::Symbol => match parse_id(&node.id) {
            ParsedId::Symbol { symbol_id, .. } => index
                .symbol(symbol_id)
                .map(|sym| definition(&sym.file, sym.range))
                .into_iter()
                .collect(),
            _ => Vec::new(),
        },
        NodeKind::File => match parse_id(&node.id) {
            ParsedId::File { path } => whole_file(path).into_iter().collect(),
            _ => Vec::new(),
        },
        NodeKind::Dir | NodeKind::Repo => {
            let path = match parse_id(&node.id) {
                ParsedId::Dir { path } => path,
                _ => "",
            };
            index
                .files_under(path)
                .iter()
                .take(MAX_DIR_FOCUS_FILES)
                .filter_map(|file| whole_file(file))
                .collect()
        }
        NodeKind::Group => return Found::Members(model.members(&node.id)),
    })
}

fn derived_focus(
    id: &str,
    kind: EdgeKind,
    from: &str,
    to: &str,
    owner: &str,
    model: &ExplainerModel<'_>,
    opts: &FocusOptions<'_, '_>,
) -> Vec<FocusRange> {
    if let Some(known) = opts.derived_edges.and_then(|edges| edges.get(id)) {
        return edge_anchor_ranges(&known.anchors, owner, model);
    }
    let Some(ref_kind) = edge_to_ref_kind(kind) else {
        return Vec::new();
    };
    // Most references share their ends: whether an end lies under `from` or `to` is worked out once (Rust only).
    let mut from_memo: HashMap<&str, bool> = HashMap::new();
    let mut to_memo: HashMap<&str, bool> = HashMap::new();
    let refs: Vec<&Reference> = model
        .index
        .refs()
        .iter()
        .filter(|reference| {
            reference.kind == ref_kind
                && *from_memo.entry(reference.from.as_str()).or_insert_with(|| {
                    model.subtree_contains(from, &element_id_for_symbol_id(&reference.from))
                })
                && *to_memo.entry(reference.to.as_str()).or_insert_with(|| {
                    model.subtree_contains(to, &element_id_for_symbol_id(&reference.to))
                })
        })
        .collect();
    typed_anchor_ranges(&derived_edge_anchors(&refs, model.index), owner, model)
}

// ─── Merging for the editor ─────────────────────────────────────────────────────────────────────

/// A run of overlapping focus ranges of one file, as whole lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedRange {
    /// `{ startLine, endLine }`.
    pub range: Range,
    /// Every role of the ranges merged into this one, in order of first appearance.
    pub roles: Vec<AnchorRole>,
    pub element_ids: Vec<ElementId>,
    /// The original ranges (with roles, elements, statuses; sorted by start line), for finer decoration.
    pub sources: Vec<FocusRange>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileFocus {
    pub file: FilePath,
    /// Sorted by start line; no two ranges overlap.
    pub ranges: Vec<MergedRange>,
}

/// Groups focus ranges by file (files in order of first appearance, so the first focused file comes
/// first) and merges the ranges that overlap (they share at least one line) into whole-line runs.
/// All roles are kept: an inner `call-site` inside an outer `definition` is still in `sources`.
pub fn merge_focus_by_file(ranges: &[FocusRange]) -> Vec<FileFocus> {
    let mut by_file: IndexMap<&str, Vec<&FocusRange>> = IndexMap::new();
    for range in ranges {
        by_file.entry(range.file.as_str()).or_default().push(range);
    }
    let mut out: Vec<FileFocus> = Vec::new();
    for (file, mut sorted) in by_file {
        sorted.sort_by(|a, b| {
            a.range
                .start_line
                .cmp(&b.range.start_line)
                .then(b.range.end_line.cmp(&a.range.end_line))
        });
        let mut merged: Vec<MergedRange> = Vec::new();
        for source in sorted {
            match merged.last_mut() {
                Some(last) if source.range.start_line <= last.range.end_line => {
                    last.range.end_line = last.range.end_line.max(source.range.end_line);
                    if let Some(role) = source.role {
                        if !last.roles.contains(&role) {
                            last.roles.push(role);
                        }
                    }
                    if !last.element_ids.contains(&source.element_id) {
                        last.element_ids.push(source.element_id.clone());
                    }
                    last.sources.push(source.clone());
                }
                _ => merged.push(MergedRange {
                    range: Range::lines(source.range.start_line, source.range.end_line),
                    roles: source.role.into_iter().collect(),
                    element_ids: vec![source.element_id.clone()],
                    sources: vec![source.clone()],
                }),
            }
        }
        out.push(FileFocus {
            file: file.to_string(),
            ranges: merged,
        });
    }
    out
}

// ─── Reverse lookup ─────────────────────────────────────────────────────────────────────────────

/// What `build_reverse_index` returns: TypeScript's object with one function, `lookup`.
#[derive(Clone, Debug, Default)]
pub struct ReverseIndex {
    by_file: HashMap<FilePath, Vec<Entry>>,
}

#[derive(Clone, Debug)]
struct Entry {
    start: i64,
    end: i64,
    id: ElementId,
}

impl ReverseIndex {
    /// The candidate elements whose code contains `line` of `file` (1-based). Among the elements whose
    /// ranges contain the line, the ones with the smallest line span win (innermost); ties return all.
    /// Sorted by id.
    pub fn lookup(&self, file: &str, line: i64) -> Vec<ElementId> {
        let Some(entries) = self.by_file.get(file) else {
            return Vec::new();
        };
        let mut spans: HashMap<&str, i64> = HashMap::new();
        for entry in entries {
            if entry.start > line || entry.end < line {
                continue;
            }
            let span = entry.end - entry.start + 1;
            let known = spans.entry(entry.id.as_str()).or_insert(span);
            if span < *known {
                *known = span;
            }
        }
        let Some(best) = spans.values().copied().min() else {
            return Vec::new();
        };
        let mut out: Vec<ElementId> = spans
            .iter()
            .filter(|(_, span)| **span == best)
            .map(|(id, _)| id.to_string())
            .collect();
        out.sort_by(|a, b| cmp(a, b));
        out
    }
}

/// Interval index over the focus ranges of `candidate_ids` (see `view_candidates`). Pass
/// `opts.derived_edges` (from `derived_edge_map`) so derived-edge candidates do not rescan the index.
/// An element with several ranges around a line counts with its smallest one. An arrow's "definition" range that
/// is exactly a candidate box's own range is left out: the caret in a drawn box's body lights the box, not every
/// arrow into it. The arrow keeps its reference sites, and the definition of an end it draws no box for.
pub fn build_reverse_index<S: AsRef<str>>(
    candidate_ids: &[S],
    model: &ExplainerModel<'_>,
    opts: &FocusOptions<'_, '_>,
) -> Result<ReverseIndex, Error> {
    type Key<'k> = (&'k str, i64, i64);
    fn key(focus: &FocusRange) -> Key<'_> {
        (
            focus.file.as_str(),
            focus.range.start_line,
            focus.range.end_line,
        )
    }
    struct Candidate<'c> {
        id: &'c str,
        /// `model.element(id)` is an edge, stored or derived.
        arrow: bool,
        ranges: Vec<FocusRange>,
    }
    let mut focus_of: Vec<Candidate<'_>> = Vec::new();
    for id in unique(candidate_ids.iter().map(AsRef::as_ref)) {
        let ranges = code_focus(&[id], model, opts)?;
        let arrow = matches!(
            model.element(id),
            Some(ElementRef::Edge { .. } | ElementRef::DerivedEdge { .. })
        );
        focus_of.push(Candidate { id, arrow, ranges });
    }
    let boxes: HashSet<Key<'_>> = focus_of
        .iter()
        .filter(|candidate| !candidate.arrow)
        .flat_map(|candidate| candidate.ranges.iter().map(key))
        .collect();
    let mut by_file: HashMap<FilePath, Vec<Entry>> = HashMap::new();
    for candidate in &focus_of {
        for focus in &candidate.ranges {
            if candidate.arrow
                && focus.role == Some(AnchorRole::Definition)
                && boxes.contains(&key(focus))
            {
                continue;
            }
            by_file.entry(focus.file.clone()).or_default().push(Entry {
                start: focus.range.start_line,
                end: focus.range.end_line,
                id: candidate.id.to_string(),
            });
        }
    }
    Ok(ReverseIndex { by_file })
}

/// The candidate ids of a view for `build_reverse_index`: a graph's included nodes and shown edges (from
/// `derived`, or derived here), a sequence's participants and steps; plus every concept.
pub fn view_candidates(
    view: &Value,
    model: &ExplainerModel<'_>,
    derived: Option<&DerivedGraph<'_>>,
) -> Result<Vec<ElementId>, Error> {
    let mut ids: Vec<ElementId> = Vec::new();
    if str_field(view, "type") == Some("graph") {
        let made;
        let graph = match derived {
            Some(graph) => graph,
            None => {
                made = derive_graph(view, model, &DeriveOptions::default())?;
                &made
            }
        };
        ids.extend(graph.nodes.iter().map(|n| n.id.clone()));
        ids.extend(graph.edges.iter().map(|e| e.id.clone()));
    } else {
        ids.extend(
            arr(view.get("participants"))
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string),
        );
        ids.extend(
            arr(view.get("steps"))
                .iter()
                .filter_map(|step| str_field(step, "id"))
                .map(str::to_string),
        );
    }
    let mut concepts: Vec<&str> = model
        .concepts()
        .iter()
        .filter_map(|concept| str_field(concept, "id"))
        .collect();
    concepts.sort_by(|a, b| cmp(a, b));
    ids.extend(concepts.into_iter().map(str::to_string));
    Ok(unique(ids))
}
