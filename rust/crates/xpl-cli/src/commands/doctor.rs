//! Port of `packages/cli/src/commands/doctor.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn doctor_command() -> CommandSpec {
    CommandSpec::new(
        "doctor",
        "xpl doctor [--agent none|claude|codex|pi|droid|devin] [--skill-dir <folder>]",
        "Check the local setup; download nothing and start no agent",
        run,
    )
    .details([
        "Checks Node 22.12 or newer, the bundled files and the grammars. A failed check exits 1.",
        "With --agent, it also checks that agent's skill and command. It does not check sign-in.",
        "It reports the versions of git, npx and Go, and checks npm for a newer xpl (XPL_NO_UPDATE_CHECK=1 skips).",
        "It downloads nothing. Offline, index with `xpl index --precise off`.",
    ])
    .option(OptionDef::string("agent", "none|claude|codex|pi|droid|devin", "Chosen authoring agent (default: none)"))
    .option(OptionDef::string("skill-dir", "<folder>", "Installed skill to check (default: Claude's skills folder)"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("doctor")
}
