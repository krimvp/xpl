//! The differential test of `xpl stage` and of `xpl pr create`, `finish`, `link` and `check-link`: the Rust binary
//! and the TypeScript CLI run the same steps, and stdout, stderr, the exit code and the files they leave must be
//! equal, byte for byte, once what varies between two runs is replaced.
//!
//! `stage` scenarios run in a repository that they only read (checked unchanged at the end) and write versions
//! into `<work>/staged`. Scenarios that change the repository, and every PR scenario, start from a seed that is
//! copied to the same path for both binaries (`differential_index_change_pr.rs` does the same). A PR scenario's
//! seed holds `pr.test.ts`'s repository, served as PR 7 of `team/project` by `pr.test.ts`'s fake `gh` (a Node
//! script that also keeps the PR comments) and git's `insteadOf`; each binary gets its own installed skill at
//! `<work>/skill`: TypeScript's from `xpl skill install`, Rust's the `sh` launcher of a Rust build, bound to a
//! Node script that runs `new`, `apply` and `lint` (not ported yet) with TypeScript and the rest with Rust.
//!
//! Replaced before the comparison, in output and in files alike: the random names of PR inputs, results and
//! versions (numbered in the order they appear), `createdAt`, `checkedAt` and `preparedAt`, every `sha256`
//! and `…Sha256` (the files they hash are compared themselves; an index holds the path of its PR input), the path of the installed CLI,
//! and what a Rust build does differently on purpose (PORTING.md decision 30): the Node path TypeScript puts
//! before the launcher in the handoff command, and the name of a failed installed command.
//!
//! The directories are those of `differential_bundle.rs`: the fixtures with their guides (a drafted `demo` for
//! those that commit none), `ts-jobrunner+ready` (a ready guide) and `ts-jobrunner+change` (a ready guide of a
//! change), and the repositories of `XPL_DIFF_REPOS`. The long list of variants and the error paths run on
//! `ts-jobrunner+ready` (every directory with `XPL_DIFF_FULL`). `XPL_DIFF_ONLY` keeps the directories it names.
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
    copy_fixture, fixtures_dir, git, index_dir, index_files, indexed_copy_with_guides,
    make_temp_dir_named, patch_path, read_file, typescript_cli, write_file, xpl_ts, xpl_ts_with,
};
use regex::Regex;
use serde_json::{json, Value};

const RUST_XPL: &str = env!("CARGO_BIN_EXE_xpl");

fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn full() -> bool {
    std::env::var_os("XPL_DIFF_FULL").is_some_and(|value| !value.is_empty())
}

fn node_path() -> String {
    String::from_utf8_lossy(
        &Command::new("sh")
            .args(["-c", "command -v node"])
            .output()
            .expect("sh runs")
            .stdout,
    )
    .trim()
    .to_string()
}

// ─── Scenarios ──────────────────────────────────────────────────────────────────────────────────

/// The random names a play has met so far: PR inputs and results (absolute paths) and versions (names).
#[derive(Clone, Default)]
struct Names {
    inputs: Vec<String>,
    results: Vec<String>,
    versions: Vec<String>,
}

type Action = Arc<dyn Fn(&str, &Names) + Send + Sync>;

#[derive(Clone)]
enum Step {
    /// `{dir}` is the work directory, `{PATH}` the PATH of the test, `{inputN}` and `{resultN}` the PR inputs and
    /// results in the order the steps made them.
    Run(Vec<String>),
    Do(Action),
    /// A variable for the steps that follow (substituted).
    Env(String, String),
}

#[derive(Clone)]
struct Scenario {
    corpus: String,
    column: &'static str,
    /// Copied to the work directory first, when set.
    seed: Option<String>,
    /// Working directory (substituted).
    cwd: String,
    env: Vec<(String, String)>,
    /// Install a skill for the binary at `<work>/skill` first.
    skill: bool,
    steps: Vec<Step>,
}

impl Scenario {
    /// A scenario that only reads `root` and stages into `<work>/staged`.
    fn reading(corpus: &str, column: &'static str, root: &str) -> Scenario {
        Scenario {
            corpus: corpus.to_string(),
            column,
            seed: None,
            cwd: root.to_string(),
            env: vec![("XPL_VIEWER_HTML".to_string(), viewer_html())],
            skill: false,
            steps: Vec::new(),
        }
    }

    /// A scenario on a copy of `seed`, whose repository is `<work>/root`.
    fn copied(corpus: &str, column: &'static str, seed: &str) -> Scenario {
        Scenario {
            seed: Some(seed.to_string()),
            cwd: "{dir}/root".to_string(),
            ..Scenario::reading(corpus, column, "")
        }
    }

    fn run(mut self, argv: &[&str]) -> Scenario {
        self.steps
            .push(Step::Run(argv.iter().map(|arg| arg.to_string()).collect()));
        self
    }

    fn then(mut self, action: impl Fn(&str, &Names) + Send + Sync + 'static) -> Scenario {
        self.steps.push(Step::Do(Arc::new(action)));
        self
    }

    fn env(mut self, name: &str, value: &str) -> Scenario {
        self.steps
            .push(Step::Env(name.to_string(), value.to_string()));
        self
    }
}

// ─── The directories ────────────────────────────────────────────────────────────────────────────

struct Corpus {
    name: String,
    dir: String,
    /// The guides in `.explainer/` that parse, by name, sorted.
    guides: Vec<String>,
    long: bool,
}

fn guides_of(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter_map(|name| name.strip_suffix(".explainer.json").map(str::to_string))
        .filter(|name| {
            let text = read_file(dir, &format!(".explainer/{name}.explainer.json"));
            serde_json::from_str::<Value>(&text).is_ok()
        })
        .collect();
    names.sort();
    names
}

fn corpus(name: &str, dir: String, long: bool) -> Corpus {
    Corpus {
        name: name.to_string(),
        guides: guides_of(&dir),
        dir,
        long: long || full(),
    }
}

fn run_ts(dir: &str, argv: &[&str]) {
    let result = xpl_ts(dir, argv);
    assert_eq!(result.code, 0, "xpl {argv:?} in {dir}: {}", result.err);
}

fn draft_demo(dir: &str) {
    if guides_of(dir).iter().any(|name| name == "demo") {
        return;
    }
    let patch = format!(
        "{}/demo.patch.json",
        make_temp_dir_named("xpl-stage-patch-")
    );
    run_ts(dir, &["new", "demo"]);
    run_ts(dir, &["draft", "repo", "demo", "-o", &patch]);
    run_ts(dir, &["apply", "demo", &patch]);
}

fn fixture_corpus(name: &str) -> Corpus {
    let dir = indexed_copy_with_guides(name);
    if guides_of(&dir).is_empty() {
        draft_demo(&dir);
    }
    corpus(name, dir, false)
}

const READY: &str = "ts-jobrunner+ready";

/// What the example patch leaves out for a ready guide (bundle.test.ts's `beforeAll`).
fn completion() -> Value {
    json!({
        "nodes": [
            { "id": "file:src/metrics.ts", "summary": "Counts the jobs completed by workers." },
            { "id": "file:src/worker.ts", "summary": "Runs the assigned job with a timeout." },
            { "id": "file:src/queue.ts", "summary": "Stores waiting jobs and schedules retries." },
        ],
        "concepts": [{
            "id": "concept:retry-policy",
            "summary": "Each failed attempt doubles the wait before the next one, up to maxRetries; then the job goes to the dead-letter list.",
        }],
        "views": [{
            "id": "view:dispatch",
            "type": "sequence",
            "stepsUpdate": [
                { "id": "dispatch:1", "summary": "The runner removes the next waiting job." },
                { "id": "dispatch:2", "summary": "The worker runs the selected job." },
                { "id": "dispatch:3", "summary": "The queue schedules a failed job for retry." },
            ],
        }],
        "tours": [{
            "id": "tour:intro",
            "summary": "The scheduler sends queued jobs to workers. Failed jobs return to the queue with a delay.",
            "stepsUpdate": [
                { "id": "t1", "note": "### Scheduling\n\nScheduling is two files. Metrics counts completed work; the worker runs each job." },
                { "id": "t2", "note": "### Failure handling\n\nThe queue retries failed jobs with backoff." },
            ],
        }],
    })
}

