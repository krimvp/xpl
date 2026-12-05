//! focus.rs, related_files.rs, source_files.rs and prune.rs compared with TypeScript: `tests/golden/focus.cases.json`
//! (the small worlds of graph.cases.json, a world with resources and stored edges of the related kinds, and the
//! explainers validation rejects) and `<name>.focus.json` (the real indexes with the committed explainers).
//! The TypeScript recorder chose what is in them; the ids and the points of code TypeScript was asked about are read from there.
//!
//! The ranges of a `FocusRange` are compared with their keys in the order of the indexer: TypeScript copies the
//! order of the range it read, the Rust range is a struct (the TypeScript recorder writes them with `canonRange`).

mod common;

use common::Differences;
use serde::Serialize;
use serde_json::{json, Value};
use xpl_core::util::{js_integer, js_string, set_field, str_field};
use xpl_core::{
    base_anchor_focus, base_source_files, build_reverse_index, code_focus, collect_anchors,
    derive_graph, derived_edge_map, hash_text, merge_focus_by_file, prune_index, referenced_files,
    related_files, view_candidates, AnchorRole, DerivedEdgeMap, DerivedGraph, Error, Explainer,
    ExplainerModel, FocusOptions, FocusRange, IndexModel, PruneOptions, ReferenceKind,
    ReferencedFilesOptions, SymbolIndex,
};

/// The value, or what was thrown, as `safe()` of the TypeScript recorder writes it.
fn answer<T: Serialize>(result: Result<T, Error>) -> Value {
    match result {
        Ok(value) => serde_json::to_value(value).expect("JSON"),
        Err(error) => json!({ "throws": error.message }),
    }
}

/// `digest()` of the TypeScript recorder: the hash of the JSON text.
fn digest<T: Serialize + ?Sized>(value: &T) -> String {
    hash_text(&serde_json::to_string(value).expect("JSON"))
}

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

/// One call of `pruneIndex` as the TypeScript recorder records it; `"nope.ts"` is always one of the files.
fn prune_answer(
    index: &IndexModel,
    files: &[String],
    explainer: Option<&Explainer>,
    both_ends: Option<&[ReferenceKind]>,
) -> Value {
    let mut files = files.to_vec();
    files.push("nope.ts".to_string());
    let result = prune_index(
        index,
        &PruneOptions {
            files: &files,
            explainer,
            both_ends,
        },
    );
    match result {
        Err(error) => json!({ "throws": error.message }),
        Ok(result) => {
            let ids: Vec<&str> = result.index.symbols.iter().map(|s| s.id.as_str()).collect();
            json!({
                "pruned": result.pruned,
                "symbols": result.symbols,
                "refs": result.refs,
                "mark": result.index.pruned,
                "kept": digest(&json!([ids, ref_positions(index.index(), &result.index)])),
                "text": digest(&*result.index),
            })
        }
    }
}

