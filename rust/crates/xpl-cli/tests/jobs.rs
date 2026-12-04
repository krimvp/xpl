//! Port of `packages/cli/test/jobs.test.ts`: durable job lifecycle (controlled runner only).
//!
//! A TypeScript runner is an async function the test resolves later (`deferred`). Here a runner runs on the job
//! worker's thread and blocks on a [`Deferred`] or a channel the test fills. A `progress` callback is borrowed for
//! the call: a test that calls it late does so from inside the call, before it returns.

mod common;
mod service_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use common::{clone_dir, read_file, read_json, write_file, xpl, STUB_VIEWER_HTML};
use serde_json::{json, Value};
use service_common::{
    append, demo_with_patch, error_of, eventually, identity, map, post, quiet_ctx, spread, uuid,
    write_instance, Deferred,
};
use xpl_cli::context::{AbortSignal, Ctx};
use xpl_cli::errors::{CliError, CliResult};
use xpl_cli::fsutil::with_repository_lock;
use xpl_cli::jobs::{open_jobs, JobRunner, Progress, RepositoryJobs, Started};
use xpl_cli::requests::{record_outcomes, RequestOutcomeUpdate};
use xpl_cli::server::{start_view_server, ServiceControl, ViewServerOptions};
use xpl_core::util::JsonMap;
use xpl_core::{FeedbackRequest, FeedbackStatus, JobProcess};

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
            "id": "request-original",
            "elementId": "file:src/queue.ts",
            "kind": "correct",
            "note": "Explain the queued job.",
            "explainer": "demo",
            "context": identity(&ctx, "demo"),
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
    map(json!({ "id": id, "selectedRequestIds": [request] }))
}

fn run_id(job: &JsonMap) -> Value {
    job["input"]["revisionRunId"].clone()
}

fn state_of(jobs: &RepositoryJobs, id: &str) -> String {
    jobs.get("demo", id).expect("the job")["state"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn receipt(job: &JsonMap) -> Value {
    json!({ "revisionRunId": run_id(job) })
}

#[test]
fn deduplicates_delivery_freezes_selection_and_persists_completion_without_applying_a_patch() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let entered = Deferred::<()>::new();
    let finish = Deferred::<Value>::new();
    let (e, f) = (entered.clone(), finish.clone());
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(move |_, _, progress, _| {
            progress("Reading selected feedback")?;
            e.resolve(());
            Ok(f.wait())
        }),
        None,
    )
    .expect("jobs");
    let original = read_file(&root, ".explainer/demo.explainer.json");
    let id = uuid();
    let submitted = jobs
        .submit("demo", &submission(&id, &request.id))
        .expect("a job");
    entered.wait();
    let repeated = jobs
        .submit("demo", &submission(&id, &request.id))
        .expect("the same job");
    assert_eq!(repeated["id"], id.as_str());
    assert_eq!(run_id(&repeated), run_id(&submitted));
    assert!(error_of(jobs.submit("demo", &submission(&id, "different"))).contains("already used"));
    append(
        &root,
        spread(
            &request,
            json!({ "id": "request-new", "note": "Keep this request for later." }),
        ),
    );
    finish.resolve(receipt(&submitted));
    eventually(|| state_of(&jobs, &id), "completed".to_string());
    let saved = jobs.get("demo", &id).expect("the job");
    assert_eq!(saved["selectedRequestIds"], json!(["request-original"]));
    let ids: Vec<&Value> = saved["input"]["requests"]
        .as_array()
        .expect("requests")
        .iter()
        .map(|r| &r["id"])
        .collect();
    assert_eq!(ids, [&json!("request-original")]);
    let progress: Vec<&Value> = saved["progress"]
        .as_array()
        .expect("progress")
        .iter()
        .map(|p| &p["message"])
        .collect();
    assert_eq!(progress, [&json!("Reading selected feedback")]);
    assert_eq!(saved["attempt"], 1);
    assert_eq!(saved["result"], receipt(&submitted));
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), original);
    let outcomes: Vec<(Value, Value)> = read_json(&root, ".explainer/requests.json")
        .as_array()
        .expect("requests")
        .iter()
        .map(|r| (r["id"].clone(), r["outcome"]["status"].clone()))
        .collect();
    assert_eq!(
        outcomes,
        [
            (json!("request-original"), json!("pending")),
            (json!("request-new"), json!("pending")),
        ]
    );
    assert!(error_of(jobs.retry("demo", &id, Some(&json!(1)))).contains("cannot retry completed"));
    jobs.close().expect("closed");
}

