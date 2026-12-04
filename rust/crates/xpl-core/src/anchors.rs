//! Port of `packages/core/src/anchors.ts`.
//!
//! Anchors (ARCHITECTURE.md section 4.2): resolving stored anchors against an index and the current
//! file text, building stored anchors from what Claude writes (`AnchorInput`), and re-resolving a
//! whole explainer after the code changed.
//!
//! What differs from TypeScript in shape (PORTING.md, Decisions 21):
//!
//! - **Reading text.** `GetText` is a closure `Fn(&str) -> Option<String>`; `None` stands for both
//!   "returned undefined" and "threw". Every function takes a [`TextCache`] (TypeScript also accepts a bare
//!   `GetText` and wraps it; here the caller writes `TextCache::new(|file| ...)`), so there is no
//!   `to_text_cache`. A cache hands out [`SourceText`]: the text of a file with its lines.
//! - **Stored anchors are JSON.** `resolve_with`, `describe_anchor`, `collect_anchors` and
//!   `reresolve_explainer` run on explainers that nothing has checked yet, so an anchor is a `&Value` read
//!   field by field with JavaScript's rules (a truthy `symbol`, a `span` that is `null`, a whole number
//!   written `2.0`). The change record they take is the stored JSON too (`explainer.get("change")`).
//!   `make_anchor` returns a typed [`Anchor`]: `serde_json::to_value` gives what TypeScript stores.
//! - **Junk that TypeScript passes through.** A value of the wrong type in a place the result copies from
//!   cannot be copied into a typed result. A cached `resolved.range` that is not `{startLine, endLine}` in
//!   whole numbers still decides between `ok` and `moved` as in TypeScript, but where TypeScript would
//!   return that junk as the range, the port returns what it returns for an anchor with no cached range. A
//!   cached status that is none of the four reads as `drifted`. An id that is not a string is printed the
//!   way a template literal prints it. `provenance.userFields` that is not a list of strings reads as the
//!   strings in it. `describe_anchor` prints a `file` that is no text where TypeScript hands the value back.
//!   A line number too large for `i64` (`1e300`) counts as the largest one.
//! - **A `TypeError` is an `Err`** (Decisions 9). TypeScript throws one from `resolveWith`, and so from
//!   `reresolveExplainer`, for an anchor whose `file` is no text or whose `symbol` is no text:
//!   [`resolve_with`] and [`reresolve_explainer`] return `Result` with V8's message.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{json, Value};

use crate::change::{
    base_file_of, base_path_of, describe_no_base, short_sha, ChangeEnds, ChangedFileFields,
};
use crate::ids::{describe_symbol_candidate, DescribeCandidateOptions, SymbolHintFn};
use crate::index_model::{IndexModel, SymbolHint};
use crate::schema::{
    Anchor, AnchorAt, AnchorRole, AnchorStatus, Explainer, FilePath, Hash, IndexedFile,
    IndexedSymbol, Origin, Range, Resolved, Span, True,
};
use crate::string_enum;
use crate::text::{hash_normalized, hash_text, normalize_lines};
use crate::util::{
    arr, clone_json, is_js_whitespace, js_entries, js_integer, js_string, js_trim, js_truthy,
    json_stringify, set_field, str_field, utf16_len, utf16_slice, JsonMap,
};
use crate::Error;

/// Current text of a file, or `None` when it cannot be read.
///
/// A closure over whatever holds the files: `|file| std::fs::read_to_string(root.join(file)).ok()` in the
/// CLI, a lookup in a map in tests. Wrap it in a [`TextCache`] to use it.
pub type GetText<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// Text of a file at a commit (`git show <commit>:<path>`; `path` is root-relative), or `None` when it cannot be
/// read. Base anchors read the base commit of the change record through it. Called as `(commit, path)`.
pub type GetTextAt<'a> = dyn Fn(&str, &str) -> Option<String> + 'a;

/// The text of one file and its lines (`splitLines`), split once, on first use. What a [`TextCache`]
/// hands out where TypeScript returns `string` or `readonly string[]`.
///
/// Line positions are 0-based here, like array indices in TypeScript: `line(0)` is line 1 of the file.
#[derive(Debug)]
pub struct SourceText {
    text: String,
    table: OnceCell<LineTable>,
}

#[derive(Debug)]
struct LineTable {
    /// Byte range of each line in `text`, without its line break.
    bounds: Vec<(usize, usize)>,
}

impl SourceText {
    pub fn new(text: impl Into<String>) -> SourceText {
        SourceText {
            text: text.into(),
            table: OnceCell::new(),
        }
    }

    /// The whole text, as it was read.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    fn table(&self) -> &LineTable {
        self.table.get_or_init(|| {
            // `text.split(/\r?\n/)`
            let bytes = self.text.as_bytes();
            let mut bounds = Vec::new();
            let mut start = 0;
            for (at, byte) in bytes.iter().enumerate() {
                if *byte == b'\n' {
                    let end = if at > start && bytes[at - 1] == b'\r' {
                        at - 1
                    } else {
                        at
                    };
                    bounds.push((start, end));
                    start = at + 1;
                }
            }
            bounds.push((start, bytes.len()));
            LineTable { bounds }
        })
    }

    /// `lines.length`. A text that ends with a line break has an empty last line.
    pub fn line_count(&self) -> usize {
        self.table().bounds.len()
    }

    /// `lines[i]`.
    pub fn line(&self, i: usize) -> Option<&str> {
        let (start, end) = *self.table().bounds.get(i)?;
        Some(&self.text[start..end])
    }

    /// The lines in order.
    pub fn lines(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator + '_ {
        self.table()
            .bounds
            .iter()
            .map(|(start, end)| &self.text[*start..*end])
    }

    /// The positions `lines.slice(start, end)` covers: JavaScript's rules (a negative index counts from the
    /// end, both are clamped).
    fn slice_bounds(&self, start: i64, end: i64) -> (usize, usize) {
        let len = self.line_count() as i64;
        let clamp = |at: i64| {
            if at < 0 {
                len.saturating_add(at).max(0)
            } else {
                at.min(len)
            }
        };
        let from = clamp(start);
        (from as usize, clamp(end).max(from) as usize)
    }

    /// `lines.slice(start, end)`.
    pub fn slice(&self, start: i64, end: i64) -> Vec<&str> {
        let (from, to) = self.slice_bounds(start, end);
        self.table().bounds[from..to]
            .iter()
            .map(|(start, end)| &self.text[*start..*end])
            .collect()
    }

    /// `lines.slice(start, end).join("\n")`. Borrowed when the text has no carriage return.
    pub fn join(&self, start: i64, end: i64) -> Cow<'_, str> {
        let (from, to) = self.slice_bounds(start, end);
        if from == to {
            return Cow::Borrowed("");
        }
        let bounds = &self.table().bounds;
        if !self.text.contains('\r') {
            return Cow::Borrowed(&self.text[bounds[from].0..bounds[to - 1].1]);
        }
        Cow::Owned(self.slice(start, end).join("\n"))
    }

    /// `hashText(lines.slice(start, end).join("\n"))`.
    pub fn hash_lines(&self, start: i64, end: i64) -> Hash {
        match self.join(start, end) {
            // LF only: `hashText` would split and join it into the same text
            Cow::Borrowed(text) => hash_normalized(text),
            Cow::Owned(text) => hash_text(&text),
        }
    }
}

/// Memoises `get_text` and the line split of each file. Every function that reads source text takes one;
/// batch callers (CLI commands) share one across calls. With a `GetTextAt`, it also reads files at a commit
/// (what base anchors need); without one, base anchors cannot be checked.
///
/// A file that cannot be read is remembered as unreadable: the reader is asked once per file. Not `Sync`
/// (it is a cache behind a shared reference): build one per thread.
///
/// ```
/// use xpl_core::TextCache;
/// let texts = TextCache::new(|file| (file == "a.txt").then(|| "one\ntwo\n".to_string()));
/// assert_eq!(texts.lines("a.txt").map(|text| text.line_count()), Some(3));
/// assert!(texts.text("missing.txt").is_none());
/// ```
pub struct TextCache<'a> {
    get_text: Box<GetText<'a>>,
    get_text_at: Option<Box<GetTextAt<'a>>>,
    texts: RefCell<HashMap<FilePath, Option<Rc<SourceText>>>>,
    at_texts: RefCell<HashMap<String, Option<Rc<SourceText>>>>,
}

impl<'a> TextCache<'a> {
    /// A cache over the current files. Base anchors cannot be checked with it.
    pub fn new(get_text: impl Fn(&str) -> Option<String> + 'a) -> TextCache<'a> {
        TextCache {
            get_text: Box::new(get_text),
            get_text_at: None,
            texts: RefCell::new(HashMap::new()),
            at_texts: RefCell::new(HashMap::new()),
        }
    }

    /// A cache over the current files and the files of other commits (`get_text_at(commit, path)`).
    pub fn with_text_at(
        get_text: impl Fn(&str) -> Option<String> + 'a,
        get_text_at: impl Fn(&str, &str) -> Option<String> + 'a,
    ) -> TextCache<'a> {
        TextCache {
            get_text_at: Some(Box::new(get_text_at)),
            ..TextCache::new(get_text)
        }
    }

