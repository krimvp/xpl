//! Port of `packages/cli/src/commands/stage.ts`.

use serde_json::json;

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::bundle_data::FilesChoice;
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::pr_checkout::outside_source_directory;
use crate::stage::{stage_preview, stage_version, to_json, StageOptions};

pub fn stage_command() -> CommandSpec {
    CommandSpec::new(
        "stage",
        "xpl stage <explainer> --dir <outside-folder> [--preview] [--files referenced|boundary|all] [--note <reason>] [--require-review] [--pr-result <result.json>]",
        "Save a finished guide as a fixed version on this machine (--preview lists the code it holds)",
        run,
    )
    .details([
        "Saves a ready guide as a version folder with index.html and manifest.json, under --dir.",
        "--dir must be outside the source checkout. --preview lists the files it would hold and writes nothing.",
        "It checks readiness and the code again, then points `current` at the new version. Old versions stay.",
        "Open <dir>/current/index.html. Nothing is uploaded; `xpl pr link` points a PR at a served folder.",
        "A PR guide needs --pr-result from `xpl pr finish`. A guide with readiness errors is never staged.",
    ])
    .option(OptionDef::string("dir", "<outside-folder>", "Folder for the staged versions, outside the checkout (required)"))
    .option(OptionDef::boolean("preview", "Show the readiness and the files it would include; write nothing"))
    .option(OptionDef::string("files", "referenced|boundary|all", "Files to include (default referenced; a PR result keeps its own)"))
    .option(OptionDef::string("note", "<reason>", "Write why you keep a warning or leave something out"))
    .option(OptionDef::boolean("require-review", "Fail unless a person reviewed the current text"))
    .option(OptionDef::string("pr-result", "<result.json>", "The result.json that `xpl pr finish` wrote for this guide"))
    .positional(PositionalSpec::new("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    // `args.str(name)` tested for truth: an empty value counts as not given
    let given = |name: &str| args.str(name).filter(|value| !value.is_empty());
    let Some(dir) = given("dir") else {
        return Err(CliError::usage("missing --dir <outside-folder>"));
    };
    if given("pr-result").is_some() && (given("files").is_some() || given("note").is_some()) {
        return Err(CliError::usage(
            "--pr-result keeps its recorded files and note; do not pass --files or --note",
        ));
    }
    let destination = outside_source_directory(ctx, dir)?;
    let options = StageOptions {
        files: args
            .choice("files", &["referenced", "boundary", "all"])?
            .and_then(FilesChoice::parse),
        note: args.str("note"),
        require_review: args.flag("require-review"),
        pr_result: given("pr-result"),
    };
    let name = args.positional(0).unwrap_or_default();
    let preview = stage_preview(ctx, name, &options)?;
    if !preview.report.findings.is_empty() {
        ctx.warn(&format!(
            "{} reader warnings; inspect xpl ready for details.",
            preview.report.warnings
        ));
    }
    if !ctx.json {
        let mut lines = vec!["Included source (what will be staged):".to_string()];
        lines.extend(
            preview
                .included_source
                .head
                .iter()
                .map(|file| format!("  head: {file}")),
        );
        lines.extend(
            preview
                .included_source
                .base
                .iter()
                .map(|file| format!("  base: {file}")),
        );
        ctx.out(&lines.join("\n"));
    }
    if args.flag("preview") {
        if ctx.json {
            ctx.emit(json!({
                "preview": true,
                "destination": destination,
                "readiness": to_json(&preview.report),
                "includedSource": to_json(&preview.included_source),
            }));
        }
        return Ok(0);
    }
    let result = stage_version(ctx, name, &destination, &options, &preview)?;
    if ctx.json {
        let mut data = to_json(&result);
        data["includedSource"] = to_json(&preview.included_source);
        ctx.emit(data);
    } else {
        ctx.out(&format!(
            "Current: {}\nVersion retained: {}",
            result.current, result.directory
        ));
    }
    Ok(0)
}