/// What a test tells a held invocation: call `progress`, or return.
enum Command {
    Progress(String, Sender<CliResult<()>>),
    Finish(Value),
}

struct Invocation {
    job: JsonMap,
    signal: AbortSignal,
    commands: Sender<Command>,
}

fn fences_work_and_serializes_conflicting_invocations(to: &str) {
    let Setup {
        ctx,
        request,
        instance_id,
        ..
    } = setup();
    let invocations: Arc<Mutex<Vec<Invocation>>> = Arc::default();
    let recorded = invocations.clone();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(move |job, signal, progress, _| {
            let (commands, inbox): (Sender<Command>, Receiver<Command>) = channel();
            recorded.lock().expect("the list").push(Invocation {
                job: job.clone(),
                signal: signal.clone(),
                commands,
            });
            loop {
                match inbox.recv().expect("a command") {
                    Command::Progress(message, answer) => {
                        let _ = answer.send(progress(&message));
                    }
                    Command::Finish(value) => return Ok(value),
                }
            }
        }),
        None,
    )
    .expect("jobs");
    let count = || invocations.lock().expect("the list").len();
    let first = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let first_id = first["id"].as_str().expect("an id").to_string();
    eventually(count, 1);
    let second = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let second_id = second["id"].as_str().expect("an id").to_string();
    assert_eq!(state_of(&jobs, &second_id), "queued");
    jobs.fence("demo", &first_id, to).expect("fenced");
    let (signal, commands, job) = {
        let list = invocations.lock().expect("the list");
        (
            list[0].signal.clone(),
            list[0].commands.clone(),
            list[0].job.clone(),
        )
    };
    assert!(signal.aborted());
    let (answer, answered) = channel();
    commands
        .send(Command::Progress(
            "Late ignored progress".to_string(),
            answer,
        ))
        .expect("sent");
    answered
        .recv()
        .expect("an answer")
        .expect("progress is taken");
    assert_eq!(count(), 1);
    assert_eq!(
        jobs.get("demo", &first_id).expect("the job")["progress"],
        json!([])
    );
    commands.send(Command::Finish(receipt(&job))).expect("sent");
    eventually(count, 2);
    assert_eq!(state_of(&jobs, &first_id), to);
    assert_eq!(
        jobs.get("demo", &first_id).expect("the job")["result"],
        Value::Null
    );
    assert!(error_of(jobs.retry("demo", &first_id, Some(&json!(1))))
        .contains(&format!("cannot retry {to}")));
    let second_commands = invocations.lock().expect("the list")[1].commands.clone();
    second_commands
        .send(Command::Finish(receipt(&second)))
        .expect("sent");
    eventually(|| state_of(&jobs, &second_id), "completed".to_string());
    jobs.fence("demo", &second_id, to).expect("fenced");
    assert_eq!(
        jobs.get("demo", &second_id).expect("the job")["result"],
        Value::Null
    );
    jobs.close().expect("closed");
}

#[test]
fn fences_cancelled_work_and_serializes_conflicting_invocations_until_the_old_runner_exits() {
    fences_work_and_serializes_conflicting_invocations("cancelled");
}

#[test]
fn fences_superseded_work_and_serializes_conflicting_invocations_until_the_old_runner_exits() {
    fences_work_and_serializes_conflicting_invocations("superseded");
}

