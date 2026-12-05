//! Running the SCIP tools (src/scip/run.rs): arguments, temp files, timeouts and failures.
//!
//! The first part is the port of the TypeScript `scip-run.test.ts`, its block "buildIndex with the SCIP
//! resolvers" included, one test per `it(...)` with the same literals (tests/scip_replay.rs also replays what that
//! block gave the providers). The tools are faked;
//! `run_command` runs real processes. TypeScript starts `node -e` there; these tests start `sh -c` with a
//! script that does the same, so that they need no Node.
//!
//! The second part asks the port what TypeScript answered, as recorded in `tests/golden/scip/`: `runCommand`
//! on shell commands, and the three runners with a fake `npx` or `go` first on `PATH`.

#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::scip::{
    base64, encode_index, marked, module_def, occs, ts, DocumentSpec, IndexSpec, Marked, DEF,
};
use common::{empty_dir, golden_dir, make_dir, sorted_keys, TempDir};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::schema::{FileLanguage, IndexedFile};
use xpl_core::util::{js_slice, json_quote, json_stringify, utf16_len};
use xpl_core::Error;
use xpl_indexer::abort::{AbortSignal, ABORT_MESSAGE};
use xpl_indexer::build::{build_index, BuildIndexOptions, BuildIndexResult};
use xpl_indexer::scip::node;
use xpl_indexer::scip::resolvers::{create_scip_providers, ScipOptions};
use xpl_indexer::scip::run::{
    default_timeout_ms, extract_warnings, go_modules, output_tail, process_env,
    python_project_name, python_source_roots, run_command, run_scip_go, run_scip_python,
    run_scip_typescript, typescript_projects, CommandOptions, CommandResult, CommandRunner, Env,
    RunError, ScipRunConfig, ScipRunErrorKind, ScipRunOutput, DEFAULT_TIMEOUT_MS, SCIP_GO_PACKAGE,
    SCIP_GO_VERSION,
};
use xpl_indexer::scip::ColumnEncoding;

// ─── Fakes ────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct Call {
    command: String,
    args: Vec<String>,
    cwd: String,
    env: Env,
    timeout_ms: f64,
}

impl Call {
    /// The value following `flag` in `args`.
    fn arg(&self, flag: &str) -> Option<&str> {
        let i = self.args.iter().position(|arg| arg == flag)?;
        self.args.get(i + 1).map(String::as_str)
    }

    fn last(&self) -> &str {
        self.args.last().map_or("", String::as_str)
    }

    fn env(&self, name: &str) -> Option<&str> {
        self.env.get(name).map(String::as_str)
    }
}

type Calls = Arc<Mutex<Vec<Call>>>;

fn done() -> CommandResult {
    CommandResult {
        code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
    }
}

fn failed(code: i64, stdout: &str, stderr: &str) -> CommandResult {
    CommandResult {
        code: Some(code),
        stdout: stdout.to_string(),
        stderr: stderr.to_string(),
        timed_out: false,
    }
}

fn timed_out() -> CommandResult {
    CommandResult {
        code: None,
        timed_out: true,
        ..done()
    }
}

/// A command runner that records its calls and lets the test play the tool.
fn fake_runner(
    handler: impl Fn(&Call, usize) -> CommandResult + Send + Sync + 'static,
) -> (CommandRunner, Calls) {
    let calls: Calls = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&calls);
    let run: CommandRunner = Arc::new(
        move |command: &str, args: &[String], options: &CommandOptions<'_>| {
            let call = Call {
                command: command.to_string(),
                args: args.to_vec(),
                cwd: options.cwd.to_string(),
                env: options.env.clone(),
                timeout_ms: options.timeout_ms,
            };
            let n = {
                let mut calls = seen.lock().expect("the calls");
                calls.push(call.clone());
                calls.len() - 1
            };
            Ok(handler(&call, n))
        },
    );
    (run, calls)
}

/// A runner of a tool that does nothing and exits 0.
fn idle_runner() -> (CommandRunner, Calls) {
    fake_runner(|_, _| done())
}

fn calls_of(calls: &Calls) -> Vec<Call> {
    calls.lock().expect("the calls").clone()
}

/// Write an index to the tool's `--output`.
fn write_index_to(call: &Call, spec: &IndexSpec) {
    fs::write(call.arg("--output").expect("--output"), encode_index(spec))
        .expect("write the index");
}

fn documents(paths: &[&str]) -> Vec<DocumentSpec> {
    paths
        .iter()
        .map(|path| DocumentSpec {
            path: (*path).to_string(),
            ..DocumentSpec::default()
        })
        .collect()
}

/// `{ documents: [] }` and friends.
fn index_of(paths: &[&str]) -> IndexSpec {
    IndexSpec {
        documents: documents(paths),
        ..IndexSpec::default()
    }
}

fn temp_entries(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("a directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect()
}

fn file(path: &str, language: FileLanguage) -> IndexedFile {
    IndexedFile {
        path: path.to_string(),
        language,
        hash: String::new(),
        lines: 0,
    }
}

/// Files whose language no test reads.
fn files(paths: &[&str]) -> Vec<IndexedFile> {
    paths
        .iter()
        .map(|path| file(path, FileLanguage::Text))
        .collect()
}

fn config(
    run: CommandRunner,
    timeout_ms: f64,
    temp_root: Option<&str>,
    env: Option<Env>,
) -> ScipRunConfig {
    ScipRunConfig {
        signal: None,
        timeout_ms,
        run,
        temp_root: temp_root.map(str::to_string),
        env,
    }
}

fn message<T: std::fmt::Debug>(result: Result<T, RunError>) -> String {
    result.expect_err("a failure").message().to_string()
}

fn matches(text: &str, pattern: &str) -> bool {
    Regex::new(pattern).expect("a pattern").is_match(text)
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

// ─── Processes ────────────────────────────────────────────────────────────────────────────────────

fn sh(script: &str) -> Vec<String> {
    vec!["-c".to_string(), script.to_string()]
}

fn run_sh(script: &str, cwd: &str, env: &Env, timeout_ms: f64) -> Result<CommandResult, Error> {
    run_command(
        "sh",
        &sh(script),
        &CommandOptions {
            signal: None,
            cwd,
            env,
            timeout_ms,
        },
    )
}

fn in_temp(script: &str, timeout_ms: f64) -> Result<CommandResult, Error> {
    run_sh(script, &node::tmpdir(), &process_env(), timeout_ms)
}

/// Is the process gone? A zombie that nobody reaps counts as gone.
fn is_gone(pid: u64) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.contains(") Z "),
        Err(_) => Path::new("/proc/self").exists() || !kill(pid, "-0"),
    }
}

