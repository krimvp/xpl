//! The differential test of `xpl draft`: the Rust binary and the TypeScript CLI run the same command lines in the
//! same directories, and stdout, stderr, the exit code and the file `-o` writes must be equal, byte for byte.
//!
//! The directories: every fixture with a new empty guide (`xpl new demo`), the three fixtures that commit a guide
//! with it, `ts-jobrunner` as a git repository with a recorded change (and one with a change of the worktree), a
//! guide whose map was drafted and applied before files moved, and the made-up repositories of
//! `tests/golden/draft-repos.sh`. Each is indexed by the TypeScript CLI (`index --precise off`); the commands that
//! build the starting states (`new`, `change`, `apply`) are not ported yet and run there too.
//!
//! `XPL_DIFF_REPOS` adds real repositories, which takes minutes: a comma-separated list of git checkouts, each
//! `<path>` or `<path>@<revision>`. The test reads the revision (default `HEAD`) with `git archive` into a new git
//! repository of one commit, so the checkout is not touched. `XPL_DIFF_ONLY` keeps the directories it names.
//!
//! What to run comes from each index: draft forms with every option, path entries (functions and methods, the
//! most called first, and two entries at once), class entries, states entries, data scopes (folders, files,
//! types), and the error paths (usage errors, unknown entries, an entry of the wrong kind, an `-o` that cannot be
//! written, a stale index, a broken guide).
//!
//! One known difference is left out, see the report of the port: a guide whose `change` is not a change record.
//!
//! Without the TypeScript CLI (see `common::typescript_cli`) the test says so and passes.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use common::{
    clone_dir, copy_fixture, edit_file, fixtures_dir, full_index, git, index_dir,
    indexed_copy_with_guides, make_temp_dir, make_temp_dir_named, read_file, repo_root,
    typescript_cli, write_file, xpl_ts, xpl_ts_with,
};
use serde_json::{json, Value};
use xpl_cli::draft::DraftInput;
use xpl_cli::git::resolve_commit;
use xpl_cli::live_draft::draft_live_structure;
use xpl_core::{Explainer, IndexModel, IndexedSymbol, SymbolIndex, TextCache};

fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

// ─── The directories ────────────────────────────────────────────────────────────────────────────

struct Corpus {
    name: String,
    dir: String,
    index: SymbolIndex,
    /// The guides in `.explainer/`.
    guides: Vec<String>,
    /// Real repositories are big: fewer command lines.
    big: bool,
}

fn corpus(name: &str, dir: String, big: bool) -> Corpus {
    let index = full_index(&dir);
    let mut guides: Vec<String> = std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter_map(|name| name.strip_suffix(".explainer.json").map(str::to_string))
        .collect();
    guides.sort();
    Corpus {
        name: name.to_string(),
        dir,
        index,
        guides,
        big,
    }
}

fn run_ts(dir: &str, argv: &[&str]) {
    let result = xpl_ts(dir, argv);
    assert_eq!(result.code, 0, "xpl {argv:?}: {}", result.err);
}

