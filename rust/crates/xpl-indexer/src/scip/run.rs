//! Port of `packages/indexer/src/scip/run.ts`.
//!
//! Running the SCIP indexers (ARCHITECTURE.md §3, "Precise resolution").
//!
//!   TypeScript/JavaScript  npx --yes @sourcegraph/scip-typescript@0.4.0 index --output <tmp>/x.scip <projects>
//!   Python                 npx --yes @sourcegraph/scip-python@0.6.6 index --project-name <n> --output ...
//!   Go                     go run github.com/scip-code/scip-go/cmd/scip-go@v0.2.7 index --output ...  (per go.mod)
//!
//! Every tool runs with a timeout (default 10 minutes), writes its index to a temp directory that is removed
//! afterwards, and has its output captured: failures become an error carrying the tail of the output, and
//! warning lines of successful runs are handed to the caller.
//!
//! Gotchas found while building this (all verified against the pinned versions):
//!
//!  - scip-go 0.2.x moved to `github.com/scip-code/scip-go` (the old `github.com/sourcegraph/scip-go` path stops
//!    at v0.1.26), its CLI is `scip-go index [flags]`, and it needs Go >= 1.25 (an older `go` downloads the
//!    toolchain on first use, which needs network access).
//!  - scip-python crashes without a project version when the directory is not a git repository: we always pass
//!    `--project-version`. `--environment` with an empty package list skips its `pip` introspection.
//!  - scip-typescript `--infer-tsconfig` writes a `tsconfig.json` into the repository and leaves it there, and
//!    indexes only `.ts` files as soon as one exists. We never use it: files that no tsconfig covers get a
//!    synthetic tsconfig in the temp directory (a project can be given as a tsconfig file path).
//!  - Tools print their fatal errors to stdout as well as stderr, so both are captured; scip-python exits 1 but
//!    still leaves a (metadata-only) index behind when it crashes.
//!  - `GOFLAGS=-mod=mod` lets scip-go load modules whose go.sum is incomplete but may rewrite go.mod/go.sum:
//!    Go runs in a private source copy, so its module writes never reach the working tree. The go command rejects `-mod=mod` in workspace mode and it would
//!    bypass a vendor directory (which loads without network access), so a repository with a go.work, and a
//!    module with a vendor directory, are indexed without it.
//!  - A tsconfig that cannot be loaded (`extends` a package that is not installed in a fresh checkout) makes
//!    scip-typescript exit 1 with no index: the files are then indexed with the synthetic default config.
//!  - scip-python resolves `import flask` to `src/flask` only when `src` is on `PYTHONPATH` (pyright reads the
//!    interpreter's sys.path), so the package roots of the repository are put there.
//!
//! Rust: the commands, their arguments, working directories, environments and timeouts are the ones of the
//! TypeScript, so the port inherits its weakness too: `npx` runs with the indexed repository as its working
//! directory (docs/review-2026-12-03.md, finding I1). An error is a `RunError`: a `ScipRunError`, or
//! `Other` for everything else the TypeScript throws (an abort, a file-system error). Timeouts are `f64`
//! milliseconds because the TypeScript takes any number (`XPL_SCIP_TIMEOUT_MS=0.5`).

use std::fs;
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::json;
use xpl_core::util::{
    cmp, js_number_to_string, js_slice, js_trim, json_quote, json_stringify, utf16_len,
};
use xpl_core::{Error, FileLanguage, IndexedFile};

use crate::abort::{throw_if_aborted, AbortSignal, ABORT_MESSAGE};
use crate::files::{node_fs_error, read_utf8};

use super::map::{document_path, ScipSource};
use super::node::{
    cp, js_number, json_parse_string, mkdtemp, path, rm_recursive, timer_delay, tmpdir,
};
use super::proto::{decode_index, ScipIndex};
use crate::providers::ColumnEncoding;

pub const SCIP_TYPESCRIPT_VERSION: &str = "0.4.0";
pub const SCIP_PYTHON_VERSION: &str = "0.6.6";
pub const SCIP_GO_PACKAGE: &str = "github.com/scip-code/scip-go/cmd/scip-go";
pub const SCIP_GO_VERSION: &str = "v0.2.7";

/// Default per-tool timeout: 10 minutes. `XPL_SCIP_TIMEOUT_MS` overrides it.
pub const DEFAULT_TIMEOUT_MS: f64 = 10.0 * 60.0 * 1000.0;

/// Most output kept per stream of a child process (the tail; progress bars can be chatty).
const MAX_CAPTURE: usize = 256 * 1024;
/// Lines of output quoted in an error message.
const ERROR_TAIL_LINES: usize = 12;
/// Warning lines reported per tool run.
const MAX_WARNINGS: usize = 5;

// ─── Processes ────────────────────────────────────────────────────────────────────────────────────

/// `NodeJS.ProcessEnv`: the variables of an environment, in order.
pub type Env = IndexMap<String, String>;

