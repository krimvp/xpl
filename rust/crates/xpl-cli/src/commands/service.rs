//! Repository-scoped ownership around the existing viewer server. No PID is ever signaled.
//!
//! `--background` starts this binary again. The readiness message goes over a
//! socket on fd 3 named by `NODE_CHANNEL_FD`, one JSON line, as Node's IPC channel carries it. Windows has
//! no such socket: there the parent waits until the instance record names the child as running.

#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Value};
use xpl_core::util::{js_integer, js_string, JsonMap};

use super::view::{listen, until_stopped};
use crate::args::{Args, OptionDef, PositionalSpec};
use crate::claude_runner::{claude_answer_runner, claude_runner, RunnerOptions};
use crate::command::CommandSpec;
use crate::context::{AbortController, AbortSignal, Ctx};
use crate::errors::{CliError, CliResult};
use crate::fsutil::{
    atomic_write, json_file, parse_json, read_utf8, realpath, to_posix, with_repository_lock,
};
use crate::jobs::open_jobs;
use crate::node_path::{dirname, is_absolute, join, relative, resolve};
use crate::repo::{
    choose_index_file, load_explainer, open_workspace, ChooseOptions, OpenOptions, WorkingTree,
};
use crate::requests::{iso_now, random_uuid};
use crate::server::{fetch, ServiceControl, ViewServer};
use crate::viewer_html::read_viewer_html;
use crate::watch_control::{watch_control, WatchAction, WatchControlOptions};
use crate::watch_state::{read_watch_state, retire_watch_state, PreciseMode};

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

/// `ServiceContext`, as stored.
struct ServiceContext {
    guide: String,
    backend: String,
    port: i64,
    index: Option<String>,
    skill_dir: Option<String>,
    job_timeout: Option<i64>,
}

/// `Instance`: the stored record (written back as it was read) and the fields the command reads.
struct Instance {
    data: JsonMap,
    instance_id: String,
    pid: i64,
    token: String,
    state: String,
    url: Option<String>,
}

fn local_path(root: &str, path: &str) -> CliResult<String> {
    let real = realpath(path)?;
    if !real.starts_with(&format!("{root}/")) {
        return Err(CliError::new(format!(
            "service path {path} must stay inside repository {root}"
        )));
    }
    Ok(real)
}

struct Paths {
    root: String,
    dir: String,
    context: String,
    instance: String,
}

fn paths(ctx: &Ctx) -> CliResult<Paths> {
    let root = realpath(&ctx.root)?;
    let dir = join(&[&root, ".explainer", "service"]);
    // Check ancestors too: creating a service directory must not follow an escaping .explainer symlink.
    for path in [dirname(&dir), dir.clone()] {
        if std::fs::metadata(&path).is_ok() {
            local_path(&root, &path)?;
        }
    }
    Ok(Paths {
        context: join(&[&dir, "context.json"]),
        instance: join(&[&dir, "instance.json"]),
        root,
        dir,
    })
}

