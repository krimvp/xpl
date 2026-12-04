//! Port of `packages/core/src/readiness.ts`.
//!
//! Shared ready-export rules. Workspace discovery stays in the CLI; offline checks cover embedded source only.
//!
//! `check_readiness` and `view_content_statuses` return `Result` (PORTING.md, Decisions 9, 22, 25, 26): `Err`
//! is what TypeScript throws on an explainer validation would reject, from `validate_explainer`,
//! `derive_graph` or `lint_explainer`, and the `TypeError` `view_content_statuses` meets on a participant or
//! a step that is junk. After a clean `validate` a caller can `expect`.
//!
//! Typed answers do not echo junk (Decision 22), with two exceptions kept for `xpl status`, which counts an
//! explainer nothing has checked: a view's `type` and `title` are carried as stored, and so are the ids of
//! its unexplained steps (`null` where TypeScript lists `undefined`). An edge `summary` that is truthy but no
//! text reads as JavaScript prints it (graph.rs), so such an edge counts as explained here, where TypeScript
//! counts it as unexplained; validation rejects that summary.

use indexmap::IndexSet;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::anchors::{collect_anchors, is_base_anchor, TextCache};
use crate::change::{base_file_of, base_path_of, head_paths_of};
use crate::graph::{derive_graph, DeriveOptions, DerivedEdge, EdgeResolution};
use crate::index_model::IndexModel;
use crate::lint::{lint_explainer, LintSeverity};
use crate::model::ExplainerModel;
use crate::review::{check_review, ReviewStatus};
use crate::schema::{Explainer, SymbolIndex};
use crate::source_files::{base_source_files, referenced_files, ReferencedFilesOptions};
use crate::string_enum;
use crate::text::hash_text;
use crate::util::{
    arr, cmp, is_js_whitespace, js_entries, js_string, js_trim, js_truthy, json_stringify,
    str_field, JsonMap,
};
use crate::validate::{validate_explainer, IssueSeverity, ValidateMode, ValidateOptions};
use crate::Error;

/// What a reader saw: the hash of the explainer and the hash of the indexed source it was shown with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactIdentity {
    pub explainer_hash: String,
    pub source_hash: String,
}

/// Sorted object keys; array order remains meaningful. Missing and undefined fields are equivalent.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = js_entries(map);
            entries.sort_by(|(a, _), (b, _)| cmp(a, b));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, item)| (key.clone(), canonical(item)))
                    .collect::<JsonMap>(),
            )
        }
        other => other.clone(),
    }
}

/// Portable identity, independent of HTML, server URL, launch mode and embedding/pruning choices.
/// Explanation includes all stored text, provenance, anchors and index metadata. Source includes the full
/// indexed path/hash manifest and change base/head (base commits identify the before-source). Pruning retains
/// every file entry, so the source identity survives a pruned bundle. Re-resolved explanation fields change
/// explainerHash; reindexing unchanged source does not change sourceHash.
/// sourceHash identifies indexed source: equal identities do not prove a stale draft/workspace matches it.
/// Consumers must also check readiness/freshness before accepting or retargeting source-bound changes.
pub fn artifact_identity(explainer: &Explainer, index: &SymbolIndex) -> ArtifactIdentity {
    let mut files: Vec<(&str, &str)> = index
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.hash.as_str()))
        .collect();
    files.sort_by(|a, b| cmp(a.0, b.0));
    let mut source = JsonMap::new();
    source.insert(
        "files".to_string(),
        Value::Array(
            files
                .into_iter()
                .map(|(path, hash)| serde_json::json!({ "path": path, "hash": hash }))
                .collect(),
        ),
    );
    if let Some(change) = explainer.get("change").filter(|c| js_truthy(Some(c))) {
        for key in ["base", "head"] {
            if let Some(value) = change.get(key) {
                source.insert(key.to_string(), value.clone());
            }
        }
    }
    ArtifactIdentity {
        explainer_hash: hash_text(&json_stringify(&canonical(&Value::Object(
            explainer.0.clone(),
        )))),
        source_hash: hash_text(&json_stringify(&canonical(&Value::Object(source)))),
    }
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadinessOptions {
    pub scope: ReadinessScope,
    /// CLI compares all discovered working-tree file hashes, including added/deleted files.
    pub source_warning: Option<String>,
    pub decision_note: Option<String>,
    /// Explicit team policy: require a current review of all stored explanation content.
    pub require_review: bool,
}

