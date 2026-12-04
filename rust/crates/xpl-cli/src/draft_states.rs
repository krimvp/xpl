//! Port of `packages/cli/src/draft-states.ts`.
//!
//! `xpl draft states`: the states of one status type and where the code moves between them. The entry enumerates
//! states: a TypeScript `enum` or union of string literals, a Python `Enum` class, or a Go type with a `const` block
//! of its values (in the same file). Its states are its members, read from the declaration text (and the index's
//! member symbols, where it has them).
//!
//! Each place that uses a state is a set (an assignment, a `return`, an object key, a ternary branch), a test (a
//! comparison, `is`, `case`) or neither. The places are found on the lines of the index's references to the type and
//! its members (an enum member as `Status.Done`, a Go constant by name), or, for a union of string literals, as a
//! quoted literal next to a field or parameter declared with the type (`this.phase = "live"`), a `case` of a switch
//! on such a field, or a `return` in a function declared to return the type. Comments and other strings never count:
//! the text is matched with them blanked out.
//!
//! A transition A -> B is drafted only where one function tests A and then sets B under that test: the set is on the
//! test's line, or indented under it, with no `else` between; or the test is a negated guard (`!==`, `is not`) whose
//! branch leaves (`throw`, `return`, `raise`), and the set follows in the guard's block (inside an `if`/`else` there
//! too). Both sites are anchored. A state that is tested but has no move out gets a note: the draft missed it or the
//! state is a dead end.
//!
//! One flow view (`view:<type>-states`): a stage per state (anchored at its declaration and its first sets and
//! tests), a stage per transition (anchored at the test and the set), linked by `next`. A tour: the big picture,
//! then each state. The notes name the states never set or never tested and the uses that are neither.
//!
//! Rust only. Columns are UTF-16 units, as in TypeScript: the blanked lines keep the length of the line in UTF-16
//! units (a character inside a string becomes one space per unit), so a match in one is at the same column in the
//! other. JavaScript's `\w`, `\s` and `\b` are written out as ASCII classes and the white-space class of
//! JavaScript; the patterns with a look-around or a back-reference use `fancy-regex`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Value};
use xpl_core::collate::locale_compare;
use xpl_core::util::{
    byte_to_utf16, is_js_whitespace, js_trim, js_trim_end, js_trim_start, utf16_len, utf16_slice,
};
use xpl_core::{AnchorInput, AnchorRole, Error, IndexedSymbol, Reference, Resolution, SymbolKind};

use crate::draft::{
    anchor_value, name_list, note, signature, stored_node_ids, symbol_lines, tick, todo, tour_step,
    Draft, DraftInput, DraftKind, FreeIds, DRAFT_LIMITS,
};
use crate::draft_class::{is_reserved, kebab};
use crate::format::{plural, with_article};

/// `STATES_LIMITS`.
pub struct StatesLimits {
    /// States on the flow.
    pub states: usize,
    /// Transitions on the flow.
    pub transitions: usize,
    /// Anchors of a state's stage: its declaration, then the first sets and tests.
    pub anchors: usize,
    /// States with a tour step of their own (after the big picture; a tour of at most 12 steps).
    pub tour_states: usize,
    /// Names in a hint.
    pub hints: usize,
    /// Two code ranges of a tour step further apart than this in one file are one too many (lint `far-ranges`).
    pub far_lines: i64,
}

pub const STATES_LIMITS: StatesLimits = StatesLimits {
    states: 16,
    transitions: 16,
    anchors: 4,
    tour_states: 11,
    hints: 4,
    far_lines: 40,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Ts,
    Py,
    Go,
}

#[derive(Clone)]
struct State<'m> {
    name: String,
    /// The line it is declared on.
    line: i64,
    /// Its own symbol, where the index has one (a Python member, a Go constant).
    member: Option<&'m IndexedSymbol>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UseKind {
    Set,
    Test,
    Other,
}

#[derive(Clone, Copy)]
struct How {
    kind: UseKind,
    /// A test that is true when the state is not this one (`!==`, `!=`, `is not`).
    negated: bool,
}

#[derive(Clone)]
struct Use<'m> {
    state: usize,
    kind: UseKind,
    negated: bool,
    sym: &'m IndexedSymbol,
    file: String,
    line: i64,
    /// UTF-16 units.
    start: usize,
    end: usize,
}

struct Transition<'m> {
    from: usize,
    to: usize,
    sym: &'m IndexedSymbol,
    test: Use<'m>,
    set: Use<'m>,
}

const ENTRY_KINDS: &str = "the entry must be a TypeScript enum or union of string literals, a Python Enum class, or a Go type with a const block of its values";

/// JavaScript's `\s`, inside a class.
const WS: &str = "\t\n\u{0B}\u{0C}\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}";

/// A pattern with `{s}` (JavaScript's `\s`) and `{w}` (its `\w`, ASCII) in it, for the `regex` crate.
fn re(pattern: &str) -> Regex {
    Regex::new(&expand(pattern)).expect("a valid pattern")
}

/// The same for `fancy-regex` (a look-around or a back-reference).
fn fancy(pattern: &str) -> fancy_regex::Regex {
    fancy_regex::Regex::new(&expand(pattern)).expect("a valid pattern")
}

fn expand(pattern: &str) -> String {
    pattern
        .replace("{s}", &format!("[{WS}]"))
        .replace("{w}", "[A-Za-z0-9_]")
}

/// `re.test(text)`; a pattern that gives up (the backtrack limit) does not match.
fn test(re: &fancy_regex::Regex, text: &str) -> bool {
    re.is_match(text).unwrap_or(false)
}

/// How to find an entry `draft states` takes: a Python `Enum` is a class in the index, so `outline` lists none.
pub fn states_hint(lang: Option<&str>) -> &'static str {
    if lang == Some("py") || lang == Some("python") {
        "`xpl search \"(Enum)\"` finds the Enum classes."
    } else {
        "`xpl outline --kind enum,type` lists candidates."
    }
}

