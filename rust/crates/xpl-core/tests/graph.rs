//! Port of `packages/core/test/graph.test.ts`: one test per `it(...)`, with the same literals.
//!
//! A graph is compared as the JSON `JSON.stringify` makes of TypeScript's (`common::derive`), so the
//! expectations read as they do in TypeScript. `tests/graph_golden.rs` compares with TypeScript itself.

mod common;

use common::{
    anchor, assert_match, by_id, derive, derive_in, edge_json, explainer_with, file, graph_of,
    group_json, ids_of as ids, jobrunner, jobrunner_decl, make_world, reference, sym, text_with,
    user, view_json, World, WorldDecl,
};
use indexmap::IndexSet;
use serde_json::{json, Value};
use xpl_core::{
    collapse, default_include, derived_edge_anchors, drill_children, drill_in, expand_stub, repr,
    single_child_chain, DeriveOptions, EdgeKind, ExplainerModel, FileLanguage, Range, Reference,
    ReferenceKind, Resolution, SymbolKind, MAX_DERIVED_ANCHORS,
};

const RUNNER: &str = "file:src/runner.ts";
const QUEUE: &str = "file:src/queue.ts";
const WORKER: &str = "file:src/worker.ts";
const METRICS: &str = "file:src/metrics.ts";
const SLEEP: &str = "file:src/util/sleep.ts";
const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
const START: &str = "sym:src/runner.ts#Runner.start";
const POP: &str = "sym:src/queue.ts#Queue.pop";
const REQUEUE: &str = "sym:src/queue.ts#Queue.requeue";
const FILES: [&str; 5] = [RUNNER, QUEUE, WORKER, METRICS, SLEEP];

fn set(ids: &[&str]) -> IndexSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn none() -> Value {
    json!({})
}

/// The values of one key of every entry of a list.
fn field<'v>(list: &'v Value, key: &str) -> Vec<&'v Value> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|entry| &entry[key])
        .collect()
}

/// The anchors of an edge with this role.
fn with_role<'v>(edge: &'v Value, role: &str) -> Vec<&'v Value> {
    edge["anchors"]
        .as_array()
        .expect("anchors")
        .iter()
        .filter(|a| a["role"] == role)
        .collect()
}

fn pairs(edges: &Value) -> Vec<[&str; 2]> {
    edges
        .as_array()
        .expect("edges")
        .iter()
        .map(|e| [e["from"].as_str().unwrap(), e["to"].as_str().unwrap()])
        .collect()
}

// ─── repr ───────────────────────────────────────────────────────────────────────────────────────

fn repr_parts() -> Value {
    json!({ "nodes": [
        group_json("grp:scheduling", &[RUNNER, QUEUE], none()),
        group_json("grp:core", &["grp:scheduling", WORKER], none()),
        group_json("grp:sym", &[POP], none()),
    ] })
}

/// `repr(x, new Set(include), m)` in the model of the `repr` tests.
fn repr_in(parts: Value, x: &str, include: &[&str]) -> Option<String> {
    let w = jobrunner();
    let explainer = explainer_with(parts);
    let m = ExplainerModel::new(&explainer, &w.model);
    repr(x, &set(include), &m)
}

fn r(x: &str, include: &[&str]) -> Option<String> {
    repr_in(repr_parts(), x, include)
}

fn some(id: &str) -> Option<String> {
    Some(id.to_string())
}

#[test]
fn repr_returns_the_nearest_included_element_on_the_structural_chain() {
    assert_eq!(r("sym:src/queue.ts#Queue.pop", &[QUEUE]), some(QUEUE));
    assert_eq!(
        r(
            "sym:src/queue.ts#Queue.pop",
            &[QUEUE, "sym:src/queue.ts#Queue"]
        ),
        some("sym:src/queue.ts#Queue")
    );
    assert_eq!(r("sym:src/queue.ts#Queue.pop", &[POP, QUEUE]), some(POP));
    assert_eq!(
        r("sym:src/queue.ts#Queue.pop", &["dir:src"]),
        some("dir:src")
    );
    assert_eq!(r("sym:src/queue.ts#Queue.pop", &["repo"]), some("repo"));
}

#[test]
fn repr_is_undefined_for_elements_outside_the_view() {
    assert_eq!(r("sym:src/queue.ts#Queue.pop", &[RUNNER]), None);
    assert_eq!(r("sym:src/queue.ts#Queue.pop", &[]), None);
    assert_eq!(r("dir:src", &[RUNNER]), None); // a container is not in its child
}

/// TypeScript takes a set or an array; the port takes the set.
#[test]
fn repr_accepts_an_array_as_the_include_list() {
    assert_eq!(r(QUEUE, &[QUEUE]), some(QUEUE));
}

#[test]
fn repr_uses_an_included_group_when_an_element_on_the_chain_is_a_member() {
    assert_eq!(r(RUNNER, &["grp:scheduling"]), some("grp:scheduling"));
    assert_eq!(r(DISPATCH, &["grp:scheduling"]), some("grp:scheduling"));
    assert_eq!(r(WORKER, &["grp:scheduling"]), None);
    assert_eq!(r(POP, &["grp:sym"]), some("grp:sym"));
}

#[test]
fn repr_prefers_the_element_itself_over_a_group_and_the_nearer_level_over_a_group_above() {
    assert_eq!(r(QUEUE, &[QUEUE, "grp:scheduling"]), some(QUEUE));
    // Queue.pop: the file is included and so is the group that contains the file -> the file wins
    assert_eq!(r(POP, &[QUEUE, "grp:scheduling"]), some(QUEUE));
    // ...but a group that contains the symbol itself is found first
    assert_eq!(r(POP, &[QUEUE, "grp:sym"]), some("grp:sym"));
}

#[test]
fn repr_follows_nested_groups() {
    assert_eq!(r(QUEUE, &["grp:core"]), some("grp:core"));
    assert_eq!(
        r(QUEUE, &["grp:core", "grp:scheduling"]),
        some("grp:scheduling")
    );
    assert_eq!(r(WORKER, &["grp:core"]), some("grp:core"));
}

#[test]
fn repr_picks_the_first_included_group_by_id_when_several_contain_the_element() {
    let two = || json!({ "nodes": [group_json("grp:b", &[QUEUE], none()), group_json("grp:a", &[QUEUE], none())] });
    assert_eq!(repr_in(two(), QUEUE, &["grp:a", "grp:b"]), some("grp:a"));
    assert_eq!(repr_in(two(), QUEUE, &["grp:b"]), some("grp:b"));
}

// ─── deriveGraph: nodes ─────────────────────────────────────────────────────────────────────────

#[test]
fn nodes_lists_included_nodes_with_labels_and_kinds_sorted_by_id() {
    let d = derive(&[WORKER, QUEUE, DISPATCH], none(), none());
    assert_eq!(
        d.graph["nodes"],
        json!([
            { "id": QUEUE, "label": "queue.ts", "kind": "file", "container": false },
            { "id": WORKER, "label": "worker.ts", "kind": "file", "container": false },
            {
                "id": DISPATCH,
                "label": "Runner.dispatch",
                "kind": "symbol",
                "symbolKind": "method",
                "container": false,
            },
        ])
    );
}

#[test]
fn nodes_marks_containers_and_gives_every_node_its_render_parent() {
    let d = derive(&[RUNNER, DISPATCH, START, QUEUE, "dir:src"], none(), none());
    assert_match(
        d.get("nodes", DISPATCH),
        &json!({ "parent": RUNNER, "container": false }),
    );
    assert_match(d.get("nodes", START), &json!({ "parent": RUNNER }));
    assert_match(
        d.get("nodes", RUNNER),
        &json!({ "parent": "dir:src", "container": true }),
    );
    assert_match(d.get("nodes", QUEUE), &json!({ "parent": "dir:src" }));
    assert_match(d.get("nodes", "dir:src"), &json!({ "container": true }));
    assert_eq!(d.get("nodes", "dir:src").get("parent"), None);
}

#[test]
fn nodes_puts_a_node_inside_the_nearest_included_ancestor_skipping_levels_that_are_not_included() {
    let d = derive(&["dir:src", DISPATCH], none(), none());
    assert_eq!(d.get("nodes", DISPATCH)["parent"], "dir:src");
}

#[test]
fn nodes_checks_groups_at_a_nodes_own_level_before_moving_to_its_structural_parent() {
    let g = group_json("grp:g", &[QUEUE], none());
    let d = derive(
        &["dir:src", "grp:g", QUEUE],
        none(),
        json!({ "nodes": [g] }),
    );
    assert_eq!(d.get("nodes", QUEUE)["parent"], "grp:g"); // not dir:src
    assert_match(
        d.get("nodes", "grp:g"),
        &json!({ "container": true, "kind": "group" }),
    );
    assert_eq!(d.get("nodes", "grp:g").get("parent"), None); // stored parent is repo
    assert_eq!(d.get("nodes", "dir:src")["container"], false);
    let in_src = derive(
        &["dir:src", "grp:g", QUEUE],
        none(),
        json!({ "nodes": [group_json("grp:g", &[QUEUE], json!({ "parent": "dir:src" }))] }),
    );
    assert_eq!(in_src.get("nodes", "grp:g")["parent"], "dir:src");
    assert_eq!(in_src.get("nodes", "dir:src")["container"], true);
}