/// `ts-jobrunner` with a ready `demo` guide, and an empty `retry` guide.
fn ready_corpus() -> Corpus {
    let dir = copy_fixture("ts-jobrunner");
    index_dir(&dir);
    run_ts(&dir, &["new", "demo"]);
    run_ts(&dir, &["apply", "demo", &patch_path()]);
    let completed = xpl_ts_with(
        &dir,
        &["apply", "demo", "-"],
        Some(&completion().to_string()),
    );
    assert_eq!(completed.code, 0, "{}", completed.err);
    run_ts(&dir, &["new", "retry", "--title", "When do jobs retry?"]);
    corpus(READY, dir, true)
}

const CHANGE: &str = "ts-jobrunner+change";

/// `ts-jobrunner` as a git repository with a base and a head commit, and guides that record the change.
fn change_corpus() -> Corpus {
    let dir = copy_fixture("ts-jobrunner");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    let queue = read_file(&dir, "src/queue.ts");
    let mut lines: Vec<String> = queue.split('\n').map(str::to_string).collect();
    lines.insert(10, "// a line the head adds".to_string());
    lines.remove(40);
    lines[60].push_str(" // a line the head rewrites");
    write_file(&dir, "src/queue.ts", &lines.join("\n"));
    std::fs::rename(format!("{dir}/src/bus.ts"), format!("{dir}/src/events.ts")).expect("a rename");
    std::fs::remove_file(format!("{dir}/src/metrics.ts")).expect("the file goes");
    write_file(&dir, "src/extra.ts", "export const extra = 1;\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    index_dir(&dir);
    run_ts(&dir, &["new", "demo"]);
    run_ts(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    let committed = format!(
        "{}/ts-jobrunner/.explainer/jobrunner.explainer.json",
        fixtures_dir()
    );
    let text = std::fs::read_to_string(committed).expect("the committed guide");
    write_file(&dir, ".explainer/jobrunner.explainer.json", &text);
    corpus(CHANGE, dir, false)
}

fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// `git archive <revision>` of a checkout, unpacked, committed once, indexed, and a `demo` guide drafted.
fn repository_corpus(entry: &str) -> Corpus {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let name = repository_name(entry);
    let dir = make_temp_dir_named(&format!("xpl-stage-{name}-"));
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
    assert!(archive.wait().expect("git ends").success() && unpacked.success());
    for file in index_files(&dir) {
        std::fs::remove_file(format!("{dir}/.explainer/{file}")).expect("the file goes");
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "import"]);
    index_dir(&dir);
    draft_demo(&dir);
    corpus(name, dir, false)
}

/// A seed whose `root/` is a copy of `dir`.
fn root_seed(dir: &str) -> String {
    let seed = make_temp_dir_named("xpl-stage-seed-");
    let status = Command::new("cp")
        .args(["-a", dir, &format!("{seed}/root")])
        .status()
        .expect("cp runs");
    assert!(status.success());
    seed
}

static VIEWER: LazyLock<String> = LazyLock::new(|| {
    let page = format!("{}/packages/viewer/dist/index.html", common::repo_root());
    if Path::new(&page).exists() {
        return page;
    }
    let dir = make_temp_dir_named("xpl-stage-viewer-");
    write_file(&dir, "viewer.html", common::STUB_VIEWER_HTML)
});

/// The real viewer page when it is built, else the stub.
fn viewer_html() -> String {
    VIEWER.clone()
}

// ─── Stage scenarios ────────────────────────────────────────────────────────────────────────────

fn stage_scenarios(c: &Corpus, list: &mut Vec<Scenario>) {
    let root = c.dir.as_str();
    let reading = |column| Scenario::reading(&c.name, column, root);
    for guide in &c.guides {
        let g = guide.as_str();
        list.push(reading("stage").run(&["stage", g, "--dir", "{dir}/staged", "--preview"]));
        list.push(
            reading("stage")
                .run(&["stage", g, "--dir", "{dir}/staged", "--json"])
                .run(&["stage", g, "--dir", "{dir}/staged", "--files", "all"])
                .run(&["stage", g, "--dir", "{dir}/staged", "--preview", "--json"]),
        );
        if !c.long {
            continue;
        }
        list.push(reading("stage").run(&["stage", g, "--dir", "{dir}/staged"]));
        list.push(reading("stage").run(&[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--files",
            "boundary",
            "--note",
            "kept on purpose",
            "--json",
        ]));
        list.push(reading("stage").run(&[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--files",
            "referenced",
            "--note",
            "",
        ]));
        list.push(reading("stage").run(&[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--require-review",
            "--json",
        ]));
        list.push(reading("stage").run(&["stage", g, "--dir", "{dir}/staged", "--require-review"]));
        list.push(
            reading("stage")
                .run(&["stage", g, "--dir", "{dir}/staged"])
                .run(&["stage", g, "--dir", "{dir}/staged", "--files", "boundary"])
                .run(&["stage", g, "--dir", "{dir}/staged", "--json"])
                .run(&["stage", g, "--dir", "{dir}/staged/", "--preview"]),
        );
        // a relative --dir, from the repository
        list.push(reading("stage").run(&[
            "stage",
            g,
            "--dir",
            "../stage-relative-out",
            "--preview",
            "--json",
        ]));
        // --root from elsewhere
        list.push(
            Scenario {
                cwd: "{dir}".to_string(),
                ..reading("stage")
            }
            .run(&[
                "stage",
                g,
                "--root",
                root,
                "--dir",
                "{dir}/staged",
                "--json",
            ]),
        );
    }
}

/// The error paths of `stage`, on the first guide of `c`.
fn stage_errors(c: &Corpus, list: &mut Vec<Scenario>) {
    let Some(g) = c.guides.first().map(String::as_str) else {
        return;
    };
    let root = c.dir.as_str();
    let reading = |argv: &[&str]| Scenario::reading(&c.name, "errors", root).run(argv);
    for argv in [
        &["stage", g][..],
        &["stage", g, "--dir", ""],
        &[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--pr-result",
            "x.json",
            "--files",
            "all",
        ],
        &[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--pr-result",
            "x.json",
            "--note",
            "n",
        ],
        &[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--pr-result",
            "",
            "--note",
            "n",
            "--json",
        ],
        &["stage", g, "--dir", "{dir}/staged", "--files", "some"],
        &[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--files",
            "some",
            "--json",
        ],
        &["stage", g, "--dir", &format!("{root}/staged")],
        &[
            "stage",
            g,
            "--dir",
            &format!("{root}/.explainer/out"),
            "--json",
        ],
        &["stage", g, "--dir", "staged-inside"],
        &["stage", "no-such-guide", "--dir", "{dir}/staged"],
        &["stage", "--dir", "{dir}/staged"],
        &[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--pr-result",
            "{dir}/missing.json",
        ],
        &[
            "stage",
            g,
            "--dir",
            "{dir}/staged",
            "--pr-result",
            "{dir}/missing.json",
            "--json",
        ],
        &["stage", g, "--dir", "{dir}/staged", "--bogus"],
        &["stage", g, "extra", "--dir", "{dir}/staged"],
        &["stage", g, "--dir", "{dir}/staged", "--index", "nope.json"],
    ] {
        list.push(reading(argv));
    }
    // a viewer page that is not there: the version is removed and current is kept
    list.push(
        Scenario::reading(&c.name, "errors", root)
            .run(&["stage", g, "--dir", "{dir}/staged", "--json"])
            .env("XPL_VIEWER_HTML", "{dir}/missing-viewer.html")
            .run(&["stage", g, "--dir", "{dir}/staged", "--json"])
            .run(&["stage", g, "--dir", "{dir}/staged"]),
    );
    // result manifests that are not ready results
    for (name, text) in [
        ("not-json", "not JSON"),
        ("null", "null"),
        ("number", "7"),
        ("empty", "{}"),
        (
            "superseded",
            r#"{"schemaVersion":1,"kind":"github-pr-result","status":"superseded","readiness":{"ready":true}}"#,
        ),
        (
            "no-pr",
            r#"{"schemaVersion":1,"kind":"github-pr-result","status":"ready","readiness":{"ready":true}}"#,
        ),
        (
            "bad-url",
            r#"{"schemaVersion":1,"kind":"github-pr-result","status":"ready","readiness":{"ready":true},"pr":{"url":"https://example.com/x"}}"#,
        ),
        (
            "observed",
            r#"{"schemaVersion":1,"kind":"github-pr-result","status":"ready","readiness":{"ready":true},"pr":{"url":"team/project#7","repository":"team/project","number":7},"observed":{}}"#,
        ),
        (
            "no-input",
            r#"{"schemaVersion":1,"kind":"github-pr-result","status":"ready","readiness":{"ready":true},"pr":{"url":"https://github.com/team/project/pull/7","repository":"team/project","number":7},"observed":{"number":7,"repository":"team/project","url":"https://github.com/team/project/pull/7"}}"#,
        ),
        (
            "bad-hash",
            r#"{"schemaVersion":1,"kind":"github-pr-result","status":"ready","readiness":{"ready":true},"pr":{"url":"team/project#7","repository":"team/project","number":7},"observed":{"url":"team/project#7","repository":"team/project","number":7},"input":{"path":"input.json","sha256":"x"}}"#,
        ),
        (
            "missing-input",
            r#"{"schemaVersion":1,"kind":"github-pr-result","status":"ready","readiness":{"ready":true},"pr":{"url":"team/project#7","repository":"team/project","number":7},"observed":{"url":"team/project#7","repository":"team/project","number":7},"input":{"path":"../input.json","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#,
        ),
    ] {
        let text = text.to_string();
        list.push(
            Scenario::reading(&c.name, "errors", root)
                .then(move |dir, _| {
                    write_file(dir, "results/result.json", &text);
                })
                .run(&[
                    "stage",
                    g,
                    "--dir",
                    "{dir}/staged",
                    "--pr-result",
                    "{dir}/results/result.json",
                    "--json",
                ])
                .run(&[
                    "stage",
                    g,
                    "--dir",
                    "{dir}/staged",
                    "--pr-result",
                    "{dir}/results/result.json",
                ]),
        );
        let _ = name;
    }
    // a result manifest that is a folder
    list.push(
        Scenario::reading(&c.name, "errors", root)
            .then(|dir, _| {
                std::fs::create_dir_all(format!("{dir}/results/result.json")).expect("a folder")
            })
            .run(&[
                "stage",
                g,
                "--dir",
                "{dir}/staged",
                "--pr-result",
                "{dir}/results/result.json",
            ]),
    );
    // retained versions that are not versions, or are versions of another shape
    for (manifest, extra) in [
        ("not JSON", ""),
        ("null", ""),
        (r#"{"kind":"other"}"#, ""),
        (
            r#"{"kind":"xpl-ready-version","version":"version-old123"}"#,
            "",
        ),
        (
            r#"{"kind":"xpl-ready-version","version":"version-old123","readiness":{"ready":true},"createdAt":"2020-01-01T00:00:00.000Z","extra":1}"#,
            "",
        ),
        (
            r#"{"kind":"xpl-ready-version","version":"version-old123","readiness":{"ready":true},"createdAt":"2020-01-01T00:00:00.000Z","commits":{"index":"x"}}"#,
            "second",
        ),
        (
            r#"{"kind":"xpl-ready-version","version":"version-old123","readiness":{"ready":true},"createdAt":7}"#,
            "second",
        ),
    ] {
        let manifest = manifest.to_string();
        let second = !extra.is_empty();
        list.push(
            Scenario::reading(&c.name, "errors", root)
                .then(move |dir, _| {
                    write_file(dir, "staged/version-old123/manifest.json", &manifest);
                    if second {
                        write_file(
                            dir,
                            "staged/version-old456/manifest.json",
                            r#"{"kind":"xpl-ready-version","version":"version-old456","readiness":{"ready":true},"createdAt":"2021-01-01T00:00:00.000Z","review":{"status":"unchecked","required":false}}"#,
                        );
                    }
                    write_file(dir, "staged/version-bad name/manifest.json", "ignored");
                    write_file(dir, "staged/notes.txt", "ignored");
                })
                .run(&["stage", g, "--dir", "{dir}/staged", "--json"]),
        );
    }
    // a staged manifest that is a link, and a version folder that is a file
    list.push(
        Scenario::reading(&c.name, "errors", root)
            .then(|dir, _| {
                write_file(dir, "elsewhere/manifest.json", "{}");
                std::fs::create_dir_all(format!("{dir}/staged/version-linked")).expect("a folder");
                std::os::unix::fs::symlink(
                    format!("{dir}/elsewhere/manifest.json"),
                    format!("{dir}/staged/version-linked/manifest.json"),
                )
                .expect("a link");
            })
            .run(&["stage", g, "--dir", "{dir}/staged"]),
    );
    list.push(
        Scenario::reading(&c.name, "errors", root)
            .then(|dir, _| {
                write_file(dir, "staged/version-file", "a file");
            })
            .run(&["stage", g, "--dir", "{dir}/staged"]),
    );
    // a lock another writer holds is not taken; a staging folder that is a file
    list.push(
        Scenario::reading(&c.name, "errors", root)
            .then(|dir, _| {
                write_file(dir, "staged", "a file");
            })
            .run(&["stage", g, "--dir", "{dir}/staged"])
            .run(&["stage", g, "--dir", "{dir}/staged/sub", "--json"]),
    );
    // guides that are PR guides, on copies
    let seed = root_seed(root);
    let guide_file = format!(".explainer/{g}.explainer.json");
    for url in [
        "https://github.com/team/project/pull/7",
        "https://github.com/team/project/pull/7/",
        "https://github.com/team/project/pull/07",
    ] {
        let (guide_file, url) = (guide_file.clone(), url.to_string());
        list.push(
            Scenario::copied(&c.name, "errors", &seed)
                .then(move |dir, _| {
                    let path = format!("{dir}/root/{guide_file}");
                    let mut guide: Value =
                        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                    guide["repo"]["url"] = json!(url);
                    std::fs::write(&path, serde_json::to_string_pretty(&guide).unwrap() + "\n")
                        .unwrap();
                })
                .run(&["stage", g, "--dir", "{dir}/staged", "--json"]),
        );
    }
    list.push(
        Scenario::copied(&c.name, "errors", &seed)
            .then(|dir, _| {
                write_file(dir, "root/.xpl-pr-owned.json", "{}");
            })
            .run(&["stage", g, "--dir", "{dir}/staged"]),
    );
    let no_repo = guide_file.clone();
    list.push(
        Scenario::copied(&c.name, "errors", &seed)
            .then(move |dir, _| {
                let path = format!("{dir}/root/{no_repo}");
                let mut guide: Value =
                    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                guide.as_object_mut().unwrap().shift_remove("repo");
                std::fs::write(&path, serde_json::to_string_pretty(&guide).unwrap() + "\n")
                    .unwrap();
            })
            .run(&["stage", g, "--dir", "{dir}/staged"]),
    );
    // a stale index, and a source edit
    list.push(
        Scenario::copied(&c.name, "errors", &seed)
            .then(|dir, _| {
                write_file(dir, "root/added-later.ts", "export const later = 1;\n");
            })
            .run(&["stage", g, "--dir", "{dir}/staged", "--json"])
            .env("XPL_SKIP_STALE_CHECK", "1")
            .run(&["stage", g, "--dir", "{dir}/staged"]),
    );
    // the storage is a link into the repository
    list.push(
        Scenario::copied(&c.name, "errors", &seed)
            .then(|dir, _| {
                std::os::unix::fs::symlink(format!("{dir}/root"), format!("{dir}/alias"))
                    .expect("a link");
            })
            .run(&["stage", g, "--dir", "{dir}/alias/staged", "--json"]),
    );
}

// ─── PR scenarios ───────────────────────────────────────────────────────────────────────────────

/// `pr.test.ts`'s `githubComments()` `gh`: the PR from `GH_DATA`, the repository and the comments in `GH_STATE`.
const GITHUB: &str = r#"#!/usr/bin/env node
const fs = require('node:fs');
const args = process.argv.slice(2);
const state = JSON.parse(fs.readFileSync(process.env.GH_STATE, 'utf8'));
const path = args.find((arg) => arg.startsWith('repos/'));
const method = args.includes('--method') ? args[args.indexOf('--method') + 1] : 'GET';
const body = args.find((arg) => arg.startsWith('body='))?.slice(5);
const save = (value) => {
  fs.writeFileSync(process.env.GH_STATE, JSON.stringify(state));
  if (method !== 'GET' && process.env.GH_MOVE_AFTER_WRITE) {
    const pr = JSON.parse(fs.readFileSync(process.env.GH_DATA, 'utf8'));
    pr.head.sha = process.env.GH_MOVE_AFTER_WRITE;
    fs.writeFileSync(process.env.GH_DATA, JSON.stringify(pr));
  }
  process.stdout.write(process.env.GH_RAW ?? JSON.stringify(value));
};
if ((method !== 'GET' && process.env.GH_FAIL_WRITES) || (method === 'DELETE' && process.env.GH_FAIL_DELETE)) { process.stderr.write('HTTP 403: Resource not accessible'); process.exit(1); }
if (path === 'repos/team/project/pulls/7') process.stdout.write(fs.readFileSync(process.env.GH_DATA));
else if (path === 'repos/team/project') save(state.repository);
else if (path === 'repos/team/project/issues/7/comments?per_page=100' && args.includes('--slurp')) save(state.pages ?? [state.comments]);
else if (path === 'repos/team/project/issues/7/comments' && method === 'POST') {
  const comment = { id: state.comments.length + 1, author_association: process.env.GH_ASSOCIATION ?? 'OWNER', body };
  state.comments.push(comment);
  save(comment);
} else if (path?.startsWith('repos/team/project/issues/comments/') && method === 'PATCH') {
  const comment = state.comments.find((item) => item.id === Number(path.split('/').pop()));
  comment.body = body;
  save(comment);
} else if (path?.startsWith('repos/team/project/issues/comments/') && method === 'DELETE') {
  state.comments = state.comments.filter((item) => item.id !== Number(path.split('/').pop()));
  save({});
} else { process.stderr.write('unexpected gh ' + args.join(' ')); process.exit(1); }
"#;

fn executable(path: &str, text: &str) {
    std::fs::write(path, text).expect("a script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("a mode");
}

/// `pr.test.ts`'s `fixture()` repository as `root/`, its `gh` in `tools/`, an empty `cache/`, and the recorded
/// authoring patch of `creation()` as `patch.json`.
fn pr_seed() -> String {
    let seed = make_temp_dir_named("xpl-diff-prs-");
    let root = format!("{seed}/root");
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
    let base = git(&root, &["rev-parse", "HEAD"]);
    write_file(&root, "app.ts", "export function app() { return 2; }\n");
    write_file(&root, "new.ts", "export const fresh = 3;\n");
    std::fs::remove_file(format!("{root}/gone.ts")).expect("the file goes");
    std::fs::rename(format!("{root}/old.ts"), format!("{root}/renamed.ts")).expect("a rename");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "head"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let response = json!({
        "number": 7,
        "base": { "sha": base, "ref": "main", "repo": { "full_name": "team/project" } },
        "head": { "sha": head, "ref": "feature", "repo": { "full_name": "team/project" } },
    });
    write_file(&seed, "tools/response.json", &response.to_string());
    let spoofed = format!(
        "<!-- xpl-pr-preview {{\"head\":\"{head}\",\"base\":\"{base}\",\"version\":\"version-x\",\"url\":\"https://evil.example\",\"visibility\":\"public\"}} -->\nspoofed"
    );
    write_file(
        &seed,
        "tools/github.json",
        &json!({
            "repository": { "private": true },
            "comments": [{ "id": 1, "author_association": "NONE", "body": spoofed }],
        })
        .to_string(),
    );
    executable(&format!("{seed}/tools/gh"), GITHUB);
    std::fs::create_dir_all(format!("{seed}/cache")).expect("a cache");
    write_file(&seed, "patch.json", &recorded_patch().to_string());
    write_file(&seed, "todo.json", &json!({ "views": [{ "id": "view:unfinished", "type": "graph", "title": "TODO", "include": ["file:app.ts"] }] }).to_string());
    seed
}

/// The recorded authoring response of `pr.test.ts`'s `creation()`.
fn recorded_patch() -> Value {
    json!({
        "scope": { "audience": "reviewers" },
        "nodes": [
            { "id": "file:app.ts", "summary": "Changed: app returns two for every call.",
              "anchors": [{ "file": "app.ts", "symbol": "app", "role": "definition" }] },
            { "id": "file:new.ts", "summary": "New: fresh exports the value three.",
              "anchors": [{ "file": "new.ts", "symbol": "fresh", "role": "definition" }] },
            { "id": "file:renamed.ts", "summary": "Unchanged: renamed returns the same string from its new path.",
              "anchors": [{ "file": "renamed.ts", "symbol": "renamed", "role": "definition" }] },
        ],
        "concepts": [{
            "id": "concept:removed-source", "label": "Removed export",
            "summary": "The change deletes the gone export from head.",
            "anchors": [{ "file": "gone.ts", "at": "base", "find": "export const gone = 1;", "role": "definition" }],
        }],
        "views": [{
            "id": "view:recorded-change", "type": "graph", "title": "Changed exports",
            "include": ["file:app.ts", "file:new.ts", "file:renamed.ts"], "stubs": { "mode": "none" },
        }],
        "tours": [{
            "id": "tour:recorded-change", "title": "Review the changed exports",
            "summary": "The change edits the return value, adds one export, removes one and moves a function to a new file. External importers may fail after the deletion; this fixture contains no tests.",
            "steps": [
                { "id": "app", "view": "view:recorded-change", "focus": ["file:app.ts"],
                  "note": "### Callers receive a different value\nThe caller still invokes app without arguments. Before: the result was one. Now: the result is two.",
                  "code": [
                      { "file": "app.ts", "at": "base", "find": "export function app() { return 1; }", "role": "definition" },
                      { "file": "app.ts", "symbol": "app", "role": "definition" },
                  ] },
                { "id": "new", "view": "view:recorded-change", "focus": ["file:new.ts"],
                  "note": "### A new exported constant\nConsumers can import fresh. No caller of this constant appears in the head snapshot.",
                  "code": [{ "file": "new.ts", "symbol": "fresh", "role": "definition" }] },
                { "id": "renamed", "view": "view:recorded-change", "focus": ["file:renamed.ts"],
                  "note": "### The function moves without changing its body\nThe rename keeps the returned string. Compare old.ts with renamed.ts.",
                  "code": [
                      { "file": "old.ts", "at": "base", "find": "export function renamed() { return 'same'; }", "role": "definition" },
                      { "file": "renamed.ts", "symbol": "renamed", "role": "definition" },
                  ] },
                { "id": "removed", "focus": ["concept:removed-source"], "view": "view:recorded-change",
                  "note": "### The removed export may break external consumers\nHead has no gone.ts. This fixture has no tests and cannot establish behavior for external importers.",
                  "code": [{ "file": "gone.ts", "at": "base", "find": "export const gone = 1;", "role": "definition" }] },
            ],
        }],
    })
}

fn pr_scenario(seed: &str) -> Scenario {
    let mut scenario = Scenario::copied("pr-ts", "pr", seed)
        .env("PATH", "{dir}/tools:{PATH}")
        .env("GH_DATA", "{dir}/tools/response.json")
        .env("GH_STATE", "{dir}/tools/github.json")
        .env("GIT_CONFIG_GLOBAL", "{dir}/tools/gitconfig")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("XPL_NO_UPDATE_CHECK", "1")
        .then(|dir, _| {
            write_file(
                dir,
                "tools/gitconfig",
                &format!("[url \"file://{dir}/root\"]\n\tinsteadOf = https://github.com/team/project.git\n"),
            );
        });
    scenario.skill = true;
    scenario
}

/// `pr create` of the guide `review-change`.
const CREATE: [&str; 13] = [
    "pr",
    "create",
    "team/project#7",
    "--name",
    "review-change",
    "--audience",
    "reviewers",
    "--question",
    "What changes for app callers?",
    "--skill-dir",
    "{dir}/skill",
    "--cache-dir",
    "{dir}/cache",
];

fn create(json: bool) -> Vec<&'static str> {
    let mut argv = CREATE.to_vec();
    if json {
        argv.push("--json");
    }
    argv
}

/// Applies `<work>/<patch>` to the guide of the first PR input with the handoff's command, as the authoring agent
/// does (`xpl apply` runs with TypeScript for both binaries).
fn author(patch: &'static str) -> impl Fn(&str, &Names) + Send + Sync + 'static {
    move |dir, names| {
        let Some(input) = names.inputs.first() else {
            return;
        };
        let handoff: Value =
            serde_json::from_str(&read_file(input, "handoff.json")).expect("a handoff");
        let command: Vec<&str> = handoff["command"]
            .as_array()
            .expect("a command")
            .iter()
            .map(|arg| arg.as_str().expect("text"))
            .collect();
        let output = Command::new(command[0])
            .args(&command[1..])
            .args([
                "apply",
                "review-change",
                &format!("{dir}/{patch}"),
                "--json",
            ])
            .current_dir(format!("{dir}/root"))
            .env("XPL_NO_UPDATE_CHECK", "1")
            .output()
            .expect("the installed command runs");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Rewrites the answer of `gh` for the PR.
fn respond(
    edit: impl Fn(&mut Value) + Send + Sync + 'static,
) -> impl Fn(&str, &Names) + Send + Sync + 'static {
    move |dir, _| {
        let mut response: Value =
            serde_json::from_str(&read_file(dir, "tools/response.json")).expect("the answer");
        edit(&mut response);
        write_file(dir, "tools/response.json", &response.to_string());
    }
}

const FINISH: [&str; 6] = [
    "pr",
    "finish",
    "{input1}",
    "--cache-dir",
    "{dir}/cache",
    "--json",
];
const STAGE: [&str; 9] = [
    "stage",
    "review-change",
    "--root",
    "{input1}/repository",
    "--pr-result",
    "{result1}/result.json",
    "--dir",
    "{dir}/staged",
    "--json",
];
const LINK: [&str; 8] = [
    "pr",
    "link",
    "{dir}/staged",
    "--url",
    "https://previews.example/pr-7/",
    "--visibility",
    "team",
    "--json",
];
const CHECK: [&str; 4] = ["pr", "check-link", "team/project#7", "--json"];

fn pr_scenarios(seed: &str, list: &mut Vec<Scenario>) {
    let s = || pr_scenario(seed);
    // the whole path, in JSON
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .run(&FINISH)
            .run(&STAGE)
            .run(&LINK)
            .run(&LINK)
            .run(&CHECK)
            .then(respond(|r| r["head"]["sha"] = json!("b".repeat(40))))
            .run(&LINK)
            .run(&CHECK)
            .run(&CHECK)
            .run(&["pr", "check-link", "team/project", "7"]),
    );
    // the whole path, in text, with a second finish, two versions and an appended comment
    list.push(
        s().run(&create(false))
            .then(author("patch.json"))
            .run(&["pr", "finish", "{input1}", "--cache-dir", "{dir}/cache"])
            .run(&[
                "pr",
                "finish",
                "{input1}",
                "--cache-dir",
                "{dir}/cache",
                "--note",
                "warnings kept",
            ])
            .run(&[
                "stage",
                "review-change",
                "--root",
                "{input1}/repository",
                "--pr-result",
                "{result1}/result.json",
                "--dir",
                "{dir}/staged",
            ])
            .run(&[
                "pr",
                "link",
                "{dir}/staged",
                "--url",
                "http://Previews.Example:80/a/./b/../pr-7",
                "--visibility",
                "team",
            ])
            .then(|dir, _| {
                let mut state: Value =
                    serde_json::from_str(&read_file(dir, "tools/github.json")).unwrap();
                let body = format!(
                    "{}\n\n---\nappended signature",
                    state["comments"][1]["body"].as_str().unwrap_or_default()
                );
                state["comments"][1]["body"] = json!(body);
                write_file(dir, "tools/github.json", &state.to_string());
            })
            .run(&[
                "pr",
                "link",
                "{dir}/staged",
                "--url",
                "http://Previews.Example:80/a/./b/../pr-7",
                "--visibility",
                "team",
            ])
            .run(&[
                "stage",
                "review-change",
                "--root",
                "{input1}/repository",
                "--pr-result",
                "{result2}/result.json",
                "--dir",
                "{dir}/staged",
            ])
            .run(&[
                "pr",
                "link",
                "{dir}/staged",
                "--url",
                "http://previews.example/pr-7",
                "--visibility",
                "team",
            ])
            .run(&["pr", "check-link", "https://github.com/team/project/pull/7"]),
    );
    // finish refused: unfinished text, review policy, a source edit, a changed binding, a tampered index
    list.push(
        s().run(&create(true))
            .run(&FINISH)
            .then(author("patch.json"))
            .run(&[
                "pr",
                "finish",
                "{input1}",
                "--cache-dir",
                "{dir}/cache",
                "--require-review",
                "--json",
            ])
            .then(author("todo.json"))
            .run(&FINISH)
            .run(&["pr", "finish", "{input1}", "--cache-dir", "{dir}/cache"]),
    );
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .then(|_, names| {
                write_file(
                    &names.inputs[0],
                    "repository/app.ts",
                    "export function app() { return 2; }\r\n",
                );
            })
            .run(&FINISH),
    );
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .then(|_, names| {
                let input: Value =
                    serde_json::from_str(&read_file(&names.inputs[0], "input.json")).unwrap();
                let path = input["index"]["path"].as_str().unwrap().to_string();
                let text = read_file(&names.inputs[0], &path);
                write_file(&names.inputs[0], &path, &format!("{text} "));
            })
            .run(&FINISH),
    );
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .then(|_, names| {
                let handoff = format!("{}/handoff.json", names.inputs[0]);
                let mut value: Value =
                    serde_json::from_str(&std::fs::read_to_string(&handoff).unwrap()).unwrap();
                value["name"] = json!("../escape");
                std::fs::set_permissions(&handoff, std::fs::Permissions::from_mode(0o644)).unwrap();
                std::fs::write(&handoff, value.to_string()).unwrap();
            })
            .run(&FINISH),
    );
    // a superseded result: GitHub's head moves after the export
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .then(respond(|r| r["base"]["sha"] = json!("a".repeat(40))))
            .run(&FINISH)
            .run(&["pr", "finish", "{input1}", "--cache-dir", "{dir}/cache"])
            .run(&[
                "stage",
                "review-change",
                "--root",
                "{input1}/repository",
                "--pr-result",
                "{result1}/result.json",
                "--dir",
                "{dir}/staged",
            ]),
    );
    // staging a PR guide: refused without its result, with a tampered result, and superseded at promotion
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .run(&FINISH)
            .run(&[
                "stage",
                "review-change",
                "--root",
                "{input1}/repository",
                "--dir",
                "{dir}/staged",
                "--json",
            ])
            .run(&[
                "stage",
                "review-change",
                "--pr-result",
                "{result1}/result.json",
                "--dir",
                "{dir}/staged",
            ])
            .then(|dir, names| {
                let mut result: Value =
                    serde_json::from_str(&read_file(&names.results[0], "result.json")).unwrap();
                result["includedSource"]["head"] = json!([]);
                write_file(dir, "tampered/scope.json", &result.to_string());
                let path = format!("{}/result.json", names.results[0]);
                let mut result: Value =
                    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                result["artifacts"]["html"]["sha256"] = json!("a".repeat(64));
                write_file(&names.results[0], "hash.json", &result.to_string());
            })
            .run(&[
                "stage",
                "review-change",
                "--root",
                "{input1}/repository",
                "--pr-result",
                "{dir}/tampered/scope.json",
                "--dir",
                "{dir}/staged",
            ])
            .run(&[
                "stage",
                "review-change",
                "--root",
                "{input1}/repository",
                "--pr-result",
                "{result1}/hash.json",
                "--dir",
                "{dir}/staged",
            ])
            .run(&STAGE)
            .then(respond(|r| r["head"]["sha"] = json!("c".repeat(40))))
            .run(&STAGE),
    );
    // link refused: usage, URLs, visibility, no current version, untrusted authors, failed writes, a moving head
    let mut links = s()
        .run(&create(true))
        .then(author("patch.json"))
        .run(&FINISH);
    for argv in [
        &[
            "pr",
            "link",
            "{dir}/staged",
            "--url",
            "https://previews.example/7",
            "--json",
        ][..],
        &["pr", "link", "{dir}/staged", "--visibility", "team"],
        &[
            "pr",
            "link",
            "{dir}/staged",
            "--url",
            "https://previews.example/7",
            "--visibility",
            "everyone",
        ],
        &[
            "pr",
            "link",
            "{dir}/staged",
            "extra",
            "--url",
            "https://x",
            "--visibility",
            "team",
        ],
        &[
            "pr",
            "link",
            "{dir}/staged",
            "--url",
            "https://previews.example/7",
            "--visibility",
            "team",
        ],
    ] {
        links = links.run(argv);
    }
    links = links.run(&STAGE);
    for url in [
        "not a url",
        "ftp://previews.example/7",
        "https://user:token@previews.example/7",
        "https://previews.example/7?x=1",
        "https://previews.example/7#y",
        "https://previews.example/7?",
        "https://previews.example:99999/",
        "https://[::1]:8080//x//",
        "HTTPS://127.1/a%2e%2E/b/",
    ] {
        links = links.run(&[
            "pr",
            "link",
            "{dir}/staged",
            "--url",
            url,
            "--visibility",
            "team",
            "--json",
        ]);
    }
    list.push(
        links
            .run(&[
                "pr",
                "link",
                "{dir}/staged",
                "--url",
                "https://previews.example/7",
                "--visibility",
                "public",
                "--json",
            ])
            .env("GH_ASSOCIATION", "CONTRIBUTOR")
            .run(&[
                "pr",
                "link",
                "{dir}/staged",
                "--url",
                "https://previews.example/7",
                "--visibility",
                "team",
                "--json",
            ])
            .env("GH_FAIL_DELETE", "1")
            .run(&[
                "pr",
                "link",
                "{dir}/staged",
                "--url",
                "https://previews.example/7",
                "--visibility",
                "team",
            ]),
    );
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .run(&FINISH)
            .run(&STAGE)
            .env("GH_FAIL_WRITES", "1")
            .run(&LINK)
            .run(&CHECK),
    );
    list.push(
        s().run(&create(true))
            .then(author("patch.json"))
            .run(&FINISH)
            .run(&STAGE)
            .env("GH_MOVE_AFTER_WRITE", &"c".repeat(40))
            .run(&LINK),
    );
    // GitHub answers that are not the expected shape
    for (name, state) in [
        (
            "public",
            json!({ "repository": { "private": false }, "comments": [] }),
        ),
        ("no-visibility", json!({ "repository": {}, "comments": [] })),
        ("null-repo", json!({ "repository": null, "comments": [] })),
        (
            "pages-object",
            json!({ "repository": { "private": false }, "comments": [], "pages": { "a": 1 } }),
        ),
        (
            "pages-null",
            json!({ "repository": { "private": false }, "comments": [], "pages": null }),
        ),
        (
            "null-comment",
            json!({ "repository": { "private": false }, "comments": [], "pages": [[null]] }),
        ),
        (
            "odd-bodies",
            json!({ "repository": { "private": false }, "comments": [], "pages": [[
            { "id": 9, "author_association": "OWNER", "body": null },
            { "id": 10, "author_association": "MEMBER", "body": "<!-- xpl-pr-preview -->" },
            { "id": 11, "author_association": "OWNER", "body": "<!-- xpl-pr-preview {\"head\":1} -->" },
            { "id": 12, "author_association": "COLLABORATOR", "body": "<!-- xpl-pr-preview null -->" },
        ], { "id": 13, "author_association": "OWNER", "body": 5 }] }),
        ),
    ] {
        let state = state.to_string();
        let _ = name;
        list.push(
            s().run(&create(true))
                .then(author("patch.json"))
                .run(&FINISH)
                .run(&STAGE)
                .then(move |dir, _| {
                    write_file(dir, "tools/github.json", &state);
                })
                .run(&[
                    "pr",
                    "link",
                    "{dir}/staged",
                    "--url",
                    "https://previews.example/7",
                    "--visibility",
                    "public",
                    "--json",
                ])
                .run(&CHECK),
        );
    }
    // create refused: options, a missing or broken skill, an unknown PR
    list.push(
        s().run(&[
            "pr",
            "create",
            "team/project#7",
            "--audience",
            "a",
            "--question",
            "q",
        ])
        .run(&[
            "pr",
            "create",
            "team/project#7",
            "--name",
            "-bad",
            "--audience",
            "a",
            "--question",
            "q",
        ])
        .run(&[
            "pr",
            "create",
            "team/project#7",
            "--name",
            "ok",
            "--audience",
            " ",
            "--question",
            "q",
        ])
        .run(&[
            "pr",
            "create",
            "team/project#7",
            "--name",
            "ok",
            "--audience",
            "a",
            "--question",
            "q",
            "--skill-dir",
            "{dir}/no-skill",
            "--cache-dir",
            "{dir}/cache",
            "--json",
        ])
        .then(|dir, _| {
            write_file(
                dir,
                "skill/xpl-install.json",
                "{\"version\":\"0.0.0\",\"files\":{}}",
            );
        })
        .run(&[
            "pr",
            "create",
            "team/project#7",
            "--name",
            "ok",
            "--audience",
            "a",
            "--question",
            "q",
            "--skill-dir",
            "{dir}/skill",
            "--cache-dir",
            "{dir}/cache",
        ])
        .run(&["pr", "finish", "{dir}/root", "--cache-dir", "{dir}/cache"])
        .run(&[
            "pr",
            "finish",
            "{dir}/cache/nothing",
            "--cache-dir",
            "{dir}/cache",
            "--precise",
            "off",
        ])
        .run(&["pr", "finish", "a", "b", "--cache-dir", "{dir}/cache"])
        .run(&["pr", "check-link", "not-a-pr"])
        .run(&["pr", "check-link", "team/project#8"])
        .run(&[
            "pr",
            "link",
            "{dir}/nothing",
            "--url",
            "https://x",
            "--visibility",
            "team",
        ])
        .run(&[
            "pr",
            "link",
            "{dir}/nothing",
            "--url",
            "https://x",
            "--visibility",
            "team",
            "--json",
        ]),
    );
    list.push(
        s().then(|dir, _| {
            write_file(dir, "skill/bin/xpl", "#!/bin/sh\nexit 3\n");
        })
        .run(&create(true)),
    );
    list.push(s().env("HOME", "{dir}/home").run(&[
        "pr",
        "create",
        "team/project#7",
        "--name",
        "n",
        "--audience",
        "a",
        "--question",
        "q",
        "--cache-dir",
        "{dir}/cache",
        "--json",
    ]));
}

