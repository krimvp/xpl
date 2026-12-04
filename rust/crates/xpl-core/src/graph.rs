//! Port of `packages/core/src/graph.ts`.
//!
//! Graph derivation (ARCHITECTURE.md section 4.4): what a graph view shows, computed from its
//! `include` list, the index and the stored edges. Nodes with their render parents and container
//! flags, derived + stored edges, and stubs with their ghost boxes (edges that leave the view; the
//! policy that keeps them readable is in stubs.rs). Also the pure view edits the viewer applies:
//! expanding a stub, drilling into a node, collapsing one, the default `include`.
//!
//! # How the Rust shapes differ (PORTING.md, Decision 22)
//!
//! - **A view is the stored JSON** (`&Value`), as the model returns it and as `levels.rs` takes it: lint
//!   derives views that validation has not accepted. `include`, `hidden`, `edgeKinds`, `excludeFiles`,
//!   `stubs` and `boxText` are read with JavaScript's rules.
//! - **`derive_graph` returns `Result`.** `Err` is what TypeScript throws: the `RangeError` for a view that
//!   reaches a group whose `parent` chain loops (Decision 9), and the `TypeError` for an `edgeKinds` that
//!   cannot be iterated, a view that is `null`, or a stored edge whose `from` or `to` is not text.
//! - **The answer is typed.** `serde_json::to_value(&graph)` is the object TypeScript builds, key for key,
//!   for an explainer that validation accepts. An edge's anchors are [`EdgeAnchor`]: computed from the index
//!   (an [`Anchor`]) or the stored ones, as the file holds them (`&Value`).
//! - **Junk that TypeScript passes through** from a stored entry cannot go into a typed field. The port
//!   decides as TypeScript does (which edges and boxes there are, their ids, counts and order), and reads
//!   the value as a valid file would hold it: a stored edge's `kind` that is no edge kind is `None` (and
//!   adds no kind to a stub); its `label` or `summary` that is truthy but no text reads as JavaScript prints
//!   it; a node's `role` that is no role, and a `tech`, `opens` or `summary` that is no text, are left out.
//! - **`Representation` is public** (a private class in TypeScript). [`repr`] makes a new one for every call,
//!   as TypeScript does; code that asks for many elements of one view keeps one and asks it, which gives the
//!   same answers from one memo.
//! - **The view edits** (`expand_stub`, `drill_in`, `collapse`) return `Cow::Borrowed` where TypeScript
//!   returns the view it was given. They read an `include` that is no list as an empty one, where
//!   TypeScript throws.
//! - **`repr`, `hop_refs` and the view edits return for every id.** For a group whose `parent` chain loops
//!   TypeScript throws there too; the model answers instead (Decision 9).

use std::borrow::{Borrow, Cow};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::anchors::TextCache;
use crate::constants::DEFAULT_EDGE_KINDS;
use crate::glob::{glob_matcher, GlobMatcher};
use crate::ids::{
    derived_edge_id, element_id_for_symbol_id, parse_id, ref_to_edge_kind, ParsedId, StubDirection,
    REPO_ID,
};
use crate::implementations::{implementations_of, Implementation};
use crate::index_model::{is_test_file, IndexModel};
use crate::model::{CodeLocation, ExplainerModel, STACK_OVERFLOW_MESSAGE};
use crate::schema::{
    Anchor, AnchorRole, AnchorStatus, EdgeKind, ElementId, FileLanguage, IndexedSymbol, NodeKind,
    NodeRole, Range, Reference, ReferenceKind, Resolution, Resolved, Span, SymbolKind,
};
use crate::string_enum;
use crate::stubs::{
    is_folded_ghost_key, plan_stubs, resolve_stub_policy, Ghost, Stub, StubCandidate,
    StubPlanOptions,
};
use crate::util::{
    arr, cmp, is_js_whitespace, js_strict_equal, js_string, js_trim, js_truthy, set_field,
    str_field, JsonMap,
};
use crate::Error;

// ─── Output types ───────────────────────────────────────────────────────────────────────────────

/// Field order: as `deriveGraph` writes a node (`parent` after `sketch`), not the interface's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphNode {
    pub id: ElementId,
    pub label: String,
    pub kind: NodeKind,
    /// Some included node renders inside this one.
    pub container: bool,
    /// For symbol nodes: the indexed symbol's kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol_kind: Option<SymbolKind>,
    /// The reader's word for `symbol_kind` when it differs from it (`ModelNode.kind_word`): "struct", "field";
    /// "constant" for a value declared `const` (read from `DeriveOptions.text`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind_word: Option<&'static str>,
    /// What the box is in the architecture (`Node.role`), when the explainer says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<NodeRole>,
    /// Its technology (`Node.tech`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tech: Option<String>,
    /// The view that shows what is inside it (`Node.opens`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
    /// It opens a map, whose boxes can be shown inside it on this one (`expand_in_place`).
    #[serde(skip_serializing_if = "is_false")]
    pub expandable: bool,
    /// Its summary, on a view whose boxes show it (`GraphView.boxText`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// An idea linked to no code (`Node.sketch`).
    #[serde(skip_serializing_if = "is_false")]
    pub sketch: bool,
    /// The included element this node renders inside (its container), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<ElementId>,
    /// A type box that draws its children as the rows of one table (`GraphView.boxText: "members"`).
    #[serde(skip_serializing_if = "is_false")]
    pub rows: bool,
    /// A row of such a box: its place in the table, from 0, in the order the code declares the rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<usize>,
    /// A row: the type its declaration line names (`number` for `attempts: number`), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_type: Option<String>,
}

fn is_false(flag: &bool) -> bool {
    !*flag
}

string_enum! {
    /// `DerivedEdge.resolution`: `precise` or `heuristic` when all references agree, else `mixed`. Stored
    /// edges: `llm`, `user` or `static` after their provenance. A stored overlay on a derived id keeps the
    /// derived value.
    pub enum EdgeResolution {
        Precise = "precise",
        Heuristic = "heuristic",
        Mixed = "mixed",
        Llm = "llm",
        User = "user",
        Static = "static",
    }
}

impl From<Resolution> for EdgeResolution {
    fn from(resolution: Resolution) -> EdgeResolution {
        match resolution {
            Resolution::Precise => EdgeResolution::Precise,
            Resolution::Heuristic => EdgeResolution::Heuristic,
        }
    }
}

/// One anchor of a drawn edge: computed from the references of the index, or stored with the edge.
#[derive(Clone, Debug, PartialEq)]
pub enum EdgeAnchor<'a> {
    /// A reference site or a target's definition (`derived_edge_anchors`). Never persisted.
    Derived(Anchor),
    /// An anchor of a stored edge, as the file holds it: anything, in a file validation has not accepted.
    Stored(&'a Value),
}

impl EdgeAnchor<'_> {
    /// The anchor as JSON: what TypeScript holds in `edge.anchors[i]`.
    pub fn to_value(&self) -> Value {
        match self {
            EdgeAnchor::Derived(anchor) => serde_json::to_value(anchor).unwrap_or(Value::Null),
            EdgeAnchor::Stored(anchor) => (*anchor).clone(),
        }
    }

    /// `anchor.file`, when it is text.
    pub fn file(&self) -> Option<&str> {
        match self {
            EdgeAnchor::Derived(anchor) => Some(&anchor.file),
            EdgeAnchor::Stored(anchor) => str_field(anchor, "file"),
        }
    }

    /// `anchor.role`, when it is a role.
    pub fn role(&self) -> Option<AnchorRole> {
        match self {
            EdgeAnchor::Derived(anchor) => Some(anchor.role),
            EdgeAnchor::Stored(anchor) => str_field(anchor, "role").and_then(AnchorRole::parse),
        }
    }
}

impl Serialize for EdgeAnchor<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            EdgeAnchor::Derived(anchor) => anchor.serialize(serializer),
            EdgeAnchor::Stored(anchor) => anchor.serialize(serializer),
        }
    }
}

/// One stop of a stored edge's `via`: what the arrow passes through without a box of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EdgeVia {
    pub id: ElementId,
    pub label: String,
}

