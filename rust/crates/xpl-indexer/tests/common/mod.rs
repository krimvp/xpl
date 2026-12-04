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

// ─── Added with the Python pack (port/ipy) ──────────────────────────────────────────────────────

/// `classify_site` at the start of each site of `facts`: the `classified` rows `tests/golden/facts.mts`
/// writes, `[line, col, <ClassifiedSite or null>]`.
pub fn classified_at_sites(
    ctx: &FileContext<'_>,
    pack: &dyn LanguagePack,
    facts: &FileFacts,
) -> Vec<Value> {
    facts
        .sites
        .iter()
        .map(|site| {
            let (line, col) = (site.site.start_line, site.site.start_col);
            let classified = pack.classify_site(ctx, line, col);
            serde_json::json!([line, col, classified])
        })
        .collect()
}

/// `classify_site` at every column of every line, from 1 to one past the end: the `classified` rows
/// `tests/golden/python/extra.mts` writes. A row is a run of columns of one line with the same answer,
/// `[line, fromCol, toCol, kind, startLine, startCol, endLine, endCol, bare]`; positions without a site have
/// no row.
pub fn classified_everywhere(ctx: &FileContext<'_>, pack: &dyn LanguagePack) -> Vec<Value> {
    let mut rows = Vec::new();
    for (index, text) in ctx.lines.iter().enumerate() {
        let line = index as i64 + 1;
        let mut run: Option<(Option<ClassifiedSite>, i64, i64)> = None;
        let mut flush = |run: &Option<(Option<ClassifiedSite>, i64, i64)>| {
            if let Some((Some(c), from, to)) = run {
                rows.push(serde_json::json!([
                    line,
                    from,
                    to,
                    c.kind,
                    c.site.start_line,
                    c.site.start_col,
                    c.site.end_line,
                    c.site.end_col,
                    c.bare
                ]));
            }
        };
        for col in 1..=xpl_core::util::utf16_len(text) as i64 + 1 {
            let answer = pack.classify_site(ctx, line, col);
            match &mut run {
                Some((same, _, to)) if *same == answer => *to = col,
                _ => {
                    flush(&run);
                    run = Some((answer, col, col));
                }
            }
        }
        flush(&run);
    }
    rows
}

// ─── The Go and Java packs ──────────────────────────────────────────────────────────────────────

/// What tests/go_*.rs and tests/java_pack.rs share: the small functions each of TypeScript's `go-*.test.ts`
/// declares for itself. They are in a module of their own so that names like `src` and `covered` cannot meet
/// those of another pack's tests.
pub mod go_java {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    use indexmap::IndexSet;
    use xpl_core::util::{js_slice, utf16_len};
    use xpl_core::FilePath;
    use xpl_indexer::languages::types::{PackCache, RepoView, SiteDraft, Span, TypeFact};

    /// `src(...lines)`: the lines, each ended by a newline.
    pub fn src(lines: &[&str]) -> String {
        lines.join("\n") + "\n"
    }

    /// The source text a span covers (1-based inclusive lines and columns); newlines are shown as ⏎.
    pub fn covered(source: &str, s: &Span) -> String {
        let lines: Vec<&str> = source.split('\n').collect();
        let mut out: Vec<&str> = Vec::new();
        for line in s.start_line..=s.end_line {
            let text = usize::try_from(line - 1)
                .ok()
                .and_then(|i| lines.get(i))
                .copied()
                .unwrap_or("");
            let from = if line == s.start_line {
                s.start_col - 1
            } else {
                0
            };
            let to = (line == s.end_line).then_some(s.end_col);
            out.push(js_slice(text, from, to));
        }
        out.join("⏎")
    }

    /// 1-based line and column of the `«…»` marked position inside `context`, located in `source`.
    pub fn locate(source: &str, context: &str) -> (i64, i64) {
        let plain = context.replace(['«', '»'], "");
        let index = source
            .find(&plain)
            .unwrap_or_else(|| panic!("context not found: {plain}"));
        assert!(
            !source[index + 1..].contains(&plain),
            "context is ambiguous: {plain}"
        );
        let before = format!(
            "{}{}",
            &source[..index],
            &context[..context.find('«').expect("a marked position")]
        );
        let lines: Vec<&str> = before.split('\n').collect();
        (
            lines.len() as i64,
            utf16_len(lines[lines.len() - 1]) as i64 + 1,
        )
    }

