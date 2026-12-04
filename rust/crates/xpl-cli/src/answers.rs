//! Port of `packages/cli/src/answers.ts`.
//!
//! Frozen question inputs and source evidence; answering never opens or accepts a revision.

use serde_json::{json, Value};
use xpl_core::util::{arr, cmp, json_stringify, str_field};
use xpl_core::{
    artifact_identity, base_path_of, base_version_files, code_focus, collect_anchors,
    feedback_context_reason, hash_text, parse_answer_sources, referenced_files,
    same_feedback_context, split_lines, ArtifactIdentity, Explainer, ExplainerModel, FeedbackKind,
    FeedbackRequest, FeedbackSide, FocusOptions, RecordedAnswerSource, ReferencedFilesOptions,
};

use crate::bundle_data::fresh_anchors;
use crate::commands::apply::with_locked_explainer;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::node_path::resolve;
use crate::repo::{load_explainer, open_workspace, OpenOptions};
use crate::requests::read_requests;

#[derive(Clone, Debug, PartialEq)]
pub struct AnswerInput {
    pub expected: ArtifactIdentity,
    pub index: String,
    pub request: FeedbackRequest,
    pub guide: Explainer,
    pub sources: Vec<RecordedAnswerSource>,
}

impl AnswerInput {
    /// The object TypeScript builds, keys in its order.
    pub fn to_value(&self) -> Value {
        json!({
            "expected": self.expected,
            "index": self.index,
            "request": self.request,
            "guide": Value::Object(self.guide.0.clone()),
            "sources": self.sources,
        })
    }
}

fn fresh_options(loaded: &crate::repo::LoadedExplainer) -> OpenOptions<'_> {
    OpenOptions {
        explainer: Some(loaded),
        skip_explainer_index: true,
        require_fresh_index: true,
        defer_stale_warning: true,
        ..OpenOptions::default()
    }
}