/// `process.env`. A name or value that is not UTF-8 loses the bytes that are not, as in Node.
pub fn process_env() -> Env {
    std::env::vars_os()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

#[derive(Clone, Copy)]
pub struct CommandOptions<'a> {
    pub signal: Option<&'a AbortSignal>,
    pub cwd: &'a str,
    pub env: &'a Env,
    pub timeout_ms: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandResult {
    /// Exit code; `None` when the process was killed by a signal.
    pub code: Option<i64>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// How commands are run; tests inject fakes. Fails only when the process cannot be started (or on an abort).
pub type CommandRunner =
    Arc<dyn Fn(&str, &[String], &CommandOptions<'_>) -> Result<CommandResult, Error> + Send + Sync>;

/// Grace period between SIGTERM and SIGKILL when a tool times out.
const KILL_GRACE_MS: u64 = 3000;

/// How often `run_command` looks at the abort signal, the timers and the child (Rust only: Node is told).
const POLL: Duration = Duration::from_millis(5);

#[cfg(unix)]
mod os {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    pub const SIGKILL: i32 = 9;
    pub const SIGTERM: i32 = 15;
    const ESRCH: i32 = 3;

    extern "C" {
        // std has no API for process groups of other processes, nor for sessions.
        fn kill(pid: i32, signal: i32) -> i32;
        fn setsid() -> i32;
    }

    /// Node's `detached: true`: the child leads a new session and process group.
    pub fn detach(command: &mut Command) {
        // SAFETY: `setsid` is async-signal-safe, which is all a `pre_exec` hook may call.
        unsafe {
            command.pre_exec(|| {
                setsid();
                Ok(())
            });
        }
    }

    pub fn kill_tree(child: &mut Child, signal: i32) {
        // A negative pid signals the whole process group (npx -> node -> the tool).
        // SAFETY: `kill` only sends a signal; a failure (already gone) is ignored, as in TypeScript.
        unsafe {
            kill(-(child.id() as i32), signal);
        }
    }

    /// `process.kill(-pid, 0)` failed with `ESRCH`: nothing is left of the group.
    pub fn group_gone(child: &Child) -> bool {
        // SAFETY: signal 0 sends nothing; it only asks whether the group exists.
        let result = unsafe { kill(-(child.id() as i32), 0) };
        result != 0 && std::io::Error::last_os_error().raw_os_error() == Some(ESRCH)
    }
}

#[cfg(not(unix))]
mod os {
    use std::process::{Child, Command};

    pub const SIGKILL: i32 = 9;
    pub const SIGTERM: i32 = 15;

    pub fn detach(_command: &mut Command) {}

    pub fn kill_tree(child: &mut Child, _signal: i32) {
        let _ = child.kill();
    }

    pub fn group_gone(_child: &Child) -> bool {
        true
    }
}

/// The code Node puts in `spawn <command> <CODE>`.
fn spawn_error_code(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => return "ENOENT".to_string(),
        io::ErrorKind::PermissionDenied => return "EACCES".to_string(),
        _ => {}
    }
    match error.raw_os_error() {
        Some(1) => "EPERM".to_string(),
        Some(7) => "E2BIG".to_string(),
        Some(8) => "ENOEXEC".to_string(),
        Some(11) => "EAGAIN".to_string(),
        Some(12) => "ENOMEM".to_string(),
        Some(20) => "ENOTDIR".to_string(),
        Some(23) => "ENFILE".to_string(),
        Some(24) => "EMFILE".to_string(),
        Some(26) => "ETXTBSY".to_string(),
        Some(36) => "ENAMETOOLONG".to_string(),
        Some(40) => "ELOOP".to_string(),
        _ => error.to_string(),
    }
}

/// The message of the error Node gives for a command that cannot be started. Node names the command only for
/// the five codes it reports through the `error` event; any other code is thrown by `spawn` itself, without it.
fn spawn_error_message(command: &str, error: &io::Error) -> String {
    let code = spawn_error_code(error);
    if matches!(
        code.as_str(),
        "EACCES" | "EAGAIN" | "EMFILE" | "ENFILE" | "ENOENT"
    ) {
        format!("spawn {command} {code}")
    } else {
        format!("spawn {code}")
    }
}

/// Bytes kept of a stream while it is read: enough for `MAX_CAPTURE` UTF-16 units whatever the characters.
const KEPT_BYTES: usize = MAX_CAPTURE * 3 + 8;

/// Read a pipe to its end on a thread of its own, keeping the tail, and say so on `done`.
fn read_tail(
    pipe: Option<impl Read + Send + 'static>,
    done: mpsc::Sender<()>,
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut tail: Vec<u8> = Vec::new();
        if let Some(mut pipe) = pipe {
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(count) => {
                        tail.extend_from_slice(&chunk[..count]);
                        if tail.len() > 2 * KEPT_BYTES {
                            tail.drain(..tail.len() - KEPT_BYTES);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        let _ = done.send(());
        tail
    })
}

/// The text of a captured stream: its last `MAX_CAPTURE` UTF-16 units.
///
/// TypeScript decodes chunk by chunk, so a character cut by a chunk boundary becomes U+FFFD there; here the
/// stream is decoded once.
fn captured(reader: thread::JoinHandle<Vec<u8>>) -> String {
    let bytes = reader.join().unwrap_or_default();
    let text = read_utf8(&bytes);
    let length = utf16_len(&text);
    if length > MAX_CAPTURE {
        js_slice(&text, (length - MAX_CAPTURE) as i64, None).to_string()
    } else {
        text
    }
}

pub fn run_command(
    command: &str,
    args: &[String],
    options: &CommandOptions<'_>,
) -> Result<CommandResult, Error> {
    let aborted = || options.signal.is_some_and(AbortSignal::aborted);
    if aborted() {
        return Err(Error::new(ABORT_MESSAGE));
    }
    let mut spawn = Command::new(command);
    spawn
        .args(args)
        .current_dir(options.cwd)
        .env_clear()
        .envs(options.env.iter())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    os::detach(&mut spawn);
    let mut child = spawn
        .spawn()
        .map_err(|error| Error::new(spawn_error_message(command, &error)))?;
    let (done, finished) = mpsc::channel::<()>();
    let stdout = read_tail(child.stdout.take(), done.clone());
    let stderr = read_tail(child.stderr.take(), done);
    let mut open_pipes = 2;
    let mut timed_out = false;
    let mut kill_timer: Option<Instant> = None;
    let mut closed = false;
    let mut exit_code: Option<i64> = None;
    let mut stopping = false;
    let mut abort_seen = false;
    let mut timer: Option<Instant> = Some(Instant::now() + timer_delay(options.timeout_ms));
    loop {
        // "close": the process has ended and both pipes are at their end
        if !closed && open_pipes == 0 {
            let status = match child.try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => Some(status.code().map(i64::from)),
                Err(_) => Some(None),
            };
            if let Some(code) = status {
                timer = None;
                closed = true;
                exit_code = code;
                // A closed leader can leave descendants alive; keep escalation only while its group exists.
                if kill_timer.is_some() && os::group_gone(&child) {
                    kill_timer = None;
                }
                if kill_timer.is_none() {
                    break;
                }
            }
        }
        let now = Instant::now();
        if kill_timer.is_some_and(|at| now >= at) {
            // The group may outlive its leader and close all pipes. Finish escalation before returning.
            os::kill_tree(&mut child, os::SIGKILL);
            kill_timer = None;
            if closed {
                break;
            }
        }
        let mut stop = false;
        if !closed && !abort_seen && aborted() {
            abort_seen = true;
            timer = None;
            stop = true;
        }
        if timer.is_some_and(|at| now >= at) {
            timer = None;
            timed_out = true;
            stop = true;
        }
        if stop && !stopping {
            stopping = true;
            os::kill_tree(&mut child, os::SIGTERM);
            kill_timer = Some(Instant::now() + Duration::from_millis(KILL_GRACE_MS));
        }
        match finished.recv_timeout(POLL) {
            Ok(()) => open_pipes -= 1,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                open_pipes = 0;
                thread::sleep(POLL);
            }
        }
    }
    let stdout = captured(stdout);
    let stderr = captured(stderr);
    if aborted() {
        return Err(Error::new(ABORT_MESSAGE));
    }
    Ok(CommandResult {
        code: exit_code,
        stdout,
        stderr,
        timed_out,
    })
}

/// `ScipRunError.kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScipRunErrorKind {
    /// The tool ran and failed (another attempt with other inputs may work).
    Exit,
    /// It could not be started or timed out (it would fail again).
    Environment,
    /// It left no usable index.
    Output,
}