fn commit_all(dir: &str, message: &str) {
    git(dir, &["add", "-A"]);
    git(
        dir,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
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

/// A fixture with a new empty guide.
fn blank_corpus(fixture: &str) -> Corpus {
    let dir = copy_fixture(fixture);
    index_dir(&dir);
    run_ts(&dir, &["new", "demo"]);
    corpus(&format!("{fixture}+new"), dir, false)
}

/// `ts-jobrunner` as a git repository with a base and a head commit (an edit, a rename, a deletion, an addition),
/// and a guide that records the change between them; with `worktree`, the head is not committed.
fn change_corpus(worktree: bool) -> Corpus {
    let dir = copy_fixture("ts-jobrunner");
    git(&dir, &["init", "-q", "-b", "main"]);
    commit_all(&dir, "base");
    let queue = read_file(&dir, "src/queue.ts");
    let mut lines: Vec<String> = queue.split('\n').map(str::to_string).collect();
    lines.insert(10, "// a line the head adds".to_string());
    lines.remove(40);
    lines[60].push_str(" // a line the head rewrites");
    write_file(&dir, "src/queue.ts", &lines.join("\n"));
    std::fs::rename(format!("{dir}/src/bus.ts"), format!("{dir}/src/events.ts")).expect("a rename");
    std::fs::remove_file(format!("{dir}/src/metrics.ts")).expect("the file goes");
    write_file(
        &dir,
        "src/extra.ts",
        "export function extra() {\n  return 1;\n}\n",
    );
    if worktree {
        index_dir(&dir);
        run_ts(&dir, &["new", "demo"]);
        run_ts(&dir, &["change", "demo", "HEAD", "--worktree"]);
        return corpus("ts-jobrunner+worktree", dir, false);
    }
    commit_all(&dir, "head");
    index_dir(&dir);
    run_ts(&dir, &["new", "demo"]);
    run_ts(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    // a second guide whose change ends at a commit the index is not of
    run_ts(&dir, &["new", "old"]);
    run_ts(&dir, &["change", "old", "HEAD~1..HEAD"]);
    edit_file(&dir, ".explainer/old.explainer.json", |text| {
        let mut guide: Value = serde_json::from_str(text).expect("a guide");
        guide["change"]["head"] = Value::from("0123456789abcdef0123456789abcdef01234567");
        serde_json::to_string_pretty(&guide).expect("JSON")
    });
    corpus("ts-jobrunner+change", dir, false)
}

/// A guide whose map was drafted and applied at one commit, then files moved and the code was indexed again: the
/// map finds the moved files by their text at the commit their boxes were written at.
fn moved_corpus() -> Corpus {
    let dir = copy_fixture("ts-jobrunner");
    git(&dir, &["init", "-q", "-b", "main"]);
    commit_all(&dir, "base");
    index_dir(&dir);
    run_ts(&dir, &["new", "demo"]);
    let out = format!("{}/map.json", make_temp_dir());
    run_ts(&dir, &["draft", "map", "demo", "-o", &out]);
    let patch = std::fs::read_to_string(&out).expect("the patch");
    let applied = xpl_ts_with(&dir, &["apply", "demo", "-"], Some(&patch));
    assert_eq!(applied.code, 0, "xpl apply: {}", applied.err);
    commit_all(&dir, "the map");
    std::fs::create_dir_all(format!("{dir}/src/core")).expect("a folder");
    std::fs::rename(
        format!("{dir}/src/queue.ts"),
        format!("{dir}/src/core/queue.ts"),
    )
    .expect("a move");
    std::fs::rename(
        format!("{dir}/src/bus.ts"),
        format!("{dir}/src/core/events.ts"),
    )
    .expect("a move");
    std::fs::remove_file(format!("{dir}/src/metrics.ts")).expect("the file goes");
    commit_all(&dir, "moved");
    index_dir(&dir);
    run_ts(&dir, &["resolve", "demo", "--write"]);
    corpus("ts-jobrunner+moved", dir, false)
}

/// The made-up repositories of `draft-repos.sh`, each a git repository of one commit with a new guide.
fn made_corpora() -> Vec<Corpus> {
    let root = make_temp_dir_named("xpl-draft-made-");
    let script = format!(
        "{}/rust/crates/xpl-cli/tests/golden/draft-repos.sh",
        repo_root()
    );
    let status = Command::new("bash")
        .args([&script, &root])
        .status()
        .expect("bash runs");
    assert!(status.success(), "draft-repos.sh failed");
    let mut names: Vec<String> = std::fs::read_dir(&root)
        .expect("the repositories")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let dir = format!("{root}/{name}");
            git(&dir, &["init", "-q", "-b", "main"]);
            commit_all(&dir, "made");
            index_dir(&dir);
            run_ts(&dir, &["new", "demo"]);
            corpus(&format!("made-{name}"), dir, false)
        })
        .collect()
}

fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// A real repository: `git archive <revision>` of a checkout, committed in a new repository and indexed.
fn repository_corpus(entry: &str) -> Corpus {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let name = repository_name(entry);
    let dir = make_temp_dir_named(&format!("xpl-diff-draft-{name}-"));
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
    // the guides a repository commits are kept; the index it commits is not the one to read
    for entry in std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.starts_with("index-") || file == "cache" {
            let _ = std::fs::remove_file(entry.path());
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    commit_all(&dir, "copy");
    index_dir(&dir);
    run_ts(&dir, &["new", "demo"]);
    corpus(name, dir, true)
}

// ─── The command lines ──────────────────────────────────────────────────────────────────────────

struct Case {
    corpus: String,
    column: &'static str,
    cwd: String,
    /// `{out}` stands for a file outside the directory, the same for both binaries.
    argv: Vec<String>,
}

struct Cases<'a> {
    corpus: &'a Corpus,
    list: Vec<Case>,
}

impl Cases<'_> {
    fn add(&mut self, column: &'static str, argv: &[&str]) {
        let cwd = self.corpus.dir.clone();
        self.add_in(column, &cwd, argv);
    }

    fn add_in(&mut self, column: &'static str, cwd: &str, argv: &[&str]) {
        self.list.push(Case {
            corpus: self.corpus.name.clone(),
            column,
            cwd: cwd.to_string(),
            argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
        });
    }
}

