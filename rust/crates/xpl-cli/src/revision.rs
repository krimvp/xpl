//! Port of `packages/cli/src/revision.ts`.
//!
//! Explicit revision journals join a reviewed artifact commit to selected, retryable feedback outcomes.
//!
//! The journal (`.explainer/revisions/<run>/run.json`) is a [`Revision`]: the JSON object as read, changed with
//! `set_field` and `delete_field` as TypeScript changes its object, so the file keeps the key order its history
//! gave it (Decision 1). Its requests are also kept typed. A review packet is a [`RevisionReview`]: the object
//! TypeScript returns, plus its issues and readiness typed for the text output.
//!
//! The callbacks of the job service (`assertCurrent`) are closures that return `CliResult<()>`: an `Err` is a
//! throw.

use indexmap::IndexMap;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::util::{
    arr, delete_field, js_string, js_trim, js_truthy, json_stringify, set_field, str_field,
    utf16_len, JsonMap,
};
use xpl_core::{
    apply_patch, artifact_identity, base_file_of, base_path_of, check_readiness, collect_anchors,
    feedback_context_reason, parse_feedback_request, parse_id, referenced_files,
    reresolve_explainer, same_feedback_content, same_feedback_context, Actor, ApplyOptions,
    ArtifactIdentity, Explainer, FeedbackRequest, FeedbackStatus, Issue, IssueCode, ParsedId,
    ReadinessOptions, ReadinessReport, ReadinessScope, ReferencedFilesOptions, ResolveOptions,
};
use xpl_indexer::repository_directory_identities;

use crate::commands::apply::{explainer_file, with_locked_explainer};
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::fsutil::{
    atomic_write, display_path, fs_error, json_file, parse_json, read_text_file,
    with_repository_lock,
};
use crate::node_path::{join, resolve};
use crate::repo::{load_explainer, open_workspace, LoadedExplainer, OpenOptions, Workspace};
use crate::requests::{read_requests, record_outcomes, RequestOutcomeUpdate};

/// A callback of the job service that throws when the job is no longer current.
pub type AssertCurrent<'a> = &'a dyn Fn() -> CliResult<()>;

/// The journal of a run: the object as read or built, and its requests, parsed.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision {
    pub data: JsonMap,
    pub requests: Vec<FeedbackRequest>,
}

impl Revision {
    fn str(&self, key: &str) -> Option<&str> {
        self.data.get(key).and_then(Value::as_str)
    }

    fn state(&self) -> &str {
        self.str("state").unwrap_or_default()
    }

    fn run_id(&self) -> String {
        js_string(self.data.get("runId"))
    }

    fn expected(&self) -> ArtifactIdentity {
        identity(self.data.get("expected"))
    }

    fn explainer(&self, key: &str) -> CliResult<Explainer> {
        match self.data.get(key) {
            Some(Value::Object(map)) => Ok(Explainer(map.clone())),
            _ => Err(CliError::other(format!(
                "Cannot read properties of undefined (reading '{key}')"
            ))),
        }
    }

    fn list(&self, key: &str) -> &[Value] {
        arr(self.data.get(key))
    }

    fn service_job(&self) -> Option<&Value> {
        self.data
            .get("serviceJob")
            .filter(|job| js_truthy(Some(job)))
    }

    fn decision(&self, id: &str) -> Option<&Value> {
        self.list("decisions")
            .iter()
            .find(|d| str_field(d, "id") == Some(id))
    }

    fn accepted(&self) -> Vec<&Value> {
        self.list("decisions")
            .iter()
            .filter(|d| str_field(d, "status") == Some("addressed"))
            .collect()
    }

    fn set(&mut self, key: &str, value: Value) {
        set_field(&mut self.data, key, value);
    }

    fn file(&self) -> Value {
        Value::Object(self.data.clone())
    }
}

/// An `ArtifactIdentity` as a journal holds it.
fn identity(value: Option<&Value>) -> ArtifactIdentity {
    ArtifactIdentity {
        explainer_hash: js_string(value.and_then(|v| v.get("explainerHash"))),
        source_hash: js_string(value.and_then(|v| v.get("sourceHash"))),
    }
}

fn identity_value(identity: &ArtifactIdentity) -> Value {
    serde_json::to_value(identity).unwrap_or_default()
}

fn requests_value(requests: &[FeedbackRequest]) -> Value {
    serde_json::to_value(requests).unwrap_or_default()
}

fn path_for(ctx: &Ctx, run_id: &str) -> CliResult<String> {
    let valid = (1..=100).contains(&run_id.len())
        && run_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err(CliError::new("invalid revision run ID"));
    }
    Ok(join(&[
        &ctx.root,
        ".explainer",
        "revisions",
        run_id,
        "run.json",
    ]))
}

fn assert_revision_location(ctx: &Ctx, run_id: Option<&str>) -> CliResult<()> {
    let source_directories = repository_directory_identities(&ctx.root)?;
    let directory = join(&[&ctx.root, ".explainer"]);
    let mut paths = vec![directory.clone(), join(&[&directory, "revisions"])];
    if let Some(run_id) = run_id {
        paths.push(join(&[&directory, "revisions", run_id]));
    }
    for path in paths {
        let info = match std::fs::metadata(&path) {
            Ok(info) => info,
            Err(error) => {
                let error = fs_error(&error, "stat", &path);
                if error.code == "ENOENT" {
                    return Ok(());
                }
                return Err(error.into());
            }
        };
        if let Some(alias) = source_directories.get(&dev_ino(&info)) {
            return Err(CliError::new(format!(
                "{} aliases repository directory {alias}; revision journals cannot be written into source",
                display_path(&ctx.root, &path)
            )));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn dev_ino(info: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", info.dev(), info.ino())
}

#[cfg(not(unix))]
fn dev_ino(_info: &std::fs::Metadata) -> String {
    String::new()
}

fn input(ctx: &Ctx, file: &str) -> CliResult<Value> {
    let path = resolve(&ctx.cwd, file);
    parse_json(&read_text_file(&path, "revision input")?, &path)
}

fn object(value: Option<&Value>) -> CliResult<&JsonMap> {
    match value {
        Some(Value::Object(map)) => Ok(map),
        _ => Err(CliError::new("expected an object")),
    }
}

fn array(value: Option<&Value>) -> CliResult<&[Value]> {
    match value {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(CliError::new("revision input must be a JSON array")),
    }
}

fn nonempty<'a>(value: Option<&'a Value>, field: &str) -> CliResult<&'a str> {
    match value {
        Some(Value::String(text)) if !js_trim(text).is_empty() && utf16_len(text) <= 5000 => {
            Ok(text)
        }
        _ => Err(CliError::new(format!(
            "{field} must be non-empty text of at most 5000 characters"
        ))),
    }
}

fn selected<'r>(revision: &'r Revision, id: Option<&Value>) -> CliResult<&'r FeedbackRequest> {
    revision
        .requests
        .iter()
        .find(|r| id.and_then(Value::as_str) == Some(r.id.as_str()))
        .ok_or_else(|| CliError::new(format!("unknown selected request ID {}", js_string(id))))
}

