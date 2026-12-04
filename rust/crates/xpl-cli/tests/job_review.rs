//! Port of `packages/cli/test/job-review.test.ts`: reviewing and accepting the proposal of a service job.
//!
//! The four "recovers ... interruption" tests make
//! one `rename` fail (TypeScript spies on `fs.promises.rename`); Rust has no such seam, so they are ignored.

mod common;
mod service_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use common::{apply_stdin, clone_dir, read_file, read_json, write_file, xpl};
use serde_json::{json, Value};
use service_common::{
    append, error_of, eventually, identity, map, quiet_ctx, spread, uuid, write_instance, Deferred,
};
use xpl_cli::context::Ctx;
use xpl_cli::errors::CliResult;
use xpl_cli::fsutil::with_repository_lock;
use xpl_cli::jobs::{open_jobs, JobReview, JobRunner, RepositoryJobs};
use xpl_cli::requests::{read_requests, record_outcomes, RequestOutcomeUpdate};
use xpl_cli::revision::{continue_revision, RevisionAction};
use xpl_core::{FeedbackRequest, FeedbackStatus};

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = common::indexed_copy("ts-jobrunner");
    assert_eq!(xpl(&demo, &["new", "demo"]).code, 0);
    let applied = apply_stdin(
        &demo,
        &json!({
            "nodes": [{ "id": "file:src/queue.ts", "summary": "Queue holds pending jobs." }],
            "views": [
                {
                    "id": "view:queue",
                    "type": "graph",
                    "title": "Queue",
                    "include": ["file:src/queue.ts"],
                    "edgeKinds": [],
                },
            ],
        }),
        &[],
    );
    assert_eq!(applied.code, 0, "{}", applied.err);
    demo
});

const SUMMARY: &str = "The queue holds jobs until dispatch.";

fn runner(
    summary: impl Fn() -> String + Send + Sync + 'static,
    request: &FeedbackRequest,
) -> JobRunner {
    let (id, element) = (request.id.clone(), request.element_id.clone());
    Arc::new(move |job, _, _, _| {
        Ok(json!({
            "revisionRunId": job["input"]["revisionRunId"],
            "proposals": [{ "id": id, "patch": { "nodes": [{ "id": element, "summary": summary() }] } }],
        }))
    })
}

struct Setup {
    root: String,
    ctx: Ctx,
    instance_id: String,
    request: FeedbackRequest,
    jobs: Arc<RepositoryJobs>,
    job: serde_json::Map<String, Value>,
    action: JobReview,
    choices: Value,
}

fn new_request(root: &str, ctx: &Ctx, id: &str, note: Option<&str>) -> FeedbackRequest {
    let mut request = json!({
        "id": id,
        "elementId": "file:src/queue.ts",
        "kind": "correct",
        "explainer": "demo",
        "context": identity(ctx, "demo"),
    });
    if let Some(note) = note {
        request["note"] = json!(note);
    }
    append(root, request)
}

fn setup() -> Setup {
    let root = clone_dir(&DEMO);
    let ctx = quiet_ctx(&root, Default::default());
    let request = new_request(&root, &ctx, "selected", Some("Explain pending jobs"));
    let instance_id = uuid();
    write_instance(&root, &instance_id);
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(runner(|| SUMMARY.to_string(), &request)),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit(
            "demo",
            &map(json!({ "id": uuid(), "selectedRequestIds": [request.id] })),
        )
        .expect("a job");
    let id = job["id"].as_str().expect("an id").to_string();
    eventually(
        || jobs.get("demo", &id).expect("the job")["state"].clone(),
        json!("completed"),
    );
    let finished = jobs.get("demo", &id).expect("the job");
    let action = JobReview {
        attempt_id: finished["owner"]["attemptId"]
            .as_str()
            .expect("an attempt")
            .to_string(),
        ..JobReview::default()
    };
    let choices = json!([{ "id": request.id, "status": "addressed", "reason": "Checked source." }]);
    Setup {
        root,
        ctx,
        instance_id,
        request,
        jobs,
        job: finished,
        action,
        choices,
    }
}