    /// Text of `path` at `commit`, cached; `None` when there is no reader or it cannot be read.
    pub fn text_at(&self, commit: &str, path: &str) -> Option<Rc<SourceText>> {
        let key = format!("{commit}\0{path}");
        if let Some(known) = self.at_texts.borrow().get(&key) {
            return known.clone();
        }
        let text = self
            .get_text_at
            .as_ref()
            .and_then(|get_text_at| get_text_at(commit, path))
            .map(|text| Rc::new(SourceText::new(text)));
        self.at_texts.borrow_mut().insert(key, text.clone());
        text
    }

    /// The same as [`TextCache::text_at`]: a [`SourceText`] is both the text and its lines.
    pub fn lines_at(&self, commit: &str, path: &str) -> Option<Rc<SourceText>> {
        self.text_at(commit, path)
    }

    /// Text of `file`, cached; `None` when it cannot be read (deleted since indexing, ...).
    pub fn text(&self, file: &str) -> Option<Rc<SourceText>> {
        if let Some(known) = self.texts.borrow().get(file) {
            return known.clone();
        }
        let text = (self.get_text)(file).map(|text| Rc::new(SourceText::new(text)));
        self.texts
            .borrow_mut()
            .insert(file.to_string(), text.clone());
        text
    }

    /// The same as [`TextCache::text`]: a [`SourceText`] is both the text and its lines.
    pub fn lines(&self, file: &str) -> Option<Rc<SourceText>> {
        self.text(file)
    }
}

