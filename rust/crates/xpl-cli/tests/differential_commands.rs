//! The differential test of `outline`, `show`, `refs` and `search`: the Rust binary and the TypeScript CLI
//! run the same command lines in the same directories, and stdout, stderr and the exit code must be equal,
//! byte for byte.
//!
//! The directories are copies of the fixtures, indexed once by the TypeScript CLI (`index --precise off`).
//! The three fixtures that commit a guide keep it. One more copy of `ts-jobrunner` is a git repository with
//! two commits and a guide that records the change between them, for `show --at base`.
//!
//! `XPL_DIFF_REPOS` adds real repositories, which takes minutes: a comma-separated list of git checkouts, each
//! `<path>` or `<path>@<revision>`. The test reads the revision (default `HEAD`) with `git archive`, so the
//! copy is not a git repository and the checkout is not touched. `XPL_DIFF_ONLY` keeps the directories it
//! names (`ts-jobrunner,ken`): the way to look at one difference without waiting for the rest.
//!
//! What to run comes from each index: its folders, files, symbols of every kind, the most referenced
//! symbols, the words its symbols are named with, and the ids the guides hold. The error paths run on copies
//! that the test breaks: no index, a stale index, a cut-off index file, the watch record a killed service
//! leaves.
//!
//! One known difference is left out, see PORTING.md: an index file with the right `schema` whose `files`,
//! `symbols` or `refs` are missing or of another type. TypeScript fails somewhere inside the command;
//! Rust says that the file is not a complete index.
//!
//! Without the TypeScript CLI (see `common::typescript_cli`) the test says so and passes.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use common::{
    clone_dir, copy_fixture, fixtures_dir, full_index, git, index_dir, index_files,
    indexed_copy_with_guides, make_temp_dir_named, read_file, typescript_cli, write_file, xpl_ts,
};
use serde_json::{json, Value};
use xpl_cli::outline_tree::SYMBOL_KINDS;
use xpl_core::{IndexedSymbol, SymbolIndex};

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

// ─── The directories ────────────────────────────────────────────────────────────────────────────

/// An indexed directory, and what the test reads from it.
struct Corpus {
    name: String,
    dir: String,
    index: SymbolIndex,
    /// The guides in `.explainer/`: name and content.
    guides: Vec<(String, Value)>,
}

fn corpus(name: &str, dir: String) -> Corpus {
    let index = full_index(&dir);
    let mut guides = Vec::new();
    let folder = format!("{dir}/.explainer");
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".explainer.json"))
        .collect();
    names.sort();
    for file in names {
        let text = read_file(&dir, &format!(".explainer/{file}"));
        if let Ok(guide) = serde_json::from_str(&text) {
            guides.push((file.trim_end_matches(".explainer.json").to_string(), guide));
        }
    }
    Corpus {
        name: name.to_string(),
        dir,
        index,
        guides,
    }
}

/// Every fixture: the folders of `fixtures/` that hold a job runner.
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

/// `ts-jobrunner` as a git repository: a base commit, a head commit that edits one file, renames one,
/// deletes one and adds one, the index of the head, and a guide that records the change.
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
    for argv in [&["new", "demo"][..], &["change", "demo", "HEAD~1..HEAD"]] {
        let result = xpl_ts(&dir, argv);
        assert_eq!(result.code, 0, "xpl {argv:?}: {}", result.err);
    }
    corpus(CHANGE, dir)
}

const CHANGE: &str = "ts-jobrunner+change";

/// The name of a repository of `XPL_DIFF_REPOS`: the last part of its path.
fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// A real repository: `git archive <revision>` of a checkout, unpacked and indexed.
fn repository_corpus(entry: &str) -> Corpus {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let name = repository_name(entry);
    let dir = make_temp_dir_named(&format!("xpl-diff-{name}-"));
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
    // an index the repository commits is not the one to read
    for file in index_files(&dir) {
        std::fs::remove_file(format!("{dir}/.explainer/{file}")).expect("the file goes");
    }
    index_dir(&dir);
    corpus(name, dir)
}

// ─── The command lines ──────────────────────────────────────────────────────────────────────────

struct Case {
    corpus: String,
    /// The column of the report: a command, or `errors`.
    command: &'static str,
    cwd: String,
    argv: Vec<String>,
}

struct Cases<'a> {
    corpus: &'a Corpus,
    list: Vec<Case>,
}

impl Cases<'_> {
    fn add(&mut self, command: &'static str, argv: &[&str]) {
        let cwd = self.corpus.dir.clone();
        self.add_in(command, &cwd, argv);
    }

    /// `argv` then `more`.
    fn with(&mut self, command: &'static str, argv: &[&str], more: &[&str]) {
        self.add(command, &[argv, more].concat());
    }

    fn add_in(&mut self, command: &'static str, cwd: &str, argv: &[&str]) {
        self.list.push(Case {
            corpus: self.corpus.name.clone(),
            command,
            cwd: cwd.to_string(),
            argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
        });
    }
}

/// `count` items of a list, evenly spaced from the first one on.
fn spread<T: Clone>(list: &[T], count: usize) -> Vec<T> {
    if list.len() <= count {
        return list.to_vec();
    }
    (0..count)
        .map(|i| list[i * list.len() / count].clone())
        .collect()
}

/// Every folder that holds an indexed file, sorted.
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

