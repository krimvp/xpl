//! Port of `packages/cli/test/answers.test.ts`: answer jobs (`open_jobs` with an answer runner), the request
//! store they publish to, and the answer routes of the view server.
//!
//! A TypeScript runner is an async function the test resolves later; here it runs on the job worker's thread and
//! blocks on a [`Deferred`] the test resolves.

mod common;
mod service_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use common::{
    apply_stdin, clone_dir, git, make_temp_dir, read_file, read_json, write_file, xpl,
    STUB_VIEWER_HTML,
};
use serde_json::{json, Value};
use service_common::{
    append, body, demo_with_patch, error_of, eventually, get, identity, map, post, quiet_ctx,
    spread, uuid, write_instance, Deferred,
};
use xpl_cli::context::{AbortSignal, Ctx};
use xpl_cli::errors::CliResult;
use xpl_cli::jobs::{open_jobs, JobRunner, Progress, RepositoryJobs, Started};
use xpl_cli::requests::{import_requests, read_requests};
use xpl_cli::server::{start_view_server, ServiceControl, ViewServer, ViewServerOptions};
use xpl_core::feedback::{parse_feedback_file, validate_feedback_answer, RecordedAnswerSource};
use xpl_core::util::JsonMap;
use xpl_core::FeedbackRequest;

static DEMO: LazyLock<String> = LazyLock::new(demo_with_patch);

struct Setup {
    root: String,
    ctx: Ctx,
    request: FeedbackRequest,
    instance_id: String,
}

fn setup() -> Setup {
    let root = clone_dir(&DEMO);
    let ctx = quiet_ctx(&root, Default::default());
    let request = append(
        &root,
        json!({
            "id": "question-original",
            "elementId": "file:src/queue.ts",
            "kind": "explain",
            "note": "How is a job queued?",
            "explainer": "demo",
            "context": identity(&ctx, "demo"),
            "range": { "file": "src/queue.ts", "side": "head", "fromLine": 1, "toLine": 2 },
        }),
    );
    let instance_id = uuid();
    write_instance(&root, &instance_id);
    Setup {
        root,
        ctx,
        request,
        instance_id,
    }
}

fn runner(
    run: impl Fn(&JsonMap, &AbortSignal, Progress<'_>, Started<'_>) -> CliResult<Value>
        + Send
        + Sync
        + 'static,
) -> Option<JobRunner> {
    Some(Arc::new(run))
}

fn submission(id: &str, request: &str) -> JsonMap {
    map(json!({ "id": id, "requestId": request }))
}

/// The answer runner's output: a quote of lines 1-2 of the frozen head of src/queue.ts.
fn evidence(job: &JsonMap) -> Value {
    let source = job["input"]["sources"]
        .as_array()
        .and_then(|sources| {
            sources
                .iter()
                .find(|s| s["file"] == "src/queue.ts" && s["side"] == "head")
        })
        .expect("the source");
    let text = source["text"].as_str().expect("a text");
    let range = xpl_core::Range {
        start_line: 1,
        start_col: None,
        end_line: 2,
        end_col: None,
    };
    json!({
        "text": "Queue holds jobs.",
        "references": [{
            "file": source["file"],
            "side": source["side"],
            "fromLine": 1,
            "toLine": 2,
            "quote": xpl_core::text::slice_lines(text, &range),
        }],
    })
}

/// `count` answers to `request`, ids `<prefix>-<i>`.
fn history(root: &str, request: &FeedbackRequest, count: usize, prefix: &str) -> Vec<Value> {
    let text = read_file(root, "src/queue.ts");
    let answer = validate_feedback_answer(
        &json!({
            "text": "Queue holds jobs.",
            "references": [{
                "file": "src/queue.ts",
                "side": "head",
                "fromLine": 1,
                "toLine": 1,
                "quote": "export interface Job {",
            }],
        }),
        &request.id,
        request.context.as_ref(),
        &[RecordedAnswerSource {
            file: "src/queue.ts".to_string(),
            side: xpl_core::feedback::FeedbackSide::Head,
            hash: xpl_core::text::hash_text(&text).to_string(),
            text,
        }],
        prefix,
        "2026-10-05T00:00:00.000Z",
    )
    .expect("an answer");
    let answer = serde_json::to_value(answer).expect("JSON");
    (0..count)
        .map(|i| {
            let mut copy = answer.clone();
            copy["id"] = json!(format!("{prefix}-{i}"));
            copy
        })
        .collect()
}