    /// `kind qualifier.name «covered text»` of a site.
    pub fn show(source: &str, s: &SiteDraft) -> String {
        format!(
            "{} {} «{}»",
            s.kind,
            dotted(&s.qualifier, &s.name),
            covered(source, &s.site)
        )
    }

    /// `[...qualifier, name].join(".")`.
    pub fn dotted(qualifier: &[String], name: &str) -> String {
        qualifier
            .iter()
            .map(String::as_str)
            .chain([name])
            .collect::<Vec<_>>()
            .join(".")
    }

    /// The sites of `source` as the file `a.go`, shown with [`show`]; `kinds` empty takes every kind.
    pub fn sites_of(source: &str, kinds: &[&str]) -> Vec<String> {
        super::extract("a.go", source)
            .sites
            .iter()
            .filter(|s| kinds.is_empty() || kinds.contains(&s.kind.as_str()))
            .map(|s| show(source, s))
            .collect()
    }

    /// `kind scope::name type=… init=… chain=…` of a type fact.
    pub fn fact(f: &TypeFact) -> String {
        let mut out = format!("{} {}::{}", f.kind, f.scope_path, f.name);
        if let Some(type_name) = &f.type_name {
            out += &format!(" type={type_name}");
        }
        if let Some(init) = &f.init_call {
            out += &format!(" init={}()", dotted(&init.qualifier, &init.name));
        }
        if let Some(chain) = &f.init_chain {
            out += &format!(" chain={}", chain.join("."));
        }
        out
    }

    /// The type facts of `source` as the file `a.go`, shown with [`fact`]; `kinds` empty takes every kind.
    pub fn facts_of(source: &str, kinds: &[&str]) -> Vec<String> {
        super::extract("a.go", source)
            .type_facts
            .iter()
            .filter(|f| kinds.is_empty() || kinds.contains(&f.kind.as_str()))
            .map(fact)
            .collect()
    }

    /// A repo view over `files` (path -> text), which records the paths it was asked to read: `repoOf` of
    /// `go-modules.test.ts`.
    pub struct MapRepo {
        files: IndexSet<FilePath>,
        texts: BTreeMap<String, String>,
        dirs: BTreeMap<String, Vec<FilePath>>,
        pub reads: RefCell<Vec<String>>,
        cache: PackCache,
    }

    impl MapRepo {
        pub fn new(files: &[(&str, &str)]) -> MapRepo {
            let texts: BTreeMap<String, String> = files
                .iter()
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect();
            // `Object.keys(files).sort()`: the paths here are ASCII, where byte order is UTF-16 order.
            let paths: Vec<FilePath> = texts.keys().cloned().collect();
            let mut dirs: BTreeMap<String, Vec<FilePath>> = BTreeMap::new();
            for path in &paths {
                let dir = path.rfind('/').map_or("", |slash| &path[..slash]);
                dirs.entry(dir.to_string()).or_default().push(path.clone());
            }
            MapRepo {
                files: paths.into_iter().collect(),
                texts,
                dirs,
                reads: RefCell::new(Vec::new()),
                cache: PackCache::default(),
            }
        }
    }

    impl RepoView for MapRepo {
        fn root(&self) -> &str {
            "/repo"
        }

        fn files(&self) -> &IndexSet<FilePath> {
            &self.files
        }

        fn files_in_dir(&self, dir: &str) -> &[FilePath] {
            self.dirs
                .get(if dir == "." { "" } else { dir })
                .map_or(&[], Vec::as_slice)
        }

        fn read_text(&self, path: &str) -> Option<Rc<str>> {
            self.reads.borrow_mut().push(path.to_string());
            self.texts.get(path).map(|text| Rc::from(text.as_str()))
        }

        fn cache(&self) -> &PackCache {
            &self.cache
        }
    }
}