impl ReadinessOptions {
    /// `{ scope }` and nothing else.
    pub fn new(scope: ReadinessScope) -> ReadinessOptions {
        ReadinessOptions {
            scope,
            source_warning: None,
            decision_note: None,
            require_review: false,
        }
    }
}

fn has_text(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| !js_trim(text).is_empty())
}

/// `{ total, unexplained }` of a view's nodes, edges or steps.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ContentCount<T> {
    pub total: i64,
    pub unexplained: Vec<T>,
}

impl<T> ContentCount<T> {
    fn empty() -> ContentCount<T> {
        ContentCount {
            total: 0,
            unexplained: Vec::new(),
        }
    }
}

/// An arrow without a summary: `{ id, stored }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnexplainedEdge {
    pub id: String,
    pub stored: bool,
}

/// Serialises to TypeScript's object. `view_type` and `title` are the view's own values (left out when it has
/// none); a step id is the step's `id` as stored, `null` where it has none.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ViewContentStatus<'a> {
    pub id: &'a str,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub view_type: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<&'a Value>,
    pub nodes: ContentCount<String>,
    pub edges: ContentCount<UnexplainedEdge>,
    pub steps: ContentCount<Value>,
}

/// The message V8 gives when `hasNode` calls `id.indexOf` on a participant that is no text.
fn not_an_id(id: &Value) -> Error {
    match id {
        Value::Null => Error::new("Cannot read properties of null (reading 'indexOf')"),
        _ => Error::new("id.indexOf is not a function"),
    }
}

/// The content counted by status: visible nodes/participants, stored arrows and flow/sequence steps.
pub fn view_content_statuses<'a>(
    model: &ExplainerModel<'a>,
) -> Result<Vec<ViewContentStatus<'a>>, Error> {
    let explained = |id: &str| {
        model
            .node(id)
            .is_some_and(|node| node.summary().is_some_and(|text| !js_trim(text).is_empty()))
    };
    let mut out = Vec::new();
    for &view in model.views() {
        let mut status = ViewContentStatus {
            id: str_field(view, "id").unwrap_or_default(),
            view_type: view.get("type"),
            title: view.get("title"),
            nodes: ContentCount::empty(),
            edges: ContentCount::empty(),
            steps: ContentCount::empty(),
        };
        if str_field(view, "type") == Some("graph") {
            let graph = derive_graph(view, model, &DeriveOptions::default())?;
            status.nodes = ContentCount {
                total: graph.nodes.len() as i64,
                // a field row of a data map shows its declaration (name and type): a summary is extra
                unexplained: graph
                    .nodes
                    .iter()
                    .filter(|n| n.row.is_none() && !explained(&n.id))
                    .map(|n| n.id.clone())
                    .collect(),
            };
            status.edges = ContentCount {
                total: graph.edges.len() as i64,
                unexplained: graph
                    .edges
                    .iter()
                    // an arrow lifted from several stored edges (two parts that each read the settings, on a
                    // system map that shows their service) shows no summary: its edges' own summaries are the text
                    .filter(|e| {
                        !e.summary.as_deref().is_some_and(|s| !js_trim(s).is_empty())
                            && !(e.stored && e.count > 1 && is_stored_kind(e))
                    })
                    .map(|e| UnexplainedEdge {
                        id: e.id.clone(),
                        stored: e.stored,
                    })
                    .collect(),
            };
        } else {
            let participants = arr(view.get("participants"));
            let steps = arr(view.get("steps"));
            let mut unexplained = Vec::new();
            for id in participants {
                let has = match id {
                    Value::String(id) => model.has_node(id),
                    // `hasNode` reads a list as text that is no id
                    Value::Array(_) => false,
                    other => return Err(not_an_id(other)),
                };
                if let (true, Some(id)) = (has, id.as_str()) {
                    if !explained(id) {
                        unexplained.push(id.to_string());
                    }
                }
            }
            status.nodes = ContentCount {
                total: participants.len() as i64,
                unexplained,
            };
            let mut unexplained = Vec::new();
            for step in steps {
                if step.is_null() {
                    return Err(Error::new(
                        "Cannot read properties of null (reading 'summary')",
                    ));
                }
                if !has_text(step.get("summary")) {
                    unexplained.push(step.get("id").cloned().unwrap_or(Value::Null));
                }
            }
            status.steps = ContentCount {
                total: steps.len() as i64,
                unexplained,
            };
        }
        out.push(status);
    }
    Ok(out)
}