fn unique<S: AsRef<str>>(ids: &[S]) -> CliResult<()> {
    let mut seen = std::collections::HashSet::new();
    if !ids.iter().all(|id| seen.insert(id.as_ref())) {
        return Err(CliError::new("duplicate selected request IDs"));
    }
    Ok(())
}

fn queue(ctx: &Ctx) -> CliResult<Vec<FeedbackRequest>> {
    let stored = read_requests(&ctx.root);
    match stored.error {
        Some(error) => Err(CliError::new(error)),
        None => Ok(stored.requests),
    }
}

fn fresh_workspace(
    ctx: &Ctx,
    loaded: &LoadedExplainer,
    index: Option<&str>,
) -> CliResult<Workspace> {
    let mut env = ctx.clone();
    if let Some(index) = index.filter(|index| !index.is_empty()) {
        env.index_option = Some(index.to_string());
    }
    let ws = open_workspace(
        &env,
        OpenOptions {
            explainer: Some(loaded),
            skip_explainer_index: true,
            defer_stale_warning: true,
            require_fresh_index: true,
            ..OpenOptions::default()
        },
    )?;
    if let Some(stale) = &ws.stale {
        return Err(CliError::new(format!(
            "{} Reindex and start a new revision selection; existing requests remain retryable.",
            stale.message
        )));
    }
    Ok(ws)
}

/// The job of the service that selects a run: its id, and the guard that throws once it is not current.
pub struct SelectingJob<'a> {
    pub id: String,
    pub assert_current: AssertCurrent<'a>,
}

/// Selection does not modify the guide. The old artifact and original requests remain in the journal.
pub fn select_revision(
    ctx: &Ctx,
    name: &str,
    ids: &[String],
    include: &[String],
    service_job: Option<&SelectingJob<'_>>,
) -> CliResult<RevisionReview> {
    assert_revision_location(ctx, None)?;
    unique(ids)?;
    if ids.is_empty() || ids.iter().any(String::is_empty) {
        return Err(CliError::new("select at least one immutable request ID"));
    }
    let assert_current = || -> CliResult<()> {
        match service_job {
            Some(job) => (job.assert_current)(),
            None => Ok(()),
        }
    };
    with_locked_explainer(ctx, name, |loaded, _save| {
        assert_current()?;
        let ws = fresh_workspace(ctx, loaded, None)?;
        let stored = queue(ctx)?;
        let requests = ids
            .iter()
            .map(|id| {
                stored
                    .iter()
                    .find(|r| r.id == *id)
                    .filter(|r| r.explainer.as_ref().is_none_or(|e| *e == loaded.name))
                    .cloned()
                    .ok_or_else(|| {
                        CliError::new(format!(
                            "unknown selected request ID {id} for {}",
                            loaded.name
                        ))
                    })
            })
            .collect::<CliResult<Vec<_>>>()?;
        let (resolved, report) = reresolve_explainer(
            &loaded.explainer,
            &ws.model,
            ws.texts(),
            &ResolveOptions {
                index_path: Some(ws.index_rel.clone()),
            },
        )?;
        let mut data = JsonMap::new();
        data.insert("schema".into(), json!("code-explainer/revision@1"));
        data.insert("runId".into(), json!(crate::requests::random_uuid()));
        data.insert("explainer".into(), json!(loaded.rel));
        data.insert("state".into(), json!("selected"));
        data.insert(
            "expected".into(),
            identity_value(&artifact_identity(&loaded.explainer, ws.index())),
        );
        data.insert("index".into(), json!(ws.index_rel));
        data.insert("previous".into(), Value::Object(loaded.explainer.0.clone()));
        data.insert("resolved".into(), Value::Object(resolved.0.clone()));
        data.insert(
            "resolve".into(),
            serde_json::to_value(&report).unwrap_or_default(),
        );
        data.insert("requests".into(), requests_value(&requests));
        data.insert("include".into(), json!(include));
        data.insert("proposals".into(), json!([]));
        data.insert("decisions".into(), json!([]));
        data.insert("source".into(), json!([]));
        if let Some(job) = service_job {
            data.insert("serviceJob".into(), json!({ "id": job.id }));
        }
        let mut revision = Revision { data, requests };
        let source = source_for(&revision, &resolved, &ws)?;
        revision.set("source", Value::Array(source));
        let before = source_for(&revision, &loaded.explainer, &ws)?;
        revision.set("sourceBefore", Value::Array(before));
        let path = path_for(ctx, &revision.run_id())?;
        assert_current()?;
        atomic_write(
            &join(&[&path, "..", "previous.json"]),
            &explainer_file(&loaded.explainer),
        )?;
        assert_current()?;
        atomic_write(&path, &json_file(&revision.file()))?;
        packet(ctx, &revision, &resolved, None, Vec::new(), None)
    })
}

