//! Port of `packages/indexer/src/hash.ts`.
//!
//! Hashing of line ranges with the exact semantics of `xpl_core`'s `hash_text(slice_lines(text, range))`
//! (preserve every line, join with `\n`, versioned SHA-256, first 12 hex chars).
//!
//! Symbols nest, so a file's lines are hashed many times (a class, each of its methods, ...). `FileHasher`
//! feeds the lines to SHA-256 one by one instead of joining them first.
//!
//! TypeScript has two algorithms (a pure-JS SHA-256 in core, Node's native one here) and falls back to
//! core's when they disagree. Rust has one SHA-256, so there is no fallback; `fast_hashing_matches_core`
//! stays as the check that both ways of feeding it give one value (tests/hash.rs checks this too).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};
use xpl_core::{hash_text, Hash};

const SAMPLE_LINES: &[&str] = &[
    "  indented\t",
    "",
    "\u{a0}nbsp\u{a0}",
    "   ",
    "café 😀",
    "\u{feff}bom",
    "last",
];

fn digest<S: AsRef<str>>(lines: &[S]) -> Hash {
    let mut sha = Sha256::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            sha.update(b"\n");
        }
        sha.update(line.as_ref().as_bytes());
    }
    let mut out = String::from("sha256-v2:");
    for byte in &sha.finalize()[..6] {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

static FAST_OK: OnceLock<bool> = OnceLock::new();

/// Does `FileHasher` produce the same values as core's `hash_text`? Checked once, on a fixed sample.
pub fn fast_hashing_matches_core() -> bool {
    *FAST_OK.get_or_init(|| digest(SAMPLE_LINES) == hash_text(&SAMPLE_LINES.join("\n")))
}

/// Hashes ranges of one file's lines.
#[derive(Debug)]
pub struct FileHasher<'a, S: AsRef<str>> {
    lines: &'a [S],
    // Symbols often share their lines: each of 2000 JSON keys on one long line would hash that line again.
    hashes: RefCell<HashMap<(i64, i64), Hash>>,
}

impl<'a, S: AsRef<str>> FileHasher<'a, S> {
    /// `lines` = `split_lines(text)`.
    pub fn new(lines: &'a [S]) -> FileHasher<'a, S> {
        FileHasher {
            lines,
            hashes: RefCell::default(),
        }
    }

    /// `hash_text(slice_lines(text, range))`: the hash of the full lines `start_line..=end_line` (1-based).
    pub fn hash_range(&self, start_line: i64, end_line: i64) -> Hash {
        self.hashes
            .borrow_mut()
            .entry((start_line, end_line))
            .or_insert_with(|| {
                let from = start_line.max(1);
                let to = end_line.min(self.lines.len() as i64);
                if to < from {
                    return digest::<&str>(&[]);
                }
                digest(&self.lines[from as usize - 1..to as usize])
            })
            .clone()
    }

    /// The whole file (`hash_text(text)`).
    pub fn hash_file(&self) -> Hash {
        self.hash_range(1, self.lines.len() as i64)
    }
}
