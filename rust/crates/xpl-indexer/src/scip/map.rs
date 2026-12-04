//! Port of `packages/indexer/src/scip/map.ts`.
//!
//! SCIP -> `Reference[]` (ARCHITECTURE.md §3, "Precise resolution").
//!
//! Input: one or more decoded SCIP indexes (a Go repository has one per module) and the built symbols of the
//! repository (`ProviderInput`). Output: references with `resolution: "precise"`.
//!
//! For every non-definition occurrence of a symbol whose definition lies in an indexed file:
//!
//!  - `from`  = the innermost symbol at the occurrence, else the file's module scope (`"<file>#"`);
//!  - `to`    = the symbol that *is* the definition (`resolve_definition`: the innermost symbol at the definition
//!    when the definition identifier is its name, else the symbol at the path the SCIP descriptors
//!    spell), the module scope of the defining file for modules and packages, the class for a
//!    constructor. Definitions nested in something that is not a symbol of ours (a parameter, a local
//!    variable, an instance attribute) have no target and their references are dropped. `local N`
//!    symbols follow the same rules, which keeps calls to functions nested in functions;
//!  - `kind`/`site` = the language pack's `classify_site` at the occurrence (`import` becomes `type-ref` for
//!    type-only imports, by the syntax of the statement; a plain read is a `read` when its target is a
//!    variable of ours, a field or a constant - the indexers do not tell reads from writes, the pack's
//!    syntax does). When the pack does not classify it:
//!    a quoted module specifier -> `import` (of the module scope; redundant, hence dropped, when the
//!    same statement imports names), role Import -> `import`, role WriteAccess -> `write`, a
//!    type-like symbol -> `type-ref`, else the occurrence is dropped (declarations are not references
//!    we keep).
//!
//! `is_implementation` relationships become `implements` references from the implementing symbol's definition
//! to the definition of what it implements (Go interfaces are satisfied implicitly, so this is the only place
//! they show up), unless an occurrence already said `extends`/`implements`, or a member merely overrides one
//! of a base class. Self references other than calls and function-value reads are dropped, the result is deduplicated and sorted.
//!
//! Symbols are matched across indexes without their package version, so the indexes of several modules can
//! refer to each other's definitions.
//!
//! Positions: SCIP ranges are 0-based, end exclusive, in the document's position encoding. Shared strict conversion produces
//! 1-based, inclusive UTF-16 columns against the captured source; invalid positions are rejected.
//!
//! Rust: a `Definition` is a position in `Mapper::arena`, because the TypeScript compares definitions by
//! identity (`first_naming().get(id) !== definition`). The tables whose order reaches the result are
//! `IndexMap`s, as PORTING.md asks.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use xpl_core::util::{cmp, utf16_at};
use xpl_core::{
    module_scope_id, split_lines, Error, FileLanguage, IndexedFile, IndexedSymbol, Range,
    Reference, ReferenceKind, Resolution, SymbolKind as IndexedKind,
};

use crate::ast::{points_to_span, span_contains};
use crate::languages::types::Span;
pub use crate::providers::ColumnEncoding;
use crate::providers::{
    file_of_id, normalize_column, BlindSpot, ClassificationRequest, ClassifiedReference,
    ClassifyFn, ProviderClassification,
};
use crate::symbols::{SymbolEntry, SymbolLookup};

use super::proto::{
    parse_scip_range, PositionEncoding, ScipDocument, ScipIndex, ScipRange, SymbolKind, SymbolRole,
};
use super::symbol::{
    is_constructor_symbol, is_local_symbol, is_module_symbol, is_type_symbol, parse_scip_symbol,
    symbol_path, without_version, DescriptorSuffix, ScipSymbol,
};

/// One decoded SCIP index and where its documents live.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScipSource {
    pub index: ScipIndex,
    /// Directory of the index's project root relative to the indexed root: "" or e.g. `services/api`.
    pub path_prefix: String,
    /// Encoding of documents that do not say (`position_encoding` unspecified). scip-typescript and scip-python
    /// count UTF-16 code units, scip-go counts UTF-8 bytes (verified against non-ASCII sources).
    pub default_encoding: ColumnEncoding,
    /// The tool reads files without their byte order mark, so columns on line 1 do not count it (scip-typescript;
    /// scip-python and scip-go count it like we do).
    #[serde(default, skip_serializing_if = "is_false")]
    pub excludes_bom: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// `Pick<ProviderInput, "root" | "languages" | "files" | "lookup" | "readText" | "classify" | "warn">` and the
/// sources.
#[derive(Clone, Copy)]
pub struct MapInput<'a> {
    pub root: &'a str,
    pub languages: &'a [FileLanguage],
    pub files: &'a [IndexedFile],
    pub lookup: &'a SymbolLookup,
    pub read_text: &'a dyn Fn(&str) -> Option<String>,
    pub classify: Option<&'a ClassifyFn<'a>>,
    pub warn: &'a dyn Fn(&str),
    pub sources: &'a [ScipSource],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapResult {
    pub refs: Vec<Reference>,
    /// Occurrences the tool could not link: a `local` symbol with no definition in its document (scip-typescript
    /// gives `ns.f` that way when `f` is an aliased re-export, `export { g as f }`), or a symbol whose definition
    /// does not fit its file (`misplaced`). See `RelationshipResult.blind`.
    pub blind: Vec<BlindSpot>,
    /// Described files with occurrences outside their text, or malformed (`//line` directives of generated Go code).
    pub misplaced: Vec<String>,
    /// Indexed files of the covered languages that a SCIP document described (sorted).
    pub described: Vec<String>,
    /// Indexed files of the covered languages that no SCIP document described (sorted).
    pub uncovered: Vec<String>,
    pub stats: MapStats,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapStats {
    /// Documents that describe an indexed file.
    pub documents: i64,
    /// Documents of files we did not index (or outside the root): ignored.
    pub foreign_documents: i64,
    /// Occurrences whose range does not fit the file text (the file changed since it was indexed?).
    pub out_of_range: i64,
    /// Occurrences with a malformed range.
    pub malformed: i64,
    /// References dropped because no symbol of ours is the definition (parameters, instance attributes, ...).
    pub unresolved_targets: i64,
    /// Occurrences the language pack threw on (they are treated as not classified).
    pub classify_errors: i64,
}