// ─── Playing a scenario ─────────────────────────────────────────────────────────────────────────

struct Answer {
    code: Option<i32>,
    out: String,
    err: String,
}

type Tree = BTreeMap<String, String>;

/// Which implementation runs, and what it needs to run.
struct Binary {
    command: Vec<String>,
    node: bool,
    /// The TypeScript CLI, for the skill installs.
    script: String,
    node_path: String,
}

static NORMAL: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r#""(createdAt|checkedAt|preparedAt)": ?"[^"]*""#,
            r#""$1": "(time)""#,
        ),
        (
            r#""(sha256|[a-z]+Sha256)": ?"[0-9a-f]{64}""#,
            r#""$1": "(sha256)""#,
        ),
        (r"\b(input|result|version)-[A-Za-z0-9]{6}\b", "$1-X"),
        (r"\.current-[0-9a-f-]{36}", ".current-(uuid)"),
    ]
    .into_iter()
    .map(|(pattern, with)| (Regex::new(pattern).expect("a valid pattern"), with))
    .collect()
});

fn substitute(text: &str, dir: &str, names: &Names) -> String {
    let mut text = text
        .replace("{dir}", dir)
        .replace("{PATH}", &std::env::var("PATH").unwrap_or_default());
    for (i, input) in names.inputs.iter().enumerate() {
        text = text.replace(&format!("{{input{}}}", i + 1), input);
    }
    for (i, result) in names.results.iter().enumerate() {
        text = text.replace(&format!("{{result{}}}", i + 1), result);
    }
    text
}