fn request_of(value: Value) -> FeedbackRequest {
    serde_json::from_value(value).expect("a request")
}

fn import(root: &str, requests: Vec<Value>) -> CliResult<()> {
    let requests: Vec<FeedbackRequest> = requests.into_iter().map(request_of).collect();
    import_requests(root, &requests, false).map(|_| ())
}

fn state(jobs: &RepositoryJobs, id: &str) -> Value {
    jobs.get_answer("demo", id).expect("the job")["state"].clone()
}

fn answer_ids(request: Option<&FeedbackRequest>) -> Option<Vec<String>> {
    request
        .and_then(|r| r.answers.as_ref())
        .map(|answers| answers.iter().map(|a| a.id.clone()).collect())
}

fn serve(
    ctx: &Ctx,
    root: &str,
    instance_id: &str,
    token: &str,
    jobs: &Arc<RepositoryJobs>,
) -> ViewServer {
    start_view_server(ViewServerOptions {
        env: ctx.clone(),
        explainer_path: format!("{root}/.explainer/demo.explainer.json"),
        host: "127.0.0.1".to_string(),
        port: 0,
        viewer_html: Arc::new(|| Ok(STUB_VIEWER_HTML.to_string())),
        control: Some(ServiceControl {
            root: root.to_string(),
            instance_id: instance_id.to_string(),
            token: token.to_string(),
            backend: "none".to_string(),
            jobs: Some(jobs.clone()),
            watch: None,
            stop: Arc::new(|| {}),
        }),
        live: None,
    })
    .expect("a server")
}

#[test]
fn concurrent_submissions_share_one_answer_job_per_non_uuid_request_including_after_restart() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(move |job, _, _, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(evidence(job))
        }),
    )
    .expect("jobs");
    let submitted: Vec<JsonMap> = (0..2)
        .map(|_| {
            let (jobs, id) = (jobs.clone(), request.id.clone());
            std::thread::spawn(move || jobs.submit_answer("demo", &submission(&uuid(), &id)))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|handle| handle.join().expect("a submission").expect("a job"))
        .collect();
    assert_eq!(submitted[1]["id"], submitted[0]["id"]);
    let id = submitted[0]["id"].as_str().expect("an id").to_string();
    eventually(|| state(&jobs, &id), json!("completed"));
    let listed: Vec<Value> = jobs
        .list_answers("demo")
        .expect("answers")
        .iter()
        .map(|job| job["id"].clone())
        .collect();
    assert_eq!(listed, [json!(id)]);
    assert_eq!(
        answer_ids(read_requests(&root).requests.first()),
        Some(vec![id.clone()])
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    jobs.close().expect("closed");
    let restarted = open_jobs(&ctx, &instance_id, None, None).expect("jobs");
    let repeated = restarted
        .submit_answer("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    assert_eq!(
        [repeated["id"].clone(), repeated["state"].clone()],
        [json!(id), json!("completed")]
    );
    restarted.close().expect("closed");
}

#[test]
fn rejects_an_overflowing_history_import_without_changing_the_readable_store() {
    let Setup { root, request, .. } = setup();
    let first = spread(
        &request,
        json!({ "answers": history(&root, &request, 600, "first") }),
    );
    import(&root, vec![first]).expect("imported");
    let count = |root: &str| {
        read_requests(root).requests[0]
            .answers
            .as_ref()
            .map(Vec::len)
    };
    assert_eq!(count(&root), Some(600));
    let before = read_file(&root, ".explainer/requests.json");
    let second = spread(
        &request,
        json!({ "answers": history(&root, &request, 600, "second") }),
    );
    assert!(error_of(import(&root, vec![second]))
        .contains("answers must be an array of at most 1000 entries"));
    assert_eq!(read_file(&root, ".explainer/requests.json"), before);
    assert_eq!(read_requests(&root).error, None);
    assert_eq!(count(&root), Some(600));
}

fn rejects_answer_completion_without_publishing_history_or_a_result_receipt(conflict: &str) {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let id = uuid();
    let mut request_id = request.id.clone();
    if conflict == "overflow" {
        let saved = spread(
            &request,
            json!({ "answers": history(&root, &request, 1000, "saved") }),
        );
        import(&root, vec![saved]).expect("imported");
    } else {
        let mut answer = history(&root, &request, 1, "saved").remove(0);
        answer["id"] = json!(id);
        request_id = "question-second".to_string();
        import(
            &root,
            vec![
                spread(&request, json!({ "answers": [answer] })),
                spread(&request, json!({ "id": request_id })),
            ],
        )
        .expect("imported");
    }
    let before = read_file(&root, ".explainer/requests.json");
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(|job, _, _, _| Ok(evidence(job))),
    )
    .expect("jobs");
    jobs.submit_answer("demo", &submission(&id, &request_id))
        .expect("a job");
    // Read the durable lifecycle directly: history reconciliation must not mask a bad receipt.
    eventually(
        || read_json(&root, ".explainer/service/jobs.json")["jobs"][0]["state"].clone(),
        json!("failed"),
    );
    let failed = jobs.get_answer("demo", &id).expect("the job");
    assert_eq!(
        failed["error"],
        if conflict == "overflow" {
            "answers must be an array of at most 1000 entries".to_string()
        } else {
            format!("answer ID {id} belongs to another request")
        }
        .as_str()
    );
    assert_eq!(failed["result"], Value::Null);
    assert_eq!(read_file(&root, ".explainer/requests.json"), before);
    assert_eq!(read_requests(&root).error, None);
    jobs.close().expect("closed");
}

