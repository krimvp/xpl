//! Port of `packages/indexer/src/providers.ts`.
//!
//! Source-backed provider facts. No parser or language pack is part of this interface.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_slice, utf16_len, utf16_slice};
use xpl_core::{
    hash_text, split_lines, string_enum, AnalysisCapabilities, AnalysisCapability,
    AnalysisProvenance, AnalysisReport, AnalysisStatus, Error, FileLanguage, IndexedFile,
    IndexedSymbol, Ordered, Range, Reference, ReferenceKind, Resolution, SymbolKind,
    RELATIONSHIP_CAPABILITIES,
};

use crate::abort::AbortSignal;
use crate::ast::{points_to_span, span_contains};
use crate::extraction_cache::ExtractionCache;
use crate::hash::FileHasher;
use crate::languages::types::{ConfigurationReader, Span, SymbolDraft};
use crate::progress::IndexProgress;
use crate::symbols::{assemble_symbols, SymbolEntry, SymbolLookup};

string_enum! {
    pub enum ColumnEncoding {
        Utf8 = "utf8",
        Utf16 = "utf16",
        Utf32 = "utf32",
    }
}

/// Zero-based lines and columns, end exclusive, measured against the supplied source snapshot.
///
/// `start` and `end` are `(line, column)`, written as `[line, column]` in JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRange {
    pub start: (i64, i64),
    pub end: (i64, i64),
    pub encoding: ColumnEncoding,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSource {
    pub path: String,
    pub language: FileLanguage,
    pub text: String,
}

/// `ProviderInput.classify`.
pub type ClassifyFn<'a> = dyn Fn(&str, &[ClassificationRequest]) -> Result<Option<Vec<ProviderClassification>>, Error>
    + 'a;

/// What a provider is given. Every field borrows from the build, so the struct is `Copy`: where TypeScript
/// writes `{ ...input, languages }`, write `ProviderInput { languages, ..*input }`.
#[derive(Clone, Copy)]
pub struct ProviderInput<'a> {
    pub signal: Option<&'a AbortSignal>,
    pub on_progress: Option<&'a dyn Fn(IndexProgress)>,
    /// Built-in syntax adapters reuse file-local facts only; semantic adapters still run in full.
    pub extraction_cache: Option<&'a ExtractionCache>,
    pub root: &'a str,
    pub languages: &'a [FileLanguage],
    pub files: &'a [IndexedFile],
    pub lookup: &'a SymbolLookup,
    pub warn: &'a dyn Fn(&str),
    /// Optional syntax evidence; absent classifiers never establish invocation.
    pub classify: Option<&'a ClassifyFn<'a>>,
    pub sources: &'a [ProviderSource],
    /// Existing canonical symbols, with full declaration columns when known.
    pub symbols: &'a [IndexedSymbol],
    /// Snapshot of auxiliary configuration/import-resolution files, cached by the caller.
    pub read_text: &'a dyn Fn(&str) -> Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassificationRequest {
    pub span: Span,
    pub module_files: Vec<String>,
}

