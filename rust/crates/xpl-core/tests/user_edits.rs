//! Port of `packages/core/test/user-edits.test.ts`: one test per TypeScript test, same names and literals.

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::util::JsonMap;
use xpl_core::{
    apply_patch, apply_user_edits, create_explainer, derive_graph, make_graph_edits,
    make_user_edit, reresolve_explainer, Actor, ApplyOptions, CreateExplainerOptions,
    DeriveOptions, EditCollection, Explainer, ExplainerModel, GraphEdit, IndexModel,
    ResolveOptions, UserEditFailure,
};

/// `makeWorld({ files })`: each file `(path, text)`; no text is ten filler lines.
fn world_of(files: &[(&str, Option<&str>)]) -> World {
    let files = files
        .iter()
        .map(|(path, text)| {
            let mut decl = file(path);
            decl.text = text.map(str::to_string);
            decl
        })
        .collect();
    make_world(WorldDecl {
        commit: None,
        files,
        symbols: Vec::new(),
        refs: Vec::new(),
    })
}

fn world() -> World {
    world_of(&[("a.ts", Some("function run() {}"))])
}

fn initial(w: &World) -> Explainer {
    create_explainer(CreateExplainerOptions {
        title: "Demo",
        repo_name: "Demo",
        repo_url: None,
        index: &w.model,
        index_path: ".explainer/index-c1.json",
    })
}

/// `applyPatch(ex, patch, model, getText, { actor })`, which must be ok.
#[track_caller]
fn patched(w: &World, index: &IndexModel, ex: &Explainer, patch: Value, actor: Actor) -> Explainer {
    let texts = world_texts(w);
    let r = apply_patch(ex, &patch, index, &texts, &ApplyOptions { actor }).expect("no throw");
    assert!(r.ok, "{}", serde_json::to_string(&r.issues).unwrap());
    r.explainer
}

struct Saved {
    ex: Explainer,
    inverse: Value,
}

impl Saved {
    fn json(&self) -> Value {
        self.ex.clone().into_value()
    }
}

fn try_edits(
    w: &World,
    index: &IndexModel,
    ex: &Explainer,
    edits: &Value,
) -> Result<Saved, UserEditFailure> {
    let texts = world_texts(w);
    let r = apply_user_edits(ex, edits, index, &texts)?;
    Ok(Saved {
        ex: r.explainer,
        inverse: Value::Array(r.inverse),
    })
}

/// `applyUserEdits(ex, edits, model, getText)`, which must not throw.
#[track_caller]
fn edits(w: &World, ex: &Explainer, edits: &Value) -> Saved {
    try_edits(w, &w.model, ex, edits).unwrap_or_else(|e| panic!("{}", e.message()))
}

/// `expect(() => applyUserEdits(...)).toThrow(text)`.
#[track_caller]
fn throws(w: &World, ex: &Explainer, edit_list: &Value, text: &str) {
    match try_edits(w, &w.model, ex, edit_list) {
        Ok(_) => panic!("no throw, expected {text}"),
        Err(e) => assert!(
            e.message().contains(text),
            "{} does not contain {text}",
            e.message()
        ),
    }
}

fn map(value: Value) -> JsonMap {
    match value {
        Value::Object(map) => map,
        other => panic!("{other} is no object"),
    }
}

fn user_edit(
    ex: &Explainer,
    w: &World,
    collection: EditCollection,
    id: &str,
    after: Value,
) -> Value {
    make_user_edit(ex, &w.model, collection, id, &map(after))
        .unwrap_or_else(|e| panic!("{}", e.message()))
        .to_value()
}

fn graph_edits(ex: &Explainer, w: &World, action: GraphEdit) -> Value {
    let list = make_graph_edits(ex, &w.model, "view:map", &action)
        .unwrap_or_else(|e| panic!("{}", e.message()));
    Value::Array(list.iter().map(|edit| edit.to_value()).collect())
}

fn node<'v>(ex: &'v Value, id: &str) -> &'v Value {
    by_id(&ex["nodes"], id).unwrap_or(&Value::Null)
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| id.to_string()).collect()
}

