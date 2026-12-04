//! Port of `packages/core/src/ids.ts`.
//!
//! Element ids (ARCHITECTURE.md section 4.3): builders, parsers, and the SymbolId <-> ElementId
//! mapping. Pure string logic; nothing in here needs an index, except `normalize_element_id`, the
//! index-aware, loose-input variant used by the CLI.
//!
//!   structural   repo | dir:<path> | file:<path> | sym:<file>#<symbolPath>
//!   stored       grp:<slug> | concept:<slug> | edge:<slug> | view:<slug> | tour:<slug> | frame:<slug>
//!                and sequence steps "<view-slug>:<n>" (e.g. "dispatch:3")
//!   derived      edge:<kind>:<fromId>-><toId>          (never stored under a slug)
//!   render-only  ghost:<id> | stub:<in|out>:<insideId>->ghost:<id>
//!
//! A `sym:` id is split into file and symbol path at the FIRST "#" (file paths containing "#" are not
//! supported by the id syntax; the index-aware helpers try every "#" when the index is at hand).

use std::cmp::Ordering;
use std::sync::LazyLock;

use indexmap::IndexSet;
use regex::Regex;

use crate::index_model::{base_name, name_similarity, IndexModel, SymbolHint};
use crate::schema::{EdgeKind, ElementId, NodeKind, ReferenceKind, SymbolId};
use crate::string_enum;
use crate::util::{cmp, js_trim, json_quote, utf16_len};

pub const REPO_ID: &str = "repo";

/// Edge kinds that static analysis derives from index references (ARCHITECTURE.md section 4.4).
pub const DERIVED_EDGE_KINDS: [EdgeKind; 8] = [
    EdgeKind::Calls,
    EdgeKind::Imports,
    EdgeKind::Extends,
    EdgeKind::Implements,
    EdgeKind::References,
    EdgeKind::Reads,
    EdgeKind::Writes,
    EdgeKind::Requests,
];
/// One of `DERIVED_EDGE_KINDS`. Rust has no type for a subset of an enum's values, so this is the whole enum.
pub type DerivedEdgeKind = EdgeKind;

/// Every `Edge.kind`.
pub const EDGE_KINDS: [EdgeKind; 14] = [
    EdgeKind::Calls,
    EdgeKind::Imports,
    EdgeKind::Extends,
    EdgeKind::Implements,
    EdgeKind::References,
    EdgeKind::Reads,
    EdgeKind::Writes,
    EdgeKind::Requests,
    EdgeKind::Emits,
    EdgeKind::Loads,
    EdgeKind::Discovers,
    EdgeKind::Configures,
    EdgeKind::Overrides,
    EdgeKind::Custom,
];

/// `Reference.kind` -> derived `Edge.kind` (TypeScript's `REF_TO_EDGE_KIND[kind]`).
pub fn ref_to_edge_kind(kind: ReferenceKind) -> DerivedEdgeKind {
    match kind {
        ReferenceKind::Call => EdgeKind::Calls,
        ReferenceKind::Import => EdgeKind::Imports,
        ReferenceKind::Extends => EdgeKind::Extends,
        ReferenceKind::Implements => EdgeKind::Implements,
        ReferenceKind::TypeRef => EdgeKind::References,
        ReferenceKind::Read => EdgeKind::Reads,
        ReferenceKind::Write => EdgeKind::Writes,
        ReferenceKind::Request => EdgeKind::Requests,
    }
}

/// Derived `Edge.kind` -> `Reference.kind` (`emits` and `custom` have no references). TypeScript's
/// `EDGE_TO_REF_KIND[kind]`.
pub fn edge_to_ref_kind(kind: EdgeKind) -> Option<ReferenceKind> {
    match kind {
        EdgeKind::Calls => Some(ReferenceKind::Call),
        EdgeKind::Imports => Some(ReferenceKind::Import),
        EdgeKind::Extends => Some(ReferenceKind::Extends),
        EdgeKind::Implements => Some(ReferenceKind::Implements),
        EdgeKind::References => Some(ReferenceKind::TypeRef),
        EdgeKind::Reads => Some(ReferenceKind::Read),
        EdgeKind::Writes => Some(ReferenceKind::Write),
        EdgeKind::Requests => Some(ReferenceKind::Request),
        _ => None,
    }
}

