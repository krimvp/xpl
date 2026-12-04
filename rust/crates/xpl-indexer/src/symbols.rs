//! Port of `packages/indexer/src/symbols.ts`.
//!
//! From symbol drafts (what a language pack found) to `IndexedSymbol`s (what the index stores), and the
//! innermost-symbol lookup used to attribute reference sites and SCIP occurrences.
//!
//! The framework, not the pack, assigns: ids (`<file>#<path>`), `~2`/`~3` duplicate suffixes (in source
//! order), whole-line ranges, hashes (`hash_text` of the symbol's full lines) and parents.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use xpl_core::{module_scope_id, FilePath, IndexedSymbol, Range, SymbolId};

use crate::ast::{compare_pos, Span, SpanIndex};
use crate::hash::FileHasher;
use crate::languages::types::SymbolDraft;

/// An indexed symbol with the columns the index itself does not store.
///
/// As JSON it is the object TypeScript holds (`symbol`, `span`, `identifier`, `basePath`, `anchorOnly`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolEntry {
    pub symbol: IndexedSymbol,
    /// Full extent including columns.
    pub span: Span,
    /// Source-checked declaration identifier, when the provider supplied one. Not stored in the index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<Span>,
    /// The pack's pre-dedup path (`symbol.path` without a `~N` suffix).
    pub base_path: String,
    /// `SymbolDraft.anchor_only`: never looked up by name, never the target of a reference.
    #[serde(default, skip_serializing_if = "is_false")]
    pub anchor_only: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssembledSymbols {
    /// In source order.
    pub entries: Vec<SymbolEntry>,
}

/// Order drafts by position: earlier start first, then larger extent first, then input order.
fn sort_drafts<'a>(drafts: impl Iterator<Item = &'a SymbolDraft>) -> Vec<&'a SymbolDraft> {
    let mut sorted: Vec<&SymbolDraft> = drafts.collect();
    sorted.sort_by(|a, b| {
        compare_pos(
            a.range.start_line,
            a.range.start_col,
            b.range.start_line,
            b.range.start_col,
        )
        .then_with(|| {
            compare_pos(
                b.range.end_line,
                b.range.end_col,
                a.range.end_line,
                a.range.end_col,
            )
        })
    });
    sorted
}

/// Build the `IndexedSymbol`s of one file. `lines` are the file's lines (`split_lines`).
///
/// TypeScript also takes the file's `FileHasher`; here a hasher holds nothing but the lines, so the function
/// makes its own.
pub fn assemble_symbols<S: AsRef<str>>(
    file: &str,
    lines: &[S],
    drafts: &[SymbolDraft],
) -> AssembledSymbols {
    let hasher = FileHasher::new(lines);
    let sorted = sort_drafts(
        drafts
            .iter()
            .filter(|d| !d.path.is_empty() && d.range.start_line >= 1),
    );

    // Numbering of duplicate paths, in source order.
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let final_paths: Vec<String> = sorted
        .iter()
        .map(|d| {
            let n = seen.entry(d.path.as_str()).or_insert(0);
            *n += 1;
            if *n == 1 {
                d.path.clone()
            } else {
                format!("{}~{n}", d.path)
            }
        })
        .collect();

    // Drafts by pre-dedup path, for parent lookup.
    let mut by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, d) in sorted.iter().enumerate() {
        by_path.entry(d.path.as_str()).or_default().push(i);
    }

    let mut entries = Vec::with_capacity(sorted.len());
    for (i, draft) in sorted.iter().enumerate() {
        let path = &final_paths[i];
        let range = Range {
            start_line: draft.range.start_line,
            start_col: None,
            end_line: draft.range.end_line.max(draft.range.start_line),
            end_col: None,
        };
        let mut symbol = IndexedSymbol {
            id: format!("{file}#{path}"),
            file: file.to_string(),
            path: path.clone(),
            kind: draft.kind,
            hash: hasher.hash_range(range.start_line, range.end_line),
            range,
            parent: None,
            provider: None,
        };
        if let Some(candidates) = draft
            .parent_path
            .as_deref()
            .and_then(|parent| by_path.get(parent))
        {
            // Prefer the candidate that contains the child (innermost such), else the closest one before it.
            let mut best: Option<usize> = None;
            for &c in candidates {
                if c == i {
                    continue;
                }
                let cs = &sorted[c].range;
                let contains = compare_pos(
                    cs.start_line,
                    cs.start_col,
                    draft.range.start_line,
                    draft.range.start_col,
                )
                .is_le()
                    && compare_pos(
                        cs.end_line,
                        cs.end_col,
                        draft.range.end_line,
                        draft.range.end_col,
                    )
                    .is_ge();
                if contains {
                    best = Some(c);
                }
            }
            if best.is_none() {
                best = candidates.iter().copied().rfind(|&c| c < i);
            }
            let best = best.or_else(|| candidates.iter().copied().find(|&c| c != i));
            if let Some(best) = best {
                symbol.parent = Some(format!("{file}#{}", final_paths[best]));
            }
        }
        entries.push(SymbolEntry {
            symbol,
            span: draft.range,
            identifier: None,
            base_path: draft.path.clone(),
            anchor_only: draft.anchor_only,
        });
    }
    AssembledSymbols { entries }
}

