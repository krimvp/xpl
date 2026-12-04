//! Port of `packages/cli/test/requests.test.ts`.

mod common;

use std::fs;
use std::path::Path;

use common::make_temp_dir;
use serde_json::{json, Value};
use xpl_cli::requests::{import_requests, read_requests, record_outcomes, RequestOutcomeUpdate};
use xpl_core::{parse_feedback_request, ArtifactIdentity, FeedbackRequest, FeedbackStatus};

fn context() -> ArtifactIdentity {
    ArtifactIdentity {
        explainer_hash: "explanation-1".to_string(),
        source_hash: "source-1".to_string(),
    }
}

fn request_value(id: &str) -> Value {
    json!({
        "id": id,
        "elementId": "file:src/runner.ts",
        "kind": "correct",
        "note": "It retries twice.",
        "at": "2026-10-04T12:00:00.000Z",
        "explainer": "demo",
        "context": { "explainerHash": "explanation-1", "sourceHash": "source-1" },
        "range": { "file": "src/runner.ts", "fromLine": 4, "toLine": 8, "side": "head" },
        "outcome": {
            "revision": 0,
            "status": "pending",
            "reason": "Awaiting an explicit revision pass.",
            "at": "2026-10-04T12:00:00.000Z",
        },
    })
}

fn request(id: &str) -> FeedbackRequest {
    parse_feedback_request(&request_value(id)).expect("a valid request")
}

fn update(id: &str, status: FeedbackStatus, reason: &str) -> RequestOutcomeUpdate {
    RequestOutcomeUpdate {
        id: id.to_string(),
        context: Some(context()),
        status,
        reason: reason.to_string(),
        expected_revision: None,
    }
}

fn values(requests: &[FeedbackRequest]) -> Vec<Value> {
    requests
        .iter()
        .map(|r| serde_json::to_value(r).unwrap())
        .collect()
}

/// `{ ...original, outcome: { revision, status, reason, at: expect.any(String) } }`
fn with_outcome(id: &str, revision: i64, status: &str, reason: &str, saved: &Value) -> Value {
    let at = &saved["outcome"]["at"];
    assert!(at.is_string(), "outcome.at is a string: {saved}");
    let mut expected = request_value(id);
    expected["outcome"] =
        json!({ "revision": revision, "status": status, "reason": reason, "at": at });
    expected
}

#[test]
fn deduplicates_imports_without_overwriting_a_recorded_outcome_or_original_context() {
    let root = make_temp_dir();
    let original = request("request-a");
    import_requests(&root, std::slice::from_ref(&original), false).unwrap();
    record_outcomes(
        &root,
        &[update(
            &original.id,
            FeedbackStatus::Unresolved,
            "Needs a runtime trace.",
        )],
        None,
    )
    .unwrap();
    import_requests(&root, std::slice::from_ref(&original), false).unwrap();
    let saved = values(&read_requests(&root).requests);
    assert_eq!(
        saved,
        vec![with_outcome(
            "request-a",
            1,
            "unresolved",
            "Needs a runtime trace.",
            &saved[0]
        )]
    );
}

#[test]
fn merges_selected_outcomes_against_concurrent_appends_and_leaves_unselected_requests_intact() {
    let root = make_temp_dir();
    let selected = request("selected");
    let unselected = request("unselected");
    import_requests(&root, &[selected.clone(), unselected.clone()], false).unwrap();
    std::thread::scope(|scope| {
        let mut jobs = vec![scope.spawn(|| {
            record_outcomes(
                &root,
                &[update(
                    &selected.id,
                    FeedbackStatus::Addressed,
                    "Corrected the retry count.",
                )],
                None,
            )
            .map(|_| ())
        })];
        for i in 0..8 {
            let root = &root;
            jobs.push(scope.spawn(move || {
                import_requests(root, &[request(&format!("new-{i}"))], false).map(|_| ())
            }));
        }
        for job in jobs {
            job.join().unwrap().unwrap();
        }
    });
    let saved = read_requests(&root).requests;
    let outcome = &saved.iter().find(|r| r.id == "selected").unwrap().outcome;
    assert_eq!(outcome.status, FeedbackStatus::Addressed);
    assert_eq!(outcome.reason, "Corrected the retry count.");
    assert_eq!(
        saved.iter().find(|r| r.id == "unselected"),
        Some(&unselected)
    );
    let mut fresh: Vec<&str> = saved
        .iter()
        .filter(|r| r.id.starts_with("new-"))
        .map(|r| r.id.as_str())
        .collect();
    fresh.sort();
    assert_eq!(
        fresh,
        ["new-0", "new-1", "new-2", "new-3", "new-4", "new-5", "new-6", "new-7"]
    );
}

#[test]
fn rejects_conflicting_ids_and_failed_selected_batches_without_writing_partial_outcomes() {
    let root = make_temp_dir();
    let original = request("a");
    import_requests(&root, std::slice::from_ref(&original), false).unwrap();
    let mut conflicting = request_value("a");
    conflicting["context"]["sourceHash"] = json!("changed");
    let error = import_requests(
        &root,
        &[parse_feedback_request(&conflicting).unwrap()],
        false,
    )
    .unwrap_err();
    assert!(error.to_string().contains("conflicts"), "{error}");
    let error = record_outcomes(
        &root,
        &[
            update("a", FeedbackStatus::Addressed, "Done."),
            update("missing", FeedbackStatus::Rejected, "Declined."),
        ],
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("unknown request"), "{error}");
    assert_eq!(read_requests(&root).requests, vec![original]);
}

/// TypeScript makes `fs.promises.rename` fail once with a spy. Rust has no such spy: the failure comes from the
/// hook that runs at the same point, after the real lock, read and merge and just before the store is published.
#[test]
fn keeps_ids_ranges_and_reasons_after_a_filesystem_write_failure_and_retry() {
    let root = make_temp_dir();
    let original = request("retry");
    import_requests(&root, std::slice::from_ref(&original), false).unwrap();
    let directory = Path::new(&root).join(".explainer");
    let path = directory.join("requests.json");
    let before = fs::read(&path).unwrap();
    let mut calls = 0;
    let mut publish = || {
        calls += 1;
        assert!(directory.join("requests.json.lock").exists());
        Err(xpl_cli::errors::CliError::other("Publication failed"))
    };
    let error = record_outcomes(
        &root,
        &[update("retry", FeedbackStatus::Unresolved, "Run failed.")],
        Some(&mut publish),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Publication failed"), "{error}");
    assert_eq!(calls, 1);
    assert_eq!(fs::read(&path).unwrap(), before);
    let names: Vec<String> = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["requests.json"]);
    record_outcomes(
        &root,
        &[update(
            "retry",
            FeedbackStatus::Unresolved,
            "Run failed; retry available.",
        )],
        None,
    )
    .unwrap();
    let saved = values(&read_requests(&root).requests);
    assert_eq!(
        saved,
        vec![with_outcome(
            "retry",
            1,
            "unresolved",
            "Run failed; retry available.",
            &saved[0]
        )]
    );
}
