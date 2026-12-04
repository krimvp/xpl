//! Port of `packages/core/src/prune.ts`.
//!
//! Pruning the symbol index for a bundle (ARCHITECTURE.md section 5, "Bundle payload"). `xpl bundle` writes the
//! index into the page next to the explainer, and left whole it is most of the page: every symbol and every
//! reference of the repository, when the page carries the code of a dozen files. `prune_index` cuts it down to
//! what the viewer can still draw from it.
//!
//! What the viewer derives from the index is small and known (graph.rs, stubs.rs, focus.rs): directories and
//! files from `files`, what a box opens into from the symbols, edges, stubs and ghosts from the references with
//! an end inside a view, and the parent chain of every symbol involved (`repr`, ghost targets and drill-in walk
//! it). So what stays is:
//!
//!   - every file entry: the viewer lists and labels files from them and derives the directories;
//!   - the symbols of the embedded `files` (a box opens into them), the symbols inside a graph view (so does the
//!     box of a file the code of which is not embedded), the symbols the explainer names (an included node, a
//!     group member, an edge end, a tour focus, an anchor), the symbols the kept references start or end in, and
//!     the parents of all of these: a missing parent would lift a method straight to its file;
//!   - the references that can be drawn:
//!       1. those with an end inside a graph view of the explainer (`repr` finds a box that stands for it), of every
//!          kind: the edge-kind toggles and the stub modes only read the same references again. `excludeFiles` does
//!          not spare any: a directory that opens into an excluded file names it again, and the viewer's code for a
//!          stub looks at every reference that crosses the edge of the view;
//!       2. those of a derived edge that the explainer names outside a view (a tour focuses it, a stored edge
//!          overlays it): `code_focus` computes their code from the references when the edge is not on screen;
//!       3. those with an end in an embedded file, so that whatever is added to a view next to embedded code
//!          (a ghost, a directory that opens into files) keeps its edges; `read` references, nearly half of all of
//!          them and rarely wanted, need both ends there (`both_ends`);
//!       4. when the explainer has a graph view, every `implements` and `extends` reference, and the implementations
//!          of each interface method a kept call names: a call through an interface reaches the box of its one
//!          implementation (graph.rs).
//!
//! References that end in something the index cannot resolve are dropped: no view derives anything from them.
//!
//! So whatever the viewer derives for the explainer's own views (nodes, edges with their anchors, stubs, ghosts,
//! code focus, reverse lookup) is identical with the pruned index, under every edge-kind selection and every stub
//! mode, and so is opening or collapsing anything inside them. Adding a ghost that touches embedded code keeps its
//! edges too, except for `read` ones. What is not exact is exploring past that, into files whose code is not
//! embedded: a ghost added there opens into the symbols the kept references end in rather than all of its symbols,
//! and edges between two such ghosts are missing. The tests (`tests/prune.rs`, and the CLI's bundle tests) compare
//! what the full and the pruned index derive.
//!
//! # How the Rust shapes differ (PORTING.md, Decision 22)
//!
//! - **`prune_index` takes the `IndexModel`** (TypeScript also takes a bare index and wraps it) and returns
//!   `Result`: `Err` is the `RangeError` TypeScript throws when a graph view, or a derived edge id the
//!   explainer names, reaches a group whose `parent` chain loops (Decision 9).
//! - **`PruneResult::index` is a `Cow`**: `Borrowed` is "the input itself", when nothing was dropped.
//! - **One [`Representation`] per graph view** answers whether an element lies inside it, where TypeScript
//!   builds one per element it asks about. The answers are the same.
//! - **The strings of the explainer and the ids inside an id are walked from a list**, not by recursion
//!   (Decision 7), so JSON nested ten thousand deep, or an id of ten thousand `ghost:` prefixes, is read
//!   where TypeScript overflows its stack.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use indexmap::IndexSet;
use serde_json::Value;

use crate::anchors::collect_anchors;
use crate::graph::{has_node, Representation};
use crate::ids::{edge_to_ref_kind, element_id_for_symbol_id, parse_id, symbol_id, ParsedId};
use crate::implementations::implementations_of;
use crate::index_model::IndexModel;
use crate::model::ExplainerModel;
use crate::schema::{
    ElementId, Explainer, FilePath, IndexedSymbol, PrunedCounts, Reference, ReferenceKind,
    SymbolId, SymbolIndex, SymbolKind,
};
use crate::util::{arr, str_field};
use crate::Error;

/// Reference kinds that stay only when both of their ends are in embedded files (`PruneOptions::both_ends`).
pub const PRUNE_BOTH_ENDS_KINDS: [ReferenceKind; 1] = [ReferenceKind::Read];

