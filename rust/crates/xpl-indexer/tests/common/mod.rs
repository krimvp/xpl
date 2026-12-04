//! Port of `packages/indexer/test/helpers.ts`: what the test files share. Use it with `mod common;`.
//!
//! - **Directories and git.** [`make_dir`] and [`make_repo`] write files into a fresh temporary directory
//!   (removed when the returned [`TempDir`] is dropped); [`git`] runs git with a fixed identity.
//! - **The files of an index.** [`indexed_files`] discovers, reads and hashes a directory the way `buildIndex`
//!   does before any parsing; [`index_commit`] is the commit id that index would get.
//! - **One file through its pack.** [`extract`] parses a source snippet as if it were the file `path` and runs
//!   the language pack on it; [`with_tree`] hands the parsed file to a closure (to call `classify_site`);
//!   [`symbols_of`] turns the drafts into the symbols the index would hold. [`ts_facts`] reads what the
//!   TypeScript pack returned for a file (`tests/golden/facts.mts` writes it), in the shape
//!   `serde_json::to_value(&facts)` has, so the two compare with `assert_eq!`.
//! - **A provider's input.** [`InputData`] holds the plain fields of a `ProviderInput` (it reads the JSON
//!   `tests/golden/golden.mts` writes for one) and [`InputData::run`] lends the input to a closure.
//!   [`TestPack`] is a language pack that only has an id, languages and capabilities.
//! - **Golden files.** [`repo_root`], [`golden_dir`], [`golden`], [`expected`]; [`pinned_checkout`] gives the
//!   files of the commit `cases.json` was made from.
//! - **The syntax layer.** [`syntax_dump`] writes every node of a file as text, the same text
//!   `tests/golden/syntax-dump.mts` writes with web-tree-sitter.
//! - **Deep input.** [`on_big_stack`] runs a test body on a thread as big as the one the CLI works on.
//!
//! Not here yet: `indexFiles`, `refTriples`, `hasRef`, `symbolLines`, `symbol`, `describeFixtureInvariants`
//! and `providerFacts`. They need `build_index`; whoever ports `build.rs` adds them below.
//!
//! Add helpers freely. Do not change what an existing one builds: other test files assert on it.

// each test file is its own crate and uses a part of this
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use xpl_core::util::json_quote;
use xpl_core::{AnalysisCapabilities, FilePath};
use xpl_core::{Error, FileLanguage, IndexedFile, IndexedSymbol};
use xpl_indexer::commit::{resolve_commit_id, CommitIdOptions, PathHash};
use xpl_indexer::files::{
    detect_git, discover_files, language_for_path, read_source, read_utf8, DiscoverOptions, GitInfo,
};
use xpl_indexer::hash::FileHasher;
use xpl_indexer::languages::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, LanguagePack, PackRefs,
    PackageScope, RepoView,
};
use xpl_indexer::parse::{parse_file, ParserPool, PACK_STACK_BYTES};
use xpl_indexer::providers::{ProviderInput, ProviderSource};
use xpl_indexer::symbols::assemble_symbols;
use xpl_indexer::symbols::SymbolLookup;
use xpl_indexer::syntax::{Node, Query, SyntaxTree};
use xpl_indexer::wasm::{create_parser, load_language, GrammarId};

// ─── Directories and git ────────────────────────────────────────────────────────────────────────

/// A temporary directory that is removed when this value is dropped.
pub struct TempDir {
    path: String,
}

impl TempDir {
    /// The real path of the directory (symlinks resolved, as `detect_git` reports it).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// `join(dir, ...relative.split("/"))`.
    pub fn join(&self, relative: &str) -> String {
        format!("{}/{relative}", self.path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write `files` (path, content) into a fresh temp directory and return it.
pub fn make_dir<C: AsRef<[u8]>>(files: &[(&str, C)]) -> TempDir {
    let name = format!(
        "xpl-indexer-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create a temp directory");
    let path = fs::canonicalize(&path).expect("resolve the temp directory");
    let dir = TempDir {
        path: path.to_string_lossy().into_owned(),
    };
    write_files(dir.path(), files);
    dir
}

/// An empty temp directory.
pub fn empty_dir() -> TempDir {
    make_dir::<&str>(&[])
}

pub fn write_files<C: AsRef<[u8]>>(dir: &str, files: &[(&str, C)]) {
    for (path, content) in files {
        let abs = Path::new(dir).join(path);
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent).expect("create the directory of a test file");
        }
        fs::write(&abs, content).expect("write a test file");
    }
}

/// Run git in `cwd` with a fixed identity; returns trimmed stdout. Panics when git fails.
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
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A temp git repository with `files` committed (when `commit` is true).
pub fn make_repo<C: AsRef<[u8]>>(files: &[(&str, C)], commit: bool) -> TempDir {
    let dir = empty_dir();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    write_files(dir.path(), files);
    if commit {
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "init"]);
    }
    dir
}

