//! What `packages/core/test/prune-equivalence.ts` and `prune-repo.ts` hold, shared by `tests/prune.rs` and by
//! xpl-cli's `tests/bundle_data.rs` (as TypeScript's `bundle-prune.test.ts` imports them from core's tests):
//! [`expect_same_viewer`] (everything the viewer derives is the same with the full and with the pruned index) and
//! [`synthetic_repo`] (a larger repository with an explainer, made from a seeded generator that draws the same
//! numbers as TypeScript's).
//!
//! It needs core's `tests/common/mod.rs` as `crate::world`: `mod common; use common as world;` in a test file
//! of xpl-core, `#[path = "../../xpl-core/tests/common/mod.rs"] mod world;` elsewhere.

// each test file is its own crate and uses a part of this
#![allow(dead_code)]

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::world::{
    anchor, concept, edge_json, explainer_with, file, group_json, make_world, reference, stored,
    sym, view_json, RefDecl, SymbolDecl, World, WorldDecl,
};
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Value};
use xpl_core::util::{arr, cmp, set_field, str_field};
use xpl_core::{
    build_reverse_index, code_focus, collapse, collect_anchors, derive_graph, derived_edge_anchors,
    derived_edge_map, drill_in, element_id_for_symbol_id, expand_stub, parse_id, ref_to_edge_kind,
    view_candidates, AnchorRole, DeriveOptions, DerivedGraph, EdgeKind, Explainer, ExplainerModel,
    FileLanguage, FocusOptions, IndexModel, ParsedId, Range, ReferenceKind, Representation,
    Resolution, Stub, StubDirection, SymbolIndex, SymbolKind, DERIVED_EDGE_KINDS,
};

// ─── prune-equivalence.ts ───────────────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
pub struct Stats {
    /// `derive_graph` results compared (every variant of every graph view, and every edit).
    pub graphs: usize,
    /// What those graphs hold, added up: boxes, edges, stubs, ghosts.
    pub nodes: usize,
    pub edges: usize,
    pub stubs: usize,
    pub ghosts: usize,
    /// `code_focus` results compared, and the ranges they held.
    pub focus: usize,
    pub ranges: usize,
    /// Stubs whose code (what a click on the dashed edge shows) was compared.
    pub stub_code: usize,
    /// Reverse-index lookups compared.
    pub lookups: usize,
    /// Drill-ins, collapses and ghost expansions compared.
    pub edits: usize,
}

/// Edge kinds of the viewer's toggles, minus `reads`, which the pruning keeps only where a view draws it.
pub fn expansion_kinds() -> Vec<EdgeKind> {
    DERIVED_EDGE_KINDS
        .iter()
        .copied()
        .filter(|kind| *kind != EdgeKind::Reads)
        .collect()
}

pub fn stub_policies() -> [Option<Value>; 4] {
    [
        None,
        Some(json!({ "mode": "all" })),
        Some(json!({ "mode": "none" })),
        Some(json!({ "mode": "top", "max": 2 })),
    ]
}

/// The view as stored, then with each edge kind alone and all of them, each with every stub policy.
pub fn variants(view: &Value) -> Vec<(String, Value, bool)> {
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
pub fn element_ids(explainer: &Explainer, graphs: &[&DerivedGraph<'_>]) -> Vec<String> {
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
pub struct CodePiece {
    pub file: String,
    pub range: Option<Range>,
    pub role: Option<AnchorRole>,
}

/// Stubs of a variant whose code is compared: enough to cover every direction and kind, and quick.
pub const MAX_STUB_CODE: usize = 6;

/// The code behind a stub as the viewer works it out when the dashed edge is selected (`stubFocus` in the
/// viewer's derive.ts, which this follows): the sites of the references that cross the edge of the view there,
/// with what they lead to, and the anchors of the stored edges that leave the view there. It reads every
/// reference of the index that the stub's kinds allow, and does not care about `excludeFiles` or `hidden`.
pub fn stub_code(stub: &Stub, view: &Value, model: &ExplainerModel<'_>) -> Vec<CodePiece> {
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
pub fn embedded_target(id: &str, model: &ExplainerModel<'_>, embedded: &HashSet<&str>) -> bool {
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
pub fn check<T: PartialEq + std::fmt::Debug>(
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
pub fn same_viewer(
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
pub fn expect_same_viewer(
    full: &SymbolIndex,
    pruned: &SymbolIndex,
    explainer: &Explainer,
    embedded: &[String],
) -> Stats {
    same_viewer(full, pruned, explainer, embedded).unwrap_or_else(|error| panic!("{error}"))
}

// ─── prune-repo.ts ──────────────────────────────────────────────────────────────────────────────

/// mulberry32: a small seeded generator, as TypeScript's (`Math.imul`, `>>>`).
pub struct Random(pub u32);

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

pub struct Source {
    pub path: String,
    /// Name suffix of its symbols.
    pub name: String,
    pub pkg: String,
    pub callables: Vec<String>,
    pub variables: Vec<String>,
    pub types: Vec<String>,
    pub cls: String,
    pub iface: Option<String>,
}

pub const LINES: i64 = 100;

pub fn source_symbols(source: &mut Source, out: &mut Vec<SymbolDecl>) {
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

pub struct SyntheticRepo {
    pub world: World,
    pub explainer: Explainer,
    /// The files of every anchor of the explainer: the least a bundle embeds.
    pub anchor_files: Vec<String>,
}

/// TypeScript's `syntheticRepo({ seed, packages, filesPerPackage, bigFiles })`.
pub fn synthetic_repo(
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
    let flow = crate::world::with_over(
        stored(&crate::world::sequence_view(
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
        let concepts = json!([crate::world::with_over(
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

pub fn strs(ids: &[String]) -> Vec<&str> {
    ids.iter().map(String::as_str).collect()
}
