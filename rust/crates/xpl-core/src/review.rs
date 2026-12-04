//! Port of `packages/core/src/review.ts`.
//!
//! Scoped author inspection. Separate from artifact identity and source-anchor validity.
//!
//! A review record and its scope are read as stored JSON (`&Value`): `review_shape_issues` is what checks
//! them, and the fingerprint hashes the scope as it is written. Where TypeScript fails with a `TypeError` on
//! data of the wrong type (an explainer without `nodes`, a `null` in a list of records, a scope whose
//! `content` is a number), `review_fingerprint` returns an error with the message V8 gives (PORTING.md,
//! Decisions 9); `check_review` turns every error into `out-of-date`, as TypeScript's `catch` does.
//!
//! One answer differs from TypeScript on purpose: `review_source_files` gives paths (`Vec<String>`), so it
//! leaves out the entries of `scope.files` that are no text, where TypeScript hands them back. No scope that
//! `review_shape_issues` accepts has such an entry.

use indexmap::IndexSet;
use serde::Serialize;
use serde_json::{json, Value};

use crate::anchors::{collect_anchors, is_base_anchor, resolve_with, TextCache};
use crate::change::{base_file_of, base_path_of, ChangeEnds, ShapeIssue};
use crate::index_model::IndexModel;
use crate::schema::{AnchorStatus, Explainer, ReviewFingerprint};
use crate::string_enum;
use crate::text::hash_text;
use crate::util::{
    arr, cmp, js_entries, js_strict_equal, js_string, js_trim, js_truthy, json_stringify,
    str_field, JsonMap,
};
use crate::Error;

const COLLECTIONS: [&str; 5] = ["nodes", "edges", "concepts", "views", "tours"];
const VERSION: &str = "xpl-review@1";

