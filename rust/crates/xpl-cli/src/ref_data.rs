//! Port of `packages/cli/src/ref-data.ts`.
//!
//! References around a target, as printed by `xpl refs` and `xpl show --refs`.
//!
//! A target's references are the ones that cross its boundary: outgoing = `from` inside the target
//! (the symbol and its descendants, the file, the directory) and `to` outside; incoming the reverse.
//! Every entry carries the site as an anchor span would name it: line offsets relative to the start of
//! the referencing symbol (file line 1 for module scope), so a `call-site` anchor can be written from it.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::{json, Value};
use xpl_core::util::{cmp, JsonMap};
use xpl_core::{
    edge_to_ref_kind, element_id_for_symbol_id, implementations_of, implemented_by, is_test_file,
    overridden_by, overrides_of, parse_id, EdgeKind, IndexModel, IndexedSymbol, ParsedId, Range,
    Reference, ReferenceKind, Resolution, Span, SymbolKind,
};

use crate::errors::{CliError, CliResult};
use crate::format::{lines_text, offset_text};
use crate::target::{resolve_target, subtree_ids, Target};

pub type RefKind = ReferenceKind;

/// `"in" | "out"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefDirection {
    In,
    Out,
}

impl RefDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            RefDirection::In => "in",
            RefDirection::Out => "out",
        }
    }
}

pub const REF_KINDS: [RefKind; 8] = [
    RefKind::Call,
    RefKind::Import,
    RefKind::Extends,
    RefKind::Implements,
    RefKind::TypeRef,
    RefKind::Read,
    RefKind::Write,
    RefKind::Request,
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RefEntry {
    pub kind: RefKind,
    /// The other end as an element id (`sym:...`, or `file:...` for a module scope).
    pub id: String,
    /// The referencing end (`from` of the index reference) as an element id.
    pub from: String,
    pub to: String,
    /// The file the site lies in (the referencing symbol's file).
    pub file: String,
    pub site: Range,
    /// Site lines as offsets from the referencing symbol's first line (module scope: from line 1).
    pub offset: Span,
    pub resolution: Resolution,
}

/// `ImplEntry.kind`.
///
/// `impl`: an interface hop. `override`: a hop through a base class (TS, JS, Python): under a call of a method,
/// the subclass methods that override it (the call may run any of them); for a method's callers, the base
/// method it overrides, with that method's callers below.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ImplKind {
    Impl,
    Override,
}

impl ImplKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ImplKind::Impl => "impl",
            ImplKind::Override => "override",
        }
    }
}

/// A hop through an interface, printed as an `impl` line: in a list of outgoing references, under a call (or
/// type use) of an interface or one of its methods, an implementation of it; in a list of incoming
/// references, the interface member that the subject implements (its own callers follow). `from` is always
/// the implementing symbol and `to` the implemented one, as in an `implements` reference; `id`, `file` and
/// `site` describe the symbol the line shows (`offset` spans all of it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImplEntry {
    pub kind: ImplKind,
    pub id: String,
    pub from: String,
    pub to: String,
    pub file: String,
    pub site: Range,
    pub offset: Span,
    pub resolution: Resolution,
}

/// What a line of the reference tree shows: a reference, or an interface hop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum TreeEntry {
    Ref(RefEntry),
    Impl(ImplEntry),
}

impl TreeEntry {
    /// `entry.kind`, as text.
    pub fn kind(&self) -> &'static str {
        match self {
            TreeEntry::Ref(entry) => entry.kind.as_str(),
            TreeEntry::Impl(entry) => entry.kind.as_str(),
        }
    }

    pub fn id(&self) -> &str {
        match self {
            TreeEntry::Ref(entry) => &entry.id,
            TreeEntry::Impl(entry) => &entry.id,
        }
    }

    pub fn from(&self) -> &str {
        match self {
            TreeEntry::Ref(entry) => &entry.from,
            TreeEntry::Impl(entry) => &entry.from,
        }
    }

    pub fn file(&self) -> &str {
        match self {
            TreeEntry::Ref(entry) => &entry.file,
            TreeEntry::Impl(entry) => &entry.file,
        }
    }

    pub fn site(&self) -> &Range {
        match self {
            TreeEntry::Ref(entry) => &entry.site,
            TreeEntry::Impl(entry) => &entry.site,
        }
    }

    pub fn resolution(&self) -> Resolution {
        match self {
            TreeEntry::Ref(entry) => entry.resolution,
            TreeEntry::Impl(entry) => entry.resolution,
        }
    }

    /// The `impl` or `override` of a hop; `None` for a reference.
    pub fn impl_kind(&self) -> Option<ImplKind> {
        match self {
            TreeEntry::Ref(_) => None,
            TreeEntry::Impl(entry) => Some(entry.kind),
        }
    }
}

