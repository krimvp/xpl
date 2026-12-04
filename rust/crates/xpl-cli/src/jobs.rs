//! Port of `packages/cli/src/jobs.ts`.
//!
//! Durable revisions and answers share attempt fences; only inspected revisions accept guide changes.
//!
//! Rust: the ledger is the JSON TypeScript keeps (`j as unknown as WorkerJob`): a job is a `JsonMap`, checked by
//! `read` and changed in place, so the file keeps the keys and their order as TypeScript writes them. The worker
//! (`pump`) runs on a thread of its own; `mutate` is the repository lock, so the HTTP threads and the worker change
//! the ledger one at a time, as the TypeScript event loop does.

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};

use regex::Regex;
use serde_json::{json, Value};
use xpl_core::util::{js_integer, js_slice, js_string, js_trim, set_field, utf16_len, JsonMap};
use xpl_core::{
    artifact_identity, parse_answer_sources, parse_feedback_request, same_feedback_content,
    same_feedback_context, validate_feedback_answer, ArtifactIdentity, Explainer, FeedbackAnswer,
};

use crate::answers::{answer_context_reason, select_answer, AnswerInput};
use crate::context::{AbortController, AbortSignal, Ctx};
use crate::errors::{CliError, CliResult};
use crate::fsutil::{
    atomic_write, json_file, parse_json, read_utf8, realpath, with_repository_lock,
};
use crate::job_process::{terminate_job_process, JobCleanup, JobProcess};
use crate::node_path::{dirname, join, resolve};
use crate::repo::{load_explainer, open_workspace, OpenOptions};
use crate::requests::{iso_now, random_uuid, read_requests, record_answer};
use crate::revision::{
    continue_revision, revision_status, select_revision, ContinuingJob, RevisionAction,
    SelectingJob,
};

/// `progress(message)` of a runner.
pub type Progress<'a> = &'a dyn Fn(&str) -> CliResult<()>;
/// `started(process)` of a runner.
pub type Started<'a> = &'a dyn Fn(&JobProcess) -> CliResult<()>;

/// Real adapters return untrusted proposals; controlled runners may return only a lifecycle receipt.
///
/// The job is a copy of the ledger entry. A revision runner returns `{ revisionRunId, proposals? }`; an answer
/// runner (`AnswerRunner`, the same type) returns the answer output.
pub type JobRunner = Arc<
    dyn Fn(&JsonMap, &AbortSignal, Progress<'_>, Started<'_>) -> CliResult<Value> + Send + Sync,
>;

/// `JobReviewAction`.
#[derive(Clone, Debug, Default)]
pub struct JobReview {
    pub attempt_id: String,
    /// `undefined` is `None`; a JSON `null` is `Some(Value::Null)` and is written as such.
    pub decisions: Option<Value>,
    pub accept: bool,
    pub review_token: Option<String>,
}

/// `availability` and `answerAvailability`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Availability {
    pub available: bool,
    pub reason: Option<String>,
}

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$")
        .expect("a valid pattern")
});
static START_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-f0-9-]{36}:(?-u:\d)+$").expect("a valid pattern"));

const STATES: [&str; 7] = [
    "queued",
    "running",
    "completed",
    "failed",
    "cancelled",
    "superseded",
    "interrupted",
];
const UNAVAILABLE: &str = "Job runner unavailable. Start the service with --backend claude to use the installed, authenticated Claude Code CLI, or use manual xpl revise.";
/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

fn record(value: Option<&Value>) -> CliResult<&JsonMap> {
    match value {
        Some(Value::Object(map)) => Ok(map),
        _ => Err(CliError::new("expected a job object")),
    }
}

fn record_mut<'a>(job: &'a mut JsonMap, key: &str) -> CliResult<&'a mut JsonMap> {
    match job.get_mut(key) {
        Some(Value::Object(map)) => Ok(map),
        _ => Err(CliError::new("expected a job object")),
    }
}

fn strings(value: Option<&Value>, field: &str) -> CliResult<Vec<String>> {
    let fail = || CliError::new(format!("{field} must be a list of unique non-empty IDs"));
    let Some(Value::Array(items)) = value else {
        return Err(fail());
    };
    if items.len() > 1000 {
        return Err(fail());
    }
    let mut out: Vec<String> = Vec::new();
    for item in items {
        match item {
            Value::String(id) if !id.is_empty() && utf16_len(id) <= 500 => out.push(id.clone()),
            _ => return Err(fail()),
        }
    }
    if xpl_core::util::unique(out.iter()).len() != out.len() {
        return Err(fail());
    }
    Ok(out)
}

fn uuid(value: Option<&Value>) -> CliResult<String> {
    match value {
        Some(Value::String(id)) if UUID.is_match(id) => Ok(id.clone()),
        _ => Err(CliError::new("job and owner IDs must be UUIDs")),
    }
}

fn local(value: Option<&Value>) -> bool {
    let Some(Value::String(value)) = value else {
        return false;
    };
    !value.is_empty()
        && utf16_len(value) < 4096
        && !value.starts_with('/')
        && !value.contains('\\')
        && !value.contains('\0')
        && !value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

/// `Number.isFinite(Date.parse(value))` for the forms a ledger holds: the ISO dates and times of
/// `toISOString`, with or without the time, seconds, fraction and zone.
fn date(value: Option<&Value>) -> bool {
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:[+-](?-u:\d){6}|(?-u:\d){4})(?:-(?-u:\d){2}(?:-(?-u:\d){2})?)?(?:T(?-u:\d){2}:(?-u:\d){2}(?::(?-u:\d){2}(?:\.(?-u:\d)+)?)?(?:Z|[+-](?-u:\d){2}:(?-u:\d){2})?)?$",
        )
        .expect("a valid pattern")
    });
    let Some(Value::String(text)) = value else {
        return false;
    };
    if !ISO.is_match(text) {
        return false;
    }
    let number = |from: usize, to: usize| text.get(from..to).and_then(|n| n.parse::<u32>().ok());
    if text.starts_with(['+', '-']) {
        return true;
    }
    let month = number(5, 7).unwrap_or(1);
    let day = number(8, 10).unwrap_or(1);
    let hour = number(11, 13).unwrap_or(0);
    let minute = number(14, 16).unwrap_or(0);
    let second = if text.len() > 17 && text.as_bytes().get(16) == Some(&b':') {
        number(17, 19).unwrap_or(0)
    } else {
        0
    };
    (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && (hour < 24 || (hour == 24 && minute == 0 && second == 0))
        && minute < 60
        && second < 60
}

