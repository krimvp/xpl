//! Port of `packages/core/test/live.test.ts`, one test per `it(...)`, then live.rs compared with TypeScript
//! on live guides the TypeScript CLI drafted (`tests/golden/live/`) and on explainers with malformed entries
//! (`tests/golden/live.cases.json`).
//!
//! One test of the file stays for a later porter: "takes a box of only code the change deleted as pointing at
//! code, not as a box without members" needs `validateExplainer`. The three of "lint of the design level" came
//! with lint.rs (at the end). `says_about_real_live_guides_what_typescript_says` also compares what TypeScript's
//! lint builds from `liveSummary`, `designFiles`, `liftChange` and `unassignedFiles` alone.

mod common;

use common::{
    explainer_with, file, golden_dir, graph_view, group, llm, make_world, stored, sym, text_with,
    Differences, World, WorldDecl,
};
use indexmap::IndexMap;
use serde_json::{json, Value};
use xpl_core::{
    box_change_words, design_files, design_level, design_step_id, is_design_box, lift_change,
    live_summary, live_trail, part_views, path_slug, removed_boxes, removed_id, unassigned_files,
    BoxChange, BoxChangeLines, BoxChangeStatus, Explainer, ExplainerModel, GetText, IndexModel,
    LiveFileBox, LiveStatus, LiveSummary, LiveSymbol, LiveTotals, SymbolChange, SymbolKind,
    ZoomLevel, DESIGN_VIEW_ID, LIVE_TOUR_ID,
};

/// A live guide in small: the system map holds the service, which opens the map of its parts (a folder and a
/// file), and the folder opens the map of its files. The change edits `store/memory.ts` inside a function, adds
/// `store/disk.ts`, deletes `store/legacy.ts` and the whole folder `src/old`, and edits a test.
fn world() -> World {
    make_world(WorldDecl {
        commit: Some("wt-1".to_string()),
        files: vec![
            file("src/main.ts").lines(10),
            file("src/store/memory.ts").text(&text_with(12, &[])),
            file("src/store/disk.ts").lines(5),
            file("src/fresh/a.ts").lines(3),
            file("test/main.test.ts").lines(10),
        ],
        symbols: vec![
            sym("src/store/memory.ts#MemoryStore", 1, 6).kind(SymbolKind::Class),
            sym("src/store/memory.ts#evict", 8, 12).kind(SymbolKind::Function),
            sym("src/store/disk.ts#DiskStore", 1, 5).kind(SymbolKind::Class),
        ],
        refs: vec![],
    })
}

fn change() -> Value {
    json!({
        "base": "a".repeat(40),
        "head": "wt-1",
        "worktree": true,
        "files": [
            {
                "path": "src/store/memory.ts",
                "status": "modified",
                "hunks": [{ "oldStart": 7, "oldLines": 0, "newStart": 8, "newLines": 5 }],
            },
            {
                "path": "src/store/disk.ts",
                "status": "added",
                "hunks": [{ "oldStart": 0, "oldLines": 0, "newStart": 1, "newLines": 5 }],
            },
            {
                "path": "src/fresh/a.ts",
                "status": "added",
                "hunks": [{ "oldStart": 0, "oldLines": 0, "newStart": 1, "newLines": 3 }],
            },
            {
                "path": "src/store/legacy.ts",
                "status": "deleted",
                "hunks": [{ "oldStart": 1, "oldLines": 4, "newStart": 0, "newLines": 0 }],
            },
            {
                "path": "src/old/one.ts",
                "status": "deleted",
                "hunks": [{ "oldStart": 1, "oldLines": 2, "newStart": 0, "newLines": 0 }],
            },
            {
                "path": "src/old/two.ts",
                "status": "deleted",
                "hunks": [{ "oldStart": 1, "oldLines": 1, "newStart": 0, "newLines": 0 }],
            },
            {
                "path": "test/main.test.ts",
                "status": "modified",
                "hunks": [{ "oldStart": 2, "oldLines": 1, "newStart": 2, "newLines": 1 }],
            },
        ],
    })
}

/// A stored part with the keys of `over` put over it: TypeScript's `{ ...part, ...over }`.
fn with(mut part: Value, over: Value) -> Value {
    if let (Value::Object(part), Value::Object(over)) = (&mut part, over) {
        part.extend(over);
    }
    part
}

fn dir(path: &str, over: Value) -> Value {
    let name = path.rsplit('/').next().unwrap_or(path);
    with(
        json!({
            "id": format!("dir:{path}"),
            "kind": "dir",
            "label": format!("TODO: 1-3 plain words for this part (now: {name})"),
            "parent": "dir:src",
            "anchors": [],
            "provenance": stored(&llm()),
        }),
        over,
    )
}

/// TypeScript's `group(id, members, over)` as the stored node.
fn grp(id: &str, members: &[&str], over: Value) -> Value {
    with(stored(&group(id, members)), over)
}

fn views(ids: &[(&str, &[&str])]) -> Vec<Value> {
    ids.iter()
        .map(|(id, include)| stored(&graph_view(id, include)))
        .collect()
}

