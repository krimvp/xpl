//! Port of `packages/core/src/validate.ts`. Not ported yet, except the types below.

use serde::{Deserialize, Serialize};

use crate::schema::True;
use crate::string_enum;

// ─── Types only (added with jobs.rs, which needs them) ─────────────────────────────────────────

string_enum! {
    pub enum IssueSeverity {
        Error = "error",
        Warning = "warning",
    }
}

string_enum! {
    /// - `schema`: wrong shape or type of a field, unknown enum value.
    /// - `duplicate-id`, `bad-id`: id namespace and prefix rules.
    /// - `unknown-id`: a referenced id neither exists nor is derivable.
    /// - `anchor-drifted`, `anchor-missing`, `anchor-invalid`: anchor problems.
    /// - `evidence`: an llm edge lacks an anchor inside `from` or `to`.
    /// - `frame`, `cycle`, `step`, `commit`: the remaining structural rules.
    /// - `change`: the change record (`Explainer.change`) is malformed, or its head is not the commit of the index.
    /// - `review`: a stored author-review record has a malformed shape (outdated scopes are retained).
    /// - `protected`: (patches only) a change was skipped because the element or field belongs to the user.
    pub enum IssueCode {
        Schema = "schema",
        DuplicateId = "duplicate-id",
        BadId = "bad-id",
        UnknownId = "unknown-id",
        AnchorInvalid = "anchor-invalid",
        AnchorDrifted = "anchor-drifted",
        AnchorMissing = "anchor-missing",
        Evidence = "evidence",
        Frame = "frame",
        Cycle = "cycle",
        Step = "step",
        Commit = "commit",
        Change = "change",
        Review = "review",
        Protected = "protected",
    }
}

/// Field order: as the validator pushes an issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub severity: IssueSeverity,
    /// JSON-pointer-ish location, e.g. `views[1].steps[2].anchors[0]`. Empty for the whole explainer.
    pub path: String,
    /// The element / view / tour / step the issue belongs to, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<IssueCode>,
    /// Anchor problems (drifted, missing) of an element whose anchors the user owns (origin `user`, or `anchors`
    /// / `steps` in `userFields`). An llm patch cannot repair them, so `applyPatch` never lets them reject one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_locked: Option<True>,
}
