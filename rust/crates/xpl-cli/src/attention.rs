//! Port of `packages/cli/src/attention.ts`.
//!
//! Project affected-guide inventory into the managed viewer's read-only attention report.

use serde_json::Value;
use xpl_core::{
    IndexModel, TextCache, WatchAttention, WatchAttentionCounts, WatchAttentionElement,
    WatchAttentionGuide, WatchAttentionIndex, WatchAttentionStatus, WatchAttentionWatch,
    WatchState,
};

use crate::context::RepoEnv;
use crate::errors::CliResult;
use crate::inventory::{guide_inventory, GuideInventory};
use crate::node_path::join;
use crate::repo::{explainer_name, EXPLAINER_DIR, EXPLAINER_SUFFIX};
use crate::watch_state::read_watch_state;

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// All offered guide commands share shell quoting and an absolute target, independent of cwd.
fn guide_command(env: &RepoEnv, path: &str, command: &str, args: &str) -> String {
    format!(
        "xpl {command} --root {} {} {args}",
        quote(&env.root),
        quote(&join(&[&env.root, path]))
    )
}

pub fn watch_attention(
    env: &RepoEnv,
    index: &IndexModel,
    texts: &TextCache<'_>,
    enabled: bool,
    instance_id: &str,
    attached_guide: &str,
) -> CliResult<WatchAttention> {
    let state = read_watch_state(&env.root)?;
    let mut inventory = guide_inventory(env, index, texts)?;
    let attached_name = explainer_name(attached_guide);
    if !inventory.iter().any(|g| g.name == attached_name) {
        inventory.push(GuideInventory {
            name: attached_name,
            attention: true,
            result: Err(format!(
                "Attached guide {attached_guide} is missing. Restore it or restart with another guide."
            )),
        });
    }
    let watch = state
        .filter(|state| state.instance_id == instance_id)
        .map(|state| WatchAttentionWatch {
            state: WatchState::parse(state.state.as_str()).unwrap_or(WatchState::Stopped),
            stale: state.stale,
            generation: state.generation,
            index: state.index.map(|index| WatchAttentionIndex {
                path: index.path,
                commit: index.commit,
            }),
            error: state.error,
        });
    let guides = inventory
        .iter()
        .map(|g| {
            let report = g.result.as_ref().ok();
            let path = report
                .map(|r| r.path.clone())
                .unwrap_or_else(|| format!("{EXPLAINER_DIR}/{}{EXPLAINER_SUFFIX}", g.name));
            WatchAttentionGuide {
                name: g.name.clone(),
                path: report.map(|r| r.path.clone()),
                title: match report.and_then(|r| r.title.as_ref()) {
                    None | Some(Value::Null) => g.name.clone(),
                    Some(Value::String(title)) => title.clone(),
                    Some(other) => other.to_string(),
                },
                counts: report.map(|r| WatchAttentionCounts {
                    moved: r.anchors.counts.moved as i64,
                    drifted: r.anchors.counts.drifted as i64,
                    missing: r.anchors.counts.missing as i64,
                }),
                elements: report
                    .map(|r| r.anchors.affected.as_slice())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|a| {
                        let status = a
                            .resolved
                            .as_ref()
                            .and_then(|resolved| resolved.get("status"))
                            .and_then(Value::as_str)
                            .and_then(WatchAttentionStatus::parse)?;
                        Some(WatchAttentionElement {
                            id: a.element_id.clone(),
                            file: match &a.file {
                                Some(Value::String(file)) => file.clone(),
                                other => xpl_core::util::js_string(other.as_ref()),
                            },
                            status,
                        })
                    })
                    .collect(),
                errors: match &g.result {
                    Err(error) => vec![error.clone()],
                    Ok(report) => report.errors.iter().map(|e| e.message.clone()).collect(),
                },
                resolve_command: guide_command(env, &path, "resolve", "--write"),
                revision_command: guide_command(env, &path, "revise", "--select '<request-id>'"),
            }
        })
        .collect();
    Ok(WatchAttention {
        enabled,
        instance_id: instance_id.to_string(),
        watch,
        guides,
    })
}
