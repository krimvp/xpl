//! Port of `packages/core/src/index-model.ts`.
//!
//! `IndexModel`: read-only lookup structures over a `SymbolIndex` (files by path, symbols by id and
//! per file, symbol children, refs by from/to, derived directories, innermost symbol at a line).
//! Built once per index; everything else in core (anchors, model, graph, ...) goes through it.
//!
//! This module is a leaf (it imports only the schema types and `util`), so ids.rs can depend on it.
//!
//! What differs from TypeScript:
//!
//! - The model owns its index (an `Arc<SymbolIndex>`), and its lists are positions into it. A list comes
//!   back as a [`Subset`]: iterate it, ask its `len()`, `get(i)`, or `to_vec()`.
//! - There is no `asIndexModel`. TypeScript lets a function take an index or a model and memoises the model
//!   per index object. Here every function takes `&IndexModel`: build it once (`IndexModel::new`) and pass it.
//! - A default argument (`limit = 5`) is an ordinary argument; the doc comment names the default.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::constants::TEST_FILE_GLOBS;
use crate::glob::matches_any_glob;
use crate::schema::{
    FilePath, Hash, IndexedFile, IndexedSymbol, Reference, SymbolId, SymbolIndex, SymbolKind,
};
use crate::util::cmp;

/// Directory part of a repo-relative path (`""` for files at the repo root).
pub fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(slash) => &path[..slash],
        None => "",
    }
}

/// Last segment of a path (`src/a.ts` -> `a.ts`).
pub fn base_name(path: &str) -> &str {
    match path.rfind('/') {
        Some(slash) => &path[slash + 1..],
        None => path,
    }
}

/// Last segment of a dotted symbol path, without a duplicate suffix (`Runner.dispatch~2` -> `dispatch`).
fn last_segment(path: &str) -> &str {
    let segment = match path.rfind('.') {
        Some(dot) => &path[dot + 1..],
        None => path,
    };
    // `.replace(/~\d+$/, "")`
    let digits = segment.trim_end_matches(|c: char| c.is_ascii_digit());
    match digits.strip_suffix('~') {
        Some(name) if digits.len() < segment.len() => name,
        _ => segment,
    }
}

/// The symbol path without its last segment (`Runner.dispatch` -> `Runner`; `""` for a top-level symbol).
fn parent_path_of(path: &str) -> &str {
    match path.rfind('.') {
        Some(dot) => &path[..dot],
        None => "",
    }
}

/// Is this file test code (see `TEST_FILE_GLOBS`)?
pub fn is_test_file(path: &str) -> bool {
    matches_any_glob(path, &TEST_FILE_GLOBS)
}

/// What is known about a symbol that vanished (renamed or deleted), to rank the candidates that might be
/// it. Everything is optional; `suggest_symbols` uses what it is given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SymbolHint {
    /// Its kind, when known: same-kind siblings come first.
    pub kind: Option<SymbolKind>,
    /// Its size in lines (a whole-symbol anchor remembers the range it had).
    pub lines: Option<i64>,
    /// Its hash (a whole-symbol anchor remembers it): a symbol with identical text is where it moved to.
    pub hash: Option<Hash>,
}

/// 0..1: how alike two names are (case-insensitive edit distance, or containment).
pub fn name_similarity(a: &str, b: &str) -> f64 {
    let x = a.to_lowercase();
    let y = b.to_lowercase();
    if x == y {
        return 1.0;
    }
    // lengths and the edit distance count UTF-16 code units, as `x.length` and `x[i]` do
    let xu: Vec<u16> = x.encode_utf16().collect();
    let yu: Vec<u16> = y.encode_utf16().collect();
    let longest = xu.len().max(yu.len());
    if longest == 0 {
        return 0.0;
    }
    let shortest = xu.len().min(yu.len());
    let by_distance = 1.0 - edit_distance(&xu, &yu, longest) as f64 / longest as f64;
    let contained = if shortest > 0 && (x.contains(&y) || y.contains(&x)) {
        0.5 + (0.5 * shortest as f64) / longest as f64
    } else {
        0.0
    };
    by_distance.max(contained)
}

