//! Port of `packages/cli/src/commands/bundle.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn bundle_command() -> CommandSpec {
    CommandSpec::new(
        "bundle",
        "xpl bundle [explainer] -o <out.html> [--mode explore|present] [--tour <id>] [--files referenced|boundary|all] [--boundary-max <n>] [--embed-index full|pruned] [--include-guides <id,id>] [--draft] [--note <reason>] [--require-review] [--allow-drift]",
        "Check readiness, then write one self-contained HTML file",
        run,
    )
    .details([
        "Runs the `xpl ready` check, then writes one HTML file with the viewer, the guide, the index and the code.",
        "The file works offline. Errors block it (exit 1, nothing written); --draft writes a labeled preview.",
        "--files referenced (the default) embeds the files the guide shows. boundary adds callers, callees and tests.",
        "--files all embeds every indexed file. A recorded change embeds its changed files and their old code.",
        "--embed-index pruned (the default) keeps only what the embedded files and the views need.",
        "A stale index or drifted code links block it: run `xpl index` and `xpl resolve <explainer> --write`.",
        "--tour <id> starts that tour in present mode. -o is relative to the working directory.",
    ])
    .option(OptionDef::string("out", "<out.html>", "Output file (required)").short('o'))
    .option(OptionDef::string("mode", "explore|present", "Initial mode (default explore)"))
    .option(OptionDef::string("tour", "<id>", "Initial tour for present mode (tour:intro or intro)"))
    .option(OptionDef::string("files", "referenced|boundary|all", "Files to embed: referenced (default), boundary (plus neighbours) or all"))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("boundary-max", "<n>", "With --files boundary: add at most n files (default 40)"))
    .option(OptionDef::string("embed-index", "full|pruned", "Index to embed: pruned (default: what the page needs) or full"))
    .option(OptionDef::string("include-guides", "<id,id>", "Embed up to 8 other ready guides (20 MiB at most)"))
    .option(OptionDef::boolean("draft", "Write a page marked draft, even with readiness errors"))
    .option(OptionDef::string("note", "<reason>", "Write why you keep a warning or leave something out"))
    .option(OptionDef::boolean("require-review", "Fail unless a person reviewed the current text"))
    .option(OptionDef::boolean("allow-drift", "Write a page marked draft when code links drifted or are missing"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("bundle")
}