/// Id prefixes that are never valid view slugs (a step id `file:3` would be ambiguous).
pub const RESERVED_PREFIXES: [&str; 11] = [
    "dir", "file", "sym", "grp", "concept", "edge", "view", "tour", "frame", "ghost", "stub",
];

/// Slugs (the part after `grp:`, `concept:`, `edge:`, `view:`, `tour:`, `frame:`).
///
/// How a JavaScript regular expression is ported: compiled once in a `LazyLock`, with ASCII classes spelled
/// out (JavaScript's `\d` and `\w` are ASCII without the `u` flag; the `regex` crate's are Unicode).
pub static SLUG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("a valid pattern"));
pub fn is_slug(value: &str) -> bool {
    SLUG_RE.is_match(value)
}

static STEP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z0-9][A-Za-z0-9._-]*):([0-9]+)$").expect("a valid pattern")
});

// ─── Symbol ids and module scopes ───────────────────────────────────────────────────────────────

/// `"<file>#<path>"`.
pub fn symbol_id(file: &str, path: &str) -> SymbolId {
    format!("{file}#{path}")
}

/// Module scope id of a file: `"<file>#"` (empty symbol path).
pub fn module_scope_id(file: &str) -> SymbolId {
    format!("{file}#")
}

pub fn is_module_scope_id(id: &str) -> bool {
    id.len() > 1 && id.ends_with('#')
}

/// The two parts of a symbol id: what `splitSymbolId` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SymbolIdParts<'a> {
    pub file: &'a str,
    pub path: &'a str,
}

/// Splits a SymbolId into file and symbol path. Splits at the first "#"; when `has_file` is given,
/// at the first "#" whose prefix is a known file (falling back to the first "#").
pub fn split_symbol_id<'a>(
    id: &'a str,
    has_file: Option<&dyn Fn(&str) -> bool>,
) -> SymbolIdParts<'a> {
    let mut first = None;
    for (at, _) in id.match_indices('#') {
        if first.is_none() {
            first = Some(at);
        }
        if has_file.is_none_or(|has_file| has_file(&id[..at])) {
            return SymbolIdParts {
                file: &id[..at],
                path: &id[at + 1..],
            };
        }
    }
    match first {
        None => SymbolIdParts { file: id, path: "" },
        Some(first) => SymbolIdParts {
            file: &id[..first],
            path: &id[first + 1..],
        },
    }
}

/// `"f#"` -> `file:f` (module scope lifts to its file); `"f#P"` -> `sym:f#P`.
pub fn element_id_for_symbol_id(id: &str) -> ElementId {
    if is_module_scope_id(id) {
        format!("file:{}", &id[..id.len() - 1])
    } else {
        format!("sym:{id}")
    }
}

/// Inverse of `element_id_for_symbol_id` for `sym:` ids (`file:f` maps to its module scope `f#`).
pub fn symbol_id_for_element_id(id: &str) -> Option<SymbolId> {
    if let Some(symbol) = id.strip_prefix("sym:") {
        return Some(symbol.to_string());
    }
    if let Some(file) = id.strip_prefix("file:") {
        return Some(module_scope_id(file));
    }
    None
}

// ─── Builders ───────────────────────────────────────────────────────────────────────────────────

pub fn dir_id(path: &str) -> ElementId {
    format!("dir:{path}")
}
pub fn file_id(path: &str) -> ElementId {
    format!("file:{path}")
}
pub fn sym_id(file: &str, path: &str) -> ElementId {
    format!("sym:{file}#{path}")
}
/// Derived edge: `edge:<kind>:<fromId>-><toId>`.
pub fn derived_edge_id(kind: EdgeKind, from: &str, to: &str) -> ElementId {
    format!("edge:{kind}:{from}->{to}")
}
pub fn view_id(slug: &str) -> String {
    format!("view:{slug}")
}
pub fn tour_id(slug: &str) -> String {
    format!("tour:{slug}")
}
/// Slug of a view id (`view:dispatch` -> `dispatch`; anything else is returned unchanged).
pub fn view_slug(id: &str) -> &str {
    id.strip_prefix("view:").unwrap_or(id)
}
/// Sequence step id: `step_id("view:dispatch", 3)` and `step_id("dispatch", 3)` are `dispatch:3`.
pub fn step_id(view: &str, n: i64) -> String {
    format!("{}:{n}", view_slug(view))
}
/// Render-only ghost box standing for `target` (an element outside the view).
pub fn ghost_id(target: &str) -> ElementId {
    format!("ghost:{target}")
}

