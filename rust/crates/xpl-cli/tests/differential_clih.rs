//! The differential test of `view`, `service`, `live`, `update` and `start`, the server and the jobs that run
//! Claude: the Rust binary and the TypeScript CLI each run the same scenario on the same copy of a repository
//! (the copy is made again at the same path before each run), and everything must be equal, byte for byte:
//!
//! - every HTTP exchange of a server, sent as raw bytes and read back as raw bytes (status line, headers, body),
//!   for every route, with good and bad input, user edits, reviews and feedback requests;
//! - stdout, stderr and the exit code of the server process, and of each command run while it serves;
//! - the files of the repository after the run, and what a fake `claude` on the `PATH` was given (its argv,
//!   its environment, its working directory and the prompt on stdin).
//!
//! Some values differ between two runs of the same CLI, so both sides are rewritten before the comparison: the
//! `Date` header, ETags (they hash file times), ports, UUIDs, ISO times, process ids, ownership tokens and the
//! random part of temporary folder names.
//!
//! The corpora are copies of the fixtures, indexed by the TypeScript CLI, with their committed guides and a
//! drafted one (`ts-jobrunner` also gets the guide of the unit tests). `XPL_DIFF_REPOS` adds real repositories,
//! a comma-separated list of `<path>` or `<path>@<revision>` read with `git archive` into a new git repository.
//! `XPL_DIFF_ONLY` keeps the corpora it names.
//!
//! What is not compared, and why: timing (a job's `updatedAt` and how many polls a job takes); the order of the
//! progress lines of a running job.
//!
//! Without the TypeScript CLI (see `common::typescript_cli`) the test says so and passes.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use common::{
    fixtures_dir, git, index_dir, index_files, indexed_copy_with_guides, make_temp_dir_named,
    patch_path, read_file, typescript_cli, write_file, xpl_ts, STUB_VIEWER_HTML,
};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::util::JsonMap;
use xpl_core::{
    artifact_identity, make_user_edit, review_fingerprint, EditCollection, Explainer, IndexModel,
    SymbolIndex, TextCache,
};

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn ts(dir: &str, argv: &[&str]) {
    let result = xpl_ts(dir, argv);
    assert_eq!(result.code, 0, "xpl {argv:?} in {dir}: {}", result.err);
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

// ─── The corpora ────────────────────────────────────────────────────────────────────────────────

struct Corpus {
    name: String,
    dir: String,
    /// A real repository: fewer requests per guide.
    big: bool,
}

fn guides(dir: &str) -> Vec<(String, Value)> {
    let mut names: Vec<String> = std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".explainer.json"))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|file| {
            let text = read_file(dir, &format!(".explainer/{file}"));
            let guide = serde_json::from_str(&text).ok()?;
            Some((file.trim_end_matches(".explainer.json").to_string(), guide))
        })
        .collect()
}

/// Adds the guide `draft repo` writes, as `draft`, when there is something to draft.
fn add_draft(dir: &str) {
    ts(dir, &["new", "draft"]);
    let patch = format!("{}/draft.json", make_temp_dir_named("xpl-diff-patch-"));
    if xpl_ts(dir, &["draft", "repo", "draft", "-o", &patch]).code == 0 {
        ts(dir, &["apply", "draft", &patch]);
    }
}

/// The guide of the unit tests (server.test.ts), as `demo`.
fn add_demo(dir: &str) {
    ts(dir, &["new", "demo"]);
    ts(dir, &["apply", "demo", &patch_path()]);
}

fn fixtures() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixtures_dir())
        .expect("the fixtures")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with("-jobrunner"))
        .collect();
    names.sort();
    names
}

/// A fixture as a git repository with one commit (`live` and `update` need one), indexed, with its guides.
fn fixture_corpus(name: &str) -> Corpus {
    let dir = indexed_copy_with_guides(name);
    add_draft(&dir);
    if name == "ts-jobrunner" {
        add_demo(&dir);
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    Corpus {
        name: name.to_string(),
        dir,
        big: false,
    }
}

fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// A real repository: `git archive <revision>` of a checkout, unpacked, committed to a new repository,
/// indexed, with a drafted guide.
fn repository_corpus(entry: &str) -> Corpus {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let name = repository_name(entry);
    let dir = make_temp_dir_named(&format!("xpl-diffh-{name}-"));
    let mut archive = Command::new("git")
        .args(["-C", path, "archive", revision])
        .stdout(Stdio::piped())
        .spawn()
        .expect("git runs");
    let unpacked = Command::new("tar")
        .args(["-x", "-C", &dir])
        .stdin(archive.stdout.take().expect("the archive"))
        .status()
        .expect("tar runs");
    assert!(
        archive.wait().expect("git ends").success() && unpacked.success(),
        "git archive {revision} of {path} failed"
    );
    for file in index_files(&dir) {
        std::fs::remove_file(format!("{dir}/.explainer/{file}")).expect("the file goes");
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    index_dir(&dir);
    add_draft(&dir);
    Corpus {
        name: name.to_string(),
        dir,
        big: true,
    }
}

// ─── What differs between two runs of one CLI ──────────────────────────────────────────────────

static RESUMING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^watch (paused|pending):").expect("a pattern"));

static VOLATILE: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?m)^Date: [^\r\n]*", "Date: <date>"),
        (r#"(?im)^ETag: "[0-9a-f]{40}""#, "ETag: <etag>"),
        (r"(127\.0\.0\.1|localhost):\d{2,5}", "$1:<port>"),
        (
            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            "<uuid>",
        ),
        (r"<uuid>:\d+", "<uuid>:<ticks>"),
        (
            r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,3})?Z",
            "<time>",
        ),
        (r#""(pid|groupId)": ?\d+"#, "\"$1\": <pid>"),
        (r"(?m)^pid: \d+", "pid: <pid>"),
        (r#""port": ?\d{4,5}\b"#, "\"port\": <port>"),
        (r"\b[0-9a-f]{64}\b", "<hex64>"),
        (r"(xpl-[a-z]+(?:-[a-z]+)*-)[A-Za-z0-9]{6}\b", "${1}XXXXXX"),
    ]
    .into_iter()
    .map(|(pattern, to)| (Regex::new(pattern).expect("a pattern"), to))
    .collect()
});

fn normalize(bytes: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    for (pattern, to) in VOLATILE.iter() {
        text = pattern.replace_all(&text, *to).into_owned();
    }
    text
}

/// [`normalize`] for an HTTP answer. A body that holds a process id or a time in clock ticks can change its
/// length between runs, so `Content-Length` is checked against the body here and then compared as `<ok>`.
fn normalize_answer(answer: &[u8]) -> String {
    let Some(at) = answer.windows(4).position(|window| window == b"\r\n\r\n") else {
        return normalize(answer);
    };
    let body = &answer[at + 4..];
    let head = String::from_utf8_lossy(&answer[..at]);
    let length = Regex::new(r"(?i)\bContent-Length: (\d+)").expect("a pattern");
    let head = if body.is_empty() {
        head.into_owned()
    } else {
        length
            .replace(&head, |found: &regex::Captures| {
                if found[1].parse::<usize>().ok() == Some(body.len()) {
                    "Content-Length: <ok>".to_string()
                } else {
                    format!("Content-Length: {} for a body of {}", &found[1], body.len())
                }
            })
            .into_owned()
    };
    normalize(&[head.as_bytes(), b"\r\n\r\n", body].concat())
}

type Tree = BTreeMap<String, String>;

/// The files and folders under `root`, contents normalized (a digest past 4 KiB).
fn tree(root: &str) -> Tree {
    fn walk(root: &Path, path: &Path, out: &mut Tree) {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let full = entry.path();
            let rel = full
                .strip_prefix(root)
                .expect("under the root")
                .to_string_lossy()
                .into_owned();
            if rel == ".git" || rel == ".explainer/cache" {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&full) else {
                continue;
            };
            let mode = meta.permissions().mode() & 0o7777;
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(&full).expect("a link");
                out.insert(rel, format!("link {}", target.display()));
            } else if meta.is_dir() {
                out.insert(rel, format!("dir {mode:o}"));
                walk(root, &full, out);
            } else {
                let text = normalize(&std::fs::read(&full).unwrap_or_default());
                let content = if text.len() <= 4096 {
                    text
                } else {
                    Sha256::digest(text.as_bytes())
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect()
                };
                out.insert(rel, format!("file {mode:o} {content}"));
            }
        }
    }
    let mut found = Tree::new();
    walk(Path::new(root), Path::new(root), &mut found);
    // paths hold UUIDs too (revision runs, proposals): normalized, in the order of path and content, numbered
    // when two become one
    let mut pairs: Vec<(String, String)> = found
        .into_iter()
        .map(|(path, entry)| (normalize(path.as_bytes()), entry))
        .collect();
    pairs.sort();
    let mut out = Tree::new();
    for (path, entry) in pairs {
        let mut key = path.clone();
        let mut n = 1;
        while out.contains_key(&key) {
            n += 1;
            key = format!("{path} #{n}");
        }
        out.insert(key, entry);
    }
    out
}

