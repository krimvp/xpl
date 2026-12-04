//! What the ported `python-*.test.ts` files share: the small helpers each of those TypeScript files defines
//! for itself (`src`, `covered`, `show`, `sitesOf`, `symbolsOf`). Use it with `mod python_support;`.

// each test file is its own crate and uses a part of this
#![allow(dead_code)]

use serde_json::Value;
use xpl_indexer::languages::types::{FileFacts, SiteDraft, SiteKind, Span};

use crate::common::{extract, symbol_lines, symbols_of};

/// `lines.join("\n") + "\n"`.
pub fn src<S: AsRef<str>>(lines: &[S]) -> String {
    let mut text = String::new();
    for line in lines {
        text.push_str(line.as_ref());
        text.push('\n');
    }
    text
}

/// `Array.from({ length }, (_, i) => line(i))`.
pub fn numbered(length: usize, line: impl Fn(usize) -> String) -> Vec<String> {
    (0..length).map(line).collect()
}

/// `[first, ...middle, ...last]` as lines.
pub fn lines_of(first: &[&str], middle: &[String], last: &[&str]) -> Vec<String> {
    first
        .iter()
        .map(|line| line.to_string())
        .chain(middle.iter().cloned())
        .chain(last.iter().map(|line| line.to_string()))
        .collect()
}

/// A value as the JSON TypeScript's `toEqual` compares.
pub fn json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("facts are JSON")
}

/// `expect(actual).toMatchObject(expected)`: every key of `expected` is in `actual` with a matching value.
pub fn matches(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(have), Value::Object(want)) => want
            .iter()
            .all(|(key, value)| have.get(key).is_some_and(|found| matches(found, value))),
        _ => actual == expected,
    }
}

/// The source text a span covers (1-based inclusive lines and columns, in UTF-16 code units); newlines are
/// shown as ⏎.
pub fn covered(source: &str, s: &Span) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    for line in s.start_line..=s.end_line {
        let text: Vec<u16> = lines
            .get((line - 1) as usize)
            .copied()
            .unwrap_or("")
            .encode_utf16()
            .collect();
        let from = if line == s.start_line {
            (s.start_col - 1) as usize
        } else {
            0
        };
        let to = if line == s.end_line {
            s.end_col as usize
        } else {
            text.len()
        };
        let from = from.min(text.len());
        let to = to.clamp(from, text.len());
        out.push(String::from_utf16_lossy(&text[from..to]));
    }
    out.join("⏎")
}

/// `[...s.qualifier, s.name]`.
pub fn chain(s: &SiteDraft) -> Vec<String> {
    let mut parts = s.qualifier.clone();
    parts.push(s.name.clone());
    parts
}

/// `kind qualifier.name «covered text»`
pub fn show(source: &str, s: &SiteDraft) -> String {
    format!(
        "{} {} «{}»",
        s.kind,
        chain(s).join("."),
        covered(source, &s.site)
    )
}

/// The sites of `source` of these kinds (all kinds when empty), each as `show` writes it.
pub fn sites_of(source: &str, kinds: &[SiteKind]) -> Vec<String> {
    sites_of_file(source, kinds, "a.py")
}

pub fn sites_of_file(source: &str, kinds: &[SiteKind], path: &str) -> Vec<String> {
    let facts = extract(path, source);
    facts
        .sites
        .iter()
        .filter(|s| kinds.is_empty() || kinds.contains(&s.kind))
        .map(|s| show(source, s))
        .collect()
}

/// The sites of `facts` of one kind.
pub fn of_kind(facts: &FileFacts, kind: SiteKind) -> Vec<&SiteDraft> {
    facts.sites.iter().filter(|s| s.kind == kind).collect()
}

/// The symbols the index holds for `source` as the file `file`, as `kind path startLine-endLine`: what
/// TypeScript's `symbolLines(index, file)` gives after `indexFiles({ [file]: source })`. The symbols of a file
/// come from its own facts alone, so this needs no `build_index`.
pub fn symbols_of_file(source: &str, file: &str) -> Vec<String> {
    let facts = extract(file, source);
    symbol_lines(&symbols_of(file, source, &facts))
}

pub fn symbols_of_source(source: &str) -> Vec<String> {
    symbols_of_file(source, "a.py")
}