/// A tool could not produce an index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScipRunError {
    pub message: String,
    pub kind: ScipRunErrorKind,
}

impl ScipRunError {
    pub fn new(message: impl Into<String>, kind: ScipRunErrorKind) -> ScipRunError {
        ScipRunError {
            message: message.into(),
            kind,
        }
    }

    /// `new ScipRunError(message)`: the kind is `"exit"`.
    pub fn exit(message: impl Into<String>) -> ScipRunError {
        ScipRunError::new(message, ScipRunErrorKind::Exit)
    }
}

/// What a run fails with (Rust only): a `ScipRunError`, or any other error the TypeScript throws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    Scip(ScipRunError),
    Other(Error),
}

impl RunError {
    pub fn message(&self) -> &str {
        match self {
            RunError::Scip(error) => &error.message,
            RunError::Other(error) => &error.message,
        }
    }

    /// `error instanceof ScipRunError && error.kind === "exit"`.
    fn is_exit(&self) -> bool {
        matches!(self, RunError::Scip(error) if error.kind == ScipRunErrorKind::Exit)
    }
}

impl From<ScipRunError> for RunError {
    fn from(error: ScipRunError) -> RunError {
        RunError::Scip(error)
    }
}

impl From<Error> for RunError {
    fn from(error: Error) -> RunError {
        RunError::Other(error)
    }
}

impl From<RunError> for Error {
    fn from(error: RunError) -> Error {
        match error {
            RunError::Scip(error) => Error::new(error.message),
            RunError::Other(error) => error,
        }
    }
}

/// `text.split(/\r?\n|\r/)`.
fn split_output_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                lines.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

/// The last lines of a tool's combined output, for error messages.
pub fn output_tail(stdout: &str, stderr: &str) -> String {
    let combined = format!("{stderr}\n{stdout}");
    let lines: Vec<&str> = split_output_lines(&combined)
        .into_iter()
        .map(js_trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines[lines.len().saturating_sub(ERROR_TAIL_LINES)..].join("\n")
}

/// An error's message on one line: its headline and the first line of the tool output it quotes.
fn summary(message: &str) -> String {
    let mut lines = message.split('\n');
    let first = lines.next().unwrap_or("");
    match lines.next() {
        Some(second) => format!("{first} {second}"),
        None => first.to_string(),
    }
}

/// `/^(?:\(\d\d:\d\d:\d\d\)\s*)?(?:warn(?:ing)?|error|fatal|panic)\b[:\s]/i`
fn is_warning_line(text: &str) -> bool {
    let mut rest = text;
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    // (12:34:56) and white space; the group is optional, so a line that does not have it starts at the word
    if bytes.first() == Some(&b'(')
        && digit(1)
        && digit(2)
        && bytes.get(3) == Some(&b':')
        && digit(4)
        && digit(5)
        && bytes.get(6) == Some(&b':')
        && digit(7)
        && digit(8)
        && bytes.get(9) == Some(&b')')
    {
        rest = text[10..].trim_start_matches(xpl_core::util::is_js_whitespace);
    }
    let lower_starts = |word: &str| {
        rest.len() >= word.len()
            && rest.is_char_boundary(word.len())
            && rest[..word.len()].eq_ignore_ascii_case(word)
    };
    // `warn(?:ing)?` backtracks: `warn:` and `warning:` both match, `warni:` does not
    for word in ["warning", "warn", "error", "fatal", "panic"] {
        if !lower_starts(word) {
            continue;
        }
        // `\b` after a word character holds when no word character follows; then `[:\s]` needs one of those.
        let next = rest[word.len()..].chars().next();
        if next.is_some_and(|c| c == ':' || xpl_core::util::is_js_whitespace(c)) {
            return true;
        }
    }
    false
}

/// Lines that are warnings or errors of a tool run (a few, deduplicated).
pub fn extract_warnings(label: &str, outputs: &[&str]) -> Vec<String> {
    let mut seen: IndexSet<String> = IndexSet::new();
    let mut found: Vec<String> = Vec::new();
    let joined = outputs.join("\n");
    for line in split_output_lines(&joined) {
        let text = js_trim(line);
        if !is_warning_line(text) || seen.contains(text) {
            continue;
        }
        seen.insert(text.to_string());
        found.push(format!(
            "{label}: {}",
            if utf16_len(text) > 300 {
                format!("{}...", js_slice(text, 0, Some(300)))
            } else {
                text.to_string()
            }
        ));
        if found.len() >= MAX_WARNINGS {
            break;
        }
    }
    found
}

// ─── Configuration ────────────────────────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct ScipRunConfig {
    pub signal: Option<AbortSignal>,
    /// Per-tool timeout in milliseconds.
    pub timeout_ms: f64,
    pub run: CommandRunner,
    /// Directory to create temp directories in (default: the OS temp directory).
    pub temp_root: Option<String>,
    /// Base environment of the tools (default: `process.env`).
    pub env: Option<Env>,
}

