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
