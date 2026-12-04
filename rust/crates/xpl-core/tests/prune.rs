//! Port of `packages/core/test/prune.test.ts`, one test per `it(...)` with the same literals, with the two
//! modules it reads: `prune-equivalence.ts` (`same_viewer`: everything the viewer derives is the same with the
//! full and with the pruned index) and `prune-repo.ts` (`synthetic_repo`: a larger repository with an
//! explainer, made from a seeded generator that draws the same numbers as TypeScript's).
//!
//! The last test compares with TypeScript itself: the synthetic repository and what `pruneIndex` keeps of it
//! (`synthetic` in `tests/golden/focus.cases.json`). `tests/focus_golden.rs` compares `prune_index` on the
//! committed explainers.
//!
//! Differences in the shape of the API: `prune_index` takes an `IndexModel` only (TypeScript also takes a bare
//! index), so "takes an IndexModel as well" compares two calls on models; "returns the index itself" is
//! `Cow::Borrowed` of the same object; the checker returns `Err` where TypeScript's `expect` throws.

mod common;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use common::{
    anchor, concept, edge_json, explainer_with, file, group_json, jobrunner, make_world, reference,
    stored, sym, view_json, RefDecl, SymbolDecl, World, WorldDecl,
};
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Value};
use xpl_core::util::{arr, cmp, set_field, str_field};
use xpl_core::{
    build_reverse_index, code_focus, collapse, collect_anchors, derive_graph, derived_edge_anchors,
    derived_edge_map, drill_in, element_id_for_symbol_id, expand_stub, parse_id, prune_index,
    ref_to_edge_kind, view_candidates, AnchorRole, DeriveOptions, DerivedGraph, EdgeKind,
    Explainer, ExplainerModel, FileLanguage, FocusOptions, IndexModel, ParsedId, PruneOptions,
    PruneResult, Range, ReferenceKind, Representation, Resolution, Stub, StubDirection,
    SymbolIndex, SymbolKind, DERIVED_EDGE_KINDS,
};

// ─── prune-equivalence.ts ───────────────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
struct Stats {
    /// `derive_graph` results compared (every variant of every graph view, and every edit).
    graphs: usize,
    /// What those graphs hold, added up: boxes, edges, stubs, ghosts.
    nodes: usize,
    edges: usize,
    stubs: usize,
    ghosts: usize,
    /// `code_focus` results compared, and the ranges they held.
    focus: usize,
    ranges: usize,
    /// Stubs whose code (what a click on the dashed edge shows) was compared.
    stub_code: usize,
    /// Reverse-index lookups compared.
    lookups: usize,
    /// Drill-ins, collapses and ghost expansions compared.
    edits: usize,
}

/// Edge kinds of the viewer's toggles, minus `reads`, which the pruning keeps only where a view draws it.
fn expansion_kinds() -> Vec<EdgeKind> {
    DERIVED_EDGE_KINDS
        .iter()
        .copied()
        .filter(|kind| *kind != EdgeKind::Reads)
        .collect()
}

fn stub_policies() -> [Option<Value>; 4] {
    [
        None,
        Some(json!({ "mode": "all" })),
        Some(json!({ "mode": "none" })),
        Some(json!({ "mode": "top", "max": 2 })),
    ]
}

/// The view as stored, then with each edge kind alone and all of them, each with every stub policy.
fn variants(view: &Value) -> Vec<(String, Value, bool)> {
    let mut kinds: Vec<Option<Vec<EdgeKind>>> = vec![None];
    kinds.extend(DERIVED_EDGE_KINDS.iter().map(|kind| Some(vec![*kind])));
    kinds.push(Some(DERIVED_EDGE_KINDS.to_vec()));
    let id = str_field(view, "id").unwrap_or_default();
    let mut out = Vec::new();
    for edge_kinds in &kinds {
        for stubs in stub_policies() {
            let mut copy = view.clone();
            let object = copy.as_object_mut().expect("a view is an object");
            if let Some(edge_kinds) = edge_kinds {
                let names: Vec<&str> = edge_kinds.iter().map(|kind| kind.as_str()).collect();
                set_field(object, "edgeKinds", json!(names));
            }
            if let Some(stubs) = &stubs {
                set_field(object, "stubs", stubs.clone());
            }
            let label = format!(
                "{id} [kinds {}, stubs {}]",
                edge_kinds
                    .as_ref()
                    .map_or("as stored".to_string(), |kinds| kinds
                        .iter()
                        .map(|kind| kind.as_str())
                        .collect::<Vec<_>>()
                        .join("+")),
                stubs
                    .as_ref()
                    .map_or("as stored".to_string(), Value::to_string)
            );
            let as_stored = edge_kinds.is_none() && stubs.is_none();
            out.push((label, copy, as_stored));
        }
    }
    out
}

/// Every element id an explainer names or a view draws.
fn element_ids(explainer: &Explainer, graphs: &[&DerivedGraph<'_>]) -> Vec<String> {
    let mut ids: IndexSet<String> = IndexSet::new();
    let mut add = |id: &Value| {
        if let Some(id) = id.as_str() {
            ids.insert(id.to_string());
        }
    };
    for node in arr(explainer.get("nodes")) {
        add(&node["id"]);
    }
    for edge in arr(explainer.get("edges")) {
        add(&edge["id"]);
    }
    for concept in arr(explainer.get("concepts")) {
        add(&concept["id"]);
        arr(concept.get("related")).iter().for_each(&mut add);
    }
    for view in arr(explainer.get("views")) {
        if str_field(view, "type") == Some("graph") {
            arr(view.get("include")).iter().for_each(&mut add);
        } else {
            arr(view.get("participants")).iter().for_each(&mut add);
            for step in arr(view.get("steps")) {
                add(&step["id"]);
            }
        }
    }
    for tour in arr(explainer.get("tours")) {
        for step in arr(tour.get("steps")) {
            arr(step.get("focus")).iter().for_each(&mut add);
        }
    }
    for graph in graphs {
        for node in &graph.nodes {
            ids.insert(node.id.clone());
        }
        for edge in &graph.edges {
            ids.insert(edge.id.clone());
        }
    }
    let mut out: Vec<String> = ids.into_iter().collect();
    out.sort_by(|a, b| cmp(a, b));
    out
}

/// A place in the code: what a stub shows.
#[derive(Debug, PartialEq)]
struct CodePiece {
    file: String,
    range: Option<Range>,
    role: Option<AnchorRole>,
}

/// Stubs of a variant whose code is compared: enough to cover every direction and kind, and quick.
const MAX_STUB_CODE: usize = 6;

/// The code behind a stub as the viewer works it out when the dashed edge is selected (`stubFocus` in the
/// viewer's derive.ts, which this follows): the sites of the references that cross the edge of the view there,
/// with what they lead to, and the anchors of the stored edges that leave the view there. It reads every
/// reference of the index that the stub's kinds allow, and does not care about `excludeFiles` or `hidden`.
fn stub_code(stub: &Stub, view: &Value, model: &ExplainerModel<'_>) -> Vec<CodePiece> {
    let include: IndexSet<String> = arr(view.get("include"))
        .iter()
        .filter_map(Value::as_str)
        .filter(|id| model.has_node(id))
        .map(str::to_string)
        .collect();
    let mut representation = Representation::new(model, &include);
    let mut crosses = |from: &str, to: &str| -> bool {
        let (inside, outside) = match stub.direction {
            StubDirection::Out => (from, to),
            StubDirection::In => (to, from),
        };
        representation.repr(inside) == Some(stub.inside.as_str())
            && representation.repr(outside).is_none()
            && stub
                .targets
                .iter()
                .any(|target| model.subtree_contains(&target.target, outside))
    };
    let refs: Vec<&xpl_core::Reference> = model
        .index
        .refs()
        .iter()
        .filter(|r| {
            stub.kinds.contains(&ref_to_edge_kind(r.kind))
                && crosses(
                    &element_id_for_symbol_id(&r.from),
                    &element_id_for_symbol_id(&r.to),
                )
        })
        .collect();
    let mut pieces: Vec<CodePiece> = derived_edge_anchors(&refs, model.index)
        .into_iter()
        .map(|anchor| CodePiece {
            file: anchor.file,
            range: anchor.resolved.map(|resolved| resolved.range),
            role: Some(anchor.role),
        })
        .collect();
    for edge in model.stored_edges() {
        let kind = str_field(edge, "kind").and_then(EdgeKind::parse);
        let (Some(from), Some(to)) = (str_field(edge, "from"), str_field(edge, "to")) else {
            continue;
        };
        if kind.is_some_and(|kind| stub.kinds.contains(&kind)) && crosses(from, to) {
            let id = str_field(edge, "id").unwrap_or_default();
            for focus in code_focus(&[id], model, &FocusOptions::default()).unwrap() {
                pieces.push(CodePiece {
                    file: focus.file,
                    range: Some(focus.range),
                    role: focus.role,
                });
            }
        }
    }
    pieces
}

/// True when the code of this element is embedded: a file, a symbol's file, every file under a directory.
fn embedded_target(id: &str, model: &ExplainerModel<'_>, embedded: &HashSet<&str>) -> bool {
    match parse_id(id) {
        ParsedId::File { path } => embedded.contains(path),
        ParsedId::Symbol { file, .. } => embedded.contains(file),
        ParsedId::Dir { path } => {
            let files = model.index.files_under(path);
            !files.is_empty() && files.iter().all(|file| embedded.contains(file.as_str()))
        }
        _ => false,
    }
}

/// `expect(actual, label).toEqual(expected)` as an `Err` with the label.
fn check<T: PartialEq + std::fmt::Debug>(
    actual: T,
    expected: T,
    label: &str,
) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "{label}\n   pruned: {actual:?}\n   full:   {expected:?}"
        ))
    }
}