/// Runs what `focusAnswers()` of the TypeScript recorder asked about one explainer over one index, and compares each answer.
fn check_focus(
    d: &mut Differences,
    name: &str,
    explainer: &Explainer,
    index: &IndexModel,
    expected: &Value,
) {
    let m = ExplainerModel::new(explainer, index);
    let no_edges = FocusOptions::default();

    // ─── views ───
    let views = m.views();
    let expected_views = expected["views"].as_array().expect("views");
    d.same(
        || format!("{name}: the views"),
        &json!(views.len()),
        &json!(expected_views.len()),
    );
    let graphs: Vec<Option<Result<DerivedGraph<'_>, Error>>> = views
        .iter()
        .map(|view| {
            (str_field(view, "type") == Some("graph"))
                .then(|| derive_graph(view, &m, &Default::default()))
        })
        .collect();
    let maps: Vec<Option<DerivedEdgeMap<'_, '_>>> = graphs
        .iter()
        .map(|graph| match graph {
            Some(Ok(graph)) => Some(derived_edge_map(graph)),
            _ => None,
        })
        .collect();
    for (k, (view, exp)) in views.iter().zip(expected_views).enumerate() {
        let what = |part: &str| format!("{name}: view {} {part}", exp["id"]);
        if let Some(Err(error)) = &graphs[k] {
            d.same(
                || what("graph"),
                &json!({ "throws": error.message }),
                &exp["graph"],
            );
            continue;
        }
        let derived = graphs[k].as_ref().and_then(|graph| graph.as_ref().ok());
        let opts = FocusOptions {
            derived_edges: maps[k].as_ref(),
        };
        let candidates = match view_candidates(view, &m, derived) {
            Ok(candidates) => candidates,
            Err(error) => {
                d.same(
                    || what("candidates"),
                    &json!({ "throws": error.message }),
                    &exp["candidates"],
                );
                continue;
            }
        };
        d.carried(
            || what("candidates"),
            &json!(candidates),
            &exp["candidates"],
        );
        let focus = exp["focus"].as_array().expect("focus");
        d.same(
            || what("focus count"),
            &json!(candidates.len()),
            &json!(focus.len()),
        );
        for (id, entry) in candidates.iter().zip(focus) {
            d.carried(
                || what(&format!("codeFocus([{id}])")),
                &answer(code_focus(&[id], &m, &opts)),
                &entry[1],
            );
        }
        let all = code_focus(&candidates, &m, &opts);
        d.carried(|| what("codeFocus(all)"), &answer(all.clone()), &exp["all"]);
        if let Ok(all) = &all {
            d.carried(
                || what("mergeFocusByFile"),
                &json!(merge_focus_by_file(all)),
                &exp["merged"],
            );
        }
        let points: Vec<(String, i64)> = exp["points"]
            .as_array()
            .expect("points")
            .iter()
            .map(|p| (p[0].as_str().unwrap().to_string(), p[1].as_i64().unwrap()))
            .collect();
        let lookups = build_reverse_index(&candidates, &m, &opts).map(|reverse| {
            points
                .iter()
                .map(|(file, line)| reverse.lookup(file, *line))
                .collect::<Vec<_>>()
        });
        d.carried(|| what("lookups"), &answer(lookups), &exp["lookups"]);
        d.carried(
            || what("relatedFiles"),
            &answer(related_files(&candidates, &m, &[])),
            &exp["related"],
        );
    }

    // ─── elements ───
    let elements = expected["elements"].as_array().expect("elements");
    let ids: Vec<&str> = elements.iter().map(|e| e[0].as_str().unwrap()).collect();
    for (id, entry) in ids.iter().zip(elements) {
        d.carried(
            || format!("{name}: codeFocus([{id}])"),
            &answer(code_focus(&[id], &m, &no_edges)),
            &entry[1],
        );
        d.carried(
            || format!("{name}: relatedFiles([{id}])"),
            &answer(related_files(&[id], &m, &[])),
            &entry[2],
        );
    }

    // ─── tours: a step's focus with the derived edges of its view (the last graph view with that id) ───
    let map_of = |view: Option<&Value>| -> FocusOptions<'_, '_> {
        let found = view
            .filter(|v| !v.is_object() && !v.is_array())
            .and_then(|v| {
                (0..views.len())
                    .rev()
                    .find(|&k| maps[k].is_some() && views[k].get("id") == Some(v))
            });
        FocusOptions {
            derived_edges: found.and_then(|k| maps[k].as_ref()),
        }
    };
    let mut tours: Vec<Value> = Vec::new();
    for tour in m.tours() {
        for step in tour
            .get("steps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let focus = strings(&step["focus"]);
            let step_id = step.get("id").filter(|id| !id.is_null()).cloned();
            let found = if step.is_null() {
                json!({ "throws": "Cannot read properties of null (reading 'view')" })
            } else {
                answer(code_focus(&focus, &m, &map_of(step.get("view"))))
            };
            tours.push(json!([
                tour.get("id"),
                step_id,
                found,
                answer(related_files(&focus, &m, &[])),
            ]));
        }
    }
    let expected_tours = expected["tours"].as_array().expect("tours");
    d.same(
        || format!("{name}: the tour steps"),
        &json!(tours.len()),
        &json!(expected_tours.len()),
    );
    for (actual, exp) in tours.iter().zip(expected_tours) {
        let what = |part: &str| format!("{name}: tour {} step {} {part}", exp[0], exp[1]);
        d.same(
            || what("ids"),
            &json!([actual[0], actual[1]]),
            &json!([exp[0], exp[1]]),
        );
        d.carried(|| what("codeFocus"), &actual[2], &exp[2]);
        d.carried(|| what("relatedFiles"), &actual[3], &exp[3]);
    }

    // ─── config and test ranges handed to relatedFiles ───
    let extra: Vec<FocusRange> = code_focus(&ids, &m, &no_edges)
        .map(|all| {
            all.into_iter()
                .filter(|r| matches!(r.role, Some(AnchorRole::Config | AnchorRole::Test)))
                .collect()
        })
        .unwrap_or_default();
    let expected_extra = &expected["extra"];
    d.carried(
        || format!("{name}: extra"),
        &json!(extra),
        &expected_extra[0],
    );
    d.carried(
        || format!("{name}: relatedFiles([], extra)"),
        &answer(related_files::<&str>(&[], &m, &extra)),
        &expected_extra[1],
    );
    d.carried(
        || format!("{name}: relatedFiles(ids[..5], extra)"),
        &answer(related_files(&ids[..ids.len().min(5)], &m, &extra)),
        &expected_extra[2],
    );

    // ─── source files ───
    let referenced = referenced_files(explainer, index, &ReferencedFilesOptions::default());
    let lean = referenced_files(explainer, index, &ReferencedFilesOptions { stubs: false });
    d.carried(
        || format!("{name}: referencedFiles"),
        &answer(referenced.clone()),
        &expected["referenced"][0],
    );
    d.carried(
        || format!("{name}: referencedFiles without stubs"),
        &answer(lean.clone()),
        &expected["referenced"][1],
    );
    d.carried(
        || format!("{name}: baseSourceFiles"),
        &json!(base_source_files(explainer, index)),
        &expected["base"][0],
    );
    let base_focus: Vec<FocusRange> = collect_anchors(explainer)
        .iter()
        .flat_map(|site| base_anchor_focus(std::slice::from_ref(site.anchor), &site.element_id))
        .collect();
    d.carried(
        || format!("{name}: baseAnchorFocus"),
        &json!(base_focus),
        &expected["base"][1],
    );

    // ─── pruneIndex ───
    let files: Vec<String> = index.index().files.iter().map(|f| f.path.clone()).collect();
    let mut sets: Vec<(&str, Vec<String>)> = vec![
        ("none", Vec::new()),
        ("first file", files[..files.len().min(1)].to_vec()),
        ("all", files.clone()),
    ];
    if let Ok(referenced) = &referenced {
        let half = referenced.iter().step_by(2).cloned().collect();
        sets.push(("referenced", referenced.clone()));
        sets.push(("half", half));
    }
    if let Ok(lean) = &lean {
        sets.push(("referenced without stubs", lean.clone()));
    }
    let some_kinds = [ReferenceKind::Read, ReferenceKind::TypeRef];
    let mut runs: Vec<(&str, &str, Value)> = Vec::new();
    for (set, set_files) in &sets {
        runs.push((
            set,
            "files only",
            prune_answer(index, set_files, None, None),
        ));
        runs.push((
            set,
            "explainer",
            prune_answer(index, set_files, Some(explainer), None),
        ));
        if *set == "referenced" {
            runs.push((
                set,
                "explainer, both ends: none",
                prune_answer(index, set_files, Some(explainer), Some(&[])),
            ));
            runs.push((
                set,
                "explainer, both ends: read and type-ref",
                prune_answer(index, set_files, Some(explainer), Some(&some_kinds)),
            ));
        }
    }
    let expected_prune = expected["prune"].as_array().expect("prune");
    d.same(
        || format!("{name}: the prune runs"),
        &json!(runs.len()),
        &json!(expected_prune.len()),
    );
    for ((set, label, actual), exp) in runs.iter().zip(expected_prune) {
        d.same_text(
            || format!("{name}: pruneIndex, {set}, {label}"),
            &json!([set, label, actual]),
            exp,
        );
    }
}