fn normalize(text: &str, work: &str, names: &Names, binary: &Binary) -> String {
    let mut text = text.to_string();
    for (i, input) in names.inputs.iter().enumerate() {
        text = text.replace(
            input.rsplit('/').next().unwrap_or(input),
            &format!("input-{}", i + 1),
        );
    }
    for (i, result) in names.results.iter().enumerate() {
        text = text.replace(
            result.rsplit('/').next().unwrap_or(result),
            &format!("result-{}", i + 1),
        );
    }
    for (i, version) in names.versions.iter().enumerate() {
        text = text.replace(version, &format!("version-{}", i + 1));
    }
    let launcher = format!("{work}/skill/bin/xpl");
    if binary.node {
        // TypeScript runs the launcher with Node (PORTING.md decision 30)
        let exec = &binary.node_path;
        text = text.replace(&format!("'{exec}' '{launcher}'"), &format!("'{launcher}'"));
        text = Regex::new(&format!(
            r#""{}",\s*"{}""#,
            regex::escape(exec),
            regex::escape(&launcher)
        ))
        .expect("a pattern")
        .replace_all(&text, format!("\"{launcher}\"").as_str())
        .into_owned();
        text = Regex::new(&format!(
            "{} {} failed:",
            regex::escape(exec),
            regex::escape(&launcher)
        ))
        .expect("a pattern")
        .replace_all(&text, "(installed xpl) failed:")
        .into_owned();
        text = text.replace(&format!("{exec} {launcher}"), &launcher);
        text = text.replace(&binary.script, "(cli)");
    } else {
        text = Regex::new(&format!("{} [a-z-]+ failed:", regex::escape(&launcher)))
            .expect("a pattern")
            .replace_all(&text, "(installed xpl) failed:")
            .into_owned();
        text = text.replace(&format!("{work}/skill-cli"), "(cli)");
    }
    NORMAL.iter().fold(text, |text, (pattern, with)| {
        pattern.replace_all(&text, *with).into_owned()
    })
}