#[test]
fn nodes_nests_groups() {
    let d = derive(
        &["grp:core", "grp:scheduling", QUEUE],
        none(),
        json!({ "nodes": [
            group_json("grp:scheduling", &[QUEUE], none()),
            group_json("grp:core", &["grp:scheduling", WORKER], none()),
        ] }),
    );
    assert_eq!(d.get("nodes", QUEUE)["parent"], "grp:scheduling");
    assert_match(
        d.get("nodes", "grp:scheduling"),
        &json!({ "parent": "grp:core", "container": true }),
    );
    assert_match(d.get("nodes", "grp:core"), &json!({ "container": true }));
}

#[test]
fn nodes_breaks_group_cycles_instead_of_looping() {
    let d = derive(
        &["grp:a", "grp:b"],
        none(),
        json!({ "nodes": [group_json("grp:a", &["grp:b"], none()), group_json("grp:b", &["grp:a"], none())] }),
    );
    let without_parent = d.graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n.get("parent").is_none())
        .count();
    assert_eq!(without_parent, 1);
}

#[test]
fn nodes_ignores_include_entries_that_do_not_exist_and_duplicates() {
    let d = derive(
        &[
            "file:src/nope.ts",
            QUEUE,
            QUEUE,
            "concept:x",
            "sym:src/queue.ts#Nope",
        ],
        none(),
        none(),
    );
    assert_eq!(ids(&d.graph["nodes"]), [QUEUE]);
}

#[test]
fn nodes_has_no_nodes_edges_stubs_or_ghosts_for_an_empty_include() {
    assert_eq!(
        derive(&[], none(), none()).graph,
        json!({ "nodes": [], "edges": [], "stubs": [], "ghosts": [] })
    );
}

// ─── deriveGraph: derived edges ─────────────────────────────────────────────────────────────────

#[test]
fn derived_edges_aggregates_references_per_kind_from_to_with_count_resolution_and_anchors() {
    let d = derive(&FILES, none(), none());
    let e = d.get("edges", &format!("edge:calls:{RUNNER}->{QUEUE}"));
    assert_match(
        e,
        &json!({
            "from": RUNNER,
            "to": QUEUE,
            "kind": "calls",
            "count": 4,
            "resolution": "precise",
            "stored": false,
        }),
    );
    assert_eq!(e.get("label"), None);
    let sites = with_role(e, "call-site");
    let lines: Vec<&Value> = sites
        .iter()
        .map(|a| &a["resolved"]["range"]["startLine"])
        .collect();
    assert_eq!(lines, [46, 68, 76, 80]);
    assert_match(
        sites[2],
        &json!({
            "file": "src/runner.ts",
            "symbol": "Runner.dispatch",
            "span": { "from": 34, "to": 36 },
            "hash": "",
            "resolved": { "commit": "c1", "range": { "startLine": 76, "endLine": 78 }, "status": "ok" },
        }),
    );
    let defs = with_role(e, "definition");
    let symbols: Vec<&Value> = defs.iter().map(|a| &a["symbol"]).collect();
    assert_eq!(
        symbols,
        [
            "Queue.pop",
            "Queue.requeue",
            "Queue.ack",
            "Queue.deadLetter"
        ]
    );
    assert_match(
        defs[1],
        &json!({
            "file": "src/queue.ts",
            "hash": d.world.model.symbol("src/queue.ts#Queue.requeue").unwrap().hash,
            "resolved": { "range": { "startLine": 17, "endLine": 30 }, "status": "ok" },
        }),
    );
    assert_eq!(e["anchors"].as_array().unwrap().len(), 8);
}

#[test]
fn derived_edges_keeps_uniform_reference_resolution() {
    let d = derive(&FILES, none(), none());
    assert_eq!(
        d.get("edges", &format!("edge:calls:{RUNNER}->{SLEEP}"))["resolution"],
        "heuristic"
    );
    assert_eq!(
        d.get("edges", &format!("edge:calls:{WORKER}->{SLEEP}"))["resolution"],
        "precise"
    );
}

#[test]
fn derived_edges_marks_grouped_precise_and_heuristic_references_mixed_regardless_of_order() {
    let refs = vec![
        reference(
            "src/runner.ts#Runner.dispatch",
            "src/queue.ts#Queue.pop",
            46,
        )
        .resolution(Resolution::Precise),
        reference(
            "src/runner.ts#Runner.dispatch",
            "src/queue.ts#Queue.ack",
            68,
        )
        .resolution(Resolution::Heuristic),
    ];
    let reversed: Vec<_> = refs.iter().rev().cloned().collect();
    for ordered in [refs, reversed] {
        let world = make_world(WorldDecl {
            refs: ordered,
            ..jobrunner_decl()
        });
        let d = derive_in(world, &FILES, none(), none());
        let seen: Vec<Value> = d.graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| json!({ "count": e["count"], "resolution": e["resolution"] }))
            .collect();
        assert_eq!(seen, [json!({ "count": 2, "resolution": "mixed" })]);
    }
}

#[test]
fn derived_edges_uses_the_default_kinds_and_skips_edges_inside_a_single_node() {
    let d = derive(&FILES, none(), none());
    assert_eq!(
        ids(&d.graph["edges"]),
        [
            format!("edge:calls:{RUNNER}->{QUEUE}"),
            format!("edge:calls:{RUNNER}->{SLEEP}"),
            format!("edge:calls:{RUNNER}->{WORKER}"),
            format!("edge:calls:{WORKER}->{SLEEP}"),
        ]
    );
    // dispatch -> backoffDelay and start -> dispatch stay inside file:src/runner.ts
}

#[test]
fn derived_edges_maps_reference_kinds_call_calls_import_imports_module_scope_lifts_to_the_file_type_ref_references(
) {
    let d = derive(
        &FILES,
        json!({ "edgeKinds": ["imports", "references"] }),
        none(),
    );
    assert_eq!(
        ids(&d.graph["edges"]),
        [
            format!("edge:imports:{RUNNER}->{QUEUE}"),
            format!("edge:imports:{RUNNER}->{WORKER}"),
            format!("edge:references:{METRICS}->{QUEUE}"),
        ]
    );
    let all = derive(
        &FILES,
        json!({ "edgeKinds": ["calls", "imports", "references", "reads", "writes", "extends", "implements"] }),
        none(),
    );
    assert_eq!(all.graph["edges"].as_array().unwrap().len(), 7);
}

#[test]
fn derived_edges_lets_opts_edge_kinds_override_the_views_kinds() {
    let w = jobrunner();
    let view = view_json("view:v", &FILES, json!({ "edgeKinds": ["imports"] }));
    let explainer = explainer_with(json!({ "views": [view.clone()] }));
    let m = ExplainerModel::new(&explainer, &w.model);
    let with = |kinds: Option<&[EdgeKind]>| {
        graph_of(
            &view,
            &m,
            &DeriveOptions {
                edge_kinds: kinds,
                text: None,
            },
        )
    };
    assert_eq!(ids(&with(None)["edges"]).len(), 2);
    assert_eq!(
        ids(&with(Some(&[EdgeKind::References]))["edges"]),
        [format!("edge:references:{METRICS}->{QUEUE}")]
    );
    assert_eq!(with(Some(&[]))["edges"], json!([]));
}

#[test]
fn derived_edges_lifts_symbol_references_to_whichever_level_the_view_shows() {
    let d = derive(&[DISPATCH, POP, REQUEUE, WORKER], none(), none());
    assert_eq!(
        ids(&d.graph["edges"]),
        [
            format!("edge:calls:{DISPATCH}->{WORKER}"),
            format!("edge:calls:{DISPATCH}->{POP}"),
            format!("edge:calls:{DISPATCH}->{REQUEUE}"),
        ]
    );
    let requeue = d.graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["to"] == REQUEUE)
        .unwrap();
    assert_eq!(requeue["count"], 1);
    assert_eq!(
        field(&requeue["anchors"], "role"),
        ["call-site", "definition"]
    );
}

#[test]
fn derived_edges_draws_an_edge_from_a_nested_node_to_another_box_but_none_to_its_own_container() {
    let d = derive(&[RUNNER, DISPATCH, QUEUE], none(), none());
    let pairs = pairs(&d.graph["edges"]);
    assert!(pairs.contains(&[DISPATCH, QUEUE]));
    // dispatch -> backoffDelay lifts to file:src/runner.ts, the box dispatch is drawn in: no arrow
    assert!(!pairs.contains(&[DISPATCH, RUNNER]));
    assert!(!pairs.contains(&[RUNNER, DISPATCH]));
}

fn of_kind<'v>(graph: &'v Value, kind: &str) -> Option<&'v Value> {
    graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == kind)
}

