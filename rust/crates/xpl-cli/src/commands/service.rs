//! Port of `packages/cli/src/commands/service.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn service_command() -> CommandSpec {
    CommandSpec::new(
        "service",
        "xpl service start|pause|resume|stop|status [explainer] [--background] [--port <port>] [--backend none|claude] [--skill-dir <folder>] [--job-timeout <seconds>] [--recover] [--watch] [--precise auto|off|require] [--scip <artifact|manifest.json>]",
        "Control a repository's optional local viewer service and source watch",
        run,
    )
    .details([
        "start serves the viewer for one guide; pause, resume and stop control it, and status reports it.",
        "Start runs in the foreground (Ctrl+C stops it); --background runs it on its own, with a log file.",
        "It listens on 127.0.0.1 only. The guide, port and backend are saved for the next start.",
        "--watch indexes the code again after each edit; pause stops that and keeps the last index.",
        "--backend claude lets the viewer's Jobs ask Claude Code for proposals. none (the default) runs nothing.",
        "A job never applies a patch: you review and accept each one in the viewer.",
        "--recover takes over after the owner's process has died.",
    ])
    .option(OptionDef::boolean("watch", "Index the code again after each edit"))
    .option(OptionDef::string("precise", "auto|off|require", "With --watch: reference resolution (default off)"))
    .option(OptionDef::string("scip", "<artifact|manifest.json>", "With --watch: read this SCIP input"))
    .option(OptionDef::boolean("background", "Run on its own, not in this terminal"))
    .option(OptionDef::string("port", "<port>", "Port (saved port, else 4747 with fallback; 0 = any free port)"))
    .option(OptionDef::string("backend", "none|claude", "none (default) or claude: who writes proposals for viewer jobs"))
    .option(OptionDef::string("skill-dir", "<folder>", "The installed skill (default: the saved folder)"))
    .option(OptionDef::string("job-timeout", "<seconds>", "Claude timeout in seconds (saved value, else 300; maximum 3600)"))
    .option(OptionDef::boolean("recover", "Take over after the owner's process has died"))
    .positional(PositionalSpec::new("action"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("service")
}