string_enum! {
    /// The direction of a stub: into the view or out of it.
    pub enum StubDirection {
        In = "in",
        Out = "out",
    }
}

/// Render-only stub: `stub:<in|out>:<insideId>->ghost:<ghostTarget>`.
pub fn stub_id(direction: StubDirection, inside: &str, ghost_target: &str) -> ElementId {
    format!("stub:{direction}:{inside}->ghost:{ghost_target}")
}

// ─── Parsing ────────────────────────────────────────────────────────────────────────────────────

/// What an id is, with its parts. The parts borrow from the id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParsedId<'a> {
    Repo,
    Dir {
        path: &'a str,
    },
    File {
        path: &'a str,
    },
    Symbol {
        file: &'a str,
        path: &'a str,
        symbol_id: &'a str,
    },
    Group {
        slug: &'a str,
    },
    Concept {
        slug: &'a str,
    },
    /// Stored edge `edge:<slug>`.
    Edge {
        slug: &'a str,
    },
    DerivedEdge {
        kind: DerivedEdgeKind,
        from: &'a str,
        to: &'a str,
    },
    View {
        slug: &'a str,
    },
    Tour {
        slug: &'a str,
    },
    Frame {
        slug: &'a str,
    },
    /// `<view-slug>:<n>`. `n` is a JavaScript number (`Number("3")`): a run of digits too long for an
    /// integer is still a step, with the nearest double.
    Step {
        view: &'a str,
        n: f64,
    },
    /// `ghost:<target>`; `target` is the element the ghost box stands for.
    Ghost {
        target: &'a str,
    },
    Stub {
        direction: StubDirection,
        inside: &'a str,
        ghost: &'a str,
    },
    Unknown,
}

string_enum! {
    /// `ParsedId["type"]`.
    pub enum IdType {
        Repo = "repo",
        Dir = "dir",
        File = "file",
        Symbol = "symbol",
        Group = "group",
        Concept = "concept",
        Edge = "edge",
        DerivedEdge = "derived-edge",
        View = "view",
        Tour = "tour",
        Frame = "frame",
        Step = "step",
        Ghost = "ghost",
        Stub = "stub",
        Unknown = "unknown",
    }
}

impl ParsedId<'_> {
    /// `parsed.type`.
    pub fn id_type(&self) -> IdType {
        match self {
            ParsedId::Repo => IdType::Repo,
            ParsedId::Dir { .. } => IdType::Dir,
            ParsedId::File { .. } => IdType::File,
            ParsedId::Symbol { .. } => IdType::Symbol,
            ParsedId::Group { .. } => IdType::Group,
            ParsedId::Concept { .. } => IdType::Concept,
            ParsedId::Edge { .. } => IdType::Edge,
            ParsedId::DerivedEdge { .. } => IdType::DerivedEdge,
            ParsedId::View { .. } => IdType::View,
            ParsedId::Tour { .. } => IdType::Tour,
            ParsedId::Frame { .. } => IdType::Frame,
            ParsedId::Step { .. } => IdType::Step,
            ParsedId::Ghost { .. } => IdType::Ghost,
            ParsedId::Stub { .. } => IdType::Stub,
            ParsedId::Unknown => IdType::Unknown,
        }
    }
}

/// Types whose ids are boxes in a diagram (`Node` ids).
fn is_node_type(id_type: IdType) -> bool {
    matches!(
        id_type,
        IdType::Repo | IdType::Dir | IdType::File | IdType::Symbol | IdType::Group
    )
}