#[test]
fn derived_edges_draws_a_call_through_an_interface_to_the_box_of_its_one_implementation_outside_tests(
) {
    // Go: the runner declares the interface it calls; the queue implements it without importing the runner
    let world = || {
        make_world(WorldDecl {
            files: vec![
                file("runner/runner.go")
                    .lines(20)
                    .language(FileLanguage::Go),
                file("runner/runner_test.go")
                    .lines(10)
                    .language(FileLanguage::Go),
                file("queue/queue.go").lines(20).language(FileLanguage::Go),
            ],
            symbols: vec![
                sym("runner/runner.go#JobQueue", 1, 3).kind(SymbolKind::Interface),
                sym("runner/runner.go#JobQueue.Pop", 2, 2).kind(SymbolKind::Method),
                sym("runner/runner.go#Runner.Dispatch", 5, 15).kind(SymbolKind::Method),
                sym("queue/queue.go#Queue", 1, 3).kind(SymbolKind::Class),
                sym("queue/queue.go#Queue.Pop", 5, 12).kind(SymbolKind::Method),
                sym("runner/runner_test.go#fakeQueue", 1, 3).kind(SymbolKind::Class),
                sym("runner/runner_test.go#fakeQueue.Pop", 5, 8).kind(SymbolKind::Method),
            ],
            refs: vec![
                reference("queue/queue.go#Queue", "runner/runner.go#JobQueue", 1)
                    .kind(ReferenceKind::Implements),
                reference(
                    "runner/runner_test.go#fakeQueue",
                    "runner/runner.go#JobQueue",
                    1,
                )
                .kind(ReferenceKind::Implements),
                reference(
                    "runner/runner.go#Runner.Dispatch",
                    "runner/runner.go#JobQueue.Pop",
                    7,
                )
                .resolution(Resolution::Heuristic),
            ],
            ..Default::default()
        })
    };
    let files = ["file:runner/runner.go", "file:queue/queue.go"];
    let d = derive_in(world(), &files, none(), none());
    let call = of_kind(&d.graph, "calls").unwrap();
    assert_match(
        call,
        &json!({
            "from": "file:runner/runner.go",
            "to": "file:queue/queue.go",
            "count": 1,
            "resolution": "heuristic",
        }),
    );
    // the code link is the call site in the runner, and the code that runs
    let links: Vec<Value> = call["anchors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| json!([a["role"], a["file"], a["symbol"]]))
        .collect();
    assert_eq!(
        links,
        [
            json!(["call-site", "runner/runner.go", "Runner.Dispatch"]),
            json!(["definition", "queue/queue.go", "Queue.Pop"]),
        ]
    );
    // the implements arrow stays, in its own direction
    assert!(ids(&d.graph["edges"])
        .contains(&"edge:implements:file:queue/queue.go->file:runner/runner.go"));
    // between two files it says what is true: the queue implements an interface in the runner's file,
    // not "queue.go implements runner.go"; between the types themselves it stays "implements"
    let lifted = of_kind(&d.graph, "implements").unwrap();
    assert_eq!(lifted["label"], "implements an interface in");
    let types = derive_in(
        world(),
        &["sym:queue/queue.go#Queue", "sym:runner/runner.go#JobQueue"],
        none(),
        none(),
    );
    assert_eq!(
        of_kind(&types.graph, "implements").unwrap().get("label"),
        None
    );
}

#[test]
fn derived_edges_names_a_go_structs_embedded_type_with_embeds_since_go_has_no_inheritance_other_languages_keep_extends(
) {
    let world = || {
        make_world(WorldDecl {
            files: vec![
                file("runner/runner.go")
                    .lines(10)
                    .language(FileLanguage::Go),
                file("queue/queue.go").lines(10).language(FileLanguage::Go),
                file("src/a.ts").lines(10),
                file("src/b.ts").lines(10),
            ],
            symbols: vec![
                sym("runner/runner.go#recording", 1, 3).kind(SymbolKind::Class),
                sym("queue/queue.go#Queue", 1, 3).kind(SymbolKind::Class),
                sym("src/a.ts#Child", 1, 3).kind(SymbolKind::Class),
                sym("src/b.ts#Parent", 1, 3).kind(SymbolKind::Class),
            ],
            refs: vec![
                reference("runner/runner.go#recording", "queue/queue.go#Queue", 2)
                    .kind(ReferenceKind::Extends),
                reference("src/a.ts#Child", "src/b.ts#Parent", 1).kind(ReferenceKind::Extends),
            ],
            ..Default::default()
        })
    };
    let label = |include: &[&str]| -> Value {
        let d = derive_in(world(), include, none(), none());
        of_kind(&d.graph, "extends")
            .unwrap()
            .get("label")
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert_eq!(
        label(&["sym:runner/runner.go#recording", "sym:queue/queue.go#Queue"]),
        "embeds"
    );
    assert_eq!(
        label(&["file:runner/runner.go", "file:queue/queue.go"]),
        "embeds a type in"
    );
    assert_eq!(
        label(&["sym:src/a.ts#Child", "sym:src/b.ts#Parent"]),
        Value::Null
    );
    assert_eq!(
        label(&["file:src/a.ts", "file:src/b.ts"]),
        "extends a type in"
    );
}

#[test]
fn derived_edges_aggregates_through_a_group_and_skips_edges_internal_to_it() {
    let d = derive(
        &["grp:scheduling", WORKER],
        none(),
        json!({ "nodes": [group_json("grp:scheduling", &[RUNNER, QUEUE], none())] }),
    );
    assert_eq!(
        ids(&d.graph["edges"]),
        [format!("edge:calls:grp:scheduling->{WORKER}")]
    );
    assert_match(&d.graph["edges"][0], &json!({ "count": 1 }));
}

/// The job runner with its references in the opposite order.
fn reversed_jobrunner() -> World {
    let w = jobrunner();
    make_world(WorldDecl {
        commit: None,
        files: w
            .index
            .files
            .iter()
            .map(|f| file(&f.path).text(&w.texts[&f.path]).language(f.language))
            .collect(),
        symbols: w
            .index
            .symbols
            .iter()
            .map(|s| sym(&s.id, s.range.start_line, s.range.end_line).kind(s.kind))
            .collect(),
        refs: w
            .index
            .refs
            .iter()
            .rev()
            .map(|r| {
                reference(&r.from, &r.to, r.site.start_line)
                    .kind(r.kind)
                    .end_line(r.site.end_line)
                    .resolution(r.resolution)
            })
            .collect(),
    })
}

#[test]
fn derived_edges_is_deterministic_same_graph_whatever_the_order_of_refs_and_include() {
    let a = derive(&FILES, none(), none()).graph;
    let backwards: Vec<&str> = FILES.iter().rev().copied().collect();
    let b = derive_in(reversed_jobrunner(), &backwards, none(), none()).graph;
    assert_eq!(b, a);
}

#[test]
fn derived_edges_caps_derived_anchors_at_50_sites_and_50_definitions_and_counts_every_reference() {
    let n = 60;
    let mut symbols = vec![sym("a.ts#f", 1, 200).kind(SymbolKind::Function)];
    symbols.extend(
        (0..n).map(|i| sym(&format!("b.ts#t{i}"), 1 + i * 5, 5 + i * 5).kind(SymbolKind::Function)),
    );
    let big = make_world(WorldDecl {
        files: vec![
            file("a.ts").text(&text_with(400, &[])),
            file("b.ts").text(&text_with(400, &[])),
        ],
        symbols,
        refs: (0..n)
            .map(|i| reference("a.ts#f", &format!("b.ts#t{i}"), 3 + i))
            .collect(),
        ..Default::default()
    });
    let d = derive_in(big, &["file:a.ts", "file:b.ts"], none(), none());
    let e = &d.graph["edges"][0];
    assert_eq!(e["count"], 60);
    assert_eq!(with_role(e, "call-site").len(), MAX_DERIVED_ANCHORS);
    assert_eq!(with_role(e, "definition").len(), MAX_DERIVED_ANCHORS);
    let lines: Vec<&Value> = with_role(e, "call-site")
        .iter()
        .map(|a| &a["resolved"]["range"]["startLine"])
        .collect();
    assert_eq!(lines[0], 3);
    assert_eq!(lines[49], 52);
}

#[test]
fn derived_edges_derived_edge_anchors_handles_module_scope_targets_whole_file_and_skips_unknown_ends(
) {
    let w = jobrunner();
    let mut refs: Vec<Reference> = w
        .index
        .refs
        .iter()
        .filter(|r| r.kind == ReferenceKind::Import && r.to.ends_with("#Queue"))
        .cloned()
        .collect();
    refs.push(Reference {
        provider: None,
        from: "nowhere.ts#x".to_string(),
        to: "src/queue.ts#".to_string(),
        kind: ReferenceKind::Import,
        site: Range::lines(1, 1),
        resolution: Resolution::Precise,
    });
    let anchors = json!(derived_edge_anchors(&refs, &w.model));
    // site: the module-scope import in runner.ts (no symbol); definitions: the whole file, then Queue
    assert_match(
        &anchors[0],
        &json!({ "file": "src/runner.ts", "role": "usage", "span": { "from": 1, "to": 1 } }),
    );
    assert_eq!(anchors[0].get("symbol"), None);
    assert_eq!(
        field(&anchors, "role"),
        ["usage", "definition", "definition"]
    );
    assert_match(
        &anchors[1],
        &json!({
            "file": "src/queue.ts",
            "hash": w.model.file("src/queue.ts").unwrap().hash,
            "resolved": { "range": { "startLine": 1, "endLine": 60 } },
        }),
    );
    assert_eq!(anchors[1].get("symbol"), None);
    assert_match(
        &anchors[2],
        &json!({ "file": "src/queue.ts", "symbol": "Queue" }),
    );
}

// ─── deriveGraph: stored edges ──────────────────────────────────────────────────────────────────

fn stored_edge() -> Value {
    edge_json(
        "edge:job-completed",
        WORKER,
        METRICS,
        vec![],
        json!({ "label": "job.completed", "summary": "event bus" }),
    )
}

#[test]
fn stored_edges_shows_stored_edges_whatever_their_kind_through_repr() {
    let d = derive(
        &[WORKER, METRICS],
        none(),
        json!({ "edges": [stored_edge()] }),
    );
    assert_eq!(
        d.graph["edges"],
        json!([{
            "id": "edge:job-completed",
            "from": WORKER,
            "to": METRICS,
            "kind": "emits",
            "label": "job.completed",
            "summary": "event bus",
            "count": 1,
            "resolution": "llm",
            "stored": true,
            "anchors": [],
        }])
    );
}

#[test]
fn stored_edges_lifts_stored_edges_to_the_represented_ends_and_skips_them_when_both_ends_coincide()
{
    let g = || group_json("grp:g", &[WORKER, METRICS], none());
    assert_eq!(
        derive(
            &["grp:g"],
            none(),
            json!({ "nodes": [g()], "edges": [stored_edge()] })
        )
        .graph["edges"],
        json!([])
    );
    let lifted = derive(
        &["grp:g", QUEUE],
        none(),
        json!({ "nodes": [g()], "edges": [edge_json("edge:x", WORKER, QUEUE, vec![], none())] }),
    )
    .graph;
    assert_match(
        &lifted["edges"][0],
        &json!({ "from": "grp:g", "to": QUEUE }),
    );
}

#[test]
fn stored_edges_keeps_a_stored_edge_of_an_element_to_itself_recursion_drawn_on_its_own_box_only() {
    let looped = || {
        edge_json(
            "edge:loop",
            WORKER,
            WORKER,
            vec![],
            json!({ "label": "recurses" }),
        )
    };
    let shown = derive(&[WORKER], none(), json!({ "edges": [looped()] })).graph;
    assert_match(
        &shown["edges"],
        &json!([{ "id": "edge:loop", "from": WORKER, "to": WORKER }]),
    );
    // lifted to a group that stands for it, it is no loop of the group
    let g = group_json("grp:g", &[WORKER, METRICS], none());
    assert_eq!(
        derive(
            &["grp:g"],
            none(),
            json!({ "nodes": [g], "edges": [looped()] })
        )
        .graph["edges"],
        json!([])
    );
}

#[test]
fn stored_edges_draws_a_call_of_a_symbol_to_itself_recursion_as_a_loop_on_its_box_and_nothing_on_a_box_around_it(
) {
    let world = || {
        make_world(WorldDecl {
            files: vec![file("src/t.ts").lines(20)],
            symbols: vec![
                sym("src/t.ts#fact", 1, 3),
                sym("src/t.ts#walk", 5, 9),
                sym("src/t.ts#walk.inner", 6, 8),
            ],
            refs: vec![
                reference("src/t.ts#fact", "src/t.ts#fact", 2),
                reference("src/t.ts#walk.inner", "src/t.ts#walk.inner", 7),
                reference("src/t.ts#fact", "src/t.ts#fact", 2).kind(ReferenceKind::Read),
            ],
            ..Default::default()
        })
    };
    let edges =
        |include: &[&str]| derive_in(world(), include, none(), none()).graph["edges"].clone();
    assert_match(
        &edges(&["sym:src/t.ts#fact"]),
        &json!([{ "from": "sym:src/t.ts#fact", "to": "sym:src/t.ts#fact", "kind": "calls", "count": 1 }]),
    );
    // `walk` stands for `walk.inner`: the inner function's recursion is no loop of `walk`
    assert_eq!(edges(&["sym:src/t.ts#walk"]), json!([]));
    assert_eq!(edges(&["file:src/t.ts"]), json!([]));
}

#[test]
fn stored_edges_reports_resolution_from_the_edges_provenance() {
    let d = derive(
        &[WORKER, METRICS],
        none(),
        json!({ "edges": [
            edge_json("edge:a", WORKER, METRICS, vec![], json!({ "provenance": user() })),
            edge_json("edge:b", WORKER, METRICS, vec![], json!({ "provenance": { "origin": "static" } })),
        ] }),
    );
    let seen: Vec<Value> = d.graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| json!([e["id"], e["resolution"]]))
        .collect();
    assert_eq!(
        seen,
        [json!(["edge:a", "user"]), json!(["edge:b", "static"])]
    );
}

#[test]
fn stored_edges_produces_stubs_when_one_end_is_outside() {
    let d = derive(
        &[WORKER],
        json!({ "edgeKinds": [] }),
        json!({ "edges": [stored_edge()] }),
    );
    assert_eq!(d.graph["edges"], json!([]));
    assert_eq!(
        d.graph["stubs"],
        json!([{
            "id": format!("stub:out:{WORKER}->ghost:{METRICS}"),
            "direction": "out",
            "inside": WORKER,
            "ghost": METRICS,
            "ghostLabel": "metrics.ts",
            "targets": [
                { "target": METRICS, "label": "metrics.ts", "kind": "file", "count": 1, "kinds": ["emits"] },
            ],
            "kinds": ["emits"],
            "count": 1,
        }])
    );
    let incoming = derive(
        &[METRICS],
        json!({ "edgeKinds": [] }),
        json!({ "edges": [stored_edge()] }),
    );
    assert_match(
        &incoming.graph["stubs"],
        &json!([{ "direction": "in", "inside": METRICS, "ghost": WORKER }]),
    );
}

#[test]
fn stored_edges_skips_stored_edges_whose_ends_do_not_exist() {
    let d = derive(
        &[WORKER],
        json!({ "edgeKinds": [] }),
        json!({ "edges": [edge_json("edge:z", WORKER, "file:src/nope.ts", vec![], none())] }),
    );
    assert_eq!(d.graph["edges"], json!([]));
    assert_eq!(d.graph["stubs"], json!([]));
}

#[test]
fn stored_edges_overlays_a_stored_edge_on_the_derived_edge_with_the_same_id_no_duplicate() {
    let w = jobrunner();
    let id = format!("edge:calls:{RUNNER}->{QUEUE}");
    let a = anchor(
        &w,
        json!({
            "file": "src/runner.ts",
            "symbol": "Runner.dispatch",
            "span": { "from": 34, "to": 36 },
            "role": "call-site",
        }),
    );
    let overlay = edge_json(
        &id,
        RUNNER,
        QUEUE,
        vec![a.clone()],
        json!({ "kind": "calls", "label": "requeue with backoff", "summary": "Failed jobs go back." }),
    );
    let d = derive(&[RUNNER, QUEUE], none(), json!({ "edges": [overlay] }));
    let same: Vec<&Value> = d.graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["id"] == id.as_str())
        .collect();
    assert_eq!(same.len(), 1);
    assert_match(
        same[0],
        &json!({
            "label": "requeue with backoff",
            "summary": "Failed jobs go back.",
            "stored": true,
            "count": 4,
            "resolution": "precise",
            "kind": "calls",
        }),
    );
    assert_eq!(same[0]["anchors"], json!([a]));
    // an overlay without anchors keeps the derived anchors, and an empty label is not a label
    let bare = derive(
        &[RUNNER, QUEUE],
        none(),
        json!({ "edges": [edge_json(&id, RUNNER, QUEUE, vec![], json!({ "kind": "calls", "label": "" }))] }),
    );
    let bare = bare.get("edges", &id);
    assert_eq!(bare["anchors"].as_array().unwrap().len(), 8);
    assert_eq!(bare.get("label"), None);
    assert_eq!(bare["stored"], true);
}

