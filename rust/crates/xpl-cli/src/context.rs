//! What every command gets: where to print, the repository root, and the global options.
//!
//! `Io` is the only thing that touches the process, so tests (and `xpl view` in tests) run commands
//! in-process: they pass their own `out`/`err`, a `cwd`, an `env`, an abort `signal` and a stdin reader.
//! Nothing a command does may read or change the state of the process behind `Io`'s back: no
//! `std::env::set_current_dir`, no `std::env::set_var`, no `println!`, no `std::process::exit`. Tests run
//! commands on many threads of one process (PORTING.md, "A command reads the process only through `Io`").

use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use serde_json::Value;
use xpl_core::util::{json_stringify_pretty_map, set_field, JsonMap};

use crate::errors::CliResult;
use crate::server::ViewServer;

/// `Record<string, string | undefined>`: a variable that is not set is not in the map.
pub type Env = IndexMap<String, String>;

/// `process.env`. A name or a value that is not UTF-8 is read with U+FFFD in place of the bad bytes.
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

// ─── AbortSignal ────────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct SignalState {
    aborted: AtomicBool,
    /// `AbortSignal.any(...)`: aborted when one of these is.
    sources: Vec<AbortSignal>,
    /// Also aborted once the process got SIGINT or SIGTERM (see [`SignalWatch`]).
    process: bool,
}

/// `AbortSignal`: a flag someone else sets to stop a command (`xpl view` stops serving, `xpl index`
/// cancels). There are no events: a loop asks [`aborted`](Self::aborted), or sleeps in
/// [`wait_timeout`](Self::wait_timeout).
#[derive(Clone, Default)]
pub struct AbortSignal {
    state: Arc<SignalState>,
}

impl AbortSignal {
    pub fn aborted(&self) -> bool {
        self.state.aborted.load(Ordering::SeqCst)
            || (self.state.process && process_signals::signalled())
            || self.state.sources.iter().any(AbortSignal::aborted)
    }

    /// `AbortSignal.any([...])`.
    pub fn any(signals: impl IntoIterator<Item = AbortSignal>) -> AbortSignal {
        AbortSignal {
            state: Arc::new(SignalState {
                sources: signals.into_iter().collect(),
                ..SignalState::default()
            }),
        }
    }

    /// Sleeps until the signal aborts or `timeout` has passed. True when it aborted: the sleep of a poll loop.
    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.aborted() {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
    }

    /// Blocks until the signal aborts (`await untilStopped(signal)`).
    pub fn wait(&self) {
        while !self.wait_timeout(Duration::from_secs(3600)) {}
    }
}

/// `AbortController`.
#[derive(Clone, Default)]
pub struct AbortController {
    pub signal: AbortSignal,
}

impl AbortController {
    pub fn new() -> AbortController {
        AbortController::default()
    }

    pub fn abort(&self) {
        self.signal.state.aborted.store(true, Ordering::SeqCst);
    }
}

/// `process.once("SIGINT", stop); process.once("SIGTERM", stop)` for as long as the value lives; dropping it is
/// `process.off`. Made by [`Io::watch_signals`]. Without a watch, Ctrl+C ends the process at once, as in Node.
pub struct SignalWatch {
    signal: AbortSignal,
    process: bool,
}

impl SignalWatch {
    /// Aborted when the `signal` of the `Io` aborts, or when the process got SIGINT or SIGTERM during the watch.
    pub fn signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

impl Drop for SignalWatch {
    fn drop(&mut self) {
        if self.process {
            process_signals::unwatch();
        }
    }
}

/// The one place that installs signal handlers. Only the `Io` of the real process ([`Io::process`]) gets
/// here; the `Io` of a test never does, so tests on parallel threads share no handler.
mod process_signals {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    static SIGNALLED: AtomicBool = AtomicBool::new(false);
    static WATCHES: Mutex<usize> = Mutex::new(0);

    pub fn signalled() -> bool {
        SIGNALLED.load(Ordering::SeqCst)
    }

    #[cfg(unix)]
    mod os {
        use super::SIGNALLED;
        use std::sync::atomic::Ordering;

        const SIGINT: i32 = 2;
        const SIGTERM: i32 = 15;
        const SIG_DFL: usize = 0;

        extern "C" {
            // `sighandler_t signal(int signum, sighandler_t handler)`; std has no API for signals.
            fn signal(signum: i32, handler: usize) -> usize;
        }

        // `once`: the first signal sets the flag and puts the default action back, so a second Ctrl+C
        // ends a command that does not stop.
        extern "C" fn on_signal(signum: i32) {
            SIGNALLED.store(true, Ordering::SeqCst);
            // SAFETY: `signal` is async-signal-safe and SIG_DFL is a valid disposition.
            unsafe {
                signal(signum, SIG_DFL);
            }
        }

