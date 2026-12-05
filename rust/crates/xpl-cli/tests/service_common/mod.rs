//! What the tests of the service share (`jobs.rs`, `job_review.rs`, `claude_runner.rs`, `service.rs`,
//! `server.rs`, `watch.rs`): the guide they start from, a context without output, feedback requests, the service
//! record, a promise to resolve from another thread, `expect.poll`, and a command that serves until it is told to
//! stop. Use it with `mod common; mod service_common;`.

#![allow(dead_code)]

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use xpl_cli::context::{create_ctx, AbortController, Ctx, CtxOptions, Env, Io};
use xpl_cli::repo::{load_explainer, open_workspace, OpenOptions};
use xpl_cli::requests::{append_request, random_uuid};
use xpl_cli::server::{fetch, FetchResponse, ViewServer};
use xpl_core::util::JsonMap;
use xpl_core::{artifact_identity, FeedbackRequest};

use crate::common::{indexed_copy, invoke, patch_path, write_file, xpl, Invocation, InvokeOptions};

/// `indexedFixture()`, `xpl new demo` and `xpl apply demo <PATCH_PATH>`.
pub fn demo_with_patch() -> String {
    let demo = indexed_copy("ts-jobrunner");
    assert_eq!(xpl(&demo, &["new", "demo"]).code, 0);
    let applied = xpl(&demo, &["apply", "demo", &patch_path()]);
    assert_eq!(applied.code, 0, "{}", applied.err);
    demo
}

/// `createCtx({ out() {}, err() {} }, { root, cwd: root, env, json: true, indexOption: undefined })`.
pub fn quiet_ctx(root: &str, env: Env) -> Ctx {
    create_ctx(
        &Io::new(|_: &str| {}, |_: &str| {}),
        CtxOptions {
            root: root.to_string(),
            cwd: root.to_string(),
            env,
            json: true,
            index_option: None,
        },
    )
}

/// `artifactIdentity(loaded.explainer, ws.index)` of a guide, as JSON.
pub fn identity(ctx: &Ctx, name: &str) -> Value {
    let loaded = load_explainer(ctx, name).expect("the guide");
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            ..OpenOptions::default()
        },
    )
    .expect("a workspace");
    serde_json::to_value(artifact_identity(&loaded.explainer, ws.index())).expect("JSON")
}

/// `(await appendRequest(root, request)).request`.
pub fn append(root: &str, request: Value) -> FeedbackRequest {
    let Value::Object(map) = request else {
        panic!("a request is an object");
    };
    append_request(root, &map, None)
        .expect("an appended request")
        .request
}

/// A request as JSON, to spread into another (`{ ...request, id: "new" }`).
pub fn spread(request: &FeedbackRequest, more: Value) -> Value {
    let mut value = serde_json::to_value(request).expect("JSON");
    if let (Value::Object(map), Value::Object(more)) = (&mut value, more) {
        map.extend(more);
    }
    value
}

/// Writes the record of a running service owned by `instance_id`.
pub fn write_instance(root: &str, instance_id: &str) {
    write_file(
        root,
        ".explainer/service/instance.json",
        &json!({
            "schema": "xpl-service-instance@1",
            "root": root,
            "instanceId": instance_id,
            "state": "running",
        })
        .to_string(),
    );
}

pub fn uuid() -> String {
    random_uuid()
}

pub fn map(value: Value) -> JsonMap {
    match value {
        Value::Object(map) => map,
        _ => panic!("an object"),
    }
}