// ─── The files of an index ──────────────────────────────────────────────────────────────────────

/// Steps 1 of `buildIndex`: what git says about `root`, and the `files` list of the index of `root`
/// (discovered, read, hashed).
pub fn indexed_files(root: &str) -> (Option<GitInfo>, Vec<IndexedFile>) {
    let git = detect_git(root, None);
    let options = DiscoverOptions {
        git: Some(git.clone()),
        ..DiscoverOptions::default()
    };
    let discovery = discover_files(root, &options).expect("discovery");
    let mut files = Vec::new();
    for file in &discovery.files {
        // deleted or unreadable since discovery
        let Ok(text) = read_source(file) else {
            continue;
        };
        let lines = xpl_core::split_lines(&text);
        files.push(IndexedFile {
            path: file.path.clone(),
            language: file.language,
            hash: FileHasher::new(&lines).hash_file(),
            lines: lines.len() as i64,
        });
    }
    (git, files)
}

/// The `commit` of the index `buildIndex({ root, commit })` writes.
pub fn index_commit(root: &str, commit: Option<&str>) -> Result<String, Error> {
    let (git, files) = indexed_files(root);
    let hashes: Vec<PathHash<'_>> = files.iter().map(PathHash::from).collect();
    resolve_commit_id(&CommitIdOptions {
        commit,
        git: git.as_ref(),
        files: &hashes,
        root,
        git_options: None,
    })
}

// ─── One file through its pack ──────────────────────────────────────────────────────────────────

/// Parse `source` as if it were file `path` and give the parsed file and its pack to `f`.
/// `language`: `None` takes it from the path. Panics when the language has no pack.
pub fn with_tree<T>(
    path: &str,
    source: &str,
    language: Option<FileLanguage>,
    f: impl FnOnce(&FileContext<'_>, &'static dyn LanguagePack) -> T,
) -> T {
    let language = language.unwrap_or_else(|| language_for_path(path));
    let pool = ParserPool::new();
    let parsed = parse_file(&pool, path, language, source)
        .expect("parse the snippet")
        .unwrap_or_else(|| panic!("no language pack for {language}"));
    f(&parsed.ctx(), parsed.pack)
}

/// Parse `source` as if it were file `path` and run its language pack: TypeScript's `extract(path, source)`.
pub fn extract(path: &str, source: &str) -> FileFacts {
    with_tree(path, source, None, |ctx, pack| {
        pack.extract(ctx).expect("the pack extracts the snippet")
    })
}

/// The symbols the index would hold for `facts` of the file `path` with text `source`.
pub fn symbols_of(path: &str, source: &str, facts: &FileFacts) -> Vec<IndexedSymbol> {
    let lines = xpl_core::split_lines(source);
    assemble_symbols(path, &lines, &facts.symbols)
        .entries
        .into_iter()
        .map(|entry| entry.symbol)
        .collect()
}

/// Symbols as `kind path startLine-endLine`, in index order: TypeScript's `symbolLines`, for one file.
pub fn symbol_lines(symbols: &[IndexedSymbol]) -> Vec<String> {
    symbols
        .iter()
        .map(|s| {
            format!(
                "{} {} {}-{}",
                s.kind, s.path, s.range.start_line, s.range.end_line
            )
        })
        .collect()
}

/// What a TypeScript pack returned from `extract`, as `tests/golden/facts.mts` wrote it, in the shape
/// `serde_json::to_value(&facts)` gives for the Rust facts: keys TypeScript writes and Rust leaves out are
/// taken away (`exports: []`, `warnings: []`, a flag that is `false`, a value that is `null`).
pub fn ts_facts(mut value: Value) -> Value {
    fn prune(value: &mut Value, top: bool) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(|item| prune(item, false)),
            Value::Object(map) => {
                let mut drop: Vec<String> = Vec::new();
                for (key, item) in map.iter_mut() {
                    let empty_list = top
                        && matches!(key.as_str(), "exports" | "warnings")
                        && item.as_array().is_some_and(Vec::is_empty);
                    let flag_off = matches!(
                        key.as_str(),
                        "anchorOnly" | "local" | "implicit" | "typeOnly" | "bare"
                    ) && *item == Value::Bool(false);
                    // pack-private data keeps its nulls
                    if empty_list || flag_off || (item.is_null() && key != "data") {
                        drop.push(key.clone());
                    } else if !(top && key == "data") {
                        prune(item, false);
                    }
                }
                for key in drop {
                    map.shift_remove(&key);
                }
            }
            _ => {}
        }
    }
    prune(&mut value, true);
    value
}