/// The timeout from `XPL_SCIP_TIMEOUT_MS`, else the 10 minute default.
pub fn default_timeout_ms(env: &Env) -> f64 {
    let raw = env
        .get("XPL_SCIP_TIMEOUT_MS")
        .map_or(f64::NAN, |value| js_number(value));
    if raw.is_finite() && raw > 0.0 {
        raw
    } else {
        DEFAULT_TIMEOUT_MS
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScipRunOutput {
    pub sources: Vec<ScipSource>,
    /// Warning lines the tools printed.
    pub warnings: Vec<String>,
}

/// Environment for `npx`-run tools: quiet, no prompts, room for big repositories.
fn node_tool_env(base: &Env) -> Env {
    let mut env = base.clone();
    env.insert(
        "npm_config_update_notifier".to_string(),
        "false".to_string(),
    );
    env.insert("npm_config_fund".to_string(), "false".to_string());
    env.insert("npm_config_audit".to_string(), "false".to_string());
    env.insert("NO_COLOR".to_string(), "1".to_string());
    let node_options = env.get("NODE_OPTIONS").cloned().unwrap_or_default();
    if !node_options.contains("max-old-space-size") {
        env.insert(
            "NODE_OPTIONS".to_string(),
            js_trim(&format!("{node_options} --max-old-space-size=4096")).to_string(),
        );
    }
    env
}

fn command_name(name: &str) -> &str {
    if cfg!(windows) && name == "npx" {
        "npx.cmd"
    } else {
        name
    }
}

/// `cfg.env ?? process.env`.
fn base_env(cfg: &ScipRunConfig) -> Env {
    cfg.env.clone().unwrap_or_else(process_env)
}

/// Run one tool and fail with a readable message unless it exited 0.
fn run_tool(
    label: &str,
    command: &str,
    args: &[String],
    cwd: &str,
    env: &Env,
    cfg: &ScipRunConfig,
) -> Result<CommandResult, RunError> {
    let signal = cfg.signal.as_ref();
    let attempt = || -> Result<CommandResult, Error> {
        throw_if_aborted(signal)?;
        let result = (cfg.run)(
            command_name(command),
            args,
            &CommandOptions {
                cwd,
                env,
                timeout_ms: cfg.timeout_ms,
                signal,
            },
        )?;
        throw_if_aborted(signal)?;
        Ok(result)
    };
    let result = match attempt() {
        Ok(result) => result,
        Err(error) => {
            throw_if_aborted(signal)?;
            return Err(ScipRunError::new(
                format!(
                    "{label} could not be started (is `{command}` installed and on PATH?): {}",
                    error.message
                ),
                ScipRunErrorKind::Environment,
            )
            .into());
        }
    };
    if result.timed_out {
        // Math.round
        let seconds = (cfg.timeout_ms / 1000.0 + 0.5).floor();
        return Err(ScipRunError::new(
            format!(
                "{label} timed out after {}s (set XPL_SCIP_TIMEOUT_MS to allow more time)",
                js_number_to_string(seconds)
            ),
            ScipRunErrorKind::Environment,
        )
        .into());
    }
    if result.code != Some(0) {
        let tail = output_tail(&result.stdout, &result.stderr);
        return Err(ScipRunError::exit(format!(
            "{label} exited with code {}{}",
            result
                .code
                .map_or_else(|| "?".to_string(), |code| code.to_string()),
            if tail.is_empty() {
                String::new()
            } else {
                format!(":\n{tail}")
            }
        ))
        .into());
    }
    Ok(result)
}

fn read_index(label: &str, path: &str) -> Result<ScipIndex, ScipRunError> {
    let Ok(bytes) = fs::read(path) else {
        return Err(ScipRunError::new(
            format!("{label} did not write an index"),
            ScipRunErrorKind::Output,
        ));
    };
    decode_index(&bytes).map_err(|error| {
        ScipRunError::new(
            format!(
                "{label} wrote an index that cannot be decoded: {}",
                error.message
            ),
            ScipRunErrorKind::Output,
        )
    })
}

fn with_temp_dir<T>(
    cfg: &ScipRunConfig,
    f: impl FnOnce(&str) -> Result<T, RunError>,
) -> Result<T, RunError> {
    let temp_root = match &cfg.temp_root {
        Some(root) => root.clone(),
        None => tmpdir(),
    };
    let dir = mkdtemp(&path::join(&[&temp_root, "xpl-scip-"]))?;
    let result = f(&dir);
    // `finally`: a failure to remove the directory replaces the result
    rm_recursive(&dir)?;
    result
}

/// `writeFile(path, text)`.
fn write_file(path: &str, text: &str) -> Result<(), Error> {
    fs::write(path, text).map_err(|error| Error::new(node_fs_error(&error, "open", path)))
}

// ─── TypeScript / JavaScript ──────────────────────────────────────────────────────────────────────

/// Path segments that never hold a project or module we should index.
const SKIPPED_SEGMENTS: [&str; 3] = ["node_modules", "vendor", "testdata"];

/// Is the path inside `node_modules`, `vendor` or `testdata`? The tools do not index those.
pub fn in_skipped_dir(path: &str) -> bool {
    path.split('/')
        .any(|segment| SKIPPED_SEGMENTS.contains(&segment))
}

fn dir_of(path: &str) -> String {
    let dir = path::dirname(path);
    if dir == "." {
        String::new()
    } else {
        dir
    }
}

/// The TypeScript projects of a repository, as paths relative to the root for scip-typescript: a directory
/// that holds a `tsconfig.json` (the root is ""), or the `jsconfig.json` of a directory that has no tsconfig.
/// Monorepos have several; a root config that only `references` others is handled by the tool itself.
///
/// Rust: takes the paths of the files, which is all the TypeScript reads of them.
pub fn typescript_projects<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut tsconfig_dirs: IndexSet<String> = IndexSet::new();
    let mut jsconfigs: IndexMap<String, &str> = IndexMap::new();
    for path in paths {
        if in_skipped_dir(path) {
            continue;
        }
        let name = path::basename(path);
        if name == "tsconfig.json" {
            tsconfig_dirs.insert(dir_of(path));
        } else if name == "jsconfig.json" {
            jsconfigs.insert(dir_of(path), path);
        }
    }
    let mut projects: Vec<String> = tsconfig_dirs.iter().cloned().collect();
    for (dir, path) in &jsconfigs {
        if !tsconfig_dirs.contains(dir) {
            projects.push(path.to_string());
        }
    }
    projects.sort_by(|a, b| cmp(a, b));
    projects
}

/// Compiler options of the synthetic project for files no tsconfig covers (or repositories without one):
/// permissive module resolution, JavaScript included, no emit.
fn synthetic_compiler_options() -> serde_json::Value {
    json!({
        "allowJs": true,
        "noEmit": true,
        "skipLibCheck": true,
        "target": "es2022",
        "module": "esnext",
        "moduleResolution": "bundler",
        "jsx": "preserve",
        "esModuleInterop": true,
        "resolveJsonModule": true,
        "allowImportingTsExtensions": true,
    })
}

const TYPESCRIPT_LANGUAGES: [FileLanguage; 3] = [
    FileLanguage::Typescript,
    FileLanguage::Tsx,
    FileLanguage::Javascript,
];

/// Run scip-typescript over the projects of `root`. Files of the covered languages that no project includes
/// (all of them when there is no tsconfig at all; scripts, configs and tests outside `include`) get a second
/// pass with a synthetic tsconfig kept in the temp directory, so the repository is never modified and files
/// are not left without references (a resolver replaces the heuristic references of its whole language).
pub fn run_scip_typescript(
    root: &str,
    files: &[IndexedFile],
    cfg: &ScipRunConfig,
) -> Result<ScipRunOutput, RunError> {
    let label = format!("scip-typescript@{SCIP_TYPESCRIPT_VERSION}");
    let projects = typescript_projects(files.iter().map(|f| f.path.as_str()));
    let env = node_tool_env(&base_env(cfg));
    let mut sources: Vec<ScipSource> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    with_temp_dir(cfg, |dir| {
        let invoke = |sources: &mut Vec<ScipSource>,
                      warnings: &mut Vec<String>,
                      name: &str,
                      project_args: &[String]|
         -> Result<(), RunError> {
            let output = path::join(&[dir, &format!("{name}.scip")]);
            let mut args: Vec<String> = vec![
                "--yes".to_string(),
                format!("@sourcegraph/scip-typescript@{SCIP_TYPESCRIPT_VERSION}"),
                "index".to_string(),
                "--cwd".to_string(),
                root.to_string(),
                "--no-progress-bar".to_string(),
                "--output".to_string(),
                output.clone(),
            ];
            args.extend(project_args.iter().cloned());
            let result = run_tool(&label, "npx", &args, root, &env, cfg)?;
            let index = read_index(&label, &output)?;
            sources.push(ScipSource {
                index,
                path_prefix: String::new(),
                default_encoding: ColumnEncoding::Utf16,
                excludes_bom: true,
            });
            warnings.extend(extract_warnings(&label, &[&result.stderr, &result.stdout]));
            Ok(())
        };

        let mut described: IndexSet<String> = IndexSet::new();
        let mut projects_failure: Option<RunError> = None;
        if !projects.is_empty() {
            let project_args: Vec<String> = projects
                .iter()
                .map(|project| {
                    if project.is_empty() {
                        root.to_string()
                    } else {
                        path::join(&[root, project])
                    }
                })
                .collect();
            match invoke(&mut sources, &mut warnings, "projects", &project_args) {
                Ok(()) => {
                    for doc in &sources[0].index.documents {
                        if let Some(path) = document_path("", &doc.relative_path) {
                            described.insert(path);
                        }
                    }
                }
                Err(error) => {
                    // A tsconfig that cannot be loaded (its `extends` package is not installed in a fresh checkout) fails
                    // the whole run: index the files with default compiler options instead.
                    if !error.is_exit() {
                        return Err(error);
                    }
                    warnings.push(format!(
                        "{label}: the tsconfig projects could not be indexed ({}); indexing every file with default compiler options instead",
                        summary(error.message())
                    ));
                    projects_failure = Some(error);
                }
            }
        }

        let leftover: Vec<&str> = files
            .iter()
            .filter(|f| {
                TYPESCRIPT_LANGUAGES.contains(&f.language)
                    && !described.contains(&f.path)
                    && !in_skipped_dir(&f.path)
            })
            .map(|f| f.path.as_str())
            .collect();
        if !leftover.is_empty() {
            let config = path::join(&[dir, "tsconfig.leftover.json"]);
            let files: Vec<String> = leftover
                .iter()
                .map(|path| path::join(&[root, path]))
                .collect();
            write_file(
                &config,
                &json_stringify(&json!({
                    "compilerOptions": synthetic_compiler_options(),
                    "files": files,
                })),
            )?;
            if let Err(error) = invoke(&mut sources, &mut warnings, "leftover", &[config]) {
                if sources.is_empty() {
                    let Some(projects_failure) = &projects_failure else {
                        return Err(error);
                    };
                    return Err(ScipRunError::exit(format!(
                        "{}; and with default compiler options: {}",
                        summary(projects_failure.message()),
                        summary(error.message())
                    ))
                    .into());
                }
                warnings.push(format!(
                    "{label} could not index the {} file(s) outside the tsconfig projects: {}",
                    leftover.len(),
                    summary(error.message())
                ));
            }
        }
        if sources.is_empty() {
            return Err(projects_failure.unwrap_or_else(|| {
                ScipRunError::new(
                    format!("{label} found no TypeScript or JavaScript files to index"),
                    ScipRunErrorKind::Output,
                )
                .into()
            }));
        }
        Ok(())
    })?;
    Ok(ScipRunOutput { sources, warnings })
}

// ─── Python ───────────────────────────────────────────────────────────────────────────────────────

/// JavaScript's `\s`, as the inside of a character class.
pub(crate) const JS_SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
/// JavaScript's line terminators, as the inside of a character class: what `.` does not match, and where `^`
/// and `$` match with the `m` flag.
const JS_LINE_END: &str = r"\n\r\x{2028}\x{2029}";

/// A pattern for `fancy_regex` from one written with `\s`, `.`, `^` and `$` as placeholders (`<s>`, `<.>`,
/// `<^>`, `<$>`), with the meaning JavaScript gives them under the `m` flag.
fn js_multiline(pattern: &str) -> fancy_regex::Regex {
    let pattern = pattern
        .replace("<s>", &format!("[{JS_SPACE}]"))
        .replace("<.>", &format!("[^{JS_LINE_END}]"))
        .replace("<^>", &format!("(?<![^{JS_LINE_END}])"))
        .replace("<$>", &format!("(?![^{JS_LINE_END}])"));
    fancy_regex::RegexBuilder::new(&pattern)
        .backtrack_limit(usize::MAX)
        .build()
        .unwrap_or_else(|_| fancy_regex::Regex::new("$^").unwrap_or_else(|_| unreachable!()))
}

/// `new RegExp("^\\[project\\]\\s*$", "m")`
static PROJECT_SECTION: LazyLock<fancy_regex::Regex> =
    LazyLock::new(|| js_multiline(r"<^>\[project\]<s>*<$>"));
/// `new RegExp("^\\[metadata\\]\\s*$", "m")`
static METADATA_SECTION: LazyLock<fancy_regex::Regex> =
    LazyLock::new(|| js_multiline(r"<^>\[metadata\]<s>*<$>"));
/// `/^\[/m`
static NEXT_SECTION: LazyLock<fancy_regex::Regex> = LazyLock::new(|| js_multiline(r"<^>\["));
/// `/^\s*name\s*[=:]\s*["']?([^"'\r\n#]+?)["']?\s*(?:#.*)?$/m`
static NAME_LINE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    js_multiline(r#"<^><s>*name<s>*[=:]<s>*["']?([^"'\r\n#]+?)["']?<s>*(?:#<.>*)?<$>"#)
});

