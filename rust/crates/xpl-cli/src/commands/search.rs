//! Port of `packages/cli/src/commands/search.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn search_command() -> CommandSpec {
    CommandSpec::new(
        "search",
        "xpl search <pattern> [--regex] [-i] [--limit <n>] [--under <dir|glob>] [--code]",
        "Search the text; print each hit with its symbol id and offset",
        run,
    )
    .details([
        "Searches the text of every indexed file, line by line. The pattern is a substring, or a regex with --regex.",
        "Each hit is <file>:<line>  <symbol id> +<offset>  <line text>.",
        "+<offset> is the line's offset in that symbol, from 0: the number a span uses.",
        "Code comes first, then config (yaml, json, toml), then docs and other text. --code keeps only code.",
        "--under keeps the search in a folder, a file, a symbol or a glob (dir:src/flask, tests/**).",
    ])
    .option(OptionDef::boolean("regex", "Treat the pattern as a JavaScript regular expression"))
    .option(OptionDef::boolean("ignore-case", "Case-insensitive match").short('i'))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("limit", "<n>", "Show at most n hits (default 50, 0 = all); the total is always counted"))
    .option(OptionDef::string("under", "<dir|glob>", "Only search here: a folder, file or symbol id, or a glob (tests/**)").multiple())
    .option(OptionDef::boolean("code", "Only files in a code language (not docs, text or config); code comes first anyway"))
    .positional(PositionalSpec::new("pattern"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("search")
}