/// `value` with the keys of every object sorted, so that two values that differ only in key order are equal
/// under `assert_eq!` and print alike.
pub fn sorted_keys(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sorted_keys).collect()),
        Value::Object(map) => {
            let keys: BTreeSet<&String> = map.keys().collect();
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), sorted_keys(&map[key])))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

// ─── A provider's input ─────────────────────────────────────────────────────────────────────────

/// The plain fields of a `ProviderInput`. `symbols` may be left out of the JSON.
#[derive(Clone, Debug, Deserialize)]
pub struct InputData {
    pub root: String,
    pub languages: Vec<FileLanguage>,
    pub files: Vec<IndexedFile>,
    pub sources: Vec<ProviderSource>,
    #[serde(default)]
    pub symbols: Vec<IndexedSymbol>,
}

impl InputData {
    /// Sources and their `files` rows from `(path, text)` pairs, all of one language list.
    pub fn of(languages: &[FileLanguage], sources: &[(&str, &str)]) -> InputData {
        let sources: Vec<ProviderSource> = sources
            .iter()
            .map(|(path, text)| ProviderSource {
                path: path.to_string(),
                language: language_for_path(path),
                text: text.to_string(),
            })
            .collect();
        InputData {
            root: "/repo".to_string(),
            languages: languages.to_vec(),
            files: sources
                .iter()
                .map(|s| IndexedFile {
                    path: s.path.clone(),
                    language: s.language,
                    hash: xpl_core::hash_text(&s.text),
                    lines: xpl_core::split_lines(&s.text).len() as i64,
                })
                .collect(),
            sources,
            symbols: Vec::new(),
        }
    }

    /// Lend `f` the `ProviderInput` of these fields: an empty lookup, no classifier, a `read_text` that
    /// answers from the sources, warnings dropped.
    pub fn run<T>(&self, f: impl FnOnce(&ProviderInput<'_>) -> T) -> T {
        let lookup = SymbolLookup::new(&[]);
        let read_text = |path: &str| {
            self.sources
                .iter()
                .find(|s| s.path == path)
                .map(|s| s.text.clone())
        };
        f(&ProviderInput {
            signal: None,
            on_progress: None,
            extraction_cache: None,
            root: &self.root,
            languages: &self.languages,
            files: &self.files,
            lookup: &lookup,
            warn: &|_| {},
            classify: None,
            sources: &self.sources,
            symbols: &self.symbols,
            read_text: &read_text,
        })
    }
}

/// A language pack that is only what a report reads of one: an id, languages and capabilities. It extracts
/// nothing.
#[derive(Debug)]
pub struct TestPack {
    pub id: &'static str,
    pub languages: &'static [FileLanguage],
    pub capabilities: AnalysisCapabilities,
}

impl ConfigurationReader for TestPack {}

impl LanguagePack for TestPack {
    fn capabilities(&self) -> AnalysisCapabilities {
        self.capabilities.clone()
    }
    fn id(&self) -> &'static str {
        self.id
    }
    fn languages(&self) -> &'static [FileLanguage] {
        self.languages
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Json
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::File
    }
    fn refs(&self) -> PackRefs {
        PackRefs::None
    }
    fn extract(&self, _ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        Ok(FileFacts::default())
    }
    fn classify_site(
        &self,
        _ctx: &FileContext<'_>,
        _line: i64,
        _col: i64,
    ) -> Option<ClassifiedSite> {
        None
    }
    fn resolve_module(&self, _spec: &str, _from_file: &str, _repo: &dyn RepoView) -> Vec<FilePath> {
        Vec::new()
    }
}

// ─── Golden files ───────────────────────────────────────────────────────────────────────────────

/// The checkout this crate is in: where `fixtures/` and `packages/` are.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("the repository root")
}

/// `tests/golden/`.
pub fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// The JSON of `tests/golden/<name>`; `None` when the file is not there (a golden git ignores).
pub fn golden(name: &str) -> Option<Value> {
    let text = fs::read_to_string(golden_dir().join(name)).ok()?;
    Some(serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name}: {error}")))
}