/// `ProviderClassification.site`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassifiedReference {
    pub kind: ReferenceKind,
    pub site: Span,
    pub bare: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderClassification {
    pub site: Option<ClassifiedReference>,
    pub specifier: Option<String>,
    pub module_file: Option<String>,
    pub statement: Option<Span>,
    pub failed: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDeclaration {
    pub identity: String,
    pub file: String,
    pub name: String,
    /// Pre-dedup dotted path, or an existing canonical path for an identifier-checked range update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub kind: SymbolKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Syntax adapters may name a same-file logical parent before duplicate paths are numbered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<ProviderRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration: Option<ProviderRange>,
    /// Syntax-only outline entries (e.g. named test blocks), never resolved as targets.
    #[serde(default, skip_serializing_if = "is_false")]
    pub anchor_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRelationship {
    /// Provider-local declaration identities or existing canonical IDs (including module scopes).
    pub from: String,
    pub to: String,
    /// Unrecognized kinds are diagnosed and dropped, never interpreted as calls.
    pub kind: String,
    pub file: String,
    pub evidence: ProviderRange,
    pub resolution: Resolution,
}

/// One entry of `ProviderOutput.blind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindSpot {
    pub file: String,
    pub line: i64,
    pub col: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOutput {
    pub provider: String,
    pub version: String,
    pub configuration: String,
    pub tool: String,
    /// Hash of each source snapshot actually consumed. Missing or stale hashes cannot replace facts.
    pub source_hashes: IndexMap<String, String>,
    pub declarations: Vec<ProviderDeclaration>,
    pub relationships: Vec<ProviderRelationship>,
    pub analysis: Vec<Ordered<AnalysisReport>>,
    /// Occurrences that were observed but unresolved; the smallest enclosing heuristic hint survives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blind: Option<Vec<BlindSpot>>,
}

string_enum! {
    /// `IndexProvider.mode`.
    pub enum ProviderMode {
        Syntax = "syntax",
        Semantic = "semantic",
    }
}

pub trait IndexProvider: ConfigurationReader + Send + Sync {
    /// Syntax providers always run; semantic providers (the default) honor precise mode.
    fn mode(&self) -> ProviderMode {
        ProviderMode::Semantic
    }
    fn id(&self) -> &str;
    fn languages(&self) -> &[FileLanguage];
    fn capabilities(&self) -> AnalysisCapabilities;
    /// An `Err` is a rejected promise in TypeScript.
    fn analyze(&self, input: &ProviderInput<'_>) -> Result<ProviderOutput, Error>;
}

/// The UTF-16 column of `offset` on line `row`, where `offset` counts in `encoding`. `None` when the row or
/// the offset is not on the line, or when the offset falls inside a character.
pub fn normalize_column<S: AsRef<str>>(
    lines: &[S],
    row: i64,
    offset: i64,
    encoding: ColumnEncoding,
) -> Option<usize> {
    if row < 0 || offset < 0 {
        return None;
    }
    let line = lines.get(usize::try_from(row).ok()?)?.as_ref();
    let offset = usize::try_from(offset).ok()?;
    let mut units = 0;
    let mut utf16 = 0;
    for character in line.chars() {
        if units == offset {
            return Some(utf16);
        }
        units += match encoding {
            ColumnEncoding::Utf8 => character.len_utf8(),
            ColumnEncoding::Utf32 => 1,
            ColumnEncoding::Utf16 => character.len_utf16(),
        };
        utf16 += character.len_utf16();
    }
    (units == offset).then_some(utf16)
}

/// Strict conversion: invalid columns, split Unicode characters and empty ranges are not evidence.
pub fn normalize_provider_range<S: AsRef<str>>(lines: &[S], range: &ProviderRange) -> Option<Span> {
    range_with(lines, range, |row, offset| {
        normalize_column(lines, row, offset, range.encoding)
    })
}

/// `normalize_provider_range` with `column` in place of `normalize_column`.
fn range_with<S: AsRef<str>>(
    lines: &[S],
    range: &ProviderRange,
    column: impl Fn(i64, i64) -> Option<usize>,
) -> Option<Span> {
    let (sr, sc) = range.start;
    let (er, ec) = range.end;
    let start = column(sr, sc)?;
    let end = column(er, ec)?;
    if er < sr || (er == sr && end <= start) {
        return None;
    }
    Some(points_to_span(sr as usize, start, er as usize, end, lines))
}

/// One file's lines, with the byte offset of each UTF-16 column of a line measured on its first use.
/// TypeScript takes a UTF-16 column as it is. Here lines are UTF-8, and a minified JSON file puts 2000 keys
/// on one 700 KB line: walking that line again for each key was quadratic.
struct LineColumns<'a> {
    lines: &'a [&'a str],
    /// `None` for an ASCII line, where the byte offset is the column.
    offsets: Vec<OnceCell<Option<Box<[u32]>>>>,
}

impl<'a> LineColumns<'a> {
    fn new(lines: &'a [&'a str]) -> LineColumns<'a> {
        LineColumns {
            lines,
            offsets: lines.iter().map(|_| OnceCell::new()).collect(),
        }
    }

    /// The byte offset of UTF-16 `column` on line `row`; `None` past the line or inside a surrogate pair.
    fn byte(&self, row: usize, column: usize) -> Option<usize> {
        let line = self.lines.get(row)?;
        let offsets = self.offsets[row].get_or_init(|| {
            (!line.is_ascii()).then(|| {
                let mut offsets = Vec::with_capacity(line.len() + 1);
                for (byte, character) in line.char_indices() {
                    offsets.push(byte as u32);
                    if character.len_utf16() == 2 {
                        offsets.push(u32::MAX);
                    }
                }
                offsets.push(line.len() as u32);
                offsets.into()
            })
        });
        match offsets {
            None => (column <= line.len()).then_some(column),
            Some(offsets) => offsets
                .get(column)
                .filter(|&&byte| byte != u32::MAX)
                .map(|&byte| byte as usize),
        }
    }

    /// `normalize_provider_range`.
    fn range(&self, range: &ProviderRange) -> Option<Span> {
        range_with(self.lines, range, |row, offset| match range.encoding {
            ColumnEncoding::Utf16 => {
                let (row, offset) = (usize::try_from(row).ok()?, usize::try_from(offset).ok()?);
                self.byte(row, offset).map(|_| offset)
            }
            encoding => normalize_column(self.lines, row, offset, encoding),
        })
    }

    /// `utf16_slice` of line `row`.
    fn slice(&self, row: usize, start: usize, end: usize) -> Option<&'a str> {
        let line = self.lines.get(row)?;
        Some(match (self.byte(row, start), self.byte(row, end)) {
            (Some(from), Some(to)) if from <= to => &line[from..to],
            _ => utf16_slice(line, start, end),
        })
    }
}

