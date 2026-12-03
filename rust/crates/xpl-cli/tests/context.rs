//! `context.rs`: what a command prints through its `Ctx`, and how it is told to stop. TypeScript has no test
//! file for context.ts; the signal half is new in Rust, where a flag stands in for `AbortSignal` and
//! `process.once("SIGINT", ...)` (PORTING.md, "A command reads the process only through `Io`").

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use xpl_cli::context::{create_ctx, AbortController, AbortSignal, Ctx, CtxOptions, Env, Io};

type Lines = Arc<Mutex<Vec<String>>>;

fn ctx(json: bool) -> (Ctx, Lines, Lines) {
    let (out, err) = (Lines::default(), Lines::default());
    let sink = |lines: &Lines| {
        let lines = Arc::clone(lines);
        move |text: &str| lines.lock().expect("the lines").push(text.to_string())
    };
    let io = Io::new(sink(&out), sink(&err));
    let options = CtxOptions {
        root: "/repo".to_string(),
        cwd: "/repo".to_string(),
        env: Env::new(),
        json,
        index_option: None,
    };
    (create_ctx(&io, options), out, err)
}

fn lines(lines: &Lines) -> Vec<String> {
    lines.lock().expect("the lines").clone()
}

#[test]
fn a_warning_goes_to_stderr_in_text_mode_and_into_the_result_with_json() {
    let (text, out, err) = ctx(false);
    text.warn("the index is stale");
    text.out("done");
    assert_eq!(lines(&err), ["warning: the index is stale"]);
    assert_eq!(lines(&out), ["done"]);

    let (json, out, err) = ctx(true);
    json.warn("the index is stale");
    json.emit(json!({ "written": "a.json", "count": 2 }));
    assert!(lines(&err).is_empty());
    assert_eq!(
        lines(&out),
        ["{\n  \"ok\": true,\n  \"written\": \"a.json\",\n  \"count\": 2,\n  \"warnings\": [\n    \"the index is stale\"\n  ]\n}"]
    );
}

#[test]
fn a_result_without_warnings_has_no_warnings_field() {
    let (ctx, out, _) = ctx(true);
    ctx.emit(json!({}));
    assert_eq!(lines(&out), ["{\n  \"ok\": true\n}"]);
}

/// `{ ...ctx, json: false, out, emit }`: a command that runs another one and keeps its output.
#[test]
fn a_copy_prints_elsewhere_and_shares_the_warnings() {
    let (ctx, out, _) = ctx(true);
    let captured = Lines::default();
    let emitted = Arc::new(Mutex::new(Value::Null));
    let copy = ctx
        .with_json(false)
        .with_out({
            let captured = Arc::clone(&captured);
            move |text| captured.lock().expect("the lines").push(text.to_string())
        })
        .with_emit({
            let emitted = Arc::clone(&emitted);
            move |data| *emitted.lock().expect("the value") = data
        });
    assert!(!copy.json && ctx.json);
    copy.out("inner");
    copy.emit(json!({ "inner": true }));
    copy.warn("from the inner command");
    assert_eq!(lines(&captured), ["inner"]);
    assert_eq!(
        *emitted.lock().expect("the value"),
        json!({ "inner": true })
    );
    assert!(lines(&out).is_empty());
    assert_eq!(ctx.warnings(), ["from the inner command"]);
}

#[test]
fn an_abort_reaches_every_signal_made_from_it() {
    let controller = AbortController::new();
    let other = AbortController::new();
    let any = AbortSignal::any([controller.signal.clone(), other.signal.clone()]);
    let mut io = Io::new(|_| {}, |_| {});
    io.signal = Some(any.clone());
    let watch = io.watch_signals();
    assert!(!any.aborted() && !watch.signal().aborted());
    assert!(!any.wait_timeout(Duration::from_millis(30)));

    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            controller.abort();
        });
        // the sleep of a poll loop ends when the signal aborts, long before its time is up
        assert!(watch.signal().wait_timeout(Duration::from_secs(30)));
    });
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(any.aborted() && controller.signal.aborted());
    assert!(!other.signal.aborted());
}

// ─── SIGINT and SIGTERM of the real process ─────────────────────────────────────────────────────

#[cfg(unix)]
mod process_signals {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, ExitStatus, Stdio};
    use std::time::Duration;

    use xpl_cli::context::Io;

    const MODE: &str = "XPL_TEST_SIGNAL_MODE";

    /// Not a test of its own: the body of the process the tests below start (this test binary, with the mode
    /// in the environment). Without the variable it does nothing.
    #[test]
    fn signal_process() {
        let Ok(mode) = std::env::var(MODE) else {
            return;
        };
        let say = |text: &str| {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{text}")
                .and_then(|()| stdout.flush())
                .expect("stdout");
        };
        let watch = Io::process().watch_signals();
        let signal = watch.signal();
        if mode == "after the watch" {
            drop(watch);
        }
        say("ready");
        if signal.wait_timeout(Duration::from_secs(20)) {
            say("stopped");
        }
    }

    /// Starts the process, waits until it watches, sends `signal`, and returns how it ended and what it printed
    /// after that.
    fn signalled(mode: &str, signal: &str) -> (ExitStatus, String) {
        let mut child = Command::new(std::env::current_exe().expect("the test binary"))
            .args(["--exact", "process_signals::signal_process", "--nocapture"])
            .env(MODE, mode)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("a process");
        let mut stdout = BufReader::new(child.stdout.take().expect("its stdout"));
        let mut line = String::new();
        while line.trim() != "ready" {
            line.clear();
            assert_ne!(
                stdout.read_line(&mut line).expect("a line"),
                0,
                "the process ended early"
            );
        }
        let sent = Command::new("kill")
            .args([signal, &child.id().to_string()])
            .status()
            .expect("kill runs");
        assert!(sent.success());
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut stdout, &mut rest).expect("the rest of its output");
        (child.wait().expect("the end of the process"), rest)
    }

    #[test]
    fn a_watching_command_is_told_to_stop_and_ends_by_itself() {
        for signal in ["-INT", "-TERM"] {
            let (status, rest) = signalled("during the watch", signal);
            assert!(rest.contains("stopped"), "{signal}: {rest}");
            assert!(status.success(), "{signal}: {status}");
        }
    }

    #[test]
    fn without_a_watch_the_signal_ends_the_process_as_in_node() {
        let (status, rest) = signalled("after the watch", "-INT");
        assert!(!rest.contains("stopped"), "{rest}");
        assert_eq!(status.signal(), Some(2));
    }
}