/// TypeScript's `expectSameViewer`: `Err` names the first thing that differs.
fn same_viewer(
    full: &SymbolIndex,
    pruned: &SymbolIndex,
    explainer: &Explainer,
    embedded: &[String],
) -> Result<Stats, String> {
    let index_a = IndexModel::new(full.clone());
    let index_b = IndexModel::new(pruned.clone());
    let a = ExplainerModel::new(explainer, &index_a);
    let b = ExplainerModel::new(explainer, &index_b);
    let embedded: HashSet<&str> = embedded.iter().map(String::as_str).collect();
    let mut stats = Stats::default();

    // The tree the viewer lists and labels files from.
    check(&index_b.index().files, &index_a.index().files, "files")?;
    check(index_b.directories(), index_a.directories(), "directories")?;

    fn derive<'e>(view: &Value, model: &ExplainerModel<'e>) -> Result<DerivedGraph<'e>, String> {
        derive_graph(view, model, &DeriveOptions::default()).map_err(|error| error.message)
    }
    /// `deriveGraph` of a view with both indexes; returns the full index's graph.
    fn same<'e>(
        label: &str,
        view: &Value,
        kinds: Option<&[EdgeKind]>,
        a: &ExplainerModel<'e>,
        b: &ExplainerModel<'e>,
        stats: &mut Stats,
    ) -> Result<DerivedGraph<'e>, String> {
        let opts = DeriveOptions {
            edge_kinds: kinds,
            text: None,
        };
        let expected = derive_graph(view, a, &opts).map_err(|error| error.message)?;
        let actual = derive_graph(view, b, &opts).map_err(|error| error.message)?;
        check(&actual, &expected, label)?;
        stats.graphs += 1;
        stats.nodes += expected.nodes.len();
        stats.edges += expected.edges.len();
        stats.stubs += expected.stubs.len();
        stats.ghosts += expected.ghosts.len();
        Ok(expected)
    }

    // The graph views, in every variant.
    let graph_views: Vec<&Value> = a
        .views()
        .iter()
        .copied()
        .filter(|view| str_field(view, "type") == Some("graph"))
        .collect();
    let mut stored_graphs: HashMap<String, DerivedGraph<'_>> = HashMap::new();
    for view in &graph_views {
        for (label, variant, as_stored) in variants(view) {
            let graph = same(&label, &variant, None, &a, &b, &mut stats)?;
            for stub in graph.stubs.iter().take(MAX_STUB_CODE) {
                check(
                    stub_code(stub, &variant, &b),
                    stub_code(stub, &variant, &a),
                    &format!("code of {} in {label}", stub.id),
                )?;
                stats.stub_code += 1;
            }
            if as_stored {
                stored_graphs.insert(str_field(view, "id").unwrap_or_default().to_string(), graph);
            }
        }
    }

    // Editing the views: what a node opens into, and what is left when it is collapsed.
    let expansion = expansion_kinds();
    for view in &graph_views {
        let id = str_field(view, "id").unwrap_or_default();
        let graph = &stored_graphs[id];
        for node in &graph.nodes {
            let opened = drill_in(view, &node.id, &a);
            check(
                &drill_in(view, &node.id, &b),
                &opened,
                &format!("{id}: what {} opens into", node.id),
            )?;
            same(
                &format!("{id}: open {}", node.id),
                &opened,
                None,
                &a,
                &b,
                &mut stats,
            )?;
            let collapsed = collapse(view, &node.id, &a);
            same(
                &format!("{id}: collapse {}", node.id),
                &collapsed,
                None,
                &a,
                &b,
                &mut stats,
            )?;
            stats.edits += 2;
        }
        // Adding a ghost whose code is embedded, and opening it.
        for ghost in &graph.ghosts {
            for target in &ghost.targets {
                if !embedded_target(&target.target, &a, &embedded) {
                    continue;
                }
                let expanded = expand_stub(view, &target.target);
                if matches!(expanded, Cow::Borrowed(_)) {
                    continue;
                }
                let label = format!("{id}: add {}", target.target);
                same(&label, &expanded, Some(&expansion), &a, &b, &mut stats)?;
                let opened = drill_in(&expanded, &target.target, &a);
                let label = format!("{id}: add and open {}", target.target);
                same(&label, &opened, Some(&expansion), &a, &b, &mut stats)?;
                stats.edits += 2;
            }
        }
    }

    // The code of every element, with the edge map of each graph view and without.
    let graphs: Vec<&DerivedGraph<'_>> = graph_views
        .iter()
        .map(|view| &stored_graphs[str_field(view, "id").unwrap_or_default()])
        .collect();
    let ids = element_ids(explainer, &graphs);
    let mut pruned_graphs: Vec<DerivedGraph<'_>> = Vec::new();
    for view in &graph_views {
        pruned_graphs.push(derive(view, &b)?);
    }
    let maps_a: Vec<_> = graphs.iter().map(|graph| derived_edge_map(graph)).collect();
    let maps_b: Vec<_> = pruned_graphs.iter().map(derived_edge_map).collect();
    let mut focus_options: Vec<(String, FocusOptions<'_, '_>, FocusOptions<'_, '_>)> = vec![(
        "no edge map".to_string(),
        FocusOptions::default(),
        FocusOptions::default(),
    )];
    for (n, view) in graph_views.iter().enumerate() {
        focus_options.push((
            format!("edge map of {}", str_field(view, "id").unwrap_or_default()),
            FocusOptions {
                derived_edges: Some(&maps_a[n]),
            },
            FocusOptions {
                derived_edges: Some(&maps_b[n]),
            },
        ));
    }
    let focus = |ids: &[String], model: &ExplainerModel<'_>, options: &FocusOptions<'_, '_>| {
        code_focus(ids, model, options).map_err(|error| error.message)
    };
    for (label, options_a, options_b) in &focus_options {
        for id in &ids {
            let one = std::slice::from_ref(id);
            let expected = focus(one, &a, options_a)?;
            check(
                &focus(one, &b, options_b)?,
                &expected,
                &format!("code of {id} ({label})"),
            )?;
            stats.focus += 1;
            stats.ranges += expected.len();
        }
        check(
            &focus(&ids, &b, options_b)?,
            &focus(&ids, &a, options_a)?,
            &format!("code of everything ({label})"),
        )?;
    }

    // The caret: which element's code contains a line, in every view, at the ends of every range in play.
    let mut points: IndexSet<(String, i64)> = IndexSet::new();
    for site in collect_anchors(explainer) {
        let range = site.anchor.get("resolved").and_then(|r| r.get("range"));
        if let (Some(file), Some(range)) = (str_field(site.anchor, "file"), range) {
            for key in ["startLine", "endLine"] {
                if let Some(line) = range.get(key).and_then(Value::as_i64) {
                    points.insert((file.to_string(), line));
                }
            }
        }
    }
    for range in focus(&ids, &a, &FocusOptions::default())? {
        let (start, end) = (range.range.start_line, range.range.end_line);
        points.insert((range.file.clone(), start));
        points.insert((range.file.clone(), end));
        points.insert((range.file, (start + end).div_euclid(2)));
    }
    for view in a.views() {
        let id = str_field(view, "id").unwrap_or_default();
        let graph = str_field(view, "type") == Some("graph");
        let graph_a = graph.then(|| &stored_graphs[id]);
        let graph_b = if graph { Some(derive(view, &b)?) } else { None };
        let map_a = graph_a.map(|graph| derived_edge_map(graph));
        let map_b = graph_b.as_ref().map(derived_edge_map);
        let reverse = |model: &ExplainerModel<'_>, graph, map| {
            let candidates = view_candidates(view, model, graph).map_err(|e| e.message)?;
            build_reverse_index(&candidates, model, &FocusOptions { derived_edges: map })
                .map_err(|e| e.message)
        };
        let reverse_a = reverse(&a, graph_a, map_a.as_ref())?;
        let reverse_b = reverse(&b, graph_b.as_ref(), map_b.as_ref())?;
        for (file, line) in &points {
            check(
                reverse_b.lookup(file, *line),
                reverse_a.lookup(file, *line),
                &format!("{id}: who owns {file}:{line}"),
            )?;
            stats.lookups += 1;
        }
    }
    Ok(stats)
}

#[track_caller]
fn expect_same_viewer(
    full: &SymbolIndex,
    pruned: &SymbolIndex,
    explainer: &Explainer,
    embedded: &[String],
) -> Stats {
    same_viewer(full, pruned, explainer, embedded).unwrap_or_else(|error| panic!("{error}"))
}

// ─── prune-repo.ts ──────────────────────────────────────────────────────────────────────────────

/// mulberry32: a small seeded generator, as TypeScript's (`Math.imul`, `>>>`).
struct Random(u32);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let state = self.0;
        let mut t = (state ^ (state >> 15)).wrapping_mul(1 | state);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4294967296.0
    }

    /// `Math.floor(rand() * n)`.
    fn below(&mut self, n: usize) -> usize {
        (self.next() * n as f64).floor() as usize
    }

    fn pick<'l, T>(&mut self, list: &'l [T]) -> &'l T {
        &list[self.below(list.len())]
    }
}

struct Source {
    path: String,
    /// Name suffix of its symbols.
    name: String,
    pkg: String,
    callables: Vec<String>,
    variables: Vec<String>,
    types: Vec<String>,
    cls: String,
    iface: Option<String>,
}

