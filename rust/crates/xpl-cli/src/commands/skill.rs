//! Port of `packages/cli/src/commands/skill.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn skill_command() -> CommandSpec {
    CommandSpec::new(
        "skill",
        "xpl skill install [--agent claude|codex|pi|droid|devin] [--dir <path>]",
        "Install or update the bundled code-explainer skill and its CLI launcher",
        run,
    )
    .details([
        "Installs the skill where the chosen agent looks for skills. Claude is the default; Codex, Pi and Droid use ~/.agents/skills/code-explainer. Devin uses <repo>/.agents/skills/code-explainer.",
        "Run it again after you update the CLI. The launcher records the path of this CLI; no source checkout is needed.",
        "It stops when the target is a symlink, a folder it did not install, or a skill you edited: move it away first.",
        "It does not start the agent. To write a guide, start the skill in your agent (`/code-explainer` in Claude Code).",
    ])
    .option(OptionDef::string("agent", "claude|codex|pi|droid|devin", "The agent to install for (default: claude)"))
    .option(OptionDef::string("dir", "<path>", "The skill folder to install into"))
    .positional(PositionalSpec::new("operation"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("skill")
}