// ─── The seam of the resolver, the HTTP pass and the resource pass ──────────────────────────────
// Added with the port of `resolve/heuristic.rs`, `http.rs` and `resources.rs`. Until the language packs and
// `build.rs` are ported, the tests of those three run them on what TypeScript handed its own
// (`tests/golden/seam-wrap.mts` says what a recording holds).

use std::collections::HashMap;
use std::sync::OnceLock;

use xpl_core::{split_lines, Reference, ResourceReference};
use xpl_indexer::http::{collect_http_sites, resolve_requests, HttpSites};
use xpl_indexer::languages::types::{ExportFact, ImportBinding, SiteDraft, TypeFact};
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::resolve::heuristic::{resolve_heuristic, ResolverFile, ResolverInput};
use xpl_indexer::resources::{collect_resource_sites, resolve_resources, ResourceSite};
use xpl_indexer::symbols::SymbolEntry;

/// A language pack that answers what TypeScript's pack answered while the recording was made. It panics on
/// a question the recording does not hold: the port then asked something TypeScript never asks.
#[derive(Debug, Deserialize)]
pub struct RecordedPack {
    #[serde(skip, default)]
    pub id: &'static str,
    #[serde(rename = "packageScope")]
    pub package_scope: PackageScope,
    #[serde(rename = "importsReexport")]
    pub imports_reexport: bool,
    /// The optional methods TypeScript's pack has.
    pub has: Vec<String>,
    #[serde(skip, default)]
    pub answers: RecordedAnswers,
    /// The paths TypeScript's pack read through the repository view. This pack reads them again when it is
    /// asked for a module, for a caller that notes what a pack reads (the resolution experiment).
    #[serde(skip, default)]
    pub reads: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedAnswers {
    /// By `<from>\0<spec>`.
    pub resolve_module: HashMap<String, Vec<FilePath>>,
    pub package_name: HashMap<String, String>,
    pub off_by_default: HashMap<String, bool>,
    /// By `<module>\0<name>`.
    pub submodule_spec: HashMap<String, Option<String>>,
}

impl RecordedPack {
    fn answer<'a, T>(&self, method: &str, answers: &'a HashMap<String, T>, key: String) -> &'a T {
        answers.get(&key).unwrap_or_else(|| {
            panic!(
                "the recording holds no answer of the {} pack for {method}({})",
                self.id,
                key.replace('\0', ", ")
            )
        })
    }
}

impl ConfigurationReader for RecordedPack {}

impl LanguagePack for RecordedPack {
    fn capabilities(&self) -> AnalysisCapabilities {
        AnalysisCapabilities::new()
    }
    fn id(&self) -> &'static str {
        self.id
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Json
    }
    fn package_scope(&self) -> PackageScope {
        self.package_scope
    }
    fn package_name(&self, file: &str, _repo: &dyn RepoView) -> String {
        self.answer("packageName", &self.answers.package_name, file.to_string())
            .clone()
    }
    fn imports_reexport(&self) -> bool {
        self.imports_reexport
    }
    fn off_by_default(&self, path: &str, _repo: &dyn RepoView) -> bool {
        self.has.iter().any(|name| name == "offByDefault")
            && *self.answer(
                "offByDefault",
                &self.answers.off_by_default,
                path.to_string(),
            )
    }
    fn refs(&self) -> PackRefs {
        PackRefs::Heuristic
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
    fn resolve_module(&self, spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
        for path in &self.reads {
            repo.read_text(path);
        }
        let key = format!("{from_file}\0{spec}");
        self.answer("resolveModule", &self.answers.resolve_module, key)
            .clone()
    }
    fn submodule_spec(&self, module: &str, name: &str) -> Option<String> {
        if !self.has.iter().any(|name| name == "submoduleSpec") {
            return None;
        }
        let key = format!("{module}\0{name}");
        self.answer("submoduleSpec", &self.answers.submodule_spec, key)
            .clone()
    }
}

#[derive(Deserialize)]
struct SeamFile {
    path: FilePath,
    language: FileLanguage,
    pack: String,
    sites: Vec<SiteDraft>,
    imports: Vec<ImportBinding>,
    #[serde(rename = "typeFacts")]
    type_facts: Vec<TypeFact>,
    exports: Vec<ExportFact>,
}