// ─── HTTP ───────────────────────────────────────────────────────────────────────────────────────

/// What a scenario knows while it runs: the server's port, and what earlier answers held.
#[derive(Default)]
struct State {
    dir: String,
    port: u16,
    etag: Option<String>,
    token: Option<String>,
    bundle: Option<Value>,
    export: Option<Value>,
    /// The `job` of the last answer that held one.
    job: Option<Value>,
    /// The `review` of the last answer that held one.
    review: Option<Value>,
}

/// A request: a method, a target, headers and a body; `Content-Length` and `Host` are added unless given.
struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
}

fn request(method: &str, target: &str) -> Request {
    Request {
        method: method.to_string(),
        target: target.to_string(),
        headers: Vec::new(),
        body: None,
    }
}

impl Request {
    fn header(mut self, name: &str, value: &str) -> Request {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    fn json(self, body: &Value) -> Request {
        self.header("Content-Type", "application/json")
            .text(&body.to_string())
    }

    fn text(mut self, body: &str) -> Request {
        self.body = Some(body.as_bytes().to_vec());
        self
    }

    fn bytes(&self, port: u16) -> Vec<u8> {
        let mut head = format!("{} {} HTTP/1.1\r\n", self.method, self.target);
        let has = |name: &str| {
            self.headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case(name))
        };
        if !has("host") {
            head.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
        }
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        if !has("connection") {
            head.push_str("Connection: close\r\n");
        }
        if let Some(body) = &self.body {
            if !has("content-length") && !has("transfer-encoding") {
                head.push_str(&format!("Content-Length: {}\r\n", body.len()));
            }
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend(self.body.iter().flatten());
        bytes
    }
}

/// Sends `bytes` on a new connection and reads until the server closes it.
fn exchange(port: u16, bytes: &[u8]) -> Vec<u8> {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return b"<refused>".to_vec();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let written = stream.write_all(bytes);
    let mut answer = Vec::new();
    match stream.read_to_end(&mut answer) {
        Ok(_) => {}
        Err(_) if !answer.is_empty() => {}
        Err(error) => {
            answer = format!(
                "<{:?} after write {:?}>",
                error.kind(),
                written.err().map(|e| e.kind())
            )
            .into_bytes()
        }
    }
    answer
}

/// The body of an answer, parsed when it is JSON.
fn body_json(answer: &[u8]) -> Option<Value> {
    let at = answer.windows(4).position(|window| window == b"\r\n\r\n")?;
    serde_json::from_slice(&answer[at + 4..]).ok()
}

fn header_of(answer: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(answer);
    let head = text.split("\r\n\r\n").next()?;
    head.split("\r\n").find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

type Build = Box<dyn Fn(&State) -> Option<Vec<u8>> + Send + Sync>;

/// One step of a scenario.
enum Step {
    /// Raw bytes to send, built when the step runs (`None` skips it).
    Http(&'static str, Build),
    /// `GET <path>` until `job.state` is one of the states: only the last answer is compared.
    Poll(String, &'static [&'static str]),
    /// The same CLI, run in the repository while the server runs.
    Cli(Vec<String>),
    /// A file of the repository written, or (with `None`) removed.
    File(String, Option<String>),
    /// Waits (up to 30 s) until a JSON file of the repository holds a value in a field; nothing is recorded.
    Wait(String, &'static str, &'static str),
}

fn http(label: &'static str, make: impl Fn(&State) -> Request + Send + Sync + 'static) -> Step {
    Step::Http(
        label,
        Box::new(move |state| Some(make(state).bytes(state.port))),
    )
}

fn http_if(
    label: &'static str,
    make: impl Fn(&State) -> Option<Request> + Send + Sync + 'static,
) -> Step {
    Step::Http(
        label,
        Box::new(move |state| make(state).map(|request| request.bytes(state.port))),
    )
}

fn raw(label: &'static str, make: impl Fn(u16) -> Vec<u8> + Send + Sync + 'static) -> Step {
    Step::Http(label, Box::new(move |state| Some(make(state.port))))
}

fn cli(argv: &[&str]) -> Step {
    Step::Cli(argv.iter().map(|arg| (*arg).to_string()).collect())
}

/// How a scenario knows that its server is up.
#[derive(Clone, Copy, PartialEq)]
enum Ready {
    /// `... at http://127.0.0.1:<port>/` on stdout, or `"url"` with `--json`.
    Stdout,
    /// `.explainer/service/instance.json` says `running`.
    Instance,
}

struct Scenario {
    corpus: String,
    label: String,
    /// The repository the run starts from; each run gets a fresh copy of it at `work`.
    base: String,
    work: String,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    ready: Ready,
    steps: Vec<Step>,
    /// A file the fake `claude` writes, compared after the run.
    capture: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cli {
    Rust,
    Node,
}

/// The CLI with a small environment: what a run sees is the same for both, and none of this machine's.
fn command(cli: Cli, script: &str) -> Command {
    let mut command = match cli {
        Cli::Rust => Command::new(env!("CARGO_BIN_EXE_xpl")),
        Cli::Node => {
            let mut command = Command::new("node");
            command.arg(script);
            command
        }
    };
    command.env_clear();
    for name in ["PATH", "HOME", "TMPDIR", "LANG"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// What a run gives: labelled parts to compare.
type Record = Vec<(String, String)>;

fn copy_tree(from: &str, to: &str) {
    let _ = std::fs::remove_dir_all(to);
    let status = Command::new("cp")
        .args(["-a", from, to])
        .status()
        .expect("cp runs");
    assert!(status.success(), "cp -a {from} {to}");
}

/// A pipe read on a thread, into a buffer the test can look at while the process runs.
#[derive(Clone)]
struct Drained {
    bytes: Arc<Mutex<Vec<u8>>>,
    done: Arc<std::sync::atomic::AtomicBool>,
}

fn drain(mut pipe: impl Read + Send + 'static) -> Drained {
    let drained = Drained {
        bytes: Arc::default(),
        done: Arc::default(),
    };
    let sink = drained.clone();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            sink.bytes
                .lock()
                .expect("the buffer")
                .extend_from_slice(&chunk[..n]);
        }
        sink.done.store(true, Ordering::SeqCst);
    });
    drained
}

impl Drained {
    fn now(&self) -> Vec<u8> {
        self.bytes.lock().expect("the buffer").clone()
    }

    /// All of it, once the pipe has closed (or 5 s have passed).
    fn all(&self) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.done.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.now()
    }
}

fn wait_exit(child: &mut Child, limit: Duration) -> Option<i32> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status.code().unwrap_or(-1));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn run_scenario(cli: Cli, script: &str, scenario: &Scenario) -> Record {
    copy_tree(&scenario.base, &scenario.work);
    if let Some(capture) = &scenario.capture {
        let _ = std::fs::remove_file(capture);
    }
    let mut record = Record::new();
    let mut child = command(cli, script)
        .args(&scenario.argv)
        .current_dir(&scenario.work)
        .envs(scenario.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the server starts");
    let out = drain(child.stdout.take().expect("stdout"));
    let err = drain(child.stderr.take().expect("stderr"));
    let url = Regex::new(r"http://127\.0\.0\.1:(\d+)/").expect("a pattern");
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut state = State {
        dir: scenario.work.clone(),
        ..State::default()
    };
    let instance_file = format!("{}/.explainer/service/instance.json", scenario.work);
    while Instant::now() < deadline {
        // `--background` ends once the service is up: look once more after the process is gone
        let ended = matches!(child.try_wait(), Ok(Some(_)));
        let found = match scenario.ready {
            Ready::Stdout => {
                let text = String::from_utf8_lossy(&out.now()).into_owned();
                url.captures(&text)
                    .map(|found| (found[1].parse().unwrap_or(0), None))
            }
            Ready::Instance => std::fs::read_to_string(&instance_file)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .filter(|instance| instance["state"] == "running")
                .and_then(|instance| {
                    let port = url.captures(instance["url"].as_str()?)?[1].parse().ok()?;
                    Some((port, instance["token"].as_str().map(str::to_string)))
                }),
        };
        if let Some((port, token)) = found {
            state.port = port;
            state.token = token;
            break;
        }
        if ended {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if state.port != 0 {
        for (at, step) in scenario.steps.iter().enumerate() {
            match step {
                Step::Http(label, build) => {
                    let Some(bytes) = build(&state) else {
                        continue;
                    };
                    let answer = exchange(state.port, &bytes);
                    remember(&mut state, &bytes, &answer);
                    record.push((format!("{at} {label}"), normalize_answer(&answer)));
                }
                Step::Poll(path, states) => {
                    let limit = Instant::now() + Duration::from_secs(60);
                    let mut answer;
                    loop {
                        let bytes = request("GET", path).bytes(state.port);
                        answer = exchange(state.port, &bytes);
                        let done = !answer.starts_with(b"HTTP/1.1 200")
                            || body_json(&answer).is_some_and(|body| {
                                states.iter().any(|s| body["job"]["state"] == *s)
                            });
                        if done || Instant::now() >= limit {
                            remember(&mut state, &bytes, &answer);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    record.push((format!("{at} poll {path}"), normalize_answer(&answer)));
                }
                Step::Cli(argv) => {
                    let output = command(cli, script)
                        .args(argv)
                        .current_dir(&scenario.work)
                        .envs(scenario.env.iter().map(|(name, value)| (name, value)))
                        .stdin(Stdio::null())
                        .output()
                        .expect("the command runs");
                    let mut out = normalize(&output.stdout);
                    if argv.get(1).is_some_and(|action| action == "resume") {
                        // the watcher starts on its own: TypeScript's on the next tick, Rust's on a thread, so
                        // the state right after a resume is `paused` or already `pending`
                        out = RESUMING.replace_all(&out, "watch <resuming>:").into_owned();
                    }
                    record.push((
                        format!("{at} xpl {}", argv.join(" ")),
                        format!(
                            "exit {:?}\n{out}\n--- stderr\n{}",
                            output.status.code(),
                            normalize(&output.stderr)
                        ),
                    ));
                }
                Step::Wait(path, field, value) => {
                    let limit = Instant::now() + Duration::from_secs(30);
                    let file = format!("{}/{path}", scenario.work);
                    while Instant::now() < limit {
                        let text = std::fs::read_to_string(&file).unwrap_or_default();
                        if serde_json::from_str::<Value>(&text)
                            .is_ok_and(|json| json[*field] == *value)
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
                Step::File(path, text) => {
                    let full = format!("{}/{path}", scenario.work);
                    match text {
                        Some(text) => {
                            write_file(&scenario.work, path, text);
                        }
                        None => {
                            let _ = std::fs::remove_file(full);
                        }
                    }
                }
            }
        }
        // a step may have stopped the server already (`service stop`, `/api/service/stop`)
        if let Ok(None) = child.try_wait() {
            if scenario.ready == Ready::Instance {
                let _ = wait_exit(&mut child, Duration::from_millis(300));
            }
        }
        if let Ok(None) = child.try_wait() {
            // SAFETY: a plain kill(2) of the child this test started
            unsafe {
                kill(child.id() as i32, 15);
            }
        }
    } else {
        record.push(("start".to_string(), "no server came up".to_string()));
    }
    let code = wait_exit(&mut child, Duration::from_secs(30));
    record.push(("exit".to_string(), format!("{code:?}")));
    record.push(("stdout".to_string(), normalize(&out.all())));
    record.push(("stderr".to_string(), normalize(&err.all())));
    if let Some(capture) = &scenario.capture {
        record.push((
            "claude".to_string(),
            normalize(&std::fs::read(capture).unwrap_or_default()),
        ));
    }
    for (path, entry) in tree(&scenario.work) {
        record.push((format!("file {path}"), entry));
    }
    record
}

fn remember(state: &mut State, sent: &[u8], answer: &[u8]) {
    if let Some(etag) = header_of(answer, "etag") {
        state.etag = Some(etag);
    }
    let body = body_json(answer);
    let target = String::from_utf8_lossy(sent)
        .split(' ')
        .nth(1)
        .unwrap_or_default()
        .to_string();
    if answer.starts_with(b"HTTP/1.1 200") && body.is_some() {
        if target == "/api/bundle" {
            state.bundle = body.clone();
        } else if target == "/api/export" {
            state.export = body.clone();
        }
    }
    if let Some(job) = body
        .as_ref()
        .map(|body| &body["job"])
        .filter(|job| job.is_object())
    {
        state.job = Some(job.clone());
    }
    if let Some(review) = body
        .as_ref()
        .map(|body| &body["review"])
        .filter(|r| r.is_object())
    {
        state.review = Some(review.clone());
    }
}

// ─── The scenarios ──────────────────────────────────────────────────────────────────────────────

/// Index model and explainer of a bundle the server sent.
fn bundle_parts(bundle: &Value) -> Option<(Explainer, SymbolIndex)> {
    let explainer = Explainer(bundle.get("explainer")?.as_object()?.clone());
    let index: SymbolIndex = serde_json::from_value(bundle.get("index")?.clone()).ok()?;
    Some((explainer, index))
}

fn version_of(state: &State) -> Option<Value> {
    let (explainer, index) = bundle_parts(state.bundle.as_ref()?)?;
    serde_json::to_value(artifact_identity(&explainer, &index)).ok()
}

fn attachment(dir: &str, guide: &str) -> String {
    let root = std::fs::canonicalize(dir)
        .expect("the root")
        .to_string_lossy()
        .into_owned();
    let text =
        json!({ "root": root, "guide": format!(".explainer/{guide}.explainer.json") }).to_string();
    encode_uri_component(&text)
}

/// `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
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
            | b')' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn ids(guide: &Value, field: &str) -> Vec<String> {
    guide[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["id"].as_str().map(str::to_string))
        .collect()
}

/// The requests of `xpl view <guide>`: every route, good and bad input, in an order that also edits.
fn view_steps(
    guide_name: &str,
    guide: &Value,
    files: &[String],
    others: &[String],
    big: bool,
) -> Vec<Step> {
    let name = guide_name.to_string();
    let views = ids(guide, "views");
    let tours = ids(guide, "tours");
    let nodes = ids(guide, "nodes");
    let view = views
        .first()
        .cloned()
        .unwrap_or_else(|| "view:none".to_string());
    let tour = tours
        .first()
        .cloned()
        .unwrap_or_else(|| "tour:none".to_string());
    let node = nodes
        .iter()
        .find(|id| id.starts_with("file:"))
        .or(nodes.first())
        .cloned()
        .unwrap_or_else(|| "file:none".to_string());
    let file = files.first().cloned().unwrap_or_default();
    let base = file.rsplit('/').next().unwrap_or_default().to_string();
    let mut steps = vec![
        http("page", |_| request("GET", "/")),
        http("page head", |_| request("HEAD", "/")),
        http("index.html", |_| request("GET", "/index.html")),
        http("page of no guide", |_| request("GET", "/?guide=nope")),
        http("bundle", |_| request("GET", "/api/bundle")),
        http("bundle head", |_| request("HEAD", "/api/bundle")),
        http("bundle post", |_| {
            request("POST", "/api/bundle").json(&json!({}))
        }),
        http("bundle delete", |_| request("DELETE", "/api/bundle")),
        http("export", |_| request("GET", "/api/export")),
        http("guides", |_| request("GET", "/api/guides")),
        http("guides post", |_| {
            request("POST", "/api/guides").json(&json!({}))
        }),
        http("guide ../", |_| request("GET", "/api/guides?id=../x")),
        http("guide nope", |_| request("GET", "/api/guides?id=nope")),
        http("live", |_| request("GET", "/api/live")),
        http("explainer", |_| request("GET", "/api/explainer")),
        http("explainer again", |state| {
            request("GET", "/api/explainer")
                .header("If-None-Match", state.etag.as_deref().unwrap_or("\"none\""))
        }),
        http("explainer other etag", |_| {
            request("GET", "/api/explainer").header("If-None-Match", "\"0\"")
        }),
        http("file without path", |_| request("GET", "/api/file")),
        http("base-file", |_| {
            request("GET", "/api/base-file?path=src/x.ts")
        }),
        http("base-file without path", |_| {
            request("GET", "/api/base-file")
        }),
        http("requests", |_| request("GET", "/api/requests")),
        http("requests head", |_| request("HEAD", "/api/requests")),
        http("favicon", |_| request("GET", "/favicon.ico")),
        http("no route", |_| request("GET", "/api/nope")),
        http("watch", |_| request("GET", "/api/watch")),
        http("jobs", |_| request("GET", "/api/jobs")),
        http("answers", |_| {
            request("POST", "/api/answers").json(&json!({}))
        }),
        http("service", |_| request("GET", "/api/service")),
        http("views get", |_| request("GET", "/api/views/view:x")),
        http("tours get", |_| request("GET", "/api/tours/tour:x")),
        http("evil host", |_| {
            request("GET", "/api/bundle").header("Host", "evil.example")
        }),
        http("localhost", |state| {
            request("GET", "/api/requests").header("Host", &format!("localhost:{}", state.port))
        }),
        raw("no host", |_| {
            b"GET /api/requests HTTP/1.1\r\nConnection: close\r\n\r\n".to_vec()
        }),
        raw("garbage", |_| b"BLAH\r\n\r\n".to_vec()),
        raw("http/1.0", |port| {
            format!("GET /api/requests HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n").into_bytes()
        }),
        raw("keep-alive pair", |port| {
            format!(
                "GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\nGET /api/requests HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            )
            .into_bytes()
        }),
        http("bad attachment query", |_| {
            request("GET", "/api/bundle?attachment=%7Bbad")
        }),
        http("bad attachment header", |_| {
            request("GET", "/api/guides").header("X-Xpl-Attachment", "%E0%A4%A")
        }),
        http("malformed url", |_| request("GET", "//x/../%zz")),
    ];
    for other in others {
        let preview = other.clone();
        steps.push(http("guide preview", move |_| {
            request("GET", &format!("/api/guides?id={preview}"))
        }));
        let other = other.clone();
        steps.push(http("page of a guide", move |_| {
            request("GET", &format!("/?guide={other}"))
        }));
    }
    {
        let name = name.clone();
        steps.push(http("guides attached", move |state| {
            request("GET", "/api/guides").header("X-Xpl-Attachment", &attachment(&state.dir, &name))
        }));
        steps.push(http("guides of another attachment", move |state| {
            request("GET", "/api/guides")
                .header("X-Xpl-Attachment", &attachment(&state.dir, "different"))
        }));
    }
    for (at, file) in files.iter().enumerate() {
        if big && at >= 3 {
            break;
        }
        let file = file.clone();
        steps.push(http("file", move |_| {
            request("GET", &format!("/api/file?path={file}"))
        }));
    }
    for bad in [
        "../secret.txt",
        "src/../src/queue.ts",
        "%2e%2e/%2e%2e/etc/passwd",
        "..%2f..%2fetc%2fpasswd",
        "/etc/passwd",
        "src\\queue.ts",
        "src/queue.ts%00",
        "",
        "%zz",
        ".explainer/x.json",
        "package-lock.json",
        "src/nope.ts",
    ] {
        steps.push(http("bad file", move |_| {
            request("GET", &format!("/api/file?path={bad}"))
        }));
    }
    steps.push(http("file suggestions", move |_| {
        request("GET", &format!("/api/file?path={base}"))
    }));
    let _ = file;

    // feedback requests: legacy, the viewer's shape, bad ones, a bound one twice
    let element = node.clone();
    steps.push(http("request", move |_| {
        request("POST", "/api/requests")
            .json(&json!({ "elementId": element, "note": "why a loop?" }))
    }));
    let element = node.clone();
    let shown = view.clone();
    steps.push(http("request of the viewer", move |_| {
        request("POST", "/api/requests")
            .json(&json!({ "kind": "expand", "id": element, "view": shown, "label": "Label" }))
    }));
    for bad in [
        json!({}),
        json!({ "elementId": "" }),
        json!({ "elementId": 5 }),
        json!({ "elementId": "x", "note": 3 }),
        json!({ "kind": 5, "id": "x" }),
        json!({ "kind": "nope", "id": "x" }),
        json!({ "elementId": "x".repeat(501) }),
        json!({ "elementId": "x", "view": "v".repeat(201) }),
        json!([1]),
        json!({ "context": 1 }),
        json!({ "outcome": {} , "elementId": "x" }),
    ] {
        steps.push(http("bad request", move |_| {
            request("POST", "/api/requests").json(&bad)
        }));
    }
    steps.push(http("request not json", |_| {
        request("POST", "/api/requests")
            .header("Content-Type", "application/json")
            .text("{")
    }));
    steps.push(http("request as text", |_| {
        request("POST", "/api/requests").text("{}")
    }));
    steps.push(http("request cross-origin", |_| {
        request("POST", "/api/requests")
            .header("Origin", "http://evil.example")
            .json(&json!({ "elementId": "file:src/queue.ts" }))
    }));
    steps.push(http("request same origin", |state| {
        request("POST", "/api/requests")
            .header("Origin", &format!("http://127.0.0.1:{}", state.port))
            .json(&json!({ "elementId": "file:src/queue.ts" }))
    }));
    steps.push(http("bundle before bound requests", |_| {
        request("GET", "/api/bundle")
    }));
    for (id, explainer) in [
        ("r1", name.as_str()),
        ("r2", name.as_str()),
        ("r3", "other"),
    ] {
        let element = node.clone();
        let explainer = explainer.to_string();
        steps.push(http_if("bound request", move |state| {
            let context = version_of(state)?;
            let at = "2026-10-04T12:00:00.000Z";
            Some(request("POST", "/api/requests").json(&json!({
                "id": id,
                "elementId": element,
                "kind": "explain",
                "note": "Does a timeout count as a failed attempt?",
                "explainer": explainer,
                "at": at,
                "context": context,
                "outcome": { "revision": 0, "status": "pending", "reason": "Awaiting a revision pass.", "at": at },
            })))
        }));
    }
    steps.push(http("requests after", |_| request("GET", "/api/requests")));

    // views
    let v = view.clone();
    steps.push(http("view title", move |_| {
        request("PUT", &format!("/api/views/{v}")).json(&json!({ "title": "Edited title" }))
    }));
    let v = encode_uri_component(&view);
    steps.push(http("view encoded", move |_| {
        request("PUT", &format!("/api/views/{v}")).json(&json!({ "layout": {} }))
    }));
    let v = view.clone();
    for (label, body) in [
        ("view bad include", r#"{"include":["file:src/nope.ts"]}"#),
        ("view other id", r#"{"id":"view:other"}"#),
        ("view array", "[1]"),
        ("view not json", "{"),
        (
            "view bad stubs",
            r#"{"type":"graph","stubs":{"mode":"loud"}}"#,
        ),
        (
            "view hidden ghost",
            r#"{"type":"graph","hidden":["ghost:rest:file:src/nope.ts"]}"#,
        ),
    ] {
        let v = v.clone();
        steps.push(http(label, move |_| {
            request("PUT", &format!("/api/views/{v}"))
                .header("Content-Type", "application/json")
                .text(body)
        }));
    }
    let file_node = node.clone();
    steps.push(http("new view", move |_| {
        request("PUT", "/api/views/view:mine")
            .json(&json!({ "type": "graph", "title": "Mine", "include": [file_node] }))
    }));
    steps.push(http("view as text", |_| {
        request("PUT", "/api/views/view:x").text("{}")
    }));
    steps.push(http("view cross-origin", |_| {
        request("PUT", "/api/views/view:x")
            .header("Origin", "http://evil.example")
            .json(&json!({}))
    }));
    steps.push(http("view bad escape", |_| {
        request("PUT", "/api/views/%E0%A4%A").json(&json!({}))
    }));
    steps.push(http("view no id", |_| {
        request("PUT", "/api/views/").json(&json!({}))
    }));
    steps.push(http("view long id", |_| {
        request("PUT", &format!("/api/views/{}", "v".repeat(201))).json(&json!({}))
    }));
    let v = view.clone();
    steps.push(http("view chunked", move |_| {
        request("PUT", &format!("/api/views/{v}"))
            .header("Content-Type", "application/json")
            .header("Transfer-Encoding", "chunked")
            .text("5\r\n{\"lay\r\nA\r\nout\":{}}  \r\n0\r\n\r\n")
    }));
    let v = view.clone();
    steps.push(http("view too large", move |_| {
        let pad = "x".repeat(9 * 1024 * 1024);
        request("PUT", &format!("/api/views/{v}")).json(&json!({ "layout": { "pad": pad } }))
    }));

    // tours
    let t = tour.clone();
    steps.push(http("tour rename", move |_| {
        request("PUT", &format!("/api/tours/{t}")).json(&json!({ "title": "Renamed" }))
    }));
    let v = view.clone();
    steps.push(http("new tour", move |_| {
        request("PUT", "/api/tours/tour:mine").json(&json!({
            "title": "Mine",
            "steps": [{ "id": "t1", "view": v, "focus": [], "note": "Just the view." }],
        }))
    }));
    let t = tour.clone();
    let v = view.clone();
    for (label, id, body) in [
        (
            "tour bad view",
            t.clone(),
            json!({ "steps": [{ "id": "t1", "view": "view:nope", "focus": [] }] }),
        ),
        (
            "tour bad focus",
            t.clone(),
            json!({ "steps": [{ "id": "t1", "view": v, "focus": ["grp:nope"] }] }),
        ),
        (
            "tour duplicate",
            t.clone(),
            json!({ "steps": [{ "id": "t1", "view": v, "focus": [] }, { "id": "t1", "view": v, "focus": [] }] }),
        ),
        (
            "tour bad anchor",
            t.clone(),
            json!({ "steps": [{ "id": "t1", "view": v, "focus": [], "code": [{ "file": "src/nope.ts", "role": "definition" }] }] }),
        ),
        (
            "tour no steps",
            "tour:fresh".to_string(),
            json!({ "title": "No steps" }),
        ),
        (
            "tour empty steps",
            "tour:fresh".to_string(),
            json!({ "steps": [] }),
        ),
        (
            "tour bad id",
            "mine".to_string(),
            json!({ "title": "Bad id", "steps": [] }),
        ),
        ("tour other id", t.clone(), json!({ "id": "tour:other" })),
        ("tour array", t.clone(), json!([1])),
        ("tour no id", String::new(), json!({ "title": "x" })),
    ] {
        steps.push(http(label, move |_| {
            request("PUT", &format!("/api/tours/{id}")).json(&body)
        }));
    }

    // reviews
    steps.push(http("export before review", |_| {
        request("GET", "/api/export")
    }));
    steps.push(http_if("review", |state| {
        let (explainer, index) = bundle_parts(state.export.as_ref()?)?;
        let dir = state.dir.clone();
        let texts =
            TextCache::new(move |path| std::fs::read_to_string(format!("{dir}/{path}")).ok());
        let scope = json!({ "content": "all", "source": "repository" });
        let fingerprint =
            review_fingerprint(&explainer, &IndexModel::new(index), &texts, &scope).ok()?;
        Some(request("PUT", "/api/review").json(&json!({ "review": {
            "reviewer": "Ada",
            "reviewedAt": "2026-10-04T12:00:00Z",
            "scope": scope,
            "omissions": ["No runtime tests were run."],
            "fingerprint": fingerprint,
        } })))
    }));
    for (label, body) in [
        (
            "review and more",
            json!({ "review": null, "title": "Bypass user patch" }),
        ),
        ("review missing", json!({})),
        ("review bad", json!({ "review": { "reviewer": 1 } })),
        ("review cleared", json!({ "review": null })),
    ] {
        steps.push(http(label, move |_| {
            request("PUT", "/api/review").json(&body)
        }));
    }

    // bounded user edits
    steps.push(http("edits without attachment", |_| {
        request("PUT", "/api/edits").json(&json!({ "version": {}, "edits": [] }))
    }));
    {
        let name = name.clone();
        steps.push(http("edits of another guide", move |state| {
            request("PUT", "/api/edits")
                .header("X-Xpl-Attachment", &attachment(&state.dir, "other"))
                .json(&json!({ "version": {}, "edits": [] }))
        }));
        let n = name.clone();
        steps.push(http("edits bad body", move |state| {
            request("PUT", "/api/edits")
                .header("X-Xpl-Attachment", &attachment(&state.dir, &n))
                .json(&json!({ "edits": [] }))
        }));
        let n = name.clone();
        steps.push(http("edits stale", move |state| {
            request("PUT", "/api/edits")
                .header("X-Xpl-Attachment", &attachment(&state.dir, &n))
                .json(
                    &json!({ "version": { "explainerHash": "x", "sourceHash": "y" }, "edits": [] }),
                )
        }));
        steps.push(http("bundle before edits", |_| {
            request("GET", "/api/bundle")
        }));
        let n = name.clone();
        steps.push(http_if("edits none", move |state| {
            Some(
                request("PUT", "/api/edits")
                    .header("X-Xpl-Attachment", &attachment(&state.dir, &n))
                    .json(&json!({ "version": version_of(state)?, "edits": [] })),
            )
        }));
        let n = name.clone();
        let target = node.clone();
        steps.push(http_if("edit", move |state| {
            let (explainer, index) = bundle_parts(state.bundle.as_ref()?)?;
            let mut after = JsonMap::new();
            after.insert("summary".into(), json!("Corrected summary."));
            let edit = make_user_edit(
                &explainer,
                &IndexModel::new(index),
                EditCollection::Nodes,
                &target,
                &after,
            )
            .ok()?;
            Some(
                request("PUT", "/api/edits")
                    .header("X-Xpl-Attachment", &attachment(&state.dir, &n))
                    .json(&json!({ "version": version_of(state)?, "edits": [edit.to_value()] })),
            )
        }));
        let n = name.clone();
        let target = node.clone();
        steps.push(http_if("edit with the old version", move |state| {
            Some(
                request("PUT", "/api/edits")
                    .header("X-Xpl-Attachment", &attachment(&state.dir, &n))
                    .json(&json!({ "version": version_of(state)?, "edits": [{
                        "collection": "nodes", "id": target, "before": {}, "after": { "summary": "x" },
                    }] })),
            )
        }));
        steps.push(http("bundle after edits", |_| {
            request("GET", "/api/bundle")
        }));
        let n = name.clone();
        let target = node.clone();
        steps.push(http_if("edit of provenance", move |state| {
            Some(
                request("PUT", "/api/edits")
                    .header("X-Xpl-Attachment", &attachment(&state.dir, &n))
                    .json(&json!({ "version": version_of(state)?, "edits": [{
                        "collection": "nodes", "id": target, "before": {}, "after": { "provenance": { "origin": "llm" } },
                    }] })),
            )
        }));
    }
    steps.push(http("explainer after edits", |state| {
        request("GET", "/api/explainer")
            .header("If-None-Match", state.etag.as_deref().unwrap_or("\"none\""))
    }));
    steps.push(http("bundle at the end", |_| request("GET", "/api/bundle")));
    steps
}

/// A fake `claude`: records its argv, env, cwd and prompt (one JSON line per run), and answers. A file
/// `fail` next to it makes it fail as a rate-limited Claude.
fn fake_claude(tooling: &str) -> String {
    let script = r#"#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
const here = path.dirname(process.argv[1]);
const args = process.argv.slice(2);
const prompt = fs.readFileSync(0, 'utf8');
const env = Object.fromEntries(Object.entries(process.env).sort(([a], [b]) => (a < b ? -1 : 1)));
fs.appendFileSync(path.join(here, 'capture.jsonl'), JSON.stringify({ args, env, cwd: process.cwd(), prompt }) + '\n');
if (fs.existsSync(path.join(here, 'fail'))) { console.error('Rate limit 429'); process.exit(2); }
const output = JSON.parse(prompt.match(/^Output: (.+)$/m)[1]);
if (output.endsWith('/answer.json')) {
  const input = JSON.parse(fs.readFileSync('input.json', 'utf8'));
  const source = input.sources.find((s) => s.side === 'head') ?? input.sources[0];
  fs.writeFileSync(output, JSON.stringify({ text: 'Queue holds pending jobs.', references: source ? [{ file: source.file, side: source.side, fromLine: 1, toLine: 1, quote: source.text.split(/\r?\n/)[0] }] : [] }));
} else {
  const id = prompt.match(/"id": "([^"]+)"/)?.[1] ?? 'r1';
  fs.writeFileSync(output, JSON.stringify([{ id: 'r1', patch: { nodes: [{ id: 'file:src/queue.ts', summary: 'Stores jobs until a worker claims them.' }] } }]));
}
console.log(JSON.stringify({ type: 'result', is_error: false, result: 'Proposal written' }));
"#;
    let file = write_file(tooling, "claude", script);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    file
}

/// An installed skill that `verify_skill` accepts.
fn skill_dir(tooling: &str) -> String {
    let dir = format!("{tooling}/skill");
    let files = [
        ("SKILL.md", "Installed code-explainer instructions"),
        ("bin/xpl", "installed launcher"),
    ];
    let mut hashes = JsonMap::new();
    for (file, text) in files {
        write_file(&dir, file, text);
        let digest: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        hashes.insert(file.to_string(), json!(digest));
    }
    let node = Command::new("which")
        .arg("node")
        .output()
        .expect("which runs");
    let node = String::from_utf8_lossy(&node.stdout).trim().to_string();
    write_file(
        &dir,
        "xpl-install.json",
        &json!({ "version": "0.0.0", "cli": node, "files": hashes }).to_string(),
    );
    dir
}

const J1: &str = "00000000-0000-4000-8000-000000000001";
const J2: &str = "00000000-0000-4000-8000-000000000002";
const A1: &str = "00000000-0000-4000-8000-0000000000a1";

/// The requests of `xpl service start` with Claude as the backend: ownership, watch controls, jobs that
/// complete, fail, are retried, reviewed and fenced, and an answer; then `xpl service` while it runs.
fn service_steps(guide: &'static str) -> Vec<Step> {
    let bearer = |state: &State| format!("Bearer {}", state.token.clone().unwrap_or_default());
    let mut steps = vec![
        http("service without token", |_| request("GET", "/api/service")),
        http("service", move |state| {
            request("GET", "/api/service").header("Authorization", &bearer(state))
        }),
        http("service stop get", move |state| {
            request("GET", "/api/service/stop").header("Authorization", &bearer(state))
        }),
        http("watch", |_| request("GET", "/api/watch")),
        http("watch pause", move |state| {
            request("POST", "/api/watch")
                .header("Authorization", &bearer(state))
                .json(&json!({ "action": "pause" }))
        }),
        http("watch bogus", |_| {
            request("POST", "/api/watch").json(&json!({ "action": "bogus" }))
        }),
        http("watch unattached", |_| {
            request("POST", "/api/watch").json(&json!({ "action": "pause" }))
        }),
        http("watch other instance", |state| {
            request("POST", "/api/watch")
                .header("X-Xpl-Attachment", &attachment(&state.dir, guide))
                .json(&json!({ "action": "pause", "instanceId": "x" }))
        }),
        http("jobs", |_| request("GET", "/api/jobs")),
        http("answers", |_| request("GET", "/api/answers")),
        http("jobs bad keys", |_| {
            request("POST", "/api/jobs").json(&json!({ "x": 1 }))
        }),
        http("jobs bad id", |_| {
            request("POST", "/api/jobs").json(&json!({ "id": "x", "selectedRequestIds": [] }))
        }),
        http("answers bad keys", |_| {
            request("POST", "/api/answers").json(&json!({ "x": 1 }))
        }),
        http("job nope", |_| request("GET", &format!("/api/jobs/{J2}"))),
        http("job route", |_| request("GET", "/api/jobs/a/b/c")),
        http("bundle", |_| request("GET", "/api/bundle")),
    ];
    for (id, kind) in [("r1", "correct"), ("q1", "explain")] {
        steps.push(http_if("bound request", move |state| {
            let context = version_of(state)?;
            let at = "2026-10-04T12:00:00.000Z";
            Some(request("POST", "/api/requests").json(&json!({
                "id": id,
                "elementId": "file:src/queue.ts",
                "kind": kind,
                "note": "Explain the queued job.",
                "explainer": guide,
                "at": at,
                "context": context,
                "outcome": { "revision": 0, "status": "pending", "reason": "Awaiting a revision pass.", "at": at },
            })))
        }));
    }
    steps.extend([
        http("job", |_| request("POST", "/api/jobs").json(&json!({ "id": J1, "selectedRequestIds": ["r1"] }))),
        Step::Poll(format!("/api/jobs/{J1}"), &["completed", "failed"]),
        http("job again", |_| request("POST", "/api/jobs").json(&json!({ "id": J1, "selectedRequestIds": ["r1"] }))),
        // before the proposal is accepted: an answer needs the guide the reader asked about
        http("answer", |_| request("POST", "/api/answers").json(&json!({ "id": A1, "requestId": "q1" }))),
        Step::Poll(format!("/api/answers/{A1}"), &["completed", "failed"]),
        http("answers list", |_| request("GET", "/api/answers")),
        http("jobs list", |_| request("GET", "/api/jobs")),
        http_if("review get", |state| {
            let attempt = state.job.as_ref()?["owner"]["attemptId"].as_str()?.to_string();
            Some(request("GET", &format!("/api/jobs/{J1}/review?attemptId={attempt}")))
        }),
        http("job by poll", |_| request("GET", &format!("/api/jobs/{J1}"))),
        http_if("review decide", |state| {
            let attempt = state.job.as_ref()?["owner"]["attemptId"].as_str()?.to_string();
            Some(request("POST", &format!("/api/jobs/{J1}/review")).json(&json!({
                "attemptId": attempt,
                "decisions": [{ "id": "r1", "status": "addressed", "reason": "Checked the proposal." }],
            })))
        }),
        http_if("accept", |state| {
            let attempt = state.job.as_ref()?["owner"]["attemptId"].as_str()?.to_string();
            let token = state.review.as_ref()?["reviewToken"].as_str()?.to_string();
            Some(request("POST", &format!("/api/jobs/{J1}/accept")).json(&json!({
                "attemptId": attempt,
                "reviewToken": token,
            })))
        }),
        http("accept get", |_| request("GET", &format!("/api/jobs/{J1}/accept"))),
        http("accept without token", |_| {
            request("POST", &format!("/api/jobs/{J1}/accept")).json(&json!({ "attemptId": "x" }))
        }),
        http("review bad", |_| request("POST", &format!("/api/jobs/{J1}/review")).json(&json!({}))),
        http("cancel with body", |_| {
            request("POST", &format!("/api/jobs/{J1}/cancel")).json(&json!({ "x": 1 }))
        }),
        http("supersede", |_| request("POST", &format!("/api/jobs/{J1}/supersede")).json(&json!({}))),
        Step::File("../tooling/fail".to_string(), Some("fail".to_string())),
        http("job that fails", |_| request("POST", "/api/jobs").json(&json!({ "id": J2, "selectedRequestIds": ["r1"] }))),
        Step::Poll(format!("/api/jobs/{J2}"), &["completed", "failed"]),
        Step::File("../tooling/fail".to_string(), None),
        http("retry wrong attempt", |_| {
            request("POST", &format!("/api/jobs/{J2}/retry")).json(&json!({ "expectedAttempt": 7 }))
        }),
        http("retry", |_| {
            request("POST", &format!("/api/jobs/{J2}/retry")).json(&json!({ "expectedAttempt": 1 }))
        }),
        Step::Poll(format!("/api/jobs/{J2}"), &["completed", "failed"]),
        http("cancel", |_| request("POST", &format!("/api/jobs/{J2}/cancel")).json(&json!({}))),
        http("answer of a correction", |_| {
            request("POST", "/api/answers").json(&json!({ "id": J2, "requestId": "r1" }))
        }),
        http("requests", |_| request("GET", "/api/requests")),
        cli(&["service", "status"]),
        cli(&["service", "status", "--json"]),
        cli(&["service", "pause"]),
        cli(&["service", "start", guide, "--port", "0"]),
        cli(&["service", "stop", "--json"]),
        cli(&["service", "status"]),
    ]);
    steps
}

// ─── Command lines ──────────────────────────────────────────────────────────────────────────────

/// A command line that ends by itself, run on a fresh copy of `base` at `work`.
struct Case {
    corpus: String,
    base: String,
    work: String,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    /// Files changed in the copy before the run: path, and the new text (`None` removes it).
    setup: Vec<(String, Option<String>)>,
}

fn run_case(cli: Cli, script: &str, case: &Case) -> Record {
    copy_tree(&case.base, &case.work);
    for (path, text) in &case.setup {
        match text {
            Some(text) => {
                write_file(&case.work, path, text);
            }
            None => {
                let _ = std::fs::remove_file(format!("{}/{path}", case.work));
            }
        }
    }
    let mut child = command(cli, script)
        .args(&case.argv)
        .current_dir(&case.work)
        .envs(case.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the command runs");
    let out = drain(child.stdout.take().expect("stdout"));
    let err = drain(child.stderr.take().expect("stderr"));
    let code = wait_exit(&mut child, Duration::from_secs(120));
    let mut record = vec![
        ("exit".to_string(), format!("{code:?}")),
        ("stdout".to_string(), normalize(&out.all())),
        ("stderr".to_string(), normalize(&err.all())),
    ];
    for (path, entry) in tree(&case.work) {
        record.push((format!("file {path}"), entry));
    }
    record
}

/// The command lines that end by themselves. `full`: also what `view` and `service` say before they serve, which
/// does not depend on the language of the repository.
fn cases_of(corpus: &Corpus, viewer: &str, work: &str, full: bool) -> Vec<Case> {
    let mut list = Vec::new();
    let mut add = |argv: &[&str], env: &[(&str, &str)], setup: &[(&str, Option<&str>)]| {
        let at = list.len();
        list.push(Case {
            corpus: corpus.name.clone(),
            base: corpus.dir.clone(),
            work: format!("{work}-{at}"),
            argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
            env: env
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
            setup: setup
                .iter()
                .map(|(path, text)| ((*path).to_string(), text.map(str::to_string)))
                .collect(),
        });
    };
    let viewer_env = [("XPL_VIEWER_HTML", viewer)];
    let names: Vec<String> = guides(&corpus.dir)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    if full {
        // view: what fails before it serves
        add(
            &["view", "ghost", "--no-open", "--port", "0"],
            &viewer_env,
            &[],
        );
        add(&["view", "--no-open", "--port", "0"], &viewer_env, &[]);
        add(&["view", "draft", "--port", "70000"], &viewer_env, &[]);
        add(&["view", "draft", "--port", "x"], &viewer_env, &[]);
        add(
            &["view", "draft", "--no-open", "--port", "0"],
            &[("XPL_VIEWER_HTML", "/no/such/viewer.html")],
            &[],
        );
        add(
            &[
                "view",
                "draft",
                "--no-open",
                "--port",
                "0",
                "--host",
                "999.1.1.1",
            ],
            &viewer_env,
            &[],
        );
        add(&["view", "draft", "extra"], &viewer_env, &[]);
        add(&["view", "--help"], &[], &[]);
        // service: everything but a start that serves
        for argv in [
            &["service"][..],
            &["service", "bogus"],
            &["service", "status"],
            &["service", "status", "--json"],
            &["service", "stop"],
            &["service", "stop", "--json"],
            &["service", "pause"],
            &["service", "resume", "--json"],
            &["service", "status", "draft"],
            &["service", "stop", "--port", "1"],
            &["service", "status", "--watch"],
            &["service", "start", "--precise", "auto"],
            &[
                "service",
                "start",
                "--watch",
                "--scip",
                "x.scip",
                "--precise",
                "off",
            ],
            &["service", "start"],
            &["service", "start", "draft", "--job-timeout", "0"],
            &["service", "start", "draft", "--job-timeout", "3601"],
            &["service", "start", "draft", "--backend", "bogus"],
            &["service", "start", "draft", "--port", "70000"],
            &["service", "start", "ghost"],
            &["service", "start", "draft", "--watch", "--index", "x.json"],
            &["service", "--help"],
        ] {
            add(argv, &viewer_env, &[]);
        }
        let instance = |state: &str, pid: &str, url: &str| {
            format!(
                r#"{{"schema":"xpl-service-instance@1","root":"{}","instanceId":"00000000-0000-4000-8000-000000000009","pid":{pid},"token":"{}","state":"{state}","url":{url},"startedAt":"2026-10-04T12:00:00.000Z"}}"#,
                std::fs::canonicalize(work)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| work.to_string()),
                "a".repeat(64),
            )
        };
        let records = [
            ("stopped", instance("stopped", "1", "null")),
            (
                "dead",
                instance("running", "999999", "\"http://127.0.0.1:1/\""),
            ),
            ("alive", instance("running", "1", "\"http://127.0.0.1:1/\"")),
            ("starting", instance("starting", "1", "null")),
            ("bad", r#"{"schema":"xpl-service-instance@1"}"#.to_string()),
            ("not json", "{".to_string()),
        ];
        for (_, text) in &records {
            let file = ".explainer/service/instance.json";
            for argv in [
                &["service", "status"][..],
                &["service", "status", "--json"],
                &["service", "stop"],
                &["service", "pause"],
                &["service", "start", "draft", "--port", "0"],
            ] {
                add(argv, &viewer_env, &[(file, Some(text))]);
            }
        }
        add(
            &["service", "status"],
            &[],
            &[(
                ".explainer/service/context.json",
                Some(r#"{"schema":"xpl-service-context@1"}"#),
            )],
        );
        add(
            &["service", "start", "--port", "0"],
            &viewer_env,
            &[(".explainer/service/context.json", Some("{"))],
        );
    }
    // live: one cycle
    for argv in [
        &["live", "--once", "--precise", "off"][..],
        &["live", "--once", "--precise", "off", "--json"],
        &["live", "--once", "--precise", "off", "--since", "HEAD"],
        &["live", "--once", "--precise", "off", "--since", "nope"],
        &["live", "--once", "--precise", "off", "draft"],
        &["live", "--once", "--precise", "off", "ghost"],
        &["live", "--once", "--precise", "bogus"],
        &["live", "--once", "--backend", "bogus"],
        &[
            "live",
            "--once",
            "--precise",
            "off",
            "--port",
            "1",
            "--no-open",
        ],
        &["live", "--help"],
    ] {
        add(argv, &[], &[]);
    }
    let edited = [(
        "src/extra.ts",
        Some("export function extra(): number {\n  return 1;\n}\n"),
    )];
    add(&["live", "--once", "--precise", "off"], &[], &edited);
    add(
        &["live", "--once", "--precise", "off", "--json"],
        &[],
        &edited,
    );
    // update
    for name in names.iter().take(2) {
        for argv in [
            &[
                "update",
                name.as_str(),
                "--precise",
                "off",
                "-o",
                "draft.patch.json",
            ][..],
            &[
                "update",
                name.as_str(),
                "--precise",
                "off",
                "--since",
                "HEAD",
                "-o",
                "draft.patch.json",
                "--json",
            ],
            &["update", name.as_str(), "--since", " "],
        ] {
            add(argv, &[], &edited);
        }
    }
    add(&["update", "ghost", "--precise", "off"], &[], &[]);
    add(&["update", "draft", "--index", "x.json"], &[], &[]);
    add(&["update", "draft", "--precise", "x"], &[], &[]);
    // start: the usage errors, a guide made from the index, an entry that is not there
    for argv in [
        &[
            "start",
            "first",
            "--question",
            "What runs?",
            "--audience",
            "Maintainers",
            "--precise",
            "off",
        ][..],
        &[
            "start",
            "first",
            "--question",
            "What runs?",
            "--audience",
            "Maintainers",
            "--precise",
            "off",
            "--json",
        ],
        &[
            "start",
            "retry",
            "--question",
            "What runs?",
            "--audience",
            "Maintainers",
            "--entry",
            "src/nope.ts#NotThere",
            "--precise",
            "off",
        ],
        &["start", "first"][..],
        &["start", "first", "--question", "What runs?"],
        &["start", "bad name", "--question", "q", "--audience", "a"],
        &[
            "start",
            "first",
            "--question",
            "q",
            "--audience",
            "a",
            "--entry",
            " ",
        ],
        &[
            "start",
            "first",
            "--question",
            "q",
            "--audience",
            "a",
            "--index",
            "x.json",
        ],
        &[
            "start",
            "first",
            "--question",
            "q",
            "--audience",
            "a",
            "--precise",
            "x",
        ],
    ] {
        add(argv, &[], &[]);
    }
    list
}

// ─── The test ───────────────────────────────────────────────────────────────────────────────────

fn compare(rust: &Record, node: &Record) -> Option<String> {
    let rust: BTreeMap<&String, &String> = rust.iter().map(|(k, v)| (k, v)).collect();
    let node: BTreeMap<&String, &String> = node.iter().map(|(k, v)| (k, v)).collect();
    let keys: BTreeSet<&&String> = rust.keys().chain(node.keys()).collect();
    let key = keys
        .into_iter()
        .find(|key| rust.get(*key) != node.get(*key))?;
    let (a, b) = (rust.get(*key), node.get(*key));
    let lines = |text: Option<&&String>| -> Vec<String> {
        text.map_or_else(
            || vec!["(nothing)".to_string()],
            |t| t.split('\n').map(str::to_string).collect(),
        )
    };
    let (a, b) = (lines(a), lines(b));
    let at = a
        .iter()
        .zip(b.iter())
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let show = |lines: &[String]| -> String {
        lines
            .get(at)
            .map_or("(end)".to_string(), |line| line.chars().take(400).collect())
    };
    Some(format!(
        "  {key}, line {}\n    rust: {}\n    node: {}",
        at + 1,
        show(&a),
        show(&b)
    ))
}

type RunJob = Box<dyn Fn(Cli, &str) -> Record + Send + Sync>;

struct Job {
    corpus: String,
    what: String,
    run: RunJob,
    /// Parts compared: exchanges for a scenario, 1 for a command line.
    weight: usize,
}

#[test]
fn view_service_live_update_and_start_answer_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!("differential test of the server skipped: {why}"));
            return;
        }
    };
    let only = std::env::var("XPL_DIFF_ONLY").ok();
    let wanted = |name: &str| {
        only.as_deref()
            .is_none_or(|only| only.split(',').any(|part| part == name))
    };
    let mut corpora: Vec<Corpus> = fixtures()
        .iter()
        .filter(|name| wanted(name))
        .map(|name| fixture_corpus(name))
        .collect();
    if let Ok(list) = std::env::var("XPL_DIFF_REPOS") {
        for entry in list.split(',').filter(|entry| !entry.is_empty()) {
            if wanted(repository_name(entry)) {
                corpora.push(repository_corpus(entry));
            }
        }
    }
    let scratch = make_temp_dir_named("xpl-diffh-");
    let viewer = write_file(&scratch, "viewer.html", STUB_VIEWER_HTML);
    let mut jobs: Vec<Job> = Vec::new();
    for (n, corpus) in corpora.iter().enumerate() {
        let files = index_files(&corpus.dir);
        let index: Value =
            serde_json::from_str(&read_file(&corpus.dir, &format!(".explainer/{}", files[0])))
                .expect("the index");
        let indexed: Vec<String> = index["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file["path"].as_str().map(str::to_string))
            .collect();
        let names: Vec<(String, Value)> = guides(&corpus.dir);
        // every guide of `ts-jobrunner` and of a real repository; one of each other fixture
        let served = if corpus.name == "ts-jobrunner" || corpus.big {
            names.len()
        } else {
            1
        };
        for (k, (name, guide)) in names.iter().enumerate().take(served) {
            let others: Vec<String> = names
                .iter()
                .filter(|(other, _)| other != name)
                .map(|(other, _)| other.clone())
                .collect();
            let steps = view_steps(name, guide, &indexed, &others, corpus.big);
            let weight = steps.len() + 3;
            let scenario = Scenario {
                corpus: corpus.name.clone(),
                label: format!("view {name}"),
                base: corpus.dir.clone(),
                work: format!("{scratch}/view-{n}-{k}"),
                argv: ["view", name, "--port", "0", "--no-open"]
                    .map(str::to_string)
                    .to_vec(),
                env: vec![("XPL_VIEWER_HTML".to_string(), viewer.clone())],
                ready: Ready::Stdout,
                steps,
                capture: None,
            };
            let scenario = Arc::new(scenario);
            jobs.push(Job {
                corpus: scenario.corpus.clone(),
                what: scenario.label.clone(),
                weight,
                run: Box::new(move |cli, script| run_scenario(cli, script, &scenario)),
            });
        }
        // the JSON form, and the warning about anchors that drifted
        if let Some((name, _)) = names.first() {
            let scenario = Arc::new(Scenario {
                corpus: corpus.name.clone(),
                label: format!("view {name} --json"),
                base: corpus.dir.clone(),
                work: format!("{scratch}/view-{n}-json"),
                argv: ["view", name, "--port", "0", "--no-open", "--json"]
                    .map(str::to_string)
                    .to_vec(),
                env: vec![("XPL_VIEWER_HTML".to_string(), viewer.clone())],
                ready: Ready::Stdout,
                steps: vec![http("bundle", |_| request("GET", "/api/bundle"))],
                capture: None,
            });
            jobs.push(Job {
                corpus: scenario.corpus.clone(),
                what: scenario.label.clone(),
                weight: 4,
                run: Box::new(move |cli, script| run_scenario(cli, script, &scenario)),
            });
        }
        // `xpl live` serving: the status and the live bundle
        let scenario = Arc::new(Scenario {
            corpus: corpus.name.clone(),
            label: "live".to_string(),
            base: corpus.dir.clone(),
            work: format!("{scratch}/live-{n}"),
            argv: ["live", "--port", "0", "--no-open", "--precise", "off"]
                .map(str::to_string)
                .to_vec(),
            env: vec![("XPL_VIEWER_HTML".to_string(), viewer.clone())],
            ready: Ready::Stdout,
            steps: vec![
                http("live", |_| request("GET", "/api/live")),
                http("live bundle", |_| request("GET", "/api/bundle")),
                http("live explainer", |_| request("GET", "/api/explainer")),
            ],
            capture: None,
        });
        jobs.push(Job {
            corpus: scenario.corpus.clone(),
            what: scenario.label.clone(),
            weight: 6,
            run: Box::new(move |cli, script| run_scenario(cli, script, &scenario)),
        });
        for case in cases_of(
            corpus,
            &viewer,
            &format!("{scratch}/case-{n}"),
            corpus.name == "ts-jobrunner",
        ) {
            let case = Arc::new(case);
            jobs.push(Job {
                corpus: case.corpus.clone(),
                what: format!("xpl {}", case.argv.join(" ")),
                weight: 1,
                run: Box::new(move |cli, script| run_case(cli, script, &case)),
            });
        }
    }
    // the service with Claude as the backend, on the guide of the unit tests
    if let Some((n, corpus)) = corpora
        .iter()
        .enumerate()
        .find(|(_, c)| c.name == "ts-jobrunner")
    {
        let place = format!("{scratch}/service-{n}");
        let tooling = format!("{place}/tooling");
        // the guide of claude-runner.test.ts: one box and a view of it, ready for review
        let base = format!("{place}/base");
        std::fs::create_dir_all(&tooling).expect("a folder");
        copy_tree(&corpus.dir, &base);
        ts(&base, &["new", "svc"]);
        let patch = json!({
            "nodes": [{ "id": "file:src/queue.ts", "summary": "Queue holds pending jobs." }],
            "views": [{ "id": "view:queue", "type": "graph", "title": "Queue", "scope": { "root": "repo", "depth": 1 },
                "edgeKinds": [], "stubs": { "mode": "none" }, "include": ["file:src/queue.ts"] }],
        });
        let applied = common::xpl_ts_with(&base, &["apply", "svc", "-"], Some(&patch.to_string()));
        assert_eq!(applied.code, 0, "{}", applied.err);
        ts(&base, &["ready", "svc"]);
        std::fs::create_dir_all(&tooling).expect("a folder");
        fake_claude(&tooling);
        let skill = skill_dir(&tooling);
        let path = format!("{tooling}:{}", std::env::var("PATH").unwrap_or_default());
        let env = vec![
            ("XPL_VIEWER_HTML".to_string(), viewer.clone()),
            ("PATH".to_string(), path),
        ];
        let scenario = Arc::new(Scenario {
            corpus: corpus.name.clone(),
            label: "service --backend claude".to_string(),
            base: base.clone(),
            work: format!("{place}/repo"),
            argv: [
                "service",
                "start",
                "svc",
                "--port",
                "0",
                "--backend",
                "claude",
                "--skill-dir",
                &skill,
                "--job-timeout",
                "30",
            ]
            .map(str::to_string)
            .to_vec(),
            env: env.clone(),
            ready: Ready::Instance,
            steps: service_steps("svc"),
            capture: Some(format!("{tooling}/capture.jsonl")),
        });
        let weight = scenario.steps.len() + 4;
        jobs.push(Job {
            corpus: scenario.corpus.clone(),
            what: scenario.label.clone(),
            weight,
            run: Box::new(move |cli, script| run_scenario(cli, script, &scenario)),
        });
        // in the background, then status and stop from outside
        let case = |argv: &[&str]| {
            argv.iter()
                .map(|arg| (*arg).to_string())
                .collect::<Vec<_>>()
        };
        let background = Arc::new(Scenario {
            corpus: corpus.name.clone(),
            label: "service --background".to_string(),
            base: corpus.dir.clone(),
            work: format!("{place}/bg"),
            argv: case(&["service", "start", "demo", "--port", "0", "--background"]),
            env: env.clone(),
            ready: Ready::Instance,
            steps: vec![
                cli(&["service", "status", "--json"]),
                http("service without token", |_| request("GET", "/api/service")),
                cli(&["service", "stop"]),
            ],
            capture: None,
        });
        jobs.push(Job {
            corpus: background.corpus.clone(),
            what: background.label.clone(),
            weight: 6,
            run: Box::new(move |cli, script| run_scenario(cli, script, &background)),
        });
        // with --watch: pause and resume through the CLI
        let watching = Arc::new(Scenario {
            corpus: corpus.name.clone(),
            label: "service --watch".to_string(),
            base: corpus.dir.clone(),
            work: format!("{place}/watch"),
            argv: case(&["service", "start", "demo", "--port", "0", "--watch"]),
            env,
            ready: Ready::Instance,
            steps: vec![
                cli(&["service", "pause", "--json"]),
                cli(&["service", "resume"]),
                Step::Wait(
                    ".explainer/service/watch.json".to_string(),
                    "state",
                    "current",
                ),
                cli(&["service", "status"]),
                http("watch", |_| request("GET", "/api/watch")),
                http("watch stop", |state| {
                    request("POST", "/api/watch")
                        .header(
                            "Authorization",
                            &format!("Bearer {}", state.token.clone().unwrap_or_default()),
                        )
                        .json(&json!({ "action": "stop" }))
                }),
            ],
            capture: None,
        });
        jobs.push(Job {
            corpus: watching.corpus.clone(),
            what: watching.label.clone(),
            weight: 7,
            run: Box::new(move |cli, script| run_scenario(cli, script, &watching)),
        });
    }

    // XPL_DIFF_WHAT=<text> keeps the runs whose description holds it
    if let Ok(what) = std::env::var("XPL_DIFF_WHAT") {
        jobs.retain(|job| job.what.contains(&what));
    }
    // Each job runs the two CLIs one after the other on its own folder; jobs run three at a time.
    let next = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    let counts: Mutex<BTreeMap<String, (usize, usize)>> = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let started = Instant::now();
                    let rust = (job.run)(Cli::Rust, &script);
                    let middle = Instant::now();
                    let node = (job.run)(Cli::Node, &script);
                    if std::env::var_os("XPL_DIFF_TIMES").is_some() {
                        say(&format!(
                            "{:>6} ms rust {:>6} ms node  [{}] {}",
                            (middle - started).as_millis(),
                            middle.elapsed().as_millis(),
                            job.corpus,
                            job.what
                        ));
                    }
                    // XPL_DIFF_DUMP=<folder> keeps both records of each run, to diff them by hand
                    if let Some(dump) = std::env::var_os("XPL_DIFF_DUMP") {
                        let file: String = format!("{} {}", job.corpus, job.what)
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() || c == '-' {
                                    c
                                } else {
                                    '_'
                                }
                            })
                            .take(120)
                            .collect();
                        for (side, record) in [("rust", &rust), ("node", &node)] {
                            let text: String = record
                                .iter()
                                .map(|(key, value)| format!("=== {key}\n{value}\n"))
                                .collect();
                            let _ = std::fs::create_dir_all(&dump);
                            let _ = std::fs::write(
                                Path::new(&dump).join(format!("{file}.{side}")),
                                text,
                            );
                        }
                    }
                    let mut counts = counts.lock().expect("the counts");
                    let count = counts.entry(job.corpus.clone()).or_default();
                    count.0 += job.weight;
                    match compare(&rust, &node) {
                        None => count.1 += job.weight,
                        Some(difference) => {
                            // the exchanges that are equal still count
                            let same = rust.iter().filter(|part| node.contains(part)).count();
                            count.1 += same.min(job.weight.saturating_sub(1));
                            differences
                                .lock()
                                .expect("the differences")
                                .push(format!("[{}] {}\n{difference}", job.corpus, job.what));
                        }
                    }
                }
            });
        }
    });
    let counts = counts.into_inner().expect("the counts");
    for (corpus, (compared, equal)) in &counts {
        say(&format!(
            "{corpus}: {compared} exchanges and command lines compared, {equal} equal"
        ));
    }
    let _ = std::fs::remove_dir_all(&scratch);
    for corpus in &corpora {
        let _ = std::fs::remove_dir_all(&corpus.dir);
    }
    let differences = differences.into_inner().expect("the differences");
    assert!(
        differences.is_empty(),
        "{} differ:\n{}",
        differences.len(),
        differences.join("\n")
    );
}
