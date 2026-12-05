//! Build progress events, for the progress line of `xpl index`.

use serde::{Deserialize, Serialize};
use xpl_core::string_enum;

string_enum! {
    /// `IndexProgress.phase`.
    pub enum IndexPhase {
        Discovering = "Discovering",
        Reading = "Reading",
        Extracting = "Extracting",
        Resolving = "Resolving",
        Provider = "Provider",
        Finishing = "Finishing",
    }
}

/// In-memory build events; never part of the saved index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexProgress {
    pub phase: IndexPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

impl IndexProgress {
    /// An event that only names its phase: `{ phase }`.
    pub fn new(phase: IndexPhase) -> IndexProgress {
        IndexProgress {
            phase,
            completed: None,
            total: None,
            provider: None,
        }
    }
}
