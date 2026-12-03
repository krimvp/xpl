//! Port of `packages/cli/src/commands/revise.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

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

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("revise")
}
