//! Port of `packages/core/src/readiness.ts`. Not ported yet, except the types below.

use serde::{Deserialize, Serialize};

use crate::review::ReviewStatus;
use crate::string_enum;
use crate::validate::IssueSeverity;

// ─── Types only (added with feedback.rs, which needs them) ──────────────────────────────────────

/// What a reader saw: the hash of the explainer and the hash of the indexed source it was shown with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactIdentity {
    pub explainer_hash: String,
    pub source_hash: String,
}

// ─── Types only (added with jobs.rs, which needs them) ──────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadinessFinding {
    /// `"error" | "warning"`, the values of an issue's severity.
    pub severity: IssueSeverity,
    pub code: String,
    pub element_id: String,
    pub field: String,
    pub message: String,
    pub hint: String,
}

string_enum! {
    /// `ReadinessReport.scope`.
    pub enum ReadinessScope {
        Workspace = "workspace",
        EmbeddedSnapshot = "embedded-snapshot",
    }
}

/// `ReadinessReport.review`: what `check_review` found, and whether team policy requires a review.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessReview {
    pub status: ReviewStatus,
    pub required: bool,
}

/// Field order: as `checkReadiness` writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadinessReport {
    pub ready: bool,
    pub scope: ReadinessScope,
    pub identity: ArtifactIdentity,
    /// Absent in legacy reports; freshly checked reports always include this state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReadinessReview>,
    pub errors: i64,
    pub warnings: i64,
    pub findings: Vec<ReadinessFinding>,
    /// Author's explanation of intentional omissions or warnings; never overrides blockers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_note: Option<String>,
}