fn read_record(path: &str, root: &str) -> CliResult<Option<JsonMap>> {
    // `localPath` and `readFileSync`: a missing file is no record
    match realpath(path) {
        Err(error) if error.code == "ENOENT" => return Ok(None),
        _ => {}
    }
    local_path(root, path)?;
    let text = match read_utf8(path) {
        Ok(text) => text,
        Err(error) if error.code == "ENOENT" => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    match parse_json(&text, path)? {
        Value::Object(data) if data.get("root") == Some(&Value::from(root)) => Ok(Some(data)),
        _ => Err(CliError::new(format!(
            "invalid service record {path}; inspect it before recovery"
        ))),
    }
}

fn read_context(path: &str, root: &str) -> CliResult<Option<ServiceContext>> {
    let Some(data) = read_record(path, root)? else {
        return Ok(None);
    };
    let integer = |key: &str| {
        data.get(key).and_then(js_integer).filter(|_| {
            data.get(key)
                .and_then(Value::as_f64)
                .is_some_and(|n| n.fract() == 0.0)
        })
    };
    let guide = data.get("guide").and_then(Value::as_str);
    let port = integer("port");
    let job_timeout = integer("jobTimeout");
    let valid = data.get("schema") == Some(&Value::from("xpl-service-context@1"))
        && guide.is_some_and(|guide| {
            !is_absolute(guide) && !guide.contains('\\') && !guide.split('/').any(|p| p == "..")
        })
        && ["none", "claude"].contains(&js_string(data.get("backend")).as_str())
        && port.is_some_and(|port| (0..=65535).contains(&port))
        && matches!(data.get("index"), Some(Value::Null | Value::String(_)))
        && match data.get("skillDir") {
            None => true,
            Some(Value::String(dir)) => is_absolute(dir),
            Some(_) => false,
        }
        && match data.get("jobTimeout") {
            None => true,
            Some(_) => job_timeout.is_some_and(|timeout| (1..=3600).contains(&timeout)),
        };
    if !valid {
        return Err(CliError::new(format!(
            "invalid service context {path}; inspect it before recovery"
        )));
    }
    Ok(Some(ServiceContext {
        guide: guide.unwrap_or_default().to_string(),
        backend: js_string(data.get("backend")),
        port: port.unwrap_or(0),
        index: data
            .get("index")
            .and_then(Value::as_str)
            .map(str::to_string),
        skill_dir: data
            .get("skillDir")
            .and_then(Value::as_str)
            .map(str::to_string),
        job_timeout,
    }))
}

fn read_instance(path: &str, root: &str) -> CliResult<Option<Instance>> {
    static ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-f0-9-]{36}$").expect("a valid pattern"));
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-f0-9]{64}$").expect("a valid pattern"));
    static URL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^http://127\.0\.0\.1:(?-u:\d)+/$").expect("a valid pattern"));
    let Some(data) = read_record(path, root)? else {
        return Ok(None);
    };
    let text = |key: &str| data.get(key).and_then(Value::as_str);
    let pid = data
        .get("pid")
        .and_then(js_integer)
        .filter(|pid| *pid >= 1 && *pid <= 9_007_199_254_740_991);
    let valid = text("schema") == Some("xpl-service-instance@1")
        && text("instanceId").is_some_and(|id| ID.is_match(id))
        && text("token").is_some_and(|token| TOKEN.is_match(token))
        && pid.is_some()
        && ["starting", "running", "stopped"].contains(&js_string(data.get("state")).as_str())
        && text("startedAt").is_some()
        && match data.get("url") {
            Some(Value::Null) => true,
            Some(Value::String(url)) => URL.is_match(url),
            _ => false,
        };
    if !valid {
        return Err(CliError::new(format!(
            "invalid service instance {path}; inspect it before recovery"
        )));
    }
    Ok(Some(Instance {
        instance_id: text("instanceId").unwrap_or_default().to_string(),
        pid: pid.unwrap_or(0),
        token: text("token").unwrap_or_default().to_string(),
        state: js_string(data.get("state")),
        url: text("url").map(str::to_string),
        data,
    }))
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn setsid() -> i32;
    fn dup2(oldfd: i32, newfd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}

/// `process.kill(pid, 0)` succeeds, or fails with anything but ESRCH.
#[cfg(unix)]
fn alive(pid: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists.
    if unsafe { kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(3)
}

/// `process.kill(pid, 0)` on Windows, as libuv does it: the process can be opened and has not exited, or it
/// belongs to someone else.
#[cfg(windows)]
fn alive(pid: i64) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetExitCodeProcess(process: *mut c_void, code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: i32 = 5;
    let Ok(pid) = u32::try_from(pid) else {
        return false;
    };
    // SAFETY: the handle is checked for null, read once and closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED);
        }
        let mut code = 0;
        let read = GetExitCodeProcess(process, &mut code) != 0;
        CloseHandle(process);
        !read || code == STILL_ACTIVE
    }
}

/// `new URL(path, base)` for the absolute paths of the service routes.
fn url_of(base: &str, path: &str) -> String {
    format!("{}{path}", base.trim_end_matches('/'))
}

fn contact(instance: &Instance, stop: bool) -> bool {
    let Some(url) = &instance.url else {
        return false;
    };
    let authorization = format!("Bearer {}", instance.token);
    let response = fetch(
        &url_of(
            url,
            if stop {
                "/api/service/stop"
            } else {
                "/api/service"
            },
        ),
        if stop { "POST" } else { "GET" },
        &[
            ("Authorization", authorization.as_str()),
            ("Content-Type", "application/json"),
        ],
        stop.then_some("{}"),
        Duration::from_millis(1500),
    );
    let Ok(response) = response else {
        return false;
    };
    let Some(body) = response.json() else {
        return false;
    };
    response.ok()
        && body.get("instanceId") == Some(&Value::from(instance.instance_id.clone()))
        && body.get("root") == instance.data.get("root")
}

