//! Port of `packages/cli/src/commands/anchors.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn anchors_command() -> CommandSpec {
    CommandSpec::new(
        "anchors",
        "xpl anchors [explainer] [<id> ...] [--full] [--max-lines <n>]",
        "Print each code link of an element with its lines and code",
        run,
    )
    .details([
        "Prints each anchor of each element with anchors (or of the ids you give) and its code:",
        "  <n>. <role>  <file>#<symbol> +<from>..<to>  <status>  lines <a>-<b>",
        "The status is ok, moved, drifted or missing, against the index and the working tree.",
        "Use it after `xpl apply` to check that each span covers the code you meant.",
        "A base anchor prints as `<file>@base`, with the code before the change. A long anchor is cut to 12 lines.",
        "A tour step without `code` shows the code of what it focuses, marked `derived`.",
        "With one guide in the repository, leave out its name; the first id then holds `:` or `#`.",
    ])
    .option(OptionDef::boolean("full", "Print every line of every anchor (no cap)"))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("max-lines", "<n>", "Cut each anchor's code to n lines, head and tail (default 12, 0 = no limit)"))
    .positional(PositionalSpec::optional("explainer"))
    .positional(PositionalSpec::optional("id").rest())
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("anchors")
}