const TS_FILE_LANGUAGES: &[FileLanguage] = &[
    FileLanguage::Typescript,
    FileLanguage::Tsx,
    FileLanguage::Javascript,
];

/// `SymbolInformation.Kind` values that are types (used when the indexer sets kinds, e.g. scip-go).
const TYPE_KINDS: &[i64] = &[
    SymbolKind::Class,
    SymbolKind::Enum,
    SymbolKind::Interface,
    SymbolKind::Protocol,
    SymbolKind::Struct,
    SymbolKind::Trait,
    SymbolKind::Type,
    SymbolKind::TypeAlias,
    SymbolKind::Union,
];

// ─── Columns ──────────────────────────────────────────────────────────────────────────────────────

/// Resolve the column encoding of a document.
fn encoding_of(doc: &ScipDocument, source: &ScipSource) -> ColumnEncoding {
    match doc.position_encoding {
        PositionEncoding::Utf8 => ColumnEncoding::Utf8,
        PositionEncoding::Utf16 => ColumnEncoding::Utf16,
        PositionEncoding::Utf32 => ColumnEncoding::Utf32,
        _ => source.default_encoding,
    }
}

/// A SCIP document together with the text of the file it describes.
struct DocumentView<'a> {
    path: String,
    doc: &'a ScipDocument,
    encoding: ColumnEncoding,
    lines: Vec<String>,
    /// Columns to add on line 1: 1 when the file starts with a BOM the indexer did not see.
    first_line_shift: usize,
}

impl<'a> DocumentView<'a> {
    fn new(
        path: String,
        doc: &'a ScipDocument,
        encoding: ColumnEncoding,
        lines: Vec<String>,
        excludes_bom: bool,
    ) -> DocumentView<'a> {
        let first_line_shift =
            usize::from(excludes_bom && lines.first().is_some_and(|l| l.starts_with('\u{feff}')));
        DocumentView {
            path,
            doc,
            encoding,
            lines,
            first_line_shift,
        }
    }

    /// The column on a line as the tool counted it: line 1 without its BOM when the tool did not see it.
    fn column(&self, row: i64, offset: i64) -> Option<usize> {
        if self.first_line_shift != 0 && row == 0 {
            let counted = &self.lines[0]['\u{feff}'.len_utf8()..];
            return normalize_column(&[counted], 0, offset, self.encoding);
        }
        normalize_column(&self.lines, row, offset, self.encoding)
    }

    /// The range as a `Span` (1-based, inclusive, UTF-16); `None` if it does not fit the text.
    fn span(&self, range: &ScipRange) -> Option<Span> {
        let lines = &self.lines;
        if range.start_line >= lines.len() as i64 || range.end_line >= lines.len() as i64 {
            return None;
        }
        let start = self.column(range.start_line, range.start_char)?;
        let end = self.column(range.end_line, range.end_char)?;
        Some(points_to_span(
            range.start_line as usize,
            start
                + if range.start_line == 0 {
                    self.first_line_shift
                } else {
                    0
                },
            range.end_line as usize,
            end + if range.end_line == 0 {
                self.first_line_shift
            } else {
                0
            },
            lines,
        ))
    }

    /// The source text of a single-line span.
    fn text(&self, span: &Span) -> Option<String> {
        if span.start_line != span.end_line {
            return None;
        }
        let line = self.lines.get(usize::try_from(span.start_line - 1).ok()?)?;
        Some(utf16_units(line, span.start_col - 1, span.end_col))
    }

    /// `lines[line - 1]?.[col - 1]`: the UTF-16 unit at a 1-based position.
    fn unit(&self, line: i64, col: i64) -> Option<u16> {
        let text = self.lines.get(usize::try_from(line - 1).ok()?)?;
        utf16_at(text, usize::try_from(col - 1).ok()?)
    }
}

/// `line.slice(start, end)` for indices that are not negative. Half of a surrogate pair, which JavaScript
/// keeps as a lone surrogate, becomes U+FFFD: like the lone surrogate, it is no name and no word character.
fn utf16_units(line: &str, start: i64, end: i64) -> String {
    let start = usize::try_from(start).unwrap_or(0);
    let end = usize::try_from(end).unwrap_or(0);
    if line.is_ascii() {
        let end = end.min(line.len());
        return line.get(start.min(end)..end).unwrap_or("").to_string();
    }
    let units: Vec<u16> = line
        .encode_utf16()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect();
    String::from_utf16_lossy(&units)
}

// ─── Definitions ──────────────────────────────────────────────────────────────────────────────────

struct Definition {
    file: String,
    span: Span,
    /// The identifier text at the definition (single-line definitions only).
    text: Option<String>,
    /// A zero-width definition: how indexers mark whole-file symbols (TypeScript and Python modules).
    empty: bool,
}

/// A position in `Mapper::arena`.
type DefinitionId = usize;

struct Resolved {
    id: String,
    /// The definition occurrence that `id` was derived from (in `id`'s file).
    definition: DefinitionId,
    type_like: bool,
    /// A module or package: `id` is the module scope of the defining file.
    module_like: bool,
    /// For modules: every file that defines it (a Go package has one definition per file), sorted.
    module_files: Vec<String>,
}

