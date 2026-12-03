//! Port of `packages/cli/test/helpers.ts`: temp copies of the fixture repos, and [`invoke`], which runs the
//! CLI in-process with captured output (the same `run()` the binary uses, so exit codes and messages are the
//! real ones). Use it with `mod common;`.
//!
//! Nothing here touches the state of the process (working directory, environment), so tests run in parallel
//! threads: the working directory and the environment of a command are those of its `Io`.
//!
//! Not here yet, because what they return is not ported: `bundle_of` (needs `parse_bundle` of core's
//! bundle.rs) and `full_index`. Whoever ports `xpl bundle` and `xpl index` adds them below.
//! [`indexed_fixture`] and [`apply_stdin`] are here and fail until `xpl index` and `xpl apply` are ported.
//!
//! Add helpers freely. Do not change what an existing one does: other test files rely on it.

// each test file is its own crate and uses a part of this
#![allow(dead_code)]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};

use serde_json::Value;
use xpl_cli::cli::run_on_big_stack;
use xpl_cli::context::{process_env, AbortSignal, Io};
use xpl_cli::node_path::{dirname, join};
use xpl_cli::server::ViewServer;

/// The root of the repository (the directory with `packages/`, `fixtures/` and `rust/`).
pub fn repo_root() -> String {
    join(&[env!("CARGO_MANIFEST_DIR"), "..", "..", ".."])
}

/// `FIXTURES_DIR`.
pub fn fixtures_dir() -> String {
    join(&[&repo_root(), "fixtures"])
}

/// `PATCH_PATH`.
pub fn patch_path() -> String {
    join(&[
        &repo_root(),
        "packages/cli/test/fixtures/ts-example.patch.json",
    ])
}

/// A minimal viewer page, so tests never depend on the viewer build.
pub const STUB_VIEWER_HTML: &str = "<!doctype html><html><head><meta charset=\"utf-8\"><title>stub viewer</title></head><body><div id=\"root\"></div></body></html>";

// ─── Temp directories ───────────────────────────────────────────────────────────────────────────

