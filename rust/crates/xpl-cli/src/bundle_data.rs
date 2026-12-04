//! Port of `packages/cli/src/bundle-data.ts`.
//!
//! The viewer bundle (`ViewerBundle`, ARCHITECTURE.md §5) shared by `xpl bundle` (inlined into the HTML)
//! and `xpl view` (injected into `GET /`, served at `GET /api/bundle`): which source files go in
//! (`collect_files`: the referenced files, optionally with a boundary of neighbours, `boundary_files`), and how much
//! of the symbol index (`embed_index`, which `xpl bundle` uses).
//!
//! The source texts of a bundle are a `JsonMap` of strings, so that they serialize as a JavaScript object does
//! (`json_stringify` writes integer-like keys first).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use indexmap::{IndexMap, IndexSet};
use serde::Serialize;
use serde_json::Value;
use xpl_core::util::{cmp, js_string, js_truthy, str_field, JsonMap};
use xpl_core::{
    base_path_of, base_source_files, collect_anchors, head_paths_of, is_test_file, pack_index,
    prune_index, referenced_files, reresolve_explainer, review_source_files, string_enum,
    Explainer, IndexModel, PruneOptions, ReferenceKind, ReferencedFilesOptions, ResolveOptions,
    SymbolIndex, SymbolKind, TextCache, ViewerBundle, BUNDLE_SCHEMA,
};

use crate::format::plural;

string_enum! {
    /// `FilesChoice`.
    pub enum FilesChoice {
        All = "all",
        Referenced = "referenced",
        Boundary = "boundary",
    }
}

// ─── Boundary ───────────────────────────────────────────────────────────────────────────────────

/// Methods that code reaches through their class (constructing it, or calling an instance), not by name.
pub const ENTRY_METHODS: [&str; 5] = ["__init__", "__new__", "__call__", "constructor", "New"];

/// How many files `--files boundary` adds at most to the referenced ones (`--boundary-max`).
pub const BOUNDARY_MAX: i64 = 40;