#[test]
fn rejects_answer_completion_on_overflow_without_publishing_history_or_a_result_receipt() {
    rejects_answer_completion_without_publishing_history_or_a_result_receipt("overflow");
}

#[test]
fn rejects_answer_completion_on_cross_request_id_collision_without_publishing_history_or_a_result_receipt(
) {
    rejects_answer_completion_without_publishing_history_or_a_result_receipt(
        "cross-request ID collision",
    );
}

fn answers_frozen_context_after_a_mid_run_change(changed: &str) {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let finish = Deferred::<()>::new();
    let entered = Deferred::<()>::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let jobs = {
        let (finish, entered, calls) = (finish.clone(), entered.clone(), calls.clone());
        open_jobs(
            &ctx,
            &instance_id,
            None,
            runner(move |job, _, progress, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                progress("Reading frozen source")?;
                entered.resolve(());
                finish.wait();
                Ok(evidence(job))
            }),
        )
        .expect("jobs")
    };
    let mut before = read_file(&root, ".explainer/demo.explainer.json");
    let id = uuid();
    jobs.submit_answer("demo", &submission(&id, &request.id))
        .expect("a job");
    entered.wait();
    assert_eq!(
        jobs.submit_answer("demo", &submission(&id, &request.id))
            .expect("a job")["id"],
        id.as_str()
    );
    if changed == "source" {
        let text = read_file(&root, "src/queue.ts");
        write_file(
            &root,
            "src/queue.ts",
            &format!("// changed while answering\n{text}"),
        );
    } else {
        let applied = apply_stdin(
            &root,
            &json!({ "nodes": [{ "id": "file:src/queue.ts", "summary": "Author changed this queue explanation." }] }),
            &["--actor", "user"],
        );
        assert_eq!(applied.code, 0);
        before = read_file(&root, ".explainer/demo.explainer.json");
    }
    finish.resolve(());
    eventually(|| state(&jobs, &id), json!("completed"));
    let completed = jobs.get_answer("demo", &id).expect("the job");
    assert!(completed["contextReason"]
        .as_str()
        .is_some_and(|reason| reason.contains(if changed == "source" {
            "does not match"
        } else {
            "changed after the reader asked"
        })));
    assert_eq!(
        completed["result"]["context"],
        serde_json::to_value(&request.context).expect("JSON")
    );
    assert_eq!(
        completed["result"]["references"][0]["quote"],
        "export interface Job {\n  id: string;"
    );
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), before);
    assert_eq!(read_requests(&root).requests[0].outcome, request.outcome);
    let saved = read_requests(&root).requests[0].clone();
    assert_eq!(answer_ids(Some(&saved)), Some(vec![id.clone()]));
    let portable = parse_feedback_file(&json!({
        "schema": xpl_core::feedback::FEEDBACK_SCHEMA,
        "requests": [saved],
    }))
    .expect("a feedback file");
    import_requests(&root, &portable.requests, false).expect("imported");
    import_requests(&root, std::slice::from_ref(&request), false).expect("imported");
    assert_eq!(read_requests(&root).requests[0].answers, saved.answers);
    jobs.close().expect("closed");
    let restored = open_jobs(&ctx, &instance_id, None, None).expect("jobs");
    assert_eq!(
        restored.get_answer("demo", &id).expect("the job")["result"],
        completed["result"]
    );
    assert_eq!(
        restored
            .submit_answer("demo", &submission(&id, &request.id))
            .expect("a job")["state"],
        "completed"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    restored.close().expect("closed");
}

