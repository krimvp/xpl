//! Port of `packages/core/test/apply.test.ts`: one test per TypeScript test, same names and literals.
//!
//! Patches and explainers are JSON (`json!`), as TypeScript writes them. What a test asserts with
//! `toEqual` is `==` on JSON values (key order aside, as in TypeScript); `toMatchObject` is [`assert_match`].
//! Where TypeScript passes a value its types rule out (`actor: "bot"`, a patch that is `undefined`), Rust's
//! types cannot carry it; the test says so where it happens.

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    apply_patch, create_explainer, validate_explainer, Actor, ApplyOptions, CreateExplainerOptions,
};
use xpl_core::{Explainer, ValidateMode, ValidateOptions};

const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
const RUNNER: &str = "file:src/runner.ts";
const QUEUE: &str = "file:src/queue.ts";
const WORKER: &str = "file:src/worker.ts";
const METRICS: &str = "file:src/metrics.ts";

fn old() -> Value {
    json!({ "origin": "llm", "commit": "c0" })
}

fn user_json() -> Value {
    json!({ "origin": "user" })
}

/// The anchors the seed and the tests use (TypeScript's `A`).
struct Anchors {
    dispatch_def: Value,
    pop_call: Value,
    pop_def: Value,
    requeue_call: Value,
    requeue_def: Value,
    retry_block: Value,
    emit: Value,
    handler: Value,
}

fn a(w: &World) -> Anchors {
    let make = |input: Value| stored(&anchor(w, input));
    Anchors {
        dispatch_def: make(
            json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }),
        ),
        pop_call: make(json!({
            "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 4, "to": 4 }, "role": "call-site",
        })),
        pop_def: make(
            json!({ "file": "src/queue.ts", "symbol": "Queue.pop", "role": "definition" }),
        ),
        requeue_call: make(json!({
            "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 34, "to": 36 }, "role": "call-site",
        })),
        requeue_def: make(
            json!({ "file": "src/queue.ts", "symbol": "Queue.requeue", "role": "definition" }),
        ),
        retry_block: make(json!({
            "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 30, "to": 41 }, "role": "definition",
        })),
        emit: make(json!({
            "file": "src/worker.ts", "symbol": "Worker.run", "span": { "from": 21, "to": 21 }, "role": "call-site",
        })),
        handler: make(
            json!({ "file": "src/metrics.ts", "symbol": "onJobCompleted", "role": "definition" }),
        ),
    }
}

fn concept_json(id: &str, anchors: Vec<Value>, over: Value) -> Value {
    let mut base = stored(&concept(id, Vec::new()));
    base["anchors"] = Value::Array(anchors);
    with_over(base, over)
}

fn sequence_json(id: &str, participants: &[&str], steps: Value, over: Value) -> Value {
    let mut base = stored(&sequence_view(id, participants, Vec::new()));
    base["steps"] = steps;
    with_over(base, over)
}

fn edge_with(id: &str, from: &str, to: &str, anchors: Vec<Value>, over: Value) -> Value {
    let mut base = edge_json(id, from, to, Vec::new(), over);
    base["anchors"] = Value::Array(anchors);
    base
}

/// A valid explainer with elements of every origin.
fn seed_in(w: &World) -> Value {
    let a = a(w);
    explainer_with(json!({
        "nodes": [
            group_json("grp:scheduling", &[RUNNER, QUEUE], json!({ "provenance": old() })),
            {
                "id": DISPATCH,
                "kind": "symbol",
                "parent": "sym:src/runner.ts#Runner",
                "label": "Runner.dispatch",
                "summary": "Typed by the user.",
                "anchors": [a.dispatch_def],
                "provenance": { "origin": "llm", "userFields": ["summary"], "commit": "c0" },
            },
        ],
        "edges": [edge_with(
            "edge:job-completed", WORKER, METRICS, vec![a.emit, a.handler.clone()],
            json!({ "label": "job.completed", "provenance": old() }),
        )],
        "concepts": [
            concept_json("concept:retry-policy", vec![a.retry_block], json!({ "provenance": user_json(), "summary": "Mine." })),
            concept_json("concept:idem", vec![], json!({ "label": "Idempotency", "summary": "old", "provenance": old() })),
        ],
        "views": [
            view_json("view:overview", &["grp:scheduling", WORKER], json!({ "provenance": old() })),
            view_json("view:mine", &[QUEUE], json!({ "provenance": user_json() })),
            sequence_json(
                "view:dispatch",
                &[DISPATCH, QUEUE, WORKER],
                json!([
                    { "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "pop()", "kind": "call",
                      "anchors": [a.pop_call, a.pop_def] },
                    { "id": "dispatch:2", "from": DISPATCH, "to": QUEUE, "label": "requeue()", "kind": "call",
                      "anchors": [a.requeue_call, a.requeue_def] },
                    { "id": "dispatch:3", "from": QUEUE, "to": DISPATCH, "label": "ok", "kind": "return", "anchors": [] },
                ]),
                json!({
                    "provenance": old(),
                    "frames": [{ "id": "frame:retry", "kind": "loop", "label": "retry", "fromStep": "dispatch:2", "toStep": "dispatch:3" }],
                }),
            ),
        ],
        "tours": [{
            "id": "tour:intro",
            "title": "Intro",
            "steps": [{ "id": "t1", "view": "view:dispatch", "focus": ["dispatch:3"], "code": [a.requeue_call] }],
        }],
    }))
    .into_value()
}

fn seed() -> Value {
    seed_in(&jobrunner())
}

/// What `applyPatch` returned, as JSON.
struct Applied {
    ok: bool,
    ex: Value,
    issues: Value,
    changed: Vec<String>,
}

impl Applied {
    fn errors(&self) -> Vec<&Value> {
        self.issues
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["severity"] == "error")
            .collect()
    }
    fn warnings(&self) -> Vec<&Value> {
        self.issues
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["severity"] == "warning")
            .collect()
    }
    fn issue(&self, n: usize) -> &Value {
        &self.issues[n]
    }
    fn message(&self, n: usize) -> &str {
        self.issues[n]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("no issue {n}: {}", self.issues))
    }
    fn el(&self, list: &str, id: &str) -> &Value {
        el(&self.ex[list], id)
    }
    fn view(&self, id: &str) -> &Value {
        el(&self.ex["views"], id)
    }
    fn has_issue(&self, expected: Value) -> bool {
        self.issues
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| matches_json(issue, &expected))
    }
}

/// `applyPatch(ex, patch, world.index, world.getText, { actor })`.
fn apply_in(w: &World, ex: &Value, patch: Value, actor: &str) -> Applied {
    let explainer = Explainer::from_value(ex.clone()).expect("an explainer is an object");
    let texts = world_texts(w);
    let opts = ApplyOptions {
        actor: Actor::parse(actor).expect("llm or user"),
    };
    let r = apply_patch(&explainer, &patch, &w.model, &texts, &opts)
        .expect("applyPatch does not throw");
    Applied {
        ok: r.ok,
        ex: r.explainer.into_value(),
        issues: serde_json::to_value(&r.issues).unwrap(),
        changed: r.changed,
    }
}

/// TypeScript's `apply(patch)`: an llm patch on the seed, in the job runner.
fn apply(patch: Value) -> Applied {
    let w = jobrunner();
    apply_in(&w, &seed_in(&w), patch, "llm")
}

/// TypeScript's `apply(patch, { explainer })`.
fn apply_to(ex: &Value, patch: Value) -> Applied {
    apply_in(&jobrunner(), ex, patch, "llm")
}

/// TypeScript's `apply(patch, { actor: "user" })` (on `explainer`, or the seed).
fn apply_user(ex: Option<&Value>, patch: Value) -> Applied {
    let w = jobrunner();
    let seeded;
    let ex = match ex {
        Some(ex) => ex,
        None => {
            seeded = seed_in(&w);
            &seeded
        }
    };
    apply_in(&w, ex, patch, "user")
}

fn validate_in(w: &World, ex: &Value, mode: Option<ValidateMode>) -> Value {
    let explainer = Explainer::from_value(ex.clone()).expect("an object");
    let opts = ValidateOptions {
        mode,
        assume_ids: Vec::new(),
    };
    serde_json::to_value(
        validate_explainer(&explainer, &w.model, &world_texts(w), &opts).expect("no throw"),
    )
    .unwrap()
}

#[track_caller]
fn el<'v>(list: &'v Value, id: &str) -> &'v Value {
    by_id(list, id).unwrap_or_else(|| panic!("no {id}"))
}

fn matches_json(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => expected
            .iter()
            .all(|(key, value)| actual.get(key).is_some_and(|own| matches_json(own, value))),
        (Value::Array(actual), Value::Array(expected)) => {
            actual.len() == expected.len()
                && actual.iter().zip(expected).all(|(a, e)| matches_json(a, e))
        }
        _ => actual == expected,
    }
}

/// `expect.stringMatching(/^sha256-v2:[0-9a-f]{12}$/)`.
fn is_hash(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|h| h.strip_prefix("sha256-v2:"))
        .is_some_and(|rest| {
            rest.len() == 12
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// An anchor with its hash checked by [`is_hash`] and then left out, to compare the rest with `==`.
fn without_hash(anchor: &Value) -> Value {
    assert!(is_hash(&anchor["hash"]), "a hash: {anchor}");
    let mut anchor = anchor.clone();
    anchor.as_object_mut().unwrap().shift_remove("hash");
    anchor
}

fn changed(r: &Applied) -> Vec<&str> {
    r.changed.iter().map(String::as_str).collect()
}

fn has(value: &Value, key: &str) -> bool {
    value.get(key).is_some()
}

// ─── seed sanity ────────────────────────────────────────────────────────────────────────────────

#[test]
fn is_a_valid_explainer() {
    let w = jobrunner();
    assert_eq!(
        validate_in(&w, &seed_in(&w), Some(ValidateMode::Strict)),
        json!([])
    );
}

// ─── createExplainer ────────────────────────────────────────────────────────────────────────────

#[test]
fn binds_an_empty_explainer_to_an_index() {
    let w = jobrunner();
    let ex = create_explainer(CreateExplainerOptions {
        title: "Job runner",
        repo_name: "acme/jobrunner",
        repo_url: Some("https://example.com/acme/jobrunner"),
        index: &w.model,
        index_path: ".explainer/index-c1.json",
    })
    .into_value();
    assert_eq!(
        ex,
        json!({
            "schema": "code-explainer@0",
            "title": "Job runner",
            "repo": { "name": "acme/jobrunner", "url": "https://example.com/acme/jobrunner", "commit": "c1" },
            "index": { "path": ".explainer/index-c1.json", "commit": "c1" },
            "nodes": [],
            "edges": [],
            "concepts": [],
            "views": [],
            "tours": [],
        })
    );
    assert_eq!(validate_in(&w, &ex, None), json!([]));
    let bare = create_explainer(CreateExplainerOptions {
        title: "T",
        repo_name: "r",
        repo_url: None,
        index: &w.model,
        index_path: "p",
    })
    .into_value();
    assert!(!has(&bare["repo"], "url"));
}

#[test]
fn is_a_valid_target_for_patches_from_the_start() {
    let w = jobrunner();
    let ex = create_explainer(CreateExplainerOptions {
        title: "T",
        repo_name: "r",
        repo_url: None,
        index: &w.model,
        index_path: "p",
    })
    .into_value();
    let r = apply_to(
        &ex,
        json!({ "concepts": [{ "id": "concept:x", "label": "X" }] }),
    );
    assert!(r.ok);
    assert_eq!(r.ex["concepts"].as_array().unwrap().len(), 1);
}

// ─── applyPatch: basics ─────────────────────────────────────────────────────────────────────────

#[test]
fn an_empty_patch_is_a_no_op() {
    let r = apply(json!({}));
    assert!(r.ok);
    assert_eq!(r.issues, json!([]));
    assert!(r.changed.is_empty());
    assert_eq!(r.ex, seed());
}

#[test]
fn adds_an_element_filling_in_anchors_and_provenance_and_never_mutates_its_inputs() {
    let w = jobrunner();
    let ex = seed_in(&w);
    let patch = json!({
        "concepts": [{
            "id": "concept:queueing",
            "label": "Queueing",
            "summary": "Jobs wait here.",
            "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "await this.queue.requeue(", "role": "definition" }],
        }],
    });
    let (frozen_ex, frozen_patch) = (ex.to_string(), patch.to_string());
    let r = apply_in(&w, &ex, patch.clone(), "llm");
    assert!(r.ok);
    assert_eq!(changed(&r), ["concept:queueing"]);
    // Rust borrows the inputs, so it cannot change them; the texts are still compared, as TypeScript does
    assert_eq!(ex.to_string(), frozen_ex);
    assert_eq!(patch.to_string(), frozen_patch);
    let mut added = r.el("concepts", "concept:queueing").clone();
    added["anchors"][0] = without_hash(&added["anchors"][0]);
    assert_eq!(
        added,
        json!({
            "id": "concept:queueing",
            "label": "Queueing",
            "summary": "Jobs wait here.",
            "anchors": [{
                "file": "src/runner.ts",
                "symbol": "Runner.dispatch",
                "span": { "from": 34, "to": 34 },
                "role": "definition",
                "resolved": { "commit": "c1", "range": { "startLine": 76, "endLine": 76 }, "status": "ok" },
            }],
            "provenance": { "origin": "llm", "commit": "c1" },
        })
    );
    assert_eq!(r.ex["concepts"].as_array().unwrap().len(), 3);
    assert_eq!(validate_in(&w, &r.ex, None), json!([]));
}

#[test]
fn returns_the_input_untouched_on_an_error() {
    let ex = seed();
    let r = apply_to(
        &ex,
        json!({ "concepts": [{ "id": "concept:x", "label": "X" }, { "id": "nope" }] }),
    );
    assert!(!r.ok);
    assert_eq!(r.ex, ex);
    assert!(r.changed.is_empty());
    assert_eq!(ex["concepts"].as_array().unwrap().len(), 2);
}

#[test]
fn accepts_a_raw_symbol_index_and_an_index_model() {
    // Rust's apply_patch takes an IndexModel only (an index is turned into one with IndexModel::new); both
    // ways TypeScript accepts reach the same model
    let w = jobrunner();
    let patch = json!({ "concepts": [{ "id": "concept:x", "label": "X" }] });
    let a = apply_in(&w, &seed_in(&w), patch.clone(), "llm");
    let rebuilt = World {
        model: xpl_core::IndexModel::new(w.index.clone()),
        index: w.index.clone(),
        texts: w.texts.clone(),
    };
    let b = apply_in(&rebuilt, &seed_in(&w), patch, "llm");
    assert_eq!(a.ex, b.ex);
}

#[test]
fn rejects_malformed_patches() {
    for bad in [Value::Null, json!([]), json!("x"), json!(5)] {
        let r = apply(bad);
        assert!(!r.ok);
        assert_match(r.issue(0), &json!({ "severity": "error", "path": "" }));
    }
    assert_match(
        apply(json!({ "nope": [] })).issue(0),
        &json!({ "path": "nope", "severity": "error" }),
    );
    assert_match(
        apply(json!({ "nodes": {} })).issue(0),
        &json!({ "path": "nodes" }),
    );
    assert_match(
        apply(json!({ "concepts": [null] })).issue(0),
        &json!({ "path": "concepts[0]" }),
    );
    assert_match(
        apply(json!({ "concepts": [{ "label": "x" }] })).issue(0),
        &json!({ "path": "concepts[0].id" }),
    );
    // `apply({}, { actor: "bot" })` is not ok in TypeScript; Rust's Actor has only llm and user
    assert!(Actor::parse("bot").is_none());
    assert_match(
        apply(json!({ "title": "" })).issue(0),
        &json!({ "path": "title" }),
    );
    assert_match(
        apply(json!({ "remove": [3] })).issue(0),
        &json!({ "path": "remove" }),
    );
    let mut broken = seed();
    broken.as_object_mut().unwrap().shift_remove("nodes");
    assert!(!apply_to(&broken, json!({})).ok);
}

#[test]
fn sets_keeps_and_clears_the_page_s_audience_scope_audience() {
    let set =
        apply(json!({ "scope": { "audience": "Deep dive, for engineers working on the router" } }));
    assert!(set.ok);
    assert_eq!(changed(&set), ["scope"]);
    assert_eq!(
        set.ex["scope"],
        json!({ "audience": "Deep dive, for engineers working on the router" })
    );
    // a patch without scope keeps it; the same value again changes nothing
    assert_eq!(
        apply_to(&set.ex, json!({ "title": "T2" })).ex["scope"],
        set.ex["scope"]
    );
    assert!(apply_to(&set.ex, json!({ "scope": set.ex["scope"] }))
        .changed
        .is_empty());
    let cleared = apply_to(&set.ex, json!({ "scope": { "audience": null } }));
    assert!(cleared.ok);
    assert!(!has(&cleared.ex, "scope"));
    assert!(!has(
        &apply_to(&set.ex, json!({ "scope": null })).ex,
        "scope"
    ));
    assert_match(
        apply(json!({ "scope": { "audience": " " } })).issue(0),
        &json!({ "path": "scope.audience", "severity": "error" }),
    );
    assert_match(
        apply(json!({ "scope": { "level": "L3" } })).issue(0),
        &json!({ "path": "scope.level" }),
    );
    assert!(!apply(json!({ "scope": "engineers" })).ok);
    // a long audience is a warning: it is meant to be one line under the title
    let long = apply(json!({ "scope": { "audience": "x".repeat(200) } }));
    assert!(long.ok);
    assert!(long.has_issue(json!({ "path": "scope.audience", "severity": "warning" })));
}

#[test]
fn checks_fields_unknown_names_and_wrong_types_are_errors_that_name_the_allowed_set() {
    let typo = apply(json!({ "concepts": [{ "id": "concept:idem", "summery": "x" }] }));
    assert!(!typo.ok);
    assert_match(
        typo.issue(0),
        &json!({ "path": "concepts[0].summery", "elementId": "concept:idem" }),
    );
    assert!(typo.message(0).contains("allowed:"));
    assert_match(
        apply(json!({ "concepts": [{ "id": "concept:idem", "summary": 3 }] })).issue(0),
        &json!({ "path": "concepts[0].summary" }),
    );
    assert_match(
        apply(json!({ "nodes": [{ "id": "grp:scheduling", "members": "x" }] })).issue(0),
        &json!({ "path": "nodes[0].members" }),
    );
    assert_match(
        apply(json!({ "edges": [{ "id": "edge:job-completed", "kind": "flies" }] })).issue(0),
        &json!({ "path": "edges[0].kind" }),
    );
    assert_match(
        apply(json!({ "views": [{ "id": "view:overview", "type": "graph", "include": [1] }] }))
            .issue(0),
        &json!({ "path": "views[0].include" }),
    );
}

#[test]
fn reports_every_problem_at_once() {
    let r = apply(json!({
        "concepts": [
            { "id": "concept:a", "label": "A", "anchors": [{ "file": "src/nope.ts", "role": "usage" }] },
            { "id": "concept:b", "label": "B", "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "nonexistent()", "role": "usage" }] },
            { "id": "concept:c" },
        ],
    }));
    assert!(!r.ok);
    let found: Vec<(&Value, &Value)> = r
        .errors()
        .into_iter()
        .map(|i| (&i["path"], &i["elementId"]))
        .collect();
    assert_eq!(
        found,
        [
            (&json!("concepts[0].anchors[0]"), &json!("concept:a")),
            (&json!("concepts[1].anchors[0]"), &json!("concept:b")),
            (&json!("concepts[2].label"), &json!("concept:c")),
        ]
    );
}

#[test]
fn is_idempotent_the_same_patch_twice_changes_nothing_the_second_time() {
    let patch = json!({
        "nodes": [{ "id": "file:src/queue.ts", "summary": "The job queue." }],
        "concepts": [{ "id": "concept:q", "label": "Queue", "anchors": [{ "file": "src/queue.ts", "symbol": "Queue.pop", "role": "definition" }] }],
        "views": [{ "id": "view:overview", "type": "graph", "include": ["grp:scheduling", WORKER, METRICS] }],
    });
    let first = apply(patch.clone());
    assert_eq!(
        changed(&first),
        ["file:src/queue.ts", "concept:q", "view:overview"]
    );
    let second = apply_to(&first.ex, patch);
    assert!(second.ok);
    assert!(second.changed.is_empty());
    assert_eq!(second.ex, first.ex);
}

#[test]
fn warns_when_the_explainer_was_resolved_against_another_index() {
    let mut ex = seed();
    ex["index"]["commit"] = json!("old");
    let r = apply_to(&ex, json!({}));
    assert!(r.ok);
    assert_eq!(r.issues.as_array().unwrap().len(), 1);
    assert_match(
        r.issue(0),
        &json!({ "severity": "warning", "code": "commit", "path": "index.commit" }),
    );
}

// ─── applyPatch: merging ────────────────────────────────────────────────────────────────────────

#[test]
fn shallow_merges_onto_an_existing_element_absent_fields_keep_their_values() {
    let r = apply(json!({ "concepts": [{ "id": "concept:idem", "summary": "new" }] }));
    assert_eq!(
        r.el("concepts", "concept:idem"),
        &json!({
            "id": "concept:idem",
            "label": "Idempotency",
            "summary": "new",
            "anchors": [],
            "provenance": { "origin": "llm", "commit": "c1" },
        })
    );
    assert_eq!(changed(&r), ["concept:idem"]);
}

#[test]
fn null_clears_an_optional_field_a_required_field_cannot_be_cleared() {
    let r = apply(json!({ "concepts": [{ "id": "concept:idem", "summary": null }] }));
    assert!(!has(r.el("concepts", "concept:idem"), "summary"));
    let bad = apply(json!({ "concepts": [{ "id": "concept:idem", "label": null }] }));
    assert!(!bad.ok);
    assert_match(bad.issue(0), &json!({ "path": "concepts[0].label" }));
    assert!(bad.message(0).contains("cannot be null"));
    assert!(bad.message(0).contains("summary, detail, related"));
    let members = apply(json!({ "nodes": [{ "id": "grp:scheduling", "members": null }] }));
    assert!(!members.ok); // a group needs members: rejected by validation
    assert!(
        apply(json!({
            "views": [{ "id": "view:overview", "type": "graph", "hidden": null, "layout": null, "edgeKinds": null }],
        }))
        .ok
    );
    let frames =
        apply(json!({ "views": [{ "id": "view:dispatch", "type": "sequence", "frames": null }] }));
    assert!(!has(frames.view("view:dispatch"), "frames"));
}

#[test]
fn arrays_and_nested_objects_replace_wholesale() {
    let r = apply(json!({
        "nodes": [{ "id": "grp:scheduling", "members": [QUEUE] }],
        "views": [{
            "id": "view:overview",
            "type": "graph",
            "include": [WORKER],
            "scope": { "root": "repo", "depth": 2 },
            "layout": { WORKER: { "x": 1, "y": 2 } },
        }],
    }));
    assert!(r.ok);
    assert_eq!(r.el("nodes", "grp:scheduling")["members"], json!([QUEUE]));
    let v = r.view("view:overview");
    assert_eq!(v["include"], json!([WORKER]));
    assert_eq!(v["scope"], json!({ "root": "repo", "depth": 2 }));
    assert_eq!(v["layout"], json!({ WORKER: { "x": 1, "y": 2 } }));
    assert_eq!(v["title"], "view:overview"); // untouched
    let layout2 = apply_to(
        &r.ex,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "layout": { QUEUE: { "x": 0, "y": 0 } } }] }),
    );
    assert_eq!(
        layout2.view("view:overview")["layout"],
        json!({ QUEUE: { "x": 0, "y": 0 } })
    );
}