/// An edge as drawn in one view: derived from index references (aggregated per kind and pair of
/// represented nodes), or a stored edge (llm / user) lifted to what the view shows.
///
/// It serializes as TypeScript builds it: `id, from, to, kind, count, resolution, stored, anchors`, then
/// `label`, `summary` and `via` where they exist.
#[derive(Clone, Debug, PartialEq)]
pub struct DerivedEdge<'a> {
    /// `edge:<kind>:<from>-><to>` for derived edges, the stored id for stored edges.
    pub id: ElementId,
    /// Represented (rendered) ends: included nodes.
    pub from: ElementId,
    pub to: ElementId,
    /// `None` only for a stored edge whose `kind` is no edge kind (validation reports it).
    pub kind: Option<EdgeKind>,
    /// The stored edge's label; "holds" for a field's arrow on a `boxText: "members"` view (from a row).
    pub label: Option<String>,
    pub summary: Option<String>,
    /// Number of index references aggregated (1 for a stored edge).
    pub count: i64,
    pub resolution: EdgeResolution,
    /// A stored edge exists for this id (a stored edge, or a stored overlay on a derived edge).
    pub stored: bool,
    /// Ref sites (`call-site` for calls, else `usage`) plus the targets' definitions. Never persisted.
    pub anchors: Vec<EdgeAnchor<'a>>,
    /// A stored edge's `via`: what the arrow passes through without a box of its own, with their labels.
    pub via: Option<Vec<EdgeVia>>,
    /// TypeScript set the label after `summary` and `via` ("holds" on a stored edge): it is the last key.
    label_last: bool,
}

impl Serialize for DerivedEdge<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("from", &self.from)?;
        map.serialize_entry("to", &self.to)?;
        if let Some(kind) = self.kind {
            map.serialize_entry("kind", &kind)?;
        }
        map.serialize_entry("count", &self.count)?;
        map.serialize_entry("resolution", &self.resolution)?;
        map.serialize_entry("stored", &self.stored)?;
        map.serialize_entry("anchors", &self.anchors)?;
        if let (Some(label), false) = (&self.label, self.label_last) {
            map.serialize_entry("label", label)?;
        }
        if let Some(summary) = &self.summary {
            map.serialize_entry("summary", summary)?;
        }
        if let Some(via) = &self.via {
            map.serialize_entry("via", via)?;
        }
        if let (Some(label), true) = (&self.label, self.label_last) {
            map.serialize_entry("label", label)?;
        }
        map.end()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DerivedGraph<'a> {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<DerivedEdge<'a>>,
    /// Dashed edges to ghost boxes: where the view stops (bounded by the view's stub policy).
    pub stubs: Vec<Stub>,
    /// The ghost boxes the stubs lead to, sorted by id.
    pub ghosts: Vec<Ghost>,
}

#[derive(Clone, Copy, Default)]
pub struct DeriveOptions<'o> {
    /// Overrides `view.edgeKinds` (and the default `calls`, `extends`, `implements`).
    pub edge_kinds: Option<&'o [EdgeKind]>,
    /// Source text, for the type of each row on a `boxText: "members"` view (rows show no type without it).
    pub text: Option<&'o TextCache<'o>>,
}

/// Symbol kinds that a `boxText: "members"` view draws as a table of rows.
const TYPE_KINDS: [SymbolKind; 4] = [
    SymbolKind::Class,
    SymbolKind::Interface,
    SymbolKind::Type,
    SymbolKind::Enum,
];

/// JavaScript's `\s`, as a character class for the `regex` crate (whose own `\s` has U+0085 and lacks U+FEFF).
const S: &str = r"[\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
/// The inside of [`S`], for a negated class.
const S_INNER: &str = r"\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}";

fn pattern(text: &str) -> Regex {
    Regex::new(&text.replace("{S}", S).replace("{S_INNER}", S_INNER)).expect("a valid pattern")
}

// `.` of JavaScript stops at four line terminators
static COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"{S}(?://|#)[^\n\r\u{2028}\u{2029}]*$"));
static STRUCT_TAG_RE: LazyLock<Regex> = LazyLock::new(|| pattern(r"{S}`[^`]*`{S}*$"));
static COLON_RE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^{S}*:{S}*"));
static SPACE_THEN_TYPE_RE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^{S}+[A-Za-z0-9_*\[\]().]"));
static CONST_RE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^{S}*(?:export{S}+)?(?:declare{S}+)?const{S}"));

/// The type a field's declaration line names, read off the text after its name: `attempts: number;` (TypeScript),
/// `attempts: int = 0` (Python) and `Attempts int // note` (Go) all give the type. `None` when the line names
/// none (`x = 0`) or does not hold the name.
fn member_type(line: &str, name: &str) -> Option<String> {
    let start = word_at(line, name)?;
    let rest = &line[start + name.len()..];
    let rest = rest.strip_prefix(['?', '!']).unwrap_or(rest);
    let rest = COMMENT_RE.replace(rest, ""); // a comment at the end
    let rest = STRUCT_TAG_RE.replace(&rest, ""); // a Go struct tag
    let ty: &str = if let Some(colon) = COLON_RE.find(&rest) {
        before_assignment(&rest[colon.end()..])
    } else if SPACE_THEN_TYPE_RE.is_match(&rest) {
        &rest
    } else {
        return None;
    };
    let ty = js_trim(ty);
    let ty = js_trim(ty.strip_suffix([',', ';']).unwrap_or(ty));
    if ty.is_empty() || ty.starts_with(['=', '{']) {
        return None;
    }
    Some(ty.to_string())
}

/// `text.split(/\s=(?!>)|;/)[0]`: the text before the first `;`, or the first white space that an `=` follows
/// which is not the `=` of `=>`.
fn before_assignment(text: &str) -> &str {
    let mut chars = text.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        if ch == ';' {
            return &text[..at];
        }
        if is_js_whitespace(ch) && chars.peek().is_some_and(|(_, next)| *next == '=') {
            let after = text[at + ch.len_utf8() + 1..].chars().next();
            if after != Some('>') {
                return &text[..at];
            }
        }
    }
    text
}

static ARROW_FUNCTION_RE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\([^()]*\){S}*=>{S}*(?:[A-Za-z0-9_.$]+(?:<[^<>]*>)?(?:\[\])*)"));
static GO_FUNC_RE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?-u:\b)func{S}*\([^()]*\){S}*(?:\([^()]*\)|[A-Za-z0-9_.*\[\]]+)?"));
static CALLABLE_RE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?-u:\b)Callable\[(?:[^\[\]]|\[[^\[\]]*\])*\]"));
static INDEXED_ACCESS_RE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"[A-Za-z0-9_.$]+(?:<[^<>]*>)?{S}*\[{S}*[^\]{S_INNER}][^\]]*\]"));

/// A type's text without the function types in it (each becomes `fn`): TypeScript `(w: Worker) => void`, Go
/// `func(w *Worker) error`, Python `Callable[[Worker], None]`. What is left names the types a value holds.
fn without_functions(ty: &str) -> String {
    let patterns: [&Regex; 3] = [&ARROW_FUNCTION_RE, &GO_FUNC_RE, &CALLABLE_RE];
    let mut text = ty.to_string();
    let mut changed = true;
    while changed {
        changed = false;
        for pattern in patterns {
            if let Cow::Owned(next) = pattern.replace(&text, "fn") {
                if next != text {
                    text = next;
                    changed = true;
                }
            }
        }
    }
    text
}

/// A type's text without its indexed accesses (each becomes `member`): TypeScript `Options['baseUrl']` is the type of
/// one member of Options, not an Options. An array type (`Worker[]`) stays.
fn without_indexed_access(ty: &str) -> String {
    INDEXED_ACCESS_RE.replace_all(ty, "member").into_owned()
}

/// Where `name` stands in `line` as a whole word (not part of a longer name), as a byte offset, or `None`.
///
/// TypeScript loops for ever on an empty name when the line ends in a word character; here that is `None`.
fn word_at(line: &str, name: &str) -> Option<usize> {
    let word = |byte: Option<&u8>| {
        byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'$')
    };
    let bytes = line.as_bytes();
    let mut from = 0;
    while from <= line.len() {
        let at = from + line[from..].find(name)?;
        let before = at.checked_sub(1).and_then(|before| bytes.get(before));
        if !word(before) && !word(bytes.get(at + name.len())) {
            return Some(at);
        }
        from = at + 1;
        while from < line.len() && !line.is_char_boundary(from) {
            from += 1;
        }
    }
    None
}

/// Sites and definitions kept per derived edge.
pub const MAX_DERIVED_ANCHORS: usize = 50;

// ─── repr ───────────────────────────────────────────────────────────────────────────────────────

/// Resolves ids to the included element that represents them (section 4.4), memoised per include set.
///
/// The answers are positions in `include`, or the id there, so asking does not copy it.
pub struct Representation<'m, 'a> {
    model: &'m ExplainerModel<'a>,
    include: &'m IndexSet<ElementId>,
    repr_memo: HashMap<String, Option<usize>>,
    group_memo: HashMap<String, Option<usize>>,
}

impl<'m, 'a> Representation<'m, 'a> {
    pub fn new(
        model: &'m ExplainerModel<'a>,
        include: &'m IndexSet<ElementId>,
    ) -> Representation<'m, 'a> {
        Representation {
            model,
            include,
            repr_memo: HashMap::new(),
            group_memo: HashMap::new(),
        }
    }