/// Reference kinds whose target, when it is an interface (member), is followed to its implementations.
const HOP_KINDS: [RefKind; 4] = [
    RefKind::Call,
    RefKind::TypeRef,
    RefKind::Read,
    RefKind::Write,
];

/// Implementations listed under one interface line; `--limit 0` lists them all.
pub const MAX_IMPLS_PER_HOP: usize = 10;

/// Children listed under one line of a call hierarchy; `--max-children 0` lists them all.
pub const DEFAULT_MAX_CHILDREN: i64 = 15;

/// One member of the `Set<RefKind>` that `parseKinds` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KindMember {
    Kind(RefKind),
    /// A name every JavaScript object has (`constructor`, `toString`): TypeScript looks the value up in an
    /// object literal, finds the inherited member and keeps it as a kind. No reference has that kind.
    Inherited(&'static str),
}

/// What `Object.prototype` gives every object literal.
const INHERITED: [&str; 12] = [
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

/// The `Set<RefKind>` of `--kind`, in the order the kinds were given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefKinds {
    members: Vec<KindMember>,
}

impl RefKinds {
    /// A set of these kinds.
    pub fn of(kinds: impl IntoIterator<Item = RefKind>) -> RefKinds {
        let mut out = RefKinds::default();
        for kind in kinds {
            out.add(KindMember::Kind(kind));
        }
        out
    }

    fn add(&mut self, member: KindMember) {
        if !self.members.contains(&member) {
            self.members.push(member);
        }
    }

    /// `kinds.has(kind)`.
    pub fn has(&self, kind: RefKind) -> bool {
        self.members.contains(&KindMember::Kind(kind))
    }

    /// `[...kinds].join(", ")`.
    pub fn join(&self) -> String {
        let texts: Vec<String> = self
            .members
            .iter()
            .map(|member| match member {
                KindMember::Kind(kind) => kind.to_string(),
                KindMember::Inherited("__proto__") => "[object Object]".to_string(),
                KindMember::Inherited("constructor") => {
                    "function Object() { [native code] }".to_string()
                }
                KindMember::Inherited(name) => format!("function {name}() {{ [native code] }}"),
            })
            .collect();
        texts.join(", ")
    }

    /// `[...kinds]` in a `--json` answer.
    pub fn to_json(&self) -> Value {
        Value::Array(
            self.members
                .iter()
                .map(|member| match member {
                    KindMember::Kind(kind) => json!(kind.as_str()),
                    KindMember::Inherited("__proto__") => json!({}),
                    KindMember::Inherited(_) => Value::Null,
                })
                .collect(),
        )
    }
}

/// Parses `--kind`: reference kinds (`call`) and edge-kind spellings (`calls`) are both accepted.
pub fn parse_kinds(values: &[String]) -> CliResult<Option<RefKinds>> {
    if values.is_empty() {
        return Ok(None);
    }
    let mut out = RefKinds::default();
    for value in values {
        let kind = match RefKind::parse(value) {
            Some(kind) => Some(KindMember::Kind(kind)),
            None => EdgeKind::parse(value)
                .and_then(edge_to_ref_kind)
                .map(KindMember::Kind)
                .or_else(|| {
                    INHERITED
                        .iter()
                        .find(|name| *name == value)
                        .map(|name| KindMember::Inherited(name))
                }),
        };
        let Some(kind) = kind else {
            let expected: Vec<&str> = REF_KINDS.iter().map(|kind| kind.as_str()).collect();
            return Err(CliError::usage(format!(
                "unknown reference kind \"{value}\" (expected: {})",
                expected.join(", ")
            )));
        };
        out.add(kind);
    }
    Ok(Some(out))
}

