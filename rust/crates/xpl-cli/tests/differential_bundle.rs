//! The differential test of `xpl bundle`: the Rust binary and the TypeScript CLI run the same command lines in
//! the same directories, and stdout, stderr, the exit code and every file written must be equal, byte for byte.
//!
//! Each command line writes into a directory of its own (the page and nothing else, or nothing). The test runs
//! TypeScript, reads that directory, empties it, runs Rust and reads it again, so both print the same paths. The
//! repository itself must not change: its files are compared before and after the runs.
//!
//! The directories are copies of the fixtures, indexed by the TypeScript CLI, with the guides they commit; the
//! fixtures that commit none get a `demo` guide that `xpl draft repo` fills. `ts-jobrunner+ready` holds a guide
//! that is ready (bundles without `--draft`), `ts-jobrunner+change` a git repository whose guide records a
//! change (the code before it goes into the page). The command lines come from each guide: its tours, the other
//! guides to include, every option and every usage error. The error paths run on copies the test breaks: no
//! index, a stale index, drifted anchors, guides that are not JSON or have bad metadata, malformed tours, a
//! change without git, a page over 20 MB, included guides over the 20 MiB library limit, an output path that
//! cannot be written.
//!
//! `XPL_DIFF_REPOS` adds real repositories (`<path>` or `<path>@<revision>`, comma-separated): `git archive`,
//! `git init` and one commit, indexed, with the guides they commit and a drafted `demo` guide.
//! `XPL_DIFF_FULL` runs every variant on every guide and the error paths on every directory (by default the long
//! list and the error paths run on `ts-jobrunner`, a short list elsewhere). `XPL_DIFF_ONLY` keeps the directories it names.
//!
//! Without the TypeScript CLI (see `common::typescript_cli`) the test says so and passes.

mod common;

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use common::{
    clone_dir, copy_fixture, fixtures_dir, git, index_dir, index_files, indexed_copy_with_guides,
    make_temp_dir_named, patch_path, read_file, typescript_cli, write_file, xpl_ts, xpl_ts_with,
    STUB_VIEWER_HTML,
};
use serde_json::{json, Value};

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn full() -> bool {
    std::env::var_os("XPL_DIFF_FULL").is_some_and(|value| !value.is_empty())
}

// ─── The directories ────────────────────────────────────────────────────────────────────────────

struct Corpus {
    name: String,
    dir: String,
    /// The guides in `.explainer/` that parse, by name, sorted.
    guides: Vec<(String, Value)>,
    /// Run the long list of variants on every guide.
    long: bool,
}

fn guides_of(dir: &str) -> Vec<(String, Value)> {
    let mut names: Vec<String> = std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter_map(|name| name.strip_suffix(".explainer.json").map(str::to_string))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let text = read_file(dir, &format!(".explainer/{name}.explainer.json"));
            serde_json::from_str(&text).ok().map(|guide| (name, guide))
        })
        .collect()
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

/// A `demo` guide that `xpl draft repo` fills, unless the directory has one.
fn draft_demo(dir: &str) {
    if guides_of(dir).iter().any(|(name, _)| name == "demo") {
        return;
    }
    let patch = format!(
        "{}/demo.patch.json",
        make_temp_dir_named("xpl-bundle-patch-")
    );
    run_ts(dir, &["new", "demo"]);
    run_ts(dir, &["draft", "repo", "demo", "-o", &patch]);
    run_ts(dir, &["apply", "demo", &patch]);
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

fn fixture_corpus(name: &str) -> Corpus {
    let dir = indexed_copy_with_guides(name);
    if guides_of(&dir).is_empty() {
        draft_demo(&dir);
    }
    corpus(name, dir, name == "ts-jobrunner")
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
                {
                    "id": "t1",
                    "note": "### Scheduling\n\nScheduling is two files. Metrics counts completed work; the worker runs each job.",
                },
                { "id": "t2", "note": "### Failure handling\n\nThe queue retries failed jobs with backoff." },
            ],
        }],
    })
}

/// `ts-jobrunner` with a ready `demo` guide, and an empty `retry` guide to include.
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
    corpus(READY, dir, false)
}

const CHANGE: &str = "ts-jobrunner+change";