#[derive(Clone, Copy, Debug, Default)]
pub struct PruneOptions<'o> {
    /// The files whose code is embedded: all their symbols stay, and so do the references that touch them (a
    /// reference of a kind in `both_ends`: only those between two of them). Paths that are not in the index are ignored.
    pub files: &'o [FilePath],
    /// The explainer the index is cut for: what its graph views, tours and stored elements can show stays whole (see
    /// the header). Without it only `files` counts, which is enough for a bundle that has no views to draw.
    pub explainer: Option<&'o Explainer>,
    /// Kinds of reference that need both ends in `files` (default `PRUNE_BOTH_ENDS_KINDS`: `read`).
    pub both_ends: Option<&'o [ReferenceKind]>,
}

/// How many entries were kept, and how many the given index had.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PruneCounts {
    pub kept: i64,
    pub total: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PruneResult<'i> {
    /// The pruned index: a new object with `pruned` set to what the full index had (the input is never touched), or
    /// the input itself when nothing was dropped.
    pub index: Cow<'i, SymbolIndex>,
    /// Something was dropped.
    pub pruned: bool,
    /// Symbols kept, and symbols the given index had.
    pub symbols: PruneCounts,
    /// References kept, and references the given index had.
    pub refs: PruneCounts,
}

/// The index cut down for a bundle that embeds the code of `options.files` and draws `options.explainer` (see the
/// header for what is kept and what that guarantees). Entries keep their order; the result is a new object.
/// Pruning an index that is pruned already prunes it further and keeps the counts of the original in `pruned`.
pub fn prune_index<'i>(
    model: &'i IndexModel,
    options: &PruneOptions<'_>,
) -> Result<PruneResult<'i>, Error> {
    let index: &'i SymbolIndex = model.index();
    let whole: HashSet<&str> = options
        .files
        .iter()
        .map(String::as_str)
        .filter(|path| model.has_file(path))
        .collect();
    let both_ends: &[ReferenceKind] = options.both_ends.unwrap_or(&PRUNE_BOTH_ENDS_KINDS);
    let explainer_model = options
        .explainer
        .map(|explainer| ExplainerModel::new(explainer, model));
    let named = match (options.explainer, &explainer_model) {
        (Some(explainer), Some(explainer_model)) => {
            Some(explainer_names(explainer, explainer_model)?)
        }
        _ => None,
    };
    let mut needs = match (&named, &explainer_model) {
        (Some(named), Some(explainer_model)) => Some(ExplainerNeeds::new(named, explainer_model)),
        _ => None,
    };
    let graphs = needs.as_ref().is_some_and(|needs| needs.graphs());

    let all_refs: &'i [Reference] = &index.refs;
    let mut refs: Vec<&'i Reference> = Vec::new();
    for reference in all_refs {
        let (Some(from), Some(to)) = (
            model.file_of_symbol_id(&reference.from),
            model.file_of_symbol_id(&reference.to),
        ) else {
            continue; // dead: derive_graph skips it as well
        };
        let a = whole.contains(from);
        let b = whole.contains(to);
        let keep = (if both_ends.contains(&reference.kind) { a && b } else { a || b })
            // what implements what: `derive_graph` follows a call through an interface to its implementation
            || (graphs && matches!(reference.kind, ReferenceKind::Implements | ReferenceKind::Extends))
            || needs.as_mut().is_some_and(|needs| needs.keeps_ref(reference));
        if keep {
            refs.push(reference);
        }
    }

    let mut keep: HashSet<&'i str> = HashSet::new();
    for symbol in model.symbols() {
        if whole.contains(symbol.file.as_str())
            || needs
                .as_mut()
                .is_some_and(|needs| needs.keeps_symbol(&symbol.id))
        {
            keep.insert(&symbol.id);
        }
    }
    let known = |id: &str| -> Option<&'i str> { model.symbol(id).map(|symbol| symbol.id.as_str()) };
    for id in named.iter().flat_map(|named| &named.symbols) {
        keep.extend(known(id));
    }
    for reference in &refs {
        keep.extend(known(&reference.from));
        keep.extend(known(&reference.to));
        // the implementations of a called interface method decide whether the call reaches one of them
        if graphs
            && reference.kind == ReferenceKind::Call
            && model
                .parent_symbol(&reference.to)
                .is_some_and(|parent| parent.kind == SymbolKind::Interface)
        {
            for implementation in implementations_of(model, &reference.to) {
                keep.extend(known(&implementation.id));
            }
        }
    }
    // The parent chains, from a snapshot: what is added on the way brings its own parents along.
    for id in keep.iter().copied().collect::<Vec<&str>>() {
        let mut parent = model.symbol(id).and_then(|symbol| symbol.parent.as_deref());
        while let Some(at) = parent.filter(|at| !keep.contains(at)) {
            let Some(symbol) = model.symbol(at) else {
                break;
            };
            keep.insert(&symbol.id);
            parent = symbol.parent.as_deref();
        }
    }
    let all_symbols: &'i [IndexedSymbol] = &index.symbols;
    let symbols: Vec<&'i IndexedSymbol> = all_symbols
        .iter()
        .filter(|symbol| keep.contains(symbol.id.as_str()))
        .collect();

    let counts = |kept: usize, total: usize| PruneCounts {
        kept: kept as i64,
        total: total as i64,
    };
    let symbol_counts = counts(symbols.len(), all_symbols.len());
    let ref_counts = counts(refs.len(), all_refs.len());
    if symbols.len() == all_symbols.len() && refs.len() == all_refs.len() {
        return Ok(PruneResult {
            index: Cow::Borrowed(index),
            pruned: false,
            symbols: symbol_counts,
            refs: ref_counts,
        });
    }
    let original = index.pruned.unwrap_or(PrunedCounts {
        files: index.files.len() as i64,
        symbols: all_symbols.len() as i64,
        refs: all_refs.len() as i64,
    });
    // `{ ...index, symbols, refs, pruned: original }`, without a copy of what is dropped
    let pruned = SymbolIndex {
        schema: index.schema.clone(),
        commit: index.commit.clone(),
        tool: index.tool.clone(),
        languages: index.languages.clone(),
        root: index.root.clone(),
        files: index.files.clone(),
        symbols: symbols.into_iter().cloned().collect(),
        refs: refs.into_iter().cloned().collect(),
        providers: index.providers.clone(),
        analysis: index.analysis.clone(),
        resources: index.resources.clone(),
        pruned: Some(original),
    };
    Ok(PruneResult {
        index: Cow::Owned(pruned),
        pruned: true,
        symbols: symbol_counts,
        refs: ref_counts,
    })
}