/// Classifies and splits an id. Unrecognised input is `ParsedId::Unknown`, never an error.
pub fn parse_id(id: &str) -> ParsedId<'_> {
    if id == REPO_ID {
        return ParsedId::Repo;
    }
    let Some(colon) = id.find(':').filter(|colon| *colon > 0) else {
        return ParsedId::Unknown;
    };
    let prefix = &id[..colon];
    let rest = &id[colon + 1..];
    let slugged = |make: fn(&str) -> ParsedId<'_>| {
        if rest.is_empty() {
            ParsedId::Unknown
        } else {
            make(rest)
        }
    };
    match prefix {
        "dir" => slugged(|path| ParsedId::Dir { path }),
        "file" => slugged(|path| ParsedId::File { path }),
        "sym" => match rest.find('#') {
            Some(hash) if hash > 0 && hash != rest.len() - 1 => ParsedId::Symbol {
                file: &rest[..hash],
                path: &rest[hash + 1..],
                symbol_id: rest,
            },
            _ => ParsedId::Unknown,
        },
        "grp" => slugged(|slug| ParsedId::Group { slug }),
        "concept" => slugged(|slug| ParsedId::Concept { slug }),
        "view" => slugged(|slug| ParsedId::View { slug }),
        "tour" => slugged(|slug| ParsedId::Tour { slug }),
        "frame" => slugged(|slug| ParsedId::Frame { slug }),
        "edge" => {
            if rest.is_empty() {
                ParsedId::Unknown
            } else {
                parse_edge_rest(rest)
            }
        }
        "ghost" => slugged(|target| ParsedId::Ghost { target }),
        "stub" => {
            let Some(dir_end) = rest.find(':').filter(|at| *at > 0) else {
                return ParsedId::Unknown;
            };
            let Some(direction) = StubDirection::parse(&rest[..dir_end]) else {
                return ParsedId::Unknown;
            };
            let body = &rest[dir_end + 1..];
            let Some(marker) = body.find("->ghost:").filter(|at| *at > 0) else {
                return ParsedId::Unknown;
            };
            let ghost = &body[marker + "->ghost:".len()..];
            if ghost.is_empty() {
                ParsedId::Unknown
            } else {
                ParsedId::Stub {
                    direction,
                    inside: &body[..marker],
                    ghost,
                }
            }
        }
        _ => {
            let Some(step) = STEP_RE.captures(id) else {
                return ParsedId::Unknown;
            };
            let (Some(view), Some(digits)) = (step.get(1), step.get(2)) else {
                return ParsedId::Unknown;
            };
            if RESERVED_PREFIXES.contains(&view.as_str()) {
                return ParsedId::Unknown;
            }
            ParsedId::Step {
                view: view.as_str(),
                // `Number(digits)`: digits only, so the parse cannot fail
                n: digits.as_str().parse::<f64>().unwrap_or(f64::NAN),
            }
        }
    }
}

fn parse_edge_rest(rest: &str) -> ParsedId<'_> {
    if let Some(colon) = rest.find(':').filter(|colon| *colon > 0) {
        let kind = EdgeKind::parse(&rest[..colon]).filter(|kind| DERIVED_EDGE_KINDS.contains(kind));
        if let Some(kind) = kind {
            let body = &rest[colon + 1..];
            for (at, _) in body.match_indices("->") {
                let from = &body[..at];
                let to = &body[at + 2..];
                if is_node_type(parse_id(from).id_type()) && is_node_type(parse_id(to).id_type()) {
                    return ParsedId::DerivedEdge { kind, from, to };
                }
            }
        }
    }
    ParsedId::Edge { slug: rest }
}

/// `Node.kind` an id implies (`grp:x` -> "group"), or `None` when it is not a node id.
pub fn node_kind_of_id(id: &str) -> Option<NodeKind> {
    match parse_id(id) {
        ParsedId::Repo => Some(NodeKind::Repo),
        ParsedId::Dir { .. } => Some(NodeKind::Dir),
        ParsedId::File { .. } => Some(NodeKind::File),
        ParsedId::Symbol { .. } => Some(NodeKind::Symbol),
        ParsedId::Group { .. } => Some(NodeKind::Group),
        _ => None,
    }
}

// ─── Suggestions ────────────────────────────────────────────────────────────────────────────────

/// The options of `describe_symbol_candidate`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DescribeCandidateOptions<'a> {
    /// Also spell the fields an anchor takes.
    pub anchor: bool,
    /// Appended to the anchor fields (a span, say).
    pub extra: Option<&'a str>,
}

/// How an error offers a symbol: the element id (`sym:src/runner.ts#Runner.dispatch`) and, when the
/// problem is with an anchor, the fields the anchor takes for it (`file: "src/runner.ts", symbol:
/// "Runner.dispatch"`: the symbol there is only the path inside the file, not the id). `extra` is appended
/// to the anchor fields (a span, say).
pub fn describe_symbol_candidate(
    file: &str,
    path: &str,
    opts: DescribeCandidateOptions<'_>,
) -> String {
    let id = format!("sym:{file}#{path}");
    if !opts.anchor {
        return id;
    }
    let fields = format!("file: {}, symbol: {}", json_quote(file), json_quote(path));
    format!("{id} (anchor: {fields}{})", opts.extra.unwrap_or(""))
}