fn remove_tree(path: &str) {
    if Path::new(path).exists() || std::fs::symlink_metadata(path).is_ok() {
        let _ = Command::new("chmod").args(["-R", "u+w", path]).status();
        let _ = std::fs::remove_dir_all(path);
        let _ = std::fs::remove_file(path);
    }
}

fn entries(dir: &str, prefix: &str) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(prefix) && name.len() == prefix.len() + 6)
        .collect();
    found.sort();
    found
}

/// The random names the last step made: inputs under `cache/`, results under each input, versions under `staged/`.
fn scan(work: &str, names: &mut Names) {
    for name in entries(&format!("{work}/cache"), "input-") {
        let path = format!("{work}/cache/{name}");
        if !names.inputs.contains(&path) {
            names.inputs.push(path);
        }
    }
    for input in names.inputs.clone() {
        for name in entries(&input, "result-") {
            let path = format!("{input}/{name}");
            if !names.results.contains(&path) {
                names.results.push(path);
            }
        }
    }
    for name in entries(&format!("{work}/staged"), "version-") {
        if !names.versions.contains(&name) {
            names.versions.push(name);
        }
    }
}

fn walk(dir: &Path, rel: &str, tree: &mut Tree, skip: &[&str]) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel_path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if name == ".git"
            || skip.contains(&rel_path.as_str())
            || (name == "cache" && rel.ends_with(".explainer"))
        {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let mode = meta.permissions().mode() & 0o7777;
        if meta.file_type().is_symlink() {
            let target =
                std::fs::read_link(&path).map(|target| target.to_string_lossy().into_owned());
            tree.insert(rel_path, format!("link {}", target.unwrap_or_default()));
        } else if meta.is_dir() {
            tree.insert(rel_path.clone(), format!("dir {mode:o}"));
            walk(&path, &rel_path, tree, skip);
        } else {
            let bytes = std::fs::read(&path).unwrap_or_default();
            tree.insert(
                rel_path,
                format!("file {mode:o}\n{}", String::from_utf8_lossy(&bytes)),
            );
        }
    }
}

