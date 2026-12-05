//! JavaScript regular expressions for `query`: what `new RegExp(pattern, ignoreCase ? "i" : "")` accepts and
//! what `re.exec(line)` finds, on top of the `regex` and `fancy-regex` crates.
//!
//! `xpl grep --regex` takes a JavaScript pattern, as it always has. To give the hits V8 gives, and V8's
//! message for a pattern it rejects, this module parses the pattern the way V8 does without the `u` flag (ECMAScript
//! Annex B), then writes it out again in the syntax of the Rust engines with every JavaScript rule made
//! explicit. A pattern never reaches a Rust engine as the user wrote it.
//!
//! Covered, each checked against Node through `query` on the 2234 patterns of
//! `tests/golden/regexp.cases.json` (`tests/query.rs`, which also lists the patterns that hit a gap):
//!
//! - the syntax: alternation, groups (capturing, named, `(?:`), `(?=` `(?!` `(?<=` `(?<!`, quantifiers
//!   (`* + ? {n} {n,} {n,m}`, lazy with `?`), classes with ranges and escapes, `. ^ $ \b \B`, `\d \D \w \W
//!   \s \S`, `\t \n \v \f \r \cX \0 \xHH \uHHHH`, octal escapes, backreferences `\1` and `\k<name>`;
//! - the Annex B leniencies: `{`, `}` and `]` as plain characters where they start no quantifier, `\1` as
//!   an octal escape when there are fewer groups, `\c`, `\x` and `\u` as plain text when malformed, any
//!   other escaped character as itself, a class escape as an end of a range (`[\w-a]`), a quantifier on a
//!   lookahead, `\k` as `k` when the pattern names no group;
//! - V8's messages for what it rejects (`Unterminated group`, `Nothing to repeat`, `Invalid group`, ...),
//!   in the order V8 finds problems;
//! - matching by UTF-16 code unit: `.` and a class match one unit, so half of a character outside the
//!   Basic Multilingual Plane, and the index and length of a match count units;
//! - `\d`, `\w`, `\b` are ASCII; `\s` and the line terminators `.` skips are JavaScript's;
//! - `ignoreCase` as JavaScript defines it without `u`: two units match when their upper-case forms are
//!   the same single unit, and a non-ASCII unit never matches an ASCII one (`ſ` is not `s`, `K` is not
//!   the Kelvin sign);
//! - a backreference to a group that did not take part matches the empty string, as does a reference to a
//!   group that opens later or that contains the reference.
//!
//! Not covered:
//!
//! - a lookbehind whose length is not fixed (`(?<=a+)b`): `fancy-regex` refuses it, and the pattern is
//!   reported as invalid although V8 accepts it;
//! - a backreference with `ignoreCase` compares the text exactly, so `(a)\1` does not match `aA`;
//! - V8 forgets what the groups of a repeated part captured when the part repeats, and reads a lookbehind
//!   right to left; a backreference that depends on either can match differently;
//! - V8 refuses a repetition that matched nothing once the minimum is reached, which changes what a few
//!   patterns such as `(?:|a)+` match;
//! - size limits differ: a pattern the Rust engines find too large to compile (a huge repeat count, groups
//!   nested more than 200 deep) is reported as `Regular expression too large`, and a search that backtracks
//!   more than `fancy-regex` allows on one line finds nothing on that line;
//! - the names of groups are checked with Rust's notion of a letter, not the exact identifier tables.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// 2^31 - 1: V8's "no upper bound" for a quantifier, and what a count too large to hold becomes.
const INFINITY: u32 = i32::MAX as u32;
const MAX_CAPTURES: u32 = 1 << 16;
const MAX_DEPTH: usize = 200;

/// Where the surrogate units U+D800..U+DFFF live in the text the Rust engines see: a private-use plane.
const SURROGATE_HOME: u32 = 0xF0000;

fn is_surrogate(unit: u16) -> bool {
    (0xD800..=0xDFFF).contains(&unit)
}

/// The character that stands for a UTF-16 unit in the text the Rust engines see.
fn unit_char(unit: u16) -> char {
    let code = if is_surrogate(unit) {
        SURROGATE_HOME + (u32::from(unit) - 0xD800)
    } else {
        u32::from(unit)
    };
    char::from_u32(code).unwrap_or('\u{FFFD}')
}

/// A set of UTF-16 units.
#[derive(Clone)]
struct UnitSet(Box<[u64; 1024]>);

impl UnitSet {
    fn new() -> UnitSet {
        UnitSet(Box::new([0; 1024]))
    }

    fn of(ranges: &[(u16, u16)]) -> UnitSet {
        let mut set = UnitSet::new();
        for (lo, hi) in ranges {
            set.add_range(*lo, *hi);
        }
        set
    }

    fn add(&mut self, unit: u16) {
        self.0[usize::from(unit >> 6)] |= 1 << (unit & 63);
    }

