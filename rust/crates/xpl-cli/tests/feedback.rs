//! Port of `packages/cli/test/feedback.test.ts`.
//!
//! `xpl index` is not ported yet: [`build_index`] indexes with the TypeScript CLI.

mod common;

use std::sync::LazyLock;

use common::{
    build_index, clone_dir, edit_file, full_index, indexed_copy, is_match, make_temp_dir,
    read_json, write_file, xpl, xpl_json,
};
use serde_json::{json, Value};
use xpl_core::{artifact_identity, Explainer, FEEDBACK_SCHEMA};

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = indexed_copy("ts-jobrunner");
    assert_eq!(xpl(&demo, &["new", "demo"]).code, 0);
    demo
});

fn context(root: &str) -> Value {
    let explainer = read_json(root, ".explainer/demo.explainer.json");
    let explainer = Explainer(explainer.as_object().unwrap().clone());
    serde_json::to_value(artifact_identity(&explainer, &full_index(root))).unwrap()
}

/// `expect(actual).toMatchObject(expected)`: every key of `expected` is in `actual` with a matching value.
fn assert_matches(actual: &Value, expected: &Value) {
    match (actual, expected) {
        (Value::Object(actual_map), Value::Object(expected_map)) => {
            for (key, value) in expected_map {
                let Some(found) = actual_map.get(key) else {
                    panic!("no {key} in {actual}");
                };
                assert_matches(found, value);
            }
        }
        (Value::Array(actual_list), Value::Array(expected_list)) => {
            assert_eq!(actual_list.len(), expected_list.len(), "{actual}");
            for (found, value) in actual_list.iter().zip(expected_list) {
                assert_matches(found, value);
            }
        }
        _ => assert_eq!(actual, expected),
    }
}

#[test]
fn imports_inspects_exports_and_records_outcomes_by_id_while_reporting_outdated_snapshots() {
    let root = clone_dir(&DEMO);
    let scratch = make_temp_dir();
    let context = context(&root);
    let original = json!({
        "id": "offline-request",
        "elementId": "file:src/runner.ts",
        "kind": "correct",
        "at": "2026-10-04T12:00:00.000Z",
        "context": context,
        "range": { "file": "src/runner.ts", "fromLine": 4, "toLine": 8, "side": "head" },
        "outcome": {
            "revision": 0,
            "status": "pending",
            "reason": "Awaiting an explicit revision pass.",
            "at": "2026-10-04T12:00:00.000Z",
        },
    });
    let export_file = json!({ "schema": FEEDBACK_SCHEMA, "requests": [original] });
    let input = write_file(&scratch, "feedback.json", &export_file.to_string());
    let first = xpl_json(&root, &["feedback", "demo", "--import", &input]);
    assert_eq!(first.code, 0);
    assert_eq!(first.json["imported"], 1);
    let mut current = original.clone();
    current["contextStatus"] = json!("current");
    assert_matches(&first.json["requests"][0], &current);
    let again = xpl_json(&root, &["feedback", "demo", "--import", &input]);
    assert_eq!(again.json["imported"], 0);
    let outcomes = write_file(
        &scratch,
        "outcomes.json",
        &json!([{ "id": "offline-request", "context": context, "status": "unresolved", "reason": "Run failed; retry available." }])
            .to_string(),
    );
    let recorded = xpl(&root, &["feedback", "demo", "--outcomes", &outcomes]);
    assert_eq!(recorded.code, 0);
    assert!(recorded
        .out
        .contains("To act on the requests, start the code-explainer skill in your agent."));
    let retry = format!("{scratch}/retry.json");
    assert_eq!(
        xpl(&root, &["feedback", "demo", "--export", &retry]).code,
        0
    );
    let exported = read_json(&scratch, "retry.json")["requests"][0].clone();
    assert!(exported["outcome"]["at"].is_string());
    let mut expected = original.clone();
    expected["outcome"] = json!({
        "revision": 1,
        "status": "unresolved",
        "reason": "Run failed; retry available.",
        "at": exported["outcome"]["at"],
    });
    assert_matches(&exported, &expected);
    edit_file(&root, "src/runner.ts", |text| {
        format!("{text}\n// New source snapshot.\n")
    });
    assert_eq!(build_index(&root, &[]).code, 0);
    let changed = xpl_json(&root, &["feedback", "demo", "--import", &input]);
    assert_eq!(changed.code, 0);
    assert_eq!(changed.json["imported"], 0);
    assert_matches(
        &changed.json["requests"][0],
        &json!({
            "context": context,
            "contextStatus": "outdated",
            "outcome": { "status": "unresolved", "reason": "Run failed; retry available." },
        }),
    );
    assert!(is_match(
        changed.json["requests"][0]["contextReason"]
            .as_str()
            .unwrap(),
        "changed after the reader asked|stale"
    ));
}