        pub fn install() {
            let handler = on_signal as extern "C" fn(i32) as usize;
            // SAFETY: the handler only stores to an atomic and calls `signal`, both async-signal-safe.
            unsafe {
                signal(SIGINT, handler);
                signal(SIGTERM, handler);
            }
        }

        pub fn remove() {
            // SAFETY: SIG_DFL is a valid disposition.
            unsafe {
                signal(SIGINT, SIG_DFL);
                signal(SIGTERM, SIG_DFL);
            }
        }
    }

    // Windows sends Ctrl+C and Ctrl+Break to a console handler, on a thread of its own. The first sets the
    // flag, as on Unix; a second, or closing the console, goes on to the default handler, which ends the process.
    #[cfg(windows)]
    mod os {
        use super::SIGNALLED;
        use std::sync::atomic::Ordering;

        #[link(name = "kernel32")]
        extern "system" {
            fn SetConsoleCtrlHandler(
                handler: Option<extern "system" fn(u32) -> i32>,
                add: i32,
            ) -> i32;
        }

        extern "system" fn on_ctrl(event: u32) -> i32 {
            const CTRL_BREAK_EVENT: u32 = 1;
            i32::from(event <= CTRL_BREAK_EVENT && !SIGNALLED.swap(true, Ordering::SeqCst))
        }

        pub fn install() {
            // SAFETY: the handler only touches an atomic.
            unsafe {
                SetConsoleCtrlHandler(Some(on_ctrl), 1);
            }
        }

        pub fn remove() {
            // SAFETY: removes the handler `install` added.
            unsafe {
                SetConsoleCtrlHandler(Some(on_ctrl), 0);
            }
        }
    }

    pub fn watch() {
        let mut watches = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        if *watches == 0 {
            SIGNALLED.store(false, Ordering::SeqCst);
            os::install();
        }
        *watches += 1;
    }

    pub fn unwatch() {
        let mut watches = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        *watches = watches.saturating_sub(1);
        if *watches == 0 {
            os::remove();
        }
    }
}

// ─── Io ─────────────────────────────────────────────────────────────────────────────────────────

type Sink = Arc<dyn Fn(&str) + Send + Sync>;

/// Where a command prints and what it sees of the process. `Io::process()` is the real process;
/// `Io::new(out, err)` with the public fields set is what a test passes to `run`.
#[derive(Clone)]
pub struct Io {
    out: Sink,
    err: Sink,
    /// Working directory (default: the directory of the process).
    pub cwd: Option<String>,
    /// Environment (default: the environment of the process). Read: `XPL_VIEWER_HTML`.
    pub env: Option<Env>,
    /// `xpl view` stops serving and `xpl index` cancels when this aborts (default: on SIGINT / SIGTERM,
    /// through [`Io::watch_signals`]).
    pub signal: Option<AbortSignal>,
    /// Whether stderr is an interactive terminal (progress stays off otherwise).
    pub is_tty: bool,
    /// Source of `xpl apply <explainer> -` (default: the stdin of the process, read by `apply`).
    #[allow(clippy::type_complexity)]
    pub read_stdin: Option<Arc<dyn Fn() -> CliResult<String> + Send + Sync>>,
    /// Called by `xpl view` once the server is listening (tests use it to reach the server).
    #[allow(clippy::type_complexity)]
    pub on_server: Option<Arc<dyn Fn(&ViewServer) + Send + Sync>>,
    /// True for [`Io::process`] only: this `Io` may install the signal handlers of the process.
    process_signals: bool,
}

impl Io {
    /// An `Io` that prints through `out` and `err`. Each call is one piece of output (one or more lines),
    /// without the newline that ends it.
    pub fn new(
        out: impl Fn(&str) + Send + Sync + 'static,
        err: impl Fn(&str) + Send + Sync + 'static,
    ) -> Io {
        Io {
            out: Arc::new(out),
            err: Arc::new(err),
            cwd: None,
            env: None,
            signal: None,
            is_tty: false,
            read_stdin: None,
            on_server: None,
            process_signals: false,
        }
    }

    /// `defaultIo`: stdout and stderr of the process.
    pub fn process() -> Io {
        Io {
            is_tty: std::io::stderr().is_terminal(),
            process_signals: true,
            ..Io::new(write_stdout, |text| {
                // a closed stderr is nobody's error
                let _ = writeln!(std::io::stderr().lock(), "{text}");
            })
        }
    }

    /// Print to stdout: `text` and a newline.
    pub fn out(&self, text: &str) {
        (self.out)(text);
    }

    /// Print to stderr: `text` and a newline.
    pub fn err(&self, text: &str) {
        (self.err)(text);
    }