/// The first file of each language, then files spread over the rest.
fn some_files(index: &SymbolIndex, count: usize) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<String> = index
        .files
        .iter()
        .filter(|file| seen.insert(file.language.as_str().to_string()))
        .map(|file| file.path.clone())
        .collect();
    let rest: Vec<String> = index
        .files
        .iter()
        .map(|file| file.path.clone())
        .filter(|path| !out.contains(path))
        .collect();
    out.extend(spread(&rest, count.saturating_sub(out.len())));
    out
}

/// The first symbol of each kind, then symbols spread over the rest.
fn some_symbols(index: &SymbolIndex, count: usize) -> Vec<&IndexedSymbol> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<&IndexedSymbol> = index
        .symbols
        .iter()
        .filter(|symbol| seen.insert(symbol.kind.as_str()))
        .collect();
    let rest: Vec<&IndexedSymbol> = index
        .symbols
        .iter()
        .filter(|symbol| !out.iter().any(|picked| picked.id == symbol.id))
        .collect();
    out.extend(spread(&rest, count.saturating_sub(out.len())));
    out
}

/// The last part of a symbol's path: `dispatch` of `Runner.dispatch`.
fn leaf(symbol: &IndexedSymbol) -> &str {
    symbol.path.rsplit('.').next().unwrap_or(&symbol.path)
}

fn is_word(text: &str) -> bool {
    text.len() >= 3
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !text.starts_with(|c: char| c.is_ascii_digit())
}

/// The names most symbols share, most frequent first: what a person searches for.
fn words(index: &SymbolIndex, count: usize) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for symbol in &index.symbols {
        if is_word(leaf(symbol)) {
            *counts.entry(leaf(symbol)).or_default() += 1;
        }
    }
    let mut names: Vec<(&str, usize)> = counts.into_iter().collect();
    names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    names
        .into_iter()
        .take(count)
        .map(|(name, _)| name.to_string())
        .collect()
}

/// Symbols by how many references name them, most first, and the symbols no reference touches.
fn by_references(index: &SymbolIndex) -> (Vec<&IndexedSymbol>, Vec<&IndexedSymbol>) {
    let mut into: BTreeMap<&str, usize> = BTreeMap::new();
    let mut touched: BTreeSet<&str> = BTreeSet::new();
    for reference in &index.refs {
        *into.entry(reference.to.as_str()).or_default() += 1;
        touched.insert(reference.to.as_str());
        touched.insert(reference.from.as_str());
    }
    let mut most: Vec<&IndexedSymbol> = index
        .symbols
        .iter()
        .filter(|symbol| into.contains_key(symbol.id.as_str()))
        .collect();
    most.sort_by(|a, b| {
        into[b.id.as_str()]
            .cmp(&into[a.id.as_str()])
            .then(a.id.cmp(&b.id))
    });
    let none: Vec<&IndexedSymbol> = index
        .symbols
        .iter()
        .filter(|symbol| !touched.contains(symbol.id.as_str()))
        .collect();
    (most, none)
}

/// Lines of the corpus that read like a phrase: a few words, and a quoted string where there is one.
fn phrases(corpus: &Corpus, count: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for path in some_files(&corpus.index, 8) {
        let Ok(text) = std::fs::read_to_string(format!("{}/{path}", corpus.dir)) else {
            continue;
        };
        let phrase = text.split('\n').map(str::trim).find(|line| {
            (12..=60).contains(&line.len())
                && line.split(' ').count() >= 3
                && line.is_ascii()
                && !line.starts_with('-')
        });
        if let Some(phrase) = phrase {
            if !out.iter().any(|known| known == phrase) {
                out.push(phrase.to_string());
            }
        }
        let quoted = text.split('\n').find_map(|line| {
            let from = line.find('"')?;
            let to = from + 1 + line[from + 1..].find('"')?;
            let found = &line[from..=to];
            ((5..=40).contains(&found.len()) && found.is_ascii()).then(|| found.to_string())
        });
        if let Some(quoted) = quoted {
            if !out.contains(&quoted) {
                out.push(quoted);
            }
        }
        if out.len() >= count {
            break;
        }
    }
    out.truncate(count);
    out
}

/// Every string of a guide that reads like an element id (`sym:…`, `view:…`, `concept:…`).
fn element_ids(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => {
            let (scheme, rest) = text.split_once(':').unwrap_or(("", ""));
            let named = !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_lowercase());
            let plain = !rest.is_empty()
                && !rest.starts_with([' ', '/'])
                && !rest.contains('\n')
                && text.len() <= 120;
            if named && plain {
                out.insert(text.clone());
            }
        }
        Value::Array(items) => items.iter().for_each(|item| element_ids(item, out)),
        Value::Object(fields) => fields.values().for_each(|field| element_ids(field, out)),
        _ => {}
    }
}

