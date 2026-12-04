//! Port of `packages/cli/src/requests.ts`.
//!
//! Durable feedback in .explainer/requests.json. Every mutation locks, rereads and atomically merges.
//!
//! The callbacks TypeScript awaits (`beforePublish`, `commitDecision`, `commitReceipt`, `checkStore`) are
//! closures that return `CliResult<()>`: an `Err` is a throw.
//!
//! Two helpers live here because this is the first module that needs them: [`iso_now`] is
//! `new Date().toISOString()`, and [`random_uuid`] is `randomUUID()` of `node:crypto`.

use std::hash::{BuildHasher, Hasher};

use serde_json::Value;
use xpl_core::util::{json_quote, json_stringify, set_field, JsonMap};
use xpl_core::{
    duplicate_request, hash_text, merge_feedback_requests, parse_feedback_request,
    same_feedback_content, same_feedback_context, ArtifactIdentity, FeedbackAnswer, FeedbackKind,
    FeedbackRequest, FeedbackStatus, FEEDBACK_NOT_RECORDED,
};

use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, json_file, json_parse_message, read_utf8, with_repository_lock};
use crate::node_path::join;
use crate::repo::EXPLAINER_DIR;

pub const REQUESTS_FILE: &str = "requests.json";

/// The reader's word for what a request asks.
fn kind_word(kind: FeedbackKind) -> &'static str {
    match kind {
        FeedbackKind::Correct => "correction",
        FeedbackKind::Explain => "question",
        FeedbackKind::Expand => "more detail",
    }
}

/// Requests a revision pass still has to act on.
pub fn is_open_request(request: &FeedbackRequest) -> bool {
    request.outcome.status == FeedbackStatus::Pending
        || request.outcome.status == FeedbackStatus::Unresolved
}

/// A request as `xpl feedback` and `xpl revise` print it: its id, status, kind and element, then the reader's
/// note, what the author did with it, and, while it is still open, why its context is out of date.
pub fn request_lines(request: &FeedbackRequest, context_reason: Option<&str>) -> Vec<String> {
    let open = is_open_request(request);
    let outdated = open && context_reason.is_some();
    let mut lines = vec![format!(
        "{}  {}{}  {} {}",
        request.id,
        request.outcome.status.as_str(),
        if outdated { " (outdated context)" } else { "" },
        kind_word(request.kind),
        request.element_id
    )];
    if let Some(note) = request.note.as_deref().filter(|note| !note.is_empty()) {
        lines.push(format!("  {}", json_quote(note)));
    }
    if request.outcome.status != FeedbackStatus::Pending {
        lines.push(format!("  {}", request.outcome.reason));
    }
    if let (true, Some(reason)) = (outdated, context_reason) {
        lines.push(format!("  {reason}"));
    }
    lines
}

pub type QueuedRequest = FeedbackRequest;

pub fn requests_path(root: &str) -> String {
    join(&[root, EXPLAINER_DIR, REQUESTS_FILE])
}

fn stored_request(value: &Value, position: usize) -> Result<FeedbackRequest, xpl_core::Error> {
    if let Value::Object(legacy) = value {
        if !legacy.contains_key("id") && legacy.contains_key("elementId") {
            let at = match legacy.get("at") {
                Some(Value::String(at)) => at.clone(),
                _ => "1970-01-01T00:00:00.000Z".to_string(),
            };
            let mut migrated = legacy.clone();
            set_field(
                &mut migrated,
                "id",
                Value::from(format!(
                    "legacy-{}-{position}",
                    hash_text(&json_stringify(value))
                )),
            );
            // `String(legacy.kind)`: a list of one known word passes too, and is then refused as no text
            let kind_text = xpl_core::util::js_string(legacy.get("kind"));
            let kind = if ["correct", "explain", "expand"].contains(&kind_text.as_str()) {
                legacy.get("kind").cloned().unwrap_or(Value::Null)
            } else {
                Value::from("expand")
            };
            set_field(&mut migrated, "kind", kind);
            set_field(&mut migrated, "at", Value::from(at.clone()));
            set_field(&mut migrated, "context", Value::Null);
            set_field(
                &mut migrated,
                "outcome",
                serde_json::json!({
                    "revision": 0,
                    "status": "outdated",
                    "reason": FEEDBACK_NOT_RECORDED,
                    "at": at,
                }),
            );
            return parse_feedback_request(&Value::Object(migrated));
        }
    }
    parse_feedback_request(value)
}

fn parse_store(data: &Value) -> Result<Vec<FeedbackRequest>, xpl_core::Error> {
    let Value::Array(items) = data else {
        return Err(xpl_core::Error::new("expected a JSON array"));
    };
    let requests = items
        .iter()
        .enumerate()
        .map(|(i, value)| stored_request(value, i))
        .collect::<Result<Vec<_>, _>>()?;
    let mut ids = std::collections::HashSet::new();
    if !requests.iter().all(|r| ids.insert(r.id.as_str())) {
        return Err(xpl_core::Error::new("duplicate request IDs in store"));
    }
    merge_feedback_requests(&requests)
}

