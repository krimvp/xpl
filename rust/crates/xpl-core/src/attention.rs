//! What a managed service reports as needing attention (its watch and jobs).

use serde::{Deserialize, Serialize};

use crate::string_enum;

/// Live managed-service attention. Never embedded in portable explanation snapshots.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchAttention {
    pub enabled: bool,
    pub instance_id: String,
    /// `null` when there is no watch.
    pub watch: Option<WatchAttentionWatch>,
    pub guides: Vec<WatchAttentionGuide>,
}

/// `WatchAttention.watch`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchAttentionWatch {
    pub state: WatchState,
    pub stale: bool,
    pub generation: i64,
    /// Written as `null` when absent.
    pub index: Option<WatchAttentionIndex>,
    /// Written as `null` when absent.
    pub error: Option<String>,
}

string_enum! {
    /// `WatchAttention.watch.state`.
    pub enum WatchState {
        Pending = "pending",
        Building = "building",
        Current = "current",
        Failed = "failed",
        Paused = "paused",
        Stopped = "stopped",
    }
}

/// `WatchAttention.watch.index`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchAttentionIndex {
    pub path: String,
    pub commit: String,
}

/// One entry of `WatchAttention.guides`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchAttentionGuide {
    pub name: String,
    /// Written as `null` when absent.
    pub path: Option<String>,
    pub title: String,
    /// Written as `null` when absent.
    pub counts: Option<WatchAttentionCounts>,
    pub elements: Vec<WatchAttentionElement>,
    pub errors: Vec<String>,
    pub resolve_command: String,
    pub revision_command: String,
}

/// `WatchAttention.guides[].counts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchAttentionCounts {
    pub moved: i64,
    pub drifted: i64,
    pub missing: i64,
}

/// One entry of `WatchAttention.guides[].elements`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchAttentionElement {
    pub id: String,
    pub file: String,
    pub status: WatchAttentionStatus,
}

string_enum! {
    /// `WatchAttention.guides[].elements[].status`.
    pub enum WatchAttentionStatus {
        Moved = "moved",
        Drifted = "drifted",
        Missing = "missing",
    }
}