string_enum! {
    /// Why a boundary file is in: it calls an anchored symbol, an anchored symbol calls it, or it is a test of one.
    pub enum BoundaryReason {
        Caller = "caller",
        Callee = "callee",
        Test = "test",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BoundaryFile {
    pub file: String,
    pub reason: BoundaryReason,
    /// References that tie it to the anchored symbols (of its reason).
    pub refs: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Boundary {
    /// The files added, in the order they were taken (most references first, callers, tests and callees in turn).
    pub added: Vec<BoundaryFile>,
    /// The files over the cap, in the same order: what a larger `max` would add next.
    pub cut: Vec<BoundaryFile>,
    /// The cap that was applied.
    pub max: i64,
    /// Anchored symbols found in the index (the boundary is drawn around them and their members).
    pub symbols: i64,
}

/// The boundary around what the explainer anchors: the files one call away from it, and its tests. Around every
/// anchored symbol (an anchor with a `symbol` that the index knows; a class counts with its members; symbols in
/// test files do not count, their callees are test helpers and the framework, not neighbours of the code):
///
/// - callers: files with a `call` reference to an anchored symbol, from outside the anchored symbols;
/// - callees: files that an anchored symbol calls (depth 1);
/// - tests: test files (`is_test_file`) with a reference of any kind (a call, an import, a type use) to an anchored
///   symbol. A test file that calls one counts as a test, not as a caller.
///
/// A constructor or call method (`ENTRY_METHODS`: `__init__`, `__call__`, `constructor`, ...) is reached through its
/// class: `URL(scope)` calls `URL.__init__`, and a test hands `TrustedHostMiddleware` to the app, which then calls
/// its `__call__`. So when one is anchored, a call of its class counts as a call of it, and a test file's reference
/// to its class as a reference to it.
///
/// Files in `exclude` (the referenced ones) are not added again. The candidates are ranked by how many references
/// tie them to the anchored symbols, and taken from the callers, the tests and the callees in turn, so that each
/// kind is represented when the cap (`max`, default `BOUNDARY_MAX`) cuts the list.
pub fn boundary_files(
    explainer: &Explainer,
    index: &IndexModel,
    exclude: &[String],
    max: Option<i64>,
) -> Boundary {
    let max = max.unwrap_or(BOUNDARY_MAX);
    let mut anchored: HashSet<&str> = HashSet::new();
    // the classes of anchored constructors and call methods: code reaches those through the class
    let mut entry_classes: HashSet<&str> = HashSet::new();
    for site in collect_anchors(explainer) {
        let (Some(file), Some(symbol)) = (
            str_field(site.anchor, "file"),
            str_field(site.anchor, "symbol"),
        ) else {
            continue;
        };
        if symbol.is_empty() {
            continue;
        }
        let Some(sym) = index.symbol_at(file, symbol) else {
            continue;
        };
        if is_test_file(&sym.file) {
            continue;
        }
        anchored.insert(&sym.id);
        let parent = index.parent_symbol(&sym.id);
        let name = match sym.path.rfind('.') {
            Some(dot) => &sym.path[dot + 1..],
            None => &sym.path,
        };
        if let Some(parent) = parent {
            if parent.kind == SymbolKind::Class && ENTRY_METHODS.contains(&name) {
                entry_classes.insert(&parent.id);
            }
        }
    }
    // is a reference end an anchored symbol, or inside one? (most ends repeat: worked out once each)
    let mut inside: HashMap<String, bool> = HashMap::new();
    let mut within = |id: &str| -> bool {
        if let Some(known) = inside.get(id) {
            return *known;
        }
        let mut known = false;
        let mut cur: Option<&str> = Some(id);
        let mut hops = 0;
        while let Some(at) = cur.filter(|_| hops < 64) {
            if anchored.contains(at) {
                known = true;
                break;
            }
            cur = index.symbol(at).and_then(|symbol| symbol.parent.as_deref());
            hops += 1;
        }
        inside.insert(id.to_string(), known);
        known
    };
    let skip: HashSet<&str> = exclude.iter().map(String::as_str).collect();
    let mut counts: [IndexMap<String, i64>; 3] =
        [IndexMap::new(), IndexMap::new(), IndexMap::new()];
    let slot = |reason: BoundaryReason| reason as usize;
    let mut count = |reason: BoundaryReason, file: Option<&str>| {
        let Some(file) = file.filter(|file| !skip.contains(file)) else {
            return;
        };
        let counted = &mut counts[slot(reason)];
        match counted.get_mut(file) {
            Some(refs) => *refs += 1,
            None => {
                counted.insert(file.to_string(), 1);
            }
        }
    };
    if !anchored.is_empty() {
        for reference in index.refs() {
            let to_in = within(&reference.to);
            let from_in = within(&reference.from);
            if (to_in || entry_classes.contains(reference.to.as_str())) && !from_in {
                let file = index.file_of_symbol_id(&reference.from);
                if file.is_some_and(is_test_file) {
                    count(BoundaryReason::Test, file);
                } else if reference.kind == ReferenceKind::Call {
                    count(BoundaryReason::Caller, file);
                }
            } else if from_in && !to_in && reference.kind == ReferenceKind::Call {
                count(
                    BoundaryReason::Callee,
                    index.file_of_symbol_id(&reference.to),
                );
            }
        }
    }
    // one reason per file: a test is a test, a caller that is also called is a caller
    let ranked = |reason: BoundaryReason, taken: &HashSet<String>| -> Vec<BoundaryFile> {
        let mut list: Vec<BoundaryFile> = counts[slot(reason)]
            .iter()
            .filter(|(file, _)| !taken.contains(file.as_str()))
            .map(|(file, refs)| BoundaryFile {
                file: file.clone(),
                reason,
                refs: *refs,
            })
            .collect();
        list.sort_by(|a, b| b.refs.cmp(&a.refs).then_with(|| cmp(&a.file, &b.file)));
        list
    };
    let mut taken: HashSet<String> = HashSet::new();
    let mut lists: Vec<Vec<BoundaryFile>> = Vec::new();
    for reason in [
        BoundaryReason::Test,
        BoundaryReason::Caller,
        BoundaryReason::Callee,
    ] {
        let list = ranked(reason, &taken);
        for entry in &list {
            taken.insert(entry.file.clone());
        }
        lists.push(list);
    }
    let (tests, callers, callees) = (&lists[0], &lists[1], &lists[2]);
    let mut order: Vec<BoundaryFile> = Vec::new();
    for i in 0..callers.len().max(tests.len()).max(callees.len()) {
        for list in [callers, tests, callees] {
            if let Some(entry) = list.get(i) {
                order.push(entry.clone());
            }
        }
    }
    let cap = max.max(0);
    let split = (cap as usize).min(order.len());
    let cut = order.split_off(split);
    Boundary {
        added: order,
        cut,
        max: cap,
        symbols: anchored.len() as i64,
    }
}

/// `CollectedFiles.changed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangedSelection {
    pub files: i64,
    pub added: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CollectedFiles {
    /// Working-tree text of the embedded files: path to text.
    pub files: JsonMap,
    /// The files selected, sorted: those of `files`, and any whose text could not be read.
    pub paths: Vec<String>,
    /// Which selection was used.
    pub choice: FilesChoice,
    /// With `referenced` and `boundary`: how many files the explainer references (before the boundary).
    pub referenced: Option<i64>,
    /// With `boundary`: what the boundary added, and what the cap cut.
    pub boundary: Option<Boundary>,
    /// With a change record (`explainer.change`): the changed files that exist at head and are indexed, and how many
    /// of them the selection had left out (added so that every changed file is embedded, whatever `--files` says).
    pub changed: Option<ChangedSelection>,
    /// Bytes of source text embedded (UTF-8).
    pub embedded_bytes: i64,
    /// Files in the index, and their total size on disk (0 unless measured): what `--files all` would embed.
    pub indexed_files: i64,
    pub indexed_bytes: i64,
}

/// Sum of the on-disk sizes of the indexed files (missing files count as 0).
pub fn indexed_bytes(root: &str, index: &IndexModel) -> i64 {
    let mut total = 0;
    for file in index.files().iter() {
        let mut path = PathBuf::from(root);
        path.extend(file.path.split('/'));
        // a file deleted since indexing counts as 0
        if let Ok(stat) = std::fs::symlink_metadata(&path) {
            total += stat.len() as i64;
        }
    }
    total
}

/// The options of [`collect_files`].
pub struct CollectOptions<'a> {
    pub root: &'a str,
    pub index: &'a IndexModel,
    pub texts: &'a TextCache<'a>,
    pub explainer: &'a Explainer,
    /// Default `referenced`.
    pub choice: Option<FilesChoice>,
    /// Also measure the indexed files on disk (`indexed_bytes`; one `stat` per file). TypeScript's default: yes.
    pub measure: bool,
    /// With `referenced`: also the code behind the stubs of graph views (TypeScript's default: yes; see
    /// `referenced_files`).
    pub stubs: bool,
    /// With `boundary`: how many files it adds at most (default `BOUNDARY_MAX`).
    pub boundary_max: Option<i64>,
}

impl<'a> CollectOptions<'a> {
    /// The options with TypeScript's defaults: `referenced`, measured, with stubs.
    pub fn new(
        root: &'a str,
        index: &'a IndexModel,
        texts: &'a TextCache<'a>,
        explainer: &'a Explainer,
    ) -> CollectOptions<'a> {
        CollectOptions {
            root,
            index,
            texts,
            explainer,
            choice: None,
            measure: true,
            stubs: true,
            boundary_max: None,
        }
    }
}

/// `[...].sort()`: by UTF-16 code unit.
fn sorted(mut paths: Vec<String>) -> Vec<String> {
    paths.sort_by(|a, b| cmp(a, b));
    paths
}

/// Working-tree text of the files to embed: the files the explainer references (`choice` absent or `referenced`,
/// see `referenced_files`), those plus a boundary of callers, callees and tests around its anchored symbols
/// (`boundary`, see `boundary_files`), or every indexed file (`all`).
///
/// `Err` is what TypeScript throws: an error of `referenced_files`, or the `TypeError` of a `review` without a
/// `scope`.
pub fn collect_files(opts: &CollectOptions<'_>) -> Result<CollectedFiles, xpl_core::Error> {
    let choice = opts.choice.unwrap_or(FilesChoice::Referenced);
    let mut paths: Vec<String>;
    let mut referenced = None;
    let mut boundary = None;
    if choice == FilesChoice::All {
        paths = opts
            .index
            .files()
            .iter()
            .map(|file| file.path.clone())
            .collect();
    } else {
        paths = referenced_files(
            opts.explainer,
            opts.index,
            &ReferencedFilesOptions { stubs: opts.stubs },
        )?;
        referenced = Some(paths.len() as i64);
        if choice == FilesChoice::Boundary {
            let found = boundary_files(opts.explainer, opts.index, &paths, opts.boundary_max);
            paths.extend(found.added.iter().map(|entry| entry.file.clone()));
            paths = sorted(paths);
            boundary = Some(found);
        }
    }
    // a change is reviewed file by file: every changed file that exists at head goes in, whatever the selection
    let mut changed = None;
    if let Some(change) = opts.explainer.get("change") {
        let heads: Vec<String> = head_paths_of(Some(change))
            .into_iter()
            .filter(|path| opts.index.has_file(path))
            .collect();
        let have: HashSet<&String> = paths.iter().collect();
        let added: Vec<String> = heads
            .iter()
            .filter(|path| !have.contains(path))
            .cloned()
            .collect();
        if !added.is_empty() {
            paths.extend(added.iter().cloned());
            paths = sorted(paths);
        }
        changed = Some(ChangedSelection {
            files: heads.len() as i64,
            added,
        });
    }
    // Preserve the evidence explicitly covered by an author's review when reopening offline.
    if let Some(review) = opts
        .explainer
        .get("review")
        .filter(|review| js_truthy(Some(review)))
    {
        let scope = match review.get("scope") {
            Some(scope) if !scope.is_null() => scope,
            // `review.scope.source` of a review without a scope
            other => {
                let what = if other.is_none() { "undefined" } else { "null" };
                return Err(xpl_core::Error::new(format!(
                    "Cannot read properties of {what} (reading 'source')"
                )));
            }
        };
        let unique: IndexSet<String> = paths
            .into_iter()
            .chain(review_source_files(scope, opts.index))
            .collect();
        paths = sorted(unique.into_iter().collect());
    }
    let mut files = JsonMap::new();
    let mut embedded_bytes = 0;
    for path in &paths {
        let Some(text) = opts.texts.text(path) else {
            continue;
        };
        embedded_bytes += text.as_str().len() as i64;
        files.insert(path.clone(), Value::String(text.as_str().to_string()));
    }
    Ok(CollectedFiles {
        files,
        paths,
        choice,
        referenced,
        boundary,
        changed,
        embedded_bytes,
        indexed_files: opts.index.files().len() as i64,
        indexed_bytes: if opts.measure {
            indexed_bytes(opts.root, opts.index)
        } else {
            0
        },
    })
}

string_enum! {
    /// `IndexChoice`.
    pub enum IndexChoice {
        Full = "full",
        Pruned = "pruned",
    }
}

/// What `xpl bundle` embeds of the index when `--embed-index` is not given: all of it with `--files all`.
pub fn default_index_choice(files: FilesChoice) -> IndexChoice {
    if files == FilesChoice::All {
        IndexChoice::Full
    } else {
        IndexChoice::Pruned
    }
}

/// `EmbeddedIndex.symbols` and `.refs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct EmbeddedCount {
    pub embedded: i64,
    pub indexed: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedIndex<'i> {
    /// What goes into the bundle: the index itself, or a pruned copy of it (`index.pruned` says what it had).
    pub index: Cow<'i, SymbolIndex>,
    /// The selection made: the whole index, or the pruned one.
    pub choice: IndexChoice,
    /// Something was dropped (`choice` is `pruned` and the explainer did not need everything).
    pub pruned: bool,
    /// Size of the embedded index and of the whole one, as compact JSON (UTF-8 bytes).
    pub bytes: i64,
    pub full_bytes: i64,
    /// Size of the embedded index as the page holds it, packed (`pack_index`): what it adds to the page.
    pub packed_bytes: i64,
    /// Symbols and references embedded, and in the whole index.
    pub symbols: EmbeddedCount,
    pub refs: EmbeddedCount,
}

