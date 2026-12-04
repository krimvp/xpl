//! The differential test of `index`, `change`, `pr prepare` and `pr cleanup`: the Rust binary and the
//! TypeScript CLI run the same steps on fresh copies of the same directory, at the same path, and stdout,
//! stderr, the exit code and the files they leave must be equal, byte for byte.
//!
//! These commands write, so every scenario starts from a seed directory: the test copies it to one path, runs
//! the Rust binary there, records the tree (every file but `.git/` and the facts cache `.explainer/cache`,
//! which each implementation keeps in its own format), removes it, and does the same with Node.
//!
//! What varies between two runs is replaced before the comparison, in output and in files alike: the random
//! name of a prepared PR input (`input-XXXXXX`), its `preparedAt`, the timings of `index --verbose` and
//! `index --json`, and the `sha256` of a PR input index, which names the index file of that same tree (the
//! test checks it before replacing it: the index holds the random path).
//!
//! The directories: every fixture as it is (not git), with its guides in a git repository, and with a history
//! the test makes: a base commit, two head commits that edit, cut, rename, delete and add source files, a lock
//! file and a file over the 1 MB limit, a side branch and an unrelated root commit. Each history is indexed at
//! its head and has a guide `demo` (made by the TypeScript `xpl new`). A copy of `pr.test.ts`'s repository and
//! every history are also served as GitHub PR 7 of `team/project` through a fake `gh` and git's `insteadOf`.
//!
//! `XPL_DIFF_REPOS` adds real repositories, as in `differential_commands.rs` (`<path>` or `<path>@<revision>`):
//! the test unpacks the revision with `git archive`, commits it as the base of a history, and runs a part of the
//! scenarios there. `XPL_DIFF_ONLY` keeps the directories it names (`ts-jobrunner,pr-ts`); `XPL_DIFF_VERBOSE`
//! prints the exit codes and the first line of stderr of every scenario.
//!
//! Without the TypeScript CLI (see `common::typescript_cli`) the test says so and passes.

mod common;

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use common::{
    clone_dir, copy_fixture, fixtures_dir, git, index_dir, make_temp_dir, make_temp_dir_named,
    read_file, typescript_cli, write_file, xpl, xpl_ts,
};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

// ─── Scenarios ──────────────────────────────────────────────────────────────────────────────────

/// A step between two command lines: it gets the copy and the PR inputs made so far.
type Action = Arc<dyn Fn(&str, &[String]) + Send + Sync>;

#[derive(Clone)]
enum Step {
    /// `{dir}` is the copy, `{PATH}` the PATH of the test, `{input1}`, `{input2}` the PR inputs in the order
    /// the steps made them.
    Run(Vec<String>),
    Do(Action),
}

#[derive(Clone)]
struct Scenario {
    corpus: String,
    /// The column of the report.
    column: &'static str,
    seed: String,
    /// Working directory, relative to the copy.
    cwd: String,
    /// Set in this order: a later entry of the same name wins.
    env: Vec<(String, String)>,
    steps: Vec<Step>,
}

impl Scenario {
    fn new(corpus: &str, column: &'static str, seed: &str) -> Scenario {
        Scenario {
            corpus: corpus.to_string(),
            column,
            seed: seed.to_string(),
            cwd: String::new(),
            env: Vec::new(),
            steps: Vec::new(),
        }
    }

    fn run(mut self, argv: &[&str]) -> Scenario {
        self.steps.push(Step::Run(
            argv.iter().map(|arg| (*arg).to_string()).collect(),
        ));
        self
    }

    fn then(mut self, action: impl Fn(&str, &[String]) + Send + Sync + 'static) -> Scenario {
        self.steps.push(Step::Do(Arc::new(action)));
        self
    }

    fn env(mut self, name: &str, value: &str) -> Scenario {
        self.env.push((name.to_string(), value.to_string()));
        self
    }

    fn cwd(mut self, cwd: &str) -> Scenario {
        self.cwd = cwd.to_string();
        self
    }
}

// ─── Directories ────────────────────────────────────────────────────────────────────────────────

/// `git` with fixed dates, for commits a step makes: both copies must get the same ids.
fn git_fixed(cwd: &str, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_AUTHOR_DATE", "2026-01-02T03:04:05Z")
        .env("GIT_COMMITTER_DATE", "2026-01-02T03:04:05Z")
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

/// The comment of a language and a small function in it, by file extension.
fn language(ext: &str) -> (&'static str, &'static str, &'static str) {
    match ext {
        "py" => (
            "#",
            "def added():\n    return 1\n",
            "\n\ndef added_twice():\n    return added() * 2\n",
        ),
        "rb" => (
            "#",
            "def added\n  1\nend\n",
            "\ndef added_twice\n  added * 2\nend\n",
        ),
        "go" => (
            "//",
            "package added\n\nfunc Added() int {\n\treturn 1\n}\n",
            "\nfunc AddedTwice() int {\n\treturn Added() * 2\n}\n",
        ),
        "java" => (
            "//",
            "public class Added {\n  public int added() { return 1; }\n}\n",
            "class AddedTwice {\n  int twice() { return new Added().added() * 2; }\n}\n",
        ),
        "rs" => (
            "//",
            "pub fn added() -> i32 {\n    1\n}\n",
            "\npub fn added_twice() -> i32 {\n    added() * 2\n}\n",
        ),
        "php" => (
            "//",
            "<?php\nfunction added() {\n  return 1;\n}\n",
            "function added_twice() {\n  return added() * 2;\n}\n",
        ),
        _ => (
            "//",
            "export function added(): number {\n  return 1;\n}\n",
            "\nexport function addedTwice(): number {\n  return added() * 2;\n}\n",
        ),
    }
}

const SOURCE_EXTS: [&str; 9] = ["ts", "tsx", "js", "py", "go", "java", "rs", "rb", "php"];

fn ext_of(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(_, ext)| ext)
}

/// The source files git tracks in `dir`, sorted.
fn sources(dir: &str) -> Vec<String> {
    let mut files: Vec<String> = git(dir, &["ls-files"])
        .lines()
        .filter(|path| !path.starts_with(".explainer/") && SOURCE_EXTS.contains(&ext_of(path)))
        .map(str::to_string)
        .collect();
    files.sort();
    files
}