/// `Number.isSafeInteger(value)`.
fn safe_integer(value: Option<&Value>) -> Option<i64> {
    value
        .and_then(js_integer)
        .filter(|n| n.abs() <= MAX_SAFE_INTEGER)
}

fn text<'a>(job: &'a JsonMap, key: &str) -> &'a str {
    job.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `job.scope.kind === "answer"`.
fn is_answer(job: &JsonMap) -> bool {
    job.get("scope").and_then(|scope| scope.get("kind")) == Some(&Value::from("answer"))
}

fn scope_guide(job: &JsonMap) -> String {
    js_string(job.get("scope").and_then(|scope| scope.get("guide")))
}

fn state(job: &JsonMap) -> String {
    js_string(job.get("state"))
}

fn owner_field(job: &JsonMap, key: &str) -> Option<Value> {
    job.get("owner").and_then(|owner| owner.get(key)).cloned()
}

fn input_field<'a>(job: &'a JsonMap, key: &str) -> Option<&'a Value> {
    job.get("input").and_then(|input| input.get(key))
}

fn status_error(message: impl Into<String>, status: u16) -> CliError {
    CliError::new(message).extra("status", status)
}

/// `structuredClone(job.input)` of an answer job, typed.
fn answer_input(job: &JsonMap) -> CliResult<AnswerInput> {
    let expected: ArtifactIdentity =
        serde_json::from_value(input_field(job, "expected").cloned().unwrap_or(Value::Null))
            .map_err(|error| CliError::other(error.to_string()))?;
    let guide = match input_field(job, "guide") {
        Some(Value::Object(guide)) => Explainer(guide.clone()),
        _ => Explainer(JsonMap::new()),
    };
    Ok(AnswerInput {
        expected,
        index: js_string(input_field(job, "index")),
        request: parse_feedback_request(input_field(job, "request").unwrap_or(&Value::Null))?,
        guide,
        sources: parse_answer_sources(input_field(job, "sources").unwrap_or(&Value::Null))?,
    })
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// What changes while the service runs: `closed`, `fatal`, `pumping`, `wake`, `active`.
#[derive(Default)]
struct Flags {
    closed: bool,
    fatal: Option<String>,
    pumping: bool,
    wake: bool,
    active: Option<(String, AbortController)>,
}

pub struct RepositoryJobs {
    ctx: Ctx,
    instance_id: String,
    runner: Option<JobRunner>,
    answer_runner: Option<JobRunner>,
    path: String,
    flags: Mutex<Flags>,
    me: Weak<RepositoryJobs>,
}

type Ledger = Vec<JsonMap>;
/// `publish()` inside `mutate`: writes the ledger as it is now.
type Publish<'a> = &'a dyn Fn(&Ledger) -> CliResult<()>;

impl RepositoryJobs {
    fn flags(&self) -> MutexGuard<'_, Flags> {
        self.flags.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn available_with(&self, flags: &Flags) -> Availability {
        let any = self.runner.is_some() || self.answer_runner.is_some();
        Availability {
            available: any && !flags.closed && flags.fatal.is_none(),
            reason: flags.fatal.clone().or_else(|| {
                if flags.closed {
                    Some("Service job worker stopped.".to_string())
                } else if any {
                    None
                } else {
                    Some(UNAVAILABLE.to_string())
                }
            }),
        }
    }

    pub fn availability(&self) -> Availability {
        let flags = self.flags();
        self.available_with(&flags)
    }

    pub fn answer_availability(&self) -> Availability {
        let availability = self.availability();
        Availability {
            available: availability.available && self.answer_runner.is_some(),
            reason: if self.answer_runner.is_some() {
                availability.reason
            } else {
                Some(UNAVAILABLE.to_string())
            },
        }
    }

    fn check_paths(&self) -> CliResult<()> {
        let dir = dirname(&self.path);
        for path in [
            join(&[&self.ctx.root, ".explainer"]),
            dir.clone(),
            self.path.clone(),
            join(&[&dir, "instance.json"]),
        ] {
            if let Ok(info) = std::fs::symlink_metadata(&path) {
                if info.file_type().is_symlink()
                    || !realpath(&path)?.starts_with(&format!("{}/", self.ctx.root))
                {
                    return Err(CliError::new(
                        "job storage must stay inside its repository without symlinks",
                    ));
                }
            }
        }
        Ok(())
    }

    fn assert_owner(&self) -> CliResult<()> {
        self.check_paths()?;
        let path = join(&[&dirname(&self.path), "instance.json"]);
        let value = parse_json(&read_utf8(&path)?, &path)?;
        let instance = record(Some(&value))?;
        let field = |key: &str| instance.get(key);
        if field("schema") != Some(&Value::from("xpl-service-instance@1"))
            || field("root") != Some(&Value::from(self.ctx.root.clone()))
            || field("instanceId") != Some(&Value::from(self.instance_id.clone()))
            || !["starting", "running"].contains(&js_string(field("state")).as_str())
        {
            return Err(CliError::new(
                "job worker no longer owns this repository service",
            ));
        }
        Ok(())
    }

    fn read(&self) -> CliResult<Ledger> {
        self.check_paths()?;
        if std::fs::metadata(&self.path).is_err() {
            return Ok(Vec::new());
        }
        let value = parse_json(&read_utf8(&self.path)?, &self.path)?;
        let data = record(Some(&value))?;
        self.check_ledger(data).map_err(|error| {
            CliError::new(format!(
                "invalid job ledger; inspect {} before recovery: {}",
                self.path, error.message
            ))
        })
    }

    /// The `try` block of `read`.
    fn check_ledger(&self, data: &JsonMap) -> CliResult<Ledger> {
        let jobs = match data.get("jobs") {
            Some(Value::Array(jobs))
                if data.get("schema") == Some(&Value::from("xpl-jobs@1"))
                    && data.get("root") == Some(&Value::from(self.ctx.root.clone())) =>
            {
                jobs
            }
            _ => return Err(CliError::other("wrong schema or root")),
        };
        let mut out: Ledger = Vec::new();
        for value in jobs {
            let mut j = record(Some(value))?.clone();
            let id = uuid(j.get("id"))?;
            let scope = record(j.get("scope"))?.clone();
            let input = record(j.get("input"))?.clone();
            let expected = record(input.get("expected"))?.clone();
            strings(scope.get("include"), "include")?;
            let ids = strings(j.get("selectedRequestIds"), "selectedRequestIds")?;
            let kind = scope.get("kind");
            if kind == Some(&Value::from("answer")) {
                let request = parse_feedback_request(input.get("request").unwrap_or(&Value::Null))?;
                let sources = parse_answer_sources(input.get("sources").unwrap_or(&Value::Null))?;
                let expected: Option<ArtifactIdentity> =
                    serde_json::from_value(Value::Object(expected.clone())).ok();
                if !local(scope.get("guide"))
                    || !local(input.get("index"))
                    || ids.len() != 1
                    || ids[0] != request.id
                    || !same_feedback_context(request.context.as_ref(), expected.as_ref())
                    || !input.get("guide").is_some_and(Value::is_object)
                    || !matches!(j.get("contextReason"), Some(Value::Null | Value::String(_)))
                {
                    return Err(CliError::other("invalid answer snapshot"));
                }
                if j.get("result") != Some(&Value::Null) {
                    let mut with = match to_value(&request) {
                        Value::Object(map) => map,
                        _ => JsonMap::new(),
                    };
                    set_field(
                        &mut with,
                        "answers",
                        Value::Array(vec![j.get("result").cloned().unwrap_or(Value::Null)]),
                    );
                    let parsed = parse_feedback_request(&Value::Object(with))?;
                    let receipt = parsed
                        .answers
                        .as_ref()
                        .and_then(|answers| answers.first())
                        .cloned()
                        .ok_or_else(|| CliError::other("expected an answer"))?;
                    let checked = validate_feedback_answer(
                        &json!({ "text": receipt.text, "references": receipt.references }),
                        &request.id,
                        request.context.as_ref(),
                        &sources,
                        &id,
                        &receipt.at,
                    )?;
                    if xpl_core::util::json_stringify(&to_value(&checked))
                        != xpl_core::util::json_stringify(&to_value(&receipt))
                    {
                        return Err(CliError::other(
                            "answer receipt does not match recorded job identity or evidence",
                        ));
                    }
                }
                let input = record_mut(&mut j, "input")?;
                set_field(input, "sources", to_value(&sources));
                set_field(input, "request", to_value(&request));
            } else {
                uuid(input.get("revisionRunId"))?;
                let hash = |key: &str| matches!(expected.get(key), Some(Value::String(hash)) if !hash.is_empty());
                let requests = match input.get("requests") {
                    Some(Value::Array(requests)) => Some(requests),
                    _ => None,
                };
                if kind != Some(&Value::from("revision"))
                    || !local(scope.get("guide"))
                    || !local(input.get("index"))
                    || ids.is_empty()
                    || !hash("explainerHash")
                    || !hash("sourceHash")
                    || requests.is_none()
                {
                    return Err(CliError::other("invalid snapshot"));
                }
                let mut parsed: Vec<String> = Vec::new();
                for request in requests.into_iter().flatten() {
                    parsed.push(parse_feedback_request(request)?.id);
                }
                if parsed != ids {
                    return Err(CliError::other("selection does not match snapshot"));
                }
            }
            let attempt = safe_integer(j.get("attempt"));
            let progress = match j.get("progress") {
                Some(Value::Array(progress)) if progress.len() <= 100 => Some(progress.clone()),
                _ => None,
            };
            let error_ok = match j.get("error") {
                Some(Value::Null) => true,
                Some(Value::String(error)) => utf16_len(error) <= 5000,
                _ => false,
            };
            if !STATES.contains(&state(&j).as_str())
                || !j.get("state").is_some_and(Value::is_string)
                || !date(j.get("createdAt"))
                || !date(j.get("updatedAt"))
                || attempt.is_none_or(|attempt| attempt < 0)
                || !error_ok
                || progress.is_none()
            {
                return Err(CliError::other("invalid lifecycle"));
            }
            for p in progress.iter().flatten() {
                let entry = record(Some(p))?;
                let message_ok = matches!(entry.get("message"), Some(Value::String(message))
                    if !js_trim(message).is_empty() && utf16_len(message) <= 2000);
                if !date(entry.get("at")) || !message_ok {
                    return Err(CliError::other("invalid progress"));
                }
            }
            if j.get("owner") != Some(&Value::Null) {
                let owner = record(j.get("owner"))?;
                uuid(owner.get("instanceId"))?;
                uuid(owner.get("attemptId"))?;
                if let Some(process) = owner.get("process") {
                    let child = record(Some(process))?;
                    if safe_integer(child.get("groupId")).is_none_or(|id| id <= 1)
                        || !matches!(child.get("startTime"), Some(Value::String(start)) if START_TIME.is_match(start))
                    {
                        return Err(CliError::other("invalid process identity"));
                    }
                }
            }
            let job_state = state(&j);
            if job_state == "running"
                && (j.get("owner") == Some(&Value::Null) || attempt == Some(0))
            {
                return Err(CliError::other("running job has no owner"));
            }
            if j.get("result") != Some(&Value::Null)
                && (job_state != "completed"
                    || (kind != Some(&Value::from("answer"))
                        && record(j.get("result"))?.get("revisionRunId")
                            != input.get("revisionRunId")))
            {
                return Err(CliError::other("invalid proposal reference"));
            }
            if job_state == "completed" && j.get("result") == Some(&Value::Null) {
                return Err(CliError::other("completed job has no result"));
            }
            if let Some(cleanup) = j.get("cleanup") {
                let cleanup = record(Some(cleanup))?;
                let group = cleanup.get("groupId");
                let bad_group = group.is_some() && safe_integer(group).is_none_or(|id| id <= 1);
                let bad_start = cleanup.get("startTime").is_some()
                    && (group.is_none()
                        || !matches!(cleanup.get("startTime"), Some(Value::String(start)) if START_TIME.is_match(start)));
                if job_state != "failed" || bad_group || bad_start {
                    return Err(CliError::other("invalid cleanup barrier"));
                }
            }
            out.push(j);
        }
        let ids: Vec<&str> = out.iter().map(|j| text(j, "id")).collect();
        if xpl_core::util::unique(ids.iter()).len() != ids.len()
            || out.iter().filter(|j| state(j) == "running").count() > 1
        {
            return Err(CliError::other("duplicate IDs or conflicting running jobs"));
        }
        Ok(out)
    }

    fn ledger_file(&self, ledger: &Ledger) -> String {
        json_file(&json!({
            "schema": "xpl-jobs@1",
            "root": self.ctx.root,
            "jobs": ledger,
        }))
    }

    fn mutate<T>(
        &self,
        change: impl FnOnce(&mut Ledger, Publish<'_>) -> CliResult<T>,
    ) -> CliResult<T> {
        self.assert_owner()?;
        with_repository_lock(&self.ctx.root, &self.path, || {
            self.assert_owner()?;
            let mut ledger = self.read()?;
            let publish = |ledger: &Ledger| -> CliResult<()> {
                self.assert_owner()?;
                atomic_write(&self.path, &self.ledger_file(ledger))?;
                Ok(())
            };
            let result = change(&mut ledger, &publish)?;
            publish(&ledger)?;
            Ok(result)
        })
    }

    fn start(&self) -> CliResult<()> {
        self.mutate(|ledger, _| {
            for job in ledger.iter_mut() {
                if let Some(cleanup) = job
                    .get("cleanup")
                    .filter(|c| xpl_core::util::js_truthy(Some(c)))
                {
                    let cleanup: JobCleanup =
                        serde_json::from_value(cleanup.clone()).unwrap_or_default();
                    terminate_job_process(&cleanup, None)?;
                    xpl_core::util::delete_field(job, "cleanup");
                } else if let Some(process) = owner_field(job, "process").filter(|p| !p.is_null()) {
                    if owner_field(job, "instanceId") != Some(Value::from(self.instance_id.clone()))
                    {
                        let process: JobCleanup =
                            serde_json::from_value(process).unwrap_or_default();
                        terminate_job_process(&process, None)?;
                    }
                }
                if state(job) == "running" {
                    if owner_field(job, "instanceId") == Some(Value::from(self.instance_id.clone()))
                    {
                        return Err(CliError::new(
                            "this service instance already owns a running job",
                        ));
                    }
                    set_field(job, "state", Value::from("interrupted"));
                    set_field(
                        job,
                        "error",
                        Value::from(
                            "Service interrupted this attempt. Check its progress, then retry.",
                        ),
                    );
                    set_field(job, "updatedAt", Value::from(iso_now()));
                }
            }
            Ok(())
        })?;
        self.reconcile_answers()?;
        self.kick();
        Ok(())
    }

    fn guide(&self, name: &str) -> CliResult<String> {
        let loaded = load_explainer(&self.ctx, name)?;
        if !local(Some(&Value::from(loaded.rel.clone())))
            || !realpath(&loaded.abs)?.starts_with(&format!("{}/", self.ctx.root))
        {
            return Err(CliError::new("job guide must stay inside its repository"));
        }
        Ok(loaded.rel)
    }

    pub fn list(&self, name: &str) -> CliResult<Vec<JsonMap>> {
        let guide = self.guide(name)?;
        let mut jobs = Vec::new();
        for mut job in self.read()? {
            if scope_guide(&job) != guide || is_answer(&job) {
                continue;
            }
            let truthy = |key: &str| xpl_core::util::js_truthy(job.get(key));
            if truthy("result") && truthy("owner") {
                let run_id = js_string(input_field(&job, "revisionRunId"));
                let status = revision_status(&self.ctx, &run_id)?;
                let service_job = status.as_ref().and_then(|status| status.get("serviceJob"));
                let accepted = status
                    .as_ref()
                    .is_some_and(|status| status.get("state") == Some(&Value::from("done")))
                    && service_job.and_then(|s| s.get("id")) == job.get("id")
                    && service_job.and_then(|s| s.get("attemptId")).cloned()
                        == owner_field(&job, "attemptId");
                if let Some(Value::Object(result)) = job.get_mut("result") {
                    if accepted {
                        set_field(result, "accepted", Value::Bool(true));
                    } else {
                        xpl_core::util::delete_field(result, "accepted");
                    }
                }
            }
            jobs.push(job);
        }
        Ok(jobs)
    }

    pub fn get(&self, name: &str, id: &str) -> CliResult<JsonMap> {
        uuid(Some(&Value::from(id)))?;
        self.list(name)?
            .into_iter()
            .find(|j| text(j, "id") == id)
            .ok_or_else(|| status_error("unknown job for this guide", 404))
    }

    fn lookup(&self, name: &str, id: &str) -> CliResult<JsonMap> {
        uuid(Some(&Value::from(id)))?;
        let guide = self.guide(name)?;
        self.read()?
            .into_iter()
            .find(|j| text(j, "id") == id && scope_guide(j) == guide)
            .ok_or_else(|| status_error("unknown job for this guide", 404))
    }

    fn reconcile_answers(&self) -> CliResult<()> {
        for job in self.read()? {
            if is_answer(&job)
                && state(&job) == "completed"
                && xpl_core::util::js_truthy(job.get("result"))
            {
                let request =
                    parse_feedback_request(input_field(&job, "request").unwrap_or(&Value::Null))?;
                let answer: FeedbackAnswer =
                    serde_json::from_value(job.get("result").cloned().unwrap_or(Value::Null))
                        .map_err(|error| CliError::other(error.to_string()))?;
                record_answer(&self.ctx.root, &request, &answer, None)?;
            }
        }
        Ok(())
    }

    fn context_reason(&self, guide: &str, job: &JsonMap) -> CliResult<Value> {
        let input = answer_input(job)?;
        Ok(answer_context_reason(&self.ctx, guide, &input).map_or(Value::Null, Value::from))
    }

    pub fn list_answers(&self, name: &str) -> CliResult<Vec<JsonMap>> {
        let guide = self.guide(name)?;
        self.reconcile_answers()?;
        let mut jobs: Vec<JsonMap> = self
            .read()?
            .into_iter()
            .filter(|j| is_answer(j) && scope_guide(j) == guide)
            .collect();
        for job in &mut jobs {
            let reason = self.context_reason(&guide, job)?;
            set_field(job, "contextReason", reason);
        }
        Ok(jobs)
    }

    pub fn get_answer(&self, name: &str, id: &str) -> CliResult<JsonMap> {
        let mut job = self.lookup(name, id)?;
        if !is_answer(&job) {
            return Err(status_error("unknown answer job for this guide", 404));
        }
        self.reconcile_answers()?;
        let reason = self.context_reason(&scope_guide(&job), &job)?;
        set_field(&mut job, "contextReason", reason);
        Ok(job)
    }

    pub fn submit_answer(&self, name: &str, submission: &JsonMap) -> CliResult<JsonMap> {
        let id = uuid(submission.get("id"))?;
        let request_id = match submission.get("requestId") {
            Some(Value::String(r)) if !r.is_empty() && utf16_len(r) <= 200 => r.clone(),
            _ => {
                return Err(CliError::new(
                    "answer submission requires a stable requestId",
                ))
            }
        };
        let guide = self.guide(name)?;
        let result = self.mutate(|ledger, _| {
            if let Some(existing) = ledger.iter().find(|j| text(j, "id") == id) {
                let request = input_field(existing, "request").and_then(|r| r.get("id"));
                if !is_answer(existing)
                    || scope_guide(existing) != guide
                    || request != Some(&Value::from(request_id.clone()))
                {
                    return Err(status_error(
                        "job ID already used for a different question",
                        409,
                    ));
                }
                return Ok(existing.clone());
            }
            let previous = ledger.iter().find(|j| {
                is_answer(j)
                    && input_field(j, "request").and_then(|r| r.get("id"))
                        == Some(&Value::from(request_id.clone()))
            });
            if let Some(previous) = previous {
                if scope_guide(previous) != guide {
                    return Err(status_error(
                        "question already has an answer job for a different guide",
                        409,
                    ));
                }
                return Ok(previous.clone());
            }
            self.require_runner(true)?;
            let input = select_answer(&self.ctx, &resolve(&self.ctx.root, &guide), &request_id)?;
            let at = iso_now();
            let job = json!({
                "id": id,
                "scope": { "kind": "answer", "guide": guide, "include": [] },
                "selectedRequestIds": [request_id],
                "input": input.to_value(),
                "state": "queued",
                "createdAt": at,
                "updatedAt": at,
                "attempt": 0,
                "owner": null,
                "progress": [],
                "error": null,
                "result": null,
                "contextReason": null,
            });
            let Value::Object(job) = job else {
                unreachable!("an object literal")
            };
            ledger.push(job.clone());
            Ok(job)
        })?;
        self.kick();
        Ok(result)
    }

    fn require_runner(&self, answer: bool) -> CliResult<()> {
        let availability = self.availability();
        let runner = if answer {
            self.answer_runner.is_some()
        } else {
            self.runner.is_some()
        };
        if !availability.available || !runner {
            return Err(status_error(
                availability
                    .reason
                    .unwrap_or_else(|| UNAVAILABLE.to_string()),
                503,
            ));
        }
        Ok(())
    }

    pub fn submit(&self, name: &str, submission: &JsonMap) -> CliResult<JsonMap> {
        let id = uuid(submission.get("id"))?;
        let ids = strings(submission.get("selectedRequestIds"), "selectedRequestIds")?;
        if ids.is_empty() {
            return Err(CliError::new("select at least one request ID"));
        }
        let include = match submission.get("include") {
            None | Some(Value::Null) => Vec::new(),
            given => strings(given, "include")?,
        };
        let guide = self.guide(name)?;
        let result = self.mutate(|ledger, _| {
            if self.flags().closed {
                return Err(CliError::new("Service job worker stopped."));
            }
            if let Some(existing) = ledger.iter().find(|j| text(j, "id") == id) {
                let same = |given: Option<&Value>, wanted: &[String]| {
                    given.map(xpl_core::util::json_stringify)
                        == Some(xpl_core::util::json_stringify(&json!(wanted)))
                };
                if is_answer(existing)
                    || scope_guide(existing) != guide
                    || !same(existing.get("selectedRequestIds"), &ids)
                    || !same(
                        existing.get("scope").and_then(|s| s.get("include")),
                        &include,
                    )
                {
                    return Err(status_error(
                        "job ID already used for a different selection",
                        409,
                    ));
                }
                return Ok(existing.clone());
            }
            self.require_runner(false)?;
            let assert_current = || self.assert_owner();
            let selected = select_revision(
                &self.ctx,
                &resolve(&self.ctx.root, &guide),
                &ids,
                &include,
                Some(&SelectingJob {
                    id: id.clone(),
                    assert_current: &assert_current,
                }),
            )?;
            let mut requests = Vec::new();
            for request in xpl_core::util::arr(selected.data.get("requests")) {
                requests.push(to_value(&parse_feedback_request(request)?));
            }
            let at = iso_now();
            let job = json!({
                "id": id,
                "scope": { "kind": "revision", "guide": guide, "include": include },
                "selectedRequestIds": ids,
                "input": {
                    "revisionRunId": selected.data.get("runId").cloned().unwrap_or(Value::Null),
                    "expected": selected.data.get("expected").cloned().unwrap_or(Value::Null),
                    "index": selected.data.get("index").cloned().unwrap_or(Value::Null),
                    "requests": requests,
                },
                "state": "queued",
                "createdAt": at,
                "updatedAt": at,
                "attempt": 0,
                "owner": null,
                "progress": [],
                "error": null,
                "result": null,
            });
            let Value::Object(job) = job else {
                unreachable!("an object literal")
            };
            ledger.push(job.clone());
            Ok(job)
        })?;
        self.kick();
        Ok(result)
    }

    fn fresh(&self, job: &JsonMap) -> CliResult<()> {
        let loaded = load_explainer(&self.ctx, &resolve(&self.ctx.root, &scope_guide(job)))?;
        let mut ctx = self.ctx.clone();
        ctx.index_option = Some(resolve(
            &self.ctx.root,
            &js_string(input_field(job, "index")),
        ));
        let ws = open_workspace(
            &ctx,
            OpenOptions {
                explainer: Some(&loaded),
                skip_explainer_index: true,
                require_fresh_index: true,
                defer_stale_warning: true,
                ..OpenOptions::default()
            },
        )?;
        let expected: Option<ArtifactIdentity> =
            serde_json::from_value(input_field(job, "expected").cloned().unwrap_or(Value::Null))
                .ok();
        if ws.stale.is_some()
            || !same_feedback_context(
                Some(&artifact_identity(&loaded.explainer, ws.model.index())),
                expected.as_ref(),
            )
        {
            return Err(CliError::new(
                "job source or explanation changed; submit a new selection after reindexing",
            ));
        }
        let stored = read_requests(&self.ctx.root);
        if let Some(error) = stored.error {
            return Err(CliError::new(error));
        }
        for request in xpl_core::util::arr(input_field(job, "requests")) {
            let request = parse_feedback_request(request)?;
            let saved = stored.requests.iter().find(|r| r.id == request.id);
            if saved.is_none_or(|saved| {
                !same_feedback_content(saved, &request)
                    || saved.outcome.revision != request.outcome.revision
            }) {
                return Err(CliError::new(format!(
                    "selected request {} changed; submit a new selection",
                    request.id
                )));
            }
        }
        Ok(())
    }

    pub fn retry(
        &self,
        name: &str,
        id: &str,
        expected_attempt: Option<&Value>,
    ) -> CliResult<JsonMap> {
        let expected = match expected_attempt {
            Some(value @ Value::Number(_)) => safe_integer(Some(value)).filter(|n| *n >= 0),
            _ => None,
        };
        let Some(expected) = expected else {
            return Err(CliError::new(
                "retry requires a non-negative expectedAttempt from the inspected job",
            ));
        };
        let selected = self.lookup(name, id)?;
        let result = self.mutate(|ledger, _| {
            let job = ledger
                .iter_mut()
                .find(|j| text(j, "id") == text(&selected, "id"))
                .ok_or_else(|| CliError::other("the selected job is gone"))?;
            let attempt = safe_integer(job.get("attempt")).unwrap_or(0);
            if expected < attempt {
                return Ok(job.clone());
            }
            if expected > attempt {
                return Err(status_error(
                    "retry expectedAttempt is ahead of this job",
                    409,
                ));
            }
            let current = state(job);
            if current == "queued" || current == "running" {
                return Ok(job.clone());
            }
            if current != "failed" && current != "interrupted" {
                return Err(status_error(
                    format!("cannot retry {current} job; submit a new selection"),
                    409,
                ));
            }
            self.require_runner(is_answer(job))?;
            if !is_answer(job) {
                self.fresh(job)?;
            }
            set_field(job, "state", Value::from("queued"));
            set_field(job, "owner", Value::Null);
            set_field(job, "error", Value::Null);
            set_field(job, "result", Value::Null);
            set_field(job, "updatedAt", Value::from(iso_now()));
            Ok(job.clone())
        })?;
        self.kick();
        Ok(result)
    }

    /// Ledger ownership and attempt fence enclose #30's journal, guide and selected-outcome locks.
    pub fn review(&self, name: &str, id: &str, action: &JobReview) -> CliResult<Value> {
        let selected = self.get(name, id)?;
        uuid(Some(&Value::from(action.attempt_id.clone())))?;
        self.mutate(|ledger, _| {
            let job = ledger
                .iter()
                .find(|j| text(j, "id") == text(&selected, "id") && !is_answer(j))
                .ok_or_else(|| CliError::other("the selected job is gone"))?;
            let truthy = |key: &str| xpl_core::util::js_truthy(job.get(key));
            if state(job) != "completed" || !truthy("result") || !truthy("owner") {
                return Err(status_error(
                    format!("cannot review {} job", state(job)),
                    409,
                ));
            }
            let attempt_id = js_string(owner_field(job, "attemptId").as_ref());
            if attempt_id != action.attempt_id {
                return Err(status_error("job attempt changed; reload its review", 409));
            }
            let decisions = action.decisions.as_ref().map(|_| {
                join(&[
                    &dirname(&self.path),
                    &format!("decisions-{attempt_id}.json"),
                ])
            });
            if let (Some(path), Some(value)) = (&decisions, &action.decisions) {
                atomic_write(path, &json_file(value))?;
            }
            let assert_current = || self.assert_owner();
            let review = continue_revision(
                &self.ctx,
                &resolve(&self.ctx.root, &scope_guide(job)),
                &js_string(job.get("result").and_then(|r| r.get("revisionRunId"))),
                RevisionAction {
                    decisions,
                    accept: action.accept,
                    review_token: action.review_token.clone(),
                    service_job: Some(ContinuingJob {
                        id: text(job, "id").to_string(),
                        attempt_id,
                    }),
                    assert_current: Some(&assert_current),
                    ..RevisionAction::default()
                },
            )?;
            Ok(Value::Object(review.data))
        })
    }

    pub fn fence(&self, name: &str, id: &str, to: &str) -> CliResult<JsonMap> {
        let selected = self.lookup(name, id)?;
        let result = self.mutate(|ledger, _| {
            let job = ledger
                .iter_mut()
                .find(|j| text(j, "id") == text(&selected, "id"))
                .ok_or_else(|| CliError::other("the selected job is gone"))?;
            let current = state(job);
            if current == "cancelled" || current == "superseded" {
                return Ok(job.clone());
            }
            if is_answer(job) && current == "completed" {
                return Err(status_error("completed answer history is immutable", 409));
            }
            if !is_answer(job) {
                let revision =
                    revision_status(&self.ctx, &js_string(input_field(job, "revisionRunId")))?;
                if revision.is_some_and(|revision| {
                    ["committing", "committed", "done"]
                        .contains(&js_string(revision.get("state")).as_str())
                }) {
                    return Err(status_error(
                        "acceptance has started; recover acceptance before submitting new work",
                        409,
                    ));
                }
            }
            self.abort_active(id);
            // A terminal fence cannot erase an unresolved cleanup barrier.
            if xpl_core::util::js_truthy(job.get("cleanup")) {
                return Ok(job.clone());
            }
            if current == "running" && !self.drain(job)? {
                return Ok(job.clone());
            }
            set_field(job, "state", Value::from(to));
            set_field(job, "result", Value::Null);
            set_field(job, "error", Value::Null);
            set_field(job, "updatedAt", Value::from(iso_now()));
            Ok(job.clone())
        })?;
        self.abort_active(id);
        Ok(result)
    }

    /// `if (this.active?.id === id) this.active.abort.abort()`.
    fn abort_active(&self, id: &str) {
        if let Some((active, abort)) = &self.flags().active {
            if active == id {
                abort.abort();
            }
        }
    }

    fn kick(&self) {
        let Some(me) = self.me.upgrade() else {
            return;
        };
        {
            let mut flags = self.flags();
            if !self.available_with(&flags).available {
                return;
            }
            flags.wake = true;
            if flags.pumping {
                return;
            }
            flags.pumping = true;
        }
        std::thread::spawn(move || loop {
            if let Err(error) = me.pump() {
                me.flags().fatal = Some(format!(
                    "Job scheduler stopped: {} Inspect service state and restart after recovery.",
                    error.message
                ));
            }
            let mut flags = me.flags();
            flags.pumping = false;
            if !flags.wake || !me.available_with(&flags).available {
                break;
            }
            flags.pumping = true;
        });
    }

    fn drain(&self, job: &mut JsonMap) -> CliResult<bool> {
        let Some(process) =
            owner_field(job, "process").filter(|p| xpl_core::util::js_truthy(Some(p)))
        else {
            return Ok(true);
        };
        let process: JobCleanup = serde_json::from_value(process).unwrap_or_default();
        match terminate_job_process(&process, None) {
            Ok(()) => Ok(true),
            Err(error) => {
                self.cleanup_failed(job, error)?;
                Ok(false)
            }
        }
    }

    fn cleanup_failed(&self, job: &mut JsonMap, error: CliError) -> CliResult<()> {
        if !error.is_cli() || error.extra_code() != Some("JOB_PROCESS_CLEANUP") {
            return Err(error);
        }
        let process = owner_field(job, "process");
        let group_id = match error.extra.get("groupId") {
            None | Some(Value::Null) => process.as_ref().and_then(|p| p.get("groupId")).cloned(),
            given => given.cloned(),
        };
        let start_time = match error.extra.get("startTime") {
            None | Some(Value::Null) => process.as_ref().and_then(|p| p.get("startTime")).cloned(),
            given => given.cloned(),
        };
        let mut cleanup = JsonMap::new();
        if let Some(group_id @ Value::Number(_)) = group_id {
            cleanup.insert("groupId".to_string(), group_id);
        }
        if let Some(start_time @ Value::String(_)) = start_time {
            cleanup.insert("startTime".to_string(), start_time);
        }
        set_field(job, "cleanup", Value::Object(cleanup));
        set_field(job, "state", Value::from("failed"));
        set_field(job, "result", Value::Null);
        let message = js_slice(&error.message, 0, Some(5000)).to_string();
        set_field(job, "error", Value::from(message.clone()));
        set_field(job, "updatedAt", Value::from(iso_now()));
        self.flags().fatal = Some(format!(
            "Job scheduler stopped: {message} Inspect service state and restart after recovery."
        ));
        Ok(())
    }

    /// `update(change)` of `pump`: changes the running attempt of `job` only, or answers false.
    fn update(
        &self,
        job: &JsonMap,
        change: &mut dyn FnMut(&mut Ledger, usize, Publish<'_>) -> CliResult<()>,
    ) -> CliResult<bool> {
        if self.flags().closed {
            return Ok(false);
        }
        let attempt_id = owner_field(job, "attemptId");
        self.mutate(|ledger, publish| {
            let Some(at) = ledger.iter().position(|j| text(j, "id") == text(job, "id")) else {
                return Err(CliError::other("the running job is gone"));
            };
            let current = &ledger[at];
            if state(current) != "running"
                || owner_field(current, "instanceId") != Some(Value::from(self.instance_id.clone()))
                || owner_field(current, "attemptId") != attempt_id
            {
                return Ok(false);
            }
            change(ledger, at, publish)?;
            set_field(&mut ledger[at], "updatedAt", Value::from(iso_now()));
            Ok(true)
        })
    }

    fn pump(&self) -> CliResult<()> {
        while self.availability().available {
            self.flags().wake = false;
            let job = self.mutate(|ledger, _| {
                if !self.availability().available {
                    return Ok(None);
                }
                if ledger.iter().any(|j| state(j) == "running") {
                    return Ok(None);
                }
                let next = ledger.iter_mut().find(|j| {
                    state(j) == "queued"
                        && if is_answer(j) {
                            self.answer_runner.is_some()
                        } else {
                            self.runner.is_some()
                        }
                });
                let Some(next) = next else {
                    return Ok(None);
                };
                set_field(next, "state", Value::from("running"));
                let attempt = safe_integer(next.get("attempt")).unwrap_or(0) + 1;
                set_field(next, "attempt", Value::from(attempt));
                set_field(
                    next,
                    "owner",
                    json!({ "instanceId": self.instance_id, "attemptId": random_uuid() }),
                );
                set_field(next, "updatedAt", Value::from(iso_now()));
                Ok(Some(next.clone()))
            })?;
            let Some(job) = job else {
                return Ok(());
            };
            let abort = AbortController::new();
            self.flags().active = Some((text(&job, "id").to_string(), abort.clone()));
            let outcome = self.attempt(&job, &abort.signal);
            if let Err(error) = outcome {
                let mut error = Some(error);
                let updated = self.update(&job, &mut |ledger, at, _| {
                    let current = &mut ledger[at];
                    let Some(error) = error.take() else {
                        return Ok(());
                    };
                    if error.is_cli() && error.extra_code() == Some("JOB_PROCESS_CLEANUP") {
                        return self.cleanup_failed(current, error);
                    }
                    set_field(current, "state", Value::from("failed"));
                    set_field(
                        current,
                        "error",
                        Value::from(js_slice(&error.message, 0, Some(5000)).to_string()),
                    );
                    Ok(())
                });
                self.flags().active = None;
                updated?;
            } else {
                self.flags().active = None;
            }
        }
        Ok(())
    }

    /// The `try` block of `pump`: one attempt of one job.
    fn attempt(&self, job: &JsonMap, signal: &AbortSignal) -> CliResult<()> {
        let answering = is_answer(job);
        if !answering {
            self.fresh(job)?;
        }
        // Cancellation can win the claim before the invocation's abort controller exists.
        if self.flags().closed
            || state(&self.lookup(&scope_guide(job), text(job, "id"))?) != "running"
        {
            return Ok(());
        }
        let progress = |message: &str| -> CliResult<()> {
            if js_trim(message).is_empty() || utf16_len(message) > 2000 {
                return Err(CliError::new(
                    "progress must be non-empty text of at most 2000 characters",
                ));
            }
            self.update(job, &mut |ledger, at, _| {
                let current = &mut ledger[at];
                let mut list = xpl_core::util::arr(current.get("progress")).to_vec();
                list.push(json!({ "at": iso_now(), "message": message }));
                let from = list.len().saturating_sub(100);
                set_field(current, "progress", Value::Array(list[from..].to_vec()));
                Ok(())
            })?;
            Ok(())
        };
        let started = |process: &JobProcess| -> CliResult<()> {
            if signal.aborted() {
                return Err(CliError::other("This operation was aborted"));
            }
            let owned = self.update(job, &mut |ledger, at, _| {
                if let Some(Value::Object(owner)) = ledger[at].get_mut("owner") {
                    set_field(owner, "process", to_value(process));
                }
                Ok(())
            })?;
            if !owned {
                return Err(CliError::new(
                    "Claude attempt no longer owns this job; process discarded.",
                ));
            }
            Ok(())
        };
        let runner = if answering {
            self.answer_runner.clone()
        } else {
            self.runner.clone()
        };
        let Some(runner) = runner else {
            return Ok(());
        };
        let result = runner(job, signal, &progress, &started)?;
        if !answering {
            let run_id = record(Some(&result))?.get("revisionRunId");
            if run_id != input_field(job, "revisionRunId") {
                return Err(CliError::new(
                    "runner result does not match the selected revision",
                ));
            }
        }
        let attempt_id = js_string(owner_field(job, "attemptId").as_ref());
        self.update(job, &mut |ledger, at, publish| {
            if is_answer(&ledger[at]) {
                let input = answer_input(&ledger[at])?;
                let answer = validate_feedback_answer(
                    &result,
                    &input.request.id,
                    input.request.context.as_ref(),
                    &input.sources,
                    text(&ledger[at], "id"),
                    &iso_now(),
                )?;
                let context_reason =
                    answer_context_reason(&self.ctx, &scope_guide(&ledger[at]), &input);
                let mut commit = || -> CliResult<()> {
                    let current = &mut ledger[at];
                    set_field(current, "result", to_value(&answer));
                    set_field(
                        current,
                        "contextReason",
                        context_reason.clone().map_or(Value::Null, Value::from),
                    );
                    set_field(current, "state", Value::from("completed"));
                    set_field(current, "updatedAt", Value::from(iso_now()));
                    publish(ledger)
                };
                return record_answer(&self.ctx.root, &input.request, &answer, Some(&mut commit));
            }
            if let Some(proposals) = result.get("proposals") {
                let proposal = join(&[&dirname(&self.path), &format!("proposal-{attempt_id}.json")]);
                atomic_write(&proposal, &json_file(proposals))?;
                let assert_current = || -> CliResult<()> {
                    self.assert_owner()?;
                    if signal.aborted() {
                        return Err(CliError::other("This operation was aborted"));
                    }
                    Ok(())
                };
                let review = continue_revision(
                    &self.ctx,
                    &resolve(&self.ctx.root, &scope_guide(job)),
                    &js_string(input_field(&ledger[at], "revisionRunId")),
                    RevisionAction {
                        proposal: Some(proposal),
                        service_job: Some(ContinuingJob {
                            id: text(job, "id").to_string(),
                            attempt_id: attempt_id.clone(),
                        }),
                        assert_current: Some(&assert_current),
                        ..RevisionAction::default()
                    },
                )?;
                if !review.readiness.as_ref().is_some_and(|r| r.ready) {
                    return Err(CliError::new(
                        "Claude proposal is not ready for review; inspect xpl revise --run and repair the reported readiness blockers.",
                    ));
                }
            }
            let current = &mut ledger[at];
            set_field(current, "state", Value::from("completed"));
            let run_id = input_field(current, "revisionRunId").cloned().unwrap_or(Value::Null);
            set_field(current, "result", json!({ "revisionRunId": run_id }));
            Ok(())
        })?;
        self.reconcile_answers()
    }

    pub fn close(&self) -> CliResult<()> {
        self.mutate(|ledger, _| {
            {
                let mut flags = self.flags();
                flags.closed = true;
                if let Some((_, abort)) = &flags.active {
                    abort.abort();
                }
            }
            for job in ledger.iter_mut() {
                if state(job) == "running"
                    && owner_field(job, "instanceId") == Some(Value::from(self.instance_id.clone()))
                {
                    if !self.drain(job)? {
                        continue;
                    }
                    set_field(job, "state", Value::from("interrupted"));
                    set_field(
                        job,
                        "error",
                        Value::from(
                            "Service stopped during this attempt. Retry after the restart.",
                        ),
                    );
                    set_field(job, "updatedAt", Value::from(iso_now()));
                }
            }
            Ok(())
        })?;
        if let Some((_, abort)) = &self.flags().active {
            abort.abort();
        }
        Ok(())
    }
}

pub fn open_jobs(
    ctx: &Ctx,
    instance_id: &str,
    runner: Option<JobRunner>,
    answer_runner: Option<JobRunner>,
) -> CliResult<Arc<RepositoryJobs>> {
    let root = realpath(&ctx.root)?;
    // Jobs resolve repository-owned paths, rather than command-line paths relative to the caller.
    let mut ctx = ctx.clone();
    ctx.root = root.clone();
    ctx.cwd = root.clone();
    uuid(Some(&Value::from(instance_id)))?;
    let jobs = Arc::new_cyclic(|me| RepositoryJobs {
        path: join(&[&root, ".explainer", "service", "jobs.json"]),
        ctx,
        instance_id: instance_id.to_string(),
        runner,
        answer_runner,
        flags: Mutex::new(Flags::default()),
        me: me.clone(),
    });
    jobs.start()?;
    Ok(jobs)
}