/// Reads until `read` gives `want`; fails after `timeout`.
#[track_caller]
pub fn poll<T: PartialEq + std::fmt::Debug>(
    timeout: Duration,
    mut read: impl FnMut() -> T,
    want: T,
) {
    let start = Instant::now();
    loop {
        let seen = read();
        if seen == want {
            return;
        }
        assert!(start.elapsed() < timeout, "still {seen:?}, not {want:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `expect.poll` with the 15 s the tests give a job.
#[track_caller]
pub fn eventually<T: PartialEq + std::fmt::Debug>(read: impl FnMut() -> T, want: T) {
    poll(Duration::from_secs(15), read, want);
}

/// `deferred<T>()`: a value one thread waits for and another gives.
pub struct Deferred<T> {
    value: Mutex<Option<T>>,
    ready: Condvar,
}

impl<T: Clone> Deferred<T> {
    pub fn new() -> Arc<Deferred<T>> {
        Arc::new(Deferred {
            value: Mutex::new(None),
            ready: Condvar::new(),
        })
    }

    pub fn resolve(&self, value: T) {
        let mut slot = self.value.lock().expect("the value");
        if slot.is_none() {
            *slot = Some(value);
        }
        self.ready.notify_all();
    }

    pub fn wait(&self) -> T {
        let mut slot = self.value.lock().expect("the value");
        loop {
            if let Some(value) = slot.as_ref() {
                return value.clone();
            }
            slot = self.ready.wait(slot).expect("the value");
        }
    }

    pub fn is_resolved(&self) -> bool {
        self.value.lock().expect("the value").is_some()
    }
}

/// A command that serves (`xpl view`, `xpl service start`, `xpl live`) running in-process until it is stopped.
pub struct Running {
    pub url: String,
    pub port: u16,
    pub host: String,
    abort: AbortController,
    done: Option<std::thread::JoinHandle<Invocation>>,
    result: Option<Invocation>,
}

impl Running {
    /// The URL without its final `/`.
    pub fn base(&self) -> String {
        self.url.trim_end_matches('/').to_string()
    }

    /// `done`: waits for the command to end on its own.
    pub fn done(&mut self) -> Invocation {
        if let Some(handle) = self.done.take() {
            self.result = Some(handle.join().expect("the command ends"));
        }
        self.result.clone().expect("a result")
    }

    /// `controller.abort()` without waiting for the command to end.
    pub fn abort(&self) {
        self.abort.abort();
    }

    /// `stop()` / `close()`: aborts its signal and waits for it.
    pub fn stop(&mut self) -> Invocation {
        self.abort.abort();
        self.done()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.done.is_some() {
            self.abort.abort();
            let _ = self.done.take().map(std::thread::JoinHandle::join);
        }
    }
}

/// Starts `xpl <argv>` and waits until it serves; panics with its output when it ends first.
pub fn serve(argv: &[&str], options: InvokeOptions) -> Running {
    match try_serve(argv, options) {
        Ok(running) => running,
        Err(r) => panic!("{}", if r.err.is_empty() { r.out } else { r.err }),
    }
}

/// [`serve`] that gives the result back when the command ends before it serves.
pub fn try_serve(argv: &[&str], mut options: InvokeOptions) -> Result<Running, Invocation> {
    let abort = AbortController::new();
    let (sender, receiver): (Sender<(String, u16, String)>, Receiver<_>) = channel();
    let sender = Mutex::new(sender);
    options.signal = Some(abort.signal.clone());
    options.on_server = Some(Arc::new(move |server: &ViewServer| {
        let _ = sender.lock().expect("the sender").send((
            server.url.clone(),
            server.port,
            server.host.clone(),
        ));
    }));
    let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_string()).collect();
    let done = std::thread::spawn(move || {
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        invoke(&argv, options)
    });
    loop {
        if let Ok((url, port, host)) = receiver.recv_timeout(Duration::from_millis(20)) {
            return Ok(Running {
                url,
                port,
                host,
                abort,
                done: Some(done),
                result: None,
            });
        }
        if done.is_finished() {
            return Err(done.join().expect("the command ends"));
        }
    }
}

/// The options of a command run in `cwd` with `XPL_VIEWER_HTML` set.
pub fn with_viewer(cwd: Option<&str>, viewer: &str) -> InvokeOptions {
    InvokeOptions {
        cwd: cwd.map(str::to_string),
        env: vec![("XPL_VIEWER_HTML".to_string(), Some(viewer.to_string()))],
        ..InvokeOptions::default()
    }
}

/// `fetch(url, { method, headers, body })`.
pub fn request(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> FetchResponse {
    fetch(url, method, headers, body, Duration::from_secs(60))
        .unwrap_or_else(|error| panic!("{method} {url}: {error}"))
}

pub fn get(url: &str) -> FetchResponse {
    request(url, "GET", &[], None)
}

pub fn get_with(url: &str, headers: &[(&str, &str)]) -> FetchResponse {
    request(url, "GET", headers, None)
}

/// A JSON POST.
pub fn post(url: &str, body: &Value) -> FetchResponse {
    request(
        url,
        "POST",
        &[("Content-Type", "application/json")],
        Some(&body.to_string()),
    )
}

pub fn text(response: &FetchResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

pub fn body(response: &FetchResponse) -> Value {
    response
        .json()
        .unwrap_or_else(|| panic!("not JSON ({}): {}", response.status, text(response)))
}

/// `encodeURIComponent(JSON.stringify(value))`.
pub fn encode(value: &Value) -> String {
    let mut out = String::new();
    for byte in value.to_string().bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `toMatchObject`: every field of `want` is in `seen`, objects compared the same way, arrays item by item.
pub fn matches(seen: &Value, want: &Value) -> bool {
    match (seen, want) {
        (Value::Object(seen), Value::Object(want)) => want
            .iter()
            .all(|(key, value)| seen.get(key).is_some_and(|got| matches(got, value))),
        (Value::Array(seen), Value::Array(want)) => {
            seen.len() == want.len() && seen.iter().zip(want).all(|(a, b)| matches(a, b))
        }
        _ => seen == want,
    }
}

#[track_caller]
pub fn assert_matches(seen: &Value, want: &Value) {
    assert!(
        matches(seen, want),
        "{}\ndoes not match\n{}",
        serde_json::to_string_pretty(seen).unwrap_or_default(),
        serde_json::to_string_pretty(want).unwrap_or_default()
    );
}

/// The message of an error, or a panic when there is none.
#[track_caller]
pub fn error_of<T>(result: xpl_cli::errors::CliResult<T>) -> String {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error.message.clone(),
    }
}

/// Is the process running (not a zombie)?
pub fn alive(pid: i64) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => !stat.contains(") Z "),
        Err(_) => false,
    }
}