/// Appends a comment to line `at` (0-based, kept in range) of `path`.
fn mark_line(dir: &str, path: &str, at: usize, words: &str) {
    let (comment, _, _) = language(ext_of(path));
    let text = read_file(dir, path);
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let at = at.min(lines.len().saturating_sub(1));
    lines[at].push_str(&format!(" {comment} {words}"));
    write_file(dir, path, &lines.join("\n"));
}

fn big(word: &str) -> String {
    format!("<p>{word}</p>\n").repeat(100_000)
}

/// What a history is made of: the files it edits.
struct History {
    /// Edited in both head commits, in the side branch and in the working tree.
    edited: String,
    ext: String,
}

/// Turns `dir` (any files, git or not) into a history: a base commit with a lock file and a big page, an
/// unrelated root commit `lonely`, a branch `side` from the base, and two head commits on `main`.
fn make_history(dir: &str) -> History {
    write_file(dir, "yarn.lock", "a@1\n");
    write_file(dir, "site/big.html", &big("one"));
    if !Path::new(&format!("{dir}/.git")).exists() {
        git(dir, &["init", "-q", "-b", "main"]);
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "base"]);
    git(dir, &["checkout", "-q", "--orphan", "lonely"]);
    git(dir, &["commit", "-q", "-m", "lonely"]);
    git(dir, &["checkout", "-q", "main"]);
    let files = sources(dir);
    assert!(
        files.len() >= 4,
        "{dir} has too few source files for a history"
    );
    let pick = |part: usize| files[part * files.len() / 4].clone();
    let (edited, renamed, deleted, cut) = (pick(0), pick(1), pick(2), pick(3));
    let ext = ext_of(&edited).to_string();
    let (_, snippet, more) = language(&ext);
    git(dir, &["checkout", "-q", "-b", "side"]);
    mark_line(dir, &edited, 0, "edited on the side branch");
    git(dir, &["commit", "-q", "-am", "side"]);
    git(dir, &["checkout", "-q", "main"]);

    let lines = read_file(dir, &edited).split('\n').count();
    mark_line(dir, &edited, lines / 2, "edited in head1");
    let text = read_file(dir, &cut);
    let mut cut_lines: Vec<&str> = text.split('\n').collect();
    if cut_lines.len() >= 6 {
        let from = cut_lines.len() / 3;
        cut_lines.drain(from..from + 3);
    }
    write_file(dir, &cut, &cut_lines.join("\n"));
    let (folder, name) = renamed.rsplit_once('/').unwrap_or(("", &renamed));
    let target = if folder.is_empty() {
        format!("renamed_{name}")
    } else {
        format!("{folder}/renamed_{name}")
    };
    std::fs::rename(format!("{dir}/{renamed}"), format!("{dir}/{target}")).expect("a rename");
    std::fs::remove_file(format!("{dir}/{deleted}")).expect("the file goes");
    write_file(dir, &format!("added_by_change.{ext}"), snippet);
    write_file(dir, "yarn.lock", "a@2\n");
    write_file(dir, "site/big.html", &big("two"));
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "head1"]);

    mark_line(dir, &edited, lines / 4, "edited in head2");
    write_file(
        dir,
        &format!("added_by_change.{ext}"),
        &format!("{snippet}{more}"),
    );
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "head2"]);
    History { edited, ext }
}

/// Copies the guides a fixture commits into `dir`.
fn add_guides(dir: &str, fixture: &str) {
    let folder = format!("{}/{fixture}/.explainer", fixtures_dir());
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.ends_with(".explainer.json") {
            let text = std::fs::read_to_string(entry.path()).expect("a guide");
            write_file(dir, &format!(".explainer/{file}"), &text);
        }
    }
}

fn ok(dir: &str, argv: &[&str], ts: bool) {
    let result = if ts {
        xpl_ts(dir, argv)
    } else {
        xpl(dir, argv)
    };
    assert_eq!(
        result.code, 0,
        "xpl {argv:?} in {dir}: {}\n{}",
        result.err, result.out
    );
}

/// The seeds of a history: indexed at its head with a guide `demo`; and copies of it with an edited working
/// tree indexed again (`dirty`), with a recorded change and edits after the index (`stale`), and with a
/// recorded change whose head is no longer checked out (`moved`).
struct Histories {
    hist: String,
    dirty: String,
    stale: String,
    moved: String,
}

fn histories(dir: String) -> Histories {
    let history = make_history(&dir);
    index_dir(&dir);
    ok(&dir, &["new", "demo"], true);
    let (comment, snippet, _) = language(&history.ext);
    let dirty = clone_dir(&dir);
    edit_end(
        &dirty,
        &history.edited,
        &format!("{comment} edited in the working tree\n"),
    );
    write_file(
        &dirty,
        &format!("untracked_by_change.{}", history.ext),
        snippet,
    );
    std::fs::remove_file(format!("{dirty}/yarn.lock")).expect("the file goes");
    index_dir(&dirty);
    let stale = clone_dir(&dir);
    ok(&stale, &["change", "demo", "HEAD~1..HEAD"], false);
    edit_end(
        &stale,
        &history.edited,
        &format!("{comment} edited after the index\n"),
    );
    let moved = clone_dir(&dir);
    ok(&moved, &["change", "demo", "HEAD~1..HEAD"], false);
    git(&moved, &["checkout", "-q", "HEAD~1"]);
    index_dir(&moved);
    Histories {
        hist: dir,
        dirty,
        stale,
        moved,
    }
}

fn edit_end(dir: &str, path: &str, line: &str) {
    let text = read_file(dir, path);
    write_file(dir, path, &format!("{text}{line}"));
}

// ─── PR seeds ───────────────────────────────────────────────────────────────────────────────────

const GH: &str = "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$GH_ARGS\"\ncat \"$GH_DATA\"\n";

