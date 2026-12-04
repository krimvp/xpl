//! Port of `packages/indexer/src/languages/go/build.ts`.
//!
//! Is a Go file left out of a default build? A package often has several files that declare the same names, one
//! per build: `labels_stringlabels.go` / `labels_dedupelabels.go` behind `//go:build` tags, `mmap_unix.go` /
//! `mmap_js.go` by file name. The resolver takes the first file of a package that has a name, so it tries the
//! files of a default build first: linux/amd64 with cgo, the gc compiler, any `go1.N`, and no custom tags.
//!
//! Only the `//go:build` line is read (the old `// +build` lines go with one since Go 1.17), and only before the
//! `package` clause.

use xpl_core::util::js_trim;

const GOOS: [&str; 18] = [
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
];
const GOARCH: [&str; 14] = [
    "386", "amd64", "arm", "arm64", "loong64", "mips", "mips64", "mips64le", "mipsle", "ppc64",
    "ppc64le", "riscv64", "s390x", "wasm",
];
const DEFAULT_TAGS: [&str; 5] = ["linux", "amd64", "unix", "gc", "cgo"];

/// The file is built only for another system or architecture, or only with tags a default build does not set.
pub fn off_by_default(path: &str, text: Option<&str>) -> bool {
    if !file_name_matches(path) {
        return true;
    }
    match text.and_then(build_line) {
        Some(expr) => !evaluate(expr),
        None => false,
    }
}

/// `name_GOOS_GOARCH.go`, `name_GOOS.go`, `name_GOARCH.go` (`_test` stripped first).
fn file_name_matches(path: &str) -> bool {
    let base = &path[path.rfind('/').map_or(0, |i| i + 1)..];
    let base = base.strip_suffix(".go").unwrap_or(base);
    let base = base.strip_suffix("_test").unwrap_or(base);
    let parts: Vec<&str> = base.split('_').collect();
    if parts.len() < 2 {
        return true;
    }
    let last = parts[parts.len() - 1];
    let before = (parts.len() >= 3).then(|| parts[parts.len() - 2]);
    if GOARCH.contains(&last) {
        if last != "amd64" {
            return false;
        }
        return match before {
            None => true,
            Some(before) => !GOOS.contains(&before) || before == "linux",
        };
    }
    if GOOS.contains(&last) {
        return last == "linux";
    }
    true
}

fn build_line(text: &str) -> Option<&str> {
    // `split("\n", 200)`: the first 200 lines, the rest is not looked at.
    for raw in text.split('\n').take(200) {
        let line = js_trim(raw);
        if let Some(expr) = line.strip_prefix("//go:build ") {
            return Some(expr);
        }
        if line.starts_with("package ") {
            return None;
        }
    }
    None
}

/// `[\w.]`, with JavaScript's ASCII `\w`.
fn is_tag_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.'
}

/// `expr.match(/\(|\)|!|&&|\|\||[\w.]+/g)`: what does not match is skipped.
fn tokens(expr: &str) -> Vec<&str> {
    let bytes = expr.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let len = if matches!(rest[0], b'(' | b')' | b'!') {
            1
        } else if rest.starts_with(b"&&") || rest.starts_with(b"||") {
            2
        } else {
            rest.iter().take_while(|byte| is_tag_byte(**byte)).count()
        };
        if len == 0 {
            // not a token: one byte on (a byte of a longer character is never a token either)
            i += 1;
            continue;
        }
        out.push(&expr[i..i + len]);
        i += len;
    }
    out
}

/// `/^go1\.\d+$/`
fn is_go_version(tag: &str) -> bool {
    tag.strip_prefix("go1.")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Rust only. How many calls deep the parser below goes before it gives up, as TypeScript does when its stack
/// overflows on thousands of `!` or `(` (the `catch` then answers `true`). PORTING.md, Decisions 7.
const MAX_EVALUATE_DEPTH: usize = 9000;

struct Evaluator<'a> {
    tokens: Vec<&'a str>,
    at: usize,
}

/// What TypeScript throws: `unbalanced`, `unexpected token`, or a stack overflow. All are caught alike.
struct Unparsable;

impl<'a> Evaluator<'a> {
    fn tag(t: &str) -> bool {
        DEFAULT_TAGS.contains(&t) || is_go_version(t)
    }

    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.at).copied()
    }

    fn or(&mut self, depth: usize) -> Result<bool, Unparsable> {
        let mut v = self.and(depth + 1)?;
        while self.peek() == Some("||") {
            self.at += 1;
            v = self.and(depth + 1)? || v;
        }
        Ok(v)
    }

    fn and(&mut self, depth: usize) -> Result<bool, Unparsable> {
        let mut v = self.not(depth + 1)?;
        while self.peek() == Some("&&") {
            self.at += 1;
            v = self.not(depth + 1)? && v;
        }
        Ok(v)
    }

    fn not(&mut self, depth: usize) -> Result<bool, Unparsable> {
        if depth > MAX_EVALUATE_DEPTH {
            return Err(Unparsable);
        }
        let t = self.peek();
        self.at += 1;
        match t {
            Some("!") => Ok(!self.not(depth + 1)?),
            Some("(") => {
                let v = self.or(depth + 1)?;
                let close = self.peek();
                self.at += 1;
                if close != Some(")") {
                    return Err(Unparsable); // unbalanced
                }
                Ok(v)
            }
            Some(t) if t.bytes().all(is_tag_byte) => Ok(Self::tag(t)),
            _ => Err(Unparsable), // unexpected token
        }
    }
}

/// A `//go:build` expression: `!`, `&&`, `||`, parentheses and tags. Unparsable: true (do not demote the file).
fn evaluate(expr: &str) -> bool {
    let mut evaluator = Evaluator {
        tokens: tokens(expr),
        at: 0,
    };
    match evaluator.or(0) {
        Ok(v) => {
            if evaluator.at == evaluator.tokens.len() {
                v
            } else {
                true
            }
        }
        Err(Unparsable) => true,
    }
}