/// What a recording was compared on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeamCounts {
    /// Sites, import bindings and re-exports the resolver was given.
    pub resolver_inputs: usize,
    /// References the resolver gave, each equal to TypeScript's at the same place.
    pub resolver_refs: usize,
    pub name_matches: usize,
    /// Files the two collectors read, and the routes, requests, mounts and resource sites they gave.
    pub collected_files: usize,
    pub http_sites: usize,
    pub resource_sites: usize,
    pub request_refs: usize,
    pub resource_refs: usize,
}

impl std::ops::AddAssign for SeamCounts {
    fn add_assign(&mut self, other: SeamCounts) {
        self.resolver_inputs += other.resolver_inputs;
        self.resolver_refs += other.resolver_refs;
        self.name_matches += other.name_matches;
        self.collected_files += other.collected_files;
        self.http_sites += other.http_sites;
        self.resource_sites += other.resource_sites;
        self.request_refs += other.request_refs;
        self.resource_refs += other.resource_refs;
    }
}

fn seam_table<T: serde::de::DeserializeOwned>(recording: &Value, at: &Value, what: &str) -> T {
    let Some(at) = at.as_u64() else {
        // `null`: the function returns before it reads this argument
        return serde_json::from_value(Value::Array(Vec::new())).expect("an empty list");
    };
    T::deserialize(&recording["tables"][at as usize])
        .unwrap_or_else(|error| panic!("{what} of the recording: {error}"))
}

/// The first place two lists differ, for a failure a person can read.
pub fn assert_same_list(what: &str, ours: &Value, theirs: &Value) {
    if ours == theirs {
        return;
    }
    let empty = Vec::new();
    let (a, b) = (
        ours.as_array().unwrap_or(&empty),
        theirs.as_array().unwrap_or(&empty),
    );
    let at = (0..a.len().max(b.len()))
        .find(|&i| a.get(i) != b.get(i))
        .unwrap_or(0);
    panic!(
        "{what}: {} here, {} in TypeScript; they differ at {at}:\n  here:       {}\n  TypeScript: {}",
        a.len(),
        b.len(),
        a.get(at).map_or("(nothing)".to_string(), Value::to_string),
        b.get(at).map_or("(nothing)".to_string(), Value::to_string),
    );
}

pub fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("a value that is JSON")
}

/// The grammar TypeScript's packs parse a language with, for the languages the collectors read.
fn seam_grammar(language: FileLanguage) -> GrammarId {
    match language {
        FileLanguage::Typescript => GrammarId::Typescript,
        FileLanguage::Tsx | FileLanguage::Javascript => GrammarId::Tsx,
        FileLanguage::Python => GrammarId::Python,
        FileLanguage::Go => GrammarId::Go,
        _ => GrammarId::Json,
    }
}

/// The files and entries one `resolver` note of a recording holds, with packs that answer what TypeScript's
/// answered and read `reads` again.
pub fn seam_resolver_input(
    recording: &Value,
    note: &Value,
    reads: &[String],
) -> (Vec<ResolverFile>, Vec<SymbolEntry>) {
    let facts: Vec<SeamFile> = seam_table(recording, &note["files"], "the resolver files");
    let entries: Vec<SymbolEntry> = seam_table(recording, &note["entries"], "the entries");
    let mut packs: HashMap<String, &'static RecordedPack> = HashMap::new();
    for (id, pack) in note["packs"].as_object().expect("the packs") {
        let mut pack = RecordedPack::deserialize(pack).expect("a recorded pack");
        pack.id = Box::leak(id.clone().into_boxed_str());
        pack.answers = RecordedAnswers::deserialize(&note["answers"][id]).expect("the answers");
        pack.reads = reads.to_vec();
        packs.insert(id.clone(), Box::leak(Box::new(pack)));
    }
    let files = facts
        .into_iter()
        .map(|file| ResolverFile {
            pack: packs[&file.pack],
            path: file.path,
            language: file.language,
            sites: file.sites,
            imports: file.imports,
            type_facts: file.type_facts,
            exports: file.exports,
            data: None,
        })
        .collect();
    (files, entries)
}