const OUTLINE_OPTIONS: &[&[&str]] = &[
    &[],
    &["--json"],
    &["--depth", "0"],
    &["--depth", "0", "--json"],
    &["--depth", "1"],
    &["--depth", "2", "--keys"],
    &["--depth", "3"],
    &["--depth", "3", "--json"],
    &["--depth", "5", "--keys", "--json"],
    &["--depth", "99"],
    &["--depth", "99", "--limit", "0"],
    &["--keys"],
    &["--keys", "--json"],
    &["--limit", "0"],
    &["--limit", "1"],
    &["--limit", "5", "--depth", "4"],
    &["--limit", "7", "--json"],
    &["--kind", "class,method"],
    &["--kind", "function", "--kind", "type", "--json"],
    &["--kind", "method", "--depth", "1"],
    &["--kind", "key", "--keys", "--limit", "20"],
    &["--kind", "field"],
    &["--kind", "struct", "--json"],
    &["--kind", "field,struct,enum", "--depth", "2"],
    &["--kind", "nope"],
    &["--kind", "class,nope", "--json"],
    &["--kind", ""],
    &["--depth", "-1"],
    &["--depth", "x"],
    &["--depth", "1.5"],
    &["--limit", "x", "--json"],
    &["--under", "no/such/folder"],
    &["--under", "no/such/folder", "--json"],
    &["--under", "repo"],
    &["--under", "."],
    &["--under", ""],
    &["extra"],
];

/// What follows `outline --under <dir, file or symbol>`, in turn.
const UNDER_OPTIONS: &[&[&str]] = &[
    &["--depth", "1"],
    &["--depth", "3", "--json"],
    &["--kind", "method,function"],
    &["--keys", "--depth", "4"],
    &["--limit", "3"],
    &["--depth", "0"],
    &["--json"],
    &["--kind", "class,interface,type", "--json"],
    &["--depth", "99", "--keys", "--limit", "0"],
];

fn outline_cases(cases: &mut Cases) {
    let index = &cases.corpus.index;
    for options in OUTLINE_OPTIONS {
        cases.with("outline", &["outline"], options);
    }
    for kind in SYMBOL_KINDS {
        cases.add("outline", &["outline", "--kind", kind]);
    }
    let mut turn = 0;
    let mut under = |cases: &mut Cases, id: &str| {
        cases.add("outline", &["outline", "--under", id]);
        cases.with(
            "outline",
            &["outline", "--under", id],
            UNDER_OPTIONS[turn % UNDER_OPTIONS.len()],
        );
        turn += 1;
    };
    for (i, dir) in spread(&directories(index), 6).iter().enumerate() {
        // each way to write a folder
        let id = match i % 4 {
            0 => dir.clone(),
            1 => format!("dir:{dir}"),
            2 => format!("{dir}/"),
            _ => format!("./{dir}"),
        };
        under(cases, &id);
    }
    for (i, file) in some_files(index, 6).iter().enumerate() {
        let id = if i % 2 == 0 {
            file.clone()
        } else {
            format!("file:{file}")
        };
        under(cases, &id);
    }
    // symbols that hold others
    let parents: BTreeSet<&str> = index
        .symbols
        .iter()
        .filter_map(|symbol| symbol.parent.as_deref())
        .collect();
    let parents: Vec<&str> = parents.into_iter().collect();
    for (i, parent) in spread(&parents, 5).iter().enumerate() {
        let id = if i % 2 == 0 {
            format!("sym:{parent}")
        } else {
            (*parent).to_string()
        };
        under(cases, &id);
    }
}

const SHOW_FILE_OPTIONS: &[&[&str]] = &[
    &["--json"],
    &["--refs"],
    &["--lines", "1-3"],
    &["--lines", "2-2", "--json"],
    &["--max-lines", "3"],
    &["--context", "2"],
    &["--refs", "--json"],
    &["--max-lines", "0"],
    &["--lines", "3-1"],
    &["--lines", "0-2"],
    &["--lines", "99999-100000"],
    &["--lines", "2"],
    &["--lines", "2-"],
    &["--lines", "-3"],
    &["--lines", "a-b", "--json"],
    &["--max-lines", "1", "--json"],
    &["--max-lines", "-1"],
    &["--refs", "--max-lines", "2"],
];

const SHOW_SYMBOL_OPTIONS: &[&[&str]] = &[
    &["--json"],
    &["--refs"],
    &["--refs", "--json"],
    &["--context", "3"],
    &["--context", "2", "--json"],
    &["--context", "0"],
    &["--context", "10000"],
    &["--max-lines", "1"],
    &["--max-lines", "0", "--refs"],
    &["--max-lines", "2", "--context", "1", "--json"],
    &["--lines", "1-100000"],
    &["--lines", "x"],
    &["--context", "x"],
];