#[test]
fn stored_edges_shows_a_stored_edge_with_a_derived_form_id_that_no_reference_backs_as_its_own_edge()
{
    let id = format!("edge:calls:{WORKER}->{METRICS}");
    let d = derive(
        &[WORKER, METRICS],
        none(),
        json!({ "edges": [edge_json(&id, WORKER, METRICS, vec![], json!({ "kind": "calls" }))] }),
    );
    assert_match(
        &d.graph["edges"],
        &json!([{ "id": id, "count": 1, "stored": true, "resolution": "llm" }]),
    );
}

// ─── deriveGraph: stubs and ghosts ──────────────────────────────────────────────────────────────

#[test]
fn stubs_creates_a_stub_for_a_reference_that_leaves_the_view_ghosting_the_highest_ancestor_without_included_nodes(
) {
    let d = derive(&[RUNNER, DISPATCH, START, QUEUE], none(), none());
    assert_eq!(
        d.graph["stubs"],
        json!([
            {
                "id": format!("stub:out:{DISPATCH}->ghost:dir:src/util"),
                "direction": "out",
                "inside": DISPATCH,
                "ghost": "dir:src/util", // sleep.ts is alone in src/util, which holds no included node
                "ghostLabel": "util",
                "targets": [
                    { "target": "dir:src/util", "label": "util", "kind": "dir", "count": 1, "kinds": ["calls"] },
                ],
                "kinds": ["calls"],
                "count": 1,
            },
            {
                "id": format!("stub:out:{DISPATCH}->ghost:{WORKER}"),
                "direction": "out",
                "inside": DISPATCH,
                "ghost": WORKER, // dir:src holds included nodes, so the ghost is the file
                "ghostLabel": "worker.ts",
                "targets": [
                    { "target": WORKER, "label": "worker.ts", "kind": "file", "count": 1, "kinds": ["calls"] },
                ],
                "kinds": ["calls"],
                "count": 1,
            },
        ])
    );
}