pub const ANCHOR_ROLES: [AnchorRole; 5] = [
    AnchorRole::Definition,
    AnchorRole::CallSite,
    AnchorRole::Usage,
    AnchorRole::Config,
    AnchorRole::Test,
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedAnchor {
    pub status: AnchorStatus,
    /// Where the anchor is now (lines; symbol ranges keep their columns). For `missing`: the previous range, else 0-0.
    pub range: Range,
    /// Set when the span had to be re-found by content (status `moved`): the new offsets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// Hash of the text now at `range` (`""` when `missing`).
    pub hash: Hash,
    /// Why the anchor is `drifted` or `missing` (or what was not checkable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// How a template literal prints a field that may be absent or of any type.
fn text_of(value: Option<&Value>) -> Cow<'_, str> {
    match value {
        None => Cow::Borrowed("undefined"),
        Some(Value::String(text)) => Cow::Borrowed(text),
        Some(other) => Cow::Owned(js_string(Some(other))),
    }
}

/// Human-readable location of an anchor: `src/runner.ts#Runner.dispatch +34..36`; a base anchor (the code before
/// the change) is `src/runner.ts@base +40..42`.
///
/// `anchor` is a stored anchor, or any object with `file`, `symbol?`, `span?` and `at?` (the `anchor` of a
/// [`DriftedAnchor`]). [`describe_anchor_parts`] takes the same as separate values.
pub fn describe_anchor(anchor: &Value) -> String {
    let file = text_of(anchor.get("file"));
    let symbol = anchor
        .get("symbol")
        .filter(|symbol| js_truthy(Some(symbol)));
    let place = if str_field(anchor, "at") == Some("base") {
        format!("{file}@base")
    } else if let Some(symbol) = symbol {
        format!("{file}#{}", text_of(Some(symbol)))
    } else {
        file.into_owned()
    };
    match anchor.get("span").filter(|span| js_truthy(Some(span))) {
        Some(span) => format!(
            "{place} +{}..{}",
            text_of(span.get("from")),
            text_of(span.get("to"))
        ),
        None => place,
    }
}

/// [`describe_anchor`] for an anchor that is not JSON: the fields one by one.
pub fn describe_anchor_parts(
    file: &str,
    symbol: Option<&str>,
    span: Option<Span>,
    at_base: bool,
) -> String {
    let place = match symbol.filter(|symbol| !symbol.is_empty()) {
        _ if at_base => format!("{file}@base"),
        Some(symbol) => format!("{file}#{symbol}"),
        None => file.to_string(),
    };
    match span {
        Some(span) => format!("{place} +{}..{}", span.from, span.to),
        None => place,
    }
}

/// Is this a base anchor (it points at the code before the change)?
pub fn is_base_anchor(anchor: &Value) -> bool {
    str_field(anchor, "at") == Some("base")
}

/// `!change`: a change record that is absent, or `null` and the like.
fn present(change: Option<&Value>) -> Option<&Value> {
    change.filter(|change| js_truthy(Some(change)))
}

/// The lines of the base version of a changed file (`file`: its path, or the old path of a renamed file), read at
/// the base commit of the change record; `None` when the file has no base version or it cannot be read.
pub fn base_lines(
    texts: &TextCache<'_>,
    change: Option<&Value>,
    file: &str,
) -> Option<Rc<SourceText>> {
    let change = present(change)?;
    let changed = base_file_of(Some(change), file)?;
    texts.lines_at(change.base(), base_path_of(changed))
}

/// `isSpan`: `{from, to}` in whole numbers with `0 <= from <= to`.
fn span_of(span: &Value) -> Option<Span> {
    if !span.is_object() {
        return None;
    }
    let from = js_integer(span.get("from")?)?;
    let to = js_integer(span.get("to")?)?;
    (from >= 0 && to >= from).then_some(Span { from, to })
}

/// A stored range read loosely: whole-number `startLine` and `endLine`, columns when they are whole numbers.
fn loose_range(range: &Value) -> Option<Range> {
    Some(Range {
        start_line: js_integer(range.get("startLine")?)?,
        start_col: range.get("startCol").and_then(js_integer),
        end_line: js_integer(range.get("endLine")?)?,
        end_col: range.get("endCol").and_then(js_integer),
    })
}

/// `anchor.resolved?.range`.
enum Prev<'a> {
    None,
    Range(Range),
    /// Something else than a range (a hand-edited cache).
    Junk(&'a Value),
}

impl<'a> Prev<'a> {
    fn of(anchor: &'a Value) -> Prev<'a> {
        match anchor
            .get("resolved")
            .and_then(|resolved| resolved.get("range"))
        {
            None | Some(Value::Null) => Prev::None,
            Some(range) => loose_range(range).map_or(Prev::Junk(range), Prev::Range),
        }
    }

    /// `prev ?? fallback`.
    fn or(&self, fallback: Range) -> Range {
        match self {
            Prev::Range(range) => *range,
            _ => fallback,
        }
    }

    /// `prev && !sameLines(prev, range) ? "moved" : "ok"`.
    fn status_at(&self, range: &Range) -> AnchorStatus {
        let same =
            |line: Option<&Value>, now: i64| line.and_then(Value::as_f64) == Some(now as f64);
        let moved = match self {
            Prev::None => false,
            Prev::Range(prev) => {
                prev.start_line != range.start_line || prev.end_line != range.end_line
            }
            Prev::Junk(prev) => {
                js_truthy(Some(prev))
                    && !(same(prev.get("startLine"), range.start_line)
                        && same(prev.get("endLine"), range.end_line))
            }
        };
        if moved {
            AnchorStatus::Moved
        } else {
            AnchorStatus::Ok
        }
    }
}

/// `anchor.resolved`, when there is one: its status and range.
fn cached_resolution(anchor: &Value, fallback: Range) -> Option<(&Value, AnchorStatus, Range)> {
    let cached = anchor
        .get("resolved")
        .filter(|cached| js_truthy(Some(cached)))?;
    let status = str_field(cached, "status")
        .and_then(AnchorStatus::parse)
        .unwrap_or(AnchorStatus::Drifted);
    let range = cached
        .get("range")
        .and_then(loose_range)
        .unwrap_or(fallback);
    Some((cached, status, range))
}

// ─── Resolution ─────────────────────────────────────────────────────────────────────────────────

/// Resolves a stored anchor against the index and the current text (section 4.2):
///
/// 1. File or symbol not in the index: `missing`.
/// 2. Region = the symbol's range or the whole file. Without a span the current text's hash
///    is compared with `anchor.hash`: equal is `ok` (or `moved` when the region is not where
///    `anchor.resolved.range` says), different is `drifted`.
/// 3. With a span, the lines at `region start + span` are hashed. Equal: `ok`/`moved`. Otherwise the
///    region is searched for exact text in windows of the same length, nearest to the expected position first. A hit
///    is `moved` (new `range` and `span`); no hit is `drifted` at the expected range.
///
/// When current text is unavailable, whole anchors are drifted rather than declared verified.
/// Span anchors retain their cached resolution with a reason saying the text was unavailable.
///
/// The same function as [`resolve_with`]: TypeScript's `resolveAnchor` only wraps its arguments.
pub fn resolve_anchor(
    anchor: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    change: Option<&Value>,
) -> Result<ResolvedAnchor, Error> {
    resolve_with(anchor, index, texts, change)
}

/// Resolves a stored anchor (see [`resolve_anchor`]). A base anchor (`at: "base"`) resolves against the base
/// version of its file in `change` (see `resolve_base`). `change` is `explainer.get("change")`.
///
/// `Err` is the `TypeError` TypeScript throws for an anchor of the current code whose `file` is no text, or
/// whose `symbol` is neither text nor, when printed, the path of a symbol of that file (PORTING.md,
/// Decisions 9). `validate` reports such an anchor before it resolves it; `reresolve_explainer` and the CLI
/// commands that resolve one anchor do not. An anchor with a text `file` and a `symbol` that is text or
/// absent never fails.
pub fn resolve_with(
    anchor: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    change: Option<&Value>,
) -> Result<ResolvedAnchor, Error> {
    if is_base_anchor(anchor) {
        return Ok(resolve_base(anchor, change, texts));
    }
    resolve_head(anchor, index, texts)
}

/// `resolve_with` for an anchor of the current code.
fn resolve_head(
    anchor: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
) -> Result<ResolvedAnchor, Error> {
    // `index.file(anchor.file)` finds nothing for a value that is no text, and `suggestFiles` then calls
    // `input.replace` on it
    let file_text = match anchor.get("file") {
        Some(Value::String(file)) => file.as_str(),
        None => {
            return Err(Error::new(
                "Cannot read properties of undefined (reading 'replace')",
            ))
        }
        Some(Value::Null) => {
            return Err(Error::new(
                "Cannot read properties of null (reading 'replace')",
            ))
        }
        Some(_) => return Err(Error::new("input.replace is not a function")),
    };
    resolve_in_file(anchor, index, texts, file_text)
}

/// `resolve_with` once the anchor is known to be of the current code and to name its file with text.
fn resolve_in_file(
    anchor: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    file_text: &str,
) -> Result<ResolvedAnchor, Error> {
    let prev = Prev::of(anchor);
    let missing = |reason: String| ResolvedAnchor {
        status: AnchorStatus::Missing,
        range: prev.or(Range::lines(0, 0)),
        span: None,
        hash: String::new(),
        reason: Some(reason),
    };

    let Some(file) = index.file(file_text) else {
        let hint = index.suggest_files(file_text, 3);
        return Ok(missing(format!(
            "file {file_text} is not in the index{}",
            if hint.is_empty() {
                String::new()
            } else {
                format!(". Did you mean: {}?", hint.join(", "))
            }
        )));
    };
    let mut symbol: Option<&IndexedSymbol> = None;
    if let Some(path) = anchor
        .get("symbol")
        .filter(|symbol| js_truthy(Some(symbol)))
    {
        // `symbolAt` looks the symbol up by the text a template literal makes of it
        symbol = index.symbol_at(&file.path, &text_of(Some(path)));
        if symbol.is_none() {
            return match path {
                Value::String(_) => Ok(missing(describe_vanished(anchor, index, texts, file))),
                // `suggestSymbols` takes the last segment of the path: `path.slice(path.lastIndexOf(".") + 1)
                // .replace(...)`. A list has `lastIndexOf` and `slice`, and its slice has no `replace`
                Value::Array(_) => Err(Error::new("path.slice(...).replace is not a function")),
                _ => Err(Error::new("path.lastIndexOf is not a function")),
            };
        }
    }
    Ok(resolve_region(anchor, texts, file, symbol))
}

/// `resolve_with` once the file and the symbol of the anchor are found: the region is the symbol's range or
/// the whole file.
fn resolve_region(
    anchor: &Value,
    texts: &TextCache<'_>,
    file: &IndexedFile,
    symbol: Option<&IndexedSymbol>,
) -> ResolvedAnchor {
    let file_text = file.path.as_str();
    let prev = Prev::of(anchor);
    let missing = |reason: String| ResolvedAnchor {
        status: AnchorStatus::Missing,
        range: prev.or(Range::lines(0, 0)),
        span: None,
        hash: String::new(),
        reason: Some(reason),
    };
    let region = symbol.map_or(Range::lines(1, file.lines), |symbol| symbol.range);
    let base = region.start_line;
    let found = |status: AnchorStatus, range: Range, hash: Hash| ResolvedAnchor {
        status,
        range,
        span: None,
        hash,
        reason: None,
    };

    let Some(hash) = str_field(anchor, "hash").filter(|hash| hash.starts_with("sha256-v2:")) else {
        return ResolvedAnchor {
            status: AnchorStatus::Drifted,
            range: prev.or(region),
            span: None,
            hash: symbol.map_or(&file.hash, |symbol| &symbol.hash).clone(),
            reason: Some(
                "legacy whitespace-insensitive hash cannot verify source changes; reindex and re-explain this anchor"
                    .to_string(),
            ),
        };
    };

    let Some(span_value) = anchor.get("span").filter(|span| !span.is_null()) else {
        let Some(lines) = texts.lines(&file.path) else {
            return ResolvedAnchor {
                status: AnchorStatus::Drifted,
                range: prev.or(region),
                span: None,
                hash: hash.to_string(),
                reason: Some(format!(
                    "cannot read {file_text} to verify its current text"
                )),
            };
        };
        let current = if symbol.is_some() {
            hash_of(&lines, &region)
        } else {
            lines.hash_lines(0, i64::MAX)
        };
        if current != hash {
            return ResolvedAnchor {
                status: AnchorStatus::Drifted,
                range: region,
                span: None,
                reason: Some(format!(
                    "text of {} changed (expected {hash}, now {current})",
                    describe_anchor(anchor)
                )),
                hash: current,
            };
        }
        return found(prev.status_at(&region), region, current);
    };

    let Some(span) = span_of(span_value) else {
        return missing(format!(
            "invalid span {} (need integers 0 <= from <= to)",
            json_stringify(span_value)
        ));
    };
    let expected = clamp_range(
        &Range::lines(base.saturating_add(span.from), base.saturating_add(span.to)),
        &region,
    );
    let Some(lines) = texts.lines(&file.path) else {
        return match cached_resolution(anchor, expected) {
            Some((_, status, range)) => ResolvedAnchor {
                status,
                range,
                span: None,
                hash: hash.to_string(),
                reason: Some("file text unavailable; kept the cached resolution".to_string()),
            },
            None => ResolvedAnchor {
                status: AnchorStatus::Drifted,
                range: expected,
                span: None,
                hash: String::new(),
                reason: Some(format!(
                    "text of {file_text} unavailable, cannot verify the span"
                )),
            },
        };
    };

    let current_hash = hash_of(&lines, &expected);
    if current_hash == hash {
        return found(prev.status_at(&expected), expected, current_hash);
    }
    let raw_len = (span.to - span.from).saturating_add(1);
    if let Some((start, end)) = search_span(&lines, &region, &expected, raw_len, hash) {
        return ResolvedAnchor {
            status: AnchorStatus::Moved,
            range: Range::lines(start, end),
            span: Some(Span {
                from: start - base,
                to: end - base,
            }),
            hash: hash.to_string(),
            reason: None,
        };
    }
    ResolvedAnchor {
        status: AnchorStatus::Drifted,
        range: expected,
        span: None,
        reason: Some(format!(
            "text of {} changed and was not found elsewhere in {} (expected {hash}, now {current_hash})",
            describe_anchor(anchor),
            match symbol {
                Some(_) => format!("{file_text}#{}", text_of(anchor.get("symbol"))),
                None => file_text.to_string(),
            }
        )),
        hash: current_hash,
    }
}

/// Why a base anchor cannot be used without a change record.
pub const NO_CHANGE_RECORD: &str = "this explainer has no change record, so there is no code \"before\" to point at: run `xpl change <name> <base>..<head>` first, or drop \"at\"";

/// Resolves a base anchor: the same rules as a file-relative span anchor (section 4.2), against the base version of
/// its file (`texts.lines_at(change.base, ...)`). The base code does not change, but the record can (`xpl change`
/// again with another base): then the span is searched for by its text, and is `moved` or `drifted`. No change
/// record, or a file without a base version: `missing`. When the base text cannot be read (no git), the cached
/// resolution is kept if it was made for the same base commit.
fn resolve_base(anchor: &Value, change: Option<&Value>, texts: &TextCache<'_>) -> ResolvedAnchor {
    let prev = Prev::of(anchor);
    let missing = |reason: String| ResolvedAnchor {
        status: AnchorStatus::Missing,
        range: prev.or(Range::lines(0, 0)),
        span: None,
        hash: String::new(),
        reason: Some(reason),
    };
    let Some(change) = present(change) else {
        return missing(NO_CHANGE_RECORD.to_string());
    };
    if str_field(anchor, "symbol").is_some_and(|symbol| !symbol.is_empty()) {
        return missing(BASE_SYMBOL.to_string());
    }
    let file_text = text_of(anchor.get("file"));
    let Some(changed) = str_field(anchor, "file").and_then(|file| base_file_of(Some(change), file))
    else {
        return missing(describe_no_base(change, &file_text));
    };
    let base_path = base_path_of(changed);
    let Some(lines) = texts.lines_at(change.base(), base_path) else {
        let cached = cached_resolution(anchor, Range::lines(1, 1)).filter(|(cached, _, _)| {
            let commit = str_field(cached, "commit");
            commit.is_some() && commit == str_field(change, "base")
        });
        if let Some((_, status, range)) = cached {
            return ResolvedAnchor {
                status,
                range,
                span: None,
                hash: text_of(anchor.get("hash")).into_owned(),
                reason: Some(
                    "the code before the change cannot be read here (no git); kept the cached resolution"
                        .to_string(),
                ),
            };
        }
        return ResolvedAnchor {
            status: AnchorStatus::Drifted,
            range: prev.or(Range::lines(1, 1)),
            span: None,
            hash: String::new(),
            reason: Some(format!(
                "cannot read {base_path} at the base commit {} (git show failed); cannot verify the span",
                short_sha(change.base())
            )),
        };
    };
    let region = Range::lines(1, (lines.line_count() as i64).max(1));
    let Some(hash) = str_field(anchor, "hash").filter(|hash| hash.starts_with("sha256-v2:")) else {
        return ResolvedAnchor {
            status: AnchorStatus::Drifted,
            range: prev.or(region),
            span: None,
            hash: hash_of(&lines, &region),
            reason: Some(
                "the anchor has no current hash; rebuild it with find or span".to_string(),
            ),
        };
    };
    let Some(span_value) = anchor.get("span").filter(|span| !span.is_null()) else {
        let current = hash_of(&lines, &region);
        return if current == hash {
            ResolvedAnchor {
                status: prev.status_at(&region),
                range: region,
                span: None,
                hash: current,
                reason: None,
            }
        } else {
            ResolvedAnchor {
                status: AnchorStatus::Drifted,
                range: region,
                span: None,
                hash: current,
                reason: Some(format!(
                    "the base version of {file_text} is not the one this anchor was made from (the change record was written again)"
                )),
            }
        };
    };
    let Some(span) = span_of(span_value) else {
        return missing(format!(
            "invalid span {} (need integers 0 <= from <= to)",
            json_stringify(span_value)
        ));
    };
    let expected = clamp_range(
        &Range::lines(span.from.saturating_add(1), span.to.saturating_add(1)),
        &region,
    );
    let current_hash = hash_of(&lines, &expected);
    if current_hash == hash {
        return ResolvedAnchor {
            status: prev.status_at(&expected),
            range: expected,
            span: None,
            hash: current_hash,
            reason: None,
        };
    }
    let raw_len = (span.to - span.from).saturating_add(1);
    if let Some((start, end)) = search_span(&lines, &region, &expected, raw_len, hash) {
        return ResolvedAnchor {
            status: AnchorStatus::Moved,
            range: Range::lines(start, end),
            span: Some(Span {
                from: start - 1,
                to: end - 1,
            }),
            hash: hash.to_string(),
            reason: None,
        };
    }
    ResolvedAnchor {
        status: AnchorStatus::Drifted,
        range: expected,
        span: None,
        hash: current_hash,
        reason: Some(format!(
            "text of {} is not in the base version of {file_text} at {} (the change record was written again with another base?)",
            describe_anchor(anchor),
            short_sha(change.base())
        )),
    }
}

const BASE_SYMBOL: &str = "a base anchor cannot name a symbol: only the head is indexed. Use \"find\" (text that occurs once in the base file) or a \"span\" counted from line 1 of the base file (`xpl show --at base <path>` prints the offsets)";

/// The number of lines of a stored range (`None` for a missing or malformed one).
fn range_lines(range: Option<&Value>) -> Option<i64> {
    let range = range.filter(|range| js_truthy(Some(range)))?;
    let start = js_integer(range.get("startLine")?)?;
    let end = js_integer(range.get("endLine")?)?;
    (end >= start).then(|| (end - start).saturating_add(1))
}

/// `anchor.resolved?.range`, as it is stored.
fn stored_range(anchor: &Value) -> Option<&Value> {
    anchor
        .get("resolved")
        .and_then(|resolved| resolved.get("range"))
}

/// What the anchor remembers of the symbol that is gone: its size and text, when it pointed at all of it.
fn vanished_hint(anchor: &Value) -> SymbolHint {
    if anchor.get("span").is_some_and(|span| !span.is_null()) {
        return SymbolHint::default();
    }
    SymbolHint {
        kind: None,
        lines: range_lines(stored_range(anchor)),
        hash: str_field(anchor, "hash")
            .filter(|hash| !hash.is_empty())
            .map(str::to_string),
    }
}

fn candidate(symbol: &IndexedSymbol, extra: Option<&str>) -> String {
    describe_symbol_candidate(
        &symbol.file,
        &symbol.path,
        DescribeCandidateOptions {
            anchor: true,
            extra,
        },
    )
}

/// Why an anchor's symbol is missing, with where it may have gone: for a span anchor, the symbol whose text
/// now contains the anchored lines (found by content: a renamed method keeps its body); then the likeliest
/// candidates of `suggest_symbols`. Every candidate is spelled as an id and as anchor fields.
fn describe_vanished(
    anchor: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    file: &IndexedFile,
) -> String {
    let symbol_text = text_of(anchor.get("symbol"));
    let mut text = format!("symbol {symbol_text} is not in {}", file.path);
    let mut moved: Option<&IndexedSymbol> = None;
    let span = anchor.get("span").and_then(span_of);
    if let (Some(span), Some(hash)) = (span, str_field(anchor, "hash")) {
        if let Some(lines) = texts.lines(&file.path) {
            let raw_len = (span.to - span.from).saturating_add(1);
            // `prev ?? { startLine: 1, endLine: rawLen }`: only where it starts is used. A cached range that
            // is no range gives TypeScript nothing to search from.
            let expected = match stored_range(anchor) {
                None | Some(Value::Null) => Some(1),
                Some(prev) => prev.get("startLine").and_then(js_integer),
            };
            let region = Range::lines(1, (lines.line_count() as i64).min(file.lines));
            let hit = expected.and_then(|start| {
                search_span(&lines, &region, &Range::lines(start, start), raw_len, hash)
            });
            if let Some((start, end)) = hit {
                if let Some(holder) = index
                    .innermost_symbol_at(&file.path, start)
                    .filter(|holder| end <= holder.range.end_line)
                {
                    moved = Some(holder);
                    let from = start - holder.range.start_line;
                    let to = end - holder.range.start_line;
                    text.push_str(&format!(
                        "; the anchored lines now sit in {}",
                        candidate(holder, Some(&format!(", span: {{from: {from}, to: {to}}}")))
                    ));
                }
            }
        }
    }
    let wanted = match anchor.get("symbol") {
        None | Some(Value::Null) => Cow::Borrowed(""),
        other => text_of(other),
    };
    let candidates: Vec<String> = index
        .suggest_symbols(&file.path, &wanted, 4, &vanished_hint(anchor))
        .into_iter()
        .filter(|sym| moved.is_none_or(|moved| sym.id != moved.id))
        .take(3)
        .map(|sym| candidate(sym, None))
        .collect();
    if !candidates.is_empty() {
        text.push_str(&format!(
            "{} {}?",
            if moved.is_some() {
                "; or"
            } else {
                ". Did you mean:"
            },
            candidates.join(", ")
        ));
    }
    text
}

fn clamp_range(range: &Range, region: &Range) -> Range {
    let start_line = range.start_line.max(region.start_line).min(region.end_line);
    let end_line = range.end_line.max(start_line).min(region.end_line);
    Range::lines(start_line, end_line)
}

fn hash_of(lines: &SourceText, range: &Range) -> Hash {
    lines.hash_lines(range.start_line.saturating_sub(1).max(0), range.end_line)
}

/// Integers in `[lo, hi]` ordered by distance to `center`; the lower one first on ties.
fn by_distance(center: i64, lo: i64, hi: i64) -> Box<dyn Iterator<Item = i64>> {
    if center <= lo {
        return Box::new(lo..=hi);
    }
    if center >= hi {
        return Box::new((lo..=hi).rev());
    }
    let reach = (center - lo).max(hi - center);
    Box::new(
        std::iter::once(center).chain((1..=reach).flat_map(move |d| {
            [
                Some(center - d).filter(|x| *x >= lo),
                Some(center + d).filter(|x| *x <= hi),
            ]
            .into_iter()
            .flatten()
        })),
    )
}

/// Re-find an unchanged span at new lines; internal whitespace changes are drift.
fn search_span(
    lines: &SourceText,
    region: &Range,
    expected: &Range,
    raw_len: i64,
    target: &str,
) -> Option<(i64, i64)> {
    let first = region.start_line.max(1);
    let last = (lines.line_count() as i64).min(region.end_line);
    let max_start = last.saturating_sub(raw_len).saturating_add(1);
    if max_start < first {
        return None;
    }
    by_distance(expected.start_line, first, max_start)
        .map(|start| (start, start + raw_len - 1))
        .find(|(start, end)| lines.hash_lines(start - 1, *end) == target)
}

// ─── Building anchors ───────────────────────────────────────────────────────────────────────────

/// `Ok`: the stored anchor. `Err`: what is wrong with the input, for the model that wrote it (TypeScript's
/// `{ ok: true, anchor } | { ok: false, error }`).
pub type MakeAnchorResult = Result<Anchor, String>;

#[derive(Clone, Copy, Default)]
pub struct MakeAnchorOptions<'a> {
    /// What is known about a symbol that is not in the index (the explainer's stored anchors remember the
    /// size of a symbol that was renamed): steers the "did you mean" candidates.
    pub symbol_hint: Option<SymbolHintFn<'a>>,
    /// The explainer's change record (`explainer.get("change")`): what a base anchor (`at: "base"`) resolves against.
    pub change: Option<&'a Value>,
}

const INPUT_KEYS: [&str; 8] = [
    "file", "symbol", "role", "span", "find", "hash", "resolved", "at",
];

fn role_names() -> String {
    ANCHOR_ROLES
        .iter()
        .map(|role| role.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The checked fields of an `AnchorInput`.
struct Input<'a> {
    file: &'a str,
    symbol: Option<&'a str>,
    role: AnchorRole,
    span: Option<Span>,
    /// The span as the input wrote it, to print: a number too large for `i64` (`1e300`) keeps its text.
    span_text: Option<String>,
    find: Option<&'a str>,
    hash: Option<&'a str>,
}

impl Input<'_> {
    /// `${span.from}..${span.to}` for a message.
    fn span_text(&self, span: Span) -> String {
        match &self.span_text {
            Some(text) => text.clone(),
            None => format!("{}..{}", span.from, span.to),
        }
    }
}

/// Turns an `AnchorInput` (what Claude writes) into a stored `Anchor`: validates the file and symbol
/// against the index (errors suggest candidates), converts `find` to a span, checks the span lies
/// inside the symbol (or file), computes the hash, and sets `resolved` with status `ok`.
///
/// `find` must occur exactly once in the symbol (or file). It is matched exactly first; when there is
/// no exact match, again with runs of whitespace collapsed to one space on both sides. Zero or several
/// matches are errors that say which. A `hash` on the input must equal the current hash, otherwise the
/// draft is stale and the anchor is rejected.
///
/// `input` is the JSON as written: it is checked here, field by field.
pub fn make_anchor(
    input: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    opts: &MakeAnchorOptions<'_>,
) -> MakeAnchorResult {
    let Some(record) = input.as_object() else {
        return Err("anchor must be an object like {file, symbol?, span?|find?, role}".to_string());
    };
    // JSON written by a model often has null for "not given"; treat it like an absent field.
    let given = |key: &str, value: &Value| !value.is_null() || key == "file" || key == "role";
    for (key, value) in js_entries(record) {
        if given(key, value) && !INPUT_KEYS.contains(&key.as_str()) {
            return Err(format!(
                "unknown anchor field \"{key}\" (allowed: file, symbol, span, find, role, at, hash)"
            ));
        }
    }
    let field = |key: &str| record.get(key).filter(|value| given(key, value));
    let at = field("at");
    if let Some(at) = at.filter(|at| at.as_str() != Some("base")) {
        return Err(format!(
            "anchor.at must be \"base\" (the code before the change) or left out (the current code); got {}",
            json_stringify(at)
        ));
    }
    let Some(file) = field("file")
        .and_then(Value::as_str)
        .filter(|file| !file.is_empty())
    else {
        return Err("anchor.file must be a repo-relative path string".to_string());
    };
    let Some(role) = field("role")
        .and_then(Value::as_str)
        .and_then(AnchorRole::parse)
    else {
        return Err(format!(
            "anchor.role must be one of {}{}",
            role_names(),
            match field("role") {
                None => " (missing)".to_string(),
                Some(role) => format!(" (got {})", json_stringify(role)),
            }
        ));
    };
    let text_field = |key: &str, error: &str| match field(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(error.to_string()),
    };
    let symbol = text_field(
        "symbol",
        "anchor.symbol must be a symbol path string like \"Runner.dispatch\"",
    )?;
    let find = text_field("find", "anchor.find must be a string")?;
    let hash = text_field("hash", "anchor.hash must be a string")?;
    let span = match field("span") {
        None => None,
        Some(span) => Some(span_of(span).ok_or_else(|| {
            format!(
                "anchor.span must be {{from, to}}: integers with 0 <= from <= to (got {})",
                json_stringify(span)
            )
        })?),
    };
    if span.is_some() && find.is_some() {
        return Err("anchor has both span and find; give exactly one of them".to_string());
    }
    let input = Input {
        file,
        symbol,
        role,
        span,
        span_text: field("span").filter(|_| span.is_some()).map(|span| {
            format!(
                "{}..{}",
                js_string(span.get("from")),
                js_string(span.get("to"))
            )
        }),
        find,
        hash,
    };
    if at.is_some() {
        return make_base_anchor(&input, texts, opts.change);
    }

    let Some(file) = index.file(input.file) else {
        let hint = index.suggest_files(input.file, 5);
        return Err(format!(
            "file \"{}\" is not in the index{}",
            input.file,
            if hint.is_empty() {
                String::new()
            } else {
                format!(". Did you mean: {}?", hint.join(", "))
            }
        ));
    };

    let symbol_path = input.symbol.filter(|symbol| !symbol.is_empty());
    let mut symbol: Option<&IndexedSymbol> = None;
    if let Some(symbol_path) = symbol_path {
        symbol = index.symbol_at(input.file, symbol_path);
        if symbol.is_none() {
            let known = opts
                .symbol_hint
                .and_then(|symbol_hint| symbol_hint(input.file, symbol_path))
                .unwrap_or_default();
            let hint = index.suggest_symbols(input.file, symbol_path, 3, &known);
            let mistaken = match symbol_path
                .strip_prefix(input.file)
                .and_then(|rest| rest.strip_prefix('#'))
            {
                Some(inside) => format!(
                    " The symbol is the path inside the file, without the file part: \"{inside}\"."
                ),
                None => String::new(),
            };
            return Err(format!(
                "symbol \"{symbol_path}\" not found in {}.{mistaken}{}",
                input.file,
                if hint.is_empty() {
                    " Use `xpl outline` to list the symbols of the file.".to_string()
                } else {
                    format!(
                        " Did you mean: {}?",
                        hint.iter()
                            .map(|sym| candidate(sym, None))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            ));
        }
    }

    // Spans depend on indexed line positions too. Hashing current text cannot make a legacy index safe.
    if std::iter::once(&file.hash)
        .chain(symbol.map(|symbol| &symbol.hash))
        .any(|hash| !hash.starts_with("sha256-v2:"))
    {
        return Err(
            "legacy index hashes cannot verify source changes; run `xpl index` before building anchors"
                .to_string(),
        );
    }
    let region = symbol.map_or(Range::lines(1, file.lines), |symbol| symbol.range);
    let base = region.start_line;
    let target = match symbol_path.filter(|_| symbol.is_some()) {
        Some(symbol_path) => format!("{}#{symbol_path}", input.file),
        None => input.file.to_string(),
    };
    let size = region.end_line - region.start_line + 1;
    let mut span = input.span;

    if let Some(find) = input.find {
        let Some(lines) = texts.lines(input.file) else {
            return Err(format!(
                "cannot read {} to locate the find text",
                input.file
            ));
        };
        let region_lines = lines.slice(region.start_line - 1, region.end_line);
        span = Some(located_span(
            &region_lines,
            find,
            &target,
            "Copy the text from `xpl show`, or use span offsets.",
        )?);
    }

    let range: Range;
    let hash: Hash;
    match span {
        None => {
            range = region;
            let Some(lines) = texts.lines(input.file) else {
                return Err(format!("cannot read {} to hash the anchor", input.file));
            };
            let whole = lines.hash_lines(0, i64::MAX);
            if whole != file.hash {
                return Err(format!(
                    "index for {} does not match its current text; run `xpl index` before building anchors",
                    input.file
                ));
            }
            hash = if symbol.is_some() {
                hash_of(&lines, &range)
            } else {
                whole
            };
        }
        Some(span) => {
            if base.saturating_add(span.to) > region.end_line {
                return Err(format!(
                    "span {} lies outside {target}, which has offsets 0..{}",
                    input.span_text(span),
                    size - 1
                ));
            }
            let Some(lines) = texts.lines(input.file) else {
                return Err(format!("cannot read {} to hash the span", input.file));
            };
            range = Range::lines(base + span.from, base + span.to);
            if normalize_lines(&lines.slice(range.start_line - 1, range.end_line)).is_empty() {
                return Err(format!(
                    "span {}..{} of {target} covers only blank lines",
                    span.from, span.to
                ));
            }
            hash = hash_of(&lines, &range);
        }
    }
    if let Some(given) = input.hash.filter(|given| *given != hash) {
        return Err(format!(
            "stale anchor for {}: given hash {given} but the current text hashes to {hash}; the code changed since it was read, so re-read it and rebuild the anchor",
            describe_anchor_parts(input.file, symbol_path, span, false)
        ));
    }

    Ok(Anchor {
        file: input.file.to_string(),
        at: None,
        symbol: symbol_path.map(str::to_string),
        span,
        role: input.role,
        hash,
        resolved: Some(Resolved {
            commit: index.commit().to_string(),
            range,
            status: AnchorStatus::Ok,
        }),
    })
}

/// A base anchor (`at: "base"`): `find` or a `span` counted from line 1 of the base version of a changed file (read
/// at `change.base`), never a `symbol`. The hash and `resolved` (base lines, base commit) are filled in like for any
/// other anchor. Without a change record, or for a file the change did not touch or added, it is an error that says
/// what to do.
fn make_base_anchor(
    input: &Input<'_>,
    texts: &TextCache<'_>,
    change: Option<&Value>,
) -> MakeAnchorResult {
    let Some(change) = present(change) else {
        return Err(format!("base anchor on {}: {NO_CHANGE_RECORD}", input.file));
    };
    if let Some(symbol) = input.symbol.filter(|symbol| !symbol.is_empty()) {
        return Err(format!(
            "base anchor on {}#{symbol}: {BASE_SYMBOL}",
            input.file
        ));
    }
    let Some(changed) = base_file_of(Some(change), input.file) else {
        return Err(format!(
            "base anchor: {}",
            describe_no_base(change, input.file)
        ));
    };
    let path = base_path_of(changed);
    let base = short_sha(change.base());
    let Some(lines) = texts.lines_at(change.base(), path) else {
        return Err(format!(
            "cannot read {path} at the base commit {base} (git show {base}:{path} failed). Base anchors need the git history of the change."
        ));
    };
    let count = lines.line_count() as i64;
    let target = format!("{} before the change ({base})", input.file);
    let mut span = input.span;
    if let Some(find) = input.find {
        span = Some(located_span(
            &lines.slice(0, i64::MAX),
            find,
            &target,
            &format!(
                "Copy the text from `xpl show --at base {}`, or use span offsets.",
                input.file
            ),
        )?);
    }
    let range = match span {
        None => Range::lines(1, count.max(1)),
        Some(span) => {
            if span.to.saturating_add(1) > count {
                return Err(format!(
                    "span {} lies outside {target}, which has offsets 0..{}",
                    input.span_text(span),
                    count - 1
                ));
            }
            let range = Range::lines(1 + span.from, 1 + span.to);
            if normalize_lines(&lines.slice(range.start_line - 1, range.end_line)).is_empty() {
                return Err(format!(
                    "span {}..{} of {target} covers only blank lines",
                    span.from, span.to
                ));
            }
            range
        }
    };
    let hash = hash_of(&lines, &range);
    if let Some(given) = input.hash.filter(|given| *given != hash) {
        return Err(format!(
            "stale base anchor for {}: given hash {given} but the base text hashes to {hash}; the change record was written again, so re-read the base code and rebuild the anchor",
            describe_anchor_parts(input.file, None, span, true)
        ));
    }
    Ok(Anchor {
        // the changed file's path (a renamed file's old path is stored as its new one): the key of `baseFiles`
        file: changed.path().to_string(),
        at: Some(AnchorAt::Base),
        symbol: None,
        span,
        role: input.role,
        hash,
        resolved: Some(Resolved {
            commit: change.base().to_string(),
            range,
            status: AnchorStatus::Ok,
        }),
    })
}

const MAX_LISTED: usize = 8;

enum Located {
    Unique { from: i64, to: i64 },
    None,
    Empty,
    Many { count: usize, offsets: Vec<usize> },
}

/// The span `find` names in the region, or the error that says why it names none (`target` is the region for
/// the message, `advice` its last sentence).
fn located_span(
    region_lines: &[&str],
    find: &str,
    target: &str,
    advice: &str,
) -> Result<Span, String> {
    match locate_text(region_lines, find) {
        Located::Unique { from, to } => Ok(Span { from, to }),
        Located::Empty => Err("anchor.find is empty".to_string()),
        Located::None => Err(format!(
            "find text not found in {target} (tried an exact match and one ignoring whitespace differences){}. {advice}",
            first_line_hint(region_lines, find)
        )),
        Located::Many { count, offsets } => Err(format!(
            "find text occurs {count} times in {target} (at offsets {}{}). Extend it with neighbouring text so it is unique, or use span.",
            offsets
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            if count > offsets.len() { ", ..." } else { "" }
        )),
    }
}

/// All (overlapping) occurrences of `needle` in `haystack`, as byte offsets.
///
/// TypeScript counts UTF-16 units. The occurrences are the same ones (a string of whole characters cannot
/// start in the middle of one), and all that is read from an offset is the line it lies on.
fn all_indexes(haystack: &str, needle: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = haystack[from..].find(needle) {
        let at = from + found;
        out.push(at);
        // `indexOf(needle, at + 1)`
        from = at + haystack[at..].chars().next().map_or(1, char::len_utf8);
        if from > haystack.len() {
            break;
        }
    }
    out
}

/// Runs of whitespace become one space; `map[i]` is the original offset of the collapsed text's byte `i`
/// (of the character that byte belongs to).
fn collapse_whitespace(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut map: Vec<usize> = Vec::with_capacity(text.len());
    let mut in_space = false;
    for (at, ch) in text.char_indices() {
        if is_js_whitespace(ch) {
            if !in_space {
                out.push(' ');
                map.push(at);
            }
            in_space = true;
        } else {
            out.push(ch);
            map.extend(std::iter::repeat_n(at, ch.len_utf8()));
            in_space = false;
        }
    }
    (out, map)
}

/// `find.replace(/\r\n?/g, "\n")`.
fn unix_newlines(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Finds `find` in the region's lines: exactly first, then with whitespace collapsed on both sides.
fn locate_text(region_lines: &[&str], find: &str) -> Located {
    let haystack = region_lines.join("\n");
    let mut line_starts: Vec<usize> = Vec::with_capacity(region_lines.len());
    let mut offset = 0;
    for line in region_lines {
        line_starts.push(offset);
        offset += line.len() + 1;
    }
    // the last line that starts at or before `index`
    let line_of = |index: usize| line_starts.partition_point(|start| *start <= index).max(1) - 1;

    let needle = unix_newlines(find);
    if js_trim(&needle).is_empty() {
        return Located::Empty;
    }

    let exact = all_indexes(&haystack, &needle);
    if exact.len() == 1 {
        let bytes = haystack.as_bytes();
        let mut start = exact[0];
        let mut end = start + needle.len(); // exclusive
        while start < end && bytes[start] == b'\n' {
            start += 1;
        }
        while end > start && bytes[end - 1] == b'\n' {
            end -= 1;
        }
        return Located::Unique {
            from: line_of(start) as i64,
            to: line_of(start.max(end.saturating_sub(1))) as i64,
        };
    }
    if exact.len() > 1 {
        return Located::Many {
            count: exact.len(),
            offsets: start_lines(exact.iter().copied(), line_of),
        };
    }

    let (collapsed, map) = collapse_whitespace(&haystack);
    let (collapsed_needle, _) = collapse_whitespace(js_trim(&needle));
    let hits = all_indexes(&collapsed, &collapsed_needle);
    if hits.is_empty() {
        return Located::None;
    }
    if hits.len() > 1 {
        return Located::Many {
            count: hits.len(),
            offsets: start_lines(hits.iter().map(|hit| map[*hit]), line_of),
        };
    }
    let first = map[hits[0]];
    let last = map[hits[0] + collapsed_needle.len() - 1];
    Located::Unique {
        from: line_of(first) as i64,
        to: line_of(last) as i64,
    }
}

fn start_lines(
    starts: impl Iterator<Item = usize>,
    line_of: impl Fn(usize) -> usize,
) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for start in starts {
        let line = line_of(start);
        if !out.contains(&line) {
            out.push(line);
        }
        if out.len() >= MAX_LISTED {
            break;
        }
    }
    out
}

/// When the whole needle is not found, tell where its first line occurs (helps fix a near miss).
fn first_line_hint(region_lines: &[&str], find: &str) -> String {
    let find = unix_newlines(find);
    let Some(first_line) = find.split('\n').map(js_trim).find(|line| !line.is_empty()) else {
        return String::new();
    };
    let offsets: Vec<String> = region_lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(first_line))
        .take(MAX_LISTED)
        .map(|(i, _)| i.to_string())
        .collect();
    if offsets.is_empty() {
        return String::new();
    }
    let shown = if utf16_len(first_line) > 40 {
        format!("{}...", utf16_slice(first_line, 0, 40))
    } else {
        first_line.to_string()
    };
    format!(
        "; its first line \"{shown}\" occurs at offsets {}",
        offsets.join(", ")
    )
}

// ─── Re-resolving a whole explainer ─────────────────────────────────────────────────────────────

string_enum! {
    /// `AnchorSite.owner`: what kind of element holds the anchor.
    pub enum AnchorOwner {
        Node = "node",
        Edge = "edge",
        Concept = "concept",
        Step = "step",
        TourStep = "tour-step",
    }
}

/// One anchor of an explainer and where it lives.
#[derive(Clone, Debug, PartialEq)]
pub struct AnchorSite<'a> {
    /// The anchor as stored: an object (or, in a hand-edited file, an array).
    pub anchor: &'a Value,
    /// JSON-pointer-ish path, e.g. `views[1].steps[2].anchors[0]`.
    pub path: String,
    /// Id of the owning element; for tour step code overrides `"<tour id>/<step id>"`.
    pub element_id: String,
    pub owner: AnchorOwner,
    /// Origin of the owning element as stored (a step: its view's origin; a tour step: its tour's, `None` for a
    /// tour without provenance, which counts as `llm`). [`AnchorSite::origin`] gives it typed.
    pub origin_value: Option<Value>,
    /// Fields the user edited on the owner (a step: its view's `userFields`; a tour step: its tour's).
    pub user_fields: Vec<String>,
    /// Steps: the id of the sequence view the step belongs to.
    pub view_id: Option<String>,
}

impl AnchorSite<'_> {
    /// The origin of the owning element, when it is one of the three.
    pub fn origin(&self) -> Option<Origin> {
        self.origin_value
            .as_ref()
            .and_then(Value::as_str)
            .and_then(Origin::parse)
    }
}