    fn add_range(&mut self, lo: u16, hi: u16) {
        for unit in lo..=hi {
            self.add(unit);
        }
    }

    fn contains(&self, unit: u16) -> bool {
        self.0[usize::from(unit >> 6)] & (1 << (unit & 63)) != 0
    }

    fn union(&mut self, other: &UnitSet) {
        for (word, more) in self.0.iter_mut().zip(other.0.iter()) {
            *word |= more;
        }
    }

    fn inverted(&self) -> UnitSet {
        let mut out = self.clone();
        for word in out.0.iter_mut() {
            *word = !*word;
        }
        out
    }

    /// The members as inclusive ranges, in order.
    fn ranges(&self) -> Vec<(u16, u16)> {
        let mut out: Vec<(u16, u16)> = Vec::new();
        let mut start: Option<u16> = None;
        for unit in 0..=u16::MAX {
            match (self.contains(unit), start) {
                (true, None) => start = Some(unit),
                (false, Some(from)) => {
                    out.push((from, unit - 1));
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(from) = start {
            out.push((from, u16::MAX));
        }
        out
    }
}

const DIGITS: [(u16, u16); 1] = [(0x30, 0x39)];
const WORD: [(u16, u16); 4] = [(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)];
/// `\s`: WhiteSpace and LineTerminator of ECMAScript.
const SPACE: [(u16, u16); 10] = [
    (0x09, 0x0D),
    (0x20, 0x20),
    (0xA0, 0xA0),
    (0x1680, 0x1680),
    (0x2000, 0x200A),
    (0x2028, 0x2029),
    (0x202F, 0x202F),
    (0x205F, 0x205F),
    (0x3000, 0x3000),
    (0xFEFF, 0xFEFF),
];
/// What `.` does not match.
const LINE_TERMINATORS: [(u16, u16); 3] = [(0x0A, 0x0A), (0x0D, 0x0D), (0x2028, 0x2029)];

/// `Canonicalize` of ECMAScript for a pattern without `u`, for every unit, and the units that share a
/// canonical form with another one.
struct CaseTable {
    canon: Vec<u16>,
    groups: HashMap<u16, Vec<u16>>,
}

static CASE: LazyLock<CaseTable> = LazyLock::new(|| {
    let canon: Vec<u16> = (0..=u16::MAX)
        .map(|unit| {
            let Some(ch) = char::from_u32(u32::from(unit)) else {
                return unit; // a surrogate
            };
            let mut upper = ch.to_uppercase();
            let (Some(first), None) = (upper.next(), upper.next()) else {
                return unit;
            };
            match u16::try_from(u32::from(first)) {
                Ok(cu) if !(unit >= 128 && cu < 128) => cu,
                _ => unit,
            }
        })
        .collect();
    let mut groups: HashMap<u16, Vec<u16>> = HashMap::new();
    for unit in 0..=u16::MAX {
        groups
            .entry(canon[usize::from(unit)])
            .or_default()
            .push(unit);
    }
    groups.retain(|_, members| members.len() > 1);
    CaseTable { canon, groups }
});

/// The units that match `unit` when case is ignored (itself included); `None` when it is the only one.
fn case_variants(unit: u16) -> Option<&'static [u16]> {
    CASE.groups
        .get(&CASE.canon[usize::from(unit)])
        .map(Vec::as_slice)
}

fn close_case(set: &UnitSet) -> UnitSet {
    let mut out = set.clone();
    for (lo, hi) in set.ranges() {
        for unit in lo..=hi {
            if let Some(variants) = case_variants(unit) {
                for variant in variants {
                    out.add(*variant);
                }
            }
        }
    }
    out
}

enum Node {
    Char(u16),
    Class {
        set: UnitSet,
        negated: bool,
    },
    Start,
    End,
    Boundary,
    NotBoundary,
    Group(Box<Node>),
    Capture(u32, Box<Node>),
    Look {
        behind: bool,
        negative: bool,
        body: Box<Node>,
    },
    /// `started`: how many groups had opened where the reference stands. A reference to a later group
    /// matches the empty string.
    BackRef {
        index: u32,
        started: u32,
    },
    NamedRef {
        name: String,
        started: u32,
    },
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        min: u32,
        max: u32,
        greedy: bool,
        body: Box<Node>,
    },
}

impl Node {
    /// V8's `max_match`: the most units the node can match, capped at `INFINITY`.
    fn max_match(&self) -> u32 {
        match self {
            Node::Start | Node::End | Node::Boundary | Node::NotBoundary | Node::Look { .. } => 0,
            Node::Char(_) | Node::Class { .. } => 1,
            Node::BackRef { .. } | Node::NamedRef { .. } => INFINITY,
            Node::Group(body) | Node::Capture(_, body) => body.max_match(),
            Node::Seq(items) => items.iter().fold(0u32, |sum, item| {
                sum.saturating_add(item.max_match()).min(INFINITY)
            }),
            Node::Alt(items) => items.iter().map(Node::max_match).max().unwrap_or(0),
            Node::Repeat { max, body, .. } => {
                let each = body.max_match();
                if *max > 0 && each > INFINITY / *max {
                    INFINITY
                } else {
                    max * each
                }
            }
        }
    }
}

/// The reason V8 gives for rejecting a pattern.
type Reason = &'static str;

/// What stands where the parser is, as V8 sorts its atoms.
enum Atom {
    /// `^`, `$`, `\b`, `\B`: takes no quantifier (a quantifier after it has nothing to repeat).
    Assertion(Node),
    /// A reference to the group it stands in: matches nothing, and swallows a quantifier.
    Nothing,
    /// A character or a class.
    Text(Node),
    /// A group, a lookaround or a backreference.
    Term(Node),
}

struct Parser<'p> {
    src: &'p [u16],
    pos: usize,
    /// Capturing groups in the whole pattern (V8's `ScanForCaptures`).
    capture_count: u32,
    has_named: bool,
    captures_started: u32,
    names: Vec<(String, u32)>,
    /// The capturing groups the parser is inside of: index and name.
    open: Vec<(u32, Option<String>)>,
}

