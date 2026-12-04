//! Port of `packages/indexer/src/syntax-errors.ts`.
//!
//! Where a parsed file has syntax errors, and how seriously to take them.
//!
//! tree-sitter recovers from what it cannot parse: the offending tokens become an `ERROR` node (or a zero-width
//! MISSING token is inserted) and the rest of the file is parsed normally. Such a file is indexed anyway, but
//! the symbols right around the error may be missing or cut short, which is what the warning says, with the
//! lines to look at.
//!
//! Not every error is the file's fault or costs anything: the TypeScript grammar does not understand a valid
//! labelled tuple element whose label is a type keyword (`[symbol: string]`), and the recovery stays inside the
//! tuple. A pack can tell such errors (`LanguagePack::error_in_type_position`); a file whose errors are all of that
//! kind is not reported.

use xpl_core::FilePath;

use crate::languages::types::LanguagePack;
use crate::syntax::Node;

/// Most error nodes looked at per file (a file that is mostly garbage need not be walked to the end).
const MAX_ERRORS_PER_FILE: usize = 64;

/// Files named in the warning, and lines named per file.
const WARNING_FILES: usize = 5;
const WARNING_LINES: usize = 3;

/// One syntax error: the 1-based line it starts on, and whether the pack says it is harmless (see above).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyntaxErrorSpot {
    pub line: i64,
    /// Inside a type expression, where the parser's recovery cannot have cost a symbol.
    pub in_type: bool,
}

/// The `ERROR` and MISSING nodes of a tree, in source order (at most `MAX_ERRORS_PER_FILE`). Only the paths
/// that lead to an error are walked (`has_error` is precomputed), so a clean tree costs one property read.
pub fn find_syntax_errors(root: Node<'_>, pack: Option<&dyn LanguagePack>) -> Vec<SyntaxErrorSpot> {
    let mut out = Vec::new();
    if !root.has_error() {
        return out;
    }
    let mut stack = vec![root];
    while out.len() < MAX_ERRORS_PER_FILE {
        let Some(node) = stack.pop() else { break };
        if node.is_error() || node.is_missing() {
            out.push(SyntaxErrorSpot {
                line: node.start_position().row as i64 + 1,
                in_type: pack.is_some_and(|pack| pack.error_in_type_position(node)),
            });
            continue; // what an error node holds is what the parser could not place
        }
        for child in node.children().into_iter().rev() {
            if child.has_error() {
                stack.push(child);
            }
        }
    }
    out
}

/// A file whose syntax errors matter: the lines they start on, sorted and distinct.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SyntaxErrorFile {
    pub file: FilePath,
    pub lines: Vec<i64>,
}

/// The file's entry for the warning, or `None` when it has no error that matters.
pub fn significant_syntax_errors(file: &str, spots: &[SyntaxErrorSpot]) -> Option<SyntaxErrorFile> {
    let mut lines: Vec<i64> = spots
        .iter()
        .filter(|s| !s.in_type)
        .map(|s| s.line)
        .collect();
    lines.sort();
    lines.dedup();
    if lines.is_empty() {
        return None;
    }
    Some(SyntaxErrorFile {
        file: file.to_string(),
        lines,
    })
}

/// The one warning `build_index` gives for all files with syntax errors (all on one line, files first-come):
/// `2 file(s) have syntax errors; symbols near these lines may be incomplete: a.ts:12,40, b.py:7`.
pub fn syntax_error_warning(files: &[SyntaxErrorFile]) -> String {
    let shown: Vec<String> = files
        .iter()
        .take(WARNING_FILES)
        .map(|SyntaxErrorFile { file, lines }| {
            let first: Vec<String> = lines
                .iter()
                .take(WARNING_LINES)
                .map(i64::to_string)
                .collect();
            let more = if lines.len() > WARNING_LINES {
                ",…"
            } else {
                ""
            };
            format!("{file}:{}{more}", first.join(","))
        })
        .collect();
    let more = if files.len() > WARNING_FILES {
        format!(", and {} more", files.len() - WARNING_FILES)
    } else {
        String::new()
    };
    format!(
        "{} file(s) have syntax errors; symbols near these lines may be incomplete: {}{more}",
        files.len(),
        shown.join(", ")
    )
}