fn to_entry(model: &IndexModel, reference: &Reference, direction: RefDirection) -> RefEntry {
    let symbol = model.symbol(&reference.from);
    let base = symbol.map_or(1, |symbol| symbol.range.start_line);
    let file = match model.file_of_symbol_id(&reference.from) {
        Some(file) => file.to_string(),
        None => reference
            .from
            .split_once('#')
            .map_or("", |(file, _)| file)
            .to_string(),
    };
    RefEntry {
        kind: reference.kind,
        id: element_id_for_symbol_id(match direction {
            RefDirection::Out => &reference.to,
            RefDirection::In => &reference.from,
        }),
        from: element_id_for_symbol_id(&reference.from),
        to: element_id_for_symbol_id(&reference.to),
        file,
        site: reference.site,
        offset: Span {
            from: (reference.site.start_line - base).max(0),
            to: (reference.site.end_line - base).max(0),
        },
        resolution: reference.resolution,
    }
}

/// Source order: file, then line and column.
fn by_site(a: &RefEntry, b: &RefEntry) -> std::cmp::Ordering {
    cmp(&a.file, &b.file)
        .then(a.site.start_line.cmp(&b.site.start_line))
        .then(
            a.site
                .start_col
                .unwrap_or(0)
                .cmp(&b.site.start_col.unwrap_or(0)),
        )
        .then(a.site.end_line.cmp(&b.site.end_line))
        .then(cmp(a.kind.as_str(), b.kind.as_str()))
        .then(cmp(&a.id, &b.id))
}

pub fn collect_refs(
    model: &IndexModel,
    target: &Target<'_>,
    direction: RefDirection,
    kinds: Option<&RefKinds>,
) -> Vec<RefEntry> {
    let ids = subtree_ids(model, target);
    let inside: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut out: Vec<RefEntry> = Vec::new();
    for id in &ids {
        let refs = match direction {
            RefDirection::Out => model.refs_from(id),
            RefDirection::In => model.refs_to(id),
        };
        for reference in refs.iter() {
            // a call of the target symbol to itself (recursion) is listed; other references inside it are not,
            // the recursion of a function nested in it included
            let recursion = matches!(target, Target::Symbol { symbol_id, .. }
                if reference.from == *symbol_id && reference.to == reference.from);
            let other = match direction {
                RefDirection::Out => &reference.to,
                RefDirection::In => &reference.from,
            };
            if !recursion && inside.contains(other.as_str()) {
                continue;
            }
            if kinds.is_some_and(|kinds| !kinds.has(reference.kind)) {
                continue;
            }
            out.push(to_entry(model, reference, direction));
        }
    }
    out.sort_by(by_site);
    out
}

/// Groups by kind (in `REF_KINDS` order), keeping source order inside each kind.
pub fn group_by_kind(mut entries: Vec<RefEntry>) -> Vec<RefEntry> {
    let order = |kind: RefKind| REF_KINDS.iter().position(|k| *k == kind).unwrap_or(0);
    entries.sort_by_key(|entry| order(entry.kind));
    entries
}

/// `call  sym:src/queue.ts#Queue.requeue  (src/runner.ts:76-78, heuristic)  +34..36`: the line format of
/// ARCHITECTURE.md §5 (`kind  target-id  (site file:line, resolution)`) plus the site's line offsets
/// inside the referencing symbol, which is what a call-site anchor's span uses. `show_from` names that
/// symbol (`... +34..36 in sym:src/runner.ts#Runner.dispatch`); it is needed for outgoing references of
/// a file, directory or class, where the sites lie in different symbols. (For incoming references the
/// printed id is the referencing symbol itself, and for a method's outgoing references it is the subject.)
pub fn ref_line(entry: &TreeEntry, show_from: bool) -> String {
    match entry {
        TreeEntry::Impl(entry) => format!(
            "{}  {}  ({}:{}, {})",
            entry.kind.as_str(),
            entry.id,
            entry.file,
            lines_text(&entry.site),
            entry.resolution
        ),
        TreeEntry::Ref(entry) => ref_entry_line(entry, show_from),
    }
}

/// `refLine` for an entry that is a reference.
pub fn ref_entry_line(entry: &RefEntry, show_from: bool) -> String {
    let from = if show_from {
        format!(" in {}", entry.from)
    } else {
        String::new()
    };
    format!(
        "{}  {}  ({}:{}, {})  {}{from}",
        entry.kind,
        entry.id,
        entry.file,
        lines_text(&entry.site),
        entry.resolution,
        offset_text(&entry.offset)
    )
}

/// Does an outgoing entry of `subject` need its referencing symbol spelled out?
pub fn needs_from(entry: &TreeEntry, direction: RefDirection, subject: &str) -> bool {
    match entry {
        TreeEntry::Ref(entry) => ref_needs_from(entry, direction, subject),
        TreeEntry::Impl(_) => false,
    }
}

