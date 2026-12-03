//! Port of `packages/cli/src/commands/start.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn start_command() -> CommandSpec {
    CommandSpec::new(
        "start",
        "xpl start <name> --question <question> --audience <reader> [--entry <symbol>] [--precise auto|off|require]",
        "Make a first guide and its draft for a question and a reader",
        run,
    )
    .details([
        "Indexes the repository, creates a new guide, drafts a repository map and applies the draft.",
        "--entry starts a call sequence at one indexed function or method instead of a repository map: the path",
        "that answers the question. Without it, the output names where a path could start: a function the question's",
        "words name (not common words or the project's name), else the entry a package.json or pyproject.toml declares.",
        "The draft patch and all draft notes are saved outside the repository. Up to three notes and apply",
        "warnings print here; --json returns the full lists. Review the TODO text and notes before sharing.",
        "With no reference tool installed, use --precise off. It never overwrites a guide.",
        "Next: open the guide with `xpl view <name>`, complete the TODOs, then run `xpl lint <name>`.",
    ])
    .option(OptionDef::string("question", "<question>", "What the guide should explain"))
    .option(OptionDef::string("audience", "<reader>", "Who will read the guide"))
    .option(OptionDef::string("entry", "<symbol>", "Function or method where a path starts"))
    .option(OptionDef::string("precise", "auto|off|require", "Reference resolution (default auto)"))
    .positional(PositionalSpec::new("name"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("start")
}