#[test]
fn answers_frozen_context_after_a_mid_run_source_change_and_ports_history_without_editing_guide_outcomes(
) {
    answers_frozen_context_after_a_mid_run_change("source");
}

#[test]
fn answers_frozen_context_after_a_mid_run_guide_change_and_ports_history_without_editing_guide_outcomes(
) {
    answers_frozen_context_after_a_mid_run_change("guide");
}

#[test]
fn fails_bad_evidence_then_retries_once_against_the_same_input_without_duplicating_an_answer() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(move |job, _, _, _| {
            let mut output = evidence(job);
            if counted.fetch_add(1, Ordering::SeqCst) + 1 == 1 {
                output["references"][0]["quote"] = json!("invented();");
            }
            Ok(output)
        }),
    )
    .expect("jobs");
    let original = jobs
        .submit_answer("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = original["id"].as_str().expect("an id").to_string();
    eventually(|| state(&jobs, &id), json!("failed"));
    assert_eq!(
        jobs.get_answer("demo", &id).expect("the job")["error"],
        "answer quote does not match recorded source range"
    );
    assert_eq!(read_requests(&root).requests[0].answers, None);
    jobs.retry("demo", &id, Some(&json!(1))).expect("a retry");
    eventually(|| state(&jobs, &id), json!("completed"));
    jobs.retry("demo", &id, Some(&json!(1))).expect("a retry");
    assert_eq!(
        jobs.get_answer("demo", &id).expect("the job")["input"],
        original["input"]
    );
    assert_eq!(
        answer_ids(read_requests(&root).requests.first()),
        Some(vec![id.clone()])
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    jobs.close().expect("closed");
}

fn fences_a_late_answer_and_serializes_the_next_invocation(fenced: &str) {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let finish = Deferred::<()>::new();
    let entered = Deferred::<()>::new();
    let signal: Arc<Mutex<Option<AbortSignal>>> = Arc::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let jobs = {
        let (finish, entered, signal, calls) = (
            finish.clone(),
            entered.clone(),
            signal.clone(),
            calls.clone(),
        );
        open_jobs(
            &ctx,
            &instance_id,
            None,
            runner(move |job, abort, _, _| {
                if calls.fetch_add(1, Ordering::SeqCst) + 1 > 1 {
                    return Ok(evidence(job));
                }
                *signal.lock().expect("the signal") = Some(abort.clone());
                entered.resolve(());
                finish.wait();
                Ok(evidence(job))
            }),
        )
        .expect("jobs")
    };
    let job = jobs
        .submit_answer("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let job_id = job["id"].as_str().expect("an id").to_string();
    entered.wait();
    let next_request = spread(
        &request,
        json!({ "id": "question-next", "note": "When does a job leave the queue?" }),
    );
    import(&root, vec![next_request]).expect("imported");
    let next = jobs
        .submit_answer("demo", &submission(&uuid(), "question-next"))
        .expect("a job");
    let next_id = next["id"].as_str().expect("an id").to_string();
    jobs.fence("demo", &job_id, fenced).expect("fenced");
    assert_eq!(
        jobs.submit_answer("demo", &submission(&uuid(), &request.id))
            .expect("a job")["id"],
        job_id.as_str()
    );
    assert!(signal
        .lock()
        .expect("the signal")
        .as_ref()
        .is_some_and(AbortSignal::aborted));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    finish.resolve(());
    eventually(|| state(&jobs, &next_id), json!("completed"));
    assert_eq!(state(&jobs, &job_id), fenced);
    assert_eq!(
        jobs.get_answer("demo", &job_id).expect("the job")["result"],
        Value::Null
    );
    let requests = read_requests(&root).requests;
    assert_eq!(requests[0].answers, None);
    assert_eq!(answer_ids(requests.get(1)), Some(vec![next_id]));
    assert_eq!(requests[0].outcome, request.outcome);
    jobs.close().expect("closed");
}

#[test]
fn fences_a_late_cancelled_answer_and_serializes_the_next_invocation() {
    fences_a_late_answer_and_serializes_the_next_invocation("cancelled");
}

#[test]
fn fences_a_late_superseded_answer_and_serializes_the_next_invocation() {
    fences_a_late_answer_and_serializes_the_next_invocation("superseded");
}

#[test]
fn replays_a_completed_publication_after_restart_and_preserves_newer_outcomes_and_new_requests() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(|job, _, _, _| Ok(evidence(job))),
    )
    .expect("jobs");
    let job = jobs
        .submit_answer("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let job_id = job["id"].as_str().expect("an id").to_string();
    eventually(|| state(&jobs, &job_id), json!("completed"));
    jobs.close().expect("closed");
    let mut outcome = serde_json::to_value(&request.outcome).expect("JSON");
    outcome["revision"] = json!(1);
    outcome["status"] = json!("unresolved");
    outcome["reason"] = json!("Needs a guide edit.");
    let newer = spread(&request, json!({ "outcome": outcome }));
    // Simulate a crash after the job receipt but before its separate request-history write.
    write_file(
        &root,
        ".explainer/requests.json",
        &json!([newer, spread(&request, json!({ "id": "question-new" }))]).to_string(),
    );
    let restarted = open_jobs(&ctx, &instance_id, None, None).expect("jobs");
    let requests: Vec<Value> = read_requests(&root)
        .requests
        .iter()
        .map(|r| {
            json!([
                r.id,
                serde_json::to_value(r.outcome.status).expect("JSON"),
                answer_ids(Some(r)).unwrap_or_default(),
            ])
        })
        .collect();
    assert_eq!(
        requests,
        [
            json!([request.id, "unresolved", [job_id]]),
            json!(["question-new", "pending", []]),
        ]
    );
    assert_eq!(
        restarted.get_answer("demo", &job_id).expect("the job")["result"]["id"],
        job_id.as_str()
    );
    restarted.close().expect("closed");
}

#[test]
fn retains_a_pending_offline_question_when_no_answer_runner_is_configured() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let jobs = open_jobs(&ctx, &instance_id, None, None).expect("jobs");
    assert!(
        error_of(jobs.submit_answer("demo", &submission(&uuid(), &request.id)))
            .contains("runner unavailable")
    );
    assert_eq!(read_requests(&root).requests, [request]);
    assert!(jobs.list_answers("demo").expect("answers").is_empty());
    jobs.close().expect("closed");
}

