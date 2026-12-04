//! Port of `packages/core/src/feedback.ts`.
//!
//! Reader feedback stays separate from explanation content. Context never changes on import or retry.
//!
//! The parsers take the JSON as it was read (`&Value`) and give typed values back, with the keys in the
//! order `parseFeedbackRequest` writes them. They check in the order the TypeScript checks, so the first
//! error of a value with several is the same one.
//!
//! TypeScript compares two requests, or two answers, as `JSON.stringify` text, which depends on the order
//! of their keys. Here they are typed, so two values with the same content are always the same: a request
//! that some other code built with its keys in another order is a conflict in TypeScript and not here.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::readiness::ArtifactIdentity;
use crate::schema::Range;
use crate::string_enum;
use crate::text::{hash_text, slice_lines, split_lines};
use crate::util::{js_trim, utf16_len, JsonMap};
use crate::Error;

pub const FEEDBACK_SCHEMA: &str = "code-explainer/feedback@1";

string_enum! {
    pub enum FeedbackKind {
        Correct = "correct",
        Explain = "explain",
        Expand = "expand",
    }
}

string_enum! {
    pub enum FeedbackStatus {
        Pending = "pending",
        Addressed = "addressed",
        Unresolved = "unresolved",
        Rejected = "rejected",
        Outdated = "outdated",
    }
}

string_enum! {
    /// The side of a change a source selection is on: the code as it is, or the base of the change.
    pub enum FeedbackSide {
        Head = "head",
        Base = "base",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackOutcome {
    /// Starts at zero; only an author's locked outcome recording increments this counter.
    pub revision: i64,
    pub status: FeedbackStatus,
    pub reason: String,
    pub at: String,
}

/// `FeedbackRequest["range"]`: a repository-relative, positive inclusive source selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackRange {
    pub file: String,
    pub from_line: i64,
    pub to_line: i64,
    pub side: FeedbackSide,
}

/// Field order: as `parseFeedbackRequest` writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackRequest {
    pub id: String,
    pub element_id: String,
    pub kind: FeedbackKind,
    /// Freshness warning on the original viewed snapshot; requires explicit reconciliation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explainer: Option<String>,
    pub at: String,
    /// `None` (written as `null`) only for migrated legacy requests whose original snapshot was never
    /// recorded.
    pub context: Option<ArtifactIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<FeedbackRange>,
    /// Immutable source-linked answers; independent of author revision outcomes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<FeedbackAnswer>>,
    pub outcome: FeedbackOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedAnswerSource {
    pub file: String,
    pub side: FeedbackSide,
    pub text: String,
    pub hash: String,
}

/// A source selection with the text an answer quotes from it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerReference {
    pub file: String,
    pub from_line: i64,
    pub to_line: i64,
    pub side: FeedbackSide,
    pub quote: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackAnswer {
    pub id: String,
    pub request_id: String,
    pub context: ArtifactIdentity,
    pub at: String,
    pub text: String,
    pub references: Vec<AnswerReference>,
    pub sources: Vec<RecordedAnswerSource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackFile {
    /// Always [`FEEDBACK_SCHEMA`].
    pub schema: String,
    pub requests: Vec<FeedbackRequest>,
}

// ─── Reading loose values ───────────────────────────────────────────────────────────────────────

/// `object(value, field, shape)`: `field` is `None` where TypeScript passes none.
fn object<'a>(
    value: Option<&'a Value>,
    field: Option<&str>,
    shape: &str,
) -> Result<&'a JsonMap, Error> {
    match value {
        Some(Value::Object(map)) => Ok(map),
        _ => Err(Error::new(match field {
            Some(field) => format!("{field} must be an object{shape}"),
            None => "expected an object".to_string(),
        })),
    }
}

fn checked_text<'a>(value: Option<&'a str>, field: &str, max: usize) -> Result<&'a str, Error> {
    match value {
        Some(text) if !js_trim(text).is_empty() && utf16_len(text) <= max => Ok(text),
        _ => Err(Error::new(format!(
            "{field} must be a non-empty string of at most {max} characters"
        ))),
    }
}

fn text<'a>(value: Option<&'a Value>, field: &str, max: usize) -> Result<&'a str, Error> {
    checked_text(value.and_then(Value::as_str), field, max)
}

static TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]+))?(?:Z|[+-]([0-9]{2}):([0-9]{2}))$",
    )
    .expect("a valid pattern")
});