fn spread<T: Clone>(list: &[T], count: usize) -> Vec<T> {
    if list.len() <= count {
        return list.to_vec();
    }
    (0..count)
        .map(|i| list[i * list.len() / count].clone())
        .collect()
}

fn of_kinds<'a>(index: &'a SymbolIndex, kinds: &[&str]) -> Vec<&'a IndexedSymbol> {
    index
        .symbols
        .iter()
        .filter(|symbol| kinds.contains(&symbol.kind.as_str()))
        .collect()
}

/// Functions and methods, the most called first, then the rest spread.
fn path_entries(index: &SymbolIndex, count: usize) -> Vec<String> {
    let mut into: BTreeMap<&str, usize> = BTreeMap::new();
    for reference in &index.refs {
        *into.entry(reference.from.as_str()).or_default() += 1;
    }
    let mut callable = of_kinds(index, &["function", "method"]);
    callable.sort_by(|a, b| {
        into.get(b.id.as_str())
            .unwrap_or(&0)
            .cmp(into.get(a.id.as_str()).unwrap_or(&0))
            .then(a.id.cmp(&b.id))
    });
    let mut out: Vec<String> = callable
        .iter()
        .take(count / 2)
        .map(|s| s.id.clone())
        .collect();
    let rest: Vec<String> = callable
        .iter()
        .skip(count / 2)
        .map(|s| s.id.clone())
        .collect();
    out.extend(spread(&rest, count - out.len()));
    out
}

fn directories(index: &SymbolIndex) -> Vec<String> {
    let mut dirs = BTreeSet::new();
    for file in &index.files {
        let mut path = file.path.as_str();
        while let Some(at) = path.rfind('/') {
            path = &path[..at];
            dirs.insert(path.to_string());
        }
    }
    dirs.into_iter().collect()
}

const OUT: &str = "{out}";