fn executable(path: &str, text: &str) {
    std::fs::write(path, text).expect("a script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("a mode");
}

/// `root/` (a copy of `repository`), `tools/` (a fake `gh` and its answer: PR 7 from `base` to HEAD) and an
/// empty `cache/`.
fn pr_seed(repository: &str, base: &str) -> String {
    let seed = make_temp_dir_named("xpl-diff-pr-");
    let status = Command::new("cp")
        .args(["-a", repository, &format!("{seed}/root")])
        .status()
        .expect("cp runs");
    assert!(status.success());
    let root = format!("{seed}/root");
    let response = json!({
        "number": 7,
        "base": { "sha": git(&root, &["rev-parse", base]), "ref": "main", "repo": { "full_name": "team/project" } },
        "head": { "sha": git(&root, &["rev-parse", "HEAD"]), "ref": "feature", "repo": { "full_name": "team/project" } },
    });
    write_file(&seed, "tools/response.json", &response.to_string());
    executable(&format!("{seed}/tools/gh"), GH);
    std::fs::create_dir_all(format!("{seed}/cache")).expect("a cache");
    seed
}

/// `pr.test.ts`'s `fixture()`: one commit edits, adds, deletes and renames a file.
fn pr_test_repository() -> String {
    let root = make_temp_dir();
    write_file(&root, "app.ts", "export function app() { return 1; }\n");
    write_file(
        &root,
        "caller.ts",
        "import { app } from './app.js';\nexport function call() { return app(); }\n",
    );
    write_file(&root, "gone.ts", "export const gone = 1;\n");
    write_file(
        &root,
        "old.ts",
        "export function renamed() { return 'same'; }\n",
    );
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "base"]);
    write_file(&root, "app.ts", "export function app() { return 2; }\n");
    write_file(&root, "new.ts", "export const fresh = 3;\n");
    std::fs::remove_file(format!("{root}/gone.ts")).expect("the file goes");
    std::fs::rename(format!("{root}/old.ts"), format!("{root}/renamed.ts")).expect("a rename");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "head"]);
    root
}

/// The environment of `pr.test.ts`, and the git configuration that serves `root/` as the GitHub repository.
fn pr_scenario(corpus: &str, column: &'static str, seed: &str) -> Scenario {
    Scenario::new(corpus, column, seed)
        .cwd("root")
        .env("PATH", "{dir}/tools:{PATH}")
        .env("GH_DATA", "{dir}/tools/response.json")
        .env("GH_ARGS", "{dir}/tools/args.json")
        .env("GIT_CONFIG_GLOBAL", "{dir}/tools/gitconfig")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .then(|dir, _| {
            write_file(
                dir,
                "tools/gitconfig",
                &format!(
                    "[url \"file://{dir}/root\"]\n\tinsteadOf = https://github.com/team/project.git\n"
                ),
            );
        })
}

/// Rewrites the fake answer of `gh`.
fn respond(edit: impl Fn(&mut Value, &str) + Send + Sync + 'static) -> impl Fn(&str, &[String]) {
    move |dir, _| {
        let mut response: Value =
            serde_json::from_str(&read_file(dir, "tools/response.json")).expect("the answer");
        edit(&mut response, dir);
        write_file(dir, "tools/response.json", &response.to_string());
    }
}

/// A commit at the head of `root/` that the answer of `gh` then names.
fn new_head(make: impl Fn(&str) + Send + Sync + 'static) -> impl Fn(&str, &[String]) {
    move |dir, inputs| {
        let root = format!("{dir}/root");
        make(&root);
        git_fixed(&root, &["add", "-A", "-f"]);
        git_fixed(&root, &["commit", "-q", "-m", "next head"]);
        let head = git_fixed(&root, &["rev-parse", "HEAD"]);
        respond(move |response, _| response["head"]["sha"] = Value::from(head.clone()))(
            dir, inputs,
        );
    }
}

// ─── The scenarios of a directory ───────────────────────────────────────────────────────────────