/// The pattern of `timestamp`, and `Number.isFinite(Date.parse(at))` for a text of that pattern, as V8
/// answers it: month 1 to 12, day 1 to 31 whatever the month (30 February is 1 March), hour 24 only as
/// `24:00:00` with a fraction of zeros, an offset below 24:00.
fn is_iso_timestamp(at: &str) -> bool {
    let Some(parts) = TIMESTAMP.captures(at) else {
        return false;
    };
    let number = |n: usize| -> u32 {
        parts
            .get(n)
            .and_then(|digits| digits.as_str().parse().ok())
            .unwrap_or(0)
    };
    let (month, day, hour, minute, second) =
        (number(2), number(3), number(4), number(5), number(6));
    let fraction_is_zero = parts
        .get(7)
        .is_none_or(|digits| digits.as_str().bytes().all(|digit| digit == b'0'));
    (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && minute <= 59
        && second <= 59
        && (hour <= 23 || (hour == 24 && minute == 0 && second == 0 && fraction_is_zero))
        && number(8) <= 23
        && number(9) <= 59
}

fn checked_timestamp(value: Option<&str>) -> Result<&str, Error> {
    let at = checked_text(value, "at", 40)?;
    if !is_iso_timestamp(at) {
        return Err(Error::new("at must be an ISO timestamp"));
    }
    Ok(at)
}

fn timestamp(value: Option<&Value>) -> Result<&str, Error> {
    checked_timestamp(value.and_then(Value::as_str))
}

/// `typeof value === "number" && Number.isInteger(value)`: `5.0` in a file is an integer to JavaScript.
fn integer(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite() && number.fract() == 0.0)
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `parseFeedbackRange(value)`. With `lines`, they stand for `fromLine` and `toLine` of the value
/// (TypeScript's `{ ...data, fromLine: 1, toLine: 1 }`).
fn parse_range(selected: &JsonMap, lines: Option<(i64, i64)>) -> Result<FeedbackRange, Error> {
    let file = text(selected.get("file"), "range.file", 2000)?;
    if file.starts_with('/')
        || file.contains('\\')
        || file.contains('\0')
        || file.split('/').any(|part| matches!(part, ".." | "." | ""))
    {
        return Err(Error::new("range.file must be a repository-relative path"));
    }
    let (from_line, to_line) = match lines {
        Some(lines) => lines,
        None => {
            let from = integer(selected.get("fromLine")).filter(|from| *from >= 1.0);
            let to = integer(selected.get("toLine"));
            match (from, to) {
                // a line number is an `i64` (PORTING.md, Decision 3): one above its range is the largest
                (Some(from), Some(to)) if to >= from => (from as i64, to as i64),
                _ => {
                    return Err(Error::new(
                        "range must have positive inclusive line numbers",
                    ))
                }
            }
        }
    };
    let side = selected
        .get("side")
        .and_then(Value::as_str)
        .and_then(FeedbackSide::parse)
        .ok_or_else(|| Error::new("range.side must be head or base"))?;
    Ok(FeedbackRange {
        file: file.to_string(),
        from_line,
        to_line,
        side,
    })
}

fn parse_identity(identity: &JsonMap, prefix: &str) -> Result<ArtifactIdentity, Error> {
    let field = |name: &str| -> Result<String, Error> {
        text(identity.get(name), &format!("{prefix}{name}"), 200).map(str::to_string)
    };
    Ok(ArtifactIdentity {
        explainer_hash: field("explainerHash")?,
        source_hash: field("sourceHash")?,
    })
}

// ─── Requests ───────────────────────────────────────────────────────────────────────────────────

/// Validate imported JSON and HTTP input before any store mutation.
pub fn parse_feedback_request(value: &Value) -> Result<FeedbackRequest, Error> {
    let data = object(Some(value), None, "")?;
    let kind = text(data.get("kind"), "kind", 20)?;
    let kind = FeedbackKind::parse(kind).ok_or_else(|| {
        Error::new(format!(
            "unknown feedback kind \"{kind}\" (expected correct, explain or expand)"
        ))
    })?;
    let result = object(
        data.get("outcome"),
        Some("outcome"),
        " {revision, status, reason, at}",
    )?;
    // Existing v1 exports predate counters. Their times cannot establish an ordering.
    let revision = match result.get("revision") {
        None => 0,
        given => integer(given)
            .filter(|revision| (0.0..=MAX_SAFE_INTEGER).contains(revision))
            .ok_or_else(|| Error::new("outcome.revision must be a non-negative safe integer"))?
            as i64,
    };
    let status = text(result.get("status"), "status", 20)?;
    let status = FeedbackStatus::parse(status).ok_or_else(|| {
        Error::new(format!(
            "unknown feedback status \"{status}\" (expected pending, addressed, unresolved, rejected or outdated)"
        ))
    })?;
    let context = match data.get("context") {
        Some(Value::Null) => {
            if status != FeedbackStatus::Outdated {
                return Err(Error::new("unbound legacy feedback must be outdated"));
            }
            None
        }
        given => Some(parse_identity(object(given, Some("context"), "")?, "")?),
    };
    let range = match data.get("range") {
        None => None,
        Some(given) => Some(parse_range(object(Some(given), Some("range"), "")?, None)?),
    };
    let optional = |field: &str, max: usize| -> Result<Option<String>, Error> {
        match data.get(field) {
            None => Ok(None),
            given => text(given, field, max).map(|text| Some(text.to_string())),
        }
    };
    let source_warning = optional("sourceWarning", 5000)?;
    let note = optional("note", 5000)?;
    let view = optional("view", 200)?;
    let label = optional("label", 500)?;
    let explainer = optional("explainer", 200)?;
    let id = text(data.get("id"), "id", 200)?;
    let element_id = text(data.get("elementId"), "elementId", 500)?;
    let at = timestamp(data.get("at"))?;
    let answers = match data.get("answers") {
        None => None,
        Some(given) => Some(parse_answers(given, id, context.as_ref())?),
    };
    let reason = text(result.get("reason"), "reason", 5000)?;
    let outcome_at = timestamp(result.get("at"))?;
    Ok(FeedbackRequest {
        id: id.to_string(),
        element_id: element_id.to_string(),
        kind,
        source_warning,
        note,
        view,
        label,
        explainer,
        at: at.to_string(),
        context,
        range,
        answers,
        outcome: FeedbackOutcome {
            revision,
            status,
            reason: reason.to_string(),
            at: outcome_at.to_string(),
        },
    })
}

pub fn parse_feedback_file(value: &Value) -> Result<FeedbackFile, Error> {
    let data = object(Some(value), None, "")?;
    let requests = match (data.get("schema"), data.get("requests")) {
        (Some(Value::String(schema)), Some(Value::Array(requests)))
            if schema == FEEDBACK_SCHEMA =>
        {
            requests
        }
        _ => {
            return Err(Error::new(format!(
                "expected {FEEDBACK_SCHEMA} with a requests array"
            )))
        }
    };
    let requests = requests
        .iter()
        .enumerate()
        .map(|(i, request)| {
            parse_feedback_request(request).map_err(|error| {
                let id = match request.get("id") {
                    Some(Value::String(id)) if request.is_object() => format!(" (id {id})"),
                    _ => String::new(),
                };
                Error::new(format!("request {}{id}: {}", i + 1, error.message))
            })
        })
        .collect::<Result<Vec<FeedbackRequest>, Error>>()?;
    Ok(FeedbackFile {
        schema: FEEDBACK_SCHEMA.to_string(),
        requests,
    })
}

pub fn same_feedback_context(a: Option<&ArtifactIdentity>, b: Option<&ArtifactIdentity>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a == b)
}