fn guide_cases(cases: &mut Cases, guide: Option<&str>) {
    let named = |argv: &[&str]| -> Vec<String> {
        let mut out: Vec<String> = vec!["draft".into(), argv[0].into()];
        out.extend(guide.map(str::to_string));
        out.extend(argv[1..].iter().map(|a| a.to_string()));
        out
    };
    let add = |cases: &mut Cases, column: &'static str, argv: &[&str]| {
        let argv = named(argv);
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        cases.add(column, &argv);
    };
    let big = cases.corpus.big;
    for kind in ["repo", "map", "change", "data"] {
        add(cases, kind, &[kind]);
        add(cases, kind, &[kind, "--json"]);
        add(cases, kind, &[kind, "-o", OUT]);
        if !big {
            add(cases, kind, &[kind, "--json", "--out", OUT]);
            add(
                cases,
                kind,
                &[
                    kind,
                    "--audience",
                    " new joiners ",
                    "--question",
                    "How does a job run?",
                ],
            );
            add(
                cases,
                kind,
                &[kind, "--question", "Who \"retries\" a job?\n"],
            );
            add(cases, kind, &[kind, "--audience", "ops", "--json"]);
        }
    }
    let index = &cases.corpus.index;
    let paths = path_entries(index, if big { 6 } else { 10 });
    let classes: Vec<String> = spread(
        &of_kinds(index, &["class", "interface"]),
        if big { 4 } else { 8 },
    )
    .iter()
    .map(|s| s.id.clone())
    .collect();
    let states: Vec<String> = spread(
        &of_kinds(index, &["enum", "type", "class"]),
        if big { 4 } else { 10 },
    )
    .iter()
    .map(|s| s.id.clone())
    .collect();
    let files: Vec<String> = spread(
        &index
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        if big { 3 } else { 5 },
    );
    let dirs = spread(&directories(index), if big { 3 } else { 5 });
    for (i, entry) in paths.iter().enumerate() {
        add(cases, "path", &["path", entry]);
        if i < 2 {
            add(cases, "path", &["path", entry, "--json"]);
            add(
                cases,
                "path",
                &["path", entry, "-o", OUT, "--question", "What runs?"],
            );
        }
    }
    if paths.len() >= 2 {
        add(cases, "path", &["path", &paths[0], &paths[1]]);
        add(
            cases,
            "path",
            &["path", &paths[1], &paths[0], &paths[paths.len() - 1]],
        );
    }
    for (i, entry) in classes.iter().enumerate() {
        add(cases, "class", &["class", entry]);
        if i == 0 {
            add(cases, "class", &["class", entry, "--json"]);
        }
    }
    for (i, entry) in states.iter().enumerate() {
        add(cases, "states", &["states", entry]);
        if i == 0 {
            add(cases, "states", &["states", entry, "--json", "-o", OUT]);
        }
    }
    for dir in &dirs {
        add(cases, "data", &["data", &format!("dir:{dir}")]);
    }
    for file in &files {
        add(cases, "data", &["data", &format!("file:{file}")]);
        // a file given as an entry where a symbol must be
        add(cases, "errors", &["path", &format!("file:{file}")]);
        add(cases, "errors", &["class", &format!("file:{file}")]);
        add(cases, "errors", &["states", file]);
    }
    for entry in classes.iter().take(3) {
        add(cases, "data", &["data", entry]);
    }
    if let Some(function) = of_kinds(index, &["function", "method"]).first() {
        add(cases, "errors", &["class", &function.id]);
        add(cases, "errors", &["states", &function.id]);
        add(cases, "data", &["data", &function.id]);
        // an unknown method of a known class or file
        let unknown = format!(
            "{}#NoSuch.method",
            function.id.split('#').next().unwrap_or_default()
        );
        add(cases, "errors", &["path", &unknown]);
    }
}

fn error_cases(cases: &mut Cases) {
    let guide = cases.corpus.guides.first().cloned().unwrap_or_default();
    let g = guide.as_str();
    for argv in [
        &["draft"][..],
        &["draft", "tour"],
        &["draft", "path"],
        &["draft", "path", g],
        &["draft", "class"],
        &["draft", "class", g, "sym:a.ts#A", "sym:b.ts#B"],
        &["draft", "states", g],
        &["draft", "data", "dir:src", "dir:lib"],
        &["draft", "repo", "sym:src/x.ts#y"],
        &["draft", "map", g, "dir:src"],
        &["draft", "repo", "nosuch"],
        &["draft", "repo", g, "--audience", " "],
        &["draft", "repo", g, "--question", ""],
        &["draft", "path", "sym:nosuch.ts#run"],
        &["draft", "path", "dir:src"],
        &["draft", "path", "repo"],
        &["draft", "class", "sym:nosuch.ts#Queue"],
        &["draft", "states", "sym:nosuch.go#State"],
        &["draft", "data", "dir:nosuch"],
        &["draft", "data", "sym:src/nosuch.ts#Job"],
        &["draft", "repo", g, "-o", "/nonexistent-dir/x/patch.json"],
        &[
            "draft",
            "repo",
            g,
            "--json",
            "-o",
            "/nonexistent-dir/x/patch.json",
        ],
        &["draft", "repo", g, "--nosuch"],
        &["draft", "--help"],
        &["draft", "path", "--help"],
    ] {
        cases.add("errors", argv);
    }
}