fn sym_id(sym: &IndexedSymbol) -> String {
    format!("sym:{}#{}", sym.file, sym.path)
}

fn short_name(sym: &IndexedSymbol) -> &str {
    sym.path.rsplit('.').next().unwrap_or(&sym.path)
}

/// `text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")`: the regex crates take every escape this writes.
fn esc(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ".*+?^${}()|[]\\".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// `line.length - line.trimStart().length`.
fn indent(line: &str) -> usize {
    utf16_len(line) - utf16_len(js_trim_start(line))
}

fn by_place(a: &Use, b: &Use) -> std::cmp::Ordering {
    locale_compare(&a.file, &b.file)
        .then(a.line.cmp(&b.line))
        .then(a.start.cmp(&b.start))
}

/// `line.slice(start, end)` in UTF-16 units (`""` when `start >= end`).
fn slice(line: &str, start: usize, end: usize) -> &str {
    utf16_slice(line, start, end)
}

/// `line.slice(start)`.
fn slice_from(line: &str, start: usize) -> &str {
    utf16_slice(line, start, usize::MAX)
}

struct Blanked {
    code: Vec<String>,
    plain: Vec<String>,
}

/// `lines[n - 1] ?? ""`.
fn at(lines: &[String], n: i64) -> &str {
    if n < 1 {
        return "";
    }
    lines.get((n - 1) as usize).map_or("", String::as_str)
}

/// The lines of a file with comments blanked (`plain`), and with the contents of strings blanked too (`code`, quotes
/// kept). Columns stay where they were. Block comments, Python triple quotes and backtick strings span lines.
fn blanked<'a>(lines: impl Iterator<Item = &'a str>, lang: Option<Lang>) -> Blanked {
    let py = lang == Some(Lang::Py);
    let mut code: Vec<String> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    // "*/" or the quote of a string that spans lines
    let mut open: Option<Vec<u16>> = None;
    const SPACE: u16 = b' ' as u16;
    let unit = |s: &str| -> Vec<u16> { s.encode_utf16().collect() };
    let star_slash = unit("*/");
    for text in lines {
        let line: Vec<u16> = text.encode_utf16().collect();
        let starts_with = |i: usize, what: &[u16]| {
            line.len() >= i + what.len() && line[i..i + what.len()] == *what
        };
        let mut c: Vec<u16> = Vec::new();
        let mut p: Vec<u16> = Vec::new();
        let mut i = 0;
        while i < line.len() {
            let ch = line[i];
            if open.as_deref() == Some(&star_slash[..]) {
                let end = if starts_with(i, &star_slash) { 2 } else { 1 };
                if end == 2 {
                    open = None;
                }
                c.extend(std::iter::repeat_n(SPACE, end));
                p.extend(std::iter::repeat_n(SPACE, end));
                i += end;
            } else if let Some(quote) = open.clone() {
                if ch == b'\\' as u16 {
                    let two = &line[i..(i + 2).min(line.len())];
                    c.extend(std::iter::repeat_n(SPACE, two.len()));
                    p.extend_from_slice(two);
                    i += two.len();
                } else if starts_with(i, &quote) {
                    c.extend_from_slice(&quote);
                    p.extend_from_slice(&quote);
                    i += quote.len();
                    open = None;
                } else {
                    c.push(SPACE);
                    p.push(ch);
                    i += 1;
                }
            } else if if py {
                ch == b'#' as u16
            } else {
                starts_with(i, &unit("//"))
            } {
                c.extend(std::iter::repeat_n(SPACE, line.len() - i));
                p.extend(std::iter::repeat_n(SPACE, line.len() - i));
                break;
            } else if !py && starts_with(i, &unit("/*")) {
                open = Some(star_slash.clone());
                c.extend([SPACE, SPACE]);
                p.extend([SPACE, SPACE]);
                i += 2;
            } else if py && (starts_with(i, &unit("\"\"\"")) || starts_with(i, &unit("'''"))) {
                let quote = line[i..i + 3].to_vec();
                c.extend_from_slice(&quote);
                p.extend_from_slice(&quote);
                open = Some(quote);
                i += 3;
            } else if ch == b'`' as u16 && !py {
                open = Some(vec![ch]);
                c.push(ch);
                p.push(ch);
                i += 1;
            } else if ch == b'"' as u16 || ch == b'\'' as u16 {
                let mut j = i + 1;
                while j < line.len() && line[j] != ch {
                    j += if line[j] == b'\\' as u16 { 2 } else { 1 };
                }
                let closed = j < line.len();
                let end = j.min(line.len());
                c.push(ch);
                c.extend(std::iter::repeat_n(
                    SPACE,
                    (end as i64 - i as i64 - 1).max(0) as usize,
                ));
                if closed {
                    c.push(ch);
                }
                p.extend_from_slice(&line[i..(j + 1).min(line.len())]);
                i = j + 1;
            } else {
                c.push(ch);
                p.push(ch);
                i += 1;
            }
        }
        code.push(String::from_utf16_lossy(&c));
        plain.push(String::from_utf16_lossy(&p));
    }
    Blanked { code, plain }
}

fn lang_of(language: Option<&str>) -> Option<Lang> {
    match language {
        Some("typescript" | "tsx") => Some(Lang::Ts),
        Some("python") => Some(Lang::Py),
        Some("go") => Some(Lang::Go),
        _ => None,
    }
}

