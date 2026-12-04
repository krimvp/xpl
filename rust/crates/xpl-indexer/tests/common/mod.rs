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
//! - **A whole index.** [`index_files`] runs `build_index` (`precise: "off"`) on files in a fresh directory;
//!   the [`Indexed`] it returns reads as the index and has `refTriples`, `hasRef`, `symbolLines` and `symbol`.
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
// Added with the port of `resolve/heuristic.rs`, `http.rs` and `resources.rs`: `tests/seam.rs` runs those three
// on what TypeScript handed its own (`tests/golden/seam-wrap.mts` says what a recording holds).

use std::collections::HashMap;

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

/// What [`index_files`] gives: `{ index, warnings, dir }` of `indexFiles`. It reads as the index
/// (`indexed.refs`, `indexed.symbols`), and has the small queries of `helpers.ts`.
pub struct Indexed {
    pub index: xpl_core::SymbolIndex,
    pub warnings: Vec<String>,
    pub dir: TempDir,
}

impl std::ops::Deref for Indexed {
    type Target = xpl_core::SymbolIndex;
    fn deref(&self) -> &xpl_core::SymbolIndex {
        &self.index
    }
}

impl Indexed {
    /// `refTriples(index, kind)`: `from -> to (kind)` of the references, of one kind when given.
    pub fn ref_triples(&self, kind: Option<&str>) -> Vec<String> {
        ref_triples(&self.index, kind)
    }

    /// `hasRef(index, from, to, kind)`.
    pub fn has_ref(&self, from: &str, to: &str, kind: Option<&str>) -> bool {
        has_ref(&self.index, from, to, kind)
    }

    /// `symbolLines(index, file)`.
    pub fn symbol_lines(&self, file: &str) -> Vec<String> {
        index_symbol_lines(&self.index, file)
    }

    /// `symbol(index, file, path)`.
    pub fn symbol(&self, file: &str, path: &str) -> Option<&IndexedSymbol> {
        self.index
            .symbols
            .iter()
            .find(|s| s.file == file && s.path == path)
    }

    /// `index.resources ?? []`.
    pub fn resources(&self) -> &[ResourceReference] {
        self.index.resources.as_deref().unwrap_or_default()
    }
}

/// `refTriples(index, kind)`.
pub fn ref_triples(index: &xpl_core::SymbolIndex, kind: Option<&str>) -> Vec<String> {
    index
        .refs
        .iter()
        .filter(|r| kind.is_none_or(|kind| r.kind.as_str() == kind))
        .map(|r| format!("{} -> {} ({})", r.from, r.to, r.kind.as_str()))
        .collect()
}

/// `hasRef(index, from, to, kind)`.
pub fn has_ref(index: &xpl_core::SymbolIndex, from: &str, to: &str, kind: Option<&str>) -> bool {
    index
        .refs
        .iter()
        .any(|r| r.from == from && r.to == to && kind.is_none_or(|kind| r.kind.as_str() == kind))
}

/// `symbolLines(index, file)`: the symbols of a file as `kind path startLine-endLine`, in index order.
pub fn index_symbol_lines(index: &xpl_core::SymbolIndex, file: &str) -> Vec<String> {
    index
        .symbols
        .iter()
        .filter(|s| s.file == file)
        .map(|s| {
            format!(
                "{} {} {}-{}",
                s.kind.as_str(),
                s.path,
                s.range.start_line,
                s.range.end_line
            )
        })
        .collect()
}

/// `indexFiles(files)`: index `files` in a fresh non-git temp directory with `precise: "off"`. Panics when the
/// build fails (the TypeScript promise rejects).
pub fn index_files<S: AsRef<[u8]>>(files: &[(&str, S)]) -> Indexed {
    index_files_with(files, |options| options)
}

/// `indexFiles(files, options)`: `options` changes the build options of [`index_files`]. They may borrow
/// anything that outlives the call (the root is leaked to make that possible; these are tests).
pub fn index_files_with<'a, S: AsRef<[u8]>>(
    files: &[(&str, S)],
    options: impl FnOnce(
        xpl_indexer::build::BuildIndexOptions<'a>,
    ) -> xpl_indexer::build::BuildIndexOptions<'a>,
) -> Indexed {
    let dir = make_dir(files);
    let root: &'static str = Box::leak(dir.path().to_string().into_boxed_str());
    match try_index_dir(root, options) {
        Ok((index, warnings)) => Indexed {
            index,
            warnings,
            dir,
        },
        Err(error) => panic!("buildIndex failed: {}", error.message),
    }
}