    /// The nearest included group that (transitively, through nested groups) lists `x` as a member.
    fn included_group(&mut self, x: &str) -> Option<usize> {
        let direct = self.model.group_ids_containing(x);
        if direct.is_empty() {
            // most elements are in no group: nothing to remember
            return None;
        }
        if let Some(known) = self.group_memo.get(x) {
            return *known;
        }
        let mut found: Option<usize> = None;
        let mut seen: HashSet<&str> = HashSet::from([x]);
        let mut frontier: Vec<&'a str> = direct.to_vec();
        while !frontier.is_empty() {
            found = frontier.iter().find_map(|g| self.include.get_index_of(*g));
            if found.is_some() {
                break;
            }
            let mut next: Vec<&'a str> = Vec::new();
            for g in &frontier {
                if !seen.insert(g) {
                    continue;
                }
                for outer in self.model.group_ids_containing(g) {
                    if !seen.contains(outer) {
                        next.push(outer);
                    }
                }
            }
            // `sortedUnique(next)`
            next.sort_by(|a, b| cmp(a, b));
            next.dedup();
            frontier = next;
        }
        self.group_memo.insert(x.to_string(), found);
        found
    }

    /// `repr(x)`: walk x, parent(x), ... `repo`; at each step the element if included, else the first included group containing it.
    pub fn repr(&mut self, x: &str) -> Option<&'m str> {
        self.repr_index(x).map(|at| self.include[at].as_str())
    }

    /// `repr(x)` as a position in `include` (Rust only).
    pub fn repr_index(&mut self, x: &str) -> Option<usize> {
        if let Some(known) = self.repr_memo.get(x) {
            return *known;
        }
        let result = self.walk(x, false);
        self.repr_memo.insert(x.to_string(), result);
        result
    }

    /// The container `x` renders inside: the first included element found walking up from `x`, checking
    /// the groups that contain the element at each level (including x's own level) before moving to the
    /// structural parent. `x` itself does not count.
    pub fn render_parent(&mut self, x: &str) -> Option<&'m str> {
        self.walk(x, true).map(|at| self.include[at].as_str())
    }

    fn walk(&mut self, x: &str, skip_self: bool) -> Option<usize> {
        let mut seen: Vec<String> = Vec::new();
        let mut cur = x.to_string();
        while !seen.contains(&cur) {
            if !(skip_self && cur == x) {
                if let Some(at) = self.include.get_index_of(&cur) {
                    return Some(at);
                }
            }
            if let Some(group) = self.included_group(&cur) {
                if self.include[group] != x {
                    return Some(group);
                }
            }
            let parent = self.model.parent(&cur)?;
            seen.push(std::mem::replace(&mut cur, parent));
        }
        None
    }
}

/// `repr(x, include)`: the element of `include` that stands for `x` in a view. Walks `x`, `parent(x)`,
/// ..., `repo`; at each step returns the element if it is included, else the first included group
/// (by id) whose `members` contain it. `None`: `x` is outside the view.
///
/// TypeScript also takes the include list as an array. To ask for many elements of one view, keep a
/// [`Representation`].
pub fn repr(
    x: &str,
    include: &IndexSet<ElementId>,
    model: &ExplainerModel<'_>,
) -> Option<ElementId> {
    Representation::new(model, include)
        .repr(x)
        .map(str::to_string)
}

// ─── Derived anchors ────────────────────────────────────────────────────────────────────────────

/// The index references from code inside `a` to code inside `b` (one hop of an edge's `via` path): `a` and `b`
/// are elements (a symbol holds its descendants, a file its symbols, a group its members), as for the evidence
/// of an llm edge (`ExplainerModel::contains_code`). Calls, reads, writes, type references, imports and
/// inheritance all count. In index order.
pub fn hop_refs<'a>(model: &ExplainerModel<'a>, a: &str, b: &str) -> Vec<&'a Reference> {
    let index: &'a IndexModel = model.index;
    // Most references share their ends: whether an end lies inside `a` or `b` is worked out once (Rust only).
    let inside = |element: &str, id: &str| -> bool {
        let Some(file) = index.file_of_symbol_id(id) else {
            return false;
        };
        let at = CodeLocation {
            file,
            symbol: index.symbol(id).map(|sym| sym.path.as_str()),
            range: None,
        };
        model.contains_code(element, &at)
    };
    let mut from_memo: HashMap<&'a str, bool> = HashMap::new();
    let mut to_memo: HashMap<&'a str, bool> = HashMap::new();
    index
        .refs()
        .iter()
        .filter(|reference| {
            *from_memo
                .entry(reference.from.as_str())
                .or_insert_with(|| inside(a, &reference.from))
                && *to_memo
                    .entry(reference.to.as_str())
                    .or_insert_with(|| inside(b, &reference.to))
        })
        .collect()
}

/// The code of an edge with `via` and no anchors of its own: the references of its hops, as for a derived edge.
///
/// TypeScript takes the edge (`from`, `to`, `via`).
pub fn via_anchors<S: AsRef<str>>(
    from: &str,
    to: &str,
    via: &[S],
    model: &ExplainerModel<'_>,
) -> Vec<Anchor> {
    let mut refs: Vec<&Reference> = Vec::new();
    for (a, b) in via_hops(from, to, via) {
        refs.extend(hop_refs(model, &a, &b));
    }
    derived_edge_anchors(&refs, model.index)
}

/// The hops of an edge with `via`: `from` → via[0] → … → `to`.
///
/// TypeScript takes the edge (`from`, `to`, `via`).
pub fn via_hops<S: AsRef<str>>(from: &str, to: &str, via: &[S]) -> Vec<(ElementId, ElementId)> {
    let mut path: Vec<&str> = vec![from];
    path.extend(via.iter().map(AsRef::as_ref));
    path.push(to);
    path.windows(2)
        .map(|hop| (hop[0].to_string(), hop[1].to_string()))
        .collect()
}

/// Anchors for a derived edge: each reference site (`call-site` for calls, `usage` otherwise; sorted,
/// at most 50) and each distinct target's definition (symbol range; a module scope means the whole
/// file; at most 50). `hash` is the index's hash for definitions and `""` for sites (no text at hand);
/// `resolved` is `{ commit, range, status: "ok" }`. These anchors are never persisted.
pub fn derived_edge_anchors<R: Borrow<Reference>>(refs: &[R], index: &IndexModel) -> Vec<Anchor> {
    let commit = index.commit();
    struct Site<'s> {
        file: &'s str,
        symbol: Option<&'s str>,
        role: AnchorRole,
        range: Range,
        span: Span,
    }
    let mut sites: Vec<Site<'_>> = Vec::new();
    for reference in refs {
        let reference: &Reference = reference.borrow();
        let Some(file) = index.file_of_symbol_id(&reference.from) else {
            continue;
        };
        let sym = index.symbol(&reference.from);
        let base = sym.map_or(1, |sym| sym.range.start_line);
        sites.push(Site {
            file,
            symbol: sym.map(|sym| sym.path.as_str()),
            role: if reference.kind == ReferenceKind::Call {
                AnchorRole::CallSite
            } else {
                AnchorRole::Usage
            },
            range: reference.site,
            span: Span {
                from: (reference.site.start_line - base).max(0),
                to: (reference.site.end_line - base).max(0),
            },
        });
    }
    sites.sort_by(|a, b| {
        cmp(a.file, b.file)
            .then(a.range.start_line.cmp(&b.range.start_line))
            .then(
                a.range
                    .start_col
                    .unwrap_or(0)
                    .cmp(&b.range.start_col.unwrap_or(0)),
            )
            .then(a.range.end_line.cmp(&b.range.end_line))
            .then_with(|| cmp(a.role.as_str(), b.role.as_str()))
    });
    let mut anchors: Vec<Anchor> = Vec::new();
    let mut seen: HashSet<(&str, Range, AnchorRole)> = HashSet::new();
    for site in &sites {
        if !seen.insert((site.file, site.range, site.role)) {
            continue;
        }
        anchors.push(Anchor {
            file: site.file.to_string(),
            at: None,
            symbol: site.symbol.map(str::to_string),
            span: Some(site.span),
            role: site.role,
            hash: String::new(),
            resolved: Some(Resolved {
                commit: commit.to_string(),
                range: site.range,
                status: AnchorStatus::Ok,
            }),
        });
        if anchors.len() >= MAX_DERIVED_ANCHORS {
            break;
        }
    }

    struct Target<'s> {
        file: &'s str,
        symbol: Option<&'s str>,
        range: Range,
        hash: &'s str,
    }
    let mut targets: IndexMap<&str, Target<'_>> = IndexMap::new();
    for reference in refs {
        let reference: &Reference = reference.borrow();
        if targets.contains_key(reference.to.as_str()) {
            continue;
        }
        if let Some(sym) = index.symbol(&reference.to) {
            targets.insert(
                &reference.to,
                Target {
                    file: &sym.file,
                    symbol: Some(&sym.path),
                    range: sym.range,
                    hash: &sym.hash,
                },
            );
            continue;
        }
        let file = index.file_of_symbol_id(&reference.to);
        if let Some((file, info)) = file.and_then(|file| Some((file, index.file(file)?))) {
            targets.insert(
                &reference.to,
                Target {
                    file,
                    symbol: None,
                    range: Range::lines(1, info.lines),
                    hash: &info.hash,
                },
            );
        }
    }
    let mut ordered: Vec<&Target<'_>> = targets.values().collect();
    ordered.sort_by(|a, b| {
        cmp(a.file, b.file)
            .then(a.range.start_line.cmp(&b.range.start_line))
            .then_with(|| cmp(a.symbol.unwrap_or(""), b.symbol.unwrap_or("")))
    });
    for target in ordered.into_iter().take(MAX_DERIVED_ANCHORS) {
        anchors.push(Anchor {
            file: target.file.to_string(),
            at: None,
            symbol: target.symbol.map(str::to_string),
            span: None,
            role: AnchorRole::Definition,
            hash: target.hash.to_string(),
            resolved: Some(Resolved {
                commit: commit.to_string(),
                range: target.range,
                status: AnchorStatus::Ok,
            }),
        });
    }
    anchors
}