/// The members of a TypeScript enum: the name that starts each comma-separated item of its body.
fn enum_members<'m>(code: &[String], entry: &IndexedSymbol) -> Vec<State<'m>> {
    let mut states: Vec<State> = Vec::new();
    let mut depth = 0i64;
    let mut expect = false;
    let is_start = |u: u16| {
        u < 128 && ((u as u8).is_ascii_alphabetic() || u == b'_' as u16 || u == b'$' as u16)
    };
    let is_name = |u: u16| {
        u < 128 && ((u as u8).is_ascii_alphanumeric() || u == b'_' as u16 || u == b'$' as u16)
    };
    let mut n = entry.range.start_line;
    while n <= entry.range.end_line {
        let line: Vec<u16> = at(code, n).encode_utf16().collect();
        let mut i = 0;
        while i < line.len() {
            let ch = line[i];
            let c = char::from_u32(ch as u32);
            if depth == 1 && expect && is_start(ch) {
                let mut j = i;
                while j < line.len() && is_name(line[j]) {
                    j += 1;
                }
                let name = String::from_utf16_lossy(&line[i..j]);
                states.push(State {
                    name: name.clone(),
                    line: n,
                    member: None,
                });
                expect = false;
                i += j - i - 1;
            } else if matches!(c, Some('(' | '{' | '[')) {
                depth += 1;
                if depth == 1 && c == Some('{') {
                    expect = true;
                }
            } else if matches!(c, Some(')' | '}' | ']')) {
                depth -= 1;
                if depth == 0 {
                    return states;
                }
            } else if c == Some(',') && depth == 1 {
                expect = true;
            } else if !c.is_some_and(is_js_whitespace) {
                expect = false;
            }
            i += 1;
        }
        n += 1;
    }
    states
}

/// The literals of `type T = "a" | "b"`, or None when an alternative is not a string literal.
fn union_literals<'m>(plain: &[String], entry: &IndexedSymbol) -> Option<Vec<State<'m>>> {
    static TYPE: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?-u:\b)type{s}+[A-Za-z0-9_$]+{s}*={s}*((?s:.)*?){s}*;?{s}*$"));
    let start = (entry.range.start_line - 1).max(0) as usize;
    let end = (entry.range.end_line.max(0) as usize).min(plain.len());
    let lines: &[String] = if start < end { &plain[start..end] } else { &[] };
    let joined = lines.join("\n");
    let rhs = TYPE.captures(&joined)?.get(1)?.as_str().to_string();
    let mut states: Vec<State> = Vec::new();
    for part in rhs.split('|').map(js_trim) {
        if part.is_empty() {
            continue;
        }
        // `/^(["'])([^"'\\]*)\1$/`
        let quote = part.chars().next()?;
        let inner = if (quote == '"' || quote == '\'') && part.len() >= 2 && part.ends_with(quote) {
            &part[1..part.len() - 1]
        } else {
            return None;
        };
        if inner.contains(['"', '\'', '\\']) {
            return None;
        }
        let found = lines.iter().position(|line| line.contains(part));
        if !states.iter().any(|s| s.name == inner) {
            states.push(State {
                name: inner.to_string(),
                line: entry.range.start_line + found.unwrap_or(0) as i64,
                member: None,
            });
        }
    }
    Some(states)
}

/// The constants of a Go type: in a `const` block, `Name Type = ...` and the bare names that repeat it; `const Name Type = ...`.
fn go_constants(code: &[String], type_name: &str) -> Vec<(String, i64)> {
    static SINGLE: LazyLock<Regex> =
        LazyLock::new(|| re(r"^{s}*const{s}+([A-Za-z_]{w}*){s}+([A-Za-z_]{w}*){s}*="));
    static BLOCK: LazyLock<Regex> = LazyLock::new(|| re(r"^{s}*const{s}*\({s}*$"));
    static CLOSE: LazyLock<Regex> = LazyLock::new(|| re(r"^{s}*\)"));
    static ITEM: LazyLock<Regex> =
        LazyLock::new(|| re(r"^{s}*([A-Za-z_]{w}*){s}*([^\n\r\u{2028}\u{2029}]*)$"));
    static TYPED: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z_]{w}*){s}*(=|$)"));
    let mut out: Vec<(String, i64)> = Vec::new();
    let mut in_block = false;
    let mut ours = false;
    for (i, line) in code.iter().enumerate() {
        let n = i as i64 + 1;
        if !in_block {
            if let Some(single) = SINGLE.captures(line) {
                if &single[2] == type_name {
                    out.push((single[1].to_string(), n));
                }
            }
            if BLOCK.is_match(line) {
                in_block = true;
                ours = false;
            }
            continue;
        }
        if CLOSE.is_match(line) {
            in_block = false;
            continue;
        }
        let Some(m) = ITEM.captures(line) else {
            continue;
        };
        let rest = js_trim(m.get(2).map_or("", |g| g.as_str()));
        if rest.is_empty() {
            if ours {
                out.push((m[1].to_string(), n));
            }
            continue;
        }
        ours = TYPED.captures(rest).is_some_and(|t| &t[1] == type_name);
        if ours {
            out.push((m[1].to_string(), n));
        }
    }
    out
}

/// How a use of a state reads: a test (after or before a comparison, after `is` or `case`), a set (after a single
/// `=`, `return`, an object key, a ternary branch of an assignment or a return), or neither.
fn classify(line: &str, start: usize, end: usize) -> How {
    static CMP_BEFORE: LazyLock<Regex> = LazyLock::new(|| re(r"(===|!==|==|!=)$"));
    static CMP_AFTER: LazyLock<Regex> = LazyLock::new(|| re(r"^(===|!==|==|!=)"));
    static IS: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u:\b)is({s}+not)?$"));
    static CASE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u:\b)case(?-u:\b)[^:]*$"));
    static ASSIGN: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|[^=!<>])=$"));
    static RETURN: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u:\b)return$"));
    static KEY: LazyLock<Regex> = LazyLock::new(|| re(r#"[A-Za-z0-9_$\])"']{s}*:$"#));
    static BRANCH: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
        fancy(
            r"(?:(?:^|[^=!<>])=(?!=)|(?<![A-Za-z0-9_])return(?![A-Za-z0-9_]))[^=;]*(?:\?|(?<![A-Za-z0-9_])else)$",
        )
    });
    let before = js_trim_end(slice(line, 0, start));
    let after = js_trim_start(slice_from(line, end));
    if let Some(cmp) = CMP_BEFORE
        .captures(before)
        .or_else(|| CMP_AFTER.captures(after))
    {
        return How {
            kind: UseKind::Test,
            negated: cmp[1].starts_with('!'),
        };
    }
    if let Some(is) = IS.captures(before) {
        return How {
            kind: UseKind::Test,
            negated: is.get(1).is_some(),
        };
    }
    if CASE.is_match(before) {
        return How {
            kind: UseKind::Test,
            negated: false,
        };
    }
    let set = ASSIGN.is_match(before)
        || RETURN.is_match(before)
        || KEY.is_match(before)
        || test(&BRANCH, before);
    How {
        kind: if set { UseKind::Set } else { UseKind::Other },
        negated: false,
    }
}