/// The parts of TypeScript's `model(over)`: its nodes, views and tours.
fn guide_parts(tour: bool) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let views = views(&[
        ("view:system", &["grp:app"]),
        (
            "view:overview",
            &["dir:src/store", "dir:src/fresh", "file:src/main.ts"],
        ),
        (
            "view:map-src-store",
            &["file:src/store/memory.ts", "file:src/store/disk.ts"],
        ),
    ]);
    let nodes = vec![
        grp(
            "grp:app",
            &["dir:src/store", "dir:src/fresh", "file:src/main.ts"],
            json!({ "opens": "view:overview", "role": "service" }),
        ),
        dir("src/store", json!({ "opens": "view:map-src-store" })),
        dir("src/fresh", json!({})),
    ];
    let tours = if tour {
        vec![json!({
            "id": "tour:live",
            "title": "Jobs survive a restart",
            "summary": "A disk store keeps jobs.",
            "steps": [
                {
                    "id": "part-src-store",
                    "view": "view:map-src-store",
                    "focus": ["file:src/store/disk.ts"],
                    "note": "### Jobs go to disk\n\nBefore: memory only. Now: a disk store.",
                },
            ],
        })]
    } else {
        Vec::new()
    };
    (nodes, views, tours)
}

fn guide_of(nodes: Vec<Value>, views: Vec<Value>, tours: Vec<Value>) -> Explainer {
    explainer_with(json!({
        "index": { "path": ".explainer/index-wt-1.json", "commit": "wt-1" },
        "change": change(),
        "nodes": nodes,
        "views": views,
        "tours": tours,
    }))
}

/// TypeScript's `model(over)`, as the explainer the model is built over.
fn guide(tour: bool) -> Explainer {
    let (nodes, views, tours) = guide_parts(tour);
    guide_of(nodes, views, tours)
}

fn words(lifted: &IndexMap<String, BoxChange>) -> Vec<(&str, String)> {
    lifted
        .iter()
        .map(|(id, change)| (id.as_str(), box_change_words(change)))
        .collect()
}

fn paths(files: &[xpl_core::LiveFile]) -> Vec<&str> {
    files.iter().map(|file| file.path.as_str()).collect()
}

fn view_id(view: &Value) -> &str {
    view["id"].as_str().expect("a view has an id")
}

// ─── liftChange: a change deep in a file lights every level above it ────────────────────────────

#[test]
fn marks_the_file_its_part_and_the_service_each_with_what_it_holds() {
    let w = world();
    let ex = guide(false);
    let lifted = lift_change(
        &ExplainerModel::new(&ex, &w.model),
        &change(),
        [
            "grp:app",
            "dir:src/store",
            "dir:src/fresh",
            "file:src/store/memory.ts",
            "file:src/store/disk.ts",
            "file:src/main.ts",
            "sym:src/store/memory.ts#evict",
            "sym:src/store/memory.ts#MemoryStore",
        ],
    )
    .unwrap();
    assert_eq!(
        words(&lifted),
        [
            // the service holds its parts' changes, deleted files of a part included; the test is in no part
            ("grp:app", "1 changed · 2 new · 3 removed".to_string()),
            ("dir:src/store", "1 changed · 1 new · 1 removed".to_string()),
            // a folder all of whose files are new is new itself, not a container of changes
            ("dir:src/fresh", "New".to_string()),
            ("file:src/store/memory.ts", "Changed".to_string()),
            ("file:src/store/disk.ts", "New".to_string()),
            ("sym:src/store/memory.ts#evict", "New".to_string()),
        ]
    );
    assert_eq!(lifted["dir:src/store"].status, BoxChangeStatus::Inside);
    assert_eq!(
        lifted["grp:app"].lines,
        BoxChangeLines {
            added: 13,
            removed: 7
        }
    );
}

#[test]
fn marks_nothing_without_a_change_in_the_boxs_code() {
    let w = world();
    let ex = guide(false);
    let no_files = with(change(), json!({ "files": [] }));
    let lifted = lift_change(
        &ExplainerModel::new(&ex, &w.model),
        &no_files,
        ["grp:app", "dir:src/store"],
    )
    .unwrap();
    assert_eq!(lifted.len(), 0);
}

// ─── removedBoxes: deleted files on the map of their folder ─────────────────────────────────────

#[test]
fn draws_a_deleted_file_on_its_folders_map_and_a_deleted_folder_on_its_parents() {
    let w = world();
    let ex = guide(false);
    let m = ExplainerModel::new(&ex, &w.model);
    let boxes = |id: &str| -> Vec<(String, &'static str, String)> {
        removed_boxes(&m, &change(), m.view(id).expect("the view"))
            .unwrap()
            .into_iter()
            .map(|b| (b.id, b.kind.as_str(), b.label))
            .collect()
    };
    assert_eq!(
        boxes("view:map-src-store"),
        [(
            "removed:src/store/legacy.ts".to_string(),
            "file",
            "legacy.ts".to_string()
        )]
    );
    // legacy.ts counts on the store box that is drawn there; the gone folder is a box of its own
    assert_eq!(
        boxes("view:overview"),
        [("removed:src/old".to_string(), "dir", "old".to_string())]
    );
    assert_eq!(boxes("view:system"), []);
}