fn ch(c: char) -> u16 {
    c as u16
}

fn is_digit(unit: u16) -> bool {
    (0x30..=0x39).contains(&unit)
}

fn is_octal(unit: u16) -> bool {
    (0x30..=0x37).contains(&unit)
}

fn hex_value(unit: u16) -> Option<u32> {
    char::from_u32(u32::from(unit)).and_then(|c| c.to_digit(16))
}

impl<'p> Parser<'p> {
    fn new(src: &'p [u16]) -> Parser<'p> {
        let mut parser = Parser {
            src,
            pos: 0,
            capture_count: 0,
            has_named: false,
            captures_started: 0,
            names: Vec::new(),
            open: Vec::new(),
        };
        parser.scan_for_captures();
        parser
    }

    fn at(&self, pos: usize) -> Option<u16> {
        self.src.get(pos).copied()
    }

    fn cur(&self) -> Option<u16> {
        self.at(self.pos)
    }

    fn next(&self) -> Option<u16> {
        self.at(self.pos + 1)
    }

    fn cur_is(&self, c: char) -> bool {
        self.cur() == Some(ch(c))
    }

    /// Counts the capturing groups and notes whether one has a name, without parsing.
    fn scan_for_captures(&mut self) {
        let mut pos = 0;
        while let Some(unit) = self.at(pos) {
            pos += 1;
            if unit == ch('\\') {
                pos += 1;
            } else if unit == ch('[') {
                while let Some(inside) = self.at(pos) {
                    pos += 1;
                    if inside == ch('\\') {
                        pos += 1;
                    } else if inside == ch(']') {
                        break;
                    }
                }
            } else if unit == ch('(') {
                if self.at(pos) == Some(ch('?')) {
                    pos += 1;
                    if self.at(pos) != Some(ch('<')) {
                        continue;
                    }
                    pos += 1;
                    if matches!(self.at(pos), Some(c) if c == ch('=') || c == ch('!')) {
                        continue;
                    }
                    self.has_named = true;
                }
                self.capture_count += 1;
            }
        }
    }

    fn pattern(&mut self) -> Result<Node, Reason> {
        let node = self.disjunction(0)?;
        if self.cur().is_some() {
            return Err("Unmatched ')'");
        }
        Ok(node)
    }

    /// Alternatives up to the `)` that closes the group, or the end.
    fn disjunction(&mut self, depth: usize) -> Result<Node, Reason> {
        if depth > MAX_DEPTH {
            return Err("Regular expression too large");
        }
        let mut alternatives: Vec<Node> = Vec::new();
        let mut terms: Vec<Node> = Vec::new();
        while let Some(unit) = self.cur() {
            let atom = match char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}') {
                ')' => break,
                '|' => {
                    self.pos += 1;
                    alternatives.push(Node::Seq(std::mem::take(&mut terms)));
                    continue;
                }
                '*' | '+' | '?' => return Err("Nothing to repeat"),
                '^' => {
                    self.pos += 1;
                    Atom::Assertion(Node::Start)
                }
                '$' => {
                    self.pos += 1;
                    Atom::Assertion(Node::End)
                }
                '.' => {
                    self.pos += 1;
                    Atom::Text(Node::Class {
                        set: UnitSet::of(&LINE_TERMINATORS),
                        negated: true,
                    })
                }
                '(' => Atom::Term(self.group(depth)?),
                '[' => Atom::Text(self.class()?),
                '\\' => self.atom_escape()?,
                '{' if self.interval().is_some() => return Err("Nothing to repeat"),
                _ => {
                    self.pos += 1;
                    Atom::Text(Node::Char(unit))
                }
            };
            let (node, is_term) = match atom {
                Atom::Assertion(node) => {
                    terms.push(node);
                    continue;
                }
                Atom::Nothing => {
                    // the quantifier is read and dropped
                    self.quantifier()?;
                    continue;
                }
                Atom::Text(node) => (node, false),
                Atom::Term(node) => (node, true),
            };
            let Some((min, max, greedy)) = self.quantifier()? else {
                terms.push(node);
                continue;
            };
            if is_term {
                if matches!(node, Node::Look { behind: true, .. }) {
                    return Err("Invalid quantifier");
                }
                if node.max_match() == 0 {
                    // it can only match the empty string: repeated from zero it is dropped, else kept once
                    if min > 0 {
                        terms.push(node);
                    }
                    continue;
                }
            }
            terms.push(Node::Repeat {
                min,
                max,
                greedy,
                body: Box::new(node),
            });
        }
        let last = Node::Seq(terms);
        Ok(if alternatives.is_empty() {
            last
        } else {
            alternatives.push(last);
            Node::Alt(alternatives)
        })
    }

    /// A quantifier where the parser is: `(min, max, greedy)`.
    fn quantifier(&mut self) -> Result<Option<(u32, u32, bool)>, Reason> {
        let (min, max) = match self.cur().and_then(|unit| char::from_u32(u32::from(unit))) {
            Some('*') => {
                self.pos += 1;
                (0, INFINITY)
            }
            Some('+') => {
                self.pos += 1;
                (1, INFINITY)
            }
            Some('?') => {
                self.pos += 1;
                (0, 1)
            }
            Some('{') => match self.interval() {
                Some((min, max, end)) => {
                    if max < min {
                        return Err("numbers out of order in {} quantifier");
                    }
                    self.pos = end;
                    (min, max)
                }
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        let greedy = !self.cur_is('?');
        if !greedy {
            self.pos += 1;
        }
        Ok(Some((min, max, greedy)))
    }

    /// `{n}`, `{n,}` or `{n,m}` at the parser's position, without moving: `(min, max, position after)`.
    fn interval(&self) -> Option<(u32, u32, usize)> {
        let mut pos = self.pos + 1;
        let number = |pos: &mut usize| -> Option<u32> {
            let mut value: u32 = 0;
            let start = *pos;
            while let Some(digit) = self.at(*pos).filter(|unit| is_digit(*unit)) {
                value = value
                    .saturating_mul(10)
                    .saturating_add(u32::from(digit - 0x30))
                    .min(INFINITY);
                *pos += 1;
            }
            (*pos > start).then_some(value)
        };
        let min = number(&mut pos)?;
        let max = if self.at(pos) == Some(ch('}')) {
            min
        } else if self.at(pos) == Some(ch(',')) {
            pos += 1;
            if self.at(pos) == Some(ch('}')) {
                INFINITY
            } else {
                let max = number(&mut pos).unwrap_or(0);
                if self.at(pos) != Some(ch('}')) {
                    return None;
                }
                max
            }
        } else {
            return None;
        };
        Some((min, max, pos + 1))
    }

    /// A group, from its `(`.
    fn group(&mut self, depth: usize) -> Result<Node, Reason> {
        self.pos += 1;
        enum Kind {
            Capture,
            Grouping,
            Look { behind: bool, negative: bool },
        }
        let mut kind = Kind::Capture;
        let mut named = false;
        if self.cur_is('?') {
            match self.next().and_then(|unit| char::from_u32(u32::from(unit))) {
                Some(':') => {
                    self.pos += 2;
                    kind = Kind::Grouping;
                }
                Some(c @ ('=' | '!')) => {
                    self.pos += 2;
                    kind = Kind::Look {
                        behind: false,
                        negative: c == '!',
                    };
                }
                Some('<') => {
                    self.pos += 1;
                    match self.next().and_then(|unit| char::from_u32(u32::from(unit))) {
                        Some(c @ ('=' | '!')) => {
                            self.pos += 2;
                            kind = Kind::Look {
                                behind: true,
                                negative: c == '!',
                            };
                        }
                        _ => {
                            named = true;
                            self.pos += 1;
                        }
                    }
                }
                _ => return Err("Invalid group"),
            }
        }
        let mut capture: Option<u32> = None;
        if let Kind::Capture = kind {
            if self.captures_started >= MAX_CAPTURES {
                return Err("Too many captures");
            }
            self.captures_started += 1;
            let index = self.captures_started;
            capture = Some(index);
            let name = if named {
                let name = self.group_name()?;
                if self.names.iter().any(|(known, _)| *known == name) {
                    return Err("Duplicate capture group name");
                }
                self.names.push((name.clone(), index));
                Some(name)
            } else {
                None
            };
            self.open.push((index, name));
        }
        let body = self.disjunction(depth + 1)?;
        if !self.cur_is(')') {
            return Err("Unterminated group");
        }
        self.pos += 1;
        let body = Box::new(body);
        Ok(match kind {
            Kind::Capture => {
                self.open.pop();
                Node::Capture(capture.unwrap_or(0), body)
            }
            Kind::Grouping => Node::Group(body),
            Kind::Look { behind, negative } => Node::Look {
                behind,
                negative,
                body,
            },
        })
    }

    /// A group name up to its `>`, from its first character.
    fn group_name(&mut self) -> Result<String, Reason> {
        const INVALID: Reason = "Invalid capture group name";
        let mut name = String::new();
        loop {
            let unit = self.cur().ok_or(INVALID)?;
            self.pos += 1;
            let mut code = u32::from(unit);
            if (0xD800..0xDC00).contains(&unit) {
                if let Some(low) = self.cur().filter(|low| (0xDC00..0xE000).contains(low)) {
                    self.pos += 1;
                    code = 0x10000 + ((code - 0xD800) << 10) + (u32::from(low) - 0xDC00);
                }
            }
            if unit == ch('\\') {
                if !self.cur_is('u') {
                    return Err(INVALID);
                }
                self.pos += 1;
                code = self.name_escape().ok_or("Invalid Unicode escape")?;
            }
            let c = char::from_u32(code).ok_or(INVALID)?;
            if name.is_empty() {
                if !(c.is_alphabetic() || c == '$' || c == '_') {
                    return Err(INVALID);
                }
            } else if c == '>' {
                return Ok(name);
            } else if !(c.is_alphanumeric() || matches!(c, '$' | '_' | '\u{200C}' | '\u{200D}')) {
                return Err(INVALID);
            }
            name.push(c);
        }
    }

    /// `XXXX` or `{X...}` after `\u` in a group name.
    fn name_escape(&mut self) -> Option<u32> {
        if self.cur_is('{') {
            let mut pos = self.pos + 1;
            let mut value: u32 = 0;
            while let Some(digit) = self.at(pos).and_then(hex_value) {
                value = value.checked_mul(16)?.checked_add(digit)?;
                if value > 0x10FFFF {
                    return None;
                }
                pos += 1;
            }
            if pos == self.pos + 1 || self.at(pos) != Some(ch('}')) {
                return None;
            }
            self.pos = pos + 1;
            return Some(value);
        }
        let value = self.hex(4)?;
        if (0xD800..0xDC00).contains(&value) && self.cur_is('\\') && self.next() == Some(ch('u')) {
            let saved = self.pos;
            self.pos += 2;
            match self.hex(4) {
                Some(low) if (0xDC00..0xE000).contains(&low) => {
                    return Some(0x10000 + ((value - 0xD800) << 10) + (low - 0xDC00));
                }
                _ => self.pos = saved,
            }
        }
        Some(value)
    }

    /// `count` hex digits at the parser's position: their value, and the parser moves past them.
    fn hex(&mut self, count: usize) -> Option<u32> {
        let mut value = 0;
        for offset in 0..count {
            value = value * 16 + self.at(self.pos + offset).and_then(hex_value)?;
        }
        self.pos += count;
        Some(value)
    }

    /// An escape outside a class, from its backslash.
    fn atom_escape(&mut self) -> Result<Atom, Reason> {
        let Some(next) = self.next() else {
            return Err("\\ at end of pattern");
        };
        Ok(
            match char::from_u32(u32::from(next)).unwrap_or('\u{FFFD}') {
                '1'..='9' => match self.back_reference_index() {
                    Some(index) => {
                        if self.open.iter().any(|(open, _)| *open == index) {
                            Atom::Nothing
                        } else {
                            Atom::Term(Node::BackRef {
                                index,
                                started: self.captures_started,
                            })
                        }
                    }
                    None if next == ch('8') || next == ch('9') => {
                        self.pos += 2;
                        Atom::Text(Node::Char(next))
                    }
                    None => {
                        self.pos += 1;
                        Atom::Text(Node::Char(self.octal()))
                    }
                },
                '0' => {
                    self.pos += 1;
                    Atom::Text(Node::Char(self.octal()))
                }
                'b' => {
                    self.pos += 2;
                    Atom::Assertion(Node::Boundary)
                }
                'B' => {
                    self.pos += 2;
                    Atom::Assertion(Node::NotBoundary)
                }
                c @ ('d' | 'D' | 's' | 'S' | 'w' | 'W') => {
                    self.pos += 2;
                    Atom::Text(Node::Class {
                        set: class_escape(c),
                        negated: false,
                    })
                }
                'k' if self.has_named => {
                    self.pos += 2;
                    if !self.cur_is('<') {
                        return Err("Invalid named reference");
                    }
                    self.pos += 1;
                    let name = self.group_name()?;
                    if self
                        .open
                        .iter()
                        .any(|(_, open)| open.as_deref() == Some(&name))
                    {
                        Atom::Nothing
                    } else {
                        Atom::Term(Node::NamedRef {
                            name,
                            started: self.captures_started,
                        })
                    }
                }
                _ => Atom::Text(Node::Char(self.character_escape(false)?)),
            },
        )
    }

    /// `\N` as a backreference: the decimal number after the backslash, when the pattern has that many
    /// groups. Otherwise the parser does not move.
    fn back_reference_index(&mut self) -> Option<u32> {
        let mut pos = self.pos + 1;
        let mut value: u32 = 0;
        while let Some(digit) = self.at(pos).filter(|unit| is_digit(*unit)) {
            value = value * 10 + u32::from(digit - 0x30);
            if value > MAX_CAPTURES {
                return None;
            }
            pos += 1;
        }
        if value > self.capture_count {
            return None;
        }
        self.pos = pos;
        Some(value)
    }

    /// Up to three octal digits with a value below 256, from the first digit.
    fn octal(&mut self) -> u16 {
        let digit = |unit: Option<u16>| unit.filter(|unit| is_octal(*unit)).map(|unit| unit - 0x30);
        let mut value = self.cur().map_or(0, |unit| unit.wrapping_sub(0x30));
        self.pos += 1;
        if let Some(second) = digit(self.cur()) {
            value = value * 8 + second;
            self.pos += 1;
            if value < 32 {
                if let Some(third) = digit(self.cur()) {
                    value = value * 8 + third;
                    self.pos += 1;
                }
            }
        }
        value
    }

    /// A character escape, from its backslash (which has a character after it): the unit it stands for.
    fn character_escape(&mut self, in_class: bool) -> Result<u16, Reason> {
        self.pos += 1;
        let Some(unit) = self.cur() else {
            return Err("\\ at end of pattern");
        };
        let simple = |parser: &mut Parser<'p>, value: u16| {
            parser.pos += 1;
            Ok(value)
        };
        match char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}') {
            'f' => simple(self, 0x0C),
            'n' => simple(self, 0x0A),
            'r' => simple(self, 0x0D),
            't' => simple(self, 0x09),
            'v' => simple(self, 0x0B),
            'c' => {
                let letter = self.next().unwrap_or(0);
                let control = (0x41..=0x5A).contains(&(letter & !0x20))
                    || (in_class && (is_digit(letter) || letter == ch('_')));
                if control {
                    self.pos += 2;
                    Ok(letter & 0x1F)
                } else {
                    // the backslash is a plain character, and `c` is read next
                    Ok(ch('\\'))
                }
            }
            '0' if !self.next().is_some_and(is_digit) => simple(self, 0),
            '0'..='7' => Ok(self.octal()),
            'x' => {
                self.pos += 1;
                Ok(self.hex(2).map_or(ch('x'), |value| value as u16))
            }
            'u' => {
                self.pos += 1;
                Ok(self.hex(4).map_or(ch('u'), |value| value as u16))
            }
            'k' if self.has_named => Err("Invalid escape"),
            _ => simple(self, unit),
        }
    }

    /// A class, from its `[`.
    fn class(&mut self) -> Result<Node, Reason> {
        self.pos += 1;
        let negated = self.cur_is('^');
        if negated {
            self.pos += 1;
        }
        enum Item {
            Unit(u16),
            Set,
        }
        let mut set = UnitSet::new();
        fn item(parser: &mut Parser<'_>, set: &mut UnitSet) -> Result<Item, Reason> {
            let Some(unit) = parser.cur() else {
                return Err("Unterminated character class");
            };
            if unit != ch('\\') {
                parser.pos += 1;
                return Ok(Item::Unit(unit));
            }
            let Some(next) = parser.next() else {
                return Err("\\ at end of pattern");
            };
            match char::from_u32(u32::from(next)).unwrap_or('\u{FFFD}') {
                'b' => {
                    parser.pos += 2;
                    Ok(Item::Unit(0x08))
                }
                c @ ('d' | 'D' | 's' | 'S' | 'w' | 'W') => {
                    parser.pos += 2;
                    set.union(&class_escape(c));
                    Ok(Item::Set)
                }
                _ => Ok(Item::Unit(parser.character_escape(true)?)),
            }
        }
        while self.cur().is_some() && !self.cur_is(']') {
            let first = item(self, &mut set)?;
            if !self.cur_is('-') {
                if let Item::Unit(unit) = first {
                    set.add(unit);
                }
                continue;
            }
            self.pos += 1;
            if self.cur().is_none() {
                break;
            }
            if self.cur_is(']') {
                if let Item::Unit(unit) = first {
                    set.add(unit);
                }
                set.add(ch('-'));
                break;
            }
            let second = item(self, &mut set)?;
            match (first, second) {
                (Item::Unit(from), Item::Unit(to)) => {
                    if from > to {
                        return Err("Range out of order in character class");
                    }
                    set.add_range(from, to);
                }
                // a class escape at either end: the `-` is a plain character
                (first, second) => {
                    for end in [first, second] {
                        if let Item::Unit(unit) = end {
                            set.add(unit);
                        }
                    }
                    set.add(ch('-'));
                }
            }
        }
        if self.cur().is_none() {
            return Err("Unterminated character class");
        }
        self.pos += 1;
        Ok(Node::Class { set, negated })
    }
}

