//! Port of `packages/cli/src/commands/revise.ts`.

use serde_json::Value;
use xpl_core::util::str_field;

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::render_issues;
use crate::fsutil::{atomic_write, json_file};
use crate::node_path::resolve;
use crate::readiness::describe_readiness;
use crate::revision::{continue_revision, select_revision, RevisionAction};

pub fn revise_command() -> CommandSpec {
    CommandSpec::new(
        "revise",
        "xpl revise <explainer> --select <id,id> [--include <id,id>] [-o <file>] | xpl revise <explainer> --run <id> [--proposal <file> | --decisions <file> | --accept] [-o <file>]",
        "Pick reader requests, review the changes your agent proposes, and accept the ones you want",
        run,
    )
    .details([
        "--select starts a run with feedback ids. Your agent writes a proposal: [{id, patch}] of normal patches.",
        "Each patch may change only its request's element and the ids you --include.",
        "--proposal shows each change before and after. --decisions takes your choice per request.",
        "--accept checks the code and the guide again, then applies the accepted patches in one write.",
        "Run the same --accept again after a crash: nothing is applied twice.",
        "-o writes the review outside the source tree; --json prints it. No agent or service runs.",
    ])
    .option(OptionDef::string("select", "<id,id>", "Start a review of these feedback requests"))
    .option(OptionDef::string("include", "<id,id>", "More ids the run may change; name a step as <view-or-tour-id>/<step-id>"))
    .option(OptionDef::string("run", "<id>", "Show or continue a run that already exists"))
    .option(OptionDef::string("proposal", "<file>", "Show each proposed change before and after; write nothing"))
    .option(OptionDef::string("decisions", "<file>", "Show the result of the changes you chose; write nothing"))
    .option(OptionDef::boolean("accept", "Apply the changes you accepted (safe to run again after a crash)"))
    .option(OptionDef::string("out", "<file>", "Write the review to this JSON file (outside the repo)").short('o'))
    .positional(PositionalSpec::new("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let truthy = |name: &str| args.str(name).filter(|value| !value.is_empty());
    let select = truthy("select");
    let run = truthy("run");
    let proposal = truthy("proposal");
    let decisions = truthy("decisions");
    let accept = args.flag("accept");
    if select.is_some() == run.is_some() {
        return Err(CliError::new("choose --select or --run"));
    }
    let chosen = [proposal.is_some(), decisions.is_some(), accept]
        .iter()
        .filter(|chosen| **chosen)
        .count();
    if chosen > 1
        || (select.is_some() && (proposal.is_some() || decisions.is_some() || accept))
        || (run.is_some() && truthy("include").is_some())
    {
        return Err(CliError::new(
            "select first, then use one of --proposal, --decisions or --accept with --run",
        ));
    }
    let name = args.positional(0).unwrap_or_default();
    let packet = match select {
        Some(select) => select_revision(
            ctx,
            name,
            &select.split(',').map(str::to_string).collect::<Vec<_>>(),
            &args
                .str("include")
                .map(|include| include.split(',').map(str::to_string).collect::<Vec<_>>())
                .unwrap_or_default(),
            None,
        )?,
        None => continue_revision(
            ctx,
            name,
            run.unwrap_or_default(),
            RevisionAction {
                proposal: proposal.map(str::to_string),
                decisions: decisions.map(str::to_string),
                accept,
                ..RevisionAction::default()
            },
        )?,
    };
    let data = Value::Object(packet.data.clone());
    if let Some(out) = truthy("out") {
        atomic_write(&resolve(&ctx.cwd, out), &json_file(&data))?;
    }
    if ctx.json {
        ctx.emit(data);
        return Ok(0);
    }
    let text = |key: &str| xpl_core::util::js_string(data.get(key));
    let mut lines = vec![format!(
        "Revision {}: {}. Previous artifact: {}",
        text("runId"),
        text("state"),
        text("previousArtifact")
    )];
    for r in xpl_core::util::arr(data.get("requests")) {
        lines.push(format!(
            "{}: {}",
            xpl_core::util::js_string(r.get("id")),
            match r.get("contextReason") {
                None | Some(Value::Null) => "current context".to_string(),
                reason => xpl_core::util::js_string(reason),
            }
        ));
        if let Some(note) = str_field(r, "note").filter(|note| !note.is_empty()) {
            lines.push(format!("  {}", xpl_core::util::json_quote(note)));
        }
    }
    for c in xpl_core::util::arr(data.get("changes")) {
        lines.push(format!(
            "{}\nBEFORE\n{}AFTER\n{}",
            xpl_core::util::js_string(c.get("id")),
            json_file(c.get("before").unwrap_or(&Value::Null)),
            json_file(c.get("after").unwrap_or(&Value::Null))
        ));
    }
    for s in xpl_core::util::arr(data.get("source")) {
        lines.push(format!(
            "SOURCE {}@{}\n{}",
            xpl_core::util::js_string(s.get("file")),
            xpl_core::util::js_string(s.get("side")),
            str_field(s, "text").unwrap_or("missing source")
        ));
    }
    lines.extend(render_issues(&packet.issues, None));
    if let Some(readiness) = &packet.readiness {
        lines.push(describe_readiness(readiness));
    }
    lines.push(if str_field(&data, "state") == Some("done") {
        "Committed decisions; selected outcomes recorded.".to_string()
    } else {
        "Inspect this review. The artifact and outcomes change only with --run <id> --accept."
            .to_string()
    });
    ctx.out(&lines.join("\n"));
    Ok(0)
}