// ─── deriveGraph ────────────────────────────────────────────────────────────────────────────────

struct EdgeAgg<'a> {
    kind: EdgeKind,
    from: usize,
    to: usize,
    refs: Vec<Cow<'a, Reference>>,
    resolution: EdgeResolution,
}

/// An edge while the graph is derived: with the stored label as it is stored, which decides whether the
/// labels of lifted edges differ.
struct Drawn<'a> {
    edge: DerivedEdge<'a>,
    raw_label: Option<&'a Value>,
}

/// The message of the `TypeError` V8 throws for `new Set(value)` when the value cannot be iterated.
fn not_iterable(value: &Value) -> Error {
    let what = match value {
        Value::Number(_) => format!("number {}", js_string(Some(value))),
        Value::Bool(flag) => format!("boolean {flag}"),
        _ => "object".to_string(),
    };
    Error::new(format!(
        "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
    ))
}

/// `new Set(view.edgeKinds ?? DEFAULT_EDGE_KINDS)`: the edge kinds in it. A string is iterated by character,
/// and no character is a kind.
fn view_edge_kinds(value: Option<&Value>) -> Result<HashSet<EdgeKind>, Error> {
    match value {
        None | Some(Value::Null) => Ok(DEFAULT_EDGE_KINDS.into_iter().collect()),
        Some(Value::Array(kinds)) => Ok(kinds
            .iter()
            .filter_map(|kind| kind.as_str().and_then(EdgeKind::parse))
            .collect()),
        Some(Value::String(_)) => Ok(HashSet::new()),
        Some(other) => Err(not_iterable(other)),
    }
}

/// TypeScript's `model.hasNode(id)` for an id the view or an edge names: it does not return for a group
/// whose `parent` chain loops (PORTING.md, Decision 9).
pub(crate) fn has_node(model: &ExplainerModel<'_>, id: &str) -> Result<bool, Error> {
    if overflows(model, id) {
        return Err(Error::new(STACK_OVERFLOW_MESSAGE));
    }
    Ok(model.has_node(id))
}

/// Is `id` one of the groups for which the lookups of the TypeScript model overflow the stack?
pub(crate) fn overflows(model: &ExplainerModel<'_>, id: &str) -> bool {
    let looping = model.looping_groups();
    !looping.is_empty() && looping.binary_search_by(|group| cmp(group, id)).is_ok()
}

/// `model.hasNode(edge.from)` for a stored edge, whose ends can be anything: `parseId` throws for what has
/// no `indexOf`, and an array has one and is no node.
pub(crate) fn end_is_node<'v>(
    model: &ExplainerModel<'_>,
    end: Option<&'v Value>,
) -> Result<Option<&'v str>, Error> {
    match end {
        None => Err(Error::new(
            "Cannot read properties of undefined (reading 'indexOf')",
        )),
        Some(Value::Null) => Err(Error::new(
            "Cannot read properties of null (reading 'indexOf')",
        )),
        Some(Value::String(id)) => Ok(has_node(model, id)?.then_some(id.as_str())),
        Some(Value::Array(_)) => Ok(None),
        Some(_) => Err(Error::new("id.indexOf is not a function")),
    }
}

/// `text` when a stored label or summary is text, else what JavaScript prints for it.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => js_string(Some(other)),
    }
}

/// The render tree of a view: each included node's container, by position in `include`.
struct RenderTree {
    parents: Vec<Option<usize>>,
    above_memo: Vec<Option<Rc<[usize]>>>,
}

impl RenderTree {
    // A box drawn inside another one (any depth) has no arrow to or from it: the arrow would run from the
    // box to its own container (a call from an opened file's child to a sibling that is not shown lifts
    // to the file, say).
    fn above(&mut self, id: usize) -> Rc<[usize]> {
        if let Some(known) = &self.above_memo[id] {
            return Rc::clone(known);
        }
        let mut list: Vec<usize> = Vec::new();
        let mut cur = self.parents[id];
        while let Some(at) = cur {
            if list.contains(&at) {
                break;
            }
            list.push(at);
            cur = self.parents[at];
        }
        let known: Rc<[usize]> = list.into();
        self.above_memo[id] = Some(Rc::clone(&known));
        known
    }

    fn nested(&mut self, a: usize, b: usize) -> bool {
        self.above(a).contains(&b) || self.above(b).contains(&a)
    }
}

/// The stubs of a view while they are collected, with what ghost targets need to know.
struct StubAggs<'m, 'a> {
    model: &'m ExplainerModel<'a>,
    include: &'m IndexSet<ElementId>,
    covered: Option<HashSet<ElementId>>,
    ghost_memo: HashMap<ElementId, ElementId>,
    stub_aggs: IndexMap<String, StubCandidate>,
    rejected_stubs: HashSet<String>,
}

impl StubAggs<'_, '_> {
    /// Ghost targets need to know which elements have an included node in their subtree.
    ///
    /// TypeScript marks the members of a group by recursion; this walks them from a list, so a long chain
    /// of nested groups cannot overflow the stack. The set is the same, whatever the order.
    fn covered_set(&mut self) -> Result<&HashSet<ElementId>, Error> {
        if self.covered.is_none() {
            let mut covered: HashSet<ElementId> = HashSet::new();
            let mut visited: HashSet<&str> = HashSet::new();
            let mut todo: Vec<&str> = self.include.iter().rev().map(String::as_str).collect();
            while let Some(id) = todo.pop() {
                if !visited.insert(id) {
                    continue;
                }
                // `model.ancestors(id)` of a member that is a group in a parent loop
                if overflows(self.model, id) {
                    return Err(Error::new(STACK_OVERFLOW_MESSAGE));
                }
                covered.insert(id.to_string());
                covered.extend(self.model.ancestors(id));
                todo.extend(self.model.members(id).iter().rev());
            }
            self.covered = Some(covered);
        }
        Ok(self.covered.get_or_insert_with(HashSet::new))
    }

    fn ghost_target(&mut self, outside: &str) -> Result<ElementId, Error> {
        if let Some(known) = self.ghost_memo.get(outside) {
            return Ok(known.clone());
        }
        let mut target = outside.to_string();
        let group =
            matches!(parse_id(outside), ParsedId::Group { .. }) && self.model.has_node(outside);
        if !group {
            let model = self.model;
            let set = self.covered_set()?;
            for ancestor in model.ancestors(outside) {
                if ancestor == REPO_ID || set.contains(&ancestor) {
                    break;
                }
                target = ancestor;
            }
        }
        self.ghost_memo.insert(outside.to_string(), target.clone());
        Ok(target)
    }

