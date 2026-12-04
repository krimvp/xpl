//! Port of `packages/cli/src/commands/live.ts`.
//!
//! `xpl live`: one foreground process next to an AI coding session. It keeps a guide in step with the working tree
//! (`live.rs`) and serves it, with its status at `/api/live`.

use std::sync::{Arc, LazyLock};

use regex::Regex;
use xpl_core::{LiveBackend, LiveExplanationState};

use super::view::{listen, open_browser, until_stopped};
use crate::args::{Args, OptionDef, PositionalSpec};
use crate::claude_runner::{claude_live_agent, RunnerOptions};
use crate::command::CommandSpec;
use crate::context::{AbortController, Ctx};
use crate::errors::{CliError, CliResult};
use crate::live::{open_live, LiveOptions, AGENT_QUIET_SECONDS};
use crate::node_path::resolve;
use crate::viewer_html::read_viewer_html;
use crate::watch_state::PreciseMode;

const PRECISE: [&str; 3] = ["auto", "off", "require"];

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
    .option(OptionDef::string("agent-quiet", "<seconds>", format!("Quiet time before the agent runs (default {AGENT_QUIET_SECONDS})")))
    .option(OptionDef::string("skill-dir", "<folder>", "The installed code-explainer skill (default: Claude's skills folder)"))
    .option(OptionDef::boolean("once", "Run one cycle and exit, without serving"))
    .option(OptionDef::string("precise", "auto|off|require", "Reference resolution of the index (default auto)"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("a valid pattern"));
    let given = args.positional(0).unwrap_or("live");
    let name = given
        .strip_suffix(".explainer.json")
        .unwrap_or(given)
        .to_string();
    if !NAME.is_match(&name) {
        return Err(CliError::usage(
            "guide name must use letters, digits, periods, underscores or hyphens",
        ));
    }
    if ctx.index_option.is_some() {
        return Err(CliError::usage(
            "xpl live builds its own index; omit --index",
        ));
    }
    let since = args
        .str("since")
        .map(|since| xpl_core::util::js_trim(since).to_string());
    if since.as_deref() == Some("") {
        return Err(CliError::usage(
            "--since must name a revision (e.g. main or HEAD~3)",
        ));
    }
    let precise = args.choice("precise", &PRECISE)?.unwrap_or("auto");
    let backend = args
        .choice("backend", &["none", "claude"])?
        .unwrap_or("none");
    let port = args.int_bounds("port", None, Some(65535))?;
    let quiet = args
        .int_bounds("agent-quiet", None, Some(86_400))?
        .unwrap_or(AGENT_QUIET_SECONDS);
    let once = args.flag("once");
    let skill_dir = args.str("skill-dir");
    if backend == "none" && (skill_dir.is_some() || args.str("agent-quiet").is_some()) {
        return Err(CliError::usage(
            "--skill-dir and --agent-quiet need --backend claude",
        ));
    }
    if !once {
        read_viewer_html(&ctx.env)?; // fail early, with the "run npm run build" hint
    }

    let abort = AbortController::new();
    let live = open_live(
        ctx,
        LiveOptions {
            name: name.clone(),
            since,
            precise: PreciseMode::parse(precise).unwrap_or(PreciseMode::Auto),
            backend: if backend == "claude" {
                LiveBackend::Claude
            } else {
                LiveBackend::None
            },
            agent: (backend == "claude").then(|| {
                claude_live_agent(
                    ctx,
                    RunnerOptions {
                        skill_dir: skill_dir.map(|dir| resolve(&ctx.cwd, dir)),
                        timeout_ms: None,
                    },
                )
            }),
            agent_quiet_ms: quiet as u64 * 1000,
            signal: abort.signal.clone(),
            quiet_ms: None,
            poll_ms: None,
        },
    )?;
    live.cycle()?;
    if once {
        if backend == "claude" {
            live.explain(true);
        }
        let status = live.status();
        if ctx.json {
            ctx.emit(serde_json::json!({ "live": status }));
        }
        return Ok(
            if status.explanation.state == LiveExplanationState::Failed {
                1
            } else {
                0
            },
        );
    }

    let status_of = {
        let live = live.clone();
        Arc::new(move || live.status())
    };
    let server = listen(
        ctx,
        &live.guide_path,
        "127.0.0.1",
        port,
        None,
        Some(status_of),
    )?;
    if ctx.json {
        ctx.emit(serde_json::json!({
            "url": server.url,
            "port": server.port,
            "guide": live.status().guide,
        }));
    } else {
        ctx.out(&format!(
            "serving {name} at {}  (Ctrl+C to stop)",
            server.url
        ));
    }
    if !args.flag("no-open") {
        open_browser(&server.url);
    }
    if let Some(on_server) = &ctx.io.on_server {
        on_server(&server);
    }
    let watch = ctx.io.watch_signals();
    let stopped = {
        let (signal, abort) = (watch.signal(), abort);
        std::thread::spawn(move || {
            until_stopped(&signal);
            abort.abort();
        })
    };
    // a failed watch ends the command at once, as TypeScript's `await live.watch()` throws past the rest
    live.watch()?;
    let _ = stopped.join();
    server.close();
    Ok(0)
}