fn index_bytes(index: &SymbolIndex) -> i64 {
    serde_json::to_string(index).map_or(0, |json| json.len() as i64)
}

fn packed_bytes(index: &SymbolIndex) -> i64 {
    serde_json::to_string(&pack_index(index)).map_or(0, |json| json.len() as i64)
}

/// The options of [`embed_index`].
pub struct EmbedOptions<'a> {
    pub index: &'a SymbolIndex,
    /// `index` as an `IndexModel`, when one is at hand.
    pub model: Option<&'a IndexModel>,
    pub explainer: &'a Explainer,
    /// The files whose code is embedded (`CollectedFiles.paths`).
    pub files: &'a [String],
    /// Default `pruned`.
    pub choice: Option<IndexChoice>,
}

/// The index the bundle carries. `pruned` (the default with `--files referenced`) cuts it down to what the viewer
/// can draw for this explainer with the code of `files` embedded: see `prune_index` in core for what stays and why the
/// viewer derives the same from it. `full` embeds the index as it is. `model` is `index` as an `IndexModel`, when one
/// is at hand.
pub fn embed_index<'a>(opts: &EmbedOptions<'a>) -> Result<EmbeddedIndex<'a>, xpl_core::Error> {
    let choice = opts.choice.unwrap_or(IndexChoice::Pruned);
    let full_bytes = index_bytes(opts.index);
    let indexed_symbols = opts.index.symbols.len() as i64;
    let indexed_refs = opts.index.refs.len() as i64;
    if choice == IndexChoice::Full {
        return Ok(EmbeddedIndex {
            index: Cow::Borrowed(opts.index),
            choice,
            pruned: false,
            bytes: full_bytes,
            full_bytes,
            packed_bytes: packed_bytes(opts.index),
            symbols: EmbeddedCount {
                embedded: indexed_symbols,
                indexed: indexed_symbols,
            },
            refs: EmbeddedCount {
                embedded: indexed_refs,
                indexed: indexed_refs,
            },
        });
    }
    let prune = PruneOptions {
        files: opts.files,
        explainer: Some(opts.explainer),
        both_ends: None,
    };
    let (index, pruned, symbols, refs) = match opts.model {
        Some(model) => {
            let result = prune_index(model, &prune)?;
            (result.index, result.pruned, result.symbols, result.refs)
        }
        None => {
            let model = IndexModel::new(opts.index.clone());
            let result = prune_index(&model, &prune)?;
            let index = Cow::Owned(result.index.into_owned());
            (index, result.pruned, result.symbols, result.refs)
        }
    };
    Ok(EmbeddedIndex {
        bytes: if pruned {
            index_bytes(&index)
        } else {
            full_bytes
        },
        packed_bytes: packed_bytes(&index),
        index,
        choice,
        pruned,
        full_bytes,
        symbols: EmbeddedCount {
            embedded: symbols.kept,
            indexed: symbols.total,
        },
        refs: EmbeddedCount {
            embedded: refs.kept,
            indexed: refs.total,
        },
    })
}

