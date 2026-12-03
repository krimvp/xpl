//! Port of `packages/cli/src/commands/change.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn change_command() -> CommandSpec {
    CommandSpec::new(
        "change",
        "xpl change [explainer] [<base>..<head> | <base> --worktree]",
        "Record the change a guide is about (from git) and print its analysis",
        run,
    )
    .details([
        "Records the change between two commits in the guide (from `git diff -M`), then prints what it touches.",
        "It lists the changed files and symbols, their direct callers outside tests, and the tests that reference them.",
        "A missing test reference does not mean the behavior has no test.",
        "<base>..<head> takes git revisions (main..HEAD); <base>...<head> starts at their merge base.",
        "The head must be the commit of the index: check it out and run `xpl index` first.",
        "<base> --worktree ends at the working tree, untracked files the index holds included: index it first.",
        "Without a range, it prints the change already recorded. One argument is a range when no guide has its name.",
        "Exit codes: 0 ok; 1 no git, an unknown revision, a head that is not the index commit, or no change; 2 usage.",
    ])
    .option(OptionDef::boolean("worktree", "End the change at the working tree the index was built from, not at a commit"))
    .positional(PositionalSpec::optional("explainer"))
    .positional(PositionalSpec::optional("base..head"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("change")
}