/// How alike two slugs must be for `suggest_ids` to offer one for the other.
const MIN_SLUG_SIMILARITY: f64 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq)]
enum SlugKind {
    Grp,
    Concept,
    Edge,
    View,
    Tour,
    Frame,
    Step,
    /// Text that is not a stored id (no known prefix, or a structural id).
    None,
}

struct SlugParts<'a> {
    kind: SlugKind,
    /// The part after the prefix; for a step the view slug.
    slug: &'a str,
    /// Steps: the number after the colon.
    n: Option<f64>,
}

fn slug_parts(id: &str) -> SlugParts<'_> {
    let of = |kind, slug| SlugParts {
        kind,
        slug,
        n: None,
    };
    match parse_id(id) {
        ParsedId::Group { slug } => of(SlugKind::Grp, slug),
        ParsedId::Concept { slug } => of(SlugKind::Concept, slug),
        ParsedId::Edge { slug } => of(SlugKind::Edge, slug),
        ParsedId::View { slug } => of(SlugKind::View, slug),
        ParsedId::Tour { slug } => of(SlugKind::Tour, slug),
        ParsedId::Frame { slug } => of(SlugKind::Frame, slug),
        ParsedId::Step { view, n } => SlugParts {
            kind: SlugKind::Step,
            slug: view,
            n: Some(n),
        },
        _ => {
            // `group:scheduling` or `scheduling`: no known prefix, so compare what follows the colon (or all of it)
            match id.find(':') {
                None => of(SlugKind::None, id),
                Some(colon) => of(SlugKind::None, &id[colon + 1..]),
            }
        }
    }
}

/// Ids of `known` (stored ids: `grp:`, `concept:`, `edge:`, `view:`, `tour:`, `frame:` and sequence steps)
/// that `wanted` was probably meant to be, best first, at most `limit`:
///
///   - the same kind with a similar slug (`concept:retry` -> `concept:retry-policy`, a typo, a longer name);
///   - the same slug under another kind (`grp:retry-policy` -> `concept:retry-policy`);
///   - text without a prefix (`retry-policy`, `group:scheduling`) -> any kind with that slug;
///   - a step: the step with the same number in a view whose slug is similar (`apply:4` -> `apply-flow:4`).
///
/// Structural ids (`file:`, `dir:`, `sym:`) are the index's business: see `normalize_element_id`.
///
/// TypeScript's default: `limit` 3.
pub fn suggest_ids<S: AsRef<str>>(
    wanted: &str,
    known: impl IntoIterator<Item = S>,
    limit: usize,
) -> Vec<String> {
    let w = slug_parts(wanted);
    let known: Vec<S> = known.into_iter().collect();
    let distinct: IndexSet<&str> = known.iter().map(AsRef::as_ref).collect();
    let mut found: Vec<(&str, f64)> = Vec::new();
    for id in distinct {
        if id == wanted {
            continue;
        }
        let c = slug_parts(id);
        if c.kind == SlugKind::None {
            continue;
        }
        let similarity = name_similarity(w.slug, c.slug);
        let score = if w.kind == SlugKind::Step {
            if c.kind != SlugKind::Step || c.n != w.n || similarity < MIN_SLUG_SIMILARITY {
                continue;
            }
            2.0 + similarity
        } else if w.kind == SlugKind::None {
            if c.kind == SlugKind::Step || similarity < MIN_SLUG_SIMILARITY {
                continue;
            }
            similarity
        } else if c.kind == w.kind {
            if similarity < MIN_SLUG_SIMILARITY {
                continue;
            }
            2.0 + similarity
        } else {
            if c.kind == SlugKind::Step || similarity < 1.0 {
                continue;
            }
            1.0
        };
        found.push((id, score));
    }
    found.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| cmp(a.0, b.0))
    });
    found
        .into_iter()
        .take(limit)
        .map(|(id, _)| id.to_string())
        .collect()
}