/// Innermost-symbol lookup over the built symbols of every file. Used to find the `from` of a reference
/// site and the `to` of a SCIP definition. Positions are 1-based.
///
/// The lookup keeps its own copy of the entries it was built from.
#[derive(Clone, Debug)]
pub struct SymbolLookup {
    entries: Vec<SymbolEntry>,
    /// Positions in `entries`.
    per_file: HashMap<FilePath, SpanIndex<usize>>,
    by_id_map: HashMap<SymbolId, usize>,
}

impl SymbolLookup {
    pub fn new(entries: &[SymbolEntry]) -> SymbolLookup {
        let entries = entries.to_vec();
        let mut by_id_map = HashMap::new();
        let mut order: Vec<&str> = Vec::new();
        let mut grouped: HashMap<&str, Vec<(Span, usize)>> = HashMap::new();
        for (i, entry) in entries.iter().enumerate() {
            // Two entries with one id: the later one answers `get`, as `Map.set` leaves it.
            by_id_map.insert(entry.symbol.id.clone(), i);
            let list = grouped
                .entry(entry.symbol.file.as_str())
                .or_insert_with(|| {
                    order.push(entry.symbol.file.as_str());
                    Vec::new()
                });
            list.push((entry.span, i));
        }
        let per_file = order
            .into_iter()
            .filter_map(|file| Some((file.to_string(), SpanIndex::new(grouped.remove(file)?))))
            .collect();
        SymbolLookup {
            entries,
            per_file,
            by_id_map,
        }
    }

    /// The symbol with this id.
    pub fn get(&self, id: &str) -> Option<&IndexedSymbol> {
        self.entry(id).map(|entry| &entry.symbol)
    }

    /// The entry (symbol + columns) with this id.
    pub fn entry(&self, id: &str) -> Option<&SymbolEntry> {
        self.by_id_map.get(id).map(|&i| &self.entries[i])
    }

    /// The innermost symbol of `file` containing the 1-based position. Without `col` only lines are compared
    /// (a symbol is taken to span its whole lines), which is ambiguous for several symbols on one line.
    pub fn innermost(&self, file: &str, line: i64, col: Option<i64>) -> Option<&IndexedSymbol> {
        self.innermost_entry(file, line, col)
            .map(|entry| &entry.symbol)
    }

    pub fn innermost_entry(&self, file: &str, line: i64, col: Option<i64>) -> Option<&SymbolEntry> {
        let index = self.per_file.get(file)?;
        let found = match col {
            Some(col) => index.innermost(line, col),
            // Line-only query: prefer a symbol that covers the whole line, else one that ends on it.
            None => index
                .innermost(line, 1)
                .or_else(|| index.innermost(line, MAX_SAFE_INTEGER)),
        };
        found.map(|&i| &self.entries[i])
    }

    /// Id of the innermost symbol at the position, or the file's module scope (`"<file>#"`).
    pub fn from_id(&self, file: &str, line: i64, col: Option<i64>) -> SymbolId {
        match self.innermost(file, line, col) {
            Some(symbol) => symbol.id.clone(),
            None => module_scope_id(file),
        }
    }
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