/// `deriveGraph(model.view("view:map"), model).nodes.map((n) => [n.id, n.parent])`.
fn parents(w: &World, ex: &Explainer, hidden_cleared: bool) -> Vec<(String, Option<String>)> {
    let model = ExplainerModel::new(ex, &w.model);
    let mut view = model.view("view:map").expect("view:map").clone();
    if hidden_cleared {
        view["hidden"] = json!([]);
    }
    let graph = derive_graph(&view, &model, &DeriveOptions::default()).expect("a graph");
    graph
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.parent.clone()))
        .collect()
}

fn pairs(list: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
    list.iter()
        .map(|(id, parent)| (id.to_string(), parent.map(str::to_string)))
        .collect()
}

/// `nodes.map((n) => [n.id, n.members])`.
fn members_of(ex: &Value) -> Vec<(Value, Value)> {
    ex["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            (
                n["id"].clone(),
                n.get("members").cloned().unwrap_or(Value::Null),
            )
        })
        .collect()
}

/// `{ edges, stubs }` of a derived graph as JSON, and the whole graph: the tests compare graphs with `toEqual`.
fn graph_json(w: &World, ex: &Explainer) -> Value {
    let model = ExplainerModel::new(ex, &w.model);
    let view = model.view("view:map").expect("view:map").clone();
    serde_json::to_value(derive_graph(&view, &model, &DeriveOptions::default()).expect("a graph"))
        .unwrap()
}

// ─── bounded user edits ─────────────────────────────────────────────────────────────────────────

#[test]
fn undoes_only_edited_fields_keeps_unrelated_edits_and_keeps_user_protection() {
    let w = world();
    let initial = initial(&w);
    let edit = user_edit(
        &initial,
        &w,
        EditCollection::Nodes,
        "file:a.ts",
        json!({ "summary": "Runs work." }),
    );
    let saved = edits(&w, &initial, &json!([edit]));
    assert_match(
        node(&saved.json(), "file:a.ts"),
        &json!({ "summary": "Runs work.", "provenance": { "origin": "user" } }),
    );
    let other = patched(
        &w,
        &w.model,
        &saved.ex,
        json!({ "nodes": [{ "id": "file:a.ts", "detail": "Someone else's detail." }] }),
        Actor::User,
    );
    let undone = edits(&w, &other, &saved.inverse);
    assert_match(
        node(&undone.json(), "file:a.ts"),
        &json!({ "detail": "Someone else's detail." }),
    );
    assert!(node(&undone.json(), "file:a.ts").get("summary").is_none());
    let redone = edits(&w, &undone.ex, &undone.inverse);
    assert_eq!(node(&redone.json(), "file:a.ts")["summary"], "Runs work.");
    let llm = patched(
        &w,
        &w.model,
        &redone.ex,
        json!({ "nodes": [{ "id": "file:a.ts", "summary": "Generated replacement." }] }),
        Actor::Llm,
    );
    assert_eq!(
        node(&llm.into_value(), "file:a.ts")["summary"],
        "Runs work."
    );
}

#[test]
fn refuses_conflicting_fields_and_unsupported_payloads_without_changing_the_artifact() {
    let w = world();
    let initial = initial(&w);
    let edit = user_edit(
        &initial,
        &w,
        EditCollection::Nodes,
        "file:a.ts",
        json!({ "summary": "My summary." }),
    );
    let saved = edits(&w, &initial, &json!([edit]));
    let newer = edits(
        &w,
        &saved.ex,
        &json!([user_edit(
            &saved.ex,
            &w,
            EditCollection::Nodes,
            "file:a.ts",
            json!({ "summary": "Someone else's summary." })
        )]),
    );
    throws(
        &w,
        &newer.ex,
        &saved.inverse,
        "summary changed since this edit",
    );
    assert_eq!(
        node(&newer.json(), "file:a.ts")["summary"],
        "Someone else's summary."
    );
    for after in [
        json!({ "unsupported": [] }),
        json!({ "provenance": { "origin": "llm" } }),
        json!({ "summary": 42 }),
    ] {
        let forged = with_over(edit.clone(), json!({ "after": after }));
        throws(
            &w,
            &initial,
            &json!([forged]),
            "Invalid or unsupported edit field",
        );
    }
}