fn id_of(job: &serde_json::Map<String, Value>) -> String {
    job["id"].as_str().expect("an id").to_string()
}

fn with_decisions(action: &JobReview, decisions: &Value) -> JobReview {
    JobReview {
        decisions: Some(decisions.clone()),
        ..action.clone()
    }
}

fn accepting(action: &JobReview) -> JobReview {
    JobReview {
        accept: true,
        ..action.clone()
    }
}

fn token(review: CliResult<Value>) -> Option<String> {
    review.expect("a review")["reviewToken"]
        .as_str()
        .map(str::to_string)
}

fn summary_after(review: &Value, element: &str) -> Value {
    review["proposals"][0]["changes"]
        .as_array()
        .and_then(|changes| changes.iter().find(|c| c["id"] == element))
        .map(|change| change["after"]["summary"].clone())
        .unwrap_or(Value::Null)
}

fn outcomes(root: &str) -> Vec<(String, String, i64)> {
    read_requests(root)
        .requests
        .iter()
        .map(|r| {
            (
                r.id.clone(),
                serde_json::to_value(r.outcome.status)
                    .ok()
                    .and_then(|s| s.as_str().map(str::to_string))
                    .unwrap_or_default(),
                r.outcome.revision,
            )
        })
        .collect()
}

fn refuses_manual_action_before_its_proposal_arrives(format: &str, state: &str, action: &str) {
    let root = clone_dir(&DEMO);
    let ctx = quiet_ctx(&root, Default::default());
    let request = new_request(&root, &ctx, "before-proposal", None);
    let instance_id = uuid();
    write_instance(&root, &instance_id);
    let entered = Arc::new(AtomicUsize::new(0));
    let release = Deferred::<()>::new();
    let (seen, held) = (entered.clone(), release.clone());
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(Arc::new(move |job, _, _, _| {
            seen.store(1, Ordering::SeqCst);
            held.wait();
            Ok(json!({ "revisionRunId": job["input"]["revisionRunId"] }))
        })),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit(
            "demo",
            &map(json!({ "id": uuid(), "selectedRequestIds": [request.id] })),
        )
        .expect("a job");
    eventually(|| entered.load(Ordering::SeqCst), 1);
    jobs.fence("demo", &id_of(&job), state).expect("fenced");
    let run = job["input"]["revisionRunId"].as_str().expect("a run");
    let journal_path = format!(".explainer/revisions/{run}/run.json");
    let mut journal = read_json(&root, &journal_path);
    assert_eq!(journal["serviceJob"], json!({ "id": job["id"] }));
    if format == "legacy" {
        xpl_core::util::delete_field(journal.as_object_mut().expect("an object"), "serviceJob");
        write_file(&root, &journal_path, &journal.to_string());
    }
    let inspect = xpl(&root, &["revise", "demo", "--run", run, "--json"]);
    assert_eq!(inspect.code, 0, "{}", inspect.out);
    assert_eq!(
        serde_json::from_str::<Value>(&inspect.out).expect("JSON")["state"],
        "selected"
    );
    let input = write_file(
        &root,
        ".explainer/manual-input.json",
        &if action == "proposal" {
            json!([{ "id": request.id, "patch": { "nodes": [{ "id": request.element_id, "summary": SUMMARY }] } }])
        } else {
            json!([{ "id": request.id, "status": "rejected", "reason": "Decline this request." }])
        }
        .to_string(),
    );
    let paths = [
        ".explainer/demo.explainer.json".to_string(),
        ".explainer/requests.json".to_string(),
        format!(".explainer/revisions/{run}/run.json"),
    ];
    let before: Vec<String> = paths.iter().map(|path| read_file(&root, path)).collect();
    let flag = format!("--{action}");
    let mut argv = vec!["revise", "demo", "--run", run, flag.as_str()];
    if action != "accept" {
        argv.push(&input);
    }
    argv.push("--json");
    let result = xpl(&root, &argv);
    assert_eq!(result.code, 1, "{}", result.out);
    assert!(serde_json::from_str::<Value>(&result.out).expect("JSON")["error"]
        .as_str()
        .is_some_and(|error| error.contains("Service job proposals require guarded job review")));
    let after: Vec<String> = paths.iter().map(|path| read_file(&root, path)).collect();
    assert_eq!(after, before);
    assert_eq!(
        jobs.get("demo", &id_of(&job)).expect("the job")["state"],
        state
    );
    assert_eq!(
        read_requests(&root).requests[0].outcome.status,
        FeedbackStatus::Pending
    );
    release.resolve(());
    jobs.close().expect("closed");
}