fn show_cases(cases: &mut Cases) {
    let corpus = cases.corpus;
    let index = &corpus.index;
    for id in ["repo", ".", "repo:", "dir:", "./", ""] {
        cases.add("show", &["show", id]);
        cases.add("show", &["show", id, "--json"]);
    }
    cases.add("show", &["show", "repo", "--refs"]);
    for (i, dir) in spread(&directories(index), 5).iter().enumerate() {
        let id = match i % 3 {
            0 => dir.clone(),
            1 => format!("dir:{dir}"),
            _ => format!("{dir}/"),
        };
        cases.add("show", &["show", &id]);
        let options: &[&str] = match i % 3 {
            0 => &["--json"],
            1 => &["--refs"],
            _ => &["--refs", "--json", "--lines", "1-2"],
        };
        cases.with("show", &["show", &id], options);
    }
    for (i, file) in some_files(index, 12).iter().enumerate() {
        let id = match i % 3 {
            0 => file.clone(),
            1 => format!("file:{file}"),
            _ => format!("./{file}"),
        };
        cases.add("show", &["show", &id]);
        for k in 0..2 {
            let options = SHOW_FILE_OPTIONS[(2 * i + k) % SHOW_FILE_OPTIONS.len()];
            cases.with("show", &["show", &id], options);
        }
    }
    for (i, symbol) in some_symbols(index, 20).iter().enumerate() {
        let id = if i % 2 == 0 {
            format!("sym:{}", symbol.id)
        } else {
            symbol.id.clone()
        };
        cases.add("show", &["show", &id]);
        for k in 0..2 {
            let options = SHOW_SYMBOL_OPTIONS[(2 * i + k) % SHOW_SYMBOL_OPTIONS.len()];
            cases.with("show", &["show", &id], options);
        }
        // line ranges: its first line, all but the first, the lines after it, the line before it
        let (first, last) = (symbol.range.start_line, symbol.range.end_line);
        let range = match i % 4 {
            0 => format!("{first}-{first}"),
            1 => format!("{}-{last}", first + 1),
            2 => format!("{}-{}", last + 1, last + 3),
            _ => format!("{}-{first}", first - 1),
        };
        cases.add("show", &["show", &id, "--lines", &range]);
        if i % 5 == 0 {
            cases.add("show", &["show", &id, "--lines", &range, "--json"]);
        }
    }
    // the ids a guide holds: symbols, files and folders, and elements that are not code
    let mut ids = BTreeSet::new();
    for (_, guide) in &corpus.guides {
        element_ids(guide, &mut ids);
    }
    let ids: Vec<String> = ids.into_iter().collect();
    for (i, id) in spread(&ids, 16).iter().enumerate() {
        cases.add("show", &["show", id]);
        if i % 3 == 0 {
            cases.add("show", &["show", id, "--json"]);
        }
    }
    // the file before the change a guide records
    let file = index.files.first().map_or("README.md", |f| f.path.as_str());
    cases.add("show", &["show", "--at", "base", file]);
    cases.add("show", &["show", "--at", "base", file, "--json"]);
    cases.add("show", &["show", "--at", "base"]);
    cases.add("show", &["show", "--at", "head", file]);
    cases.add("show", &["show", file, "--explainer", "nope"]);
    cases.add(
        "show",
        &["show", "--at", "base", file, "--explainer", "nope"],
    );
    for (name, guide) in &corpus.guides {
        cases.add("show", &["show", "--at", "base", file, "--explainer", name]);
        let changed = guide["change"]["files"].as_array();
        for (i, changed) in changed.into_iter().flatten().enumerate() {
            for path in [&changed["path"], &changed["oldPath"]] {
                let Some(path) = path.as_str() else { continue };
                cases.add("show", &["show", "--at", "base", path]);
                let options: &[&[&str]] = &[
                    &["--json"],
                    &["--lines", "1-3"],
                    &["--lines", "9-12", "--json"],
                    &["--explainer", name],
                    &["--lines", "99999-100000"],
                    &["--refs"],
                    &["--max-lines", "2"],
                    &["--context", "1"],
                ];
                for k in 0..3 {
                    let options = options[(3 * i + k) % options.len()];
                    cases.with("show", &["show", "--at", "base", path], options);
                }
            }
        }
        if guide.get("change").is_some() {
            for path in ["no/such/file.ts", "../outside.ts", "/etc/hostname", "src"] {
                cases.add("show", &["show", "--at", "base", path]);
            }
        }
    }
}

const REFS_OPTIONS: &[&[&str]] = &[
    &[],
    &["--out"],
    &["--in", "--out"],
    &["--json"],
    &["--in", "--json"],
    &["--depth", "2"],
    &["--in", "--depth", "3"],
    &["--depth", "2", "--json"],
    &["--kind", "call"],
    &["--in", "--kind", "call,import"],
    &["--kind", "type-ref", "--kind", "read"],
    &["--in", "--kind", "extends,implements"],
    &["--kind", "writes,calls", "--in", "--out"],
    &["--kind", "request", "--in"],
    &["--max-children", "1", "--depth", "2", "--in"],
    &["--max-children", "0", "--depth", "3"],
    &["--max-children", "2", "--depth", "2", "--in", "--json"],
    &["--limit", "3", "--in"],
    &["--limit", "0", "--in", "--out", "--depth", "2"],
    &["--limit", "1", "--json", "--in"],
    &["--tests"],
    &["--tests", "--in", "--depth", "2"],
    &["--tests", "--depth", "2", "--json"],
    &["--in", "--out", "--depth", "2", "--limit", "5", "--json"],
    &["--in", "--depth", "4", "--kind", "call", "--limit", "40"],
];