fn class_escape(c: char) -> UnitSet {
    let set = UnitSet::of(match c {
        'd' | 'D' => &DIGITS,
        'w' | 'W' => &WORD,
        _ => &SPACE,
    });
    if c.is_ascii_uppercase() {
        set.inverted()
    } else {
        set
    }
}

/// Writes the parsed pattern in the syntax of the Rust engines.
struct Writer<'a> {
    out: String,
    ignore_case: bool,
    /// For `fancy-regex`, which has no ASCII word boundary and numbers the groups that are referred to.
    fancy: bool,
    names: &'a [(String, u32)],
    /// The capturing groups some reference names.
    referenced: HashSet<u32>,
    /// The number each written capturing group has in the output.
    numbers: HashMap<u32, u32>,
}

/// The index a reference names, when the group has opened before it.
fn target(node: &Node, names: &[(String, u32)]) -> Option<u32> {
    match node {
        Node::BackRef { index, started } => (index <= started).then_some(*index),
        Node::NamedRef { name, started } => names
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, index)| *index)
            .filter(|index| index <= started),
        _ => None,
    }
}

/// Visits every node, parents first, left to right.
fn walk<'n>(node: &'n Node, visit: &mut impl FnMut(&'n Node)) {
    visit(node);
    match node {
        Node::Group(body) | Node::Capture(_, body) => walk(body, visit),
        Node::Look { body, .. } | Node::Repeat { body, .. } => walk(body, visit),
        Node::Seq(items) | Node::Alt(items) => items.iter().for_each(|item| walk(item, visit)),
        _ => {}
    }
}

