//! Port of `packages/core/src/readiness.ts`. Not ported yet, except the types below.

use serde::{Deserialize, Serialize};

// ─── Types only (added with feedback.rs, which needs them) ──────────────────────────────────────

/// What a reader saw: the hash of the explainer and the hash of the indexed source it was shown with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactIdentity {
    pub explainer_hash: String,
    pub source_hash: String,
}