#[test]
fn validates_renamed_base_evidence_against_the_recorded_git_commit_including_selected_base_ranges()
{
    let root = make_temp_dir();
    let constants: Vec<String> = (0..10)
        .map(|i| format!("export const constant{i} = {i};"))
        .collect();
    let before = format!(
        "export function value() {{\n  return before();\n}}\n{}",
        constants.join("\n")
    );
    write_file(&root, "old.ts", &before);
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    std::fs::rename(format!("{root}/old.ts"), format!("{root}/new.ts")).expect("renamed");
    write_file(&root, "new.ts", &before.replacen("before()", "after()", 1));
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "head"]);
    assert_eq!(xpl(&root, &["index", "--precise", "off"]).code, 0);
    assert_eq!(xpl(&root, &["new", "demo"]).code, 0);
    assert_eq!(xpl(&root, &["change", "demo", "HEAD~1..HEAD"]).code, 0);
    let ctx = quiet_ctx(&root, Default::default());
    let loaded = xpl_cli::repo::load_explainer(&ctx, "demo").expect("the guide");
    service_common::assert_matches(
        &loaded.explainer.0["change"]["files"],
        &json!([{ "path": "new.ts", "status": "renamed", "oldPath": "old.ts" }]),
    );
    let request = append(
        &root,
        json!({
            "id": "base-question",
            "elementId": "file:new.ts",
            "kind": "explain",
            "note": "What did value return before the rename?",
            "explainer": "demo",
            "context": identity(&ctx, "demo"),
            "range": { "file": "new.ts", "side": "base", "fromLine": 2, "toLine": 2 },
        }),
    );
    let instance_id = uuid();
    write_instance(&root, &instance_id);
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(move |_, _, _, _| {
            let first = counted.fetch_add(1, Ordering::SeqCst) == 0;
            Ok(json!({
                "text": "The original function called before.",
                "references": [{
                    "file": "new.ts",
                    "side": "base",
                    "fromLine": 2,
                    "toLine": 2,
                    "quote": if first { "  return after();" } else { "  return before();" },
                }],
            }))
        }),
    )
    .expect("jobs");
    let job = jobs
        .submit_answer("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id").to_string();
    eventually(|| state(&jobs, &id), json!("failed"));
    assert_eq!(
        jobs.get_answer("demo", &id).expect("the job")["error"],
        "answer quote does not match recorded source range"
    );
    jobs.retry("demo", &id, Some(&json!(1))).expect("a retry");
    eventually(|| state(&jobs, &id), json!("completed"));
    let done = jobs.get_answer("demo", &id).expect("the job");
    assert_eq!(
        done["result"]["references"],
        json!([{ "file": "new.ts", "side": "base", "fromLine": 2, "toLine": 2, "quote": "  return before();" }])
    );
    assert_eq!(done["contextReason"], Value::Null);
    jobs.close().expect("closed");
}