fn index_scenarios(corpus: &str, seed: &str, light: bool, list: &mut Vec<Scenario>) {
    let sc = |column| Scenario::new(corpus, column, seed);
    list.push(sc("index").run(&["index", "--precise", "off"]));
    list.push(sc("index").run(&["index", "--precise", "off", "--json"]));
    // cold, then warm: each reads only its own cache
    list.push(
        sc("index")
            .run(&["index", "--precise", "off", "--verbose"])
            .run(&["index", "--precise", "off", "--verbose"])
            .run(&["index", "--precise", "off", "--json"]),
    );
    list.push(sc("index").run(&["index"]));
    if light {
        return;
    }
    list.push(sc("index").run(&["index", "--precise", "off", "--no-cache", "--verbose"]));
    list.push(sc("index").run(&["index", "--precise", "auto", "--json"]));
    list.push(sc("index").run(&["index", "--precise", "off", "--commit", "abc1234"]));
    list.push(sc("index").run(&["index", "--commit", "", "--precise=off", "--json"]));
    list.push(sc("index").run(&["index", "--precise", "require"]));
    list.push(sc("index").run(&["index", "--precise", "require", "--json"]));
    list.push(
        sc("index")
            .then(|dir, _| {
                write_file(dir, "notes/extra.md", "# extra\n");
            })
            .run(&["index", "--precise", "off"])
            .then(|dir, _| {
                std::fs::remove_file(format!("{dir}/notes/extra.md")).expect("the file goes")
            })
            .run(&["index", "--precise", "off", "--verbose"]),
    );
    let errors = |list: &mut Vec<Scenario>, argv: &[&str]| list.push(sc("errors").run(argv));
    errors(list, &["index", "--precise", "off", "--scip", "x.scip"]);
    errors(list, &["index", "--precise", "bogus"]);
    errors(list, &["index", "--precise"]);
    errors(list, &["index", "--scip"]);
    errors(list, &["index", "--scip", "missing.scip"]);
    errors(list, &["index", "--scip", "missing.json", "--json"]);
    errors(list, &["index", "--bogus"]);
    errors(list, &["index", "extra"]);
    errors(list, &["index", "--precise", "off", "--verbose=yes"]);
    list.push(
        sc("errors")
            .then(|dir, _| {
                write_file(dir, "bad.json", "{}");
            })
            .run(&["index", "--scip", "bad.json"]),
    );
    list.push(
        sc("errors")
            .then(|dir, _| {
                write_file(dir, "garbage.scip", "not a SCIP index\u{1}\u{2}");
            })
            .run(&["index", "--scip", "garbage.scip", "--json"]),
    );
    list.push(
        sc("errors")
            .then(|dir, _| {
                write_file(dir, "manifest.json", r#"{"artifact":"nothing.scip"}"#);
            })
            .run(&["index", "--scip", "manifest.json", "--precise", "require"]),
    );
    for json in [false, true] {
        let mut scenario = sc("errors").then(|dir, _| {
            let _ = std::fs::remove_dir_all(format!("{dir}/.explainer"));
            write_file(dir, ".explainer", "a file where the folder goes\n");
        });
        scenario = if json {
            scenario.run(&["index", "--precise", "off", "--json"])
        } else {
            scenario.run(&["index", "--precise", "off"])
        };
        list.push(scenario);
    }
}

fn change_scenarios(corpus: &str, h: &Histories, light: bool, list: &mut Vec<Scenario>) {
    let hist = |column| Scenario::new(corpus, column, &h.hist);
    for range in [
        "HEAD~1..HEAD",
        "HEAD~2..HEAD",
        "HEAD~2",
        "HEAD~2..",
        "side...HEAD",
        "side...",
        "main~2..main",
    ] {
        list.push(hist("change").run(&["change", "demo", range]));
    }
    list.push(hist("change").run(&["change", "demo", "HEAD~2..HEAD", "--json"]));
    list.push(hist("change").run(&["change", "demo", "side...HEAD", "--json"]));
    list.push(
        hist("change")
            .run(&["change", "demo", "HEAD~1..HEAD"])
            .run(&["change", "demo"])
            .run(&["change", "demo", "--json"])
            .run(&["change", "demo", "HEAD~1..HEAD", "--json"])
            .run(&["change", "demo", "HEAD~2..HEAD"])
            .run(&["change", ".explainer/demo.explainer.json"]),
    );
    list.push(hist("change").run(&["change", "demo", "HEAD~1", "--worktree"]));
    list.push(hist("change").run(&["change", "HEAD~1..HEAD"]));
    list.push(hist("change").run(&["change", ".explainer/demo.explainer.json", "HEAD~1..HEAD"]));
    let dirty = |column| Scenario::new(corpus, column, &h.dirty);
    list.push(dirty("change").run(&["change", "demo", "HEAD", "--worktree"]));
    list.push(
        dirty("change")
            .run(&["change", "demo", "HEAD~1", "--worktree", "--json"])
            .run(&["change", "demo"])
            .run(&["change", "demo", "--json"]),
    );
    list.push(
        Scenario::new(corpus, "change", &h.stale)
            .run(&["change", "demo"])
            .run(&["change", "demo", "--json"])
            .run(&["change", "demo", "HEAD~2..HEAD"]),
    );
    list.push(
        Scenario::new(corpus, "change", &h.moved)
            .run(&["change", "demo"])
            .run(&["change", "demo", "--json"]),
    );
    let errors = |list: &mut Vec<Scenario>, argv: &[&str]| list.push(hist("errors").run(argv));
    errors(list, &["change", "demo", "nope..HEAD"]);
    errors(list, &["change", "demo", "HEAD~1..nope", "--json"]);
    errors(list, &["change", "demo", "HEAD..HEAD"]);
    errors(list, &["change", "demo", "HEAD~2..HEAD~1"]);
    errors(list, &["change", "demo", "lonely...HEAD"]);
    errors(list, &["change", "demo"]);
    errors(list, &["change", "missing", "HEAD~1..HEAD"]);
    if light {
        return;
    }
    errors(list, &["change", "demo", "..HEAD"]);
    errors(list, &["change", "demo", "HEAD~1..HEAD..x"]);
    errors(list, &["change", "demo", "HEAD~1..-x"]);
    errors(list, &["change", "demo", "HEAD~1...HEAD", "--worktree"]);
    errors(
        list,
        &["change", "demo", "HEAD~1..HEAD", "--worktree", "--json"],
    );
    errors(list, &["change", "demo", "HEAD", "--worktree"]);
    errors(list, &["change", "demo", "HEAD~1..HEAD", "extra"]);
    errors(list, &["change", "demo", "HEAD~1..HEAD", "--bogus"]);
    errors(list, &["change", "demo", "0000000..HEAD"]);
    errors(list, &["change"]);
    errors(list, &["change", "--json"]);
    list.push(dirty("errors").run(&["change", "demo", "HEAD~1..HEAD"]));
    list.push(dirty("errors").run(&["change", "demo", "HEAD~1", "--json"]));
    list.push(Scenario::new(corpus, "errors", &h.stale).run(&[
        "change",
        "demo",
        "HEAD",
        "--worktree",
    ]));
    list.push(
        hist("errors")
            .then(|dir, _| {
                std::fs::remove_dir_all(format!("{dir}/.git")).expect("the history goes");
            })
            .run(&["change", "demo", "HEAD~1..HEAD"]),
    );
    list.push(
        hist("errors")
            .then(|dir, _| {
                write_file(dir, ".explainer/demo.explainer.json", "{ not json");
            })
            .run(&["change", "demo", "HEAD~1..HEAD"]),
    );
}

fn pr_scenarios(corpus: &str, seed: &str, light: bool, list: &mut Vec<Scenario>) {
    let pr = |column| pr_scenario(corpus, column, seed);
    list.push(pr("pr").run(&[
        "pr",
        "prepare",
        "team/project#7",
        "--cache-dir",
        "{dir}/cache",
        "--json",
    ]));
    list.push(
        pr("pr")
            .run(&[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                "{dir}/cache",
            ])
            .run(&["pr", "cleanup", "{input1}", "--cache-dir", "{dir}/cache"]),
    );
    list.push(
        pr("errors")
            .then(respond(|response, _| response["number"] = json!(8)))
            .run(&[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                "{dir}/cache",
                "--json",
            ]),
    );
    if light {
        return;
    }
    let cache = ["--cache-dir", "{dir}/cache"];
    let prepare = |more: &[&str]| -> Vec<String> {
        [&["pr", "prepare"][..], more]
            .concat()
            .iter()
            .map(|arg| (*arg).to_string())
            .collect()
    };
    let run = |scenario: Scenario, argv: Vec<String>| {
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        scenario.run(&argv)
    };
    list.push(run(
        pr("pr"),
        prepare(&[
            "team/project",
            "7",
            "--precise",
            "off",
            "--json",
            cache[0],
            cache[1],
        ]),
    ));
    list.push(run(
        pr("pr"),
        prepare(&[
            "https://github.com/team/project/pull/7",
            "--precise",
            "auto",
            cache[0],
            cache[1],
        ]),
    ));
    list.push(run(
        pr("pr").env("HOME", "{dir}/home"),
        prepare(&["team/project#7", "--json"]),
    ));
    list.push(
        run(
            pr("pr"),
            prepare(&["team/project#7", "--json", cache[0], cache[1]]),
        )
        .then(new_head(|root| {
            write_file(root, "next_head.txt", "a later head\n");
        }))
        .run(&[
            "pr",
            "prepare",
            "team/project#7",
            "--cache-dir",
            "{dir}/cache",
        ])
        .run(&[
            "pr",
            "cleanup",
            "{input1}",
            "--cache-dir",
            "{dir}/cache",
            "--json",
        ])
        .run(&["pr", "cleanup", "{input2}", "--cache-dir", "{dir}/cache"]),
    );
    // inherited git overrides name another repository, with work in progress
    list.push(run(
        pr("pr")
            .then(|dir, _| {
                let developer = format!("{dir}/developer");
                write_file(&developer, "developer.ts", "export const developer = 99;\n");
                git_fixed(&developer, &["init", "-q", "-b", "developer"]);
                git_fixed(&developer, &["add", "."]);
                git_fixed(
                    &developer,
                    &["commit", "-qm", "unrelated developer repository"],
                );
                write_file(&developer, "developer.ts", "dirty developer work\n");
            })
            .cwd("developer")
            .env("GIT_DIR", "{dir}/developer/.git")
            .env("GIT_WORK_TREE", "{dir}/developer")
            .env("GIT_INDEX_FILE", "{dir}/developer/.git/index"),
        prepare(&["team/project#7", "--json", cache[0], cache[1]]),
    ));
    // a fork the API does not name: fetched through refs/pull/7/head, which must still be the head
    for pull_ref in ["HEAD", "HEAD~1"] {
        list.push(run(
            pr(if pull_ref == "HEAD" { "pr" } else { "errors" })
                .then(move |dir, inputs| {
                    let root = format!("{dir}/root");
                    let head = git_fixed(&root, &["rev-parse", "HEAD"]);
                    let named = git_fixed(&root, &["rev-parse", pull_ref]);
                    git_fixed(&root, &["update-ref", "refs/pull/7/head", &named]);
                    let real = String::from_utf8_lossy(
                        &Command::new("sh").args(["-c", "command -v git"]).output().expect("sh runs").stdout,
                    )
                    .trim()
                    .to_string();
                    executable(
                        &format!("{dir}/tools/git"),
                        &format!(
                            "#!/bin/sh\nfor last; do :; done\ncase \" $* \" in *\" fetch \"*) if [ \"$last\" = \"{head}\" ]; then echo 'simulated inaccessible fork SHA' >&2; exit 1; fi;; esac\nexec {real} \"$@\"\n"
                        ),
                    );
                    respond(|response, _| response["head"]["repo"] = Value::Null)(dir, inputs);
                }),
            prepare(&["team/project#7", "--json", cache[0], cache[1]]),
        ));
    }

    let errors = |list: &mut Vec<Scenario>, argv: &[&str]| list.push(pr("errors").run(argv));
    for input in [
        "https://example.com/a/b/pull/1",
        "https://github.com/a/b/issues/1",
        "a/b#0",
        "a/b#1/extra",
    ] {
        errors(list, &["pr", "prepare", input, "--json"]);
    }
    errors(list, &["pr", "prepare", "a/b#0"]);
    errors(list, &["pr", "prepare", "a/b", "x", "--json"]);
    errors(list, &["pr", "prepare", "--json"]);
    errors(list, &["pr"]);
    errors(list, &["pr", "bogus"]);
    errors(
        list,
        &[
            "pr",
            "prepare",
            "a/b#1",
            "extra",
            "--cache-dir",
            "{dir}/cache",
        ],
    );
    errors(
        list,
        &[
            "pr",
            "prepare",
            "team/project#7",
            "--precise",
            "bogus",
            "--cache-dir",
            "{dir}/cache",
        ],
    );
    errors(
        list,
        &[
            "pr",
            "prepare",
            "team/project#7",
            "--precise",
            "require",
            "--cache-dir",
            "{dir}/cache",
            "--json",
        ],
    );
    errors(list, &["pr", "cleanup", "--json"]);
    errors(
        list,
        &[
            "pr",
            "prepare",
            "team/project#7",
            "--cache-dir",
            "{dir}/root/owned",
            "--json",
        ],
    );
    errors(
        list,
        &[
            "pr",
            "cleanup",
            "{dir}/cache/input-nothere",
            "--cache-dir",
            "{dir}/cache",
            "--json",
        ],
    );
    errors(
        list,
        &["pr", "cleanup", "{dir}/tools", "--cache-dir", "{dir}/cache"],
    );
    list.push(pr("errors").env("HOME", "{dir}/home").run(&[
        "pr",
        "cleanup",
        "{dir}/cache/input-abcdef",
        "--json",
    ]));
    list.push(
        pr("errors")
            .then(|dir, _| {
                std::os::unix::fs::symlink(format!("{dir}/root"), format!("{dir}/tools/alias"))
                    .expect("a link");
            })
            .run(&[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                "{dir}/tools/alias/owned",
                "--json",
            ]),
    );
    for edit in 0..3 {
        list.push(
            pr("errors")
                .then(respond(move |response, _| match edit {
                    0 => response["base"]["repo"]["full_name"] = json!("other/project"),
                    1 => response["head"]["sha"] = json!("1234567"),
                    _ => response["base"]["sha"] = json!("a".repeat(40)),
                }))
                .run(&[
                    "pr",
                    "prepare",
                    "https://github.com/team/project/pull/7",
                    "--cache-dir",
                    "{dir}/cache",
                    "--json",
                ]),
        );
    }
    list.push(
        pr("errors")
            .then(|dir, _| {
                executable(
                    &format!("{dir}/tools/gh"),
                    "#!/bin/sh\nprintf 'repository access denied' >&2\nexit 1\n",
                );
            })
            .run(&[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                "{dir}/cache",
                "--json",
            ]),
    );
    // no gh at all: a PATH with git alone
    list.push(
        pr("errors")
            .then(|dir, _| {
                let real = String::from_utf8_lossy(
                    &Command::new("sh")
                        .args(["-c", "command -v git"])
                        .output()
                        .expect("sh runs")
                        .stdout,
                )
                .trim()
                .to_string();
                std::fs::create_dir_all(format!("{dir}/nogh")).expect("a folder");
                std::os::unix::fs::symlink(real, format!("{dir}/nogh/git")).expect("a link");
            })
            .env("PATH", "{dir}/nogh")
            .run(&[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                "{dir}/cache",
            ]),
    );
    list.push(
        pr("errors")
            .then(new_head(|root| {
                write_file(root, ".gitattributes", "* filter=transform\n");
            }))
            .then(|dir, _| {
                let config = read_file(dir, "tools/gitconfig");
                write_file(
                    dir,
                    "tools/gitconfig",
                    &format!("{config}[filter \"transform\"]\n\tsmudge = sed s/e/E/g\n\tclean = cat\n\trequired = true\n"),
                );
            })
            .run(&["pr", "prepare", "team/project#7", "--cache-dir", "{dir}/cache", "--json"]),
    );
    list.push(
        pr("errors")
            .then(new_head(|root| {
                let dir = root.trim_end_matches("/root");
                write_file(dir, "tools/victim", "keep this file\n");
                let _ = std::fs::remove_file(format!("{root}/.explainer/.gitignore"));
                std::fs::create_dir_all(format!("{root}/.explainer")).expect("a folder");
                std::os::unix::fs::symlink(
                    format!("{dir}/tools/victim"),
                    format!("{root}/.explainer/.gitignore"),
                )
                .expect("a link");
            }))
            .run(&[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                "{dir}/cache",
                "--json",
            ]),
    );
    list.push(
        pr("errors")
            .then(|dir, _| {
                write_file(dir, "cache/input-unowned/keep.txt", "keep\n");
            })
            .run(&[
                "pr",
                "cleanup",
                "{dir}/cache/input-unowned",
                "--cache-dir",
                "{dir}/cache",
                "--json",
            ]),
    );
    list.push(
        pr("errors")
            .run(&[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                "{dir}/cache",
                "--json",
            ])
            .then(|dir, inputs| {
                std::os::unix::fs::symlink(&inputs[0], format!("{dir}/cache/input-alias"))
                    .expect("a link");
            })
            .run(&[
                "pr",
                "cleanup",
                "{dir}/cache/input-alias",
                "--cache-dir",
                "{dir}/cache",
                "--json",
            ])
            .run(&["pr", "cleanup", "{input1}", "--cache-dir", "{dir}/tools"]),
    );
}

// ─── Running a scenario ─────────────────────────────────────────────────────────────────────────

struct Answer {
    code: Option<i32>,
    out: String,
    err: String,
}

type Tree = BTreeMap<String, String>;

static NORMAL: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"input-[A-Za-z0-9]{6}\b", "input-XXXXXX"),
        (r#""preparedAt": ?"[^"]*""#, r#""preparedAt": "(time)""#),
        (r"[0-9]+\.[0-9] ms wall", "(n) ms wall"),
        (
            r#""(wallMs|heuristicResolutionMs|semanticMs)": ?[-0-9.e+]+"#,
            r#""$1": (n)"#,
        ),
        // two processes write to git's stderr: which line comes first is a race
        (
            r"fatal: remote error: upload-pack: not our ref",
            "fatal: git upload-pack: not our ref",
        ),
    ]
    .into_iter()
    .map(|(pattern, with)| (Regex::new(pattern).expect("a valid pattern"), with))
    .collect()
});