/// Package name for `--project-name`: pyproject.toml `[project] name`, setup.cfg `[metadata] name`, else the directory name.
pub fn python_project_name(root: &str, read_text: &dyn Fn(&str) -> Option<String>) -> String {
    let from_section = |text: Option<String>, section: &fancy_regex::Regex| -> Option<String> {
        let text = text?;
        let start = section.find(&text).ok()??;
        let rest = &text[start.end()..];
        let body = match NEXT_SECTION.find(rest).ok().flatten() {
            Some(end) => &rest[..end.start()],
            None => rest,
        };
        let name = NAME_LINE.captures(body).ok()??.get(1)?;
        Some(name.as_str().to_string())
    };
    let name = from_section(read_text("pyproject.toml"), &PROJECT_SECTION)
        .or_else(|| from_section(read_text("setup.cfg"), &METADATA_SECTION))
        .unwrap_or_else(|| path::basename(root).to_string());
    // .replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "")
    let mut cleaned = String::new();
    let mut in_run = false;
    for c in js_trim(&name).chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            cleaned.push(c);
            in_run = false;
        } else if !in_run {
            cleaned.push('-');
            in_run = true;
        }
    }
    let cleaned = cleaned.trim_matches('-');
    if cleaned.is_empty() {
        "project".to_string()
    } else {
        cleaned.to_string()
    }
}