/// Does the set `s` run under the test `t` (same function, `t` first)? See the module header.
fn under(code: &[String], t: &Use, s: &Use) -> bool {
    static EXIT: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?-u:\b)(?:throw|return|raise|panic|continue|break)(?-u:\b)"));
    static ELSE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u:\b)(?:else|elif)(?-u:\b)"));
    static BRACE: LazyLock<Regex> = LazyLock::new(|| re(r"^{s}*\}{s}*$"));
    let blank = |n: i64| js_trim(at(code, n)).is_empty();
    if t.line == s.line {
        let between = slice(at(code, t.line), t.end, s.start);
        return if t.negated {
            EXIT.is_match(between)
        } else {
            !ELSE.is_match(between)
        };
    }
    let base = indent(at(code, t.line));
    if !t.negated {
        if indent(at(code, s.line)) <= base {
            return false;
        }
        for n in t.line + 1..s.line {
            if !blank(n) && indent(at(code, n)) <= base {
                return false;
            }
        }
        return true;
    }
    // a guard: its branch (the rest of its line, or the lines indented under it) leaves; the set follows at its level
    let mut guard = slice_from(at(code, t.line), t.end).to_string();
    let mut n = t.line + 1;
    while n < s.line && (blank(n) || indent(at(code, n)) > base) {
        guard.push('\n');
        guard.push_str(at(code, n));
        n += 1;
    }
    if n < s.line && BRACE.is_match(at(code, n)) {
        n += 1;
    }
    // the guard fixed the state for the rest of its block: a set there counts, inside an if/elif/else too
    if !EXIT.is_match(&guard) || indent(at(code, s.line)) < base {
        return false;
    }
    while n < s.line {
        if !blank(n) && indent(at(code, n)) < base {
            return false;
        }
        n += 1;
    }
    true
}

/// Every match of `re` in `line`: (start, end, the captures as text), positions in UTF-16 units.
fn matches_of(re: &fancy_regex::Regex, line: &str) -> Vec<(usize, usize, Vec<Option<String>>)> {
    let mut out = Vec::new();
    for caps in re.captures_iter(line) {
        let Ok(caps) = caps else { break };
        let Some(whole) = caps.get(0) else { continue };
        let groups = (0..caps.len())
            .map(|i| caps.get(i).map(|g| g.as_str().to_string()))
            .collect();
        out.push((
            byte_to_utf16(line, whole.start()),
            byte_to_utf16(line, whole.end()),
            groups,
        ));
    }
    out
}