macro_rules! refuses_manual {
    ($($name:ident: $format:literal, $state:literal, $action:literal;)*) => {$(
        #[test]
        fn $name() {
            refuses_manual_action_before_its_proposal_arrives($format, $state, $action);
        }
    )*};
}

refuses_manual! {
    refuses_manual_proposal_on_a_cancelled_current_job_before_its_proposal_arrives: "current", "cancelled", "proposal";
    refuses_manual_decisions_on_a_cancelled_current_job_before_its_proposal_arrives: "current", "cancelled", "decisions";
    refuses_manual_accept_on_a_cancelled_current_job_before_its_proposal_arrives: "current", "cancelled", "accept";
    refuses_manual_proposal_on_a_superseded_current_job_before_its_proposal_arrives: "current", "superseded", "proposal";
    refuses_manual_decisions_on_a_superseded_current_job_before_its_proposal_arrives: "current", "superseded", "decisions";
    refuses_manual_accept_on_a_superseded_current_job_before_its_proposal_arrives: "current", "superseded", "accept";
    refuses_manual_proposal_on_a_cancelled_legacy_job_before_its_proposal_arrives: "legacy", "cancelled", "proposal";
    refuses_manual_decisions_on_a_cancelled_legacy_job_before_its_proposal_arrives: "legacy", "cancelled", "decisions";
    refuses_manual_accept_on_a_cancelled_legacy_job_before_its_proposal_arrives: "legacy", "cancelled", "accept";
    refuses_manual_proposal_on_a_superseded_legacy_job_before_its_proposal_arrives: "legacy", "superseded", "proposal";
    refuses_manual_decisions_on_a_superseded_legacy_job_before_its_proposal_arrives: "legacy", "superseded", "decisions";
    refuses_manual_accept_on_a_superseded_legacy_job_before_its_proposal_arrives: "legacy", "superseded", "accept";
}