#[test]
fn submits_and_reads_a_same_session_answer_through_loopback_routes_and_exports_its_portable_feedback(
) {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(|job, _, _, _| Ok(evidence(job))),
    )
    .expect("jobs");
    let server = serve(&ctx, &root, &instance_id, "answer-test", &jobs);
    let id = uuid();
    let posted = post(
        &format!("{}api/answers", server.url),
        &json!({ "id": id, "requestId": request.id }),
    );
    assert_eq!(posted.status, 200);
    service_common::assert_matches(
        &body(&posted),
        &json!({ "job": { "id": id, "scope": { "kind": "answer" }, "input": { "request": { "id": request.id } } } }),
    );
    eventually(
        || body(&get(&format!("{}api/answers/{id}", server.url)))["job"]["state"].clone(),
        json!("completed"),
    );
    service_common::assert_matches(
        &body(&get(&format!("{}api/answers/{id}", server.url))),
        &json!({
            "job": {
                "result": { "id": id, "requestId": request.id, "text": "Queue holds jobs." },
                "contextReason": null,
            },
        }),
    );
    let exported = format!("{root}/feedback-export.json");
    assert_eq!(
        xpl(&root, &["feedback", "demo", "--export", &exported]).code,
        0
    );
    let file = parse_feedback_file(&read_json(&root, "feedback-export.json")).expect("a file");
    assert_eq!(answer_ids(file.requests.first()), Some(vec![id.clone()]));
    assert_eq!(get(&format!("{}api/jobs/{id}", server.url)).status, 404);
    server.close();
    jobs.close().expect("closed");
}