fn explainer_of(value: &Value) -> Explainer {
    Explainer::from_value(value.clone()).expect("an explainer is an object")
}

#[test]
fn focus_related_files_source_files_and_pruning_of_small_worlds_are_typescripts() {
    let mut d = Differences::default();
    let related = &common::golden_list("focus.cases.json", "related")[0];
    let graph_worlds = common::golden_list("graph.cases.json", "worlds");
    let worlds = common::golden_list("focus.cases.json", "worlds");
    assert!(worlds.len() >= 9);
    for world in &worlds {
        let name = world["name"].as_str().expect("a name");
        let source = if name == "related" {
            related
        } else {
            graph_worlds
                .iter()
                .find(|w| w["name"] == name)
                .unwrap_or_else(|| panic!("no world {name} in graph.cases.json"))
        };
        let index = common::model_of(&source["index"]);
        check_focus(
            &mut d,
            name,
            &explainer_of(&source["explainer"]),
            &index,
            world,
        );
    }
    assert!(d.seen() > 2000, "{} answers", d.seen());
    d.finish();
}

#[test]
fn focus_related_files_source_files_and_pruning_of_explainers_validation_rejects_are_typescripts() {
    let mut d = Differences::default();
    let index = common::model_of(&common::golden_list("graph.cases.json", "index")[0]);
    let shell = common::golden_list("graph.cases.json", "shell").remove(0);
    let graph_cases = common::golden_list("graph.cases.json", "loose");
    let cases = common::golden_list("focus.cases.json", "loose");
    assert_eq!(cases.len(), graph_cases.len());
    let mut thrown = 0;
    for (case, graph_case) in cases.iter().zip(&graph_cases) {
        let what = case[0].as_str().expect("a name");
        assert_eq!(graph_case[0], case[0]);
        // shell({ ...parts, views: [view, ...parts.views] })
        let mut explainer = shell.as_object().cloned().expect("an object");
        let parts = graph_case[2].as_object().cloned().unwrap_or_default();
        let mut views = vec![graph_case[1].clone()];
        views.extend(
            parts
                .get("views")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .cloned(),
        );
        for (key, value) in parts {
            set_field(&mut explainer, &key, value);
        }
        set_field(&mut explainer, "views", json!(views));
        let explainer = explainer_of(&Value::Object(explainer));
        let m = ExplainerModel::new(&explainer, &index);
        let mut candidates: Result<Vec<String>, Error> = Ok(Vec::new());
        for view in m.views() {
            match (&mut candidates, view_candidates(view, &m, None)) {
                (Ok(all), Ok(more)) => all.extend(more),
                (Ok(_), Err(error)) => candidates = Err(error),
                _ => {}
            }
        }
        thrown += usize::from(candidates.is_err());
        d.carried(
            || format!("{what}: candidates"),
            &answer(candidates.clone()),
            &case[1],
        );
        if let Ok(candidates) = &candidates {
            d.carried(
                || format!("{what}: codeFocus"),
                &answer(code_focus(candidates, &m, &FocusOptions::default())),
                &case[2],
            );
            d.carried(
                || format!("{what}: relatedFiles"),
                &answer(related_files(candidates, &m, &[])),
                &case[3],
            );
        }
        d.carried(
            || format!("{what}: referencedFiles"),
            &answer(referenced_files(&explainer, &index, &Default::default())),
            &case[4],
        );
        let pruned = prune_index(
            &index,
            &PruneOptions {
                files: &["src/a.ts".to_string()],
                explainer: Some(&explainer),
                both_ends: None,
            },
        )
        .map(|result| json!([result.symbols, result.refs]));
        d.carried(|| format!("{what}: pruneIndex"), &answer(pruned), &case[5]);
    }
    assert!(cases.len() > 250, "{} cases", cases.len());
    assert!(thrown > 30, "{thrown} explainers TypeScript throws for");
    d.finish();
}