fn normalize(text: &str) -> String {
    NORMAL
        .iter()
        .fold(text.to_string(), |text, (pattern, with)| {
            pattern.replace_all(&text, *with).into_owned()
        })
}

fn substitute(text: &str, dir: &str, inputs: &[String]) -> String {
    let mut text = text
        .replace("{dir}", dir)
        .replace("{PATH}", &std::env::var("PATH").unwrap_or_default());
    for (i, input) in inputs.iter().enumerate() {
        text = text.replace(&format!("{{input{}}}", i + 1), input);
    }
    text
}

fn remove_tree(path: &str) {
    if Path::new(path).exists() {
        let _ = Command::new("chmod").args(["-R", "u+w", path]).status();
        let _ = std::fs::remove_dir_all(path);
    }
}

/// The PR inputs under `cache/` that `inputs` does not hold yet, in the order of their names (a step makes at
/// most one).
fn new_inputs(dir: &str, inputs: &mut Vec<String>) {
    let mut found: Vec<String> = std::fs::read_dir(format!("{dir}/cache"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path().to_string_lossy().into_owned())
        .filter(|path| NORMAL[0].0.is_match(path) && !inputs.contains(path))
        .collect();
    found.sort();
    inputs.extend(found);
}

/// The PR input manifest with its index `sha256` checked against the index file next to it.
fn checked_manifest(folder: &Path, text: String) -> String {
    let Ok(manifest) = serde_json::from_str::<Value>(&text) else {
        return text;
    };
    let (Some(path), Some(sha)) = (
        manifest.pointer("/index/path").and_then(Value::as_str),
        manifest.pointer("/index/sha256").and_then(Value::as_str),
    ) else {
        return text;
    };
    let Ok(bytes) = std::fs::read(folder.join(path)) else {
        return text;
    };
    let actual: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual == sha {
        text.replace(sha, "(the sha256 of the index file)")
    } else {
        text
    }
}

fn walk(dir: &Path, rel: &str, tree: &mut Tree) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git"
            || (name == "cache" && (rel == ".explainer" || rel.ends_with("/.explainer")))
        {
            continue;
        }
        let path = entry.path();
        let rel_path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let mode = meta.permissions().mode() & 0o7777;
        let key = normalize(&rel_path);
        if meta.file_type().is_symlink() {
            let target =
                std::fs::read_link(&path).map(|target| target.to_string_lossy().into_owned());
            tree.insert(
                key,
                format!("link {}", normalize(&target.unwrap_or_default())),
            );
        } else if meta.is_dir() {
            tree.insert(key, format!("dir {mode:o}"));
            walk(&path, &rel_path, tree);
        } else {
            let bytes = std::fs::read(&path).unwrap_or_default();
            let mut text = normalize(&String::from_utf8_lossy(&bytes));
            if name == "input.json" {
                text = checked_manifest(dir, text);
            }
            if text.len() > 65_536 {
                let sha: String = Sha256::digest(text.as_bytes())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                text = format!("({} bytes, sha256 {sha})", text.len());
            }
            tree.insert(key, format!("file {mode:o}\n{text}"));
        }
    }
}