/// `<work>/skill` for `binary`: TypeScript's `xpl skill install`, or a Rust build's launcher bound to a Node
/// script that runs the commands Rust lacks with TypeScript.
fn install_skill(binary: &Binary, work: &str) {
    let skill = format!("{work}/skill");
    if binary.node {
        let output = Command::new(&binary.node_path)
            .args([&binary.script, "skill", "install", "--dir", &skill])
            .env("XPL_NO_UPDATE_CHECK", "1")
            .output()
            .expect("node runs");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let cli = format!("{work}/skill-cli");
    executable(
        &cli,
        &format!(
            "#!/usr/bin/env node\nconst {{ spawnSync }} = require('node:child_process');\nconst args = process.argv.slice(2);\nlet at = 0;\nwhile (args[at] === '--root' || args[at] === '--index') at += 2;\nconst ts = ['new', 'apply', 'lint'].includes(args[at]);\nconst child = spawnSync(ts ? process.execPath : {}, ts ? [{}, ...args] : args, {{ stdio: 'inherit' }});\nprocess.exit(child.status ?? 1);\n",
            serde_json::to_string(RUST_XPL).unwrap(),
            serde_json::to_string(&binary.script).unwrap()
        ),
    );
    let status = Command::new("cp")
        .args([
            "-a",
            &format!("{}/skill/code-explainer", common::repo_root()),
            &skill,
        ])
        .status()
        .expect("cp runs");
    assert!(status.success());
    executable(&format!("{skill}/bin/xpl"), &xpl_cli::setup::launcher(&cli));
    let mut files = serde_json::Map::new();
    for file in ["SKILL.md", "bin/xpl", "reference/create.md"] {
        let bytes = std::fs::read(format!("{skill}/{file}")).expect("a skill file");
        let hash: String = <sha2::Sha256 as sha2::Digest>::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        files.insert(file.to_string(), json!(hash));
    }
    write_file(
        &skill,
        "xpl-install.json",
        &json!({ "version": "0.0.0", "cli": cli, "files": files }).to_string(),
    );
}

/// Runs `scenario` with `binary` in `work`; the answers and the tree it leaves (`work` without the skill).
fn play(binary: &Binary, scenario: &Scenario, work: &str) -> (Vec<Answer>, Tree) {
    remove_tree(work);
    match &scenario.seed {
        Some(seed) => {
            let copied = Command::new("cp")
                .args(["-a", seed, work])
                .status()
                .expect("cp runs");
            assert!(copied.success());
        }
        None => std::fs::create_dir_all(work).expect("a folder"),
    }
    if scenario.skill {
        install_skill(binary, work);
    }
    let mut names = Names::default();
    let mut answers = Vec::new();
    let mut env: Vec<(String, String)> = scenario.env.clone();
    for step in &scenario.steps {
        match step {
            Step::Env(name, value) => env.push((name.clone(), value.clone())),
            Step::Do(action) => action(work, &names),
            Step::Run(argv) => {
                let mut command = Command::new(&binary.command[0]);
                command
                    .args(&binary.command[1..])
                    .args(argv.iter().map(|arg| substitute(arg, work, &names)))
                    .current_dir(substitute(&scenario.cwd, work, &names))
                    .env_remove("XPL_DEBUG")
                    .env_remove("XPL_SKIP_STALE_CHECK")
                    .env_remove("XPL_CLI")
                    .stdin(Stdio::null());
                for (name, value) in &env {
                    command.env(name, substitute(value, work, &names));
                }
                let output = command.output().expect("the command runs");
                answers.push((output.status.code(), output.stdout, output.stderr));
                scan(work, &mut names);
            }
        }
    }
    let answers = answers
        .into_iter()
        .map(|(code, out, err)| Answer {
            code,
            out: normalize(&String::from_utf8_lossy(&out), work, &names, binary),
            err: normalize(&String::from_utf8_lossy(&err), work, &names, binary),
        })
        .collect();
    let mut raw = Tree::new();
    walk(Path::new(work), "", &mut raw, &["skill", "skill-cli"]);
    let tree = raw
        .into_iter()
        .map(|(path, text)| {
            (
                normalize(&path, work, &names, binary),
                normalize(&text, work, &names, binary),
            )
        })
        .collect();
    remove_tree(work);
    (answers, tree)
}

fn first_difference(name: &str, rust: &str, node: &str) -> String {
    let line = rust
        .split('\n')
        .zip(node.split('\n'))
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| rust.split('\n').count().min(node.split('\n').count()));
    let at = |text: &str| {
        let line = text.split('\n').nth(line).unwrap_or("(nothing)");
        line.chars().take(400).collect::<String>()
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

/// The files of a repository the scenarios only read, to check they leave it as it was.
fn snapshot(dir: &str) -> Tree {
    let mut tree = Tree::new();
    walk(Path::new(dir), "", &mut tree, &[]);
    tree
}

// ─── The test ───────────────────────────────────────────────────────────────────────────────────

type Counts = BTreeMap<(String, &'static str), (usize, usize)>;

const COLUMNS: [&str; 3] = ["stage", "pr", "errors"];

#[test]
fn stage_and_pr_answer_and_write_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!("differential test of stage and pr skipped: {why}"));
            return;
        }
    };
    let node = node_path();
    let only = std::env::var("XPL_DIFF_ONLY").ok();
    let wanted = |name: &str| {
        only.as_deref()
            .is_none_or(|only| only.split(',').any(|part| part == name))
    };

    let mut corpora: Vec<Corpus> = Vec::new();
    for name in std::fs::read_dir(fixtures_dir())
        .expect("the fixtures")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with("-jobrunner"))
        .collect::<std::collections::BTreeSet<String>>()
    {
        if wanted(&name) {
            corpora.push(fixture_corpus(&name));
        }
    }
    if wanted(READY) {
        corpora.push(ready_corpus());
    }
    if wanted(CHANGE) {
        corpora.push(change_corpus());
    }
    if let Ok(list) = std::env::var("XPL_DIFF_REPOS") {
        for entry in list.split(',').filter(|entry| !entry.is_empty()) {
            if wanted(repository_name(entry)) {
                corpora.push(repository_corpus(entry));
            }
        }
    }
    let mut scenarios = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for c in &corpora {
        names.push(c.name.clone());
        stage_scenarios(c, &mut scenarios);
        if c.name == READY || full() {
            stage_errors(c, &mut scenarios);
        }
    }
    if wanted("pr-ts") {
        names.push("pr-ts".to_string());
        pr_scenarios(&pr_seed(), &mut scenarios);
    }
    let before: Vec<Tree> = corpora.iter().map(|c| snapshot(&c.dir)).collect();

    let rust = Binary {
        command: vec![RUST_XPL.to_string()],
        node: false,
        script: script.clone(),
        node_path: node.clone(),
    };
    let ts = Binary {
        command: vec![node.clone(), script.clone()],
        node: true,
        script: script.clone(),
        node_path: node,
    };
    let work = make_temp_dir_named("xpl-diff-stage-");
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    let counts: Mutex<Counts> = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| loop {
                let number = next.fetch_add(1, Ordering::Relaxed);
                let Some(scenario) = scenarios.get(number) else {
                    break;
                };
                let at = format!("{work}/{number}");
                let theirs = play(&ts, scenario, &at);
                let ours = play(&rust, scenario, &at);
                let parts = differences(&ours, &theirs);
                if std::env::var_os("XPL_DIFF_VERBOSE").is_some() {
                    let codes: Vec<String> = ours
                        .0
                        .iter()
                        .map(|answer| format!("{:?}", answer.code))
                        .collect();
                    say(&format!(
                        "[{}] {} exit {}",
                        scenario.corpus,
                        scenario.column,
                        codes.join(",")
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
                        .map(|step| match step {
                            Step::Run(argv) => format!("xpl {}", argv.join(" ")),
                            Step::Do(_) => "(edit)".to_string(),
                            Step::Env(name, value) => format!("{name}={value}"),
                        })
                        .collect();
                    found.lock().expect("the list").push(format!(
                        "[{}] #{number} {}\n{}",
                        scenario.corpus,
                        lines.join("; "),
                        parts.join("\n")
                    ));
                }
            });
        }
    });
    for (c, before) in corpora.iter().zip(&before) {
        assert!(
            snapshot(&c.dir) == *before,
            "the scenarios changed {} ({})",
            c.name,
            c.dir
        );
    }

    let counts = counts.into_inner().expect("the counts");
    let mut found = found.into_inner().expect("the list");
    found.sort();
    say(&format!(
        "differential test of stage and pr, with {script}: scenarios compared (equal)"
    ));
    let mut total = (0, 0);
    for name in &names {
        let mut row = format!("  {name:<22}");
        for column in COLUMNS {
            let (compared, equal) = counts
                .get(&(name.clone(), column))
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
    assert!(
        found.is_empty(),
        "{} scenarios differ:\n{}",
        found.len(),
        found.join("\n\n")
    );
}