static TEMP_DIRS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// `afterAll`: Rust tests have no such hook, so the directories go when the test process ends.
extern "C" fn remove_temp_dirs() {
    if let Ok(mut dirs) = TEMP_DIRS.lock() {
        for dir in dirs.drain(..) {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

/// `makeTempDir()`: a new empty directory, removed when the test process ends.
pub fn make_temp_dir() -> String {
    make_temp_dir_named("xpl-cli-")
}

/// `makeTempDir(prefix)`.
pub fn make_temp_dir_named(prefix: &str) -> String {
    static REGISTER: Once = Once::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    REGISTER.call_once(|| {
        // SAFETY: `atexit` of the C library takes a function that takes and returns nothing; ours only
        // removes directories.
        unsafe {
            atexit(remove_temp_dirs);
        }
    });
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.subsec_nanos());
    let name = format!(
        "{prefix}{}-{}-{nanos:x}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    // the real path: on macOS the temp directory is behind a symlink, and the CLI prints real paths
    let base = fs::canonicalize(std::env::temp_dir()).expect("a temp directory");
    let dir = join(&[&base.to_string_lossy(), &name]);
    fs::create_dir(&dir).expect("a new temp directory");
    TEMP_DIRS.lock().expect("the list").push(dir.clone());
    dir
}

fn copy_dir(from: &Path, to: &Path, keep: &dyn Fn(&Path) -> bool) {
    fs::create_dir_all(to).expect("a directory to copy into");
    for entry in fs::read_dir(from).expect("a directory to copy") {
        let entry = entry.expect("a directory entry");
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if !keep(&source) {
            continue;
        }
        let kind = entry.file_type().expect("a file type");
        if kind.is_dir() {
            copy_dir(&source, &target, keep);
        } else if kind.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(&source).expect("a link"), &target)
                .expect("a copied link");
        } else {
            fs::copy(&source, &target).expect("a copied file");
        }
    }
}

/// A fresh copy of a fixture repo (without `.explainer/` and `node_modules`). TypeScript's default is
/// `"ts-jobrunner"`.
pub fn copy_fixture(name: &str) -> String {
    let dir = make_temp_dir_named(&format!("xpl-cli-{name}-"));
    let source = join(&[&fixtures_dir(), name]);
    copy_dir(Path::new(&source), Path::new(&dir), &|path| {
        !path
            .file_name()
            .is_some_and(|name| name == ".explainer" || name == "node_modules")
    });
    dir
}

/// A fresh copy of `dir` (an already indexed copy, say).
pub fn clone_dir(dir: &str) -> String {
    let copy = make_temp_dir();
    copy_dir(Path::new(dir), Path::new(&copy), &|_| true);
    copy
}

// ─── Files ──────────────────────────────────────────────────────────────────────────────────────

/// Writes `text` to `path` (with `/`) under `root`, making the directories. Returns the absolute path.
pub fn write_file(root: &str, path: &str, text: &str) -> String {
    let abs = join(&[root, path]);
    fs::create_dir_all(dirname(&abs)).expect("the directory of the file");
    fs::write(&abs, text).expect("a written file");
    abs
}

pub fn read_file(root: &str, path: &str) -> String {
    fs::read_to_string(join(&[root, path])).expect("a file to read")
}

pub fn read_json(root: &str, path: &str) -> Value {
    serde_json::from_str(&read_file(root, path)).expect("a JSON file")
}

/// Replaces the text of a working-tree file.
pub fn edit_file(root: &str, path: &str, edit: impl FnOnce(&str) -> String) {
    write_file(root, path, &edit(&read_file(root, path)));
}

/// `git <args>` in `cwd`, with a fixed author and no user configuration. Returns the trimmed output.
pub fn git(cwd: &str, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

// ─── Running the CLI ────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct Invocation {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// `InvokeOptions`. Build it with struct update syntax: `InvokeOptions { cwd: Some(dir), ..Default::default() }`.
#[derive(Clone, Default)]
pub struct InvokeOptions {
    /// Working directory of the command (default: that of the test process).
    pub cwd: Option<String>,
    pub stdin: Option<String>,
    /// Variables on top of the environment of the test process; `None` removes one.
    pub env: Vec<(String, Option<String>)>,
    pub signal: Option<AbortSignal>,
    #[allow(clippy::type_complexity)]
    pub on_server: Option<Arc<dyn Fn(&ViewServer) + Send + Sync>>,
}

/// Runs `xpl <argv>` in-process, on a thread with the stack of the real command. `cwd` is where relative
/// paths resolve; pass `--root` in `argv`.
pub fn invoke(argv: &[&str], opts: InvokeOptions) -> Invocation {
    let out = Arc::new(Mutex::new(Vec::<String>::new()));
    let err = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = |lines: &Arc<Mutex<Vec<String>>>| {
        let lines = Arc::clone(lines);
        move |text: &str| lines.lock().expect("the output").push(text.to_string())
    };
    let mut io = Io::new(sink(&out), sink(&err));
    io.cwd = Some(opts.cwd.unwrap_or_else(|| {
        std::env::current_dir()
            .expect("a working directory")
            .to_string_lossy()
            .into_owned()
    }));
    let mut env = process_env();
    for (name, value) in opts.env {
        match value {
            Some(value) => {
                env.insert(name, value);
            }
            None => {
                env.shift_remove(&name);
            }
        }
    }
    io.env = Some(env);
    if let Some(stdin) = opts.stdin {
        io.read_stdin = Some(Arc::new(move || Ok(stdin.clone())));
    }
    io.signal = opts.signal;
    io.on_server = opts.on_server;
    let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_string()).collect();
    let code = match run_on_big_stack(argv, io) {
        Ok(code) => code,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    let text = |lines: &Arc<Mutex<Vec<String>>>| lines.lock().expect("the output").join("\n");
    Invocation {
        code,
        out: text(&out),
        err: text(&err),
    }
}

/// `xpl` run in `root` (as the working directory), like a person in a shell.
pub fn xpl(root: &str, argv: &[&str]) -> Invocation {
    invoke(
        argv,
        InvokeOptions {
            cwd: Some(root.to_string()),
            ..InvokeOptions::default()
        },
    )
}

/// What `xplJson` returns: the invocation, and its stdout parsed. Every `--json` result carries `ok`, and
/// `warnings` or `error` when there are any, besides the command's own fields.
#[derive(Clone, Debug)]
pub struct JsonInvocation {
    pub code: i32,
    pub out: String,
    pub err: String,
    pub json: Value,
}

/// Runs with `--json` and parses stdout.
pub fn xpl_json(root: &str, argv: &[&str]) -> JsonInvocation {
    let mut all = argv.to_vec();
    all.push("--json");
    let Invocation { code, out, err } = xpl(root, &all);
    let json = serde_json::from_str(&out)
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {out}\n{err}"));
    JsonInvocation {
        code,
        out,
        err,
        json,
    }
}

/// A fresh copy of a fixture with its index built: the starting point of most tests. Indexing takes a
/// while, so build it once per test file (a `LazyLock<String>`), and let tests that change files
/// [`clone_dir`] it. TypeScript's default is `"ts-jobrunner"`.
pub fn indexed_fixture(name: &str) -> String {
    let dir = copy_fixture(name);
    let result = xpl(&dir, &["index", "--precise", "off"]);
    assert_eq!(
        result.code, 0,
        "xpl index failed: {}\n{}",
        result.err, result.out
    );
    dir
}

/// The viewer stub as a file, for `XPL_VIEWER_HTML`.
pub fn write_viewer_stub() -> String {
    let dir = make_temp_dir_named("xpl-viewer-");
    write_file(&dir, "viewer.html", STUB_VIEWER_HTML)
}

/// `xpl apply demo -` with `patch` on stdin, in `dir`.
pub fn apply_stdin(dir: &str, patch: &Value, flags: &[&str]) -> Invocation {
    let mut argv = vec!["apply", "demo", "-"];
    argv.extend_from_slice(flags);
    invoke(
        &argv,
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(serde_json::to_string(patch).expect("a patch")),
            ..InvokeOptions::default()
        },
    )
}

// ─── Golden files ───────────────────────────────────────────────────────────────────────────────

/// A file of `tests/golden/`: what the TypeScript CLI answers (`generate.mts` there writes them).
pub fn golden(name: &str) -> Value {
    let path = join(&[env!("CARGO_MANIFEST_DIR"), "tests/golden", name]);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The strings of a JSON array.
pub fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}