pub fn draft_states(input: &DraftInput, entry: &IndexedSymbol) -> Result<Draft, Error> {
    static PY_CLASS: LazyLock<Regex> = LazyLock::new(|| re(r"^{s}*class{s}+{w}+{s}*\(([^)]*)\)"));
    static ENUM_BASE: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?-u:\b)(?:Enum|IntEnum|StrEnum|Flag|IntFlag)(?-u:\b)"));
    let model = input.model;
    let texts = input.texts;
    let lang = lang_of(model.file(&entry.file).map(|f| f.language.as_str()));
    let cache: RefCell<HashMap<String, Rc<Blanked>>> = RefCell::new(HashMap::new());
    let text = |file: &str| -> Rc<Blanked> {
        if let Some(t) = cache.borrow().get(file) {
            return t.clone();
        }
        let lines = texts.lines(file);
        let t = Rc::new(match lines.as_deref() {
            Some(source) => blanked(source.lines(), lang),
            None => blanked(std::iter::empty(), lang),
        });
        cache.borrow_mut().insert(file.to_string(), t.clone());
        t
    };
    let name = short_name(entry);

    // ── The states, and how a use of one is written.
    #[derive(PartialEq, Eq)]
    enum Match {
        Qualified,
        Bare,
        Literal,
    }
    let mut states: Option<Vec<State>> = None;
    let mut matching = Match::Qualified;
    if lang == Some(Lang::Ts) && entry.kind == SymbolKind::Enum {
        states = Some(enum_members(&text(&entry.file).code, entry));
    } else if lang == Some(Lang::Ts) && entry.kind == SymbolKind::Type {
        states = union_literals(&text(&entry.file).plain, entry);
        matching = Match::Literal;
    } else if lang == Some(Lang::Py) && entry.kind == SymbolKind::Class {
        let blanked = text(&entry.file);
        let start = (entry.range.start_line - 1).max(0) as usize;
        let end = (entry.range.end_line.max(0) as usize).min(blanked.code.len());
        let first: &[String] = if start < end {
            &blanked.code[start..end]
        } else {
            &[]
        };
        let bases = first
            .iter()
            .filter_map(|l| PY_CLASS.captures(l).map(|c| c[1].to_string()))
            .find(|b| !b.is_empty());
        if bases.is_some_and(|b| ENUM_BASE.is_match(&b)) {
            states = Some(
                model
                    .child_symbols(&entry.id)
                    .iter()
                    .filter(|c| c.kind == SymbolKind::Variable && !short_name(c).starts_with('_'))
                    .map(|c| State {
                        name: short_name(c).to_string(),
                        line: c.range.start_line,
                        member: Some(c),
                    })
                    .collect(),
            );
        }
    } else if lang == Some(Lang::Go) && entry.kind == SymbolKind::Type {
        states = Some(
            go_constants(&text(&entry.file).code, name)
                .into_iter()
                .map(|(name, line)| {
                    let member = model.symbol_at(&entry.file, &name);
                    State { name, line, member }
                })
                .filter(|s| s.member.is_some_and(|m| m.kind == SymbolKind::Variable))
                .collect(),
        );
        matching = Match::Bare;
    }
    let mut states = match states {
        Some(states) if states.len() >= 2 => states,
        _ => {
            let hint = states_hint(match lang {
                Some(Lang::Ts) => Some("ts"),
                Some(Lang::Py) => Some("py"),
                Some(Lang::Go) => Some("go"),
                None => None,
            });
            return Err(Error::new(format!(
                "{} ({}) does not enumerate states: {ENTRY_KINDS}. {hint}{}",
                sym_id(entry),
                with_article(entry.kind.as_str()),
                if entry.kind == SymbolKind::Class {
                    " No status type? When the state is where the data sits (which list or table holds it), draft the data map (`xpl draft data`) and write the flow by hand."
                } else {
                    ""
                }
            )));
        }
    };
    let mut limits: Vec<String> = Vec::new();
    if states.len() > STATES_LIMITS.states {
        limits.push(format!(
            "{} left off the flow (at most {})",
            plural(states.len() - STATES_LIMITS.states, "more state"),
            STATES_LIMITS.states
        ));
        states.truncate(STATES_LIMITS.states);
    }
    let states = states;
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (i, s) in states.iter().enumerate() {
        // `new Map(states.map(...))`: the last of two states with one name wins
        index.insert(&s.name, i);
    }

    // ── The uses: on the lines of the references, or (literals) in the files that refer to the type.
    let refs: Vec<&Reference> = std::iter::once(entry)
        .chain(states.iter().filter_map(|s| s.member))
        .flat_map(|sym| model.refs_to(&sym.id).to_vec())
        .filter(|r| r.kind.as_str() != "import")
        .collect();
    let mut uses: IndexMap<String, Use> = IndexMap::new();
    let mut add = |file: &str, line: i64, start: usize, end: usize, state: usize, how: How| {
        let Some(sym) = model.innermost_symbol_at(file, line) else {
            return;
        };
        if sym.id == entry.id
            || states
                .iter()
                .any(|s| s.member.is_some_and(|m| m.id == sym.id))
        {
            return;
        }
        let key = format!("{file}:{line}:{start}");
        uses.entry(key).or_insert(Use {
            state,
            kind: how.kind,
            negated: how.negated,
            sym,
            file: file.to_string(),
            line,
            start,
            end,
        });
    };
    let sites = |list: &[&Reference]| -> Vec<(String, i64, String)> {
        let mut out: IndexMap<String, (String, i64, String)> = IndexMap::new();
        for r in list {
            let Some(file) = model.file_of_symbol_id(&r.from) else {
                continue;
            };
            for line in r.site.start_line..=r.site.end_line {
                out.insert(
                    format!("{file}:{line}:{}", r.to),
                    (file.to_string(), line, r.to.clone()),
                );
            }
        }
        out.into_values().collect()
    };
    let all_sites = sites(&refs[..]);
    let alternatives = states
        .iter()
        .map(|s| esc(&s.name))
        .collect::<Vec<_>>()
        .join("|");
    match matching {
        Match::Qualified => {
            let pattern = fancy(&format!(
                r"(?<![A-Za-z0-9_$]){}\.({alternatives})(?![A-Za-z0-9_$])",
                esc(name)
            ));
            for (file, line, _) in all_sites.clone() {
                let blanked = text(&file);
                let code = at(&blanked.code, line);
                for (start, end, groups) in matches_of(&pattern, code) {
                    let state = groups[1].as_deref().and_then(|g| index.get(g).copied());
                    if let Some(state) = state {
                        add(&file, line, start, end, state, classify(code, start, end));
                    }
                }
            }
        }
        Match::Bare => {
            for (file, line, to) in all_sites.clone() {
                let Some(state) = states
                    .iter()
                    .position(|s| s.member.is_some_and(|m| m.id == to))
                else {
                    continue;
                };
                let blanked = text(&file);
                let code = at(&blanked.code, line);
                let pattern = fancy(&format!(
                    r"(?<![A-Za-z0-9_$.]){}(?![A-Za-z0-9_$])",
                    esc(&states[state].name)
                ));
                for (start, end, _) in matches_of(&pattern, code) {
                    add(&file, line, start, end, state, classify(code, start, end));
                }
            }
        }
        Match::Literal => {
            // what holds a state: a field or parameter declared with the type (`phase: Phase`), a React ref
            // (`follow = useRef<Follow>(...)`, read as `follow.current`) or state (`[mode, setMode] = useState<Mode>(...)`)
            let t = esc(name);
            let mut holders: IndexSet<String> = IndexSet::new();
            let mut setters: IndexSet<String> = IndexSet::new();
            let mut returners: HashSet<String> = HashSet::new();
            let holder_re = fancy(&format!(
                r"([A-Za-z_$][A-Za-z0-9_$]*)\??{{s}}*:{{s}}*{t}(?![A-Za-z0-9_$])"
            ));
            let ref_re = re(&format!(
                r"(?-u:\b)([A-Za-z_$][A-Za-z0-9_$]*){{s}}*={{s}}*(?:React\.)?useRef<{t}>"
            ));
            let state_re = re(&format!(
                r"\[{{s}}*([A-Za-z_$][A-Za-z0-9_$]*){{s}}*,{{s}}*([A-Za-z_$][A-Za-z0-9_$]*){{s}}*\]{{s}}*={{s}}*(?:React\.)?useState<{t}>"
            ));
            let returns_re = fancy(&format!(r"\){{s}}*:{{s}}*{t}(?![A-Za-z0-9_$])"));
            for (file, line, _) in all_sites.clone() {
                let blanked = text(&file);
                let code = at(&blanked.code, line);
                for (_, _, groups) in matches_of(&holder_re, code) {
                    holders.insert(esc(groups[1].as_deref().unwrap_or("")));
                }
                if let Some(r) = ref_re.captures(code) {
                    holders.insert(format!(r"{}\.current", esc(&r[1])));
                }
                if let Some(state) = state_re.captures(code) {
                    holders.insert(esc(&state[1]));
                    setters.insert(esc(&state[2]));
                }
                let function = model.innermost_symbol_at(&file, line);
                if let Some(function) = function {
                    if test(&returns_re, code) {
                        returners.insert(function.id.clone());
                    }
                }
            }
            let join = |set: &IndexSet<String>| {
                if set.is_empty() {
                    "(?!)".to_string()
                } else {
                    set.iter().cloned().collect::<Vec<_>>().join("|")
                }
            };
            let h = format!("(?<![A-Za-z0-9_$])(?:{})", join(&holders));
            let s = format!("(?<![A-Za-z0-9_$])(?:{})", join(&setters));
            let test_before = fancy(&format!(r"{h}{{s}}*(===|!==|==|!=)$"));
            let test_after = fancy(&format!(
                r"^(===|!==|==|!=){{s}}*(?:[A-Za-z0-9_$]+\.)*{h}(?![A-Za-z0-9_$])"
            ));
            let set_before = [
                fancy(&format!(r"{h}\??{{s}}*(?::[^=]*)?=$")), // phase = "live", phase: Phase = "live"
                fancy(&format!(r"{h}\??{{s}}*:$")),            // { phase: "live" }
                fancy(&format!(r"{h}\??{{s}}*(?::[^=]*)?=(?!=)[^=;]*[?:]$")), // phase = ok ? "live" : "draft"
                fancy(&format!(r"{s}\($")),                                   // setPhase("live")
                fancy(&format!(r"<{t}>\($")), // useState<Phase>("draft")
            ];
            static RETURN: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u:\b)return$"));
            static CASE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u:\b)case$"));
            let switch_re = fancy(&format!(
                r"(?<![A-Za-z0-9_])switch{{s}}*\([^)]*{h}(?![A-Za-z0-9_$])"
            ));
            let mut files: IndexSet<String> = IndexSet::from([entry.file.clone()]);
            for (file, _, _) in all_sites.clone() {
                files.insert(file);
            }
            let lit = fancy(&format!(r#"(["'])({alternatives})\1"#));
            for file in &files {
                let blanked = text(file);
                for (i, line) in blanked.plain.iter().enumerate() {
                    let code_line = blanked.code[i].as_str();
                    for (start, end, groups) in matches_of(&lit, line) {
                        let before = js_trim_end(slice(code_line, 0, start));
                        let after = js_trim_start(slice_from(code_line, end));
                        let sym = model.innermost_symbol_at(file, i as i64 + 1);
                        let cmp = first_capture(&test_before, before)
                            .or_else(|| first_capture(&test_after, after));
                        let how = if let Some(cmp) = cmp {
                            Some(How {
                                kind: UseKind::Test,
                                negated: cmp.starts_with('!'),
                            })
                        } else if set_before.iter().any(|re| test(re, before))
                            || (RETURN.is_match(before)
                                && sym.is_some_and(|sym| returners.contains(&sym.id)))
                        {
                            Some(How {
                                kind: UseKind::Set,
                                negated: false,
                            })
                        } else if CASE.is_match(before)
                            && sym.is_some_and(|sym| switches_on(&blanked.code, sym, &switch_re))
                        {
                            Some(How {
                                kind: UseKind::Test,
                                negated: false,
                            })
                        } else {
                            None
                        };
                        if let Some(how) = how {
                            let state = groups[2].as_deref().and_then(|g| index.get(g).copied());
                            if let Some(state) = state {
                                add(file, i as i64 + 1, start, end, state, how);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut all: Vec<Use> = uses.into_values().collect();
    all.sort_by(by_place);

    // ── Transitions: in one function, a set under a test of another state.
    let mut transitions: Vec<Transition> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut by_fn: IndexMap<&str, Vec<&Use>> = IndexMap::new();
    for u in &all {
        if u.sym.kind != SymbolKind::Function && u.sym.kind != SymbolKind::Method {
            continue;
        }
        by_fn.entry(u.sym.id.as_str()).or_default().push(u);
    }
    for list in by_fn.values() {
        for (k, set) in list.iter().enumerate() {
            if set.kind != UseKind::Set {
                continue;
            }
            let prior: Vec<&Use> = list[..k]
                .iter()
                .copied()
                .filter(|u| u.kind == UseKind::Test)
                .collect();
            let Some(last) = prior.last() else { continue };
            if !under(&text(&set.file).code, last, set) {
                continue;
            }
            for test in prior
                .iter()
                .filter(|u| u.line == last.line && u.negated == last.negated)
            {
                let key = format!("{}>{}@{}", test.state, set.state, set.sym.id);
                if test.state == set.state || seen.contains(&key) {
                    continue;
                }
                seen.insert(key);
                transitions.push(Transition {
                    from: test.state,
                    to: set.state,
                    sym: set.sym,
                    test: (*test).clone(),
                    set: (*set).clone(),
                });
            }
        }
    }
    transitions.sort_by(|a, b| {
        a.from
            .cmp(&b.from)
            .then(a.to.cmp(&b.to))
            .then_with(|| by_place(&a.set, &b.set))
    });
    if transitions.len() > STATES_LIMITS.transitions {
        limits.push(format!(
            "{} left off the flow (at most {})",
            plural(
                transitions.len() - STATES_LIMITS.transitions,
                "more transition"
            ),
            STATES_LIMITS.transitions
        ));
        transitions.truncate(STATES_LIMITS.transitions);
    }

    // ── The flow.
    let mut ids = FreeIds::new(input.explainer)?;
    let stored = stored_node_ids(input.explainer);
    let kebabbed = kebab(name);
    let base = if kebabbed.is_empty() {
        "status".to_string()
    } else {
        kebabbed
    };
    let view_id = ids.get(
        "view",
        &if is_reserved(&base) {
            format!("{base}-type-states")
        } else {
            format!("{base}-states")
        },
    );
    let prefix = view_id["view:".len()..].to_string();
    // step ids are `<view>:<n>` in list order: each state, then the transitions out of it
    let mut state_ids: Vec<String> = vec![String::new(); states.len()];
    let mut move_ids: Vec<String> = vec![String::new(); transitions.len()];
    let mut n = 0;
    for (i, state_id) in state_ids.iter_mut().enumerate() {
        n += 1;
        *state_id = format!("{prefix}:{n}");
        for (k, t) in transitions.iter().enumerate() {
            if t.from == i {
                n += 1;
                move_ids[k] = format!("{prefix}:{n}");
            }
        }
    }
    // the states' own box: the type, or its file when the members live outside it (Go constants)
    let owner = if states
        .iter()
        .all(|s| s.line >= entry.range.start_line && s.line <= entry.range.end_line)
    {
        sym_id(entry)
    } else {
        format!("file:{}", entry.file)
    };
    let mut fns: IndexMap<&str, &IndexedSymbol> = IndexMap::new();
    for t in &transitions {
        fns.insert(&t.sym.id, t.sym);
    }
    let fns: Vec<&IndexedSymbol> = fns.into_values().collect();
    let participants: Vec<String> = std::iter::once(owner.clone())
        .chain(fns.iter().map(|f| sym_id(f)))
        .collect();

    let use_anchor = |u: &Use| symbol_lines(texts, u.sym, u.line, u.line, AnchorRole::Usage);
    let def_anchor = |s: &State| {
        symbol_lines(
            texts,
            s.member.unwrap_or(entry),
            s.line,
            s.line,
            AnchorRole::Definition,
        )
    };
    let anchors = |list: Vec<Option<AnchorInput>>, max: usize| -> Vec<Value> {
        let mut out: IndexMap<String, Value> = IndexMap::new();
        for a in list.into_iter().flatten() {
            if out.len() < max {
                let value = anchor_value(&a);
                out.insert(value.to_string(), value);
            }
        }
        out.into_values().collect()
    };
    let users = |state: usize, kind: UseKind| -> Vec<&Use> {
        all.iter()
            .filter(|u| u.state == state && u.kind == kind)
            .collect()
    };
    let unique_paths = |list: Vec<&Use>| -> Vec<String> {
        list.iter()
            .map(|u| u.sym.path.clone())
            .collect::<IndexSet<String>>()
            .into_iter()
            .collect()
    };
    let hint = |state: usize| -> String {
        let sets = unique_paths(users(state, UseKind::Set));
        let tests = unique_paths(users(state, UseKind::Test));
        if sets.is_empty() && tests.is_empty() {
            return "no code found that sets or tests it".to_string();
        }
        [
            if sets.is_empty() {
                "no set found".to_string()
            } else {
                format!("set in {}", name_list(&sets, STATES_LIMITS.hints))
            },
            if tests.is_empty() {
                "no test found".to_string()
            } else {
                format!("tested in {}", name_list(&tests, STATES_LIMITS.hints))
            },
        ]
        .join("; ")
    };

    let mut steps: Vec<Value> = Vec::new();
    for (i, s) in states.iter().enumerate() {
        let outs: Vec<usize> = transitions
            .iter()
            .enumerate()
            .filter(|(_, t)| t.from == i)
            .map(|(k, _)| k)
            .collect();
        let state_anchors: Vec<Option<AnchorInput>> = std::iter::once(def_anchor(s))
            .chain(users(i, UseKind::Set).into_iter().map(use_anchor))
            .chain(users(i, UseKind::Test).into_iter().map(use_anchor))
            .collect();
        steps.push(json!({
            "id": state_ids[i],
            "from": owner,
            "to": owner,
            "label": todo(&format!("a few plain words for this state (now: {})", s.name)),
            "kind": "call",
            "shape": "stage",
            "summary": todo(&format!("what this state means, in one plain sentence ({}).", hint(i))),
            "next": outs.iter().map(|k| json!({ "step": move_ids[*k] })).collect::<Vec<Value>>(),
            "anchors": anchors(state_anchors, STATES_LIMITS.anchors),
        }));
        for k in outs {
            let t = &transitions[k];
            let (a, b) = (&states[t.from].name, &states[t.to].name);
            steps.push(json!({
                "id": move_ids[k],
                "from": sym_id(t.sym),
                "to": sym_id(t.sym),
                "label": todo(&format!("what moves it, in a few plain words (now: {a} to {b})")),
                "kind": "call",
                "shape": "stage",
                "summary": todo(&format!(
                    "when and why {} moves it from {} to {}.",
                    tick(&t.sym.path),
                    tick(a),
                    tick(b)
                )),
                "next": [{ "step": state_ids[t.to] }],
                "anchors": anchors(vec![use_anchor(&t.test), use_anchor(&t.set)], 2),
            }));
        }
    }

    let mut nodes: Vec<Value> = Vec::new();
    if !stored.contains(&owner) {
        let names: Vec<&str> = states.iter().map(|s| s.name.as_str()).collect();
        nodes.push(json!({
            "id": owner,
            "summary": todo(&format!(
                "one plain sentence: what {} tracks (its states: {}).",
                tick(name),
                name_list(&names, STATES_LIMITS.hints)
            )),
        }));
    }
    for f in &fns {
        if stored.contains(&sym_id(f)) {
            continue;
        }
        let moves: Vec<String> = transitions
            .iter()
            .filter(|t| t.sym.id == f.id)
            .map(|t| format!("{} to {}", states[t.from].name, states[t.to].name))
            .collect();
        nodes.push(json!({
            "id": sym_id(f),
            "summary": todo(&format!(
                "one plain sentence: what this function does (it moves the state from {}).",
                moves.join(", ")
            )),
        }));
    }

    // ── The tour: the big picture, then each state.
    let mut tour_steps: Vec<Value> = vec![tour_step(
        model,
        "t1",
        &view_id,
        std::slice::from_ref(&owner),
        &note(
            &todo(&format!("what {name} tracks, as a plain statement")),
            &[todo(
                "the states in the order a thing goes through them, and the moves between them.",
            )],
        ),
        &[signature(texts, entry)],
    )];
    for (i, s) in states.iter().enumerate().take(STATES_LIMITS.tour_states) {
        let def = def_anchor(s);
        let set = users(i, UseKind::Set).first().copied();
        let far = set.is_some_and(|set| {
            set.file == s.member.unwrap_or(entry).file
                && (set.line - s.line).abs() > STATES_LIMITS.far_lines
        });
        let id = format!("t{}", tour_steps.len() + 1);
        tour_steps.push(tour_step(
            model,
            &id,
            &view_id,
            std::slice::from_ref(&state_ids[i]),
            &note(
                &todo(&format!("what {} means, as a plain statement", s.name)),
                &[todo(
                    "how a thing gets into this state and where it can go next.",
                )],
            ),
            &[def, set.filter(|_| !far).and_then(use_anchor)],
        ));
    }
    if states.len() > STATES_LIMITS.tour_states {
        limits.push(format!(
            "{} without a tour step (at most {} steps)",
            plural(states.len() - STATES_LIMITS.tour_states, "state"),
            STATES_LIMITS.tour_states + 1
        ));
    }

    let mut notes: Vec<String> = Vec::new();
    for kind in [UseKind::Set, UseKind::Test] {
        let never: Vec<&str> = states
            .iter()
            .enumerate()
            .filter(|(i, _)| users(*i, kind).is_empty())
            .map(|(_, s)| s.name.as_str())
            .collect();
        if never.is_empty() {
            continue;
        }
        if kind == UseKind::Set {
            notes.push(format!(
                "never set: {}",
                name_list(&never, DRAFT_LIMITS.names)
            ));
            continue;
        }
        // a state the code sets and never reads looks like an end state; one it never sets either is unused
        let ends: Vec<&str> = never
            .iter()
            .copied()
            .filter(|name| !users(index[name], UseKind::Set).is_empty())
            .collect();
        let unused: Vec<&str> = never
            .iter()
            .copied()
            .filter(|name| !ends.contains(name))
            .collect();
        if !unused.is_empty() {
            notes.push(format!(
                "never tested: {}",
                name_list(&unused, DRAFT_LIMITS.names)
            ));
        }
        if !ends.is_empty() {
            let one = ends.len() == 1;
            notes.push(format!(
                "never tested (no comparison in the code reads {}, so {}): {}",
                if one { "it" } else { "them" },
                if one {
                    "it looks like an end state"
                } else {
                    "they look like end states"
                },
                name_list(&ends, DRAFT_LIMITS.names)
            ));
        }
    }
    // a state the code tests is not an end state: a flow with no move out of it says the thing stays there for ever
    for (i, s) in states.iter().enumerate() {
        // (tested where the code also moves a state; a function that only reads it, to print it, does not count)
        let tests: Vec<&Use> = users(i, UseKind::Test)
            .into_iter()
            .filter(|u| {
                all.iter()
                    .any(|v| v.kind == UseKind::Set && v.sym.id == u.sym.id)
            })
            .collect();
        if tests.is_empty() || transitions.iter().any(|t| t.from == i) {
            continue;
        }
        let fns = unique_paths(tests);
        notes.push(format!(
            "{}: no move out of it found; check {} and add the moves the draft missed",
            s.name,
            name_list(&fns, DRAFT_LIMITS.names)
        ));
    }
    let other = all.iter().filter(|u| u.kind == UseKind::Other).count();
    if other > 0 {
        notes.push(format!(
            "{} {} neither a set nor a test (an argument, a list): `xpl refs {} --in` lists them",
            plural(other, "use"),
            if other == 1 { "is" } else { "are" },
            sym_id(entry)
        ));
    }
    notes.extend(limits);
    notes.push("a transition is drafted only where one function tests a state and then sets another, matched in its text: check each in the code, and add the moves the draft missed".to_string());
    if refs.iter().any(|r| r.resolution == Resolution::Heuristic) {
        notes.push("the uses come from heuristic references: check each in the code".to_string());
    }

    let tour_id = ids.get("tour", &prefix);
    let patch = json!({
        "nodes": nodes,
        "views": [{
            "id": view_id,
            "type": "flow",
            "title": todo(&format!(
                "what the flow shows, in plain words (for example: the states of {name} and the moves between them)"
            )),
            "scope": {
                "root": "repo",
                "depth": 2,
                "question": todo("the question these states answer"),
                "entryPoints": [entry.id],
            },
            "layout": "diagram",
            "participants": participants,
            "steps": steps,
        }],
        "tours": [{
            "id": tour_id,
            "title": todo("what the tour covers, in about 8 plain words"),
            "summary": format!(
                "{} {}",
                todo(&format!("what {name} tracks and who reads it, in plain words.")),
                todo("which moves the code makes, and which it does not make, in one sentence.")
            ),
            "steps": tour_steps,
        }],
    });
    Ok(Draft {
        kind: DraftKind::States,
        patch,
        notes,
        entry: None,
    })
}

/// The first group of the first match of `re` in `text`.
fn first_capture(re: &fancy_regex::Regex, text: &str) -> Option<String> {
    re.captures(text)
        .ok()
        .flatten()
        .and_then(|c| c.get(1).map(|g| g.as_str().to_string()))
}

/// Does the function switch on one of the holders (`switch (this.phase)`)?
fn switches_on(code: &[String], sym: &IndexedSymbol, switch_re: &fancy_regex::Regex) -> bool {
    let start = (sym.range.start_line - 1).max(0) as usize;
    let end = (sym.range.end_line.max(0) as usize).min(code.len());
    let body = if start < end {
        code[start..end].join("\n")
    } else {
        String::new()
    };
    test(switch_re, &body)
}