/// Request content is immutable; answers and revision outcomes are separate append/merge data.
pub fn same_feedback_content(a: &FeedbackRequest, b: &FeedbackRequest) -> bool {
    a.id == b.id
        && a.element_id == b.element_id
        && a.kind == b.kind
        && a.source_warning == b.source_warning
        && a.note == b.note
        && a.view == b.view
        && a.label == b.label
        && a.explainer == b.explainer
        && a.at == b.at
        && a.context == b.context
        && a.range == b.range
}

/// Revisions never decrease. Equal revisions keep the first result; original content never changes.
pub fn merge_feedback_requests(
    requests: &[FeedbackRequest],
) -> Result<Vec<FeedbackRequest>, Error> {
    let mut merged: IndexMap<&str, FeedbackRequest> = IndexMap::new();
    let mut answer_owners: HashMap<String, &str> = HashMap::new();
    for request in requests {
        let original = merged.get(request.id.as_str());
        if original.is_some_and(|original| !same_feedback_content(original, request)) {
            return Err(Error::new(format!(
                "request ID {} conflicts with its original content",
                request.id
            )));
        }
        let mut chosen = match original {
            Some(original) if request.outcome.revision <= original.outcome.revision => {
                original.clone()
            }
            _ => request.clone(),
        };
        let mut answers: IndexMap<String, FeedbackAnswer> = IndexMap::new();
        let earlier = original.and_then(|original| original.answers.as_ref());
        for answer in earlier.into_iter().chain(&request.answers).flatten() {
            let owner = answer_owners.insert(answer.id.clone(), &request.id);
            if owner.is_some_and(|owner| owner != request.id) {
                return Err(Error::new(format!(
                    "answer ID {} belongs to another request",
                    answer.id
                )));
            }
            let previous = answers.insert(answer.id.clone(), answer.clone());
            if previous.is_some_and(|previous| previous != *answer) {
                return Err(Error::new(format!(
                    "answer ID {} conflicts with its original content",
                    answer.id
                )));
            }
        }
        if !answers.is_empty() {
            chosen.answers = Some(answers.into_values().collect());
        }
        merged.insert(&request.id, chosen);
    }
    Ok(merged.into_values().collect())
}

