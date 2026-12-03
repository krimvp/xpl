//! Port of `packages/cli/src/commands/guides.ts`. Only the spec is ported: `run` is still to do.

use crate::args::Args;
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn guides_command() -> CommandSpec {
    CommandSpec::new(
        "guides",
        "xpl guides",
        "List the local guides with their title, question, reader and commits",
        run,
    )
    .details([
        "Lists each guide in .explainer/ with its title, question, reader and the commits it was made from.",
        "It needs no index and no service. The list does not say whether a guide is ready or up to date:",
        "run `xpl ready` or `xpl status <name>` for that. A guide with bad metadata is still listed, by its",
        "file, and reported. Exit codes: 0 a list (also an empty one), 1 a file unreadable or with bad metadata.",
    ])
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("guides")
}
