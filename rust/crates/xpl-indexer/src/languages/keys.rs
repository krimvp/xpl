//! Port of `packages/indexer/src/languages/keys.ts`.
//!
//! Shared bookkeeping of the config-format packs (YAML, JSON, TOML): every mapping key becomes a symbol of kind
//! `key` whose path is the dotted key path (sequence items are addressed by index, `workers.0.name`).

use xpl_core::SymbolKind;

use super::types::{Span, SymbolDraft};

/// Keys nested deeper than this are not symbols (ARCHITECTURE.md §3).
pub const MAX_KEY_DEPTH: usize = 6;
/// Safety cap per file: data-like documents (translations, fixtures) would otherwise flood the index.
pub const MAX_KEYS_PER_FILE: usize = 2000;
/// Hard bound on nesting we descend into (keys and sequence indices together).
pub const MAX_NESTING: usize = 64;

#[derive(Debug, Default)]
pub struct KeyCollector {
    pub drafts: Vec<SymbolDraft>,
    /// Number of keys that were dropped because of `MAX_KEYS_PER_FILE`.
    pub skipped: usize,
    pub depth_limited: bool,
    pub nesting_limited: bool,
}

impl KeyCollector {
    pub fn new() -> KeyCollector {
        KeyCollector::default()
    }

    /// Record a key symbol; false when the per-file cap is reached (the key is dropped).
    pub fn add(&mut self, path: &str, span: Span, parent_path: Option<&str>) -> bool {
        if self.drafts.len() >= MAX_KEYS_PER_FILE {
            self.skipped += 1;
            return false;
        }
        let mut draft = SymbolDraft::new(path, SymbolKind::Key, span);
        draft.parent_path = parent_path.map(str::to_string);
        self.drafts.push(draft);
        true
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.skipped > 0 {
            warnings.push(format!(
                "{} keys beyond the first {MAX_KEYS_PER_FILE} were not indexed",
                self.skipped
            ));
        }
        if self.depth_limited {
            warnings.push(format!(
                "Keys beyond depth {MAX_KEY_DEPTH} were not indexed."
            ));
        }
        if self.nesting_limited {
            warnings.push(format!(
                "Structure beyond nesting depth {MAX_NESTING} was not indexed."
            ));
        }
        warnings
    }
}