/// `needsFrom` for an entry that is a reference.
pub fn ref_needs_from(entry: &RefEntry, direction: RefDirection, subject: &str) -> bool {
    direction == RefDirection::Out && entry.from != subject
}

pub fn count_by_kind(entries: &[RefEntry]) -> String {
    let parts: Vec<String> = REF_KINDS
        .iter()
        .filter_map(|kind| {
            let count = entries.iter().filter(|entry| entry.kind == *kind).count();
            (count > 0).then(|| format!("{kind} {count}"))
        })
        .collect();
    parts.join(", ")
}

/// The incoming references of the interface members a symbol implements: in Go almost every call of a method
/// goes through an interface, so these are its callers (`show --refs`; `refs --in` lists them as `impl` hops).
pub fn via_interface_refs(model: &IndexModel, target: &Target<'_>) -> CliResult<Vec<RefEntry>> {
    let Target::Symbol { symbol_id, .. } = target else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for implemented in implemented_by(model, symbol_id) {
        if model.symbol(&implemented.id).is_some() {
            let target = resolve_target(model, &element_id_for_symbol_id(&implemented.id))?;
            out.extend(collect_refs(model, &target, RefDirection::In, None));
        }
    }
    Ok(out)
}

// ─── Call hierarchy ─────────────────────────────────────────────────────────────────────────────

/// `RefNode.note`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefNote {
    Seen,
    Cycle,
}