const LINES: i64 = 100;

fn source_symbols(source: &mut Source, out: &mut Vec<SymbolDecl>) {
    let path = source.path.clone();
    let name = source.name.clone();
    let id = |symbol: &str| format!("{path}#{symbol}");
    if let Some(iface) = &source.iface {
        out.push(sym(&id(iface), 1, 4).kind(SymbolKind::Interface));
    }
    out.push(sym(&id(&source.cls), 6, 45).kind(SymbolKind::Class));
    for (i, (start, end)) in [(8, 15), (17, 25), (27, 35)].into_iter().enumerate() {
        let method = id(&format!("{}.m{i}", source.cls));
        out.push(sym(&method, start, end).kind(SymbolKind::Method));
        source.callables.push(method);
    }
    out.push(sym(&id(&format!("{}.Inner", source.cls)), 38, 44).kind(SymbolKind::Class));
    let run = id(&format!("{}.Inner.run", source.cls));
    out.push(sym(&run, 40, 42).kind(SymbolKind::Method));
    source.callables.push(run);
    for (i, (start, end)) in [(50, 58), (60, 70)].into_iter().enumerate() {
        let function = id(&format!("fn{name}{}", ["A", "B"][i]));
        out.push(sym(&function, start, end).kind(SymbolKind::Function));
        source.callables.push(function);
    }
    for (i, line) in [72, 74].into_iter().enumerate() {
        let variable = id(&if i == 0 {
            format!("CONST_{name}")
        } else {
            format!("state{name}")
        });
        out.push(sym(&variable, line, line).kind(SymbolKind::Variable));
        source.variables.push(variable);
    }
    source.types.push(id(&source.cls));
    if let Some(iface) = &source.iface {
        source.types.push(id(iface));
    }
}

struct SyntheticRepo {
    world: World,
    explainer: Explainer,
    /// The files of every anchor of the explainer: the least a bundle embeds.
    anchor_files: Vec<String>,
}