    fn add_stub(
        &mut self,
        direction: StubDirection,
        inside: usize,
        outside: &str,
        kind: Option<EdgeKind>,
    ) -> Result<(), Error> {
        let target = self.ghost_target(outside)?;
        let inside = &self.include[inside];
        let key = format!("{direction}\0{inside}\0{target}");
        if !self.stub_aggs.contains_key(&key) {
            if self.rejected_stubs.contains(&key) {
                return Ok(());
            }
            // An outside end that holds the inside node (a stored edge to its own file, say) is no place to stop.
            if self.model.subtree_contains(&target, inside)
                || self.model.subtree_contains(inside, &target)
            {
                self.rejected_stubs.insert(key);
                return Ok(());
            }
            self.stub_aggs.insert(
                key.clone(),
                StubCandidate {
                    direction,
                    inside: inside.clone(),
                    target,
                    kinds: IndexSet::new(),
                    count: 0,
                },
            );
        }
        let agg = &mut self.stub_aggs[&key];
        if let Some(kind) = kind {
            agg.kinds.insert(kind);
        }
        agg.count += 1;
        Ok(())
    }
}

/// An end of a reference: the element it is (a module scope is its file) and what stands for it in the view.
#[derive(Clone)]
struct End {
    el: Rc<str>,
    repr: Option<usize>,
}

/// The symbol an element id names in the index: `index.symbol(symbolIdForElementId(id) ?? "")`.
fn symbol_of<'i>(index: &'i IndexModel, id: &str) -> Option<&'i IndexedSymbol> {
    if let Some(symbol) = id.strip_prefix("sym:") {
        return index.symbol(symbol);
    }
    match id.strip_prefix("file:") {
        Some(file) => index.symbol(&format!("{file}#")),
        None => index.symbol(""),
    }
}