/// `ts-jobrunner` as a git repository with a base and a head commit, and a guide that records the change.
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

/// A real repository: `git archive <revision>` of a checkout, unpacked, committed once, indexed, and a `demo`
/// guide drafted.
fn repository_corpus(entry: &str) -> Corpus {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let name = repository_name(entry);
    let dir = make_temp_dir_named(&format!("xpl-bundle-{name}-"));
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
    git(&dir, &["commit", "-q", "-m", "import"]);
    index_dir(&dir);
    draft_demo(&dir);
    corpus(name, dir, false)
}

// ─── The command lines ──────────────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct Case {
    corpus: String,
    /// The repository (`--root`, and the working directory unless `in_out`).
    dir: String,
    /// What follows `xpl`; `{out}` stands for the output directory of the case.
    argv: Vec<String>,
    env: Vec<(&'static str, Option<String>)>,
    /// Run in the output directory, with `--root <dir>` added.
    in_out: bool,
}

struct Cases<'c> {
    list: Vec<Case>,
    corpus: &'c Corpus,
}

impl Cases<'_> {
    fn add_in(&mut self, dir: &str, argv: &[&str], env: &[(&'static str, Option<&str>)]) {
        self.list.push(Case {
            corpus: self.corpus.name.clone(),
            dir: dir.to_string(),
            argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
            env: env
                .iter()
                .map(|(name, value)| (*name, value.map(str::to_string)))
                .collect(),
            in_out: false,
        });
    }

    fn add(&mut self, argv: &[&str]) {
        let dir = self.corpus.dir.clone();
        self.add_in(&dir, argv, &[]);
    }
}

/// `bundle <guide> -o {out}/page.html <more>`.
fn bundle_argv<'a>(guide: &'a str, more: &[&'a str]) -> Vec<&'a str> {
    let mut argv = vec!["bundle", guide, "-o", "{out}/page.html"];
    argv.extend_from_slice(more);
    argv
}

fn tour_ids(guide: &Value) -> Vec<String> {
    guide
        .get("tours")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tour| tour.get("id").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn first_anchored_file(guide: &Value) -> Option<String> {
    xpl_core::collect_anchors(&xpl_core::Explainer(guide.as_object()?.clone()))
        .into_iter()
        .find_map(|site| xpl_core::util::str_field(site.anchor, "file").map(str::to_string))
}

/// A copy of the corpus that the caller breaks.
fn broken(corpus: &Corpus, edit: impl FnOnce(&str)) -> String {
    let copy = clone_dir(&corpus.dir);
    edit(&copy);
    copy
}

fn reindex(dir: &str) {
    for old in index_files(dir) {
        std::fs::remove_file(format!("{dir}/.explainer/{old}")).expect("the file goes");
    }
    index_dir(dir);
}

fn cases_of(corpus: &Corpus) -> Vec<Case> {
    let mut cases = Cases {
        list: Vec::new(),
        corpus,
    };
    let names: Vec<&str> = corpus
        .guides
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    for (name, guide) in &corpus.guides {
        let g = name.as_str();
        let others: Vec<&str> = names
            .iter()
            .copied()
            .filter(|other| *other != g)
            .take(8)
            .collect();
        let others = others.join(",");
        let tours = tour_ids(guide);
        let mut variants: Vec<Vec<&str>> = vec![
            vec![],
            vec!["--draft"],
            vec!["--draft", "--json"],
            vec!["--draft", "--files", "boundary", "--json"],
            vec!["--draft", "--files", "all"],
            vec!["--allow-drift", "--json"],
        ];
        if !others.is_empty() {
            variants.push(vec!["--draft", "--include-guides", &others]);
        }
        let path = format!(".explainer/{g}.explainer.json");
        let both = format!("{g},{others}");
        if corpus.long {
            variants.extend([
                vec!["--draft", "--files", "boundary", "--boundary-max", "1"],
                vec![
                    "--draft",
                    "--files",
                    "boundary",
                    "--boundary-max",
                    "0",
                    "--json",
                ],
                vec![
                    "--draft",
                    "--files",
                    "all",
                    "--embed-index",
                    "pruned",
                    "--json",
                ],
                vec!["--draft", "--embed-index", "full"],
                vec!["--draft", "--embed-index", "full", "--json"],
                vec!["--draft", "--mode", "present", "--json"],
                vec!["--draft", "--mode", "explore"],
                vec![
                    "--draft",
                    "--note",
                    "kept on purpose: the tour is short",
                    "--json",
                ],
                vec!["--draft", "--note", ""],
                vec!["--draft", "--require-review", "--json"],
                vec!["--require-review"],
                vec!["--allow-drift"],
                vec!["--json"],
                vec!["--tour", "nope", "--draft"],
            ]);
            if !others.is_empty() {
                variants.push(vec!["--include-guides", &others]);
                variants.push(vec!["--draft", "--include-guides", &both, "--json"]);
                variants.push(vec![
                    "--draft",
                    "--files",
                    "boundary",
                    "--embed-index",
                    "full",
                    "--include-guides",
                    &others,
                ]);
            }
        }
        for more in &variants {
            cases.add(&bundle_argv(g, more));
        }
        cases.add(&["bundle", &path, "-o", "{out}/page.html", "--draft"]);
        let typos: Vec<String> = tours
            .iter()
            .map(|id| {
                let bare = id.strip_prefix("tour:").unwrap_or(id);
                let keep = bare.chars().count().saturating_sub(1).max(1);
                bare.chars().take(keep).collect()
            })
            .collect();
        for (id, typo) in tours
            .iter()
            .zip(&typos)
            .take(if corpus.long { 3 } else { 1 })
        {
            let bare = id.strip_prefix("tour:").unwrap_or(id);
            cases.add(&bundle_argv(g, &["--draft", "--tour", id]));
            cases.add(&bundle_argv(g, &["--draft", "--tour", bare, "--json"]));
            cases.add(&bundle_argv(
                g,
                &["--draft", "--tour", id, "--mode", "explore"],
            ));
            cases.add(&bundle_argv(g, &["--draft", "--tour", typo]));
        }
    }
    if corpus.name == CHANGE {
        // the code before the change cannot be read: no git
        let no_git = broken(corpus, |copy| {
            std::fs::remove_dir_all(format!("{copy}/.git")).expect("git goes");
        });
        cases.add_in(&no_git, &bundle_argv("demo", &["--draft"]), &[]);
        cases.add_in(&no_git, &bundle_argv("demo", &["--draft", "--json"]), &[]);
    }
    let Some((first, guide)) = corpus.guides.first() else {
        return cases.list;
    };
    // the error paths: on ts-jobrunner, and with XPL_DIFF_FULL everywhere
    if corpus.name != "ts-jobrunner" && !full() {
        return cases.list;
    }
    let g = first.as_str();
    // usage errors, and the guide picked when none is named
    for more in [
        &["bundle", g][..],
        &["bundle", g, "-o", ""],
        &["bundle", g, "-o", "{out}/page.html", "--mode", "loud"],
        &["bundle", g, "-o", "{out}/page.html", "--files", "some"],
        &["bundle", g, "-o", "{out}/page.html", "--boundary-max", "3"],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--files",
            "boundary",
            "--boundary-max",
            "x",
        ],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--files",
            "boundary",
            "--boundary-max",
            "-1",
        ],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--embed-index",
            "half",
        ],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--include-guides",
            "a,b,c,d,e,f,g,h,i",
            "--draft",
        ],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--include-guides",
            "a,b,c,d,e,f,g,h,a,b",
            "--draft",
        ],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--include-guides",
            "nope",
            "--draft",
        ],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--include-guides",
            " , ,",
            "--draft",
        ],
        &["bundle", g, "extra", "-o", "{out}/page.html"],
        &["bundle", "nope", "-o", "{out}/page.html"],
        &["bundle", "-o", "{out}/page.html", "--draft"],
        &["bundle", g, "-o", "{out}/no/such/dir/page.html", "--draft"],
        &["bundle", g, "-o", "{out}", "--draft"],
    ] {
        cases.add(more);
    }
    let dir = corpus.dir.clone();
    cases.add_in(
        &dir,
        &bundle_argv(g, &["--draft"]),
        &[("XPL_VIEWER_HTML", Some("/no/such/viewer.html"))],
    );
    // relative to the working directory, not the root
    cases.list.push(Case {
        corpus: corpus.name.clone(),
        dir: dir.clone(),
        argv: ["bundle", g, "-o", "page.html", "--draft", "--json"]
            .map(str::to_string)
            .to_vec(),
        env: Vec::new(),
        in_out: true,
    });
    // no index
    let bare = broken(corpus, |copy| {
        for file in index_files(copy) {
            std::fs::remove_file(format!("{copy}/.explainer/{file}")).expect("the file goes");
        }
    });
    cases.add_in(&bare, &bundle_argv(g, &["--draft"]), &[]);
    cases.add_in(&bare, &bundle_argv(g, &["--draft", "--json"]), &[]);
    if let Some(file) = first_anchored_file(guide) {
        // a stale index: a source file changed since indexing
        let stale = broken(corpus, |copy| {
            let text = read_file(copy, &file);
            write_file(copy, &file, &format!("{text}\n// changed after indexing\n"));
        });
        for more in [
            &[][..],
            &["--json"],
            &["--allow-drift"],
            &["--allow-drift", "--json"],
            &["--draft"],
            &["--draft", "--json"],
        ] {
            cases.add_in(&stale, &bundle_argv(g, more), &[]);
        }
        cases.add_in(
            &stale,
            &bundle_argv(g, &["--allow-drift"]),
            &[("XPL_SKIP_STALE_CHECK", Some("1"))],
        );
        // drift: the anchored code changed, and the index was built again
        let drifted = broken(corpus, |copy| {
            let text = read_file(copy, &file);
            let changed: String = text
                .split('\n')
                .map(|line| format!("{line} "))
                .collect::<Vec<_>>()
                .join("\n");
            write_file(copy, &file, &changed);
            reindex(copy);
        });
        for more in [
            &[][..],
            &["--json"],
            &["--allow-drift"],
            &["--allow-drift", "--json"],
            &["--draft", "--json"],
        ] {
            cases.add_in(&drifted, &bundle_argv(g, more), &[]);
        }
        // missing: the anchored file is gone
        let missing = broken(corpus, |copy| {
            std::fs::remove_file(format!("{copy}/{file}")).expect("the file goes");
            reindex(copy);
        });
        cases.add_in(&missing, &bundle_argv(g, &[]), &[]);
        cases.add_in(&missing, &bundle_argv(g, &["--allow-drift"]), &[]);
    }
    // guides that are not JSON, or whose metadata is wrong, and malformed tours
    let bad = broken(corpus, |copy| {
        write_file(copy, ".explainer/broken.explainer.json", "not json");
        write_file(
            copy,
            ".explainer/wrong.explainer.json",
            r#"{"schema":"other","title":42}"#,
        );
        let with_tours = |tours: Value| {
            let mut copy = guide.clone();
            copy["tours"] = tours;
            copy.to_string()
        };
        write_file(
            copy,
            ".explainer/t-null.explainer.json",
            &with_tours(json!([null])),
        );
        write_file(
            copy,
            ".explainer/t-number.explainer.json",
            &with_tours(json!([{ "id": 5 }])),
        );
        write_file(
            copy,
            ".explainer/t-text.explainer.json",
            &with_tours(json!(["x"])),
        );
        write_file(
            copy,
            ".explainer/t-list.explainer.json",
            &with_tours(json!([{ "id": ["a", null, "b"] }, { "id": "tour:a" }, { "id": null }])),
        );
        write_file(
            copy,
            ".explainer/t-lists.explainer.json",
            &with_tours(json!([{ "id": ["a", null] }, { "id": "tour:intro" }, {}])),
        );
        write_file(
            copy,
            ".explainer/t-none.explainer.json",
            &with_tours(json!({})),
        );
    });
    for argv in [
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--draft",
            "--include-guides",
            "broken",
        ][..],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--draft",
            "--include-guides",
            "wrong",
        ],
        &[
            "bundle",
            g,
            "-o",
            "{out}/page.html",
            "--draft",
            "--include-guides",
            "wrong,broken",
            "--json",
        ],
        &["bundle", "broken", "-o", "{out}/page.html", "--draft"],
        &[
            "bundle",
            "wrong",
            "-o",
            "{out}/page.html",
            "--draft",
            "--json",
        ],
        &[
            "bundle",
            "t-null",
            "-o",
            "{out}/page.html",
            "--draft",
            "--tour",
            "intro",
        ],
        &[
            "bundle",
            "t-number",
            "-o",
            "{out}/page.html",
            "--draft",
            "--tour",
            "intro",
        ],
        &[
            "bundle",
            "t-text",
            "-o",
            "{out}/page.html",
            "--draft",
            "--tour",
            "intro",
        ],
        &[
            "bundle",
            "t-list",
            "-o",
            "{out}/page.html",
            "--draft",
            "--tour",
            "b",
        ],
        &[
            "bundle",
            "t-lists",
            "-o",
            "{out}/page.html",
            "--draft",
            "--tour",
            "intr",
        ],
        &[
            "bundle",
            "t-none",
            "-o",
            "{out}/page.html",
            "--draft",
            "--tour",
            "intro",
        ],
    ] {
        cases.add_in(&bad, argv, &[]);
    }
    if corpus.name == "ts-jobrunner" {
        // a page over 20 MB, and included guides over the library limit (the index is stale: --draft)
        let large = broken(corpus, |copy| {
            let text = read_file(copy, "src/metrics.ts");
            write_file(
                copy,
                "src/metrics.ts",
                &format!("{text}\n//{}", "x".repeat(21 * 1024 * 1024)),
            );
            run_ts(copy, &["new", "retry"]);
        });
        cases.add_in(&large, &bundle_argv(g, &["--draft", "--files", "all"]), &[]);
        cases.add_in(
            &large,
            &bundle_argv(g, &["--draft", "--files", "boundary"]),
            &[],
        );
        cases.add_in(
            &large,
            &bundle_argv(
                g,
                &[
                    "--draft",
                    "--files",
                    "all",
                    "--include-guides",
                    "retry",
                    "--json",
                ],
            ),
            &[],
        );
    }
    cases.list
}