fn read_revision(ctx: &Ctx, name: &str, run_id: &str) -> CliResult<Revision> {
    let path = path_for(ctx, run_id)?;
    let value = parse_json(&read_text_file(&path, "revision journal")?, &path)?;
    let mut data = object(Some(&value))?.clone();
    if data.get("schema").and_then(Value::as_str) != Some("code-explainer/revision@1")
        || data.get("runId").and_then(Value::as_str) != Some(run_id)
        || data.get("explainer").and_then(Value::as_str)
            != Some(load_explainer(ctx, name)?.rel.as_str())
    {
        return Err(CliError::new(
            "revision journal does not match this guide and run",
        ));
    }
    // Older service selections were journaled before their job ownership was recorded.
    let ledger_path = join(&[&ctx.root, ".explainer", "service", "jobs.json"]);
    if !js_truthy(data.get("serviceJob")) && std::fs::metadata(&ledger_path).is_ok() {
        let ledger_value = parse_json(&read_text_file(&ledger_path, "job ledger")?, &ledger_path)?;
        let ledger = object(Some(&ledger_value))?;
        if ledger.get("schema").and_then(Value::as_str) != Some("xpl-jobs@1")
            || ledger.get("root").and_then(Value::as_str) != Some(ctx.root.as_str())
        {
            return Err(CliError::new("job ledger does not match this repository"));
        }
        let jobs = array(ledger.get("jobs"))?
            .iter()
            .map(|job| object(Some(job)))
            .collect::<CliResult<Vec<_>>>()?;
        let mut found = None;
        for job in jobs {
            let scope = object(job.get("scope"))?;
            if scope.get("kind").and_then(Value::as_str) == Some("revision")
                && scope.get("guide") == data.get("explainer")
                && object(job.get("input"))?
                    .get("revisionRunId")
                    .and_then(Value::as_str)
                    == Some(run_id)
            {
                found = Some(job);
                break;
            }
        }
        if let Some(job) = found {
            let attempt_id = match job.get("owner") {
                owner if js_truthy(owner) => object(owner)?.get("attemptId"),
                _ => None,
            };
            let mut service_job = JsonMap::new();
            service_job.insert(
                "id".into(),
                json!(nonempty(job.get("id"), "service job ID")?),
            );
            if js_truthy(attempt_id) {
                service_job.insert(
                    "attemptId".into(),
                    json!(nonempty(attempt_id, "service attempt ID")?),
                );
            }
            set_field(&mut data, "serviceJob", Value::Object(service_job));
        }
    }
    let requests = array(data.get("requests"))?
        .iter()
        .map(parse_feedback_request)
        .collect::<Result<Vec<_>, _>>()?;
    set_field(&mut data, "requests", requests_value(&requests));
    unique(&requests.iter().map(|r| r.id.as_str()).collect::<Vec<_>>())?;
    Ok(Revision { data, requests })
}

fn proposals(ctx: &Ctx, revision: &Revision, file: &str) -> CliResult<Vec<Value>> {
    let given = input(ctx, file)?;
    let result = array(Some(&given))?
        .iter()
        .map(|value| {
            let data = object(Some(value))?;
            let request = selected(revision, data.get("id"))?;
            Ok(json!({
                "id": request.id,
                "patch": Value::Object(object(data.get("patch"))?.clone()),
            }))
        })
        .collect::<CliResult<Vec<Value>>>()?;
    unique(
        &result
            .iter()
            .map(|p| js_string(p.get("id")))
            .collect::<Vec<_>>(),
    )?;
    Ok(result)
}

const DECISION_STATUSES: [&str; 4] = ["addressed", "rejected", "unresolved", "outdated"];

fn decisions(ctx: &Ctx, revision: &Revision, file: &str) -> CliResult<Vec<Value>> {
    let given = input(ctx, file)?;
    let result = array(Some(&given))?
        .iter()
        .map(|value| {
            let data = object(Some(value))?;
            let request = selected(revision, data.get("id"))?;
            let status = nonempty(data.get("status"), "status")?;
            if !DECISION_STATUSES.contains(&status) {
                return Err(CliError::new(
                    "decision status must be addressed, rejected, unresolved or outdated",
                ));
            }
            let mut check = serde_json::to_value(request).unwrap_or_default();
            if let Some(map) = check.as_object_mut() {
                let mut outcome = serde_json::to_value(&request.outcome)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                set_field(&mut outcome, "status", json!(status));
                match data.get("reason") {
                    Some(reason) => set_field(&mut outcome, "reason", reason.clone()),
                    None => {
                        delete_field(&mut outcome, "reason");
                    }
                }
                set_field(map, "outcome", Value::Object(outcome));
            }
            parse_feedback_request(&check)?;
            let mut decision = JsonMap::new();
            decision.insert("id".into(), json!(request.id));
            decision.insert("status".into(), json!(status));
            decision.insert(
                "reason".into(),
                json!(nonempty(data.get("reason"), "reason")?),
            );
            if let Some(reconciliation) = data.get("reconciliation") {
                decision.insert(
                    "reconciliation".into(),
                    json!(nonempty(Some(reconciliation), "reconciliation")?),
                );
            }
            if let Some(missing) = data.get("missing") {
                let repairs = array(Some(missing))?
                    .iter()
                    .map(|value| {
                        let repair = object(Some(value))?;
                        let action = repair
                            .get("action")
                            .and_then(Value::as_str)
                            .filter(|action| *action == "reanchor" || *action == "remove")
                            .ok_or_else(|| {
                                CliError::new("missing anchor action must be reanchor or remove")
                            })?;
                        Ok(json!({
                            "id": nonempty(repair.get("id"), "missing owner ID")?,
                            "action": action,
                        }))
                    })
                    .collect::<CliResult<Vec<Value>>>()?;
                decision.insert("missing".into(), Value::Array(repairs));
            }
            Ok(Value::Object(decision))
        })
        .collect::<CliResult<Vec<Value>>>()?;
    unique(
        &result
            .iter()
            .map(|d| js_string(d.get("id")))
            .collect::<Vec<_>>(),
    )?;
    if result.len() != revision.requests.len() {
        return Err(CliError::new(
            "provide one decision per selected request; leave unresolved requests retryable with a reason",
        ));
    }
    Ok(result)
}

