//! Port of `packages/core/src/query.ts`.
//!
//! Pure queries over the supplied snapshot. Missing text and pruned/failed analysis remain in the scope.
//!
//! A guide is read as stored JSON, tolerantly: a field that is missing or of another type reads as empty,
//! where TypeScript trusts the type (and `guideCatalog` throws on a view without a scope).
//!
//! A regular expression is JavaScript's: see the `js_regexp` module below for what is and is not covered.

mod js_regexp;

use std::collections::HashSet;

use indexmap::IndexSet;
use serde::{Serialize, Serializer};
use serde_json::{json, Value};

use crate::anchors::TextCache;
use crate::index_model::IndexModel;
use crate::languages::code_language_name;
use crate::schema::{
    AnalysisReport, ElementId, Explainer, FileLanguage, IndexedFile, Ordered, Range,
};
use crate::string_enum;
use crate::util::{arr, js_trim, js_truthy, str_field, utf16_len, JsonMap};
use crate::Error;

use js_regexp::JsRegExp;

#[derive(Clone, Copy, Debug)]
pub struct QueryGuide<'a> {
    /// Stable catalog key, supplied by the adapter; never interpreted as a filesystem path.
    pub id: &'a str,
    pub explainer: &'a Explainer,
}

string_enum! {
    /// `GuideDescriptor.kind`.
    pub enum GuideKind {
        Repository = "repository",
        Subsystem = "subsystem",
        Question = "question",
        Change = "change",
        Unknown = "unknown",
    }
}

/// `GuideDescriptor.change`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GuideChange {
    pub base: String,
    pub head: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideDescriptor {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    pub questions: Vec<String>,
    pub roots: Vec<ElementId>,
    pub kind: GuideKind,
    pub commit: String,
    pub index_commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<GuideChange>,
}

fn text_of(value: &Value, key: &str) -> String {
    str_field(value, key).unwrap_or("").to_string()
}