/// `readRequests`: the requests of the store, or why the store cannot be read (and no requests).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadRequests {
    pub requests: Vec<FeedbackRequest>,
    pub error: Option<String>,
}

pub fn read_requests(root: &str) -> ReadRequests {
    let path = requests_path(root);
    if std::fs::metadata(&path).is_err() {
        return ReadRequests::default();
    }
    let read = || -> Result<Vec<FeedbackRequest>, String> {
        let text = read_utf8(&path).map_err(|error| error.message)?;
        let data: Value = serde_json::from_str(&text)
            .map_err(|error| json_parse_message(&text).unwrap_or_else(|| error.to_string()))?;
        parse_store(&data).map_err(|error| error.message)
    };
    match read() {
        Ok(requests) => ReadRequests {
            requests,
            error: None,
        },
        Err(message) => ReadRequests {
            requests: Vec::new(),
            error: Some(format!("{path} is not a valid request queue: {message}")),
        },
    }
}

/// The requests as the store holds them: a JSON array.
fn store_value(requests: &[FeedbackRequest]) -> Value {
    serde_json::to_value(requests).unwrap_or(Value::Null)
}

/// A callback that TypeScript awaits before or while a store is written; `Err` is a throw.
pub type Hook<'a> = &'a mut dyn FnMut() -> CliResult<()>;

fn mutate<T>(
    root: &str,
    merge: impl FnOnce(&mut Vec<FeedbackRequest>) -> CliResult<T>,
    before_publish: Option<Hook<'_>>,
) -> CliResult<T> {
    let path = requests_path(root);
    with_repository_lock(root, &path, || {
        let ReadRequests {
            mut requests,
            error,
        } = read_requests(root);
        if let Some(error) = error {
            return Err(CliError::new(error));
        }
        let result = merge(&mut requests)?;
        let checked = parse_store(&store_value(&merge_feedback_requests(&requests)?))?;
        if let Some(hook) = before_publish {
            hook()?;
        }
        atomic_write(&path, &json_file(&store_value(&checked)))?;
        Ok(result)
    })
}

/// What [`import_requests`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Imported {
    pub imported: usize,
    pub total: usize,
}

/// Portable results advance by revision; duplicate or older imports keep the current outcome.
///
/// `drop_duplicates`: keep one of the requests a reader saved twice (`duplicateRequest`), as an import from a
/// page does.
pub fn import_requests(
    root: &str,
    incoming: &[FeedbackRequest],
    drop_duplicates: bool,
) -> CliResult<Imported> {
    let checked = incoming
        .iter()
        .map(|request| parse_feedback_request(&serde_json::to_value(request).unwrap_or_default()))
        .collect::<Result<Vec<_>, _>>()?;
    mutate(
        root,
        |requests| {
            let mut fresh: Vec<FeedbackRequest> = Vec::new();
            for request in checked {
                let known: Vec<FeedbackRequest> = requests.iter().chain(&fresh).cloned().collect();
                if !drop_duplicates || duplicate_request(&known, &request).is_none() {
                    fresh.push(request);
                }
            }
            let all: Vec<FeedbackRequest> = requests.iter().chain(&fresh).cloned().collect();
            let merged = merge_feedback_requests(&all)?;
            let imported = merged.len() - requests.len();
            let total = merged.len();
            *requests = merged;
            Ok(Imported { imported, total })
        },
        None,
    )
}

/// What [`append_request`] returns.
#[derive(Clone, Debug, PartialEq)]
pub struct Appended {
    pub request: FeedbackRequest,
    pub pending: usize,
}

