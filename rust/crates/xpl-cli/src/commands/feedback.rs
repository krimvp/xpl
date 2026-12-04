//! Port of `packages/cli/src/commands/feedback.ts`.
//!
//! Explicit import/export and selected-ID outcomes; generation is owned by the next invoked revision pass.

use serde_json::{json, Value};
use xpl_core::util::{js_string, set_field};
use xpl_core::{
    artifact_identity, feedback_context_reason, parse_feedback_file, parse_feedback_request,
    FEEDBACK_SCHEMA,
};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::plural;
use crate::fsutil::{atomic_write, json_file, parse_json, read_text_file};
use crate::node_path::resolve;
use crate::repo::{load_explainer, open_workspace, OpenOptions};
use crate::requests::{
    import_requests, is_open_request, iso_now, read_requests, record_outcomes, request_lines,
    RequestOutcomeUpdate,
};

pub fn feedback_command() -> CommandSpec {
    CommandSpec::new(
        "feedback",
        "xpl feedback <explainer> [--import <file> | --export <file> | --outcomes <file>]",
        "Import, list or export reader requests, and record what was done with each",
        run,
    )
    .details([
        "Reader requests come from the viewer (`Explain this`) or from a page as code-explainer/feedback@1 JSON.",
        "--import merges a file by request id; --export writes the requests with their context and outcomes.",
        "--outcomes reads [{id, context, status, reason}]: pending, addressed, unresolved, rejected or outdated.",
        "A newer outcome revision replaces an older one. A request whose code changed is outdated, never rebound.",
        "This command starts no agent. Ask your agent for the next feedback pass.",
    ])
    .option(OptionDef::string("import", "<file>", "Merge the requests of this file into the guide's feedback"))
    .option(OptionDef::string("export", "<file>", "Write the requests, with their context and outcomes"))
    .option(OptionDef::string("outcomes", "<file>", "Record what was done with these requests"))
    .positional(PositionalSpec::new("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let given = |name: &str| args.str(name).filter(|value| !value.is_empty());
    let actions = ["import", "export", "outcomes"]
        .iter()
        .filter(|name| given(name).is_some())
        .count();
    if actions > 1 {
        return Err(CliError::new(
            "choose only one of --import, --export or --outcomes",
        ));
    }
    let loaded = load_explainer(ctx, args.positional(0).unwrap_or_default())?;
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            defer_stale_warning: true,
            skip_explainer_index: true,
            ..OpenOptions::default()
        },
    )?;
    let current = artifact_identity(&loaded.explainer, ws.index());
    let mut imported: Option<usize> = None;
    if let Some(file) = given("import") {
        let path = resolve(&ctx.cwd, file);
        let file = parse_feedback_file(&parse_json(&read_text_file(&path, "feedback")?, &path)?)?;
        if file
            .requests
            .iter()
            .any(|r| r.explainer.as_ref().is_some_and(|e| *e != loaded.name))
        {
            return Err(CliError::new(
                "feedback names a different guide; import it with that guide's name",
            ));
        }
        imported = Some(import_requests(&ctx.root, &file.requests, true)?.imported);
    }
    let queue = read_requests(&ctx.root);
    if let Some(error) = queue.error {
        return Err(CliError::new(error));
    }
    let mine_of = |requests: Vec<xpl_core::FeedbackRequest>| -> Vec<xpl_core::FeedbackRequest> {
        requests
            .into_iter()
            .filter(|r| r.explainer.as_ref().is_none_or(|e| *e == loaded.name))
            .collect()
    };
    let mut mine = mine_of(queue.requests);
    if let Some(file) = given("outcomes") {
        let path = resolve(&ctx.cwd, file);
        let data = parse_json(&read_text_file(&path, "outcomes")?, &path)?;
        let Value::Array(items) = data else {
            return Err(CliError::new("outcomes must be a JSON array"));
        };
        let updates = items
            .iter()
            .map(|value| {
                let Value::Object(update) = value else {
                    // `!value || typeof value !== "object"`: an array passes, and is then no request
                    if !value.is_array() {
                        return Err(CliError::new("outcome must be an object"));
                    }
                    return Err(CliError::new("unknown selected request ID undefined"));
                };
                let original = mine
                    .iter()
                    .find(|r| update.get("id").and_then(Value::as_str) == Some(r.id.as_str()))
                    .ok_or_else(|| {
                        CliError::new(format!(
                            "unknown selected request ID {}",
                            js_string(update.get("id"))
                        ))
                    })?;
                // Reuse the request boundary validator for status, reason and identity.
                let mut value = serde_json::to_value(original).unwrap_or_default();
                if let Some(map) = value.as_object_mut() {
                    match update.get("context") {
                        Some(context) => set_field(map, "context", context.clone()),
                        None => {
                            xpl_core::util::delete_field(map, "context");
                        }
                    }
                    let mut outcome = serde_json::Map::new();
                    outcome.insert("revision".into(), json!(original.outcome.revision));
                    for key in ["status", "reason"] {
                        if let Some(field) = update.get(key) {
                            outcome.insert(key.into(), field.clone());
                        }
                    }
                    outcome.insert("at".into(), json!(iso_now()));
                    set_field(map, "outcome", Value::Object(outcome));
                }
                let checked = parse_feedback_request(&value)?;
                Ok(RequestOutcomeUpdate {
                    id: checked.id,
                    context: checked.context,
                    status: checked.outcome.status,
                    reason: checked.outcome.reason,
                    expected_revision: None,
                })
            })
            .collect::<CliResult<Vec<_>>>()?;
        record_outcomes(&ctx.root, &updates, None)?;
        mine = mine_of(read_requests(&ctx.root).requests);
    }
    let export_to = given("export");
    let requests_value = serde_json::to_value(&mine).unwrap_or_default();
    if let Some(file) = export_to {
        let feedback = json!({ "schema": FEEDBACK_SCHEMA, "requests": requests_value });
        atomic_write(&resolve(&ctx.cwd, file), &json_file(&feedback))?;
    }
    let reasons: Vec<Option<String>> = mine
        .iter()
        .map(|r| {
            feedback_context_reason(r, &current)
                .or_else(|| ws.stale.as_ref().map(|stale| stale.message.clone()))
                .filter(|reason| !reason.is_empty())
        })
        .collect();
    if ctx.json {
        let requests: Vec<Value> = mine
            .iter()
            .zip(&reasons)
            .map(|(r, reason)| {
                let mut value = serde_json::to_value(r).unwrap_or_default();
                if let Some(map) = value.as_object_mut() {
                    map.insert(
                        "contextStatus".into(),
                        json!(if reason.is_some() {
                            "outdated"
                        } else {
                            "current"
                        }),
                    );
                    if let Some(reason) = reason {
                        map.insert("contextReason".into(), json!(reason));
                    }
                }
                value
            })
            .collect();
        let mut data = json!({ "schema": FEEDBACK_SCHEMA, "requests": requests });
        if let (Some(imported), Some(map)) = (imported, data.as_object_mut()) {
            map.insert("imported".into(), json!(imported));
        }
        ctx.emit(data);
    } else {
        let mut lines: Vec<String> = Vec::new();
        if let Some(file) = export_to {
            lines.push(format!("wrote {file} ({})", plural(mine.len(), "request")));
        }
        if let Some(imported) = imported {
            lines.push(format!(
                "imported {}; {} {} stored for {}",
                plural(imported, "request"),
                mine.len(),
                if mine.len() == 1 { "is" } else { "are" },
                loaded.name
            ));
        }
        // with --export, "wrote … (0 requests)" says it already
        if mine.is_empty() && export_to.is_none() {
            lines.push(format!("no reader requests for {}", loaded.name));
        }
        for (r, reason) in mine.iter().zip(&reasons) {
            lines.extend(request_lines(r, reason.as_deref()));
        }
        if mine.iter().any(is_open_request) {
            lines.push("To act on the requests, start the code-explainer skill in your agent. Saving feedback starts nothing.".to_string());
        }
        ctx.out(&lines.join("\n"));
    }
    Ok(0)
}