// ─── The comparison ─────────────────────────────────────────────────────────────────────────────

struct Answer {
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
    /// The output directory after the run: path to bytes.
    files: BTreeMap<String, Vec<u8>>,
}

fn read_tree(dir: &str, prefix: &str, into: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = format!("{dir}/{name}");
        let rel = format!("{prefix}{name}");
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if name != ".git" {
                read_tree(&path, &format!("{rel}/"), into);
            }
        } else {
            into.insert(rel, std::fs::read(&path).unwrap_or_default());
        }
    }
}

fn run(mut command: Command, case: &Case, out: &str) -> Answer {
    std::fs::create_dir_all(out).expect("the output directory");
    let mut argv: Vec<String> = case
        .argv
        .iter()
        .map(|arg| arg.replace("{out}", out))
        .collect();
    if case.in_out {
        argv.extend(["--root".to_string(), case.dir.clone()]);
    }
    command
        .args(&argv)
        .current_dir(if case.in_out { out } else { &case.dir })
        .env_remove("XPL_DEBUG")
        .env_remove("XPL_SKIP_STALE_CHECK")
        .env("XPL_VIEWER_HTML", viewer_html())
        .stdin(Stdio::null());
    for (name, value) in &case.env {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    let output = command.output().expect("the command runs");
    let mut files = BTreeMap::new();
    read_tree(out, "", &mut files);
    let _ = std::fs::remove_dir_all(out);
    Answer {
        code: output.status.code(),
        out: output.stdout,
        err: output.stderr,
        files,
    }
}

/// The page the bundles go into: the real viewer when it was built, else the stub of the tests.
fn viewer_html() -> String {
    static PAGE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        for built in [
            format!(
                "{}/../../../packages/viewer/dist/index.html",
                env!("CARGO_MANIFEST_DIR")
            ),
            "/home/user/xpl/packages/viewer/dist/index.html".to_string(),
        ] {
            if std::path::Path::new(&built).is_file() {
                return built;
            }
        }
        let dir = make_temp_dir_named("xpl-bundle-viewer-");
        write_file(&dir, "viewer.html", STUB_VIEWER_HTML)
    });
    PAGE.clone()
}

