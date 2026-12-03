//! Port of `packages/cli/src/commands/live.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn live_command() -> CommandSpec {
    CommandSpec::new(
        "live",
        "xpl live [explainer] [--since <rev>] [--port <port>] [--no-open] [--backend none|claude] [--agent-quiet <seconds>] [--skill-dir <folder>] [--once] [--precise auto|off|require]",
        "Keep a guide of the architecture and of what changed in step with your edits, and serve it",
        run,
    )
    .details([
        "After every edit: indexes, moves the guide, records the change since the base, drafts the maps again.",
        "The guide is .explainer/live.explainer.json by default; one that xpl live creates is git-ignored.",
        "The base: --since, else the merge base with the default branch, else HEAD at the first start.",
        "Maps go top-down: the system, its parts, the files of a part, the code. Written text is never overwritten.",
        "--backend claude runs Claude Code once the code is quiet: it writes the TODOs, the tour tour:live and, for a change across parts, its design level.",
        "With none (the default), ask your own agent to follow the skill's reference/live.md after each task.",
        "--once runs one cycle (and one agent run with claude) and exits without serving. Stop with Ctrl+C.",
    ])
    .option(OptionDef::string("since", "<rev>", "Measure the change from this revision (remembered)"))
    .option(OptionDef::string("port", "<port>", "Port (default 4747, else any free port; 0 = any)"))
    .option(OptionDef::boolean("no-open", "Do not open the browser"))
    .option(OptionDef::string("backend", "none|claude", "Who writes the explanations: nobody (default) or Claude Code"))
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("agent-quiet", "<seconds>", "Quiet time before the agent runs (default 20)"))
    .option(OptionDef::string("skill-dir", "<folder>", "The installed code-explainer skill (default: Claude's skills folder)"))
    .option(OptionDef::boolean("once", "Run one cycle and exit, without serving"))
    .option(OptionDef::string("precise", "auto|off|require", "Reference resolution of the index (default auto)"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("live")
}