/// Copies of a directory that the test breaks: a guide whose lists hold junk, a file edited after the index.
fn broken_cases(cases: &mut Cases) {
    let corpus = cases.corpus;
    let Some(guide) = corpus.guides.first() else {
        return;
    };
    let file = format!(".explainer/{guide}.explainer.json");
    let original: Value = serde_json::from_str(&read_file(&corpus.dir, &file)).expect("a guide");
    let mut breaks: Vec<(&str, Value)> = Vec::new();
    let mut nulls = original.clone();
    nulls["nodes"] = Value::from(vec![Value::Null]);
    breaks.push(("a null node", nulls));
    let mut view = original.clone();
    view["views"] = serde_json::json!([{ "id": "view:x", "type": "graph" }]);
    breaks.push(("a graph view without include", view));
    let mut ids = original.clone();
    ids["nodes"] = serde_json::json!([{ "id": 7 }]);
    breaks.push(("a node id that is no text", ids));
    let mut moved = original.clone();
    moved["nodes"] = serde_json::json!([{ "id": 7, "provenance": { "commit": "abcdef1" } }]);
    breaks.push(("a node with a commit and an id that is no text", moved));
    let mut no_id = original.clone();
    no_id["nodes"] = serde_json::json!([{ "provenance": { "commit": "abcdef1" } }]);
    breaks.push(("a node with a commit and no id", no_id));
    for (_, guide_value) in breaks {
        let copy = clone_dir(&corpus.dir);
        write_file(
            &copy,
            &file,
            &serde_json::to_string_pretty(&guide_value).expect("JSON"),
        );
        for kind in ["repo", "map", "data"] {
            cases.add_in("errors", &copy, &["draft", kind, guide]);
        }
        if let Some(entry) = path_entries(&corpus.index, 1).first() {
            cases.add_in("errors", &copy, &["draft", "path", guide, entry]);
        }
    }
    // the code changed after `xpl index`
    if let Some(first) = corpus.index.files.iter().find(|f| {
        (f.path.ends_with(".ts") || f.path.ends_with(".py") || f.path.ends_with(".go"))
            && std::path::Path::new(&format!("{}/{}", corpus.dir, f.path)).is_file()
    }) {
        let copy = clone_dir(&corpus.dir);
        edit_file(&copy, &first.path, |text| format!("\n\n{text}"));
        for kind in ["repo", "map"] {
            cases.add_in("errors", &copy, &["draft", kind, guide]);
        }
        if let Some(entry) = path_entries(&corpus.index, 1).first() {
            cases.add_in("errors", &copy, &["draft", "path", guide, entry]);
        }
    }
}

fn cases_of(corpus: &Corpus) -> Vec<Case> {
    let mut cases = Cases {
        corpus,
        list: Vec::new(),
    };
    match corpus.guides.as_slice() {
        // the only guide: draft without naming it, and once by name
        [only] => {
            guide_cases(&mut cases, None);
            if !corpus.big {
                cases.add("repo", &["draft", "repo", only]);
                cases.add("map", &["draft", "map", only, "--json"]);
            }
        }
        guides => {
            for guide in guides {
                guide_cases(&mut cases, Some(guide));
            }
            cases.add("errors", &["draft", "repo"]);
        }
    }
    error_cases(&mut cases);
    if !corpus.big {
        broken_cases(&mut cases);
    }
    cases.list
}

// ─── The comparison ─────────────────────────────────────────────────────────────────────────────

struct Answer {
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
    file: Option<Vec<u8>>,
}