/// Run the port on everything `name`d recording holds and compare each answer with TypeScript's: the
/// references of `resolve_heuristic` in order (and what `on_name_match` was told), `collect_http_sites` and
/// `collect_resource_sites` of every file, `resolve_requests` and `resolve_resources`. Panics at the first
/// difference.
pub fn check_seam_recording(name: &str, recording: &Value) -> SeamCounts {
    let mut counts = SeamCounts::default();
    let list = |key: &str| recording[key].as_array().cloned().unwrap_or_default();

    for note in list("resolver") {
        let (files, entries) = seam_resolver_input(recording, &note, &[]);
        let resolve_files: Option<std::collections::HashSet<FilePath>> =
            Option::deserialize(&note["resolveFiles"]).expect("resolveFiles");
        let lookup = SymbolLookup::new(&entries);
        let repo = SourceRepoView::new("/recorded", &[], None);
        let told = std::cell::RefCell::new(Vec::new());
        let on_name_match = |event: xpl_indexer::NameMatchEvent<'_>| {
            told.borrow_mut().push(serde_json::json!({
                "file": event.file,
                "receiver": event.receiver,
                "member": event.member,
                "target": event.target.id,
            }));
        };
        let result = resolve_heuristic(&ResolverInput {
            files: &files,
            resolve_files: resolve_files.as_ref(),
            entries: &entries,
            lookup: &lookup,
            repo: &repo,
            on_name_match: Some(&on_name_match),
        });
        for file in &files {
            counts.resolver_inputs += file.sites.len() + file.imports.len() + file.exports.len();
        }
        match result {
            Err(error) => assert_eq!(
                Value::String(error.to_string()),
                note["error"],
                "{name}: the resolver failed"
            ),
            Ok(refs) => {
                assert!(
                    note["error"].is_null(),
                    "{name}: TypeScript failed: {}",
                    note["error"]
                );
                let theirs = &recording["tables"][note["refs"].as_u64().expect("refs") as usize];
                assert_same_list(&format!("{name}: references"), &to_json(&refs), theirs);
                assert_same_list(
                    &format!("{name}: name matches"),
                    &Value::Array(told.into_inner()),
                    &note["nameMatches"],
                );
                counts.resolver_refs += refs.len();
                counts.name_matches += note["nameMatches"].as_array().map_or(0, Vec::len);
            }
        }
    }

    let pool = ParserPool::new();
    for note in list("files") {
        let path = note["path"].as_str().expect("a path");
        let language = FileLanguage::deserialize(&note["language"]).expect("a language");
        // a language the collectors do not read: they answer before they look at the tree
        let source = note["source"].as_str().unwrap_or("");
        let tree = pool
            .parse(seam_grammar(language), source)
            .unwrap_or_else(|error| panic!("{name}: {path}: {error}"));
        let lines = split_lines(source);
        let ctx = FileContext {
            file: path,
            language,
            source,
            lines: &lines,
            tree: &tree,
        };
        let http = collect_http_sites(&ctx);
        assert_eq!(to_json(&http), note["http"], "{name}: HTTP sites of {path}");
        let resources = collect_resource_sites(&ctx);
        assert_same_list(
            &format!("{name}: resource sites of {path}"),
            &to_json(&resources),
            &note["resources"],
        );
        counts.collected_files += 1;
        counts.http_sites += http.map_or(0, |s| s.routes.len() + s.requests.len() + s.mounts.len());
        counts.resource_sites += resources.len();
    }

    for note in list("requests") {
        let sites = Vec::<HttpSites>::deserialize(&note["sites"]).expect("HTTP sites");
        let entries: Vec<SymbolEntry> = seam_table(recording, &note["entries"], "the entries");
        let refs: Vec<Reference> = seam_table(recording, &note["refs"], "the references");
        match resolve_requests(&sites, &entries, &refs) {
            Err(error) => assert_eq!(
                Value::String(error.to_string()),
                note["error"],
                "{name}: resolve_requests failed"
            ),
            Ok(out) => {
                assert_same_list(
                    &format!("{name}: request references"),
                    &to_json(&out),
                    &note["out"],
                );
                counts.request_refs += out.len();
            }
        }
    }

    for note in list("resources") {
        let sites = Vec::<ResourceSite>::deserialize(&note["sites"]).expect("resource sites");
        let files: Vec<FilePath> = seam_table(recording, &note["files"], "the file list");
        let entries: Vec<SymbolEntry> = seam_table(recording, &note["entries"], "the entries");
        let out = resolve_resources(&sites, &files, &entries);
        assert_same_list(
            &format!("{name}: resource references"),
            &to_json(&out),
            &note["out"],
        );
        counts.resource_refs += out.len();
    }
    counts
}