fn refs_cases(cases: &mut Cases) {
    let index = &cases.corpus.index;
    let (most, none) = by_references(index);
    for (i, symbol) in most.iter().take(30).enumerate() {
        let id = if i % 2 == 0 {
            format!("sym:{}", symbol.id)
        } else {
            symbol.id.clone()
        };
        cases.add("refs", &["refs", &id, "--in"]);
        for k in 0..3 {
            let options = REFS_OPTIONS[(3 * i + k) % REFS_OPTIONS.len()];
            cases.with("refs", &["refs", &id], options);
        }
    }
    for symbol in spread(&none, 4) {
        cases.add("refs", &["refs", &symbol.id]);
        cases.add("refs", &["refs", &symbol.id, "--in"]);
        cases.add("refs", &["refs", &symbol.id, "--in", "--out", "--json"]);
        cases.add("refs", &["refs", &symbol.id, "--depth", "3", "--tests"]);
    }
    let mut wider: Vec<String> = vec!["repo".to_string()];
    wider.extend(spread(&directories(index), 3));
    wider.extend(some_files(index, 4));
    for (i, id) in wider.iter().enumerate() {
        cases.add("refs", &["refs", id, "--in", "--out"]);
        for k in 0..2 {
            let options = REFS_OPTIONS[(5 * i + 7 * k + 3) % REFS_OPTIONS.len()];
            cases.with("refs", &["refs", id], options);
        }
    }
    let id = most
        .first()
        .copied()
        .or(index.symbols.first())
        .map(|s| s.id.as_str());
    if let Some(id) = id {
        for options in [
            &["--kind", "nope"][..],
            &["--kind", "calls-to", "--json"],
            &["--kind", ""],
            &["--kind", "call,,import"],
            // names every JavaScript object has: TypeScript takes them for kinds
            &["--kind", "constructor"],
            &["--kind", "toString", "--json"],
            &["--kind", "__proto__", "--json"],
            &["--kind", "hasOwnProperty,call"],
            &["--depth", "0"],
            &["--depth", "x"],
            &["--depth", "-2", "--json"],
            &["--max-children", "-1"],
            &["--limit", "-1"],
            &["--limit", "1.5"],
            &["extra"],
        ] {
            cases.with("refs", &["refs", id], options);
        }
    }
    cases.add("refs", &["refs"]);
    cases.add("refs", &["refs", "--in"]);
}

/// What follows `search <word>`, in turn. `{dir}`, `{file}`, `{sym}` and `{ext}` are filled from the index.
const SEARCH_OPTIONS: &[&[&str]] = &[
    &["-i"],
    &["--json"],
    &["--limit", "1"],
    &["--limit", "0", "--code"],
    &["--code", "--json"],
    &["--under", "{dir}"],
    &["--under", "dir:{dir}", "--json"],
    &["--under", "file:{file}"],
    &["--under", "{file}", "-i", "--limit", "0"],
    &["--under", "{sym}"],
    &["--under", "{sym}", "--json", "-i"],
    &["--under", "*.md"],
    &["--under", "**/*.{ext}", "--limit", "3"],
    &["--under", "{dir}/**", "--code"],
    &["--under", "{dir}", "--under", "*.md", "-i", "--json"],
    &["--under", "{dir},{file}"],
    &["--under", "*.{ext},*.md", "--limit", "0", "--json"],
    &["-i", "--limit", "2", "--json"],
    &["--ignore-case", "--limit", "0"],
    &["--under", "no/such/folder"],
    &["--under", "no/such/folder", "--json"],
    &["--under", "zz*zz"],
    &["--under", "repo"],
    &["--limit", "x"],
    &["--limit", "-1"],
];

fn search_cases(cases: &mut Cases) {
    let corpus = cases.corpus;
    let index = &corpus.index;
    let words = words(index, 8);
    let dir = directories(index).first().cloned().unwrap_or_default();
    let code = index
        .symbols
        .iter()
        .find(|symbol| symbol.kind.as_str() != "key");
    let file = code.map_or_else(
        || {
            index
                .files
                .first()
                .map(|f| f.path.clone())
                .unwrap_or_default()
        },
        |symbol| symbol.file.clone(),
    );
    let sym = code.map_or(String::new(), |symbol| format!("sym:{}", symbol.id));
    let ext = file.rsplit('.').next().unwrap_or("txt").to_string();
    let fill = |option: &str| {
        option
            .replace("{dir}", &dir)
            .replace("{file}", &file)
            .replace("{sym}", &sym)
            .replace("{ext}", &ext)
    };
    for word in &words {
        cases.add("search", &["search", word]);
    }
    for (i, options) in SEARCH_OPTIONS.iter().enumerate() {
        let word = words
            .get(i % words.len().max(1))
            .map_or("the", String::as_str);
        let filled: Vec<String> = options.iter().map(|option| fill(option)).collect();
        let filled: Vec<&str> = filled.iter().map(String::as_str).collect();
        cases.with("search", &["search", word], &filled);
        // the same in upper case finds nothing without -i
        if i % 4 == 0 {
            cases.with("search", &["search", &word.to_uppercase()], &filled);
        }
    }
    for (i, phrase) in phrases(corpus, 6).iter().enumerate() {
        cases.add("search", &["search", phrase]);
        let options: &[&str] = match i % 3 {
            0 => &["--json"],
            1 => &["-i", "--limit", "1"],
            _ => &["--code", "--limit", "0", "--json"],
        };
        cases.with("search", &["search", phrase], options);
    }
    // regular expressions, as JavaScript reads them
    let (a, b) = (
        words.first().map_or("a", String::as_str),
        words.get(1).map_or("b", String::as_str),
    );
    let patterns = [
        format!("\\b{a}\\("),
        format!("{a}|{b}"),
        "^\\s*(def|func|function|fn|public|private) \\w+".to_string(),
        format!("(?<=\\.){a}\\b"),
        format!("(?<!\\w){b}(?!\\w)"),
        format!("(?<name>{a})\\w*"),
        "[A-Z][a-z]+[A-Z]\\w*".to_string(),
        "\\d{2,}".to_string(),
        "(\\w)\\1".to_string(),
        "\".*?\"".to_string(),
        "^$".to_string(),
        "\\s+$".to_string(),
        "\\u0041\\w+".to_string(),
        "\\p{Lu}\\w+".to_string(),
        "[^\\x00-\\x7F]".to_string(),
        "a{2}".to_string(),
        "{".to_string(),
        "x{".to_string(),
        "\\/\\/|#".to_string(),
        "[\\w-]+:\\s".to_string(),
        ".".to_string(),
        // not regular expressions
        "(".to_string(),
        ")".to_string(),
        "[a-".to_string(),
        "[z-a]".to_string(),
        "a{2,1}".to_string(),
        "*a".to_string(),
        "a**".to_string(),
        "(?<n>a)(?<n>b)".to_string(),
        "\\k<x>(?<y>a)".to_string(),
        "(?<=a)+".to_string(),
        "\\".to_string(),
        "(?z)".to_string(),
    ];
    for (i, pattern) in patterns.iter().enumerate() {
        cases.add("search", &["search", pattern, "--regex"]);
        let options: &[&str] = match i % 5 {
            0 => &["--regex", "-i"],
            1 => &["--regex", "--json"],
            2 => &["--regex", "--code", "--limit", "3"],
            3 => &["--regex", "--under", &dir, "--limit", "0"],
            // the same text, not as a regular expression
            _ => &["--limit", "2"],
        };
        cases.with("search", &["search", pattern], options);
    }
    for argv in [
        &["search"][..],
        &["search", ""],
        &["search", "", "--json"],
        &["search", " "],
        &["search", "a", "b"],
        &["search", "é"],
        &["search", "😀", "--json"],
        &["search", "--regex"],
        &["search", "--", "-i"],
        &["search", "\t"],
        &["search", "zzz-not-there-zzz"],
        &["search", "zzz-not-there-zzz", "--json"],
        &["search", "zzz-not-there-zzz", "--code", "--under", "*.md"],
    ] {
        cases.add("search", argv);
    }
}