/// What the stored anchors of an explainer remember about symbols: a whole-symbol anchor keeps the range and
/// hash the symbol had, which helps to find where a renamed or moved symbol went (see `suggest_symbols`).
/// Returns a lookup by file and symbol path (pass `Some(&lookup)` as `MakeAnchorOptions.symbol_hint`).
pub fn stored_symbol_hints(explainer: &Explainer) -> impl Fn(&str, &str) -> Option<SymbolHint> {
    let mut known: HashMap<String, SymbolHint> = HashMap::new();
    for site in collect_anchors(explainer) {
        let a = site.anchor;
        if is_base_anchor(a) {
            continue; // the base code is not in the index
        }
        let Some(symbol) = str_field(a, "symbol") else {
            continue;
        };
        if a.get("span").is_some_and(|span| !span.is_null()) {
            continue;
        }
        let Some(lines) = range_lines(stored_range(a)) else {
            continue;
        };
        known
            .entry(format!("{}\0{symbol}", text_of(a.get("file"))))
            .or_insert_with(|| SymbolHint {
                kind: None,
                lines: Some(lines),
                hash: str_field(a, "hash")
                    .filter(|hash| !hash.is_empty())
                    .map(str::to_string),
            });
    }
    move |file: &str, symbol: &str| known.get(&format!("{file}\0{symbol}")).cloned()
}

