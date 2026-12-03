//! Port of `packages/cli/src/commands/stage.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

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

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("stage")
}