/// Most source roots handed to scip-python (a repository of hundreds of packages should not build a huge PYTHONPATH).
const MAX_SOURCE_ROOTS: usize = 64;

/// Directories (relative to the root) that hold top-level Python packages but are not the root itself:
/// `src` of a `src/` layout, `examples/tutorial` of a nested project. `import flask` in `tests/` only resolves
/// to `src/flask` when `src` is on the module search path, which pyright (scip-python) only knows through the
/// interpreter's `sys.path`, i.e. `PYTHONPATH`.
pub fn python_source_roots(files: &[IndexedFile]) -> Vec<String> {
    let python: Vec<&IndexedFile> = files
        .iter()
        .filter(|f| f.language == FileLanguage::Python && !in_skipped_dir(&f.path))
        .collect();
    let package_dirs: IndexSet<String> = python
        .iter()
        .filter(|f| path::basename(&f.path) == "__init__.py")
        .map(|f| dir_of(&f.path))
        .collect();
    let mut roots: IndexSet<String> = IndexSet::new();
    for dir in &package_dirs {
        let mut top = dir.clone();
        while !top.is_empty() && package_dirs.contains(&dir_of(&top)) {
            top = dir_of(&top);
        }
        // `top` is the outermost package directory of this chain: its parent is the source root
        if !top.is_empty() && !dir_of(&top).is_empty() {
            roots.insert(dir_of(&top));
        }
    }
    // `src` is a source root even when its packages are namespace packages (no __init__.py)
    if python.iter().any(|f| f.path.starts_with("src/")) {
        roots.insert("src".to_string());
    }
    let mut roots: Vec<String> = roots.into_iter().collect();
    roots.sort_by(|a, b| cmp(a, b));
    roots.truncate(MAX_SOURCE_ROOTS);
    roots
}