/// Where a list of anchors lies in an explainer.
#[derive(Clone, Copy, Debug)]
enum ListAt {
    /// `<list>[i].anchors`
    Element(&'static str, usize),
    /// `views[i].steps[j].anchors`
    Step(usize, usize),
    /// `tours[i].steps[j].code`
    TourStep(usize, usize),
}

impl ListAt {
    fn get<'a>(&self, explainer: &'a JsonMap) -> Option<&'a Vec<Value>> {
        match *self {
            ListAt::Element(list, i) => explainer.get(list)?.get(i)?.get("anchors"),
            ListAt::Step(i, j) => explainer
                .get("views")?
                .get(i)?
                .get("steps")?
                .get(j)?
                .get("anchors"),
            ListAt::TourStep(i, j) => explainer
                .get("tours")?
                .get(i)?
                .get("steps")?
                .get(j)?
                .get("code"),
        }?
        .as_array()
    }

    fn get_mut<'a>(&self, explainer: &'a mut JsonMap) -> Option<&'a mut Vec<Value>> {
        match *self {
            ListAt::Element(list, i) => explainer.get_mut(list)?.get_mut(i)?.get_mut("anchors"),
            ListAt::Step(i, j) => explainer
                .get_mut("views")?
                .get_mut(i)?
                .get_mut("steps")?
                .get_mut(j)?
                .get_mut("anchors"),
            ListAt::TourStep(i, j) => explainer
                .get_mut("tours")?
                .get_mut(i)?
                .get_mut("steps")?
                .get_mut(j)?
                .get_mut("code"),
        }?
        .as_array_mut()
    }
}