fn status(ctx: &Ctx) -> CliResult<JsonMap> {
    let p = paths(ctx)?;
    let context = read_context(&p.context, &p.root)?;
    let instance = read_instance(&p.instance, &p.root)?;
    let state = match &instance {
        None => "stopped",
        Some(instance) if instance.state == "stopped" => "stopped",
        Some(instance) if contact(instance, false) => "running",
        Some(instance) if !alive(instance.pid) => "interrupted",
        Some(instance) if instance.state == "starting" => "starting",
        Some(_) => "unavailable",
    };
    let watch = read_watch_state(&p.root)?;
    let mut result = JsonMap::new();
    result.insert("state".into(), Value::from(state));
    result.insert("root".into(), Value::from(p.root.clone()));
    result.insert(
        "guide".into(),
        context
            .as_ref()
            .map_or(Value::Null, |c| Value::from(c.guide.clone())),
    );
    result.insert(
        "backend".into(),
        Value::from(
            context
                .as_ref()
                .map_or("none".to_string(), |c| c.backend.clone()),
        ),
    );
    result.insert(
        "instanceId".into(),
        instance
            .as_ref()
            .map_or(Value::Null, |i| Value::from(i.instance_id.clone())),
    );
    result.insert(
        "pid".into(),
        instance.as_ref().map_or(Value::Null, |i| {
            i.data.get("pid").cloned().unwrap_or(Value::Null)
        }),
    );
    result.insert(
        "url".into(),
        instance.as_ref().map_or(Value::Null, |i| {
            i.url.clone().map_or(Value::Null, Value::from)
        }),
    );
    result.insert(
        "ownershipLock".into(),
        Value::Bool(std::fs::metadata(format!("{}.lock", p.instance)).is_ok()),
    );
    result.insert(
        "watch".into(),
        watch.map_or(Value::Null, |watch| {
            serde_json::to_value(watch).unwrap_or(Value::Null)
        }),
    );
    if state == "interrupted" {
        result.insert("recovery".into(), Value::from("Owner exited unexpectedly; inspect artifacts, then use xpl service start --recover. Writer locks require explicit inspection/removal."));
    }
    if state == "unavailable" {
        result.insert("recovery".into(), Value::from("Owner PID is alive but its identity cannot be verified; no signal or automatic recovery is allowed."));
    }
    Ok(result)
}

fn report(ctx: &Ctx, result: JsonMap) {
    if ctx.json {
        ctx.emit(Value::Object(result));
        return;
    }
    let field = |key: &str| result.get(key).filter(|v| !v.is_null());
    let or = |key: &str, none: &str| field(key).map_or(none.to_string(), |v| js_string(Some(v)));
    let backend = js_string(result.get("backend"));
    ctx.out(&format!(
        "service {}: {}\nrepository: {}\nguide: {}\nbackend: {backend} ({})\naddress: {}\npid: {}",
        js_string(result.get("state")),
        or("instanceId", "no instance"),
        js_string(result.get("root")),
        or("guide", "none"),
        if backend == "claude" {
            "runner configured"
        } else {
            "jobs unavailable"
        },
        or("url", "none"),
        or("pid", "none"),
    ));
    if let Some(recovery) = field("recovery").filter(|v| xpl_core::util::js_truthy(Some(v))) {
        ctx.out(&js_string(Some(recovery)));
    }
    if let Some(watch) = field("watch") {
        let error = watch
            .get("error")
            .filter(|e| xpl_core::util::js_truthy(Some(e)))
            .map_or(String::new(), |e| format!(" ({})", js_string(Some(e))));
        let commit = watch
            .get("index")
            .and_then(|index| index.get("commit"))
            .filter(|c| !c.is_null())
            .map_or("none".to_string(), |c| js_string(Some(c)));
        ctx.out(&format!(
            "watch {}: {}; index {commit}{error}",
            js_string(watch.get("state")),
            if xpl_core::util::js_truthy(watch.get("stale")) {
                "out of date"
            } else {
                "checked snapshot"
            },
        ));
    }
    if result.get("ownershipLock") == Some(&Value::Bool(true)) {
        ctx.out("Ownership transaction lock remains; inspect its writer before removing it.");
    }
}

#[cfg(unix)]
const F_SETFD: i32 = 2;
#[cfg(unix)]
const FD_CLOEXEC: i32 = 1;