fn first_difference(name: &str, rust: &[u8], node: &[u8]) -> String {
    let (rust, node) = (String::from_utf8_lossy(rust), String::from_utf8_lossy(node));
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
        at(&rust),
        at(&node)
    )
}

fn file_difference(path: &str, rust: Option<&Vec<u8>>, node: Option<&Vec<u8>>) -> String {
    match (rust, node) {
        (Some(rust), Some(node)) => {
            let at = rust
                .iter()
                .zip(node.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(rust.len().min(node.len()));
            let around = |bytes: &[u8]| {
                String::from_utf8_lossy(&bytes[at.saturating_sub(100)..(at + 100).min(bytes.len())])
                    .into_owned()
            };
            format!(
                "  {path}: differs at byte {at} of {} (rust) and {} (node):\n    rust: {}\n    node: {}",
                rust.len(),
                node.len(),
                around(rust),
                around(node)
            )
        }
        (Some(_), None) => format!("  {path}: only rust wrote it"),
        (None, _) => format!("  {path}: only node wrote it"),
    }
}

fn compare_case(script: &str, case: &Case, out: &str) -> Option<String> {
    let mut node = Command::new("node");
    node.arg(script);
    let node = run(node, case, out);
    let rust = run(Command::new(env!("CARGO_BIN_EXE_xpl")), case, out);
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
    for path in rust.files.keys().chain(node.files.keys()) {
        let (r, n) = (rust.files.get(path), node.files.get(path));
        if r != n
            && !parts
                .iter()
                .any(|part| part.starts_with(&format!("  {path}:")))
        {
            parts.push(file_difference(path, r, n));
        }
    }
    (!parts.is_empty()).then(|| {
        format!(
            "[{}] xpl {}   (in {})\n{}",
            case.corpus,
            case.argv.join(" "),
            case.dir,
            parts.join("\n")
        )
    })
}

// ─── The test ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn bundle_answers_and_writes_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!("differential test of bundle skipped: {why}"));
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
    let cases: Vec<Case> = corpora.iter().flat_map(cases_of).collect();
    // every directory a case runs in, and its files before the runs
    let mut roots: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    for case in &cases {
        roots.entry(case.dir.clone()).or_insert_with(|| {
            let mut files = BTreeMap::new();
            read_tree(&case.dir, "", &mut files);
            files
        });
    }
    let out_dir = make_temp_dir_named("xpl-bundle-out-");

    let next = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    // corpus -> (command lines, equal)
    let counts: Mutex<BTreeMap<String, [usize; 2]>> = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| loop {
                let n = next.fetch_add(1, Ordering::Relaxed);
                let Some(case) = cases.get(n) else { break };
                let found = compare_case(&script, case, &format!("{out_dir}/{n}"));
                let mut counts = counts.lock().expect("the counts");
                let row = counts.entry(case.corpus.clone()).or_default();
                row[0] += 1;
                if found.is_none() {
                    row[1] += 1;
                }
                differences.lock().expect("the list").extend(found);
            });
        }
    });
    let mut differences = differences.into_inner().expect("the list");
    for (dir, before) in &roots {
        let mut after = BTreeMap::new();
        read_tree(dir, "", &mut after);
        if &after != before {
            let changed: Vec<&String> = after
                .keys()
                .chain(before.keys())
                .filter(|path| after.get(*path) != before.get(*path))
                .collect();
            differences.push(format!("the runs changed {dir}: {changed:?}"));
        }
    }

    let counts = counts.into_inner().expect("the counts");
    differences.sort();
    say(&format!(
        "differential test of bundle, with {script}: command lines compared (equal)"
    ));
    let mut total = [0; 2];
    for corpus in &corpora {
        let row = counts.get(&corpus.name).copied().unwrap_or_default();
        total[0] += row[0];
        total[1] += row[1];
        say(&format!("  {:<22}  {} ({})", corpus.name, row[0], row[1]));
    }
    say(&format!("  all: {} ({} equal)", total[0], total[1]));
    let shown: Vec<&str> = differences.iter().take(40).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{} comparisons differ; the first {}:\n{}",
        differences.len(),
        shown.len(),
        shown.join("\n")
    );
}