/// The JSON of `tests/golden/<name>`, which must be there.
pub fn expected(name: &str) -> Value {
    golden(name)
        .unwrap_or_else(|| panic!("tests/golden/{name} is missing: run tests/golden/regenerate.sh"))
}

/// The files of the commit `tests/golden/cases.json` was made from (`git archive` of its `commit`), in a
/// fresh temporary directory: what `regenerate.sh` gave TypeScript. `None`, with a note on stderr, when this
/// clone does not hold that commit (a shallow clone); a test then has nothing to compare and returns.
pub fn pinned_checkout() -> Option<TempDir> {
    let commit = expected("cases.json")["commit"]
        .as_str()
        .expect("cases.json names its commit")
        .to_string();
    let root = repo_root();
    let known = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["cat-file", "-e", &format!("{commit}^{{commit}}")])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !known {
        eprintln!("skipped: commit {commit} of tests/golden/cases.json is not in this clone");
        return None;
    }
    let dir = empty_dir();
    let mut archive = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["archive", &commit])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("run git archive");
    let untar = Command::new("tar")
        .args(["-x", "-C", dir.path()])
        .stdin(archive.stdout.take().expect("the archive"))
        .status()
        .expect("run tar");
    assert!(archive.wait().expect("git archive").success() && untar.success());
    Some(dir)
}

/// The first 16 hex characters of the SHA-256 of `bytes`: how the golden files name a content.
pub fn short_sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ─── The syntax layer ───────────────────────────────────────────────────────────────────────────

/// The grammar `syntax-dump.mts` parses a file with: its language, and tsx for JavaScript.
pub fn dump_grammar(path: &str) -> Option<GrammarId> {
    match language_for_path(path) {
        FileLanguage::Text => None,
        FileLanguage::Javascript => Some(GrammarId::Tsx),
        language => GrammarId::parse(language.as_str()),
    }
}

fn fnv(text: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for unit in text.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(16_777_619);
    }
    format!("{h:x}")
}

fn node_id(node: Option<Node<'_>>) -> String {
    match node {
        Some(node) => format!(
            "{}-{}:{}",
            node.start_index(),
            node.end_index(),
            json_quote(node.kind())
        ),
        None => "-".to_string(),
    }
}