/// A pending request that asks the same thing as `request` under another id: the same guide, element, kind,
/// note and code range, from the same snapshot. A reader who clicks "Save" twice saves one request.
pub fn duplicate_request<'a>(
    requests: &'a [FeedbackRequest],
    request: &FeedbackRequest,
) -> Option<&'a FeedbackRequest> {
    let key = |r: &'_ FeedbackRequest| {
        (
            r.explainer.clone(),
            r.element_id.clone(),
            r.kind,
            r.note.as_deref().map(|note| js_trim(note).to_string()),
            r.range.clone(),
            r.context.clone(),
        )
    };
    let wanted = key(request);
    requests.iter().find(|r| {
        r.id != request.id && r.outcome.status == FeedbackStatus::Pending && key(r) == wanted
    })
}

/// Why a request whose page did not record what the reader saw is outdated.
pub const FEEDBACK_NOT_RECORDED: &str =
    "The page did not record what the reader saw: check the request against the current text before you answer it.";

/// Outdated context is reported separately, so importing an old result never discards its reason.
pub fn feedback_context_reason(
    request: &FeedbackRequest,
    current: &ArtifactIdentity,
) -> Option<String> {
    if let Some(warning) = request.source_warning.as_deref().filter(|w| !w.is_empty()) {
        return Some(format!("Original source snapshot was stale: {warning}"));
    }
    if same_feedback_context(request.context.as_ref(), Some(current)) {
        return None;
    }
    Some(match request.context {
        None => FEEDBACK_NOT_RECORDED.to_string(),
        Some(_) => "The guide or its code changed after the reader asked: check the request against the current text before you answer it.".to_string(),
    })
}

// ─── Answers ────────────────────────────────────────────────────────────────────────────────────

/// Parse and hash recorded evidence before using it as an answer's validation source.
pub fn parse_answer_sources(value: &Value) -> Result<Vec<RecordedAnswerSource>, Error> {
    let entries = match value {
        Value::Array(entries) if entries.len() <= 10000 => entries,
        _ => {
            return Err(Error::new(
                "answer sources must be an array of at most 10000 files",
            ))
        }
    };
    let mut seen: HashSet<(FeedbackSide, &str)> = HashSet::new();
    let mut sources = Vec::new();
    for entry in entries {
        let data = object(Some(entry), None, "")?;
        let FeedbackRange { file, side, .. } = parse_range(data, Some((1, 1)))?;
        let recorded = data.get("text").and_then(Value::as_str).filter(|text| {
            utf16_len(text) <= 5_000_000
                && data.get("hash").and_then(Value::as_str) == Some(hash_text(text).as_str())
        });
        let Some(recorded) = recorded else {
            return Err(Error::new(
                "recorded answer source hash does not match its text",
            ));
        };
        // the file as the entry holds it, so that the set can borrow it
        let path = data.get("file").and_then(Value::as_str).unwrap_or_default();
        if !seen.insert((side, path)) {
            return Err(Error::new("duplicate recorded answer source"));
        }
        sources.push(RecordedAnswerSource {
            file,
            side,
            text: recorded.to_string(),
            hash: text(data.get("hash"), "source.hash", 200)?.to_string(),
        });
    }
    Ok(sources)
}