/// `Queue` lives under a top-level directory the view does not include: its ghost is the directory.
fn jobrunner_with_top_dir() -> World {
    make_world(WorldDecl {
        files: vec![
            file("core/queue.ts").lines(10),
            file("app/main.ts").lines(10),
            file("app/more/other.ts").lines(10),
        ],
        symbols: vec![
            sym("core/queue.ts#Queue", 1, 9).kind(SymbolKind::Class),
            sym("app/main.ts#main", 1, 9).kind(SymbolKind::Function),
            sym("app/more/other.ts#other", 1, 9).kind(SymbolKind::Function),
        ],
        refs: vec![
            reference("app/main.ts#main", "core/queue.ts#Queue", 3),
            reference("app/more/other.ts#other", "core/queue.ts#Queue", 3),
        ],
        ..Default::default()
    })
}

#[test]
fn stubs_chooses_the_highest_ancestor_a_whole_top_level_directory_can_be_a_ghost() {
    let d = derive_in(
        jobrunner_with_top_dir(),
        &["file:core/queue.ts"],
        none(),
        none(),
    );
    assert_eq!(
        d.graph["stubs"],
        json!([{
            "id": "stub:in:file:core/queue.ts->ghost:dir:app",
            "direction": "in",
            "inside": "file:core/queue.ts",
            "ghost": "dir:app", // app/main.ts and app/more/other.ts both live under app/
            "ghostLabel": "app",
            "targets": [{ "target": "dir:app", "label": "app", "kind": "dir", "count": 2, "kinds": ["calls"] }],
            "kinds": ["calls"],
            "count": 2,
        }])
    );
    // once something in app/ is in the view, the ghost narrows to what is still outside
    let narrower = derive_in(
        jobrunner_with_top_dir(),
        &["file:core/queue.ts", "file:app/main.ts"],
        none(),
        none(),
    );
    assert_eq!(field(&narrower.graph["stubs"], "ghost"), ["dir:app/more"]);
}

#[test]
fn stubs_shows_inbound_stubs_with_their_kinds() {
    let d = derive(
        &[QUEUE],
        json!({ "edgeKinds": ["calls", "imports", "references"] }),
        none(),
    );
    let seen: Vec<Value> = d.graph["stubs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            json!([
                s["direction"],
                s["inside"],
                s["ghost"],
                s["kinds"],
                s["count"]
            ])
        })
        .collect();
    assert_eq!(
        seen,
        [
            json!(["in", QUEUE, METRICS, ["references"], 1]),
            json!(["in", QUEUE, RUNNER, ["calls", "imports"], 5]),
        ]
    );
}