const WORD_CLASS: &str = "[0-9A-Z_a-z]";

impl Writer<'_> {
    fn push_unit(&mut self, unit: u16) {
        self.out
            .push_str(&format!("\\x{{{:X}}}", u32::from(unit_char(unit))));
    }

    fn push_set(&mut self, set: &UnitSet) {
        let ranges = set.ranges();
        if ranges.is_empty() {
            // matches nothing
            self.out.push_str("[^\\x{0}-\\x{10FFFF}]");
            return;
        }
        self.out.push('[');
        for (lo, hi) in ranges {
            // the surrogates lie elsewhere, so a range across them is written in pieces
            for (from, to) in [
                (lo, hi.min(0xD7FF)),
                (lo.max(0xD800), hi.min(0xDFFF)),
                (lo.max(0xE000), hi),
            ] {
                if from > to {
                    continue;
                }
                self.push_unit(from);
                if to > from {
                    self.out.push('-');
                    self.push_unit(to);
                }
            }
        }
        self.out.push(']');
    }

    fn write(&mut self, node: &Node) {
        match node {
            Node::Char(unit) => match case_variants(*unit).filter(|_| self.ignore_case) {
                Some(variants) => {
                    let mut set = UnitSet::new();
                    variants.iter().for_each(|variant| set.add(*variant));
                    self.push_set(&set);
                }
                None => self.push_unit(*unit),
            },
            Node::Class { set, negated } => {
                let closed = if self.ignore_case {
                    close_case(set)
                } else {
                    set.clone()
                };
                self.push_set(&if *negated { closed.inverted() } else { closed });
            }
            Node::Start => self.out.push_str("\\A"),
            Node::End => self.out.push_str("\\z"),
            Node::Boundary if self.fancy => self.out.push_str(&format!(
                "(?:(?<={WORD_CLASS})(?!{WORD_CLASS})|(?<!{WORD_CLASS})(?={WORD_CLASS}))"
            )),
            Node::NotBoundary if self.fancy => self.out.push_str(&format!(
                "(?:(?<={WORD_CLASS})(?={WORD_CLASS})|(?<!{WORD_CLASS})(?!{WORD_CLASS}))"
            )),
            Node::Boundary => self.out.push_str("(?-u:\\b)"),
            Node::NotBoundary => self.out.push_str("(?-u:\\B)"),
            Node::Group(body) => {
                self.out.push_str("(?:");
                self.write(body);
                self.out.push(')');
            }
            Node::Capture(index, body) => {
                if self.fancy && self.referenced.contains(index) {
                    let number = self.numbers.len() as u32 + 1;
                    self.numbers.insert(*index, number);
                    self.out.push('(');
                } else {
                    self.out.push_str("(?:");
                }
                self.write(body);
                self.out.push(')');
            }
            Node::Look {
                behind,
                negative,
                body,
            } => {
                self.out.push_str(match (behind, negative) {
                    (false, false) => "(?=",
                    (false, true) => "(?!",
                    (true, false) => "(?<=",
                    (true, true) => "(?<!",
                });
                self.write(body);
                self.out.push(')');
            }
            Node::BackRef { .. } | Node::NamedRef { .. } => {
                // a group that did not take part matches the empty string
                match target(node, self.names).and_then(|index| self.numbers.get(&index)) {
                    Some(number) => self.out.push_str(&format!("(?({number})\\{number}|)")),
                    None => self.out.push_str("(?:)"),
                }
            }
            Node::Seq(items) => items.iter().for_each(|item| self.write(item)),
            Node::Alt(items) => {
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push('|');
                    }
                    self.write(item);
                }
            }
            Node::Repeat {
                min,
                max,
                greedy,
                body,
            } => {
                self.out.push_str("(?:");
                self.write(body);
                self.out.push(')');
                match (*min, *max) {
                    (0, INFINITY) => self.out.push('*'),
                    (1, INFINITY) => self.out.push('+'),
                    (0, 1) => self.out.push('?'),
                    (min, INFINITY) => self.out.push_str(&format!("{{{min},}}")),
                    (min, max) => self.out.push_str(&format!("{{{min},{max}}}")),
                }
                if !greedy {
                    self.out.push('?');
                }
            }
        }
    }
}