/// What [`collect_base_files`] gives.
#[derive(Clone, Debug, PartialEq)]
pub struct BaseFiles {
    /// Base text by `ChangedFile.path`.
    pub files: JsonMap,
    pub bytes: i64,
    pub missing: Vec<String>,
}

/// The code before the change (`ViewerBundle.baseFiles`): the base text of the changed files a page can show
/// (`base_source_files`: modified, renamed or deleted, and not left out by the index unless a base anchor points
/// into it), keyed by its `ChangedFile.path`. `missing` lists the files whose base text could not be read (no git).
/// `None` without a change record.
pub fn collect_base_files(
    explainer: &Explainer,
    index: &IndexModel,
    texts: &TextCache<'_>,
) -> Option<BaseFiles> {
    let change = explainer.get("change")?;
    let base = js_string(change.get("base"));
    let mut files = JsonMap::new();
    let mut missing = Vec::new();
    let mut bytes = 0;
    for file in base_source_files(explainer, index) {
        let path = js_string(file.get("path"));
        let Some(text) = texts.text_at(&base, base_path_of(file)) else {
            missing.push(path);
            continue;
        };
        bytes += text.as_str().len() as i64;
        files.insert(path, Value::String(text.as_str().to_string()));
    }
    Some(BaseFiles {
        files,
        bytes,
        missing,
    })
}

