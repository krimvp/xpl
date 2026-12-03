//! Port of `packages/cli/src/commands/show.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn show_command() -> CommandSpec {
    CommandSpec::new(
        "show",
        "xpl show <id> [--refs] [--context <n>] [--lines <a-b>] [--max-lines <n>] | xpl show --at base <path> [--lines <a-b>] [--explainer <name>]",
        "Print a symbol's code with the offsets a span uses (0-based), and its references",
        run,
    )
    .details([
        "Header: <id> (<kind>) <file>:<first>-<last> <hash>. Then each code line: <line> <offset>│ <code>.",
        "The offset counts from 0 at the symbol's first line: it is what an anchor's span {from, to} uses.",
        "A folder or the repo lists its children. A long symbol stops after 400 lines (--max-lines, --lines).",
        "--refs adds the references out of and into the element, by kind.",
        "Each one's +<offset> counts from the start of the referencing symbol: a call-site anchor's span.",
        "--at base <path> prints a file as it was before the change the guide records.",
        "There, `-` marks the lines that the change removes or rewrites.",
    ])
    .option(OptionDef::boolean("refs", "Append outgoing and incoming references grouped by kind"))
    .option(OptionDef::string("context", "<n>", "Also print n lines before and after a symbol (marked ┆, no offsets)"))
    .option(OptionDef::string("lines", "<a-b>", "Only these absolute file lines (within the element)"))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("max-lines", "<n>", "Cut after n code lines (default 400, 0 = no limit)"))
    .option(OptionDef::string("at", "base", "The file before the change the guide records (see xpl change)"))
    .option(OptionDef::string("explainer", "<name>", "With --at base: the guide whose change to use (default: the only one with a change)"))
    .positional(PositionalSpec::new("id"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("show")
}
