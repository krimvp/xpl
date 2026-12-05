//! Port of `packages/core/test/sequence.test.ts`, then the sequence helpers compared with TypeScript: on
//! views with frames, arms and steps of every shape (`tests/golden/model.cases.json`) and on the sequence
//! and flow views of the committed explainers.

mod common;

use common::{
    assert_same_json, explainer_with, jobrunner, jobrunner_decl, make_world, sequence_view, stored,
    sym, WorldDecl,
};
use serde_json::{json, Value};
use xpl_core::{
    frame_arms, participant_labels, resolve_frames, step_index, Explainer, ExplainerModel,
    ResolvedArm, ResolvedFrame, SequenceStep, StepKind, SymbolKind,
};

const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";

fn step(id: &str, from: &str, to: &str) -> SequenceStep {
    SequenceStep {
        id: id.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        label: id.to_string(),
        kind: StepKind::Call,
        edge: None,
        anchors: Vec::new(),
        summary: None,
        shape: None,
        next: None,
    }
}

fn view() -> Value {
    stored(&sequence_view(
        "view:v",
        &[DISPATCH, "file:src/queue.ts", "file:src/worker.ts"],
        vec![
            step("v:1", DISPATCH, "file:src/queue.ts"),
            step("v:2", DISPATCH, "file:src/worker.ts"),
            step("v:3", "file:src/worker.ts", "file:src/worker.ts"),
            step("v:4", DISPATCH, "file:src/queue.ts"),
            step("v:5", "file:src/queue.ts", DISPATCH),
        ],
    ))
}

/// `{ ...view, frames }`.
fn with_frames(frames: Value) -> Value {
    let mut view = view();
    view["frames"] = frames;
    view
}

fn frame(id: &str, from_step: &str, to_step: &str) -> Value {
    json!({
        "id": format!("frame:{id}"),
        "kind": "loop",
        "label": id,
        "fromStep": from_step,
        "toStep": to_step,
    })
}

fn frames(view: &Value) -> Vec<ResolvedFrame<'_>> {
    resolve_frames(view).expect("no frame is null")
}

fn arm(label: &str, from: usize, to: usize) -> ResolvedArm {
    ResolvedArm {
        label: label.to_string(),
        from,
        to,
    }
}

// ─── step lookups ───────────────────────────────────────────────────────────────────────────────

#[test]
fn finds_a_steps_position() {
    let view = view();
    assert_eq!(step_index(&view, "v:1"), Some(0));
    assert_eq!(step_index(&view, "v:5"), Some(4));
    assert_eq!(step_index(&view, "v:9"), None);
}

#[test]
fn tolerates_views_without_steps_or_participants() {
    let mut bare = view();
    for key in ["steps", "participants", "frames"] {
        bare.as_object_mut().unwrap().shift_remove(key);
    }
    assert_eq!(step_index(&bare, "v:1"), None);
    assert_eq!(frames(&bare), []);
}

// ─── resolveFrames ──────────────────────────────────────────────────────────────────────────────

#[test]
fn resolves_frames_to_inclusive_step_index_ranges() {
    let v = with_frames(json!([frame("a", "v:2", "v:4")]));
    assert_eq!(
        frames(&v),
        [ResolvedFrame {
            frame: &v["frames"][0],
            from: 1,
            to: 3,
            depth: 0,
            arms: vec![],
        }]
    );
}

#[test]
fn resolves_the_arms_of_an_alt_frame_and_drops_arms_that_do_not_split_its_steps() {
    let alt = |arms: Value| {
        let mut alt = frame("a", "v:2", "v:4");
        alt["kind"] = json!("alt");
        alt["arms"] = arms;
        with_frames(json!([alt]))
    };
    let split = alt(json!([
        { "label": "ok", "fromStep": "v:2", "toStep": "v:2" },
        { "label": "else", "fromStep": "v:3", "toStep": "v:4" },
    ]));
    assert_eq!(frames(&split)[0].arms, [arm("ok", 1, 1), arm("else", 2, 3)]);
    // a gap at v:3: the frame stays, drawn without lines
    let gap = alt(json!([
        { "label": "ok", "fromStep": "v:2", "toStep": "v:2" },
        { "label": "else", "fromStep": "v:4", "toStep": "v:4" },
    ]));
    let resolved: Vec<(&Value, Vec<ResolvedArm>)> = frames(&gap)
        .into_iter()
        .map(|r| (&r.frame["id"], r.arms))
        .collect();
    assert_eq!(resolved, [(&json!("frame:a"), vec![])]);
}