/// One list of anchors with what its sites share.
struct AnchorList {
    at: ListAt,
    path: String,
    element_id: String,
    owner: AnchorOwner,
    origin: Option<Value>,
    user_fields: Vec<String>,
    view_id: Option<String>,
}

/// Every list of anchors of an explainer, in the order `collectAnchors` visits them.
///
/// A hand-edited explainer may hold null or text where an item belongs (the viewer counts its drift too):
/// such an item has no anchors, and the indexes of the others stay what the paths say.
fn anchor_lists(explainer: &JsonMap) -> Vec<AnchorList> {
    let mut out: Vec<AnchorList> = Vec::new();
    let mut add = |at: ListAt,
                   anchors: Option<&Value>,
                   path: String,
                   element_id: String,
                   owner: AnchorOwner,
                   provenance: Option<&Value>,
                   view_id: Option<String>| {
        if !anchors.is_some_and(Value::is_array) {
            return;
        }
        let provenance = provenance.filter(|provenance| provenance.is_object());
        out.push(AnchorList {
            at,
            path,
            element_id,
            owner,
            origin: provenance.and_then(|p| p.get("origin")).cloned(),
            user_fields: arr(provenance.and_then(|p| p.get("userFields")))
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            view_id,
        });
    };
    let id = |item: &Value| text_of(item.get("id")).into_owned();

    for (list, owner) in [
        ("nodes", AnchorOwner::Node),
        ("edges", AnchorOwner::Edge),
        ("concepts", AnchorOwner::Concept),
    ] {
        for (i, item) in arr(explainer.get(list)).iter().enumerate() {
            add(
                ListAt::Element(list, i),
                item.get("anchors"),
                format!("{list}[{i}].anchors"),
                id(item),
                owner,
                item.get("provenance"),
                None,
            );
        }
    }
    for (i, view) in arr(explainer.get("views")).iter().enumerate() {
        if !matches!(str_field(view, "type"), Some("sequence" | "flow")) {
            continue;
        }
        for (j, step) in arr(view.get("steps")).iter().enumerate() {
            add(
                ListAt::Step(i, j),
                step.get("anchors"),
                format!("views[{i}].steps[{j}].anchors"),
                id(step),
                AnchorOwner::Step,
                view.get("provenance"),
                view.get("id").map(|id| text_of(Some(id)).into_owned()),
            );
        }
    }
    for (i, tour) in arr(explainer.get("tours")).iter().enumerate() {
        for (j, step) in arr(tour.get("steps")).iter().enumerate() {
            add(
                ListAt::TourStep(i, j),
                step.get("code"),
                format!("tours[{i}].steps[{j}].code"),
                format!("{}/{}", id(tour), id(step)),
                AnchorOwner::TourStep,
                // a tour written before tours had provenance has none: it counts as the llm's
                tour.get("provenance"),
                None,
            );
        }
    }
    out
}

