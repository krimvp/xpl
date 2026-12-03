//! Port of `packages/cli/src/commands/refs.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn refs_command() -> CommandSpec {
    CommandSpec::new(
        "refs",
        "xpl refs <id> [--in|--out] [--kind <k>] [--depth <n>] [--max-children <n>] [--limit <n>] [--tests]",
        "List the references into or out of a symbol, with where each is",
        run,
    )
    .details([
        "Lists the references that leave (--out, the default) or enter (--in) an element, in source order:",
        "  <kind>  <other id>  (<file>:<line>, <precise|heuristic>)  +<offset>",
        "+<offset> counts lines from the start of the referencing symbol: +34..36 is the span {from: 34, to: 36}.",
        "Kinds: call, import, extends, implements, type-ref, read, write, request (a web request to a route).",
        "Heuristic references are hints, not proof. --depth n expands each other end in turn.",
        "Under a call of an interface or a base method, --out lists its implementations and overrides.",
        "Implementations in test files are left out unless --tests.",
    ])
    .option(OptionDef::boolean("in", "References into the element (who uses it)"))
    .option(OptionDef::boolean("out", "References out of the element (what it uses); the default"))
    .option(OptionDef::string("kind", "<k>", "Only these kinds, comma-separated (call, import, extends, type-ref, ...)").multiple())
    .option(OptionDef::string("depth", "<n>", "Levels to expand (default 1)"))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("max-children", "<n>", "At most n references under each line of a hierarchy (default 15, 0 = all)"))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("limit", "<n>", "Cut the tree after n lines (default 200, 0 = no limit)"))
    .option(OptionDef::boolean("tests", "Also list implementations in test files (test doubles are hidden by default)"))
    .positional(PositionalSpec::new("id"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("refs")
}