/// The related file sets TypeScript made, read as the typed port reads a value no typed field can hold (the
/// header of related_files.rs): a stored edge's `id`, `label` and `summary` that are no text, and an anchor's
/// `file`, are the text JavaScript prints for them; a cached `startLine` that is no whole number is 0.
fn typed(sets: &Value) -> Value {
    let printed = |value: Option<&Value>| match value {
        Some(Value::String(text)) => text.clone(),
        other => js_string(other),
    };
    let mut sets = sets.clone();
    for set in sets.as_array_mut().into_iter().flatten() {
        let set = set.as_object_mut().expect("a set");
        for key in ["id", "label", "summary"] {
            if let Some(value) = set.get(key) {
                let text = printed(Some(value));
                set_field(set, key, json!(text));
            }
        }
        for evidence in set
            .get_mut("evidence")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let file = printed(evidence.get("file"));
            let line = js_integer(&evidence["line"]).unwrap_or(0);
            *evidence = json!({ "file": file, "line": line });
        }
    }
    sets
}

/// Compares related file sets, the typed way where TypeScript's hold junk. Returns whether they did.
fn same_related(
    d: &mut Differences,
    what: impl FnOnce() -> String,
    actual: &Value,
    expected: &Value,
) -> bool {
    if common::carried_digest(expected).is_some() || common::thrown(expected).is_some() {
        d.carried(what, actual, expected);
        return false;
    }
    let read = typed(expected);
    d.same_text(what, actual, &read);
    read != *expected
}