enum Engine {
    Plain(regex::Regex),
    Fancy(Box<fancy_regex::Regex>),
}

/// A compiled JavaScript regular expression (see the module comment).
pub(super) struct JsRegExp {
    engine: Engine,
}

impl JsRegExp {
    /// `new RegExp(pattern, ignore_case ? "i" : "")`. `Err`: the message of the `SyntaxError` V8 throws,
    /// `Invalid regular expression: /<pattern>/<flags>: <reason>`.
    pub(super) fn new(pattern: &str, ignore_case: bool) -> Result<JsRegExp, String> {
        let invalid = |reason: &str| {
            format!(
                "Invalid regular expression: /{pattern}/{}: {reason}",
                if ignore_case { "i" } else { "" }
            )
        };
        let units: Vec<u16> = pattern.encode_utf16().collect();
        let mut parser = Parser::new(&units);
        let tree = parser.pattern().map_err(invalid)?;
        let names = std::mem::take(&mut parser.names);

        let mut unknown_name = false;
        let mut referenced: HashSet<u32> = HashSet::new();
        let mut captures: HashSet<u32> = HashSet::new();
        let mut fancy = false;
        walk(&tree, &mut |node| match node {
            Node::NamedRef { name, .. } if !names.iter().any(|(known, _)| known == name) => {
                unknown_name = true;
            }
            Node::BackRef { .. } | Node::NamedRef { .. } => {
                referenced.extend(target(node, &names));
            }
            Node::Capture(index, _) => {
                captures.insert(*index);
            }
            Node::Look { .. } => fancy = true,
            _ => {}
        });
        if unknown_name {
            return Err(invalid("Invalid named capture referenced"));
        }
        // a reference to a group the parser dropped matches the empty string, like any group that took no part
        referenced.retain(|index| captures.contains(index));
        fancy = fancy || !referenced.is_empty();

        let mut writer = Writer {
            out: String::new(),
            ignore_case,
            fancy,
            names: &names,
            referenced,
            numbers: HashMap::new(),
        };
        writer.write(&tree);
        let engine = if fancy {
            match fancy_regex::Regex::new(&writer.out) {
                Ok(regex) => Engine::Fancy(Box::new(regex)),
                Err(fancy_regex::Error::CompileError(
                    fancy_regex::CompileError::LookBehindNotConst,
                )) => {
                    return Err(invalid(
                        "Lookbehind of variable length is not supported by xpl",
                    ));
                }
                Err(_) => return Err(invalid("Regular expression too large")),
            }
        } else {
            match regex::Regex::new(&writer.out) {
                Ok(regex) => Engine::Plain(regex),
                Err(_) => return Err(invalid("Regular expression too large")),
            }
        };
        Ok(JsRegExp { engine })
    }

    /// The first match in `haystack`, as byte offsets.
    fn find(&self, haystack: &str) -> Option<(usize, usize)> {
        match &self.engine {
            Engine::Plain(regex) => regex.find(haystack).map(|m| (m.start(), m.end())),
            // an error is the backtracking limit: nothing found on this line
            Engine::Fancy(regex) => regex
                .find(haystack)
                .ok()
                .flatten()
                .map(|m| (m.start(), m.end())),
        }
    }

    /// `re.exec(text)`: the index and the length of the first match, in UTF-16 units.
    pub(super) fn exec(&self, text: &str) -> Option<(usize, usize)> {
        if text.is_ascii() {
            return self.find(text).map(|(start, end)| (start, end - start));
        }
        // one character per UTF-16 unit: a character outside the BMP becomes its two surrogates
        let units: std::borrow::Cow<'_, str> = if text.chars().all(|c| c.len_utf16() == 1) {
            text.into()
        } else {
            text.encode_utf16()
                .map(unit_char)
                .collect::<String>()
                .into()
        };
        let (start, end) = self.find(&units)?;
        let index = units[..start].chars().count();
        Some((index, units[start..end].chars().count()))
    }
}