#[test]
fn saves_checked_evidence_builds_conditional_inverses_and_protects_it_from_later_llm_patches() {
    let w = world_of(&[("a.ts", Some("const first = 1;\nconst second = 2;"))]);
    let setup = patched(
        &w,
        &w.model,
        &initial(&w),
        json!({
            "concepts": [{ "id": "concept:run", "label": "Run", "summary": "Old text.", "anchors": [{ "file": "a.ts", "span": { "from": 0, "to": 0 }, "role": "usage" }] }],
        }),
        Actor::Llm,
    );
    let saved = edits(
        &w,
        &setup,
        &json!([user_edit(
            &setup,
            &w,
            EditCollection::Concepts,
            "concept:run",
            json!({ "summary": "Checked by the author.", "anchors": [{ "file": "a.ts", "find": "const second = 2;", "role": "definition" }] }),
        )]),
    );
    assert_match(
        &saved.json()["concepts"][0],
        &json!({
            "summary": "Checked by the author.",
            "anchors": [{ "file": "a.ts", "span": { "from": 1, "to": 1 }, "role": "definition", "resolved": { "status": "ok" } }],
            "provenance": { "origin": "llm", "userFields": ["summary", "anchors"] },
        }),
    );
    let before = &saved.inverse[0]["before"]["anchors"];
    assert_eq!(before.as_array().unwrap().len(), 1);
    assert_match(&before[0], &json!({ "span": { "from": 1, "to": 1 } }));
    let mut moved = w.index.clone();
    moved.commit = "c2".to_string();
    let index = IndexModel::new(moved);
    let texts = world_texts(&w);
    let (fresh, _) = reresolve_explainer(&saved.ex, &index, &texts, &ResolveOptions::default())
        .expect("no throw");
    let undone =
        try_edits(&w, &index, &fresh, &saved.inverse).unwrap_or_else(|e| panic!("{}", e.message()));
    assert_match(
        &undone.json()["concepts"][0],
        &json!({ "summary": "Old text.", "anchors": [{ "span": { "from": 0, "to": 0 } }] }),
    );
    let redone = try_edits(&w, &index, &undone.ex, &undone.inverse)
        .unwrap_or_else(|e| panic!("{}", e.message()));
    let revised = patched(
        &w,
        &index,
        &redone.ex,
        json!({
            "concepts": [{
                "id": "concept:run",
                "summary": "Generated replacement.",
                "anchors": [{ "file": "missing.ts", "role": "usage" }],
                "detail": "New generated detail.",
            }],
        }),
        Actor::Llm,
    );
    assert_match(
        &revised.into_value()["concepts"][0],
        &json!({ "summary": "Checked by the author.", "detail": "New generated detail.", "anchors": [{ "file": "a.ts", "span": { "from": 1, "to": 1 } }] }),
    );
}

fn three_files() -> World {
    world_of(&[("a.ts", None), ("b.ts", None), ("outside.ts", None)])
}

#[test]
fn groups_visible_siblings_undoes_their_exact_structure_and_preserves_references_during_regeneration(
) {
    let w = three_files();
    let setup = patched(
        &w,
        &w.model,
        &initial(&w),
        json!({
            "nodes": [{ "id": "grp:outer", "label": "Outer", "members": ["file:a.ts", "file:b.ts"] }],
            "edges": [{
                "id": "edge:work", "from": "file:a.ts", "to": "file:b.ts", "kind": "calls", "label": "Work",
                "anchors": [
                    { "file": "a.ts", "span": { "from": 0, "to": 0 }, "role": "usage" },
                    { "file": "b.ts", "span": { "from": 0, "to": 0 }, "role": "definition" },
                ],
            }],
            "views": [{ "id": "view:map", "type": "graph", "title": "Map", "include": ["grp:outer", "file:a.ts", "file:b.ts"] }],
            "tours": [{ "id": "tour:walk", "title": "Walk", "steps": [{ "id": "walk:1", "view": "view:map", "focus": ["file:a.ts", "edge:work"] }] }],
        }),
        Actor::Llm,
    );
    let group = GraphEdit::Group {
        id: "grp:work".into(),
        label: "Work".into(),
        members: ids(&["file:a.ts", "file:b.ts"]),
    };
    let saved = edits(&w, &setup, &graph_edits(&setup, &w, group));
    assert_eq!(
        parents(&w, &saved.ex, false),
        pairs(&[
            ("file:a.ts", Some("grp:work")),
            ("file:b.ts", Some("grp:work")),
            ("grp:outer", None),
            ("grp:work", Some("grp:outer"))
        ])
    );
    let setup_json = setup.clone().into_value();
    assert_eq!(saved.json()["edges"], setup_json["edges"]);
    assert_eq!(saved.json()["tours"], setup_json["tours"]);
    let refreshed = patched(
        &w,
        &w.model,
        &saved.ex,
        json!({
            "nodes": [{ "id": "grp:outer", "members": [] }],
            "views": [{ "id": "view:map", "type": "graph", "include": [] }],
            "remove": ["grp:work"],
        }),
        Actor::Llm,
    );
    let refreshed_json = refreshed.clone().into_value();
    assert_eq!(refreshed_json["nodes"], saved.json()["nodes"]);
    assert_eq!(refreshed_json["views"], saved.json()["views"]);
    let undone = edits(&w, &refreshed, &saved.inverse);
    assert_eq!(members_of(&undone.json()), members_of(&setup_json));
    assert_eq!(
        undone.json()["views"][0]["include"],
        json!(["grp:outer", "file:a.ts", "file:b.ts"])
    );
    let redone = edits(&w, &undone.ex, &undone.inverse);
    assert_eq!(members_of(&redone.json()), members_of(&saved.json()));
}