const PATCH_LISTS: [&str; 5] = ["nodes", "edges", "concepts", "views", "tours"];

/// `[collection, id]` or `[collection, container, step]`.
type ScopeTarget = Vec<String>;

/// Resolve public IDs to their collection and container; never infer scope from a tour's local IDs.
fn scope_target(views: &[Value], id: &str, view: Option<&str>) -> CliResult<ScopeTarget> {
    let target = |parts: &[&str]| -> ScopeTarget { parts.iter().map(|p| p.to_string()).collect() };
    if let Some(slash) = id.find('/') {
        if id.starts_with("view:") || id.starts_with("tour:") {
            let list = if id.starts_with("view:") {
                "views"
            } else {
                "tours"
            };
            return Ok(target(&[list, &id[..slash], &id[slash + 1..]]));
        }
    }
    Ok(match parse_id(id) {
        ParsedId::Repo
        | ParsedId::Dir { .. }
        | ParsedId::File { .. }
        | ParsedId::Symbol { .. }
        | ParsedId::Group { .. } => target(&["nodes", id]),
        ParsedId::Edge { .. } | ParsedId::DerivedEdge { .. } => target(&["edges", id]),
        ParsedId::Concept { .. } => target(&["concepts", id]),
        ParsedId::View { .. } => target(&["views", id]),
        ParsedId::Tour { .. } => target(&["tours", id]),
        ParsedId::Step { .. } => {
            let owners: Vec<&Value> = views
                .iter()
                .filter(|v| {
                    matches!(str_field(v, "type"), Some("flow" | "sequence"))
                        && arr(v.get("steps"))
                            .iter()
                            .any(|s| str_field(s, "id") == Some(id))
                })
                .collect();
            // Reading context can identify a selected step's owner, but cannot grant whole-view permission.
            let owner = owners
                .iter()
                .find(|v| match view {
                    Some(view) => str_field(v, "id") == Some(view),
                    None => v.get("id").is_none(),
                })
                .or(if owners.len() == 1 {
                    owners.first()
                } else {
                    None
                });
            let Some(owner) = owner else {
                return Err(CliError::new(format!(
                    "step {id} has no unique owner; use an explicit <view-id>/<step-id>"
                )));
            };
            target(&["views", &js_string(owner.get("id")), id])
        }
        // Render-only or unknown selections need explicit --include IDs for patchable content.
        _ => target(&["unpatchable", id]),
    })
}

fn bounded_patch(revision: &Revision, proposal: &Value, current: &[Value]) -> CliResult<()> {
    let proposal_id = js_string(proposal.get("id"));
    let request = selected(revision, proposal.get("id"))?;
    let previous = arr(revision.data.get("previous").and_then(|p| p.get("views")));
    let mut allowed: Vec<ScopeTarget> = vec![scope_target(
        previous,
        &request.element_id,
        request.view.as_deref(),
    )?];
    for id in revision.list("include") {
        allowed.push(scope_target(previous, &js_string(Some(id)), None)?);
    }
    let permits = |target: &[String]| {
        allowed.iter().any(|a| a.as_slice() == target)
            || (target.len() == 3 && allowed.iter().any(|a| a.as_slice() == &target[..2]))
    };
    let refuse = |id: &str| -> CliError {
        CliError::new(format!(
            "patch for {proposal_id} changes {id} outside its selected scope; select it with --include in a new run"
        ))
    };
    let patch = proposal.get("patch").cloned().unwrap_or_default();
    if patch.get("title").is_some() || patch.get("scope").is_some() {
        return Err(CliError::new(
            "revision patches cannot change the guide title or audience",
        ));
    }
    for list in PATCH_LISTS {
        let Some(items) = patch.get(list) else {
            continue;
        };
        for value in array(Some(items))? {
            let item = object(Some(value))?;
            let id = nonempty(item.get("id"), "patch ID")?;
            if permits(&[list.to_string(), id.to_string()]) {
                continue;
            }
            // Every entry is checked in its actual collection, including repeated container IDs.
            let mut step_only = (list == "views" || list == "tours")
                && item
                    .keys()
                    .all(|k| ["id", "type", "stepsUpdate"].contains(&k.as_str()));
            if step_only {
                step_only = match item.get("stepsUpdate") {
                    Some(Value::Array(steps)) if !steps.is_empty() => {
                        let mut all = true;
                        for step in steps {
                            let step_id = nonempty(object(Some(step))?.get("id"), "step ID")?;
                            if !permits(&[list.to_string(), id.to_string(), step_id.to_string()]) {
                                all = false;
                                break;
                            }
                        }
                        all
                    }
                    _ => false,
                };
            }
            if !step_only {
                return Err(refuse(id));
            }
        }
    }
    if let Some(remove) = patch.get("remove") {
        for value in array(Some(remove))? {
            let id = nonempty(Some(value), "remove ID")?;
            // Earlier proposals may move a step. Match the actual removal owner, not its old local ID.
            if !permits(&scope_target(current, id, None)?) {
                return Err(refuse(id));
            }
        }
    }
    Ok(())
}