    /// Start listening for what stops a long command: the `signal` of this `Io`, and for the real process
    /// SIGINT and SIGTERM. Hold the value while the command runs, and ask `watch.signal().aborted()`.
    pub fn watch_signals(&self) -> SignalWatch {
        let mut state = SignalState {
            sources: self.signal.iter().cloned().collect(),
            ..SignalState::default()
        };
        if self.process_signals {
            process_signals::watch();
            state.process = true;
        }
        SignalWatch {
            signal: AbortSignal {
                state: Arc::new(state),
            },
            process: self.process_signals,
        }
    }
}

/// `process.stdout.write(text + "\n")`, with the `EPIPE` rule of main.ts: `xpl ... | head` closes the pipe
/// early, and that is not an error.
fn write_stdout(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let result = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush());
    if let Err(error) = result {
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        let _ = writeln!(std::io::stderr().lock(), "xpl: {error}");
        std::process::exit(1);
    }
}

// ─── Ctx ────────────────────────────────────────────────────────────────────────────────────────

/// The part of the context the repository helpers (index selection, explainer lookup) need: `root`, `cwd`,
/// `env`, `index_option` and `warn`. Every `RepoEnv` in the TypeScript is a `Ctx` or a copy of one, so it is
/// the same type here.
pub type RepoEnv = Ctx;

/// The context of one command. A copy with other fields (`{ ...ctx, indexOption: undefined }`) is a clone
/// with the field set; a copy that prints elsewhere (`{ ...ctx, json: false, out, emit }`) is
/// [`with_json`](Self::with_json), [`with_out`](Self::with_out), [`with_emit`](Self::with_emit). Copies share
/// the list of warnings and the `warn` of the context they come from, as they do in TypeScript.
#[derive(Clone)]
pub struct Ctx {
    pub io: Io,
    /// Absolute repository root.
    pub root: String,
    /// Absolute working directory (relative paths given on the command line resolve against it).
    pub cwd: String,
    pub env: Env,
    pub json: bool,
    /// `--index <path>` as typed, if any.
    pub index_option: Option<String>,
    warnings: Arc<Mutex<Vec<String>>>,
    out: Sink,
    warn: Sink,
    #[allow(clippy::type_complexity)]
    emit: Arc<dyn Fn(Value) + Send + Sync>,
}

/// The second argument of `createCtx`.
pub struct CtxOptions {
    pub root: String,
    pub cwd: String,
    pub env: Env,
    pub json: bool,
    pub index_option: Option<String>,
}

impl Ctx {
    /// Print human-readable text (one or more lines).
    pub fn out(&self, text: &str) {
        (self.out)(text);
    }

    /// Report something the user should know but that does not stop the command.
    pub fn warn(&self, message: &str) {
        (self.warn)(message);
    }

    /// Print a JSON result: `{ ok: true, ...data, warnings? }`. `data` is an object (`json!({ ... })`); its
    /// keys print in the order they were added.
    pub fn emit(&self, data: Value) {
        (self.emit)(data);
    }

    /// Warnings collected so far (JSON mode puts them into the result object).
    pub fn warnings(&self) -> Vec<String> {
        self.warnings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// `{ ...ctx, json }`.
    pub fn with_json(&self, json: bool) -> Ctx {
        Ctx {
            json,
            ..self.clone()
        }
    }

    /// `{ ...ctx, out: (text) => ... }`.
    pub fn with_out(&self, out: impl Fn(&str) + Send + Sync + 'static) -> Ctx {
        Ctx {
            out: Arc::new(out),
            ..self.clone()
        }
    }

    /// `{ ...ctx, emit: (data) => ... }`.
    pub fn with_emit(&self, emit: impl Fn(Value) + Send + Sync + 'static) -> Ctx {
        Ctx {
            emit: Arc::new(emit),
            ..self.clone()
        }
    }
}

/// `createCtx`.
pub fn create_ctx(io: &Io, opts: CtxOptions) -> Ctx {
    let warnings: Arc<Mutex<Vec<String>>> = Arc::default();
    let json = opts.json;
    let out = {
        let io = io.clone();
        Arc::new(move |text: &str| io.out(text))
    };
    let warn = {
        let (io, warnings) = (io.clone(), warnings.clone());
        Arc::new(move |message: &str| {
            warnings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(message.to_string());
            if !json {
                io.err(&format!("warning: {message}"));
            }
        })
    };
    let emit = {
        let (io, warnings) = (io.clone(), warnings.clone());
        Arc::new(move |data: Value| {
            let mut object = JsonMap::new();
            object.insert("ok".to_string(), Value::Bool(true));
            if let Value::Object(data) = data {
                for (key, value) in data {
                    set_field(&mut object, &key, value);
                }
            }
            let warnings = warnings.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if !warnings.is_empty() {
                set_field(&mut object, "warnings", Value::from(warnings));
            }
            io.out(&json_stringify_pretty_map(&object));
        })
    };
    Ctx {
        io: io.clone(),
        root: opts.root,
        cwd: opts.cwd,
        env: opts.env,
        json: opts.json,
        index_option: opts.index_option,
        warnings,
        out,
        warn,
        emit,
    }
}
