//! The differential test of the shell: the Rust binary and the TypeScript CLI are run with the same
//! arguments, and stdout, stderr and the exit code must be equal, byte for byte.
//!
//! It covers what the shell itself answers: the top-level help and version, every `<command> --help`, an
//! unknown command, an unknown option on each command, usage errors found before a command runs, and
//! `completion` for each shell. None of these differs for a Rust build. PORTING.md, "What the binary
//! carries", lists the places that do; they are inside `doctor`, `skill`, `__smoke` and the viewer page.
//!
//! The TypeScript CLI is `packages/cli/dist/xpl.mjs` of this checkout (`npm run build` makes it), or the file
//! `XPL_TS_CLI` names. Without it, or without `node`, the test says so and passes.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use common::{make_temp_dir, repo_root};
use xpl_cli::cli::commands;
use xpl_cli::node_path::join;

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// The TypeScript CLI to compare with, or why there is none.
fn typescript_cli() -> Result<String, String> {
    let node = Command::new("node").arg("--version").output();
    if !node.is_ok_and(|output| output.status.success()) {
        return Err("`node` is not installed".to_string());
    }
    let built = join(&[&repo_root(), "packages/cli/dist/xpl.mjs"]);
    let candidates = [
        std::env::var("XPL_TS_CLI").ok(),
        Some(built.clone()),
        // a git worktree has no build of its own: the main checkout of the machine the port is made on
        Some("/home/user/xpl/packages/cli/dist/xpl.mjs".to_string()),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|path| Path::new(path).is_file())
        .ok_or_else(|| {
            format!(
                "no TypeScript CLI at {built}: run `npm run build`, or set XPL_TS_CLI=<xpl.mjs>"
            )
        })
}

fn cases() -> Vec<Vec<String>> {
    let mut cases: Vec<Vec<&str>> = vec![
        // help and version
        vec![],
        vec!["--help"],
        vec!["-h"],
        vec!["help"],
        vec!["--version"],
        vec!["-v"],
        vec!["-hv"],
        vec!["--json"],
        vec!["--json", "--help"],
        vec!["--help", "extra"],
        vec!["help", "help"],
        vec!["help", "draft", "path"],
        vec!["draft", "nope", "--help"],
        vec!["completion", "-h", "bash"],
        vec!["-v", "completion"],
        // unknown commands
        vec!["nope"],
        vec!["indx"],
        vec!["inde"],
        vec!["in"],
        vec!["s"],
        vec!["complet"],
        vec!["COMPLETION"],
        vec!["zzzzzzzz"],
        vec!["--json", "nope"],
        vec!["nope", "--json"],
        vec!["help", "nope"],
        vec![""],
        vec!["completion ", "bash"],
        vec!["héllo😀"],
        vec!["--json", "héllo😀"],
        vec!["__nope"],
        // global options
        vec!["--root"],
        vec!["--root", "x"],
        vec!["--root", "x", "completion", "bash"],
        vec!["--index"],
        vec!["--index", "completion", "bash"],
        vec!["-x"],
        vec!["--", "completion", "bash"],
        vec!["completion", "--root", "/nonexistent", "bash"],
        vec!["completion", "--root", "/nonexistent", "bash", "--json"],
        vec!["completion", "bash", "--root"],
        vec!["completion", "bash", "--root="],
        vec!["completion", "bash", "--root=a=b"],
        vec!["completion", "bash", "--root", "-x"],
        vec!["completion", "bash", "--root", "--json"],
        vec!["completion", "bash", "--root", "-5"],
        vec!["--root", ".", "completion", "bash", "--root", ".."],
        vec!["show", "--json", "--root", "/etc/passwd", "x"],
        vec!["completion", "bash", "--json=1"],
        vec!["completion", "bash", "--index"],
        vec!["completion", "bash", "-h=1"],
        // completion
        vec!["completion"],
        vec!["completion", "bash"],
        vec!["completion", "zsh"],
        vec!["completion", "fish"],
        vec!["completion", "bash", "--json"],
        vec!["completion", "zsh", "--json"],
        vec!["completion", "--json", "fish"],
        vec!["completion", "tcsh"],
        vec!["completion", "tcsh", "--json"],
        vec!["completion", ""],
        vec!["completion", "-"],
        vec!["completion", "bash", "extra"],
        vec!["completion", "--", "bash"],
        vec!["completion", "bash", "--"],
        vec!["completion", "--", "--json"],
        vec!["completion", "bash", "--", "--json"],
        // usage errors found before the command runs
        vec!["completion", "bash", "-x"],
        vec!["completion", "bash", "-5"],
        vec!["completion", "bash", "-"],
        vec!["completion", "bash", "--jso"],
        vec!["completion", "bash", "--roo", "x"],
        vec!["completion", "bash", "--=x"],
        vec!["completion", "bash", "---x"],
        vec!["completion", "bash", "--héllo"],
        vec!["show"],
        vec!["show", "--json"],
        vec!["show", "a", "b"],
        vec!["show", "--context"],
        vec!["show", "x", "--context", "-1"],
        vec!["show", "x", "--refs=1"],
        vec!["show", "x", "--no-refs"],
        vec!["search", "-i"],
        vec!["search", "-ix"],
        vec!["update", "-o"],
        vec!["update", "x", "-o", "-h"],
        vec!["update", "x", "-o", "-x"],
        vec!["outline", "--kind"],
        vec!["outline", "--kind", "--json"],
        vec!["outline", "--kind", "-x"],
        vec!["outline", "--kind", "a", "--kind", "b", "--kin", "c"],
        vec!["outline", "-k"],
        vec!["outline", "--depht", "3"],
        vec!["outline", "--limit", "-1"],
        vec!["outline", "--limit", "-1", "--json"],
        vec!["outline", "--root", "/definitely/not/a/dir"],
        vec!["new", "demo", "--title", "-x"],
        vec!["validate", "a", "b"],
        vec!["draft"],
        vec!["stage"],
        vec!["pr"],
        vec!["pr", "a"],
        vec!["pr", "a", "b", "c", "d"],
        vec!["anchors", "a", "b", "c", "d", "--nope"],
        vec!["view", "--port"],
        vec!["view", "--port", "-1"],
        vec!["live", "--quiet", "-5"],
    ];
    let kinds = ["change", "repo", "path", "map", "class", "states", "data"];
    for kind in &kinds {
        cases.push(vec!["draft", kind, "--help"]);
    }
    for command in commands() {
        cases.push(vec![command.name, "--help"]);
        cases.push(vec!["--help", command.name]);
        cases.push(vec!["help", command.name]);
        cases.push(vec![command.name, "--nope"]);
        cases.push(vec![command.name, "--nope", "--json"]);
    }
    cases
        .into_iter()
        .map(|argv| argv.into_iter().map(str::to_string).collect())
        .collect()
}