#[test]
fn does_not_change_kind_or_type_of_an_existing_node_or_view() {
    assert!(
        apply(json!({ "nodes": [{ "id": DISPATCH, "kind": "file" }] }))
            .message(0)
            .contains("cannot change kind of")
    );
    assert!(apply(json!({ "nodes": [{ "id": DISPATCH, "kind": "symbol", "label": "D" }] })).ok);
    assert!(!apply(json!({ "views": [{ "id": "view:overview", "type": "sequence" }] })).ok);
    let edge_kind = apply(json!({ "edges": [{ "id": "edge:job-completed", "kind": "custom" }] }));
    assert!(edge_kind.ok); // an edge's kind may change
    assert_eq!(
        edge_kind.el("edges", "edge:job-completed")["kind"],
        "custom"
    );
}

#[test]
fn replaces_an_element_s_anchors_wholesale() {
    let r = apply(json!({
        "edges": [{
            "id": "edge:job-completed",
            "anchors": [
                { "file": "src/worker.ts", "symbol": "Worker.run", "span": { "from": 21, "to": 21 }, "role": "call-site" },
                { "file": "src/metrics.ts", "symbol": "onJobCompleted", "role": "definition" },
            ],
        }],
    }));
    assert!(r.ok);
    assert_eq!(
        r.el("edges", "edge:job-completed")["anchors"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let cleared = apply_user(
        None,
        json!({ "concepts": [{ "id": "concept:retry-policy", "anchors": [] }] }),
    );
    assert_eq!(
        cleared.el("concepts", "concept:retry-policy")["anchors"],
        json!([])
    );
}

// ─── applyPatch: new elements need their required fields ────────────────────────────────────────

#[test]
fn nodes() {
    let group_ = apply(json!({ "nodes": [{ "id": "grp:x", "label": "X" }] }));
    assert!(!group_.ok);
    assert_match(
        group_.issue(0),
        &json!({ "path": "nodes[0].members", "elementId": "grp:x" }),
    );
    assert!(group_
        .message(0)
        .contains("new node grp:x needs \"members\""));
    assert_match(
        apply(json!({ "nodes": [{ "id": "grp:x", "members": [QUEUE] }] })).issue(0),
        &json!({ "path": "nodes[0].label" }),
    );
    let ok = apply(json!({ "nodes": [{ "id": "grp:x", "label": "X", "members": [QUEUE] }] }));
    assert!(ok.ok);
    assert_eq!(
        ok.el("nodes", "grp:x"),
        &json!({
            "id": "grp:x",
            "kind": "group",
            "label": "X",
            "parent": "repo",
            "members": [QUEUE],
            "anchors": [],
            "provenance": { "origin": "llm", "commit": "c1" },
        })
    );
    assert_match(
        apply(json!({ "nodes": [{ "id": "wat", "label": "x" }] })).issue(0),
        &json!({ "code": "bad-id" }),
    );
    assert_match(
        apply(json!({ "nodes": [{ "id": "grp:x", "kind": "file", "label": "X", "members": [] }] }))
            .issue(0),
        &json!({ "path": "nodes[0].kind" }),
    );
}

#[test]
fn structural_overlays_need_only_an_id_kind_label_and_parent_come_from_the_index() {
    let r = apply(json!({
        "nodes": [
            { "id": "file:src/queue.ts", "summary": "The job queue." },
            { "id": DISPATCH.replace("dispatch", "start"), "summary": "Begins." },
        ],
    }));
    assert!(r.ok);
    assert_eq!(
        r.el("nodes", "file:src/queue.ts"),
        &json!({
            "id": "file:src/queue.ts",
            "kind": "file",
            "label": "queue.ts",
            "summary": "The job queue.",
            "parent": "dir:src",
            "anchors": [],
            "provenance": { "origin": "llm", "commit": "c1" },
        })
    );
    assert_match(
        r.el("nodes", "sym:src/runner.ts#Runner.start"),
        &json!({ "kind": "symbol", "label": "Runner.start", "parent": "sym:src/runner.ts#Runner" }),
    );
    let labelled = apply(json!({ "nodes": [{ "id": "dir:src/util", "label": "Utilities" }] }));
    assert_match(
        labelled.el("nodes", "dir:src/util"),
        &json!({ "kind": "dir", "label": "Utilities", "parent": "dir:src" }),
    );
}

#[test]
fn structural_overlays_must_exist_in_the_index() {
    let r = apply(json!({ "nodes": [{ "id": "file:src/nope.ts", "summary": "x" }] }));
    assert!(!r.ok);
    assert_match(
        r.issue(0),
        &json!({ "path": "nodes[0].id", "code": "unknown-id" }),
    );
    assert!(!apply(json!({ "nodes": [{ "id": "sym:src/runner.ts#Nope", "summary": "x" }] })).ok);
}

#[test]
fn edges() {
    for missing in ["from", "to", "kind", "label"] {
        let mut full = json!({
            "id": "edge:x",
            "from": WORKER,
            "to": METRICS,
            "kind": "emits",
            "label": "x",
            "anchors": [{ "file": "src/worker.ts", "role": "call-site" }, { "file": "src/metrics.ts", "role": "definition" }],
        });
        full.as_object_mut().unwrap().shift_remove(missing);
        let r = apply(json!({ "edges": [full] }));
        assert!(!r.ok, "{missing}");
        assert_match(
            r.issue(0),
            &json!({ "path": format!("edges[0].{missing}") }),
        );
    }
    assert_match(
        apply(json!({ "edges": [{ "id": "job", "from": WORKER, "to": METRICS, "kind": "emits", "label": "x" }] })).issue(0),
        &json!({ "code": "bad-id" }),
    );
}

#[test]
fn an_edge_with_a_derived_form_id_takes_kind_ends_and_label_from_the_id() {
    let id = format!("edge:calls:{RUNNER}->{QUEUE}");
    let r = apply(json!({
        "edges": [{
            "id": id,
            "summary": "The runner drives the queue.",
            "anchors": [
                { "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 4, "to": 4 }, "role": "call-site" },
                { "file": "src/queue.ts", "symbol": "Queue.pop", "role": "definition" },
            ],
        }],
    }));
    assert!(r.ok);
    assert_match(
        r.el("edges", &id),
        &json!({ "kind": "calls", "from": RUNNER, "to": QUEUE, "label": "", "summary": "The runner drives the queue." }),
    );
}

#[test]
fn concepts_views_and_tours() {
    let first =
        |patch: Value, path: &str| assert_match(apply(patch).issue(0), &json!({ "path": path }));
    first(
        json!({ "concepts": [{ "id": "concept:x" }] }),
        "concepts[0].label",
    );
    first(
        json!({ "views": [{ "id": "view:x", "type": "graph", "include": [] }] }),
        "views[0].title",
    );
    first(
        json!({ "views": [{ "id": "view:x", "type": "graph", "title": "X" }] }),
        "views[0].include",
    );
    first(
        json!({ "views": [{ "id": "view:x", "type": "sequence", "title": "X", "steps": [] }] }),
        "views[0].participants",
    );
    first(
        json!({ "views": [{ "id": "view:x", "type": "sequence", "title": "X", "participants": [] }] }),
        "views[0].steps",
    );
    first(
        json!({ "views": [{ "id": "view:x", "title": "X", "include": [] }] }),
        "views[0].type",
    );
    first(
        json!({ "tours": [{ "id": "tour:x", "steps": [] }] }),
        "tours[0].title",
    );
    first(
        json!({ "tours": [{ "id": "tour:x", "title": "X" }] }),
        "tours[0].steps",
    );
}

#[test]
fn a_new_graph_view_defaults_its_scope() {
    let r = apply(
        json!({ "views": [{ "id": "view:x", "type": "graph", "title": "X", "include": [QUEUE] }] }),
    );
    assert!(r.ok);
    assert_eq!(
        r.view("view:x"),
        &json!({
            "id": "view:x",
            "type": "graph",
            "title": "X",
            "scope": { "root": "repo", "depth": 1 },
            "include": [QUEUE],
            "provenance": { "origin": "llm", "commit": "c1" },
        })
    );
    assert_match(
        apply(json!({ "views": [{ "id": "view:x", "type": "graph", "title": "X", "include": [], "scope": { "root": "repo" } }] }))
            .issue(0),
        &json!({ "path": "views[0].scope" }),
    );
}

// ─── applyPatch: provenance ─────────────────────────────────────────────────────────────────────

#[test]
fn gives_new_elements_origin_actor_commit_index_commit_unless_given() {
    let llm = apply(json!({ "concepts": [{ "id": "concept:x", "label": "X" }] }));
    assert_eq!(
        llm.el("concepts", "concept:x")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
    let user = apply_user(
        None,
        json!({ "concepts": [{ "id": "concept:x", "label": "X" }] }),
    );
    assert_eq!(
        user.el("concepts", "concept:x")["provenance"],
        json!({ "origin": "user", "commit": "c1" })
    );
    let given = apply(
        json!({ "concepts": [{ "id": "concept:x", "label": "X", "provenance": { "origin": "static" } }] }),
    );
    assert_eq!(
        given.el("concepts", "concept:x")["provenance"],
        json!({ "origin": "static", "commit": "c1" })
    );
    let commit = apply(
        json!({ "concepts": [{ "id": "concept:x", "label": "X", "provenance": { "commit": "abc" } }] }),
    );
    assert_eq!(
        commit.el("concepts", "concept:x")["provenance"],
        json!({ "origin": "llm", "commit": "abc" })
    );
}

#[test]
fn does_not_let_an_llm_patch_create_user_authored_elements_or_bad_provenance() {
    let r = apply(
        json!({ "concepts": [{ "id": "concept:x", "label": "X", "provenance": { "origin": "user" } }] }),
    );
    assert!(!r.ok);
    assert_match(
        r.issue(0),
        &json!({ "path": "concepts[0].provenance.origin" }),
    );
    assert!(!apply(json!({ "concepts": [{ "id": "concept:x", "label": "X", "provenance": { "origin": "robot" } }] })).ok);
    assert!(
        !apply(json!({ "concepts": [{ "id": "concept:x", "label": "X", "provenance": "llm" }] }))
            .ok
    );
    assert!(
        apply_user(None, json!({ "concepts": [{ "id": "concept:x", "label": "X", "provenance": { "origin": "user" } }] })).ok
    );
}

#[test]
fn sets_provenance_commit_of_a_changed_llm_element_to_the_index_commit() {
    let r = apply(json!({
        "concepts": [{ "id": "concept:idem", "summary": "new" }],
        "edges": [{ "id": "edge:job-completed", "label": "renamed" }],
    }));
    assert_eq!(
        r.el("concepts", "concept:idem")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
    assert_eq!(
        r.el("edges", "edge:job-completed")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
    let v = apply(
        json!({ "views": [{ "id": "view:overview", "type": "graph", "include": [WORKER] }] }),
    );
    assert_eq!(
        v.view("view:overview")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
}

#[test]
fn leaves_an_unchanged_element_and_its_commit_alone() {
    let r = apply(
        json!({ "concepts": [{ "id": "concept:idem", "summary": "old", "label": "Idempotency" }] }),
    );
    assert!(r.changed.is_empty());
    assert_eq!(
        r.el("concepts", "concept:idem")["provenance"],
        json!({ "origin": "llm", "commit": "c0" })
    );
}

#[test]
fn ignores_provenance_in_an_llm_patch_on_an_existing_element() {
    let r = apply(json!({
        "concepts": [{ "id": "concept:idem", "summary": "new", "provenance": { "origin": "user", "userFields": ["label"] } }],
    }));
    assert!(r.ok);
    assert_eq!(
        r.el("concepts", "concept:idem")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
}

// ─── applyPatch: user protection ────────────────────────────────────────────────────────────────

fn paths_ids_codes(issues: Vec<&Value>) -> Vec<(String, String, String)> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    issues
        .into_iter()
        .map(|i| (text(&i["path"]), text(&i["elementId"]), text(&i["code"])))
        .collect()
}

fn triple(path: &str, id: &str, code: &str) -> (String, String, String) {
    (path.to_string(), id.to_string(), code.to_string())
}

#[test]
fn an_llm_patch_never_modifies_a_user_authored_element_skipped_with_a_warning() {
    let r = apply(json!({
        "concepts": [{ "id": "concept:retry-policy", "summary": "Overwritten?" }, { "id": "concept:new", "label": "New" }],
        "views": [{ "id": "view:mine", "type": "graph", "include": [WORKER] }],
    }));
    assert!(r.ok);
    assert_eq!(r.el("concepts", "concept:retry-policy")["summary"], "Mine.");
    assert_eq!(r.view("view:mine")["include"], json!([QUEUE]));
    assert_eq!(changed(&r), ["concept:new"]);
    assert_eq!(
        paths_ids_codes(r.warnings()),
        [
            triple("concepts[0]", "concept:retry-policy", "protected"),
            triple("views[0]", "view:mine", "protected")
        ]
    );
}

#[test]
fn user_authored_nodes_and_edges_are_protected_too() {
    let mut ex = seed();
    ex["nodes"].as_array_mut().unwrap().push(group_json(
        "grp:mine",
        &[WORKER],
        json!({ "provenance": user_json() }),
    ));
    ex["edges"].as_array_mut().unwrap().push(edge_json(
        "edge:mine",
        WORKER,
        METRICS,
        vec![],
        json!({ "provenance": user_json() }),
    ));
    let r = apply_to(
        &ex,
        json!({ "nodes": [{ "id": "grp:mine", "label": "Nope" }], "edges": [{ "id": "edge:mine", "label": "Nope" }] }),
    );
    assert!(r.changed.is_empty());
    assert_eq!(r.el("nodes", "grp:mine")["label"], "mine");
    assert_eq!(r.warnings().len(), 2);
}

#[test]
fn an_llm_patch_cannot_remove_user_elements() {
    let r = apply(json!({ "remove": ["concept:retry-policy", "view:mine", "concept:idem"] }));
    assert!(r.ok);
    assert_eq!(ids_of(&r.ex["concepts"]), ["concept:retry-policy"]);
    assert!(ids_of(&r.ex["views"]).contains(&"view:mine"));
    assert_eq!(changed(&r), ["concept:idem"]);
    assert_eq!(
        r.warnings()
            .iter()
            .filter(|i| i["code"] == "protected")
            .count(),
        2
    );
}

#[test]
fn a_user_patch_may_modify_and_remove_user_elements() {
    let r = apply_user(
        None,
        json!({ "concepts": [{ "id": "concept:retry-policy", "summary": "Edited by me." }], "remove": ["view:mine"] }),
    );
    assert!(r.ok);
    let c = r.el("concepts", "concept:retry-policy");
    assert_eq!(c["summary"], "Edited by me.");
    assert_eq!(c["provenance"], json!({ "origin": "user" })); // no userFields on user elements; commit not bumped
    assert!(!ids_of(&r.ex["views"]).contains(&"view:mine"));
}

#[test]
fn an_llm_patch_keeps_the_fields_listed_in_user_fields_and_updates_the_rest() {
    let w = jobrunner();
    let r = apply(
        json!({ "nodes": [{ "id": DISPATCH, "summary": "LLM rewrite", "label": "Dispatch loop" }] }),
    );
    assert!(r.ok);
    let n = r.el("nodes", DISPATCH);
    assert_eq!(n["summary"], "Typed by the user.");
    assert_eq!(n["label"], "Dispatch loop");
    assert_eq!(
        n["provenance"],
        json!({ "origin": "llm", "userFields": ["summary"], "commit": "c1" })
    );
    assert_eq!(r.warnings().len(), 1);
    assert_match(
        r.warnings()[0],
        &json!({ "code": "protected", "path": "nodes[0].summary" }),
    );
    // nulls and anchors are fields too
    let mut ex = seed_in(&w);
    ex["nodes"][1]["provenance"]["userFields"] = json!(["summary", "anchors"]);
    let p = apply_in(
        &w,
        &ex,
        json!({
            "nodes": [{ "id": DISPATCH, "summary": null, "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "usage" }] }],
        }),
        "llm",
    );
    assert_eq!(p.el("nodes", DISPATCH)["summary"], "Typed by the user.");
    assert_eq!(
        p.el("nodes", DISPATCH)["anchors"],
        json!([a(&w).dispatch_def])
    );
    assert!(p.changed.is_empty());
}

#[test]
fn a_user_edit_of_an_llm_element_adds_the_changed_fields_to_user_fields() {
    let first = apply_user(
        None,
        json!({ "concepts": [{ "id": "concept:idem", "summary": "mine", "label": "Idempotency" }] }),
    );
    assert!(first.ok);
    let c = first.el("concepts", "concept:idem");
    assert_eq!(
        c["provenance"],
        json!({ "origin": "llm", "commit": "c0", "userFields": ["summary"] })
    ); // label was unchanged
    let second = apply_user(
        Some(&first.ex),
        json!({ "concepts": [{ "id": "concept:idem", "detail": "more" }] }),
    );
    let c = second.el("concepts", "concept:idem");
    assert_eq!(c["provenance"]["userFields"], json!(["summary", "detail"]));
    assert_eq!(c["provenance"]["commit"], "c0"); // user edits do not bump the commit
                                                 // and the llm now leaves both alone
    let llm = apply_to(
        &second.ex,
        json!({ "concepts": [{ "id": "concept:idem", "summary": "x", "detail": "y", "label": "Idem" }] }),
    );
    let c = llm.el("concepts", "concept:idem");
    assert_eq!(
        [&c["summary"], &c["detail"], &c["label"]],
        [&json!("mine"), &json!("more"), &json!("Idem")]
    );
    let paths: Vec<&Value> = llm.warnings().iter().map(|i| &i["path"]).collect();
    assert_eq!(
        paths,
        [&json!("concepts[0].summary"), &json!("concepts[0].detail")]
    );
}

#[test]
fn clearing_a_field_as_the_user_marks_it_too_static_elements_are_treated_like_llm_ones() {
    let cleared = apply_user(
        None,
        json!({ "concepts": [{ "id": "concept:idem", "summary": null }] }),
    );
    let c = cleared.el("concepts", "concept:idem");
    assert!(!has(c, "summary"));
    assert_eq!(c["provenance"]["userFields"], json!(["summary"]));
    let mut ex = seed();
    ex["concepts"][1]["provenance"] = json!({ "origin": "static" });
    let s = apply_user(
        Some(&ex),
        json!({ "concepts": [{ "id": "concept:idem", "label": "Renamed" }] }),
    );
    assert_eq!(
        s.el("concepts", "concept:idem")["provenance"],
        json!({ "origin": "static", "userFields": ["label"] })
    );
}

#[test]
fn a_user_edit_of_a_view_records_include_hidden_layout_as_user_fields_and_the_llm_respects_them() {
    let edit = apply_user(
        None,
        json!({
            "views": [{
                "id": "view:overview",
                "type": "graph",
                "include": ["grp:scheduling", WORKER, METRICS],
                "layout": { WORKER: { "x": 5, "y": 5 } },
            }],
        }),
    );
    assert_eq!(
        edit.view("view:overview")["provenance"],
        json!({ "origin": "llm", "commit": "c0", "userFields": ["include", "layout"] })
    );
    let regen = apply_to(
        &edit.ex,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "include": [QUEUE], "title": "Overview!" }] }),
    );
    let after = regen.view("view:overview");
    assert_eq!(after["include"], json!(["grp:scheduling", WORKER, METRICS]));
    assert_eq!(after["title"], "Overview!");
}

#[test]
fn a_user_patch_may_set_provenance_explicitly_adopting_an_element() {
    let r = apply_user(
        None,
        json!({ "concepts": [{ "id": "concept:idem", "provenance": { "origin": "user" } }] }),
    );
    assert_eq!(
        r.el("concepts", "concept:idem")["provenance"],
        json!({ "origin": "user", "commit": "c0" })
    );
    // ...after which the llm cannot touch it
    let llm = apply_to(
        &r.ex,
        json!({ "concepts": [{ "id": "concept:idem", "summary": "x" }] }),
    );
    assert!(llm.changed.is_empty());
}

// ─── applyPatch: remove respects userFields ─────────────────────────────────────────────────────

fn protected_of(r: &Applied) -> Vec<(String, String)> {
    r.warnings()
        .into_iter()
        .filter(|i| i["code"] == "protected")
        .map(|i| {
            (
                i["path"].as_str().unwrap().to_string(),
                i["elementId"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn pair(path: &str, id: &str) -> (String, String) {
    (path.to_string(), id.to_string())
}

#[test]
fn an_llm_patch_cannot_remove_an_element_that_carries_user_fields_skipped_with_a_warning() {
    // DISPATCH is an llm overlay whose summary the user typed (userFields: summary)
    let r = apply(json!({ "remove": [DISPATCH, "concept:idem"] }));
    assert!(r.ok);
    assert!(ids_of(&r.ex["nodes"]).contains(&DISPATCH));
    assert_eq!(ids_of(&r.ex["concepts"]), ["concept:retry-policy"]);
    assert_eq!(changed(&r), ["concept:idem"]);
    assert_eq!(protected_of(&r), [pair("remove[0]", DISPATCH)]);
    assert_eq!(
        r.warnings()[0]["message"],
        format!("{DISPATCH} has fields edited by the user (summary); an llm patch cannot remove it (skipped)")
    );
}

/// The entry of a list of `ex` with this id, to change.
#[track_caller]
fn el_mut<'v>(ex: &'v mut Value, list: &str, id: &str) -> &'v mut Value {
    ex[list]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

fn old_with(user_fields: Value) -> Value {
    json!({ "origin": "llm", "commit": "c0", "userFields": user_fields })
}

#[test]
fn covers_edges_concepts_and_views_too_whichever_field_the_user_edited() {
    let mut ex = seed();
    el_mut(&mut ex, "edges", "edge:job-completed")["provenance"] = old_with(json!(["label"]));
    el_mut(&mut ex, "concepts", "concept:idem")["provenance"] = old_with(json!(["detail"]));
    el_mut(&mut ex, "views", "view:overview")["provenance"] = old_with(json!(["layout"]));
    let r = apply_to(
        &ex,
        json!({ "remove": ["edge:job-completed", "concept:idem", "view:overview"] }),
    );
    assert!(r.changed.is_empty());
    assert_eq!(r.ex["edges"].as_array().unwrap().len(), 1);
    assert_eq!(r.ex["concepts"].as_array().unwrap().len(), 2);
    assert!(ids_of(&r.ex["views"]).contains(&"view:overview"));
    assert_eq!(
        protected_of(&r),
        [
            pair("remove[0]", "edge:job-completed"),
            pair("remove[1]", "concept:idem"),
            pair("remove[2]", "view:overview")
        ]
    );
    // the user, on the other hand, may remove all of them
    let as_user = apply_user(
        Some(&ex),
        json!({ "remove": ["edge:job-completed", "concept:idem", "view:overview"] }),
    );
    assert_eq!(
        changed(&as_user),
        ["edge:job-completed", "concept:idem", "view:overview"]
    );
    assert!(protected_of(&as_user).is_empty());
}

#[test]
fn an_element_without_user_fields_is_still_removable_by_an_llm_patch() {
    let mut ex = seed();
    el_mut(&mut ex, "concepts", "concept:idem")["provenance"] = old_with(json!([]));
    let r = apply_to(&ex, json!({ "remove": ["concept:idem"] }));
    assert_eq!(changed(&r), ["concept:idem"]);
}

#[test]
fn single_steps_of_a_view_whose_steps_the_user_edited_are_protected_other_user_fields_do_not_matter(
) {
    let steps = |r: &Applied| r.view("view:dispatch")["steps"].as_array().unwrap().len();
    let mut ex = seed();
    el_mut(&mut ex, "views", "view:dispatch")["provenance"] = old_with(json!(["steps"]));
    let r = apply_to(&ex, json!({ "remove": ["dispatch:1"] }));
    assert_eq!(steps(&r), 3);
    assert!(r.changed.is_empty());
    assert_eq!(protected_of(&r), [pair("remove[0]", "dispatch:1")]);
    assert_eq!(
        r.warnings()[0]["message"],
        "dispatch:1 belongs to a view whose steps were edited by the user; an llm patch cannot remove it (skipped)"
    );
    let as_user = apply_user(Some(&ex), json!({ "remove": ["dispatch:1"] }));
    assert_eq!(steps(&as_user), 2);

    // the user only retitled the view: its steps are still the llm's to remove
    let mut retitled = seed();
    el_mut(&mut retitled, "views", "view:dispatch")["provenance"] = old_with(json!(["title"]));
    let ok = apply_to(&retitled, json!({ "remove": ["dispatch:1"] }));
    assert_eq!(steps(&ok), 2);
    assert_eq!(changed(&ok), ["dispatch:1"]);
    // ...but the view as a whole carries a user field and cannot be removed
    let whole = apply_to(&retitled, json!({ "remove": ["view:dispatch"] }));
    assert!(whole.changed.is_empty());
    assert_eq!(protected_of(&whole), [pair("remove[0]", "view:dispatch")]);
}

#[test]
fn a_protected_removal_alone_leaves_the_explainer_as_it_was() {
    let r = apply(json!({ "remove": [DISPATCH] }));
    assert!(r.ok);
    assert!(r.changed.is_empty());
    assert_eq!(r.ex, seed());
}

// ─── applyPatch: includeAdd and includeRemove ───────────────────────────────────────────────────

fn include_of(r: &Applied) -> &Value {
    &r.view("view:overview")["include"]
}

fn edit(over: Value) -> Value {
    json!({ "views": [with_over(json!({ "id": "view:overview", "type": "graph" }), over)] })
}

fn path_and_id(issues: Vec<&Value>) -> Vec<(String, String)> {
    issues
        .into_iter()
        .map(|i| {
            (
                i["path"].as_str().unwrap().to_string(),
                i["elementId"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

#[test]
fn include_add_appends_what_is_missing_in_the_order_given_and_is_never_stored() {
    let w = jobrunner();
    let r = apply_in(
        &w,
        &seed_in(&w),
        edit(json!({ "includeAdd": [METRICS, WORKER, QUEUE] })),
        "llm",
    );
    assert!(r.ok);
    assert_eq!(
        include_of(&r),
        &json!(["grp:scheduling", WORKER, METRICS, QUEUE])
    );
    assert_eq!(changed(&r), ["view:overview"]);
    let stored = r.view("view:overview");
    assert!(!has(stored, "includeAdd"));
    assert!(!has(stored, "includeRemove"));
    assert_eq!(validate_in(&w, &r.ex, None), json!([]));
    // the commit of a changed llm view moves with it, like any other edit
    assert_eq!(
        stored["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
}

#[test]
fn include_remove_removes_ids_that_are_not_in_the_list_are_warnings_not_errors() {
    let r = apply(edit(json!({ "includeRemove": [WORKER, QUEUE] })));
    assert!(r.ok);
    assert_eq!(include_of(&r), &json!(["grp:scheduling"]));
    assert_eq!(r.warnings().len(), 1);
    assert_match(
        r.warnings()[0],
        &json!({
            "path": "views[0].includeRemove[1]",
            "elementId": "view:overview",
            "message": format!("{QUEUE} is not in the include of view:overview; nothing to remove"),
        }),
    );
}

#[test]
fn applies_include_first_then_include_remove_then_include_add() {
    let r = apply(edit(json!({
        "include": ["grp:scheduling", WORKER, METRICS],
        "includeRemove": [WORKER],
        "includeAdd": [QUEUE, RUNNER],
    })));
    assert_eq!(
        include_of(&r),
        &json!(["grp:scheduling", METRICS, QUEUE, RUNNER])
    );
}

#[test]
fn is_idempotent_the_same_edit_twice_changes_nothing_the_second_time() {
    let patch = edit(json!({ "includeAdd": [QUEUE], "includeRemove": [WORKER] }));
    let first = apply(patch.clone());
    assert_eq!(changed(&first), ["view:overview"]);
    let second = apply_to(&first.ex, patch);
    assert!(second.changed.is_empty());
    assert_eq!(include_of(&second), include_of(&first));
}

#[test]
fn checks_the_ids_like_include_unknown_ones_are_errors_pointing_into_include_add() {
    let r = apply(edit(
        json!({ "includeAdd": [QUEUE, "file:src/queue.tz", "src/runner.ts"] }),
    ));
    assert!(!r.ok);
    assert_eq!(r.ex, seed());
    assert_eq!(
        path_and_id(r.errors()),
        [
            pair("views[0].includeAdd[1]", "view:overview"),
            pair("views[0].includeAdd[2]", "view:overview")
        ]
    );
    assert!(r.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("src/queue.tz"));
    assert!(r.errors()[1]["message"]
        .as_str()
        .unwrap()
        .contains("Did you mean: file:src/runner.ts?"));
    // an id that only the patch's own groups make valid is fine
    let with_group = apply(json!({
        "nodes": [{ "id": "grp:new", "label": "New", "members": [METRICS] }],
        "views": [{ "id": "view:overview", "type": "graph", "includeAdd": ["grp:new"] }],
    }));
    assert!(with_group.ok);
    assert!(include_of(&with_group)
        .as_array()
        .unwrap()
        .contains(&json!("grp:new")));
}

#[test]
fn may_remove_an_id_that_vanished_from_the_index_that_is_how_a_stale_entry_is_dropped() {
    let mut ex = seed();
    el_mut(&mut ex, "views", "view:overview")["include"]
        .as_array_mut()
        .unwrap()
        .push(json!("sym:src/runner.ts#Runner.gone"));
    // the stale entry is an error of the explainer as it is, and blocks patches that touch the view...
    assert!(!apply_to(&ex, edit(json!({ "includeAdd": [QUEUE] }))).ok);
    // ...unless the same patch removes it
    let r = apply_to(
        &ex,
        edit(json!({ "includeRemove": ["sym:src/runner.ts#Runner.gone"], "includeAdd": [QUEUE] })),
    );
    assert!(r.ok);
    assert_eq!(include_of(&r), &json!(["grp:scheduling", WORKER, QUEUE]));
    assert!(r.warnings().is_empty());
}

#[test]
fn an_id_in_both_lists_is_an_error() {
    let r = apply(edit(
        json!({ "includeAdd": [QUEUE], "includeRemove": [QUEUE] }),
    ));
    assert!(!r.ok);
    assert_eq!(r.errors().len(), 1);
    assert_match(
        r.errors()[0],
        &json!({ "path": "views[0].includeRemove[0]", "elementId": "view:overview" }),
    );
    assert!(r.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("both includeAdd and includeRemove"));
}

#[test]
fn rejects_wrong_types_and_sequence_views_have_no_such_fields() {
    assert_match(
        apply(edit(json!({ "includeAdd": "file:src/queue.ts" }))).issue(0),
        &json!({ "path": "views[0].includeAdd", "severity": "error" }),
    );
    assert_match(
        apply(edit(json!({ "includeRemove": [1] }))).issue(0),
        &json!({ "path": "views[0].includeRemove" }),
    );
    // `edit` drops a null key as `with_over` does; the patch is written out here
    let null =
        apply(json!({ "views": [{ "id": "view:overview", "type": "graph", "includeAdd": null }] }));
    assert!(null.message(0).contains("cannot be null"));
    let seq = apply(
        json!({ "views": [{ "id": "view:dispatch", "type": "sequence", "includeAdd": [QUEUE] }] }),
    );
    assert!(!seq.ok);
    assert_match(seq.issue(0), &json!({ "path": "views[0].includeAdd" }));
    assert!(seq.message(0).contains("unknown field"));
}

#[test]
fn a_new_view_may_use_include_add_instead_of_include() {
    let r = apply(
        json!({ "views": [{ "id": "view:fresh", "type": "graph", "title": "Fresh", "includeAdd": [QUEUE, QUEUE] }] }),
    );
    assert!(r.ok);
    assert_eq!(r.view("view:fresh")["include"], json!([QUEUE]));
    let missing =
        apply(json!({ "views": [{ "id": "view:none", "type": "graph", "title": "No nodes" }] }));
    assert!(!missing.ok);
    assert!(missing.message(0).contains("needs \"include\""));
}

/// `describe("when the user edited include")`.
fn curated() -> Value {
    let mut ex = seed();
    el_mut(&mut ex, "views", "view:overview")["provenance"] =
        old_with(json!(["include", "layout"]));
    ex
}

#[test]
fn include_add_still_works_for_an_llm_patch_it_only_adds() {
    let r = apply_to(&curated(), edit(json!({ "includeAdd": [QUEUE, METRICS] })));
    assert!(r.ok);
    assert_eq!(
        include_of(&r),
        &json!(["grp:scheduling", WORKER, QUEUE, METRICS])
    );
    assert_eq!(changed(&r), ["view:overview"]);
    assert!(r.warnings().is_empty());
    // still the user's field: their curation keeps winning over a resent include
    assert_eq!(
        r.view("view:overview")["provenance"],
        json!({ "origin": "llm", "commit": "c1", "userFields": ["include", "layout"] })
    );
}

#[test]
fn include_remove_and_a_whole_include_are_skipped_with_a_protected_warning() {
    let r = apply_to(
        &curated(),
        edit(json!({ "include": [RUNNER], "includeRemove": [WORKER], "includeAdd": [QUEUE] })),
    );
    assert!(r.ok);
    assert_eq!(include_of(&r), &json!(["grp:scheduling", WORKER, QUEUE]));
    let found: Vec<(&Value, &Value)> = r
        .warnings()
        .into_iter()
        .map(|i| (&i["code"], &i["path"]))
        .collect();
    assert_eq!(
        found,
        [
            (&json!("protected"), &json!("views[0].include")),
            (&json!("protected"), &json!("views[0].includeRemove"))
        ]
    );
    assert!(r.warnings()[1]["message"]
        .as_str()
        .unwrap()
        .contains("includeAdd still works"));
}

fn protected_only(r: &Applied) -> Vec<&str> {
    r.warnings()
        .into_iter()
        .filter(|i| i["code"] == "protected")
        .map(|i| i["path"].as_str().unwrap())
        .collect()
}

#[test]
fn include_remove_alone_changes_nothing() {
    let r = apply_to(&curated(), edit(json!({ "includeRemove": [WORKER] })));
    assert!(r.changed.is_empty());
    assert_eq!(include_of(&r), &json!(["grp:scheduling", WORKER]));
    assert_eq!(protected_only(&r), ["views[0].includeRemove"]);
}

#[test]
fn a_user_patch_is_not_held_back_and_an_edit_through_the_ops_marks_include_as_the_user_s() {
    let r = apply_user(Some(&curated()), edit(json!({ "includeRemove": [WORKER] })));
    assert_eq!(include_of(&r), &json!(["grp:scheduling"]));
    let plain = apply_user(None, edit(json!({ "includeAdd": [QUEUE] })));
    assert_eq!(
        plain.view("view:overview")["provenance"],
        json!({ "origin": "llm", "commit": "c0", "userFields": ["include"] })
    );
}

#[test]
fn a_user_authored_view_is_skipped_whole_include_add_or_not() {
    let r =
        apply(json!({ "views": [{ "id": "view:mine", "type": "graph", "includeAdd": [WORKER] }] }));
    assert!(r.changed.is_empty());
    assert_eq!(r.view("view:mine")["include"], json!([QUEUE]));
    assert_eq!(protected_only(&r), ["views[0]"]);
}

// ─── applyPatch: stubs ──────────────────────────────────────────────────────────────────────────

fn overview(r: &Applied) -> &Value {
    r.view("view:overview")
}

#[test]
fn stores_the_stub_policy_of_a_graph_view_replaces_it_and_null_clears_it() {
    let set = apply(
        json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": { "mode": "top", "max": 4 } }] }),
    );
    assert!(set.ok);
    assert_eq!(overview(&set)["stubs"], json!({ "mode": "top", "max": 4 }));
    assert_eq!(changed(&set), ["view:overview"]);
    let replaced = apply_to(
        &set.ex,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": { "mode": "none" } }] }),
    );
    assert_eq!(overview(&replaced)["stubs"], json!({ "mode": "none" }));
    let cleared = apply_to(
        &set.ex,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": null }] }),
    );
    assert!(!has(overview(&cleared), "stubs"));
    // a new view may carry it
    let created = apply(json!({
        "views": [{ "id": "view:new", "type": "graph", "title": "New", "include": [QUEUE], "stubs": { "mode": "all" } }],
    }));
    assert_eq!(created.view("view:new")["stubs"], json!({ "mode": "all" }));
}

#[test]
fn rejects_what_is_not_a_policy_pointing_into_the_patch() {
    let bad = |stubs: Value| -> Vec<Value> {
        apply(json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": stubs }] }))
            .errors()
            .into_iter()
            .cloned()
            .collect()
    };
    let paths =
        |issues: Vec<Value>| -> Vec<Value> { issues.iter().map(|i| i["path"].clone()).collect() };
    assert_match(&bad(json!("top"))[0], &json!({ "path": "views[0].stubs" }));
    assert_eq!(
        paths(bad(json!({ "mode": "some" }))),
        [json!("views[0].stubs.mode")]
    );
    assert_eq!(
        paths(bad(json!({ "max": -1 }))),
        [json!("views[0].stubs.max")]
    );
    assert_eq!(
        paths(bad(json!({ "max": 2.5 }))),
        [json!("views[0].stubs.max")]
    );
    // an unknown key is a warning, the rest of the policy still counts
    let warned = apply(
        json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": { "limit": 3 } }] }),
    );
    assert!(warned.ok);
    let found: Vec<(&Value, &Value)> = warned
        .warnings()
        .into_iter()
        .map(|i| (&i["path"], &i["message"]))
        .collect();
    assert_eq!(
        found,
        [(
            &json!("views[0].stubs.limit"),
            &json!("unknown field \"limit\" in stubs (mode, max)")
        )]
    );
    assert!(bad(json!({ "mode": "top", "max": 0 })).is_empty());
    // sequence views have none
    let seq =
        apply(json!({ "views": [{ "id": "view:dispatch", "type": "sequence", "stubs": {} }] }));
    assert!(seq.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("unknown field \"stubs\""));
}

#[test]
fn is_a_field_of_the_view_the_user_can_own_an_llm_patch_keeps_it() {
    let user = apply_user(
        None,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": { "mode": "all" } }] }),
    );
    assert_eq!(
        overview(&user)["provenance"]["userFields"],
        json!(["stubs"])
    );
    let llm = apply_to(
        &user.ex,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": { "mode": "none" } }] }),
    );
    assert_eq!(overview(&llm)["stubs"], json!({ "mode": "all" }));
    assert!(llm.warnings().iter().any(|i| i["code"] == "protected"));
}

// ─── applyPatch: excludeFiles ───────────────────────────────────────────────────────────────────

#[test]
fn stores_the_glob_list_on_a_graph_view_replaces_it_and_null_clears_it() {
    let set = apply(edit(json!({ "excludeFiles": ["**/*.test.ts", "test/**"] })));
    assert!(set.ok);
    assert_eq!(
        overview(&set)["excludeFiles"],
        json!(["**/*.test.ts", "test/**"])
    );
    let replaced = apply_to(&set.ex, edit(json!({ "excludeFiles": ["docs/**"] })));
    assert_eq!(overview(&replaced)["excludeFiles"], json!(["docs/**"]));
    // `edit` drops a null key as `with_over` does; the patch is written out here
    let cleared = apply_to(
        &set.ex,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "excludeFiles": null }] }),
    );
    assert!(!has(overview(&cleared), "excludeFiles"));
    assert_eq!(changed(&cleared), ["view:overview"]);
}

#[test]
fn can_be_given_when_a_view_is_created() {
    let r = apply(json!({
        "views": [{ "id": "view:fresh", "type": "graph", "title": "F", "include": [QUEUE], "excludeFiles": ["x/**"] }],
    }));
    assert_eq!(r.view("view:fresh")["excludeFiles"], json!(["x/**"]));
}

#[test]
fn rejects_non_string_lists_and_warns_about_patterns_that_cannot_match() {
    assert_match(
        apply(edit(json!({ "excludeFiles": "**/test/**" }))).issue(0),
        &json!({ "path": "views[0].excludeFiles", "severity": "error" }),
    );
    assert!(!apply(edit(json!({ "excludeFiles": [1] }))).ok);
    let smelly = apply(edit(
        json!({ "excludeFiles": ["/src/**", "./test/**", "", "a\\b"] }),
    ));
    assert!(smelly.ok);
    let paths: Vec<&Value> = smelly.warnings().into_iter().map(|i| &i["path"]).collect();
    assert_eq!(
        paths,
        [
            &json!("views[0].excludeFiles[0]"),
            &json!("views[0].excludeFiles[1]"),
            &json!("views[0].excludeFiles[2]"),
            &json!("views[0].excludeFiles[3]"),
        ]
    );
    assert!(smelly.warnings()[0]["message"]
        .as_str()
        .unwrap()
        .contains("drop the leading"));
}

#[test]
fn is_a_field_of_the_view_the_user_can_own_an_llm_patch_keeps_it_exclude_files() {
    let mut ex = seed();
    let v = el_mut(&mut ex, "views", "view:overview");
    v["excludeFiles"] = json!(["mine/**"]);
    v["provenance"] = old_with(json!(["excludeFiles"]));
    let r = apply_to(&ex, edit(json!({ "excludeFiles": ["other/**"] })));
    assert_eq!(overview(&r)["excludeFiles"], json!(["mine/**"]));
    assert_match(
        r.warnings()[0],
        &json!({ "code": "protected", "path": "views[0].excludeFiles" }),
    );
}

// ─── applyPatch: anchors ────────────────────────────────────────────────────────────────────────

#[test]
fn reports_anchor_errors_with_their_location_in_the_patch() {
    let r = apply(json!({
        "views": [{
            "id": "view:dispatch",
            "type": "sequence",
            "steps": [{
                "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "pop()", "kind": "call",
                "anchors": [
                    { "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 4, "to": 4 }, "role": "call-site" },
                    { "file": "src/queue.ts", "symbol": "Queue.popp", "role": "definition" },
                ],
            }],
            "frames": null,
        }],
        "tours": [{
            "id": "tour:intro",
            "steps": [{
                "id": "t1", "view": "view:dispatch", "focus": [],
                "code": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 0, "to": 99 }, "role": "usage" }],
            }],
        }],
    }));
    assert!(!r.ok);
    let errs = r.errors();
    let paths: Vec<&Value> = errs.iter().map(|i| &i["path"]).collect();
    assert_eq!(
        paths,
        [
            &json!("views[0].steps[0].anchors[1]"),
            &json!("tours[0].steps[0].code[0]")
        ]
    );
    assert!(errs[0]["message"]
        .as_str()
        .unwrap()
        .contains("Did you mean: sym:src/queue.ts#Queue.pop (anchor: file: \"src/queue.ts\", symbol: \"Queue.pop\")"));
    assert!(errs[1]["message"].as_str().unwrap().contains("outside"));
    assert_eq!(errs[0]["elementId"], "dispatch:1"); // a step's anchors belong to the step
    assert_eq!(errs[1]["elementId"], "tour:intro");
}

#[test]
fn accepts_a_stored_anchor_s_hash_when_it_is_current_and_rejects_it_when_stale() {
    let w = jobrunner();
    let retry = a(&w).retry_block;
    let good =
        apply(json!({ "concepts": [{ "id": "concept:x", "label": "X", "anchors": [retry] }] }));
    assert!(good.ok);
    let stale = apply(json!({
        "concepts": [{ "id": "concept:x", "label": "X", "anchors": [with_over(retry, json!({ "hash": "sha256:000000000000" }))] }],
    }));
    assert!(!stale.ok);
    assert!(stale.message(0).contains("stale"));
}

#[test]
fn rejects_ambiguous_and_absent_find_text_with_the_anchor_s_own_error() {
    let many = apply(json!({
        "concepts": [{ "id": "concept:x", "label": "X", "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "this.queue", "role": "usage" }] }],
    }));
    assert!(many.message(0).contains("occurs"));
    let none = apply(json!({
        "concepts": [{ "id": "concept:x", "label": "X", "anchors": [{ "file": "src/runner.ts", "find": "definitely not there", "role": "usage" }] }],
    }));
    assert!(none.message(0).contains("not found"));
}

#[test]
fn anchors_given_as_anchors_null_or_a_non_array_are_errors() {
    assert_match(
        apply(json!({ "concepts": [{ "id": "concept:idem", "anchors": null }] })).issue(0),
        &json!({ "path": "concepts[0].anchors" }),
    );
    assert_match(
        apply(json!({ "concepts": [{ "id": "concept:idem", "anchors": "x" }] })).issue(0),
        &json!({ "path": "concepts[0].anchors" }),
    );
}

// ─── applyPatch: atomicity and validation ───────────────────────────────────────────────────────

#[test]
fn applies_nothing_when_any_element_fails() {
    let ex = seed();
    let r = apply_to(
        &ex,
        json!({ "concepts": [{ "id": "concept:good", "label": "Good" }], "nodes": [{ "id": "grp:bad", "label": "Bad" }] }),
    );
    assert!(!r.ok);
    assert_eq!(r.ex, ex);
    assert_eq!(
        ids_of(&ex["concepts"]),
        ["concept:retry-policy", "concept:idem"]
    );
}

#[test]
fn rejects_patches_that_introduce_validation_errors_pointing_into_the_patch() {
    let r = apply(
        json!({ "concepts": [{ "id": "concept:x", "label": "X", "related": [DISPATCH, "file:src/nope.ts"] }] }),
    );
    assert!(!r.ok);
    assert_eq!(r.errors().len(), 1);
    assert_match(
        r.errors()[0],
        &json!({ "path": "concepts[0].related[1]", "elementId": "concept:x", "code": "unknown-id" }),
    );
    assert_eq!(r.ex["concepts"].as_array().unwrap().len(), 2);
    let overlay =
        apply(json!({ "edges": [{ "id": "edge:job-completed", "from": "file:src/gone.ts" }] }));
    assert_match(overlay.errors()[0], &json!({ "path": "edges[0].from" }));
    let view_ = apply(
        json!({ "views": [{ "id": "view:overview", "type": "graph", "include": ["file:src/gone.ts"] }] }),
    );
    assert_match(
        view_.errors()[0],
        &json!({ "path": "views[0].include[0]", "elementId": "view:overview" }),
    );
    let step = apply(json!({
        "views": [{
            "id": "view:dispatch",
            "type": "sequence",
            "steps": [{ "id": "dispatch:1", "from": DISPATCH, "to": METRICS, "label": "x", "kind": "call" }],
        }],
    }));
    assert!(step
        .errors()
        .iter()
        .any(|i| i["path"] == "views[0].steps[0].to"));
}

#[test]
fn enforces_the_llm_edge_evidence_rule() {
    let no_evidence = apply(
        json!({ "edges": [{ "id": "edge:new", "from": WORKER, "to": METRICS, "kind": "emits", "label": "x" }] }),
    );
    assert!(!no_evidence.ok);
    let codes: Vec<&Value> = no_evidence
        .errors()
        .into_iter()
        .map(|i| &i["code"])
        .collect();
    assert_eq!(codes, [&json!("evidence"), &json!("evidence")]);
    assert_match(
        no_evidence.errors()[0],
        &json!({ "path": "edges[0].anchors", "elementId": "edge:new" }),
    );
    let one = apply(json!({
        "edges": [{
            "id": "edge:new", "from": WORKER, "to": METRICS, "kind": "emits", "label": "x",
            "anchors": [{ "file": "src/worker.ts", "symbol": "Worker.run", "find": "", "role": "call-site" }],
        }],
    }));
    assert!(!one.ok);
    let with_evidence = apply(json!({
        "edges": [{
            "id": "edge:new", "from": WORKER, "to": METRICS, "kind": "emits", "label": "x",
            "anchors": [
                { "file": "src/worker.ts", "symbol": "Worker.run", "span": { "from": 21, "to": 21 }, "role": "call-site" },
                { "file": "src/metrics.ts", "symbol": "onJobCompleted", "role": "definition" },
            ],
        }],
    }));
    assert!(with_evidence.ok);
    let as_user = apply_user(
        None,
        json!({ "edges": [{ "id": "edge:new", "from": WORKER, "to": METRICS, "kind": "emits", "label": "x" }] }),
    );
    assert!(as_user.ok);
}

#[test]
fn enforces_frame_ordering_and_step_references() {
    let bad_frame = apply(json!({
        "views": [{
            "id": "view:new", "type": "sequence", "title": "New", "participants": [DISPATCH, QUEUE],
            "steps": [
                { "id": "new:1", "from": DISPATCH, "to": QUEUE, "label": "a", "kind": "call" },
                { "id": "new:2", "from": QUEUE, "to": DISPATCH, "label": "b", "kind": "return" },
            ],
            "frames": [{ "id": "frame:x", "kind": "loop", "label": "x", "fromStep": "new:2", "toStep": "new:1" }],
        }],
    }));
    assert!(!bad_frame.ok);
    assert_match(
        bad_frame.errors()[0],
        &json!({ "path": "views[0].frames[0]", "code": "frame" }),
    );
    let good = apply(json!({
        "views": [{
            "id": "view:new", "type": "sequence", "title": "New", "participants": [DISPATCH, QUEUE],
            "steps": [
                { "id": "new:1", "from": DISPATCH, "to": QUEUE, "label": "a", "kind": "call" },
                { "id": "new:2", "from": QUEUE, "to": DISPATCH, "label": "b", "kind": "return", "anchors": [] },
            ],
            "frames": [{ "id": "frame:x", "kind": "loop", "label": "x", "fromStep": "new:1", "toStep": "new:2" }],
        }],
    }));
    assert!(good.ok);
    assert_eq!(good.view("view:new")["steps"][0]["anchors"], json!([]));
}

#[test]
fn checks_the_parts_of_steps_frames_and_tour_steps_it_copies() {
    let bad = apply(json!({
        "views": [{ "id": "view:dispatch", "type": "sequence", "steps": [{ "id": "dispatch:1", "from": DISPATCH, "label": "x", "kind": "call" }] }],
    }));
    assert_match(bad.issue(0), &json!({ "path": "views[0].steps[0].to" }));
    assert_match(
        apply(json!({
            "views": [{
                "id": "view:dispatch", "type": "sequence",
                "steps": [{ "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "x", "kind": "call", "extra": 1 }],
            }],
        }))
        .issue(0),
        &json!({ "path": "views[0].steps[0].extra" }),
    );
    assert_match(
        apply(json!({
            "views": [{ "id": "view:dispatch", "type": "sequence", "frames": [{ "id": "frame:z", "kind": "loop", "label": "x", "fromStep": "dispatch:2" }] }],
        }))
        .issue(0),
        &json!({ "path": "views[0].frames[0].toStep" }),
    );
    // an alt frame's arms: stored as sent; an arm with a field of its own, or without its steps, is refused
    let alt_frame = |arms: Value| {
        apply(json!({
            "views": [{
                "id": "view:dispatch", "type": "sequence",
                "frames": [{
                    "id": "frame:outcome", "kind": "alt", "label": "how the attempt ends",
                    "fromStep": "dispatch:2", "toStep": "dispatch:3", "arms": arms,
                }],
            }],
        }))
    };
    let arms = json!([
        { "label": "ok", "fromStep": "dispatch:2", "toStep": "dispatch:2" },
        { "label": "else", "fromStep": "dispatch:3", "toStep": "dispatch:3" },
    ]);
    let stored = alt_frame(arms.clone());
    assert!(stored.ok, "{}", stored.issues);
    assert_eq!(stored.view("view:dispatch")["frames"][0]["arms"], arms);
    assert_match(
        alt_frame(json!([
            with_over(arms[0].clone(), json!({ "anchors": [] })),
            arms[1]
        ]))
        .issue(0),
        &json!({ "path": "views[0].frames[0].arms[0].anchors" }),
    );
    assert_match(
        alt_frame(json!([{ "label": "ok", "fromStep": "dispatch:2" }, arms[1]])).issue(0),
        &json!({ "path": "views[0].frames[0].arms[0].toStep" }),
    );
    assert_match(
        apply(json!({ "tours": [{ "id": "tour:intro", "steps": [{ "id": "t1", "view": "view:dispatch" }] }] })).issue(0),
        &json!({ "path": "tours[0].steps[0].focus" }),
    );
    assert_match(
        apply(json!({
            "tours": [{ "id": "tour:intro", "steps": [{ "id": "t1", "view": "view:dispatch", "focus": [], "editor": { "nope": 1 } }] }],
        }))
        .issue(0),
        &json!({ "path": "tours[0].steps[0].editor.nope" }),
    );
}

/// `describe("pre-existing problems elsewhere")`: Runner.dispatch's retry block changed and Queue.pop is gone.
fn drifted_world() -> World {
    let runner: Vec<String> = runner_text()
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            if i + 1 == 77 {
                "          job, extra,".to_string()
            } else {
                line.to_string()
            }
        })
        .collect();
    let mut decl = jobrunner_decl();
    for file in &mut decl.files {
        if file.path == "src/runner.ts" {
            file.text = Some(runner.join("\n"));
        }
    }
    decl.symbols.retain(|s| s.id != "src/queue.ts#Queue.pop");
    make_world(decl)
}

fn seed_with_driftable() -> Value {
    let w = jobrunner();
    let mut ex = seed_in(&w);
    ex["concepts"].as_array_mut().unwrap().push(concept_json(
        "concept:drift-me",
        vec![a(&w).retry_block],
        json!({ "provenance": old() }),
    ));
    ex
}

#[test]
fn does_not_block_a_patch_on_untouched_elements_drifted_anchors_of_user_concepts_etc() {
    let dw = drifted_world();
    let issues = validate_in(&dw, &seed_with_driftable(), None);
    assert!(
        issues
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["severity"] == "error")
            .count()
            > 3
    );
    let r = apply_in(
        &dw,
        &seed_with_driftable(),
        json!({ "concepts": [{ "id": "concept:new", "label": "New", "anchors": [{ "file": "src/worker.ts", "symbol": "Worker.run", "role": "definition" }] }] }),
        "llm",
    );
    assert!(r.ok);
    assert_eq!(changed(&r), ["concept:new"]);
    let summary: Vec<&Value> = r
        .warnings()
        .into_iter()
        .filter(|i| {
            i["message"]
                .as_str()
                .unwrap()
                .contains("existing validation error")
        })
        .collect();
    assert_eq!(summary.len(), 1);
    assert!(summary[0]["message"]
        .as_str()
        .unwrap()
        .contains("did not touch"));
}

#[test]
fn blocks_a_patch_that_touches_an_element_which_is_still_invalid() {
    let dw = drifted_world();
    let r = apply_in(
        &dw,
        &seed_with_driftable(),
        json!({ "concepts": [{ "id": "concept:drift-me", "summary": "re-explained" }] }),
        "llm",
    );
    assert!(!r.ok);
    assert_eq!(r.errors().len(), 1);
    assert_match(
        r.errors()[0],
        &json!({ "code": "anchor-drifted", "elementId": "concept:drift-me", "path": "concepts[0].anchors[0]" }),
    );
}

#[test]
fn accepts_the_same_patch_once_the_element_s_anchors_are_rewritten() {
    let dw = drifted_world();
    let r = apply_in(
        &dw,
        &seed_with_driftable(),
        json!({
            "concepts": [{
                "id": "concept:drift-me",
                "summary": "re-explained",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "const attempts = job.attempts + 1;", "role": "definition" }],
            }],
        }),
        "llm",
    );
    assert!(r.ok);
    let c = r.el("concepts", "concept:drift-me");
    assert_eq!(c["summary"], "re-explained");
    assert_eq!(c["anchors"][0]["resolved"]["status"], "ok");
}

#[test]
fn still_rejects_a_patch_that_makes_things_worse() {
    let dw = drifted_world();
    let r = apply_in(
        &dw,
        &seed_with_driftable(),
        json!({ "views": [{ "id": "view:overview", "type": "graph", "include": ["grp:scheduling", "file:src/nope.ts"] }] }),
        "llm",
    );
    assert!(!r.ok);
    assert_eq!(r.errors().len(), 1);
}

#[test]
fn rejects_the_same_id_twice_in_one_patch_and_an_id_both_upserted_and_removed() {
    let dup = apply(
        json!({ "concepts": [{ "id": "concept:x", "label": "1" }, { "id": "concept:x", "label": "2" }] }),
    );
    assert!(!dup.ok);
    assert_match(
        dup.issue(0),
        &json!({ "path": "concepts[1].id", "code": "duplicate-id" }),
    );
    let both = apply(
        json!({ "concepts": [{ "id": "concept:idem", "summary": "x" }], "remove": ["concept:idem"] }),
    );
    assert!(!both.ok);
    assert_match(
        both.issue(0),
        &json!({ "path": "remove", "elementId": "concept:idem" }),
    );
}

// ─── applyPatch: views and tours ────────────────────────────────────────────────────────────────

#[test]
fn replaces_sequence_steps_wholesale_warning_about_dropped_step_ids() {
    let r = apply(json!({
        "views": [{
            "id": "view:dispatch",
            "type": "sequence",
            "steps": [
                {
                    "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "pop() renamed", "kind": "call",
                    "anchors": [
                        { "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 4, "to": 4 }, "role": "call-site" },
                        { "file": "src/queue.ts", "symbol": "Queue.pop", "role": "definition" },
                    ],
                },
                { "id": "dispatch:2", "from": DISPATCH, "to": QUEUE, "label": "requeue()", "kind": "call" },
                { "id": "dispatch:3", "from": QUEUE, "to": DISPATCH, "label": "ok", "kind": "return" },
                { "id": "dispatch:4", "from": DISPATCH, "to": WORKER, "label": "run()", "kind": "call" },
            ],
        }],
    }));
    assert!(r.ok, "{}", r.issues);
    let steps = &r.view("view:dispatch")["steps"];
    assert_eq!(
        ids_of(steps),
        ["dispatch:1", "dispatch:2", "dispatch:3", "dispatch:4"]
    );
    assert_eq!(steps[1]["anchors"], json!([])); // replaced wholesale
    assert_eq!(
        r.view("view:dispatch")["frames"].as_array().unwrap().len(),
        1
    ); // untouched
    assert!(r.warnings().is_empty());
    let dropping = apply(json!({
        "views": [{ "id": "view:dispatch", "type": "sequence", "steps": [{ "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "x", "kind": "call" }] }],
    }));
    assert!(!dropping.ok); // the frame and the tour still point at dropped steps
    assert!(dropping
        .errors()
        .iter()
        .any(|i| i["message"].as_str().unwrap().contains("dispatch:3")));
    let dropped_only = apply(json!({
        "views": [{
            "id": "view:dispatch", "type": "sequence",
            "steps": [{ "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "x", "kind": "call" }],
            "frames": null,
        }],
        "tours": [{ "id": "tour:intro", "steps": [] }],
    }));
    assert!(dropped_only.ok);
    assert!(dropped_only.warnings().iter().any(|i| i["code"] == "step"
        && i["message"]
            .as_str()
            .unwrap()
            .contains("dispatch:2, dispatch:3")));
}

#[test]
fn updates_a_graph_view_s_include_adding_and_removing() {
    let r = apply(json!({
        "views": [{ "id": "view:overview", "type": "graph", "include": ["grp:scheduling", WORKER, METRICS], "hidden": [METRICS] }],
    }));
    assert!(r.ok);
    let v = r.view("view:overview");
    assert_eq!(v["include"].as_array().unwrap().len(), 3);
    assert_eq!(v["hidden"], json!([METRICS]));
    let cleared = apply_to(
        &r.ex,
        json!({ "views": [{ "id": "view:overview", "type": "graph", "hidden": null }] }),
    );
    assert!(!has(cleared.view("view:overview"), "hidden"));
}

#[test]
fn gives_a_tour_a_provenance_like_any_element_the_llm_s_until_a_user_edits_it() {
    // the seed's tour predates tour provenance: it counts as the llm's, and an llm edit records it
    let llm = apply(json!({ "tours": [{ "id": "tour:intro", "title": "Renamed" }] }));
    assert_eq!(
        llm.el("tours", "tour:intro")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
    let user = apply_user(
        None,
        json!({ "tours": [{ "id": "tour:intro", "title": "Mine" }] }),
    );
    assert_eq!(changed(&user), ["tour:intro"]);
    assert_eq!(
        user.el("tours", "tour:intro"),
        &json!({
            "id": "tour:intro",
            "title": "Mine",
            "steps": seed()["tours"][0]["steps"],
            "provenance": { "origin": "llm", "userFields": ["title"] },
        })
    );
    // an llm patch cannot create a tour as the user's, nor make an existing one the user's
    assert!(!apply(json!({ "tours": [{ "id": "tour:new", "title": "x", "steps": [], "provenance": { "origin": "user" } }] })).ok);
    let ignored = apply(
        json!({ "tours": [{ "id": "tour:intro", "title": "Renamed", "provenance": { "origin": "user" } }] }),
    );
    assert_eq!(
        ignored.el("tours", "tour:intro")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
}

#[test]
fn creates_and_updates_tours_steps_replace_wholesale_and_their_code_goes_through_make_anchor() {
    let create = apply(json!({
        "tours": [{
            "id": "tour:new",
            "title": "New tour",
            "steps": [
                { "id": "s1", "view": "view:overview", "focus": ["grp:scheduling"], "note": "Start here." },
                {
                    "id": "s2", "view": "view:dispatch", "focus": ["dispatch:2"],
                    "code": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "await this.queue.requeue(", "role": "call-site" }],
                    "editor": { "primary": "src/runner.ts", "dimOthers": true },
                },
            ],
        }],
    }));
    assert!(create.ok);
    let tour = create.el("tours", "tour:new");
    assert_eq!(tour["steps"].as_array().unwrap().len(), 2);
    assert_match(
        &tour["steps"][1]["code"][0],
        &json!({ "span": { "from": 34, "to": 34 }, "resolved": { "status": "ok" } }),
    );
    assert_eq!(
        tour["steps"][1]["editor"],
        json!({ "primary": "src/runner.ts", "dimOthers": true })
    );
    let update = apply_to(
        &create.ex,
        json!({ "tours": [{ "id": "tour:new", "title": "Renamed" }] }),
    );
    assert_eq!(update.el("tours", "tour:new")["title"], "Renamed");
    assert_eq!(
        update.el("tours", "tour:new")["steps"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let replaced = apply_to(
        &create.ex,
        json!({ "tours": [{ "id": "tour:new", "steps": [{ "id": "s1", "view": "view:overview", "focus": [] }] }] }),
    );
    assert_eq!(
        replaced.el("tours", "tour:new")["steps"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // an llm tour the user did not edit: an llm patch may replace it
    assert_eq!(changed(&update), ["tour:new"]);
}

// ─── applyPatch: remove ─────────────────────────────────────────────────────────────────────────

#[test]
fn removes_elements_views_tours_and_steps_by_id_in_the_order_given() {
    let r = apply(
        json!({ "remove": ["edge:job-completed", "concept:idem", "view:overview", "tour:intro", "dispatch:1"] }),
    );
    assert!(r.ok);
    assert_eq!(r.ex["edges"], json!([]));
    assert_eq!(ids_of(&r.ex["concepts"]), ["concept:retry-policy"]);
    assert_eq!(ids_of(&r.ex["views"]), ["view:mine", "view:dispatch"]);
    assert_eq!(r.ex["tours"], json!([]));
    assert_eq!(
        ids_of(&r.view("view:dispatch")["steps"]),
        ["dispatch:2", "dispatch:3"]
    );
    assert_eq!(
        changed(&r),
        [
            "edge:job-completed",
            "concept:idem",
            "view:overview",
            "tour:intro",
            "dispatch:1"
        ]
    );
}

#[test]
fn removing_a_stored_overlay_leaves_the_derived_node_unknown_ids_are_warnings() {
    // an overlay the user never touched (no userFields): the llm may remove it
    let w = jobrunner();
    let mut ex = seed_in(&w);
    ex["nodes"].as_array_mut().unwrap().push(json!({
        "id": QUEUE, "kind": "file", "parent": "dir:src", "label": "queue.ts", "summary": "The queue.", "anchors": [], "provenance": old(),
    }));
    let r = apply_in(&w, &ex, json!({ "remove": [QUEUE, "concept:nope"] }), "llm");
    assert!(r.ok);
    assert_eq!(ids_of(&r.ex["nodes"]), ["grp:scheduling", DISPATCH]);
    assert_eq!(r.warnings().len(), 1);
    assert_match(
        r.warnings()[0],
        &json!({ "path": "remove[1]", "elementId": "concept:nope" }),
    );
    assert_eq!(changed(&r), [QUEUE]);
    // the derived node is still there for the views
    assert_eq!(validate_in(&w, &r.ex, None), json!([]));
    // a user patch may remove the overlay that carries their words
    let as_user = apply_user(None, json!({ "remove": [DISPATCH] }));
    assert_eq!(changed(&as_user), [DISPATCH]);
    assert_eq!(ids_of(&as_user.ex["nodes"]), ["grp:scheduling"]);
}

#[test]
fn rejects_a_removal_that_leaves_dangling_references_and_accepts_it_with_the_fix() {
    let dangling = apply(json!({ "remove": ["grp:scheduling"] }));
    assert!(!dangling.ok);
    assert!(dangling.errors().iter().any(|i| i["message"]
        .as_str()
        .unwrap()
        .contains("grp:scheduling")
        && i["path"].as_str().unwrap().starts_with("views[0].include")));
    let fixed = apply(
        json!({ "remove": ["grp:scheduling"], "views": [{ "id": "view:overview", "type": "graph", "include": [WORKER] }] }),
    );
    assert!(fixed.ok);
    assert_eq!(changed(&fixed), ["view:overview", "grp:scheduling"]);
    let step = apply(json!({ "remove": ["dispatch:3"] }));
    assert!(!step.ok); // the frame and the tour point at it
}

// ─── applyPatch: robustness ─────────────────────────────────────────────────────────────────────

#[test]
fn results_are_plain_json() {
    let r = apply(json!({
        "nodes": [{ "id": "file:src/queue.ts", "summary": "q" }],
        "concepts": [{ "id": "concept:q", "label": "Q", "anchors": [{ "file": "src/queue.ts", "role": "test" }] }],
        "views": [{ "id": "view:x", "type": "graph", "title": "X", "include": [QUEUE] }],
        "tours": [{ "id": "tour:x", "title": "X", "steps": [{ "id": "s", "view": "view:x", "focus": [QUEUE] }] }],
    }));
    assert!(r.ok);
    let again: Value = serde_json::from_str(&r.ex.to_string()).unwrap();
    assert_eq!(again, r.ex);
    let again: Value = serde_json::from_str(&r.issues.to_string()).unwrap();
    assert_eq!(again, r.issues);
}

#[test]
fn an_llm_patch_cannot_remove_a_step_of_a_user_authored_view() {
    let mut ex = seed();
    el_mut(&mut ex, "views", "view:dispatch")["provenance"] = user_json();
    let r = apply_to(&ex, json!({ "remove": ["dispatch:1"] }));
    assert!(r.ok);
    assert_eq!(
        r.view("view:dispatch")["steps"].as_array().unwrap().len(),
        3
    );
    assert_eq!(r.warnings().len(), 1);
    assert_match(
        r.warnings()[0],
        &json!({ "code": "protected", "elementId": "dispatch:1" }),
    );
    let as_user = apply_user(Some(&ex), json!({ "remove": ["dispatch:1"] }));
    assert_eq!(
        as_user.view("view:dispatch")["steps"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn reports_the_position_of_a_repeated_id_in_remove() {
    let r = apply(
        json!({ "remove": ["concept:idem", "concept:nope", "concept:idem", "concept:nope2"] }),
    );
    let paths: Vec<&Value> = r.warnings().into_iter().map(|w| &w["path"]).collect();
    assert_eq!(paths, [&json!("remove[1]"), &json!("remove[3]")]);
}

#[test]
fn copies_what_it_stores_later_edits_of_the_patch_do_not_leak_into_the_result() {
    let mut patch = json!({ "nodes": [{ "id": "grp:x", "label": "X", "members": [QUEUE] }] });
    let r = apply(patch.clone());
    patch["nodes"][0]["members"]
        .as_array_mut()
        .unwrap()
        .push(json!("file:src/nope.ts"));
    assert_eq!(r.el("nodes", "grp:x")["members"], json!([QUEUE]));
}

// ─── applyPatch: title ──────────────────────────────────────────────────────────────────────────

#[test]
fn changes_the_title_and_reports_it() {
    let r = apply(json!({ "title": "New title" }));
    assert!(r.ok);
    assert_eq!(r.ex["title"], "New title");
    assert_eq!(changed(&r), ["title"]);
    assert!(apply(json!({ "title": "Test" })).changed.is_empty());
}

// ─── applyPatch: stepsUpdate ────────────────────────────────────────────────────────────────────

fn dispatch_of(r: &Applied) -> &Value {
    r.view("view:dispatch")
}

fn seed_dispatch() -> Value {
    el(&seed()["views"], "view:dispatch").clone()
}

fn update(steps_update: Value, over: Value) -> Value {
    json!({ "views": [with_over(json!({ "id": "view:dispatch", "type": "sequence", "stepsUpdate": steps_update }), over)] })
}

#[test]
fn merges_fields_into_the_steps_it_names_leaves_every_other_step_and_the_frames_alone() {
    let w = jobrunner();
    let r = apply_in(
        &w,
        &seed_in(&w),
        update(
            json!([{ "id": "dispatch:2", "summary": "Requeues with backoff.", "label": "requeue(job, ms)" }]),
            json!({}),
        ),
        "llm",
    );
    assert!(r.ok);
    assert_eq!(r.issues, json!([]));
    assert_eq!(changed(&r), ["view:dispatch", "dispatch:2"]); // the step is named, not just the view
    let steps = &dispatch_of(&r)["steps"];
    let before = seed_dispatch();
    assert_eq!(
        steps[1],
        with_over(
            before["steps"][1].clone(),
            json!({ "summary": "Requeues with backoff.", "label": "requeue(job, ms)" })
        )
    );
    assert_eq!(steps[0], before["steps"][0]);
    assert_eq!(steps[2], before["steps"][2]);
    assert_eq!(dispatch_of(&r)["frames"], before["frames"]);
    assert_eq!(
        dispatch_of(&r)["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
    assert_eq!(
        validate_in(&w, &r.ex, Some(ValidateMode::Strict)),
        json!([])
    );
    assert!(!has(dispatch_of(&r), "stepsUpdate")); // never stored
}

#[test]
fn is_a_summary_fix_without_resending_the_other_steps_several_steps_in_one_list_in_any_order() {
    let r = apply(update(
        json!([{ "id": "dispatch:3", "summary": "Third." }, { "id": "dispatch:1", "summary": "First." }]),
        json!({}),
    ));
    assert_eq!(changed(&r), ["view:dispatch", "dispatch:3", "dispatch:1"]);
    let summaries: Vec<Option<&Value>> = dispatch_of(&r)["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.get("summary"))
        .collect();
    assert_eq!(
        summaries,
        [Some(&json!("First.")), None, Some(&json!("Third."))]
    );
}

#[test]
fn anchors_are_anchor_inputs_made_against_the_index_replacing_the_step_s_anchors() {
    let r = apply(update(
        json!([{ "id": "dispatch:1", "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "await this.queue.pop()", "role": "call-site" }] }]),
        json!({}),
    ));
    assert!(r.ok);
    let anchors = &dispatch_of(&r)["steps"][0]["anchors"];
    assert_eq!(anchors.as_array().unwrap().len(), 1);
    assert_match(
        &anchors[0],
        &json!({ "symbol": "Runner.dispatch", "span": { "from": 4, "to": 4 }, "resolved": { "status": "ok" } }),
    );
    // a bad anchor is reported where it is in the patch
    let bad = apply(update(
        json!([{ "id": "dispatch:1", "anchors": [{ "file": "src/queue.ts", "symbol": "Queue.popp", "role": "usage" }] }]),
        json!({}),
    ));
    assert!(!bad.ok);
    assert_eq!(
        path_and_id(bad.errors()),
        [pair("views[0].stepsUpdate[0].anchors[0]", "dispatch:1")]
    );
    assert!(bad.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("Did you mean: sym:src/queue.ts#Queue.pop"));
}

#[test]
fn null_clears_optional_fields_required_fields_reject_null() {
    let first = apply(update(
        json!([{ "id": "dispatch:2", "summary": "x" }]),
        json!({}),
    ));
    let cleared = apply_to(
        &first.ex,
        update(json!([{ "id": "dispatch:2", "summary": null }]), json!({})),
    );
    assert!(cleared.ok);
    assert!(!has(&dispatch_of(&cleared)["steps"][1], "summary"));
    assert_eq!(changed(&cleared), ["view:dispatch", "dispatch:2"]);
    let label = apply(update(
        json!([{ "id": "dispatch:2", "label": null }]),
        json!({}),
    ));
    assert!(!label.ok);
    assert_match(
        label.errors()[0],
        &json!({ "path": "views[0].stepsUpdate[0].label" }),
    );
    assert_eq!(
        label.errors()[0]["message"],
        "label cannot be null (null clears only: summary, edge, shape, next)"
    );
}

#[test]
fn an_unknown_step_id_is_an_error_that_names_the_view_s_steps() {
    let r = apply(update(
        json!([{ "id": "dispatch:9", "summary": "x" }]),
        json!({}),
    ));
    assert!(!r.ok);
    assert_eq!(r.errors().len(), 1);
    assert_match(
        r.errors()[0],
        &json!({
            "path": "views[0].stepsUpdate[0].id",
            "elementId": "view:dispatch",
            "code": "unknown-id",
            "message": "step dispatch:9 is not a step of view:dispatch (its steps: dispatch:1, dispatch:2, dispatch:3)",
        }),
    );
    assert_eq!(r.ex, seed()); // atomic
}

#[test]
fn suggests_the_step_of_a_similar_view_and_says_when_the_step_belongs_to_another_view() {
    let mut ex = seed();
    let steps: Vec<Value> = (1..=4)
        .map(|n| json!({ "id": format!("apply-flow:{n}"), "from": DISPATCH, "to": QUEUE, "label": format!("step {n}"), "kind": "call", "anchors": [] }))
        .collect();
    ex["views"].as_array_mut().unwrap().push(sequence_json(
        "view:apply-flow",
        &[DISPATCH, QUEUE],
        Value::Array(steps),
        json!({ "provenance": old() }),
    ));
    let near = apply_to(
        &ex,
        json!({ "views": [{ "id": "view:apply-flow", "type": "sequence", "stepsUpdate": [{ "id": "apply:4", "summary": "x" }] }] }),
    );
    assert_eq!(
        near.errors()[0]["message"],
        "step apply:4 is not a step of view:apply-flow (its steps: apply-flow:1, apply-flow:2, apply-flow:3, apply-flow:4). Did you mean: apply-flow:4?"
    );
    let other = apply_to(
        &ex,
        update(json!([{ "id": "apply-flow:2", "summary": "x" }]), json!({})),
    );
    assert_eq!(
        other.errors()[0]["message"],
        "step apply-flow:2 belongs to view:apply-flow, not to view:dispatch"
    );
}

#[test]
fn checks_the_list_and_its_entries_shape_ids_duplicates_fields() {
    let not_array = apply(update(json!({ "id": "dispatch:1" }), json!({})));
    assert_match(
        not_array.errors()[0],
        &json!({ "path": "views[0].stepsUpdate" }),
    );
    let r = apply(update(
        json!([
            3,
            { "summary": "no id" },
            { "id": "dispatch:1", "summry": "typo" },
            { "id": "dispatch:2", "kind": "flies" },
            { "id": "dispatch:3", "summary": "a" },
            { "id": "dispatch:3", "summary": "b" },
        ]),
        json!({}),
    ));
    let paths: Vec<&Value> = r.errors().into_iter().map(|i| &i["path"]).collect();
    assert_eq!(
        paths,
        [
            &json!("views[0].stepsUpdate[0]"),
            &json!("views[0].stepsUpdate[1].id"),
            &json!("views[0].stepsUpdate[2].summry"),
            &json!("views[0].stepsUpdate[3].kind"),
            &json!("views[0].stepsUpdate[5].id"),
        ]
    );
    assert!(r.errors()[2]["message"]
        .as_str()
        .unwrap()
        .contains("unknown field"));
    assert_match(r.errors()[4], &json!({ "code": "duplicate-id" }));
}

#[test]
fn only_sequence_views_have_it_and_only_existing_ones() {
    let graph =
        apply(json!({ "views": [{ "id": "view:overview", "type": "graph", "stepsUpdate": [] }] }));
    assert!(graph.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("unknown field \"stepsUpdate\""));
    let created = apply(json!({
        "views": [{
            "id": "view:new", "type": "sequence", "title": "New", "participants": [DISPATCH, QUEUE], "steps": [],
            "stepsUpdate": [{ "id": "new:1", "summary": "x" }],
        }],
    }));
    assert_match(
        created.errors()[0],
        &json!({ "path": "views[0].stepsUpdate" }),
    );
    assert!(created.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("view:new is a new view: send its steps whole"));
}

#[test]
fn applies_after_steps_when_a_patch_sends_both() {
    let r = apply(json!({
        "views": [{
            "id": "view:dispatch", "type": "sequence",
            "steps": [
                { "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "pop()", "kind": "call" },
                { "id": "dispatch:2", "from": DISPATCH, "to": QUEUE, "label": "requeue()", "kind": "call" },
                { "id": "dispatch:3", "from": QUEUE, "to": DISPATCH, "label": "ok", "kind": "return" },
            ],
            "stepsUpdate": [{ "id": "dispatch:2", "summary": "On the new list." }],
        }],
    }));
    assert!(r.ok);
    assert_eq!(dispatch_of(&r)["steps"][0]["anchors"], json!([])); // sent whole
    assert_eq!(dispatch_of(&r)["steps"][1]["summary"], "On the new list.");
}

#[test]
fn a_step_cannot_be_updated_and_removed_by_the_same_patch() {
    let patch = with_over(
        update(json!([{ "id": "dispatch:3", "summary": "x" }]), json!({})),
        json!({ "remove": ["dispatch:3"] }),
    );
    let r = apply(patch);
    assert!(!r.ok);
    assert_match(
        r.errors()[0],
        &json!({
            "path": "remove",
            "elementId": "dispatch:3",
            "message": "dispatch:3 is both updated (views[0].stepsUpdate[0]) and removed by this patch",
        }),
    );
}

#[test]
fn is_idempotent_the_same_update_twice_changes_nothing_the_second_time() {
    let patch = update(
        json!([{ "id": "dispatch:2", "summary": "Same." }]),
        json!({}),
    );
    let once = apply(patch.clone());
    let twice = apply_to(&once.ex, patch);
    assert!(twice.ok);
    assert!(twice.changed.is_empty());
    assert_eq!(twice.ex, once.ex);
}

#[test]
fn points_validation_errors_at_the_entry_of_the_patch_not_at_steps_j() {
    let r = apply(update(
        json!([{ "id": "dispatch:2", "to": METRICS }]),
        json!({}),
    ));
    assert!(!r.ok);
    assert_eq!(
        path_and_id(r.errors()),
        [pair("views[0].stepsUpdate[0].to", "dispatch:2")]
    );
    assert!(r.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("is not a participant of view:dispatch"));
}

#[test]
fn a_step_it_changes_must_be_valid_a_drifted_anchor_of_that_step_is_reported_others_are_not() {
    let mut ex = seed();
    el_mut(&mut ex, "views", "view:dispatch")["steps"][0]["anchors"][0]["hash"] =
        json!("sha256:000000000000"); // dispatch:1 drifted
    let other = apply_to(
        &ex,
        update(json!([{ "id": "dispatch:2", "summary": "x" }]), json!({})),
    );
    assert!(other.ok); // an update of dispatch:2 does not answer for dispatch:1
    assert!(other.warnings().iter().any(|i| i["message"]
        .as_str()
        .unwrap()
        .contains("existing validation error")));
    let same = apply_to(
        &ex,
        update(json!([{ "id": "dispatch:1", "summary": "x" }]), json!({})),
    );
    assert!(!same.ok); // the step it changes is still drifted: rewrite its anchors too
    assert_match(
        same.errors()[0],
        &json!({ "code": "anchor-drifted", "elementId": "dispatch:1" }),
    );
    let fixed = apply_to(
        &ex,
        update(
            json!([{
                "id": "dispatch:1", "summary": "x",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "await this.queue.pop()", "role": "call-site" }],
            }]),
            json!({}),
        ),
    );
    assert!(fixed.ok);
}

/// `describe("when the user edited the view's steps")`.
fn edited() -> Value {
    let mut ex = seed();
    el_mut(&mut ex, "views", "view:dispatch")["provenance"] = old_with(json!(["steps"]));
    ex
}

#[test]
fn an_llm_patch_skips_it_with_a_protected_warning_the_other_fields_of_the_view_still_merge() {
    let r = apply_to(
        &edited(),
        update(
            json!([{ "id": "dispatch:2", "summary": "x" }]),
            json!({ "title": "Retitled" }),
        ),
    );
    assert!(r.ok);
    assert_eq!(dispatch_of(&r)["title"], "Retitled");
    assert_eq!(
        dispatch_of(&r)["steps"],
        el(&edited()["views"], "view:dispatch")["steps"]
    );
    assert_eq!(
        protected_of(&r),
        [pair("views[0].stepsUpdate", "view:dispatch")]
    );
    assert_eq!(changed(&r), ["view:dispatch"]);
}

#[test]
fn alone_it_changes_nothing_everything_it_would_change_is_protected() {
    let ex = edited();
    let r = apply_to(
        &ex,
        update(json!([{ "id": "dispatch:2", "summary": "x" }]), json!({})),
    );
    assert!(r.ok);
    assert!(r.changed.is_empty());
    assert_eq!(
        protected_of(&r),
        [pair("views[0].stepsUpdate", "view:dispatch")]
    );
    assert_eq!(r.ex, ex);
}

#[test]
fn a_user_patch_is_not_held_back_and_records_steps_as_a_user_field() {
    let fresh = apply_user(
        None,
        update(
            json!([{ "id": "dispatch:2", "summary": "Mine." }]),
            json!({}),
        ),
    );
    assert!(fresh.ok);
    assert_eq!(dispatch_of(&fresh)["steps"][1]["summary"], "Mine.");
    assert_eq!(
        dispatch_of(&fresh)["provenance"],
        json!({ "origin": "llm", "commit": "c0", "userFields": ["steps"] })
    );
    // ...after which the llm's stepsUpdate is skipped too
    let llm = apply_to(
        &fresh.ex,
        update(
            json!([{ "id": "dispatch:2", "summary": "Overwritten?" }]),
            json!({}),
        ),
    );
    assert!(llm.changed.is_empty());
    assert_eq!(dispatch_of(&llm)["steps"][1]["summary"], "Mine.");
}

#[test]
fn an_unknown_step_id_is_not_reported_when_the_update_is_skipped() {
    let r = apply_to(
        &edited(),
        update(json!([{ "id": "dispatch:9", "summary": "x" }]), json!({})),
    );
    assert!(r.ok);
    assert_eq!(protected_of(&r).len(), 1);
}

#[test]
fn a_user_authored_view_takes_no_llm_edit_at_all_steps_update_included() {
    let mut ex = seed();
    el_mut(&mut ex, "views", "view:dispatch")["provenance"] = user_json();
    let r = apply_to(
        &ex,
        update(json!([{ "id": "dispatch:2", "summary": "x" }]), json!({})),
    );
    assert!(r.changed.is_empty());
    assert_eq!(protected_of(&r), [pair("views[0]", "view:dispatch")]);
}

// ─── applyPatch: one wave of errors ─────────────────────────────────────────────────────────────

fn bad_span() -> Value {
    json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 0, "to": 99 }, "role": "usage" })
}

fn paths_of(r: &Applied) -> Vec<&str> {
    r.errors()
        .into_iter()
        .map(|i| i["path"].as_str().unwrap())
        .collect()
}

#[test]
fn a_bad_code_span_and_a_bad_focus_id_are_reported_together() {
    let r = apply(json!({
        "tours": [{
            "id": "tour:intro",
            "steps": [
                { "id": "t1", "view": "view:dispatch", "focus": ["dispatch:1"], "code": [bad_span()] },
                { "id": "t2", "view": "view:dispatch", "focus": ["dispatch:99"] },
            ],
        }],
    }));
    assert!(!r.ok);
    assert_eq!(
        paths_of(&r),
        ["tours[0].steps[0].code[0]", "tours[0].steps[1].focus[0]"]
    );
    assert!(r.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("outside"));
    assert!(r.errors()[1]["message"]
        .as_str()
        .unwrap()
        .contains("no step dispatch:99 in view:dispatch"));
    assert_eq!(r.ex, seed()); // still atomic
}

#[test]
fn the_same_for_a_bad_anchor_and_a_bad_reference_in_one_element() {
    let r = apply(json!({
        "concepts": [{
            "id": "concept:x", "label": "X",
            "anchors": [{ "file": "src/nope.ts", "role": "usage" }],
            "related": ["concept:retry", "file:src/queue.ts"],
        }],
    }));
    assert_eq!(
        paths_of(&r),
        ["concepts[0].anchors[0]", "concepts[0].related[0]"]
    );
    assert!(r.errors()[1]["message"]
        .as_str()
        .unwrap()
        .contains("Did you mean: concept:retry-policy?"));
}

#[test]
fn reports_the_references_of_a_view_whose_steps_had_a_bad_anchor_and_the_rest_of_the_patch() {
    let r = apply(json!({
        "views": [{
            "id": "view:dispatch", "type": "sequence",
            "steps": [
                {
                    "id": "dispatch:1", "from": DISPATCH, "to": QUEUE, "label": "pop()", "kind": "call",
                    "anchors": [{ "file": "src/queue.ts", "symbol": "Queue.popp", "role": "definition" }],
                },
                // a step end that is not a participant, and frames that point at steps this list drops
                { "id": "dispatch:2", "from": DISPATCH, "to": METRICS, "label": "x", "kind": "call" },
            ],
        }],
        "concepts": [{ "id": "concept:c", "label": "C", "anchors": [{ "file": "src/nope.ts", "role": "test" }] }],
    }));
    assert!(!r.ok);
    // the anchors first (patch order), then what the merged result gets wrong: the step end, the frame and the
    // seed's tour that point at what the new steps drop
    assert_eq!(
        paths_of(&r),
        [
            "concepts[0].anchors[0]",
            "views[0].steps[0].anchors[0]",
            "views[0].steps[1].to",
            "views[0].frames[0].toStep",
            "tours[0].steps[0].focus[0]",
        ]
    );
}

#[test]
fn does_not_ask_for_the_evidence_of_an_llm_edge_whose_anchor_failed() {
    let r = apply(json!({
        "edges": [{
            "id": "edge:new", "from": WORKER, "to": METRICS, "kind": "emits", "label": "x",
            "anchors": [
                { "file": "src/worker.ts", "symbol": "Worker.run", "span": { "from": 21, "to": 21 }, "role": "call-site" },
                { "file": "src/metrics.ts", "symbol": "onJobCompletd", "role": "definition" },
            ],
        }],
    }));
    assert_eq!(paths_of(&r), ["edges[0].anchors[1]"]); // no "needs an anchor at its end"
                                                       // fix the anchor and the evidence is judged after all
    let wrong_end = apply(json!({
        "edges": [{
            "id": "edge:new", "from": WORKER, "to": METRICS, "kind": "emits", "label": "x",
            "anchors": [{ "file": "src/worker.ts", "symbol": "Worker.run", "span": { "from": 21, "to": 21 }, "role": "call-site" }],
        }],
    }));
    assert_match(wrong_end.errors()[0], &json!({ "code": "evidence" }));
}

#[test]
fn does_not_turn_an_element_that_could_not_be_built_into_an_error_at_every_reference_to_it() {
    let r = apply(json!({
        "nodes": [{ "id": "grp:broken", "label": "Broken" }], // a group needs members
        "views": [{ "id": "view:v", "type": "graph", "title": "V", "include": ["grp:broken", QUEUE] }],
        "concepts": [{ "id": "concept:c", "label": "C", "related": ["grp:broken"] }],
    }));
    assert_eq!(
        path_and_id(r.errors()),
        [pair("nodes[0].members", "grp:broken")]
    );
    // ...and a view that could not be built takes its steps with it
    let view = apply(json!({
        "views": [{
            "id": "view:apply-flow", "type": "sequence", "title": "Apply", "participants": [DISPATCH, QUEUE],
            "steps": [{ "id": "apply-flow:1", "from": DISPATCH, "to": QUEUE, "label": "x", "kind": "call" }],
            "bogus": 1,
        }],
        "tours": [{ "id": "tour:t", "title": "T", "steps": [{ "id": "s1", "view": "view:apply-flow", "focus": ["apply-flow:1"] }] }],
    }));
    assert_eq!(paths_of(&view), ["views[0].bogus"]);
}

#[test]
fn still_reports_what_is_really_missing() {
    let r = apply(json!({
        "nodes": [{ "id": "grp:broken", "label": "Broken" }],
        "concepts": [{ "id": "concept:c", "label": "C", "related": ["grp:brokn", "grp:broken"] }],
    }));
    assert_eq!(paths_of(&r), ["nodes[0].members", "concepts[0].related[0]"]);
    let message = r.errors()[1]["message"].as_str().unwrap();
    assert!(message.contains("no group with id grp:brokn in this explainer"));
    assert!(message.contains("Did you mean: grp:broken?")); // the one being created
}

#[test]
fn an_unknown_patch_field_no_longer_hides_the_other_errors() {
    let r = apply(json!({
        "nope": [],
        "concepts": [{ "id": "concept:x", "label": "X", "anchors": [{ "file": "src/nope.ts", "role": "usage" }] }],
    }));
    assert_eq!(paths_of(&r), ["nope", "concepts[0].anchors[0]"]);
}

#[test]
fn an_unknown_patch_field_that_is_one_letter_off_a_known_one_names_it() {
    let r = apply(json!({ "node": [] }));
    let message = r.errors()[0]["message"].as_str().unwrap().to_string();
    let pattern = regex::Regex::new(
        r#"^unknown patch field "node"\. Did you mean: nodes\? \(allowed: title, .*\bnodes\b.*\)$"#,
    )
    .unwrap();
    assert!(pattern.is_match(&message), "{message}");
    let nope = apply(json!({ "nope": [] }));
    assert!(nope.errors()[0]["message"]
        .as_str()
        .unwrap()
        .starts_with("unknown patch field \"nope\" (allowed: "));
}

#[test]
fn finds_the_dangling_reference_of_a_removal_in_the_same_wave_as_a_bad_anchor() {
    let r = apply(json!({
        "remove": ["dispatch:3"], // the frame and the tour still point at it
        "concepts": [{ "id": "concept:x", "label": "X", "anchors": [{ "file": "src/nope.ts", "role": "usage" }] }],
    }));
    assert!(!r.ok);
    assert_eq!(paths_of(&r)[0], "concepts[0].anchors[0]");
    assert!(r
        .errors()
        .iter()
        .any(|i| i["message"].as_str().unwrap().contains("dispatch:3")));
}

#[test]
fn counts_every_error_in_the_rejection_and_a_valid_patch_is_not_affected() {
    assert!(apply(json!({ "concepts": [{ "id": "concept:ok", "label": "Ok" }] })).ok);
    let r = apply(json!({
        "concepts": [
            { "id": "concept:a", "label": "A", "anchors": [{ "file": "src/nope.ts", "role": "usage" }] },
            { "id": "concept:b", "label": "B", "related": ["concept:zzz"] },
            { "id": "concept:c" },
        ],
    }));
    assert_eq!(r.errors().len(), 3);
}

// ─── applyPatch: tour provenance ────────────────────────────────────────────────────────────────

fn tour_of(r: &Applied) -> &Value {
    r.el("tours", "tour:intro")
}

fn with_provenance(provenance: Value) -> Value {
    let mut ex = seed();
    ex["tours"][0]["provenance"] = provenance;
    ex
}

fn tour_steps() -> Value {
    json!([{ "id": "t1", "view": "view:overview", "focus": [QUEUE], "note": "New." }])
}

#[test]
fn a_new_tour_gets_origin_actor_commit_whoever_writes_it() {
    let create = json!({ "tours": [{ "id": "tour:new", "title": "New", "steps": tour_steps() }] });
    assert_eq!(
        apply(create.clone()).el("tours", "tour:new")["provenance"],
        json!({ "origin": "llm", "commit": "c1" })
    );
    assert_eq!(
        apply_user(None, create).el("tours", "tour:new")["provenance"],
        json!({ "origin": "user", "commit": "c1" })
    );
}

#[test]
fn an_llm_patch_cannot_modify_a_tour_of_the_user_s_skipped_with_a_protected_warning() {
    let ex = with_provenance(json!({ "origin": "user" }));
    let r = apply_to(
        &ex,
        json!({ "tours": [{ "id": "tour:intro", "title": "Overwritten", "steps": tour_steps() }] }),
    );
    assert!(r.ok);
    assert!(r.changed.is_empty());
    assert_eq!(protected_of(&r), [pair("tours[0]", "tour:intro")]);
    assert_eq!(r.ex, ex);
    // the user may edit their own tour
    let user = apply_user(
        Some(&ex),
        json!({ "tours": [{ "id": "tour:intro", "title": "Mine" }] }),
    );
    assert_match(
        tour_of(&user),
        &json!({ "title": "Mine", "provenance": { "origin": "user" } }),
    );
}

#[test]
fn an_llm_patch_cannot_remove_a_tour_of_the_user_s_nor_one_the_user_edited() {
    let theirs = apply_to(
        &with_provenance(json!({ "origin": "user" })),
        json!({ "remove": ["tour:intro"] }),
    );
    assert_eq!(ids_of(&theirs.ex["tours"]), ["tour:intro"]);
    assert!(theirs.changed.is_empty());
    assert_eq!(protected_of(&theirs), [pair("remove[0]", "tour:intro")]);
    let edited = apply_to(
        &with_provenance(json!({ "origin": "llm", "userFields": ["steps"] })),
        json!({ "remove": ["tour:intro"] }),
    );
    assert_eq!(edited.ex["tours"].as_array().unwrap().len(), 1);
    assert_eq!(protected_of(&edited), [pair("remove[0]", "tour:intro")]);
    assert_eq!(
        edited.warnings()[0]["message"],
        "tour:intro has fields edited by the user (steps); an llm patch cannot remove it (skipped)"
    );
    // an untouched llm tour is removable, and so is one without provenance (written before tours had any)
    assert_eq!(
        apply(json!({ "remove": ["tour:intro"] })).ex["tours"],
        json!([])
    );
    assert_eq!(
        apply_to(
            &with_provenance(json!({ "origin": "llm", "commit": "c0" })),
            json!({ "remove": ["tour:intro"] })
        )
        .ex["tours"],
        json!([])
    );
    // the user may remove their own
    let by_user = apply_user(
        Some(&with_provenance(json!({ "origin": "user" }))),
        json!({ "remove": ["tour:intro"] }),
    );
    assert_eq!(by_user.ex["tours"], json!([]));
}

#[test]
fn a_user_edit_of_an_llm_tour_records_the_fields_the_llm_then_keeps_them_and_changes_the_rest() {
    let steps = tour_steps();
    let edited = apply_user(
        None,
        json!({ "tours": [{ "id": "tour:intro", "steps": steps }] }),
    );
    assert_eq!(
        tour_of(&edited)["provenance"],
        json!({ "origin": "llm", "userFields": ["steps"] })
    );
    // the llm retitles it and tries to replace its steps: the title changes, the steps stay
    let llm = apply_to(
        &edited.ex,
        json!({ "tours": [{ "id": "tour:intro", "title": "Better title", "steps": [] }] }),
    );
    assert!(llm.ok);
    assert_eq!(tour_of(&llm)["title"], "Better title");
    assert_eq!(tour_of(&llm)["steps"], steps);
    assert_eq!(protected_of(&llm), [pair("tours[0].steps", "tour:intro")]);
    assert_eq!(
        tour_of(&llm)["provenance"],
        json!({ "origin": "llm", "userFields": ["steps"], "commit": "c1" })
    );
    // the same on the title: the user's retitle survives an llm retitle
    let retitled = apply_user(
        None,
        json!({ "tours": [{ "id": "tour:intro", "title": "Mine" }] }),
    );
    let again = apply_to(
        &retitled.ex,
        json!({ "tours": [{ "id": "tour:intro", "title": "Not yours", "steps": steps }] }),
    );
    assert_eq!(tour_of(&again)["title"], "Mine");
    assert_eq!(tour_of(&again)["steps"], steps);
    assert_eq!(protected_of(&again), [pair("tours[0].title", "tour:intro")]);
}

#[test]
fn a_tour_summary_is_optional_merges_like_the_title_null_clears_it_and_a_user_edit_protects_it() {
    let steps = tour_steps();
    let create = apply(
        json!({ "tours": [{ "id": "tour:new", "title": "New", "summary": "What this is. Why it matters.", "steps": steps }] }),
    );
    assert!(create.ok);
    assert_eq!(
        create.el("tours", "tour:new")["summary"],
        "What this is. Why it matters."
    );
    // a tour without one is stored without the key
    assert!(!has(
        apply(json!({ "tours": [{ "id": "tour:b", "title": "B", "steps": steps }] }))
            .el("tours", "tour:b"),
        "summary"
    ));
    // absent: kept; given: replaced; null: cleared
    let kept = apply_to(
        &create.ex,
        json!({ "tours": [{ "id": "tour:new", "title": "Renamed" }] }),
    );
    assert_eq!(
        kept.el("tours", "tour:new")["summary"],
        "What this is. Why it matters."
    );
    let replaced = apply_to(
        &create.ex,
        json!({ "tours": [{ "id": "tour:new", "summary": "Better." }] }),
    );
    assert_eq!(replaced.el("tours", "tour:new")["summary"], "Better.");
    let cleared = apply_to(
        &create.ex,
        json!({ "tours": [{ "id": "tour:new", "summary": null }] }),
    );
    assert!(cleared.ok);
    assert!(!has(cleared.el("tours", "tour:new"), "summary"));
    // not a string: an error that names the field
    let bad = apply_to(
        &create.ex,
        json!({ "tours": [{ "id": "tour:new", "summary": 3 }] }),
    );
    assert!(!bad.ok);
    assert_match(
        bad.issue(0),
        &json!({ "path": "tours[0].summary", "message": "summary must be a string" }),
    );
    // a user's summary is a user field: an llm patch keeps it, and cannot clear it
    let mine = apply_user(
        None,
        json!({ "tours": [{ "id": "tour:intro", "summary": "Mine." }] }),
    );
    assert_eq!(
        tour_of(&mine)["provenance"],
        json!({ "origin": "llm", "userFields": ["summary"] })
    );
    for summary in [json!("Not yours."), Value::Null] {
        let llm = apply_to(
            &mine.ex,
            json!({ "tours": [{ "id": "tour:intro", "summary": summary }] }),
        );
        assert_eq!(tour_of(&llm)["summary"], "Mine.");
        assert_eq!(protected_of(&llm), [pair("tours[0].summary", "tour:intro")]);
    }
}

#[test]
fn a_patch_that_touches_only_what_the_user_owns_changes_nothing_the_cli_turns_that_into_exit_1() {
    let edited = apply_user(
        None,
        json!({ "tours": [{ "id": "tour:intro", "steps": tour_steps() }] }),
    );
    let r = apply_to(
        &edited.ex,
        json!({ "tours": [{ "id": "tour:intro", "steps": [] }] }),
    );
    assert!(r.ok);
    assert!(r.changed.is_empty());
    assert_eq!(protected_of(&r), [pair("tours[0].steps", "tour:intro")]);
    assert_eq!(r.ex, edited.ex);
}

#[test]
fn a_tour_written_before_tours_had_provenance_is_the_llm_s_an_llm_edit_records_it() {
    let legacy = seed();
    assert!(!has(&legacy["tours"][0], "provenance"));
    let r = apply_to(
        &legacy,
        json!({ "tours": [{ "id": "tour:intro", "title": "Retitled" }] }),
    );
    assert_match(
        tour_of(&r),
        &json!({ "title": "Retitled", "provenance": { "origin": "llm", "commit": "c1" } }),
    );
    // an unchanged one stays as it is, provenance-less
    let same = apply_to(
        &legacy,
        json!({ "tours": [{ "id": "tour:intro", "title": "Intro" }] }),
    );
    assert!(same.changed.is_empty());
    assert!(!has(tour_of(&same), "provenance"));
}

#[test]
fn an_adopting_user_patch_may_set_provenance_an_llm_one_cannot() {
    let adopted = apply_user(
        None,
        json!({ "tours": [{ "id": "tour:intro", "provenance": { "origin": "user" } }] }),
    );
    assert_eq!(tour_of(&adopted)["provenance"], json!({ "origin": "user" }));
    assert_eq!(
        apply(json!({ "tours": [{ "id": "tour:intro", "provenance": { "origin": "user" } }] })).ex,
        apply(json!({ "tours": [{ "id": "tour:intro" }] })).ex
    );
}

#[test]
fn validation_checks_a_tour_s_provenance_when_it_has_one() {
    let w = jobrunner();
    let mut ex = seed_in(&w);
    ex["tours"][0]["provenance"] = json!({ "origin": "robot" });
    let issues = validate_in(&w, &ex, Some(ValidateMode::Strict));
    assert!(issues
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["path"] == "tours[0].provenance.origin" && i["elementId"] == "tour:intro"));
    assert_eq!(
        validate_in(&w, &seed_in(&w), Some(ValidateMode::Strict)),
        json!([])
    );
}

// ─── applyPatch: a span that starts or ends on a blank line ─────────────────────────────────────

fn blank_world() -> World {
    let text = [
        "export function f() {", // 1
        "  const a = 1;",        // 2
        "",                      // 3
        "  const b = 2;",        // 4
        "",                      // 5
        "  return a + b;",       // 6
        "}",                     // 7
    ]
    .join("\n");
    let mut a_ts = file("src/a.ts");
    a_ts.text = Some(text);
    let mut f = sym("src/a.ts#f", 1, 7);
    f.kind = Some(xpl_core::SymbolKind::Function);
    make_world(WorldDecl {
        commit: None,
        files: vec![a_ts],
        symbols: vec![f],
        refs: Vec::new(),
    })
}

fn apply_blank(bw: &World, anchors: Value) -> Applied {
    let ex = explainer_with(json!({})).into_value();
    apply_in(
        bw,
        &ex,
        json!({ "concepts": [{ "id": "concept:x", "label": "X", "anchors": anchors }] }),
        "llm",
    )
}

fn span(from: i64, to: i64) -> Value {
    json!({ "file": "src/a.ts", "symbol": "f", "span": { "from": from, "to": to }, "role": "usage" })
}

#[test]
fn warns_that_it_is_probably_off_by_one_and_says_where_the_code_is() {
    let bw = blank_world();
    let r = apply_blank(&bw, json!([span(1, 2)])); // lines 2-3: ends on the blank line 3
    assert!(r.ok);
    assert_eq!(r.warnings().len(), 1);
    assert_match(
        r.warnings()[0],
        &json!({ "path": "concepts[0].anchors[0]", "elementId": "concept:x", "code": "anchor-invalid" }),
    );
    assert!(r.warnings()[0]["message"].as_str().unwrap().contains(
        "span src/a.ts#f +1..2 ends on a blank line (line 3): probably off by one, the code in it ends at line 2 (offset 1)"
    ));
    let start = apply_blank(&bw, json!([span(2, 3)])); // lines 3-4: starts on the blank line 3
    assert!(start.warnings()[0]["message"].as_str().unwrap().contains(
        "starts on a blank line (line 3): probably off by one, the code in it starts at line 4 (offset 3)"
    ));
    let both = apply_blank(&bw, json!([span(2, 4)])); // lines 3-5: both edges blank
    let edges = regex::Regex::new("(starts|ends) on a blank line").unwrap();
    let found: Vec<Option<&str>> = both
        .warnings()
        .into_iter()
        .map(|i| {
            edges
                .find(i["message"].as_str().unwrap())
                .map(|m| m.as_str())
        })
        .collect();
    assert_eq!(
        found,
        [Some("starts on a blank line"), Some("ends on a blank line")]
    );
}

#[test]
fn stays_quiet_for_spans_on_code_for_find_anchors_and_for_anchors_resent_with_their_hash() {
    let bw = blank_world();
    assert!(apply_blank(&bw, json!([span(1, 3)])).warnings().is_empty()); // lines 2-4: code at both edges, a blank inside
    assert!(apply_blank(&bw, json!([span(0, 6)])).warnings().is_empty());
    assert!(apply_blank(
        &bw,
        json!([{ "file": "src/a.ts", "symbol": "f", "find": "const a = 1;", "role": "usage" }])
    )
    .warnings()
    .is_empty());
    let stored = apply_blank(&bw, json!([span(1, 3)])).ex["concepts"][0]["anchors"].clone();
    assert!(apply_blank(&bw, stored).warnings().is_empty());
    // a stored anchor whose span has a blank edge (made before this warning) is not nagged about either
    assert!(apply_blank(&bw, json!([stored_anchor(&bw, span(1, 2))]))
        .warnings()
        .is_empty());
}

fn stored_anchor(w: &World, input: Value) -> Value {
    stored(&anchor(w, input))
}

#[test]
fn a_span_of_blank_lines_only_is_still_an_error() {
    let r = apply_blank(&blank_world(), json!([span(2, 2)]));
    assert!(!r.ok);
    assert!(r.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("covers only blank lines"));
}

// ─── applyPatch: tour stepsUpdate ───────────────────────────────────────────────────────────────

/// The seed with a second step in tour:intro.
fn two_steps(provenance: Option<Value>) -> Value {
    let mut ex = seed();
    let tour = &mut ex["tours"][0];
    tour["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": "t2", "view": "view:overview", "focus": [WORKER], "note": "### Old" }));
    if let Some(provenance) = provenance {
        tour["provenance"] = provenance;
    }
    ex
}

fn first_tour(r: &Applied) -> &Value {
    &r.ex["tours"][0]
}

fn tour_update(steps_update: Value, over: Value) -> Value {
    json!({ "tours": [with_over(json!({ "id": "tour:intro", "stepsUpdate": steps_update }), over)] })
}

#[test]
fn merges_fields_into_the_steps_it_names_and_leaves_the_others_alone() {
    let ex = two_steps(None);
    let r = apply_to(
        &ex,
        tour_update(
            json!([{ "id": "t2", "note": "### New\nBody.", "focus": [QUEUE] }]),
            json!({}),
        ),
    );
    assert_eq!(r.issues, json!([]));
    assert!(r.ok);
    assert_eq!(changed(&r), ["tour:intro", "tour:intro/t2"]);
    assert_eq!(
        first_tour(&r)["steps"][1],
        json!({ "id": "t2", "view": "view:overview", "focus": [QUEUE], "note": "### New\nBody." })
    );
    assert_eq!(first_tour(&r)["steps"][0], ex["tours"][0]["steps"][0]);
    assert!(!has(first_tour(&r), "stepsUpdate")); // never stored
}

#[test]
fn code_takes_anchor_inputs_null_clears_note_code_and_editor() {
    let w = jobrunner();
    let mut ex = two_steps(None);
    ex["tours"][0]["steps"][1]["editor"] = json!({ "primary": "src/worker.ts" });
    let r = apply_in(
        &w,
        &ex,
        tour_update(
            json!([
                { "id": "t1", "code": [{ "file": "src/queue.ts", "symbol": "Queue.pop", "role": "definition" }] },
                { "id": "t2", "note": null, "editor": null },
            ]),
            json!({}),
        ),
        "llm",
    );
    assert!(r.ok);
    assert_eq!(first_tour(&r)["steps"][0]["code"], json!([a(&w).pop_def]));
    assert_eq!(
        first_tour(&r)["steps"][1],
        json!({ "id": "t2", "view": "view:overview", "focus": [WORKER] })
    );
    let cleared = apply_to(
        &r.ex,
        json!({ "tours": [{ "id": "tour:intro", "stepsUpdate": [{ "id": "t1", "code": null }] }] }),
    );
    assert!(cleared.ok);
    assert!(!has(&first_tour(&cleared)["steps"][0], "code"));
}

#[test]
fn an_unknown_step_id_is_an_error_that_names_the_tour_s_steps() {
    let r = apply_to(
        &two_steps(None),
        tour_update(json!([{ "id": "t3", "note": "x" }]), json!({})),
    );
    assert!(!r.ok);
    assert_match(
        r.errors()[0],
        &json!({ "path": "tours[0].stepsUpdate[0].id" }),
    );
    let message = r.errors()[0]["message"].as_str().unwrap();
    assert!(message.contains("its steps: t1, t2"));
    assert!(message.contains("send the tour's steps whole"));
}

#[test]
fn checks_fields_like_steps_unknown_fields_editor_fields_a_bad_view_or_focus() {
    let r = apply_to(
        &two_steps(None),
        tour_update(
            json!([{ "id": "t1", "nope": 1 }, { "id": "t2", "editor": { "primary": 3 } }]),
            json!({}),
        ),
    );
    assert_eq!(
        paths_of(&r),
        [
            "tours[0].stepsUpdate[0].nope",
            "tours[0].stepsUpdate[1].editor.primary"
        ]
    );
    let view = apply_to(
        &two_steps(None),
        tour_update(json!([{ "id": "t2", "view": "view:nope" }]), json!({})),
    );
    assert!(!view.ok);
    assert_match(
        view.errors()[0],
        &json!({ "path": "tours[0].stepsUpdate[0].view" }),
    );
}

#[test]
fn is_skipped_as_protected_when_the_user_edited_the_tour_s_steps_a_new_tour_sends_steps_whole() {
    let locked = two_steps(Some(json!({ "origin": "llm", "userFields": ["steps"] })));
    let r = apply_to(
        &locked,
        tour_update(json!([{ "id": "t2", "note": "### Mine now" }]), json!({})),
    );
    assert!(r.ok);
    assert!(r.changed.is_empty());
    assert_eq!(r.warnings().len(), 1);
    assert_match(
        r.warnings()[0],
        &json!({ "code": "protected", "path": "tours[0].stepsUpdate" }),
    );
    let created = apply(
        json!({ "tours": [{ "id": "tour:new", "title": "New", "stepsUpdate": [{ "id": "t1", "note": "x" }] }] }),
    );
    assert!(!created.ok);
    assert!(created.errors()[0]["message"]
        .as_str()
        .unwrap()
        .contains("send its steps whole"));
}

#[test]
fn applies_after_steps_when_both_are_sent_and_is_idempotent() {
    let patch = tour_update(
        json!([{ "id": "t1", "note": "### After" }]),
        json!({ "steps": [{ "id": "t1", "view": "view:dispatch", "focus": ["dispatch:1"] }] }),
    );
    let once = apply(patch.clone());
    assert!(once.ok);
    assert_eq!(
        first_tour(&once)["steps"],
        json!([{ "id": "t1", "view": "view:dispatch", "focus": ["dispatch:1"], "note": "### After" }])
    );
    let twice = apply_to(&once.ex, patch);
    assert!(twice.changed.is_empty());
}

#[test]
fn a_user_steps_update_marks_the_tour_s_steps_as_edited_by_the_user() {
    let r = apply_user(
        Some(&two_steps(None)),
        tour_update(json!([{ "id": "t2", "note": "### Mine" }]), json!({})),
    );
    assert!(r.ok);
    assert_eq!(first_tour(&r)["provenance"]["userFields"], json!(["steps"]));
}