/// `path.split(".").pop()`.
fn last_segment(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

/// What a graph view shows (section 4.4).
///
/// - `nodes`: the included nodes that exist, with their render `parent` and `container` flag.
/// - `edges`: index references mapped through `repr` (skipped when an end is outside, when both ends
///   coincide, or when one end is drawn inside the other: an arrow from a box to its own container says
///   nothing), aggregated per `(kind, from, to)`, for the kinds in `opts.edge_kinds ?? view.edgeKinds ??
///   DEFAULT_EDGE_KINDS`; plus every stored edge with both ends through `repr` (whatever its kind, and
///   under the same rules). A stored edge whose id equals a derived id overlays that edge (label,
///   summary, anchors).
/// - `stubs` and `ghosts`: references and stored edges with exactly one end inside. The candidate ghost of
///   a stub is the highest structural ancestor of the outside end, below `repo`, that contains no included
///   node (a group is its own); one whose end contains the inside node itself is dropped. What is drawn is
///   then up to `view.stubs` (stubs.rs): by default outside symbols of partly shown files fold into one
///   `rest:file:<path>` ghost per file and only the 8 most referenced ghosts stay, the others being folded
///   into `more:in` / `more:out`; `stubs: { mode: "all" }` keeps one ghost per candidate, `"none"` no stubs.
/// - `view.excludeFiles` (glob patterns, see glob.rs) drops the references that start or end in a matching
///   file before anything is aggregated: an edge or stub that only exists through such files disappears,
///   the others count only their remaining references. Included nodes are never removed, and the files a
///   view includes by name (`file:`, or a `sym:` in it, also as a member of an included group) keep their
///   references. Stored edges are not filtered.
/// - `view.hidden` is applied last: hidden nodes are removed (their children move up to the nearest
///   visible container), together with the edges and stubs touching them; hidden edge, stub and ghost
///   ids are removed too (a hidden ghost or stub frees its place among the top ghosts for the next one).
///
/// Everything is sorted by id.
///
/// `Err` is the error TypeScript throws (see the header).
pub fn derive_graph<'a>(
    view: &Value,
    model: &ExplainerModel<'a>,
    opts: &DeriveOptions<'_>,
) -> Result<DerivedGraph<'a>, Error> {
    let index: &'a IndexModel = model.index;
    if view.is_null() {
        let field = if opts.edge_kinds.is_some() {
            "hidden"
        } else {
            "edgeKinds"
        };
        return Err(Error::new(format!(
            "Cannot read properties of null (reading '{field}')"
        )));
    }
    let kinds: HashSet<EdgeKind> = match opts.edge_kinds {
        Some(kinds) => kinds.iter().copied().collect(),
        None => view_edge_kinds(view.get("edgeKinds"))?,
    };
    let hidden: IndexSet<String> = arr(view.get("hidden"))
        .iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    let mut include: IndexSet<ElementId> = IndexSet::new();
    for id in arr(view.get("include")).iter().filter_map(Value::as_str) {
        if !include.contains(id) && has_node(model, id)? {
            include.insert(id.to_string());
        }
    }
    let include = include;
    let count = include.len();
    let mut rep = Representation::new(model, &include);
    let drop_ref = excluded_refs(view, model, &include);
    let policy = resolve_stub_policy(view.get("stubs"));
    let members = str_field(view, "boxText") == Some("members");
    let is_type = |id: &str| -> bool {
        match parse_id(id) {
            ParsedId::Symbol { symbol_id, .. } => index
                .symbol(symbol_id)
                .is_some_and(|sym| TYPE_KINDS.contains(&sym.kind)),
            _ => false,
        }
    };

    // Nodes with render parents.
    let mut parents: Vec<Option<usize>> = Vec::with_capacity(count);
    for id in &include {
        parents.push(rep.walk(id, true));
    }
    let mut sorted: Vec<usize> = (0..count).collect();
    sorted.sort_by(|a, b| cmp(&include[*a], &include[*b]));
    break_cycles(&mut parents, &sorted);
    let mut tree = RenderTree {
        parents,
        above_memo: vec![None; count],
    };

    let mut stubs = StubAggs {
        model,
        include: &include,
        covered: None,
        ghost_memo: HashMap::new(),
        stub_aggs: IndexMap::new(),
        rejected_stubs: HashSet::new(),
    };
    let endpoint = |id: &str| -> Option<ElementId> {
        index.file_of_symbol_id(id)?;
        Some(element_id_for_symbol_id(id))
    };

    // A stored edge "A reaches C via B" with both ends shown says what the references from A to B and from B to
    // C are: they are part of its arrow, not stubs to a ghost B.
    let mut via_ends: HashMap<usize, Vec<&'a str>> = HashMap::new();
    for stored in model.stored_edges() {
        let via = arr(stored.get("via"));
        if via.is_empty() {
            continue;
        }
        let Some(from) = end_is_node(model, stored.get("from"))? else {
            continue;
        };
        let Some(to) = end_is_node(model, stored.get("to"))? else {
            continue;
        };
        let (Some(a), Some(b)) = (rep.repr_index(from), rep.repr_index(to)) else {
            continue;
        };
        for end in [a, b] {
            via_ends
                .entry(end)
                .or_default()
                .extend(via.iter().filter_map(Value::as_str));
        }
    }
    let through_via = |inside: usize, outside: &str| -> bool {
        via_ends
            .get(&inside)
            .is_some_and(|list| list.iter().any(|via| model.subtree_contains(via, outside)))
    };

    let mut edge_aggs: IndexMap<ElementId, EdgeAgg<'a>> = IndexMap::new();
    let mut add_edge = |kind: EdgeKind, a: usize, b: usize, reference: Cow<'a, Reference>| {
        let id = derived_edge_id(kind, &include[a], &include[b]);
        let resolution = EdgeResolution::from(reference.resolution);
        let agg = edge_aggs.entry(id).or_insert_with(|| EdgeAgg {
            kind,
            from: a,
            to: b,
            refs: Vec::new(),
            resolution,
        });
        agg.refs.push(reference);
        if resolution != agg.resolution {
            agg.resolution = EdgeResolution::Mixed;
        }
    };
    // A call of an interface method runs its implementation: when the index knows exactly one outside test
    // files, the call also reaches the implementation's box (Go code calls a queue through an interface it
    // declares itself, so the call alone never leaves the caller's file).
    let mut dispatch_memo: HashMap<&'a str, Option<Implementation>> = HashMap::new();
    let mut dispatched = |to: &'a str| -> Option<Implementation> {
        dispatch_memo
            .entry(to)
            .or_insert_with(|| {
                let interface = index
                    .parent_symbol(to)
                    .is_some_and(|parent| parent.kind == SymbolKind::Interface);
                if !interface {
                    return None;
                }
                let mut found = implementations_of(index, to).into_iter().filter(|i| {
                    index
                        .file_of_symbol_id(&i.id)
                        .is_some_and(|file| !is_test_file(file))
                });
                match (found.next(), found.next()) {
                    (Some(only), None) => Some(only),
                    _ => None,
                }
            })
            .clone()
    };

    // the derived edges from a folded table's fields (`members`): named "holds" like the rows' own arrows
    let mut held_by_folded: HashSet<ElementId> = HashSet::new();
    let has_rows: HashSet<usize> = tree.parents.iter().flatten().copied().collect();
    let is_field_of = |id: &str, ty: &str| -> bool {
        symbol_of_node(index, id).is_some_and(|sym| sym.kind == SymbolKind::Variable)
            && model.parent(id).as_deref() == Some(ty)
    };
    // What an end of a reference is and what stands for it, worked out once per symbol id (Rust only).
    let mut ends: HashMap<&'a str, Option<End>> = HashMap::new();
    for reference in index.refs() {
        let kind = ref_to_edge_kind(reference.kind);
        if !kinds.contains(&kind) {
            continue;
        }
        let mut end_of = |id: &'a str| -> Option<End> {
            ends.entry(id)
                .or_insert_with(|| {
                    let el = endpoint(id)?;
                    let repr = rep.repr_index(&el);
                    Some(End {
                        el: el.into(),
                        repr,
                    })
                })
                .clone()
        };
        let Some(from) = end_of(&reference.from) else {
            continue;
        };
        let Some(to) = end_of(&reference.to) else {
            continue;
        };
        if drop_ref
            .as_ref()
            .is_some_and(|drop_ref| drop_ref.drops(reference))
        {
            continue;
        }
        let (a, b) = (from.repr, to.repr);
        // a data-model view draws what the types hold, not the uses inside a type's methods; a field of a folded
        // table (its rows not shown) still holds what it holds: its arrow starts at the table
        let lifted =
            members && a.is_some_and(|a| include[a].as_str() != &*from.el && is_type(&include[a]));
        let field = lifted
            && kind == EdgeKind::References
            && a.is_some_and(|a| !has_rows.contains(&a) && is_field_of(&from.el, &include[a]));
        if lifted && !field {
            continue;
        }
        if let (Some(a), EdgeKind::Calls) = (a, kind) {
            if let Some(found) = dispatched(&reference.to) {
                let dropped = drop_ref
                    .as_ref()
                    .is_some_and(|drop_ref| drop_ref.drops_ends(&reference.from, &found.id));
                let impl_el = if dropped { None } else { endpoint(&found.id) };
                let c = impl_el.and_then(|el| rep.repr_index(&el));
                if let Some(c) = c {
                    if c != a && Some(c) != b && !tree.nested(a, c) {
                        let hop = Reference {
                            to: found.id.clone(),
                            resolution: if found.resolution == Resolution::Precise {
                                reference.resolution
                            } else {
                                Resolution::Heuristic
                            },
                            ..reference.clone()
                        };
                        add_edge(kind, a, c, Cow::Owned(hop));
                    }
                }
            }
        }
        match (a, b) {
            (Some(a), Some(b)) => {
                // a call of a symbol to itself (recursion) is a loop on its box, when the box is that symbol
                let is_loop = a == b
                    && kind == EdgeKind::Calls
                    && include[a].as_str() == &*from.el
                    && include[b].as_str() == &*to.el;
                if if a == b { !is_loop } else { tree.nested(a, b) } {
                    continue;
                }
                add_edge(kind, a, b, Cow::Borrowed(reference));
                if field {
                    held_by_folded.insert(derived_edge_id(kind, &include[a], &include[b]));
                }
            }
            (Some(a), None) => {
                if !through_via(a, &to.el) {
                    stubs.add_stub(StubDirection::Out, a, &to.el, Some(kind))?;
                }
            }
            (None, Some(b)) => {
                if !through_via(b, &from.el) {
                    stubs.add_stub(StubDirection::In, b, &from.el, Some(kind))?;
                }
            }
            (None, None) => {}
        }
    }

    let mut edges: IndexMap<ElementId, Drawn<'a>> = IndexMap::new();
    for (id, agg) in edge_aggs {
        let edge = DerivedEdge {
            id: id.clone(),
            from: include[agg.from].clone(),
            to: include[agg.to].clone(),
            kind: Some(agg.kind),
            label: None,
            summary: None,
            count: agg.refs.len() as i64,
            resolution: agg.resolution,
            stored: false,
            anchors: derived_edge_anchors(&agg.refs, index)
                .into_iter()
                .map(EdgeAnchor::Derived)
                .collect(),
            via: None,
            label_last: false,
        };
        edges.insert(
            id,
            Drawn {
                edge,
                raw_label: None,
            },
        );
    }

    // Stored edges: overlay a derived edge with the same id, else shown as their own edge.
    let mut seen_stored: HashSet<&'a str> = HashSet::new();
    // Stored edges lifted to a box that stands for their ends (a service box on a system map, for the
    // edges of its components): one arrow per pair of boxes and kind, which carries the anchors of all.
    let mut lifted: HashMap<String, ElementId> = HashMap::new();
    let mut by_id: Vec<(&'a str, &'a Value)> = model
        .stored_edges()
        .iter()
        .filter_map(|stored| Some((str_field(stored, "id")?, *stored)))
        .collect();
    by_id.sort_by(|a, b| cmp(a.0, b.0));
    for (id, stored) in by_id {
        if !seen_stored.insert(id) {
            continue;
        }
        let truthy = |field: &str| stored.get(field).filter(|value| js_truthy(Some(value)));
        let (label, summary) = (truthy("label"), truthy("summary"));
        let anchors = arr(stored.get("anchors"));
        if let Some(derived) = edges.get_mut(id) {
            derived.edge.stored = true;
            if let Some(label) = label {
                derived.edge.label = Some(text_of(label));
                derived.raw_label = Some(label);
            }
            if let Some(summary) = summary {
                derived.edge.summary = Some(text_of(summary));
            }
            if !anchors.is_empty() {
                derived.edge.anchors = anchors.iter().map(EdgeAnchor::Stored).collect();
            }
            continue;
        }
        let Some(from) = end_is_node(model, stored.get("from"))? else {
            continue;
        };
        let Some(to) = end_is_node(model, stored.get("to"))? else {
            continue;
        };
        let kind = str_field(stored, "kind").and_then(EdgeKind::parse);
        match (rep.repr_index(from), rep.repr_index(to)) {
            (Some(a), Some(b)) => {
                // An edge of an element to itself (recursion) is drawn as a loop on its own box; one that only lands
                // in the same box because the box stands for both of its ends is not.
                let is_loop = include[a] == from && include[b] == to && a == b;
                if (a == b && !is_loop) || tree.nested(a, b) {
                    continue;
                }
                let origin = stored
                    .get("provenance")
                    .and_then(|provenance| str_field(provenance, "origin"));
                let mut edge = DerivedEdge {
                    id: id.to_string(),
                    from: include[a].clone(),
                    to: include[b].clone(),
                    kind,
                    label: label.map(text_of),
                    summary: summary.map(text_of),
                    count: 1,
                    resolution: match origin {
                        Some("llm") => EdgeResolution::Llm,
                        Some("user") => EdgeResolution::User,
                        _ => EdgeResolution::Static,
                    },
                    stored: true,
                    anchors: anchors.iter().map(EdgeAnchor::Stored).collect(),
                    via: None,
                    label_last: false,
                };
                let stored_via = arr(stored.get("via"));
                if !stored_via.is_empty() {
                    let mut via: Vec<&str> = Vec::new();
                    for id in stored_via.iter().filter_map(Value::as_str) {
                        if has_node(model, id)? {
                            via.push(id);
                        }
                    }
                    edge.via = Some(
                        via.iter()
                            .map(|id| EdgeVia {
                                id: id.to_string(),
                                label: model.label(id),
                            })
                            .collect(),
                    );
                    // without anchors of its own, the arrow's code is the references of its hops (those the index shows)
                    if edge.anchors.is_empty() {
                        edge.anchors = via_anchors(from, to, &via, model)
                            .into_iter()
                            .map(EdgeAnchor::Derived)
                            .collect();
                    }
                }
                if include[a] != from || include[b] != to {
                    let key = format!(
                        "{}\0{}\0{}",
                        js_string(stored.get("kind")),
                        include[a],
                        include[b]
                    );
                    if let Some(first) = lifted.get(&key).and_then(|first| edges.get_mut(first)) {
                        first.edge.count += 1;
                        first.edge.anchors.extend(edge.anchors);
                        // several labels make none: the arrow then says what kind it is, and how many it stands for
                        if !js_strict_equal(first.raw_label, label) {
                            first.edge.label = None;
                            first.raw_label = None;
                        }
                        first.edge.summary = None;
                        continue;
                    }
                    lifted.insert(key, id.to_string());
                }
                edges.insert(
                    id.to_string(),
                    Drawn {
                        edge,
                        raw_label: label,
                    },
                );
            }
            (Some(a), None) => stubs.add_stub(StubDirection::Out, a, to, kind)?,
            (None, Some(b)) => stubs.add_stub(StubDirection::In, b, from, kind)?,
            (None, None) => {}
        }
    }

    // Hidden: applied after derivation.
    let hidden_at: Vec<bool> = include.iter().map(|id| hidden.contains(id)).collect();
    let parents = &tree.parents;
    let visible_parent = |id: usize| -> Option<usize> {
        let mut cur = parents[id];
        let mut seen: Vec<usize> = Vec::new();
        while let Some(at) = cur {
            if !hidden_at[at] || seen.contains(&at) {
                break;
            }
            seen.push(at);
            cur = parents[at];
        }
        cur.filter(|at| !hidden_at[*at])
    };
    let visible_ids: Vec<usize> = sorted
        .iter()
        .copied()
        .filter(|id| !hidden_at[*id])
        .collect();
    let mut final_parent: IndexMap<usize, usize> = IndexMap::new();
    for id in &visible_ids {
        if let Some(parent) = visible_parent(*id) {
            final_parent.insert(*id, parent);
        }
    }
    let containers: IndexSet<usize> = final_parent.values().copied().collect();
    // a type box whose children are all plain boxes is a table: one row per child
    let mut tables: IndexSet<usize> = IndexSet::new();
    if members {
        for id in &containers {
            if is_type(&include[*id]) {
                tables.insert(*id);
            }
        }
        for (child, parent) in &final_parent {
            if containers.contains(child) {
                tables.shift_remove(parent);
            }
        }
    }
    let line_of = |id: &str| -> Option<Rc<crate::anchors::SourceText>> {
        let sym = symbol_of(index, id)?;
        opts.text?.text(&sym.file)
    };
    // `text.split("\n")[sym.range.startLine - 1]`
    let declaration = |text: &str, sym: &IndexedSymbol| -> Option<String> {
        let at = usize::try_from(sym.range.start_line - 1).ok()?;
        text.split('\n').nth(at).map(str::to_string)
    };
    let type_of = |id: &str| -> Option<String> {
        let sym = symbol_of(index, id)?;
        let line = declaration(line_of(id)?.as_str(), sym)?;
        if line.is_empty() {
            return None;
        }
        member_type(&line, last_segment(&sym.path))
    };
    // a value declared `const` (`export const applyCommand = {…}`) is a constant to its reader, not a variable
    let is_constant = |id: &str| -> bool {
        let Some(sym) = symbol_of(index, id) else {
            return false;
        };
        line_of(id)
            .and_then(|text| declaration(text.as_str(), sym))
            .is_some_and(|line| CONST_RE.is_match(&line))
    };
    // rows in the order the code declares them
    let mut row_of: HashMap<usize, usize> = HashMap::new();
    for table in &tables {
        // `symbolOf(id)?.range.startLine ?? Infinity`
        let line =
            |id: usize| symbol_of(index, &include[id]).map_or(i64::MAX, |sym| sym.range.start_line);
        let mut rows: Vec<usize> = final_parent
            .iter()
            .filter(|(_, parent)| *parent == table)
            .map(|(child, _)| *child)
            .collect();
        rows.sort_by(|a, b| {
            line(*a)
                .cmp(&line(*b))
                .then_with(|| cmp(&include[*a], &include[*b]))
        });
        for (i, child) in rows.into_iter().enumerate() {
            row_of.insert(child, i);
        }
    }
    let box_summary = str_field(view, "boxText") == Some("summary");
    let mut nodes: Vec<GraphNode> = Vec::with_capacity(visible_ids.len());
    for at in &visible_ids {
        let id = &include[*at];
        let Some(node) = model.node(id) else {
            continue;
        };
        let kind_word = node.kind_word.or_else(|| {
            (node.symbol_kind == Some(SymbolKind::Variable) && is_constant(id))
                .then_some("constant")
        });
        let opens = node.opens();
        let row = row_of.get(at).copied();
        nodes.push(GraphNode {
            id: id.clone(),
            label: node.label.clone(),
            kind: node.kind,
            container: containers.contains(at),
            symbol_kind: node.symbol_kind,
            kind_word,
            role: node.role(),
            tech: node.tech().map(str::to_string),
            opens: opens.map(str::to_string),
            expandable: opens
                .and_then(|opens| model.view(opens))
                .is_some_and(|view| str_field(view, "type") == Some("graph")),
            summary: node
                .summary()
                .filter(|summary| box_summary && !summary.is_empty())
                .map(str::to_string),
            sketch: node.sketch(),
            parent: final_parent.get(at).map(|parent| include[*parent].clone()),
            rows: tables.contains(at),
            row,
            member_type: row.and_then(|_| type_of(id)),
        });
    }

    // a row whose type names the other type only in a function's signature (`Array<(worker: Worker) => void>`)
    // holds functions, not that type, and one that names it only to take a member's type (`Options['baseUrl']`)
    // holds that member's type: no arrow
    let is_row = |id: &str| -> bool {
        include
            .get_index_of(id)
            .is_some_and(|at| row_of.contains_key(&at))
    };
    let holds_nothing_of = |edge: &DerivedEdge<'_>| -> bool {
        if edge.kind != Some(EdgeKind::References) || !is_row(&edge.from) {
            return false;
        }
        let Some(ty) = type_of(&edge.from) else {
            return false;
        };
        let Some(name) = symbol_of(index, &edge.to).map(|sym| last_segment(&sym.path)) else {
            return false;
        };
        word_at(&ty, name).is_some()
            && word_at(&without_indexed_access(&without_functions(&ty)), name).is_none()
    };
    let mut out_edges: Vec<DerivedEdge<'a>> = edges
        .into_values()
        .map(|drawn| drawn.edge)
        .filter(|e| !hidden.contains(&e.id) && !hidden.contains(&e.from) && !hidden.contains(&e.to))
        .filter(|e| !holds_nothing_of(e))
        .collect();
    out_edges.sort_by(|a, b| cmp(&a.id, &b.id));
    // a row's arrow: the field holds a value of that type ("Queue.ready holds Job")
    // an interface or a parent type lifted to a box that is no type (a file, a folder, a group): "Job queue
    // implements Runner" would say the queue is a kind of runner; it implements an interface in it
    // Go has no inheritance: its `extends` references are embedded fields and interface elements ("embeds")
    let from_go = |id: &str| -> bool {
        let file = match parse_id(id) {
            ParsedId::File { path } => Some(path),
            ParsedId::Symbol { file, .. } => Some(file),
            _ => None,
        };
        file.and_then(|file| index.file(file))
            .is_some_and(|file| file.language == FileLanguage::Go)
    };
    for edge in &mut out_edges {
        if edge.stored || edge.label.is_some() {
            continue;
        }
        let ty = is_type(&edge.to);
        let label = match edge.kind {
            Some(EdgeKind::Implements) if !ty => "implements an interface in",
            Some(EdgeKind::Extends) if from_go(&edge.from) => {
                if ty {
                    "embeds"
                } else {
                    "embeds a type in"
                }
            }
            Some(EdgeKind::Extends) if !ty => "extends a type in",
            _ => continue,
        };
        edge.label = Some(label.to_string());
    }
    for edge in &mut out_edges {
        if edge.kind == Some(EdgeKind::References)
            && (is_row(&edge.from) || held_by_folded.contains(&edge.id))
            && edge.label.is_none()
        {
            edge.label = Some("holds".to_string());
            edge.label_last = true;
        }
    }
    let StubAggs {
        covered, stub_aggs, ..
    } = stubs;
    let candidates: Vec<StubCandidate> = stub_aggs.into_values().collect();
    // every candidate with a symbol or a file as its target went through `covered_set`
    let covered = covered.unwrap_or_default();
    let plan = plan_stubs(
        &candidates,
        &StubPlanOptions {
            model,
            policy,
            covered: &|id| covered.contains(id),
            hidden: &hidden,
        },
    );
    Ok(DerivedGraph {
        nodes,
        edges: out_edges,
        stubs: plan.stubs,
        ghosts: plan.ghosts,
    })
}