#[test]
fn computes_nesting_depth_from_containment() {
    let v = with_frames(json!([
        frame("inner", "v:3", "v:3"),
        frame("outer", "v:1", "v:5"),
        frame("middle", "v:2", "v:4"),
        frame("apart", "v:1", "v:1"),
    ]));
    let resolved: Vec<(&str, usize, usize, usize)> = frames(&v)
        .iter()
        .map(|r| (r.frame["id"].as_str().unwrap(), r.from, r.to, r.depth))
        .collect();
    assert_eq!(
        resolved,
        [
            ("frame:outer", 0, 4, 0),
            ("frame:apart", 0, 0, 1),
            ("frame:middle", 1, 3, 1),
            ("frame:inner", 2, 2, 2),
        ]
    );
}

#[test]
fn nests_frames_with_the_same_range_in_stored_order_first_is_outer() {
    let v = with_frames(json!([frame("x", "v:2", "v:3"), frame("y", "v:2", "v:3")]));
    let resolved: Vec<(&str, usize)> = frames(&v)
        .iter()
        .map(|r| (r.frame["id"].as_str().unwrap(), r.depth))
        .collect();
    assert_eq!(resolved, [("frame:x", 0), ("frame:y", 1)]);
}

#[test]
fn does_not_nest_frames_that_merely_overlap() {
    let v = with_frames(json!([frame("a", "v:1", "v:3"), frame("b", "v:2", "v:5")]));
    let depths: Vec<usize> = frames(&v).iter().map(|r| r.depth).collect();
    assert_eq!(depths, [0, 0]);
}

