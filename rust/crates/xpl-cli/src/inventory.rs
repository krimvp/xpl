//! Port of `packages/cli/src/inventory.ts`.
//!
//! Resolve every repository guide against one index. Locations and reports are copies; prose is never saved.
//!
//! TypeScript returns one object per guide, `{ name, attention, error }` or the full report; here it is a
//! [`GuideInventory`] whose `result` holds one or the other. `serde_json::to_value` writes the object
//! TypeScript writes, key for key (`xpl status --all --json`, `xpl watch --json`).

use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::Value;
use xpl_core::{
    collect_anchors, reresolve_explainer, validate_explainer, DriftedElement, DriftedOther,
    IndexModel, Issue, IssueCode, IssueSeverity, MissingAnchor, ResolveOptions, StatusCounts,
    TextCache, ValidateMode, ValidateOptions,
};

use crate::context::RepoEnv;
use crate::errors::CliResult;
use crate::repo::load_repository_guides;

/// One guide of the inventory.
#[derive(Clone, Debug, PartialEq)]
pub struct GuideInventory {
    pub name: String,
    /// Drifted or missing code links, errors, or a guide that could not be read.
    pub attention: bool,
    /// `Err` is the `error` of a guide that could not be read or resolved.
    pub result: Result<GuideReport, String>,
}

/// What the inventory knows of a guide it could resolve.
#[derive(Clone, Debug, PartialEq)]
pub struct GuideReport {
    pub path: String,
    /// `explainer.title` as stored; `None` when there is none.
    pub title: Option<Value>,
    pub anchors: GuideAnchors,
    pub drifted: Vec<DriftedElement>,
    pub drifted_other: Vec<DriftedOther>,
    pub missing: Vec<MissingAnchor>,
    /// Issues with code `unknown-id`.
    pub broken: Vec<Issue>,
    /// Issues with severity `error`.
    pub errors: Vec<Issue>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct GuideAnchors {
    pub total: usize,
    pub counts: StatusCounts,
    pub affected: Vec<AffectedAnchor>,
}

/// An anchor whose status is not `ok`, after the guide was resolved again.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AffectedAnchor {
    pub element_id: String,
    pub path: String,
    /// The owner's origin as stored, `null` when there is none.
    pub origin: Value,
    /// `anchor.file` as stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<Value>,
    /// `anchor.resolved` as stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Value>,
}

impl Serialize for GuideInventory {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("name", &self.name)?;
        match &self.result {
            Err(error) => {
                map.serialize_entry("attention", &self.attention)?;
                map.serialize_entry("error", error)?;
            }
            Ok(report) => {
                map.serialize_entry("path", &report.path)?;
                if let Some(title) = &report.title {
                    map.serialize_entry("title", title)?;
                }
                map.serialize_entry("attention", &self.attention)?;
                map.serialize_entry("anchors", &report.anchors)?;
                map.serialize_entry("drifted", &report.drifted)?;
                map.serialize_entry("driftedOther", &report.drifted_other)?;
                map.serialize_entry("missing", &report.missing)?;
                map.serialize_entry("broken", &report.broken)?;
                map.serialize_entry("errors", &report.errors)?;
            }
        }
        map.end()
    }
}

pub fn guide_inventory(
    env: &RepoEnv,
    index: &IndexModel,
    texts: &TextCache<'_>,
) -> CliResult<Vec<GuideInventory>> {
    Ok(load_repository_guides(env)?
        .into_iter()
        .map(|entry| {
            let name = entry.name;
            let loaded = match entry.loaded {
                Ok(loaded) => loaded,
                Err(error) => {
                    return GuideInventory {
                        name,
                        attention: true,
                        result: Err(error),
                    }
                }
            };
            let read = || -> Result<(bool, GuideReport), xpl_core::Error> {
                let (explainer, report) = reresolve_explainer(
                    &loaded.explainer,
                    index,
                    texts,
                    &ResolveOptions::default(),
                )?;
                let issues = validate_explainer(
                    &explainer,
                    index,
                    texts,
                    &ValidateOptions {
                        mode: Some(ValidateMode::Lenient),
                        ..ValidateOptions::default()
                    },
                )?;
                let broken: Vec<Issue> = issues
                    .iter()
                    .filter(|i| i.code == Some(IssueCode::UnknownId))
                    .cloned()
                    .collect();
                let errors: Vec<Issue> = issues
                    .into_iter()
                    .filter(|i| i.severity == IssueSeverity::Error)
                    .collect();
                let attention = report.counts.drifted + report.counts.missing + errors.len() > 0;
                let affected = collect_anchors(&explainer)
                    .into_iter()
                    .filter(|s| {
                        s.anchor
                            .get("resolved")
                            .filter(|resolved| !resolved.is_null())
                            .and_then(|resolved| resolved.get("status"))
                            .and_then(Value::as_str)
                            != Some("ok")
                    })
                    .map(|s| AffectedAnchor {
                        element_id: s.element_id.clone(),
                        path: s.path.clone(),
                        origin: match &s.origin_value {
                            None | Some(Value::Null) => Value::Null,
                            Some(origin) => origin.clone(),
                        },
                        file: s.anchor.get("file").cloned(),
                        resolved: s.anchor.get("resolved").cloned(),
                    })
                    .collect();
                Ok((
                    attention,
                    GuideReport {
                        path: loaded.rel.clone(),
                        title: explainer.get("title").cloned(),
                        anchors: GuideAnchors {
                            total: report.total,
                            counts: report.counts,
                            affected,
                        },
                        drifted: report.drifted,
                        drifted_other: report.drifted_other,
                        missing: report.missing,
                        broken,
                        errors,
                    },
                ))
            };
            match read() {
                Ok((attention, report)) => GuideInventory {
                    name,
                    attention,
                    result: Ok(report),
                },
                Err(error) => GuideInventory {
                    name,
                    attention: true,
                    result: Err(error.message),
                },
            }
        })
        .collect())
}