fn candidate(
    revision: &Revision,
    start: &Explainer,
    ws: &Workspace,
    chosen: &[&Value],
    enforce_decisions: bool,
) -> CliResult<(Explainer, Vec<Issue>)> {
    let mut next = start.clone();
    let mut issues: Vec<Issue> = Vec::new();
    let expected = revision.expected();
    for proposal in chosen {
        bounded_patch(revision, proposal, arr(next.get("views")))?;
        let proposal_id = js_string(proposal.get("id"));
        let decision = revision.decision(&proposal_id);
        if enforce_decisions {
            let request = selected(revision, proposal.get("id"))?;
            if feedback_context_reason(request, &expected).is_some()
                && !js_truthy(decision.and_then(|d| d.get("reconciliation")))
            {
                return Err(CliError::new(format!(
                    "request {} has outdated context; the author must supply reconciliation in its decision",
                    request.id
                )));
            }
        }
        let patch = proposal.get("patch").cloned().unwrap_or_default();
        let result = apply_patch(
            &next,
            &patch,
            &ws.model,
            ws.texts(),
            &ApplyOptions { actor: Actor::Llm },
        )?;
        if !result.ok {
            return Err(
                CliError::new("revision patch rejected; guide and outcomes unchanged")
                    .code(1)
                    .extra(
                        "issues",
                        serde_json::to_value(&result.issues).unwrap_or_default(),
                    ),
            );
        }
        if result.changed.is_empty()
            && result
                .issues
                .iter()
                .any(|i| i.code == Some(IssueCode::Protected))
        {
            return Err(CliError::new(format!(
                "patch for {proposal_id} changes only protected user content; keep it unresolved"
            )));
        }
        if enforce_decisions {
            let all_old_sites = collect_anchors(&next);
            let new_sites = collect_anchors(&result.explainer);
            for site in all_old_sites.iter().filter(|s| {
                s.anchor
                    .get("resolved")
                    .and_then(|r| r.get("status"))
                    .and_then(Value::as_str)
                    == Some("missing")
            }) {
                let text = json_stringify(site.anchor);
                let still_present = new_sites
                    .iter()
                    .any(|s| s.element_id == site.element_id && json_stringify(s.anchor) == text);
                if !still_present {
                    let before_count = all_old_sites
                        .iter()
                        .filter(|s| s.element_id == site.element_id)
                        .count();
                    let after_count = new_sites
                        .iter()
                        .filter(|s| s.element_id == site.element_id)
                        .count();
                    let action = if after_count < before_count {
                        "remove"
                    } else {
                        "reanchor"
                    };
                    let decided = arr(decision.and_then(|d| d.get("missing")))
                        .iter()
                        .any(|m| {
                            str_field(m, "id") == Some(site.element_id.as_str())
                                && str_field(m, "action") == Some(action)
                        });
                    if !decided {
                        return Err(CliError::new(format!(
                            "missing anchor on {}: decide {action} in decision.missing",
                            site.element_id
                        )));
                    }
                }
            }
        }
        next = result.explainer;
        issues.extend(result.issues);
    }
    Ok((next, issues))
}

/// `Map` keys of `owners`: an id as JavaScript tells two apart (a text and a number differ).
fn owner_key(id: Option<&Value>) -> String {
    match id {
        None => "u".to_string(),
        Some(Value::String(id)) => format!("s{id}"),
        Some(other) => format!("v{}", json_stringify(other)),
    }
}

fn owners(explainer: &JsonMap) -> IndexMap<String, (Value, Value)> {
    let mut map: IndexMap<String, (Value, Value)> = IndexMap::new();
    for list in PATCH_LISTS {
        for item in arr(explainer.get(list)) {
            let id = item.get("id");
            map.insert(
                owner_key(id),
                (id.cloned().unwrap_or(Value::Null), item.clone()),
            );
        }
    }
    let mut index = JsonMap::new();
    for key in ["index", "repo"] {
        if let Some(value) = explainer.get(key) {
            index.insert(key.to_string(), value.clone());
        }
    }
    map.insert(
        owner_key(Some(&json!("(index)"))),
        (json!("(index)"), Value::Object(index)),
    );
    map
}

/// The `changes` of a packet: each owner whose JSON differs between `previous` and `next`.
fn changes(previous: &JsonMap, next: &JsonMap) -> Vec<Value> {
    let before = owners(previous);
    let after = owners(next);
    let mut keys: Vec<&String> = before.keys().collect();
    for key in after.keys() {
        if !before.contains_key(key) {
            keys.push(key);
        }
    }
    keys.into_iter()
        .filter(|key| {
            before.get(*key).map(|(_, item)| json_stringify(item))
                != after.get(*key).map(|(_, item)| json_stringify(item))
        })
        .map(|key| {
            let (id, _) = before
                .get(key)
                .or(after.get(key))
                .cloned()
                .unwrap_or_default();
            json!({
                "id": id,
                "before": before.get(key).map(|(_, item)| item.clone()).unwrap_or(Value::Null),
                "after": after.get(key).map(|(_, item)| item.clone()).unwrap_or(Value::Null),
            })
        })
        .collect()
}