impl RefNote {
    pub fn as_str(self) -> &'static str {
        match self {
            RefNote::Seen => "seen",
            RefNote::Cycle => "cycle",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefNode {
    pub entry: TreeEntry,
    /// `seen`: expanded above, as far down as this line would be; `cycle`: an ancestor of this line.
    pub note: Option<RefNote>,
    pub children: Option<Vec<RefNode>>,
    /// Implementations under this line that were cut (`MAX_IMPLS_PER_HOP`). 0: none (absent in TypeScript).
    pub more_impls: usize,
    /// References under this line that were left out (`max_children`). 0: none (absent in TypeScript).
    pub more_children: usize,
}

impl RefNode {
    fn new(entry: TreeEntry) -> RefNode {
        RefNode {
            entry,
            note: None,
            children: None,
            more_impls: 0,
            more_children: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefTree {
    pub nodes: Vec<RefNode>,
    /// Number of references of the subject itself (the first level), before any limit.
    pub total: usize,
    /// Lines were dropped because of the limit.
    pub truncated: bool,
    /// First-level `impl` lines (incoming: the interface members the subject implements).
    pub hops: usize,
    /// Implementations that were left out because they sit in test files (`--tests` shows them).
    pub hidden_tests: usize,
    /// The same for overrides (subclass methods in test files).
    pub hidden_test_overrides: usize,
    /// First-level references left out because of `max_children` (only for a hierarchy: `depth` 2 or more).
    pub more: usize,
}

fn symbol_of<'a>(model: &'a IndexModel, element_id: &str) -> Option<&'a IndexedSymbol> {
    match parse_id(element_id) {
        ParsedId::Symbol { symbol_id, .. } => model.symbol(symbol_id),
        _ => None,
    }
}

/// The `impl` line for a hop: `direction` says which of the two symbols the line shows.
fn impl_entry(
    direction: RefDirection,
    implementer: &IndexedSymbol,
    implemented: &IndexedSymbol,
    resolution: Resolution,
    kind: ImplKind,
) -> ImplEntry {
    let shown = match direction {
        RefDirection::Out => implementer,
        RefDirection::In => implemented,
    };
    ImplEntry {
        kind,
        id: format!("sym:{}", shown.id),
        from: format!("sym:{}", implementer.id),
        to: format!("sym:{}", implemented.id),
        file: shown.file.clone(),
        site: Range {
            start_line: shown.range.start_line,
            start_col: None,
            end_line: shown.range.end_line,
            end_col: None,
        },
        offset: Span {
            from: 0,
            to: shown.range.end_line - shown.range.start_line,
        },
        resolution,
    }
}

/// The fourth argument of `buildRefTree`.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefTreeOptions<'a> {
    pub depth: i64,
    pub kinds: Option<&'a RefKinds>,
    pub limit: i64,
    pub tests: bool,
    /// 0 or `None`: no cap.
    pub max_children: Option<i64>,
}

/// What the closures of `buildRefTree` share.
struct RefTreeBuilder<'a, 'o> {
    model: &'a IndexModel,
    direction: RefDirection,
    opts: RefTreeOptions<'o>,
    /// `Infinity` is `i64::MAX`.
    budget: i64,
    truncated: bool,
    /// Element id -> the depth it was expanded to (levels below it that were listed).
    expanded: HashMap<String, i64>,
    /// Elements expanded above with nothing below them: a repeat of one has no subtree that was printed above.
    leaves: HashSet<String>,
    path: HashSet<String>,
    hopped: HashSet<String>,
    hidden_tests: usize,
    hidden_test_overrides: usize,
    /// `Infinity` is `usize::MAX`.
    cap: usize,
    total: usize,
    hops: usize,
    root_more: usize,
}

struct Expanded {
    nodes: Vec<RefNode>,
    more: usize,
}

impl<'a> RefTreeBuilder<'a, '_> {
    /// Expands `id` (an element id) below a node, once per element (and depth).
    fn expand_id(&mut self, node: &mut RefNode, id: &str, depth: i64) {
        if self.path.contains(id) {
            node.note = Some(RefNote::Cycle);
        } else if self.leaves.contains(id) {
        } else if self.expanded.get(id).copied().unwrap_or(0) >= depth {
            node.note = Some(RefNote::Seen);
        } else {
            self.expanded.insert(id.to_string(), depth);
            self.path.insert(id.to_string());
            // an endpoint that is not in the index (stale ids): leave it unexpanded
            if let Ok(target) = resolve_target(self.model, id) {
                let found = self.expand(&target, depth, false, false);
                if found.more > 0 {
                    node.more_children = found.more;
                } else if found.nodes.is_empty() {
                    self.leaves.insert(id.to_string());
                }
                node.children = Some(found.nodes);
            }
            self.path.remove(id);
        }
    }

    /// Outgoing: the implementations of the interface (member) an entry points at, as children of its node.
    fn add_implementations(&mut self, node: &mut RefNode, depth: i64) {
        let model = self.model;
        let Some(shown) = symbol_of(model, node.entry.id()) else {
            return;
        };
        let mut impls: Vec<(String, Resolution, ImplKind)> = implementations_of(model, &shown.id)
            .into_iter()
            .map(|i| (i.id, i.resolution, ImplKind::Impl))
            .collect();
        if node.entry.kind() == "call" {
            impls.extend(
                overrides_of(model, &shown.id)
                    .into_iter()
                    .map(|i| (i.id, i.resolution, ImplKind::Override)),
            );
        }
        if impls.is_empty() {
            return;
        }
        if self.hopped.contains(node.entry.id()) {
            node.note.get_or_insert(RefNote::Seen);
            return;
        }
        self.hopped.insert(node.entry.id().to_string());
        // Test doubles are noise for production code that calls the interface, and the point when a test does.
        let show_tests = self.opts.tests
            || (node.entry.impl_kind().is_none() && is_test_file(node.entry.file()));
        let mut visible: Vec<(&IndexedSymbol, Resolution, ImplKind)> = Vec::new();
        for (id, resolution, kind) in &impls {
            let Some(symbol) = model.symbol(id) else {
                continue;
            };
            if !show_tests && is_test_file(&symbol.file) {
                if *kind == ImplKind::Override {
                    self.hidden_test_overrides += 1;
                } else {
                    self.hidden_tests += 1;
                }
                continue;
            }
            visible.push((symbol, *resolution, *kind));
        }
        let listed = if self.opts.limit > 0 {
            &visible[..visible.len().min(MAX_IMPLS_PER_HOP)]
        } else {
            &visible[..]
        };
        if listed.len() < visible.len() {
            node.more_impls = visible.len() - listed.len();
        }
        for (symbol, resolution, kind) in listed {
            if self.budget <= 0 {
                self.truncated = true;
                break;
            }
            self.budget -= 1;
            let entry = impl_entry(RefDirection::Out, symbol, shown, *resolution, *kind);
            let id = entry.id.clone();
            let mut child = RefNode::new(TreeEntry::Impl(entry));
            if depth > 1 {
                self.expand_id(&mut child, &id, depth - 1);
            }
            node.children.get_or_insert_with(Vec::new).push(child);
        }
    }

    /// Incoming: the interface members `current` implements, each with the callers of that member below.
    fn interface_hops(&mut self, current: &Target<'a>, depth: i64) -> Vec<RefNode> {
        let model = self.model;
        // members only: the callers of the interface method are what the reader is after
        let (symbol_id, symbol) = match current {
            Target::Symbol {
                symbol_id, symbol, ..
            } if matches!(symbol.kind, SymbolKind::Method | SymbolKind::Variable) => {
                (symbol_id, *symbol)
            }
            _ => return Vec::new(),
        };
        let mut out: Vec<RefNode> = Vec::new();
        let hops = implemented_by(model, symbol_id)
            .into_iter()
            .map(|i| (i, ImplKind::Impl))
            .chain(
                overridden_by(model, symbol_id)
                    .into_iter()
                    .map(|i| (i, ImplKind::Override)),
            );
        for (hop, kind) in hops {
            let Some(implemented) = model.symbol(&hop.id) else {
                continue;
            };
            if self.budget <= 0 {
                self.truncated = true;
                break;
            }
            self.budget -= 1;
            let entry = impl_entry(RefDirection::In, symbol, implemented, hop.resolution, kind);
            let id = entry.id.clone();
            let mut node = RefNode::new(TreeEntry::Impl(entry));
            if self.hopped.contains(&id) {
                node.note = Some(RefNote::Seen);
            } else if self.path.contains(&id) {
                node.note = Some(RefNote::Cycle);
            } else {
                self.hopped.insert(id.clone());
                self.path.insert(id.clone());
                // TypeScript lets a failure of `resolveTarget` through; the id is of a symbol of the index
                if let Ok(target) = resolve_target(model, &id) {
                    let found = self.expand(&target, depth, true, false);
                    if found.more > 0 {
                        node.more_children = found.more;
                    }
                    node.children = Some(found.nodes);
                }
                self.path.remove(&id);
            }
            out.push(node);
        }
        out
    }

    /// `is_root`: TypeScript's `current === target`.
    fn expand(
        &mut self,
        current: &Target<'a>,
        depth: i64,
        via_interface: bool,
        is_root: bool,
    ) -> Expanded {
        let mut nodes: Vec<RefNode> = Vec::new();
        // The other implementers are siblings, not callers: leave them out of a hop's callers (unless asked for).
        let hop_kinds;
        let kinds = match self.opts.kinds {
            Some(kinds) => Some(kinds),
            None if via_interface => {
                hop_kinds = RefKinds::of(
                    REF_KINDS
                        .into_iter()
                        .filter(|kind| *kind != RefKind::Implements),
                );
                Some(&hop_kinds)
            }
            None => None,
        };
        let entries = collect_refs(self.model, current, self.direction, kinds);
        let count = entries.len();
        if is_root {
            self.total = count;
        }
        // a flat list is the whole answer (`total` says how long it is); in a hierarchy every level is capped
        let limit_here = if is_root && self.opts.depth <= 1 {
            usize::MAX
        } else {
            self.cap
        };
        let mut more = 0;
        for entry in entries {
            if nodes.len() >= limit_here {
                more = count - nodes.len();
                break;
            }
            if self.budget <= 0 {
                self.truncated = true;
                break;
            }
            self.budget -= 1;
            let id = entry.id.clone();
            let hop = HOP_KINDS.contains(&entry.kind);
            let mut node = RefNode::new(TreeEntry::Ref(entry));
            if depth > 1 {
                self.expand_id(&mut node, &id, depth - 1);
            }
            if self.direction == RefDirection::Out && hop {
                self.add_implementations(&mut node, depth);
            }
            nodes.push(node);
        }
        if is_root {
            self.root_more = more;
        }
        if self.direction == RefDirection::In {
            let found = self.interface_hops(current, depth);
            if is_root {
                self.hops = found.len();
            }
            nodes.extend(found);
        }
        Expanded { nodes, more }
    }
}

/// The reference tree of `target` to `depth` levels: each entry's other end is expanded in turn
/// (its own outgoing or incoming references), once per element. `limit` caps the number of entries.
///
/// Interfaces are transparent (`impl` lines, see `ImplEntry`). An outgoing reference to an interface or one
/// of its members gets its implementations listed under it (test doubles are left out unless `opts.tests`,
/// or the reference itself lies in a test file); with `depth > 1` they are expanded in place of the
/// declaration, which has no body of its own. For incoming references, a method that implements an
/// interface method gets that method as a first-level `impl` line, with the callers of the interface method
/// below it. Hops cost no depth.
///
/// A subtree is printed once: an element expanded above is not expanded again (its later lines are marked
/// `seen`, unless nothing was listed below it above), unless the earlier expansion went less deep than this one
/// would (it was met on the last levels first), and then the deeper one is printed too. `max_children` (0 or absent: no cap) lists at most that many
/// references under a line, the rest are counted (`more_children`); the subject's own list is capped only for a
/// hierarchy (`depth` 2 or more), a flat list is cut by `limit` alone.
pub fn build_ref_tree<'a>(
    model: &'a IndexModel,
    target: &Target<'a>,
    direction: RefDirection,
    opts: RefTreeOptions<'_>,
) -> RefTree {
    let mut builder = RefTreeBuilder {
        model,
        direction,
        opts,
        budget: if opts.limit > 0 { opts.limit } else { i64::MAX },
        truncated: false,
        expanded: HashMap::from([(target.id().to_string(), opts.depth)]),
        leaves: HashSet::new(),
        path: HashSet::from([target.id().to_string()]),
        hopped: HashSet::new(),
        hidden_tests: 0,
        hidden_test_overrides: 0,
        cap: match opts.max_children {
            Some(max_children) if max_children > 0 => max_children as usize,
            _ => usize::MAX,
        },
        total: 0,
        hops: 0,
        root_more: 0,
    };
    let Expanded { nodes, .. } = builder.expand(target, opts.depth, false, true);
    RefTree {
        nodes,
        total: builder.total,
        truncated: builder.truncated,
        hops: builder.hops,
        hidden_tests: builder.hidden_tests,
        hidden_test_overrides: builder.hidden_test_overrides,
        more: builder.root_more,
    }
}