/// `appendRequest`. `request` is the object TypeScript gets (`Omit<FeedbackRequest, "id" | "at" | "outcome">`
/// with an optional `id` and `at`), as JSON: it is checked here.
pub fn append_request(
    root: &str,
    request: &JsonMap,
    check_store: Option<&dyn Fn() -> CliResult<()>>,
) -> CliResult<Appended> {
    let given = |key: &str| request.get(key).filter(|value| !value.is_null());
    let at = given("at")
        .cloned()
        .unwrap_or_else(|| Value::from(iso_now()));
    let mut entry = request.clone();
    set_field(
        &mut entry,
        "id",
        given("id")
            .cloned()
            .unwrap_or_else(|| Value::from(random_uuid())),
    );
    set_field(&mut entry, "at", at.clone());
    let outcome = if request.get("context") == Some(&Value::Null) {
        serde_json::json!({
            "revision": 0,
            "status": "outdated",
            "reason": FEEDBACK_NOT_RECORDED,
            "at": at,
        })
    } else {
        serde_json::json!({
            "revision": 0,
            "status": "pending",
            "reason": "Awaiting an explicit revision pass.",
            "at": at,
        })
    };
    set_field(&mut entry, "outcome", outcome);
    let entry = parse_feedback_request(&Value::Object(entry))?;
    import_requests(root, std::slice::from_ref(&entry), false)?;
    if let Some(check) = check_store {
        check()?;
    }
    let saved = read_requests(root).requests;
    Ok(Appended {
        pending: saved
            .iter()
            .filter(|r| r.outcome.status == FeedbackStatus::Pending)
            .count(),
        request: saved
            .into_iter()
            .find(|r| r.id == entry.id)
            .unwrap_or(entry),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequestOutcomeUpdate {
    pub id: String,
    pub context: Option<ArtifactIdentity>,
    pub status: FeedbackStatus,
    pub reason: String,
    /// A journaled decision retries against this baseline without incrementing its result twice.
    pub expected_revision: Option<i64>,
}

/// Only selected IDs change. A failed merge or write leaves every previous result retryable.
///
/// `commit_decision` is called under the outcome lock, after validation, before outcomes become visible.
pub fn record_outcomes(
    root: &str,
    updates: &[RequestOutcomeUpdate],
    commit_decision: Option<Hook<'_>>,
) -> CliResult<()> {
    mutate(
        root,
        |requests| {
            let mut ids = std::collections::HashSet::new();
            if !updates.iter().all(|u| ids.insert(u.id.as_str())) {
                return Err(CliError::new("duplicate selected request IDs"));
            }
            for update in updates {
                let Some(i) = requests.iter().position(|r| r.id == update.id) else {
                    return Err(CliError::new(format!("unknown request ID {}", update.id)));
                };
                let original = requests[i].clone();
                if !(original.context.is_none() && update.context.is_none())
                    && !same_feedback_context(original.context.as_ref(), update.context.as_ref())
                {
                    return Err(CliError::new(format!(
                        "original context does not match request {}",
                        update.id
                    )));
                }
                if let Some(expected) = update.expected_revision {
                    if !(0..=MAX_SAFE_INTEGER).contains(&expected) {
                        return Err(CliError::new(
                            "expectedRevision must be a non-negative safe integer",
                        ));
                    }
                    if original.outcome.revision == expected + 1
                        && original.outcome.status == update.status
                        && original.outcome.reason == update.reason
                    {
                        continue;
                    }
                    if original.outcome.revision != expected {
                        return Err(CliError::new(format!(
                            "outcome changed since selection for request {}; reconcile before retrying",
                            update.id
                        )));
                    }
                }
                let mut recorded = serde_json::to_value(&original).unwrap_or_default();
                if let Value::Object(map) = &mut recorded {
                    set_field(
                        map,
                        "outcome",
                        serde_json::json!({
                            "revision": original.outcome.revision + 1,
                            "status": update.status.as_str(),
                            "reason": update.reason,
                            "at": iso_now(),
                        }),
                    );
                }
                let recorded = parse_feedback_request(&recorded)?;
                let mut merged = merge_feedback_requests(&[original, recorded])?;
                requests[i] = merged.remove(0);
            }
            Ok(())
        },
        commit_decision,
    )
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// The completed job is the publication receipt. Replays union immutable answers without changing outcomes.
///
/// `commit_receipt` commits the job receipt after whole-store validation, before the history write.
pub fn record_answer(
    root: &str,
    original: &FeedbackRequest,
    answer: &FeedbackAnswer,
    commit_receipt: Option<Hook<'_>>,
) -> CliResult<()> {
    let stored = read_requests(root);
    if let Some(error) = stored.error {
        return Err(CliError::new(error));
    }
    let existing = stored.requests.iter().find(|r| r.id == original.id);
    if commit_receipt.is_none()
        && existing.is_some_and(|existing| {
            same_feedback_content(existing, original)
                && existing
                    .answers
                    .iter()
                    .flatten()
                    .any(|a| a.id == answer.id && a == answer)
        })
    {
        return Ok(());
    }
    mutate(
        root,
        |requests| {
            if !requests.iter().any(|r| r.id == original.id) {
                return Err(CliError::new(format!(
                    "unknown question request {}",
                    original.id
                )));
            }
            let mut incoming = serde_json::to_value(original).unwrap_or_default();
            if let Value::Object(map) = &mut incoming {
                set_field(
                    map,
                    "answers",
                    Value::Array(vec![serde_json::to_value(answer).unwrap_or_default()]),
                );
            }
            requests.push(parse_feedback_request(&incoming)?);
            Ok(())
        },
        commit_receipt,
    )
}

// ─── Clock and ids ──────────────────────────────────────────────────────────────────────────────

/// `new Date().toISOString()`: `2026-12-04T10:20:30.123Z`, in UTC, to the millisecond.
pub fn iso_now() -> String {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    iso_string(since.as_millis() as i64)
}

/// `new Date(millis).toISOString()` for a time after 1970.
pub fn iso_string(millis: i64) -> String {
    let (days, ms) = (millis.div_euclid(86_400_000), millis.rem_euclid(86_400_000));
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// `randomUUID()`: a version 4 UUID, `xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`.
pub fn random_uuid() -> String {
    // Each `RandomState` has its own random keys; the clock separates two that might share them.
    let random = || {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        hasher.finish()
    };
    let (high, low) = (random(), random());
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&high.to_be_bytes());
    bytes[8..].copy_from_slice(&low.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}