/// What TypeScript's index held for the files of one `indexFiles` call of its unit tests.
pub struct SeamCase {
    /// `index.refs`.
    pub refs: Vec<Reference>,
    /// `index.resources ?? []`.
    pub resources: Vec<ResourceReference>,
    pub counts: SeamCounts,
}

impl SeamCase {
    /// `refTriples(index, kind)`: `from -> to (kind)` of the references, of one kind when given.
    pub fn ref_triples(&self, kind: Option<&str>) -> Vec<String> {
        self.refs
            .iter()
            .filter(|r| kind.is_none_or(|kind| r.kind.as_str() == kind))
            .map(|r| format!("{} -> {} ({})", r.from, r.to, r.kind.as_str()))
            .collect()
    }

    /// `hasRef(index, from, to, kind)`.
    pub fn has_ref(&self, from: &str, to: &str, kind: Option<&str>) -> bool {
        self.refs.iter().any(|r| {
            r.from == from && r.to == to && kind.is_none_or(|kind| r.kind.as_str() == kind)
        })
    }
}

/// Stands in for `indexFiles(files)` of a ported unit test until `build_index` is ported.
///
/// `tests/golden/seam-cases.mts` ran the TypeScript test and kept, for these very files (the key is a hash of
/// their paths and texts, so a literal that was copied wrongly finds no case), what the resolver, the HTTP
/// pass and the resource pass were given. This runs the port on that input and fails where an answer differs
/// from TypeScript's (`check_seam_recording`). It returns the references and resources of TypeScript's index:
/// what the port gave was just found equal at the seam, and the steps between the seam and the index (the
/// language packs before it, merging and sorting after it) are not ported yet.
pub fn seam_case<S: AsRef<str>>(files: &[(&str, S)]) -> SeamCase {
    static CASES: OnceLock<Value> = OnceLock::new();
    let cases = CASES.get_or_init(|| expected("seam-cases.json"));
    let mut hash = Sha256::new();
    for (path, text) in files {
        hash.update(format!("{path}\0{}\0", text.as_ref()));
    }
    let key: String = hash
        .finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let case = &cases[&key];
    assert!(
        !case.is_null(),
        "tests/golden/seam-cases.json holds no case {key}: the files differ from those of the TypeScript \
         test, or run tests/golden/regenerate.sh --seam"
    );
    let counts = check_seam_recording(&key, case);
    SeamCase {
        refs: Vec::deserialize(&case["indexRefs"]).expect("the references of the index"),
        resources: Option::deserialize(&case["indexResources"])
            .expect("the resources of the index")
            .unwrap_or_default(),
        counts,
    }
}

/// `lines.join("\n") + "\n"`: the `src(...)` of the TypeScript tests.
pub fn src(lines: &[&str]) -> String {
    lines.join("\n") + "\n"
}

