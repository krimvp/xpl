//! Port of `packages/core/test/feedback.test.ts` and `packages/core/test/answers.test.ts` (both exercise
//! feedback.ts), then every function of feedback.rs compared with TypeScript
//! (`tests/golden/feedback.cases.json`).
//!
//! A test of TypeScript's `it.each` is one test here, with its rows in a loop.

mod common;

use common::assert_same_json;
use serde::Serialize;
use serde_json::{json, Value};
use xpl_core::{
    duplicate_request, feedback_context_reason, hash_text, merge_feedback_requests,
    parse_answer_sources, parse_feedback_file, parse_feedback_request, same_feedback_content,
    same_feedback_context, validate_feedback_answer, ArtifactIdentity, Error, FeedbackAnswer,
    FeedbackOutcome, FeedbackRequest, FeedbackSide, FeedbackStatus, RecordedAnswerSource,
    FEEDBACK_NOT_RECORDED, FEEDBACK_SCHEMA,
};

/// `{ ...value, ...change }`.
fn with(value: &impl Serialize, change: Value) -> Value {
    let mut value = serde_json::to_value(value).expect("JSON");
    for (key, part) in change.as_object().expect("an object") {
        value[key] = part.clone();
    }
    value
}

// ─── feedback.test.ts ───────────────────────────────────────────────────────────────────────────

fn offline_request() -> Value {
    json!({
        "id": "offline-1",
        "elementId": "file:src/a.ts",
        "kind": "explain",
        "at": "2026-10-04T12:00:00.000Z",
        "context": { "explainerHash": "explanation-1", "sourceHash": "source-1" },
        "range": { "file": "src/a.ts", "fromLine": 1, "toLine": 5, "side": "head" },
        "outcome": {
            "status": "pending",
            "reason": "Awaiting a revision pass.",
            "at": "2026-10-04T12:00:00.000Z",
        },
    })
}

#[test]
fn rejects_malformed_imported_request_before_storage() {
    let request = offline_request();
    let range = |change: Value| json!({ "range": with(&request["range"], change) });
    let outcome = |change: Value| json!({ "outcome": with(&request["outcome"], change) });
    let rows = [
        (range(json!({ "file": "../outside.ts" })), "repository-relative"),
        (range(json!({ "fromLine": 6 })), "inclusive line numbers"),
        (outcome(json!({ "reason": "" })), "reason must be"),
        (
            outcome(json!({ "status": "approved" })),
            "unknown feedback status \"approved\" (expected pending, addressed, unresolved, rejected or outdated)",
        ),
        (outcome(json!({ "revision": -1 })), "revision must be"),
        (outcome(json!({ "revision": 1.5 })), "revision must be"),
        // Number.MAX_SAFE_INTEGER + 1
        (outcome(json!({ "revision": 9_007_199_254_740_992_u64 })), "revision must be"),
        (json!({ "context": null }), "unbound legacy feedback must be outdated"),
        (
            json!({ "kind": "generate" }),
            "unknown feedback kind \"generate\" (expected correct, explain or expand)",
        ),
    ];
    for (change, error) in rows {
        let file =
            json!({ "schema": FEEDBACK_SCHEMA, "requests": [with(&request, change.clone())] });
        let message = parse_feedback_file(&file)
            .expect_err("a malformed request")
            .message;
        assert!(message.contains(error), "{change}: {message}");
    }
}

#[test]
fn preserves_explicit_outcome_revisions_and_reads_unversioned_v1_records() {
    let request = offline_request();
    // no revision at all, then 3
    for (revision, expected) in [(None, 0), (Some(3), 3)] {
        let mut given = request.clone();
        if let Some(revision) = revision {
            given["outcome"]["revision"] = json!(revision);
        }
        let file = parse_feedback_file(&json!({ "schema": FEEDBACK_SCHEMA, "requests": [given] }))
            .expect("a valid file");
        assert_eq!(
            file.requests[0].outcome,
            FeedbackOutcome {
                revision: expected,
                status: FeedbackStatus::Pending,
                reason: "Awaiting a revision pass.".to_string(),
                at: "2026-10-04T12:00:00.000Z".to_string(),
            }
        );
    }
}

// ─── answers.test.ts ────────────────────────────────────────────────────────────────────────────

const AT: &str = "2026-10-05T12:00:00.000Z";

fn question() -> FeedbackRequest {
    parse_feedback_request(&json!({
        "id": "question-1",
        "elementId": "file:src/a.ts",
        "kind": "explain",
        "note": "What changed?",
        "at": AT,
        "context": { "explainerHash": "guide-1", "sourceHash": "source-1" },
        "outcome": { "status": "pending", "revision": 0, "reason": "Awaiting an explicit pass.", "at": AT },
    }))
    .expect("a valid request")
}