struct Answer {
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
}

fn answer(mut command: Command, argv: &[String], cwd: &str) -> Answer {
    let output = command
        .args(argv)
        .current_dir(cwd)
        .env_remove("XPL_DEBUG")
        .env_remove("XPL_VIEWER_HTML")
        .stdin(Stdio::null())
        .output()
        .expect("the command runs");
    Answer {
        code: output.status.code(),
        out: output.stdout,
        err: output.stderr,
    }
}

/// Where two outputs part: the first line that differs, from each.
fn first_difference(name: &str, rust: &[u8], node: &[u8]) -> String {
    let (rust, node) = (String::from_utf8_lossy(rust), String::from_utf8_lossy(node));
    let line = rust
        .split('\n')
        .zip(node.split('\n'))
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| rust.split('\n').count().min(node.split('\n').count()));
    let at = |text: &str| {
        text.split('\n')
            .nth(line)
            .unwrap_or("(nothing)")
            .to_string()
    };
    format!(
        "  {name}, line {}:\n    rust: {}\n    node: {}",
        line + 1,
        at(&rust),
        at(&node)
    )
}

#[test]
fn the_rust_binary_answers_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!("differential test skipped: {why}"));
            return;
        }
    };
    let cwd = make_temp_dir();
    let cases = cases();
    let next = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    // three at a time: starting Node is most of the time this takes
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some(argv) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let rust = answer(Command::new(env!("CARGO_BIN_EXE_xpl")), argv, &cwd);
                    let mut node = Command::new("node");
                    node.arg(&script);
                    let node = answer(node, argv, &cwd);
                    let mut parts = Vec::new();
                    if rust.code != node.code {
                        parts.push(format!(
                            "  exit code: rust {:?}, node {:?}",
                            rust.code, node.code
                        ));
                    }
                    if rust.out != node.out {
                        parts.push(first_difference("stdout", &rust.out, &node.out));
                    }
                    if rust.err != node.err {
                        parts.push(first_difference("stderr", &rust.err, &node.err));
                    }
                    if !parts.is_empty() {
                        let found = format!("xpl {}\n{}", argv.join(" "), parts.join("\n"));
                        differences.lock().expect("the list").push(found);
                    }
                }
            });
        }
    });
    let mut differences = differences.into_inner().expect("the list");
    differences.sort();
    say(&format!(
        "differential test: {} invocations compared with {script}, {} differ",
        cases.len(),
        differences.len()
    ));
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
