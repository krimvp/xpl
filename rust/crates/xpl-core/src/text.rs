//! Port of `packages/core/src/text.ts`.
//!
//! Text helpers shared by the indexer, the anchor resolver and the viewer (ARCHITECTURE.md §4.1).
//! Everything that hashes code goes through `hash_text`, so drift detection is consistent everywhere.

use sha2::{Digest, Sha256};

use crate::schema::{Hash, Range};
use crate::util::js_trim;

/// Splits on `\n` or `\r\n`. A trailing newline yields a final empty line, like most editors.
pub fn split_lines(text: &str) -> Vec<&str> {
    // `text.split(/\r?\n/)`: a `\r` counts only right before a `\n`, and only one of them
    let mut lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len() - 1;
    for line in &mut lines[..last] {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

/// Full lines `startLine..endLine` (1-based, inclusive), joined with `\n`. Out-of-range lines are dropped.
pub fn slice_lines(text: &str, range: &Range) -> String {
    slice_line_array(&split_lines(text), range)
}

/// Same as `slice_lines` for text that is already split.
pub fn slice_line_array<S: AsRef<str>>(lines: &[S], range: &Range) -> String {
    let start = range.start_line.max(1);
    let end = range.end_line.min(lines.len() as i64);
    if end < start {
        return String::new();
    }
    let mut out = String::new();
    for (i, line) in lines[(start - 1) as usize..end as usize].iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line.as_ref());
    }
    out
}

/// Trim every line, drop lines that are empty after trimming, join with `\n`.
pub fn normalize_lines<S: AsRef<str>>(lines: &[S]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for line in lines {
        let trimmed = js_trim(line.as_ref());
        if !trimmed.is_empty() {
            out.push(trimmed);
        }
    }
    out.join("\n")
}

/// Versioned source hash: preserve indentation and blank lines; canonicalize CRLF to LF only.
pub fn hash_text(text: &str) -> Hash {
    hash_normalized(&split_lines(text).join("\n"))
}

/// Hash of source text already canonicalized to LF. Never trim source before hashing.
pub fn hash_normalized(normalized: &str) -> Hash {
    let digest = Sha256::digest(normalized.as_bytes());
    let mut out = String::from("sha256-v2:");
    for byte in &digest[..6] {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Hash of lines `range` of `text` (full lines).
pub fn hash_range(text: &str, range: &Range) -> Hash {
    hash_text(&slice_lines(text, range))
}