#[test]
fn records_failed_cleanup_and_stops_scheduling_until_recovery_verifies_the_group_gone() {
    let Setup {
        ctx,
        request,
        instance_id,
        ..
    } = setup();
    let entered = Deferred::<()>::new();
    let finish = Deferred::<()>::new();
    let invocations = Arc::new(AtomicUsize::new(0));
    let (e, f, calls) = (entered.clone(), finish.clone(), invocations.clone());
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(move |_, _, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            e.resolve(());
            f.wait();
            Err(CliError::new("Claude group still has live members")
                .extra("code", "JOB_PROCESS_CLEANUP"))
        }),
        None,
    )
    .expect("jobs");
    let first = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let first_id = first["id"].as_str().expect("an id");
    entered.wait();
    let second = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let second_id = second["id"].as_str().expect("an id");
    finish.resolve(());
    eventually(|| jobs.availability().available, false);
    assert!(jobs
        .availability()
        .reason
        .is_some_and(|reason| reason.contains("Claude group still has live members")));
    let states: Vec<Value> = jobs
        .list("demo")
        .expect("the jobs")
        .iter()
        .map(|job| job["state"].clone())
        .collect();
    assert_eq!(states, [json!("failed"), json!("queued")]);
    assert_eq!(
        jobs.get("demo", first_id).expect("the job")["cleanup"],
        json!({})
    );
    assert_eq!(invocations.load(Ordering::SeqCst), 1);
    assert!(
        error_of(jobs.retry("demo", first_id, Some(&json!(1)))).contains("Job scheduler stopped")
    );
    assert_eq!(
        jobs.fence("demo", first_id, "cancelled").expect("fenced")["cleanup"],
        json!({})
    );
    assert_eq!(jobs.get("demo", second_id).expect("the job")["attempt"], 0);
    assert!(
        error_of(jobs.submit("demo", &submission(&uuid(), &request.id)))
            .contains("Job scheduler stopped")
    );
    let ledger = read_file(&ctx.root, ".explainer/service/jobs.json");
    assert!(error_of(open_jobs(
        &ctx,
        &instance_id,
        runner(|job, _, _, _| Ok(receipt(job))),
        None
    ))
    .contains("group identity unknown"));
    assert_eq!(read_file(&ctx.root, ".explainer/service/jobs.json"), ledger);
    jobs.close().expect("closed");
}

#[test]
fn retries_a_failed_invocation_once_with_the_same_job_revision_and_immutable_request_ids() {
    let Setup {
        ctx,
        request,
        instance_id,
        ..
    } = setup();
    let calls = Arc::new(AtomicUsize::new(0));
    let finish = Deferred::<Value>::new();
    let (counted, f) = (calls.clone(), finish.clone());
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(move |_, _, _, _| {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(CliError::other(
                    "Configured tool failed: repair its local installation and retry.",
                ));
            }
            Ok(f.wait())
        }),
        None,
    )
    .expect("jobs");
    let original = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = original["id"].as_str().expect("an id");
    eventually(|| state_of(&jobs, id), "failed".to_string());
    assert_eq!(
        jobs.get("demo", id).expect("the job")["error"],
        "Configured tool failed: repair its local installation and retry."
    );
    jobs.retry("demo", id, Some(&json!(1))).expect("a retry");
    jobs.retry("demo", id, Some(&json!(1))).expect("a retry");
    eventually(|| calls.load(Ordering::SeqCst), 2);
    // TypeScript calls the progress of the failed attempt here; a Rust `progress` cannot outlive its call
    assert_eq!(
        jobs.get("demo", id).expect("the job")["progress"],
        json!([])
    );
    assert_eq!(
        jobs.get("demo", id).expect("the job")["input"],
        original["input"]
    );
    finish.resolve(receipt(&original));
    eventually(|| state_of(&jobs, id), "completed".to_string());
    assert_eq!(jobs.get("demo", id).expect("the job")["attempt"], 2);
    jobs.close().expect("closed");
}

#[test]
fn deduplicates_retry_delivery_even_after_the_new_attempt_has_already_failed() {
    let Setup {
        ctx,
        request,
        instance_id,
        ..
    } = setup();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(move |_, _, _, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(CliError::other("Tool remains unavailable"))
        }),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id");
    eventually(|| state_of(&jobs, id), "failed".to_string());
    jobs.retry("demo", id, Some(&json!(1))).expect("a retry");
    eventually(
        || jobs.get("demo", id).expect("the job")["attempt"].clone(),
        json!(2),
    );
    eventually(|| state_of(&jobs, id), "failed".to_string());
    let repeated = jobs.retry("demo", id, Some(&json!(1))).expect("a retry");
    assert_eq!(repeated["state"], "failed");
    assert_eq!(repeated["attempt"], 2);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    jobs.close().expect("closed");
}

