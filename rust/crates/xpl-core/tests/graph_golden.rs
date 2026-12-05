//! graph.rs compared with TypeScript: `tests/golden/graph.cases.json` (small worlds, and what a file edited
//! by hand can hold) and `<name>.graph.json` (the real indexes with the committed explainers). The TypeScript recorder
//! said what is in them.
//!
//! Three known differences, which the comparison leaves out or reads the typed way:
//!
//! - A value of the file that no typed field can hold (PORTING.md, Decision 22): [`typed`] reads the graph
//!   TypeScript built as the port does.
//! - `repr`, `hop_refs`, `drill_children`, `single_child_chain` and `default_include` return for a group
//!   whose `parent` chain loops, where TypeScript overflows its stack (Decision 9).
//! - `default_include` takes the depth as a number: the golden scopes hold nothing else.

mod common;

use std::collections::HashMap;

use common::{carried_digest, thrown, Differences};
use indexmap::IndexSet;
use serde_json::{json, Value};
use xpl_core::util::{js_string, set_field};
use xpl_core::{
    collapse, default_include, derive_graph, derived_edge_anchors, drill_children, drill_in,
    expand_in_place, expand_stub, hop_refs, repr, single_child_chain, via_anchors, via_hops,
    DeriveOptions, EdgeKind, Explainer, ExplainerModel, NodeRole, Reference, Representation,
    TextCache,
};

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `{ ...base, ...over }`.
fn spread(base: &Value, over: Option<&Value>) -> Value {
    let Some(over) = over.and_then(Value::as_object) else {
        return base.clone();
    };
    let mut out = base.as_object().cloned().unwrap_or_default();
    for (key, value) in over {
        set_field(&mut out, key, value.clone());
    }
    Value::Object(out)
}

fn graph_json(view: &Value, m: &ExplainerModel<'_>, opts: &DeriveOptions<'_>) -> Value {
    match derive_graph(view, m, opts) {
        Ok(graph) => serde_json::to_value(&graph).expect("a graph is JSON"),
        Err(error) => json!({ "throws": error.message }),
    }
}

/// Runs the calls of `deriveGraph` that the TypeScript recorder made for one view, and compares each graph. A call that
/// read a file which is not the same here is skipped. Returns how many were skipped.
fn check_runs(
    d: &mut Differences,
    name: &str,
    m: &ExplainerModel<'_>,
    base: &Value,
    runs: &Value,
    texts: &HashMap<String, String>,
) -> usize {
    let mut skipped = 0;
    for run in runs.as_array().expect("runs") {
        let what = || {
            let mut call = run.clone();
            call.as_object_mut().expect("a run").shift_remove("graph");
            format!("{name}: {} with {call}", base["id"])
        };
        let mut view = spread(base, run.get("over"));
        if let Some(edit) = run.get("edit") {
            let (op, arg) = (edit[0].as_str().expect("an edit"), &edit[1]);
            let edited = match op {
                "expandInPlace" => {
                    let ids: IndexSet<String> = strings(arg).into_iter().collect();
                    expand_in_place(&view, m, &ids)
                }
                "drillIn" => drill_in(&view, arg.as_str().expect("an id"), m),
                "collapse" => collapse(&view, arg.as_str().expect("an id"), m),
                "expandStub" => expand_stub(&view, arg.as_str().expect("a ghost")),
                other => panic!("no edit {other}"),
            };
            let same = matches!(edited, std::borrow::Cow::Borrowed(_));
            let edited = edited.into_owned();
            if run["edited"] == "same" || same {
                d.same(
                    || format!("{}: the edit returns the view itself", what()),
                    &json!(same),
                    &json!(run["edited"] == "same"),
                );
            } else {
                d.carried(
                    || format!("{}: the edited view", what()),
                    &edited,
                    &run["edited"],
                );
            }
            view = edited;
        }
        let kinds: Option<Vec<EdgeKind>> = run.get("edgeKinds").map(|kinds| {
            strings(kinds)
                .iter()
                .map(|kind| EdgeKind::parse(kind).expect("an edge kind"))
                .collect()
        });
        let read = run.get("read").map(strings).unwrap_or_default();
        if read.iter().any(|file| !texts.contains_key(file)) {
            skipped += 1;
            continue;
        }
        // the files TypeScript could read, and no other
        let cache = TextCache::new(|file| {
            read.iter()
                .any(|known| known == file)
                .then(|| texts[file].clone())
        });
        let opts = DeriveOptions {
            edge_kinds: kinds.as_deref(),
            text: (run.get("text") == Some(&json!(true))).then_some(&cache),
        };
        d.carried(what, &graph_json(&view, m, &opts), &run["graph"]);
    }
    skipped
}