/// 0..1: how close two line counts are.
fn size_similarity(a: i64, b: i64) -> f64 {
    1.0 - (a - b).abs() as f64 / a.max(b).max(1) as f64
}

/// Some entries of a list of the index, in the model's order: what TypeScript returns as a
/// `readonly T[]` (the files sorted by path, the symbols of a file, the references to a symbol).
/// It borrows from the model and copies nothing.
#[derive(Debug)]
pub struct Subset<'a, T> {
    items: &'a [T],
    order: &'a [u32],
}

impl<T> Clone for Subset<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Subset<'_, T> {}

impl<'a, T> Subset<'a, T> {
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// `list[i]`.
    pub fn get(&self, i: usize) -> Option<&'a T> {
        self.order.get(i).map(|at| &self.items[*at as usize])
    }

    pub fn first(&self) -> Option<&'a T> {
        self.get(0)
    }

    pub fn last(&self) -> Option<&'a T> {
        self.order.last().map(|at| &self.items[*at as usize])
    }

    pub fn iter(&self) -> SubsetIter<'a, T> {
        SubsetIter {
            items: self.items,
            order: self.order.iter(),
        }
    }

    pub fn to_vec(&self) -> Vec<&'a T> {
        self.iter().collect()
    }
}

impl<'a, T> IntoIterator for Subset<'a, T> {
    type Item = &'a T;
    type IntoIter = SubsetIter<'a, T>;
    fn into_iter(self) -> SubsetIter<'a, T> {
        self.iter()
    }
}

impl<'a, T> IntoIterator for &Subset<'a, T> {
    type Item = &'a T;
    type IntoIter = SubsetIter<'a, T>;
    fn into_iter(self) -> SubsetIter<'a, T> {
        self.iter()
    }
}

/// The iterator of a [`Subset`].
#[derive(Debug, Clone)]
pub struct SubsetIter<'a, T> {
    items: &'a [T],
    order: std::slice::Iter<'a, u32>,
}

impl<'a, T> Iterator for SubsetIter<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<&'a T> {
        self.order.next().map(|at| &self.items[*at as usize])
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.order.size_hint()
    }
}

impl<T> DoubleEndedIterator for SubsetIter<'_, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.order.next_back().map(|at| &self.items[*at as usize])
    }
}

impl<T> ExactSizeIterator for SubsetIter<'_, T> {}

/// Direct children of a directory: what `dirChildren` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirChildren<'a> {
    pub dirs: &'a [String],
    pub files: &'a [String],
}

#[derive(Debug, Default)]
struct DirEntry {
    dirs: Vec<String>,
    files: Vec<String>,
}

const NONE: &[u32] = &[];

#[derive(Debug)]
pub struct IndexModel {
    index: Arc<SymbolIndex>,
    /// Positions in `index.files`, sorted by path.
    files: Vec<u32>,
    /// Positions in `index.symbols`, sorted by file then range.
    symbols: Vec<u32>,
    directories: Vec<String>,

    // The maps below are looked up by key and never iterated, so a `HashMap` cannot change an order.
    file_map: HashMap<FilePath, u32>,
    symbol_map: HashMap<SymbolId, u32>,
    by_file: HashMap<FilePath, Vec<u32>>,
    by_file_path: HashMap<String, u32>,
    child_map: HashMap<SymbolId, Vec<u32>>,
    top_level_map: HashMap<FilePath, Vec<u32>>,
    from_map: HashMap<SymbolId, Vec<u32>>,
    to_map: HashMap<SymbolId, Vec<u32>>,
    dir_set: HashSet<String>,
    dir_child_map: HashMap<String, DirEntry>,
    dir_files_map: HashMap<String, Vec<String>>,
    /// Depth of each symbol (by position in `index.symbols`): how many parents it has in the index.
    depths: Vec<u32>,
}

fn file_path_key(file: &str, path: &str) -> String {
    format!("{file}\0{path}")
}