#[test]
fn says_when_there_is_nothing_and_what_it_wrote() {
    let root = clone_dir(&DEMO);
    let empty = xpl(&root, &["feedback", "demo"]);
    assert_eq!(empty.out, "no reader requests for demo");
    let out = format!("{}/none.json", make_temp_dir());
    let exported = xpl(&root, &["feedback", "demo", "--export", &out]);
    assert_eq!(exported.out, format!("wrote {out} (0 requests)"));
}

#[test]
fn a_request_without_its_outcome_names_the_request_and_the_field() {
    let root = clone_dir(&DEMO);
    let request = json!({
        "id": "r2",
        "elementId": "file:src/runner.ts",
        "kind": "explain",
        "at": "2026-10-04T12:00:00.000Z",
        "context": null,
    });
    let input = write_file(
        &make_temp_dir(),
        "bad.json",
        &json!({ "schema": FEEDBACK_SCHEMA, "requests": [request] }).to_string(),
    );
    let rejected = xpl(&root, &["feedback", "demo", "--import", &input]);
    assert_eq!(rejected.code, 1);
    assert!(rejected
        .err
        .contains("request 1 (id r2): outcome must be an object {revision, status, reason, at}"));
}

#[test]
fn refuses_malformed_imports_without_replacing_existing_disk_feedback() {
    let root = clone_dir(&DEMO);
    let input = write_file(
        &make_temp_dir(),
        "bad.json",
        &json!({ "schema": FEEDBACK_SCHEMA, "requests": [{ "id": "broken" }] }).to_string(),
    );
    let rejected = xpl(&root, &["feedback", "demo", "--import", &input]);
    assert_eq!(rejected.code, 1);
    assert!(rejected.err.contains("kind must be"));
    assert_eq!(
        xpl_json(&root, &["feedback", "demo"]).json["requests"],
        json!([])
    );
}

#[test]
fn lists_each_request_with_the_readers_note_keeps_one_of_two_equal_saves_and_says_nothing_to_do_once_all_are_answered(
) {
    let root = clone_dir(&DEMO);
    let scratch = make_temp_dir();
    let context = context(&root);
    let at = "2026-10-04T12:00:00.000Z";
    let question = |id: &str, note: &str| {
        json!({
            "id": id,
            "elementId": "file:src/worker.ts",
            "kind": "explain",
            "note": note,
            "at": at,
            "context": context,
            "outcome": { "revision": 0, "status": "pending", "reason": "Awaiting an explicit revision pass.", "at": at },
        })
    };
    let asked = "Does a timeout count as a failed attempt?";
    let input = write_file(
        &scratch,
        "feedback.json",
        &json!({
            "schema": FEEDBACK_SCHEMA,
            // q3 asks another question about the same element: it is not a duplicate of q1
            "requests": [question("q1", asked), question("q2", asked), question("q3", "Who retries it?")],
        })
        .to_string(),
    );
    let imported = xpl(&root, &["feedback", "demo", "--import", &input]);
    assert_eq!(imported.code, 0);
    assert_eq!(
        imported.out.split('\n').collect::<Vec<_>>(),
        [
            "imported 2 requests; 2 are stored for demo",
            "q1  pending  question file:src/worker.ts",
            "  \"Does a timeout count as a failed attempt?\"",
            "q3  pending  question file:src/worker.ts",
            "  \"Who retries it?\"",
            "To act on the requests, start the code-explainer skill in your agent. Saving feedback starts nothing.",
        ]
    );
    let outcomes = write_file(
        &scratch,
        "outcomes.json",
        &json!([
            { "id": "q1", "context": context, "status": "addressed", "reason": "Step 4 answers it." },
            { "id": "q3", "context": context, "status": "addressed", "reason": "Step 5 answers it." },
        ])
        .to_string(),
    );
    assert_eq!(
        xpl(&root, &["feedback", "demo", "--outcomes", &outcomes]).code,
        0
    );
    // the guide changes when the author answers: an answered request has no context left to reconcile
    edit_file(&root, ".explainer/demo.explainer.json", |text| {
        text.replacen("\"title\": \"", "\"title\": \"Changed ", 1)
    });
    let listed = xpl(&root, &["feedback", "demo"]);
    assert_eq!(
        listed.out.split('\n').collect::<Vec<_>>(),
        [
            "q1  addressed  question file:src/worker.ts",
            "  \"Does a timeout count as a failed attempt?\"",
            "  Step 4 answers it.",
            "q3  addressed  question file:src/worker.ts",
            "  \"Who retries it?\"",
            "  Step 5 answers it.",
        ]
    );
    // the same question asked again after the author answered it is a new request
    let again = write_file(
        &scratch,
        "again.json",
        &json!({ "schema": FEEDBACK_SCHEMA, "requests": [question("q4", asked)] }).to_string(),
    );
    let reasked = xpl_json(&root, &["feedback", "demo", "--import", &again]);
    assert_eq!(reasked.json["imported"], 1);
    let ids: Vec<&Value> = reasked.json["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["id"])
        .collect();
    assert_eq!(ids, [&json!("q1"), &json!("q3"), &json!("q4")]);
}
