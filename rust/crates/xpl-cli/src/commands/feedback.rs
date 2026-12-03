//! Port of `packages/cli/src/commands/feedback.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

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

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("feedback")
}
