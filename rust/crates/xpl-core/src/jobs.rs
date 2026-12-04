//! Port of `packages/core/src/jobs.ts`.
//!
//! Portable job history and #30 revision review packets. Filesystem ownership stays in the CLI.
//!
//! Types only. The fields are in the order the CLI writes them (`packages/cli/src/jobs.ts`, `submit`;
//! `revision.ts`, `packet`); a field the CLI sets later (`owner.process`, `cleanup`, `result.accepted`) is
//! last in its object there too. `RevisionReview` is only written (the CLI builds it and prints it), so it
//! only serializes: `ResolveReport` has no reader.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::anchors::ResolveReport;
use crate::feedback::{FeedbackRequest, FeedbackSide};
use crate::readiness::{ArtifactIdentity, ReadinessReport};
use crate::string_enum;
use crate::validate::Issue;

string_enum! {
    /// `Job.scope.kind`.
    pub enum JobScopeKind {
        Revision = "revision",
    }
}

/// `Job.scope`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobScope {
    pub kind: JobScopeKind,
    pub guide: String,
    pub include: Vec<String>,
}

/// `Job.input`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobInput {
    pub revision_run_id: String,
    pub expected: ArtifactIdentity,
    pub index: String,
    pub requests: Vec<FeedbackRequest>,
}

string_enum! {
    /// `Job.state`.
    pub enum JobState {
        Queued = "queued",
        Running = "running",
        Completed = "completed",
        Failed = "failed",
        Cancelled = "cancelled",
        Superseded = "superseded",
        Interrupted = "interrupted",
    }
}

/// `Job.owner.process`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobProcess {
    pub group_id: i64,
    pub start_time: String,
}

/// `Job.owner`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOwner {
    pub instance_id: String,
    pub attempt_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<JobProcess>,
}

/// One entry of `Job.progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobProgress {
    pub at: String,
    pub message: String,
}

/// `Job.result`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobResult {
    pub revision_run_id: String,
    /// accepted is a display receipt derived from the matching done revision journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
}

/// `Job.cleanup`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobCleanup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
}

/// A `None` among `owner`, `error` and `result` is written as `null`, never left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub scope: JobScope,
    pub selected_request_ids: Vec<String>,
    pub input: JobInput,
    pub state: JobState,
    pub created_at: String,
    pub updated_at: String,
    pub attempt: i64,
    pub owner: Option<JobOwner>,
    pub progress: Vec<JobProgress>,
    pub error: Option<String>,
    pub result: Option<JobResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<JobCleanup>,
}

string_enum! {
    /// `RevisionDecision.status`: a `FeedbackStatus` other than `pending`.
    pub enum RevisionDecisionStatus {
        Addressed = "addressed",
        Unresolved = "unresolved",
        Rejected = "rejected",
        Outdated = "outdated",
    }
}

string_enum! {
    /// `RevisionDecision.missing[].action`.
    pub enum RevisionMissingAction {
        Reanchor = "reanchor",
        Remove = "remove",
    }
}

/// One entry of `RevisionDecision.missing`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionMissing {
    pub id: String,
    pub action: RevisionMissingAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionDecision {
    pub id: String,
    pub status: RevisionDecisionStatus,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciliation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<Vec<RevisionMissing>>,
}

/// `before` and `after` are what an element was and is, as JSON; `null` when it was or is not there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionChange {
    pub id: String,
    pub before: Value,
    pub after: Value,
}

string_enum! {
    /// `RevisionReview.state`.
    pub enum RevisionReviewState {
        Selected = "selected",
        Proposed = "proposed",
        Reviewed = "reviewed",
        Committing = "committing",
        Committed = "committed",
        Done = "done",
    }
}

/// `FeedbackRequest & { contextReason: string | null }`: the request's fields, then `contextReason`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionRequest {
    #[serde(flatten)]
    pub request: FeedbackRequest,
    pub context_reason: Option<String>,
}

/// One entry of `RevisionReview.proposals`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionProposal {
    pub id: String,
    pub changes: Vec<RevisionChange>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionReview {
    pub ok: bool,
    pub run_id: String,
    pub state: RevisionReviewState,
    pub expected: ArtifactIdentity,
    pub index: String,
    pub previous_artifact: String,
    pub requests: Vec<RevisionRequest>,
    pub include: Vec<String>,
    pub resolve: ResolveReport,
    pub decisions: Vec<RevisionDecision>,
    /// Required for service acceptance; binds the attempt, candidate and reviewed decisions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_token: Option<String>,
    pub changes: Vec<RevisionChange>,
    pub proposals: Vec<RevisionProposal>,
    pub source_before: Vec<RevisionSource>,
    pub source: Vec<RevisionSource>,
    pub issues: Vec<Issue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readiness: Option<ReadinessReport>,
}

/// `text` is `None` (written as `null`) when the file is not there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionSource {
    pub file: String,
    pub side: FeedbackSide,
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobReviewAction {
    pub attempt_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<Vec<RevisionDecision>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_token: Option<String>,
}