// ─── liveSummary: the changed parts, with their files ───────────────────────────────────────────

#[test]
fn lists_each_changed_part_with_its_files_symbols_and_where_each_box_is() {
    let w = world();
    let ex = guide(false);
    let summary = live_summary(&ExplainerModel::new(&ex, &w.model), &change(), None, None).unwrap();
    assert_eq!(
        summary.totals,
        LiveTotals {
            files: 7,
            added: 14,
            removed: 8
        }
    );
    let parts: Vec<(&str, &str, String, Vec<&str>)> = summary
        .parts
        .iter()
        .map(|p| {
            (
                p.id.as_str(),
                p.label.as_str(),
                box_change_words(&p.change),
                paths(&p.files),
            )
        })
        .collect();
    assert_eq!(
        parts,
        [
            (
                "dir:src/store",
                "TODO: 1-3 plain words for this part (now: store)",
                "1 changed · 1 new · 1 removed".to_string(),
                vec![
                    "src/store/memory.ts",
                    "src/store/disk.ts",
                    "src/store/legacy.ts"
                ],
            ),
            (
                "dir:src/fresh",
                "TODO: 1-3 plain words for this part (now: fresh)",
                "New".to_string(),
                vec!["src/fresh/a.ts"],
            ),
            (
                "removed:src/old",
                "old",
                "Removed".to_string(),
                vec!["src/old/one.ts", "src/old/two.ts"],
            ),
        ]
    );
    let place = |id: &str| {
        Some(LiveFileBox {
            id: id.to_string(),
            view: "view:map-src-store".to_string(),
        })
    };
    let new = |name: &str| LiveSymbol {
        name: name.to_string(),
        status: SymbolChange::New,
    };
    let store: Vec<_> = summary.parts[0]
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.r#box.clone(), f.symbols.clone()))
        .collect();
    assert_eq!(
        store,
        [
            (
                "src/store/memory.ts",
                place("file:src/store/memory.ts"),
                vec![new("evict")],
            ),
            (
                "src/store/disk.ts",
                place("file:src/store/disk.ts"),
                vec![new("DiskStore")],
            ),
            (
                "src/store/legacy.ts",
                place("removed:src/store/legacy.ts"),
                vec![],
            ),
        ]
    );
    assert_eq!(paths(&summary.elsewhere), ["test/main.test.ts"]);
}

#[test]
fn takes_a_parts_explanation_from_its_tour_live_step() {
    let w = world();
    let ex = guide(true);
    let m = ExplainerModel::new(&ex, &w.model);
    let summary = live_summary(&m, &change(), m.tour("tour:live"), None).unwrap();
    assert!(summary.parts[0]
        .note
        .as_deref()
        .is_some_and(|note| note.contains("Before: memory only.")));
    assert_eq!(summary.parts[0].step_id.as_deref(), Some("part-src-store"));
    assert_eq!(summary.parts[1].note, None);
}

/// A base anchor on the whole of a file the change deleted: code a design box held before the change.
fn base_file(file: &str) -> Value {
    json!({
        "file": file,
        "at": "base",
        "role": "definition",
        "hash": "sha256-v2:x",
        "resolved": {
            "commit": "a".repeat(40),
            "range": { "startLine": 1, "endLine": 2 },
            "status": "ok",
        },
    })
}

/// The parts of TypeScript's `designModel()`.
///
/// The same guide with a design level: boxes of the change's design concepts that cut across folders, on
/// `view:design`. The store box holds the store folder and the deleted `src/old/one.ts` (moved without git mv);
/// the old box held only deleted code; the idea is a sketch.
fn design_parts() -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let (mut nodes, mut views, mut tours) = guide_parts(true);
    nodes.extend([
        grp(
            "grp:design-store",
            &["dir:src/store"],
            json!({ "label": "Job storage", "anchors": [base_file("src/old/one.ts")] }),
        ),
        grp(
            "grp:design-fresh",
            &["dir:src/fresh"],
            json!({ "label": "Fresh start" }),
        ),
        grp(
            "grp:design-old",
            &[],
            json!({ "label": "Old path", "anchors": [base_file("src/old/two.ts")] }),
        ),
        grp(
            "grp:design-idea",
            &[],
            json!({ "label": "Later idea", "sketch": true, "role": "component" }),
        ),
        grp(
            "grp:design-main",
            &["file:src/main.ts"],
            json!({ "label": "Entry" }),
        ),
    ]);
    views.push(stored(&graph_view(
        "view:design",
        &[
            "grp:design-store",
            "grp:design-fresh",
            "grp:design-old",
            "grp:design-idea",
            "grp:design-main",
        ],
    )));
    tours[0]["steps"]
        .as_array_mut()
        .expect("the steps")
        .push(json!({
            "id": "design-store",
            "view": "view:design",
            "focus": ["grp:design-store"],
            "note": "### Storage moves to disk\n\nBefore: memory. Now: disk.",
        }));
    (nodes, views, tours)
}

fn design_guide() -> Explainer {
    let (nodes, views, tours) = design_parts();
    guide_of(nodes, views, tours)
}