fn compare_definitions(a: &Definition, b: &Definition) -> Ordering {
    if a.file != b.file {
        return cmp(&a.file, &b.file);
    }
    a.span
        .start_line
        .cmp(&b.span.start_line)
        .then(a.span.start_col.cmp(&b.span.start_col))
}

/// Last segment of a symbol path (`Runner.dispatch` -> `dispatch`).
fn last_segment(path: &str) -> &str {
    match path.rfind('.') {
        Some(dot) => &path[dot + 1..],
        None => path,
    }
}

/// `name.replace(/^["'`]|["'`]$/g, "")`.
fn unquote(name: &str) -> &str {
    const QUOTES: [char; 3] = ['"', '\'', '`'];
    let name = name.strip_prefix(QUOTES).unwrap_or(name);
    name.strip_suffix(QUOTES).unwrap_or(name)
}

/// Is the identifier at a definition the *name* of `entry`'s symbol? A definition merely nested inside the
/// symbol (a parameter, a Python instance attribute assigned in `__init__`, a TypeScript enum member or
/// constructor parameter property) is not that symbol, and pointing references at the container would be wrong.
fn names_symbol(entry: &SymbolEntry, identifier: Option<&str>) -> bool {
    let Some(identifier) = identifier else {
        return true;
    };
    let name = last_segment(&entry.base_path);
    name == identifier || name == "default" || unquote(name) == unquote(identifier)
}

// ─── The mapping ──────────────────────────────────────────────────────────────────────────────────

fn compare_refs(a: &Reference, b: &Reference) -> Ordering {
    let file_a = file_of_id(&a.from);
    let file_b = file_of_id(&b.from);
    if file_a != file_b {
        return cmp(file_a, file_b);
    }
    a.site
        .start_line
        .cmp(&b.site.start_line)
        .then(
            a.site
                .start_col
                .unwrap_or(0)
                .cmp(&b.site.start_col.unwrap_or(0)),
        )
        .then(a.site.end_line.cmp(&b.site.end_line))
        .then(
            a.site
                .end_col
                .unwrap_or(0)
                .cmp(&b.site.end_col.unwrap_or(0)),
        )
        .then_with(|| cmp(a.kind.as_str(), b.kind.as_str()))
        .then_with(|| cmp(&a.from, &b.from))
        .then_with(|| cmp(&a.to, &b.to))
}

/// Repo-relative path of a document, or `None` if it lies outside the indexed root.
pub fn document_path(prefix: &str, relative_path: &str) -> Option<String> {
    let raw = if prefix.is_empty() {
        relative_path.to_string()
    } else {
        format!("{prefix}/{relative_path}")
    }
    .replace('\\', "/");
    // /^[A-Za-z]:\//
    let drive = matches!(raw.as_bytes(), [letter, b':', b'/', ..] if letter.is_ascii_alphabetic());
    if relative_path.starts_with('/') || drive {
        return None; // absolute
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in raw.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop()?;
        } else {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Go interface methods can use term descriptors at declarations and method descriptors at references.
fn alternate_key(key: &str) -> Option<String> {
    if let Some(stem) = key.strip_suffix("().") {
        return Some(format!("{stem}."));
    }
    if key.ends_with('.') && !key.ends_with(").") {
        return Some(format!("{}().", &key[..key.len() - 1]));
    }
    None
}

struct ModuleEntry {
    dotted: String,
    definition: DefinitionId,
}

/// Directory part of a repo path ("" at the root).
fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(slash) => &path[..slash],
        None => "",
    }
}

/// `moduleName`'s answer: the package and dotted module name.
struct ModuleName {
    package: String,
    dotted: String,
}

/// The package and dotted module name (`flask.cli`) of a module symbol; `None` for other symbols.
fn module_name(symbol: &str) -> Option<ModuleName> {
    if !symbol.ends_with('/') && !symbol.ends_with("__init__:") {
        return None; // cheap pre-check
    }
    let parsed = parse_scip_symbol(symbol)?;
    if !is_module_symbol(&parsed) {
        return None;
    }
    let dotted = parsed
        .descriptors
        .iter()
        .filter(|d| d.suffix == DescriptorSuffix::Namespace)
        .map(|d| d.name.as_str())
        .collect::<Vec<_>>()
        .join(".");
    if dotted.is_empty() {
        return None;
    }
    Some(ModuleName {
        package: format!(
            "{}\0{}\0{}",
            parsed.scheme, parsed.manager, parsed.package_name
        ),
        dotted,
    })
}

struct Candidate {
    span: Span,
    from: String,
    target: Rc<Resolved>,
    roles: i64,
}

struct Pending {
    reference: Reference,
    statement: Option<Span>,
    bare: bool,
}

struct Mapper<'a> {
    input: MapInput<'a>,
    language_of: IndexMap<String, FileLanguage>,
    covered: HashSet<FileLanguage>,
    lookup: &'a SymbolLookup,
    docs: Vec<DocumentView<'a>>,
    kinds: HashMap<String, i64>,
    arena: Vec<Definition>,
    definitions: IndexMap<String, Vec<DefinitionId>>,
    resolved: HashMap<String, Option<Rc<Resolved>>>,
    canonical_keys: HashMap<String, String>,
    /// Module symbols by package (`scheme manager name`): dotted module name and where it is defined.
    modules: HashMap<String, Vec<ModuleEntry>>,
    refs: IndexMap<String, Reference>,
    blind: Vec<BlindSpot>,
    misplaced: IndexSet<String>,
    /// Symbols whose definition did not fit its file: their occurrences elsewhere are `blind`.
    lost_definitions: HashSet<String>,
    first_namings: Option<HashMap<String, DefinitionId>>,
    stats: MapStats,
}

