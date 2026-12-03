//! Port of `packages/cli/src/commands/outline.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn outline_command() -> CommandSpec {
    CommandSpec::new(
        "outline",
        "xpl outline [--under <id>] [--depth <n>] [--kind <k,...>] [--keys] [--limit <n>]",
        "List the folders, files and symbols with their kind, lines and fan-in/fan-out",
        run,
    )
    .details([
        "One line per element: <id>  <kind>  <first>-<last line>  in=<fan-in> out=<fan-out>.",
        "Paste the ids into patches (sym:src/a.ts#A.b) or into other commands.",
        "in and out count the references into and out of the subtree, not the ones that stay inside it.",
        "`recursive` marks a symbol that calls itself. [+n] marks n children below the depth limit.",
        "A chain of folders that each hold only one folder (src/main/java/app) is one row.",
        "A field shows as `field` and a Go struct as `struct`; --kind takes both, --json keeps `variable` and `class`.",
        "Ruby modules and PHP namespaces show as `other`; a constant in a class shows as `field`.",
        "With --kind, the folders, files and symbols that hold a match are listed too.",
    ])
    .option(OptionDef::string("under", "<id>", "Start at this dir, file or symbol (default: the repo)"))
    .option(OptionDef::string("depth", "<n>", "Levels below the start (default 2, or down to the first code file; with --kind, all)"))
    .option(OptionDef::boolean("keys", "Also show config keys (yaml/json/toml)"))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("kind", "<k,...>", "Only these kinds: class, interface, function, method, type, variable, enum, key, other").multiple())
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("limit", "<n>", "Print at most n lines (default 400, 0 = no limit)"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("outline")
}