#[test]
fn drops_frames_with_unknown_steps_or_reversed_ranges() {
    let v = with_frames(json!([
        frame("bad", "v:9", "v:2"),
        frame("rev", "v:4", "v:2"),
        frame("ok", "v:1", "v:2"),
    ]));
    let ids: Vec<&str> = frames(&v)
        .iter()
        .map(|r| r.frame["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["frame:ok"]);
    assert_eq!(frames(&view()), []);
}

// ─── participantLabels ──────────────────────────────────────────────────────────────────────────

fn labels(view: &Value, model: &ExplainerModel<'_>) -> Vec<String> {
    participant_labels(view, model)
        .into_iter()
        .map(|entry| entry.label)
        .collect()
}

#[test]
fn uses_the_default_labels_left_to_right() {
    let w = jobrunner();
    let explainer = explainer_with(json!({}));
    let model = ExplainerModel::new(&explainer, &w.model);
    let found: Vec<(String, String)> = participant_labels(&view(), &model)
        .into_iter()
        .map(|entry| (entry.id, entry.label))
        .collect();
    assert_eq!(
        found,
        [
            (DISPATCH.to_string(), "Runner.dispatch".to_string()),
            ("file:src/queue.ts".to_string(), "queue.ts".to_string()),
            ("file:src/worker.ts".to_string(), "worker.ts".to_string()),
        ]
    );
}

#[test]
fn qualifies_participants_whose_labels_collide() {
    // two files called index.ts and two methods called Thing.go, in different files
    let world = make_world(WorldDecl {
        files: vec![
            common::file("a/index.ts").lines(10),
            common::file("b/index.ts").lines(10),
            common::file("a.ts").lines(10),
            common::file("b.ts").lines(10),
        ],
        symbols: vec![
            sym("a.ts#Thing", 1, 9).kind(SymbolKind::Class),
            sym("a.ts#Thing.go", 2, 4),
            sym("b.ts#Thing", 1, 9).kind(SymbolKind::Class),
            sym("b.ts#Thing.go", 2, 4),
        ],
        refs: vec![],
        ..jobrunner_decl()
    });
    let v = stored(&sequence_view(
        "view:t",
        &[
            "file:a/index.ts",
            "file:b/index.ts",
            "sym:a.ts#Thing.go",
            "sym:b.ts#Thing.go",
        ],
        vec![],
    ));
    let explainer = explainer_with(json!({}));
    let model = ExplainerModel::new(&explainer, &world.model);
    assert_eq!(
        labels(&v, &model),
        [
            "a/index.ts",
            "b/index.ts",
            "Thing.go (a.ts)",
            "Thing.go (b.ts)"
        ]
    );
}

#[test]
fn falls_back_to_the_id_when_nothing_better_distinguishes() {
    let w = jobrunner();
    let v = stored(&sequence_view("view:v", &["grp:a", "grp:b"], vec![]));
    let same = |id: &str| {
        json!({
            "id": id,
            "kind": "group",
            "parent": "repo",
            "label": "Same",
            "members": [],
            "anchors": [],
            "provenance": { "origin": "llm" },
        })
    };
    let explainer = explainer_with(json!({ "nodes": [same("grp:a"), same("grp:b")] }));
    let m = ExplainerModel::new(&explainer, &w.model);
    assert_eq!(labels(&v, &m), ["grp:a", "grp:b"]);
}

#[test]
fn honours_stored_labels() {
    let w = jobrunner();
    let explainer = explainer_with(json!({
        "nodes": [{
            "id": "file:src/queue.ts",
            "kind": "file",
            "parent": "dir:src",
            "label": "The queue",
            "anchors": [],
            "provenance": { "origin": "llm" },
        }],
    }));
    let m = ExplainerModel::new(&explainer, &w.model);
    let second = participant_labels(&view(), &m).remove(1);
    assert_eq!(
        (second.id.as_str(), second.label.as_str()),
        ("file:src/queue.ts", "The queue")
    );
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// `{ throws: message }` when TypeScript threw where this answer would be.
fn thrown(answer: &Value) -> Option<&str> {
    answer.as_object()?.get("throws")?.as_str()
}

/// `Math.max(0, (view.steps?.length ?? 1) - 1)`, as the TypeScript recorder asks `frameArms`.
fn last_step(view: &Value) -> usize {
    let length = match view.get("steps") {
        Some(Value::Array(steps)) => steps.len(),
        Some(Value::String(text)) => text.encode_utf16().count(),
        _ => 1,
    };
    length.saturating_sub(1)
}

fn check_view(view: &Value, model: &ExplainerModel<'_>, answer: &Value, what: &str) {
    match resolve_frames(view) {
        Ok(frames) => assert_same_json(
            &serde_json::to_value(&frames).unwrap(),
            &answer["frames"],
            &format!("{what}: frames"),
        ),
        // a frame that is `null`: the message of TypeScript's TypeError
        Err(error) => assert_eq!(
            Some(error.message.as_str()),
            thrown(&answer["frames"]),
            "{what}"
        ),
    }
    // TypeScript reads `frame.arms` of a `null` frame and throws; `resolve_frames` has returned by then
    if thrown(&answer["arms"]).is_none() {
        for entry in answer["arms"].as_array().expect("arms") {
            let n = entry[0].as_u64().expect("a position") as usize;
            let arms = match frame_arms(view, &view["frames"][n], 0, last_step(view)) {
                Ok(arms) => serde_json::to_value(arms).unwrap(),
                Err(problem) => Value::String(problem),
            };
            assert_same_json(&arms, &entry[1], &format!("{what}: arms of frame {n}"));
        }
    }
    assert_same_json(
        &serde_json::to_value(participant_labels(view, model)).unwrap(),
        &answer["participants"],
        &format!("{what}: participants"),
    );
    for entry in answer["stepIndex"].as_array().expect("stepIndex") {
        let found = step_index(view, entry[0].as_str().expect("a step id"));
        assert_eq!(
            found.map_or(-1, |n| n as i64),
            entry[1],
            "{what}: {}",
            entry[0]
        );
    }
}

#[test]
fn views_of_every_shape_resolve_as_typescript_resolves_them() {
    let index = common::small_index();
    let explainer = Explainer::from_value(common::model_cases("viewsExplainer").remove(0)).unwrap();
    let model = ExplainerModel::new(&explainer, &index);
    let views = common::model_cases("views");
    assert!(views.len() >= 12);
    let mut problems = 0;
    for answer in &views {
        let view = &answer["input"];
        check_view(view, &model, answer, &view["id"].to_string());
        problems += answer["arms"].as_array().map_or(0, |arms| {
            arms.iter().filter(|entry| entry[1].is_string()).count()
        });
    }
    // every way arms can be wrong is in there
    assert!(
        problems >= 15,
        "{problems} frames with arms that do not split them"
    );
}

#[test]
fn a_null_frame_is_the_type_error_of_typescript() {
    let v = with_frames(json!([frame("ok", "v:1", "v:2"), null]));
    assert_eq!(
        resolve_frames(&v).unwrap_err().message,
        "Cannot read properties of null (reading 'fromStep')"
    );
}

#[test]
fn the_sequence_views_of_the_committed_explainers_resolve_as_typescript_resolves_them() {
    let mut seen = 0;
    for golden in common::golden_models() {
        let model = ExplainerModel::new(&golden.explainer, &golden.index);
        let views = model.views().iter().filter(|view| view["type"] != "graph");
        let answers = golden.answers["sequence"].as_array().expect("sequence");
        assert_eq!(views.clone().count(), answers.len(), "{}", golden.name);
        for (view, answer) in views.zip(answers) {
            assert_eq!(view["id"], answer["view"]);
            check_view(
                view,
                &model,
                answer,
                &format!("{}: {}", golden.name, view["id"]),
            );
            seen += 1;
        }
    }
    assert!(seen >= 3, "each fixture explainer has a sequence view");
}