fn source_for(revision: &Revision, next: &Explainer, ws: &Workspace) -> CliResult<Vec<Value>> {
    let sites = collect_anchors(next);
    let mut files: IndexMap<String, (Value, &'static str)> = IndexMap::new();
    for file in referenced_files(next, &ws.model, &ReferencedFilesOptions::default())? {
        files.insert(format!("head:{file}"), (json!(file), "head"));
    }
    for site in &sites {
        let side = if str_field(site.anchor, "at") == Some("base") {
            "base"
        } else {
            "head"
        };
        let file = site.anchor.get("file").cloned();
        files.insert(
            format!("{side}:{}", js_string(file.as_ref())),
            (file.unwrap_or(Value::Null), side),
        );
    }
    for request in &revision.requests {
        if let Some(range) = &request.range {
            let side = if range.side.as_str() == "base" {
                "base"
            } else {
                "head"
            };
            files.insert(
                format!("{}:{}", range.side.as_str(), range.file),
                (json!(range.file), side),
            );
        }
    }
    let change = next.get("change").filter(|c| js_truthy(Some(c)));
    Ok(files
        .into_values()
        .map(|(file, side)| {
            let path = file.as_str();
            let text = match path {
                None => None,
                Some(path) if side == "base" => change.and_then(|change| {
                    let base_path = match base_file_of(Some(change), path) {
                        Some(changed) => base_path_of(changed).to_string(),
                        None => path.to_string(),
                    };
                    ws.texts()
                        .text_at(&js_string(change.get("base")), &base_path)
                }),
                Some(path) => ws.texts().text(path),
            };
            let mut entry = JsonMap::new();
            if !file.is_null() {
                entry.insert("file".into(), file.clone());
            }
            entry.insert("side".into(), json!(side));
            entry.insert(
                "text".into(),
                text.map_or(Value::Null, |text| json!(text.as_str())),
            );
            Value::Object(entry)
        })
        .collect())
}

fn review_token(revision: &Revision) -> String {
    let parts = Value::Array(
        ["runId", "serviceJob", "next", "decisions"]
            .iter()
            .map(|key| revision.data.get(*key).cloned().unwrap_or(Value::Null))
            .collect(),
    );
    let digest = Sha256::digest(json_stringify(&parts).as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `RevisionReview`: the object a revision command prints and writes (`data`), with its issues and its
/// readiness typed for the text output.
#[derive(Clone, Debug, PartialEq)]
pub struct RevisionReview {
    pub data: JsonMap,
    pub issues: Vec<Issue>,
    pub readiness: Option<ReadinessReport>,
}

fn packet(
    ctx: &Ctx,
    revision: &Revision,
    next: &Explainer,
    readiness: Option<ReadinessReport>,
    issues: Vec<Issue>,
    proposal_changes: Option<Vec<Value>>,
) -> CliResult<RevisionReview> {
    let proposal_changes = proposal_changes.unwrap_or_else(|| {
        revision
            .data
            .get("proposalChanges")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    });
    let empty = JsonMap::new();
    let previous = match revision.data.get("previous") {
        Some(Value::Object(previous)) => previous,
        _ => &empty,
    };
    let expected = revision.expected();
    let mut data = JsonMap::new();
    data.insert("ok".into(), json!(true));
    let copy = |data: &mut JsonMap, key: &str| {
        if let Some(value) = revision.data.get(key) {
            data.insert(key.to_string(), value.clone());
        }
    };
    copy(&mut data, "runId");
    copy(&mut data, "state");
    copy(&mut data, "expected");
    copy(&mut data, "index");
    data.insert(
        "previousArtifact".into(),
        json!(display_path(
            &ctx.root,
            &join(&[&path_for(ctx, &revision.run_id())?, "..", "previous.json"])
        )),
    );
    data.insert(
        "requests".into(),
        Value::Array(
            revision
                .requests
                .iter()
                .map(|request| {
                    let mut value = serde_json::to_value(request).unwrap_or_default();
                    if let Some(map) = value.as_object_mut() {
                        map.insert(
                            "contextReason".into(),
                            feedback_context_reason(request, &expected)
                                .map_or(Value::Null, Value::from),
                        );
                    }
                    value
                })
                .collect(),
        ),
    );
    copy(&mut data, "include");
    copy(&mut data, "resolve");
    copy(&mut data, "decisions");
    if revision.service_job().is_some() && js_truthy(revision.data.get("next")) {
        data.insert("reviewToken".into(), json!(review_token(revision)));
    }
    data.insert("changes".into(), Value::Array(changes(previous, &next.0)));
    data.insert("proposals".into(), Value::Array(proposal_changes));
    if let Some(before) = revision
        .data
        .get("sourceBefore")
        .filter(|v| !v.is_null())
        .or(revision.data.get("source"))
    {
        data.insert("sourceBefore".into(), before.clone());
    }
    copy(&mut data, "source");
    data.insert(
        "issues".into(),
        serde_json::to_value(&issues).unwrap_or_default(),
    );
    if let Some(readiness) = &readiness {
        data.insert(
            "readiness".into(),
            serde_json::to_value(readiness).unwrap_or_default(),
        );
    }
    Ok(RevisionReview {
        data,
        issues,
        readiness,
    })
}

/// Read-only recovery/fence receipt; no proposal engine lives in the job ledger.
///
/// The journal as stored (TypeScript's `Pick<Revision, "state" | "serviceJob">` is the whole object), or `None`
/// when there is none.
pub fn revision_status(ctx: &Ctx, run_id: &str) -> CliResult<Option<JsonMap>> {
    let attempt = || -> CliResult<JsonMap> {
        let path = path_for(ctx, run_id)?;
        let value = parse_json(
            &read_text_file(&path, "revision journal")?,
            "revision journal",
        )?;
        Ok(object(Some(&value))?.clone())
    };
    match attempt() {
        Ok(journal) => Ok(Some(journal)),
        Err(error) => {
            if std::fs::metadata(path_for(ctx, run_id)?).is_err() {
                return Ok(None);
            }
            Err(error)
        }
    }
}

/// The service job that continues a run: its id and its attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContinuingJob {
    pub id: String,
    pub attempt_id: String,
}

/// The second argument of `continueRevision`.
#[derive(Default)]
pub struct RevisionAction<'a> {
    pub proposal: Option<String>,
    pub decisions: Option<String>,
    pub accept: bool,
    pub review_token: Option<String>,
    pub assert_current: Option<AssertCurrent<'a>>,
    pub service_job: Option<ContinuingJob>,
}

const COMMITTED_STATES: [&str; 3] = ["committing", "committed", "done"];

/// Proposals and decisions are reviews only. Acceptance publishes the exact reviewed candidate.
pub fn continue_revision(
    ctx: &Ctx,
    name: &str,
    run_id: &str,
    action: RevisionAction<'_>,
) -> CliResult<RevisionReview> {
    assert_revision_location(ctx, Some(run_id))?;
    let path = path_for(ctx, run_id)?;
    let assert_current = || -> CliResult<()> {
        match action.assert_current {
            Some(assert) => assert(),
            None => Ok(()),
        }
    };
    let proposal = action.proposal.as_deref().filter(|p| !p.is_empty());
    let decisions_file = action.decisions.as_deref().filter(|d| !d.is_empty());
    with_repository_lock(&ctx.root, &path, || {
        let mut revision = read_revision(ctx, name, run_id)?;
        assert_current()?;
        let job_id: Option<Value> = revision
            .data
            .get("serviceJob")
            .and_then(|job| job.get("id"))
            .cloned();
        let matching_job = revision.service_job().is_some_and(|job| {
            action.service_job.as_ref().is_some_and(|given| {
                job.get("id").and_then(Value::as_str) == Some(given.id.as_str())
                    && job.get("attemptId").and_then(Value::as_str)
                        == Some(given.attempt_id.as_str())
            })
        });
        // `action.serviceJob?.id === revision.serviceJob?.id`: two missing jobs are the same
        let replacement =
            proposal.is_some() && action.service_job.as_ref().map(|job| json!(job.id)) == job_id;
        if revision.service_job().is_some()
            && (!matching_job || action.assert_current.is_none())
            && !(proposal.is_none() && decisions_file.is_none() && !action.accept)
            && !(replacement && action.assert_current.is_some())
        {
            return Err(CliError::new(
                "Service job proposals require guarded job review; manual --accept cannot bypass cancellation or supersession.",
            ));
        }
        if action.service_job.is_some() && action.assert_current.is_none() {
            return Err(CliError::new(
                "service job requires a current ownership guard",
            ));
        }
        if action.accept {
            return accept(
                ctx,
                name,
                revision,
                action.assert_current,
                action.review_token.as_deref(),
            );
        }
        if COMMITTED_STATES.contains(&revision.state())
            && (proposal.is_some() || decisions_file.is_some())
        {
            return Err(CliError::new(
                "a committed decision cannot be edited; retry --accept or select a new run",
            ));
        }
        let loaded = load_explainer(ctx, name)?;
        if COMMITTED_STATES.contains(&revision.state()) {
            let shown = if js_truthy(revision.data.get("next")) {
                revision.explainer("next")?
            } else {
                revision.explainer("resolved")?
            };
            return packet(ctx, &revision, &shown, None, Vec::new(), None);
        }
        let index = revision.str("index").map(str::to_string);
        let ws = fresh_workspace(ctx, &loaded, index.as_deref())?;
        if !same_feedback_context(
            Some(&artifact_identity(&loaded.explainer, ws.index())),
            Some(&revision.expected()),
        ) {
            return Err(CliError::new(
                "explanation changed since selection; start a new revision run",
            ));
        }
        if let Some(file) = proposal {
            let proposals = proposals(ctx, &revision, file)?;
            revision.set("proposals", Value::Array(proposals));
            if let Some(job) = &action.service_job {
                revision.set(
                    "serviceJob",
                    json!({ "id": job.id, "attemptId": job.attempt_id }),
                );
            }
            revision.set("decisions", json!([]));
            delete_field(&mut revision.data, "next");
            delete_field(&mut revision.data, "nextIdentity");
            revision.set("state", json!("proposed"));
        }
        if let Some(file) = decisions_file {
            let decisions = decisions(ctx, &revision, file)?;
            revision.set("decisions", Value::Array(decisions));
            revision.set("state", json!("reviewed"));
        }
        let accepted: Vec<String> = revision
            .accepted()
            .iter()
            .map(|d| js_string(d.get("id")))
            .collect();
        for id in &accepted {
            if !revision
                .list("proposals")
                .iter()
                .any(|p| str_field(p, "id") == Some(id.as_str()))
            {
                return Err(CliError::new(format!(
                    "addressed request {id} needs a reviewed proposal (an empty patch allows location-only resolution)"
                )));
            }
        }
        let has_decisions = !revision.list("decisions").is_empty();
        let all_proposals: Vec<Value> = revision.list("proposals").to_vec();
        let chosen: Vec<&Value> = if has_decisions {
            all_proposals
                .iter()
                .filter(|p| {
                    accepted
                        .iter()
                        .any(|id| str_field(p, "id") == Some(id.as_str()))
                })
                .collect()
        } else {
            all_proposals.iter().collect()
        };
        let resolved = revision.explainer("resolved")?;
        let (proposed, issues) = candidate(&revision, &resolved, &ws, &chosen, has_decisions)?;
        // A declined batch records decisions without rebinding or changing an unfinished guide.
        let next = if has_decisions && accepted.is_empty() {
            revision.explainer("previous")?
        } else {
            proposed
        };
        let readiness = check_readiness(
            &next,
            &ws.model,
            ws.texts(),
            &ReadinessOptions::new(ReadinessScope::Workspace),
        )?;
        if decisions_file.is_some() {
            revision.set("next", Value::Object(next.0.clone()));
            revision.set(
                "nextIdentity",
                identity_value(&artifact_identity(&next, ws.index())),
            );
        }
        let mut preview = resolved;
        let mut per_proposal: Vec<Value> = Vec::new();
        for proposal in &all_proposals {
            let previous = preview;
            let (one, _) = candidate(&revision, &previous, &ws, &[proposal], false)?;
            per_proposal.push(json!({
                "id": proposal.get("id").cloned().unwrap_or(Value::Null),
                "changes": changes(&previous.0, &one.0),
            }));
            preview = one;
        }
        if proposal.is_some() || decisions_file.is_some() {
            revision.set("proposalChanges", Value::Array(per_proposal.clone()));
            let source = source_for(&revision, &next, &ws)?;
            revision.set("source", Value::Array(source));
            assert_current()?;
            atomic_write(&path, &json_file(&revision.file()))?;
        }
        packet(
            ctx,
            &revision,
            &next,
            Some(readiness),
            issues,
            Some(per_proposal),
        )
    })
}

fn accept(
    ctx: &Ctx,
    name: &str,
    mut revision: Revision,
    assert_current: Option<AssertCurrent<'_>>,
    inspected_token: Option<&str>,
) -> CliResult<RevisionReview> {
    let assert = || -> CliResult<()> {
        match assert_current {
            Some(assert) => assert(),
            None => Ok(()),
        }
    };
    if revision.service_job().is_some() && assert_current.is_none() {
        return Err(CliError::new(
            "Service job proposals require guarded job acceptance; manual --accept cannot bypass cancellation or supersession. Inspect the review and wait for the job acceptance flow, or start a separate manual revision selection.",
        ));
    }
    let path = path_for(ctx, &revision.run_id())?;
    if !js_truthy(revision.data.get("next"))
        || !js_truthy(revision.data.get("nextIdentity"))
        || !["reviewed", "committing", "committed", "done"].contains(&revision.state())
    {
        return Err(CliError::new(
            "review author decisions with --decisions before --accept",
        ));
    }
    if revision.service_job().is_some() && inspected_token != Some(review_token(&revision).as_str())
    {
        return Err(
            CliError::new("The decisions changed in another view; review again.")
                .code(1)
                .extra("status", 409),
        );
    }
    let reviewed_next = revision.explainer("next")?;
    if revision.state() == "done" {
        return packet(ctx, &revision, &reviewed_next, None, Vec::new(), None);
    }
    let reviewed_identity = identity(revision.data.get("nextIdentity"));
    with_locked_explainer(ctx, name, |loaded, save| {
        assert()?;
        // A new workspace is mandatory: WorkingTree caches both text and discovered hashes.
        let mut env = ctx.clone();
        env.index_option = revision.str("index").map(str::to_string);
        let ws = open_workspace(
            &env,
            OpenOptions {
                explainer: Some(loaded),
                defer_stale_warning: true,
                require_fresh_index: true,
                skip_explainer_index: true,
                ..OpenOptions::default()
            },
        )?;
        let current = artifact_identity(&loaded.explainer, ws.index());
        let already_written = same_feedback_context(Some(&current), Some(&reviewed_identity));
        if !same_feedback_context(
            Some(&artifact_identity(&reviewed_next, ws.index())),
            Some(&reviewed_identity),
        ) {
            return Err(CliError::new(
                "reviewed candidate does not match its journal identity",
            ));
        }
        let accepted: Vec<String> = revision
            .accepted()
            .iter()
            .map(|d| js_string(d.get("id")))
            .collect();
        let expected = revision.expected();
        let changed = !same_feedback_context(Some(&expected), Some(&reviewed_identity));
        let mut publish = false;
        let state = revision.state().to_string();
        if state == "reviewed" || (state == "committing" && !already_written) {
            if !same_feedback_context(Some(&current), Some(&expected)) {
                return Err(CliError::new(
                    "explanation or indexed source changed since review; select a new revision run",
                ));
            }
            if let Some(stale) = &ws.stale {
                return Err(CliError::new(format!(
                    "{} Reconcile in a new revision run before acceptance.",
                    stale.message
                )));
            }
            let latest = queue(ctx)?;
            for request in &revision.requests {
                let saved = latest.iter().find(|r| r.id == request.id);
                if saved.is_none_or(|saved| {
                    !same_feedback_content(saved, request)
                        || saved.outcome.revision != request.outcome.revision
                }) {
                    return Err(CliError::new(format!(
                        "selected request {} changed since review; select a new revision run",
                        request.id
                    )));
                }
            }
            let all_proposals: Vec<Value> = revision.list("proposals").to_vec();
            let chosen: Vec<&Value> = all_proposals
                .iter()
                .filter(|p| {
                    accepted
                        .iter()
                        .any(|id| str_field(p, "id") == Some(id.as_str()))
                })
                .collect();
            let resolved = revision.explainer("resolved")?;
            let (next, _) = candidate(&revision, &resolved, &ws, &chosen, true)?;
            if !accepted.is_empty()
                && !same_feedback_context(
                    Some(&artifact_identity(&next, ws.index())),
                    Some(&reviewed_identity),
                )
            {
                return Err(CliError::new(
                    "candidate changed since review; inspect a new revision run",
                ));
            }
            let readiness = check_readiness(
                &reviewed_next,
                &ws.model,
                ws.texts(),
                &ReadinessOptions::new(ReadinessScope::Workspace),
            )?;
            if (!accepted.is_empty() || changed) && !readiness.ready {
                return Err(
                    CliError::new("next revision is not ready; requests remain retryable")
                        .code(1)
                        .extra(
                            "readiness",
                            serde_json::to_value(&readiness).unwrap_or_default(),
                        ),
                );
            }
            publish = true;
        } else if changed && !already_written {
            return Err(CliError::new(
                "artifact changed after the committed revision; refusing to overwrite it during recovery",
            ));
        }
        let updates = revision
            .list("decisions")
            .iter()
            .map(|decision| {
                let request = selected(&revision, decision.get("id"))?;
                let status_text = js_string(decision.get("status"));
                let status = FeedbackStatus::parse(&status_text).ok_or_else(|| {
                    CliError::other(format!(
                        "unknown feedback status \"{status_text}\" (expected pending, addressed, unresolved, rejected or outdated)"
                    ))
                })?;
                Ok(RequestOutcomeUpdate {
                    id: request.id.clone(),
                    context: request.context.clone(),
                    status,
                    reason: js_string(decision.get("reason")),
                    expected_revision: Some(request.outcome.revision),
                })
            })
            .collect::<CliResult<Vec<_>>>()?;
        let mut commit = || -> CliResult<()> {
            assert()?;
            if publish {
                revision.set("state", json!("committing"));
                atomic_write(&path, &json_file(&revision.file()))?;
                assert()?;
                if changed {
                    save(&reviewed_next)?;
                }
            }
            revision.set("state", json!("committed"));
            atomic_write(&path, &json_file(&revision.file()))?;
            Ok(())
        };
        record_outcomes(&ctx.root, &updates, Some(&mut commit))?;
        assert()?;
        revision.set("state", json!("done"));
        atomic_write(&path, &json_file(&revision.file()))?;
        let readiness = check_readiness(
            &reviewed_next,
            &ws.model,
            ws.texts(),
            &ReadinessOptions {
                source_warning: ws.stale.as_ref().map(|stale| stale.message.clone()),
                ..ReadinessOptions::new(ReadinessScope::Workspace)
            },
        )?;
        packet(
            ctx,
            &revision,
            &reviewed_next,
            Some(readiness),
            Vec::new(),
            None,
        )
    })
}