/// The other exports of graph.ts, as `graphAnswers()` of the TypeScript recorder asked them.
fn check_answers(
    d: &mut Differences,
    name: &str,
    m: &ExplainerModel<'_>,
    views: &[Value],
    answers: &Value,
) {
    let list = |section: &str| -> &Vec<Value> {
        answers[section]
            .as_array()
            .unwrap_or_else(|| panic!("{name} has a list {section}"))
    };
    // TypeScript overflows its stack for a group in a parent loop: the port answers (Decision 9)
    let overflow = |answer: &Value| thrown(answer) == Some("Maximum call stack size exceeded");

    for entry in list("repr") {
        let view = &views[entry[0].as_u64().expect("a view") as usize];
        let include: IndexSet<String> = strings(&view["include"]).into_iter().collect();
        let mut rep = Representation::new(m, &include);
        for case in entry[1].as_array().expect("cases") {
            let id = case[0].as_str().expect("an id");
            if overflow(&case[1]) {
                continue;
            }
            let what = || format!("{name}: repr({id}) in {}", view["id"]);
            d.same(what, &json!(repr(id, &include, m)), &case[1]);
            // one memo for a whole view answers the same
            d.same(what, &json!(rep.repr(id)), &case[1]);
        }
    }

    let refs: &[Reference] = m.index.refs();
    let position = |reference: &Reference| -> usize {
        (reference as *const Reference as usize - refs.as_ptr() as usize)
            / std::mem::size_of::<Reference>()
    };
    for case in list("hopRefs") {
        let (a, b) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        if overflow(&case[2]) {
            continue;
        }
        let found: Vec<usize> = hop_refs(m, a, b).into_iter().map(position).collect();
        d.carried(
            || format!("{name}: hopRefs({a}, {b})"),
            &json!(found),
            &case[2],
        );
    }
    for case in list("via") {
        let (from, to) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        let via = strings(&case[2]);
        let what = || format!("{name}: via {from} -> {via:?} -> {to}");
        d.same(what, &json!(via_hops(from, to, &via)), &case[3]);
        if overflow(&case[4]) {
            continue;
        }
        d.carried(what, &json!(via_anchors(from, to, &via, m)), &case[4]);
    }
    for case in list("anchors") {
        let set: Vec<&Reference> = match case[0].as_array() {
            Some(positions) => positions
                .iter()
                .map(|at| &refs[at.as_u64().unwrap() as usize])
                .collect(),
            None => refs.iter().collect(),
        };
        d.carried(
            || format!("{name}: derivedEdgeAnchors({})", case[0]),
            &json!(derived_edge_anchors(&set, m.index)),
            &case[1],
        );
    }
    for case in list("drillChildren") {
        let id = case[0].as_str().unwrap();
        if overflow(&case[1]) {
            continue;
        }
        d.carried(
            || format!("{name}: drillChildren({id})"),
            &json!(drill_children(m, id)),
            &case[1],
        );
    }
    for case in list("singleChildChain") {
        let id = case[0].as_str().unwrap();
        if overflow(&case[1]) {
            continue;
        }
        d.same(
            || format!("{name}: singleChildChain({id})"),
            &json!(single_child_chain(m, id)),
            &case[1],
        );
    }
    for case in list("defaultInclude") {
        let scope = &case[0];
        if overflow(&case[1]) {
            continue;
        }
        let made = default_include(
            scope.get("root").and_then(Value::as_str),
            scope.get("depth").and_then(Value::as_f64),
            m,
        );
        d.carried(
            || format!("{name}: defaultInclude({scope})"),
            &json!(made),
            &case[1],
        );
    }
}

#[test]
fn derives_the_graphs_of_small_worlds_as_typescript_does() {
    let mut d = Differences::default();
    let worlds = common::golden_list("graph.cases.json", "worlds");
    assert!(worlds.len() >= 8);
    for world in &worlds {
        let name = world["name"].as_str().expect("a name");
        let index = common::model_of(&world["index"]);
        let explainer = Explainer::from_value(world["explainer"].clone()).expect("an object");
        let m = ExplainerModel::new(&explainer, &index);
        let texts: HashMap<String, String> = world["texts"]
            .as_object()
            .expect("texts")
            .iter()
            .map(|(file, text)| (file.clone(), text.as_str().unwrap().to_string()))
            .collect();
        let views = world["views"].as_array().expect("views");
        for (view, runs) in views.iter().zip(world["runs"].as_array().expect("runs")) {
            let skipped = check_runs(&mut d, name, &m, view, runs, &texts);
            assert_eq!(skipped, 0, "{name}: every text is in the golden file");
        }
        check_answers(&mut d, name, &m, views, world);
    }
    assert!(d.seen() > 5000, "{} answers", d.seen());
    d.finish();
}