/// `dispatch:1, dispatch:2, ...` (at most `max` ids, then how many there are in all).
///
/// TypeScript's default: `max` 8.
pub fn list_ids<S: AsRef<str>>(ids: &[S], max: usize) -> String {
    let join = |ids: &[S]| {
        ids.iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>()
            .join(", ")
    };
    if ids.len() <= max {
        join(ids)
    } else {
        format!("{}, ... ({} in all)", join(&ids[..max]), ids.len())
    }
}

// ─── Loose input (CLI arguments) ────────────────────────────────────────────────────────────────

/// Why `normalize_element_id` could not name an element: the `{ ok: false, ... }` of TypeScript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizeIdError {
    pub error: String,
    /// Nearby element ids worth suggesting, when there are any. `None` where TypeScript leaves the field out.
    pub candidates: Option<Vec<String>>,
}

/// `Ok` is the element id (`{ ok: true, id }` in TypeScript).
pub type NormalizeIdResult = Result<ElementId, NormalizeIdError>;

/// What is known about a symbol that is not in the index (see `SymbolHint`): steers the suggestions.
pub type SymbolHintFn<'a> = &'a dyn Fn(&str, &str) -> Option<SymbolHint>;

#[derive(Clone, Copy, Default)]
pub struct NormalizeIdOptions<'a> {
    /// What is known about a symbol that is not in the index (see `SymbolHint`): steers the suggestions.
    pub symbol_hint: Option<SymbolHintFn<'a>>,
}

/// Turns what a person (or Claude) types into an element id, checking structural ids against the
/// index. Accepts `sym:src/a.ts#A.b`, `file:src/a.ts`, `dir:src`, `repo`, and the loose forms
/// `src/a.ts#A.b`, `src/a.ts`, `src`, `./src/a.ts`, `src/`, `src/a.ts#` (= the file). Ids of stored
/// or render-only elements (`grp:`, `concept:`, `edge:`, steps, ...) pass through unchecked: without
/// an explainer there is nothing to check them against. Unknown files, directories and symbols are
/// errors that carry suggestions (same last path segment in that file, same path in other files).
pub fn normalize_element_id(
    input: &str,
    index: &IndexModel,
    opts: NormalizeIdOptions<'_>,
) -> NormalizeIdResult {
    let raw = js_trim(input).replace('\\', "/");
    if raw.is_empty() {
        return Err(NormalizeIdError {
            error: "empty id".to_string(),
            candidates: None,
        });
    }
    match parse_id(&raw) {
        ParsedId::Repo => return Ok(REPO_ID.to_string()),
        ParsedId::Dir { path } => return normalize_dir(index, path),
        ParsedId::File { path } => return normalize_file(index, path),
        ParsedId::Symbol { symbol_id, .. } => return normalize_symbol(index, symbol_id, opts),
        ParsedId::Unknown => {}
        _ => return Ok(raw),
    }
    if let Some(rest) = raw.strip_prefix("sym:") {
        return normalize_symbol(index, rest, opts);
    }
    if let Some(rest) = raw.strip_prefix("file:") {
        return normalize_file(index, rest);
    }
    if let Some(rest) = raw.strip_prefix("dir:") {
        return normalize_dir(index, rest);
    }
    if raw.contains('#') {
        return normalize_symbol(index, &raw, opts);
    }
    normalize_path(index, &raw)
}

/// `path.replace(/^(\.\/)+/, "")`.
fn strip_dot_slashes(path: &str) -> &str {
    let mut rest = path;
    while let Some(next) = rest.strip_prefix("./") {
        rest = next;
    }
    rest
}

fn clean_path(path: &str) -> &str {
    strip_dot_slashes(path).trim_end_matches('/')
}

fn suggestions(items: &[String]) -> String {
    if items.is_empty() {
        String::new()
    } else {
        format!(" Did you mean: {}?", items.join(", "))
    }
}

fn failed(error: String, candidates: Vec<String>) -> NormalizeIdResult {
    Err(NormalizeIdError {
        error,
        candidates: Some(candidates),
    })
}

fn normalize_file(index: &IndexModel, raw_path: &str) -> NormalizeIdResult {
    let path = clean_path(raw_path);
    if index.has_file(path) {
        return Ok(file_id(path));
    }
    if index.has_directory(path) {
        return failed(
            format!("\"{path}\" is a directory; use dir:{path}"),
            vec![dir_id(path)],
        );
    }
    let candidates: Vec<String> = index
        .suggest_files(path, 5)
        .iter()
        .map(|file| file_id(file))
        .collect();
    failed(
        format!(
            "unknown file \"{path}\" (not in the index).{}",
            suggestions(&candidates)
        ),
        candidates,
    )
}