#[test]
fn regroups_visible_children_of_a_hidden_container_and_undoes_its_exact_membership() {
    let w = three_files();
    let setup = patched(
        &w,
        &w.model,
        &initial(&w),
        json!({
            "nodes": [{ "id": "grp:old", "label": "Old", "members": ["file:a.ts", "file:outside.ts", "file:b.ts"] }],
            "views": [{ "id": "view:map", "type": "graph", "title": "Map", "include": ["grp:old", "file:a.ts", "file:b.ts"] }],
        }),
        Actor::User,
    );
    let hidden = edits(
        &w,
        &setup,
        &graph_edits(
            &setup,
            &w,
            GraphEdit::Hide {
                ids: ids(&["grp:old"]),
            },
        ),
    );
    assert_eq!(
        parents(&w, &hidden.ex, false),
        pairs(&[("file:a.ts", None), ("file:b.ts", None)])
    );
    let group = GraphEdit::Group {
        id: "grp:z-new".into(),
        label: "New".into(),
        members: ids(&["file:a.ts", "file:b.ts"]),
    };
    let grouped = edits(&w, &hidden.ex, &graph_edits(&hidden.ex, &w, group));
    assert_eq!(
        parents(&w, &grouped.ex, false),
        pairs(&[
            ("file:a.ts", Some("grp:z-new")),
            ("file:b.ts", Some("grp:z-new")),
            ("grp:z-new", None)
        ])
    );
    assert_eq!(
        node(&grouped.json(), "grp:old")["members"],
        json!(["file:outside.ts", "grp:z-new"])
    );
    assert_eq!(node(&grouped.json(), "grp:z-new")["parent"], "grp:old");
    let undone = edits(&w, &grouped.ex, &grouped.inverse);
    assert_eq!(members_of(&undone.json()), members_of(&hidden.json()));
    assert_eq!(undone.json()["views"], hidden.json()["views"]);
    assert_eq!(
        parents(&w, &undone.ex, false),
        pairs(&[("file:a.ts", None), ("file:b.ts", None)])
    );
}

#[test]
fn ungroups_inside_a_hidden_parent_while_retaining_containment_and_exact_undo() {
    let w = world_of(&[("a.ts", None), ("b.ts", None)]);
    let setup = patched(
        &w,
        &w.model,
        &initial(&w),
        json!({
            "nodes": [
                { "id": "grp:old", "label": "Old", "members": ["grp:inner"] },
                { "id": "grp:inner", "parent": "grp:old", "label": "Inner", "members": ["file:a.ts", "file:b.ts"] },
            ],
            "views": [{ "id": "view:map", "type": "graph", "title": "Map", "include": ["grp:old", "grp:inner"], "hidden": ["grp:old"] }],
        }),
        Actor::User,
    );
    let ungrouped = edits(
        &w,
        &setup,
        &graph_edits(
            &setup,
            &w,
            GraphEdit::Ungroup {
                id: "grp:inner".into(),
            },
        ),
    );
    assert_eq!(
        parents(&w, &ungrouped.ex, false),
        pairs(&[("file:a.ts", None), ("file:b.ts", None)])
    );
    assert_eq!(
        parents(&w, &ungrouped.ex, true),
        pairs(&[
            ("file:a.ts", Some("grp:old")),
            ("file:b.ts", Some("grp:old")),
            ("grp:old", None)
        ])
    );
    let setup_json = setup.clone().into_value();
    assert_eq!(ungrouped.json()["nodes"], setup_json["nodes"]);
    let undone = edits(&w, &ungrouped.ex, &ungrouped.inverse);
    assert_eq!(undone.json()["views"], setup_json["views"]);
    assert_eq!(undone.json()["nodes"], setup_json["nodes"]);
}