#[test]
fn related_files_of_stored_edges_with_junk_in_them_are_typescripts() {
    let mut d = Differences::default();
    let related = &common::golden_list("focus.cases.json", "related")[0];
    let index = common::model_of(&related["index"]);
    let cases = common::golden_list("focus.cases.json", "looseEdges");
    let concept = common::with_over(
        common::stored(&common::concept("concept:r", Vec::new())),
        json!({ "related": ["edge:x"] }),
    );
    let concept = json!([concept]);
    let (mut thrown, mut junk) = (0, 0);
    for case in &cases {
        let what = case[0].as_str().expect("a name");
        let mut explainer = related["explainer"]
            .as_object()
            .cloned()
            .expect("an object");
        set_field(&mut explainer, "edges", json!([case[1]]));
        set_field(&mut explainer, "concepts", concept.clone());
        let explainer = explainer_of(&Value::Object(explainer));
        let m = ExplainerModel::new(&explainer, &index);
        let selected = strings(&case[2]);
        thrown += usize::from(common::thrown(&case[3]).is_some());
        junk += usize::from(same_related(
            &mut d,
            || format!("{what}: relatedFiles({selected:?})"),
            &answer(related_files(&selected, &m, &[])),
            &case[3],
        ));
    }
    assert!(cases.len() > 90, "{} cases", cases.len());
    assert!(thrown > 20, "{thrown} cases TypeScript throws for");
    assert!(
        junk > 10,
        "{junk} answers with a value no typed field holds"
    );
    d.finish();
}

#[test]
fn related_files_read_a_concepts_related_as_typescript_iterates_it() {
    let mut d = Differences::default();
    let related = &common::golden_list("focus.cases.json", "related")[0];
    let index = common::model_of(&related["index"]);
    let cases = common::golden_list("focus.cases.json", "looseConcepts");
    let mut thrown = 0;
    for case in &cases {
        let what = case[0].as_str().expect("a name");
        let concept = common::with_over(
            common::stored(&common::concept("concept:r", Vec::new())),
            json!({ "related": case[1] }),
        );
        let mut explainer = related["explainer"]
            .as_object()
            .cloned()
            .expect("an object");
        set_field(&mut explainer, "edges", json!([case[2]]));
        set_field(&mut explainer, "concepts", json!([concept]));
        let explainer = explainer_of(&Value::Object(explainer));
        let m = ExplainerModel::new(&explainer, &index);
        let selected = strings(&case[3]);
        thrown += usize::from(common::thrown(&case[4]).is_some());
        same_related(
            &mut d,
            || format!("{what}: relatedFiles({selected:?})"),
            &answer(related_files(&selected, &m, &[])),
            &case[4],
        );
    }
    assert!(cases.len() > 80, "{} cases", cases.len());
    assert!(thrown > 40, "{thrown} cases TypeScript throws for");
    d.finish();
}

#[test]
fn focus_related_files_source_files_and_pruning_of_the_committed_explainers_are_typescripts() {
    let mut d = Differences::default();
    let mut names = Vec::new();
    for golden in common::golden_graphs() {
        let path = common::golden_dir().join(format!("{}.focus.json", golden.name));
        let Ok(text) = std::fs::read_to_string(&path) else {
            assert_eq!(golden.name, "xpl", "{} is committed", path.display());
            continue;
        };
        let expected: Value = serde_json::from_str(&text).expect("JSON");
        // the explainer golden_graphs read is the one this file was written from
        if expected["explainer"] != golden.answers["explainer"] {
            assert_eq!(
                golden.name, "xpl",
                "update the golden (rust/PORTING.md, \"Tests\")"
            );
            eprintln!("xpl.focus.json is left out: it was written from another explainer");
            continue;
        }
        check_focus(
            &mut d,
            &golden.name,
            &golden.explainer,
            &golden.index,
            &expected,
        );
        names.push(golden.name.clone());
        eprintln!(
            "compared with TypeScript on {}: {} answers so far",
            golden.name,
            d.seen()
        );
    }
    assert!(names.len() >= 3, "{names:?}");
    assert!(d.seen() > 400, "{} answers", d.seen());
    d.finish();
}