/// Anchors that no longer match the code: `drifted` (their text changed) and `missing` (their code is gone).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Drift {
    pub total: i64,
    pub drifted: i64,
    pub missing: i64,
}

/// The explainer as the page must show it: every anchor re-resolved against the index and the code that go into
/// the page. The `resolved` stored in the file is a cache from the last `xpl resolve --write`; code that moved
/// since then would otherwise be highlighted at its old lines with status `ok`. Here an anchor whose text is found
/// at new lines gets them (status `moved`), and one whose text changed or is gone says so (`drifted`, `missing`).
/// Nothing is written back.
pub fn fresh_anchors(
    explainer: &Explainer,
    index: &IndexModel,
    texts: &TextCache<'_>,
) -> Result<(Explainer, Drift), xpl_core::Error> {
    let index_path = explainer
        .get("index")
        .and_then(|index| index.get("path"))
        .filter(|path| js_truthy(Some(path)))
        .map(|path| js_string(Some(path)));
    let (fresh, report) =
        reresolve_explainer(explainer, index, texts, &ResolveOptions { index_path })?;
    let drift = Drift {
        total: report.total as i64,
        drifted: report.counts.drifted as i64,
        missing: report.counts.missing as i64,
    };
    Ok((fresh, drift))
}

/// `92 anchors drifted (their code changed) and 2 are missing (their code is gone)`, the part of a drift message
/// that says how much; "" when nothing drifted.
pub fn describe_drift(drift: &Drift) -> String {
    let mut parts: Vec<String> = Vec::new();
    if drift.drifted > 0 {
        parts.push(format!(
            "{} drifted ({} code changed)",
            plural(drift.drifted, "anchor"),
            if drift.drifted == 1 { "its" } else { "their" }
        ));
    }
    if drift.missing > 0 {
        let what = format!(
            "missing ({} code is gone)",
            if drift.missing == 1 { "its" } else { "their" }
        );
        let verb = if drift.missing == 1 { "is" } else { "are" };
        parts.push(if parts.is_empty() {
            format!("{} {verb} {what}", plural(drift.missing, "anchor"))
        } else {
            format!("{} {verb} {what}", drift.missing)
        });
    }
    parts.join(" and ")
}