impl IndexModel {
    pub fn new(index: impl Into<Arc<SymbolIndex>>) -> IndexModel {
        let index: Arc<SymbolIndex> = index.into();

        // First occurrence wins when an index (wrongly) repeats a path or an id.
        let mut sorted_files: Vec<u32> = (0..index.files.len() as u32).collect();
        sorted_files.sort_by(|a, b| {
            cmp(
                &index.files[*a as usize].path,
                &index.files[*b as usize].path,
            )
        });
        let mut file_map: HashMap<FilePath, u32> = HashMap::new();
        let files: Vec<u32> = sorted_files
            .into_iter()
            .filter(|at| {
                let path = &index.files[*at as usize].path;
                if file_map.contains_key(path) {
                    return false;
                }
                file_map.insert(path.clone(), *at);
                true
            })
            .collect();

        let mut seen_ids: HashSet<&str> = HashSet::new();
        let mut symbols: Vec<u32> = (0..index.symbols.len() as u32)
            .filter(|at| seen_ids.insert(index.symbols[*at as usize].id.as_str()))
            .collect();
        symbols.sort_by(|a, b| {
            let (a, b) = (&index.symbols[*a as usize], &index.symbols[*b as usize]);
            cmp(&a.file, &b.file)
                .then(a.range.start_line.cmp(&b.range.start_line))
                .then(b.range.end_line.cmp(&a.range.end_line))
                .then_with(|| cmp(&a.id, &b.id))
        });
        let mut symbol_map: HashMap<SymbolId, u32> = HashMap::new();
        let mut by_file_path: HashMap<String, u32> = HashMap::new();
        let mut by_file: HashMap<FilePath, Vec<u32>> = HashMap::new();
        for at in &symbols {
            let sym = &index.symbols[*at as usize];
            symbol_map.insert(sym.id.clone(), *at);
            by_file_path.insert(file_path_key(&sym.file, &sym.path), *at);
            by_file.entry(sym.file.clone()).or_default().push(*at);
        }
        // TypeScript walks the lists of `byFile`; walking all symbols in their sorted order fills each list
        // of children and each list of top-level symbols in the same order, since one list holds one file.
        let mut child_map: HashMap<SymbolId, Vec<u32>> = HashMap::new();
        let mut top_level_map: HashMap<FilePath, Vec<u32>> = HashMap::new();
        for at in &symbols {
            let sym = &index.symbols[*at as usize];
            let parent = sym
                .parent
                .as_ref()
                .and_then(|parent| symbol_map.get(parent))
                .map(|parent| &index.symbols[*parent as usize]);
            match parent {
                Some(parent) if parent.file == sym.file => {
                    child_map.entry(parent.id.clone()).or_default().push(*at)
                }
                _ => top_level_map.entry(sym.file.clone()).or_default().push(*at),
            }
        }

        let mut from_map: HashMap<SymbolId, Vec<u32>> = HashMap::new();
        let mut to_map: HashMap<SymbolId, Vec<u32>> = HashMap::new();
        for (at, reference) in index.refs.iter().enumerate() {
            from_map
                .entry(reference.from.clone())
                .or_default()
                .push(at as u32);
            to_map
                .entry(reference.to.clone())
                .or_default()
                .push(at as u32);
        }

        // Directories: every ancestor of every file, root excluded.
        let mut dir_set: HashSet<String> = HashSet::new();
        let mut dir_child_map: HashMap<String, DirEntry> = HashMap::new();
        let mut dir_files_map: HashMap<String, Vec<String>> = HashMap::new();
        dir_child_map.insert(String::new(), DirEntry::default());
        dir_files_map.insert(String::new(), Vec::new());
        for at in &files {
            let path = &index.files[*at as usize].path;
            let dir = dir_of(path);
            dir_files_map
                .entry(String::new())
                .or_default()
                .push(path.clone());
            let mut chain = String::new();
            if !dir.is_empty() {
                for segment in dir.split('/') {
                    let parent = chain.clone();
                    chain = if parent.is_empty() {
                        segment.to_string()
                    } else {
                        format!("{parent}/{segment}")
                    };
                    if !dir_set.contains(&chain) {
                        dir_set.insert(chain.clone());
                        dir_child_map.insert(chain.clone(), DirEntry::default());
                        dir_files_map.insert(chain.clone(), Vec::new());
                        dir_child_map
                            .entry(parent)
                            .or_default()
                            .dirs
                            .push(chain.clone());
                    }
                    dir_files_map
                        .entry(chain.clone())
                        .or_default()
                        .push(path.clone());
                }
            }
            dir_child_map
                .entry(dir.to_string())
                .or_default()
                .files
                .push(path.clone());
        }
        let mut directories: Vec<String> = dir_set.iter().cloned().collect();
        directories.sort_by(|a, b| cmp(a, b));
        for entry in dir_child_map.values_mut() {
            entry.dirs.sort_by(|a, b| cmp(a, b));
            entry.files.sort_by(|a, b| cmp(a, b));
        }

        let depths = index
            .symbols
            .iter()
            .map(|sym| {
                let mut depth = 0;
                let mut cur = sym.parent.as_ref();
                while let Some(parent) = cur {
                    if depth >= 64 {
                        break;
                    }
                    depth += 1;
                    cur = symbol_map
                        .get(parent)
                        .and_then(|at| index.symbols[*at as usize].parent.as_ref());
                }
                depth
            })
            .collect();

        IndexModel {
            index,
            files,
            symbols,
            directories,
            file_map,
            symbol_map,
            by_file,
            by_file_path,
            child_map,
            top_level_map,
            from_map,
            to_map,
            dir_set,
            dir_child_map,
            dir_files_map,
            depths,
        }
    }