/// The indexed symbol of a `sym:` node (`model.node(id)?.symbolKind` reads its kind).
fn symbol_of_node<'i>(index: &'i IndexModel, id: &str) -> Option<&'i IndexedSymbol> {
    match parse_id(id) {
        ParsedId::Symbol { symbol_id, .. } => index.symbol(symbol_id),
        _ => None,
    }
}

/// The `excludeFiles` filter of a view: what [`excluded_refs`] returns where TypeScript returns a function.
pub struct ExcludedRefs<'a> {
    matches: GlobMatcher,
    index: &'a IndexModel,
    named: HashSet<String>,
    dropped: RefCell<HashMap<&'a str, bool>>,
}

impl<'a> ExcludedRefs<'a> {
    fn is_dropped(&self, file: Option<&'a str>) -> bool {
        let Some(file) = file else {
            return false;
        };
        *self
            .dropped
            .borrow_mut()
            .entry(file)
            .or_insert_with(|| self.matches.matches(file) && !self.named.contains(file))
    }

    /// True for a reference that starts or ends in an excluded file that the view does not include by name.
    pub fn drops(&self, reference: &Reference) -> bool {
        self.drops_ends(&reference.from, &reference.to)
    }

    /// `drops` for a reference from one symbol id to another (Rust only).
    pub fn drops_ends(&self, from: &str, to: &str) -> bool {
        self.is_dropped(self.index.file_of_symbol_id(from))
            || self.is_dropped(self.index.file_of_symbol_id(to))
    }
}