#[test]
fn reviews_selected_proposals_then_accepts_once_preserving_feedback_added_during_review() {
    let Setup {
        root,
        request,
        jobs,
        job,
        mut action,
        choices,
        ..
    } = setup();
    let id = id_of(&job);
    let before = read_file(&root, ".explainer/demo.explainer.json");
    let review = jobs.review("demo", &id, &action).expect("a review");
    assert_eq!(review["state"], "proposed");
    assert_eq!(summary_after(&review, &request.element_id), SUMMARY);
    assert!(
        error_of(jobs.review("demo", &id, &accepting(&action))).contains("review author decisions")
    );
    append(
        &root,
        spread(
            &request,
            json!({ "id": "new-feedback", "note": "Keep this for later." }),
        ),
    );
    let inspected = jobs
        .review("demo", &id, &with_decisions(&action, &choices))
        .expect("a review");
    action.review_token = inspected["reviewToken"].as_str().map(str::to_string);
    assert_eq!(inspected["state"], "reviewed");
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), before);
    assert_eq!(
        read_requests(&root)
            .requests
            .iter()
            .map(|r| r.outcome.status)
            .collect::<Vec<_>>(),
        [FeedbackStatus::Pending, FeedbackStatus::Pending]
    );
    assert_eq!(
        jobs.review("demo", &id, &accepting(&action))
            .expect("accepted")["state"],
        "done"
    );
    let after = read_file(&root, ".explainer/demo.explainer.json");
    let saved: Value = serde_json::from_str(&after).expect("JSON");
    let node = saved["nodes"]
        .as_array()
        .and_then(|nodes| {
            nodes
                .iter()
                .find(|n| n["id"] == request.element_id.as_str())
        })
        .expect("the node");
    assert_eq!(node["summary"], SUMMARY);
    assert_eq!(
        outcomes(&root),
        [
            ("selected".to_string(), "addressed".to_string(), 1),
            ("new-feedback".to_string(), "pending".to_string(), 0),
        ]
    );
    assert_eq!(
        jobs.get("demo", &id).expect("the job")["result"]["accepted"],
        true
    );
    assert!(error_of(jobs.fence("demo", &id, "cancelled")).contains("acceptance has started"));
    assert_eq!(
        jobs.review("demo", &id, &accepting(&action))
            .expect("accepted")["state"],
        "done"
    );
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), after);
    assert_eq!(
        outcomes(&root).iter().map(|o| o.2).collect::<Vec<_>>(),
        [1, 0]
    );
    jobs.close().expect("closed");
}

fn refuses_acceptance_when_another_view_changes(change: &str) {
    let Setup {
        root,
        request,
        jobs,
        job,
        action,
        choices,
        ..
    } = setup();
    let id = id_of(&job);
    let mut first_choice = choices[0].clone();
    if change == "candidate" {
        first_choice["status"] = json!("rejected");
    }
    let first = jobs
        .review(
            "demo",
            &id,
            &with_decisions(
                &action,
                &if change == "candidate" {
                    json!([first_choice])
                } else {
                    choices.clone()
                },
            ),
        )
        .expect("a review");
    let mut other = choices[0].clone();
    other["reason"] = json!("Reviewed in another view.");
    let second = jobs
        .review("demo", &id, &with_decisions(&action, &json!([other])))
        .expect("a review");
    let before = read_file(&root, ".explainer/demo.explainer.json");
    let feedback = read_file(&root, ".explainer/requests.json");
    let refused = jobs
        .review("demo", &id, &accepting(&action))
        .expect_err("refused");
    assert_eq!(refused.extra.get("status"), Some(&json!(409)));
    let stale = JobReview {
        accept: true,
        review_token: first["reviewToken"].as_str().map(str::to_string),
        ..action.clone()
    };
    let refused = jobs.review("demo", &id, &stale).expect_err("refused");
    assert_eq!(
        refused.message,
        "The decisions changed in another view; review again."
    );
    assert_eq!(refused.extra.get("status"), Some(&json!(409)));
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), before);
    assert_eq!(read_file(&root, ".explainer/requests.json"), feedback);
    let current = JobReview {
        accept: true,
        review_token: second["reviewToken"].as_str().map(str::to_string),
        ..action.clone()
    };
    assert_eq!(
        jobs.review("demo", &id, &current).expect("accepted")["state"],
        "done"
    );
    let saved: Vec<(String, Value, Value)> = read_requests(&root)
        .requests
        .iter()
        .map(|r| {
            (
                r.id.clone(),
                serde_json::to_value(r.outcome.status).expect("JSON"),
                json!(r.outcome.reason),
            )
        })
        .collect();
    assert_eq!(
        saved,
        [(
            request.id.clone(),
            json!("addressed"),
            json!("Reviewed in another view.")
        )]
    );
    jobs.close().expect("closed");
}

#[test]
fn refuses_acceptance_when_another_view_changes_the_candidate() {
    refuses_acceptance_when_another_view_changes("candidate");
}

#[test]
fn refuses_acceptance_when_another_view_changes_the_reason() {
    refuses_acceptance_when_another_view_changes("reason");
}