/// `typeof anchor === "object" && anchor !== null`.
fn is_object_like(anchor: &Value) -> bool {
    anchor.is_object() || anchor.is_array()
}

/// Every anchor of an explainer (elements, sequence steps, tour code overrides), by reference.
pub fn collect_anchors(explainer: &Explainer) -> Vec<AnchorSite<'_>> {
    let mut sites: Vec<AnchorSite<'_>> = Vec::new();
    for list in anchor_lists(explainer) {
        let Some(anchors) = list.at.get(explainer) else {
            continue;
        };
        for (i, anchor) in anchors.iter().enumerate() {
            if is_object_like(anchor) {
                sites.push(AnchorSite {
                    anchor,
                    path: format!("{}[{i}]", list.path),
                    element_id: list.element_id.clone(),
                    owner: list.owner,
                    origin_value: list.origin.clone(),
                    user_fields: list.user_fields.clone(),
                    view_id: list.view_id.clone(),
                });
            }
        }
    }
    sites
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolveOptions {
    /// Repo-relative path of the index file; becomes `explainer.index.path`. Default: unchanged.
    pub index_path: Option<String>,
}

/// A drifted anchor inside a `DriftedElement`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DriftedAnchor {
    pub path: String,
    /// `{file, at?, symbol?, span?, role}` of the anchor, as stored ([`describe_anchor`] prints it).
    pub anchor: Value,
    pub range: Range,
    /// Set for span anchors: a span is only re-found while its text is unchanged, so for a drifted one `range`
    /// is just where the span used to sit. Lines added or removed above it inside the symbol put the changed
    /// code a few lines off; re-read the code instead of trusting these lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approximate: Option<True>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// An llm element with at least one drifted anchor: to be re-explained.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriftedElement {
    pub element_id: String,
    pub owner: AnchorOwner,
    /// Steps: the sequence view they belong to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// Fields the user edited; a re-explanation must leave them alone.
    pub user_fields: Vec<String>,
    pub anchors: Vec<DriftedAnchor>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingAnchor {
    pub element_id: String,
    pub owner: AnchorOwner,
    /// Steps: the sequence view they belong to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// The origin of the owning element, as stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Value>,
    pub path: String,
    /// `{file, at?, symbol?, span?, role}` of the anchor, as stored.
    pub anchor: Value,
    pub reason: String,
}

