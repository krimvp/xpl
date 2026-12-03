//! Port of `packages/cli/src/commands/status.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn status_command() -> CommandSpec {
    CommandSpec::new(
        "status",
        "xpl status [explainer] [--view <id>] [--all]",
        "List what a guide still needs: boxes with no text, changed or missing code links, reader requests, tour problems",
        run,
    )
    .details([
        "The to-do list of a guide. It changes nothing.",
        "It lists the boxes, arrows and steps that a view shows with no text, and the tours with no summary.",
        "It lists drifted and missing code links, ids that are gone, and reader requests from the viewer.",
        "Per map, it counts what lies outside it: the dashed boxes and the arrows to them.",
        "--view <id> shows one view and the arrows (or step links) it draws.",
        "--all checks every guide in the repository against the current index.",
        "With one guide in the repository, leave out its name.",
    ])
    .option(OptionDef::boolean("all", "Check every guide in the repository against the current index; write nothing"))
    .option(OptionDef::string("view", "<id>", "Only this view: the arrows (or step links) it draws and what its `hidden` list leaves out"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("status")
}