/// `buildIndex({ root, precise: "off", ...options })`: the index and the warnings, or the error.
pub fn try_index_dir<'a>(
    root: &'a str,
    options: impl FnOnce(
        xpl_indexer::build::BuildIndexOptions<'a>,
    ) -> xpl_indexer::build::BuildIndexOptions<'a>,
) -> Result<(xpl_core::SymbolIndex, Vec<String>), Error> {
    let built = xpl_indexer::build::build_index(options(xpl_indexer::build::BuildIndexOptions {
        precise: Some("off"),
        ..xpl_indexer::build::BuildIndexOptions::new(root)
    }))?;
    Ok((built.index, built.warnings))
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

// ─── SCIP (port/iscip) ──────────────────────────────────────────────────────────────────────────
//
// Everything below is for the tests of `src/scip/`: one block, in a module of its own.

/// Ports of `packages/indexer/test/scip-encode.ts` and `scip-dsl.ts` (a protobuf writer, encoders for the SCIP
/// messages, `⟦x⟧` markers), and what replays a case recorded from TypeScript by `tests/golden/scip/record.ts`.
pub mod scip {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use serde_json::Value;
    use xpl_core::{Error, FileLanguage, IndexedFile, IndexedSymbol, ReferenceKind};
    use xpl_indexer::languages::types::Span;
    use xpl_indexer::providers::{
        ClassificationRequest, ClassifiedReference, ColumnEncoding, ProviderClassification,
        ProviderInput, ProviderSource,
    };
    use xpl_indexer::scip::map::ScipSource;
    use xpl_indexer::scip::proto::{decode_index, SymbolRole};
    use xpl_indexer::symbols::{SymbolEntry, SymbolLookup};

    // ── scip-encode.ts ──────────────────────────────────────────────────────────────────────────

    /// Growable byte buffer with the protobuf primitives.
    #[derive(Default)]
    pub struct Writer {
        bytes: Vec<u8>,
    }

    impl Writer {
        pub fn new() -> Writer {
            Writer::default()
        }

        /// Unsigned varint.
        pub fn varint(&mut self, value: u64) -> &mut Writer {
            let mut v = value;
            while v >= 0x80 {
                self.bytes.push((v % 0x80) as u8 | 0x80);
                v /= 0x80;
            }
            self.bytes.push(v as u8);
            self
        }

        /// `int32`: negative values are sign-extended to ten bytes.
        pub fn int32(&mut self, value: i64) -> &mut Writer {
            self.varint(value as u64)
        }

        pub fn tag(&mut self, field: u64, wire_type: u64) -> &mut Writer {
            self.varint(field * 8 + wire_type)
        }

        pub fn raw(&mut self, bytes: &[u8]) -> &mut Writer {
            self.bytes.extend_from_slice(bytes);
            self
        }

        /// A varint field (`int32`, `bool`, `enum`).
        pub fn field(&mut self, field: u64, value: i64) -> &mut Writer {
            self.tag(field, 0).int32(value)
        }

        /// A length-delimited field holding raw bytes.
        pub fn bytes_field(&mut self, field: u64, payload: &[u8]) -> &mut Writer {
            self.tag(field, 2).varint(payload.len() as u64).raw(payload)
        }

        pub fn string(&mut self, field: u64, value: &str) -> &mut Writer {
            self.bytes_field(field, value.as_bytes())
        }

        pub fn message(&mut self, field: u64, build: impl FnOnce(&mut Writer)) -> &mut Writer {
            let mut inner = Writer::new();
            build(&mut inner);
            self.bytes_field(field, &inner.finish())
        }

        /// `repeated int32` in the packed encoding.
        pub fn packed(&mut self, field: u64, values: &[i64]) -> &mut Writer {
            let mut inner = Writer::new();
            for v in values {
                inner.int32(*v);
            }
            self.bytes_field(field, &inner.finish())
        }

        pub fn finish(&self) -> Vec<u8> {
            self.bytes.clone()
        }
    }

    #[derive(Clone, Debug, Default)]
    pub struct RelationshipSpec {
        pub symbol: String,
        pub is_reference: bool,
        pub is_implementation: bool,
        pub is_type_definition: bool,
        pub is_definition: bool,
    }

    #[derive(Clone, Debug, Default)]
    pub struct SymbolInfoSpec {
        pub symbol: String,
        pub kind: Option<i64>,
        pub display_name: Option<String>,
        pub enclosing_symbol: Option<String>,
        pub relationships: Vec<RelationshipSpec>,
    }

    #[derive(Clone, Debug, Default)]
    pub struct OccurrenceSpec {
        /// `[line, startChar, endChar]` or `[startLine, startChar, endLine, endChar]`.
        pub range: Vec<i64>,
        pub symbol: Option<String>,
        pub roles: Option<i64>,
        pub enclosing_range: Option<Vec<i64>>,
    }

    #[derive(Clone, Debug, Default)]
    pub struct DocumentSpec {
        pub text: Option<String>,
        pub path: String,
        pub language: Option<String>,
        pub position_encoding: Option<i64>,
        pub occurrences: Vec<OccurrenceSpec>,
        pub symbols: Vec<SymbolInfoSpec>,
    }

    #[derive(Clone, Debug, Default)]
    pub struct IndexSpec {
        /// Name and version.
        pub tool: Option<(String, String)>,
        pub project_root: Option<String>,
        pub text_encoding: Option<i64>,
        pub documents: Vec<DocumentSpec>,
        pub external_symbols: Vec<SymbolInfoSpec>,
    }

    fn relationship(w: &mut Writer, rel: &RelationshipSpec) {
        w.string(1, &rel.symbol);
        if rel.is_reference {
            w.field(2, 1);
        }
        if rel.is_implementation {
            w.field(3, 1);
        }
        if rel.is_type_definition {
            w.field(4, 1);
        }
        if rel.is_definition {
            w.field(5, 1);
        }
    }

    fn symbol_info(w: &mut Writer, info: &SymbolInfoSpec) {
        w.string(1, &info.symbol);
        for rel in &info.relationships {
            w.message(4, |m| relationship(m, rel));
        }
        if let Some(kind) = info.kind {
            w.field(5, kind);
        }
        if let Some(name) = &info.display_name {
            w.string(6, name);
        }
        if let Some(symbol) = &info.enclosing_symbol {
            w.string(8, symbol);
        }
    }

    fn occurrence(w: &mut Writer, occ: &OccurrenceSpec) {
        w.packed(1, &occ.range);
        if let Some(symbol) = &occ.symbol {
            w.string(2, symbol);
        }
        if let Some(roles) = occ.roles {
            w.field(3, roles);
        }
        if let Some(range) = &occ.enclosing_range {
            w.packed(7, range);
        }
    }

    fn document(w: &mut Writer, doc: &DocumentSpec) {
        w.string(1, &doc.path);
        for occ in &doc.occurrences {
            w.message(2, |m| occurrence(m, occ));
        }
        for info in &doc.symbols {
            w.message(3, |m| symbol_info(m, info));
        }
        if let Some(language) = &doc.language {
            w.string(4, language);
        }
        if let Some(text) = &doc.text {
            w.string(5, text);
        }
        if let Some(encoding) = doc.position_encoding {
            w.field(6, encoding);
        }
    }

    /// Serialize an index the way the SCIP indexers do (metadata first, fields in field-number order).
    pub fn encode_index(spec: &IndexSpec) -> Vec<u8> {
        let mut w = Writer::new();
        w.message(1, |m| {
            if let Some((name, version)) = &spec.tool {
                m.message(2, |t| {
                    t.string(1, name);
                    t.string(2, version);
                });
            }
            if let Some(root) = &spec.project_root {
                m.string(3, root);
            }
            if let Some(encoding) = spec.text_encoding {
                m.field(4, encoding);
            }
        });
        for doc in &spec.documents {
            w.message(2, |m| document(m, doc));
        }
        for info in &spec.external_symbols {
            w.message(3, |m| symbol_info(m, info));
        }
        w.finish()
    }

    // ── scip-dsl.ts ─────────────────────────────────────────────────────────────────────────────

    pub const DEF: i64 = SymbolRole::Definition;

    /// A marked range: 0-based line, UTF-16 columns, end exclusive.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct MarkedRange {
        pub line: usize,
        pub start: usize,
        pub end: usize,
    }

    #[derive(Clone, Debug)]
    pub struct Marked {
        /// The source with the markers removed.
        pub text: String,
        /// Marked ranges in order of appearance.
        pub ranges: Vec<MarkedRange>,
        pub lines: Vec<String>,
    }

    /// `⟦x⟧` marks a range in the source; the markers are removed from the text.
    pub fn marked(source: &str) -> Marked {
        let mut ranges: Vec<MarkedRange> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut text = String::new();
        let mut line = 0;
        let mut col = 0;
        for ch in source.chars() {
            if ch == '⟦' {
                open.push(ranges.len());
                ranges.push(MarkedRange {
                    line,
                    start: col,
                    end: col,
                });
            } else if ch == '⟧' {
                let index = open.pop().expect("a marker to close");
                ranges[index].end = col;
            } else {
                text.push(ch);
                if ch == '\n' {
                    line += 1;
                    col = 0;
                } else {
                    col += ch.len_utf16();
                }
            }
        }
        let lines = text.split('\n').map(str::to_string).collect();
        Marked {
            text,
            ranges,
            lines,
        }
    }

    /// The length of the first `units` UTF-16 code units of `line`, counted in `encoding`.
    fn convert(line: &str, units: usize, encoding: ColumnEncoding) -> i64 {
        let all: Vec<u16> = line.encode_utf16().collect();
        let prefix = String::from_utf16_lossy(&all[..units]);
        (match encoding {
            ColumnEncoding::Utf16 => units,
            ColumnEncoding::Utf8 => prefix.len(),
            ColumnEncoding::Utf32 => prefix.chars().count(),
        }) as i64
    }

    /// `(index, symbol, roles)` for marked range `index`; ranges are written in the given column encoding.
    pub fn occs_in(
        m: &Marked,
        specs: &[(usize, &str, i64)],
        encoding: ColumnEncoding,
        first_line_shift: i64,
    ) -> Vec<OccurrenceSpec> {
        specs
            .iter()
            .map(|(index, symbol, roles)| {
                let r = m.ranges[*index];
                let line = &m.lines[r.line];
                let shift = if r.line == 0 { first_line_shift } else { 0 };
                OccurrenceSpec {
                    range: vec![
                        r.line as i64,
                        convert(line, r.start, encoding) + shift,
                        convert(line, r.end, encoding) + shift,
                    ],
                    symbol: Some(symbol.to_string()),
                    roles: Some(*roles),
                    enclosing_range: None,
                }
            })
            .collect()
    }

    /// `occs(m, specs)`: UTF-16 columns, no shift.
    pub fn occs(m: &Marked, specs: &[(usize, &str, i64)]) -> Vec<OccurrenceSpec> {
        occs_in(m, specs, ColumnEncoding::Utf16, 0)
    }

    /// scip-typescript style symbol: `src/queue.ts`, `Queue#` -> ``scip-typescript npm t 1.0.0 src/`queue.ts`/Queue#``.
    pub fn ts(file: &str, descriptors: &str) -> String {
        let mut parts: Vec<&str> = file.split('/').collect();
        let name = parts.pop().unwrap_or("");
        let dirs: String = parts.iter().map(|p| format!("{p}/")).collect();
        format!("scip-typescript npm t 1.0.0 {dirs}`{name}`/{descriptors}")
    }

    /// The module symbol's definition: zero-width at the top of the file, as scip-typescript emits it.
    pub fn module_def(file: &str) -> OccurrenceSpec {
        OccurrenceSpec {
            range: vec![0, 0, 0],
            symbol: Some(ts(file, "")),
            roles: Some(DEF),
            enclosing_range: None,
        }
    }

    /// A decoded index of `documents` with the tool `scip-test@1`, at the root, in UTF-16 columns.
    pub fn source(
        documents: Vec<DocumentSpec>,
        external_symbols: Vec<SymbolInfoSpec>,
    ) -> ScipSource {
        let index = decode_index(&encode_index(&IndexSpec {
            tool: Some(("scip-test".to_string(), "1".to_string())),
            documents,
            external_symbols,
            ..IndexSpec::default()
        }))
        .expect("the encoder writes what the decoder reads");
        ScipSource {
            index,
            path_prefix: String::new(),
            default_encoding: ColumnEncoding::Utf16,
            excludes_bom: false,
        }
    }

    // ── Recorded cases ──────────────────────────────────────────────────────────────────────────

    /// Standard base64 to bytes.
    pub fn base64(text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() / 4 * 3);
        let mut bits: u32 = 0;
        let mut count = 0;
        for byte in text.bytes() {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => continue,
            };
            bits = (bits << 6) | u32::from(value);
            count += 1;
            if count == 4 {
                out.extend_from_slice(&[(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
                bits = 0;
                count = 0;
            }
        }
        match count {
            2 => out.push((bits >> 4) as u8),
            3 => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
            _ => {}
        }
        out
    }

    fn classification(value: &Value) -> ProviderClassification {
        let span = |value: &Value| -> Option<Span> { serde_json::from_value(value.clone()).ok() };
        ProviderClassification {
            site: value.get("site").map(|site| ClassifiedReference {
                kind: ReferenceKind::parse(site["kind"].as_str().unwrap_or("")).expect("a kind"),
                site: span(&site["site"]).expect("a site"),
                bare: site["bare"].as_bool().unwrap_or(false),
            }),
            specifier: value["specifier"].as_str().map(str::to_string),
            module_file: value["moduleFile"].as_str().map(str::to_string),
            statement: value.get("statement").and_then(span),
            failed: value["failed"].as_bool().unwrap_or(false),
        }
    }

    /// The input of one recorded call: the plain fields, and the answers the functions of the input gave.
    pub struct Replay {
        pub root: String,
        pub languages: Vec<FileLanguage>,
        pub files: Vec<IndexedFile>,
        pub sources: Vec<ProviderSource>,
        pub symbols: Vec<IndexedSymbol>,
        pub entries: Vec<SymbolEntry>,
        has_classify: bool,
        /// File, requests, answer.
        classify: Vec<(String, Value, Value)>,
        read_text: HashMap<String, Option<String>>,
    }

    /// What the code under test did with the functions of the input.
    #[derive(Debug, Default, PartialEq)]
    pub struct ReplayLog {
        pub warnings: Vec<String>,
        /// File and requests of every `classify` call.
        pub classify: Vec<(String, Value)>,
        pub read_text: Vec<String>,
        /// Calls TypeScript did not make: there is no recorded answer for them.
        pub unknown: Vec<String>,
    }

    impl Replay {
        /// `case` has `input`, `hasClassify`, `classify` and `readText`. `root` replaces the recorded root.
        pub fn new(case: &Value, root: Option<&str>) -> Replay {
            let input = &case["input"];
            let list = |key: &str| input.get(key).cloned().unwrap_or(Value::Array(Vec::new()));
            Replay {
                root: root
                    .map(str::to_string)
                    .unwrap_or_else(|| input["root"].as_str().unwrap_or("").to_string()),
                languages: serde_json::from_value(list("languages")).expect("languages"),
                files: serde_json::from_value(list("files")).expect("files"),
                sources: serde_json::from_value(list("sources")).expect("sources"),
                symbols: serde_json::from_value(list("symbols")).expect("symbols"),
                entries: serde_json::from_value(list("entries")).expect("entries"),
                has_classify: case["hasClassify"].as_bool().unwrap_or(false),
                classify: case["classify"]
                    .as_array()
                    .map(|calls| {
                        calls
                            .iter()
                            .map(|call| {
                                (
                                    call[0].as_str().unwrap_or("").to_string(),
                                    call[1].clone(),
                                    call[2].clone(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                read_text: case["readText"]
                    .as_array()
                    .map(|calls| {
                        calls
                            .iter()
                            .map(|call| {
                                (
                                    call[0].as_str().unwrap_or("").to_string(),
                                    call[1].as_str().map(str::to_string),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            }
        }

        /// The recorded log, to compare with what `run` returns.
        pub fn recorded(case: &Value) -> ReplayLog {
            let strings = |value: &Value| -> Vec<String> {
                value
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .map(|v| v.as_str().unwrap_or("").to_string())
                            .collect()
                    })
                    .unwrap_or_default()
            };
            ReplayLog {
                warnings: strings(&case["warnings"]),
                classify: case["classify"]
                    .as_array()
                    .map(|calls| {
                        calls
                            .iter()
                            .map(|call| {
                                (call[0].as_str().unwrap_or("").to_string(), call[1].clone())
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                read_text: case["readText"]
                    .as_array()
                    .map(|calls| {
                        calls
                            .iter()
                            .map(|call| call[0].as_str().unwrap_or("").to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
                unknown: Vec::new(),
            }
        }

        /// Lend `f` the recorded input. Its functions answer what they answered TypeScript.
        pub fn run<T>(&self, f: impl FnOnce(&ProviderInput<'_>) -> T) -> (T, ReplayLog) {
            let log = RefCell::new(ReplayLog::default());
            let lookup = SymbolLookup::new(&self.entries);
            let warn = |message: &str| log.borrow_mut().warnings.push(message.to_string());
            let read_text = |path: &str| {
                log.borrow_mut().read_text.push(path.to_string());
                match self.read_text.get(path) {
                    Some(text) => text.clone(),
                    None => {
                        log.borrow_mut().unknown.push(format!("readText({path})"));
                        None
                    }
                }
            };
            let classify = |file: &str,
                            requests: &[ClassificationRequest]|
             -> Result<Option<Vec<ProviderClassification>>, Error> {
                let asked = Value::Array(
                    requests
                        .iter()
                        .map(|r| {
                            serde_json::json!({
                                "span": serde_json::to_value(r.span).unwrap_or(Value::Null),
                                "moduleFiles": r.module_files,
                            })
                        })
                        .collect(),
                );
                log.borrow_mut()
                    .classify
                    .push((file.to_string(), asked.clone()));
                let answer = self
                    .classify
                    .iter()
                    .find(|(path, requests, _)| path == file && *requests == asked);
                match answer {
                    None => {
                        log.borrow_mut().unknown.push(format!("classify({file})"));
                        Ok(None)
                    }
                    Some((_, _, Value::Null)) => Ok(None),
                    Some((_, _, Value::Array(results))) => {
                        Ok(Some(results.iter().map(classification).collect()))
                    }
                    Some((_, _, error)) => Err(Error::new(error["error"].as_str().unwrap_or(""))),
                }
            };
            let result = f(&ProviderInput {
                signal: None,
                on_progress: None,
                extraction_cache: None,
                root: &self.root,
                languages: &self.languages,
                files: &self.files,
                lookup: &lookup,
                warn: &warn,
                classify: if self.has_classify {
                    Some(&classify)
                } else {
                    None
                },
                sources: &self.sources,
                symbols: &self.symbols,
                read_text: &read_text,
            });
            (result, log.into_inner())
        }
    }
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

// ─── The TypeScript pack (tests/typescript_*.rs, tests/ts_modules.rs) ───────────────────────────

/// A repository view over files in memory: TypeScript's `repoOf(files)` of `ts-modules.test.ts`. Nothing is
/// read from disk, and `files_in_dir` is empty, as there.
pub struct MemoryRepo {
    root: String,
    files: indexmap::IndexSet<FilePath>,
    texts: std::collections::HashMap<String, std::rc::Rc<str>>,
    cache: xpl_indexer::languages::types::PackCache,
}

impl MemoryRepo {
    /// The files `(path, text)` below `root`.
    pub fn new(root: &str, files: &[(&str, &str)]) -> MemoryRepo {
        MemoryRepo {
            root: root.to_string(),
            files: files.iter().map(|(path, _)| path.to_string()).collect(),
            texts: files
                .iter()
                .map(|(path, text)| (path.to_string(), std::rc::Rc::from(*text)))
                .collect(),
            cache: Default::default(),
        }
    }

    /// Files that have a path and no text to read (`readText: () => undefined`).
    pub fn of_paths(root: &str, paths: &[&str]) -> MemoryRepo {
        MemoryRepo {
            root: root.to_string(),
            files: paths.iter().map(|path| path.to_string()).collect(),
            texts: Default::default(),
            cache: Default::default(),
        }
    }
}

impl RepoView for MemoryRepo {
    fn root(&self) -> &str {
        &self.root
    }

    fn files(&self) -> &indexmap::IndexSet<FilePath> {
        &self.files
    }

    fn files_in_dir(&self, _dir: &str) -> &[FilePath] {
        &[]
    }

    fn read_text(&self, path: &str) -> Option<std::rc::Rc<str>> {
        self.texts.get(path).cloned()
    }

    fn cache(&self) -> &xpl_indexer::languages::types::PackCache {
        &self.cache
    }
}

/// The source text a span covers (1-based inclusive lines and columns, in UTF-16 code units); newlines are
/// shown as ⏎. TypeScript's `covered` of `typescript-sites.test.ts`.
pub fn covered(source: &str, span: &xpl_indexer::languages::types::Span) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    for line in span.start_line..=span.end_line {
        let text = usize::try_from(line - 1)
            .ok()
            .and_then(|i| lines.get(i))
            .copied()
            .unwrap_or("");
        let from = if line == span.start_line {
            span.start_col - 1
        } else {
            0
        };
        let to = (line == span.end_line).then_some(span.end_col);
        out.push(xpl_core::util::js_slice(text, from, to).to_string());
    }
    out.join("⏎")
}

// ─── The fixtures as whole indexes ────────────────────────────────────────────────────────────────────

/// What `buildIndex({ root: fixture, precise: "off" })` gave for one fixture (the `beforeAll` of a fixture's
/// test file).
pub struct Fixture {
    /// The fixture's directory.
    pub root: String,
    pub index: xpl_core::SymbolIndex,
    pub warnings: Vec<String>,
}

impl std::ops::Deref for Fixture {
    type Target = xpl_core::SymbolIndex;
    fn deref(&self) -> &xpl_core::SymbolIndex {
        &self.index
    }
}

impl Fixture {
    /// `index.symbols.find((s) => s.id === id)`.
    pub fn sym(&self, id: &str) -> Option<&IndexedSymbol> {
        self.index.symbols.iter().find(|s| s.id == id)
    }

    /// The references `from -> to` of one kind.
    pub fn refs_from(&self, from: &str, to: &str, kind: &str) -> Vec<&xpl_core::Reference> {
        self.index
            .refs
            .iter()
            .filter(|r| r.from == from && r.to == to && r.kind.as_str() == kind)
            .collect()
    }
}

/// The index of `fixtures/<name>`, built once per test binary. Built in place as TypeScript does, but without
/// the extraction cache, so the tests write nothing into `fixtures/`.
pub fn fixture(name: &str) -> &'static Fixture {
    static BUILT: std::sync::Mutex<Vec<(String, &'static Fixture)>> =
        std::sync::Mutex::new(Vec::new());
    let mut built = BUILT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, fixture)) = built.iter().find(|(n, _)| n == name) {
        return fixture;
    }
    let root = repo_root()
        .join("fixtures")
        .join(name)
        .to_string_lossy()
        .into_owned();
    assert!(Path::new(&root).is_dir(), "fixture missing: {root}");
    let (index, warnings) = try_index_dir(&root, |options| xpl_indexer::build::BuildIndexOptions {
        cache: false,
        ..options
    })
    .unwrap_or_else(|error| panic!("{name}: {}", error.message));
    let fixture: &'static Fixture = Box::leak(Box::new(Fixture {
        root,
        index,
        warnings,
    }));
    built.push((name.to_string(), fixture));
    fixture
}

/// Copy the directory `from` into `to`, leaving out every path for which `skip` is true.
pub fn copy_dir(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) {
    fs::create_dir_all(to).expect("create the copy");
    for entry in fs::read_dir(from).expect("read the directory") {
        let entry = entry.expect("an entry");
        let path = entry.path();
        if skip(&path) {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            copy_dir(&path, &target, skip);
        } else {
            fs::copy(&path, &target).expect("copy a file");
        }
    }
}

/// `describeFixtureInvariants` of `helpers.ts`: what every fixture index keeps.
pub mod invariants {
    use super::*;

    /// "every symbol's range lies inside its file, ids follow the path, parents exist"
    pub fn ranges(fixture: &Fixture) {
        let ids: BTreeSet<&str> = fixture.symbols.iter().map(|s| s.id.as_str()).collect();
        for symbol in &fixture.symbols {
            let file = fixture
                .files
                .iter()
                .find(|f| f.path == symbol.file)
                .expect("the symbol's file");
            assert!(symbol.range.start_line >= 1, "{}", symbol.id);
            assert!(symbol.range.end_line <= file.lines, "{}", symbol.id);
            assert!(
                symbol.range.end_line >= symbol.range.start_line,
                "{}",
                symbol.id
            );
            assert_eq!(symbol.id, format!("{}#{}", symbol.file, symbol.path));
            if let Some(parent) = &symbol.parent {
                assert!(ids.contains(parent.as_str()), "{parent}");
            }
        }
    }

    /// "all refs join real files and symbols (module scopes only as `<file>#`), inside the symbol that makes
    /// them"
    pub fn refs(fixture: &Fixture) {
        let by_id: HashMap<&str, &IndexedSymbol> =
            fixture.symbols.iter().map(|s| (s.id.as_str(), s)).collect();
        let lines: HashMap<&str, i64> = fixture
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.lines))
            .collect();
        for r in &fixture.refs {
            for id in [&r.from, &r.to] {
                let (file, path) = id.split_once('#').expect("a #");
                assert!(lines.contains_key(file), "{id}");
                if !path.is_empty() {
                    assert!(by_id.contains_key(id.as_str()), "{id}");
                }
            }
            assert_eq!(r.resolution.as_str(), "heuristic");
            assert!(r.site.start_line >= 1);
            assert!(r.site.end_line <= lines[r.from.split_once('#').unwrap().0]);
            if let Some(from) = by_id.get(r.from.as_str()) {
                if r.kind.as_str() != "implements" {
                    assert!(r.site.start_line >= from.range.start_line, "{r:?}");
                    assert!(r.site.end_line <= from.range.end_line, "{r:?}");
                }
            }
        }
    }

    /// "has a deterministic working-tree commit id and a byte-identical index when built twice"
    pub fn deterministic(fixture: &Fixture) {
        let commit = &fixture.commit;
        assert!(
            commit.len() == 13
                && commit.starts_with("wt-")
                && commit[3..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{commit}"
        );
        let (again, _) = try_index_dir(&fixture.root, |options| {
            xpl_indexer::build::BuildIndexOptions {
                cache: false,
                ..options
            }
        })
        .expect("build again");
        assert_eq!(
            serde_json::to_string(&again).unwrap(),
            serde_json::to_string(&fixture.index).unwrap()
        );
    }

    /// "a copy of the fixture elsewhere gives the same commit id, symbols and references"
    pub fn copied(fixture: &Fixture) {
        let copy = empty_dir();
        let explainer = Path::new(&fixture.root).join(".explainer");
        copy_dir(Path::new(&fixture.root), Path::new(copy.path()), &|path| {
            path.starts_with(&explainer)
        });
        let (built, _) = try_index_dir(copy.path(), |options| options).expect("build the copy");
        assert_eq!(built.commit, fixture.commit);
        assert_eq!(to_json(&built.symbols), to_json(&fixture.symbols));
        assert_eq!(to_json(&built.refs), to_json(&fixture.refs));
    }
}

/// The four tests of `describeFixtureInvariants(fixture, ...)` for `fixtures/<name>`.
#[macro_export]
macro_rules! fixture_invariants {
    ($name:literal) => {
        mod index_invariants {
            #[test]
            fn every_symbols_range_lies_inside_its_file_ids_follow_the_path_parents_exist() {
                $crate::common::invariants::ranges($crate::common::fixture($name));
            }

            #[test]
            fn all_refs_join_real_files_and_symbols_inside_the_symbol_that_makes_them() {
                $crate::common::invariants::refs($crate::common::fixture($name));
            }

            #[test]
            fn has_a_deterministic_working_tree_commit_id_and_a_byte_identical_index_when_built_twice() {
                $crate::common::invariants::deterministic($crate::common::fixture($name));
            }

            #[test]
            fn a_copy_of_the_fixture_elsewhere_gives_the_same_commit_id_symbols_and_references() {
                $crate::common::invariants::copied($crate::common::fixture($name));
            }
        }
    };
}

// ─── Providers made in a test ─────────────────────────────────────────────────────────────────────

/// What `analyze` of a [`TestProvider`] runs.
pub type Analyze = dyn Fn(&ProviderInput<'_>) -> Result<xpl_indexer::providers::ProviderOutput, Error>
    + Send
    + Sync;

/// An `IndexProvider` object literal of a TypeScript test: an id, its languages and capabilities, and
/// `analyze`.
pub struct TestProvider {
    pub id: String,
    pub languages: Vec<FileLanguage>,
    pub capabilities: AnalysisCapabilities,
    pub mode: xpl_indexer::providers::ProviderMode,
    pub analyze: Box<Analyze>,
}

impl TestProvider {
    /// A semantic provider with `PRECISE_SUPPORT`.
    pub fn new(
        id: &str,
        languages: &[FileLanguage],
        analyze: impl Fn(&ProviderInput<'_>) -> Result<xpl_indexer::providers::ProviderOutput, Error>
            + Send
            + Sync
            + 'static,
    ) -> TestProvider {
        TestProvider {
            id: id.to_string(),
            languages: languages.to_vec(),
            capabilities: xpl_indexer::analysis::PRECISE_SUPPORT.clone(),
            mode: xpl_indexer::providers::ProviderMode::Semantic,
            analyze: Box::new(analyze),
        }
    }

    /// As a list of providers for `BuildIndexOptions::providers`.
    pub fn into_list(
        self,
    ) -> Option<Vec<std::sync::Arc<dyn xpl_indexer::providers::IndexProvider>>> {
        Some(vec![std::sync::Arc::new(self)])
    }
}

impl ConfigurationReader for TestProvider {}

impl xpl_indexer::providers::IndexProvider for TestProvider {
    fn mode(&self) -> xpl_indexer::providers::ProviderMode {
        self.mode
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn languages(&self) -> &[FileLanguage] {
        &self.languages
    }
    fn capabilities(&self) -> AnalysisCapabilities {
        self.capabilities.clone()
    }
    fn analyze(
        &self,
        input: &ProviderInput<'_>,
    ) -> Result<xpl_indexer::providers::ProviderOutput, Error> {
        (self.analyze)(input)
    }
}

/// `providerFacts(input, result, { id, capabilities })` of `helpers.ts`: fake tool results, as JSON without
/// `resolution`, through the real conversion of a precise provider's output.
pub fn provider_facts(
    input: &ProviderInput<'_>,
    result: Value,
    id: &str,
    capabilities: Option<&AnalysisCapabilities>,
) -> Result<xpl_indexer::providers::ProviderOutput, Error> {
    let mut result = result;
    result["resolution"] = Value::from("precise");
    let result: xpl_indexer::providers::RelationshipResult =
        serde_json::from_value(result).expect("a relationship result");
    xpl_indexer::analysis::relationship_output(
        input,
        id,
        capabilities.unwrap_or(&xpl_indexer::analysis::PRECISE_SUPPORT),
        &result,
        Vec::new(),
    )
}

/// `expect(have).toMatchObject(want)`: every field of an object in `want` is in `have` and matches, an array
/// matches element by element with the same length, anything else is equal.
pub fn match_object(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::Object(have), Value::Object(want)) => want
            .iter()
            .all(|(key, want)| have.get(key).is_some_and(|have| match_object(have, want))),
        (Value::Array(have), Value::Array(want)) => {
            have.len() == want.len() && have.iter().zip(want).all(|(h, w)| match_object(h, w))
        }
        _ => have == want,
    }
}

/// `assert!(match_object(..))` that shows both sides when it fails.
#[track_caller]
pub fn assert_match(have: &Value, want: Value) {
    assert!(
        match_object(have, &want),
        "{have:#}\ndoes not match\n{want:#}"
    );
}
