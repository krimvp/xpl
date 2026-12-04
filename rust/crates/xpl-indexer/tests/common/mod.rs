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