/// One file of a resolver input written by hand: `FileSpec` of `packages/indexer/test/resolver-packs.test.ts`.
#[derive(Clone, Default)]
pub struct FileSpec {
    /// Number of lines the file has (positions of sites must lie inside symbols' line ranges). Default 30.
    pub lines: Option<usize>,
    /// `[path, kind, startLine, endLine, parentPath?]`
    pub symbols: Vec<(&'static str, &'static str, i64, i64, Option<&'static str>)>,
    /// `[kind, qualifier, name, line]`
    pub sites: Vec<(&'static str, &'static str, &'static str, i64)>,
    /// `[localName, module, importedName, line]`
    pub imports: Vec<(&'static str, &'static str, Option<&'static str>, i64)>,
    /// `TypeFact[]` as the JSON TypeScript writes; `Null` for none.
    pub type_facts: Value,
    /// `ExportFact[]` as the JSON TypeScript writes; `Null` for none.
    pub exports: Value,
}

/// `sp(line)` of that test file: columns 1 to 10 of one line.
pub fn sp(line: i64) -> xpl_indexer::Span {
    xpl_indexer::Span::new(line, 1, line, 10)
}

/// The resolver input the `run` of that test file builds from `files`: every file's facts and the symbols
/// `assemble_symbols` makes of its drafts.
fn spec_input(
    files: &[(&str, FileSpec)],
    pack_for: impl Fn(&str) -> &'static dyn LanguagePack,
) -> (Vec<ResolverFile>, Vec<SymbolEntry>) {
    use xpl_indexer::languages::types::SymbolDraft;
    let mut resolver_files = Vec::new();
    let mut entries = Vec::new();
    for (path, spec) in files {
        let drafts: Vec<SymbolDraft> = spec
            .symbols
            .iter()
            .map(|(p, kind, start, end, parent)| SymbolDraft {
                parent_path: parent.map(str::to_string),
                ..SymbolDraft::new(
                    *p,
                    xpl_core::SymbolKind::parse(kind).expect("a symbol kind"),
                    xpl_indexer::Span::new(*start, 1, *end, 2),
                )
            })
            .collect();
        let text = "x\n".repeat(spec.lines.unwrap_or(30));
        entries.extend(assemble_symbols(path, &split_lines(&text), &drafts).entries);
        let list = |value: &Value| match value {
            Value::Null => Value::Array(Vec::new()),
            value => value.clone(),
        };
        resolver_files.push(ResolverFile {
            path: path.to_string(),
            language: FileLanguage::Go,
            pack: pack_for(path),
            sites: spec
                .sites
                .iter()
                .map(|(kind, qualifier, name, line)| {
                    SiteDraft::new(
                        xpl_indexer::SiteKind::parse(kind).expect("a site kind"),
                        *name,
                        if qualifier.is_empty() {
                            Vec::new()
                        } else {
                            qualifier.split('.').map(str::to_string).collect()
                        },
                        sp(*line),
                    )
                })
                .collect(),
            imports: spec
                .imports
                .iter()
                .map(|(local_name, module, imported_name, line)| ImportBinding {
                    local_name: local_name.to_string(),
                    module: module.to_string(),
                    imported_name: imported_name.map(str::to_string),
                    site: sp(*line),
                    implicit: false,
                    type_only: false,
                })
                .collect(),
            type_facts: Vec::deserialize(&list(&spec.type_facts)).expect("type facts"),
            exports: Vec::deserialize(&list(&spec.exports)).expect("export facts"),
            data: None,
        });
    }
    (resolver_files, entries)
}

/// `run(files, packFor)` of that test file, with the references as they are: `resolve_heuristic` on
/// `spec_input`, over a repository that holds exactly these files.
pub fn resolve_specs(
    files: &[(&str, FileSpec)],
    pack_for: impl Fn(&str) -> &'static dyn LanguagePack,
) -> Result<Vec<Reference>, Error> {
    let (resolver_files, entries) = spec_input(files, pack_for);
    let paths: Vec<FilePath> = files.iter().map(|(path, _)| path.to_string()).collect();
    let repo = SourceRepoView::new("/repo", &paths, None);
    resolve_heuristic(&ResolverInput {
        files: &resolver_files,
        resolve_files: None,
        entries: &entries,
        lookup: &SymbolLookup::new(&entries),
        repo: &repo,
        on_name_match: None,
    })
}

/// `from -> to (kind)` of references.
pub fn triples(refs: &[Reference]) -> Vec<String> {
    refs.iter()
        .map(|r| format!("{} -> {} ({})", r.from, r.to, r.kind.as_str()))
        .collect()
}