#[test]
fn selects_dispatches_and_retries_with_repository_owned_guide_index_paths_from_another_cwd() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let outside = clone_dir(&DEMO);
    let index = read_json(&root, ".explainer/demo.explainer.json")["index"]["path"]
        .as_str()
        .expect("an index path")
        .to_string();
    write_file(&outside, &index, "{}");
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let mut elsewhere = ctx.clone();
    elsewhere.cwd = outside.clone();
    elsewhere.index_option = Some(index.clone());
    let jobs = open_jobs(
        &elsewhere,
        &instance_id,
        runner(move |job, _, _, _| {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(CliError::other(
                    "Controlled failure after reading the attached snapshot",
                ));
            }
            Ok(receipt(job))
        }),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id");
    eventually(|| state_of(&jobs, id), "failed".to_string());
    assert_eq!(
        jobs.get("demo", id).expect("the job")["error"],
        "Controlled failure after reading the attached snapshot"
    );
    assert_eq!(job["scope"]["guide"], ".explainer/demo.explainer.json");
    assert_eq!(job["input"]["index"], index.as_str());
    jobs.retry("demo", id, Some(&json!(1))).expect("a retry");
    eventually(|| state_of(&jobs, id), "completed".to_string());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(read_file(&outside, &index), "{}");
    jobs.close().expect("closed");
}