fn refuses_results_without_publishing_or_finalizing_feedback(cause: &str) {
    let Setup {
        root,
        request,
        jobs,
        job,
        mut action,
        choices,
        ..
    } = setup();
    let id = id_of(&job);
    action.review_token = token(jobs.review("demo", &id, &with_decisions(&action, &choices)));
    let expected = match cause {
        "cancelled" | "superseded" => {
            jobs.fence("demo", &id, cause).expect("fenced");
            "cannot review"
        }
        "old-attempt" => {
            action.attempt_id = uuid();
            "attempt"
        }
        "source" => {
            write_file(
                &root,
                "src/queue.ts",
                &(read_file(&root, "src/queue.ts") + "\n// changed source\n"),
            );
            "index"
        }
        "content" => {
            assert_eq!(
                apply_stdin(
                    &root,
                    &json!({ "nodes": [{ "id": request.element_id, "summary": "Author text." }] }),
                    &["--actor", "user"],
                )
                .code,
                0
            );
            "changed since review"
        }
        _ => {
            record_outcomes(
                &root,
                &[RequestOutcomeUpdate {
                    id: request.id.clone(),
                    context: request.context.clone(),
                    status: FeedbackStatus::Unresolved,
                    reason: "Another author.".to_string(),
                    expected_revision: Some(0),
                }],
                None,
            )
            .expect("recorded");
            "changed since review"
        }
    };
    let before = read_file(&root, ".explainer/demo.explainer.json");
    let feedback = read_file(&root, ".explainer/requests.json");
    let message = error_of(jobs.review("demo", &id, &accepting(&action)));
    assert!(message.contains(expected), "{message}");
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), before);
    assert_eq!(read_file(&root, ".explainer/requests.json"), feedback);
    jobs.close().expect("closed");
}

#[test]
fn refuses_cancelled_results_without_publishing_or_finalizing_feedback() {
    refuses_results_without_publishing_or_finalizing_feedback("cancelled");
}

#[test]
fn refuses_superseded_results_without_publishing_or_finalizing_feedback() {
    refuses_results_without_publishing_or_finalizing_feedback("superseded");
}

#[test]
fn refuses_old_attempt_results_without_publishing_or_finalizing_feedback() {
    refuses_results_without_publishing_or_finalizing_feedback("old-attempt");
}

#[test]
fn refuses_source_results_without_publishing_or_finalizing_feedback() {
    refuses_results_without_publishing_or_finalizing_feedback("source");
}

#[test]
fn refuses_content_results_without_publishing_or_finalizing_feedback() {
    refuses_results_without_publishing_or_finalizing_feedback("content");
}

#[test]
fn refuses_outcome_results_without_publishing_or_finalizing_feedback() {
    refuses_results_without_publishing_or_finalizing_feedback("outcome");
}

#[test]
#[ignore = "needs a seam to fail one rename: TypeScript spies on fs.promises.rename"]
fn recovers_artifact_interruption_and_never_republishes_an_already_written_candidate() {}

#[test]
#[ignore = "needs a seam to fail one rename: TypeScript spies on fs.promises.rename"]
fn recovers_commit_receipt_interruption_and_never_republishes_an_already_written_candidate() {}

#[test]
#[ignore = "needs a seam to fail one rename: TypeScript spies on fs.promises.rename"]
fn recovers_outcomes_interruption_and_never_republishes_an_already_written_candidate() {}

#[test]
#[ignore = "needs a seam to fail one rename: TypeScript spies on fs.promises.rename"]
fn recovers_done_receipt_interruption_and_never_republishes_an_already_written_candidate() {}