/// The graph TypeScript built, read as the typed port reads a value no typed field can hold (the header of
/// graph.rs): an edge's `kind` that is no edge kind is left out, here and in the kinds of a stub; a label or
/// a summary that is no text is the text JavaScript prints for it; a node's `role` that is no role and a
/// `tech`, `opens` or `summary` that is no text are left out, and its label is the text JavaScript prints.
fn typed(graph: &Value) -> Value {
    let mut graph = graph.clone();
    let text = |entry: &mut serde_json::Map<String, Value>, key: &str| {
        if let Some(value) = entry.get_mut(key) {
            if !value.is_string() {
                *value = json!(js_string(Some(value)));
            }
        }
    };
    let kind = |value: &Value| value.as_str().and_then(EdgeKind::parse).is_some();
    for edge in graph["edges"].as_array_mut().into_iter().flatten() {
        let edge = edge.as_object_mut().expect("an edge");
        if !edge.get("kind").is_some_and(kind) {
            edge.shift_remove("kind");
        }
        text(edge, "label");
        text(edge, "summary");
    }
    for node in graph["nodes"].as_array_mut().into_iter().flatten() {
        let node = node.as_object_mut().expect("a node");
        let role = |value: &Value| value.as_str().and_then(NodeRole::parse).is_some();
        if !node.get("role").is_some_and(role) {
            node.shift_remove("role");
        }
        for key in ["tech", "opens", "summary"] {
            if !node.get(key).is_some_and(Value::is_string) {
                node.shift_remove(key);
            }
        }
        text(node, "label");
    }
    for part in ["stubs", "ghosts"] {
        for stub in graph[part].as_array_mut().into_iter().flatten() {
            if let Some(kinds) = stub.get_mut("kinds").and_then(Value::as_array_mut) {
                kinds.retain(kind);
            }
            for target in stub
                .get_mut("targets")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(kinds) = target.get_mut("kinds").and_then(Value::as_array_mut) {
                    kinds.retain(kind);
                }
            }
        }
    }
    graph
}

#[test]
fn derives_views_that_validation_rejects_as_typescript_does_and_throws_what_it_throws() {
    let mut d = Differences::default();
    let index = common::model_of(&common::golden_list("graph.cases.json", "index")[0]);
    let shell = common::golden_list("graph.cases.json", "shell").remove(0);
    let cases = common::golden_list("graph.cases.json", "loose");
    let (mut thrown_count, mut junk) = (0, 0);
    for case in &cases {
        let what = case[0].as_str().expect("a name");
        let explainer = Explainer::from_value(spread(&shell, Some(&case[2]))).expect("an object");
        let m = ExplainerModel::new(&explainer, &index);
        for (expected, kinds) in [
            (&case[3], None),
            (&case[4], Some(&xpl_core::EDGE_KINDS[..])),
        ] {
            let opts = DeriveOptions {
                edge_kinds: kinds,
                text: None,
            };
            let actual = graph_json(&case[1], &m, &opts);
            thrown_count += usize::from(thrown(expected).is_some());
            if carried_digest(expected).is_some() || thrown(expected).is_some() {
                d.carried(|| format!("{what} ({kinds:?})"), &actual, expected);
                continue;
            }
            let read = typed(expected);
            junk += usize::from(read != *expected);
            d.same_text(|| format!("{what} ({kinds:?})"), &actual, &read);
        }
    }
    assert!(cases.len() > 250, "{} cases", cases.len());
    assert!(
        thrown_count > 60,
        "{thrown_count} graphs TypeScript throws for"
    );
    assert!(junk > 60, "{junk} graphs with a value no typed field holds");
    d.finish();
}

#[test]
fn derives_the_graphs_of_the_committed_explainers_as_typescript_does() {
    let mut d = Differences::default();
    for golden in common::golden_graphs() {
        let m = ExplainerModel::new(&golden.explainer, &golden.index);
        let views = golden.answers["views"].as_array().expect("views");
        let mut skipped = 0;
        for (view, runs) in views
            .iter()
            .zip(golden.answers["runs"].as_array().expect("runs"))
        {
            skipped += check_runs(&mut d, &golden.name, &m, view, runs, &golden.texts);
        }
        // a fixture changes only together with its golden files; xpl's own files change with every commit
        if skipped > 0 {
            assert_eq!(
                golden.name, "xpl",
                "a file changed after the golden files were written"
            );
            eprintln!("xpl: {skipped} graphs read a file that changed since: left out");
        }
        check_answers(&mut d, &golden.name, &m, views, &golden.answers);
        eprintln!(
            "compared with TypeScript on {}: {} answers so far",
            golden.name,
            d.seen()
        );
    }
    assert!(d.seen() > 4000, "{} answers", d.seen());
    d.finish();
}