#[test]
#[ignore = "opt-in provider proof: TypeScript runs it only with XPL_TEST_CLAUDE_ANSWER=1 and an installed Claude"]
fn real_installed_claude_answers_a_frozen_question_opt_in_provider_proof() {
    let Setup {
        ctx: local,
        request,
        instance_id,
        ..
    } = setup();
    let mut ctx = local;
    ctx.env = xpl_cli::context::process_env();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        Some(xpl_cli::claude_runner::claude_answer_runner(
            &ctx,
            xpl_cli::claude_runner::RunnerOptions {
                timeout_ms: Some(60_000),
                skill_dir: std::env::var("XPL_TEST_CLAUDE_SKILL_DIR").ok(),
            },
        )),
    )
    .expect("jobs");
    let job = jobs
        .submit_answer("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id").to_string();
    service_common::poll(
        std::time::Duration::from_secs(65),
        || ["completed", "failed"].contains(&state(&jobs, &id).as_str().unwrap_or_default()),
        true,
    );
    let completed = jobs.get_answer("demo", &id).expect("the job");
    assert_eq!(completed["error"], Value::Null);
    assert_eq!(completed["state"], "completed");
    service_common::assert_matches(
        &completed["result"],
        &json!({ "id": id, "requestId": request.id, "context": request.context }),
    );
    assert!(completed["result"]["references"]
        .as_array()
        .is_some_and(|references| !references.is_empty()));
    jobs.close().expect("closed");
}

#[test]
fn refuses_a_completed_receipt_whose_portable_evidence_differs_from_the_jobs_recorded_source() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(|job, _, _, _| Ok(evidence(job))),
    )
    .expect("jobs");
    let job = jobs
        .submit_answer("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id").to_string();
    eventually(|| state(&jobs, &id), json!("completed"));
    jobs.close().expect("closed");
    let path = ".explainer/service/jobs.json";
    let mut ledger = read_json(&root, path);
    let result = &mut ledger["jobs"][0]["result"];
    let forged = "forged();\nforgedAgain();";
    result["sources"][0]["text"] = json!(forged);
    result["sources"][0]["hash"] = json!(xpl_core::text::hash_text(forged));
    result["references"][0]["quote"] = json!(forged);
    write_file(&root, path, &ledger.to_string());
    write_file(
        &root,
        ".explainer/requests.json",
        &json!([request]).to_string(),
    );
    let corrupt = read_file(&root, path);
    assert!(error_of(open_jobs(&ctx, &instance_id, None, None))
        .contains("quote does not match recorded source"));
    assert_eq!(read_file(&root, path), corrupt);
}

#[test]
fn answers_the_viewers_re_resolved_snapshot_after_reindexing_without_rewriting_the_stored_guide() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let text = read_file(&root, "src/queue.ts");
    write_file(
        &root,
        "src/queue.ts",
        &format!("// moved since the guide was saved\n{text}"),
    );
    assert_eq!(xpl(&root, &["index", "--precise", "off"]).code, 0);
    let before = read_file(&root, ".explainer/demo.explainer.json");
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        runner(|job, _, _, _| Ok(evidence(job))),
    )
    .expect("jobs");
    let server = serve(&ctx, &root, &instance_id, "test", &jobs);
    let bundle = body(&get(&format!("{}api/bundle", server.url)));
    let explainer = xpl_core::Explainer(map(bundle["explainer"].clone()));
    let index: xpl_core::SymbolIndex =
        serde_json::from_value(bundle["index"].clone()).expect("an index");
    let context = xpl_core::artifact_identity(&explainer, &index);
    let current = append(
        &root,
        spread(
            &request,
            json!({ "id": "viewer-question", "context": context }),
        ),
    );
    let posted = post(
        &format!("{}api/answers", server.url),
        &json!({ "id": uuid(), "requestId": current.id }),
    );
    assert_eq!(posted.status, 200, "{}", service_common::text(&posted));
    let receipt = body(&posted)["job"]["id"]
        .as_str()
        .expect("an id")
        .to_string();
    eventually(|| state(&jobs, &receipt), json!("completed"));
    let done = jobs.get_answer("demo", &receipt).expect("the job");
    assert_eq!(done["contextReason"], Value::Null);
    assert_eq!(
        done["input"]["expected"],
        serde_json::to_value(&context).expect("JSON")
    );
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), before);
    server.close();
    jobs.close().expect("closed");
}
