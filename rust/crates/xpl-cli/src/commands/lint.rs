//! Port of `packages/cli/src/commands/lint.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn lint_command() -> CommandSpec {
    CommandSpec::new(
        "lint",
        "xpl lint [explainer] [--patch <file|->] [--warn-only] [--strict]",
        "Check the reader-facing text and the tour order; --patch checks a patch before you apply it",
        run,
    )
    .details([
        "Checks the text a reader sees against the writing rules of the skill (reference/writing.md).",
        "It also checks the tour: the big picture first, every box visited, where to go next at the end.",
        "Each finding names the element, the field, a short quote and a fix. The rules are listed in cli.md.",
        "--patch lints the guide as it would be after `xpl apply` and prints the warnings apply would print; nothing is written.",
        "Warnings the guide had before the patch (an old index binding) come last and do not change the exit code.",
        "Exit codes: 0 no findings; 1 any finding or a warning the patch causes (with --warn-only, only todo-left), or a rejected patch; 2 usage.",
    ])
    .option(OptionDef::string("patch", "<file|->", "Lint the guide as it would be after this patch (`-`: stdin); nothing is written"))
    .option(OptionDef::boolean("warn-only", "Exit 0 when every finding is a warning (a todo-left error still exits 1)"))
    .option(OptionDef::boolean("strict", "Exit 1 when there is any finding (the default; kept for older scripts)"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("lint")
}