/// `split_lines` of a source's text by path, split once on first use: what TypeScript's `sourceLines(sources)`
/// returns as a function.
pub struct SourceLines<'a> {
    texts: HashMap<&'a str, &'a str>,
    split: RefCell<HashMap<&'a str, Rc<[&'a str]>>>,
}

/// `split_lines` of a source's text by path, split once on first use.
pub fn source_lines(sources: &[ProviderSource]) -> SourceLines<'_> {
    SourceLines {
        texts: sources
            .iter()
            .map(|s| (s.path.as_str(), s.text.as_str()))
            .collect(),
        split: RefCell::new(HashMap::new()),
    }
}

impl<'a> SourceLines<'a> {
    /// The lines of the source at `path`. A path that is not among the sources is the `TypeError` TypeScript
    /// throws there.
    pub fn get(&self, path: &str) -> Result<Rc<[&'a str]>, Error> {
        if let Some(lines) = self.split.borrow().get(path) {
            return Ok(lines.clone());
        }
        let Some((key, text)) = self.texts.get_key_value(path) else {
            return Err(Error::new(
                "Cannot read properties of undefined (reading 'split')",
            ));
        };
        let lines: Rc<[&'a str]> = split_lines(text).into();
        self.split.borrow_mut().insert(key, lines.clone());
        Ok(lines)
    }
}

/// `lines` = `split_lines` of the file's text.
///
/// Fails, as TypeScript throws, when the range has no end column and its last line is not in `lines`.
pub fn provider_range<S: AsRef<str>>(range: &Range, lines: &[S]) -> Result<ProviderRange, Error> {
    let end_line = range.end_line - 1;
    let line = usize::try_from(end_line)
        .ok()
        .and_then(|row| lines.get(row))
        .map(AsRef::as_ref);
    // points_to_span widens an empty terminal line to column 1 after consuming its newline.
    let blank_terminal_line =
        range.end_line > range.start_line && range.end_col == Some(1) && line == Some("");
    let end = if blank_terminal_line {
        (end_line + 1, 0)
    } else {
        let end_col = match (range.end_col, line) {
            (Some(col), _) => col,
            (None, Some(line)) => utf16_len(line) as i64,
            (None, None) => {
                return Err(Error::new(
                    "Cannot read properties of undefined (reading 'length')",
                ))
            }
        };
        (end_line, end_col)
    };
    Ok(ProviderRange {
        start: (range.start_line - 1, range.start_col.unwrap_or(1) - 1),
        end,
        encoding: ColumnEncoding::Utf16,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct NormalizedProvider {
    pub providers: Vec<AnalysisProvenance>,
    pub entries: Vec<SymbolEntry>,
    pub refs: Vec<Reference>,
    pub identities: IndexMap<String, String>,
    pub identifiers: IndexMap<String, Span>,
    pub analysis: Vec<Ordered<AnalysisReport>>,
}

/// The file of a symbol id, as TypeScript takes it: `id.slice(0, id.indexOf("#"))`. An id without `#` loses
/// its last character (`slice(0, -1)`).
pub(crate) fn file_of_id(id: &str) -> &str {
    match id.find('#') {
        Some(hash) => &id[..hash],
        None => js_slice(id, 0, Some(-1)),
    }
}

/// The keys of a report in the order `JSON.stringify` writes them.
fn report_keys(report: &Ordered<AnalysisReport>) -> Vec<&str> {
    let present = |key: &str| match key {
        "provider" | "capabilities" | "files" | "results" => true,
        "version" => report.version.is_some(),
        "configuration" => report.configuration.is_some(),
        "snapshot" => report.snapshot.is_some(),
        "diagnostics" => report.diagnostics.is_some(),
        _ => false,
    };
    let mut keys: Vec<&str> = Vec::new();
    for key in report.keys.iter().flatten() {
        if present(key) && !keys.contains(&key.as_str()) {
            keys.push(key);
        }
    }
    for key in REPORT_KEYS {
        if present(key) && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// The fields of `AnalysisReport`, in the order of the struct.
const REPORT_KEYS: [&str; 8] = [
    "provider",
    "capabilities",
    "files",
    "results",
    "version",
    "configuration",
    "snapshot",
    "diagnostics",
];

/// xpl owns source checks, IDs, hashes and positions, irrespective of the provider's format.
pub fn normalize_provider(
    input: &ProviderInput<'_>,
    output: &ProviderOutput,
) -> Result<NormalizedProvider, Error> {
    let sources: HashMap<&str, &str> = input
        .sources
        .iter()
        .map(|s| (s.path.as_str(), s.text.as_str()))
        .collect();
    let source_lines: HashMap<&str, Vec<&str>> = input
        .sources
        .iter()
        .map(|s| (s.path.as_str(), split_lines(&s.text)))
        .collect();
    let scoped: HashSet<&str> = input
        .sources
        .iter()
        .filter(|s| input.languages.contains(&s.language))
        .map(|s| s.path.as_str())
        .collect();
    let mut rejected: HashMap<String, Vec<String>> = HashMap::new();
    fn reject(rejected: &mut HashMap<String, Vec<String>>, file: &str, message: String) {
        rejected.entry(file.to_string()).or_default().push(message);
    }
    let columns: HashMap<&str, LineColumns> = source_lines
        .iter()
        .map(|(&path, lines)| (path, LineColumns::new(lines)))
        .collect();
    let mut checked: HashMap<String, bool> = HashMap::new();
    // The lines of a file whose snapshot the provider read as it is now; `None` rejects the file.
    let mut fresh = |file: &str,
                     rejected: &mut HashMap<String, Vec<String>>|
     -> Option<&LineColumns> {
        let ok = match checked.get(file) {
            Some(ok) => *ok,
            None => {
                let ok = sources.contains_key(file)
                    && scoped.contains(file)
                    && source_lines.get(file).is_some_and(|lines| {
                        output.source_hashes.get(file) == Some(&FileHasher::new(lines).hash_file())
                    });
                if !ok {
                    reject(
                        rejected,
                        file,
                        format!("{file}: provider source snapshot is missing or stale"),
                    );
                }
                checked.insert(file.to_string(), ok);
                ok
            }
        };
        if ok {
            columns.get(file)
        } else {
            None
        }
    };
    // Empty results must pass the same freshness gate as emitted facts before they can erase old facts.
    for report in &output.analysis {
        for file in &report.files {
            fresh(file, &mut rejected);
        }
    }
    let mut identities: IndexMap<String, String> = IndexMap::new();
    let mut identifiers: IndexMap<String, Span> = IndexMap::new();
    let mut entries: Vec<SymbolEntry> = Vec::new();
    let mut grouped: IndexMap<&str, Vec<(&ProviderDeclaration, SymbolDraft)>> = IndexMap::new();
    let declarations: HashMap<&str, &ProviderDeclaration> = output
        .declarations
        .iter()
        .map(|d| (d.identity.as_str(), d))
        .collect();
    if declarations.len() != output.declarations.len() {
        return Err(Error::new("duplicate provider declaration identity"));
    }
    for fact in &output.declarations {
        let Some(columns) = fresh(&fact.file, &mut rejected) else {
            continue;
        };
        let identifier = fact
            .identifier
            .as_ref()
            .and_then(|range| columns.range(range));
        if fact.identifier.is_some() && identifier.is_none() {
            reject(
                &mut rejected,
                &fact.file,
                format!("{}: invalid identifier range", fact.identity),
            );
            continue;
        }
        if let Some(identifier) = identifier {
            let spelling = (identifier.start_line == identifier.end_line)
                .then(|| {
                    columns.slice(
                        identifier.start_line as usize - 1,
                        identifier.start_col as usize - 1,
                        identifier.end_col as usize,
                    )
                })
                .flatten();
            if spelling != Some(fact.name.as_str()) {
                reject(
                    &mut rejected,
                    &fact.file,
                    format!(
                        "{}: identifier does not name the declaration",
                        fact.identity
                    ),
                );
                continue;
            }
            identifiers.insert(fact.identity.clone(), identifier);
        }
        // Identifier ranges never stand in for checked full declarations.
        let Some(declaration) = &fact.declaration else {
            reject(
                &mut rejected,
                &fact.file,
                format!("{}: full declaration range unavailable", fact.identity),
            );
            continue;
        };
        let span = columns.range(declaration).filter(|span| {
            identifier.is_none_or(|identifier| {
                span_contains(span, identifier.start_line, identifier.start_col)
                    && span_contains(span, identifier.end_line, identifier.end_col)
            })
        });
        let Some(span) = span else {
            reject(
                &mut rejected,
                &fact.file,
                format!("{}: invalid full declaration range", fact.identity),
            );
            continue;
        };
        let path = fact.path.as_deref().unwrap_or(&fact.name);
        if path.is_empty() {
            reject(
                &mut rejected,
                &fact.file,
                format!("{}: empty declaration path", fact.identity),
            );
            continue;
        }
        let parent = fact
            .parent
            .as_deref()
            .and_then(|parent| declarations.get(parent));
        let mut draft = SymbolDraft::new(path, fact.kind, span);
        draft.parent_path = match parent {
            Some(parent) if parent.file == fact.file => {
                Some(parent.path.clone().unwrap_or_else(|| parent.name.clone()))
            }
            _ => fact.parent_path.clone().filter(|path| !path.is_empty()),
        };
        draft.anchor_only = fact.anchor_only;
        grouped
            .entry(fact.file.as_str())
            .or_default()
            .push((fact, draft));
    }
    let mut facts_by_id: HashMap<String, &ProviderDeclaration> = HashMap::new();
    let mut files: Vec<(&str, Vec<(&ProviderDeclaration, SymbolDraft)>)> =
        grouped.into_iter().collect();
    files.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    for (file, mut list) in files {
        list.sort_by(|(a_fact, a), (b_fact, b)| {
            a.range
                .start_line
                .cmp(&b.range.start_line)
                .then(a.range.start_col.cmp(&b.range.start_col))
                .then(b.range.end_line.cmp(&a.range.end_line))
                .then(b.range.end_col.cmp(&a.range.end_col))
                .then_with(|| locale_compare(&a_fact.identity, &b_fact.identity))
        });
        let drafts: Vec<SymbolDraft> = list.iter().map(|(_, draft)| draft.clone()).collect();
        let lines = source_lines.get(file).map_or(&[][..], Vec::as_slice);
        let mut built = assemble_symbols(file, lines, &drafts).entries;
        // `assemble_symbols` keeps the order of drafts that are sorted like this: entry i is fact i.
        for (entry, (fact, _)) in built.iter_mut().zip(&list) {
            identities.insert(fact.identity.clone(), entry.symbol.id.clone());
            facts_by_id.insert(entry.symbol.id.clone(), fact);
            entry.symbol.provider = Some(0);
            if let Some(identifier) = identifiers.get(&fact.identity) {
                entry.identifier = Some(*identifier);
            }
        }
        entries.append(&mut built);
    }
    for entry in &mut entries {
        let Some(parent) = facts_by_id
            .get(&entry.symbol.id)
            .and_then(|fact| fact.parent.as_deref())
        else {
            continue;
        };
        match identities.get(parent) {
            Some(id) if !id.is_empty() && *id != entry.symbol.id => {
                entry.symbol.parent = Some(id.clone());
            }
            _ => {
                entry.symbol.parent = None;
                reject(
                    &mut rejected,
                    &entry.symbol.file,
                    format!("{parent}: missing or self parent identity"),
                );
            }
        }
    }
    let mut known: HashSet<String> = HashSet::new();
    known.extend(input.symbols.iter().map(|s| s.id.clone()));
    known.extend(entries.iter().map(|e| e.symbol.id.clone()));
    known.extend(input.sources.iter().map(|s| format!("{}#", s.path)));
    let mut refs: Vec<Reference> = Vec::new();
    for fact in &output.relationships {
        let Some(columns) = fresh(&fact.file, &mut rejected) else {
            continue;
        };
        let from = identities.get(&fact.from).unwrap_or(&fact.from);
        let to = identities.get(&fact.to).unwrap_or(&fact.to);
        let site = columns.range(&fact.evidence);
        let kind = RELATIONSHIP_CAPABILITIES
            .iter()
            .any(|capability| capability.as_str() == fact.kind)
            .then(|| ReferenceKind::parse(&fact.kind))
            .flatten();
        let (Some(kind), Some(site)) = (kind, site) else {
            reject(&mut rejected, &fact.file, bad_relationship(fact));
            continue;
        };
        if !known.contains(from)
            || !known.contains(to)
            || !from.starts_with(&format!("{}#", fact.file))
        {
            reject(&mut rejected, &fact.file, bad_relationship(fact));
            continue;
        }
        refs.push(Reference {
            provider: Some(0),
            from: from.clone(),
            to: to.clone(),
            kind,
            site: site.range(),
            resolution: fact.resolution,
        });
    }
    let mut hashes: Vec<(&String, &String)> = output.source_hashes.iter().collect();
    hashes.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    let snapshot = hash_text(
        &hashes
            .iter()
            .map(|(file, hash)| format!("{file}\0{hash}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let analysis = output
        .analysis
        .iter()
        .map(|report| {
            // `{ ...report, version, configuration, snapshot, results, diagnostics }`: a key the report has
            // keeps its place, a new one goes to the end.
            let mut keys = report_keys(report);
            for key in [
                "version",
                "configuration",
                "snapshot",
                "results",
                "diagnostics",
            ] {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            let results = report
                .results
                .iter()
                .map(|result| {
                    let some_rejected = result
                        .analyzed_files
                        .iter()
                        .any(|f| rejected.contains_key(f));
                    let mut next = result.clone();
                    if some_rejected && result.status == AnalysisStatus::Supported {
                        next.status = AnalysisStatus::Partial;
                    }
                    next.analyzed_files.retain(|f| !rejected.contains_key(f));
                    if some_rejected {
                        next.limitations.push(
                            "Some facts lacked valid source evidence; previous hints remain."
                                .to_string(),
                        );
                    }
                    next
                })
                .collect();
            let mut diagnostics = report.diagnostics.clone().unwrap_or_default();
            for file in &report.files {
                diagnostics.extend(rejected.get(file).into_iter().flatten().cloned());
            }
            let value = AnalysisReport {
                provider: report.provider.clone(),
                capabilities: report.capabilities.clone(),
                files: report.files.clone(),
                results,
                version: Some(output.version.clone()),
                configuration: Some(output.configuration.clone()),
                snapshot: Some(snapshot.clone()),
                diagnostics: Some(diagnostics),
            };
            if keys == REPORT_KEYS {
                Ordered::new(value)
            } else {
                Ordered::with_keys(value, &keys)
            }
        })
        .collect();
    Ok(NormalizedProvider {
        providers: vec![AnalysisProvenance {
            id: output.provider.clone(),
            version: output.version.clone(),
        }],
        entries,
        refs,
        identities,
        identifiers,
        analysis,
    })
}

fn bad_relationship(fact: &ProviderRelationship) -> String {
    format!(
        "{}: unknown relationship kind, endpoint or invalid source evidence",
        fact.from
    )
}

/// `mergeProvider`'s first argument: the facts so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct PreviousFacts<'a> {
    pub entries: &'a [SymbolEntry],
    pub refs: &'a [Reference],
    pub providers: &'a [AnalysisProvenance],
}

/// What `merge_provider` returns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MergedFacts {
    pub entries: Vec<SymbolEntry>,
    pub refs: Vec<Reference>,
    pub providers: Vec<AnalysisProvenance>,
}

/// Only explicitly analyzed capabilities/files replace prior facts; failed/unsupported scopes survive.
///
/// `keep` names references of `previous.refs` by position (TypeScript holds a set of the objects): they
/// stay even where `next` covers their kind and file.
pub fn merge_provider(
    previous: &PreviousFacts<'_>,
    next: &NormalizedProvider,
    keep: &HashSet<usize>,
) -> MergedFacts {
    let mut providers: Vec<AnalysisProvenance> = previous.providers.to_vec();
    let remap: Vec<usize> = next
        .providers
        .iter()
        .map(|provider| {
            match providers
                .iter()
                .position(|p| p.id == provider.id && p.version == provider.version)
            {
                Some(id) => id,
                None => {
                    providers.push(provider.clone());
                    providers.len() - 1
                }
            }
        })
        .collect();
    let remapped = |provider: Option<usize>| provider.and_then(|p| remap.get(p).copied());
    let next_entries: Vec<SymbolEntry> = next
        .entries
        .iter()
        .map(|entry| {
            let mut entry = entry.clone();
            entry.symbol.provider = remapped(entry.symbol.provider);
            entry
        })
        .collect();
    // asked once per entry and reference, of a few (capability, file) pairs: remember the answers
    let mut covered: HashMap<(AnalysisCapability, String), bool> = HashMap::new();
    let mut covers = |capability: AnalysisCapability, file: &str| -> bool {
        if let Some(answer) = covered.get(&(capability, file.to_string())) {
            return *answer;
        }
        let answer = next.analysis.iter().any(|report| {
            report.capabilities.contains_key(&capability)
                && report.files.iter().any(|f| f == file)
                && report.results.iter().any(|r| {
                    r.capabilities.contains(&capability)
                        && matches!(
                            r.status,
                            AnalysisStatus::Supported | AnalysisStatus::Partial
                        )
                        && r.analyzed_files.iter().any(|f| f == file)
                })
        });
        covered.insert((capability, file.to_string()), answer);
        answer
    };
    let previous_by_id: HashMap<&str, &SymbolEntry> = previous
        .entries
        .iter()
        .map(|e| (e.symbol.id.as_str(), e))
        .collect();
    let next_by_id: HashMap<&str, &SymbolEntry> = next_entries
        .iter()
        .map(|e| (e.symbol.id.as_str(), e))
        .collect();
    // Partial or empty structure cannot erase checked declarations. Fall back to range-only updates.
    let mut structure_files: HashSet<&str> = HashSet::new();
    for e in &next_entries {
        if covers(AnalysisCapability::Symbols, &e.symbol.file)
            && covers(AnalysisCapability::DeclarationRanges, &e.symbol.file)
        {
            structure_files.insert(&e.symbol.file);
        }
    }
    // One answer per file: every entry of a file asks the same question.
    let mut partial_structure: HashMap<&str, bool> = HashMap::new();
    for entry in previous.entries {
        if next_by_id.contains_key(entry.symbol.id.as_str()) {
            continue;
        }
        let file = entry.symbol.file.as_str();
        let partial = *partial_structure.entry(file).or_insert_with(|| {
            next.analysis.iter().any(|report| {
                report.results.iter().any(|r| {
                    r.status == AnalysisStatus::Partial
                        && r.capabilities.iter().any(|c| {
                            matches!(
                                c,
                                AnalysisCapability::Symbols | AnalysisCapability::DeclarationRanges
                            )
                        })
                        && r.analyzed_files.iter().any(|f| f == file)
                })
            })
        });
        if partial {
            structure_files.remove(file);
        }
    }
    let structure = |file: &str| structure_files.contains(file);
    let mut entries: Vec<SymbolEntry> = previous
        .entries
        .iter()
        .filter(|e| !structure(&e.symbol.file))
        .chain(next_entries.iter().filter(|e| structure(&e.symbol.file)))
        .cloned()
        .collect();
    let ids: HashSet<String> = entries.iter().map(|e| e.symbol.id.clone()).collect();
    for entry in &mut entries {
        let replacement = next_by_id.get(entry.symbol.id.as_str());
        let old = previous_by_id.get(entry.symbol.id.as_str());
        if let Some(replacement) = replacement {
            if !structure(&entry.symbol.file)
                && covers(AnalysisCapability::DeclarationRanges, &entry.symbol.file)
            {
                entry.span = replacement.span;
                entry.symbol.range = replacement.symbol.range;
                entry.symbol.hash = replacement.symbol.hash.clone();
                entry.symbol.provider = replacement.symbol.provider;
            }
        }
        let parent = match replacement {
            Some(replacement) if covers(AnalysisCapability::Nesting, &entry.symbol.file) => {
                replacement.symbol.parent.as_ref()
            }
            _ => old.and_then(|old| old.symbol.parent.as_ref()),
        };
        entry.symbol.parent = parent
            .filter(|parent| !parent.is_empty() && ids.contains(*parent))
            .cloned();
    }
    entries.sort_by(|a, b| {
        cmp(&a.symbol.file, &b.symbol.file)
            .then(a.span.start_line.cmp(&b.span.start_line))
            .then(a.span.start_col.cmp(&b.span.start_col))
            .then(b.span.end_line.cmp(&a.span.end_line))
            .then(b.span.end_col.cmp(&a.span.end_col))
    });
    let valid_id = |id: &str| id.ends_with('#') || ids.contains(id);
    let mut covers_ref = |r: &Reference| {
        AnalysisCapability::parse(r.kind.as_str())
            .is_some_and(|capability| covers(capability, file_of_id(&r.from)))
    };
    let mut refs: Vec<Reference> = Vec::new();
    for (i, r) in previous.refs.iter().enumerate() {
        if keep.contains(&i) || !covers_ref(r) {
            refs.push(r.clone());
        }
    }
    for r in &next.refs {
        if covers_ref(r) {
            let mut r = r.clone();
            r.provider = remapped(r.provider);
            refs.push(r);
        }
    }
    refs.retain(|r| valid_id(&r.from) && valid_id(&r.to));
    // One reference per from, to, kind and site: a later duplicate takes the place of the first.
    // Nested maps on the ids, not a joined key string per reference: these run to 100,000 references.
    let mut unique: Vec<Reference> = Vec::new();
    let mut slots: HashMap<String, HashMap<String, Vec<usize>>> = HashMap::new();
    let same_site = |a: &Reference, b: &Reference| a.kind == b.kind && a.site == b.site;
    for r in refs {
        let at = slots
            .entry(r.from.clone())
            .or_default()
            .entry(r.to.clone())
            .or_default();
        match at.iter().find(|&&i| same_site(&unique[i], &r)) {
            None => {
                at.push(unique.len());
                unique.push(r);
            }
            Some(&same) => unique[same] = r,
        }
    }
    MergedFacts {
        entries,
        refs: unique,
        providers,
    }
}

/// `RelationshipResult.coverage[kind]`: an `AnalysisResult` without its `capabilities`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelationshipCoverage {
    pub status: AnalysisStatus,
    pub analyzed_files: Vec<String>,
    pub limitations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

/// Plain relationship result shared by the SCIP tool adapters before conversion to provider facts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelationshipResult {
    pub resolution: Resolution,
    pub refs: Vec<Reference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<HashMap<ReferenceKind, RelationshipCoverage>>,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blind: Option<Vec<BlindSpot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub described_files: Option<Vec<String>>,
}

/// The registry starts with the providers TypeScript registers when `build.ts` is imported, before any
/// caller can read or change it: the tags providers (`tags/rust.js`, `tags/ruby.js`, `tags/php.js`), then the
/// SCIP providers (`scip/index.js`). `register_tags_providers` and `register_scip_providers` register fresh
/// ones again.
static REGISTRY: LazyLock<Mutex<Vec<Arc<dyn IndexProvider>>>> = LazyLock::new(|| {
    let mut providers: Vec<Arc<dyn IndexProvider>> = vec![
        Arc::new(crate::tags::rust::provider()),
        Arc::new(crate::tags::ruby::provider()),
        Arc::new(crate::tags::php::provider()),
    ];
    providers.extend(crate::scip::create_scip_providers(
        &crate::scip::ScipOptions::default(),
    ));
    Mutex::new(providers)
});

pub fn register_provider(provider: Arc<dyn IndexProvider>) {
    let mut registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
    match registry.iter().position(|p| p.id() == provider.id()) {
        None => registry.push(provider),
        Some(index) => registry[index] = provider,
    }
}

pub fn unregister_provider(id: &str) -> bool {
    let mut registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
    match registry.iter().position(|p| p.id() == id) {
        None => false,
        Some(index) => {
            registry.remove(index);
            true
        }
    }
}

/// The registered providers, in the order they were registered.
pub fn index_providers() -> Vec<Arc<dyn IndexProvider>> {
    REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}