fn rechecks_repository_ownership_after_waiting_for_the_lock(boundary: &str) {
    let Setup {
        root,
        jobs,
        job,
        mut action,
        choices,
        ..
    } = setup();
    let id = id_of(&job);
    action.review_token = token(jobs.review("demo", &id, &with_decisions(&action, &choices)));
    let ledger = format!("{root}/.explainer/service/jobs.json");
    let revision = format!(
        "{root}/.explainer/revisions/{}/run.json",
        job["input"]["revisionRunId"].as_str().expect("a run")
    );
    let artifact = format!("{root}/.explainer/demo.explainer.json");
    let outcomes = format!("{root}/.explainer/requests.json");
    let path = match boundary {
        "ledger" => ledger.clone(),
        "revision" => revision.clone(),
        "artifact" => artifact.clone(),
        _ => outcomes.clone(),
    };
    let read = || -> Vec<String> {
        [&ledger, &artifact, &outcomes]
            .iter()
            .map(|p| std::fs::read_to_string(p).expect("a file"))
            .collect()
    };
    let before = read();
    let entered = Deferred::<()>::new();
    let release = Deferred::<()>::new();
    let lock = {
        let (root, entered, release) = (root.clone(), entered.clone(), release.clone());
        std::thread::spawn(move || {
            with_repository_lock(&root, &path, || {
                entered.resolve(());
                release.wait();
                Ok(())
            })
        })
    };
    entered.wait();
    let pending = {
        let (jobs, id, action) = (jobs.clone(), id.clone(), accepting(&action));
        std::thread::spawn(move || jobs.review("demo", &id, &action))
    };
    if boundary != "ledger" {
        let waiting = match boundary {
            "revision" => &ledger,
            "artifact" => &revision,
            _ => &artifact,
        };
        let lock_file = format!("{waiting}.lock");
        eventually(|| std::path::Path::new(&lock_file).exists(), true);
    }
    write_file(
        &root,
        ".explainer/service/instance.json",
        &json!({
            "schema": "xpl-service-instance@1",
            "root": root,
            "instanceId": uuid(),
            "state": "running",
        })
        .to_string(),
    );
    release.resolve(());
    lock.join().expect("the lock ends").expect("the lock");
    let message = error_of(pending.join().expect("the review ends"));
    assert!(message.contains("no longer owns"), "{message}");
    assert_eq!(read(), before);
}

#[test]
fn rechecks_repository_ownership_after_waiting_for_the_ledger_lock() {
    rechecks_repository_ownership_after_waiting_for_the_lock("ledger");
}

#[test]
fn rechecks_repository_ownership_after_waiting_for_the_revision_lock() {
    rechecks_repository_ownership_after_waiting_for_the_lock("revision");
}

#[test]
fn rechecks_repository_ownership_after_waiting_for_the_artifact_lock() {
    rechecks_repository_ownership_after_waiting_for_the_lock("artifact");
}

#[test]
fn rechecks_repository_ownership_after_waiting_for_the_outcomes_lock() {
    rechecks_repository_ownership_after_waiting_for_the_lock("outcomes");
}