/// TypeScript's `syntheticRepo({ seed, packages, filesPerPackage, bigFiles })`.
fn synthetic_repo(
    seed: u32,
    packages: usize,
    files_per_package: usize,
    big_files: usize,
) -> SyntheticRepo {
    let mut rand = Random(seed);
    let packages = packages.max(5);
    let per_package = files_per_package.max(8);
    let big_files = big_files.max(56);

    // ─── Files and symbols ──────────────────────────────────────────────────────────────────────
    let mut files = Vec::new();
    let mut symbols: Vec<SymbolDecl> = Vec::new();
    let mut sources: Vec<Source> = Vec::new();
    let mut by_package: IndexMap<String, Vec<usize>> = IndexMap::new();
    let mut add_source = |pkg: &str, dir: &str, prefix: &str, k: usize| {
        let name = format!("{pkg}_{k}");
        let mut source = Source {
            path: format!("packages/{dir}/src/{prefix}{k}.ts"),
            cls: format!("C{name}"),
            iface: (k % 3 == 0).then(|| format!("I{name}")),
            name,
            pkg: pkg.to_string(),
            callables: Vec::new(),
            variables: Vec::new(),
            types: Vec::new(),
        };
        files.push(file(&source.path).lines(LINES));
        source_symbols(&mut source, &mut symbols);
        by_package
            .entry(pkg.to_string())
            .or_default()
            .push(sources.len());
        sources.push(source);
    };
    for p in 0..packages {
        for k in 0..per_package {
            add_source(&format!("p{p}"), &format!("p{p}"), "f", k);
        }
    }
    for k in 0..big_files {
        add_source("big", "big", "g", k);
    }
    struct Test {
        pkg: String,
        function: String,
    }
    let mut tests: Vec<Test> = Vec::new();
    for p in 0..packages {
        for k in 0..2 {
            let path = format!("packages/p{p}/test/t{k}.test.ts");
            files.push(file(&path).lines(30));
            let function = format!("{path}#test{k}");
            symbols.push(sym(&function, 3, 20).kind(SymbolKind::Function));
            tests.push(Test {
                pkg: format!("p{p}"),
                function,
            });
        }
    }
    files.push(file("README.md").lines(12).language(FileLanguage::Text));
    files.push(file("package.json").lines(8).language(FileLanguage::Json));
    files.push(
        file("config/app.yaml")
            .lines(10)
            .language(FileLanguage::Yaml),
    );
    symbols.push(sym("config/app.yaml#server", 1, 3).kind(SymbolKind::Key));
    symbols.push(sym("config/app.yaml#server.port", 2, 2).kind(SymbolKind::Key));
    symbols.push(sym("config/app.yaml#server.host", 3, 3).kind(SymbolKind::Key));

    // ─── References ─────────────────────────────────────────────────────────────────────────────
    let mut refs: Vec<RefDecl> = Vec::new();
    let range: HashMap<&str, (i64, i64)> = symbols
        .iter()
        .map(|s| (s.id.as_str(), (s.start, s.end)))
        .collect();
    let line_in = |rand: &mut Random, id: &str| -> i64 {
        let (start, end) = range[id];
        start + rand.below((end - start + 1) as usize) as i64
    };
    let source_in = |rand: &mut Random, pkg: &str| -> usize { *rand.pick(&by_package[pkg]) };
    let other_package = |rand: &mut Random, pkg: &str| -> String {
        let others: Vec<&String> = by_package.keys().filter(|name| *name != pkg).collect();
        rand.pick(&others).to_string()
    };
    // `sourceIn(rand() < 0.7 ? pkg : otherPackage(pkg))`
    let near_or_far = |rand: &mut Random, pkg: &str| -> usize {
        let pkg = if rand.next() < 0.7 {
            pkg.to_string()
        } else {
            other_package(rand, pkg)
        };
        source_in(rand, &pkg)
    };
    for (at, source) in sources.iter().enumerate() {
        for from in &source.callables {
            let count = 1 + rand.below(4);
            for _ in 0..count {
                let target = &sources[near_or_far(&mut rand, &source.pkg)];
                let dice = rand.next();
                let mut kind = ReferenceKind::Call;
                let mut to = rand.pick(&target.callables);
                if (0.55..0.75).contains(&dice) {
                    kind = ReferenceKind::Read;
                    to = rand.pick(&target.variables);
                } else if (0.75..0.88).contains(&dice) {
                    kind = ReferenceKind::TypeRef;
                    to = rand.pick(&target.types);
                } else if (0.88..0.94).contains(&dice) {
                    kind = ReferenceKind::Write;
                    to = rand.pick(&target.variables);
                }
                if to == from {
                    continue;
                }
                let line = line_in(&mut rand, from);
                let resolution = if rand.next() < 0.1 {
                    Resolution::Heuristic
                } else {
                    Resolution::Precise
                };
                refs.push(reference(from, to, line).kind(kind).resolution(resolution));
            }
        }
        // imports from the module scope, whole modules and single symbols
        let imports = 1 + rand.below(4);
        for i in 0..imports {
            let target_at = near_or_far(&mut rand, &source.pkg);
            if target_at == at {
                continue;
            }
            let target = &sources[target_at];
            let to = if rand.next() < 0.5 {
                format!("{}#", target.path)
            } else {
                rand.pick(&target.types).clone()
            };
            refs.push(
                reference(&format!("{}#", source.path), &to, 1 + (i % 3) as i64)
                    .kind(ReferenceKind::Import),
            );
        }
        if rand.next() < 0.15 {
            let target = &sources[source_in(&mut rand, &source.pkg)];
            let to = rand.pick(&target.callables);
            refs.push(reference(&format!("{}#", source.path), to, 90));
        }
        if let Some(iface) = &source.iface {
            refs.push(
                reference(
                    &format!("{}#{}", source.path, source.cls),
                    &format!("{}#{iface}", source.path),
                    6,
                )
                .kind(ReferenceKind::Implements),
            );
        }
        if rand.next() < 0.2 {
            let target_at = source_in(&mut rand, &source.pkg);
            if target_at != at {
                let target = &sources[target_at];
                refs.push(
                    reference(
                        &format!("{}#{}", source.path, source.cls),
                        &format!("{}#{}", target.path, target.cls),
                        6,
                    )
                    .kind(ReferenceKind::Extends),
                );
            }
        }
    }
    for test in &tests {
        let count = 2 + rand.below(3);
        for i in 0..count {
            let target = &sources[source_in(&mut rand, &test.pkg)];
            let to = rand.pick(&target.callables);
            refs.push(reference(&test.function, to, 5 + i as i64));
        }
        let target = &sources[source_in(&mut rand, &test.pkg)];
        let to = rand.pick(&target.variables);
        refs.push(reference(&test.function, to, 15).kind(ReferenceKind::Read));
    }
    // a story the explainer tells (calls between named files, so that the derived edges have code behind them)
    let at = |pkg: &str, k: usize| -> &Source { &sources[by_package[pkg][k]] };
    for (from, to) in [
        (at("p0", 0), at("p1", 1)),
        (at("p3", 1), at("p3", 2)),
        (at("p4", 3), at("p1", 1)),
        (at("p2", 2), at("big", 5)),
    ] {
        refs.push(reference(&from.callables[0], &to.callables[1], 10));
        refs.push(reference(&from.callables[3], &to.callables[4], 41));
    }

    let world = make_world(WorldDecl {
        commit: Some("synthetic".to_string()),
        files,
        symbols,
        refs,
    });

    // ─── The explainer ──────────────────────────────────────────────────────────────────────────
    let file_id = |pkg: &str, k: usize| format!("file:{}", at(pkg, k).path);
    let sym_id = |pkg: &str, k: usize, symbol: &str| format!("sym:{}#{symbol}", at(pkg, k).path);
    // the symbol path of a symbol id: `id.split("#")[1]`
    let path_of = |id: &str| id.split('#').nth(1).expect("a symbol id").to_string();
    let llm = json!({ "origin": "llm", "commit": "synthetic" });
    let anchor_of = |pkg: &str, k: usize, symbol: &str, role: &str| {
        stored(&anchor(
            &world,
            json!({ "file": at(pkg, k).path, "symbol": symbol, "role": role }),
        ))
    };
    let nodes = json!([
        group_json(
            "grp:core",
            &[&file_id("p0", 0), &sym_id("p1", 1, &at("p1", 1).cls), "grp:nested"],
            json!({}),
        ),
        group_json(
            "grp:nested",
            &[&file_id("p2", 2), &sym_id("p3", 0, &path_of(&at("p3", 0).callables[4]))],
            json!({}),
        ),
        group_json("grp:tests", &["dir:packages/p1/test"], json!({})),
        // an overlay whose anchors point elsewhere: the node's own file is not what its code focus shows
        {
            "id": file_id("p4", 3),
            "kind": "file",
            "parent": "dir:packages/p4/src",
            "label": "Four three",
            "summary": "The fourth package's fourth file.",
            "anchors": [anchor_of("p0", 2, &at("p0", 2).cls, "definition")],
            "provenance": llm,
        },
        {
            "id": sym_id("big", 55, &at("big", 55).cls),
            "kind": "symbol",
            "parent": file_id("big", 55),
            "label": "Big class",
            "anchors": [anchor_of("big", 54, &at("big", 54).cls, "usage")],
            "provenance": llm,
        },
    ]);

    let overview_include = [
        "dir:packages/p0/src".to_string(),
        "dir:packages/big/src".to_string(),
        "grp:core".to_string(),
        file_id("p4", 3),
    ];
    let first = sym_id("p0", 0, &at("p0", 0).cls);
    let flow = common::with_over(
        stored(&common::sequence_view(
            "view:flow",
            &[&first, &file_id("p1", 1), "dir:packages/p2/src"],
            vec![],
        )),
        json!({ "steps": [
            {
                "id": "flow:1",
                "from": first,
                "to": file_id("p1", 1),
                "label": "call",
                "kind": "call",
                "anchors": [
                    anchor_of("p0", 0, &path_of(&at("p0", 0).callables[0]), "call-site"),
                    anchor_of("p1", 1, &path_of(&at("p1", 1).callables[1]), "definition"),
                ],
            },
            {
                "id": "flow:2",
                "from": file_id("p1", 1),
                "to": "dir:packages/p2/src",
                "label": "then",
                "kind": "async",
                "anchors": [],
            },
        ] }),
    );
    let explainer_of = |hidden: &[String]| -> Explainer {
        let mut overview_over = json!({ "excludeFiles": ["**/test/**"] });
        if !hidden.is_empty() {
            overview_over["hidden"] = json!(hidden);
        }
        let views = json!([
            view_json("view:overview", &strs(&overview_include), overview_over),
            view_json(
                "view:detail",
                &strs(&[
                    file_id("p1", 1),
                    sym_id("p1", 1, &at("p1", 1).cls),
                    sym_id("p1", 1, &format!("{}.m0", at("p1", 1).cls)),
                    sym_id("p2", 2, &path_of(&at("p2", 2).callables[4])),
                    sym_id("p3", 0, &format!("{}.Inner.run", at("p3", 0).cls)),
                ]),
                json!({}),
            ),
            view_json(
                "view:everything-else",
                &strs(&[file_id("p3", 4)]),
                json!({ "stubs": { "mode": "all" } })
            ),
            view_json(
                "view:quiet",
                &strs(&["dir:packages/p2/test".to_string(), file_id("p2", 5)]),
                json!({ "stubs": { "mode": "none" }, "edgeKinds": ["calls", "imports", "reads"] }),
            ),
            view_json(
                "view:few",
                &strs(&[file_id("p4", 0), file_id("p4", 1)]),
                json!({
                    "stubs": { "mode": "top", "max": 2 },
                    "excludeFiles": ["packages/p0/**"],
                    "edgeKinds": ["calls", "references", "writes", "extends", "implements"],
                }),
            ),
            flow,
        ]);
        let tours = json!([{
            "id": "tour:walk",
            "title": "A walk",
            "steps": [
                {
                    "id": "t1",
                    "view": "view:overview",
                    "focus": [file_id("p4", 3), "grp:core"],
                    "note": "Start here.",
                },
                {
                    "id": "t2",
                    "view": "view:overview",
                    // a derived edge that no view draws: its code is computed from the references between the two files
                    "focus": [format!("edge:calls:{}->{}", file_id("p3", 1), file_id("p3", 2))],
                    "note": "An edge nobody drew.",
                },
                {
                    "id": "t3",
                    "view": "view:detail",
                    // a symbol that no view includes
                    "focus": [sym_id("p3", 6, &format!("{}.m1", at("p3", 6).cls)), "concept:one"],
                    "editor": { "primary": at("p3", 6).path },
                },
                {
                    "id": "t4",
                    "view": "view:flow",
                    "focus": ["flow:1", "flow:2"],
                    "code": [anchor_of("p2", 1, &at("p2", 1).cls, "usage")],
                },
            ],
        }]);
        let edges = json!([
            edge_json(
                &format!("edge:calls:{}->{}", file_id("p0", 0), file_id("p1", 1)),
                &file_id("p0", 0),
                &file_id("p1", 1),
                vec![],
                json!({
                    "kind": "calls",
                    "label": "starts",
                    "anchors": [
                        anchor_of("p0", 0, &path_of(&at("p0", 0).callables[0]), "call-site"),
                        anchor_of("p1", 1, &path_of(&at("p1", 1).callables[1]), "definition"),
                    ],
                }),
            ),
            edge_json(
                "edge:wires",
                &sym_id("p1", 1, &format!("{}.m0", at("p1", 1).cls)),
                &sym_id("p4", 3, &at("p4", 3).cls),
                vec![],
                json!({
                    "kind": "emits",
                    "label": "wires",
                    "anchors": [
                        anchor_of("p1", 1, &format!("{}.m0", at("p1", 1).cls), "call-site"),
                        anchor_of("p4", 3, &at("p4", 3).cls, "definition"),
                    ],
                }),
            ),
        ]);
        let concepts = json!([common::with_over(
            stored(&concept("concept:one", vec![])),
            json!({
                "anchors": [anchor_of("p0", 3, &at("p0", 3).cls, "definition")],
                "related": [file_id("p4", 3), "grp:core", "flow:1"],
            }),
        )]);
        explainer_with(json!({
            "title": "Synthetic",
            "nodes": nodes,
            "edges": edges,
            "concepts": concepts,
            "views": views,
            "tours": tours,
        }))
    };

    // `hidden` names ids that only exist once the view is derived: one derived edge, one ghost, one stub
    let plain = explainer_of(&[]);
    let hidden: Vec<String> = {
        let model = ExplainerModel::new(&plain, &world.model);
        let view = model
            .view("view:overview")
            .expect("the overview is a graph view");
        let overview = derive_graph(view, &model, &DeriveOptions::default()).unwrap();
        [
            overview.edges.get(1).map(|e| e.id.clone()),
            overview.ghosts.first().map(|g| g.id.clone()),
            overview.stubs.get(2).map(|s| s.id.clone()),
        ]
        .into_iter()
        .flatten()
        .collect()
    };
    let explainer = explainer_of(&hidden);

    let mut anchor_files: Vec<String> = collect_anchors(&explainer)
        .into_iter()
        .filter_map(|site| str_field(site.anchor, "file").map(str::to_string))
        .collect::<IndexSet<String>>()
        .into_iter()
        .collect();
    anchor_files.sort_by(|a, b| cmp(a, b));
    drop(sources);
    SyntheticRepo {
        world,
        explainer,
        anchor_files,
    }
}

fn strs(ids: &[String]) -> Vec<&str> {
    ids.iter().map(String::as_str).collect()
}

// ─── The tests ──────────────────────────────────────────────────────────────────────────────────

fn ids_sorted<'s>(ids: impl IntoIterator<Item = &'s str>) -> Vec<String> {
    let mut out: Vec<String> = ids.into_iter().map(str::to_string).collect();
    out.sort_by(|a, b| cmp(a, b));
    out
}

fn symbol_ids(index: &SymbolIndex) -> Vec<String> {
    ids_sorted(index.symbols.iter().map(|s| s.id.as_str()))
}

fn ref_keys(index: &SymbolIndex) -> Vec<String> {
    let mut keys: Vec<String> = index
        .refs
        .iter()
        .map(|r| format!("{} {} -> {}", r.kind, r.from, r.to))
        .collect();
    keys.sort_by(|a, b| cmp(a, b));
    keys
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[track_caller]
fn prune<'i>(
    model: &'i IndexModel,
    files: &[&str],
    explainer: Option<&Explainer>,
) -> PruneResult<'i> {
    let files = strings(files);
    prune_index(
        model,
        &PruneOptions {
            files: &files,
            explainer,
            both_ends: None,
        },
    )
    .expect("no loop in the groups")
}