/// Runs the steps of `scenario` with `binary` on a fresh copy at `work`; the answers and the tree they leave.
fn play(binary: &[String], scenario: &Scenario, work: &str) -> (Vec<Answer>, Tree) {
    remove_tree(work);
    let copied = Command::new("cp")
        .args(["-a", &scenario.seed, work])
        .status()
        .expect("cp runs");
    assert!(copied.success(), "cp -a {} {work}", scenario.seed);
    let mut inputs: Vec<String> = Vec::new();
    let mut answers = Vec::new();
    for step in &scenario.steps {
        match step {
            Step::Do(action) => action(work, &inputs),
            Step::Run(argv) => {
                let mut command = Command::new(&binary[0]);
                command
                    .args(&binary[1..])
                    .args(argv.iter().map(|arg| substitute(arg, work, &inputs)))
                    .current_dir(format!("{work}/{}", scenario.cwd))
                    .env_remove("XPL_DEBUG")
                    .env_remove("XPL_SKIP_STALE_CHECK")
                    .stdin(Stdio::null());
                for (name, value) in &scenario.env {
                    command.env(name, substitute(value, work, &inputs));
                }
                let output = command.output().expect("the command runs");
                answers.push(Answer {
                    code: output.status.code(),
                    out: normalize(&String::from_utf8_lossy(&output.stdout)),
                    err: normalize(&String::from_utf8_lossy(&output.stderr)),
                });
                new_inputs(work, &mut inputs);
            }
        }
    }
    let mut tree = Tree::new();
    walk(Path::new(work), "", &mut tree);
    remove_tree(work);
    (answers, tree)
}