#[test]
fn hides_and_restores_derived_arrows_and_stubs_without_changing_evidence_and_undo_restores_absent_hidden(
) {
    let decl = WorldDecl {
        commit: None,
        files: vec![file("a.ts"), file("b.ts"), file("outside.ts")],
        symbols: vec![
            sym("a.ts#run", 1, 3),
            sym("b.ts#run", 1, 3),
            sym("outside.ts#run", 1, 3),
        ],
        refs: vec![
            reference("a.ts#run", "b.ts#run", 2),
            reference("b.ts#run", "outside.ts#run", 2),
        ],
    };
    let w = make_world(decl);
    let setup = patched(
        &w,
        &w.model,
        &initial(&w),
        json!({ "views": [{ "id": "view:map", "type": "graph", "title": "Map", "include": ["file:a.ts", "file:b.ts"] }] }),
        Actor::Llm,
    );
    let graph = graph_json(&w, &setup);
    assert_eq!(ids_of(&graph["edges"]), ["edge:calls:file:a.ts->file:b.ts"]);
    assert_eq!(
        ids_of(&graph["stubs"]),
        ["stub:out:file:b.ts->ghost:file:outside.ts"]
    );
    let hide_ids = ids(&[ids_of(&graph["edges"])[0], ids_of(&graph["stubs"])[0]]);
    let hidden = edits(
        &w,
        &setup,
        &graph_edits(
            &setup,
            &w,
            GraphEdit::Hide {
                ids: hide_ids.clone(),
            },
        ),
    );
    assert_eq!(graph_json(&w, &hidden.ex)["edges"], json!([]));
    assert_eq!(graph_json(&w, &hidden.ex)["stubs"], json!([]));
    let refresh = patched(
        &w,
        &w.model,
        &hidden.ex,
        json!({ "views": [{ "id": "view:map", "type": "graph", "hidden": [] }] }),
        Actor::Llm,
    );
    assert_eq!(refresh.into_value()["views"][0]["hidden"], json!(hide_ids));
    let restored = edits(
        &w,
        &hidden.ex,
        &graph_edits(
            &hidden.ex,
            &w,
            GraphEdit::Restore {
                ids: hide_ids.clone(),
            },
        ),
    );
    assert_eq!(graph_json(&w, &restored.ex), graph);
    let undone = edits(&w, &hidden.ex, &hidden.inverse);
    assert!(undone.json()["views"][0].get("hidden").is_none());
    assert_eq!(graph_json(&w, &undone.ex), graph);
}

#[test]
fn ungroups_only_this_map_retains_links_to_the_stored_group_and_restores_the_exact_inclusion_order()
{
    let w = three_files();
    let setup = patched(
        &w,
        &w.model,
        &initial(&w),
        json!({
            "nodes": [{ "id": "grp:work", "label": "Work", "members": ["file:a.ts", "file:b.ts"] }],
            "edges": [{ "id": "edge:work", "from": "grp:work", "to": "file:outside.ts", "kind": "calls", "label": "Work" }],
            "views": [
                { "id": "view:map", "type": "graph", "title": "Map", "include": ["file:outside.ts", "grp:work"], "layout": { "grp:work": { "x": 1, "y": 2 } } },
                { "id": "view:other", "type": "graph", "title": "Other", "include": ["grp:work"] },
            ],
            "tours": [{ "id": "tour:walk", "title": "Walk", "steps": [{ "id": "walk:1", "view": "view:map", "focus": ["grp:work"] }] }],
        }),
        Actor::User,
    );
    let saved = edits(
        &w,
        &setup,
        &graph_edits(
            &setup,
            &w,
            GraphEdit::Ungroup {
                id: "grp:work".into(),
            },
        ),
    );
    assert_eq!(
        saved.json()["views"][0]["include"],
        json!(["file:outside.ts", "file:a.ts", "file:b.ts"])
    );
    let setup_json = setup.clone().into_value();
    for list in ["nodes", "edges", "tours"] {
        assert_eq!(saved.json()[list], setup_json[list], "{list}");
    }
    assert_eq!(saved.json()["views"][1], setup_json["views"][1]);
    let undone = edits(&w, &saved.ex, &saved.inverse);
    assert_eq!(
        undone.json()["views"][0]["include"],
        json!(["file:outside.ts", "grp:work"])
    );
}