fn sources() -> Vec<RecordedAnswerSource> {
    let source = |side: FeedbackSide, text: &str| RecordedAnswerSource {
        file: "src/a.ts".to_string(),
        side,
        text: text.to_string(),
        hash: hash_text(text),
    };
    vec![
        source(FeedbackSide::Head, "new();\n"),
        source(FeedbackSide::Base, "old();\n"),
    ]
}

fn output() -> Value {
    json!({
        "text": "The call changed.",
        "references": [
            { "file": "src/a.ts", "side": "base", "fromLine": 1, "toLine": 1, "quote": "old();" },
            { "file": "src/a.ts", "side": "head", "fromLine": 1, "toLine": 1, "quote": "new();" },
        ],
    })
}

/// `validateFeedbackAnswer(output, request, sources, "job-1", at)`.
fn validate(output: &Value, request: &FeedbackRequest) -> Result<FeedbackAnswer, Error> {
    validate_feedback_answer(
        output,
        &request.id,
        request.context.as_ref(),
        &sources(),
        "job-1",
        AT,
    )
}

#[test]
fn ports_exact_head_base_evidence_and_unions_answer_history_independently_of_outcomes() {
    let request = question();
    let answer = validate(&output(), &request).expect("a valid answer");
    let answered = parse_feedback_request(&with(&request, json!({ "answers": [answer] })))
        .expect("a request with its answer");
    let imported =
        parse_feedback_file(&json!({ "schema": FEEDBACK_SCHEMA, "requests": [answered] }))
            .expect("a valid file")
            .requests;
    let newer = parse_feedback_request(&with(
        &request,
        json!({
            "outcome": with(
                &request.outcome,
                json!({ "revision": 1, "status": "unresolved", "reason": "Needs a guide revision." }),
            ),
        }),
    ))
    .expect("a newer outcome");
    let mut all = vec![newer.clone()];
    all.extend(imported);
    all.extend([answered, request.clone()]);
    let merged = merge_feedback_requests(&all).expect("no conflict");
    assert_eq!(
        merged,
        [FeedbackRequest {
            answers: Some(vec![answer.clone()]),
            ..newer
        }]
    );
    assert_eq!(
        serde_json::to_value(&answer.references).unwrap(),
        output()["references"]
    );
    assert_eq!(Some(&answer.context), request.context.as_ref());
    assert_eq!(answer.sources, sources());
}

#[test]
fn refuses_invalid_model_evidence() {
    let request = question();
    let first = output()["references"][0].clone();
    let rows = [
        (
            json!({ "references": [with(&first, json!({ "quote": "new();" }))] }),
            "quote does not match",
        ),
        (
            json!({ "references": [with(&first, json!({ "toLine": 3 }))] }),
            "outside recorded",
        ),
        (
            json!({ "references": [with(&first, json!({ "file": "src/missing.ts" }))] }),
            "no recorded source",
        ),
        (
            json!({ "references": [with(&first, json!({ "file": "../a.ts" }))] }),
            "repository-relative",
        ),
        (json!({ "references": [] }), "requires 1 to 100"),
        (json!({ "patch": {} }), "only text and references"),
    ];
    for (change, error) in rows {
        let message = validate(&with(&output(), change.clone()), &request)
            .expect_err("invalid evidence")
            .message;
        assert!(message.contains(error), "{change}: {message}");
    }
}

#[test]
fn rejects_corrupted_portable_evidence_mismatched_context_and_conflicting_answer_identities() {
    let request = question();
    let answer = validate(&output(), &request).expect("a valid answer");
    let refused = |answer: Value| {
        parse_feedback_request(&with(&request, json!({ "answers": [answer] })))
            .expect_err("a corrupted answer")
            .message
    };
    let forged = json!([
        with(&sources()[0], json!({ "text": "forged();" })),
        sources()[1]
    ]);
    assert!(
        refused(with(&answer, json!({ "sources": forged }))).contains("source hash does not match")
    );
    let other = with(&answer.context, json!({ "sourceHash": "other" }));
    assert!(
        refused(with(&answer, json!({ "context": other }))).contains("original request context")
    );
    let conflict = merge_feedback_requests(&[
        FeedbackRequest {
            answers: Some(vec![answer.clone()]),
            ..request.clone()
        },
        FeedbackRequest {
            answers: Some(vec![FeedbackAnswer {
                text: "Changed answer".to_string(),
                ..answer
            }]),
            ..request
        },
    ]);
    assert!(conflict
        .unwrap_err()
        .message
        .contains("answer ID job-1 conflicts"));
}

#[test]
fn refuses_reusing_one_portable_answer_id_for_another_request() {
    let request = question();
    let answer = validate(&output(), &request).expect("a valid answer");
    let other = FeedbackRequest {
        id: "question-2".to_string(),
        ..request.clone()
    };
    let reused = merge_feedback_requests(&[
        FeedbackRequest {
            answers: Some(vec![answer.clone()]),
            ..request
        },
        FeedbackRequest {
            answers: Some(vec![FeedbackAnswer {
                request_id: other.id.clone(),
                ..answer
            }]),
            ..other
        },
    ]);
    assert!(reused
        .unwrap_err()
        .message
        .contains("answer ID job-1 belongs to another request"));
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// `{ "ok": result }` or `{ "error": message }`, as the TypeScript recorder writes what a call did.
fn tried<T: Serialize>(result: Result<T, Error>) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.message }),
    }
}