/// Metadata for a local or exported catalog; scope comes from recorded views, never the filename.
pub fn guide_catalog(guides: &[QueryGuide<'_>]) -> Vec<GuideDescriptor> {
    guides
        .iter()
        .map(|guide| {
            let e = guide.explainer;
            let scopes = || e.views().iter().filter_map(|view| view.get("scope"));
            let questions: IndexSet<&str> = scopes()
                .filter_map(|scope| str_field(scope, "question"))
                .filter(|question| !question.is_empty())
                .collect();
            let roots: IndexSet<&str> = scopes()
                .filter_map(|scope| str_field(scope, "root"))
                .collect();
            let change = e.get("change").filter(|change| js_truthy(Some(change)));
            let kind = if change.is_some() {
                GuideKind::Change
            } else if !questions.is_empty() {
                GuideKind::Question
            } else if roots.contains("repo") {
                GuideKind::Repository
            } else if !roots.is_empty() {
                GuideKind::Subsystem
            } else {
                GuideKind::Unknown
            };
            GuideDescriptor {
                id: guide.id.to_string(),
                title: e.title().unwrap_or("").to_string(),
                audience: e
                    .get("scope")
                    .and_then(|scope| str_field(scope, "audience"))
                    .map(str::to_string),
                questions: questions.into_iter().map(str::to_string).collect(),
                roots: roots.into_iter().map(str::to_string).collect(),
                kind,
                commit: e.repo_commit().unwrap_or("").to_string(),
                index_commit: e.index_commit().unwrap_or("").to_string(),
                change: change.map(|change| GuideChange {
                    base: text_of(change, "base"),
                    head: text_of(change, "head"),
                }),
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceHit {
    pub file: String,
    pub line: i64,
    /// First match on the line, inclusive UTF-16 columns; zero-width regex hits cover the whole line.
    pub range: Range,
    pub id: ElementId,
    pub offset: i64,
    /// Display text only. Columns always refer to the untrimmed source.
    pub text: String,
}

string_enum! {
    /// `QueryHit["kind"]`.
    pub enum QueryKind {
        Source = "source",
        Symbol = "symbol",
        Guide = "guide",
        Concept = "concept",
        Tour = "tour",
        Step = "step",
    }
}

/// One hit. It serializes as TypeScript builds it: `kind` first for source and symbol hits, `guide` and
/// `commit` first for the hits in a guide. The two `step` shapes are `TourStep` and `ViewStep`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryHit {
    Source(SourceHit),
    Symbol {
        file: String,
        range: Range,
        id: ElementId,
        text: String,
    },
    Guide {
        guide: String,
        commit: String,
        text: String,
    },
    Concept {
        guide: String,
        commit: String,
        element: ElementId,
        text: String,
    },
    Tour {
        guide: String,
        commit: String,
        tour: String,
        text: String,
    },
    TourStep {
        guide: String,
        commit: String,
        tour: String,
        step: String,
        step_index: usize,
        view: String,
        focus: Vec<ElementId>,
        text: String,
    },
    ViewStep {
        guide: String,
        commit: String,
        view: String,
        step: String,
        element: ElementId,
        text: String,
    },
}

impl QueryHit {
    pub fn kind(&self) -> QueryKind {
        match self {
            QueryHit::Source(_) => QueryKind::Source,
            QueryHit::Symbol { .. } => QueryKind::Symbol,
            QueryHit::Guide { .. } => QueryKind::Guide,
            QueryHit::Concept { .. } => QueryKind::Concept,
            QueryHit::Tour { .. } => QueryKind::Tour,
            QueryHit::TourStep { .. } | QueryHit::ViewStep { .. } => QueryKind::Step,
        }
    }

    /// The hit as the JSON object TypeScript builds, keys in its order.
    pub fn to_value(&self) -> Value {
        let mut out = JsonMap::new();
        let mut put = |key: &str, value: Value| {
            out.insert(key.to_string(), value);
        };
        let kind = json!(self.kind());
        match self {
            QueryHit::Source(hit) => {
                put("kind", kind);
                put("file", json!(hit.file));
                put("line", json!(hit.line));
                // `{ startLine, endLine, ...columns }`: the lines first
                let mut range = JsonMap::new();
                range.insert("startLine".to_string(), json!(hit.range.start_line));
                range.insert("endLine".to_string(), json!(hit.range.end_line));
                if let Some(col) = hit.range.start_col {
                    range.insert("startCol".to_string(), json!(col));
                }
                if let Some(col) = hit.range.end_col {
                    range.insert("endCol".to_string(), json!(col));
                }
                put("range", Value::Object(range));
                put("id", json!(hit.id));
                put("offset", json!(hit.offset));
                put("text", json!(hit.text));
            }
            QueryHit::Symbol {
                file,
                range,
                id,
                text,
            } => {
                put("kind", kind);
                put("file", json!(file));
                put("range", json!(range));
                put("id", json!(id));
                put("text", json!(text));
            }
            QueryHit::Guide {
                guide,
                commit,
                text,
            } => {
                put("guide", json!(guide));
                put("commit", json!(commit));
                put("kind", kind);
                put("text", json!(text));
            }
            QueryHit::Concept {
                guide,
                commit,
                element,
                text,
            } => {
                put("guide", json!(guide));
                put("commit", json!(commit));
                put("kind", kind);
                put("element", json!(element));
                put("text", json!(text));
            }
            QueryHit::Tour {
                guide,
                commit,
                tour,
                text,
            } => {
                put("guide", json!(guide));
                put("commit", json!(commit));
                put("kind", kind);
                put("tour", json!(tour));
                put("text", json!(text));
            }
            QueryHit::TourStep {
                guide,
                commit,
                tour,
                step,
                step_index,
                view,
                focus,
                text,
            } => {
                put("guide", json!(guide));
                put("commit", json!(commit));
                put("kind", kind);
                put("tour", json!(tour));
                put("step", json!(step));
                put("stepIndex", json!(step_index));
                put("view", json!(view));
                put("focus", json!(focus));
                put("text", json!(text));
            }
            QueryHit::ViewStep {
                guide,
                commit,
                view,
                step,
                element,
                text,
            } => {
                put("guide", json!(guide));
                put("commit", json!(commit));
                put("kind", kind);
                put("view", json!(view));
                put("step", json!(step));
                put("element", json!(element));
                put("text", json!(text));
            }
        }
        Value::Object(out)
    }
}

impl Serialize for QueryHit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

/// Adapter-resolved source/symbol scope, e.g. CLI `--under` (TypeScript's `QueryOptions.scope`).
pub trait SourceScope {
    fn has_file(&self, path: &str) -> bool;
    fn has_line(&self, path: &str, line: i64) -> bool;
}

string_enum! {
    /// `QueryOptions.textOrigin`.
    pub enum TextOrigin {
        WorkingTree = "working-tree",
        Supplied = "supplied",
    }
}

/// `Default` gives TypeScript's defaults; set `pattern`.
#[derive(Clone, Copy, Default)]
pub struct QueryOptions<'a> {
    pub pattern: &'a str,
    /// The pattern is a JavaScript regular expression, not plain text.
    pub regex: bool,
    pub ignore_case: bool,
    /// Source and symbols first, followed by guide context. `None`: all kinds.
    pub kinds: Option<&'a [QueryKind]>,
    /// `None`: 50; 0 = all. Total counts every hit before this limit.
    pub limit: Option<i64>,
    /// Skip this many matches before retaining a bounded page. Totals still count every match.
    pub offset: Option<i64>,
    pub code_only: bool,
    /// Adapter-resolved source/symbol scope, e.g. CLI --under. Guide text is independent of it.
    pub scope: Option<&'a dyn SourceScope>,
    pub guides: &'a [QueryGuide<'a>],
    /// `None`: `supplied`.
    pub text_origin: Option<TextOrigin>,
}

/// `QueryScope.symbols` and `QueryScope.refs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct RetainedCount {
    pub retained: i64,
    pub total: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryScope {
    pub commit: String,
    pub text_origin: TextOrigin,
    pub indexed_files: Vec<String>,
    /// Indexed paths selected by codeOnly/scope, even when their text is unavailable.
    pub selected_files: Vec<String>,
    pub searched_files: Vec<String>,
    pub unavailable_files: Vec<String>,
    pub symbols: RetainedCount,
    pub refs: RetainedCount,
    /// Original run coverage, not a promise of completeness for the retained index. Absent = unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis: Option<Vec<Ordered<AnalysisReport>>>,
    pub guides: Vec<GuideDescriptor>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    pub hits: Vec<QueryHit>,
    pub total: usize,
    pub matched_files: usize,
    pub scope: QueryScope,
}

fn is_code(language: FileLanguage) -> bool {
    code_language_name(language).is_some()
}

/// Code, then config, then other text; paths are already sorted by IndexModel.
fn file_rank(language: FileLanguage) -> u8 {
    if is_code(language) {
        0
    } else if matches!(
        language,
        FileLanguage::Yaml | FileLanguage::Json | FileLanguage::Toml
    ) {
        1
    } else {
        2
    }
}

/// Finds the first match in a text: `(index, length)` in UTF-16 units.
enum Matcher {
    Regex(JsRegExp),
    Text { needle: String, ignore_case: bool },
}

impl Matcher {
    fn new(options: &QueryOptions<'_>) -> Result<Matcher, Error> {
        if options.regex {
            return JsRegExp::new(options.pattern, options.ignore_case)
                .map(Matcher::Regex)
                .map_err(|message| Error::new(format!("invalid regular expression: {message}")));
        }
        Ok(Matcher::Text {
            needle: if options.ignore_case {
                options.pattern.to_lowercase()
            } else {
                options.pattern.to_string()
            },
            ignore_case: options.ignore_case,
        })
    }

    fn find(&self, text: &str) -> Option<(usize, usize)> {
        let (needle, ignore_case) = match self {
            Matcher::Regex(regex) => return regex.exec(text),
            Matcher::Text {
                needle,
                ignore_case,
            } => (needle.as_str(), *ignore_case),
        };
        if !ignore_case {
            let at = text.find(needle)?;
            return Some((utf16_len(&text[..at]), utf16_len(needle)));
        }
        let haystack = text.to_lowercase();
        let found = haystack.find(needle)?;
        let at = utf16_len(&haystack[..found]);
        let length = utf16_len(needle);
        if utf16_len(&haystack) == utf16_len(text) {
            return Some((at, length));
        }
        // Lowercasing can expand a character (İ → i + combining dot). Map both boundaries back to source.
        let (mut original, mut folded, mut start, mut end) = (0, 0, 0, 0);
        for ch in text.chars() {
            let next = folded + ch.to_lowercase().map(char::len_utf16).sum::<usize>();
            if folded <= at && at < next {
                start = original;
            }
            if folded < at + length && at + length <= next {
                end = original + ch.len_utf16();
            }
            original += ch.len_utf16();
            folded = next;
        }
        // as in TypeScript, an end that falls on no character boundary leaves `end` at 0
        Some((start, end.saturating_sub(start)))
    }
}

/// 2^53 - 1.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// `[...].filter(Boolean).join("\n")` over the text fields of a record.
fn joined(record: &Value, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|key| str_field(record, key))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Searches the source lines, the symbol paths and the text of the guides for `options.pattern`.
///
/// Fails when the pattern is empty, the limit or the offset is negative, or the regular expression is
/// one JavaScript rejects (`invalid regular expression: Invalid regular expression: /(/: Unterminated group`).
pub fn query(
    index: &IndexModel,
    texts: &TextCache<'_>,
    options: &QueryOptions<'_>,
) -> Result<QueryResult, Error> {
    if options.pattern.is_empty() {
        return Err(Error::new("the search pattern is empty"));
    }
    let limit = options.limit.unwrap_or(50);
    let offset = options.offset.unwrap_or(0);
    if !(0..=MAX_SAFE_INTEGER).contains(&limit) {
        return Err(Error::new(
            "the search limit must be a non-negative integer",
        ));
    }
    if !(0..=MAX_SAFE_INTEGER).contains(&offset) {
        return Err(Error::new(
            "the search offset must be a non-negative integer",
        ));
    }
    let (limit, offset) = (limit as usize, offset as usize);
    let matcher = Matcher::new(options)?;
    let wants = |kind: QueryKind| options.kinds.is_none_or(|kinds| kinds.contains(&kind));
    let mut files: Vec<&IndexedFile> = index
        .files()
        .iter()
        .filter(|f| {
            (!options.code_only || is_code(f.language))
                && options.scope.is_none_or(|scope| scope.has_file(&f.path))
        })
        .collect();
    files.sort_by_key(|f| file_rank(f.language));
    let selected: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let mut searched_files: Vec<String> = Vec::new();
    let mut unavailable_files: Vec<String> = Vec::new();
    let mut hits: Vec<QueryHit> = Vec::new();
    let mut matched_files: HashSet<&str> = HashSet::new();
    let mut total: usize = 0;
    // `offer` of TypeScript, without the file bookkeeping
    let offer = |hits: &mut Vec<QueryHit>, total: &mut usize, hit: QueryHit| {
        *total += 1;
        if *total > offset && (limit == 0 || hits.len() < limit) {
            hits.push(hit);
        }
    };
    if wants(QueryKind::Source) {
        for file in &files {
            let Some(lines) = texts.lines(&file.path) else {
                unavailable_files.push(file.path.clone());
                continue;
            };
            searched_files.push(file.path.clone());
            for (i, text) in lines.lines().enumerate() {
                let line = i as i64 + 1;
                if options
                    .scope
                    .is_some_and(|scope| !scope.has_line(&file.path, line))
                {
                    continue;
                }
                let Some((at, length)) = matcher.find(text) else {
                    continue;
                };
                matched_files.insert(&file.path);
                if total < offset || (limit > 0 && hits.len() >= limit) {
                    total += 1;
                    continue;
                }
                let symbol = index.innermost_symbol_at(&file.path, line);
                let columns = (length > 0).then_some((at as i64 + 1, (at + length) as i64));
                offer(
                    &mut hits,
                    &mut total,
                    QueryHit::Source(SourceHit {
                        file: file.path.clone(),
                        line,
                        range: Range {
                            start_line: line,
                            start_col: columns.map(|(start, _)| start),
                            end_line: line,
                            end_col: columns.map(|(_, end)| end),
                        },
                        id: match symbol {
                            Some(symbol) => format!("sym:{}", symbol.id),
                            None => format!("file:{}", file.path),
                        },
                        offset: line - symbol.map_or(1, |symbol| symbol.range.start_line),
                        text: js_trim(text).to_string(),
                    }),
                );
            }
        }
    }
    if wants(QueryKind::Symbol) {
        for s in index.symbols() {
            if !selected.contains(s.file.as_str())
                || options
                    .scope
                    .is_some_and(|scope| !scope.has_line(&s.file, s.range.start_line))
            {
                continue;
            }
            if matcher.find(&s.path).is_some() {
                matched_files.insert(&s.file);
                offer(
                    &mut hits,
                    &mut total,
                    QueryHit::Symbol {
                        file: s.file.clone(),
                        range: s.range,
                        id: format!("sym:{}", s.id),
                        text: s.path.clone(),
                    },
                );
            }
        }
    }
    let catalog = guide_catalog(options.guides);
    for (guide, descriptor) in options.guides.iter().zip(&catalog) {
        let e = guide.explainer;
        let base = || (guide.id.to_string(), descriptor.index_commit.clone());
        let guide_text = [descriptor.title.as_str()]
            .into_iter()
            .chain(descriptor.audience.as_deref())
            .chain(descriptor.questions.iter().map(String::as_str))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if wants(QueryKind::Guide) && matcher.find(&guide_text).is_some() {
            let (guide, commit) = base();
            offer(
                &mut hits,
                &mut total,
                QueryHit::Guide {
                    guide,
                    commit,
                    text: guide_text,
                },
            );
        }
        if wants(QueryKind::Concept) {
            for c in e.concepts() {
                let text = joined(c, &["label", "summary"]);
                if matcher.find(&text).is_some() {
                    let (guide, commit) = base();
                    offer(
                        &mut hits,
                        &mut total,
                        QueryHit::Concept {
                            guide,
                            commit,
                            element: text_of(c, "id"),
                            text,
                        },
                    );
                }
            }
        }
        for tour in e.tours() {
            let text = joined(tour, &["title", "summary"]);
            if wants(QueryKind::Tour) && matcher.find(&text).is_some() {
                let (guide, commit) = base();
                offer(
                    &mut hits,
                    &mut total,
                    QueryHit::Tour {
                        guide,
                        commit,
                        tour: text_of(tour, "id"),
                        text,
                    },
                );
            }
            if wants(QueryKind::Step) {
                for (step_index, step) in arr(tour.get("steps")).iter().enumerate() {
                    let Some(note) = str_field(step, "note").filter(|note| !note.is_empty()) else {
                        continue;
                    };
                    if matcher.find(note).is_some() {
                        let (guide, commit) = base();
                        offer(
                            &mut hits,
                            &mut total,
                            QueryHit::TourStep {
                                guide,
                                commit,
                                tour: text_of(tour, "id"),
                                step: text_of(step, "id"),
                                step_index,
                                view: text_of(step, "view"),
                                focus: arr(step.get("focus"))
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect(),
                                text: note.to_string(),
                            },
                        );
                    }
                }
            }
        }
        if wants(QueryKind::Step) {
            for view in e.views() {
                if str_field(view, "type") == Some("graph") {
                    continue;
                }
                for step in arr(view.get("steps")) {
                    let text = joined(step, &["label", "summary"]);
                    if matcher.find(&text).is_some() {
                        let (guide, commit) = base();
                        offer(
                            &mut hits,
                            &mut total,
                            QueryHit::ViewStep {
                                guide,
                                commit,
                                view: text_of(view, "id"),
                                step: text_of(step, "id"),
                                element: text_of(step, "id"),
                                text,
                            },
                        );
                    }
                }
            }
        }
    }
    let raw = index.index();
    let symbols = index.symbols().len() as i64;
    let refs = index.refs().len() as i64;
    Ok(QueryResult {
        hits,
        total,
        matched_files: matched_files.len(),
        scope: QueryScope {
            commit: index.commit().to_string(),
            text_origin: options.text_origin.unwrap_or(TextOrigin::Supplied),
            indexed_files: index.files().iter().map(|f| f.path.clone()).collect(),
            selected_files: files.iter().map(|f| f.path.clone()).collect(),
            searched_files,
            unavailable_files,
            symbols: RetainedCount {
                retained: symbols,
                total: raw.pruned.map_or(symbols, |pruned| pruned.symbols),
            },
            refs: RetainedCount {
                retained: refs,
                total: raw.pruned.map_or(refs, |pruned| pruned.refs),
            },
            analysis: raw.analysis.clone(),
            guides: catalog,
        },
    })
}