/// An entry of `ResolveReport.driftedOther`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriftedOther {
    pub element_id: String,
    /// As stored: `user`, `static`, or whatever a hand-edited file holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Value>,
    pub paths: Vec<String>,
}

/// `ResolveReport.counts`: how many anchors have each status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StatusCounts {
    pub ok: usize,
    pub moved: usize,
    pub drifted: usize,
    pub missing: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveReport {
    /// The index commit everything was resolved against.
    pub commit: String,
    pub total: usize,
    pub counts: StatusCounts,
    /// Anchors that moved (`counts.moved`).
    pub moved: usize,
    /// Drifted anchors grouped by owning element, for elements with origin `llm` (and tours, which have none).
    pub drifted: Vec<DriftedElement>,
    /// Elements with drifted anchors that are not re-explained: origin `user` or `static`.
    pub drifted_other: Vec<DriftedOther>,
    /// Every missing anchor, whatever its owner's origin. Never dropped silently.
    pub missing: Vec<MissingAnchor>,
}

fn anchor_ref(anchor: &Value) -> Value {
    let mut out = JsonMap::new();
    if let Some(file) = anchor.get("file") {
        out.insert("file".to_string(), file.clone());
    }
    if is_base_anchor(anchor) {
        out.insert("at".to_string(), json!("base"));
    }
    if let Some(symbol) = anchor.get("symbol") {
        out.insert("symbol".to_string(), symbol.clone());
    }
    if let Some(span) = anchor.get("span") {
        // `{ ...anchor.span }`
        let copy = match span {
            Value::Object(span) => span.clone(),
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, item)| (i.to_string(), item.clone()))
                .collect(),
            Value::String(text) => text
                .chars()
                .enumerate()
                .map(|(i, ch)| (i.to_string(), json!(ch.to_string())))
                .collect(),
            _ => JsonMap::new(),
        };
        out.insert("span".to_string(), Value::Object(copy));
    }
    if let Some(role) = anchor.get("role") {
        out.insert("role".to_string(), role.clone());
    }
    Value::Object(out)
}

/// Re-resolves every anchor of an explainer (elements, sequence steps, tour code overrides) against
/// a (new) index: rewrites `anchor.resolved`, updates `span` for `moved` anchors, and sets
/// `explainer.index` (path from `opts.index_path`) and `explainer.repo.commit`. Hashes are left alone,
/// so a drifted anchor stays `drifted` until its element is re-explained. Returns a modified copy.
///
/// `Err` is the `TypeError` of [`resolve_with`] for the first anchor that has one: TypeScript throws it and
/// returns nothing.
pub fn reresolve_explainer(
    explainer: &Explainer,
    index: &IndexModel,
    texts: &TextCache<'_>,
    opts: &ResolveOptions,
) -> Result<(Explainer, ResolveReport), Error> {
    let mut next = clone_json(explainer);
    let mut counts = StatusCounts::default();
    let mut drifted: IndexMap<String, DriftedElement> = IndexMap::new();
    let mut other: IndexMap<String, DriftedOther> = IndexMap::new();
    let mut missing: Vec<MissingAnchor> = Vec::new();
    let mut total = 0;

    let change = explainer.get("change");
    for list in anchor_lists(&next) {
        let count = list.at.get(&next).map_or(0, Vec::len);
        for i in 0..count {
            let Some(anchor) = list
                .at
                .get(&next)
                .and_then(|anchors| anchors.get(i))
                .filter(|anchor| is_object_like(anchor))
            else {
                continue;
            };
            total += 1;
            let path = format!("{}[{i}]", list.path);
            let result = resolve_with(anchor, index, texts, change)?;
            match result.status {
                AnchorStatus::Ok => counts.ok += 1,
                AnchorStatus::Moved => counts.moved += 1,
                AnchorStatus::Drifted => counts.drifted += 1,
                AnchorStatus::Missing => counts.missing += 1,
            }
            // a base anchor's lines are lines of the base commit
            let commit = match present(change) {
                Some(change) if is_base_anchor(anchor) => change.get("base").cloned(),
                _ => Some(json!(index.commit())),
            };
            let mut resolved = JsonMap::new();
            if let Some(commit) = commit {
                resolved.insert("commit".to_string(), commit);
            }
            resolved.insert("range".to_string(), json!(result.range));
            resolved.insert("status".to_string(), json!(result.status));
            let stored = list
                .at
                .get_mut(&mut next)
                .and_then(|anchors| anchors.get_mut(i))
                .and_then(Value::as_object_mut);
            if let Some(stored) = stored {
                set_field(stored, "resolved", Value::Object(resolved));
                if let (AnchorStatus::Moved, Some(span)) = (result.status, result.span) {
                    set_field(stored, "span", json!(span));
                }
            }
            let Some(anchor) = list.at.get(&next).and_then(|anchors| anchors.get(i)) else {
                continue;
            };

            if result.status == AnchorStatus::Missing {
                missing.push(MissingAnchor {
                    element_id: list.element_id.clone(),
                    owner: list.owner,
                    view: list.view_id.clone(),
                    origin: list.origin.clone(),
                    path,
                    anchor: anchor_ref(anchor),
                    reason: result.reason.unwrap_or_else(|| "missing".to_string()),
                });
            } else if result.status == AnchorStatus::Drifted {
                let llm = match &list.origin {
                    None => true,
                    Some(origin) => origin.as_str() == Some("llm"),
                };
                if llm {
                    drifted
                        .entry(list.element_id.clone())
                        .or_insert_with(|| DriftedElement {
                            element_id: list.element_id.clone(),
                            owner: list.owner,
                            view: list.view_id.clone(),
                            user_fields: list.user_fields.clone(),
                            anchors: Vec::new(),
                        })
                        .anchors
                        .push(DriftedAnchor {
                            path,
                            anchor: anchor_ref(anchor),
                            range: result.range,
                            approximate: anchor.get("span").map(|_| True),
                            reason: result.reason,
                        });
                } else {
                    other
                        .entry(list.element_id.clone())
                        .or_insert_with(|| DriftedOther {
                            element_id: list.element_id.clone(),
                            origin: list.origin.clone(),
                            paths: Vec::new(),
                        })
                        .paths
                        .push(path);
                }
            }
        }
    }

    // `opts.indexPath ?? explainer.index?.path ?? ""`
    let index_path = match &opts.index_path {
        Some(path) => json!(path),
        None => explainer
            .get("index")
            .and_then(|index| index.get("path"))
            .filter(|path| !path.is_null())
            .cloned()
            .unwrap_or_else(|| json!("")),
    };
    set_field(
        &mut next,
        "index",
        json!({ "path": index_path, "commit": index.commit() }),
    );
    // `{ ...next.repo, commit: index.commit }`
    let mut repo = match next.get("repo") {
        Some(Value::Object(repo)) => repo.clone(),
        _ => JsonMap::new(),
    };
    set_field(&mut repo, "commit", json!(index.commit()));
    set_field(&mut next, "repo", Value::Object(repo));

    let report = ResolveReport {
        commit: index.commit().to_string(),
        total,
        counts,
        moved: counts.moved,
        drifted: drifted.into_values().collect(),
        drifted_other: other.into_values().collect(),
        missing,
    };
    Ok((next, report))
}
