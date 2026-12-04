//! Port of `packages/core/src/glob.ts`.
//!
//! A small glob matcher for repo-relative POSIX paths (`GraphView.excludeFiles`, test-file detection).
//!
//! - a double star matches any run of characters, slashes included; a double star followed by a slash, at the
//!   start of the pattern or after a slash, matches zero or more whole directories, so `<double star>/test/<double star>`
//!   matches `test/a.ts` and `pkg/test/deep/a.ts` but not `contest/a.ts`
//! - `*` matches any run of characters except `/`; `?` matches one character except `/`
//! - everything else is literal (no character classes, no braces, no negation)
//! - a pattern without a `/` also matches the file name at any depth: `*_test.go` matches `a/b/x_test.go`
//! - matching is case-sensitive and covers the whole path
//!
//! TypeScript turns a pattern into a `RegExp` without the `u` flag. That expression has only five kinds of
//! pieces, and it counts in UTF-16 code units: `?` is one unit, so it does not match a character above
//! U+FFFF, and `.` does not match a line terminator. The `regex` crate cannot count that way, so the port
//! matches the pieces itself (`GlobRegExp::test`) and keeps the expression only as text (`source`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::Value;

/// One piece of the regular expression of a glob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    /// `(?:.*/)?`: zero or more whole directories.
    Directories,
    /// `.*`: any run of characters, slashes included (no line terminators: JavaScript's `.`).
    AnyRun,
    /// `[^/]*`: any run of characters inside one path segment.
    SegmentRun,
    /// `[^/]`: one UTF-16 code unit that is not a slash.
    One,
    /// One literal UTF-16 code unit.
    Literal(u16),
}

/// The regular expression of a glob pattern: what `globToRegExp` returns in TypeScript.
#[derive(Debug, PartialEq, Eq)]
pub struct GlobRegExp {
    pieces: Vec<Piece>,
    source: String,
}

const SLASH: u16 = b'/' as u16;

/// What JavaScript's `.` does not match.
fn is_line_terminator(unit: u16) -> bool {
    matches!(unit, 0x0a | 0x0d | 0x2028 | 0x2029)
}

impl GlobRegExp {
    /// The text TypeScript passes to `new RegExp`, e.g. `^(?:.*/)?[^/]*\.test\.[^/]*$`. JavaScript's
    /// `regex.source` is that text with `/` written `\/` and a line break written `\n`.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// `regex.test(path)`: does the whole path match?
    pub fn test(&self, path: &str) -> bool {
        let text: Vec<u16> = path.encode_utf16().collect();
        let width = text.len() + 1;
        // every (piece, position) pair is tried once: the search cannot blow up on a hostile pattern
        let mut seen = vec![false; (self.pieces.len() + 1) * width];
        let mut todo = vec![(0usize, 0usize)];
        while let Some((piece, at)) = todo.pop() {
            if std::mem::replace(&mut seen[piece * width + at], true) {
                continue;
            }
            let Some(kind) = self.pieces.get(piece) else {
                if at == text.len() {
                    return true;
                }
                continue;
            };
            let unit = text.get(at).copied();
            match kind {
                Piece::Literal(wanted) => {
                    if unit == Some(*wanted) {
                        todo.push((piece + 1, at + 1));
                    }
                }
                Piece::One => {
                    if unit.is_some_and(|u| u != SLASH) {
                        todo.push((piece + 1, at + 1));
                    }
                }
                Piece::SegmentRun => {
                    todo.push((piece + 1, at));
                    if unit.is_some_and(|u| u != SLASH) {
                        todo.push((piece, at + 1));
                    }
                }
                Piece::AnyRun => {
                    todo.push((piece + 1, at));
                    if unit.is_some_and(|u| !is_line_terminator(u)) {
                        todo.push((piece, at + 1));
                    }
                }
                Piece::Directories => {
                    todo.push((piece + 1, at));
                    for (offset, u) in text[at..].iter().enumerate() {
                        if is_line_terminator(*u) {
                            break;
                        }
                        if *u == SLASH {
                            todo.push((piece + 1, at + offset + 1));
                        }
                    }
                }
            }
        }
        false
    }
}