fn typed<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{e}: {value}"))
}

/// The start of a long case, to name it in a failure.
fn short(value: &Value) -> String {
    value.to_string().chars().take(300).collect()
}

#[test]
fn requests_parse_as_typescript_parses_them_with_the_same_first_error() {
    let cases = common::feedback_cases("requests");
    assert!(cases.len() >= 180);
    for case in &cases {
        assert_same_json(
            &tried(parse_feedback_request(&case[0])),
            &case[1],
            &short(&case[0]),
        );
    }
}

/// `Number.isFinite(Date.parse(at))` is V8's: 30 February and `24:00:00` are times, month 13 is not.
#[test]
fn a_time_is_a_timestamp_where_v8_parses_it() {
    let base = common::feedback_cases("requests")[0][0].clone();
    let cases = common::feedback_cases("times");
    for case in &cases {
        let given = with(&base, json!({ "at": case[0] }));
        let at = parse_feedback_request(&given).map(|request| request.at);
        assert_same_json(&tried(at), &case[1], &case[0].to_string());
    }
    let valid = cases
        .iter()
        .filter(|case| case[1].get("ok").is_some())
        .count();
    assert!(
        valid >= 30 && cases.len() - valid >= 40,
        "{valid} of {}",
        cases.len()
    );
}

#[test]
fn files_parse_as_typescript_parses_them() {
    for case in common::feedback_cases("files") {
        assert_same_json(
            &tried(parse_feedback_file(&case[0])),
            &case[1],
            &short(&case[0]),
        );
    }
}

#[test]
fn answer_sources_parse_as_typescript_parses_them() {
    for case in common::feedback_cases("sources") {
        assert_same_json(
            &tried(parse_answer_sources(&case[0])),
            &case[1],
            &short(&case[0]),
        );
    }
}

#[test]
fn answers_are_validated_as_typescript_validates_them() {
    let cases = common::feedback_cases("answers");
    assert!(cases.len() >= 38);
    for case in &cases {
        let context: Option<ArtifactIdentity> = typed(&case[2]);
        let recorded: Vec<RecordedAnswerSource> = typed(&case[3]);
        let answer = validate_feedback_answer(
            &case[0],
            case[1].as_str().expect("a request id"),
            context.as_ref(),
            &recorded,
            case[4].as_str().expect("an answer id"),
            case[5].as_str().expect("a time"),
        );
        assert_same_json(&tried(answer), &case[6], &short(&case[0]));
    }
}

#[test]
fn requests_merge_as_typescript_merges_them() {
    for case in common::feedback_cases("merges") {
        let requests: Vec<FeedbackRequest> = typed(&case[0]);
        // TypeScript puts `answers` last when it adds them to a request that had none; a typed request
        // writes its keys in one order, so the values are compared and not their text
        assert_eq!(
            tried(merge_feedback_requests(&requests)),
            case[1],
            "{}",
            short(&case[0])
        );
    }
}

#[test]
fn content_contexts_duplicates_and_reasons_are_the_ones_typescript_finds() {
    for case in common::feedback_cases("sameContent") {
        let (a, b): (FeedbackRequest, FeedbackRequest) = (typed(&case[0]), typed(&case[1]));
        assert_eq!(same_feedback_content(&a, &b), case[2], "{} {}", a.id, b.id);
        assert_eq!(same_feedback_content(&b, &a), case[2], "{} {}", b.id, a.id);
    }
    for case in common::feedback_cases("sameContext") {
        let (a, b): (Option<ArtifactIdentity>, Option<ArtifactIdentity>) =
            (typed(&case[0]), typed(&case[1]));
        assert_eq!(
            same_feedback_context(a.as_ref(), b.as_ref()),
            case[2],
            "{case}"
        );
    }
    let mut found = 0;
    for case in common::feedback_cases("duplicates") {
        let requests: Vec<FeedbackRequest> = typed(&case[0]);
        let request: FeedbackRequest = typed(&case[1]);
        let duplicate = duplicate_request(&requests, &request).map(|found| found.id.as_str());
        assert_eq!(json!(duplicate), case[2], "{}", case[1]);
        found += usize::from(duplicate.is_some());
    }
    assert!(found >= 3, "{found} duplicates");
    for case in common::feedback_cases("contextReasons") {
        let request: FeedbackRequest = typed(&case[0]);
        let current: ArtifactIdentity = typed(&case[1]);
        assert_eq!(
            json!(feedback_context_reason(&request, &current)),
            case[2],
            "{case}"
        );
    }
    assert_eq!(
        json!([[FEEDBACK_SCHEMA, FEEDBACK_NOT_RECORDED]]),
        Value::Array(common::feedback_cases("constants"))
    );
}