// ─── What the explainer draws ───────────────────────────────────────────────────────────────────

/// What the explainer names: read once, before anything is asked about a symbol or a reference.
struct ExplainerNames {
    /// The symbols the explainer names (a symbol id may name one the index no longer has).
    symbols: HashSet<SymbolId>,
    /// The `include` of each graph view that has something in it: the ids that are nodes.
    includes: Vec<IndexSet<ElementId>>,
    /// The derived edges the explainer names where nothing draws them.
    edges: Vec<NamedEdge>,
}

struct NamedEdge {
    kind: ReferenceKind,
    from: ElementId,
    to: ElementId,
}

fn explainer_names(
    explainer: &Explainer,
    model: &ExplainerModel<'_>,
) -> Result<ExplainerNames, Error> {
    // Every symbol the explainer names, in an element id (`sym:`, or inside a derived edge, stub or ghost id) or an
    // anchor. Named symbols must exist in the pruned index, or `has_node` would drop them from a view, a tour
    // step's focus, a sequence lifeline...
    let mut symbols: HashSet<SymbolId> = HashSet::new();
    for_each_string(&explainer.0, |text| symbol_ids_in(text, &mut symbols));
    for site in collect_anchors(explainer) {
        if let (Some(file), Some(symbol)) = (
            str_field(site.anchor, "file"),
            str_field(site.anchor, "symbol").filter(|symbol| !symbol.is_empty()),
        ) {
            symbols.insert(symbol_id(file, symbol));
        }
    }

    // References with an end inside a graph view: what `derive_graph` turns into edges (both ends inside) and
    // stubs (one end). It looks at them through `include` alone, so this is exact whatever `edgeKinds`, `stubs`,
    // `hidden` and `excludeFiles` say; the edits the viewer offers (`drill_in`, `collapse`, `expand_stub`) change
    // `include` and are covered where they stay in or next to the embedded files.
    let mut includes: Vec<IndexSet<ElementId>> = Vec::new();
    for view in model.views() {
        if str_field(view, "type") != Some("graph") {
            continue;
        }
        let mut include: IndexSet<ElementId> = IndexSet::new();
        for id in arr(view.get("include")).iter().filter_map(Value::as_str) {
            if has_node(model, id)? {
                include.insert(id.to_string());
            }
        }
        if !include.is_empty() {
            includes.push(include);
        }
    }

    // The derived edges the explainer names where nothing draws them: `code_focus` finds an edge that is not in the
    // view's edge map by scanning the references between the two subtrees (focus.rs, `derived_focus`).
    let mut edges: Vec<NamedEdge> = Vec::new();
    let mut name = |id: Option<&str>| -> Result<(), Error> {
        let Some(ParsedId::DerivedEdge { kind, from, to }) = id.map(parse_id) else {
            return Ok(());
        };
        if let Some(kind) = edge_to_ref_kind(kind) {
            if has_node(model, from)? && has_node(model, to)? {
                edges.push(NamedEdge {
                    kind,
                    from: from.to_string(),
                    to: to.to_string(),
                });
            }
        }
        Ok(())
    };
    for edge in model.stored_edges() {
        name(str_field(edge, "id"))?;
    }
    for tour in model.tours() {
        for step in arr(tour.get("steps")) {
            for id in arr(step.get("focus")) {
                name(id.as_str())?;
            }
        }
    }
    Ok(ExplainerNames {
        symbols,
        includes,
        edges,
    })
}