/// A small world for the rules: two embedded-or-not files, with a class chain and one of every kind.
fn small_decl() -> WorldDecl {
    WorldDecl {
        commit: None,
        files: ["a.ts", "b.ts", "c.ts", "d.ts"]
            .into_iter()
            .map(|path| file(path).lines(60))
            .collect(),
        symbols: vec![
            sym("a.ts#A", 1, 30).kind(SymbolKind::Class),
            sym("a.ts#A.run", 3, 10),
            sym("a.ts#A.Inner", 12, 28).kind(SymbolKind::Class),
            sym("a.ts#A.Inner.deep", 14, 20),
            sym("a.ts#lonely", 35, 40).kind(SymbolKind::Function),
            sym("b.ts#B", 1, 30).kind(SymbolKind::Class),
            sym("b.ts#B.go", 3, 10),
            sym("b.ts#B.other", 12, 20),
            sym("b.ts#limit", 35, 35).kind(SymbolKind::Variable),
            sym("c.ts#C", 1, 30).kind(SymbolKind::Class),
            sym("c.ts#C.Inner", 3, 20).kind(SymbolKind::Class),
            sym("c.ts#C.Inner.deep", 5, 9),
            sym("c.ts#C.spare", 22, 28),
            sym("c.ts#limit", 35, 35).kind(SymbolKind::Variable),
            sym("d.ts#D", 1, 30).kind(SymbolKind::Class),
            sym("d.ts#D.go", 3, 10),
            sym("d.ts#quiet", 35, 40).kind(SymbolKind::Function),
        ],
        refs: small_refs(),
    }
}

fn small_refs() -> Vec<RefDecl> {
    vec![
        reference("a.ts#A.run", "b.ts#B.go", 5),
        reference("a.ts#A.run", "b.ts#limit", 6).kind(ReferenceKind::Read),
        reference("b.ts#B.go", "a.ts#A.run", 5),
        reference("b.ts#B.go", "c.ts#C.Inner.deep", 6),
        reference("b.ts#B.go", "c.ts#limit", 7).kind(ReferenceKind::Read),
        reference("c.ts#C.Inner.deep", "d.ts#D.go", 6),
        reference("c.ts#C.Inner.deep", "d.ts#D", 7).kind(ReferenceKind::TypeRef),
        reference("d.ts#D.go", "c.ts#limit", 8).kind(ReferenceKind::Read),
        reference("d.ts#D.go", "d.ts#quiet", 9),
        reference("c.ts#", "d.ts#", 1).kind(ReferenceKind::Import),
        reference("b.ts#", "c.ts#", 1).kind(ReferenceKind::Import),
    ]
}

// ─── pruneIndex: the embedded files ─────────────────────────────────────────────────────────────

#[test]
fn keeps_every_file_the_symbols_of_the_embedded_files_what_the_kept_references_end_in_and_the_parents(
) {
    let w = jobrunner();
    let PruneResult {
        index,
        pruned,
        symbols,
        refs,
    } = prune(&w.model, &["src/queue.ts"], None);
    assert!(pruned);
    assert_eq!(index.files, w.index.files);
    // queue.ts whole; Runner.dispatch and onJobCompleted reach into it; Runner comes along as a parent
    assert_eq!(
        symbol_ids(&index),
        ids_sorted([
            "src/queue.ts#Queue",
            "src/queue.ts#Queue.ack",
            "src/queue.ts#Queue.deadLetter",
            "src/queue.ts#Queue.pop",
            "src/queue.ts#Queue.requeue",
            "src/runner.ts#Runner",
            "src/runner.ts#Runner.dispatch",
            "src/metrics.ts#onJobCompleted",
        ])
    );
    // the references that touch queue.ts: four calls, the import of Queue and the type reference to it
    assert_eq!(
        ref_keys(&index),
        ids_sorted([
            "call src/runner.ts#Runner.dispatch -> src/queue.ts#Queue.ack",
            "call src/runner.ts#Runner.dispatch -> src/queue.ts#Queue.deadLetter",
            "call src/runner.ts#Runner.dispatch -> src/queue.ts#Queue.pop",
            "call src/runner.ts#Runner.dispatch -> src/queue.ts#Queue.requeue",
            "import src/runner.ts# -> src/queue.ts#Queue",
            "type-ref src/metrics.ts#onJobCompleted -> src/queue.ts#Queue",
        ])
    );
    assert_eq!(
        (symbols.kept, symbols.total),
        (8, w.index.symbols.len() as i64)
    );
    assert_eq!((refs.kept, refs.total), (6, w.index.refs.len() as i64));
}

#[test]
fn keeps_the_other_fields_of_the_index_and_marks_it_with_what_the_full_index_had() {
    let w = jobrunner();
    let index = prune(&w.model, &["src/queue.ts"], None).index;
    assert_eq!(
        serde_json::to_value(index.pruned).unwrap(),
        json!({
            "files": w.index.files.len(),
            "symbols": w.index.symbols.len(),
            "refs": w.index.refs.len(),
        })
    );
    assert_eq!(index.schema, w.index.schema);
    assert_eq!(index.commit, w.index.commit);
    assert_eq!(index.tool, w.index.tool);
    assert_eq!(index.languages, w.index.languages);
    assert!(w.index.pruned.is_none());
}