#[test]
fn recovers_without_killing_a_reused_process_id_replaying_completed_jobs_or_publishing_a_late_result(
) {
    use std::os::unix::process::CommandExt;
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let mut unrelated = std::process::Command::new("sleep")
        .arg("1000")
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("a process");
    let pid = i64::from(unrelated.id());
    let entered = Deferred::<()>::new();
    let finish = Deferred::<Value>::new();
    let (e, f) = (entered.clone(), finish.clone());
    let old = open_jobs(
        &ctx,
        &instance_id,
        runner(move |_, _, _, started| {
            started(&JobProcess {
                group_id: pid,
                start_time: "00000000-0000-0000-0000-000000000000:0".to_string(),
            })?;
            e.resolve(());
            Ok(f.wait())
        }),
        None,
    )
    .expect("jobs");
    let job = old
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id");
    entered.wait();
    let new_instance = uuid();
    write_file(
        &root,
        ".explainer/service/instance.json",
        &json!({
            "schema": "xpl-service-instance@1",
            "root": root,
            "instanceId": new_instance,
            "state": "starting",
        })
        .to_string(),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let restarted = open_jobs(
        &ctx,
        &new_instance,
        runner(move |selected, _, _, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(receipt(selected))
        }),
        None,
    )
    .expect("jobs");
    assert_eq!(state_of(&restarted, id), "interrupted");
    assert!(service_common::alive(pid));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    restarted
        .retry("demo", id, Some(&json!(1)))
        .expect("a retry");
    eventually(|| state_of(&restarted, id), "completed".to_string());
    finish.resolve(receipt(&job));
    eventually(|| old.availability().available, false);
    let saved = restarted.get("demo", id).expect("the job");
    assert_eq!(saved["attempt"], 2);
    assert_eq!(saved["owner"]["instanceId"], new_instance.as_str());
    restarted.close().expect("closed");
    let history = open_jobs(&ctx, &new_instance, None, None).expect("jobs");
    assert_eq!(state_of(&history, id), "completed");
    assert_eq!(
        history
            .submit("demo", &submission(id, &request.id))
            .expect("the job")["state"],
        "completed"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    history.close().expect("closed");
    let _ = unrelated.kill();
    let _ = unrelated.wait();
}

#[test]
fn refuses_a_second_worker_in_the_same_live_instance_instead_of_interrupting_its_active_job() {
    let Setup {
        ctx,
        request,
        instance_id,
        ..
    } = setup();
    let entered = Deferred::<()>::new();
    let finish = Deferred::<Value>::new();
    let (e, f) = (entered.clone(), finish.clone());
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(move |_, _, _, _| {
            e.resolve(());
            Ok(f.wait())
        }),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id");
    entered.wait();
    assert!(
        error_of(open_jobs(&ctx, &instance_id, None, None)).contains("already owns a running job")
    );
    assert_eq!(state_of(&jobs, id), "running");
    finish.resolve(receipt(&job));
    eventually(|| state_of(&jobs, id), "completed".to_string());
    jobs.close().expect("closed");
}

fn keeps_failed_work_retryable_but_refuses_its_changed_snapshot(kind: &str) {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(|_, _, _, _| Err(CliError::other("Retryable tool failure"))),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id");
    eventually(|| state_of(&jobs, id), "failed".to_string());
    if kind == "outcome" {
        record_outcomes(
            &root,
            &[RequestOutcomeUpdate {
                id: request.id.clone(),
                context: request.context.clone(),
                status: FeedbackStatus::Unresolved,
                reason: "Author tried a manual revision.".to_string(),
                expected_revision: None,
            }],
            None,
        )
        .expect("recorded");
    } else if kind == "source" {
        write_file(
            &root,
            "src/queue.ts",
            &(read_file(&root, "src/queue.ts") + "\n// new source context\n"),
        );
    }
    if kind == "guide" {
        let patch = write_file(
            &root,
            ".explainer/user.patch.json",
            &json!({
                "nodes": [{ "id": "file:src/queue.ts", "summary": "The author owns this explanation." }],
            })
            .to_string(),
        );
        assert_eq!(
            xpl(&root, &["apply", "demo", &patch, "--actor", "user"]).code,
            0
        );
    }
    let before_retry = read_file(&root, ".explainer/service/jobs.json");
    assert!(
        error_of(jobs.retry("demo", id, Some(&json!(1)))).contains(if kind == "outcome" {
            "selected request request-original changed"
        } else {
            "source or explanation changed"
        })
    );
    assert_eq!(
        read_file(&root, ".explainer/service/jobs.json"),
        before_retry
    );
    assert_eq!(jobs.get("demo", id).expect("the job")["attempt"], 1);
    jobs.close().expect("closed");
}

#[test]
fn keeps_failed_work_retryable_but_refuses_its_changed_source_snapshot() {
    keeps_failed_work_retryable_but_refuses_its_changed_snapshot("source");
}

#[test]
fn keeps_failed_work_retryable_but_refuses_its_changed_guide_snapshot() {
    keeps_failed_work_retryable_but_refuses_its_changed_snapshot("guide");
}

#[test]
fn keeps_failed_work_retryable_but_refuses_its_changed_outcome_snapshot() {
    keeps_failed_work_retryable_but_refuses_its_changed_snapshot("outcome");
}

fn rechecks_after_waiting_for_a_writer_lock_without_changing_ledger_bytes(target: &str) {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(|_, _, _, _| Err(CliError::other("Retryable tool failure"))),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    let id = job["id"].as_str().expect("an id").to_string();
    eventually(|| state_of(&jobs, &id), "failed".to_string());
    let path = ".explainer/service/jobs.json";
    let original = read_file(&root, path);
    let instance_path = ".explainer/service/instance.json";
    let original_instance = read_file(&root, instance_path);
    let held = Deferred::<()>::new();
    let release = Deferred::<()>::new();
    let holder = {
        let (root, held, release) = (root.clone(), held.clone(), release.clone());
        std::thread::spawn(move || {
            with_repository_lock(&root, &format!("{root}/{path}"), || {
                held.resolve(());
                release.wait();
                Ok(())
            })
        })
    };
    held.wait();
    let cancel = {
        let (jobs, id) = (jobs.clone(), id.clone());
        std::thread::spawn(move || jobs.fence("demo", &id, "cancelled"))
    };
    std::thread::sleep(Duration::from_millis(50));
    let foreign = clone_dir(&DEMO);
    if target == "storage" {
        std::fs::rename(format!("{root}/{path}"), format!("{root}/{path}.held")).expect("moved");
        let foreign_path = write_file(&foreign, path, &original);
        std::os::unix::fs::symlink(foreign_path, format!("{root}/{path}")).expect("a link");
    } else {
        let mut record = serde_json::from_str::<Value>(&original_instance).expect("JSON");
        record["instanceId"] = json!(uuid());
        write_file(&root, instance_path, &record.to_string());
    }
    release.resolve(());
    holder.join().expect("the holder ends").expect("the lock");
    let message = error_of(cancel.join().expect("the fence ends"));
    assert!(
        message.contains(if target == "storage" {
            "leaves its repository"
        } else {
            "no longer owns this repository service"
        }),
        "{message}"
    );
    assert_eq!(read_file(&root, path), original);
    if target == "storage" {
        assert_eq!(read_file(&foreign, path), original);
        std::fs::remove_file(format!("{root}/{path}")).expect("removed");
        std::fs::rename(format!("{root}/{path}.held"), format!("{root}/{path}")).expect("moved");
    } else {
        write_file(&root, instance_path, &original_instance);
    }
    jobs.close().expect("closed");
}

#[test]
fn rechecks_storage_after_waiting_for_a_writer_lock_without_changing_ledger_bytes() {
    rechecks_after_waiting_for_a_writer_lock_without_changing_ledger_bytes("storage");
}

#[test]
fn rechecks_owner_after_waiting_for_a_writer_lock_without_changing_ledger_bytes() {
    rechecks_after_waiting_for_a_writer_lock_without_changing_ledger_bytes("owner");
}

#[test]
fn adapts_submission_scoped_status_and_cancellation_through_the_managed_http_routes() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let entered = Deferred::<()>::new();
    let finish = Deferred::<Value>::new();
    let (e, f) = (entered.clone(), finish.clone());
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        runner(move |_, _, _, _| {
            e.resolve(());
            Ok(f.wait())
        }),
        None,
    )
    .expect("jobs");
    let server = start_view_server(ViewServerOptions {
        env: ctx.clone(),
        explainer_path: format!("{root}/.explainer/demo.explainer.json"),
        host: "127.0.0.1".to_string(),
        port: 0,
        viewer_html: Arc::new(|| Ok(STUB_VIEWER_HTML.to_string())),
        control: Some(ServiceControl {
            root: root.clone(),
            instance_id: instance_id.clone(),
            token: "local-test-token".to_string(),
            backend: "none".to_string(),
            jobs: Some(jobs.clone()),
            watch: None,
            stop: Arc::new(|| {}),
        }),
        live: None,
    })
    .expect("a server");
    let url = |path: &str| format!("{}{}", server.url, path.trim_start_matches('/'));
    let id = uuid();
    let submitted = post(
        &url("/api/jobs"),
        &json!({ "id": id, "selectedRequestIds": [request.id] }),
    );
    assert_eq!(submitted.status, 200);
    let original = service_common::body(&submitted)["job"].clone();
    entered.wait();
    assert_eq!(
        service_common::body(&service_common::get(&url(&format!("/api/jobs/{id}"))))["job"]
            ["state"],
        "running"
    );
    let cancelled = post(&url(&format!("/api/jobs/{id}/cancel")), &json!({}));
    assert_eq!(cancelled.status, 200);
    assert_eq!(
        service_common::body(&cancelled)["job"]["state"],
        "cancelled"
    );
    assert_eq!(
        post(
            &url(&format!("/api/jobs/{id}/retry")),
            &json!({ "expectedAttempt": 1 })
        )
        .status,
        409
    );
    finish.resolve(json!({ "revisionRunId": original["input"]["revisionRunId"] }));
    jobs.close().expect("closed");
    assert_eq!(
        jobs.get("demo", &id).expect("the job")["result"],
        Value::Null
    );
    assert_eq!(common::xpl(&root, &["new", "other"]).code, 0);
    assert!(jobs.list("other").expect("the jobs").is_empty());
    assert!(error_of(jobs.get("other", &id)).contains("unknown job for this guide"));
    server.close();
}

