//! The four tests of `packages/core/test/architecture.test.ts` about levels ("zoom levels", "opening a box
//! in place"), then levels.rs compared with TypeScript on the committed explainers and on explainers with
//! malformed entries.
//!
//! The TypeScript tests build their explainer with `applyPatch`. Until apply.rs is ported, the applied
//! explainers come from `tests/golden/model.cases.json` ("applied"), where the TypeScript recorder stores what
//! `applyPatch` made of the same patch. The two tests that derive a graph are in `architecture.rs`; the
//! other five need `applyPatch` or `validateExplainer` for what they assert.

mod common;

use std::borrow::Cow;
use std::collections::HashSet;

use common::{assert_same_json, jobrunner};
use indexmap::IndexSet;
use serde_json::{json, Value};
use xpl_core::{
    can_expand_in_place, expand_in_place, opens_view, parent_level, zoom_trail, Explainer,
    ExplainerModel, ZoomLevel, STACK_OVERFLOW_MESSAGE,
};

const RUNNER: &str = "file:src/runner.ts";
const QUEUE: &str = "file:src/queue.ts";
const WORKER: &str = "file:src/worker.ts";
const METRICS: &str = "file:src/metrics.ts";

/// TypeScript's `applied(PATCH)`, or `applied` of the patch with a file that opens the system view.
fn applied(name: &str) -> Explainer {
    let cases = common::model_cases("applied");
    let case = cases
        .iter()
        .find(|case| case["name"] == name)
        .unwrap_or_else(|| panic!("no applied explainer {name}"));
    Explainer::from_value(case["explainer"].clone()).expect("an object")
}

fn set(ids: &[&str]) -> IndexSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn trail<'a>(levels: &'a [ZoomLevel<'_>]) -> Vec<(&'a str, &'a str)> {
    levels
        .iter()
        .map(|level| {
            (
                level.view["id"].as_str().expect("an id"),
                level.r#box.as_str(),
            )
        })
        .collect()
}

// ─── zoom levels ────────────────────────────────────────────────────────────────────────────────

