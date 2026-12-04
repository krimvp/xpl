//! Port of `packages/cli/src/commands/resolve.ts`.

use serde_json::{json, Value};
use xpl_core::util::{js_string, json_stringify_pretty_map, set_field};
use xpl_core::{describe_anchor, reresolve_explainer, AnchorOwner, ResolveOptions, ResolveReport};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::range_text;
use crate::fsutil::{atomic_write, with_file_lock};
use crate::repo::{
    load_explainer, only_explainer_name, open_workspace, resolve_explainer_path, OpenOptions,
};

/// A value as a template literal prints it (`${value}`): a string as it is.
fn template(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        other => js_string(other),
    }
}

/// The human-readable report of a re-resolve (also used by `xpl status`).
pub fn render_resolve_report(report: &ResolveReport) -> Vec<String> {
    let counts = &report.counts;
    let mut lines = vec![format!(
        "code links: {} (ok {}, moved {}, drifted {}, missing {})",
        report.total, counts.ok, counts.moved, counts.drifted, counts.missing
    )];
    if !report.drifted.is_empty() {
        lines.push(format!(
            "drifted llm elements to re-explain ({}):",
            report.drifted.len()
        ));
        for element in &report.drifted {
            let kept = if element.user_fields.is_empty() {
                String::new()
            } else {
                format!("  [keep userFields: {}]", element.user_fields.join(", "))
            };
            let owner = match (&element.owner, element.view.as_deref()) {
                (AnchorOwner::Step, Some(view)) if !view.is_empty() => format!("step in {view}"),
                (owner, _) => owner.as_str().to_string(),
            };
            lines.push(format!("  {}  ({owner}){kept}", element.element_id));
            for drifted in &element.anchors {
                let approximate = if drifted.approximate.is_some() {
                    " (approximate: where the span was; the changed code may have shifted, so re-read it)"
                } else {
                    ""
                };
                lines.push(format!(
                    "    {}  {} [{}]  now at lines {}{approximate}",
                    drifted.path,
                    describe_anchor(&drifted.anchor),
                    template(drifted.anchor.get("role")),
                    range_text(&drifted.range)
                ));
                if let Some(reason) = drifted.reason.as_deref().filter(|r| !r.is_empty()) {
                    lines.push(format!("      {reason}"));
                }
            }
        }
    }
    if !report.drifted_other.is_empty() {
        lines.push(format!(
            "drifted, but not llm-owned (left alone) ({}):",
            report.drifted_other.len()
        ));
        for other in &report.drifted_other {
            let origin = match &other.origin {
                None | Some(Value::Null) => "?".to_string(),
                Some(origin) => template(Some(origin)),
            };
            lines.push(format!(
                "  {}  (origin {origin})  {}",
                other.element_id,
                other.paths.join(", ")
            ));
        }
    }
    if !report.missing.is_empty() {
        lines.push(format!(
            "missing code links ({}): fix or remove each one",
            report.missing.len()
        ));
        for missing in &report.missing {
            lines.push(format!(
                "  {}  {}  {} [{}]",
                missing.element_id,
                missing.path,
                describe_anchor(&missing.anchor),
                template(missing.anchor.get("role"))
            ));
            lines.push(format!("    {}", missing.reason));
        }
    }
    lines
}

pub fn resolve_command() -> CommandSpec {
    CommandSpec::new(
        "resolve",
        "xpl resolve [explainer] [--write] [--allow-stale]",
        "Check each code link again; list the text to rewrite and the links whose code is gone",
        run,
    )
    .details([
        "Checks every code link again against the index of the current code: ok, moved, drifted or missing.",
        "Moved code keeps its text and gets its new lines. Drifted text needs a rewrite; missing code needs a fix.",
        "It uses --index, else the index of the current commit, else the newest one; never the guide's old one.",
        "--write saves the new lines and the index binding. Drifted code links stay drifted until you rewrite them.",
        "--write refuses (exit 1) when the index does not match the working tree: run `xpl index` first.",
        "With one guide in the repository, leave out its name.",
    ])
    .option(OptionDef::boolean("write", "Save the re-resolved guide (default: report only)"))
    .option(OptionDef::boolean("allow-stale", "With --write: save even though the index does not match the working tree"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let name = match args.positional(0) {
        Some(name) => name.to_string(),
        None => only_explainer_name(ctx, "resolve")?,
    };
    with_file_lock(&resolve_explainer_path(ctx, &name)?, || {
        let loaded = load_explainer(ctx, &name)?;
        let write = args.flag("write");
        let ws = open_workspace(
            ctx,
            OpenOptions {
                explainer: Some(&loaded),
                skip_explainer_index: true,
                defer_stale_warning: true,
                ..OpenOptions::default()
            },
        )?;
        if let Some(stale) = &ws.stale {
            if write && !args.flag("allow-stale") {
                return Err(CliError::new(format!(
                    "refusing to write {}: {}. The ranges it would save are already out of date: \
                     run `xpl index` first, then `xpl resolve {} --write` again \
                     (--allow-stale saves them against this index anyway).",
                    loaded.rel, stale.head, loaded.name
                ))
                .code(1)
                .extra("stale", stale.head.clone()));
            }
            ctx.warn(&stale.message);
        }
        let (explainer, report) = reresolve_explainer(
            &loaded.explainer,
            &ws.model,
            ws.texts(),
            &ResolveOptions {
                index_path: Some(ws.index_rel.clone()),
            },
        )?;
        if write {
            atomic_write(
                &loaded.abs,
                &format!("{}\n", json_stringify_pretty_map(&explainer.0)),
            )?;
        }
        if ctx.json {
            let mut data = json!({
                "path": loaded.rel,
                "written": write,
                "index": { "path": ws.index_rel, "commit": ws.index().commit },
            });
            if let (Value::Object(data), Ok(Value::Object(report))) =
                (&mut data, serde_json::to_value(&report))
            {
                for (key, value) in report {
                    set_field(data, &key, value);
                }
            }
            ctx.emit(data);
            return Ok(0);
        }
        let mut lines = vec![format!(
            "resolved {} against index {} ({})",
            loaded.rel,
            ws.index().commit,
            ws.index_rel
        )];
        lines.extend(render_resolve_report(&report));
        lines.push(if write {
            format!("written: {}", loaded.rel)
        } else {
            "not written: pass --write to save the guide with the new lines".to_string()
        });
        ctx.out(&lines.join("\n"));
        Ok(0)
    })
}
