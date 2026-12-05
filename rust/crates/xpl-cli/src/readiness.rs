//! Readiness of a guide in its workspace, with the drift of its anchors: what `ready`, `bundle` and `stage` share.

use xpl_core::{check_readiness, Explainer, ReadinessOptions, ReadinessReport, ReadinessScope};

use crate::bundle_data::{fresh_anchors, Drift};
use crate::context::RepoEnv;
use crate::errors::CliResult;
use crate::repo::{open_workspace, LoadedExplainer, OpenOptions, Workspace};

/// What [`workspace_readiness`] gives: `{ ws, explainer, drift, report }`.
pub struct WorkspaceReadiness {
    pub ws: Workspace,
    /// The explainer with fresh anchors (`fresh_anchors`): what the report is about, and what a page shows.
    pub explainer: Explainer,
    pub drift: Drift,
    pub report: ReadinessReport,
}

/// The shared CLI adapter always compares working-tree hashes, even with XPL_SKIP_STALE_CHECK.
pub fn workspace_readiness(
    env: &RepoEnv,
    loaded: &LoadedExplainer,
    decision_note: Option<&str>,
    require_review: bool,
) -> CliResult<WorkspaceReadiness> {
    let ws = open_workspace(
        env,
        OpenOptions {
            explainer: Some(loaded),
            defer_stale_warning: true,
            require_fresh_index: true,
            ..OpenOptions::default()
        },
    )?;
    let (explainer, drift) = fresh_anchors(&loaded.explainer, &ws.model, ws.texts())?;
    let report = check_readiness(
        &explainer,
        &ws.model,
        ws.texts(),
        &ReadinessOptions {
            scope: ReadinessScope::Workspace,
            require_review,
            source_warning: ws.stale.as_ref().map(|stale| stale.message.clone()),
            // `decisionNote ? { decisionNote } : {}`
            decision_note: decision_note
                .filter(|note| !note.is_empty())
                .map(str::to_string),
        },
    )?;
    Ok(WorkspaceReadiness {
        ws,
        explainer,
        drift,
        report,
    })
}

/// `text.charAt(0).toLowerCase() + text.slice(1)`: a first character outside the BMP is half a surrogate pair to
/// JavaScript, which `toLowerCase` leaves alone.
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if (first as u32) < 0x10000 => {
            let mut out: String = first.to_lowercase().collect();
            out.push_str(chars.as_str());
            out
        }
        _ => text.to_string(),
    }
}

pub fn describe_readiness(report: &ReadinessReport) -> String {
    let mut lines = vec![format!(
        "{}: {} errors, {} warnings. xpl checks the code links, not whether the text is true.",
        if report.ready { "ready" } else { "not ready" },
        report.errors,
        report.warnings
    )];
    if let Some(review) = &report.review {
        lines.push(format!(
            "Author review: {}; team policy {}. xpl does not check reviewer names.",
            review.status,
            if review.required {
                "requires all content"
            } else {
                "off"
            }
        ));
    }
    for f in &report.findings {
        let element = if f.element_id == "(explainer)" {
            "the guide"
        } else {
            &f.element_id
        };
        // `.replace(/\.$/, "")`
        let message = f.message.strip_suffix('.').unwrap_or(&f.message);
        let hint = if f.hint.is_empty() {
            String::new()
        } else {
            format!("; fix: {}", f.hint)
        };
        lines.push(format!(
            "{} {element}, field {} ({}): {}{hint}",
            f.severity,
            f.field,
            f.code,
            lower_first(message)
        ));
    }
    if let Some(note) = &report.decision_note {
        lines.push(format!("Author decision: {note}"));
    }
    lines.join("\n")
}
