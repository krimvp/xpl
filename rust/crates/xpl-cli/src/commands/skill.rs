//! Port of `packages/cli/src/commands/skill.ts`.

use serde_json::json;
use xpl_core::util::{js_trim, json_quote};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::node_path::resolve;
use crate::setup::{default_skill_dir, install_skill, SKILL_AGENTS};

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

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    if args.positional(0) != Some("install") {
        return Err(CliError::usage("skill operation must be install"));
    }
    let agent = args.str("agent").unwrap_or("claude");
    if !SKILL_AGENTS.contains(&agent) {
        return Err(CliError::usage(
            "--agent must be claude, codex, pi, droid, or devin",
        ));
    }
    if args.str("dir").is_some_and(|dir| js_trim(dir).is_empty()) {
        return Err(CliError::usage("--dir must not be empty"));
    }
    let target = resolve(
        &ctx.cwd,
        &args.str("dir").map_or_else(
            || default_skill_dir(&ctx.env, agent, &ctx.root),
            str::to_string,
        ),
    );
    install_skill(&target)?;
    if ctx.json {
        ctx.emit(json!({ "path": target }));
    } else {
        ctx.out(&format!(
            "installed code-explainer for {agent} at {target}\nlauncher: {target}/bin/xpl\nnext: xpl doctor --agent {agent} --skill-dir {}",
            json_quote(&target)
        ));
    }
    Ok(0)
}