/// Every node of `source` parsed with `grammar`, one line per node: the text `dumpFile` of
/// `tests/golden/syntax-dump.mts` writes. Returns the number of nodes and the text.
pub fn syntax_dump(grammar: GrammarId, source: &str) -> (usize, String) {
    let mut parser = create_parser(grammar);
    let tree = SyntaxTree::parse(&mut parser, source).expect("a tree");
    let language = load_language(grammar);
    let fields: Vec<&str> = (1..=language.field_count())
        .map(|id| language.field_name_for_id(id as u16).expect("a field name"))
        .collect();
    let root = tree.root_node();
    let mut lines: Vec<String> = Vec::new();
    let mut stack = vec![(root, 0usize)];
    let mut i = 0usize;
    while let Some((node, depth)) = stack.pop() {
        let children = node.children();
        let named = node.named_children();
        let (start, end) = (node.start_position(), node.end_position());
        let flag = |on: bool, letter: char| if on { letter } else { '-' };
        let mut parts = vec![
            depth.to_string(),
            json_quote(node.kind()),
            format!("{}-{}", node.start_index(), node.end_index()),
            format!("{}:{}-{}:{}", start.row, start.column, end.row, end.column),
            format!(
                "{}{}{}{}",
                flag(node.is_named(), 'n'),
                flag(node.is_error(), 'e'),
                flag(node.is_missing(), 'm'),
                flag(node.has_error(), 'h')
            ),
            fnv(node.text()),
            format!("p={}", node_id(node.parent())),
            format!(
                "c={}/{}/{}",
                children.len(),
                named.len(),
                node.named_child_count()
            ),
            format!("s={}", node_id(node.next_sibling())),
            format!("l={}", node_id(node.last_named_child())),
            format!("c1={}", node_id(node.child(1))),
            format!("n0={}", node_id(node.named_child(0))),
        ];
        let mut probes: Vec<usize> = Vec::new();
        if i % 16 == 0 {
            probes.extend(1..=fields.len());
        } else if !fields.is_empty() {
            for k in 0..6 {
                let field = 1 + ((i + k) % fields.len());
                if !probes.contains(&field) {
                    probes.push(field);
                }
            }
        }
        for field in probes {
            let name = fields[field - 1];
            let one = node.child_for_field_name(name);
            let all = node.children_for_field_name(name);
            if one.is_some() || !all.is_empty() {
                let all: Vec<String> = all.into_iter().map(|n| node_id(Some(n))).collect();
                parts.push(format!("f:{name}={}|{}", node_id(one), all.join(",")));
            }
        }
        if i % 16 == 0 {
            parts.push(format!(
                "f?={}|{}",
                node_id(node.child_for_field_name("no_such_field")),
                node.children_for_field_name("no_such_field").len()
            ));
        }
        if i % 10 == 0 {
            parts.push(format!(
                "d={}",
                node_id(root.descendant_for_position(start, end))
            ));
            parts.push(format!(
                "d1={}",
                node_id(root.descendant_for_position(start, start))
            ));
        }
        if i % 50 == 0 {
            let mut kinds: Vec<&str> = vec![node.kind(), "identifier", "ERROR"];
            kinds.extend(children.iter().map(|c| c.kind()));
            let mut distinct: Vec<&str> = Vec::new();
            for kind in kinds {
                if !distinct.contains(&kind) {
                    distinct.push(kind);
                }
            }
            let found = node.descendants_of_type(&distinct);
            let starts: usize = found.iter().map(|d| d.start_index()).sum();
            let ends: usize = found.iter().map(|d| d.end_index()).sum();
            parts.push(format!(
                "t={}/{starts}/{ends}/{}/{}",
                found.len(),
                node_id(found.first().copied()),
                node_id(found.last().copied())
            ));
        }
        lines.push(parts.join(" "));
        for child in children.into_iter().rev() {
            stack.push((child, depth + 1));
        }
        i += 1;
    }
    if matches!(grammar, GrammarId::Rust | GrammarId::Ruby | GrammarId::Php) {
        let scm = repo_root().join(format!("packages/indexer/src/tags/{grammar}.scm"));
        let text = fs::read_to_string(scm).expect("the tags query");
        let query = Query::new(grammar, &text).expect("the tags query compiles");
        for m in query.matches(root) {
            let captures: Vec<String> = m
                .captures
                .iter()
                .map(|c| format!("{}={}", c.name, node_id(Some(c.node))))
                .collect();
            lines.push(format!("q {} {}", m.pattern_index, captures.join(" ")));
        }
    }
    (i, lines.join("\n") + "\n")
}

/// `syntax_dump` of the file at `abs`, read the way the indexer reads a source file.
pub fn syntax_dump_file(abs: &Path, grammar: GrammarId) -> (String, usize, String) {
    let bytes = fs::read(abs).unwrap_or_else(|error| panic!("{}: {error}", abs.display()));
    let (nodes, text) = syntax_dump(grammar, &read_utf8(&bytes));
    (short_sha(&bytes), nodes, short_sha(text.as_bytes()))
}

// ─── Deep input ─────────────────────────────────────────────────────────────────────────────────

