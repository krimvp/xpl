//! Port of `packages/cli/src/commands/ready.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn ready_command() -> CommandSpec {
    CommandSpec::new(
        "ready",
        "xpl ready [explainer] [--note <reason>] [--require-review]",
        "Check code links, required text and lint findings before export",
        run,
    )
    .details([
        "Checks a guide before you export it: the code links, the index, the text it needs, and lint.",
        "Errors block ready HTML. Warnings ask for your judgment.",
        "--note records why you keep a warning or leave something out. It does not override an error.",
        "--require-review also asks for a current author review of everything stored.",
        "It checks where the code is, not whether the text is true. Nothing is written.",
        "Exit codes: 0 ready (warnings allowed), 1 errors or failure, 2 usage error.",
    ])
    .option(OptionDef::boolean("require-review", "Fail unless a person reviewed the current text"))
    .option(OptionDef::string("note", "<reason>", "Write why you keep a warning or leave something out"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("ready")
}