#[test]
fn stops_a_running_attempt_retains_queued_work_and_refuses_a_corrupt_ledger_without_replacing_it() {
    let Setup {
        root,
        ctx,
        request,
        instance_id,
    } = setup();
    let entered = Deferred::<()>::new();
    let e = entered.clone();
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        // `new Promise(() => {})`: never settles; the signal of `close` ends the wait here
        runner(move |_, signal, _, _| {
            e.resolve(());
            signal.wait();
            Err(CliError::other("This operation was aborted"))
        }),
        None,
    )
    .expect("jobs");
    let first = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    entered.wait();
    let second = jobs
        .submit("demo", &submission(&uuid(), &request.id))
        .expect("a job");
    jobs.close().expect("closed");
    assert_eq!(
        state_of(&jobs, first["id"].as_str().expect("an id")),
        "interrupted"
    );
    assert_eq!(
        state_of(&jobs, second["id"].as_str().expect("an id")),
        "queued"
    );
    let path = ".explainer/service/jobs.json";
    let mut ledger = read_json(&root, path);
    ledger["jobs"][0]["state"] = json!("completed");
    write_file(&root, path, &ledger.to_string());
    let corrupt = read_file(&root, path);
    assert!(
        error_of(open_jobs(&ctx, &instance_id, None, None)).contains("completed job has no result")
    );
    assert_eq!(read_file(&root, path), corrupt);
}
