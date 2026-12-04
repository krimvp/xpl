//! Port of `packages/cli/src/guide-library.ts`.
//!
//! Read-only catalog and opt-in export snapshots. Evidence loading never depends on catalog eligibility.

use serde::Serialize;
use serde_json::{json, Value};
use xpl_core::util::JsonMap;
use xpl_core::{
    guide_catalog, Explainer, GuideDescriptor, GuideSnapshot, QueryGuide, EXPLAINER_SCHEMA,
};

use crate::bundle_data::{
    collect_base_files, collect_files, default_index_choice, embed_index, CollectOptions,
    EmbedOptions, FilesChoice, IndexChoice,
};
use crate::context::RepoEnv;
use crate::errors::{CliError, CliResult};
use crate::readiness::{describe_readiness, workspace_readiness};
use crate::repo::{load_repository_guides, LoadedExplainer};

pub const LIBRARY_MAX_GUIDES: usize = 8;
pub const LIBRARY_MAX_BYTES: usize = 20 * 1024 * 1024;

/// An entry of `LocalGuideCatalog.guides`: a guide's descriptor and its path, or the path of a guide whose
/// metadata is bad.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum CatalogGuide {
    Guide {
        #[serde(flatten)]
        descriptor: GuideDescriptor,
        path: String,
    },
    Invalid {
        id: String,
        path: String,
        #[serde(rename = "metadataError")]
        metadata_error: String,
    },
}

/// `LocalGuideCatalog.errors` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CatalogError {
    pub id: String,
    pub error: String,
}

/// What [`local_guide_catalog`] gives: `{ guides, errors }`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LocalGuideCatalog {
    pub guides: Vec<CatalogGuide>,
    pub errors: Vec<CatalogError>,
}

/// `typeof value === "string"`.
fn is_text(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::String(_)))
}

/// `value !== undefined && typeof value !== "string"`.
fn is_set_not_text(value: Option<&Value>) -> bool {
    value.is_some() && !is_text(value)
}

/// The metadata `guide_catalog` reads, and its types.
fn metadata_is_valid(e: &Explainer) -> bool {
    let field = |key: &str, inner: &str| e.get(key).and_then(|value| value.get(inner));
    if str_field_is(e.get("schema"), EXPLAINER_SCHEMA)
        && is_text(e.get("title"))
        && is_text(field("repo", "commit"))
        && is_text(field("index", "commit"))
        && !is_set_not_text(field("scope", "audience"))
    {
        let Some(Value::Array(views)) = e.get("views") else {
            return false;
        };
        let views_valid = views.iter().all(|v| {
            let scope = v.get("scope");
            is_text(scope.and_then(|scope| scope.get("root")))
                && !is_set_not_text(scope.and_then(|scope| scope.get("question")))
        });
        let change_valid = e.get("change").is_none()
            || (is_text(field("change", "base")) && is_text(field("change", "head")));
        views_valid && change_valid
    } else {
        false
    }
}

/// `value === text`.
fn str_field_is(value: Option<&Value>, text: &str) -> bool {
    value.and_then(Value::as_str) == Some(text)
}

pub fn local_guide_catalog(env: &RepoEnv) -> CliResult<LocalGuideCatalog> {
    let mut guides = Vec::new();
    let mut errors = Vec::new();
    for entry in load_repository_guides(env)? {
        let loaded = match entry.loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                errors.push(CatalogError {
                    id: entry.name,
                    error,
                });
                continue;
            }
        };
        let e = &loaded.explainer;
        if !metadata_is_valid(e) {
            guides.push(CatalogGuide::Invalid {
                id: entry.name.clone(),
                path: loaded.rel.clone(),
                metadata_error: "invalid guide metadata".to_string(),
            });
            errors.push(CatalogError {
                id: entry.name,
                error: "invalid guide metadata".to_string(),
            });
        } else {
            let descriptor = guide_catalog(&[QueryGuide {
                id: &entry.name,
                explainer: e,
            }])
            .remove(0);
            guides.push(CatalogGuide::Guide {
                descriptor,
                path: loaded.rel.clone(),
            });
        }
    }
    Ok(LocalGuideCatalog { guides, errors })
}

/// The options of [`guide_snapshot`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SnapshotOptions<'a> {
    pub draft: bool,
    pub choice: Option<FilesChoice>,
    pub index_choice: Option<IndexChoice>,
    pub boundary_max: Option<i64>,
    pub note: Option<&'a str>,
    pub require_review: bool,
}

/// A separate bounded source snapshot, checked through the existing export readiness seam.
pub fn guide_snapshot(
    env: &RepoEnv,
    loaded: &LoadedExplainer,
    options: &SnapshotOptions<'_>,
) -> CliResult<GuideSnapshot> {
    let checked = workspace_readiness(env, loaded, options.note, options.require_review)?;
    let (ws, explainer, report) = (&checked.ws, &checked.explainer, &checked.report);
    if (!report.ready || ws.stale.is_some()) && !options.draft {
        return Err(CliError::new(format!(
            "{}: {}. Repair this guide or use --draft.",
            loaded.rel,
            describe_readiness(report)
        ))
        .extra("readiness", to_json(report)));
    }
    let collected = collect_files(&CollectOptions {
        choice: options.choice,
        boundary_max: options.boundary_max,
        ..CollectOptions::new(&env.root, &ws.model, ws.texts(), explainer)
    })?;
    let embedded = embed_index(&EmbedOptions {
        index: ws.index(),
        model: Some(&ws.model),
        explainer,
        files: &collected.paths,
        choice: Some(
            options
                .index_choice
                .unwrap_or_else(|| default_index_choice(collected.choice)),
        ),
    })?;
    let base = collect_base_files(explainer, &ws.model, ws.texts());
    let mut snapshot = JsonMap::new();
    snapshot.insert("guideId".to_string(), json!(loaded.name));
    snapshot.insert("explainer".to_string(), Value::Object(explainer.0.clone()));
    snapshot.insert("index".to_string(), to_json(&*embedded.index));
    snapshot.insert("files".to_string(), Value::Object(collected.files));
    if let Some(base) = base {
        snapshot.insert("baseFiles".to_string(), Value::Object(base.files));
    }
    if let Some(stale) = &ws.stale {
        snapshot.insert("sourceWarning".to_string(), json!(stale.message));
    }
    let status = if options.draft { "draft" } else { "ready" };
    snapshot.insert(
        "exportInfo".to_string(),
        json!({ "status": status, "report": to_json(report) }),
    );
    Ok(snapshot)
}

fn to_json<T: Serialize + ?Sized>(value: &T) -> Value {
    serde_json::to_value(value).expect("a report is JSON")
}