/// Structural and source blockers, unfinished required content, then mechanical reader warnings.
/// What to do about empty required text, in the words of what is empty (a tour summary is not an element).
fn missing_hint(element_id: &str, field: &str) -> String {
    if field == "views" {
        return "add a diagram with `xpl apply`".to_string();
    }
    if field == "steps" {
        return "add the tour's steps with `xpl apply`".to_string();
    }
    if field == "note" {
        return "write this step's note with `xpl apply`".to_string();
    }
    if element_id.starts_with("tour:") {
        return format!("write the tour {field} with `xpl apply`");
    }
    if element_id.starts_with("view:") || element_id == "(explainer)" {
        return format!("write the {field} with `xpl apply`");
    }
    "write this text with `xpl apply`, or take the element off its diagrams".to_string()
}

/// A stored edge's resolution (a stored overlay on a derived edge keeps the derived one, see `DerivedEdge`).
fn is_stored_kind(e: &DerivedEdge<'_>) -> bool {
    matches!(
        e.resolution,
        EdgeResolution::Llm | EdgeResolution::User | EdgeResolution::Static
    )
}

/// `note.replace(/^\s*### [^\n]*(?:\n|$)/, "")`: the note without a heading on its first line.
fn without_heading(note: &str) -> &str {
    let rest = note.trim_start_matches(is_js_whitespace);
    match rest.strip_prefix("### ") {
        Some(heading) => match heading.find('\n') {
            Some(at) => &heading[at + 1..],
            None => "",
        },
        None => note,
    }
}