pub fn select_answer(ctx: &Ctx, name: &str, request_id: &str) -> CliResult<AnswerInput> {
    with_locked_explainer(ctx, name, |loaded, _save| {
        let ws = open_workspace(ctx, fresh_options(loaded))?;
        if ws.stale.is_some() {
            return Err(CliError::new(
                "question source is stale; reindex before submitting",
            ));
        }
        let stored = read_requests(&ctx.root);
        if let Some(error) = stored.error {
            return Err(CliError::new(error));
        }
        let request = stored
            .requests
            .into_iter()
            .find(|r| r.id == request_id)
            .filter(|r| r.explainer.as_ref().is_none_or(|e| *e == loaded.name))
            .ok_or_else(|| CliError::new("unknown question request for this guide"))?;
        // Live feedback identifies the re-resolved page, while offline CLI feedback may name the stored guide.
        let (viewed, _) = fresh_anchors(&loaded.explainer, &ws.model, ws.texts())?;
        let guide = if same_feedback_context(
            request.context.as_ref(),
            Some(&artifact_identity(&viewed, ws.index())),
        ) {
            viewed
        } else {
            loaded.explainer.clone()
        };
        let expected = artifact_identity(&guide, ws.index());
        if let Some(reason) = feedback_context_reason(&request, &expected) {
            return Err(CliError::new(reason));
        }
        if request.kind != FeedbackKind::Explain
            || request
                .note
                .as_deref()
                .is_none_or(|note| xpl_core::util::js_trim(note).is_empty())
        {
            return Err(CliError::new(
                "answer jobs require an explain request with a question note",
            ));
        }
        let model = ExplainerModel::new(&guide, &ws.model);
        if request.range.is_none() && model.element(&request.element_id).is_none() {
            return Err(CliError::new(
                "question element no longer exists; select an element or source range",
            ));
        }
        let mut files: Vec<String> =
            referenced_files(&guide, &ws.model, &ReferencedFilesOptions::default())?;
        for focus in code_focus(
            &[request.element_id.as_str()],
            &model,
            &FocusOptions::default(),
        )? {
            files.push(focus.file);
        }
        let head_range = request
            .range
            .as_ref()
            .filter(|range| range.side == FeedbackSide::Head);
        if let Some(range) = head_range {
            files.push(range.file.clone());
        }
        let mut files = xpl_core::util::unique(files);
        files.sort_by(|a, b| cmp(a, b));
        let mut sources: Vec<Value> = Vec::new();
        for path in &files {
            let Some(file) = ws.model.file(path) else {
                if head_range.is_some_and(|range| range.file == *path) {
                    return Err(CliError::new(format!(
                        "question source is not indexed: {path}"
                    )));
                }
                continue; // A base-only anchor's path is captured from the recorded commit below.
            };
            let text = ws.texts().text(&file.path);
            let Some(text) = text.filter(|text| hash_text(text.as_str()) == file.hash) else {
                return Err(CliError::new(format!(
                    "question source changed or is unavailable: {}",
                    file.path
                )));
            };
            sources.push(json!({
                "file": file.path,
                "side": "head",
                "text": text.as_str(),
                "hash": file.hash,
            }));
        }
        let mut base_files: Vec<String> = Vec::new();
        for site in collect_anchors(&guide) {
            if str_field(site.anchor, "at") == Some("base") {
                base_files.push(xpl_core::util::js_string(site.anchor.get("file")));
            }
        }
        for file in base_version_files(guide.get("change")) {
            base_files.push(base_path_of(file).to_string());
        }
        if let Some(range) = request
            .range
            .as_ref()
            .filter(|range| range.side == FeedbackSide::Base)
        {
            base_files.push(range.file.clone());
        }
        for file in xpl_core::util::unique(base_files) {
            let Some(change) = guide
                .get("change")
                .filter(|c| xpl_core::util::js_truthy(Some(c)))
            else {
                return Err(CliError::new("base question requires a recorded change"));
            };
            let renamed = arr(change.get("files")).iter().find(|f| {
                str_field(f, "path") == Some(file.as_str())
                    && str_field(f, "status") == Some("renamed")
            });
            let path = match renamed {
                Some(renamed) => base_path_of(renamed).to_string(),
                None => file.clone(),
            };
            let base = xpl_core::util::js_string(change.get("base"));
            let Some(text) = ws.texts().text_at(&base, &path) else {
                return Err(CliError::new(format!(
                    "base question source is unavailable: {file}"
                )));
            };
            sources.push(json!({
                "file": file,
                "side": "base",
                "text": text.as_str(),
                "hash": hash_text(text.as_str()),
            }));
        }
        if let Some(range) = &request.range {
            let source = sources.iter().find(|s| {
                str_field(s, "file") == Some(range.file.as_str())
                    && str_field(s, "side") == Some(range.side.as_str())
            });
            let outside = match source {
                None => true,
                Some(source) => {
                    range.to_line
                        > split_lines(str_field(source, "text").unwrap_or_default()).len() as i64
                }
            };
            if outside {
                return Err(CliError::new("question range is outside recorded source"));
            }
        }
        let input = AnswerInput {
            expected,
            index: ws.index_rel.clone(),
            request,
            sources: parse_answer_sources(&Value::Array(sources))?,
            guide,
        };
        if json_stringify(&input.to_value()).len() > 5_000_000 {
            return Err(CliError::new(
                "question snapshot exceeds 5 MB; use a smaller repository scope",
            ));
        }
        let checked = open_workspace(ctx, fresh_options(loaded))?;
        if checked.stale.is_some()
            || !same_feedback_context(
                Some(&input.expected),
                Some(&artifact_identity(&input.guide, checked.index())),
            )
        {
            return Err(CliError::new(
                "question source changed during capture; reindex and submit again",
            ));
        }
        Ok(input)
    })
}

/// Re-evaluate freshness without rebinding or discarding an answer to an older snapshot.
pub fn answer_context_reason(ctx: &Ctx, guide: &str, input: &AnswerInput) -> Option<String> {
    let reason = || -> CliResult<Option<String>> {
        let loaded = load_explainer(ctx, &resolve(&ctx.root, guide))?;
        let mut env = ctx.clone();
        env.index_option = None;
        let ws = open_workspace(&env, fresh_options(&loaded))?;
        let (viewed, _) = fresh_anchors(&loaded.explainer, &ws.model, ws.texts())?;
        let identities = [
            artifact_identity(&loaded.explainer, ws.index()),
            artifact_identity(&viewed, ws.index()),
        ];
        let stale = ws.stale.as_ref().map(|stale| stale.message.clone());
        Ok(
            if identities
                .iter()
                .any(|identity| same_feedback_context(Some(&input.expected), Some(identity)))
            {
                stale
            } else {
                feedback_context_reason(&input.request, &identities[1]).or(stale)
            },
        )
    };
    reason().unwrap_or_else(|_| {
        Some(
            "Current source or explanation is unavailable; answer retains its original snapshot."
                .to_string(),
        )
    })
}