/// Where two texts part: the first line that differs, from each.
fn first_difference(name: &str, rust: &str, node: &str) -> String {
    let line = rust
        .split('\n')
        .zip(node.split('\n'))
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| rust.split('\n').count().min(node.split('\n').count()));
    let at = |text: &str| {
        let line = text.split('\n').nth(line).unwrap_or("(nothing)");
        line.chars().take(300).collect::<String>()
    };
    format!(
        "  {name}, line {}:\n    rust: {}\n    node: {}",
        line + 1,
        at(rust),
        at(node)
    )
}

fn differences(rust: &(Vec<Answer>, Tree), node: &(Vec<Answer>, Tree)) -> Vec<String> {
    let mut parts = Vec::new();
    for (i, (r, n)) in rust.0.iter().zip(&node.0).enumerate() {
        let run = i + 1;
        if r.code != n.code {
            parts.push(format!(
                "  run {run} exit code: rust {:?}, node {:?}",
                r.code, n.code
            ));
        }
        if r.out != n.out {
            parts.push(first_difference(
                &format!("run {run} stdout"),
                &r.out,
                &n.out,
            ));
        }
        if r.err != n.err {
            parts.push(first_difference(
                &format!("run {run} stderr"),
                &r.err,
                &n.err,
            ));
        }
    }
    for (path, text) in &rust.1 {
        match node.1.get(path) {
            None => parts.push(format!("  only rust left {path}")),
            Some(other) if other != text => parts.push(first_difference(path, text, other)),
            Some(_) => {}
        }
    }
    for path in node.1.keys().filter(|path| !rust.1.contains_key(*path)) {
        parts.push(format!("  only node left {path}"));
    }
    parts.truncate(8);
    parts
}

// ─── The test ───────────────────────────────────────────────────────────────────────────────────

/// The name of a repository of `XPL_DIFF_REPOS`: the last part of its path.
fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// `git archive <revision>` of a checkout, unpacked, as one commit.
fn repository_copy(entry: &str) -> String {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let dir = make_temp_dir_named(&format!("xpl-diff-{}-", repository_name(entry)));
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
    // an index or a facts cache the repository commits is not the one to read
    for entry in std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("index-") || name == "cache" {
            remove_tree(&entry.path().to_string_lossy());
        }
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "archive"]);
    dir
}