/// Directories a mistyped path may have meant, best first: the one with that name (`flask` -> `src/flask`, before
/// `examples/flaskr`), then one whose name is nearly it (`tests` -> `test`), then the ones that contain the text.
fn suggest_dirs(index: &IndexModel, path: &str, limit: usize) -> Vec<String> {
    let needle = path.to_lowercase();
    let base = base_name(&needle);
    let mut scored: Vec<(&String, u8)> = Vec::new();
    for dir in index.directories() {
        let lower = dir.to_lowercase();
        let name = base_name(&lower);
        let score = if lower == needle || lower.ends_with(&format!("/{needle}")) {
            4
        } else if name == base {
            3
        } else if lower.contains(&needle) {
            1
        } else if name_similarity(name, base) >= 0.7 {
            2
        } else {
            0
        };
        if score > 0 {
            scored.push((dir, score));
        }
    }
    scored.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(utf16_len(a.0).cmp(&utf16_len(b.0)))
            .then_with(|| cmp(a.0, b.0))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(dir, _)| dir.clone())
        .collect()
}

fn normalize_dir(index: &IndexModel, raw_path: &str) -> NormalizeIdResult {
    let path = clean_path(raw_path);
    if path.is_empty() || path == "." {
        return Ok(REPO_ID.to_string());
    }
    if index.has_directory(path) {
        return Ok(dir_id(path));
    }
    if index.has_file(path) {
        return failed(
            format!("\"{path}\" is a file; use file:{path}"),
            vec![file_id(path)],
        );
    }
    let candidates: Vec<String> = suggest_dirs(index, path, 5)
        .iter()
        .map(|dir| dir_id(dir))
        .collect();
    failed(
        format!(
            "unknown directory \"{path}\" (no indexed file under it).{}",
            suggestions(&candidates)
        ),
        candidates,
    )
}

fn normalize_symbol(
    index: &IndexModel,
    symbol_id_like: &str,
    opts: NormalizeIdOptions<'_>,
) -> NormalizeIdResult {
    let cleaned = strip_dot_slashes(symbol_id_like);
    let has_file = |path: &str| index.has_file(path);
    let SymbolIdParts { file, path } = split_symbol_id(cleaned, Some(&has_file));
    if !index.has_file(file) {
        let candidates: Vec<String> = index
            .suggest_files(file, 5)
            .iter()
            .map(|file| file_id(file))
            .collect();
        return failed(
            format!(
                "unknown file \"{file}\" (not in the index).{}",
                suggestions(&candidates)
            ),
            candidates,
        );
    }
    if path.is_empty() {
        return Ok(file_id(file));
    }
    if index.symbol_at(file, path).is_some() {
        return Ok(sym_id(file, path));
    }
    let hint = opts
        .symbol_hint
        .and_then(|symbol_hint| symbol_hint(file, path))
        .unwrap_or_default();
    let found = index.suggest_symbols(file, path, 5, &hint);
    let candidates: Vec<String> = found
        .iter()
        .map(|sym| {
            describe_symbol_candidate(&sym.file, &sym.path, DescribeCandidateOptions::default())
        })
        .collect();
    let outline = if candidates.is_empty() {
        format!(" List the symbols of the file with `xpl outline --under file:{file}`.")
    } else {
        String::new()
    };
    failed(
        format!(
            "symbol \"{path}\" not found in {file}.{}{outline}",
            suggestions(&candidates)
        ),
        candidates,
    )
}

fn normalize_path(index: &IndexModel, raw: &str) -> NormalizeIdResult {
    let path = clean_path(raw);
    if path.is_empty() || path == "." {
        return Ok(REPO_ID.to_string());
    }
    if index.has_file(path) {
        return Ok(file_id(path));
    }
    if index.has_directory(path) {
        return Ok(dir_id(path));
    }
    let mut candidates: Vec<String> = index
        .suggest_files(path, 3)
        .iter()
        .map(|file| file_id(file))
        .collect();
    candidates.extend(suggest_dirs(index, path, 2).iter().map(|dir| dir_id(dir)));
    failed(
        format!(
            "\"{raw}\" is not a file, directory or symbol in the index.{}",
            suggestions(&candidates)
        ),
        candidates,
    )
}