/// The error paths: copies of the directory that are broken on purpose, ids that are nearly right, and places
/// outside the repository.
fn error_cases(cases: &mut Cases) {
    let corpus = cases.corpus;
    let index = &corpus.index;
    let dir = corpus.dir.as_str();
    let symbols = some_symbols(index, 6);
    let symbol = symbols.first().map_or("nope#Nope", |s| s.id.as_str());
    let file = symbols.first().map_or_else(
        || index.files.first().map_or("README.md", |f| f.path.as_str()),
        |s| s.file.as_str(),
    );
    let word = words(index, 1)
        .first()
        .cloned()
        .unwrap_or("the".to_string());
    let four: [&[&str]; 8] = [
        &["outline"],
        &["outline", "--depth", "1", "--json"],
        &["show", file],
        &["show", symbol, "--json"],
        &["refs", symbol, "--in"],
        &["refs", symbol, "--json"],
        &["search", &word],
        &["search", &word, "--json", "--limit", "2"],
    ];

    // no index
    let bare = clone_dir(dir);
    for name in index_files(&bare) {
        std::fs::remove_file(format!("{bare}/.explainer/{name}")).expect("the file goes");
    }
    for argv in four {
        cases.add_in("errors", &bare, argv);
    }

    // a stale index: one file edited, one added, one deleted
    let stale = clone_dir(dir);
    let other = index
        .files
        .iter()
        .map(|f| f.path.as_str())
        .find(|path| *path != file);
    let text = read_file(&stale, file);
    write_file(&stale, file, &format!("\n\n{text}\n"));
    let extension = file.rsplit('.').next().unwrap_or("txt");
    write_file(&stale, &format!("zz-added.{extension}"), "added\n");
    if let Some(other) = other {
        std::fs::remove_file(format!("{stale}/{other}")).expect("the file goes");
    }
    for argv in four {
        cases.add_in("errors", &stale, argv);
    }
    if let Some(other) = other {
        cases.add_in("errors", &stale, &["show", other]);
        cases.add_in("errors", &stale, &["show", other, "--json"]);
        cases.add_in("errors", &stale, &["search", &word, "--under", other]);
    }
    cases.add_in(
        "errors",
        &stale,
        &["show", file, "--lines", "1-4", "--refs"],
    );

    // a corrupted index: the file the commands pick themselves, cut in the middle
    let cut = clone_dir(dir);
    let name = index_files(&cut).first().cloned().expect("an index file");
    let whole = read_file(&cut, &format!(".explainer/{name}"));
    let half: String = whole.chars().take(whole.chars().count() / 2).collect();
    write_file(&cut, &format!(".explainer/{name}"), &half);
    for argv in four {
        cases.add_in("errors", &cut, argv);
    }
    // and other files that are no index, named with --index
    let broken = make_temp_dir_named("xpl-diff-broken-");
    for (name, text) in [
        ("empty.json", ""),
        ("object.json", "{}"),
        ("list.json", "[]"),
        ("null.json", "null"),
        ("text.json", "\"an index\""),
        ("schema.json", "{\"schema\": \"something-else\"}"),
        ("number.json", "{\"schema\": 1}"),
        ("words.json", "not json"),
    ] {
        let path = write_file(&broken, name, text);
        cases.add("errors", &["outline", "--index", &path]);
        cases.add("errors", &["show", file, "--index", &path, "--json"]);
    }
    for path in ["nope.json", "../nope.json", ".", "/etc/hostname", ""] {
        cases.add("errors", &["outline", "--depth", "0", "--index", path]);
        cases.add("errors", &["search", &word, "--index", path, "--json"]);
    }

    // an id that is nearly right
    for (i, symbol) in symbols.iter().enumerate() {
        let cut: String = symbol
            .id
            .chars()
            .take(symbol.id.chars().count() - 1)
            .collect();
        let argv: &[&str] = match i % 6 {
            0 => &["show", &cut],
            1 => &["refs", &cut],
            2 => &["outline", "--under", &cut],
            3 => &["search", &word, "--under", &cut],
            4 => &["show", &cut, "--json"],
            _ => &["refs", &cut, "--json", "--in"],
        };
        cases.add("errors", argv);
        // the symbol in a file that is not there, a symbol that is not in the file, and other letter case
        let elsewhere = format!("no/such/file.{extension}#{}", symbol.path);
        cases.add("errors", &["show", &elsewhere]);
        let missing = format!("{}#NoSuchSymbol", symbol.file);
        cases.add("errors", &["show", &missing]);
        cases.add("errors", &["refs", &missing, "--json"]);
        cases.add("errors", &["show", &symbol.id.to_uppercase()]);
        cases.add("errors", &["show", leaf(symbol)]);
        cases.add("errors", &["show", &symbol.path, "--json"]);
    }
    let cut_file: String = file.chars().take(file.chars().count() - 1).collect();
    cases.add("errors", &["show", &cut_file]);
    cases.add("errors", &["show", &format!("file:{cut_file}"), "--json"]);
    cases.add("errors", &["outline", "--under", &format!("{cut_file}/")]);

    // an ambiguous target: a name several symbols have, a file name several folders have
    let mut names: BTreeMap<&str, usize> = BTreeMap::new();
    for symbol in &index.symbols {
        *names.entry(leaf(symbol)).or_default() += 1;
    }
    let shared: Vec<&str> = names
        .iter()
        .filter(|(name, count)| **count > 1 && is_word(name))
        .map(|(name, _)| *name)
        .collect();
    for name in spread(&shared, 3) {
        cases.add("errors", &["show", name]);
        cases.add("errors", &["refs", name, "--json"]);
        cases.add("errors", &["outline", "--under", name]);
    }
    let mut bases: BTreeMap<&str, usize> = BTreeMap::new();
    for file in &index.files {
        *bases
            .entry(file.path.rsplit('/').next().unwrap_or(&file.path))
            .or_default() += 1;
    }
    let shared: Vec<&str> = bases
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(name, _)| *name)
        .collect();
    for name in spread(&shared, 2) {
        cases.add("errors", &["show", name]);
        cases.add("errors", &["show", name, "--json"]);
    }

    // outside the repository
    for argv in [
        &["show", "../outside.txt"][..],
        &["show", "/etc/hostname"],
        &["show", "/etc/hostname", "--json"],
        &["show", "file:../outside.txt"],
        &["show", "../"],
        &["show", dir],
        &["outline", "--under", ".."],
        &["outline", "--under", "/"],
        &["refs", "../outside.ts#Name"],
        &["search", &word, "--under", ".."],
        &["search", &word, "--under", "/etc"],
        &["search", &word, "--under", "../**"],
        &["outline", "--root", "no-such-folder"],
        &["outline", "--root", file],
        &["show", file, "--root", "/etc"],
        &["search", &word, "--root", "..", "--json"],
    ] {
        cases.add("errors", argv);
    }
    // from another working directory
    for argv in [
        &["outline", "--depth", "1", "--root", dir][..],
        &["show", file, "--root", dir],
        &["show", symbol, "--root", dir, "--json"],
        &["refs", symbol, "--in", "--root", dir],
        &["search", &word, "--root", dir, "--limit", "3"],
        &["outline", "--depth", "1"],
        &["show", file, "--json"],
    ] {
        cases.add_in("errors", "/", argv);
    }
    if let Some(inner) = directories(index).first() {
        let inside = format!("{dir}/{inner}");
        for argv in [
            &["outline"][..],
            &["outline", "--depth", "1", "--root", ".."],
            &["show", file, "--root", dir],
            &["search", &word, "--json"],
        ] {
            cases.add_in("errors", &inside, argv);
        }
    }

    watch_cases(cases, file, symbol, &word);

    // a guide that records a change, in a copy that is no git repository
    if corpus
        .guides
        .iter()
        .any(|(_, guide)| guide.get("change").is_some())
        && std::path::Path::new(&format!("{dir}/.git")).exists()
    {
        let plain = clone_dir(dir);
        std::fs::remove_dir_all(format!("{plain}/.git")).expect("the folder goes");
        for argv in [
            &["show", "--at", "base", file][..],
            &["show", "--at", "base", file, "--json"],
            &["outline", "--depth", "1"],
            &["show", file, "--lines", "1-2"],
        ] {
            cases.add_in("errors", &plain, argv);
        }
    }
}