    /// The index the model was built from.
    pub fn index(&self) -> &SymbolIndex {
        &self.index
    }

    /// The index the model was built from, shared.
    pub fn index_arc(&self) -> &Arc<SymbolIndex> {
        &self.index
    }

    /// The index's commit id.
    pub fn commit(&self) -> &str {
        &self.index.commit
    }

    /// Files sorted by path.
    pub fn files(&self) -> Subset<'_, IndexedFile> {
        Subset {
            items: &self.index.files,
            order: &self.files,
        }
    }

    /// All symbols, sorted by file then range (outer symbols before the ones they contain).
    pub fn symbols(&self) -> Subset<'_, IndexedSymbol> {
        self.symbol_subset(Some(&self.symbols))
    }

    /// Every reference, in index order.
    pub fn refs(&self) -> &[Reference] {
        &self.index.refs
    }

    /// Every directory that contains an indexed file (the root excluded), sorted.
    pub fn directories(&self) -> &[String] {
        &self.directories
    }

    fn symbol_subset<'a>(&'a self, order: Option<&'a Vec<u32>>) -> Subset<'a, IndexedSymbol> {
        Subset {
            items: &self.index.symbols,
            order: order.map_or(NONE, Vec::as_slice),
        }
    }

    fn ref_subset<'a>(&'a self, order: Option<&'a Vec<u32>>) -> Subset<'a, Reference> {
        Subset {
            items: &self.index.refs,
            order: order.map_or(NONE, Vec::as_slice),
        }
    }

    // ─── Files and directories ────────────────────────────────────────────────────────────────────

    pub fn file(&self, path: &str) -> Option<&IndexedFile> {
        self.file_map
            .get(path)
            .map(|at| &self.index.files[*at as usize])
    }

    pub fn has_file(&self, path: &str) -> bool {
        self.file_map.contains_key(path)
    }

    /// True for a directory that contains an indexed file. `""` (the repo root) is not a directory here.
    pub fn has_directory(&self, path: &str) -> bool {
        self.dir_set.contains(path)
    }

    /// Parent directory of a directory (`""` = the repo root), or `None` when `path` is unknown.
    pub fn dir_parent<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.dir_set.contains(path).then(|| dir_of(path))
    }

    /// Direct children of a directory (`""` = the repo root): subdirectories, then files; both sorted.
    pub fn dir_children(&self, path: &str) -> DirChildren<'_> {
        match self.dir_child_map.get(path) {
            Some(entry) => DirChildren {
                dirs: &entry.dirs,
                files: &entry.files,
            },
            None => DirChildren {
                dirs: &[],
                files: &[],
            },
        }
    }

    /// Every indexed file under a directory, recursively, sorted (`""` = all files).
    pub fn files_under(&self, path: &str) -> &[String] {
        self.dir_files_map.get(path).map_or(&[], Vec::as_slice)
    }

    // ─── Symbols ──────────────────────────────────────────────────────────────────────────────────

    pub fn symbol(&self, id: &str) -> Option<&IndexedSymbol> {
        self.symbol_map
            .get(id)
            .map(|at| &self.index.symbols[*at as usize])
    }

    /// Symbol by file and symbol path (not a `SymbolId`).
    pub fn symbol_at(&self, file: &str, path: &str) -> Option<&IndexedSymbol> {
        self.by_file_path
            .get(&file_path_key(file, path))
            .map(|at| &self.index.symbols[*at as usize])
    }

    /// Symbols of a file sorted by range: by start line, outer symbols before the ones they contain.
    pub fn symbols_in_file(&self, file: &str) -> Subset<'_, IndexedSymbol> {
        self.symbol_subset(self.by_file.get(file))
    }

    /// Symbols of a file without a parent in that file, sorted by range.
    pub fn top_level_symbols(&self, file: &str) -> Subset<'_, IndexedSymbol> {
        self.symbol_subset(self.top_level_map.get(file))
    }

    /// Direct child symbols of a symbol (by `IndexedSymbol.parent`), sorted by range.
    pub fn child_symbols(&self, id: &str) -> Subset<'_, IndexedSymbol> {
        self.symbol_subset(self.child_map.get(id))
    }

    /// The parent symbol, when the symbol has one that is in the index.
    pub fn parent_symbol(&self, id: &str) -> Option<&IndexedSymbol> {
        let parent = self.symbol(id)?.parent.as_ref()?;
        self.symbol(parent)
    }

    /// True when `ancestor` is `id` itself or one of its parents (via `IndexedSymbol.parent`).
    pub fn symbol_within(&self, id: &str, ancestor: &str) -> bool {
        let mut cur = Some(id);
        let mut hops = 0;
        while let Some(at) = cur {
            if hops >= 64 {
                break;
            }
            if at == ancestor {
                return true;
            }
            cur = self.symbol(at).and_then(|sym| sym.parent.as_deref());
            hops += 1;
        }
        false
    }

    /// The innermost symbol whose line range contains `line` (1-based): the smallest range; on equal
    /// ranges the deeper one (following `parent`). `None` when the line is outside every symbol.
    pub fn innermost_symbol_at(&self, file: &str, line: i64) -> Option<&IndexedSymbol> {
        let mut best: Option<&IndexedSymbol> = None;
        let mut best_span = i64::MAX;
        let mut best_depth: i64 = -1;
        let order = self.by_file.get(file)?;
        for at in order {
            let sym = &self.index.symbols[*at as usize];
            if sym.range.start_line > line {
                break;
            }
            if sym.range.end_line < line {
                continue;
            }
            let span = sym.range.end_line - sym.range.start_line;
            let depth = i64::from(self.depths[*at as usize]);
            if span < best_span || (span == best_span && depth >= best_depth) {
                best = Some(sym);
                best_span = span;
                best_depth = depth;
            }
        }
        best
    }

    // ─── Module scopes ────────────────────────────────────────────────────────────────────────────

    /// Module scope id of a file: `"<file>#"`.
    pub fn module_scope_id(&self, file: &str) -> SymbolId {
        format!("{file}#")
    }

    /// True for `"<file>#"` ids whose file is in the index.
    pub fn is_module_scope(&self, id: &str) -> bool {
        id.len() > 1
            && id
                .strip_suffix('#')
                .is_some_and(|file| self.file_map.contains_key(file))
    }

    /// File of a symbol id or a module scope id; `None` when neither is in the index.
    pub fn file_of_symbol_id(&self, id: &str) -> Option<&str> {
        if let Some(sym) = self.symbol(id) {
            return Some(&sym.file);
        }
        if id.len() > 1 {
            if let Some(file) = id.strip_suffix('#') {
                if let Some(known) = self.file(file) {
                    return Some(&known.path);
                }
            }
        }
        None
    }

    // ─── References ───────────────────────────────────────────────────────────────────────────────

    /// References whose `from` is this symbol id (or module scope id), in index order.
    pub fn refs_from(&self, id: &str) -> Subset<'_, Reference> {
        self.ref_subset(self.from_map.get(id))
    }

    /// References whose `to` is this symbol id (or module scope id), in index order.
    pub fn refs_to(&self, id: &str) -> Subset<'_, Reference> {
        self.ref_subset(self.to_map.get(id))
    }

    // ─── Suggestions (for error messages Claude reads) ────────────────────────────────────────────

    /// Candidates for a symbol path that does not exist in `file` (a typo, or a symbol that was renamed,
    /// moved or deleted), best first:
    ///
    ///   1. a symbol with the very text the missing one had (`hint.hash`; a move, not a rename);
    ///   2. the siblings: same file, same parent (same kind first, when `hint.kind` is known), ranked by
    ///      name similarity and, when `hint.lines` is known, by how close their size is to the old one, so a
    ///      renamed `Runner.dispatch` is found among `Runner`'s methods by its length;
    ///   3. same-named symbols elsewhere: the same name under another parent in the file, the same path in
    ///      another file, the same name in another file;
    ///   4. paths in the file within two edits (typos in the parent part).
    ///
    /// Test files rank after everything else of the same tier and are never preferred over production code
    /// (unless `file` is a test file itself).
    ///
    /// TypeScript's defaults: `limit` 5, an empty `hint`.
    pub fn suggest_symbols(
        &self,
        file: &str,
        path: &str,
        limit: usize,
        hint: &SymbolHint,
    ) -> Vec<&IndexedSymbol> {
        let last = last_segment(path);
        let parent = parent_path_of(path);
        let wanted_lower: Vec<u16> = path.to_lowercase().encode_utf16().collect();
        let from_test = is_test_file(file);
        struct Candidate {
            rank: f64,
            score: f64,
        }
        // keyed by position in `index.symbols`; insertion order is the order of the first offer, as in a `Map`
        let mut found: IndexMap<u32, Candidate> = IndexMap::new();
        let mut offer = |at: u32, rank: f64, score: f64| {
            if let Some(known) = found.get(&at) {
                if known.rank < rank || (known.rank == rank && known.score >= score) {
                    return;
                }
            }
            found.insert(at, Candidate { rank, score });
        };
        let size = |sym: &IndexedSymbol| sym.range.end_line - sym.range.start_line + 1;
        let name_of = |sym: &IndexedSymbol| name_similarity(last, last_segment(&sym.path));
        let size_of = |sym: &IndexedSymbol| match hint.lines {
            None => 0.0,
            Some(lines) => size_similarity(size(sym), lines),
        };
        let similarity = |sym: &IndexedSymbol| match hint.lines {
            None => name_of(sym),
            Some(_) => 0.65 * name_of(sym) + 0.35 * size_of(sym),
        };
        let symbol = |at: u32| &self.index.symbols[at as usize];
        let in_file: &[u32] = self.by_file.get(file).map_or(NONE, Vec::as_slice);

        if let Some(hash) = &hint.hash {
            let same: Vec<u32> = self
                .symbols
                .iter()
                .copied()
                .filter(|at| &symbol(*at).hash == hash && size(symbol(*at)) >= 3)
                .collect();
            if !same.is_empty() && same.len() <= 2 {
                for at in same {
                    offer(at, -1.0, 0.0);
                }
            }
        }
        // A size can only stand in for a name when it points at one sibling: three methods of four lines each
        // say nothing about which of them a deleted four-line method became.
        let same_size: Vec<u32> = match hint.lines {
            Some(lines) if lines >= 3 => in_file
                .iter()
                .copied()
                .filter(|at| {
                    let sym = symbol(*at);
                    parent_path_of(&sym.path) == parent && name_of(sym) < 0.5 && size_of(sym) >= 0.7
                })
                .collect(),
            _ => Vec::new(),
        };
        for at in in_file.iter().copied() {
            let sym = symbol(at);
            if parent_path_of(&sym.path) == parent {
                // A sibling is offered when something about it fits: a similar name, or the one sibling of the old
                // size (a rename keeps the body). Members that merely share the class are not candidates.
                let fits = name_of(sym) >= 0.5 || (same_size.len() == 1 && same_size[0] == at);
                let kind_ok = hint.kind.is_none_or(|kind| sym.kind == kind);
                if fits {
                    offer(at, if kind_ok { 0.0 } else { 0.5 }, similarity(sym));
                }
            } else if last_segment(&sym.path) == last {
                offer(at, 1.0, similarity(sym));
            } else if last_segment(&sym.path).to_lowercase() == last.to_lowercase() {
                offer(at, 1.05, similarity(sym));
            }
        }
        for at in self.symbols.iter().copied() {
            let sym = symbol(at);
            if sym.file == file {
                continue;
            }
            if sym.path == path {
                offer(at, 1.2, 1.0);
            } else if last_segment(&sym.path) == last {
                offer(at, 1.3, similarity(sym));
            }
        }
        // A typo: a path in the same file within two edits.
        for at in in_file.iter().copied() {
            let sym = symbol(at);
            let lower: Vec<u16> = sym.path.to_lowercase().encode_utf16().collect();
            if edit_distance(&lower, &wanted_lower, 2) <= 2 {
                offer(at, 2.0, similarity(sym));
            }
        }

        let mut ranked: Vec<(&IndexedSymbol, f64, f64)> = found
            .iter()
            .map(|(at, c)| {
                let sym = symbol(*at);
                let penalty = if !from_test && is_test_file(&sym.file) {
                    10.0
                } else {
                    0.0
                };
                (sym, c.rank + penalty, c.score)
            })
            .collect();
        ranked.sort_by(|a, b| {
            a.1.partial_cmp(&b.1)
                .unwrap_or(Ordering::Equal)
                .then(b.2.partial_cmp(&a.2).unwrap_or(Ordering::Equal))
                .then_with(|| cmp(&a.0.file, &b.0.file))
                .then(a.0.range.start_line.cmp(&b.0.range.start_line))
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|(sym, _, _)| sym)
            .collect()
    }

    /// Candidate file paths for an unknown path: same base name, then containing the text.
    ///
    /// TypeScript's default: `limit` 5.
    pub fn suggest_files(&self, input: &str, limit: usize) -> Vec<FilePath> {
        // `input.replace(/^\.?\//, "")`
        let stripped = input
            .strip_prefix("./")
            .or_else(|| input.strip_prefix('/'))
            .unwrap_or(input);
        let needle = stripped.to_lowercase();
        let base = base_name(&needle);
        let mut out: Vec<FilePath> = Vec::new();
        let mut add = |path: &FilePath| {
            if out.len() < limit && !out.contains(path) {
                out.push(path.clone());
            }
        };
        for file in self.files() {
            if base_name(&file.path).to_lowercase() == base {
                add(&file.path);
            }
        }
        for file in self.files() {
            if file.path.to_lowercase().contains(&needle) {
                add(&file.path);
            }
        }
        for file in self.files() {
            if !base.is_empty() && file.path.to_lowercase().contains(base) {
                add(&file.path);
            }
        }
        out
    }
}

/// Levenshtein distance, giving up (returning `max + 1`) once it must exceed `max`.
fn edit_distance(a: &[u16], b: &[u16], max: usize) -> usize {
    if a.len().abs_diff(b.len()) > max {
        return max + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = Vec::with_capacity(b.len() + 1);
        row.push(i);
        let mut best = i;
        for j in 1..=b.len() {
            let value = (prev[j] + 1)
                .min(row[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            row.push(value);
            if value < best {
                best = value;
            }
        }
        if best > max {
            return max + 1;
        }
        prev = row;
    }
    prev[b.len()]
}