#[test]
fn lead_from_a_box_down_to_its_view_and_back_up() {
    let w = jobrunner();
    let ex = applied("PATCH");
    let model = ExplainerModel::new(&ex, &w.model);
    assert_eq!(
        parent_level(&model, "view:inside").map(|level| level.r#box),
        Some("grp:app".to_string())
    );
    assert_eq!(parent_level(&model, "view:system"), None);
    assert_eq!(
        trail(&zoom_trail(&model, "view:inside")),
        [("view:system", "grp:app")]
    );
    assert_eq!(zoom_trail(&model, "view:system"), []);
}

#[test]
fn stop_at_a_cycle() {
    let w = jobrunner();
    let ex = applied("PATCH, and a file that opens the system view");
    let model = ExplainerModel::new(&ex, &w.model);
    let levels = zoom_trail(&model, "view:inside");
    let views: Vec<&str> = trail(&levels).into_iter().map(|(view, _)| view).collect();
    assert_eq!(views, ["view:system"]);
}

// ─── opening a box in place ─────────────────────────────────────────────────────────────────────

/// The TypeScript test goes on to derive the graph of the opened view; that part is in `architecture.rs`.
#[test]
fn adds_the_boxes_of_the_view_it_opens_to_this_one_without_changing_the_view() {
    let w = jobrunner();
    let ex = applied("PATCH");
    let model = ExplainerModel::new(&ex, &w.model);
    let system = model.view("view:system").expect("the system view");
    assert!(can_expand_in_place(&model, "grp:app"));
    assert!(!can_expand_in_place(&model, "grp:db"));
    // TypeScript returns the view it was given
    assert!(matches!(
        expand_in_place(system, &model, &set(&[])),
        Cow::Borrowed(_)
    ));
    let opened = expand_in_place(system, &model, &set(&["grp:app"]));
    assert_eq!(
        opened["include"],
        json!(["grp:app", "grp:db", RUNNER, QUEUE, WORKER, METRICS])
    );
    assert_eq!(system["include"], json!(["grp:app", "grp:db"]));
}

#[test]
fn ignores_a_box_the_view_does_not_show() {
    let w = jobrunner();
    let ex = applied("PATCH");
    let model = ExplainerModel::new(&ex, &w.model);
    let inside = model.view("view:inside").expect("the inside view");
    assert!(matches!(
        expand_in_place(inside, &model, &set(&["grp:app"])),
        Cow::Borrowed(_)
    ));
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// `{ throws: message }` when TypeScript threw where this answer would be.
fn thrown(answer: &Value) -> Option<&str> {
    answer.as_object()?.get("throws")?.as_str()
}

fn levels_json(levels: &[ZoomLevel<'_>]) -> Value {
    json!(levels
        .iter()
        .map(|level| json!([level.view["id"], level.r#box]))
        .collect::<Vec<Value>>())
}

/// `levels`: for every view its parent level, its trail, and the view with every box opened in place
/// (`null` when it comes back as it was). `every_box` is the set the TypeScript recorder opened; `any_type` says that
/// it opened the boxes of views that are not graphs too.
fn check_levels(
    m: &ExplainerModel<'_>,
    answers: &Value,
    every_box: &IndexSet<String>,
    any_type: bool,
    name: &str,
) {
    let levels = answers["levels"].as_array().expect("levels");
    assert_eq!(m.views().len(), levels.len(), "{name}");
    for (view, answer) in m.views().iter().zip(levels) {
        let id = view["id"]
            .as_str()
            .expect("a view the model lists has an id");
        assert_eq!(answer["view"], id);
        let what = format!("{name}: {id}");
        let parent = parent_level(m, id);
        assert_same_json(
            &parent.map_or(Value::Null, |level| levels_json(&[level])[0].clone()),
            &answer["parent"],
            &what,
        );
        assert_same_json(&levels_json(&zoom_trail(m, id)), &answer["trail"], &what);
        let opened = if any_type || view["type"] == "graph" {
            expand_in_place(view, m, every_box)
        } else {
            Cow::Borrowed(*view)
        };
        let opened = match opened {
            Cow::Borrowed(_) => Value::Null,
            Cow::Owned(opened) => opened,
        };
        assert_same_json(&opened, &answer["expanded"], &what);
    }
}

#[test]
fn the_levels_of_the_committed_explainers_are_the_ones_typescript_finds() {
    // only xpl's own explainer has levels; the fixtures check that nothing is found where there is none
    for golden in common::golden_models() {
        let m = ExplainerModel::new(&golden.explainer, &golden.index);
        // the TypeScript recorder opens every node among the ids it asked about
        let every_box: IndexSet<String> = golden.answers["ids"]
            .as_array()
            .expect("ids")
            .iter()
            .filter_map(|answer| answer["id"].as_str())
            .filter(|id| m.has_node(id))
            .map(str::to_string)
            .collect();
        check_levels(&m, &golden.answers, &every_box, false, &golden.name);
        // every node that says what it opens, and no other
        let opens = golden.answers["opens"].as_array().expect("opens");
        let listed: HashSet<&str> = opens.iter().filter_map(|entry| entry[0].as_str()).collect();
        for id in &every_box {
            let says = m
                .node(id)
                .is_some_and(|node| node.to_value().get("opens").is_some());
            assert_eq!(says, listed.contains(id.as_str()), "{}: {id}", golden.name);
        }
        for entry in opens {
            let id = entry[0].as_str().expect("an id");
            assert_same_json(
                &json!([
                    id,
                    opens_view(&m, id).map(|view| &view["id"]),
                    can_expand_in_place(&m, id)
                ]),
                entry,
                &golden.name,
            );
        }
    }
}

#[test]
fn levels_over_malformed_entries_are_the_ones_typescript_finds() {
    let index = common::small_index();
    let mut found = 0;
    for case in common::model_cases("models") {
        let name = case["name"].as_str().expect("a name");
        let explainer = Explainer::from_value(case["explainer"].clone()).expect("an object");
        let m = ExplainerModel::new(&explainer, &index);
        let looping: HashSet<&str> = m.looping_groups().iter().copied().collect();
        // the TypeScript recorder opens every id it asked about, and here it opens views of any type
        let all: IndexSet<String> = case["ids"]
            .as_array()
            .expect("ids")
            .iter()
            .filter_map(|answer| answer["id"].as_str().map(str::to_string))
            .collect();
        check_levels(&m, &case, &all, true, name);
        found += case["levels"]
            .as_array()
            .expect("levels")
            .iter()
            .filter(|level| !level["parent"].is_null())
            .count();
        for entry in case["opens"].as_array().expect("opens") {
            let id = entry[0].as_str().expect("an id");
            // TypeScript builds the node first, and overflows its stack for a group in a parent loop
            if let Some(message) = thrown(&entry[1]) {
                assert_eq!(message, STACK_OVERFLOW_MESSAGE);
                assert!(looping.contains(id), "{name}: {id}");
                continue;
            }
            assert!(!looping.contains(id), "{name}: {id}");
            assert_same_json(
                &json!([
                    id,
                    opens_view(&m, id).map(|view| &view["id"]),
                    can_expand_in_place(&m, id)
                ]),
                entry,
                name,
            );
        }
    }
    assert!(found >= 2, "{found} views with a level above them");
}
