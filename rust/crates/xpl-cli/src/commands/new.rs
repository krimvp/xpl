//! Port of `packages/cli/src/commands/new.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn new_command() -> CommandSpec {
    CommandSpec::new(
        "new",
        "xpl new <name> [--title <title>] [--repo <name>] [--url <url>]",
        "Create an empty guide, .explainer/<name>.explainer.json, bound to the index",
        run,
    )
    .details([
        "Creates an empty guide bound to the index. It does not overwrite a file that exists.",
        "Fill it with `xpl apply <name> patch.json`.",
        "The repository name is --repo, else package.json, go.mod, pyproject.toml, Cargo.toml, pom.xml, the git remote or the folder.",
        "--url records where the repository lives. xpl never takes it from the git remote, which can hold secrets.",
    ])
    .option(OptionDef::string("title", "<title>", "Guide title (default: the name, humanized)"))
    .option(OptionDef::string("repo", "<name>", "Repository name (default: read from the project files, git or the folder)"))
    .option(OptionDef::string("url", "<url>", "Repository URL to record (default: none)"))
    .positional(PositionalSpec::new("name"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("new")
}