/// Whether a symbol lies under an element, by symbol id.
type Memo<'i> = HashMap<&'i str, bool>;

/// What the explainer needs of the index: asked for every symbol and every reference.
struct ExplainerNeeds<'n, 'a, 'i> {
    names: &'n ExplainerNames,
    model: &'n ExplainerModel<'a>,
    /// What stands for an element in each view.
    views: Vec<Representation<'n, 'a>>,
    // Most references share their ends: what stands for an element in the views is worked out once.
    inside_memo: HashMap<&'i str, bool>,
    /// Per named edge: whether a symbol lies under its `from`, and under its `to`.
    contains_memo: Vec<(Memo<'i>, Memo<'i>)>,
}

impl<'n, 'a, 'i> ExplainerNeeds<'n, 'a, 'i> {
    fn new(names: &'n ExplainerNames, model: &'n ExplainerModel<'a>) -> ExplainerNeeds<'n, 'a, 'i> {
        ExplainerNeeds {
            names,
            model,
            views: names
                .includes
                .iter()
                .map(|include| Representation::new(model, include))
                .collect(),
            inside_memo: HashMap::new(),
            contains_memo: names
                .edges
                .iter()
                .map(|_| (HashMap::new(), HashMap::new()))
                .collect(),
        }
    }

    /// The explainer has a graph view with something in it.
    fn graphs(&self) -> bool {
        !self.names.includes.is_empty()
    }

    /// `inside(elementIdForSymbolId(id))`: some graph view has a box that stands for the symbol.
    fn inside(&mut self, id: &'i str) -> bool {
        if let Some(known) = self.inside_memo.get(id) {
            return *known;
        }
        let element = element_id_for_symbol_id(id);
        let known = self
            .views
            .iter_mut()
            .any(|view| view.repr_index(&element).is_some());
        self.inside_memo.insert(id, known);
        known
    }

    /// A symbol inside a graph view of the explainer: a box that opens into it.
    fn keeps_symbol(&mut self, id: &'i str) -> bool {
        self.inside(id)
    }

    /// A reference that lies on a graph view of the explainer, or that a derived edge it names is made of.
    fn keeps_ref(&mut self, reference: &'i Reference) -> bool {
        if self.inside(&reference.from) || self.inside(&reference.to) {
            return true;
        }
        let model = self.model;
        let under = |memo: &mut Memo<'i>, container: &str, end: &'i str| -> bool {
            *memo.entry(end).or_insert_with(|| {
                model.subtree_contains(container, &element_id_for_symbol_id(end))
            })
        };
        self.names
            .edges
            .iter()
            .zip(self.contains_memo.iter_mut())
            .any(|(edge, (from, to))| {
                edge.kind == reference.kind
                    && under(from, &edge.from, &reference.from)
                    && under(to, &edge.to, &reference.to)
            })
    }
}

/// The symbol ids inside an element id: a `sym:` id, and the ends of a derived edge, stub or ghost id.
fn symbol_ids_in(id: &str, out: &mut HashSet<SymbolId>) {
    let mut todo: Vec<&str> = vec![id];
    while let Some(id) = todo.pop() {
        match parse_id(id) {
            ParsedId::Symbol { symbol_id, .. } => {
                out.insert(symbol_id.to_string());
            }
            ParsedId::DerivedEdge { from, to, .. } => todo.extend([from, to]),
            ParsedId::Stub { inside, ghost, .. } => todo.extend([inside, ghost]),
            ParsedId::Ghost { target } => todo.push(target),
            _ => {}
        }
    }
}

/// Calls `visit` with every string value of some JSON-shaped data (keys are not visited).
fn for_each_string(map: &crate::util::JsonMap, mut visit: impl FnMut(&str)) {
    let mut todo: Vec<&Value> = map.values().collect();
    while let Some(value) = todo.pop() {
        match value {
            Value::String(text) => visit(text),
            Value::Array(items) => todo.extend(items),
            Value::Object(map) => todo.extend(map.values()),
            _ => {}
        }
    }
}
