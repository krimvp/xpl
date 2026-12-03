//! Port of `packages/cli/src/commands/pr.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn pr_command() -> CommandSpec {
    CommandSpec::new(
        "pr",
        "xpl pr prepare|check-link <PR> [<number>] [--cache-dir <dir>] [--precise auto|off|require] | xpl pr create <PR> [<number>] --name <guide> --audience <reader> --question <question> [--skill-dir <folder>] [--cache-dir <dir>] [--precise auto|off|require] | xpl pr finish <input-directory> [--note <reason>] [--require-review] [--cache-dir <dir>] | xpl pr cleanup <input-directory> [--cache-dir <dir>] | xpl pr link <staged-dir> --url <base-url> --visibility team|public",
        "Create a source-backed PR guide through the installed skill and check its result",
        run,
    )
    .details([
        "<PR> is a pull request URL, owner/repo#number, or owner/repo and a number. Uses your gh and git access.",
        "prepare fetches base and head into a new checkout outside your tree and writes input.json.",
        "create also needs --name, --audience and --question, and prints the task for your agent.",
        "finish checks the guide's readiness and the PR's commits, then writes result.json.",
        "cleanup removes a marked input folder from the cache.",
        "link points one PR comment at a staged folder; check-link marks that comment outdated after new commits.",
        "Exit codes: 0 done, 1 superseded or failed, 2 invalid input or options.",
    ])
    .option(OptionDef::string("name", "<guide>", "New guide name for create"))
    .option(OptionDef::string("audience", "<reader>", "Who the new guide is for"))
    .option(OptionDef::string("question", "<question>", "The question the new guide answers"))
    .option(OptionDef::string("skill-dir", "<folder>", "The folder of the installed code-explainer skill"))
    .option(OptionDef::string("note", "<reason>", "Finish: write why you keep a warning or leave something out"))
    .option(OptionDef::boolean("require-review", "Finish: fail unless a person reviewed the current text"))
    .option(OptionDef::string("cache-dir", "<dir>", "Folder for checkouts and inputs, outside your checkout"))
    .option(OptionDef::string("precise", "auto|off|require", "Reference analysis of the head (default off)"))
    .option(OptionDef::string("url", "<base-url>", "Link: where the team serves the staged folder"))
    .option(OptionDef::string("visibility", "team|public", "Link: who can read that destination (required)"))
    .positional(PositionalSpec::new("action"))
    .positional(PositionalSpec::new("input"))
    .positional(PositionalSpec::optional("number"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("pr")
}