impl<'a> Mapper<'a> {
    fn new(input: MapInput<'a>) -> Mapper<'a> {
        let mut language_of = IndexMap::new();
        for file in input.files {
            language_of.insert(file.path.clone(), file.language);
        }
        Mapper {
            input,
            language_of,
            covered: input.languages.iter().copied().collect(),
            lookup: input.lookup,
            docs: Vec::new(),
            kinds: HashMap::new(),
            arena: Vec::new(),
            definitions: IndexMap::new(),
            resolved: HashMap::new(),
            canonical_keys: HashMap::new(),
            modules: HashMap::new(),
            refs: IndexMap::new(),
            blind: Vec::new(),
            misplaced: IndexSet::new(),
            lost_definitions: HashSet::new(),
            first_namings: None,
            stats: MapStats::default(),
        }
    }

    fn run(mut self) -> MapResult {
        self.load_documents();
        self.collect_definitions();
        for view in 0..self.docs.len() {
            self.map_document(view);
        }
        self.map_implementations();
        let mut refs: Vec<Reference> = self.refs.values().cloned().collect();
        refs.sort_by(compare_refs);
        let mut misplaced: Vec<String> = self.misplaced.iter().cloned().collect();
        misplaced.sort_by(|a, b| cmp(a, b));
        MapResult {
            refs,
            misplaced,
            described: self.described_files(),
            uncovered: self.uncovered_files(),
            blind: self.blind,
            stats: self.stats,
        }
    }

    /// Key of a symbol in the definition tables. `local N` symbols are only unique within their document, so
    /// they are keyed by document; every other symbol is global, compared without its package version (the
    /// indexes of several Go modules name each other's packages with different versions).
    fn key(&mut self, view: usize, symbol: &str) -> String {
        if is_local_symbol(symbol) {
            format!("{}\0{symbol}", self.docs[view].path)
        } else {
            self.canonical(symbol)
        }
    }

    fn canonical(&mut self, symbol: &str) -> String {
        if let Some(key) = self.canonical_keys.get(symbol) {
            return key.clone();
        }
        let key = without_version(symbol);
        self.canonical_keys.insert(symbol.to_string(), key.clone());
        key
    }

    fn is_covered(&self, path: &str) -> bool {
        self.language_of
            .get(path)
            .is_some_and(|language| self.covered.contains(language))
    }

    // ── documents ──────────────────────────────────────────────────────────────────────────────────

    fn load_documents(&mut self) {
        let sources = self.input.sources;
        for source in sources {
            for info in &source.index.external_symbols {
                if info.kind != 0 {
                    let key = self.canonical(&info.symbol);
                    self.kinds.insert(key, info.kind);
                }
            }
            for doc in &source.index.documents {
                let path = document_path(&source.path_prefix, &doc.relative_path);
                let text = match &path {
                    Some(path) if self.language_of.contains_key(path) => {
                        (self.input.read_text)(path)
                    }
                    _ => None,
                };
                let (Some(path), Some(text)) = (path, text) else {
                    self.stats.foreign_documents += 1;
                    continue;
                };
                self.stats.documents += 1;
                let view = DocumentView::new(
                    path,
                    doc,
                    encoding_of(doc, source),
                    split_lines(&text).into_iter().map(str::to_string).collect(),
                    source.excludes_bom,
                );
                self.docs.push(view);
                let view = self.docs.len() - 1;
                for info in &doc.symbols {
                    if info.kind != 0 {
                        let key = self.key(view, &info.symbol);
                        self.kinds.insert(key, info.kind);
                    }
                }
            }
        }
    }

    fn collect_definitions(&mut self) {
        for view in 0..self.docs.len() {
            let doc = self.docs[view].doc;
            for occ in &doc.occurrences {
                if occ.symbol_roles & SymbolRole::Definition == 0 || occ.symbol.is_empty() {
                    continue;
                }
                let range = parse_scip_range(&occ.range);
                let span = range.as_ref().and_then(|r| self.docs[view].span(r));
                let (Some(range), Some(span)) = (range, span) else {
                    if range.is_some() {
                        self.stats.out_of_range += 1;
                    } else {
                        self.stats.malformed += 1;
                    }
                    self.misplaced.insert(self.docs[view].path.clone());
                    let key = self.key(view, &occ.symbol);
                    self.lost_definitions.insert(key);
                    continue;
                };
                let definition = Definition {
                    file: self.docs[view].path.clone(),
                    span,
                    text: self.docs[view].text(&span),
                    empty: range.start_line == range.end_line && range.start_char == range.end_char,
                };
                self.arena.push(definition);
                let id = self.arena.len() - 1;
                let key = self.key(view, &occ.symbol);
                self.definitions.entry(key).or_default().push(id);
            }
        }
        let arena = &self.arena;
        for (key, list) in &mut self.definitions {
            list.sort_by(|a, b| compare_definitions(&arena[*a], &arena[*b]));
            let Some(module) = module_name(key) else {
                continue;
            };
            let entry = ModuleEntry {
                dotted: module.dotted,
                definition: list[0],
            };
            self.modules.entry(module.package).or_default().push(entry);
        }
    }

    /// scip-python names the module in `from . import cli` as `cli/__init__:` where the module itself is defined as
    /// `flask.cli/__init__:`, so the two never match. A module symbol nobody defines is taken to be the module of the
    /// same package whose dotted name ends with it, if that is unambiguous (preferring a sibling of the importing file).
    fn relative_module(&self, view: usize, symbol: &str) -> Option<Rc<Resolved>> {
        let module = module_name(symbol)?;
        let suffix = format!(".{}", module.dotted);
        let candidates: Vec<&ModuleEntry> = self
            .modules
            .get(&module.package)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter(|m| m.dotted == module.dotted || m.dotted.ends_with(&suffix))
            .collect();
        let here = dir_of(&self.docs[view].path);
        let siblings: Vec<&ModuleEntry> = candidates
            .iter()
            .copied()
            .filter(|m| dir_of(&self.arena[m.definition].file) == here)
            .collect();
        let chosen = if candidates.len() == 1 {
            candidates[0]
        } else if siblings.len() == 1 {
            siblings[0]
        } else {
            return None;
        };
        let file = &self.arena[chosen.definition].file;
        Some(Rc::new(Resolved {
            id: module_scope_id(file),
            definition: chosen.definition,
            type_like: false,
            module_like: true,
            module_files: vec![file.clone()],
        }))
    }

    /// Files of the covered languages that a SCIP document described.
    fn described_files(&self) -> Vec<String> {
        let mut described: IndexSet<&str> = IndexSet::new();
        for view in &self.docs {
            if self.is_covered(&view.path) {
                described.insert(&view.path);
            }
        }
        let mut out: Vec<String> = described.into_iter().map(str::to_string).collect();
        out.sort_by(|a, b| cmp(a, b));
        out
    }

    /// Files of the covered languages that no SCIP document described.
    fn uncovered_files(&self) -> Vec<String> {
        let described: HashSet<&str> = self.docs.iter().map(|d| d.path.as_str()).collect();
        let mut out: Vec<String> = Vec::new();
        for (path, language) in &self.language_of {
            if self.covered.contains(language) && !described.contains(path.as_str()) {
                out.push(path.clone());
            }
        }
        out.sort_by(|a, b| cmp(a, b));
        out
    }

    // ── targets ────────────────────────────────────────────────────────────────────────────────────

    /// The symbol of ours that a SCIP symbol denotes, from the position of its definition:
    ///
    ///  1. module/package symbols (and zero-width, whole-file definitions): the module scope of the first file
    ///     that defines them (Go packages span several files; the alphabetically first one stands for them);
    ///  2. the innermost symbol at the definition, if the definition identifier is that symbol's name;
    ///  3. else the symbol at the path the SCIP descriptors spell (`Runner#run().` -> `Runner.run`), which
    ///     finds TypeScript overload signatures whose implementation is the symbol we indexed;
    ///  4. else none: the definition is nested in something we do not model as a symbol (a parameter, a local
    ///     variable, a Python instance attribute).
    ///
    /// `local` symbols go through the same steps: a function declared inside a function is local to SCIP but a
    /// symbol of ours (`outer.inner`), and calls to it are references we want.
    ///
    /// A constructor (`Queue#<constructor>().`) stands for its class, as `new Queue()` does in the heuristic
    /// resolver.
    fn resolve_definition(&mut self, key: &str, symbol: &str) -> Option<Rc<Resolved>> {
        if let Some(memo) = self.resolved.get(key) {
            return memo.clone();
        }
        let result = self.compute_definition(key, symbol);
        self.resolved.insert(key.to_string(), result.clone());
        result
    }

    fn compute_definition(&mut self, key: &str, symbol: &str) -> Option<Rc<Resolved>> {
        let definitions: Vec<DefinitionId> = match self.definitions.get(key) {
            Some(list) => list.clone(),
            None => self
                .definitions
                .get(alternate_key(key).as_deref().unwrap_or(""))?
                .clone(),
        };
        if definitions.is_empty() {
            return None;
        }
        let parsed = parse_scip_symbol(symbol);
        let type_like = parsed.as_ref().is_some_and(is_type_symbol)
            || TYPE_KINDS.contains(&self.kinds.get(key).copied().unwrap_or(0));
        let first = definitions[0];

        if parsed.as_ref().is_some_and(is_module_symbol)
            || definitions.iter().all(|d| self.arena[*d].empty)
        {
            let files: IndexSet<&str> = definitions
                .iter()
                .map(|d| self.arena[*d].file.as_str())
                .collect();
            return Some(Rc::new(Resolved {
                id: module_scope_id(&self.arena[first].file),
                definition: first,
                type_like: false,
                module_like: true,
                module_files: files.into_iter().map(str::to_string).collect(),
            }));
        }

        let path = parsed.as_ref().and_then(symbol_path);
        // several definitions of one symbol (scip-python gives a nested `def parse` inside `Parser.parse_tuple` the
        // symbol of the method `Parser.parse`): the one at the path the symbol spells, else the first
        let mut named: Option<(&'a SymbolEntry, DefinitionId)> = None;
        for definition in &definitions {
            let Some(entry) = self.named_entry(*definition) else {
                continue;
            };
            if self.first_naming().get(&entry.symbol.id) != Some(definition) {
                continue;
            }
            if path.as_deref().is_some_and(|path| entry.base_path == path) {
                named = Some((entry, *definition));
                break;
            }
            if named.is_none() {
                named = Some((entry, *definition));
            }
        }
        if let Some((entry, definition)) = named {
            return Some(self.target(parsed.as_ref(), entry, definition, type_like));
        }

        if let Some(path) = &path {
            for definition in &definitions {
                let found = self
                    .lookup
                    .entry(&format!("{}#{path}", self.arena[*definition].file));
                if let Some(found) = found {
                    if !found.anchor_only {
                        return Some(self.target(parsed.as_ref(), found, *definition, type_like));
                    }
                }
            }
        }
        None
    }

    /// A Python call `x.Name(...)` whose target is named otherwise. scip-python 0.6.6 sends names that a package
    /// re-exports through `from .x import *` / `__all__` to a wrong sibling (django: every `models.AutoField(` to
    /// `DateTimeField`), so such a site is left to the heuristic resolver. Bare names are not checked: an alias
    /// (`from x import A as B; B()`) or `cls()` is spelled otherwise on purpose.
    fn misnamed(&self, view: usize, span: &Span, target: &Resolved) -> bool {
        let view = &self.docs[view];
        if target.module_like || self.language_of.get(&view.path) != Some(&FileLanguage::Python) {
            return false;
        }
        let line_exists = usize::try_from(span.start_line - 1)
            .ok()
            .is_some_and(|line| line < view.lines.len());
        if !line_exists
            || span.start_line != span.end_line
            || view.unit(span.start_line, span.start_col - 1) != Some(u16::from(b'.'))
        {
            return false;
        }
        let text = view.text(span);
        let symbol = self.lookup.get(&target.id);
        let (Some(symbol), Some(text)) = (symbol, text) else {
            return false;
        };
        // /^\w+$/
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
        text != strip_duplicate_suffix(last_segment(&symbol.path))
    }

    /// Of a symbol defined several times (scip-python: a nested `def parse` in `Parser.parse_tuple` has the symbol
    /// of the method `Parser.parse`), the definition nested in a function around the occurrence, if there is one:
    /// `parse()` inside `parse_tuple` calls the nested one. Elsewhere `resolve_definition` decides.
    fn nearest_definition(
        &self,
        key: &str,
        file: &str,
        at: &Span,
        target: Rc<Resolved>,
    ) -> Rc<Resolved> {
        let Some(definitions) = self.definitions.get(key) else {
            return target;
        };
        if definitions.len() < 2 {
            return target;
        }
        let mut best: Option<(&SymbolEntry, &SymbolEntry, DefinitionId)> = None;
        for definition in definitions {
            if self.arena[*definition].file != file {
                continue;
            }
            let entry = self.named_entry(*definition);
            let parent = entry
                .and_then(|entry| entry.symbol.parent.as_deref())
                .filter(|parent| !parent.is_empty())
                .and_then(|parent| self.lookup.entry(parent));
            let (Some(entry), Some(parent)) = (entry, parent) else {
                continue;
            };
            if parent.symbol.kind != IndexedKind::Function
                && parent.symbol.kind != IndexedKind::Method
            {
                continue;
            }
            if !span_contains(&parent.span, at.start_line, at.start_col) {
                continue;
            }
            // the innermost function around the occurrence that has such a definition
            if best.is_none_or(|(_, best_parent, _)| {
                span_contains(
                    &best_parent.span,
                    parent.span.start_line,
                    parent.span.start_col,
                )
            }) {
                best = Some((entry, parent, *definition));
            }
        }
        match best {
            Some((entry, _, definition)) if entry.symbol.id != target.id => Rc::new(Resolved {
                id: entry.symbol.id.clone(),
                definition,
                type_like: target.type_like,
                module_like: target.module_like,
                module_files: target.module_files.clone(),
            }),
            _ => target,
        }
    }

    /// The innermost symbol at a definition, when the definition's identifier is that symbol's name.
    fn named_entry(&self, definition: DefinitionId) -> Option<&'a SymbolEntry> {
        let definition = &self.arena[definition];
        let entry = self.lookup.innermost_entry(
            &definition.file,
            definition.span.start_line,
            Some(definition.span.start_col),
        )?;
        (!entry.anchor_only && names_symbol(entry, definition.text.as_deref())).then_some(entry)
    }

    /// Per symbol, the first definition that names it. A symbol's own name comes before anything declared in its
    /// body, and something declared there can have the same name: a Go function `ExprCall` with a local
    /// `interface { ExprCall() }`, a Python parameter named like its function. Those are not the symbol (a call of
    /// the local interface's method is no recursion).
    fn first_naming(&mut self) -> &HashMap<String, DefinitionId> {
        if self.first_namings.is_none() {
            let mut first: HashMap<String, DefinitionId> = HashMap::new();
            for list in self.definitions.values() {
                for definition in list {
                    let Some(entry) = self.named_entry(*definition) else {
                        continue;
                    };
                    let earlier = first.get(&entry.symbol.id).is_none_or(|known| {
                        compare_definitions(&self.arena[*definition], &self.arena[*known])
                            == Ordering::Less
                    });
                    if earlier {
                        first.insert(entry.symbol.id.clone(), *definition);
                    }
                }
            }
            self.first_namings = Some(first);
        }
        self.first_namings.get_or_insert_with(HashMap::new)
    }

    fn target(
        &self,
        parsed: Option<&ScipSymbol>,
        entry: &SymbolEntry,
        definition: DefinitionId,
        type_like: bool,
    ) -> Rc<Resolved> {
        let mut id = &entry.symbol.id;
        if let Some(parent) = &entry.symbol.parent {
            if parsed.is_some_and(is_constructor_symbol) && self.lookup.get(parent).is_some() {
                id = parent; // `new Queue()` calls the class
            }
        }
        Rc::new(Resolved {
            id: id.clone(),
            definition,
            type_like,
            module_like: false,
            module_files: Vec::new(),
        })
    }

    // ── occurrences ────────────────────────────────────────────────────────────────────────────────

    fn add(&mut self, reference: Reference) {
        let col = |col: Option<i64>| col.map_or_else(|| "undefined".to_string(), |c| c.to_string());
        let key = format!(
            "{}\0{}\0{}\0{}:{}-{}:{}",
            reference.from,
            reference.to,
            reference.kind,
            reference.site.start_line,
            col(reference.site.start_col),
            reference.site.end_line,
            col(reference.site.end_col),
        );
        self.refs.entry(key).or_insert(reference);
    }

    fn map_document(&mut self, view: usize) {
        if !self.is_covered(&self.docs[view].path) {
            return;
        }
        let doc = self.docs[view].doc;
        let path = self.docs[view].path.clone();

        let mut candidates: Vec<Candidate> = Vec::new();
        for occ in &doc.occurrences {
            if occ.symbol.is_empty() || occ.symbol_roles & SymbolRole::Definition != 0 {
                continue;
            }
            let key = self.key(view, &occ.symbol);
            let target = match self.resolve_definition(&key, &occ.symbol) {
                Some(target) => Some(target),
                None if self.definitions.contains_key(&key) => None,
                None => self.relative_module(view, &occ.symbol),
            };
            let Some(target) = target else {
                if self.definitions.contains_key(&key) {
                    self.stats.unresolved_targets += 1;
                } else if is_local_symbol(&occ.symbol) || self.lost_definitions.contains(&key) {
                    let range = parse_scip_range(&occ.range);
                    let span = range.as_ref().and_then(|r| self.docs[view].span(r));
                    if let Some(span) = span {
                        // a member (`ns.f`). A plain name: in Python a keyword argument or the like; in TypeScript the
                        // binding of an import the tool could not find (a package importing itself by its own name)
                        let member = self.docs[view].unit(span.start_line, span.start_col - 1)
                            == Some(u16::from(b'.'));
                        let unresolved_import = self
                            .language_of
                            .get(&path)
                            .is_some_and(|language| TS_FILE_LANGUAGES.contains(language));
                        if member || unresolved_import || self.lost_definitions.contains(&key) {
                            self.blind.push(BlindSpot {
                                file: path.clone(),
                                line: span.start_line,
                                col: span.start_col,
                            });
                        }
                    }
                }
                continue;
            };
            let Some(range) = parse_scip_range(&occ.range) else {
                self.stats.malformed += 1;
                self.misplaced.insert(path.clone());
                continue;
            };
            let Some(span) = self.docs[view].span(&range) else {
                self.stats.out_of_range += 1;
                self.misplaced.insert(path.clone());
                continue;
            };
            let target = self.nearest_definition(&key, &path, &span, target);
            let from = self
                .lookup
                .from_id(&path, span.start_line, Some(span.start_col));
            // an occurrence of a symbol inside itself: only a call counts (recursion), decided once it is classified
            candidates.push(Candidate {
                span,
                from,
                target,
                roles: occ.symbol_roles,
            });
        }
        if candidates.is_empty() {
            return;
        }

        // The pack classifies each occurrence. For references to modules it also picks the file that stands for
        // the module (its own import resolution, e.g. Go's `queue/queue.go` before `queue/deadletter.go`), and
        // we need the enclosing top-level statement.
        let classified: Option<Vec<ProviderClassification>> =
            match self.classify(&path, &candidates) {
                Ok(classified) => classified,
                Err(error) => {
                    // One file the pack cannot handle must not cost the language its precise references.
                    (self.input.warn)(&format!(
                        "{path}: sites could not be classified ({}); using fallback kinds",
                        error.message
                    ));
                    None
                }
            };

        // Imports of a whole module (`import * as ns from "./x"`, `import "./x"`, `export * from "./x"`, Go
        // package imports) have no binding to classify; the quoted module specifier stands for them. They are
        // redundant when the same statement imports names: those are references to the names themselves.
        let mut pending: Vec<Pending> = Vec::new();
        for (i, c) in candidates.iter().enumerate() {
            let kind: ReferenceKind;
            let site: Span;
            let mut bare = false;
            let info = classified.as_ref().and_then(|list| list.get(i));
            let has_specifier = info.is_some_and(|info| info.specifier.is_some());
            let mut cls: Option<ClassifiedReference> = info.and_then(|info| info.site);
            if let Some(read) = cls.filter(|cls| cls.kind == ReferenceKind::Read) {
                // Variables and functions used as values remain reads;
                // a class used as a namespace is not one, and falls through to the rules below like any unclassified
                // occurrence. The indexers do not tell reads from writes (scip-typescript sets no role, the others say
                // "read" for everything), the pack's syntax does; a WriteAccess role, when there is one, wins.
                let target = self.lookup.get(&c.target.id);
                let target_kind = target.map(|target| target.kind);
                let callable = (target_kind == Some(IndexedKind::Function)
                    || target_kind == Some(IndexedKind::Method))
                    && c.roles & SymbolRole::Import == 0;
                if (target_kind != Some(IndexedKind::Variable) && !callable)
                    || target.is_some_and(|target| read.bare && self.is_member(target))
                {
                    cls = None;
                } else if c.roles & SymbolRole::WriteAccess != 0 {
                    cls = Some(ClassifiedReference {
                        kind: ReferenceKind::Write,
                        site: read.site,
                        bare: false,
                    });
                }
            }
            if let Some(cls) = cls {
                kind = cls.kind;
                site = cls.site;
                // The quoted module of a type-only import (`import type * as ns from "./x"`) is a module reference like
                // any other: redundant when the statement names what it imports.
                bare = kind == ReferenceKind::TypeRef && c.target.module_like && has_specifier;
            } else if c.target.module_like && has_specifier {
                kind = ReferenceKind::Import;
                site = c.span;
                bare = true;
            } else if c.roles & SymbolRole::Import != 0 {
                kind = ReferenceKind::Import;
                site = c.span;
            } else if c.roles & SymbolRole::WriteAccess != 0 {
                kind = ReferenceKind::Write;
                site = c.span;
            } else if c.target.type_like {
                kind = ReferenceKind::TypeRef;
                site = c.span;
            } else {
                continue;
            }
            if kind == ReferenceKind::Call && self.misnamed(view, &c.span, &c.target) {
                self.blind.push(BlindSpot {
                    file: path.clone(),
                    line: c.span.start_line,
                    col: c.span.start_col,
                });
                continue;
            }
            let module_file = info.and_then(|info| info.module_file.as_deref());
            pending.push(Pending {
                reference: Reference {
                    provider: None,
                    from: c.from.clone(),
                    to: match module_file {
                        Some(file) => module_scope_id(file),
                        None => c.target.id.clone(),
                    },
                    kind,
                    site: Range {
                        start_line: site.start_line,
                        end_line: site.end_line,
                        start_col: Some(site.start_col),
                        end_col: Some(site.end_col),
                    },
                    resolution: Resolution::Precise,
                },
                statement: if bare {
                    info.and_then(|info| info.statement)
                } else {
                    None
                },
                bare,
            });
        }
        // What a statement names: import specifiers, type-only ones (`type-ref`) included. A type reference cannot
        // lie inside an import statement otherwise.
        let named: Vec<(String, i64, i64)> = pending
            .iter()
            .filter(|p| {
                (p.reference.kind == ReferenceKind::Import
                    || p.reference.kind == ReferenceKind::TypeRef)
                    && !p.reference.to.ends_with('#')
            })
            .map(|p| {
                (
                    p.reference.from.clone(),
                    p.reference.site.start_line,
                    p.reference.site.start_col.unwrap_or(1),
                )
            })
            .collect();
        for Pending {
            reference,
            statement,
            bare,
        } in pending
        {
            if let (true, Some(statement)) = (bare, statement) {
                let names_imports = named.iter().any(|(from, line, col)| {
                    *from == reference.from && span_contains(&statement, *line, *col)
                });
                if names_imports {
                    continue;
                }
            }
            if reference.from != reference.to
                || reference.kind == ReferenceKind::Call
                || reference.kind == ReferenceKind::Read
            {
                self.add(reference);
            }
        }
    }

    /// Is this symbol a member of a class, interface, type or enum (a field, a property)?
    fn is_member(&self, symbol: &IndexedSymbol) -> bool {
        let parent = symbol
            .parent
            .as_deref()
            .and_then(|parent| self.lookup.get(parent));
        parent.is_some_and(|parent| {
            matches!(
                parent.kind,
                IndexedKind::Class | IndexedKind::Interface | IndexedKind::Type | IndexedKind::Enum
            )
        })
    }

    /// Ask the language pack about every candidate (kind and site, and for modules the file and statement).
    fn classify(
        &mut self,
        path: &str,
        candidates: &[Candidate],
    ) -> Result<Option<Vec<ProviderClassification>>, Error> {
        let Some(classify) = self.input.classify else {
            return Ok(None);
        };
        let requests: Vec<ClassificationRequest> = candidates
            .iter()
            .map(|c| ClassificationRequest {
                span: c.span,
                module_files: if c.target.module_like {
                    c.target.module_files.clone()
                } else {
                    Vec::new()
                },
            })
            .collect();
        let results = classify(path, &requests)?;
        self.stats.classify_errors += results
            .as_ref()
            .map_or(0, |results| results.iter().filter(|r| r.failed).count())
            as i64;
        Ok(results)
    }

    // ── relationships ──────────────────────────────────────────────────────────────────────────────

    /// `is_implementation` relationships: `X` implements `Y`. Skipped when an occurrence already produced an
    /// `extends`/`implements` reference between the two, and for members whose owners are related by `extends`
    /// (an override is not an implementation).
    fn map_implementations(&mut self) {
        let mut heritage: HashSet<String> = HashSet::new();
        let mut extends_pairs: HashSet<String> = HashSet::new();
        for reference in self.refs.values() {
            if reference.kind == ReferenceKind::Extends
                || reference.kind == ReferenceKind::Implements
            {
                heritage.insert(format!("{}\0{}", reference.from, reference.to));
            }
            if reference.kind == ReferenceKind::Extends {
                extends_pairs.insert(format!("{}\0{}", reference.from, reference.to));
            }
        }
        for view in 0..self.docs.len() {
            if !self.is_covered(&self.docs[view].path) {
                continue;
            }
            let doc = self.docs[view].doc;
            for info in &doc.symbols {
                if !info.relationships.iter().any(|r| r.is_implementation) {
                    continue;
                }
                if is_local_symbol(&info.symbol) {
                    continue;
                }
                let key = self.canonical(&info.symbol);
                let Some(implementer) = self.resolve_definition(&key, &info.symbol) else {
                    continue;
                };
                for rel in &info.relationships {
                    if !rel.is_implementation || is_local_symbol(&rel.symbol) {
                        continue;
                    }
                    let key = self.canonical(&rel.symbol);
                    let Some(target) = self.resolve_definition(&key, &rel.symbol) else {
                        continue;
                    };
                    if target.id == implementer.id {
                        continue;
                    }
                    if heritage.contains(&format!("{}\0{}", implementer.id, target.id)) {
                        continue;
                    }
                    if self.is_override(&implementer.id, &target.id, &extends_pairs) {
                        continue;
                    }
                    let site = self.arena[implementer.definition].span;
                    self.add(Reference {
                        provider: None,
                        from: implementer.id.clone(),
                        to: target.id.clone(),
                        kind: ReferenceKind::Implements,
                        site: Range {
                            start_line: site.start_line,
                            end_line: site.end_line,
                            start_col: Some(site.start_col),
                            end_col: Some(site.end_col),
                        },
                        resolution: Resolution::Precise,
                    });
                }
            }
        }
    }

    fn is_override(&self, from: &str, to: &str, extends_pairs: &HashSet<String>) -> bool {
        let from_parent = self.lookup.get(from).and_then(|s| s.parent.as_deref());
        let to_parent = self.lookup.get(to).and_then(|s| s.parent.as_deref());
        match (from_parent, to_parent) {
            (Some(from_parent), Some(to_parent)) => {
                extends_pairs.contains(&format!("{from_parent}\0{to_parent}"))
            }
            _ => false,
        }
    }
}

/// `segment.replace(/~\d+$/, "")`.
fn strip_duplicate_suffix(segment: &str) -> &str {
    let digits = segment.trim_end_matches(|c: char| c.is_ascii_digit());
    match digits.strip_suffix('~') {
        Some(stem) if digits.len() < segment.len() => stem,
        _ => segment,
    }
}

/// Map decoded SCIP indexes to precise references. See the file comment.
pub fn map_scip(input: MapInput<'_>) -> MapResult {
    Mapper::new(input).run()
}