fn finding(
    severity: IssueSeverity,
    code: &str,
    element_id: impl Into<String>,
    field: impl Into<String>,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> ReadinessFinding {
    ReadinessFinding {
        severity,
        code: code.to_string(),
        element_id: element_id.into(),
        field: field.into(),
        message: message.into(),
        hint: hint.into(),
    }
}

/// Is an export of this explainer ready: validation, the source it shows, the text it needs, lint, and the
/// author review policy. `index` is the index as an `IndexModel` (TypeScript takes the `SymbolIndex`).
pub fn check_readiness(
    explainer: &Explainer,
    index: &IndexModel,
    texts: &TextCache<'_>,
    options: &ReadinessOptions,
) -> Result<ReadinessReport, Error> {
    let issues = validate_explainer(
        explainer,
        index,
        texts,
        &ValidateOptions {
            mode: Some(ValidateMode::Strict),
            assume_ids: Vec::new(),
        },
    )?;
    let mut findings: Vec<ReadinessFinding> = issues
        .into_iter()
        .map(|issue| {
            let code = issue.code.map(|code| code.as_str());
            let hint = if code == Some("change") {
                "make the change record again with `xpl change <name> <base>..<head>`"
            } else if code == Some("commit") || code.is_some_and(|code| code.contains("anchor")) {
                "run `xpl resolve <explainer> --write`, then rewrite the text of the code that changed and fix the code links that are gone"
            } else if code == Some("step")
                && issue.severity == IssueSeverity::Warning
                && issue.path.ends_with(".id")
            {
                // a step id without its view slug: renaming it breaks the tours that point at it
                "keep this id, because a tour may point at it (SKILL.md hard rule 8); give new steps ids that start with the view slug"
            } else {
                "fix this field with `xpl apply`, then run `xpl validate` again"
            };
            ReadinessFinding {
                severity: issue.severity,
                code: code.unwrap_or("structure").to_string(),
                element_id: issue
                    .element_id
                    .unwrap_or_else(|| "(explainer)".to_string()),
                field: issue.path,
                message: issue.message,
                hint: hint.to_string(),
            }
        })
        .collect();
    let source_warning = options
        .source_warning
        .as_deref()
        .filter(|warning| !warning.is_empty());
    if let Some(warning) = source_warning {
        findings.insert(
            0,
            finding(
                IssueSeverity::Error,
                "stale-index",
                "(source)",
                "index",
                warning,
                "run `xpl index`, then `xpl resolve <explainer> --write`, and rewrite the text of the code that changed",
            ),
        );
    }
    let change = explainer.get("change").filter(|c| js_truthy(Some(c)));
    let base_commit = change.map(|change| js_string(change.get("base")));
    // A resolver may retain cached ranges when text is unavailable. Ready output needs readable evidence.
    for site in collect_anchors(explainer) {
        let anchor = site.anchor;
        let file = js_string(anchor.get("file"));
        let changed = change.and_then(|change| match anchor.get("file") {
            Some(Value::String(file)) => base_file_of(Some(change), file),
            _ => None,
        });
        let base = is_base_anchor(anchor);
        let text = if base {
            match (changed, &base_commit) {
                (Some(changed), Some(commit)) => texts.text_at(commit, base_path_of(changed)),
                _ => None,
            }
        } else {
            texts.text(&file)
        };
        if text.is_none()
            && !findings
                .iter()
                .any(|f| f.field == site.path && f.severity == IssueSeverity::Error)
        {
            findings.push(finding(
                IssueSeverity::Error,
                "source-unavailable",
                site.element_id.clone(),
                site.path.clone(),
                format!(
                    "{file}{}: source text is unavailable.",
                    if base { "@base" } else { "" }
                ),
                "rebuild the snapshot with the code it links to; fix or remove the code links whose code is gone",
            ));
        }
    }
    for file in index.index().files.iter() {
        let text = texts.text(&file.path);
        if let Some(text) = text {
            if hash_text(text.as_str()) != file.hash && source_warning.is_none() {
                findings.push(finding(
                    IssueSeverity::Error,
                    "source-mismatch",
                    format!("file:{}", file.path),
                    "source",
                    "Source text does not match the indexed file hash.",
                    "run `xpl index` and `xpl resolve <explainer> --write`, then rebuild this snapshot",
                ));
            }
        }
    }
    let structurally_valid = !findings.iter().any(|f| {
        f.severity == IssueSeverity::Error
            && !(f.code.contains("anchor") || f.code.contains("source") || f.code.contains("stale"))
    });
    let model = structurally_valid.then(|| ExplainerModel::new(explainer, index));
    let missing = |findings: &mut Vec<ReadinessFinding>, element_id: &str, field: &str| {
        findings.push(finding(
            IssueSeverity::Error,
            "required-content",
            element_id,
            field,
            "Required reader text is empty.",
            missing_hint(element_id, field),
        ));
    };
    if !has_text(explainer.get("title")) {
        missing(&mut findings, "(explainer)", "title");
    }
    if let Some(model) = &model {
        if model.views().is_empty() {
            missing(&mut findings, "(explainer)", "views");
        }
        let mut paths: IndexSet<String> =
            referenced_files(explainer, index, &ReferencedFilesOptions::default())?
                .into_iter()
                .collect();
        if change.is_some() {
            paths.extend(
                head_paths_of(change)
                    .into_iter()
                    .filter(|path| index.has_file(path)),
            );
        }
        for path in &paths {
            if texts.text(path).is_none()
                && !findings
                    .iter()
                    .any(|f| f.code == "source-unavailable" && f.message.starts_with(path.as_str()))
            {
                findings.push(finding(
                    IssueSeverity::Error,
                    "source-unavailable",
                    format!("file:{path}"),
                    "source",
                    format!("{path}: source needed by the explanation is unavailable."),
                    "rebuild the snapshot with the files the guide links to",
                ));
            }
        }
        if let Some(commit) = &base_commit {
            for file in base_source_files(explainer, index) {
                let path = js_string(file.get("path"));
                if texts.text_at(commit, base_path_of(file)).is_none()
                    && !findings.iter().any(|f| {
                        f.code == "source-unavailable"
                            && f.message.starts_with(&format!("{path}@base"))
                    })
                {
                    findings.push(finding(
                        IssueSeverity::Error,
                        "source-unavailable",
                        format!("file:{path}"),
                        "baseFiles",
                        format!("{path}@base: before-source needed by the change is unavailable."),
                        "rebuild from a checkout that has the change's base commit",
                    ));
                }
            }
        }
        let mut ids: IndexSet<String> = IndexSet::new();
        for view in view_content_statuses(model)? {
            ids.extend(view.nodes.unexplained);
            ids.extend(
                view.edges
                    .unexplained
                    .into_iter()
                    .filter(|e| e.stored)
                    .map(|e| e.id),
            );
            ids.extend(view.steps.unexplained.iter().map(|id| js_string(Some(id))));
        }
        for &concept in model.concepts() {
            if !has_text(concept.get("summary")) {
                ids.insert(js_string(concept.get("id")));
            }
        }
        for id in &ids {
            missing(&mut findings, id, "summary");
        }
        for &view in model.views() {
            if !has_text(view.get("title")) {
                missing(&mut findings, &js_string(view.get("id")), "title");
            }
        }
        for &tour in model.tours() {
            let tour_id = js_string(tour.get("id"));
            let steps = arr(tour.get("steps"));
            if !has_text(tour.get("title")) {
                missing(&mut findings, &tour_id, "title");
            }
            if steps.is_empty() {
                missing(&mut findings, &tour_id, "steps");
            }
            if !has_text(tour.get("summary")) {
                missing(&mut findings, &tour_id, "summary");
            }
            for step in steps {
                let note = step.get("note").and_then(Value::as_str);
                if !note.is_some_and(|note| {
                    !js_trim(note).is_empty() && !js_trim(without_heading(note)).is_empty()
                }) {
                    let id = format!("{tour_id}/{}", js_string(step.get("id")));
                    missing(&mut findings, &id, "note");
                }
            }
        }
    }
    for lint in lint_explainer(explainer, model.as_ref())?.findings {
        if findings.iter().any(|f| {
            f.code == "required-content" && f.element_id == lint.element_id && f.field == lint.field
        }) {
            continue;
        }
        findings.push(ReadinessFinding {
            severity: match lint.severity {
                Some(LintSeverity::Error) => IssueSeverity::Error,
                None => IssueSeverity::Warning,
            },
            code: lint.rule.as_str().to_string(),
            element_id: lint.element_id,
            field: lint.field,
            message: lint.message,
            hint: lint.hint,
        });
    }
    let review = ReadinessReview {
        status: check_review(explainer, index, texts).status,
        required: options.require_review,
    };
    let all_content = explainer
        .get("review")
        .and_then(|review| review.get("scope"))
        .and_then(|scope| scope.get("content"))
        .and_then(Value::as_str)
        == Some("all");
    if review.required && (review.status != ReviewStatus::Reviewed || !all_content) {
        findings.push(finding(
            IssueSeverity::Error,
            "review-required",
            "(explainer)",
            "review",
            "Team policy requires a current author review of all stored explanation content.",
            "check the text against its code, then record a review of all of it (Edit > Mark as reviewed), or run without `--require-review`",
        ));
    }
    let errors = findings
        .iter()
        .filter(|f| f.severity == IssueSeverity::Error)
        .count() as i64;
    Ok(ReadinessReport {
        ready: errors == 0,
        scope: options.scope,
        identity: artifact_identity(explainer, index.index()),
        review: Some(review),
        errors,
        warnings: findings.len() as i64 - errors,
        findings,
        decision_note: options
            .decision_note
            .as_deref()
            .map(js_trim)
            .filter(|note| !note.is_empty())
            .map(str::to_string),
    })
}