/// Untrusted model output has text and exact source excerpts, never an applied guide patch.
///
/// TypeScript takes the request (`{ id, context }`); here its id and its context are two arguments.
pub fn validate_feedback_answer(
    value: &Value,
    request_id: &str,
    context: Option<&ArtifactIdentity>,
    recorded: &[RecordedAnswerSource],
    id: &str,
    at: &str,
) -> Result<FeedbackAnswer, Error> {
    let Some(context) = context else {
        return Err(Error::new("answers require recorded request context"));
    };
    let data = object(Some(value), None, "")?;
    if data.keys().any(|key| key != "text" && key != "references") {
        return Err(Error::new(
            "answer output allows only text and references; guide patches require explicit revision review",
        ));
    }
    answer(
        data.get("text"),
        data.get("references"),
        request_id,
        context,
        recorded,
        id,
        at,
    )
}

/// `validateFeedbackAnswer` after its checks of the output's shape.
fn answer(
    answer_text: Option<&Value>,
    references: Option<&Value>,
    request_id: &str,
    context: &ArtifactIdentity,
    recorded: &[RecordedAnswerSource],
    id: &str,
    at: &str,
) -> Result<FeedbackAnswer, Error> {
    let given = match references {
        Some(Value::Array(given)) if !given.is_empty() && given.len() <= 100 => given,
        _ => return Err(Error::new("answer requires 1 to 100 source references")),
    };
    // the recorded sources are checked again, as TypeScript does: a caller may have built them
    let sources = parse_answer_sources(&json!(recorded))?;
    let mut references = Vec::new();
    for entry in given {
        let range = parse_range(object(Some(entry), None, "")?, None)?;
        let source = sources
            .iter()
            .find(|source| source.file == range.file && source.side == range.side)
            .ok_or_else(|| {
                Error::new(format!(
                    "answer reference {}:{} has no recorded source",
                    range.side, range.file
                ))
            })?;
        if range.to_line > split_lines(&source.text).len() as i64 {
            return Err(Error::new(
                "answer reference is outside recorded source lines",
            ));
        }
        let quote = text(entry.get("quote"), "reference.quote", 100_000)?;
        if quote != slice_lines(&source.text, &Range::lines(range.from_line, range.to_line)) {
            return Err(Error::new(
                "answer quote does not match recorded source range",
            ));
        }
        references.push(AnswerReference {
            file: range.file,
            from_line: range.from_line,
            to_line: range.to_line,
            side: range.side,
            quote: quote.to_string(),
        });
    }
    let id = checked_text(Some(id), "answer.id", 200)?;
    let at = checked_timestamp(Some(at))?;
    let answer_text = text(answer_text, "answer.text", 100_000)?;
    let referenced = |source: &RecordedAnswerSource| {
        references
            .iter()
            .any(|reference| reference.file == source.file && reference.side == source.side)
    };
    Ok(FeedbackAnswer {
        id: id.to_string(),
        request_id: request_id.to_string(),
        context: context.clone(),
        at: at.to_string(),
        text: answer_text.to_string(),
        sources: sources
            .iter()
            .filter(|source| referenced(source))
            .cloned()
            .collect(),
        references,
    })
}

fn parse_answers(
    value: &Value,
    request_id: &str,
    context: Option<&ArtifactIdentity>,
) -> Result<Vec<FeedbackAnswer>, Error> {
    let entries = match value {
        Value::Array(entries) if entries.len() <= 1000 => entries,
        _ => {
            return Err(Error::new(
                "answers must be an array of at most 1000 entries",
            ))
        }
    };
    let mut ids: HashSet<String> = HashSet::new();
    let mut answers = Vec::new();
    for entry in entries {
        let data = object(Some(entry), None, "")?;
        let original =
            parse_identity(object(data.get("context"), Some("context"), "")?, "answer.")?;
        let same_request = data.get("requestId").and_then(Value::as_str) == Some(request_id);
        let context = match context {
            Some(context) if same_request && *context == original => context,
            _ => {
                return Err(Error::new(
                    "answer does not match original request context or ID",
                ))
            }
        };
        let request_id = checked_text(Some(request_id), "requestId", 200)?;
        let sources = parse_answer_sources(data.get("sources").unwrap_or(&Value::Null))?;
        let id = text(data.get("id"), "answer.id", 200)?;
        let at = timestamp(data.get("at"))?;
        let answer = answer(
            data.get("text"),
            data.get("references"),
            request_id,
            context,
            &sources,
            id,
            at,
        )?;
        if !ids.insert(answer.id.clone()) {
            return Err(Error::new("duplicate answer IDs"));
        }
        answers.push(answer);
    }
    Ok(answers)
}