static CACHE: LazyLock<Mutex<HashMap<String, Arc<GlobRegExp>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The regular expression of a glob pattern (memoised).
pub fn glob_to_reg_exp(pattern: &str) -> Arc<GlobRegExp> {
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = cache.get(pattern) {
        return Arc::clone(known);
    }
    // `*`, `?` and `/` are one code unit each, so walking characters finds what TypeScript finds by index
    let chars: Vec<char> = pattern.chars().collect();
    let mut pieces = Vec::new();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '*' {
            let mut end = i;
            while chars.get(end) == Some(&'*') {
                end += 1;
            }
            if end - i >= 2 {
                let at_segment_start = i == 0 || chars[i - 1] == '/';
                if at_segment_start && chars.get(end) == Some(&'/') {
                    out.push_str("(?:.*/)?");
                    pieces.push(Piece::Directories);
                    i = end + 1;
                } else {
                    out.push_str(".*");
                    pieces.push(Piece::AnyRun);
                    i = end;
                }
            } else {
                out.push_str("[^/]*");
                pieces.push(Piece::SegmentRun);
                i = end;
            }
        } else if ch == '?' {
            out.push_str("[^/]");
            pieces.push(Piece::One);
            i += 1;
        } else {
            if ".+^${}()|[]\\".contains(ch) {
                out.push('\\');
            }
            out.push(ch);
            let mut units = [0u16; 2];
            pieces.extend(
                ch.encode_utf16(&mut units)
                    .iter()
                    .map(|u| Piece::Literal(*u)),
            );
            i += 1;
        }
    }
    let regex = Arc::new(GlobRegExp {
        pieces,
        source: format!("^{out}$"),
    });
    if cache.len() > 500 {
        cache.clear();
    }
    cache.insert(pattern.to_string(), Arc::clone(&regex));
    regex
}

/// Does `path` (repo-relative, POSIX) match the glob `pattern`?
pub fn matches_glob(path: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    let regex = glob_to_reg_exp(pattern);
    if regex.test(path) {
        return true;
    }
    if !pattern.contains('/') {
        return regex.test(path.rsplit('/').next().unwrap_or(path));
    }
    false
}

/// Does `path` match at least one of the patterns?
pub fn matches_any_glob<S: AsRef<str>>(path: &str, patterns: &[S]) -> bool {
    patterns
        .iter()
        .any(|pattern| matches_glob(path, pattern.as_ref()))
}

/// The predicate `globMatcher` returns in TypeScript: does a path match one of its patterns?
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobMatcher {
    usable: Vec<String>,
}

impl GlobMatcher {
    /// A matcher for the patterns that are not empty; `None` when there is none.
    pub fn new<S: Into<String>>(patterns: impl IntoIterator<Item = S>) -> Option<GlobMatcher> {
        let usable: Vec<String> = patterns
            .into_iter()
            .map(Into::into)
            .filter(|pattern| !pattern.is_empty())
            .collect();
        if usable.is_empty() {
            None
        } else {
            Some(GlobMatcher { usable })
        }
    }

    pub fn matches(&self, path: &str) -> bool {
        matches_any_glob(path, &self.usable)
    }
}

/// A predicate for a list of patterns (`None` when the list is empty or has no usable pattern).
///
/// Takes the raw field of a view (`excludeFiles`), as TypeScript does: anything that is not an array counts
/// as no list, and entries that are not strings are skipped. For a typed list use [`GlobMatcher::new`].
pub fn glob_matcher(patterns: Option<&Value>) -> Option<GlobMatcher> {
    GlobMatcher::new(crate::util::arr(patterns).iter().filter_map(Value::as_str))
}