fn map_of_two(w: &World) -> Explainer {
    patched(
        w,
        &w.model,
        &initial(w),
        json!({ "views": [{ "id": "view:map", "type": "graph", "title": "Map", "include": ["file:a.ts", "file:b.ts"] }] }),
        Actor::Llm,
    )
}

#[test]
fn refuses_group_creation_undo_after_enrichment_or_new_references_without_removing_anything() {
    let w = world_of(&[("a.ts", None), ("b.ts", None)]);
    let setup = map_of_two(&w);
    let group = GraphEdit::Group {
        id: "grp:work".into(),
        label: "Work".into(),
        members: ids(&["file:a.ts", "file:b.ts"]),
    };
    let saved = edits(&w, &setup, &graph_edits(&setup, &w, group));
    let enrich = patched(
        &w,
        &w.model,
        &saved.ex,
        json!({ "nodes": [{ "id": "grp:work", "summary": "Another author's summary." }] }),
        Actor::User,
    );
    throws(&w, &enrich, &saved.inverse, "node changed since this edit");
    let linked = patched(
        &w,
        &w.model,
        &saved.ex,
        json!({ "tours": [{ "id": "tour:walk", "title": "Walk", "steps": [{ "id": "walk:1", "view": "view:map", "focus": ["grp:work"] }] }] }),
        Actor::User,
    );
    throws(&w, &linked, &saved.inverse, "grp:work");
    assert_eq!(
        node(&linked.into_value(), "grp:work")["members"],
        json!(["file:a.ts", "file:b.ts"])
    );
}

#[test]
fn rejects_forged_graph_fields_structural_existence_edits_and_invalid_group_references_at_the_edit_boundary(
) {
    let w = world_of(&[("a.ts", None), ("b.ts", None)]);
    let setup = map_of_two(&w);
    let node = json!({ "label": "Work", "parent": "repo", "members": ["file:a.ts", "file:b.ts"], "anchors": [] });
    let cases = [
        (
            json!({ "collection": "views", "id": "view:map", "before": { "hidden": null }, "after": { "scope": { "root": "repo" } } }),
            "Invalid or unsupported graph edit field",
        ),
        (
            json!({ "collection": "nodes", "id": "file:a.ts", "before": { "members": [] }, "after": { "members": [] } }),
            "Structural graph fields can only edit groups",
        ),
        (
            json!({ "collection": "groups", "id": "file:a.ts", "before": { "node": null }, "after": { "node": node } }),
            "Only group nodes support existence edits",
        ),
        (
            json!({
                "collection": "groups", "id": "grp:work", "before": { "node": null },
                "after": { "node": with_over(node.clone(), json!({ "provenance": { "origin": "llm" } })) },
            }),
            "Invalid or unsupported edit field: provenance",
        ),
        (
            json!({
                "collection": "groups", "id": "grp:work", "before": { "node": null },
                "after": { "node": with_over(node.clone(), json!({ "members": ["file:absent.ts"] })) },
            }),
            "member: unknown file \"absent.ts\"",
        ),
    ];
    for (edit, error) in cases {
        throws(&w, &setup, &json!([edit]), error);
    }
    assert_eq!(setup.into_value()["nodes"], json!([]));
}