/// The parts of [`make_bundle`].
#[derive(Clone, Debug)]
pub struct BundleParts {
    pub explainer: Explainer,
    /// `ViewerBundle.index`: a `SymbolIndex` as JSON (`serde_json::to_value`).
    pub index: Value,
    pub files: JsonMap,
    pub base_files: Option<JsonMap>,
    /// `explore` or `present`.
    pub mode: Option<String>,
    pub tour: Option<String>,
    pub server: Option<Value>,
}

pub fn make_bundle(parts: BundleParts) -> ViewerBundle {
    let mut bundle = JsonMap::new();
    bundle.insert("schema".to_string(), Value::from(BUNDLE_SCHEMA));
    bundle.insert("explainer".to_string(), Value::Object(parts.explainer.0));
    bundle.insert("index".to_string(), parts.index);
    bundle.insert("files".to_string(), Value::Object(parts.files));
    if let Some(base_files) = parts.base_files {
        bundle.insert("baseFiles".to_string(), Value::Object(base_files));
    }
    if let Some(mode) = parts.mode {
        bundle.insert("mode".to_string(), Value::String(mode));
    }
    if let Some(tour) = parts.tour {
        bundle.insert("tour".to_string(), Value::String(tour));
    }
    if let Some(server) = parts.server {
        bundle.insert("server".to_string(), server);
    }
    bundle
}