/// The `excludeFiles` filter of a view: true for a reference that starts or ends in an excluded file that
/// the view does not include by name. `None` when the view excludes nothing.
pub fn excluded_refs<'a, I>(
    view: &Value,
    model: &ExplainerModel<'a>,
    include_ids: I,
) -> Option<ExcludedRefs<'a>>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let matches = glob_matcher(view.get("excludeFiles"))?;
    let index: &'a IndexModel = model.index;
    // Files the view names itself: through `file:`/`sym:` ids, and through the members of included groups.
    let mut named: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    // TypeScript visits the members of a group by recursion; a list cannot overflow the stack.
    let mut todo: Vec<String> = include_ids
        .into_iter()
        .map(|id| id.as_ref().to_string())
        .collect();
    todo.reverse();
    while let Some(id) = todo.pop() {
        if seen.contains(&id) {
            continue;
        }
        match parse_id(&id) {
            ParsedId::File { path } => {
                named.insert(path.to_string());
            }
            ParsedId::Symbol { symbol_id, .. } => {
                if let Some(file) = index.file_of_symbol_id(symbol_id) {
                    named.insert(file.to_string());
                }
            }
            ParsedId::Group { .. } => {
                todo.extend(model.members(&id).iter().rev().map(|m| m.to_string()));
            }
            _ => {}
        }
        seen.insert(id);
    }
    Some(ExcludedRefs {
        matches,
        index,
        named,
        dropped: RefCell::new(HashMap::new()),
    })
}

/// Removes parent links that would form a cycle (nested groups that contain each other).
fn break_cycles(parents: &mut [Option<usize>], order: &[usize]) {
    for start in order {
        let mut path: Vec<usize> = Vec::new();
        let mut cur = Some(*start);
        while let Some(at) = cur {
            if path.contains(&at) {
                parents[at] = None;
                break;
            }
            path.push(at);
            cur = parents[at];
        }
    }
}

// ─── View edits ─────────────────────────────────────────────────────────────────────────────────

/// Elements a node opens into: a group's members, otherwise its structural children.
pub fn drill_children(model: &ExplainerModel<'_>, id: &str) -> Vec<ElementId> {
    if matches!(parse_id(id), ParsedId::Group { .. }) && model.has_node(id) {
        model.members(id).iter().map(|m| m.to_string()).collect()
    } else {
        model.children(id)
    }
}

/// `{ ...view, include }`.
fn with_include(view: &Value, include: Vec<Value>) -> Value {
    let mut out: JsonMap = view.as_object().cloned().unwrap_or_default();
    set_field(&mut out, "include", Value::Array(include));
    Value::Object(out)
}

/// `include += stub.ghost` (returns `view` itself when it is already included). A folded ghost (`rest:file:...`,
/// `more:in`, `more:out`) is not an element and expands nothing: add one of the targets it stands for
/// (`stub.targets[i].target`, or `Ghost.targets`), which is what `expand_stub(view, target)` does.
///
/// TypeScript takes the stub, or `{ ghost }`.
pub fn expand_stub<'v>(view: &'v Value, ghost: &str) -> Cow<'v, Value> {
    let own = arr(view.get("include"));
    if is_folded_ghost_key(ghost) || own.iter().any(|id| id.as_str() == Some(ghost)) {
        return Cow::Borrowed(view);
    }
    let mut include = own.to_vec();
    include.push(Value::String(ghost.to_string()));
    Cow::Owned(with_include(view, include))
}

/// `include += children of id`, so the node becomes a container (a group opens into its members).
/// `id` itself is included too when it was not. Returns `view` itself when nothing changes.
pub fn drill_in<'v>(view: &'v Value, id: &str, model: &ExplainerModel<'_>) -> Cow<'v, Value> {
    if !model.has_node(id) {
        return Cow::Borrowed(view);
    }
    let own = arr(view.get("include"));
    let mut present: HashSet<String> = own
        .iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    let mut add: Vec<Value> = Vec::new();
    let mut candidates = vec![id.to_string()];
    candidates.extend(drill_children(model, id));
    for candidate in candidates {
        if !present.contains(&candidate) && model.has_node(&candidate) {
            present.insert(candidate.clone());
            add.push(Value::String(candidate));
        }
    }
    if add.is_empty() {
        return Cow::Borrowed(view);
    }
    let mut include = own.to_vec();
    include.extend(add);
    Cow::Owned(with_include(view, include))
}

/// Removes the included descendants of `id` (structural subtree; for a group: its members' subtrees).
pub fn collapse<'v>(view: &'v Value, id: &str, model: &ExplainerModel<'_>) -> Cow<'v, Value> {
    let own = arr(view.get("include"));
    let include: Vec<Value> = own
        .iter()
        .filter(|other| match other.as_str() {
            Some(other) => other == id || !model.subtree_contains(id, other),
            None => true,
        })
        .cloned()
        .collect();
    if include.len() == own.len() {
        Cow::Borrowed(view)
    } else {
        Cow::Owned(with_include(view, include))
    }
}

/// The chain of single-child directories that starts at `id` (`repo` or a `dir:`): `["dir:src",
/// "dir:src/flask"]` when `src/` holds nothing but `src/flask/`, and so on down to the first directory that
/// holds a file or several things. `[id]` for anything else. A chain is one level of a project, not
/// several: `default_include` counts it once, and an outline can mark it (`dir:src -> dir:src/flask`).
pub fn single_child_chain(model: &ExplainerModel<'_>, id: &str) -> Vec<ElementId> {
    let mut chain = vec![id.to_string()];
    loop {
        let last = &chain[chain.len() - 1];
        let parsed = parse_id(last);
        let folder = match parsed {
            ParsedId::Repo => true,
            ParsedId::Dir { path } => model.index.has_directory(path),
            _ => false,
        };
        if !folder {
            break;
        }
        let mut children = model.children(last);
        if children.len() != 1 {
            break;
        }
        let only = children.remove(0);
        let dir =
            matches!(parse_id(&only), ParsedId::Dir { path } if model.index.has_directory(path));
        if !dir {
            break;
        }
        chain.push(only);
    }
    chain
}

/// The default `include` for a scope: the nodes exactly `depth` levels under `root`, plus shallower
/// leaves (files and symbols without children). `depth` 0 is the root itself. Order: breadth first,
/// in structural order (directories, then files; symbols by position). A chain of single-child directories
/// (`src/` that holds only `src/flask/`, see `single_child_chain`) counts as one level: the node shown for it
/// is the end of the chain (`dir:src/flask`), so a src layout does not put a whole project into one box;
/// the same goes for a `root` that starts such a chain.
///
/// TypeScript takes the scope (`{ root?, depth? }`): `root` defaults to `repo`, `depth` to 1, and a depth
/// that is no whole number is rounded down.
pub fn default_include(
    root: Option<&str>,
    depth: Option<f64>,
    model: &ExplainerModel<'_>,
) -> Vec<ElementId> {
    let root = root.unwrap_or(REPO_ID);
    if !model.has_node(root) {
        return Vec::new();
    }
    // `Math.max(0, Math.floor(scope.depth ?? 1))`: not a number stays not a number, and no level is under it
    let depth = depth.unwrap_or(1.0).floor();
    let depth = if depth.is_nan() {
        depth
    } else {
        depth.max(0.0)
    };
    if depth == 0.0 {
        return vec![root.to_string()];
    }
    let chain_end = |id: &str| -> ElementId {
        let mut chain = single_child_chain(model, id);
        chain.pop().unwrap_or_else(|| id.to_string())
    };
    let mut out: IndexSet<ElementId> = IndexSet::new();
    let mut level: Vec<ElementId> = vec![chain_end(root)];
    let mut d = 1.0;
    while d <= depth && !level.is_empty() {
        let mut next: Vec<ElementId> = Vec::new();
        for id in &level {
            for child in drill_children(model, id) {
                let shown = chain_end(&child);
                if d == depth || drill_children(model, &shown).is_empty() {
                    out.insert(shown);
                } else {
                    next.push(shown);
                }
            }
        }
        level = next;
        d += 1.0;
    }
    if out.is_empty() {
        vec![root.to_string()]
    } else {
        out.into_iter().collect()
    }
}