#[test]
fn a_retry_replaces_an_unready_proposals_attempt_fence_and_manual_writes_cannot_bypass_it() {
    let Setup {
        root,
        ctx,
        instance_id,
        request,
        jobs,
        ..
    } = setup();
    jobs.close().expect("closed");
    let invocations = Arc::new(AtomicUsize::new(0));
    let counted = invocations.clone();
    let worker = open_jobs(
        &ctx,
        &instance_id,
        Some(runner(
            move || {
                if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                    "TODO explain this".to_string()
                } else {
                    SUMMARY.to_string()
                }
            },
            &request,
        )),
        None,
    )
    .expect("jobs");
    let submitted = worker
        .submit(
            "demo",
            &map(json!({ "id": uuid(), "selectedRequestIds": [request.id] })),
        )
        .expect("a job");
    let id = id_of(&submitted);
    let state = || worker.get("demo", &id).expect("the job")["state"].clone();
    eventually(state, json!("failed"));
    let failed = worker.get("demo", &id).expect("the job");
    assert!(failed["error"]
        .as_str()
        .is_some_and(|error| error.contains("not ready for review")));
    let old = JobReview {
        attempt_id: failed["owner"]["attemptId"]
            .as_str()
            .expect("an attempt")
            .to_string(),
        ..JobReview::default()
    };
    worker
        .retry("demo", &id, failed.get("attempt"))
        .expect("a retry");
    eventually(state, json!("completed"));
    let retried = worker.get("demo", &id).expect("the job");
    assert!(error_of(worker.review("demo", &id, &old)).contains("attempt changed"));
    let file = write_file(
        &root,
        ".explainer/manual-decisions.json",
        &json!([{ "id": request.id, "status": "addressed", "reason": "Bypass" }]).to_string(),
    );
    let run = failed["input"]["revisionRunId"].as_str().expect("a run");
    for action in [
        RevisionAction {
            decisions: Some(file.clone()),
            ..RevisionAction::default()
        },
        RevisionAction {
            proposal: Some(file.clone()),
            ..RevisionAction::default()
        },
        RevisionAction {
            accept: true,
            ..RevisionAction::default()
        },
    ] {
        assert!(
            error_of(continue_revision(&ctx, "demo", run, action)).contains("guarded job review")
        );
    }
    let review = worker
        .review(
            "demo",
            &id,
            &JobReview {
                attempt_id: retried["owner"]["attemptId"]
                    .as_str()
                    .expect("an attempt")
                    .to_string(),
                ..JobReview::default()
            },
        )
        .expect("a review");
    assert_eq!(review["state"], "proposed");
    assert_eq!(summary_after(&review, &request.element_id), SUMMARY);
    assert_eq!(
        read_requests(&root).requests[0].outcome.status,
        FeedbackStatus::Pending
    );
    worker.close().expect("closed");
}

#[test]
fn generated_changes_preserve_user_fields_while_committing_the_accepted_summary() {
    let root = clone_dir(&DEMO);
    assert_eq!(
        apply_stdin(
            &root,
            &json!({ "nodes": [{ "id": "file:src/queue.ts", "label": "My queue" }] }),
            &["--actor", "user"],
        )
        .code,
        0
    );
    let ctx = quiet_ctx(&root, Default::default());
    let request = new_request(&root, &ctx, "protected", None);
    let instance_id = uuid();
    write_instance(&root, &instance_id);
    let (rid, element) = (request.id.clone(), request.element_id.clone());
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(Arc::new(move |job, _, _, _| {
            Ok(json!({
                "revisionRunId": job["input"]["revisionRunId"],
                "proposals": [{
                    "id": rid,
                    "patch": { "nodes": [{ "id": element, "label": "Generated label", "summary": SUMMARY }] },
                }],
            }))
        })),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit(
            "demo",
            &map(json!({ "id": uuid(), "selectedRequestIds": [request.id] })),
        )
        .expect("a job");
    let id = id_of(&job);
    eventually(
        || jobs.get("demo", &id).expect("the job")["state"].clone(),
        json!("completed"),
    );
    let mut action = JobReview {
        attempt_id: jobs.get("demo", &id).expect("the job")["owner"]["attemptId"]
            .as_str()
            .expect("an attempt")
            .to_string(),
        ..JobReview::default()
    };
    action.review_token = token(jobs.review(
        "demo",
        &id,
        &with_decisions(
            &action,
            &json!([{ "id": request.id, "status": "addressed", "reason": "Keep my label." }]),
        ),
    ));
    jobs.review("demo", &id, &accepting(&action))
        .expect("accepted");
    let saved = read_json(&root, ".explainer/demo.explainer.json");
    let node = saved["nodes"]
        .as_array()
        .and_then(|nodes| {
            nodes
                .iter()
                .find(|n| n["id"] == request.element_id.as_str())
        })
        .expect("the node");
    assert_eq!(node["label"], "My queue");
    assert_eq!(node["summary"], SUMMARY);
    assert_eq!(node["provenance"]["userFields"], json!(["label"]));
    jobs.close().expect("closed");
}