fn trail_ids<'a>(levels: &'a [ZoomLevel<'_>]) -> Vec<(&'a str, &'a str)> {
    levels
        .iter()
        .map(|level| (view_id(level.view), level.r#box.as_str()))
        .collect()
}

// ─── the design level of a live guide ───────────────────────────────────────────────────────────

#[test]
fn counts_code_a_design_box_held_before_the_change_as_removed_and_a_box_of_only_deleted_code_as_removed(
) {
    let w = world();
    let ex = design_guide();
    let lifted = lift_change(
        &ExplainerModel::new(&ex, &w.model),
        &change(),
        [
            "grp:design-store",
            "grp:design-fresh",
            "grp:design-old",
            "grp:design-idea",
            "grp:design-main",
        ],
    )
    .unwrap();
    assert_eq!(
        words(&lifted),
        [
            (
                "grp:design-store",
                "1 changed · 1 new · 2 removed".to_string()
            ),
            ("grp:design-fresh", "New".to_string()),
            ("grp:design-old", "Removed".to_string()),
        ]
    );
    assert_eq!(lifted["grp:design-old"].status, BoxChangeStatus::Removed);
}

#[test]
fn is_a_lens_of_the_parts_level_under_the_system_map_on_the_trail() {
    let w = world();
    let ex = design_guide();
    let m = ExplainerModel::new(&ex, &w.model);
    let level = design_level(&m).unwrap().expect("a design level");
    assert_eq!(
        [view_id(level.view), view_id(level.of)],
        [DESIGN_VIEW_ID, "view:overview"]
    );
    assert_eq!(
        trail_ids(&live_trail(&m, DESIGN_VIEW_ID).unwrap()),
        [("view:system", "grp:app")]
    );
    assert_eq!(
        trail_ids(&live_trail(&m, "view:map-src-store").unwrap()),
        [
            ("view:system", "grp:app"),
            ("view:overview", "dir:src/store")
        ]
    );
    let plain = guide(false);
    assert_eq!(
        design_level(&ExplainerModel::new(&plain, &w.model)).unwrap(),
        None
    );
    assert_eq!(design_step_id("grp:design-store"), "design-store");
    assert_eq!(
        design_files(&m, "grp:design-store")
            .into_iter()
            .collect::<Vec<_>>(),
        ["src/store/disk.ts", "src/store/memory.ts"]
    );
}

#[test]
fn is_a_lens_of_the_system_map_when_the_project_has_several_programs() {
    let w = world();
    let (nodes, views, tours) = design_parts();
    // two programs on the system map, each opening the map of its inside
    let nodes = nodes
        .into_iter()
        .map(|n| {
            if n["id"] == "dir:src/fresh" {
                with(n, json!({ "opens": "view:fresh-inside" }))
            } else {
                n
            }
        })
        .collect();
    let mut views: Vec<Value> = views
        .into_iter()
        .map(|v| {
            if v["id"] == "view:system" {
                stored(&graph_view(
                    "view:system",
                    &["dir:src/store", "dir:src/fresh"],
                ))
            } else {
                v
            }
        })
        .collect();
    views.push(stored(&graph_view(
        "view:fresh-inside",
        &["file:src/fresh/a.ts"],
    )));
    let ex = guide_of(nodes, views, tours);
    let two = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        design_level(&two).unwrap().map(|level| view_id(level.of)),
        Some("view:system")
    );
    assert_eq!(live_trail(&two, DESIGN_VIEW_ID).unwrap(), []);
}

#[test]
fn lists_the_changed_design_boxes_first_in_what_changed_with_their_notes_and_files() {
    let w = world();
    let ex = design_guide();
    let m = ExplainerModel::new(&ex, &w.model);
    let summary = live_summary(&m, &change(), m.tour("tour:live"), None).unwrap();
    let design = summary.design.as_ref().expect("the design part");
    let boxes: Vec<Value> = design
        .boxes
        .iter()
        .map(|b| {
            json!([
                b.id,
                b.label,
                box_change_words(&b.change),
                b.step_id,
                paths(&b.files),
            ])
        })
        .collect();
    assert_eq!(
        boxes,
        [
            json!([
                "grp:design-store",
                "Job storage",
                "1 changed · 1 new · 2 removed",
                "design-store",
                [
                    "src/store/memory.ts",
                    "src/store/disk.ts",
                    "src/store/legacy.ts",
                    "src/old/one.ts"
                ],
            ]),
            json!([
                "grp:design-fresh",
                "Fresh start",
                "New",
                null,
                ["src/fresh/a.ts"]
            ]),
            json!([
                "grp:design-old",
                "Old path",
                "Removed",
                null,
                ["src/old/two.ts"]
            ]),
        ]
    );
    assert!(design.boxes[0]
        .note
        .as_deref()
        .is_some_and(|note| note.contains("Before: memory.")));
    assert_eq!(design.view, "view:design");
    assert_eq!(paths(&design.outside), ["test/main.test.ts"]);
    // the folder list stays as it is
    assert_eq!(
        summary
            .parts
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        ["dir:src/store", "dir:src/fresh", "removed:src/old"]
    );
    let plain = guide(false);
    assert_eq!(
        live_summary(
            &ExplainerModel::new(&plain, &w.model),
            &change(),
            None,
            None
        )
        .unwrap()
        .design,
        None
    );
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// What `safe()` of the TypeScript recorder keeps: the answer, or `{ "throws": message }`.
fn safe<T: serde::Serialize>(answer: Result<T, xpl_core::Error>) -> Value {
    match answer {
        Ok(answer) => stored(&answer),
        Err(error) => json!({ "throws": error.to_string() }),
    }
}

fn text_list(list: Option<&Value>) -> Vec<&str> {
    xpl_core::util::arr(list)
        .iter()
        .filter_map(Value::as_str)
        .collect()
}

/// TypeScript's `plural(n, one)`.
fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The findings of `designChecks` in lint.ts that are made of nothing but what live.rs answers, in its
/// order: `[rule, elementId, message]`. Until lint.rs is ported, this is what proves that live.rs gives lint
/// what it needs.
fn live_lint(explainer: &Explainer, model: &ExplainerModel<'_>) -> Result<Value, xpl_core::Error> {
    let with_id = |list: &[Value], id: &str| list.iter().find(|entry| entry["id"] == id).cloned();
    let tour = with_id(explainer.tours(), LIVE_TOUR_ID);
    let view = with_id(explainer.views(), DESIGN_VIEW_ID);
    let change = explainer
        .get("change")
        .filter(|change| xpl_core::util::js_truthy(Some(change)));
    let mut found: Vec<Value> = Vec::new();
    let Some(view) = view else {
        if let (Some(_), Some(change)) = (&tour, change) {
            let parts = live_summary(model, change, None, None)?.parts.len();
            if parts >= 2 {
                found.push(json!([
                    "design-level",
                    LIVE_TOUR_ID,
                    format!("the change touches {parts} parts but the guide has no design level"),
                ]));
            }
        }
        return Ok(Value::Array(found));
    };
    let include = text_list(view.get("include"));
    let mut boxes: Vec<&str> = Vec::new();
    for node in explainer.nodes() {
        let id = node["id"].as_str().unwrap_or("");
        if is_design_box(id) && include.contains(&id) && !boxes.contains(&id) {
            boxes.push(id);
        }
    }
    let mut owner: IndexMap<String, &str> = IndexMap::new();
    for id in &boxes {
        for path in design_files(model, id) {
            match owner.get(&path) {
                None => {
                    owner.insert(path, id);
                }
                Some(first) => found.push(json!([
                    "design-level",
                    id,
                    format!("{path} is in two design boxes ({first}, {id}): give it to the one whose job it serves"),
                ])),
            }
        }
    }
    if let (Some(tour), Some(change)) = (&tour, change) {
        let steps = text_list(Some(&Value::Array(
            xpl_core::util::arr(tour.get("steps"))
                .iter()
                .map(|step| step["id"].clone())
                .collect(),
        )))
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
        for id in lift_change(model, change, &boxes)?.keys() {
            let step = design_step_id(id);
            if !steps.contains(&step) {
                found.push(json!([
                    "design-level",
                    LIVE_TOUR_ID,
                    format!("design box {id} changed but tour:live has no step {step}"),
                ]));
            }
        }
    }
    let unassigned = unassigned_files(model)?;
    if !unassigned.is_empty() {
        found.push(json!([
            "design-unassigned",
            DESIGN_VIEW_ID,
            format!(
                "{} {} in no design box: {}{}",
                plural(unassigned.len(), "added file"),
                if unassigned.len() == 1 { "is" } else { "are" },
                unassigned
                    .iter()
                    .take(8)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                if unassigned.len() > 8 { ", ..." } else { "" },
            ),
        ]));
    }
    Ok(Value::Array(found))
}

/// `liveAnswers` of the TypeScript recorder: every function of live.rs that takes a model, asked about one explainer. A
/// guide the CLI wrote (`real`) is also asked for the summary without the tour and without the texts, and
/// for what lint says about its design level.
fn live_answers(explainer: &Explainer, index: &IndexModel, texts: &Value, real: bool) -> Value {
    let model = ExplainerModel::new(explainer, index);
    let null = Value::Null;
    let change = explainer.get("change").unwrap_or(&null);
    let tour = model.tour(LIVE_TOUR_ID);
    let marks = |ids: &[&str]| {
        safe(lift_change(&model, change, ids).map(|lifted| {
            lifted
                .iter()
                .map(|(id, change)| json!([id, change, box_change_words(change)]))
                .collect::<Vec<_>>()
        }))
    };
    let trail = |id: &str| {
        safe(live_trail(&model, id).map(|levels| {
            levels
                .iter()
                .map(|level| json!([level.view["id"], level.r#box]))
                .collect::<Vec<_>>()
        }))
    };
    let changed: Vec<&str> = xpl_core::util::arr(change.get("files"))
        .iter()
        .filter_map(|file| file.get("path").and_then(Value::as_str))
        .collect();
    let mut ids: indexmap::IndexSet<String> = [
        "repo",
        "nope",
        "grp:nope",
        "file:nope.ts",
        "dir:nope",
        "sym:nope.ts#nope",
    ]
    .iter()
    .map(|id| id.to_string())
    .collect();
    let node_ids: Vec<&str> = explainer
        .nodes()
        .iter()
        .filter_map(|node| node.get("id").and_then(Value::as_str))
        .collect();
    ids.extend(node_ids.iter().map(|id| id.to_string()));
    let indexed: Vec<&str> = index.files().iter().map(|f| f.path.as_str()).collect();
    for path in indexed.iter().chain(&changed) {
        ids.insert(xpl_core::file_id(path));
        let mut dir = xpl_core::dir_of(path);
        while !dir.is_empty() {
            ids.insert(xpl_core::dir_id(dir));
            dir = xpl_core::dir_of(dir);
        }
    }
    for path in &changed {
        for s in index.symbols_in_file(path).iter() {
            ids.insert(xpl_core::sym_id(&s.file, &s.path));
        }
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let get_text = |file: &str| texts.get(file).and_then(Value::as_str).map(str::to_string);
    let get_text: &GetText<'_> = &get_text;
    let mut answers = json!({
        "views": model.views().iter().map(|view| json!({
            "id": view["id"],
            "marks": marks(&text_list(view.get("include"))),
            "removed": safe(removed_boxes(&model, change, view)),
            "trail": trail(view["id"].as_str().unwrap_or("")),
        })).collect::<Vec<_>>(),
        "code": marks(&ids),
        "parts": safe(part_views(&model).map(|views| views.iter().map(|view| view["id"].clone()).collect::<Vec<_>>())),
        "level": safe(design_level(&model).map(|level| level.map(|level| json!([level.view["id"], level.of["id"]])))),
        "designTrail": trail(DESIGN_VIEW_ID),
        "designFiles": node_ids.iter().filter(|id| is_design_box(id)).map(|id| json!([id, design_files(&model, id)])).collect::<Vec<_>>(),
        "unassigned": safe(unassigned_files(&model)),
        "nowhere": [safe(removed_boxes(&model, change, &Value::Null)), trail("view:nope")],
        "summaries": [safe(live_summary(&model, change, tour, Some(get_text)))],
    });
    if real {
        let summaries = answers["summaries"].as_array_mut().expect("a list");
        summaries.push(safe(live_summary(&model, change, None, None)));
        summaries.push(safe(live_summary(&model, change, tour, None)));
        answers["lint"] = safe(live_lint(explainer, &model));
    }
    answers
}

/// Compares the answers about every guide of a golden list, part by part.
fn same_guides(
    differ: &mut Differences,
    source: &str,
    guides: &[Value],
    index: &IndexModel,
    texts: &Value,
    lint: bool,
) {
    for guide in guides {
        let name = guide["name"].as_str().expect("a name");
        let explainer = Explainer::from_value(guide["explainer"].clone()).expect("an object");
        let answers = live_answers(&explainer, index, texts, lint);
        let (actual, expected) = (
            answers.as_object().expect("an object"),
            guide["answers"].as_object().expect("an object"),
        );
        assert_eq!(
            actual.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>()
        );
        for (key, expected) in expected {
            match (actual[key].as_array(), expected.as_array()) {
                // one by one, so that a difference names the view or the summary
                (Some(actual), Some(expected)) if actual.len() == expected.len() => {
                    for (at, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                        differ.same_text(
                            || format!("{source}, {name}: {key}[{at}]"),
                            actual,
                            expected,
                        );
                    }
                    // an empty list is an answer too
                    differ.same_text(
                        || format!("{source}, {name}: {key}"),
                        &json!(actual.len()),
                        &json!(expected.len()),
                    );
                }
                _ => differ.same_text(
                    || format!("{source}, {name}: {key}"),
                    &actual[key],
                    expected,
                ),
            }
        }
    }
}

#[test]
fn slugs_step_ids_and_words_are_what_typescript_makes() {
    let mut differ = Differences::default();
    for case in common::golden_list("live.cases.json", "slugs") {
        let path = case[0].as_str().expect("a path");
        differ.same(
            || format!("path_slug({path:?})"),
            &json!(path_slug(path)),
            &case[1],
        );
    }
    for case in common::golden_list("live.cases.json", "ids") {
        let id = case[0].as_str().expect("an id");
        differ.same(
            || format!("is_design_box, design_step_id, removed_id of {id:?}"),
            &json!([id, is_design_box(id), design_step_id(id), removed_id(id)]),
            &case,
        );
    }
    for case in common::golden_list("live.cases.json", "words") {
        let change: BoxChange = serde_json::from_value(case[0].clone()).expect("a box change");
        differ.same(
            || format!("box_change_words({})", case[0]),
            &json!(box_change_words(&change)),
            &case[1],
        );
        differ.same_text(
            || "a box change as JSON".to_string(),
            &stored(&change),
            &case[0],
        );
    }
    differ.finish();
}

#[test]
fn reads_malformed_guides_as_typescript_does() {
    let index = common::model_of(&common::golden_list("live.cases.json", "index")[0]);
    let texts = common::golden_list("live.cases.json", "texts").remove(0);
    let guides = common::golden_list("live.cases.json", "guides");
    let mut differ = Differences::default();
    same_guides(
        &mut differ,
        "live.cases.json",
        &guides,
        &index,
        &texts,
        false,
    );
    differ.finish();
}

/// The live guides `tests/golden/live/<fixture>.json`: each file with its index, the texts of the working
/// tree, the status the CLI printed, and the guides with what TypeScript answers.
fn live_guides() -> Vec<(String, Value)> {
    let mut found: Vec<(String, Value)> = std::fs::read_dir(golden_dir().join("live"))
        .expect("tests/golden/live")
        .filter_map(|entry| {
            let path = entry.expect("an entry").path();
            let name = path
                .file_name()?
                .to_str()?
                .strip_suffix(".json")?
                .to_string();
            if name.ends_with(".patch") {
                return None;
            }
            let text = std::fs::read_to_string(&path).expect("a golden file");
            Some((name, serde_json::from_str(&text).expect("JSON")))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

#[test]
fn says_about_real_live_guides_what_typescript_says() {
    let mut differ = Differences::default();
    let guides = live_guides();
    assert_eq!(guides.len(), 3, "the live guides of three fixtures");
    // the kinds of lint finding made of live.rs alone that the guides have, so that the comparison of
    // `lint` is not one of empty lists
    let mut rules: Vec<&str> = Vec::new();
    for (name, golden) in &guides {
        let index = common::model_of(&golden["index"][0]);
        let listed = golden["guides"].as_array().expect("the guides");
        same_guides(&mut differ, name, listed, &index, &golden["texts"][0], true);
        for guide in listed {
            for finding in guide["answers"]["lint"].as_array().expect("the findings") {
                let message = finding[2].as_str().expect("a message");
                for mark in [
                    "touches",
                    "has no step",
                    "in two design boxes",
                    "in no design box",
                ] {
                    if message.contains(mark) && !rules.contains(&mark) {
                        rules.push(mark);
                    }
                }
            }
        }
    }
    differ.finish();
    rules.sort();
    assert_eq!(
        rules,
        [
            "has no step",
            "in no design box",
            "in two design boxes",
            "touches"
        ]
    );
}

#[test]
fn writes_the_status_of_xpl_live_as_typescript_does() {
    let mut differ = Differences::default();
    for (name, golden) in &live_guides() {
        let status: LiveStatus =
            serde_json::from_value(golden["status"][0].clone()).expect("a status");
        differ.same_text(
            || format!("{name}: the status"),
            &stored(&status),
            &golden["status"][0],
        );
        assert_eq!(
            status.change,
            Some(live_totals(&golden["guides"][0])),
            "{name}"
        );
    }
    // every state, and every `null`
    for status in [
        json!({
            "schema": "xpl-live@1", "guide": "live", "state": "building", "updatedAt": null, "index": null,
            "base": null, "change": null,
            "explanation": { "backend": "claude", "state": "running", "explainedAt": "2026-01-02T03:04:05.000Z", "stale": false, "error": null },
            "error": null,
        }),
        json!({
            "schema": "xpl-live@1", "guide": "other", "state": "failed", "updatedAt": "2026-01-02T03:04:05.000Z", "index": "wt-35af5f4417",
            "base": { "rev": "origin/main", "sha": "a".repeat(40), "how": "merge-base" }, "change": { "files": 1, "added": 2, "removed": 3 },
            "explanation": { "backend": "claude", "state": "failed", "explainedAt": null, "stale": true, "error": "no patch" },
            "error": "the index failed",
        }),
        json!({
            "schema": "xpl-live@1", "guide": "live", "state": "watching", "updatedAt": null, "index": null,
            "base": { "rev": "main", "sha": "b".repeat(40), "how": "since" }, "change": null,
            "explanation": { "backend": "none", "state": "idle", "explainedAt": null, "stale": false, "error": null },
            "error": null,
        }),
    ] {
        let read: LiveStatus = serde_json::from_value(status.clone()).expect("a status");
        differ.same_text(|| "a status".to_string(), &stored(&read), &status);
    }
    differ.finish();
}

/// The totals of the summary TypeScript made of a guide: what the CLI puts into `LiveStatus.change`.
fn live_totals(guide: &Value) -> LiveTotals {
    let summary: LiveSummary =
        serde_json::from_value(guide["answers"]["summaries"][1].clone()).expect("a summary");
    summary.totals
}

// ─── lint of the design level (added with lint.rs) ──────────────────────────────────────────────

/// The design guide with `edit` applied to its parts; its design findings as `[rule, element, message]`.
fn design_findings(
    edit: impl FnOnce(&mut Vec<Value>, &mut Vec<Value>, &mut Vec<Value>),
) -> Vec<[String; 3]> {
    let w = world();
    let (mut nodes, mut views, mut tours) = design_parts();
    edit(&mut nodes, &mut views, &mut tours);
    let ex = guide_of(nodes, views, tours);
    xpl_core::lint_explainer(&ex, Some(&ExplainerModel::new(&ex, &w.model)))
        .unwrap()
        .findings
        .into_iter()
        .filter(|f| f.rule.as_str().starts_with("design-"))
        .map(|f| [f.rule.as_str().to_string(), f.element_id, f.message])
        .collect()
}

/// TypeScript's `withNodes`: the keys of `over` put over the node with that id.
fn with_node(nodes: &mut [Value], id: &str, over: Value) {
    for node in nodes.iter_mut() {
        if node["id"] == id {
            *node = with(node.take(), over.clone());
        }
    }
}

/// TypeScript's `designStep(note)`.
fn design_step(note: &str) -> Value {
    json!({ "id": "design", "view": "view:design", "focus": ["grp:design-store"], "note": note })
}

fn add_steps(tours: &mut [Value], steps: Vec<Value>) {
    for tour in tours {
        tour["steps"]
            .as_array_mut()
            .expect("the steps")
            .extend(steps.iter().cloned());
    }
}

fn found(rows: &[[&str; 3]]) -> Vec<[String; 3]> {
    rows.iter().map(|row| row.map(str::to_string)).collect()
}

#[test]
fn checks_what_is_on_the_design_map_the_members_and_the_steps_that_walk_it() {
    let result = design_findings(|nodes, views, tours| {
        with_node(
            nodes,
            "grp:design-fresh",
            json!({ "members": ["dir:src/fresh", "file:src/store/disk.ts", "sym:src/store/memory.ts#evict"] }),
        );
        for view in views.iter_mut() {
            if view["id"] == "view:design" && view["type"] == "graph" {
                view["include"]
                    .as_array_mut()
                    .expect("the include")
                    .push(json!("dir:src/store"));
            }
        }
        add_steps(
            tours,
            vec![design_step(
                "### Jobs move to disk\n\nBefore: memory. Now: disk.",
            )],
        );
    });
    assert_eq!(
        result,
        found(&[
            [
                "design-level",
                "view:design",
                "dir:src/store is on view:design but is not a design box (grp:design-<slug>), a sketch or an outside box",
            ],
            [
                "design-level",
                "grp:design-fresh",
                "member sym:src/store/memory.ts#evict of grp:design-fresh is not a file: or dir: id",
            ],
            [
                "design-level",
                "grp:design-fresh",
                "src/store/disk.ts is in two design boxes (grp:design-store, grp:design-fresh): give it to the one whose job it serves",
            ],
            ["design-level", "tour:live/design", "the design step names no risk: end it with \"Risk: …\""],
            [
                "design-level",
                "tour:live",
                "design box grp:design-fresh changed but tour:live has no step design-fresh",
            ],
            [
                "design-level",
                "tour:live",
                "design box grp:design-old changed but tour:live has no step design-old",
            ],
        ])
    );
}

#[test]
fn asks_for_a_design_level_once_a_change_spans_two_parts_and_none_on_other_guides() {
    let w = world();
    let findings = |ex: &Explainer| -> Vec<[String; 2]> {
        xpl_core::lint_explainer(ex, Some(&ExplainerModel::new(ex, &w.model)))
            .unwrap()
            .findings
            .into_iter()
            .filter(|f| f.rule.as_str().starts_with("design-"))
            .map(|f| [f.element_id, f.message])
            .collect()
    };
    assert_eq!(
        findings(&guide(true)),
        [[
            "tour:live".to_string(),
            "the change touches 3 parts but the guide has no design level".to_string()
        ]]
    );
    assert_eq!(findings(&guide(false)), Vec::<[String; 2]>::new());
}

#[test]
fn keeps_code_out_of_the_top_text_and_lists_added_files_in_no_design_box() {
    let result = design_findings(|nodes, _views, tours| {
        with_node(
            nodes,
            "grp:design-store",
            json!({ "label": "Store box", "summary": "Moves `MemoryStore` to disk." }),
        );
        with_node(
            nodes,
            "grp:design-fresh",
            json!({ "members": [], "summary": "Starts over in src/fresh/ with a clean slate." }),
        );
        with_node(
            nodes,
            "grp:design-main",
            json!({ "summary": "Calls runJob first." }),
        );
        // plain words that are also code literals in some language pass
        with_node(
            nodes,
            "grp:design-old",
            json!({ "summary": "Keeps the old path true to the code, or null." }),
        );
        for tour in tours.iter_mut() {
            tour["title"] = json!("Jobs in disk.ts");
        }
        let mut steps = vec![design_step(
            "### Storage moves to disk\n\nBefore: memory. Now: disk.\n\nRisk: jobs written twice.",
        )];
        steps.extend(["design-fresh", "design-old"].map(|id| {
            json!({
                "id": id,
                "view": "view:design",
                "focus": [format!("grp:{id}")],
                "note": "### A box\n\nBefore: none. Now: one.",
            })
        }));
        add_steps(tours, steps);
    });
    assert_eq!(
        result,
        found(&[
            [
                "design-words",
                "tour:live",
                "\"disk.ts\" names code (a path, a code span or an identifier) in the top text of the design level",
            ],
            [
                "design-words",
                "grp:design-store",
                "\"MemoryStore\" names code (a path, a code span or an identifier) in the top text of the design level",
            ],
            [
                "design-words",
                "grp:design-fresh",
                "\"src/fresh/\" names code (a path, a code span or an identifier) in the top text of the design level",
            ],
            [
                "design-words",
                "grp:design-main",
                "\"runJob\" names code (a path, a code span or an identifier) in the top text of the design level",
            ],
            ["design-unassigned", "view:design", "1 added file is in no design box: src/fresh/a.ts"],
        ])
    );
}