#[test]
fn leaves_its_input_alone_and_returns_new_arrays_in_the_original_order() {
    let w = jobrunner();
    let before = serde_json::to_string(w.model.index()).unwrap();
    let index = prune(&w.model, &["src/runner.ts", "src/worker.ts"], None).index;
    assert_eq!(serde_json::to_string(w.model.index()).unwrap(), before);
    assert!(matches!(index, Cow::Owned(_)));
    let position: HashMap<&str, usize> = w
        .index
        .symbols
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let order: Vec<usize> = index
        .symbols
        .iter()
        .map(|s| position[s.id.as_str()])
        .collect();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    let ref_order: Vec<usize> = index
        .refs
        .iter()
        .map(|r| w.index.refs.iter().position(|own| own == r).unwrap())
        .collect();
    assert!(ref_order.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn returns_the_index_itself_unmarked_when_there_is_nothing_to_drop() {
    let w = jobrunner();
    let files: Vec<&str> = w.index.files.iter().map(|f| f.path.as_str()).collect();
    let every = prune(&w.model, &files, None);
    assert!(!every.pruned);
    assert!(matches!(every.index, Cow::Borrowed(index) if std::ptr::eq(index, w.model.index())));
    assert!(every.index.pruned.is_none());
    assert_eq!(every.symbols.kept, w.index.symbols.len() as i64);
    assert_eq!(every.refs.kept, w.index.refs.len() as i64);
}

#[test]
fn ignores_paths_the_index_does_not_have_and_takes_an_index_model_as_well() {
    let w = jobrunner();
    let a = prune(&w.model, &["src/queue.ts", "src/nope.ts"], None);
    let b = prune(&w.model, &["src/queue.ts"], None);
    assert_eq!(a.index, b.index);
    // nothing embedded: nothing is kept but the files
    let none = prune(&w.model, &[], None);
    assert!(none.index.symbols.is_empty());
    assert!(none.index.refs.is_empty());
    assert_eq!(none.index.files, w.index.files);
}

#[test]
fn keeps_the_counts_of_the_original_when_it_prunes_an_index_that_is_pruned_already() {
    let w = jobrunner();
    let once = prune(&w.model, &["src/queue.ts", "src/runner.ts"], None)
        .index
        .into_owned();
    let once_model = IndexModel::new(once.clone());
    let twice = prune(&once_model, &["src/queue.ts"], None);
    assert_eq!(twice.index.pruned, once.pruned);
    assert_eq!(twice.symbols.total, once.symbols.len() as i64);
    assert_eq!(twice.refs.total, once.refs.len() as i64);
    assert!(twice.index.refs.len() < once.refs.len());
}

// ─── pruneIndex: reference kinds and dead ends ──────────────────────────────────────────────────

#[test]
fn keeps_a_read_only_between_two_embedded_files_and_the_other_kinds_when_either_end_is_one() {
    let small = make_world(small_decl());
    let keys = ref_keys(&prune(&small.model, &["b.ts", "c.ts"], None).index);
    let has = |key: &str| keys.iter().any(|k| k == key);
    // both ends embedded
    assert!(has("read b.ts#B.go -> c.ts#limit"));
    // one end embedded: calls stay, reads go
    assert!(has("call a.ts#A.run -> b.ts#B.go"));
    assert!(has("call c.ts#C.Inner.deep -> d.ts#D.go"));
    assert!(!has("read a.ts#A.run -> b.ts#limit"));
    assert!(!has("read d.ts#D.go -> c.ts#limit"));
    // no end embedded
    assert!(!has("call d.ts#D.go -> d.ts#quiet"));
    // an import between module scopes is a reference like any other
    assert!(has("import b.ts# -> c.ts#"));
    assert!(has("import c.ts# -> d.ts#"));
}

#[test]
fn both_ends_picks_the_kinds_that_need_both_ends() {
    let small = make_world(small_decl());
    let files = strings(&["b.ts", "c.ts"]);
    let with = |both_ends: &[ReferenceKind]| {
        let result = prune_index(
            &small.model,
            &PruneOptions {
                files: &files,
                explainer: None,
                both_ends: Some(both_ends),
            },
        )
        .unwrap();
        ref_keys(&result.index)
    };
    let all = with(&[]);
    assert!(all.contains(&"read a.ts#A.run -> b.ts#limit".to_string()));
    assert!(all.contains(&"read d.ts#D.go -> c.ts#limit".to_string()));
    let strict = with(&[ReferenceKind::Read, ReferenceKind::TypeRef]);
    assert!(!strict.contains(&"type-ref c.ts#C.Inner.deep -> d.ts#D".to_string()));
    assert!(strict.contains(&"call c.ts#C.Inner.deep -> d.ts#D.go".to_string()));
}

#[test]
fn keeps_the_whole_parent_chain_of_a_symbol_a_kept_reference_ends_in_and_only_that() {
    let small = make_world(small_decl());
    let index = prune(&small.model, &["b.ts"], None).index;
    // b.ts calls into c.ts#C.Inner.deep: its parents C.Inner and C are kept, the sibling C.spare is not
    assert_eq!(
        ids_sorted(
            index
                .symbols
                .iter()
                .filter(|s| s.file == "c.ts")
                .map(|s| s.id.as_str())
        ),
        ["c.ts#C", "c.ts#C.Inner", "c.ts#C.Inner.deep"]
    );
    // the parent links still lead to symbols that are there
    let kept: HashSet<&str> = index.symbols.iter().map(|s| s.id.as_str()).collect();
    for symbol in &index.symbols {
        if let Some(parent) = &symbol.parent {
            assert!(kept.contains(parent.as_str()), "{}", symbol.id);
        }
    }
    // so the model derives the same chain as with the whole index
    let pruned = IndexModel::new(index.into_owned());
    for id in ["c.ts#C.Inner.deep", "a.ts#A.run"] {
        assert_eq!(
            pruned.parent_symbol(id).map(|s| &s.id),
            small.model.parent_symbol(id).map(|s| &s.id)
        );
    }
}

#[test]
fn drops_references_that_end_in_something_the_index_cannot_resolve() {
    let mut decl = small_decl();
    decl.refs.extend([
        reference("a.ts#A.run", "b.ts#gone", 5),
        reference("a.ts#A.run", "nowhere.ts#", 2).kind(ReferenceKind::Import),
        reference("ghost.ts#nothing", "b.ts#B.go", 2),
    ]);
    let dead = make_world(decl);
    let index = prune(&dead.model, &["a.ts", "b.ts", "c.ts", "d.ts"], None).index;
    assert_eq!(index.refs.len(), small_refs().len());
    let keys = ref_keys(&index).join("\n");
    assert!(!["gone", "nowhere", "ghost"]
        .iter()
        .any(|word| keys.contains(word)));
}

// ─── pruneIndex: what the explainer draws ───────────────────────────────────────────────────────

fn view(id: &str, include: &[&str]) -> Value {
    view_json(id, include, json!({}))
}

#[test]
fn keeps_the_references_that_have_an_end_inside_a_graph_view_whatever_their_kind_and_the_symbols_inside_it(
) {
    let small = make_world(small_decl());
    let ex = explainer_with(json!({ "views": [view("view:v", &["file:c.ts"])] }));
    let index = prune(&small.model, &[], Some(&ex)).index;
    // every reference with an end in c.ts, reads and type references included; nothing else
    assert_eq!(
        ref_keys(&index),
        ids_sorted([
            "call b.ts#B.go -> c.ts#C.Inner.deep",
            "read b.ts#B.go -> c.ts#limit",
            "call c.ts#C.Inner.deep -> d.ts#D.go",
            "type-ref c.ts#C.Inner.deep -> d.ts#D",
            "read d.ts#D.go -> c.ts#limit",
            "import c.ts# -> d.ts#",
            "import b.ts# -> c.ts#",
        ])
    );
    // all of c.ts is in the view, also C.spare that no reference mentions: the box opens into it
    let in_c = |index: &SymbolIndex| {
        ids_sorted(
            index
                .symbols
                .iter()
                .filter(|s| s.file == "c.ts")
                .map(|s| s.id.as_str()),
        )
    };
    assert_eq!(in_c(&index), in_c(&small.index));
    // and what those references end in, with its parents
    assert_eq!(
        ids_sorted(
            index
                .symbols
                .iter()
                .filter(|s| s.file != "c.ts")
                .map(|s| s.id.as_str())
        ),
        ["b.ts#B", "b.ts#B.go", "d.ts#D", "d.ts#D.go"]
    );
}

#[test]
fn counts_a_member_of_an_included_group_and_a_directorys_files_as_inside() {
    let small = make_world(small_decl());
    let grouped = explainer_with(json!({
        "nodes": [group_json("grp:g", &["file:d.ts"], json!({}))],
        "views": [view("view:v", &["grp:g"])],
    }));
    assert!(ref_keys(&prune(&small.model, &[], Some(&grouped)).index)
        .contains(&"read d.ts#D.go -> c.ts#limit".to_string()));
    let dir = make_world(WorldDecl {
        commit: None,
        files: vec![
            file("lib/x.ts").lines(20),
            file("lib/y.ts").lines(20),
            file("other.ts").lines(20),
        ],
        symbols: vec![
            sym("lib/x.ts#x", 1, 5).kind(SymbolKind::Function),
            sym("lib/y.ts#y", 1, 5).kind(SymbolKind::Function),
            sym("lib/y.ts#unused", 7, 9).kind(SymbolKind::Function),
            sym("other.ts#o", 1, 5).kind(SymbolKind::Function),
        ],
        refs: vec![
            reference("lib/x.ts#x", "other.ts#o", 2).kind(ReferenceKind::Read),
            reference("lib/x.ts#x", "lib/y.ts#y", 3),
        ],
    });
    let ex = explainer_with(json!({ "views": [view("view:v", &["dir:lib"])] }));
    let index = prune(&dir.model, &[], Some(&ex)).index;
    assert_eq!(index.refs.len(), 2);
    assert!(symbol_ids(&index).contains(&"lib/y.ts#unused".to_string()));
}

#[test]
fn leaves_the_references_between_things_outside_every_view_and_their_symbols_out() {
    let small = make_world(small_decl());
    let ex = explainer_with(json!({ "views": [view("view:v", &["file:a.ts"])] }));
    let index = prune(&small.model, &[], Some(&ex)).index;
    let keys = ref_keys(&index).join("\n");
    assert!(!keys.contains("d.ts#D.go -> d.ts#quiet"));
    assert!(!keys.contains("c.ts#C.Inner.deep -> d.ts#D.go"));
    assert!(!index.symbols.iter().any(|s| s.id == "d.ts#quiet"));
    // a sequence view has no references to draw
    let sequence = explainer_with(json!({ "views": [stored(&common::sequence_view(
        "view:s",
        &["file:a.ts", "file:b.ts"],
        vec![],
    ))] }));
    assert!(prune(&small.model, &[], Some(&sequence))
        .index
        .refs
        .is_empty());
}

#[test]
fn keeps_the_symbols_the_explainer_names_with_their_parents_wherever_it_names_them() {
    let small = make_world(small_decl());
    let named = explainer_with(json!({
        "nodes": [group_json("grp:g", &["sym:c.ts#C.Inner.deep"], json!({}))],
        "edges": [edge_json("edge:x", "sym:d.ts#quiet", "file:a.ts", vec![], json!({}))],
        "concepts": [stored(&concept("concept:c", vec![anchor(
            &small,
            json!({ "file": "a.ts", "symbol": "A.Inner.deep", "role": "definition" }),
        )]))],
        "views": [view("view:v", &["sym:b.ts#B.other"])],
        "tours": [{
            "id": "tour:t",
            "title": "T",
            "steps": [{ "id": "t1", "view": "view:v", "focus": ["sym:c.ts#C.spare"] }],
        }],
    }));
    let index = prune(&small.model, &[], Some(&named)).index;
    let kept: HashSet<&str> = index.symbols.iter().map(|s| s.id.as_str()).collect();
    for id in [
        "c.ts#C.Inner.deep", // group member
        "c.ts#C.Inner",      // its parents
        "c.ts#C",
        "d.ts#quiet",        // stored edge end
        "a.ts#A.Inner.deep", // anchor
        "a.ts#A.Inner",
        "a.ts#A",
        "b.ts#B.other", // included by a view
        "b.ts#B",
        "c.ts#C.spare", // tour focus
    ] {
        assert!(kept.contains(id), "{id}");
    }
    // and nothing else of a.ts or d.ts, which are not embedded
    assert!(!kept.contains("a.ts#lonely"));
    assert!(!kept.contains("d.ts#D.go"));
}

#[test]
fn finds_the_symbols_inside_derived_edge_stub_and_ghost_ids() {
    let small = make_world(small_decl());
    let hidden = explainer_with(json!({ "views": [view_json(
        "view:v",
        &["file:a.ts"],
        json!({ "hidden": [
            "edge:calls:sym:c.ts#C.spare->file:a.ts",
            "stub:out:file:a.ts->ghost:sym:d.ts#quiet",
            "ghost:sym:b.ts#B.other",
        ] }),
    )] }));
    let index = prune(&small.model, &[], Some(&hidden)).index;
    let kept: HashSet<&str> = index.symbols.iter().map(|s| s.id.as_str()).collect();
    for id in ["c.ts#C.spare", "d.ts#quiet", "b.ts#B.other"] {
        assert!(kept.contains(id), "{id}");
    }
}

#[test]
fn keeps_the_references_of_a_derived_edge_a_tour_focuses_that_no_view_draws() {
    let small = make_world(small_decl());
    let tour = |focus: &[&str]| {
        explainer_with(json!({
            "views": [view("view:v", &["file:a.ts"])],
            "tours": [{ "id": "tour:t", "title": "T", "steps": [{ "id": "t1", "view": "view:v", "focus": focus }] }],
        }))
    };
    let edge_id = "edge:calls:file:c.ts->file:d.ts";
    // without the tour: c.ts and d.ts are outside the view, so the call between them is not kept
    assert!(!ref_keys(&prune(&small.model, &[], Some(&tour(&[]))).index)
        .join("\n")
        .contains("c.ts#C.Inner.deep -> d.ts#D.go"));
    let with_tour = tour(&[edge_id]);
    let index = prune(&small.model, &[], Some(&with_tour))
        .index
        .into_owned();
    assert!(ref_keys(&index).contains(&"call c.ts#C.Inner.deep -> d.ts#D.go".to_string()));
    // and only the calls: the type reference between the same files is another kind of edge
    assert!(!ref_keys(&index)
        .join("\n")
        .contains("type-ref c.ts#C.Inner.deep -> d.ts#D"));
    // the code the viewer shows for the focus is the same
    let pruned_model = IndexModel::new(index);
    let focus = |index: &IndexModel| {
        code_focus(
            &[edge_id],
            &ExplainerModel::new(&with_tour, index),
            &FocusOptions::default(),
        )
        .unwrap()
    };
    assert_eq!(focus(&pruned_model), focus(&small.model));
    assert!(!focus(&pruned_model).is_empty());
    // a stored edge with a derived id counts too
    let stored_edge = explainer_with(json!({
        "views": [view("view:v", &["file:a.ts"])],
        "edges": [edge_json(edge_id, "file:c.ts", "file:d.ts", vec![], json!({ "kind": "calls" }))],
    }));
    assert!(
        ref_keys(&prune(&small.model, &[], Some(&stored_edge)).index)
            .contains(&"call c.ts#C.Inner.deep -> d.ts#D.go".to_string())
    );
}

#[test]
fn a_view_of_the_whole_repository_keeps_everything_it_can_draw_nothing_to_prune() {
    let small = make_world(small_decl());
    let everything = explainer_with(json!({ "views": [view("view:v", &["repo"])] }));
    let result = prune(&small.model, &[], Some(&everything));
    assert!(!result.pruned);
    assert!(
        matches!(result.index, Cow::Borrowed(index) if std::ptr::eq(index, small.model.index()))
    );
}

#[test]
fn survives_an_explainer_with_junk_in_it() {
    let small = make_world(small_decl());
    let junk = explainer_with(json!({
        "views": [common::with_over(view("view:v", &["file:a.ts", "sym:nope.ts#x"]), json!({ "include": ["file:a.ts", "sym:nope.ts#x", 7] }))],
        "tours": [{ "id": "tour:t", "title": "T", "steps": [{ "id": "t1", "view": "view:v" }] }],
    }));
    let files: Vec<String> = Vec::new();
    let result = prune_index(
        &small.model,
        &PruneOptions {
            files: &files,
            explainer: Some(&junk),
            both_ends: None,
        },
    );
    assert!(result.is_ok());
}

/// An explainer over the job runner world with a bit of everything.
fn jobrunner_explainer(w: &World) -> Explainer {
    let def = |file: &str, symbol: &str| {
        stored(&anchor(
            w,
            json!({ "file": file, "symbol": symbol, "role": "definition" }),
        ))
    };
    explainer_with(json!({
        "nodes": [group_json("grp:sched", &["file:src/runner.ts", "file:src/queue.ts"], json!({}))],
        "edges": [edge_json(
            "edge:calls:file:src/runner.ts->file:src/worker.ts",
            "file:src/runner.ts",
            "file:src/worker.ts",
            vec![],
            json!({ "kind": "calls", "label": "runs jobs" }),
        )],
        "concepts": [common::with_over(
            stored(&concept("concept:retry", vec![])),
            json!({
                "anchors": [def("src/runner.ts", "Runner.dispatch")],
                "related": ["file:src/queue.ts", "grp:sched"],
            }),
        )],
        "views": [
            view("view:overview", &["grp:sched", "file:src/worker.ts"]),
            view("view:dispatch-code", &[
                "sym:src/runner.ts#Runner.dispatch",
                "sym:src/queue.ts#Queue.pop",
                "file:src/metrics.ts",
            ]),
            view_json("view:dirs", &["dir:src", "dir:config"], json!({ "excludeFiles": ["test/**"] })),
            view_json("view:one", &["file:src/queue.ts"], json!({ "stubs": { "mode": "all" } })),
            common::with_over(
                stored(&common::sequence_view("view:flow", &["file:src/runner.ts", "file:src/queue.ts"], vec![])),
                json!({ "steps": [{
                    "id": "flow:1",
                    "from": "file:src/runner.ts",
                    "to": "file:src/queue.ts",
                    "label": "pop",
                    "kind": "call",
                    "anchors": [def("src/queue.ts", "Queue.pop")],
                }] }),
            ),
        ],
        "tours": [{
            "id": "tour:t",
            "title": "T",
            "steps": [
                {
                    "id": "t1",
                    "view": "view:overview",
                    "focus": ["edge:calls:file:src/runner.ts->file:src/worker.ts"],
                },
                { "id": "t2", "view": "view:one", "focus": ["sym:src/worker.ts#Worker.run", "flow:1"] },
            ],
        }],
    }))
}

// ─── pruneIndex: the viewer derives the same from the pruned index ──────────────────────────────

fn same_for_jobrunner(files: Vec<String>) {
    let w = jobrunner();
    let explainer = jobrunner_explainer(&w);
    let result = prune_index(
        &w.model,
        &PruneOptions {
            files: &files,
            explainer: Some(&explainer),
            both_ends: None,
        },
    )
    .unwrap();
    let stats = expect_same_viewer(&w.index, &result.index, &explainer, &files);
    assert!(stats.graphs > 100, "{stats:?}");
    assert!(stats.edges > 20, "{stats:?}");
    assert!(stats.stubs > 20, "{stats:?}");
    assert!(stats.stub_code > 20, "{stats:?}");
    assert!(stats.ghosts > 20, "{stats:?}");
    assert!(stats.lookups > 10, "{stats:?}");
}

#[test]
fn the_job_runner_explainer_with_nothing_embedded_embedded() {
    same_for_jobrunner(Vec::new());
}

#[test]
fn the_job_runner_explainer_with_one_file_embedded() {
    same_for_jobrunner(strings(&["src/worker.ts"]));
}

#[test]
fn the_job_runner_explainer_with_the_files_of_the_anchors_embedded() {
    same_for_jobrunner(strings(&["src/runner.ts", "src/queue.ts"]));
}

#[test]
fn the_job_runner_explainer_with_all_but_the_tests_embedded() {
    let w = jobrunner();
    same_for_jobrunner(
        w.index
            .files
            .iter()
            .map(|f| f.path.clone())
            .filter(|p| !p.starts_with("test/"))
            .collect(),
    );
}

#[test]
fn the_checker_notices_what_a_careless_pruning_loses() {
    let w = jobrunner();
    let explainer = jobrunner_explainer(&w);
    // a reference that a view draws goes missing
    let index = prune(&w.model, &[], Some(&explainer)).index.into_owned();
    let mut lossy = index.clone();
    lossy
        .refs
        .retain(|r| !(r.from.ends_with("#Runner.dispatch") && r.to.ends_with("#Queue.pop")));
    assert!(same_viewer(&w.index, &lossy, &explainer, &[]).is_err());
    // a symbol a view includes goes missing
    let mut dropped = index.clone();
    dropped.symbols.retain(|s| s.id != "src/queue.ts#Queue.pop");
    assert!(same_viewer(&w.index, &dropped, &explainer, &[]).is_err());
    // and pruning by the embedded files alone, without the explainer, is not enough
    let naive = prune(&w.model, &["src/worker.ts"], None).index;
    assert!(same_viewer(&w.index, &naive, &explainer, &[]).is_err());
}

// ─── pruneIndex: parents ────────────────────────────────────────────────────────────────────────

// C.spare is in the view and calls C.Inner.deep, which is not: the ghost stands for its highest parent that the
// view does not touch, C.Inner. Without that parent the chain would lead straight to C, and the ghost would be
// the method itself.
fn parents_world() -> (World, Value, Explainer) {
    let mut decl = small_decl();
    decl.refs
        .push(reference("c.ts#C.spare", "c.ts#C.Inner.deep", 24));
    let world = make_world(decl);
    let view = view_json(
        "view:v",
        &["sym:c.ts#C.spare"],
        json!({ "stubs": { "mode": "all" } }),
    );
    let explainer = explainer_with(json!({ "views": [view.clone()] }));
    (world, view, explainer)
}

#[test]
fn keeps_the_chain_so_the_ghost_is_the_same() {
    let (world, view, explainer) = parents_world();
    let index = prune(&world.model, &[], Some(&explainer))
        .index
        .into_owned();
    assert!(index.symbols.iter().any(|s| s.id == "c.ts#C.Inner"));
    let pruned_model = IndexModel::new(index.clone());
    let graph = |index: &IndexModel| {
        common::graph_of(
            &view,
            &ExplainerModel::new(&explainer, index),
            &DeriveOptions::default(),
        )
    };
    let full = graph(&world.model);
    assert_eq!(common::ids_of(&full["ghosts"]), ["ghost:sym:c.ts#C.Inner"]);
    assert_eq!(graph(&pruned_model), full);
    expect_same_viewer(&world.index, &index, &explainer, &[]);
}

#[test]
fn the_checker_sees_a_chain_that_is_cut() {
    let (world, _, explainer) = parents_world();
    let mut orphaned = prune(&world.model, &[], Some(&explainer))
        .index
        .into_owned();
    orphaned.symbols.retain(|s| s.id != "c.ts#C.Inner");
    assert!(same_viewer(&world.index, &orphaned, &explainer, &[]).is_err());
}

// ─── pruneIndex: a larger repository ────────────────────────────────────────────────────────────

fn larger() -> SyntheticRepo {
    synthetic_repo(11, 6, 8, 60)
}

#[test]
fn is_big_enough_to_mean_something() {
    let SyntheticRepo {
        world, explainer, ..
    } = larger();
    assert!(world.index.files.len() > 100);
    assert!(world.index.symbols.len() > 1000);
    assert!(world.index.refs.len() > 2000);
    let mut kinds: Vec<&str> = world
        .index
        .refs
        .iter()
        .map(|r| r.kind.as_str())
        .collect::<IndexSet<_>>()
        .into_iter()
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        [
            "call",
            "extends",
            "implements",
            "import",
            "read",
            "type-ref",
            "write"
        ]
    );
    // a directory the viewer cannot focus whole
    assert!(world.model.files_under("packages/big/src").len() > 50);
    // an explainer with content the checks below have to cover
    assert!(arr(explainer.get("views")).len() >= 6);
}

fn same_for_larger(files: impl Fn(&SyntheticRepo) -> Vec<String>) {
    let repo = larger();
    let files = files(&repo);
    let result = prune_index(
        &repo.world.model,
        &PruneOptions {
            files: &files,
            explainer: Some(&repo.explainer),
            both_ends: None,
        },
    )
    .unwrap();
    let stats = expect_same_viewer(&repo.world.index, &result.index, &repo.explainer, &files);
    // the comparison covered stubs, ghosts and code
    assert!(stats.edges > 500, "{stats:?}");
    assert!(stats.stubs > 500, "{stats:?}");
    assert!(stats.stub_code > 200, "{stats:?}");
    assert!(stats.ghosts > 300, "{stats:?}");
    assert!(stats.ranges > 500, "{stats:?}");
    assert!(stats.lookups > 500, "{stats:?}");
    assert!(stats.edits > 20, "{stats:?}");
    assert!(result.pruned);
    assert!(result.refs.kept < result.refs.total);
    assert!(result.symbols.kept < result.symbols.total);
}

#[test]
fn the_same_is_derived_with_nothing_embedded_embedded() {
    same_for_larger(|_| Vec::new());
}

#[test]
fn the_same_is_derived_with_the_files_of_the_anchors_embedded() {
    same_for_larger(|repo| repo.anchor_files.clone());
}

#[test]
fn the_same_is_derived_with_the_first_50_files_of_the_big_directory_and_the_anchors_embedded() {
    same_for_larger(|repo| {
        let mut files = repo.anchor_files.clone();
        files.extend(
            repo.world.model.files_under("packages/big/src")[..50]
                .iter()
                .cloned(),
        );
        files
    });
}

#[test]
fn has_nothing_to_prune_when_every_file_is_embedded() {
    let repo = larger();
    let files: Vec<&str> = repo
        .world
        .index
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    let result = prune(&repo.world.model, &files, Some(&repo.explainer));
    assert!(!result.pruned);
    assert!(
        matches!(result.index, Cow::Borrowed(index) if std::ptr::eq(index, repo.world.model.index()))
    );
}

#[test]
fn prunes_most_of_it_for_a_narrow_explainer_and_the_viewer_derives_the_same() {
    let SyntheticRepo { world, .. } = larger();
    let narrow = explainer_with(json!({
        "views": [view("view:one", &["file:packages/p1/src/f1.ts"])],
        "concepts": [stored(&concept("concept:c", vec![anchor(
            &world,
            json!({ "file": "packages/p1/src/f1.ts", "symbol": "Cp1_1", "role": "definition" }),
        )]))],
    }));
    let files = strings(&["packages/p1/src/f1.ts"]);
    let result = prune(&world.model, &["packages/p1/src/f1.ts"], Some(&narrow));
    assert!((result.refs.kept as f64) < result.refs.total as f64 * 0.1);
    assert!((result.symbols.kept as f64) < result.symbols.total as f64 * 0.2);
    expect_same_viewer(&world.index, &result.index, &narrow, &files);
}

#[test]
fn a_directory_over_the_focus_cap_needs_the_references_of_its_last_files_the_files_alone_are_not_enough(
) {
    let repo = larger();
    let big = repo.world.model.files_under("packages/big/src");
    let mut files = repo.anchor_files.clone();
    files.extend(big[..50].iter().cloned());
    let overview = ExplainerModel::new(&repo.explainer, &repo.world.model);
    let view = overview
        .view("view:overview")
        .filter(|view| str_field(view, "type") == Some("graph"))
        .expect("view:overview is a graph view");
    assert!(arr(view.get("include")).contains(&json!("dir:packages/big/src")));
    let shown = derive_graph(view, &overview, &DeriveOptions::default()).unwrap();
    assert!(!shown.stubs.is_empty());
    // pruning by the embedded files only: the view of the directory differs, for its last ten files are not there
    let paths: Vec<&str> = files.iter().map(String::as_str).collect();
    let naive = prune(&repo.world.model, &paths, None).index;
    assert!(same_viewer(&repo.world.index, &naive, &repo.explainer, &[]).is_err());
    // with the explainer it does not: that is the case "the first 50 files of the big directory" above
    assert!(
        prune(&repo.world.model, &paths, Some(&repo.explainer))
            .index
            .refs
            .len()
            > naive.refs.len()
    );
}

#[test]
fn is_deterministic() {
    let repo = larger();
    let again = larger();
    assert_eq!(again.world.index, repo.world.index);
    assert_eq!(again.explainer, repo.explainer);
    let other = synthetic_repo(12, 6, 8, 60);
    assert_ne!(other.world.index.refs, repo.world.index.refs);
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// `digest()` of golden.mts: the hash of the JSON text.
fn digest(value: &Value) -> String {
    xpl_core::hash_text(&value.to_string())
}

/// What golden.mts records of a synthetic index: digests of its files, symbols and references, and the counts.
fn shape(index: &SymbolIndex) -> Value {
    let files: Vec<Value> = index
        .files
        .iter()
        .map(|f| json!([f.path, f.language, f.hash, f.lines]))
        .collect();
    let symbols: Vec<Value> = index
        .symbols
        .iter()
        .map(|s| {
            json!([
                s.id,
                s.kind,
                s.range.start_line,
                s.range.end_line,
                s.hash,
                s.parent
            ])
        })
        .collect();
    let refs: Vec<Value> = index
        .refs
        .iter()
        .map(|r| json!([r.from, r.to, r.kind, r.site.start_line, r.resolution]))
        .collect();
    json!({
        "files": digest(&json!(files)),
        "symbols": digest(&json!(symbols)),
        "refs": digest(&json!(refs)),
        "counts": [index.files.len(), index.symbols.len(), index.refs.len()],
    })
}

/// The places in `full.refs` of the references `kept` holds, which are a part of them in the same order.
fn ref_positions(full: &SymbolIndex, kept: &SymbolIndex) -> Vec<usize> {
    let mut at = 0;
    kept.refs
        .iter()
        .map(|reference| {
            while full.refs[at] != *reference {
                at += 1;
            }
            at += 1;
            at - 1
        })
        .collect()
}

#[test]
fn the_synthetic_repository_and_what_prune_index_keeps_of_it_are_typescripts() {
    let expected = &common::golden_list("focus.cases.json", "synthetic")[0];
    let SyntheticRepo {
        world,
        explainer,
        anchor_files,
    } = larger();
    assert_eq!(shape(&world.index), expected["index"]);
    assert_eq!(
        shape(&synthetic_repo(12, 6, 8, 60).world.index),
        expected["other"]
    );
    assert_eq!(explainer.to_value(), expected["explainer"]);
    assert_eq!(json!(anchor_files), expected["anchorFiles"]);

    let big = world.model.files_under("packages/big/src");
    let mut with_big = anchor_files.clone();
    with_big.extend(big[..50].iter().cloned());
    let narrow =
        explainer_with(json!({ "views": [view("view:one", &["file:packages/p1/src/f1.ts"])] }));
    let runs: [(&str, Vec<String>, Option<&Explainer>); 5] = [
        ("nothing embedded", Vec::new(), Some(&explainer)),
        (
            "the files of the anchors",
            anchor_files.clone(),
            Some(&explainer),
        ),
        (
            "the first 50 files of the big directory and the anchors",
            with_big.clone(),
            Some(&explainer),
        ),
        ("the same without the explainer", with_big, None),
        (
            "a narrow explainer",
            strings(&["packages/p1/src/f1.ts"]),
            Some(&narrow),
        ),
    ];
    let answers = expected["prune"].as_array().expect("prune runs");
    assert_eq!(answers.len(), runs.len());
    for ((what, files, explainer), answer) in runs.iter().zip(answers) {
        assert_eq!(answer[0], *what);
        let result = prune_index(
            &world.model,
            &PruneOptions {
                files,
                explainer: *explainer,
                both_ends: None,
            },
        )
        .unwrap();
        let ids: Vec<&str> = result.index.symbols.iter().map(|s| s.id.as_str()).collect();
        let kept = json!([ids, ref_positions(&world.index, &result.index)]);
        let actual = json!({
            "pruned": result.pruned,
            "symbols": result.symbols,
            "refs": result.refs,
            "kept": digest(&kept),
        });
        assert_eq!(actual, answer[1], "{what}");
    }
}