/// Run `f` on a thread with the stack the CLI gives its work (`PACK_STACK_BYTES`). The threads of the test
/// runner have 2 MiB, which a recursive walk of a tree a few thousand levels deep overruns.
pub fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(PACK_STACK_BYTES)
        .spawn(f)
        .expect("start a thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

// ─── port/icfg: the config packs and the tags providers against TypeScript ──────────────────────
//
// `tests/golden/config-facts.mts` and `provider-facts.mts` write what TypeScript gives for the files below a
// directory; the two functions here run the Rust code on the same files and compare, file by file.

use std::cell::RefCell;
use std::collections::HashSet;

use serde_json::json;
use xpl_indexer::providers::IndexProvider;
use xpl_indexer::syntax_errors::{find_syntax_errors, significant_syntax_errors};

/// What a comparison with a golden file covered.
#[derive(Debug, Default)]
pub struct Compared {
    /// Files compared.
    pub files: usize,
    /// Of them, files that gave what TypeScript gave.
    pub equal: usize,
    /// Files left out: not there, or not the bytes the golden file was made from.
    pub changed: usize,
    /// One line per file or project that differs.
    pub differences: Vec<String>,
}

/// Where two JSON values first differ: the path, then the two values there, cut short.
pub fn first_difference(expected: &Value, actual: &Value) -> Option<String> {
    fn short(value: &Value) -> String {
        let text = value.to_string();
        match text.char_indices().nth(160) {
            Some((cut, _)) => format!("{}…", &text[..cut]),
            None => text,
        }
    }
    fn walk(path: &str, expected: &Value, actual: &Value) -> Option<String> {
        match (expected, actual) {
            (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
                .iter()
                .zip(b)
                .enumerate()
                .find_map(|(i, (a, b))| walk(&format!("{path}/{i}"), a, b)),
            (Value::Object(a), Value::Object(b))
                if a.len() == b.len() && a.keys().all(|key| b.contains_key(key)) =>
            {
                a.iter()
                    .find_map(|(key, a)| walk(&format!("{path}/{key}"), a, &b[key]))
            }
            _ if expected == actual => None,
            _ => Some(format!(
                "at {path}: TypeScript {} Rust {}",
                short(expected),
                short(actual)
            )),
        }
    }
    walk("", expected, actual)
}

/// Run the Rust pack of every file `golden` names (the output of `config-facts.mts` for `dir`) and compare:
/// the pack, its facts or its error, and the lines of the syntax errors that count.
pub fn compare_config_facts(dir: &Path, golden: &Value) -> Compared {
    let pool = ParserPool::new();
    let mut out = Compared::default();
    for (path, row) in golden.as_object().expect("a golden object") {
        let bytes = fs::read(dir.join(path)).unwrap_or_default();
        if row["sha"] != short_sha(&bytes) {
            out.changed += 1;
            continue;
        }
        out.files += 1;
        let text = read_utf8(&bytes);
        let language = FileLanguage::parse(row["language"].as_str().unwrap_or_default())
            .expect("a file language");
        let parsed = parse_file(&pool, path, language, &text)
            .unwrap_or_else(|error| panic!("{path}: {error}"))
            .unwrap_or_else(|| panic!("{path}: no pack"));
        let ctx = parsed.ctx();
        let errors = significant_syntax_errors(
            path,
            &find_syntax_errors(ctx.tree.root_node(), Some(parsed.pack)),
        );
        let (key, result) = match parsed.pack.extract(&ctx) {
            Ok(facts) => (
                "facts",
                serde_json::to_value(&facts).expect("facts as JSON"),
            ),
            Err(error) => ("error", json!(error.message)),
        };
        let actual = json!({
            "language": language,
            "pack": parsed.pack.id(),
            "sha": row["sha"],
            key: result,
            "errorLines": errors.map(|errors| errors.lines),
        });
        let mut expected = row.clone();
        if let Some(facts) = expected.get_mut("facts") {
            *facts = ts_facts(facts.take());
        }
        match first_difference(&expected, &actual) {
            None => out.equal += 1,
            Some(difference) => out.differences.push(format!("{path} {difference}")),
        }
    }
    out
}

/// Run the Rust tags providers on every project `golden` names (the output of `provider-facts.mts` for
/// `dir`) and compare: the output or the error of each provider, and its warnings. The analysis reports are
/// compared as text, because the order of their keys goes into the index.
///
/// Call it inside [`on_big_stack`]: the Rust provider walks a tree with recursion.
pub fn compare_provider_facts(dir: &Path, golden: &Value) -> Compared {
    use xpl_indexer::tags;
    let providers = [
        tags::rust::provider(),
        tags::ruby::provider(),
        tags::php::provider(),
    ];
    let mut out = Compared::default();
    for (project, row) in golden.as_object().expect("a golden object") {
        let root = dir.join(project);
        let listed = row["files"].as_array().expect("the files of a project");
        let mut sources: Vec<ProviderSource> = Vec::new();
        for file in listed {
            let path = file[0].as_str().expect("a path");
            let bytes = fs::read(root.join(path)).unwrap_or_default();
            if file[2] != short_sha(&bytes) {
                break;
            }
            sources.push(ProviderSource {
                path: path.to_string(),
                language: FileLanguage::parse(file[1].as_str().unwrap_or_default())
                    .expect("a file language"),
                text: read_utf8(&bytes),
            });
        }
        let of = |provider: &tags::TagsProvider| -> Vec<&ProviderSource> {
            sources
                .iter()
                .filter(|source| provider.languages().contains(&source.language))
                .collect()
        };
        if sources.len() != listed.len() {
            out.changed += providers.iter().map(|p| of(p).len()).sum::<usize>();
            continue;
        }
        let mut ran = serde_json::Map::new();
        for provider in &providers {
            let files = of(provider);
            if files.is_empty() {
                continue;
            }
            let warnings: RefCell<Vec<String>> = RefCell::new(Vec::new());
            let input = InputData {
                root: root.to_string_lossy().into_owned(),
                languages: provider.languages().to_vec(),
                files: Vec::new(),
                sources: sources.clone(),
                symbols: Vec::new(),
            };
            let result = input.run(|input| {
                provider.analyze(&ProviderInput {
                    warn: &|message| warnings.borrow_mut().push(message.to_string()),
                    read_text: &|_| None,
                    ..*input
                })
            });
            let actual = match &result {
                Ok(output) => json!({ "output": output, "warnings": warnings }),
                Err(error) => json!({ "error": error.message, "warnings": warnings }),
            };
            let expected = &row["providers"][provider.id()];
            let text = |value: &Value| value["output"]["analysis"].to_string();
            let keys = |value: &Value| -> Vec<String> {
                value["output"]["sourceHashes"]
                    .as_object()
                    .map(|hashes| hashes.keys().cloned().collect())
                    .unwrap_or_default()
            };
            let difference = first_difference(expected, &actual)
                .or_else(|| {
                    (text(expected) != text(&actual)).then(|| "the analysis key order".to_string())
                })
                .or_else(|| {
                    (keys(expected) != keys(&actual)).then(|| "the sourceHashes order".to_string())
                });
            out.files += files.len();
            match difference {
                None => out.equal += files.len(),
                Some(difference) => {
                    // the files whose own facts are equal all the same
                    let own = |value: &Value, path: &str| -> Value {
                        let facts = |list: &str| -> Vec<Value> {
                            value["output"][list]
                                .as_array()
                                .map(|items| {
                                    items
                                        .iter()
                                        .filter(|item| item["file"] == path)
                                        .cloned()
                                        .collect()
                                })
                                .unwrap_or_default()
                        };
                        json!([
                            facts("declarations"),
                            facts("relationships"),
                            value["output"]["sourceHashes"][path]
                        ])
                    };
                    let unequal: Vec<&str> = files
                        .iter()
                        .map(|source| source.path.as_str())
                        .filter(|path| result.is_err() || own(expected, path) != own(&actual, path))
                        .collect();
                    out.equal += files.len() - unequal.len();
                    out.differences.push(format!(
                        "{project} {} {difference}; files that differ: {unequal:?}",
                        provider.id()
                    ));
                }
            }
            ran.insert(provider.id().to_string(), Value::Null);
        }
        let expected_ids: Vec<&String> = row["providers"]
            .as_object()
            .map(|providers| providers.keys().collect())
            .unwrap_or_default();
        if expected_ids != ran.keys().collect::<Vec<_>>() {
            out.differences.push(format!(
                "{project}: TypeScript ran {expected_ids:?}, Rust ran {:?}",
                ran.keys().collect::<Vec<_>>()
            ));
        }
    }
    out
}

/// What [`index_tags`] gives: the part of an index the tags providers fill, the warnings, and what the
/// extraction cache did.
pub struct TagsIndex {
    pub index: xpl_core::SymbolIndex,
    pub warnings: Vec<String>,
    pub extraction: xpl_indexer::extraction_cache::ExtractionReport,
}

/// `compareRefs` of `build.ts`: the order `buildIndex` leaves the references in.
fn compare_refs(a: &xpl_core::Reference, b: &xpl_core::Reference) -> std::cmp::Ordering {
    let file = |id: &str| id.split('#').next().unwrap_or_default().to_string();
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    units(&file(&a.from))
        .cmp(&units(&file(&b.from)))
        .then(a.site.start_line.cmp(&b.site.start_line))
        .then(
            a.site
                .start_col
                .unwrap_or(0)
                .cmp(&b.site.start_col.unwrap_or(0)),
        )
        .then(a.site.end_line.cmp(&b.site.end_line))
        .then(
            a.site
                .end_col
                .unwrap_or(0)
                .cmp(&b.site.end_col.unwrap_or(0)),
        )
        .then(units(a.kind.as_str()).cmp(&units(b.kind.as_str())))
        .then(units(&a.from).cmp(&units(&b.from)))
        .then(units(&a.to).cmp(&units(&b.to)))
}

/// What `buildIndex({ root, precise: "off" })` does with the tags providers, for the tests ported from
/// `rust-tags`, `ruby-tags` and `php-tags.test.ts`: the files of `root` as discovery gives them; then each
/// provider (rust, ruby, php) with the languages that are present, `normalize_provider`, `merge_provider`,
/// and a warning in the build's words when a provider fails; at the end the references in the build's order.
///
/// It is not `build_index`: no `TreeSitterProvider` runs (so no "files" report in `analysis`, and nothing for
/// a `Cargo.toml`), and `commit`, `tool` and `languages` stay empty. `cache` is false for a fixture: the
/// extraction cache writes below `root`.
pub fn index_tags(root: &str, cache: bool) -> TagsIndex {
    use xpl_indexer::extraction_cache::ExtractionCache;
    use xpl_indexer::providers::{merge_provider, normalize_provider, MergedFacts, PreviousFacts};
    use xpl_indexer::tags;
    let root = root.to_string();
    // the providers walk a tree with recursion
    on_big_stack(move || {
        let options = DiscoverOptions {
            git: Some(detect_git(&root, None)),
            ..DiscoverOptions::default()
        };
        let discovery = discover_files(&root, &options).expect("discovery");
        let sources: Vec<ProviderSource> = discovery
            .files
            .iter()
            .filter_map(|file| {
                Some(ProviderSource {
                    path: file.path.clone(),
                    language: file.language,
                    text: read_source(file).ok()?,
                })
            })
            .collect();
        let files: Vec<IndexedFile> = sources
            .iter()
            .map(|source| {
                let lines = xpl_core::split_lines(&source.text);
                IndexedFile {
                    path: source.path.clone(),
                    language: source.language,
                    hash: FileHasher::new(&lines).hash_file(),
                    lines: lines.len() as i64,
                }
            })
            .collect();
        let cache = ExtractionCache::new(&root, cache);
        let warnings: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let read_text = |path: &str| {
            sources
                .iter()
                .find(|source| source.path == path)
                .map(|source| source.text.clone())
        };
        let mut facts = MergedFacts {
            entries: Vec::new(),
            refs: Vec::new(),
            providers: Vec::new(),
        };
        let mut analysis = Vec::new();
        for provider in [
            tags::rust::provider(),
            tags::ruby::provider(),
            tags::php::provider(),
        ] {
            let languages: Vec<FileLanguage> = provider
                .languages()
                .iter()
                .copied()
                .filter(|language| files.iter().any(|file| file.language == *language))
                .collect();
            if languages.is_empty() {
                continue;
            }
            let symbols: Vec<IndexedSymbol> = facts
                .entries
                .iter()
                .map(|entry| IndexedSymbol {
                    range: entry.span.into(),
                    ..entry.symbol.clone()
                })
                .collect();
            let lookup = SymbolLookup::new(&facts.entries);
            let input = ProviderInput {
                signal: None,
                on_progress: None,
                extraction_cache: Some(&cache),
                root: &root,
                languages: &languages,
                files: &files,
                lookup: &lookup,
                warn: &|message| warnings.borrow_mut().push(message.to_string()),
                classify: None,
                sources: &sources,
                symbols: &symbols,
                read_text: &read_text,
            };
            let normalized = provider
                .analyze(&input)
                .and_then(|output| normalize_provider(&input, &output));
            match normalized {
                Ok(normalized) => {
                    let previous = PreviousFacts {
                        entries: &facts.entries,
                        refs: &facts.refs,
                        providers: &facts.providers,
                    };
                    let merged = merge_provider(&previous, &normalized, &HashSet::new());
                    facts = merged;
                    analysis.extend(normalized.analysis);
                }
                Err(error) => warnings.borrow_mut().push(format!(
                    "syntax provider \"{}\" failed ({}); previous checked facts remain",
                    provider.id(),
                    error.message
                )),
            }
        }
        facts.refs.sort_by(compare_refs);
        TagsIndex {
            index: xpl_core::SymbolIndex {
                schema: xpl_core::INDEX_SCHEMA.to_string(),
                root: Some(root.clone()),
                files,
                symbols: facts
                    .entries
                    .into_iter()
                    .map(|entry| entry.symbol)
                    .collect(),
                refs: facts.refs,
                providers: Some(facts.providers),
                analysis: Some(analysis),
                ..xpl_core::SymbolIndex::default()
            },
            warnings: warnings.into_inner(),
            extraction: cache.report(),
        }
    })
}

/// `indexFiles` of `helpers.ts`, as far as [`index_tags`] goes: write `files` to a fresh directory and index
/// it.
pub fn index_tags_files(files: &[(&str, &str)]) -> (TagsIndex, TempDir) {
    let dir = make_dir(files);
    let indexed = index_tags(dir.path(), true);
    (indexed, dir)
}

/// `items.map(row)` as JSON, to compare with the literal of a TypeScript test.
pub fn rows<T>(items: &[T], row: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(row).collect())
}