fn kill(pid: u64, signal: &str) -> bool {
    std::process::Command::new("kill")
        .args([signal, &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[test]
fn aborts_a_provider_and_waits_for_it_to_stop() {
    for ignores_term in [false, true] {
        let dir = empty_dir();
        let marker = dir.join("alive");
        // The Node script of TypeScript has no child; this one has `sleep`. Killed with its shell, `sleep` stays
        // a zombie of the group until init reaps it, and the runner (both implementations) then waits out the
        // grace period. With a trap the shell reaps `sleep` before it exits, as Node would.
        let script = format!(
            "trap {} TERM; while :; do printf x >> '{marker}'; sleep 0.02; done",
            if ignores_term { "''" } else { "'exit 143'" }
        );
        let abort = AbortSignal::new();
        let signal = abort.clone();
        let running = thread::spawn(move || {
            run_command(
                "sh",
                &sh(&script),
                &CommandOptions {
                    signal: Some(&signal),
                    cwd: &node::tmpdir(),
                    env: &process_env(),
                    timeout_ms: 20_000.0,
                },
            )
        });
        let waited = Instant::now();
        while !Path::new(&marker).exists() {
            assert!(
                waited.elapsed() < Duration::from_secs(10),
                "the tool started"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let started = Instant::now();
        abort.abort();
        let result = running.join().expect("the runner");
        // Rust: an abort has no reason of its own (`cancel provider` in TypeScript), see src/abort.rs
        assert_eq!(result.expect_err("an abort").message, ABORT_MESSAGE);
        if !ignores_term {
            assert!(started.elapsed() < Duration::from_millis(1500));
        }
        let stopped = read(&marker);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(read(&marker), stopped, "ignores SIGTERM: {ignores_term}");
    }
}

#[test]
fn captures_stdout_stderr_and_the_exit_code() {
    let result = in_temp("echo 'to stdout'; echo 'to stderr' >&2; exit 3", 20_000.0);
    assert_eq!(result, Ok(failed(3, "to stdout\n", "to stderr\n")));
}

#[test]
fn runs_in_the_given_directory_with_the_given_environment() {
    let dir = empty_dir();
    let mut env = process_env();
    env.insert("XPL_PROBE".to_string(), "yes".to_string());
    let result = run_sh("echo \"$(pwd)|$XPL_PROBE\"", dir.path(), &env, 20_000.0).expect("a run");
    let out = result.stdout.trim();
    assert!(out.ends_with("|yes"));
    assert!(matches(out.split('|').next().unwrap_or(""), "xpl-indexer-"));
}

#[test]
fn kills_a_tool_that_runs_past_its_timeout_together_with_what_it_started() {
    let started = Instant::now();
    let result = in_temp("sleep 1000 & echo $!; wait", 600.0).expect("a run");
    assert!(result.timed_out);
    assert!(started.elapsed() < Duration::from_secs(15));
    let grandchild: u64 = result.stdout.trim().parse().expect("a process id");
    assert!(grandchild > 0);
    // the group was signalled: the grandchild is gone (give the kernel a moment to reap it)
    let mut alive = true;
    for _ in 0..50 {
        if is_gone(grandchild) {
            alive = false;
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    assert!(!alive);
}

#[test]
fn escalates_after_the_parent_exits_when_a_silent_descendant_ignores_sigterm() {
    let dir = empty_dir();
    let marker = dir.join("alive");
    let script = format!(
        "(trap '' TERM; while :; do printf x >> '{marker}'; sleep 0.03; done) >/dev/null 2>&1 & echo $!; wait"
    );
    let result = in_temp(&script, 600.0).expect("a run");
    let pid: u64 = result.stdout.trim().parse().unwrap_or(0);
    let checked = std::panic::catch_unwind(|| {
        assert!(result.timed_out);
        assert!(pid > 0);
        assert!(Path::new(&marker).exists());
        let after = read(&marker);
        thread::sleep(Duration::from_millis(150));
        assert_eq!(read(&marker), after);
    });
    if pid > 0 {
        kill(pid, "-9");
    }
    if let Err(panic) = checked {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn rejects_when_the_command_cannot_be_started() {
    let result = run_command(
        "xpl-no-such-command-anywhere",
        &[],
        &CommandOptions {
            signal: None,
            cwd: &node::tmpdir(),
            env: &process_env(),
            timeout_ms: 20_000.0,
        },
    );
    assert!(result
        .expect_err("no such command")
        .message
        .contains("ENOENT"));
}

#[test]
fn keeps_only_the_tail_of_very_chatty_output() {
    let result = in_temp(
        "head -c 2000000 /dev/zero | tr '\\0' x; printf 'THE END'",
        20_000.0,
    )
    .expect("a run");
    assert!(utf16_len(&result.stdout) <= 256 * 1024);
    assert!(result.stdout.ends_with("THE END"));
}

// ─── Helpers ──────────────────────────────────────────────────────────────────────────────────────

#[test]
fn finds_the_tsconfig_directories_root_empty_string_skipping_vendored_copies() {
    assert_eq!(
        typescript_projects([
            "tsconfig.json",
            "packages/a/tsconfig.json",
            "packages/a/src/x.ts",
            "packages/b/tsconfig.json",
            "node_modules/dep/tsconfig.json",
            "vendor/lib/tsconfig.json",
            "tsconfig.base.json",
        ]),
        ["", "packages/a", "packages/b"]
    );
}

#[test]
fn uses_a_jsconfig_json_only_where_there_is_no_tsconfig_json() {
    assert_eq!(
        typescript_projects([
            "web/jsconfig.json",
            "app/tsconfig.json",
            "app/jsconfig.json"
        ]),
        ["app", "web/jsconfig.json"]
    );
    assert!(typescript_projects(["src/a.ts"]).is_empty());
}

#[test]
fn finds_go_modules_skipping_vendor_and_testdata() {
    assert_eq!(
        go_modules([
            "go.mod",
            "services/api/go.mod",
            "vendor/github.com/x/go.mod",
            "internal/testdata/mod/go.mod",
            "docs/go.mod.md",
        ]),
        ["", "services/api"]
    );
}

#[test]
fn names_the_python_project_after_pyproject_toml_setup_cfg_or_the_directory() {
    fn name(root: &str, files: &[(&str, &str)]) -> String {
        python_project_name(root, &|path: &str| {
            files
                .iter()
                .find(|(file, _)| *file == path)
                .map(|(_, text)| (*text).to_string())
        })
    }
    assert_eq!(
        name(
            "/x/repo",
            &[(
                "pyproject.toml",
                "[build-system]\nrequires = []\n\n[project]\nname = \"py-jobrunner\"\nversion = \"1\"\n"
            )]
        ),
        "py-jobrunner"
    );
    assert_eq!(
        name(
            "/x/repo",
            &[
                ("pyproject.toml", "[tool.poetry]\nname = 'not-this'\n"),
                ("setup.cfg", "[metadata]\nname = from-cfg\n"),
            ]
        ),
        "from-cfg"
    );
    assert_eq!(name("/x/My Repo!", &[]), "My-Repo");
    assert_eq!(name("/", &[]), "project");
    assert_eq!(
        name(
            "/x/r",
            &[("pyproject.toml", "[project]\nname = \"we ird/name\"\n")]
        ),
        "we-ird-name"
    );
}

fn py(paths: &[&str]) -> Vec<IndexedFile> {
    paths
        .iter()
        .map(|path| file(path, FileLanguage::Python))
        .collect()
}

#[test]
fn finds_the_directory_above_the_outermost_package_of_each_chain() {
    assert_eq!(
        python_source_roots(&py(&[
            "src/flask/__init__.py",
            "src/flask/json/__init__.py",
            "src/flask/json/tag.py",
            "tests/test_basic.py",
            "examples/tutorial/flaskr/__init__.py",
            "examples/tutorial/tests/test_db.py",
        ])),
        ["examples/tutorial", "src"]
    );
}

#[test]
fn has_nothing_to_add_for_a_package_at_the_root_or_for_scripts() {
    let none: [&str; 0] = [];
    assert_eq!(
        python_source_roots(&py(&[
            "jobrunner/__init__.py",
            "jobrunner/queue.py",
            "tests/test_x.py"
        ])),
        none
    );
    assert_eq!(python_source_roots(&py(&["__init__.py", "a.py"])), none);
    assert_eq!(python_source_roots(&py(&["scripts/run.py"])), none);
}

#[test]
fn treats_src_as_a_source_root_even_for_namespace_packages_and_skips_vendored_code() {
    let none: [&str; 0] = [];
    assert_eq!(python_source_roots(&py(&["src/pkg/mod.py"])), ["src"]);
    assert_eq!(
        python_source_roots(&py(&[
            "vendor/lib/pkg/__init__.py",
            "node_modules/x/__init__.py"
        ])),
        none
    );
    assert_eq!(
        python_source_roots(&[
            file("src/x.ts", FileLanguage::Typescript),
            file("lib/pkg/__init__.py", FileLanguage::Python),
        ]),
        ["lib"]
    );
}

#[test]
fn handles_a_chain_that_is_a_package_all_the_way_up_to_the_root() {
    let none: [&str; 0] = [];
    assert_eq!(
        python_source_roots(&py(&["__init__.py", "a/__init__.py", "a/b/__init__.py"])),
        none
    );
}

#[test]
fn quotes_the_tail_of_stderr_and_stdout() {
    let stderr: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
    let tail = output_tail("one\n\ntwo\n", &stderr.join("\n"));
    let lines: Vec<&str> = tail.split('\n').collect();
    assert_eq!(lines.len(), 12);
    assert_eq!(lines[lines.len() - 2..], ["one", "two"]);
}

#[test]
fn picks_out_warnings_and_errors_deduplicated_and_capped() {
    let output = [
        "(06:52:11) Loading pyproject.toml file at /home/error-handling/pyproject.toml",
        "Warning: Could not find package information for: ",
        "warning: Could not find package information for: ",
        "Warning: Could not find package information for: ",
        "error TS2307: Cannot find module 'x'.",
        "error: no files got indexed",
        "(06:52:12) Warning: late",
        "fatal: not a git repository",
        "panic: runtime error",
        "error: one more",
    ]
    .join("\n");
    let found = extract_warnings("tool", &[&output, ""]);
    assert_eq!(found.len(), 5);
    assert_eq!(
        found[0],
        "tool: Warning: Could not find package information for:"
    );
    assert!(found.contains(&"tool: error TS2307: Cannot find module 'x'.".to_string()));
    assert!(!found.iter().any(|w| w.contains("error-handling")));
    assert!(extract_warnings("tool", &["Visiting Packages [3/8]\rall fine"]).is_empty());
}

#[test]
fn truncates_very_long_lines() {
    let found = extract_warnings("t", &[&format!("error: {}", "x".repeat(1000))]);
    let w = &found[0];
    assert!(utf16_len(w) < 400);
    assert!(w.ends_with("..."));
}

#[test]
fn reads_the_timeout_from_xpl_scip_timeout_ms() {
    assert_eq!(DEFAULT_TIMEOUT_MS, 600_000.0);
    assert_eq!(default_timeout_ms(&env(&[])), 600_000.0);
    assert_eq!(
        default_timeout_ms(&env(&[("XPL_SCIP_TIMEOUT_MS", "2500")])),
        2500.0
    );
    assert_eq!(
        default_timeout_ms(&env(&[("XPL_SCIP_TIMEOUT_MS", "soon")])),
        600_000.0
    );
    assert_eq!(
        default_timeout_ms(&env(&[("XPL_SCIP_TIMEOUT_MS", "-5")])),
        600_000.0
    );
}

// ─── scip-typescript ──────────────────────────────────────────────────────────────────────────────

/// `cfg(run, root, env)` of the TypeScript tests: 12 345 ms, and only `PATH` unless the test names another
/// environment.
fn ts_cfg(run: CommandRunner, temp: &TempDir, env: Option<Env>) -> ScipRunConfig {
    let path = std::env::var("PATH").unwrap_or_default();
    config(
        run,
        12_345.0,
        Some(temp.path()),
        Some(env.unwrap_or_else(|| self::env(&[("PATH", &path)]))),
    )
}

fn empty_index(paths: &[&str]) -> IndexSpec {
    IndexSpec {
        tool: Some(("scip-typescript".to_string(), "0.4.0".to_string())),
        documents: documents(paths),
        ..IndexSpec::default()
    }
}

fn ts_(path: &str) -> IndexedFile {
    file(path, FileLanguage::Typescript)
}

fn json_file(path: &str) -> IndexedFile {
    file(path, FileLanguage::Json)
}

fn js_file(path: &str) -> IndexedFile {
    file(path, FileLanguage::Javascript)
}

fn document_paths(out: &ScipRunOutput) -> Vec<Vec<String>> {
    out.sources
        .iter()
        .map(|s| {
            s.index
                .documents
                .iter()
                .map(|d| d.relative_path.clone())
                .collect()
        })
        .collect()
}

#[test]
fn indexes_the_tsconfig_projects_with_the_pinned_version_and_reads_the_output_back() {
    let root = make_dir(&[
        ("tsconfig.json", "{}"),
        ("src/a.ts", "export const a = 1;\n"),
    ]);
    let temp = empty_dir();
    let (run, calls) = fake_runner(|call, _| {
        write_index_to(call, &empty_index(&["src/a.ts"]));
        done()
    });
    let out = run_scip_typescript(
        root.path(),
        &[json_file("tsconfig.json"), ts_("src/a.ts")],
        &ts_cfg(run, &temp, None),
    )
    .expect("a run");

    let calls = calls_of(&calls);
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.command, "npx");
    assert_eq!(
        call.args[..3],
        ["--yes", "@sourcegraph/scip-typescript@0.4.0", "index"]
    );
    assert_eq!(call.arg("--cwd"), Some(root.path()));
    assert!(call.args.contains(&"--no-progress-bar".to_string()));
    assert_eq!(call.last(), root.path()); // the project: the root directory
    assert!(call
        .arg("--output")
        .expect("--output")
        .starts_with(temp.path()));
    assert!(!call.args.contains(&"--infer-tsconfig".to_string()));
    assert_eq!(call.cwd, root.path());
    assert_eq!(call.timeout_ms, 12_345.0);
    assert!(matches(
        call.env("NODE_OPTIONS").unwrap_or(""),
        "--max-old-space-size=4096"
    ));
    assert_eq!(call.env("NO_COLOR"), Some("1"));

    assert_eq!(out.sources.len(), 1);
    assert_eq!(out.sources[0].path_prefix, "");
    assert_eq!(out.sources[0].default_encoding, ColumnEncoding::Utf16);
    assert!(out.sources[0].excludes_bom);
    assert_eq!(out.sources[0].index.metadata.tool_name, "scip-typescript");
    assert!(temp_entries(temp.path()).is_empty()); // temp dir removed
    assert_eq!(temp_entries(root.path()), ["src", "tsconfig.json"]); // nothing added to the repository
}

#[test]
fn gives_the_tool_room_for_big_repositories_unless_node_options_already_says_how_much() {
    let root = empty_dir();
    let heap = |env: Env| -> Option<String> {
        let temp = empty_dir();
        let (run, calls) = fake_runner(|call, _| {
            write_index_to(call, &empty_index(&["a.ts"]));
            done()
        });
        run_scip_typescript(
            root.path(),
            &[json_file("tsconfig.json")],
            &ts_cfg(run, &temp, Some(env)),
        )
        .expect("a run");
        calls_of(&calls)[0].env("NODE_OPTIONS").map(str::to_string)
    };
    assert_eq!(
        heap(env(&[("PATH", "/bin")])).as_deref(),
        Some("--max-old-space-size=4096")
    );
    assert_eq!(
        heap(env(&[("NODE_OPTIONS", "--no-warnings")])).as_deref(),
        Some("--no-warnings --max-old-space-size=4096")
    );
    assert_eq!(
        heap(env(&[("NODE_OPTIONS", "--max-old-space-size=16000")])).as_deref(),
        Some("--max-old-space-size=16000")
    );
}

#[test]
fn passes_every_project_of_a_monorepo_jsconfig_only_ones_as_files() {
    let root = empty_dir();
    let temp = empty_dir();
    let (run, calls) = fake_runner(|call, _| {
        write_index_to(call, &empty_index(&["a/x.ts", "web/y.js", "z.ts"]));
        done()
    });
    run_scip_typescript(
        root.path(),
        &[
            json_file("a/tsconfig.json"),
            json_file("web/jsconfig.json"),
            json_file("tsconfig.json"),
            ts_("a/x.ts"),
            js_file("web/y.js"),
            ts_("z.ts"),
        ],
        &ts_cfg(run, &temp, None),
    )
    .expect("a run");
    let args = calls_of(&calls)[0].args.clone();
    let jsconfig = args
        .iter()
        .position(|arg| *arg == root.join("web/jsconfig.json"))
        .expect("the jsconfig");
    assert_eq!(
        args[jsconfig - 2..],
        [
            root.path().to_string(),
            root.join("a"),
            root.join("web/jsconfig.json")
        ]
    );
}

#[test]
fn gives_files_no_project_covers_a_synthetic_tsconfig_in_the_temp_directory_second_pass() {
    let root = make_dir(&[
        ("tsconfig.json", "{}"),
        ("src/a.ts", ""),
        ("scripts/b.js", ""),
    ]);
    let temp = empty_dir();
    let synthetic: Arc<Mutex<(String, Value)>> = Arc::new(Mutex::new((String::new(), Value::Null)));
    let seen = Arc::clone(&synthetic);
    let (run, calls) = fake_runner(move |call, n| {
        if n == 0 {
            write_index_to(call, &empty_index(&["src/a.ts"]));
            return done();
        }
        let path = call.last().to_string();
        let json = serde_json::from_str(&read(&path)).expect("the synthetic tsconfig");
        *seen.lock().expect("the tsconfig") = (path, json);
        write_index_to(call, &empty_index(&["scripts/b.js"]));
        done()
    });
    let out = run_scip_typescript(
        root.path(),
        &[
            json_file("tsconfig.json"),
            ts_("src/a.ts"),
            js_file("scripts/b.js"),
            file("notes.md", FileLanguage::Text),
        ],
        &ts_cfg(run, &temp, None),
    )
    .expect("a run");
    let calls = calls_of(&calls);
    assert_eq!(calls.len(), 2);
    let (synthetic_path, synthetic) = synthetic.lock().expect("the tsconfig").clone();
    assert!(synthetic_path.starts_with(temp.path()));
    assert_eq!(synthetic["files"], json!([root.join("scripts/b.js")]));
    assert_eq!(synthetic["compilerOptions"]["allowJs"], json!(true));
    assert_eq!(synthetic["compilerOptions"]["noEmit"], json!(true));
    assert_eq!(
        synthetic["compilerOptions"]["moduleResolution"],
        json!("bundler")
    );
    assert_eq!(calls[1].arg("--cwd"), Some(root.path()));
    assert_eq!(document_paths(&out), [["src/a.ts"], ["scripts/b.js"]]);
    assert!(temp_entries(temp.path()).is_empty());
    assert!(Path::new(&root.join("tsconfig.json")).exists());
}

#[test]
fn without_any_tsconfig_one_synthetic_project_covers_every_typescript_and_javascript_file() {
    let root = make_dir(&[("a.ts", ""), ("b.js", ""), ("c.tsx", "")]);
    let temp = empty_dir();
    let listed: Arc<Mutex<Value>> = Arc::new(Mutex::new(Value::Null));
    let seen = Arc::clone(&listed);
    let (run, calls) = fake_runner(move |call, _| {
        let json: Value = serde_json::from_str(&read(call.last())).expect("the synthetic tsconfig");
        *seen.lock().expect("the files") = json["files"].clone();
        write_index_to(call, &empty_index(&["a.ts"]));
        done()
    });
    run_scip_typescript(
        root.path(),
        &[
            ts_("a.ts"),
            js_file("b.js"),
            file("c.tsx", FileLanguage::Tsx),
            file("x.py", FileLanguage::Python),
        ],
        &ts_cfg(run, &temp, None),
    )
    .expect("a run");
    assert_eq!(calls_of(&calls).len(), 1);
    assert_eq!(
        *listed.lock().expect("the files"),
        json!([root.join("a.ts"), root.join("b.js"), root.join("c.tsx")])
    );
    assert_eq!(temp_entries(root.path()), ["a.ts", "b.js", "c.tsx"]); // no tsconfig.json left behind
}

#[test]
fn keeps_the_first_pass_when_the_second_fails_but_fails_when_there_is_no_first_pass() {
    let root = empty_dir();
    let temp = empty_dir();
    let listed = [
        json_file("tsconfig.json"),
        ts_("src/a.ts"),
        ts_("scripts/b.ts"),
    ];
    let (partial, _) = fake_runner(|call, n| {
        if n == 0 {
            write_index_to(call, &empty_index(&["src/a.ts"]));
            done()
        } else {
            failed(1, "", "boom in b\nsecond line")
        }
    });
    let out =
        run_scip_typescript(root.path(), &listed, &ts_cfg(partial, &temp, None)).expect("a run");
    assert_eq!(out.sources.len(), 1);
    assert_eq!(
        out.warnings,
        ["scip-typescript@0.4.0 could not index the 1 file(s) outside the tsconfig projects: scip-typescript@0.4.0 exited with code 1: boom in b"]
    );

    let (alone, _) = fake_runner(|_, _| failed(1, "", "boom"));
    assert!(matches(
        &message(run_scip_typescript(
            root.path(),
            &[ts_("a.ts")],
            &ts_cfg(alone, &temp, None)
        )),
        "exited with code 1"
    ));
}

#[test]
fn indexes_everything_with_default_compiler_options_when_a_tsconfig_cannot_be_loaded_its_extends_is_not_installed(
) {
    let root = empty_dir();
    let temp = empty_dir();
    let listed = [json_file("tsconfig.json"), ts_("src/a.ts"), js_file("b.js")];
    let synthetic: Arc<Mutex<Value>> = Arc::new(Mutex::new(Value::Null));
    let seen = Arc::clone(&synthetic);
    let (run, calls) = fake_runner(move |call, n| {
        if n == 0 {
            return failed(
                1,
                "error: no files got indexed",
                "error TS6053: File '@sourcegraph/tsconfig' not found.",
            );
        }
        let json: Value = serde_json::from_str(&read(call.last())).expect("the synthetic tsconfig");
        *seen.lock().expect("the files") = json["files"].clone();
        write_index_to(call, &empty_index(&["src/a.ts", "b.js"]));
        done()
    });
    let out = run_scip_typescript(root.path(), &listed, &ts_cfg(run, &temp, None)).expect("a run");
    assert_eq!(calls_of(&calls).len(), 2);
    assert_eq!(
        *synthetic.lock().expect("the files"),
        json!([root.join("src/a.ts"), root.join("b.js")])
    );
    assert_eq!(out.sources.len(), 1);
    assert_eq!(
        out.warnings,
        ["scip-typescript@0.4.0: the tsconfig projects could not be indexed (scip-typescript@0.4.0 exited with code 1: error TS6053: File '@sourcegraph/tsconfig' not found.); indexing every file with default compiler options instead"]
    );
}

#[test]
fn does_not_retry_when_the_tool_could_not_be_started_or_timed_out_and_reports_both_failures_otherwise(
) {
    let root = empty_dir();
    let temp = empty_dir();
    let listed = [json_file("tsconfig.json"), ts_("a.ts")];
    let (run, calls) = fake_runner(|_, _| timed_out());
    assert!(matches(
        &message(run_scip_typescript(
            root.path(),
            &listed,
            &ts_cfg(run, &temp, None)
        )),
        "timed out"
    ));
    assert_eq!(calls_of(&calls).len(), 1);

    let (run, calls) = fake_runner(|_, n| {
        failed(
            1,
            "",
            if n == 0 {
                "bad tsconfig"
            } else {
                "still broken"
            },
        )
    });
    assert!(matches(
        &message(run_scip_typescript(
            root.path(),
            &listed,
            &ts_cfg(run, &temp, None)
        )),
        r"exited with code 1: bad tsconfig; and with default compiler options: scip-typescript@0\.4\.0 exited with code 1: still broken"
    ));
    assert_eq!(calls_of(&calls).len(), 2);
}

#[test]
fn fails_with_the_tools_output_when_it_exits_non_zero_fatal_errors_go_to_stdout() {
    let root = empty_dir();
    let temp = empty_dir();
    let (run, _) = fake_runner(|_, _| {
        failed(
            1,
            "error: no files got indexed",
            "- ./ (missing tsconfig.json)",
        )
    });
    let failure = run_scip_typescript(
        root.path(),
        &[json_file("tsconfig.json")],
        &ts_cfg(run, &temp, None),
    )
    .expect_err("a failure");
    assert!(matches!(failure, RunError::Scip(_))); // toThrow(ScipRunError)
    assert!(matches(
        failure.message(),
        r"scip-typescript@0\.4\.0 exited with code 1:\n- \./ \(missing tsconfig\.json\)\nerror: no files got indexed"
    ));
    assert!(temp_entries(temp.path()).is_empty()); // cleaned up on failure too
}

#[test]
fn reports_timeouts_a_missing_tool_a_missing_output_and_an_undecodable_output() {
    let root = empty_dir();
    let temp = empty_dir();
    let listed = [json_file("tsconfig.json")];
    let fails_with = |run: CommandRunner| -> String {
        message(run_scip_typescript(
            root.path(),
            &listed,
            &ts_cfg(run, &temp, None),
        ))
    };
    assert!(matches(
        &fails_with(fake_runner(|_, _| timed_out()).0),
        "timed out after 12s.*XPL_SCIP_TIMEOUT_MS"
    ));
    let missing: CommandRunner = Arc::new(|_: &str, _: &[String], _: &CommandOptions<'_>| {
        Err(Error::new("spawn npx ENOENT"))
    });
    assert!(matches(
        &fails_with(missing),
        r"could not be started \(is `npx` installed and on PATH\?\): spawn npx ENOENT"
    ));
    assert!(matches(
        &fails_with(idle_runner().0),
        "did not write an index"
    ));
    let (garbage, _) = fake_runner(|call, _| {
        fs::write(call.arg("--output").expect("--output"), [0x12, 0x7f, 1]).expect("write garbage");
        done()
    });
    assert!(matches(&fails_with(garbage), "cannot be decoded"));
}

#[test]
fn hands_warnings_of_a_successful_run_to_the_caller() {
    let root = empty_dir();
    let temp = empty_dir();
    let (run, _) = fake_runner(|call, _| {
        write_index_to(call, &empty_index(&["a.ts"]));
        CommandResult {
            stderr: "Warning: something odd\nfine".to_string(),
            stdout: "done".to_string(),
            ..done()
        }
    });
    let out = run_scip_typescript(
        root.path(),
        &[json_file("tsconfig.json")],
        &ts_cfg(run, &temp, None),
    )
    .expect("a run");
    assert_eq!(
        out.warnings,
        ["scip-typescript@0.4.0: Warning: something odd"]
    );
}

// ─── scip-python ──────────────────────────────────────────────────────────────────────────────────

fn no_text(_: &str) -> Option<String> {
    None
}

#[test]
fn passes_a_project_name_and_version_an_empty_environment_and_no_pip_dependency() {
    let root = make_dir(&[("pyproject.toml", "[project]\nname = \"py-jobrunner\"\n")]);
    let temp = empty_dir();
    let environment: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&environment);
    let (run, calls) = fake_runner(move |call, _| {
        *seen.lock().expect("the environment") =
            read(call.arg("--environment").expect("--environment"));
        write_index_to(
            call,
            &IndexSpec {
                tool: Some(("scip-python".to_string(), "0.6.6".to_string())),
                documents: documents(&["a.py"]),
                ..IndexSpec::default()
            },
        );
        done()
    });
    let out = run_scip_python(
        root.path(),
        &[],
        &|path: &str| {
            (path == "pyproject.toml").then(|| "[project]\nname = \"py-jobrunner\"\n".to_string())
        },
        &config(run, 1000.0, Some(temp.path()), None),
    )
    .expect("a run");
    let calls = calls_of(&calls);
    let call = &calls[0];
    assert_eq!(call.command, "npx");
    assert_eq!(
        call.args[..3],
        ["--yes", "@sourcegraph/scip-python@0.6.6", "index"]
    );
    assert_eq!(call.arg("--project-name"), Some("py-jobrunner"));
    assert_eq!(call.arg("--project-version"), Some("0.0.0"));
    assert_eq!(call.arg("--cwd"), Some(root.path()));
    assert!(call.args.contains(&"--quiet".to_string()));
    assert_eq!(environment.lock().expect("the environment").trim(), "[]");
    assert_eq!(call.cwd, root.path());
    assert_eq!(out.sources[0].path_prefix, "");
    assert_eq!(out.sources[0].default_encoding, ColumnEncoding::Utf16);
    assert!(!out.sources[0].excludes_bom);
    assert!(temp_entries(temp.path()).is_empty());
}

#[test]
fn puts_the_source_roots_on_pythonpath_so_a_src_layout_resolves_import_flask_in_tests() {
    let root = empty_dir();
    let listed = py(&["src/flask/__init__.py", "tests/test_app.py"]);
    let seen = |listed: &[IndexedFile], env: Env| -> Option<String> {
        let (run, calls) = fake_runner(|call, _| {
            write_index_to(call, &index_of(&[]));
            done()
        });
        run_scip_python(
            root.path(),
            listed,
            &no_text,
            &config(run, 1.0, None, Some(env)),
        )
        .expect("a run");
        calls_of(&calls)[0].env("PYTHONPATH").map(str::to_string)
    };
    assert_eq!(
        seen(&listed, env(&[("PATH", "/bin")])),
        Some(root.join("src"))
    );
    assert_eq!(
        seen(
            &listed,
            env(&[("PATH", "/bin"), ("PYTHONPATH", "/opt/extra")])
        ),
        Some(format!("{}:/opt/extra", root.join("src")))
    );
    // nothing to add: the environment is left alone
    assert_eq!(
        seen(&py(&["pkg/__init__.py"]), env(&[("PATH", "/bin")])),
        None
    );
}

#[test]
fn fails_like_the_other_tools() {
    let root = empty_dir();
    let (run, _) = fake_runner(|_, _| failed(1, "", "Experienced Fatal Error While Indexing"));
    assert!(matches(
        &message(run_scip_python(
            root.path(),
            &[],
            &no_text,
            &config(run, 1.0, None, None)
        )),
        r"scip-python@0\.6\.6 exited with code 1:\nExperienced Fatal Error"
    ));
}

// ─── scip-go ──────────────────────────────────────────────────────────────────────────────────────

/// A fake scip-go that writes an index without documents.
fn empty_go() -> (CommandRunner, Calls) {
    fake_runner(|call, _| {
        write_index_to(call, &index_of(&[]));
        done()
    })
}

#[test]
fn runs_once_per_module_in_its_directory_and_prefixes_the_documents() {
    let root = make_dir(&[
        ("go.mod", "module example.com/a\n\ngo 1.22\n"),
        ("svc/api/go.mod", "module example.com/api\n\ngo 1.22\n"),
        ("vendor/x/go.mod", "module x\n"),
    ]);
    let temp = empty_dir();
    let (run, calls) = fake_runner(|call, n| {
        write_index_to(
            call,
            &IndexSpec {
                tool: Some(("scip-go".to_string(), "0.2.7".to_string())),
                documents: documents(&[&format!("m{n}.go")]),
                ..IndexSpec::default()
            },
        );
        done()
    });
    let mut with_flags = process_env();
    with_flags.insert("GOFLAGS".to_string(), "-tags=ci".to_string());
    let out = run_scip_go(
        root.path(),
        &files(&["go.mod", "svc/api/go.mod", "vendor/x/go.mod"]),
        &config(run, 99.0, Some(temp.path()), Some(with_flags)),
    )
    .expect("a run");
    let calls = calls_of(&calls);
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].cwd, root.path());
    assert_eq!(calls[1].cwd, format!("{}/svc/api", calls[0].cwd));
    for call in &calls {
        assert_eq!(call.command, "go");
        assert_eq!(
            call.args[..4],
            [
                "run",
                &format!("{SCIP_GO_PACKAGE}@{SCIP_GO_VERSION}"),
                "index",
                "--output"
            ]
        );
        assert_eq!(call.env("GOFLAGS"), Some("-tags=ci -mod=mod"));
        assert_eq!(call.timeout_ms, 99.0);
    }
    assert_eq!(SCIP_GO_PACKAGE, "github.com/scip-code/scip-go/cmd/scip-go");
    assert_eq!(SCIP_GO_VERSION, "v0.2.7");
    let prefixes: Vec<(&str, ColumnEncoding)> = out
        .sources
        .iter()
        .map(|s| (s.path_prefix.as_str(), s.default_encoding))
        .collect();
    assert_eq!(
        prefixes,
        [
            ("", ColumnEncoding::Utf8),
            ("svc/api", ColumnEncoding::Utf8)
        ]
    );
    assert!(temp_entries(temp.path()).is_empty());
}

#[test]
fn isolates_module_writes_on_success_and_failure_preserving_concurrent_user_edits() {
    let original = "module example.com/a\n\ngo 1.22\n";
    let root = make_dir(&[("go.mod", original)]);
    let root_path = root.path().to_string();
    let (run, _) = fake_runner(move |call, _| {
        fs::write(
            format!("{}/go.mod", call.cwd),
            format!("{original}\nrequire example.com/dep v1.0.0\n"),
        )
        .expect("the tool edits go.mod");
        fs::write(
            format!("{}/go.sum", call.cwd),
            "example.com/dep v1.0.0 h1:x\n",
        )
        .expect("go.sum");
        fs::write(format!("{root_path}/go.mod"), "user edit\n").expect("the user edits go.mod");
        write_index_to(call, &index_of(&[]));
        done()
    });
    run_scip_go(
        root.path(),
        &files(&["go.mod"]),
        &config(run, 1.0, None, None),
    )
    .expect("a run");
    assert_eq!(read(&root.join("go.mod")), "user edit\n");
    assert!(!Path::new(&root.join("go.sum")).exists());

    // A failing tool must not restore over a go.sum edit made while it was running.
    fs::write(root.join("go.sum"), "kept\n").expect("go.sum");
    let root_path = root.path().to_string();
    let (failing, _) = fake_runner(move |call, _| {
        fs::write(format!("{}/go.sum", call.cwd), "changed\n").expect("the tool edits go.sum");
        fs::write(format!("{root_path}/go.sum"), "concurrent edit\n")
            .expect("the user edits go.sum");
        failed(2, "", "go: broken")
    });
    assert!(matches(
        &message(run_scip_go(
            root.path(),
            &files(&["go.mod"]),
            &config(failing, 1.0, None, None)
        )),
        "exited with code 2"
    ));
    assert_eq!(read(&root.join("go.sum")), "concurrent edit\n");
}

#[test]
fn keeps_workspace_members_inside_the_private_copy() {
    for style in ["relative", "absolute", "block", "inline block"] {
        let root = make_dir(&[("svc/go.mod", "module example.com/svc\n\ngo 1.25\n")]);
        let target = if style == "absolute" {
            json_quote(&root.join("svc"))
        } else {
            "./svc".to_string()
        };
        let uses = match style {
            "block" => format!("use (\n // comment\n {target}\n)\n"),
            "inline block" => format!("use ({target})\n"),
            _ => format!("use {target}\n"),
        };
        fs::write(root.join("go.work"), format!("go 1.25\n{uses}")).expect("go.work");
        let root_path = root.path().to_string();
        let (run, _) = fake_runner(move |call, _| {
            let copy = node::path::join(&[&call.cwd, ".."]);
            assert!(
                read(&format!("{copy}/go.work")).contains(&json_quote(&call.cwd)),
                "{style}"
            );
            fs::write(format!("{copy}/go.work.sum"), "tool sum").expect("go.work.sum");
            fs::write(format!("{root_path}/go.work"), "concurrent workspace edit")
                .expect("go.work");
            write_index_to(call, &index_of(&[]));
            done()
        });
        run_scip_go(
            root.path(),
            &files(&["go.work", "svc/go.mod"]),
            &config(run, 1.0, None, None),
        )
        .unwrap_or_else(|error| panic!("{style}: {}", error.message()));
        assert_eq!(
            read(&root.join("go.work")),
            "concurrent workspace edit",
            "{style}"
        );
        assert!(!Path::new(&root.join("go.work.sum")).exists(), "{style}");
    }
}

#[test]
fn rejects_workspace_members_outside_the_root_before_starting_the_tool() {
    let root = make_dir(&[
        ("go.mod", "module example.com/a\n"),
        ("go.work", "go 1.25\nuse ../other\n"),
    ]);
    let (run, calls) = idle_runner();
    assert!(message(run_scip_go(
        root.path(),
        &files(&["go.mod", "go.work"]),
        &config(run, 1.0, None, None)
    ))
    .contains("outside the indexed root"));
    assert!(calls_of(&calls).is_empty());
    run_scip_go(
        root.path(),
        &files(&["go.mod", "go.work"]),
        &config(empty_go().0, 1.0, None, Some(env(&[("GOWORK", "off")]))),
    )
    .expect("a run without the workspace");
}

#[test]
fn dereferences_a_module_metadata_symlink_before_the_tool_can_write_through_it() {
    let root = make_dir(&[("actual.mod", "module example.com/a\n")]);
    symlink(root.join("actual.mod"), root.join("go.mod")).expect("a link");
    let (run, _) = fake_runner(|call, _| {
        fs::write(format!("{}/go.mod", call.cwd), "tool edit").expect("the tool edits go.mod");
        write_index_to(call, &index_of(&[]));
        done()
    });
    run_scip_go(
        root.path(),
        &files(&["go.mod"]),
        &config(run, 1.0, None, None),
    )
    .expect("a run");
    assert_eq!(read(&root.join("actual.mod")), "module example.com/a\n");
}

#[test]
fn preserves_local_replacement_paths_inside_and_outside_the_root() {
    let root = make_dir(&[(
        "go.mod",
        "module example.com/a\nreplace example.com/dep => ../dep\n",
    )]);
    let outside = json_quote(&node::path::join(&[root.path(), "..", "dep"]));
    let (run, _) = fake_runner(move |call, _| {
        assert!(read(&format!("{}/go.mod", call.cwd)).contains(&outside));
        write_index_to(call, &index_of(&[]));
        done()
    });
    run_scip_go(
        root.path(),
        &files(&["go.mod"]),
        &config(run, 1.0, None, None),
    )
    .expect("a run");
    assert!(read(&root.join("go.mod")).contains("=> ../dep"));
}

#[test]
fn keeps_a_go_workspace_go_work_the_go_command_rejects_mod_mod_there() {
    let root = make_dir(&[("go.mod", "module example.com/a\n\ngo 1.22\n")]);
    let flags = |extra: &[&str], env: Env| -> Option<String> {
        let (run, calls) = empty_go();
        let mut listed = vec!["go.mod"];
        listed.extend_from_slice(extra);
        run_scip_go(
            root.path(),
            &files(&listed),
            &config(run, 1.0, None, Some(env)),
        )
        .expect("a run");
        calls_of(&calls)[0].env("GOFLAGS").map(str::to_string)
    };
    assert_eq!(
        flags(&[], env(&[("PATH", "/bin")])).as_deref(),
        Some("-mod=mod")
    );
    assert_eq!(flags(&["go.work"], env(&[("PATH", "/bin")])), None);
    assert_eq!(
        flags(
            &["go.work"],
            env(&[("PATH", "/bin"), ("GOFLAGS", "-tags=ci")])
        )
        .as_deref(),
        Some("-tags=ci")
    );
    assert_eq!(
        flags(&["go.work"], env(&[("PATH", "/bin"), ("GOWORK", "off")])).as_deref(),
        Some("-mod=mod")
    );
    assert_eq!(
        flags(&["vendor/x/go.work"], env(&[("PATH", "/bin")])).as_deref(),
        Some("-mod=mod")
    );
}

#[test]
fn uses_a_vendor_directory_as_it_is_instead_of_forcing_mod_mod_no_network_needed() {
    let root = make_dir(&[
        ("go.mod", "module example.com/a\n\ngo 1.22\n"),
        ("vendor/modules.txt", "# example.com/dep v1.0.0\n"),
        ("other/go.mod", "module example.com/other\n\ngo 1.22\n"),
    ]);
    let (run, calls) = empty_go();
    run_scip_go(
        root.path(),
        &files(&["go.mod", "other/go.mod"]),
        &config(run, 1.0, None, Some(env(&[("PATH", "/bin")]))),
    )
    .expect("a run");
    let flags: Vec<Option<String>> = calls_of(&calls)
        .iter()
        .map(|c| c.env("GOFLAGS").map(str::to_string))
        .collect();
    assert_eq!(flags, [None, Some("-mod=mod".to_string())]);
}

#[test]
fn fails_without_a_go_mod_and_names_the_module_that_failed() {
    let root = empty_dir();
    assert!(matches(
        &message(run_scip_go(
            root.path(),
            &files(&["main.go"]),
            &config(idle_runner().0, 1.0, None, None)
        )),
        r"no go\.mod found"
    ));
    fs::create_dir_all(root.join("svc")).expect("svc");
    let (run, _) = fake_runner(|_, _| failed(1, "", "requires go >= 1.25.0"));
    assert!(matches(
        &message(run_scip_go(
            root.path(),
            &files(&["svc/go.mod"]),
            &config(run, 1.0, None, None)
        )),
        r"scip-go@v0\.2\.7 \(svc\) exited with code 1:\nrequires go >= 1\.25\.0"
    ));
}

// ─── buildIndex with the SCIP resolvers ───────────────────────────────────────────────────────────

fn ts_src() -> Marked {
    marked("export class ⟦A⟧ {\n  ⟦run⟧(): void {}\n}\nexport function ⟦use⟧(): void {\n  new ⟦A⟧().⟦run⟧();\n}\n")
}

fn ts_project() -> Vec<(&'static str, String)> {
    vec![("tsconfig.json", "{}".to_string()), ("a.ts", ts_src().text)]
}

/// A tool that indexes `a.ts` like scip-typescript would, and says which version it is.
fn ts_tool(call: &Call, _: usize) -> CommandResult {
    let src = ts_src();
    let mut occurrences = vec![module_def("a.ts")];
    occurrences.extend(occs(
        &src,
        &[
            (0, &ts("a.ts", "A#"), DEF),
            (1, &ts("a.ts", "A#run()."), DEF),
            (2, &ts("a.ts", "use()."), DEF),
            (3, &ts("a.ts", "A#"), 0),
            (4, &ts("a.ts", "A#run()."), 0),
        ],
    ));
    write_index_to(
        call,
        &IndexSpec {
            tool: Some(("scip-typescript".to_string(), "9.9.9".to_string())),
            documents: vec![DocumentSpec {
                path: "a.ts".to_string(),
                occurrences,
                ..DocumentSpec::default()
            }],
            ..IndexSpec::default()
        },
    );
    done()
}

/// `buildIndex({ root, precise, providers: createScipProviders(options) })`.
fn build_scip(root: &str, precise: &str, options: ScipOptions) -> Result<BuildIndexResult, Error> {
    build_index(BuildIndexOptions {
        precise: Some(precise),
        providers: Some(create_scip_providers(&options)),
        ..BuildIndexOptions::new(root)
    })
}

fn with_run(run: CommandRunner) -> ScipOptions {
    ScipOptions {
        run: Some(run),
        ..ScipOptions::default()
    }
}

fn language(index: &xpl_core::SymbolIndex, name: &str) -> Value {
    common::to_json(&index.languages)[name].clone()
}

#[test]
fn auto_a_failing_tool_becomes_a_warning_and_the_language_keeps_its_heuristic_references() {
    let dir = make_dir(&ts_project());
    let (run, calls) = fake_runner(|_, _| failed(1, "", "npm ERR! network offline"));
    let built = build_scip(
        dir.path(),
        "auto",
        ScipOptions {
            timeout_ms: Some(1000.0),
            ..with_run(run)
        },
    )
    .unwrap();
    assert!(!calls_of(&calls).is_empty());
    assert_eq!(built.warnings.len(), 1);
    let warning = &built.warnings[0];
    assert!(
        Regex::new(r#"^precise provider "scip-typescript" failed \(scip-typescript@0\.4\.0 exited with code 1:"#)
            .unwrap()
            .is_match(warning),
        "{warning}"
    );
    assert!(
        Regex::new(r"(?s)exited with code 1: npm ERR! network offline; and with default compiler options: .*npm ERR! network offline\); using heuristic references for typescript")
            .unwrap()
            .is_match(warning),
        "{warning}"
    );
    assert_eq!(language(&built.index, "typescript")["refs"], "heuristic");
    assert!(!built.index.refs.is_empty());
    assert!(built
        .index
        .refs
        .iter()
        .all(|r| r.resolution.as_str() == "heuristic"));
}

#[test]
fn require_a_failing_tool_fails_the_build() {
    let dir = make_dir(&ts_project());
    let (run, _) = fake_runner(|_, _| failed(1, "", "boom"));
    let Err(error) = build_scip(dir.path(), "require", with_run(run)) else {
        panic!("the build succeeded");
    };
    assert!(
        Regex::new(r#"precise provider "scip-typescript" failed: scip-typescript@0\.4\.0 exited with code 1"#)
            .unwrap()
            .is_match(&error.message),
        "{}",
        error.message
    );
}

#[test]
fn off_no_tool_is_run() {
    let dir = make_dir(&ts_project());
    let (run, calls) = idle_runner();
    build_scip(dir.path(), "off", with_run(run)).unwrap();
    assert!(calls_of(&calls).is_empty());
}

#[test]
fn names_the_tool_from_the_index_metadata_and_marks_the_language_precise() {
    let dir = make_dir(&ts_project());
    let (run, _) = fake_runner(ts_tool);
    let built = build_scip(dir.path(), "require", with_run(run)).unwrap();
    assert_eq!(built.warnings, Vec::<String>::new());
    common::assert_match(
        &language(&built.index, "typescript"),
        json!({ "refs": "precise", "tool": "scip-typescript@9.9.9" }),
    );
    // the references are the tool's, not the heuristic resolver's
    let refs: Vec<String> = built
        .index
        .refs
        .iter()
        .map(|r| {
            format!(
                "{} {} -> {} {}",
                r.kind.as_str(),
                r.from,
                r.to,
                r.resolution.as_str()
            )
        })
        .collect();
    assert_eq!(
        refs,
        [
            "call a.ts#use -> a.ts#A precise",
            "call a.ts#use -> a.ts#A.run precise",
        ]
    );
}

#[test]
fn falls_back_to_the_pinned_version_when_the_index_carries_no_tool_information() {
    let dir = make_dir(&ts_project());
    let (run, _) = fake_runner(|call, _| {
        write_index_to(call, &index_of(&["a.ts"]));
        done()
    });
    let built = build_scip(dir.path(), "auto", with_run(run)).unwrap();
    assert_eq!(
        language(&built.index, "typescript")["tool"],
        "scip-typescript@0.4.0"
    );
}

#[test]
fn a_failing_tool_only_costs_its_own_languages_their_precise_references() {
    let mut files = ts_project();
    files.push(("pkg/__init__.py", String::new()));
    files.push((
        "pkg/m.py",
        "class M:\n    def go(self) -> None:\n        pass\n".to_string(),
    ));
    let dir = make_dir(&files);
    let (run, calls) = fake_runner(|call, _| {
        if call.args.iter().any(|a| a.contains("scip-python")) {
            return failed(1, "", "python broke");
        }
        write_index_to(
            call,
            &IndexSpec {
                tool: Some(("scip-typescript".to_string(), "0.4.0".to_string())),
                ..index_of(&["a.ts"])
            },
        );
        done()
    });
    let built = build_scip(dir.path(), "auto", with_run(run)).unwrap();
    assert_eq!(language(&built.index, "typescript")["refs"], "precise");
    assert_eq!(language(&built.index, "python")["refs"], "heuristic");
    let precise: Vec<&String> = built
        .warnings
        .iter()
        .filter(|w| w.starts_with("precise provider"))
        .collect();
    assert_eq!(precise.len(), 1);
    assert!(
        Regex::new(r#"^precise provider "scip-python" failed \(scip-python@0\.6\.6 exited with code 1:\npython broke\); using heuristic references for python$"#)
            .unwrap()
            .is_match(precise[0]),
        "{}",
        precise[0]
    );
    let commands: Vec<String> = calls_of(&calls).into_iter().map(|c| c.command).collect();
    assert_eq!(commands, ["npx", "npx"]);
}

#[test]
fn a_file_with_occurrences_that_do_not_fit_it_changed_while_indexing_line_directives_keeps_heuristic_references(
) {
    let dir = make_dir(&ts_project());
    let (run, _) = fake_runner(|call, _| {
        write_index_to(
            call,
            &IndexSpec {
                documents: vec![DocumentSpec {
                    path: "a.ts".to_string(),
                    occurrences: vec![common::scip::OccurrenceSpec {
                        range: vec![99, 0, 1],
                        symbol: Some("x".to_string()),
                        roles: Some(DEF),
                        enclosing_range: None,
                    }],
                    ..DocumentSpec::default()
                }],
                ..IndexSpec::default()
            },
        );
        done()
    });
    let built = build_scip(dir.path(), "auto", with_run(run)).unwrap();
    assert_eq!(
        built.warnings,
        [
            "scip-typescript@0.4.0: 1 file(s) have positions outside their text (changed while indexing, or `//line` directives of generated code); they keep heuristic references: a.ts",
            r#"precise provider "scip-typescript" failed (the tool described none of the 1 typescript file(s)); using heuristic references for typescript"#,
        ]
    );
}

#[test]
fn files_the_tool_did_not_describe_keep_their_heuristic_references_and_are_counted_and_named_in_a_warning_not_vendored_or_test_data(
) {
    let mut files = ts_project();
    files.push((
        "extra.ts",
        "import { A } from \"./a.ts\";\nexport function extra(): void {\n  new A().run();\n}\n"
            .to_string(),
    ));
    files.push(("testdata/sample.ts", "export const y = 1;\n".to_string()));
    let dir = make_dir(&files);
    // the (fake) tool describes a.ts only, in both passes
    let (run, _) = fake_runner(ts_tool);
    let built = build_scip(dir.path(), "auto", with_run(run)).unwrap();
    assert_eq!(built.warnings.len(), 1);
    assert!(
        Regex::new(r"^scip-typescript@9\.9\.9 did not describe 1 file\(s\).*; their references stay heuristic: extra\.ts$")
            .unwrap()
            .is_match(&built.warnings[0]),
        "{}",
        built.warnings[0]
    );
    common::assert_match(
        &language(&built.index, "typescript"),
        json!({
            "refs": "precise",
            "tool": "scip-typescript@9.9.9",
            "heuristicFiles": 2, // extra.ts and testdata/sample.ts
        }),
    );
    let by = |file: &str| -> Vec<&xpl_core::Reference> {
        built
            .index
            .refs
            .iter()
            .filter(|r| r.from.starts_with(&format!("{file}#")))
            .collect()
    };
    let resolutions: Vec<&str> = by("a.ts").iter().map(|r| r.resolution.as_str()).collect();
    assert_eq!(resolutions, ["precise", "precise"]);
    assert!(!by("extra.ts").is_empty());
    assert!(by("extra.ts")
        .iter()
        .all(|r| r.resolution.as_str() == "heuristic"));
    let extra: Vec<String> = by("extra.ts")
        .iter()
        .map(|r| format!("{} {} -> {}", r.kind.as_str(), r.from, r.to))
        .collect();
    assert!(extra.contains(&"call extra.ts#extra -> a.ts#A.run".to_string()));
}

#[test]
fn real_processes_tools_that_are_not_installed_degrade_to_a_warning_auto_or_fail_require() {
    let dir = make_dir(&ts_project());
    // an empty PATH: `npx` cannot be found, whatever the machine has installed
    let options = || ScipOptions {
        env: Some(env(&[("PATH", "")])),
        ..ScipOptions::default()
    };
    let auto = build_scip(dir.path(), "auto", options()).unwrap();
    assert_eq!(auto.warnings.len(), 1);
    assert!(
        Regex::new(r#"^precise provider "scip-typescript" failed \(scip-typescript@0\.4\.0 could not be started \(is `npx` installed and on PATH\?\).*\); using heuristic references for typescript$"#)
            .unwrap()
            .is_match(&auto.warnings[0]),
        "{}",
        auto.warnings[0]
    );
    assert_eq!(language(&auto.index, "typescript")["refs"], "heuristic");
    let Err(error) = build_scip(dir.path(), "require", options()) else {
        panic!("the build succeeded");
    };
    assert!(
        Regex::new(r#"precise provider "scip-typescript" failed: scip-typescript@0\.4\.0 could not be started"#)
            .unwrap()
            .is_match(&error.message),
        "{}",
        error.message
    );
}

#[test]
fn passes_the_configured_timeout_to_the_tools() {
    let dir = make_dir(&ts_project());
    let (run, calls) = fake_runner(ts_tool);
    build_scip(
        dir.path(),
        "auto",
        ScipOptions {
            timeout_ms: Some(4242.0),
            ..with_run(run)
        },
    )
    .unwrap();
    assert!(calls_of(&calls).iter().all(|c| c.timeout_ms == 4242.0));
}

// ─── What TypeScript does with made-up tools on PATH (the TypeScript recorder) ────────────────

fn recorded() -> Value {
    let path = golden_dir().join("scip").join("tools.json");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("golden JSON")
}

fn rows<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn sha(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A fresh directory with `root/`, `temp/` and `bin/`.
fn work_dir() -> TempDir {
    let work = empty_dir();
    for name in ["root", "temp", "bin"] {
        fs::create_dir(work.join(name)).expect("a directory");
    }
    work
}

/// The paths of this run are named, so that they compare with the record.
fn named(text: &str, work: &str) -> String {
    let random = Regex::new("xpl-scip-[A-Za-z0-9]{6}").expect("a pattern");
    random
        .replace_all(&text.replace(work, "$WORK"), "xpl-scip-$$R")
        .into_owned()
}

fn placed(text: &str, work: &str) -> String {
    text.replace("$WORK", work)
}

fn placed_env(env: &Value, work: &str) -> Env {
    env.as_object()
        .map(|env| {
            env.iter()
                .map(|(name, value)| (name.clone(), placed(text(value), work)))
                .collect()
        })
        .unwrap_or_default()
}

fn write_with_mode(path: &str, content: &[u8], mode: u32) {
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent).expect("the directory of a file");
    }
    fs::write(path, content).expect("write a file");
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set the mode");
}

/// The files of a case: `{ path: [content, mode?] }`.
fn write_files(dir: &str, work: &str, files: &Value, default_mode: u32) {
    for (file, entry) in files.as_object().into_iter().flatten() {
        let mode = entry[1].as_u64().map_or(default_mode, |mode| mode as u32);
        write_with_mode(
            &format!("{dir}/{file}"),
            placed(text(&entry[0]), work).as_bytes(),
            mode,
        );
    }
}

/// What `run_command` gave: long output as its length in UTF-16 units and a hash.
fn shown(value: &str, work: &str) -> Value {
    let value = named(value, work);
    let length = utf16_len(&value);
    if length > 2000 {
        json!({ "length": length, "sha": sha(&value), "end": js_slice(&value, -20, None) })
    } else {
        Value::String(value)
    }
}

fn timeout_of(value: &Value) -> f64 {
    match value {
        Value::String(name) if name == "NaN" => f64::NAN,
        Value::String(name) if name == "Infinity" => f64::INFINITY,
        other => other.as_f64().expect("a timeout"),
    }
}

#[test]
fn run_command_gives_what_typescript_gives_for_the_same_shell_commands() {
    let recorded = recorded();
    let cases = rows(&recorded, "commands");
    assert!(cases.len() > 35);
    for case in cases {
        let name = text(&case["name"]);
        let work = work_dir();
        write_files(work.path(), work.path(), &case["files"], 0o644);
        let env = match case.get("env") {
            Some(env) => placed_env(env, work.path()),
            None => self::env(&[("PATH", "/usr/local/bin:/usr/bin:/bin")]),
        };
        let cwd = match case["cwd"].as_str() {
            Some(cwd) => work.join(cwd),
            None => work.path().to_string(),
        };
        let args: Vec<String> = serde_json::from_value(case["args"].clone()).expect("args");
        let result = run_command(
            text(&case["command"]),
            &args,
            &CommandOptions {
                signal: None,
                cwd: &cwd,
                env: &env,
                timeout_ms: timeout_of(&case["timeoutMs"]),
            },
        );
        let outcome = match result {
            Ok(result) => json!({
                "code": result.code,
                "stdout": shown(&result.stdout, work.path()),
                "stderr": shown(&result.stderr, work.path()),
                "timedOut": result.timed_out,
            }),
            Err(error) => json!({ "error": named(&error.message, work.path()) }),
        };
        assert_eq!(outcome, case["result"], "{name}");
    }
}

/// Every entry under `dir`, sorted: `path` for a file or a link, `path/` for a directory.
fn tree(dir: &str, prefix: &str, rows: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(String, bool)> = entries
        .flatten()
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.file_type().is_ok_and(|kind| kind.is_dir()),
            )
        })
        .collect();
    entries.sort();
    for (name, is_dir) in entries {
        if is_dir {
            rows.push(format!("{prefix}{name}/"));
            tree(&format!("{dir}/{name}"), &format!("{prefix}{name}/"), rows);
        } else {
            rows.push(format!("{prefix}{name}"));
        }
    }
}

fn tree_of(dir: &str) -> Vec<String> {
    let mut rows = Vec::new();
    tree(dir, "", &mut rows);
    rows
}

#[test]
fn the_runners_call_a_fake_tool_on_path_as_typescript_calls_it() {
    let recorded = recorded();
    let cases = rows(&recorded, "tools");
    assert!(cases.len() >= 30);
    for case in cases {
        let name = text(&case["name"]);
        let work = work_dir();
        let root = work.join(case["root"].as_str().unwrap_or("root"));
        for (file, content) in case["repository"].as_object().into_iter().flatten() {
            let abs = format!("{}/{file}", work.join("root"));
            if let Some(parent) = Path::new(&abs).parent() {
                fs::create_dir_all(parent).expect("the directory of a file");
            }
            match text(content).strip_prefix("-> ") {
                Some(target) => symlink(target, &abs).expect("a link"),
                None => {
                    let mode = if abs.ends_with("/npx") { 0o755 } else { 0o644 };
                    write_with_mode(&abs, text(content).as_bytes(), mode);
                }
            }
        }
        write_files(&work.join("bin"), work.path(), &case["bin"], 0o755);
        for (file, bytes) in case["indexes"].as_object().into_iter().flatten() {
            fs::write(format!("{}/{file}", work.join("bin")), base64(text(bytes)))
                .expect("an index");
        }
        let before = tree_of(&work.join("root"));
        let listed: Vec<IndexedFile> = rows(case, "files")
            .iter()
            .map(|entry| {
                file(
                    text(&entry[0]),
                    serde_json::from_value(entry[1].clone()).expect("a language"),
                )
            })
            .collect();
        let system_temp = case["systemTemp"] == json!(true);
        let cfg = ScipRunConfig {
            signal: None,
            timeout_ms: timeout_of(&case["timeoutMs"]),
            run: Arc::new(run_command),
            temp_root: (!system_temp).then(|| work.join("temp")),
            env: Some(placed_env(&case["env"], work.path())),
        };
        let read_text = |file: &str| fs::read_to_string(format!("{root}/{file}")).ok();
        let result = match text(&case["tool"]) {
            "typescript" => run_scip_typescript(&root, &listed, &cfg),
            "python" => run_scip_python(&root, &listed, &read_text, &cfg),
            _ => run_scip_go(&root, &listed, &cfg),
        };
        // TypeScript ran this case with TMPDIR set for the whole process. A test cannot do that while others
        // run, so the port uses the temp directory of this process and its name is put in place here.
        let named = |value: &str| -> String {
            let value = if system_temp {
                value.replace(
                    &format!("{}/xpl-scip-", node::tmpdir()),
                    &format!("{}/xpl-scip-", work.join("temp")),
                )
            } else {
                value.to_string()
            };
            self::named(&value, work.path())
        };
        let outcome = match result {
            Ok(out) => json!({
                "sources": out.sources.iter().map(|s| json!({
                    "pathPrefix": s.path_prefix,
                    "defaultEncoding": s.default_encoding,
                    "excludesBom": s.excludes_bom,
                    "documents": s.index.documents.iter().map(|d| d.relative_path.as_str()).collect::<Vec<_>>(),
                    "index": sha(&json_stringify(&sorted_keys(&serde_json::to_value(&s.index).expect("an index")))),
                })).collect::<Vec<_>>(),
                "warnings": out.warnings.iter().map(|w| named(w)).collect::<Vec<_>>(),
            }),
            Err(error) => json!({
                "error": named(error.message()),
                "kind": match &error {
                    RunError::Scip(error) => Value::String(match error.kind {
                        ScipRunErrorKind::Exit => "exit",
                        ScipRunErrorKind::Environment => "environment",
                        ScipRunErrorKind::Output => "output",
                    }.to_string()),
                    RunError::Other(_) => Value::Null,
                },
            }),
        };
        assert_eq!(outcome, case["result"], "{name}");
        let log: Vec<String> = match fs::read_to_string(work.join("bin/log")) {
            Ok(log) => named(&log).split('\n').map(str::to_string).collect(),
            Err(_) => Vec::new(),
        };
        let expected: Vec<String> = rows(case, "log")
            .iter()
            .map(|line| text(line).to_string())
            .collect();
        assert_eq!(log, expected, "{name}: how the tool was called");
        // what the run left behind: nothing in the temp directory, and the repository as it was
        let left: Vec<Value> = tree_of(&work.join("temp"))
            .into_iter()
            .map(Value::String)
            .collect();
        assert_eq!(
            Value::Array(left),
            case["temp"],
            "{name}: the temp directory"
        );
        assert_eq!(
            json!(tree_of(&work.join("root")) == before),
            case["repositoryUntouched"],
            "{name}: the repository"
        );
    }
}