/// Run scip-python over `root`.
pub fn run_scip_python(
    root: &str,
    files: &[IndexedFile],
    read_text: &dyn Fn(&str) -> Option<String>,
    cfg: &ScipRunConfig,
) -> Result<ScipRunOutput, RunError> {
    let label = format!("scip-python@{SCIP_PYTHON_VERSION}");
    with_temp_dir(cfg, |dir| {
        let output = path::join(&[dir, "index.scip"]);
        // An empty environment: no dependency on pip metadata (scip-python would otherwise shell out to pip).
        let environment = path::join(&[dir, "environment.json"]);
        write_file(&environment, "[]\n")?;
        let args: Vec<String> = vec![
            "--yes".to_string(),
            format!("@sourcegraph/scip-python@{SCIP_PYTHON_VERSION}"),
            "index".to_string(),
            "--cwd".to_string(),
            root.to_string(),
            "--project-name".to_string(),
            python_project_name(root, read_text),
            // Without a version scip-python crashes outside git repositories.
            "--project-version".to_string(),
            "0.0.0".to_string(),
            "--environment".to_string(),
            environment,
            "--quiet".to_string(),
            "--output".to_string(),
            output.clone(),
        ];
        let mut env = node_tool_env(&base_env(cfg));
        let mut roots: Vec<String> = python_source_roots(files)
            .iter()
            .map(|r| path::join(&[root, r]))
            .collect();
        if !roots.is_empty() {
            if let Some(existing) = env.get("PYTHONPATH").filter(|value| !value.is_empty()) {
                roots.push(existing.clone());
            }
            env.insert("PYTHONPATH".to_string(), roots.join(path::DELIMITER));
        }
        let result = run_tool(&label, "npx", &args, root, &env, cfg)?;
        let index = read_index(&label, &output)?;
        Ok(ScipRunOutput {
            sources: vec![ScipSource {
                index,
                path_prefix: String::new(),
                default_encoding: ColumnEncoding::Utf16,
                excludes_bom: false,
            }],
            warnings: extract_warnings(&label, &[&result.stderr, &result.stdout]),
        })
    })
}

// ─── Go ───────────────────────────────────────────────────────────────────────────────────────────

/// Directories (relative to the root, "" = the root) with a `go.mod`, skipping vendored and test data copies.
///
/// Rust: takes the paths of the files, which is all the TypeScript reads of them.
pub fn go_modules<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut dirs: IndexSet<String> = IndexSet::new();
    for path in paths {
        if path::basename(path) == "go.mod" && !in_skipped_dir(path) {
            dirs.insert(dir_of(path));
        }
    }
    let mut dirs: Vec<String> = dirs.into_iter().collect();
    dirs.sort_by(|a, b| cmp(a, b));
    dirs
}

/// `/(=>\s*)("(?:[^"\\]|\\.)*"|[^\s]+)(?=\s|$)/g`
static REPLACEMENT: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    let pattern = format!(
        r#"(=>[{JS_SPACE}]*)("(?:[^"\\]|\\[^{JS_LINE_END}])*"|[^{JS_SPACE}]+)(?=[{JS_SPACE}]|\z)"#
    );
    fancy_regex::RegexBuilder::new(&pattern)
        .backtrack_limit(usize::MAX)
        .build()
        .unwrap_or_else(|_| fancy_regex::Regex::new("$^").unwrap_or_else(|_| unreachable!()))
});

/// ``/"(?:[^"\\]|\\.)*"|`[^`]*`|\/\/[^\n]*|[()]|[^\s()]+/g``: the tokens of a go.mod or go.work.
pub(crate) static GO_TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r#""(?:[^"\\]|\\[^{JS_LINE_END}])*"|`[^`]*`|//[^\n]*|[()]|[^{JS_SPACE}()]+"#
    ))
    .ok()
});

/// The tokens of a go.mod or go.work without its comments, each with the byte offset it starts at.
pub(crate) fn go_tokens(text: &str) -> Vec<(usize, &str)> {
    let Some(token) = GO_TOKEN.as_ref() else {
        return Vec::new();
    };
    token
        .find_iter(text)
        .map(|m| (m.start(), m.as_str()))
        .filter(|(_, t)| !t.starts_with("//"))
        .collect()
}

/// Is a path relative to the root outside it? (`within === ".." || within.startsWith(".." + sep) || isAbsolute(within)`)
fn outside(within: &str) -> bool {
    within == ".." || within.starts_with("../") || path::is_absolute(within)
}