/// Scenarios compared and equal, per directory and column.
type Counts = BTreeMap<(String, &'static str), (usize, usize)>;

const COLUMNS: [&str; 4] = ["index", "change", "pr", "errors"];

#[test]
fn index_change_and_pr_prepare_write_and_answer_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!(
                "differential test of index, change and pr skipped: {why}"
            ));
            return;
        }
    };
    let node = String::from_utf8_lossy(
        &Command::new("sh")
            .args(["-c", "command -v node"])
            .output()
            .expect("sh runs")
            .stdout,
    )
    .trim()
    .to_string();
    let only = std::env::var("XPL_DIFF_ONLY").ok();
    let wanted = |name: &str| {
        only.as_deref()
            .is_none_or(|only| only.split(',').any(|part| part == name))
    };

    let mut scenarios = Vec::new();
    let mut corpora = Vec::new();
    let mut fixtures: Vec<String> = std::fs::read_dir(fixtures_dir())
        .expect("the fixtures")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with("-jobrunner") && wanted(name))
        .collect();
    fixtures.sort();
    for name in &fixtures {
        corpora.push(name.clone());
        let plain = copy_fixture(name);
        index_scenarios(name, &plain, false, &mut scenarios);
        let guides = copy_fixture(name);
        add_guides(&guides, name);
        git(&guides, &["init", "-q", "-b", "main"]);
        git(&guides, &["add", "-A"]);
        git(&guides, &["commit", "-q", "-m", "guides"]);
        scenarios.push(Scenario::new(name, "index", &guides).run(&["index", "--precise", "off"]));
        scenarios.push(Scenario::new(name, "index", &guides).run(&[
            "index",
            "--precise",
            "off",
            "--json",
        ]));
        scenarios.push(
            Scenario::new(name, "index", &guides)
                .then(|dir, _| {
                    write_file(dir, "notes.txt", "work in progress\n");
                })
                .run(&["index", "--precise", "off"])
                .run(&["index", "--precise", "off", "--json"]),
        );
        scenarios.push(Scenario::new(name, "errors", &plain).run(&[
            "change",
            "demo",
            "HEAD~1..HEAD",
        ]));
        let base = copy_fixture(name);
        add_guides(&base, name);
        let h = histories(base);
        change_scenarios(name, &h, false, &mut scenarios);
        pr_scenarios(name, &pr_seed(&h.hist, "HEAD~2"), false, &mut scenarios);
    }
    if wanted("pr-ts") {
        corpora.push("pr-ts".to_string());
        pr_scenarios(
            "pr-ts",
            &pr_seed(&pr_test_repository(), "HEAD~1"),
            false,
            &mut scenarios,
        );
    }
    if wanted("subfolder") {
        // a root below the git top level: its index is named wt-..., and HEAD is the head when nothing changed
        corpora.push("subfolder".to_string());
        let top = make_temp_dir();
        let app = format!("{top}/app");
        std::fs::create_dir_all(&app).expect("a folder");
        let status = Command::new("cp")
            .args(["-a", &format!("{}/py-jobrunner/.", fixtures_dir()), &app])
            .status()
            .expect("cp runs");
        assert!(status.success());
        remove_tree(&format!("{app}/.explainer"));
        make_history(&top);
        index_dir(&app);
        ok(&app, &["new", "demo"], true);
        for argv in [
            &["change", "demo", "HEAD~1..HEAD"][..],
            &["change", "demo", "HEAD~1"],
            &["change", "demo", "HEAD~1", "--worktree", "--json"],
        ] {
            scenarios.push(
                Scenario::new("subfolder", "change", &top)
                    .cwd("app")
                    .run(argv),
            );
        }
        scenarios.push(Scenario::new("subfolder", "index", &top).cwd("app").run(&[
            "index",
            "--precise",
            "off",
        ]));
    }
    if let Ok(list) = std::env::var("XPL_DIFF_REPOS") {
        for entry in list.split(',').filter(|entry| !entry.is_empty()) {
            let name = repository_name(entry).to_string();
            if !wanted(&name) {
                continue;
            }
            corpora.push(name.clone());
            let copy = repository_copy(entry);
            index_scenarios(&name, &copy, true, &mut scenarios);
            let h = histories(clone_dir(&copy));
            change_scenarios(&name, &h, true, &mut scenarios);
            pr_scenarios(&name, &pr_seed(&h.hist, "HEAD~2"), true, &mut scenarios);
        }
    }

    let rust = vec![env!("CARGO_BIN_EXE_xpl").to_string()];
    let node = vec![node, script.clone()];
    let work = make_temp_dir_named("xpl-diff-work-");
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    let counts: Mutex<Counts> = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                loop {
                    let number = next.fetch_add(1, Ordering::Relaxed);
                    let Some(scenario) = scenarios.get(number) else {
                        break;
                    };
                    // the same path for both: an index holds its root
                    let at = format!("{work}/{}-{number}", scenario.corpus);
                    let theirs = play(&node, scenario, &at);
                    let ours = play(&rust, scenario, &at);
                    let parts = differences(&ours, &theirs);
                    if std::env::var_os("XPL_DIFF_VERBOSE").is_some() {
                        let codes: Vec<String> = ours
                            .0
                            .iter()
                            .map(|answer| format!("{:?}", answer.code))
                            .collect();
                        say(&format!(
                            "[{}] {} exit {}: {}",
                            scenario.corpus,
                            scenario.column,
                            codes.join(","),
                            ours.0.last().map_or("", |answer| answer
                                .err
                                .lines()
                                .next()
                                .unwrap_or(""))
                        ));
                    }
                    let mut counts = counts.lock().expect("the counts");
                    let count = counts
                        .entry((scenario.corpus.clone(), scenario.column))
                        .or_default();
                    count.0 += 1;
                    if parts.is_empty() {
                        count.1 += 1;
                    } else {
                        let lines: Vec<String> = scenario
                            .steps
                            .iter()
                            .filter_map(|step| match step {
                                Step::Run(argv) => Some(format!("xpl {}", argv.join(" "))),
                                Step::Do(_) => None,
                            })
                            .collect();
                        found.lock().expect("the list").push(format!(
                            "[{}] {}   (seed {})\n{}",
                            scenario.corpus,
                            lines.join("; "),
                            scenario.seed,
                            parts.join("\n")
                        ));
                    }
                }
            });
        }
    });

    let counts = counts.into_inner().expect("the counts");
    let mut found = found.into_inner().expect("the list");
    found.sort();
    say(&format!(
        "differential test of index, change and pr, with {script}: scenarios compared (equal)"
    ));
    let mut total = (0, 0);
    for corpus in &corpora {
        let mut row = format!("  {corpus:<22}");
        for column in COLUMNS {
            let (compared, equal) = counts
                .get(&(corpus.clone(), column))
                .copied()
                .unwrap_or_default();
            total = (total.0 + compared, total.1 + equal);
            row.push_str(&format!("  {column} {compared} ({equal})"));
        }
        say(&row);
    }
    say(&format!(
        "  all: {} compared, {} equal, {} differ",
        total.0,
        total.1,
        found.len()
    ));
    let shown: Vec<&str> = found.iter().take(40).map(String::as_str).collect();
    assert!(
        found.is_empty(),
        "{} scenarios differ; the first {}:\n{}",
        found.len(),
        shown.len(),
        shown.join("\n")
    );
}
