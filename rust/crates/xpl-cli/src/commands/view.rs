//! Port of `packages/cli/src/commands/view.ts`.

use std::process::{Command, Stdio};
use std::sync::Arc;

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::bundle_data::{describe_drift, fresh_anchors};
use crate::command::CommandSpec;
use crate::context::{AbortSignal, Ctx};
use crate::errors::CliResult;
use crate::repo::{load_read_explainer, open_workspace, OpenOptions};
use crate::server::{
    start_view_server, LiveStatusFn, ServiceControl, ViewServer, ViewServerOptions,
};
use crate::viewer_html::read_viewer_html;

/// Tried first when `--port` is not given; a free port is used when it is taken.
pub const DEFAULT_PORT: i64 = 4747;

/// Best effort: failures (no desktop, no xdg-open) are ignored, the URL is printed anyway.
pub fn open_browser(url: &str) {
    let (command, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        ("cmd", vec!["/c", "start", "", url])
    } else {
        ("xdg-open", vec![url])
    };
    let mut child = Command::new(command);
    child
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // `detached: true`: a session of its own
    #[cfg(unix)]
    {
        extern "C" {
            fn setsid() -> i32;
        }
        // SAFETY: only `setsid`, which is async-signal-safe, runs between fork and exec.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut child, || {
                setsid();
                Ok(())
            });
        }
    }
    // ignored on purpose; the child is never waited for (`unref`)
    let _ = child.spawn();
}

/// Returns when the abort signal fires or the process gets SIGINT / SIGTERM. The signals are watched from
/// `ctx.io.watch_signals()`, which the caller holds from the moment TypeScript calls `untilStopped`.
pub fn until_stopped(signal: &AbortSignal) {
    signal.wait();
}

pub fn listen(
    ctx: &Ctx,
    explainer_path: &str,
    host: &str,
    port: Option<i64>,
    control: Option<ServiceControl>,
    live: Option<LiveStatusFn>,
) -> CliResult<ViewServer> {
    let start = |p: i64| {
        let env = ctx.env.clone();
        start_view_server(ViewServerOptions {
            env: ctx.clone(),
            explainer_path: explainer_path.to_string(),
            host: host.to_string(),
            port: p,
            viewer_html: Arc::new(move || read_viewer_html(&env).map(|html| html.into_owned())),
            control: control.clone(),
            live: live.clone(),
        })
    };
    if let Some(port) = port {
        return start(port);
    }
    match start(DEFAULT_PORT) {
        Err(error) if error.is_cli() && error.extra_code() == Some("EADDRINUSE") => start(0),
        other => other,
    }
}

pub fn view_command() -> CommandSpec {
    CommandSpec::new(
        "view",
        "xpl view [explainer] [--port <port>] [--host <host>] [--no-open]",
        "Serve the viewer locally with live repo access",
        run,
    )
    .details([
        "Serves the viewer on http://127.0.0.1:<port>/ (port 4747, else a free one) and opens the browser.",
        "The page loads the guide, the index and the code, and refreshes them when they change.",
        "Edits in the viewer are saved to the guide as your edits. `Explain this` requests go to .explainer/.",
        "Unlike bundle, view shows a guide whose code links drifted, and says which parts may be out of date.",
        "Use --host only when you mean it: any address other than 127.0.0.1 exposes your code. Stop with Ctrl+C.",
        "From source, run npm run build first. XPL_VIEWER_HTML overrides the page.",
    ])
    .option(OptionDef::string("port", "<port>", format!("Port (default {DEFAULT_PORT}, else any free port; 0 = any)")))
    .option(OptionDef::string("host", "<host>", "Address to bind (default 127.0.0.1)"))
    .option(OptionDef::boolean("no-open", "Do not open the browser"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let port = args.int_bounds("port", None, Some(65535))?;
    let host = args.str("host").unwrap_or("127.0.0.1").to_string();
    let loaded = load_read_explainer(ctx, args.positional(0), "view")?;
    read_viewer_html(&ctx.env)?; // fail early, with the "run npm run build" hint
                                 // fail early when there is no index; warns if stale
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            ..OpenOptions::default()
        },
    )?;
    // The page re-resolves the anchors as `xpl bundle` does. It is a tool for fixing drift, so it does not refuse;
    // it says so here and on the page.
    let stale = describe_drift(&fresh_anchors(&loaded.explainer, &ws.model, &ws.tree.texts)?.1);
    if !stale.is_empty() {
        ctx.warn(&format!(
            "{stale}: the page says so; to fix it, run `xpl resolve {} --write` and fix what it lists",
            loaded.name
        ));
    }
    drop(ws);
    // `untilStopped` below: the signals count from here, as the handlers TypeScript installs after `listen`
    let server = listen(ctx, &loaded.abs, &host, port, None, None)?;
    if !["127.0.0.1", "localhost", "::1"].contains(&host.as_str()) {
        ctx.warn(&format!(
            "serving on {host}: everyone who can reach it can read your source and edit {}",
            loaded.rel
        ));
    }
    if ctx.json {
        ctx.emit(serde_json::json!({
            "url": server.url,
            "host": server.host,
            "port": server.port,
            "explainer": loaded.rel,
        }));
    } else {
        ctx.out(&format!(
            "serving {} at {}  (Ctrl+C to stop)",
            loaded.rel, server.url
        ));
    }
    if !args.flag("no-open") {
        open_browser(&server.url);
    }
    let watch = ctx.io.watch_signals();
    if let Some(on_server) = &ctx.io.on_server {
        on_server(&server);
    }
    until_stopped(&watch.signal());
    server.close();
    Ok(0)
}
