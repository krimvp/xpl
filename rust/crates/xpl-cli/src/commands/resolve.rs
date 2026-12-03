//! Port of `packages/cli/src/commands/resolve.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn resolve_command() -> CommandSpec {
    CommandSpec::new(
        "resolve",
        "xpl resolve [explainer] [--write] [--allow-stale]",
        "Check each code link again; list the text to rewrite and the links whose code is gone",
        run,
    )
    .details([
        "Checks every code link again against the index of the current code: ok, moved, drifted or missing.",
        "Moved code keeps its text and gets its new lines. Drifted text needs a rewrite; missing code needs a fix.",
        "It uses --index, else the index of the current commit, else the newest one; never the guide's old one.",
        "--write saves the new lines and the index binding. Drifted code links stay drifted until you rewrite them.",
        "--write refuses (exit 1) when the index does not match the working tree: run `xpl index` first.",
        "With one guide in the repository, leave out its name.",
    ])
    .option(OptionDef::boolean("write", "Save the re-resolved guide (default: report only)"))
    .option(OptionDef::boolean("allow-stale", "With --write: save even though the index does not match the working tree"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("resolve")
}
