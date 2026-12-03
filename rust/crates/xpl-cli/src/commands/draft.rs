//! Port of `packages/cli/src/commands/draft.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn draft_command() -> CommandSpec {
    CommandSpec::new(
        "draft",
        "xpl draft change|repo|path|map|class|states|data [explainer] [<entry id> ...] [--audience <reader>] [--question <question>] [-o <file>]",
        "Print a patch skeleton with TODOs to write: a change, repo, path, map, class, states or data",
        run,
    )
    .details([
        "Prints a patch with `TODO: <what to write>` in each text a person writes. `xpl apply` accepts it as it is.",
        "Boxes, steps and code links come from the index. Imports suggest the architecture; they do not prove it.",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "  change [explainer]          the change map and a review tour (at most 12 steps); run `xpl change` first",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "  repo [explainer]            a system map, a map of each service's parts, a tour of at most 7 steps",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "  path [explainer] <entry>    the calls an entry makes, framed by its loops and branches; a tour of at most 8 steps",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "  map [explainer]             a map per folder of every code file outside tests; run it again after changes",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "  class [explainer] <entry>   the type hierarchy around a class or an interface (at most 8 boxes)",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "  states [explainer] <entry>  the states of a status type on one flow, with where the code sets and tests each",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "  data [explainer] [<scope>]  the types the code keeps and how they link, on one data map (at most 6 boxes)",
        "[path] Several path entries make one tour.",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "[path] An entry that only forwards (one call, at most 3 lines) draws the calls of the one it forwards to.",
        "Ids in the guide are not reused. New tour steps follow the guide's own.",
        "Prints the patch, or writes it with -o. Then: `xpl lint <explainer> --patch <file>`, `xpl apply`.",
        "[all] Exit codes: 0 ok, 1 no change recorded, an unknown entry or scope, or nothing to draft, 2 usage error.",
        "[change] Exit codes: 0 ok, 1 no change recorded or nothing to draft, 2 usage error.",
        "[path,class,states] Exit codes: 0 ok, 1 an unknown entry or nothing to draft, 2 usage error.",
        "[data] Exit codes: 0 ok, 1 an unknown scope or nothing to draft, 2 usage error.",
        "[repo,map] Exit codes: 0 ok, 1 nothing to draft, 2 usage error.",
    ])
    .option(OptionDef::string("out", "<file>", "Write the patch to a file").short('o'))
    .option(OptionDef::string("audience", "<reader>", "Who the guide is for"))
    .option(OptionDef::string("question", "<question>", "The question the guide answers"))
    .positional(PositionalSpec::new("change|repo|path|map|class|states|data"))
    .positional(PositionalSpec::optional("explainer"))
    .positional(PositionalSpec::optional("entry").rest())
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("draft")
}