/// `/^sha256-v2:[0-9a-f]{12}$/`
fn is_hash(text: &str) -> bool {
    text.strip_prefix("sha256-v2:").is_some_and(|hex| {
        hex.len() == 12 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// A valid UTC ISO timestamp as TypeScript accepts it: `2026-10-04T12:00:00Z` or with `.123` before the `Z`,
/// naming a real moment.
///
/// TypeScript tests the form with a regular expression, then that `Date` reads the text and writes the same
/// text back. That holds exactly when the month, the day of that month, the hour (0 to 23), the minute and
/// the second (0 to 59) exist: `Date` reads `02-30` as March 2 and `24:00:00` as the next day, which it
/// writes back differently.
fn is_utc_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    let form: &[u8] = match bytes.len() {
        20 => b"dddd-dd-ddTdd:dd:ddZ",
        24 => b"dddd-dd-ddTdd:dd:dd.dddZ",
        _ => return false,
    };
    let fits = bytes.iter().zip(form).all(|(byte, want)| match want {
        b'd' => byte.is_ascii_digit(),
        other => byte == other,
    });
    if !fits {
        return false;
    }
    let number = |from: usize, to: usize| {
        bytes[from..to]
            .iter()
            .fold(0u32, |n, digit| n * 10 + u32::from(digit - b'0'))
    };
    let (year, month, day) = (number(0, 4), number(5, 7), number(8, 10));
    let (hour, minute, second) = (number(11, 13), number(14, 16), number(17, 19));
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day) && hour <= 23 && minute <= 59 && second <= 59
}

/// Validates stored/input review shapes without requiring historical content to still exist.
///
/// `stored`: the record is one an explainer holds (it has `sourceCommit`); `false` for the review a patch
/// brings. TypeScript's default is `true`.
pub fn review_shape_issues(value: &Value, stored: bool) -> Vec<ShapeIssue> {
    let mut issues: Vec<ShapeIssue> = Vec::new();
    let mut error = |path: &str, message: &str| {
        issues.push(ShapeIssue {
            path: path.to_string(),
            message: message.to_string(),
        });
    };
    fn unknown_fields(
        raw: &JsonMap,
        allowed: &[&str],
        prefix: &str,
        error: &mut impl FnMut(&str, &str),
    ) {
        for (key, _) in js_entries(raw) {
            if !allowed.contains(&key.as_str()) {
                error(
                    &format!("{prefix}.{key}"),
                    &format!("Unknown review field {key}."),
                );
            }
        }
    }
    fn nonempty(v: Option<&Value>) -> bool {
        v.and_then(Value::as_str)
            .is_some_and(|text| !js_trim(text).is_empty())
    }
    // an array of distinct non-empty strings
    fn strings(v: Option<&Value>) -> Option<Vec<&str>> {
        let items = v?.as_array()?;
        let texts: IndexSet<&str> = items
            .iter()
            .filter(|item| nonempty(Some(item)))
            .filter_map(Value::as_str)
            .collect();
        (texts.len() == items.len()).then(|| texts.into_iter().collect())
    }
    let Some(record) = value.as_object() else {
        return vec![ShapeIssue {
            path: "review".to_string(),
            message: "Review must be an object.".to_string(),
        }];
    };
    let mut allowed = vec![
        "reviewer",
        "reviewedAt",
        "scope",
        "omissions",
        "fingerprint",
    ];
    if stored {
        allowed.push("sourceCommit");
    }
    unknown_fields(record, &allowed, "review", &mut error);
    if !nonempty(record.get("reviewer")) {
        error(
            "review.reviewer",
            "Reviewer must be a non-empty self-reported name.",
        );
    }
    if !record
        .get("reviewedAt")
        .and_then(Value::as_str)
        .is_some_and(is_utc_timestamp)
    {
        error(
            "review.reviewedAt",
            "Review time must be a valid UTC ISO timestamp.",
        );
    }
    if !record
        .get("omissions")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().all(|item| nonempty(Some(item))))
    {
        error(
            "review.omissions",
            "Omissions must be an array of non-empty descriptions (empty means none named).",
        );
    }
    if stored && !nonempty(record.get("sourceCommit")) {
        error(
            "review.sourceCommit",
            "Review source commit must be a non-empty string.",
        );
    }
    match record.get("scope").and_then(Value::as_object) {
        None => error("review.scope", "Review scope must be an object."),
        Some(scope) => {
            unknown_fields(
                scope,
                &["content", "source", "files"],
                "review.scope",
                &mut error,
            );
            let content = scope.get("content");
            if content.and_then(Value::as_str) != Some("all")
                && !strings(content).is_some_and(|ids| !ids.is_empty())
            {
                error(
                    "review.scope.content",
                    "Content scope must be all or a non-empty list of unique stored IDs.",
                );
            }
            if !matches!(
                scope.get("source").and_then(Value::as_str),
                Some("anchored" | "repository")
            ) {
                error(
                    "review.scope.source",
                    "Source scope must be anchored or repository.",
                );
            }
            if let Some(files) = scope.get("files") {
                let relative = |f: &&str| {
                    !(f.starts_with('/')
                        || f.contains('\\')
                        || f.split('/').any(|s| s == ".." || s == "." || s.is_empty()))
                };
                if !strings(Some(files)).is_some_and(|files| files.iter().all(relative)) {
                    error(
                        "review.scope.files",
                        "Review files must be unique repository-relative paths.",
                    );
                }
            }
        }
    }
    let fingerprint = record
        .get("fingerprint")
        .and_then(Value::as_object)
        .filter(|fingerprint| {
            fingerprint.get("version").and_then(Value::as_str) == Some(VERSION)
                && ["contentHash", "evidenceHash"].iter().all(|key| {
                    fingerprint
                        .get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(is_hash)
                })
        });
    match fingerprint {
        None => error(
            "review.fingerprint",
            "Review fingerprint must be xpl-review@1 with content and evidence hashes.",
        ),
        Some(fingerprint) => unknown_fields(
            fingerprint,
            &["version", "contentHash", "evidenceHash"],
            "review.fingerprint",
            &mut error,
        ),
    }
    issues
}

/// An object with its keys sorted as `Object.keys(value).sort()` sorts them.
fn sorted_object(mut entries: Vec<(String, Value)>) -> Value {
    entries.sort_by(|a, b| cmp(&a.0, &b.0));
    Value::Object(entries.into_iter().collect())
}