/// `.explainer/service/watch.json` as a watch service leaves it. `index` is the path it names.
fn watch_record(
    root: &str,
    state: &str,
    stale: bool,
    index: Option<&str>,
    precise: Option<&str>,
    error: Option<&str>,
) -> String {
    let real = std::fs::canonicalize(root).expect("the root");
    let mut record = json!({
        "schema": "xpl-watch@1",
        "root": real.to_string_lossy(),
        "instanceId": "a-test",
        "state": state,
        "stale": stale,
        "generation": 1,
        "index": index.map(|path| json!({ "path": path, "commit": "x" })),
        // no index has this digest: a record whose index was replaced
        "indexDigest": "0".repeat(64),
        "fingerprint": null,
        "scip": null,
        "error": error,
    });
    if let Some(precise) = precise {
        record["precise"] = json!(precise);
    }
    record.to_string()
}

/// `state`, `stale`, the index the record names, `precise`, `error`.
type WatchVariant<'a> = (
    &'a str,
    bool,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
);

/// A watch service that is not `stopped`, the way a killed one leaves it, pins every command to the index its
/// record names and says why it is out of date (docs/review-2026-12-03.md, L2: reproduced, not fixed).
///
/// Left out: a record that is neither stale nor replaced and has a provider selection. There TypeScript checks
/// the fingerprint of the working tree with the indexer's `captureIndexInputs`, which is not ported yet (Rust
/// says so); a watch service is the only way to reach it.
fn watch_cases(cases: &mut Cases, file: &str, symbol: &str, word: &str) {
    let dir = cases.corpus.dir.clone();
    let old = format!(
        ".explainer/{}",
        index_files(&dir).first().expect("an index file")
    );
    let four: [&[&str]; 4] = [
        &["outline", "--depth", "1"],
        &["show", file],
        &["search", word, "--json", "--limit", "2"],
        &["refs", symbol, "--in"],
    ];
    let variants: [WatchVariant; 7] = [
        ("pending", true, Some(&old), Some("off"), None),
        (
            "failed",
            true,
            Some(&old),
            Some("auto"),
            Some("the build failed"),
        ),
        ("current", false, Some(&old), None, None),
        ("current", false, Some(&old), Some("off"), None),
        (
            "building",
            false,
            Some(".explainer/index-gone.json"),
            Some("off"),
            None,
        ),
        ("pending", true, None, Some("off"), None),
        ("stopped", true, Some(&old), Some("off"), None),
    ];
    for (state, stale, index, precise, error) in variants {
        let copy = clone_dir(&dir);
        let record = watch_record(&copy, state, stale, index, precise, error);
        write_file(&copy, ".explainer/service/watch.json", &record);
        for argv in four {
            cases.add_in("errors", &copy, argv);
        }
    }
    // the service died, then a file was edited and `xpl index` run: the commands keep the old index
    let pinned = clone_dir(&dir);
    let text = read_file(&pinned, file);
    write_file(
        &pinned,
        file,
        &format!("{text}\n// edited after the service died\n"),
    );
    index_dir(&pinned);
    let record = watch_record(&pinned, "pending", true, Some(&old), Some("off"), None);
    write_file(&pinned, ".explainer/service/watch.json", &record);
    for argv in four {
        cases.add_in("errors", &pinned, argv);
    }
    cases.add_in(
        "errors",
        &pinned,
        &["outline", "--depth", "0", "--index", &old],
    );
    // records that are no watch state
    for text in [
        "not json".to_string(),
        "{\"schema\": \"xpl-watch@0\"}".to_string(),
        // a record of another repository
        watch_record("/", "pending", true, Some(&old), Some("off"), None),
    ] {
        let copy = clone_dir(&dir);
        write_file(&copy, ".explainer/service/watch.json", &text);
        cases.add_in("errors", &copy, &["outline", "--depth", "1"]);
        cases.add_in("errors", &copy, &["show", file, "--json"]);
    }
}