/// `more`: references that a `max_children` cap left out of this list. `out`: the lines so far, appended to.
pub fn render_ref_tree(
    nodes: &[RefNode],
    direction: RefDirection,
    subject: &str,
    indent: usize,
    more: usize,
    out: &mut Vec<String>,
) {
    for node in nodes {
        let note = match node.note {
            Some(RefNote::Seen) => "  (expanded above)",
            Some(RefNote::Cycle) => "  (cycle)",
            None => "",
        };
        let hop = match (direction, node.entry.impl_kind()) {
            (RefDirection::In, Some(ImplKind::Impl)) => {
                "  [the interface member it implements; its callers follow]"
            }
            (RefDirection::In, Some(ImplKind::Override)) => {
                "  [the base method it overrides; its callers may run this one]"
            }
            _ => "",
        };
        let line = ref_line(&node.entry, needs_from(&node.entry, direction, subject));
        out.push(format!("{}{line}{hop}{note}", "  ".repeat(indent)));
        if let Some(children) = &node.children {
            render_ref_tree(
                children,
                direction,
                node.entry.id(),
                indent + 1,
                node.more_children,
                out,
            );
        } else if node.more_children > 0 {
            out.push(more_children_line(node.more_children, indent + 1));
        }
        if node.more_impls > 0 {
            out.push(format!(
                "{}... {} more implementations (--limit 0 lists them all)",
                "  ".repeat(indent + 1),
                node.more_impls
            ));
        }
    }
    if more > 0 {
        out.push(more_children_line(more, indent));
    }
}

/// `... +5 more (--max-children 0 lists all)`: what a capped list left out.
pub fn more_children_line(count: usize, indent: usize) -> String {
    format!(
        "{}... +{count} more (--max-children 0 lists all)",
        "  ".repeat(indent)
    )
}

/// JSON form of a tree: entries with their children.
pub fn ref_tree_json(nodes: &[RefNode]) -> Vec<Value> {
    nodes
        .iter()
        .map(|node| {
            let mut out = match serde_json::to_value(&node.entry) {
                Ok(Value::Object(entry)) => entry,
                _ => JsonMap::new(),
            };
            if let Some(note) = node.note {
                out.insert("note".to_string(), json!(note.as_str()));
            }
            if node.more_impls > 0 {
                out.insert("moreImpls".to_string(), json!(node.more_impls));
            }
            if node.more_children > 0 {
                out.insert("moreChildren".to_string(), json!(node.more_children));
            }
            if let Some(children) = &node.children {
                out.insert(
                    "children".to_string(),
                    Value::Array(ref_tree_json(children)),
                );
            }
            Value::Object(out)
        })
        .collect()
}