fn answer(mut command: Command, case: &Case, out: &str) -> Answer {
    let argv: Vec<String> = case.argv.iter().map(|a| a.replace(OUT, out)).collect();
    let output = command
        .args(&argv)
        .current_dir(&case.cwd)
        .env_remove("XPL_DEBUG")
        .env_remove("XPL_SKIP_STALE_CHECK")
        .stdin(Stdio::null())
        .output()
        .expect("the command runs");
    let file = std::fs::read(out).ok();
    let _ = std::fs::remove_file(out);
    Answer {
        code: output.status.code(),
        out: output.stdout,
        err: output.stderr,
        file,
    }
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

type Counts = BTreeMap<(String, &'static str), (usize, usize)>;

const COLUMNS: [&str; 9] = [
    "repo", "map", "change", "path", "class", "states", "data", "errors", "live",
];

// ─── draft_live_structure ───────────────────────────────────────────────────────────────────────

/// `tsx` of the checkout the TypeScript CLI was built in, and that checkout.
fn live_runner(script: &str) -> Result<(String, String), String> {
    let repo = std::path::Path::new(script)
        .ancestors()
        .nth(4)
        .ok_or("no checkout around the TypeScript CLI")?
        .to_string_lossy()
        .into_owned();
    let tsx = format!("{repo}/node_modules/.bin/tsx");
    if !std::path::Path::new(&tsx).is_file() {
        return Err(format!("no {tsx}: run `npm install` in {repo}"));
    }
    Ok((tsx, repo))
}

/// The two cycles `live-draft.mts` prints, made by the Rust port: `{ first, second }`.
fn live_rust(dir: &str, explainer: Explainer, index: SymbolIndex) -> String {
    let model = IndexModel::new(index);
    let root = dir.to_string();
    let texts = TextCache::new(move |file| {
        std::fs::read(format!("{root}/{file}"))
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    });
    let mut commits: indexmap::IndexMap<String, String> = indexmap::IndexMap::new();
    let short = regex::Regex::new("^[0-9a-f]{7,39}$").expect("a pattern");
    for node in explainer.nodes() {
        let Some(commit) = node["provenance"]["commit"].as_str() else {
            continue;
        };
        if commits.contains_key(commit) || !short.is_match(commit) {
            continue;
        }
        let id = node["id"].as_str().unwrap_or_default();
        if !id.starts_with("file:") || model.has_file(&id[5..]) {
            continue;
        }
        if let Some(full) = resolve_commit(dir, commit) {
            commits.insert(commit.to_string(), full);
        }
    }
    let cycle = |guide: &Explainer| -> (Value, Option<Explainer>) {
        let input = DraftInput {
            explainer: guide,
            model: &model,
            texts: &texts,
            commits: Some(&commits),
        };
        match draft_live_structure(&input) {
            Ok((next, issues)) => (json!({ "explainer": next, "issues": issues }), Some(next)),
            Err(error) => (json!({ "error": error.message }), None),
        }
    };
    let (first, next) = cycle(&explainer);
    let second = next.map_or(Value::Null, |next| cycle(&next).0);
    serde_json::to_string(&json!({ "first": first, "second": second })).expect("JSON")
}

/// Compares the live draft of one guide; `None` when the guide names no index that is here.
fn compare_live(tsx: &str, repo: &str, corpus: &Corpus, guide: &str) -> Option<Result<(), String>> {
    let text = read_file(&corpus.dir, &format!(".explainer/{guide}.explainer.json"));
    let explainer: Explainer = serde_json::from_str(&text).ok()?;
    let index_path = explainer.0.get("index")?.get("path")?.as_str()?.to_string();
    let index: SymbolIndex = serde_json::from_str(
        &std::fs::read_to_string(format!("{}/{index_path}", corpus.dir)).ok()?,
    )
    .ok()?;
    let mts = format!(
        "{}/rust/crates/xpl-cli/tests/golden/live-draft.mts",
        repo_root()
    );
    let output = Command::new(tsx)
        .args([&mts, &corpus.dir, guide])
        .current_dir(repo)
        .env("XPL_REPO", repo)
        .stdin(Stdio::null())
        .output()
        .expect("tsx runs");
    let node = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        return Some(Err(format!(
            "  live-draft.mts failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let rust = live_rust(&corpus.dir, explainer, index);
    if rust == node {
        return Some(Ok(()));
    }
    let at = rust
        .bytes()
        .zip(node.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(rust.len().min(node.len()));
    let around = |text: &str| {
        let bytes = text.as_bytes();
        String::from_utf8_lossy(&bytes[at.saturating_sub(120)..(at + 120).min(bytes.len())])
            .into_owned()
    };
    Some(Err(format!(
        "  at byte {at}:\n    rust: {}\n    node: {}",
        around(&rust),
        around(&node)
    )))
}

#[test]
fn draft_answers_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!("differential test of xpl draft skipped: {why}"));
            return;
        }
    };
    let only = std::env::var("XPL_DIFF_ONLY").ok();
    let wanted = |name: &str| {
        only.as_deref()
            .is_none_or(|only| only.split(',').any(|part| part == name))
    };
    let mut corpora: Vec<Corpus> = Vec::new();
    for fixture in fixtures() {
        if wanted(&format!("{fixture}+new")) {
            corpora.push(blank_corpus(&fixture));
        }
        let with_guides = std::path::Path::new(&format!("{}/{fixture}/.explainer", fixtures_dir()))
            .read_dir()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".explainer.json"));
        if with_guides && wanted(&fixture) {
            corpora.push(corpus(&fixture, indexed_copy_with_guides(&fixture), false));
        }
    }
    if wanted("ts-jobrunner+change") {
        corpora.push(change_corpus(false));
    }
    if wanted("ts-jobrunner+worktree") {
        corpora.push(change_corpus(true));
    }
    if wanted("ts-jobrunner+moved") {
        corpora.push(moved_corpus());
    }
    if only.as_deref().is_none_or(|o| o.contains("made-")) {
        corpora.extend(made_corpora().into_iter().filter(|c| wanted(&c.name)));
    }
    if let Ok(list) = std::env::var("XPL_DIFF_REPOS") {
        for entry in list.split(',').filter(|entry| !entry.is_empty()) {
            if wanted(repository_name(entry)) {
                corpora.push(repository_corpus(entry));
            }
        }
    }
    let cases: Vec<Case> = corpora.iter().flat_map(cases_of).collect();
    let outs = make_temp_dir_named("xpl-draft-out-");

    let next = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    let counts: Mutex<Counts> = Mutex::new(BTreeMap::new());
    // how many drafted (exit 0 on both sides): the comparison means little if most fail alike
    let drafted = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some((n, case)) = {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    cases.get(n).map(|case| (n, case))
                } {
                    let out = format!("{outs}/patch-{n}.json");
                    let rust = answer(Command::new(env!("CARGO_BIN_EXE_xpl")), case, &out);
                    let mut node = Command::new("node");
                    node.arg(&script);
                    let node = answer(node, case, &out);
                    if rust.code == Some(0) && node.code == Some(0) {
                        drafted.fetch_add(1, Ordering::Relaxed);
                    }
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
                    match (&rust.file, &node.file) {
                        (Some(a), Some(b)) if a != b => {
                            parts.push(first_difference("-o file", a, b));
                        }
                        (Some(_), None) | (None, Some(_)) => parts.push(format!(
                            "  -o file: rust {}, node {}",
                            rust.file.is_some(),
                            node.file.is_some()
                        )),
                        _ => {}
                    }
                    let mut counts = counts.lock().expect("the counts");
                    let count = counts
                        .entry((case.corpus.clone(), case.column))
                        .or_default();
                    count.0 += 1;
                    if parts.is_empty() {
                        count.1 += 1;
                    } else {
                        let found = format!(
                            "[{}] xpl {}   (in {})\n{}",
                            case.corpus,
                            case.argv.join(" "),
                            case.cwd,
                            parts.join("\n")
                        );
                        differences.lock().expect("the list").push(found);
                    }
                }
            });
        }
    });

    // what `xpl live` drafts on each cycle (`draft_live_structure`), against `live-draft.mts`
    match live_runner(&script) {
        Ok((tsx, repo)) => {
            for corpus in &corpora {
                for guide in &corpus.guides {
                    let Some(found) = compare_live(&tsx, &repo, corpus, guide) else {
                        continue;
                    };
                    let mut counts = counts.lock().expect("the counts");
                    let count = counts.entry((corpus.name.clone(), "live")).or_default();
                    count.0 += 1;
                    match found {
                        Ok(()) => count.1 += 1,
                        Err(part) => differences.lock().expect("the list").push(format!(
                            "[{}] draft_live_structure of {guide}   (in {})\n{part}",
                            corpus.name, corpus.dir
                        )),
                    }
                }
            }
        }
        Err(why) => say(&format!("draft_live_structure not compared: {why}")),
    }

    let counts = counts.into_inner().expect("the counts");
    let mut differences = differences.into_inner().expect("the list");
    differences.sort();
    say(&format!(
        "differential test of xpl draft, with {script}: command lines compared (equal)"
    ));
    let mut total = (0, 0);
    for corpus in &corpora {
        let mut row = format!("  {:<24}", corpus.name);
        for column in COLUMNS {
            let (compared, equal) = counts
                .get(&(corpus.name.clone(), column))
                .copied()
                .unwrap_or_default();
            total = (total.0 + compared, total.1 + equal);
            row.push_str(&format!("  {column} {compared} ({equal})"));
        }
        say(&row);
    }
    say(&format!(
        "  all: {} compared, {} equal, {} differ; {} drafted (exit 0)",
        total.0,
        total.1,
        differences.len(),
        drafted.load(Ordering::Relaxed)
    ));
    let shown: Vec<&str> = differences.iter().take(60).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{} command lines differ; the first {}:\n{}",
        differences.len(),
        shown.len(),
        shown.join("\n")
    );
}