fn cases_of(corpus: &Corpus) -> Vec<Case> {
    let mut cases = Cases {
        corpus,
        list: Vec::new(),
    };
    outline_cases(&mut cases);
    show_cases(&mut cases);
    refs_cases(&mut cases);
    search_cases(&mut cases);
    error_cases(&mut cases);
    cases.list
}

// ─── The comparison ─────────────────────────────────────────────────────────────────────────────

struct Answer {
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
}

fn answer(mut command: Command, case: &Case) -> Answer {
    let output = command
        .args(&case.argv)
        .current_dir(&case.cwd)
        .env_remove("XPL_DEBUG")
        .env_remove("XPL_SKIP_STALE_CHECK")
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

/// Command lines compared and equal, per directory and column.
type Counts = BTreeMap<(String, &'static str), (usize, usize)>;

const COLUMNS: [&str; 5] = ["outline", "show", "refs", "search", "errors"];

#[test]
fn outline_show_refs_and_search_answer_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!("differential test of the commands skipped: {why}"));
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
        .map(|name| corpus(name, indexed_copy_with_guides(name)))
        .collect();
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

    let next = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    let counts: Mutex<Counts> = Mutex::new(BTreeMap::new());
    // three at a time: starting Node is most of the time this takes
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let rust = answer(Command::new(env!("CARGO_BIN_EXE_xpl")), case);
                    let mut node = Command::new("node");
                    node.arg(&script);
                    let node = answer(node, case);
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
                    let mut counts = counts.lock().expect("the counts");
                    let count = counts
                        .entry((case.corpus.clone(), case.command))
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

    let counts = counts.into_inner().expect("the counts");
    let mut differences = differences.into_inner().expect("the list");
    differences.sort();
    say(&format!(
        "differential test of the commands, with {script}: command lines compared (equal)"
    ));
    let mut total = (0, 0);
    for corpus in &corpora {
        let mut row = format!("  {:<22}", corpus.name);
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
        "  all: {} compared, {} equal, {} differ",
        total.0,
        total.1,
        differences.len()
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