fn background(ctx: &Ctx, argv: &[String], p: &Paths) -> CliResult<()> {
    let exe = std::env::current_exe().map_err(|_| {
        CliError::new(
            "background service requires installed CLI assets; run npm run build in the xpl source repository",
        )
    })?;
    let log_path = join(&[&p.dir, "service.log"]);
    if std::fs::metadata(&log_path).is_ok() {
        local_path(&ctx.root, &log_path)?;
    }
    let mut log = std::fs::OpenOptions::new();
    log.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut log, 0o600);
    let log = log
        .open(&log_path)
        .map_err(|error| crate::fsutil::fs_error(&error, "open", &log_path))?;
    let mut command = Command::new(exe);
    command
        .args(argv)
        .arg("--json")
        .current_dir(&ctx.root)
        .env_clear()
        .envs(&ctx.env)
        .stdin(Stdio::null())
        .stdout(
            log.try_clone()
                .map_err(|error| CliError::other(error.to_string()))?,
        )
        .stderr(log);
    #[cfg(unix)]
    let (channel, child_channel) =
        UnixStream::pair().map_err(|error| CliError::other(error.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let child_fd = child_channel.as_raw_fd();
        command
            .env("NODE_CHANNEL_FD", "3")
            .env("NODE_CHANNEL_SERIALIZATION_MODE", "json");
        // SAFETY: between fork and exec only async-signal-safe calls (setsid, dup2, fcntl) run.
        unsafe {
            command.pre_exec(move || {
                setsid();
                if child_fd == 3 {
                    fcntl(3, F_SETFD, 0);
                } else if dup2(child_fd, 3) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    // Node's `detached: true` on Windows is a new process group. A hidden console in place of none keeps
    // the git and Claude processes the service starts from opening console windows.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| CliError::other(crate::fsutil::fs_error(&error, "spawn", "").message))?;
    #[cfg(unix)]
    drop(child_channel);
    #[cfg(unix)]
    let (sender, events) = std::sync::mpsc::channel::<Option<String>>();
    #[cfg(unix)]
    {
        let mut reader = channel
            .try_clone()
            .map_err(|error| CliError::other(error.to_string()))?;
        std::thread::spawn(move || {
            let mut line = String::new();
            let mut buffer = [0u8; 256];
            while let Ok(n) = reader.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                line.push_str(&String::from_utf8_lossy(&buffer[..n]));
                if let Some(at) = line.find('\n') {
                    let _ = sender.send(Some(line[..at].to_string()));
                    return;
                }
            }
            let _ = sender.send(None);
        });
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    let result = loop {
        if let Ok(Some(status)) = child.try_wait() {
            let code = status
                .code()
                .map_or("null".to_string(), |code| code.to_string());
            break Err(CliError::new(format!(
                "service failed to start (exit {code}); inspect {log_path}"
            )));
        }
        #[cfg(unix)]
        let reply = events.try_recv().ok().flatten().map(|message| {
            serde_json::from_str::<Value>(&message)
                .ok()
                .is_some_and(|m| m.get("type") == Some(&Value::from("xpl-service-ready")))
        });
        #[cfg(windows)]
        let reply = read_instance(&p.instance, &p.root)
            .ok()
            .flatten()
            .filter(|i| i.pid == i64::from(child.id()) && i.state == "running")
            .map(|_| true);
        if let Some(ready) = reply {
            break if ready {
                Ok(())
            } else {
                Err(CliError::new(format!(
                    "unexpected startup reply; inspect {log_path}"
                )))
            };
        }
        if Instant::now() >= deadline {
            break Err(CliError::new(format!(
                "service startup not confirmed; inspect {log_path} and xpl service status before retrying"
            )));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // `child.disconnect(); child.unref()`
    #[cfg(unix)]
    drop(channel);
    result
}

/// `process.send({ type: "xpl-service-ready" })` when a parent opened an IPC channel (`--background`).
#[cfg(unix)]
fn send_ready(channel: Option<i32>) {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    let Some(fd) = channel else {
        return;
    };
    // SAFETY: the fd was named by NODE_CHANNEL_FD and is owned by nobody else in this process.
    let mut stream = unsafe { UnixStream::from_raw_fd(fd) };
    let _ = stream.write_all(b"{\"type\":\"xpl-service-ready\"}\n");
}

/// Windows: the parent reads the instance record instead.
#[cfg(windows)]
fn send_ready(_channel: Option<i32>) {}

/// 32 random bytes in hex (`randomBytes(32).toString("hex")`).
fn random_token() -> CliResult<String> {
    let mut bytes = [0u8; 32];
    // getrandom is in the build already (ring uses it); std has no API for the system's random source
    getrandom::getrandom(&mut bytes).map_err(|error| CliError::other(error.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let mut ctx = ctx.clone();
    // Node takes its IPC channel out of `process.env` at startup; a child of this service never sees it.
    let channel = ctx
        .env
        .shift_remove("NODE_CHANNEL_FD")
        .and_then(|fd| fd.parse::<i32>().ok());
    ctx.env.shift_remove("NODE_CHANNEL_SERIALIZATION_MODE");
    #[cfg(unix)]
    if let Some(fd) = channel {
        // SAFETY: only sets close-on-exec on the channel, so Claude never inherits it.
        unsafe {
            fcntl(fd, F_SETFD, FD_CLOEXEC);
        }
    }
    let action = args.positional(0).unwrap_or_default().to_string();
    if !["start", "pause", "resume", "stop", "status"].contains(&action.as_str()) {
        return Err(CliError::usage(
            "service action must be start, pause, resume, stop or status",
        ));
    }
    let given = |name: &str| args.str(name).is_some_and(|value| !value.is_empty());
    if action != "start"
        && (args.positional(1).is_some_and(|guide| !guide.is_empty())
            || args.flag("background")
            || args.flag("recover")
            || given("port")
            || given("backend")
            || given("skill-dir")
            || given("job-timeout")
            || ctx
                .index_option
                .as_deref()
                .is_some_and(|index| !index.is_empty()))
    {
        return Err(CliError::usage(
            "guide, --background, --recover, --port, --backend, --skill-dir, --job-timeout and --index apply only to service start",
        ));
    }
    let watch = args.flag("watch");
    if (watch || given("precise") || given("scip")) && action != "start" {
        return Err(CliError::usage(
            "--watch, --precise and --scip apply only to service start",
        ));
    }
    if !watch && (given("precise") || given("scip")) {
        return Err(CliError::usage("--precise and --scip require --watch"));
    }
    if watch
        && ctx
            .index_option
            .as_deref()
            .is_some_and(|index| !index.is_empty())
    {
        return Err(CliError::usage(
            "--watch cannot be combined with a pinned --index",
        ));
    }
    let precise = args
        .choice("precise", &["off", "auto", "require"])?
        .unwrap_or(if given("scip") { "auto" } else { "off" });
    if given("scip") && precise == "off" {
        return Err(CliError::usage("--scip requires --precise auto or require"));
    }
    let scip = args
        .str("scip")
        .filter(|scip| !scip.is_empty())
        .map(|scip| resolve(&ctx.cwd, scip));
    let p = paths(&ctx)?;
    ctx.root = p.root.clone();
    if action == "status" {
        report(&ctx, status(&ctx)?);
        return Ok(0);
    }
    if action == "pause" || action == "resume" {
        let instance = read_instance(&p.instance, &p.root)?;
        let Some(instance) = instance.filter(|instance| contact(instance, false)) else {
            return Err(CliError::new(
                "cannot tell which process owns the service; run `xpl service status`",
            ));
        };
        let authorization = format!("Bearer {}", instance.token);
        let response = fetch(
            &url_of(instance.url.as_deref().unwrap_or_default(), "/api/watch"),
            "POST",
            &[
                ("Authorization", authorization.as_str()),
                ("Content-Type", "application/json"),
            ],
            Some(&xpl_core::util::json_stringify(
                &json!({ "action": action }),
            )),
            Duration::from_millis(120_000),
        )
        .map_err(|_| CliError::other("fetch failed"))?;
        if !response.ok() {
            let body = response
                .json()
                .ok_or_else(|| CliError::other("Unexpected end of JSON input"))?;
            return Err(CliError::new(js_string(body.get("error"))));
        }
        report(&ctx, status(&ctx)?);
        return Ok(0);
    }
    if action == "stop" {
        let instance = read_instance(&p.instance, &p.root)?;
        let Some(instance) = instance.filter(|instance| instance.state != "stopped") else {
            retire_watch_state(&p.root)?;
            report(&ctx, status(&ctx)?);
            return Ok(0);
        };
        if !contact(&instance, false) {
            return Err(CliError::new(
                "cannot tell which process owns the service; run `xpl service status`. xpl stopped no process.",
            ));
        }
        if !contact(&instance, true) {
            return Err(CliError::new(
                "service stop was not confirmed; inspect xpl service status",
            ));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while read_instance(&p.instance, &p.root)?.map(|i| i.state) != Some("stopped".to_string()) {
            if Instant::now() >= deadline {
                return Err(CliError::new(
                    "service is still stopping; inspect xpl service status before restarting",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        report(&ctx, status(&ctx)?);
        return Ok(0);
    }
    let saved = read_context(&p.context, &p.root)?;
    let guide = match args.positional(1) {
        Some(guide) => Some(guide.to_string()),
        None => saved.as_ref().map(|saved| join(&[&p.root, &saved.guide])),
    };
    let Some(guide) = guide else {
        return Err(CliError::usage(
            "the first service start needs a guide; use xpl service start <explainer>",
        ));
    };
    let mut loaded = load_explainer(&ctx, &guide)?;
    loaded.abs = local_path(&p.root, &loaded.abs)?;
    let index = if ctx
        .index_option
        .as_deref()
        .is_some_and(|index| !index.is_empty())
    {
        let chosen = choose_index_file(
            &ctx,
            &WorkingTree::new(&p.root),
            ChooseOptions {
                explainer: None,
                skip_explainer_index: false,
            },
        )?;
        Some(local_path(&p.root, &chosen)?)
    } else if watch {
        None
    } else {
        saved.as_ref().and_then(|saved| saved.index.clone())
    };
    if let Some(index) = &index {
        local_path(&p.root, index)?;
    }
    ctx.index_option = index.clone();
    let port = args
        .int_bounds("port", None, Some(65535))?
        .or(saved.as_ref().map(|saved| saved.port));
    let skill_dir = match args.str("skill-dir").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(resolve(&ctx.cwd, dir)),
        None => saved.as_ref().and_then(|saved| saved.skill_dir.clone()),
    };
    let job_timeout = args
        .int_bounds("job-timeout", None, Some(3600))?
        .or(saved.as_ref().and_then(|saved| saved.job_timeout))
        .unwrap_or(300);
    if job_timeout < 1 {
        return Err(CliError::usage("--job-timeout must be at least 1 second"));
    }
    let backend = match args.choice("backend", &["none", "claude"])? {
        Some(backend) => backend.to_string(),
        None => saved
            .as_ref()
            .map_or("none".to_string(), |saved| saved.backend.clone()),
    };
    read_viewer_html(&ctx.env)?;
    drop(open_workspace(
        &ctx,
        OpenOptions {
            explainer: Some(&loaded),
            ..OpenOptions::default()
        },
    )?);
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&p.dir)
            .map_err(|error| crate::fsutil::fs_error(&error, "mkdir", &p.dir))?;
        local_path(&p.root, &p.dir)?;
        #[cfg(unix)]
        std::fs::set_permissions(
            &p.dir,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
        )
        .map_err(|error| crate::fsutil::fs_error(&error, "chmod", &p.dir))?;
    }
    if args.flag("background") {
        let mut argv: Vec<String> = vec![
            "service".into(),
            "start".into(),
            loaded.abs.clone(),
            "--root".into(),
            p.root.clone(),
            "--backend".into(),
            backend.clone(),
        ];
        if let Some(port) = port {
            argv.extend(["--port".into(), port.to_string()]);
        }
        if let Some(index) = &index {
            argv.extend(["--index".into(), index.clone()]);
        }
        if let Some(dir) = &skill_dir {
            argv.extend(["--skill-dir".into(), dir.clone()]);
        }
        argv.extend(["--job-timeout".into(), job_timeout.to_string()]);
        if args.flag("recover") {
            argv.push("--recover".into());
        }
        if watch {
            argv.extend(["--watch".into(), "--precise".into(), precise.to_string()]);
        }
        if let Some(scip) = &scip {
            argv.extend(["--scip".into(), scip.clone()]);
        }
        background(&ctx, &argv, &p)?;
        report(&ctx, status(&ctx)?);
        return Ok(0);
    }
    let instance_id = random_uuid();
    let token = random_token()?;
    let mut instance = json!({
        "schema": "xpl-service-instance@1",
        "root": p.root,
        "instanceId": instance_id,
        "pid": std::process::id(),
        "token": token,
        "state": "starting",
        "url": null,
        "startedAt": iso_now(),
    });
    with_repository_lock(&p.root, &p.instance, || {
        if let Some(previous) = read_instance(&p.instance, &p.root)? {
            if previous.state != "stopped" {
                if contact(&previous, false) {
                    return Err(CliError::new(format!(
                        "service already running at {}; use xpl service status or stop before changing context",
                        previous.url.as_deref().unwrap_or("null")
                    )));
                }
                if alive(previous.pid) {
                    return Err(CliError::new(
                        "service owner PID is alive but unavailable or starting; inspect status. Refusing to replace ownership.",
                    ));
                }
                if !args.flag("recover") {
                    return Err(CliError::new(
                        "service was interrupted; inspect artifacts, then start with --recover",
                    ));
                }
                atomic_write(
                    &join(&[
                        &p.dir,
                        &format!("interrupted-{}.json", previous.instance_id),
                    ]),
                    &json_file(&Value::Object(previous.data.clone())),
                )?;
            }
        }
        retire_watch_state(&p.root)?;
        atomic_write(&p.instance, &json_file(&instance))?;
        Ok(())
    })?;
    let abort = AbortController::new();
    let signals = ctx.io.watch_signals();
    let stopped = AbortSignal::any([signals.signal(), abort.signal.clone()]);
    let watching = watch.then(|| {
        let abort = abort.clone();
        Arc::new(watch_control(
            &ctx,
            WatchControlOptions {
                instance_id: instance_id.clone(),
                precise: PreciseMode::parse(precise).unwrap_or(PreciseMode::Off),
                scip: scip.clone(),
            },
            abort.signal.clone(),
            move || abort.abort(),
        ))
    });
    let mut server: Option<ViewServer> = None;
    let mut jobs = None;
    let result = (|| -> CliResult<()> {
        let options = RunnerOptions {
            skill_dir: skill_dir.clone(),
            timeout_ms: Some(job_timeout as u64 * 1000),
        };
        let opened = open_jobs(
            &ctx,
            &instance_id,
            (backend == "claude").then(|| claude_runner(&ctx, options.clone())),
            (backend == "claude").then(|| claude_answer_runner(&ctx, options.clone())),
        )?;
        jobs = Some(opened.clone());
        let stop = {
            let abort = abort.clone();
            Arc::new(move || abort.abort())
        };
        let listening = listen(
            &ctx,
            &loaded.abs,
            "127.0.0.1",
            port,
            Some(ServiceControl {
                token: token.clone(),
                instance_id: instance_id.clone(),
                root: p.root.clone(),
                backend: backend.clone(),
                jobs: Some(opened),
                watch: watching.clone(),
                stop,
            }),
            None,
        )?;
        instance["state"] = Value::from("running");
        instance["url"] = Value::from(listening.url.clone());
        let mut context = json!({
            "schema": "xpl-service-context@1",
            "root": p.root,
            "guide": to_posix(&relative(&p.root, &loaded.abs)),
            "backend": backend,
            "port": listening.port,
            "index": index,
        });
        if let Some(dir) = &skill_dir {
            context["skillDir"] = Value::from(dir.clone());
        }
        context["jobTimeout"] = Value::from(job_timeout);
        let on_server = ctx.io.on_server.clone();
        server = Some(listening);
        with_repository_lock(&p.root, &p.instance, || {
            atomic_write(&p.context, &json_file(&context))?;
            atomic_write(&p.instance, &json_file(&instance))?;
            Ok(())
        })?;
        report(&ctx, status(&ctx)?);
        if let (Some(on_server), Some(server)) = (on_server, &server) {
            on_server(server);
        }
        if let Some(watching) = &watching {
            watching.change(WatchAction::Resume)?;
        }
        send_ready(channel);
        until_stopped(&stopped);
        Ok(())
    })();
    // finally
    abort.abort();
    if let Some(watching) = &watching {
        watching.close();
    }
    if let Some(server) = &server {
        server.close();
    }
    if let Some(jobs) = &jobs {
        jobs.close()?;
    }
    with_repository_lock(&p.root, &p.instance, || {
        if read_instance(&p.instance, &p.root)?.map(|i| i.instance_id) == Some(instance_id.clone())
        {
            retire_watch_state(&p.root)?;
            instance["state"] = Value::from("stopped");
            atomic_write(&p.instance, &json_file(&instance))?;
        }
        Ok(())
    })?;
    drop(signals);
    result?;
    Ok(0)
}