/// Sorted keys; author ownership and anchor locations do not change inspected prose/evidence.
fn project(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(project).collect()),
        Value::Object(record) => {
            let anchor = ["file", "role", "hash"]
                .iter()
                .all(|key| record.get(*key).is_some_and(Value::is_string));
            sorted_object(
                record
                    .iter()
                    .filter(|(key, _)| {
                        *key != "provenance" && !(anchor && (*key == "span" || *key == "resolved"))
                    })
                    .map(|(key, item)| (key.clone(), project(item)))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// What TypeScript's `[...new Set([...indexed, ...(scope.files ?? [])])].sort()` holds: entries that are no
/// text stay in (a file named `3` is then "not indexed"), text is spread into its characters, and anything
/// else that cannot be spread is a `TypeError`.
fn source_file_values(scope: &Value, index: &IndexModel) -> Result<Vec<Value>, Error> {
    let mut files: Vec<Value> = Vec::new();
    let mut add = |file: Value| {
        if !files
            .iter()
            .any(|known| js_strict_equal(Some(known), Some(&file)))
        {
            files.push(file);
        }
    };
    if str_field(scope, "source") == Some("repository") {
        index.files().iter().for_each(|f| add(json!(f.path)));
    }
    match scope.get("files") {
        None | Some(Value::Null) => {}
        Some(Value::Array(listed)) => listed.iter().for_each(|file| add(file.clone())),
        Some(Value::String(text)) => text.chars().for_each(|ch| add(json!(ch.to_string()))),
        Some(_) => {
            return Err(Error::new(
                "Spread syntax requires ...iterable[Symbol.iterator] to be a function",
            ))
        }
    }
    // `sort()` without a comparator compares what `String(entry)` gives
    files.sort_by_cached_key(|file| js_string(Some(file)).encode_utf16().collect::<Vec<u16>>());
    Ok(files)
}

/// Whole indexed files explicitly added to scoped anchor evidence.
///
/// `scope` is `review.scope` as stored. A scope `review_shape_issues` accepts gives what TypeScript gives.
/// For one it rejects, the answer holds the entries of `files` that are text and leaves the others out
/// (TypeScript hands them back as they are), and it is empty where TypeScript fails with a `TypeError`
/// (`files` is a number or an object); `review_fingerprint` fails in both cases as TypeScript does.
pub fn review_source_files(scope: &Value, index: &IndexModel) -> Vec<String> {
    source_file_values(scope, index)
        .unwrap_or_default()
        .iter()
        .filter_map(|file| file.as_str().map(str::to_string))
        .collect()
}

/// The message of V8 for reading a property of `undefined` or `null`.
fn cannot_read(of: Option<&Value>, property: &str) -> Error {
    let what = if of.is_none() { "undefined" } else { "null" };
    Error::new(format!(
        "Cannot read properties of {what} (reading '{property}')"
    ))
}

/// Fingerprint exactly the selected stored records and their attached evidence. No dependency closure:
/// a view includes its own steps, a tour includes its code overrides, but neither includes other records'
/// prose/anchors unless named. Additional files or repository scope explicitly widen source inspection.
/// Fails for missing scope/evidence or stale anchors; cached locations never substitute for source.
///
/// `scope` is the review scope as written (`review.scope`, or the scope a new review names).
pub fn review_fingerprint(
    explainer: &Explainer,
    index: &IndexModel,
    texts: &TextCache<'_>,
    scope: &Value,
) -> Result<ReviewFingerprint, Error> {
    if scope.is_null() {
        return Err(cannot_read(Some(scope), "content"));
    }
    // `scope.content === "all" ? undefined : new Set(scope.content)`
    let wanted: Option<Vec<Value>> = match scope.get("content") {
        Some(Value::String(all)) if all == "all" => None,
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(ids)) => Some(ids.clone()),
        Some(Value::String(text)) => Some(text.chars().map(|ch| json!(ch.to_string())).collect()),
        Some(other) => {
            let what = match other {
                Value::Object(_) => "object".to_string(),
                Value::Bool(flag) => format!("boolean {flag}"),
                number => format!("number {}", js_string(Some(number))),
            };
            return Err(Error::new(format!(
                "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
            )));
        }
    };
    // the selected explainer, when the scope names records: only its five lists matter from here on
    let mut selected = JsonMap::new();
    for key in COLLECTIONS {
        let records = match explainer.get(key) {
            Some(Value::Array(records)) => records,
            list @ (None | Some(Value::Null)) => return Err(cannot_read(list, "filter")),
            Some(_) => return Err(Error::new("explainer[key].filter is not a function")),
        };
        let Some(wanted) = &wanted else { continue };
        let mut kept: Vec<Value> = Vec::new();
        for record in records {
            if record.is_null() {
                return Err(cannot_read(Some(record), "id"));
            }
            // `wanted.has(record.id)`: text and numbers have no id, and no id is in no set
            let id = record.get("id");
            if id.is_some() && wanted.iter().any(|w| js_strict_equal(id, Some(w))) {
                kept.push(record.clone());
            }
        }
        selected.insert(key.to_string(), Value::Array(kept));
    }
    let selected: Option<Explainer> = wanted.as_ref().map(|_| Explainer(selected));
    if let (Some(wanted), Some(selected)) = (&wanted, &selected) {
        for id in wanted {
            let found = COLLECTIONS.iter().any(|key| {
                arr(selected.get(key))
                    .iter()
                    .any(|record| js_strict_equal(record.get("id"), Some(id)))
            });
            if !found {
                return Err(Error::new(format!(
                    "Reviewed content {} is missing.",
                    js_string(Some(id))
                )));
            }
        }
    }
    let chosen = selected.as_ref().unwrap_or(explainer);

    let mut content: Vec<(String, Value)> = Vec::new();
    if wanted.is_none() {
        let Some(repo) = explainer.get("repo").filter(|repo| !repo.is_null()) else {
            return Err(cannot_read(explainer.get("repo"), "name"));
        };
        if let Some(title) = explainer.get("title") {
            content.push(("title".to_string(), project(title)));
        }
        let repo_fields = ["name", "url"]
            .iter()
            .filter_map(|key| Some(((*key).to_string(), project(repo.get(*key)?))))
            .collect();
        content.push(("repo".to_string(), sorted_object(repo_fields)));
        for key in ["scope", "change"] {
            if let Some(value) = explainer.get(key) {
                content.push((key.to_string(), project(value)));
            }
        }
    }
    for key in COLLECTIONS {
        content.push((
            key.to_string(),
            project(chosen.get(key).unwrap_or(&Value::Null)),
        ));
    }

    let change = explainer.get("change");
    let mut evidence: Vec<Value> = Vec::new();
    for site in collect_anchors(chosen) {
        let anchor = site.anchor;
        let file = anchor.get("file");
        let file_text = match file {
            None => "undefined".to_string(),
            Some(file) => js_string(Some(file)),
        };
        let file_name = file.and_then(Value::as_str);
        let text = if is_base_anchor(anchor) {
            change
                .filter(|change| js_truthy(Some(change)))
                .and_then(|change| {
                    let base_file = base_file_of(Some(change), file_name?)?;
                    texts.text_at(change.base(), base_path_of(base_file))
                })
        } else {
            file_name.and_then(|file| texts.text(file))
        };
        if text.is_none() {
            return Err(Error::new(format!(
                "Reviewed evidence {file_text} is unavailable."
            )));
        }
        let resolved = resolve_with(anchor, index, texts, change)?;
        if resolved
            .reason
            .as_deref()
            .is_some_and(|reason| !reason.is_empty())
            || !matches!(resolved.status, AnchorStatus::Ok | AnchorStatus::Moved)
        {
            return Err(Error::new(format!(
                "Reviewed evidence {file_text} is stale or missing."
            )));
        }
        let mut entry: Vec<(String, Value)> = vec![
            ("path".to_string(), json!(site.path)),
            ("hash".to_string(), json!(resolved.hash)),
        ];
        for key in ["file", "at", "symbol", "role"] {
            if let Some(value) = anchor.get(key) {
                entry.push((key.to_string(), project(value)));
            }
        }
        evidence.push(sorted_object(entry));
    }
    let mut manifest: Vec<Value> = Vec::new();
    for file in source_file_values(scope, index)? {
        let path = js_string(Some(&file));
        if !file.is_string() || !index.has_file(&path) {
            return Err(Error::new(format!("Reviewed file {path} is not indexed.")));
        }
        let Some(text) = texts.text(&path) else {
            return Err(Error::new(format!("Reviewed file {path} is unavailable.")));
        };
        manifest.push(json!({ "hash": hash_text(text.as_str()), "path": path }));
    }
    let content_json = sorted_object(vec![
        ("scope".to_string(), project(scope)),
        ("content".to_string(), sorted_object(content)),
    ]);
    let evidence_json = sorted_object(vec![
        ("evidence".to_string(), Value::Array(evidence)),
        ("files".to_string(), Value::Array(manifest)),
    ]);
    Ok(ReviewFingerprint {
        version: VERSION.to_string(),
        content_hash: hash_text(&json_stringify(&content_json)),
        evidence_hash: hash_text(&json_stringify(&evidence_json)),
    })
}

string_enum! {
    /// What `check_review` finds.
    pub enum ReviewStatus {
        Unchecked = "unchecked",
        Reviewed = "reviewed",
        OutOfDate = "out-of-date",
    }
}

/// The result of `check_review`: TypeScript's `{ status }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewCheck {
    pub status: ReviewStatus,
}

/// Missing legacy records are unchecked; invalid/unavailable scope never becomes a current review.
pub fn check_review(
    explainer: &Explainer,
    index: &IndexModel,
    texts: &TextCache<'_>,
) -> ReviewCheck {
    let status = match explainer.get("review") {
        None => ReviewStatus::Unchecked,
        Some(review) if !review_shape_issues(review, true).is_empty() => ReviewStatus::OutOfDate,
        Some(review) => {
            let scope = review.get("scope").unwrap_or(&Value::Null);
            let stored = |key: &str| review.get("fingerprint").and_then(|f| str_field(f, key));
            match review_fingerprint(explainer, index, texts, scope) {
                Ok(current)
                    if Some(current.content_hash.as_str()) == stored("contentHash")
                        && Some(current.evidence_hash.as_str()) == stored("evidenceHash") =>
                {
                    ReviewStatus::Reviewed
                }
                _ => ReviewStatus::OutOfDate,
            }
        }
    };
    ReviewCheck { status }
}