#[test]
fn pins_and_resets_through_bounded_history_and_retains_graph_edits_during_regeneration() {
    let w = world_of(&[("a.ts", None), ("b.ts", None)]);
    let setup = patched(
        &w,
        &w.model,
        &initial(&w),
        json!({
            "nodes": [{ "id": "grp:work", "label": "Work", "members": ["file:a.ts", "file:b.ts"] }],
            "views": [{ "id": "view:map", "type": "graph", "title": "Map", "include": ["grp:work", "file:a.ts", "file:b.ts"] }],
        }),
        Actor::Llm,
    );
    let layout = |saved: &Saved| saved.json()["views"][0].get("layout").cloned();
    let pinned = json!({ "file:a.ts": { "x": -25, "y": 160 } });
    let pin_a = GraphEdit::Pin {
        id: "file:a.ts".into(),
        position: json!({ "x": -25, "y": 160 }),
    };
    let pin = edits(&w, &setup, &graph_edits(&setup, &w, pin_a));
    assert_eq!(layout(&pin), Some(pinned.clone()));
    assert_eq!(
        pin.json()["views"][0]["provenance"]["userFields"],
        json!(["layout"])
    );
    let undone = edits(&w, &pin.ex, &pin.inverse);
    assert_eq!(layout(&undone), None);
    let redone = edits(&w, &undone.ex, &undone.inverse);
    assert_eq!(layout(&redone), Some(pinned.clone()));
    let reset = edits(
        &w,
        &pin.ex,
        &graph_edits(&pin.ex, &w, GraphEdit::Reset { ids: None }),
    );
    assert_eq!(layout(&reset), None);
    let reset_undo = edits(&w, &reset.ex, &reset.inverse);
    assert_eq!(layout(&reset_undo), Some(pinned.clone()));
    let inner = GraphEdit::Group {
        id: "grp:inner".into(),
        label: "Inner".into(),
        members: ids(&["file:a.ts", "file:b.ts"]),
    };
    let grouped = edits(&w, &pin.ex, &graph_edits(&pin.ex, &w, inner));
    let hidden = edits(
        &w,
        &grouped.ex,
        &graph_edits(
            &grouped.ex,
            &w,
            GraphEdit::Hide {
                ids: ids(&["file:b.ts"]),
            },
        ),
    );
    let refresh = patched(
        &w,
        &w.model,
        &hidden.ex,
        json!({
            "nodes": [{ "id": "grp:work", "members": [] }],
            "remove": ["grp:inner"],
            "views": [{ "id": "view:map", "type": "graph", "include": [], "hidden": [], "layout": { "file:a.ts": { "x": 0, "y": 0 } } }],
        }),
        Actor::Llm,
    )
    .into_value();
    assert_eq!(refresh["nodes"], hidden.json()["nodes"]);
    assert_eq!(refresh["views"], hidden.json()["views"]);
    // JSON has no Infinity: a position that is not a finite number is refused the same way
    let infinite = map(json!({ "layout": { "file:a.ts": { "x": "Infinity", "y": 0 } } }));
    let refused = make_user_edit(
        &pin.ex,
        &w.model,
        EditCollection::Views,
        "view:map",
        &infinite,
    );
    assert!(refused.is_err_and(|e| e.message().contains("layout")));
    let bad_key = user_edit(
        &pin.ex,
        &w,
        EditCollection::Views,
        "view:map",
        json!({ "layout": { "edge:bad": { "x": 0, "y": 0 } } }),
    );
    match try_edits(&w, &w.model, &pin.ex, &json!([bad_key])) {
        Ok(_) => panic!("no throw"),
        Err(e) => {
            let message = e.message().to_lowercase();
            let edge = message
                .find("layout")
                .is_some_and(|at| message[at..].contains("edge") || message[at..].contains("node"));
            assert!(edge, "{message}");
        }
    }
    let pin_b = GraphEdit::Pin {
        id: "file:b.ts".into(),
        position: json!({ "x": 300, "y": 200 }),
    };
    let other_pin = edits(&w, &pin.ex, &graph_edits(&pin.ex, &w, pin_b));
    throws(&w, &other_pin.ex, &pin.inverse, "layout changed");
    let selected = GraphEdit::Reset {
        ids: Some(ids(&["file:b.ts"])),
    };
    let selected_reset = edits(&w, &other_pin.ex, &graph_edits(&other_pin.ex, &w, selected));
    assert_eq!(layout(&selected_reset), Some(pinned));
}
