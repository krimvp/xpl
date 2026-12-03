//! Port of `packages/cli/src/commands/update.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn update_command() -> CommandSpec {
    CommandSpec::new(
        "update",
        "xpl update <explainer> [--since <rev>] [-o <file>] [--precise auto|off|require]",
        "After work on the code: index, move the guide, record the change, draft the map again",
        run,
    )
    .details([
        "Runs `xpl index`, `xpl resolve <explainer> --write`, and `xpl draft map <explainer>`.",
        "With --since, it also records the change from that revision to HEAD (`xpl change`): commit your work first.",
        "The draft holds only what changed: new files, boxes of files that are gone, a tour of the changed files.",
        "Nothing is applied. Write the TODOs, then run `xpl lint <explainer> --patch <file>` and `xpl apply`.",
        "Without -o, the draft goes to a new folder outside the repository, and the path is printed.",
        "A step that fails stops the run; the steps before it stay done.",
    ])
    .option(OptionDef::string("since", "<rev>", "Record the change from this revision to HEAD"))
    .option(OptionDef::string("out", "<file>", "Write the draft patch to a file").short('o'))
    .option(OptionDef::string("precise", "auto|off|require", "Reference resolution of the index (default auto)"))
    .positional(PositionalSpec::new("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("update")
}