/// Copy the source tree before allowing Go to update module/workspace metadata.
/// Dereference symlinks: a metadata symlink must not give Go a writable route back to the source.
/// Relative local replacements outside the root keep pointing at their original dependency location.
fn copy_go_tree(root: &str, destination: &str, temp: &str, files: &[&str]) -> Result<(), RunError> {
    cp(root, destination, &|source: &str| {
        source != temp && ![".git", ".explainer", "node_modules"].contains(&path::basename(source))
    })?;
    for file in files {
        let name = path::basename(file);
        if !["go.mod", "go.work"].contains(&name) || in_skipped_dir(file) {
            continue;
        }
        let path = path::join(&[destination, file]);
        let text = match fs::read(&path) {
            Ok(bytes) => read_utf8(&bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            // Node opens a directory and fails when it reads it
            Err(error) if error.raw_os_error() == Some(21) => {
                return Err(Error::new("EISDIR: illegal operation on a directory, read").into())
            }
            Err(error) => return Err(Error::new(node_fs_error(&error, "open", &path)).into()),
        };
        let module_dir = path::dirname(file);
        // Go module paths cannot contain whitespace; quoted local replacement paths can.
        let mut replaced = String::with_capacity(text.len());
        let mut last = 0;
        for captures in REPLACEMENT.captures_iter(&text) {
            let Ok(captures) = captures else {
                break;
            };
            let (Some(whole), Some(arrow), Some(token)) =
                (captures.get(0), captures.get(1), captures.get(2))
            else {
                continue;
            };
            let target = if token.as_str().starts_with('"') {
                json_parse_string(token.as_str())?
            } else {
                token.as_str().to_string()
            };
            if !path::is_absolute(&target)
                && !target.starts_with("./")
                && !target.starts_with("../")
            {
                continue;
            }
            let absolute = path::resolve(&[root, &module_dir, &target]);
            let within = path::relative(root, &absolute);
            let replacement = if !outside(&within) {
                if !path::is_absolute(&target) {
                    continue;
                }
                format!(
                    "{}{}",
                    arrow.as_str(),
                    json_quote(&path::join(&[destination, &within]))
                )
            } else {
                format!("{}{}", arrow.as_str(), json_quote(&absolute))
            };
            replaced.push_str(&text[last..whole.start()]);
            replaced.push_str(&replacement);
            last = whole.end();
        }
        replaced.push_str(&text[last..]);
        let mut text = replaced;
        if name == "go.work" {
            // Workspace members are main modules, which Go may edit. Never leave a use path pointing
            // back into the original tree or into a sibling checkout outside the private copy.
            let tokens = go_tokens(&text);
            let mut replacements: Vec<(usize, usize, String)> = Vec::new();
            let mut i = 0;
            while i < tokens.len() {
                if tokens[i].1 != "use" {
                    i += 1;
                    continue;
                }
                let block = tokens.get(i + 1).is_some_and(|(_, t)| *t == "(");
                let mut next = i + if block { 2 } else { 1 };
                while let Some((start, value)) = tokens.get(next).copied() {
                    if value == ")" {
                        break;
                    }
                    let target = if value.starts_with('"') {
                        json_parse_string(value)?
                    } else if value.starts_with('`') {
                        js_slice(value, 1, Some(-1)).to_string()
                    } else {
                        value.to_string()
                    };
                    let absolute = path::resolve(&[root, &module_dir, &target]);
                    let within = path::relative(root, &absolute);
                    if outside(&within) {
                        return Err(ScipRunError::new(
                            "go.work uses a module outside the indexed root: include the workspace in the root or set GOWORK=off",
                            ScipRunErrorKind::Environment,
                        )
                        .into());
                    }
                    replacements.push((
                        start,
                        start + value.len(),
                        json_quote(&path::join(&[destination, &within])),
                    ));
                    next += 1;
                    if !block {
                        break;
                    }
                }
                // `i = next - 1` and the loop's `i++`
                i = next;
            }
            for (start, end, replacement) in replacements.into_iter().rev() {
                text.replace_range(start..end, &replacement);
            }
        }
        write_file(&path, &text)?;
    }
    Ok(())
}

/// Run scip-go once per Go module of the repository. Any module failing fails the whole run.
pub fn run_scip_go(
    root: &str,
    files: &[IndexedFile],
    cfg: &ScipRunConfig,
) -> Result<ScipRunOutput, RunError> {
    let label = format!("scip-go@{SCIP_GO_VERSION}");
    let modules = go_modules(files.iter().map(|f| f.path.as_str()));
    if modules.is_empty() {
        return Err(ScipRunError::exit("no go.mod found: scip-go indexes Go modules").into());
    }
    let base = base_env(cfg);
    let gowork = base.get("GOWORK").map(String::as_str);
    // `-mod=mod` lets scip-go load modules whose go.sum lacks entries, but the go command refuses it in
    // workspace mode (a repository with a go.work keeps its workspace, which also resolves the modules'
    // references to each other) and it would bypass a vendor directory, which loads without network access.
    let workspace = gowork != Some("off")
        && files
            .iter()
            .any(|f| path::basename(&f.path) == "go.work" && !in_skipped_dir(&f.path));
    let env_for = |module_dir: &str| -> Env {
        let mut env = base.clone();
        env.insert("NO_COLOR".to_string(), "1".to_string());
        let vendored =
            std::path::Path::new(&path::join(&[module_dir, "vendor", "modules.txt"])).exists();
        if !workspace && !vendored {
            let flags = match base.get("GOFLAGS").filter(|flags| !flags.is_empty()) {
                Some(flags) => format!("{flags} -mod=mod"),
                None => "-mod=mod".to_string(),
            };
            env.insert("GOFLAGS".to_string(), flags);
        }
        env
    };
    let mut sources: Vec<ScipSource> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    with_temp_dir(cfg, |dir| {
        let snapshot = path::join(&[dir, "source"]);
        let copied: Vec<&str> = files
            .iter()
            .map(|f| f.path.as_str())
            .filter(|path| gowork != Some("off") || path::basename(path) != "go.work")
            .collect();
        copy_go_tree(root, &snapshot, dir, &copied)?;
        let mut work_file: Option<String> = None;
        if let Some(gowork) = gowork.filter(|w| !w.is_empty() && *w != "off" && *w != "auto") {
            let work = path::relative(root, &path::resolve(&[root, gowork]));
            if outside(&work) {
                return Err(ScipRunError::new(
                    "GOWORK points outside the indexed root: include the workspace in the root or set GOWORK=off",
                    ScipRunErrorKind::Environment,
                )
                .into());
            }
            work_file = Some(path::join(&[&snapshot, &work]));
        }
        // `env.GOWORK ? { GOWORK: env.GOWORK } : {}`: the rewritten path, else what the base has
        let gowork_override =
            work_file.or_else(|| gowork.filter(|value| !value.is_empty()).map(str::to_string));
        for (i, module) in modules.iter().enumerate() {
            let module_dir = if module.is_empty() {
                snapshot.clone()
            } else {
                path::join(&[&snapshot, module])
            };
            let output = path::join(&[dir, &format!("module-{i}.scip")]);
            let mut env = env_for(&module_dir);
            if let Some(gowork) = &gowork_override {
                env.insert("GOWORK".to_string(), gowork.clone());
            }
            let tool_label = if module.is_empty() {
                label.clone()
            } else {
                format!("{label} ({module})")
            };
            let result = run_tool(
                &tool_label,
                "go",
                &[
                    "run".to_string(),
                    format!("{SCIP_GO_PACKAGE}@{SCIP_GO_VERSION}"),
                    "index".to_string(),
                    "--output".to_string(),
                    output.clone(),
                ],
                &module_dir,
                &env,
                cfg,
            )?;
            let index = read_index(&label, &output)?;
            sources.push(ScipSource {
                index,
                path_prefix: module.clone(),
                default_encoding: ColumnEncoding::Utf8,
                excludes_bom: false,
            });
            warnings.extend(extract_warnings(&label, &[&result.stderr, &result.stdout]));
        }
        Ok(())
    })?;
    Ok(ScipRunOutput { sources, warnings })
}
