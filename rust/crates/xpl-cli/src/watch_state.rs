//! Port of `packages/cli/src/watch-state.ts`.
//!
//! A small publication record. The index is written first, then this pointer is replaced atomically.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use xpl_core::util::{js_integer, set_field, JsonMap};
use xpl_core::{string_enum, SymbolIndex};

use crate::errors::{CliError, CliResult};
use crate::fsutil::{
    atomic_write, json_file, parse_json, read_utf8, realpath, with_repository_lock,
};
use crate::node_path::{join, SEP};

/// `createHash("sha256").update(JSON.stringify(index)).digest("hex")`.
pub fn index_digest(index: &SymbolIndex) -> String {
    // an index always serializes: its maps have string keys
    let text = serde_json::to_string(index).unwrap_or_default();
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

string_enum! {
    /// `WatchState["state"]`.
    pub enum WatchPhase {
        Pending = "pending",
        Building = "building",
        Current = "current",
        Failed = "failed",
        Paused = "paused",
        Stopped = "stopped",
    }
}

/// `WatchState["index"]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchIndex {
    pub path: String,
    pub commit: String,
}

/// The fields are in the order the watcher writes them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchState {
    /// `"xpl-watch@1"`.
    pub schema: String,
    pub root: String,
    pub instance_id: String,
    pub state: WatchPhase,
    pub stale: bool,
    pub generation: i64,
    pub index: Option<WatchIndex>,
    pub index_digest: String,
    pub fingerprint: Option<String>,
    pub scip: Option<String>,
    /// Absent in older records: freshness must refuse until the watcher is restarted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precise: Option<PreciseMode>,
    pub error: Option<String>,
}

string_enum! {
    /// `"off" | "auto" | "require"`: which semantic providers a build runs (`--precise`).
    pub enum PreciseMode {
        Off = "off",
        Auto = "auto",
        Require = "require",
    }
}

static DIGEST_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-f0-9]{64}$").expect("a valid pattern"));
static INDEX_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.explainer/index-[A-Za-z0-9._-]+\.json$").expect("a valid pattern")
});

/// 2^53 - 1.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// The checks of `readWatchState` on the parsed file: the typed record, or `None` for one that is not valid.
fn checked(value: &Value, real_root: &str) -> Option<WatchState> {
    // `value === null || typeof value === "string"` for a field that must be there
    let nullable_text = |key: &str| -> Option<Option<String>> {
        match value.get(key)? {
            Value::Null => Some(None),
            Value::String(text) => Some(Some(text.clone())),
            _ => None,
        }
    };
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    if text("schema") != Some("xpl-watch@1") || text("root") != Some(real_root) {
        return None;
    }
    let instance_id = text("instanceId")?;
    let state = WatchPhase::parse(text("state")?)?;
    let stale = value.get("stale")?.as_bool()?;
    let index_digest = text("indexDigest").filter(|digest| DIGEST_RE.is_match(digest))?;
    // `Number.isSafeInteger(value.generation)` and not below zero
    let generation = value
        .get("generation")
        .filter(|generation| generation.is_number())
        .and_then(js_integer)
        .filter(|generation| (0..=MAX_SAFE_INTEGER).contains(generation))?;
    let fingerprint = nullable_text("fingerprint")?;
    let scip = nullable_text("scip")?;
    let precise = match value.get("precise") {
        None => None,
        Some(precise) => Some(PreciseMode::parse(precise.as_str()?)?),
    };
    let error = nullable_text("error")?;
    let index = match value.get("index")? {
        Value::Null => None,
        index => Some(WatchIndex {
            path: index
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| INDEX_PATH_RE.is_match(path))?
                .to_string(),
            commit: index.get("commit")?.as_str()?.to_string(),
        }),
    };
    Some(WatchState {
        schema: "xpl-watch@1".to_string(),
        root: real_root.to_string(),
        instance_id: instance_id.to_string(),
        state,
        stale,
        generation,
        index,
        index_digest: index_digest.to_string(),
        fingerprint,
        scip,
        precise,
        error,
    })
}

/// The record and the JSON it was read from (TypeScript hands out the parsed object itself, with whatever
/// other keys the file holds).
pub(crate) fn read_watch_record(root: &str) -> CliResult<Option<(WatchState, JsonMap)>> {
    let abs = join(&[root, ".explainer/service/watch.json"]);
    let read = || -> CliResult<Result<String, crate::fsutil::FsError>> {
        let real = match realpath(&abs) {
            Ok(real) => real,
            Err(error) => return Ok(Err(error)),
        };
        let real_root = match realpath(root) {
            Ok(real_root) => real_root,
            Err(error) => return Ok(Err(error)),
        };
        if !real.starts_with(&format!("{real_root}{SEP}")) {
            return Err(CliError::new("watch state path leaves its repository"));
        }
        Ok(read_utf8(&abs))
    };
    let text = match read()? {
        Ok(text) => text,
        Err(error) if error.code == "ENOENT" => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let value = parse_json(&text, &abs)?;
    let state = checked(&value, &realpath(root)?);
    match (state, value) {
        (Some(state), Value::Object(record)) => Ok(Some((state, record))),
        _ => Err(CliError::new(format!(
            "invalid watch state {abs}; inspect it before recovery"
        ))),
    }
}

pub fn read_watch_state(root: &str) -> CliResult<Option<WatchState>> {
    Ok(read_watch_record(root)?.map(|(state, _)| state))
}

/// Once service ownership is retired, its old pointer cannot select indexes for the next owner.
pub fn retire_watch_state(root: &str) -> CliResult<()> {
    let path = join(&[root, ".explainer/service/watch.json"]);
    with_repository_lock(root, &path, || {
        if let Some((previous, mut record)) = read_watch_record(root)? {
            if previous.state != WatchPhase::Stopped {
                // `{ ...previous, state: "stopped", stale: true }`: every key stays where it is
                set_field(&mut record, "state", Value::from("stopped"));
                set_field(&mut record, "stale", Value::Bool(true));
                atomic_write(&path, &json_file(&Value::Object(record)))?;
            }
        }
        Ok(())
    })
}
