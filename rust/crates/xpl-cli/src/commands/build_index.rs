//! Port of `packages/cli/src/commands/build-index.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn index_command() -> CommandSpec {
    CommandSpec::new(
        "index",
        "xpl index [--precise auto|off|require] [--commit <c>] [--no-cache] [--scip <artifact|manifest.json>] [--verbose]",
        "Build and write the symbol index; print the languages and the excluded files",
        run,
    )
    .details([
        "Writes .explainer/index-<commit>.json: the commit is the short HEAD of a clean git tree, else wt-<hash>.",
        "Each language line ends with how far its references can be trusted.",
        "`refs: precise (tool)`: a language tool resolved them. `refs: heuristic`: matched by name; check calls.",
        "`refs: none` (Ruby, PHP, yaml, json, toml, text without an artifact provider): no references.",
        "--precise auto runs a SCIP tool when it can, else matches by name and warns; require fails instead.",
        "--scip reads a SCIP artifact you made. Facts of unchanged files come from .explainer/cache.",
        "Ctrl+C stops the build (exit 130). The old index stays until the new one is complete.",
    ])
    .option(OptionDef::boolean("no-cache", "Extract every file without reading or writing the facts cache"))
    .option(OptionDef::string("scip", "<artifact|manifest.json>", "Read declarations and references from a SCIP artifact"))
    .option(OptionDef::string("precise", "auto|off|require", "auto (default): SCIP when it can run; off: never; require: fail without it"))
    .option(OptionDef::string("commit", "<c>", "Commit id to record instead of the computed one"))
    .option(OptionDef::boolean("verbose", "Also print the cache, timing and coverage lines"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("index")
}