#[test]
fn stubs_aggregates_stubs_per_direction_inside_ghost_with_kinds_and_counts() {
    let d = derive(
        &[QUEUE],
        json!({ "edgeKinds": ["calls", "imports", "references"] }),
        none(),
    );
    let from_runner = d.graph["stubs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["ghost"] == RUNNER)
        .unwrap();
    assert_eq!(from_runner["count"], 5); // 4 calls + 1 import
    assert_eq!(from_runner["kinds"], json!(["calls", "imports"]));
}

#[test]
fn stubs_only_makes_stubs_for_the_shown_edge_kinds() {
    assert_eq!(
        field(&derive(&[QUEUE], none(), none()).graph["stubs"], "kinds"),
        [&json!(["calls"])]
    );
    let imports = derive(&[QUEUE], json!({ "edgeKinds": ["imports"] }), none());
    let seen: Vec<Value> = imports.graph["stubs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| json!([s["ghost"], s["kinds"]]))
        .collect();
    assert_eq!(seen, [json!([RUNNER, ["imports"]])]);
    assert_eq!(
        derive(&[QUEUE], json!({ "edgeKinds": [] }), none()).graph["stubs"],
        json!([])
    );
}

#[test]
fn stubs_uses_the_outside_element_itself_when_it_contains_an_included_node_folded_into_the_rest_of_that_file(
) {
    // module-scope style ref to a file that contains an included symbol: the whole file is the outside end
    let tiny = make_world(WorldDecl {
        files: vec![file("a.ts").lines(10), file("b.ts").lines(10)],
        symbols: vec![
            sym("a.ts#f", 1, 5).kind(SymbolKind::Function),
            sym("b.ts#g", 1, 5).kind(SymbolKind::Function),
        ],
        refs: vec![reference("a.ts#f", "b.ts#", 2).kind(ReferenceKind::Import)],
        ..Default::default()
    });
    let view = view_json(
        "view:v",
        &["sym:a.ts#f", "sym:b.ts#g"],
        json!({ "edgeKinds": ["imports"] }),
    );
    let explainer = explainer_with(json!({ "views": [view.clone()] }));
    let m = ExplainerModel::new(&explainer, &tiny.model);
    let g = graph_of(&view, &m, &Default::default());
    // in mode "all" the ghost is the file itself...
    let all = graph_of(
        &common::with_over(view.clone(), json!({ "stubs": { "mode": "all" } })),
        &m,
        &Default::default(),
    );
    assert_match(
        &all["stubs"],
        &json!([{ "inside": "sym:a.ts#f", "ghost": "file:b.ts", "direction": "out" }]),
    );
    // ...and by default it is what is left of b.ts (g is shown), which offers the file as its target
    assert_match(
        &g["stubs"],
        &json!([{ "inside": "sym:a.ts#f", "ghost": "rest:file:b.ts", "direction": "out" }]),
    );
    assert_match(
        &g["ghosts"],
        &json!([{ "id": "ghost:rest:file:b.ts", "kind": "rest", "label": "rest of b.ts" }]),
    );
    assert_eq!(field(&g["ghosts"][0]["targets"], "target"), ["file:b.ts"]);
}

#[test]
fn stubs_treats_members_of_an_included_group_as_covered_when_choosing_ghosts() {
    let d = derive(
        &["grp:g"],
        none(),
        json!({ "nodes": [group_json("grp:g", &[RUNNER], none())] }),
    );
    // dispatch -> worker/sleep/queue leave the group. dir:src contains group member runner.ts,
    // so the ghosts are the files (queue, worker) and dir:src/util.
    let mut ghosts: Vec<&str> = field(&d.graph["stubs"], "ghost")
        .iter()
        .map(|g| g.as_str().unwrap())
        .collect();
    ghosts.sort();
    assert_eq!(ghosts, ["dir:src/util", QUEUE, WORKER]);
}

#[test]
fn stubs_ghosts_a_stored_group_target_as_the_group_itself() {
    let d = derive(
        &[WORKER],
        none(),
        json!({
            "nodes": [group_json("grp:g", &[METRICS], none())],
            "edges": [edge_json("edge:y", WORKER, "grp:g", vec![], none())],
        }),
    );
    let stub = d.graph["stubs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["ghost"] == "grp:g")
        .unwrap();
    assert_match(
        stub,
        &json!({ "direction": "out", "inside": WORKER, "ghostLabel": "g", "kinds": ["emits"] }),
    );
}

#[test]
fn stubs_orders_stubs_by_id() {
    let d = derive(&[DISPATCH], none(), none());
    let own = ids(&d.graph["stubs"]);
    let mut sorted = own.clone();
    sorted.sort();
    assert_eq!(own, sorted);
    assert!(own.len() > 2);
}

// ─── deriveGraph: hidden ────────────────────────────────────────────────────────────────────────

#[test]
fn hidden_removes_hidden_nodes_and_the_edges_and_stubs_touching_them_after_derivation() {
    let base = derive(&[RUNNER, QUEUE, WORKER], none(), none()).graph;
    assert!(field(&base["edges"], "to").contains(&&json!(WORKER)));
    let d = derive(
        &[RUNNER, QUEUE, WORKER],
        json!({ "hidden": [WORKER] }),
        none(),
    );
    assert_eq!(ids(&d.graph["nodes"]), [QUEUE, RUNNER]);
    assert_eq!(
        ids(&d.graph["edges"]),
        [format!("edge:calls:{RUNNER}->{QUEUE}")]
    );
    // the edge to worker is not re-lifted anywhere, and no stub appears in its place
    assert_eq!(field(&d.graph["stubs"], "ghost"), ["dir:src/util"]);
    let hidden_inside = derive(&[RUNNER, QUEUE], json!({ "hidden": [RUNNER] }), none()).graph;
    assert_eq!(hidden_inside["stubs"], json!([]));
    assert_eq!(hidden_inside["edges"], json!([]));
}

#[test]
fn hidden_removes_hidden_edge_ids_derived_and_stored_and_hidden_stub_ghost_ids() {
    let eid = format!("edge:calls:{RUNNER}->{QUEUE}");
    let with_edge = derive(&[RUNNER, QUEUE, WORKER], json!({ "hidden": [eid] }), none()).graph;
    assert!(!ids(&with_edge["edges"]).contains(&eid.as_str()));
    assert_eq!(with_edge["edges"].as_array().unwrap().len(), 1);
    let stored = derive(
        &[WORKER, METRICS],
        json!({ "hidden": ["edge:job-completed"] }),
        json!({ "edges": [edge_json("edge:job-completed", WORKER, METRICS, vec![], none())] }),
    )
    .graph;
    assert_eq!(stored["edges"], json!([]));
    let stubbed = derive(&[RUNNER], none(), none());
    let stub_ids = ids(&stubbed.graph["stubs"]);
    let hide_stub = derive(&[RUNNER], json!({ "hidden": [stub_ids[0]] }), none()).graph;
    assert_eq!(ids(&hide_stub["stubs"]), stub_ids[1..]);
    let hide_ghost = derive(
        &[RUNNER],
        json!({ "hidden": [format!("ghost:{WORKER}")] }),
        none(),
    )
    .graph;
    assert!(!field(&hide_ghost["stubs"], "ghost").contains(&&json!(WORKER)));
    let hide_target = derive(&[RUNNER], json!({ "hidden": [WORKER] }), none()).graph;
    assert!(!field(&hide_target["stubs"], "ghost").contains(&&json!(WORKER)));
}

#[test]
fn hidden_moves_the_children_of_a_hidden_container_up_to_the_nearest_visible_container() {
    let d = derive(
        &["dir:src", RUNNER, DISPATCH],
        json!({ "hidden": [RUNNER] }),
        none(),
    );
    assert_eq!(by_id(&d.graph["nodes"], RUNNER), None);
    assert_eq!(d.get("nodes", DISPATCH)["parent"], "dir:src");
    assert_eq!(d.get("nodes", "dir:src")["container"], true);
    let both_hidden = derive(
        &["dir:src", RUNNER, DISPATCH],
        json!({ "hidden": [RUNNER, "dir:src"] }),
        none(),
    )
    .graph;
    assert_match(
        &both_hidden["nodes"][0],
        &json!({ "id": DISPATCH, "container": false }),
    );
    assert_eq!(both_hidden["nodes"][0].get("parent"), None);
    let emptied = derive(&["dir:src", RUNNER], json!({ "hidden": [RUNNER] }), none()).graph;
    assert_match(
        &emptied["nodes"],
        &json!([{ "id": "dir:src", "container": false }]),
    );
}

#[test]
fn hidden_ignores_hidden_ids_that_match_nothing() {
    let a = derive(&[RUNNER, QUEUE], none(), none()).graph;
    let b = derive(
        &[RUNNER, QUEUE],
        json!({ "hidden": ["file:src/nope.ts", "concept:x", "edge:zzz"] }),
        none(),
    )
    .graph;
    assert_eq!(b, a);
}

// ─── deriveGraph: excludeFiles ──────────────────────────────────────────────────────────────────

/// pkg/a.go (f) and pkg/a_test.go (t) both call lib/b.go (g); only the test calls lib/c.go (h) and
/// other/o.go (o); the production code calls lib/b.go only.
fn tiny() -> World {
    make_world(WorldDecl {
        files: vec![
            file("pkg/a.go").lines(20),
            file("pkg/a_test.go").lines(20),
            file("lib/b.go").lines(20),
            file("lib/c.go").lines(20),
            file("other/o.go").lines(20),
        ],
        symbols: vec![
            sym("pkg/a.go#f", 1, 9).kind(SymbolKind::Function),
            sym("pkg/a_test.go#t", 1, 9).kind(SymbolKind::Function),
            sym("lib/b.go#g", 1, 9).kind(SymbolKind::Function),
            sym("lib/c.go#h", 1, 9).kind(SymbolKind::Function),
            sym("other/o.go#o", 1, 9).kind(SymbolKind::Function),
        ],
        refs: vec![
            reference("pkg/a.go#f", "lib/b.go#g", 3),
            reference("pkg/a_test.go#t", "lib/b.go#g", 4),
            reference("pkg/a_test.go#t", "lib/c.go#h", 5),
            reference("pkg/a_test.go#t", "other/o.go#o", 6),
        ],
        ..Default::default()
    })
}

const TESTS: [&str; 1] = ["**/*_test.go"];
const BOTH: [&str; 2] = ["dir:pkg", "dir:lib"];

fn tiny_graph(include: &[&str], over: Value) -> Value {
    derive_in(tiny(), include, over, none()).graph
}

/// `[id, count]` of every edge.
fn counts(graph: &Value) -> Vec<Value> {
    graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| json!([e["id"], e["count"]]))
        .collect()
}

#[test]
fn exclude_files_ignores_the_references_that_start_in_an_excluded_file_edges_through_tests_disappear_the_rest_is_recounted(
) {
    let all = tiny_graph(&BOTH, none());
    assert_eq!(
        counts(&all),
        [json!(["edge:calls:dir:pkg->dir:lib", 3])] // f->g, t->g, t->h
    );
    let graph = tiny_graph(&BOTH, json!({ "excludeFiles": TESTS }));
    assert_eq!(counts(&graph), [json!(["edge:calls:dir:pkg->dir:lib", 1])]);
    // the sites and definitions of the dropped references are gone with them
    let seen: Vec<Value> = graph["edges"][0]["anchors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| json!([a["file"], a["role"]]))
        .collect();
    assert_eq!(
        seen,
        [
            json!(["pkg/a.go", "call-site"]),
            json!(["lib/b.go", "definition"])
        ]
    );
    // nodes are untouched
    assert_eq!(ids(&graph["nodes"]), ids(&all["nodes"]));
}

#[test]
fn exclude_files_drops_an_edge_that_exists_only_through_excluded_files() {
    let include = ["dir:pkg", "dir:lib", "dir:other"];
    let with_test = tiny_graph(&include, none());
    assert_eq!(
        ids(&with_test["edges"]),
        [
            "edge:calls:dir:pkg->dir:lib",
            "edge:calls:dir:pkg->dir:other"
        ]
    );
    let graph = tiny_graph(&include, json!({ "excludeFiles": TESTS }));
    assert_eq!(ids(&graph["edges"]), ["edge:calls:dir:pkg->dir:lib"]);
    assert_eq!(ids(&graph["nodes"]), ["dir:lib", "dir:other", "dir:pkg"]); // the box stays
}

#[test]
fn exclude_files_filters_stubs_the_same_way_fewer_references_or_none_at_all() {
    let stubs = |include: &[&str], over: Value| -> Vec<Value> {
        tiny_graph(include, over)["stubs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| json!([s["inside"], s["ghost"], s["count"]]))
            .collect()
    };
    let tests = || json!({ "excludeFiles": TESTS });
    assert_eq!(
        stubs(&["dir:lib"], none()),
        [json!(["dir:lib", "dir:pkg", 3])]
    );
    assert_eq!(
        stubs(&["dir:lib"], tests()),
        [json!(["dir:lib", "dir:pkg", 1])]
    );
    // dir:other is reached only from the test: no stub is left
    assert_eq!(
        stubs(&["dir:other"], none()),
        [json!(["dir:other", "dir:pkg", 1])]
    );
    assert_eq!(stubs(&["dir:other"], tests()), [] as [Value; 0]);
    // outgoing stubs too: pkg/a_test.go (named by the view, so it keeps its references) leads to two ghosts
    assert_eq!(
        stubs(&["file:pkg/a_test.go"], tests()),
        [
            json!(["file:pkg/a_test.go", "dir:lib", 2]),
            json!(["file:pkg/a_test.go", "dir:other", 1]),
        ]
    );
    assert_eq!(
        stubs(&["dir:pkg"], tests()),
        [json!(["dir:pkg", "dir:lib", 1])]
    );
}

#[test]
fn exclude_files_a_reference_is_dropped_when_either_end_lies_in_an_excluded_file() {
    let graph = tiny_graph(&BOTH, json!({ "excludeFiles": ["lib/b.go"] }));
    // f->g and t->g end in lib/b.go; t->h remains
    assert_eq!(counts(&graph), [json!(["edge:calls:dir:pkg->dir:lib", 1])]);
    assert_eq!(
        field(&graph["edges"][0]["anchors"], "file"),
        ["pkg/a_test.go", "lib/c.go"]
    );
}

#[test]
fn exclude_files_nodes_and_edges_of_files_the_view_includes_by_name_are_kept_whatever_exclude_files_says(
) {
    let tests = || json!({ "excludeFiles": TESTS });
    let named = tiny_graph(&["dir:pkg", "dir:lib", "file:pkg/a_test.go"], tests());
    assert!(ids(&named["nodes"]).contains(&"file:pkg/a_test.go"));
    assert_eq!(
        counts(&named),
        [
            json!(["edge:calls:dir:pkg->dir:lib", 1]),
            json!(["edge:calls:file:pkg/a_test.go->dir:lib", 2]),
        ]
    );
    // a symbol of the file counts as naming it
    let by_symbol = tiny_graph(&["dir:pkg", "dir:lib", "sym:pkg/a_test.go#t"], tests());
    assert!(field(&by_symbol["edges"], "from").contains(&&json!("sym:pkg/a_test.go#t")));
    // and so do the members of an included group
    let in_group = derive_in(
        tiny(),
        &["dir:pkg", "dir:lib", "grp:tests"],
        tests(),
        json!({ "nodes": [group_json("grp:tests", &["file:pkg/a_test.go"], none())] }),
    )
    .graph;
    assert!(field(&in_group["edges"], "from").contains(&&json!("grp:tests")));
}

#[test]
fn exclude_files_a_directory_that_is_included_does_not_count_as_naming_the_files_below_it() {
    let graph = tiny_graph(
        &["dir:pkg", "dir:lib", "dir:other"],
        json!({ "excludeFiles": TESTS }),
    );
    assert!(field(&graph["edges"], "from")
        .iter()
        .all(|from| **from == "dir:pkg"));
    assert_eq!(ids(&graph["edges"]), ["edge:calls:dir:pkg->dir:lib"]);
}

#[test]
fn exclude_files_does_not_touch_stored_edges_and_an_empty_or_missing_list_changes_nothing() {
    let stored = edge_json(
        "edge:x",
        "file:pkg/a_test.go",
        "file:lib/c.go",
        vec![],
        none(),
    );
    let g = derive_in(
        tiny(),
        &["file:pkg/a_test.go", "file:lib/c.go"],
        json!({ "excludeFiles": TESTS }),
        json!({ "edges": [stored] }),
    )
    .graph;
    assert!(ids(&g["edges"]).contains(&"edge:x"));
    let plain = tiny_graph(&BOTH, none());
    assert_eq!(tiny_graph(&BOTH, json!({ "excludeFiles": [] })), plain);
    assert_eq!(
        tiny_graph(&BOTH, json!({ "excludeFiles": ["nothing/**"] })),
        plain
    );
    assert_eq!(tiny_graph(&BOTH, json!({ "excludeFiles": [3, ""] })), plain);
}

#[test]
fn exclude_files_uses_the_same_glob_rules_everywhere() {
    let edges = |patterns: &[&str]| -> Vec<Value> {
        field(
            &tiny_graph(&BOTH, json!({ "excludeFiles": patterns }))["edges"],
            "count",
        )
        .into_iter()
        .cloned()
        .collect()
    };
    let no_edge: [Value; 0] = [];
    assert_eq!(edges(&["pkg/**"]), no_edge); // every reference starts in pkg/
    assert_eq!(edges(&["pkg/a?test.go"]), [1]);
    assert_eq!(edges(&["pkg/a?.go"]), [3]); // ? is exactly one character
    assert_eq!(edges(&["**/a_test.go"]), [1]);
    assert_eq!(edges(&["*_test.go"]), [1]); // no slash: matches the file name at any depth
    assert_eq!(edges(&["pkg/*_test.go"]), [1]);
    assert_eq!(edges(&["lib/*.go"]), no_edge); // every reference ends in lib/
}

#[test]
fn exclude_files_keeps_the_viewers_derivation_and_the_focus_fallback_consistent_sites_of_excluded_files_are_not_derived_anchors(
) {
    let graph = tiny_graph(&BOTH, json!({ "excludeFiles": TESTS }));
    assert!(!field(&graph["edges"][0]["anchors"], "file").contains(&&json!("pkg/a_test.go")));
}

// ─── view edits ─────────────────────────────────────────────────────────────────────────────────

use std::borrow::Cow;

/// Runs `check` with the model of the view edit tests: one group over the job runner.
fn with_edit_model(check: impl FnOnce(&ExplainerModel<'_>)) {
    let w = jobrunner();
    let explainer =
        explainer_with(json!({ "nodes": [group_json("grp:g", &[RUNNER, QUEUE], none())] }));
    check(&ExplainerModel::new(&explainer, &w.model));
}

fn view(include: &[&str]) -> Value {
    view_json("view:v", include, none())
}

/// The graph of a view in an explainer that holds nothing else.
fn graph_alone(view: &Value) -> Value {
    let w = jobrunner();
    let explainer = explainer_with(json!({ "views": [view.clone()] }));
    graph_of(
        view,
        &ExplainerModel::new(&explainer, &w.model),
        &Default::default(),
    )
}

#[test]
fn view_edits_expand_stub_adds_the_ghost_target_to_include_without_mutating_the_view() {
    let view = view(&[RUNNER]);
    let graph = graph_alone(&view);
    let stub = graph["stubs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["ghost"] == WORKER)
        .unwrap();
    let ghost = stub["ghost"].as_str().unwrap();
    let next = expand_stub(&view, ghost);
    assert_eq!(next["include"], json!([RUNNER, WORKER]));
    assert_eq!(view["include"], json!([RUNNER]));
    assert!(matches!(next, Cow::Owned(_)));
    assert!(matches!(expand_stub(&next, ghost), Cow::Borrowed(_)));
    let after = graph_alone(&next);
    assert!(!field(&after["stubs"], "ghost").contains(&&json!(WORKER)));
    assert!(field(&after["edges"], "to").contains(&&json!(WORKER)));
}

#[test]
fn view_edits_drill_in_adds_the_children_making_the_node_a_container() {
    with_edit_model(|m| {
        let view = view(&[RUNNER, QUEUE]);
        let next = drill_in(&view, RUNNER, m);
        assert_eq!(
            next["include"],
            json!([
                RUNNER,
                QUEUE,
                "sym:src/runner.ts#Runner",
                "sym:src/runner.ts#backoffDelay"
            ])
        );
        assert_eq!(view["include"], json!([RUNNER, QUEUE]));
        let g = graph_alone(&next);
        assert_eq!(by_id(&g["nodes"], RUNNER).unwrap()["container"], true);
        assert_eq!(
            by_id(&g["nodes"], "sym:src/runner.ts#Runner").unwrap()["parent"],
            RUNNER
        );
    });
}

#[test]
fn view_edits_drill_in_opens_a_group_into_its_members_includes_the_node_itself_when_missing_and_no_ops_sensibly(
) {
    with_edit_model(|m| {
        let grouped = view(&["grp:g"]);
        assert_eq!(
            drill_in(&grouped, "grp:g", m)["include"],
            json!(["grp:g", RUNNER, QUEUE])
        );
        let mut expected = vec![QUEUE.to_string()];
        expected.extend(m.children(QUEUE));
        assert_eq!(drill_in(&view(&[]), QUEUE, m)["include"], json!(expected));
        let leaf = view(&[POP]);
        assert!(matches!(drill_in(&leaf, POP, m), Cow::Borrowed(_)));
        assert!(matches!(
            drill_in(&leaf, "file:src/nope.ts", m),
            Cow::Borrowed(_)
        ));
        let full = drill_in(&grouped, "grp:g", m);
        assert!(matches!(drill_in(&full, "grp:g", m), Cow::Borrowed(_)));
        assert_eq!(drill_children(m, "grp:g"), [RUNNER, QUEUE]);
        assert_eq!(drill_children(m, QUEUE), m.children(QUEUE));
    });
}

#[test]
fn view_edits_collapse_removes_the_included_descendants() {
    with_edit_model(|m| {
        let view = view(&["dir:src", RUNNER, DISPATCH, QUEUE, WORKER, "dir:test"]);
        let next = collapse(&view, RUNNER, m);
        assert_eq!(
            next["include"],
            json!(["dir:src", RUNNER, QUEUE, WORKER, "dir:test"])
        );
        assert_eq!(
            collapse(&view, "dir:src", m)["include"],
            json!(["dir:src", "dir:test"])
        );
        assert_eq!(collapse(&view, "repo", m)["include"], json!([]));
        assert!(matches!(collapse(&view, WORKER, m), Cow::Borrowed(_)));
        assert_eq!(view["include"].as_array().unwrap().len(), 6);
    });
}

#[test]
fn view_edits_collapse_on_a_group_removes_its_members_subtrees() {
    with_edit_model(|m| {
        let view = view(&["grp:g", RUNNER, DISPATCH, WORKER]);
        assert_eq!(
            collapse(&view, "grp:g", m)["include"],
            json!(["grp:g", WORKER])
        );
    });
}

#[test]
fn view_edits_drill_in_then_collapse_round_trips() {
    with_edit_model(|m| {
        let view = view(&[RUNNER]);
        let there = drill_in(&view, RUNNER, m);
        assert_eq!(collapse(&there, RUNNER, m)["include"], json!([RUNNER]));
    });
}

// ─── defaultInclude ─────────────────────────────────────────────────────────────────────────────

/// `defaultInclude({ root, depth }, m)`.
fn level(m: &ExplainerModel<'_>, root: &str, depth: i32) -> Vec<String> {
    default_include(Some(root), Some(f64::from(depth)), m)
}

#[test]
fn default_include_depth_1_of_the_repo_the_top_level_directories_and_files() {
    with_edit_model(|m| {
        assert_eq!(level(m, "repo", 1), ["dir:config", "dir:src", "dir:test"]);
    });
}

#[test]
fn default_include_depth_d_nodes_exactly_d_levels_down_plus_shallower_leaves() {
    with_edit_model(|m| {
        assert_eq!(
            level(m, "repo", 2),
            [
                "file:config/default.yaml",
                "dir:src/util",
                METRICS,
                QUEUE,
                RUNNER,
                WORKER,
                "file:test/retry.test.ts",
            ]
        );
        let d3 = level(m, "repo", 3);
        let has = |id: &str| d3.iter().any(|own| own == id);
        assert!(has(SLEEP)); // src/util/sleep.ts is exactly 3 levels down
        assert!(has("sym:src/queue.ts#Queue")); // symbols of files at level 2
        assert!(has("file:test/retry.test.ts")); // a shallower leaf: a file without symbols
        assert!(!has(QUEUE));
        assert!(!has("dir:src/util"));
    });
}

#[test]
fn default_include_works_from_any_root_and_for_groups() {
    with_edit_model(|m| {
        assert_eq!(level(m, "dir:src/util", 1), [SLEEP]);
        assert_eq!(
            level(m, RUNNER, 1),
            ["sym:src/runner.ts#Runner", "sym:src/runner.ts#backoffDelay"]
        );
        assert_eq!(
            level(m, RUNNER, 2),
            [
                "sym:src/runner.ts#backoffDelay", // a leaf above depth 2 comes first (breadth first)
                "sym:src/runner.ts#Runner.start",
                "sym:src/runner.ts#Runner.stop",
                "sym:src/runner.ts#Runner.dispatch",
                "sym:src/runner.ts#Runner.log",
            ]
        );
        assert_eq!(level(m, "grp:g", 1), [RUNNER, QUEUE]);
    });
}

#[test]
fn default_include_handles_depth_0_leaves_and_unknown_roots() {
    with_edit_model(|m| {
        assert_eq!(level(m, "repo", 0), ["repo"]);
        assert_eq!(level(m, POP, 1), [POP]);
        assert_eq!(level(m, "dir:nope", 1), [] as [&str; 0]);
    });
}

#[test]
fn default_include_gives_a_derivable_view() {
    with_edit_model(|m| {
        let include = level(m, "repo", 2);
        let include: Vec<&str> = include.iter().map(String::as_str).collect();
        let d = derive(&include, none(), none());
        assert_eq!(d.graph["nodes"].as_array().unwrap().len(), include.len());
        assert!(!d.graph["edges"].as_array().unwrap().is_empty());
    });
}

// ─── defaultInclude and singleChildChain: src layouts ───────────────────────────────────────────

/// A Flask-like project: everything of the package sits in src/flask.
fn flask() -> World {
    make_world(WorldDecl {
        files: vec![
            file("docs/conf.py"),
            file("docs/api.md").language(FileLanguage::Text),
            file("examples/app.py"),
            file("src/flask/app.py"),
            file("src/flask/helpers.py"),
            file("src/flask/json/provider.py"),
            file("tests/test_app.py"),
        ],
        symbols: vec![
            sym("src/flask/app.py#Flask", 1, 9).kind(SymbolKind::Class),
            sym("src/flask/app.py#Flask.run", 2, 5),
            sym("src/flask/helpers.py#url_for", 1, 4).kind(SymbolKind::Function),
        ],
        ..Default::default()
    })
}

fn deep() -> World {
    make_world(WorldDecl {
        files: vec![file("a/b/c/d.ts"), file("a/b/c/e.ts")],
        ..Default::default()
    })
}

/// Runs `check` with the model of an explainer that holds nothing, over a world.
fn with_empty_model(world: &World, check: impl FnOnce(&ExplainerModel<'_>)) {
    let explainer = explainer_with(none());
    check(&ExplainerModel::new(&explainer, &world.model));
}

#[test]
fn src_layouts_single_child_chain_follows_directories_that_hold_nothing_but_one_directory() {
    with_empty_model(&flask(), |m| {
        assert_eq!(
            single_child_chain(m, "dir:src"),
            ["dir:src", "dir:src/flask"]
        );
        assert_eq!(single_child_chain(m, "dir:src/flask"), ["dir:src/flask"]);
        assert_eq!(single_child_chain(m, "dir:docs"), ["dir:docs"]);
        assert_eq!(single_child_chain(m, "repo"), ["repo"]); // four things, not one
                                                             // a directory whose only child is a file, a file and a symbol are not chains
        assert_eq!(
            single_child_chain(m, "dir:src/flask/json"),
            ["dir:src/flask/json"]
        );
        assert_eq!(
            single_child_chain(m, "file:src/flask/app.py"),
            ["file:src/flask/app.py"]
        );
        assert_eq!(
            single_child_chain(m, "sym:src/flask/app.py#Flask"),
            ["sym:src/flask/app.py#Flask"]
        );
        assert_eq!(single_child_chain(m, "dir:nope"), ["dir:nope"]);
    });
    // a repo with a single top-level directory starts a chain too, and chains can be long
    with_empty_model(&deep(), |dm| {
        assert_eq!(
            single_child_chain(dm, "repo"),
            ["repo", "dir:a", "dir:a/b", "dir:a/b/c"]
        );
        assert_eq!(single_child_chain(dm, "dir:a/b"), ["dir:a/b", "dir:a/b/c"]);
    });
}

#[test]
fn src_layouts_depth_1_of_the_repo_shows_src_flask_where_it_used_to_show_one_box_src() {
    with_empty_model(&flask(), |m| {
        assert_eq!(
            level(m, "repo", 1),
            ["dir:docs", "dir:examples", "dir:src/flask", "dir:tests"]
        );
    });
}

#[test]
fn src_layouts_the_chain_counts_as_one_level_depth_2_opens_src_flask_the_other_directories_open_too(
) {
    with_empty_model(&flask(), |m| {
        assert_eq!(
            level(m, "repo", 2),
            [
                "file:docs/api.md",
                "file:docs/conf.py",
                "file:examples/app.py",
                "dir:src/flask/json",
                "file:src/flask/app.py",
                "file:src/flask/helpers.py",
                "file:tests/test_app.py",
            ]
        );
        let d3 = level(m, "repo", 3);
        let has = |id: &str| d3.iter().any(|own| own == id);
        assert!(has("sym:src/flask/app.py#Flask")); // level 3: the symbols of src/flask/app.py
        assert!(has("file:src/flask/json/provider.py"));
        assert!(!has("dir:src"));
        assert!(!has("dir:src/flask"));
    });
}

#[test]
fn src_layouts_a_root_that_starts_a_chain_is_entered_at_the_end_of_it_depth_0_and_other_roots_are_untouched(
) {
    with_empty_model(&flask(), |m| {
        let inside = [
            "dir:src/flask/json",
            "file:src/flask/app.py",
            "file:src/flask/helpers.py",
        ];
        assert_eq!(level(m, "dir:src", 1), inside);
        assert_eq!(level(m, "dir:src", 0), ["dir:src"]);
        assert_eq!(level(m, "dir:src/flask", 1), inside);
    });
    with_empty_model(&deep(), |dm| {
        // everything sits under a/b/c: the repo's depth 1 is its two files
        assert_eq!(level(dm, "repo", 1), ["file:a/b/c/d.ts", "file:a/b/c/e.ts"]);
    });
}

#[test]
fn src_layouts_still_gives_a_derivable_view() {
    let include = {
        let mut made = Vec::new();
        with_empty_model(&flask(), |m| made = level(m, "repo", 2));
        made
    };
    let ids: Vec<&str> = include.iter().map(String::as_str).collect();
    let d = derive_in(flask(), &ids, none(), none());
    assert_eq!(d.graph["nodes"].as_array().unwrap().len(), include.len());
}
