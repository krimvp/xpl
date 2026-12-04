//! Port of `packages/indexer/src/scip/artifact.ts`.
//!
//! SCIP declarations from an artifact bound to the source snapshot consumed by its producer.

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::util::{js_entries, utf16_slice, JsonMap};
use xpl_core::{
    hash_text, split_lines, AnalysisCapabilities, AnalysisCapability, AnalysisReport,
    AnalysisResult, AnalysisStatus, CapabilitySupport, Error, FileLanguage, IndexedSymbol, Ordered,
    Range, ReferenceKind, Resolution, SymbolKind, RELATIONSHIP_CAPABILITIES,
};

use crate::ast::{span_contains, Span, SpanIndex};
use crate::files::FILE_LANGUAGES;
use crate::languages::types::ConfigurationReader;
use crate::providers::{
    normalize_provider_range, provider_range, BlindSpot, ColumnEncoding, IndexProvider,
    ProviderDeclaration, ProviderInput, ProviderOutput, ProviderRange, ProviderRelationship,
};

use super::node::{file_url_to_path, path};
use super::proto::{
    decode_index, parse_scip_range, PositionEncoding, ScipDocument, ScipIndex,
    ScipSymbolInformation, SymbolRole,
};
use super::symbol::{is_local_symbol, parse_scip_symbol, symbol_path, DescriptorSuffix};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScipArtifactManifest {
    /// SHA-256 of the exact protobuf bytes, recorded after a successful producer run.
    pub artifact_sha256: String,
    /// xpl hashes captured before generation, checked again after generation. Never stamp old artifacts.
    pub source_hashes: IndexMap<String, String>,
    /// Required when the producer omits position_encoding. Not the metadata's text encoding.
    pub default_encoding: Option<ColumnEncoding>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScipArtifactOptions {
    pub artifact: Vec<u8>,
    /// JSON from disk is validated before any facts are imported.
    pub manifest: Option<Value>,
    /// Closed xpl language values; an unknown source extension is text.
    pub languages: Option<Vec<FileLanguage>>,
}

fn capabilities() -> AnalysisCapabilities {
    [
        AnalysisCapability::Symbols,
        AnalysisCapability::DeclarationRanges,
        AnalysisCapability::Nesting,
        AnalysisCapability::TypeRef,
        AnalysisCapability::Read,
        AnalysisCapability::Write,
        AnalysisCapability::Import,
    ]
    .into_iter()
    .map(|capability| (capability, CapabilitySupport::Partial))
    .collect()
}

/// `KINDS[kind]`: the kind of ours a `SymbolInformation.Kind` stands for.
fn kind_of(kind: i64) -> Option<SymbolKind> {
    Some(match kind {
        7 | 49 => SymbolKind::Class,
        11 => SymbolKind::Enum,
        21 | 42 | 53 => SymbolKind::Interface,
        54 | 55 | 59 => SymbolKind::Type,
        17 => SymbolKind::Function,
        9 | 26 | 66 | 67 | 68 | 69 | 70 | 71 | 80 => SymbolKind::Method,
        8 | 12 | 15 | 37 | 41 | 61 | 79 | 82 => SymbolKind::Variable,
        _ => return None,
    })
}

const TYPE_KINDS: &[SymbolKind] = &[
    SymbolKind::Class,
    SymbolKind::Interface,
    SymbolKind::Enum,
    SymbolKind::Type,
];

const LIMITS: [&str; 3] = [
    "Only definitions with producer-supplied full ranges become checked symbols; synthetic and identifier-only definitions are omitted.",
    "Declaration ranges may omit leading documentation. Unspecified symbol kinds remain other.",
    "Overloads use source-ordered suffixes; reordering declarations can change their IDs.",
];

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `/^sha256-v2:[a-f0-9]{12}$/`.
fn is_source_hash(text: &str) -> bool {
    text.strip_prefix("sha256-v2:").is_some_and(|hex| {
        hex.len() == 12
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn manifest_of(value: &Value, bytes: &[u8]) -> Result<ScipArtifactManifest, Error> {
    // An array is an object too, but it has neither key.
    let fields = match value {
        Value::Object(map)
            if map.contains_key("artifactSha256") && map.contains_key("sourceHashes") =>
        {
            map
        }
        _ => {
            return Err(Error::new(
                "SCIP manifest requires artifactSha256 and pre-generation sourceHashes",
            ))
        }
    };
    let digest = sha256_hex(bytes);
    if fields.get("artifactSha256").and_then(Value::as_str) != Some(digest.as_str()) {
        return Err(Error::new(
            "SCIP artifact digest does not match its manifest; regenerate both together",
        ));
    }
    let source_hashes = match fields.get("sourceHashes") {
        Some(Value::Object(hashes))
            if hashes
                .values()
                .all(|h| h.as_str().is_some_and(is_source_hash)) =>
        {
            hashes
        }
        _ => {
            return Err(Error::new(
                "SCIP manifest sourceHashes must contain xpl source hashes",
            ))
        }
    };
    let default_encoding = match fields.get("defaultEncoding") {
        None => None,
        Some(Value::String(encoding)) if encoding == "utf8" => Some(ColumnEncoding::Utf8),
        Some(Value::String(encoding)) if encoding == "utf16" => Some(ColumnEncoding::Utf16),
        Some(Value::String(encoding)) if encoding == "utf32" => Some(ColumnEncoding::Utf32),
        Some(_) => {
            return Err(Error::new(
                "SCIP manifest defaultEncoding must be utf8, utf16 or utf32",
            ))
        }
    };
    Ok(ScipArtifactManifest {
        artifact_sha256: digest,
        source_hashes: source_hashes
            .iter()
            .filter_map(|(file, hash)| Some((file.clone(), hash.as_str()?.to_string())))
            .collect(),
        default_encoding,
    })
}

fn range_of(raw: &[i64], encoding: ColumnEncoding) -> Option<ProviderRange> {
    let r = parse_scip_range(raw)?;
    Some(ProviderRange {
        start: (r.start_line, r.start_char),
        end: (r.end_line, r.end_char),
        encoding,
    })
}

fn contains(a: &Span, b: &Span) -> bool {
    span_contains(a, b.start_line, b.start_col) && span_contains(a, b.end_line, b.end_col)
}

/// A key that is the same for two symbols exactly when their package fields and descriptors are the same
/// (`parent`: without the last descriptor).
fn descriptor_key(raw: &str, parent: bool) -> Option<String> {
    let parsed = parse_scip_symbol(raw)?;
    let count = parsed.descriptors.len() - usize::from(parent);
    let descriptors: Vec<Value> = parsed.descriptors[..count]
        .iter()
        .map(|d| json!({ "name": d.name, "suffix": d.suffix.as_str(), "disambiguator": d.disambiguator }))
        .collect();
    Some(
        json!([
            parsed.scheme,
            parsed.manager,
            parsed.package_name,
            parsed.version,
            descriptors
        ])
        .to_string(),
    )
}

fn valid_path(path: &str) -> bool {
    // /^[A-Za-z]:/
    let drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    !path.is_empty()
        && !path.contains('\\')
        && !path.contains('\0')
        && !drive
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

struct Definition<'a> {
    fact: ProviderDeclaration,
    span: Span,
    info: Option<&'a ScipSymbolInformation>,
    raw: &'a str,
}

struct Described<'a> {
    doc: &'a ScipDocument,
    lines: Vec<&'a str>,
    encoding: ColumnEncoding,
}

/// What an occurrence points at: a symbol the syntax provider already has, or a definition of the artifact.
struct Target<'a> {
    identity: &'a str,
    kind: SymbolKind,
}

fn span_range(span: &Span) -> Range {
    Range {
        start_line: span.start_line,
        start_col: Some(span.start_col),
        end_line: span.end_line,
        end_col: Some(span.end_col),
    }
}

/// A `Record<string, string>` in the order JavaScript lists its keys: array indices first, in numeric order.
fn js_record(record: IndexMap<String, String>) -> IndexMap<String, String> {
    let map: JsonMap = record
        .into_iter()
        .map(|(key, value)| (key, Value::String(value)))
        .collect();
    js_entries(&map)
        .into_iter()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
        .collect()
}

/// The provider `scip_artifact_provider` makes.
pub struct ScipArtifactProvider {
    bytes: Vec<u8>,
    manifest: Option<ScipArtifactManifest>,
    index: ScipIndex,
    languages: Vec<FileLanguage>,
}

/// Independent provider. Existing SCIP tool adapters still upgrade syntax-extracted references.
///
/// Fails, as TypeScript throws, on a manifest that does not fit the artifact and on bytes that are no SCIP index.
pub fn scip_artifact_provider(options: ScipArtifactOptions) -> Result<ScipArtifactProvider, Error> {
    // Copy bytes and manifest: a caller cannot change the attested pair after constructing the provider.
    let bytes = options.artifact;
    let manifest = match &options.manifest {
        None => None,
        Some(value) => Some(manifest_of(value, &bytes)?),
    };
    let index = decode_index(&bytes)?;
    Ok(ScipArtifactProvider {
        bytes,
        manifest,
        index,
        languages: options.languages.unwrap_or_else(|| FILE_LANGUAGES.to_vec()),
    })
}

const ID: &str = "scip-artifact";

impl ConfigurationReader for ScipArtifactProvider {}

impl IndexProvider for ScipArtifactProvider {
    fn id(&self) -> &str {
        ID
    }

    fn languages(&self) -> &[FileLanguage] {
        &self.languages
    }

    fn capabilities(&self) -> AnalysisCapabilities {
        capabilities()
    }

    fn analyze(&self, input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        let index = &self.index;
        let manifest = self.manifest.as_ref();
        if !index.metadata.project_root.is_empty() {
            if !index.metadata.project_root.starts_with("file:") {
                return Err(Error::new("SCIP project_root must be a file URI"));
            }
            if path::resolve(&[&file_url_to_path(&index.metadata.project_root)?])
                != path::resolve(&[input.root])
            {
                return Err(Error::new(
                    "SCIP project_root differs from the indexed root; regenerate at this root",
                ));
            }
        }
        if index.metadata.text_document_encoding == 2 {
            return Err(Error::new(
                "SCIP UTF-16 source files are unsupported; xpl reads UTF-8 source",
            ));
        }
        let sources: IndexMap<&str, &str> = input
            .sources
            .iter()
            .filter(|s| input.languages.contains(&s.language))
            .map(|s| (s.path.as_str(), s.text.as_str()))
            .collect();
        let mut diagnostics: Vec<String> = Vec::new();
        let mut definitions: IndexMap<String, Definition> = IndexMap::new();
        let mut existing_targets: IndexMap<String, &IndexedSymbol> = IndexMap::new();
        let syntax_files: HashSet<&str> = input.symbols.iter().map(|s| s.file.as_str()).collect();
        let identifier_key = |file: &str, span: &Span| {
            format!(
                "{file}\0{}:{}-{}:{}",
                span.start_line, span.start_col, span.end_line, span.end_col
            )
        };
        let mut existing_by_identifier: HashMap<String, Option<&IndexedSymbol>> = HashMap::new();
        for symbol in input.symbols {
            let Some(entry) = input.lookup.entry(&symbol.id) else {
                continue;
            };
            let Some(identifier) = &entry.identifier else {
                continue;
            };
            if entry.anchor_only {
                continue;
            }
            let key = identifier_key(&symbol.file, identifier);
            let unique = !existing_by_identifier.contains_key(&key);
            existing_by_identifier.insert(key, unique.then_some(symbol));
        }
        let mut joined_identities: HashMap<&str, String> = HashMap::new();
        let mut ambiguous: IndexSet<String> = IndexSet::new();
        let mut source_hashes: IndexMap<String, String> = IndexMap::new();
        let mut documents: IndexMap<&str, Described> = IndexMap::new();
        let identity = |file: &str, symbol: &str| {
            if is_local_symbol(symbol) {
                format!("{file}\0{symbol}")
            } else {
                symbol.to_string()
            }
        };
        for doc in &index.documents {
            let file = doc.relative_path.as_str();
            let text = sources.get(file).copied();
            let Some(text) = text.filter(|_| valid_path(file)) else {
                diagnostics.push(format!(
                    "{file}: document is outside discovered source files; generated/external paths are not imported"
                ));
                continue;
            };
            let source_hash = match &doc.text {
                Some(embedded) => Some(hash_text(embedded)),
                None => manifest.and_then(|m| m.source_hashes.get(file).cloned()),
            };
            let Some(source_hash) = source_hash.filter(|hash| *hash == hash_text(text)) else {
                diagnostics.push(format!(
                    "{file}: source snapshot missing or stale; regenerate artifact and manifest together"
                ));
                continue;
            };
            if documents.contains_key(file) {
                return Err(Error::new(format!("{file}: duplicate SCIP document")));
            }
            let encoding = match doc.position_encoding {
                PositionEncoding::Utf8 => Some(ColumnEncoding::Utf8),
                PositionEncoding::Utf16 => Some(ColumnEncoding::Utf16),
                PositionEncoding::Utf32 => Some(ColumnEncoding::Utf32),
                0 => manifest.and_then(|m| m.default_encoding),
                _ => None,
            };
            let Some(encoding) = encoding else {
                diagnostics.push(format!(
                    "{file}: position encoding unknown; set manifest.defaultEncoding only after verifying the producer"
                ));
                continue;
            };
            let lines = split_lines(text);
            source_hashes.insert(file.to_string(), source_hash);
            let infos: HashMap<&str, &ScipSymbolInformation> = doc
                .symbols
                .iter()
                .map(|info| (info.symbol.as_str(), info))
                .collect();
            for occ in &doc.occurrences {
                if occ.symbol_roles & SymbolRole::Definition == 0 || occ.symbol.is_empty() {
                    continue;
                }
                let symbol = occ.symbol.as_str();
                let info = infos.get(symbol).copied();
                let info_kind = info.map_or(0, |info| info.kind);
                let parsed = parse_scip_symbol(symbol);
                let path = parsed.as_ref().and_then(symbol_path);
                // `!path`: a path that is the empty string counts as none
                let has_path = path.as_deref().is_some_and(|path| !path.is_empty());
                let identifier = range_of(&occ.range, encoding);
                let declaration = range_of(&occ.enclosing_range, encoding);
                let id_span = identifier
                    .as_ref()
                    .and_then(|range| normalize_provider_range(&lines, range));
                let span = declaration
                    .as_ref()
                    .and_then(|range| normalize_provider_range(&lines, range));
                let key = identity(file, symbol);
                if definitions.contains_key(&key) || existing_targets.contains_key(&key) {
                    ambiguous.insert(key.clone());
                }
                let single_line = id_span.filter(|span| span.start_line == span.end_line);
                let name: Option<&str> = single_line.and_then(|span| {
                    let line = lines.get(usize::try_from(span.start_line - 1).ok()?)?;
                    Some(utf16_slice(
                        line,
                        (span.start_col - 1) as usize,
                        span.end_col as usize,
                    ))
                });
                // `info?.displayName || parsed?.descriptors.at(-1)?.name`
                let expected: Option<&str> = info
                    .map(|info| info.display_name.as_str())
                    .filter(|name| !name.is_empty())
                    .or_else(|| {
                        parsed
                            .as_ref()
                            .and_then(|parsed| parsed.descriptors.last())
                            .map(|last| last.name.as_str())
                    });
                // Match the actual identifier, never another same-name identifier inside the declaration.
                if syntax_files.contains(file) {
                    if !has_path || kind_of(info_kind).is_none() {
                        diagnostics.push(format!(
                            "{file}: {symbol}: unsupported descriptor or kind; syntax update omitted"
                        ));
                        continue;
                    }
                    let existing = id_span
                        .and_then(|span| existing_by_identifier.get(&identifier_key(file, &span)))
                        .copied()
                        .flatten();
                    let Some(existing) = existing.filter(|_| name == expected) else {
                        diagnostics.push(format!(
                            "{file}: {symbol}: no unique checked identifier match; syntax update omitted"
                        ));
                        continue;
                    };
                    if let Some(other) = joined_identities.get(existing.id.as_str()) {
                        if !other.is_empty() && *other != key {
                            ambiguous.insert(other.clone());
                            ambiguous.insert(key.clone());
                        }
                    }
                    joined_identities.insert(existing.id.as_str(), key.clone());
                    existing_targets.insert(key.clone(), existing);
                }
                let (Some(_), Some(name), Some(span)) = (
                    single_line,
                    name,
                    span.filter(|span| id_span.is_some_and(|id| contains(span, &id))),
                ) else {
                    diagnostics.push(format!(
                        "{file}: {symbol}: full declaration/identifier range missing or invalid; definition omitted"
                    ));
                    continue;
                };
                if (!is_local_symbol(symbol) && !has_path)
                    || name.is_empty()
                    || expected.is_some_and(|expected| {
                        !expected.is_empty() && name != expected && info_kind != 9
                    })
                {
                    diagnostics.push(format!(
                        "{file}: {symbol}: unsupported descriptor or identifier spelling; definition omitted"
                    ));
                    continue;
                }
                let declaration_path = path.as_deref().unwrap_or(name);
                if declaration_path.contains(['#', '~']) {
                    diagnostics.push(format!(
                        "{file}: {symbol}: descriptor collides with canonical ID punctuation; definition omitted"
                    ));
                    continue;
                }
                definitions.insert(
                    key.clone(),
                    Definition {
                        raw: symbol,
                        info,
                        span,
                        fact: ProviderDeclaration {
                            identity: key.clone(),
                            file: file.to_string(),
                            name: name.to_string(),
                            path: Some(match existing_targets.get(&key) {
                                Some(existing) => existing.path.clone(),
                                None => declaration_path.to_string(),
                            }),
                            kind: kind_of(info_kind).unwrap_or(SymbolKind::Other),
                            parent: None,
                            parent_path: None,
                            identifier,
                            declaration,
                            anchor_only: false,
                        },
                    },
                );
                if kind_of(info_kind).is_none() {
                    diagnostics.push(format!(
                        "{file}: {symbol}: kind {info_kind} mapped to other"
                    ));
                }
            }
            documents.insert(
                file,
                Described {
                    doc,
                    lines,
                    encoding,
                },
            );
        }
        for key in &ambiguous {
            diagnostics.push(format!(
                "{key}: multiple definitions for one identity; all omitted"
            ));
            definitions.shift_remove(key);
            existing_targets.shift_remove(key);
        }
        let placed_files: IndexSet<String> =
            definitions.values().map(|d| d.fact.file.clone()).collect();
        let mut nesting_files: IndexSet<String> = placed_files
            .iter()
            .filter(|f| !syntax_files.contains(f.as_str()))
            .cloned()
            .collect();
        let mut checked_parents: IndexSet<String> = IndexSet::new();
        // The identity of the definition with each descriptor key (the last one, as `new Map` keeps it).
        let by_descriptor: HashMap<String, String> = definitions
            .iter()
            .filter(|(_, d)| !is_local_symbol(d.raw))
            .filter_map(|(key, d)| Some((descriptor_key(d.raw, false)?, key.clone())))
            .collect();
        for at in 0..definitions.len() {
            let Some((key, definition)) = definitions.get_index(at) else {
                continue;
            };
            let file = definition.fact.file.as_str();
            let enclosing = definition
                .info
                .map(|info| info.enclosing_symbol.as_str())
                .filter(|symbol| !symbol.is_empty());
            let mut parent: Option<&Definition> = None;
            let mut lost_parent = false;
            if let Some(enclosing) = enclosing {
                parent = definitions.get(&identity(file, enclosing));
            } else {
                let parsed = parse_scip_symbol(definition.raw);
                let nested = parsed.as_ref().is_some_and(|parsed| {
                    let descriptors = &parsed.descriptors;
                    descriptors.len() > 1
                        && descriptors[descriptors.len() - 2].suffix != DescriptorSuffix::Namespace
                });
                if nested {
                    // Match the entire descriptor prefix, including overload tags; dotted paths lose those tags.
                    parent = descriptor_key(definition.raw, true)
                        .and_then(|key| by_descriptor.get(&key))
                        .and_then(|identity| definitions.get(identity));
                    lost_parent = parent.is_none();
                }
            }
            let file = file.to_string();
            if lost_parent {
                nesting_files.shift_remove(&file);
                diagnostics.push(format!(
                    "{file}: {}: descriptor parent unavailable; parent omitted",
                    definition.raw
                ));
            }
            let fits = parent.is_some_and(|parent| {
                parent.fact.identity != *key
                    && parent.fact.file == file
                    && contains(&parent.span, &definition.span)
                    && parent.span != definition.span
            });
            if fits {
                let parent_identity = parent.map(|parent| parent.fact.identity.clone());
                if let Some((_, definition)) = definitions.get_index_mut(at) {
                    definition.fact.parent = parent_identity;
                }
                checked_parents.insert(file);
            } else if parent.is_some() || enclosing.is_some() {
                nesting_files.shift_remove(&file);
                diagnostics.push(format!(
                    "{file}: {}: enclosing symbol missing or not containing declaration; parent omitted",
                    definition.raw
                ));
            } else if is_local_symbol(definition.raw) {
                nesting_files.shift_remove(&file);
                diagnostics.push(format!(
                    "{file}: {}: local enclosing symbol missing; parent omitted",
                    definition.raw
                ));
            }
        }
        for file in checked_parents {
            if !syntax_files.contains(file.as_str()) {
                nesting_files.insert(file);
            }
        }
        // `localPath`: the path of a local symbol is its name under the path of its parent. A parent strictly
        // contains its child, so the chain ends; it is walked in a loop, never by recursion.
        let local_paths: Vec<Option<String>> = definitions
            .values()
            .map(|d| {
                let mut names: Vec<&str> = Vec::new();
                let mut at = d;
                while let (true, Some(parent)) = (is_local_symbol(at.raw), &at.fact.parent) {
                    names.push(&at.fact.name);
                    at = definitions.get(parent)?;
                }
                let mut path = at.fact.path.clone()?;
                for name in names.iter().rev() {
                    path.push('.');
                    path.push_str(name);
                }
                Some(path)
            })
            .collect();
        for (definition, path) in definitions.values_mut().zip(local_paths) {
            definition.fact.path = path;
        }
        let mut relationships: Vec<ProviderRelationship> = Vec::new();
        let mut blind: Vec<BlindSpot> = Vec::new();
        let mut covered: HashMap<AnalysisCapability, IndexSet<String>> = HashMap::new();
        for (file, described) in &documents {
            let file = *file;
            let Described {
                doc,
                lines,
                encoding,
            } = described;
            let file_defs: Vec<&Definition> = definitions
                .values()
                .filter(|d| d.fact.file == file)
                .collect();
            let lookup = SpanIndex::new(file_defs.iter().map(|d| (d.span, *d)));
            for occ in &doc.occurrences {
                if occ.symbol.is_empty() || occ.symbol_roles & SymbolRole::Definition != 0 {
                    continue;
                }
                let site = range_of(&occ.range, *encoding)
                    .and_then(|range| normalize_provider_range(lines, &range));
                let Some(site) = site else {
                    diagnostics.push(format!(
                        "{file}: {}: invalid occurrence range; occurrence omitted",
                        occ.symbol
                    ));
                    continue;
                };
                let key = identity(file, &occ.symbol);
                let definition = definitions.get(&key);
                let target: Option<Target> = match existing_targets.get(&key) {
                    Some(existing) => Some(Target {
                        identity: &existing.id,
                        kind: existing.kind,
                    }),
                    None => definition
                        .filter(|d| !syntax_files.contains(d.fact.file.as_str()))
                        .map(|d| Target {
                            identity: &d.fact.identity,
                            kind: d.fact.kind,
                        }),
                };
                let mut kinds: Vec<ReferenceKind> = Vec::new();
                if occ.symbol_roles & SymbolRole::Import != 0 {
                    kinds.push(ReferenceKind::Import);
                } else {
                    if occ.symbol_roles & SymbolRole::ReadAccess != 0 {
                        kinds.push(ReferenceKind::Read);
                    }
                    if occ.symbol_roles & SymbolRole::WriteAccess != 0 {
                        kinds.push(ReferenceKind::Write);
                    }
                    if kinds.is_empty()
                        && target
                            .as_ref()
                            .is_some_and(|target| TYPE_KINDS.contains(&target.kind))
                    {
                        kinds.push(ReferenceKind::TypeRef);
                    }
                }
                let target = match target {
                    Some(target) if !kinds.is_empty() => target,
                    other => {
                        blind.push(BlindSpot {
                            file: file.to_string(),
                            line: site.start_line,
                            col: site.start_col,
                        });
                        diagnostics.push(format!(
                            "{file}:{}:{}: {}: {}",
                            site.start_line,
                            site.start_col,
                            occ.symbol,
                            if other.is_some() {
                                "occurrence classification unavailable (calls are not encoded in SCIP roles)"
                            } else {
                                "external, omitted or unresolved target"
                            }
                        ));
                        continue;
                    }
                };
                let enclosing = lookup.innermost(site.start_line, site.start_col);
                for kind in kinds {
                    if let Some(capability) = AnalysisCapability::parse(kind.as_str()) {
                        covered
                            .entry(capability)
                            .or_default()
                            .insert(file.to_string());
                    }
                    relationships.push(ProviderRelationship {
                        from: if syntax_files.contains(file) {
                            input
                                .lookup
                                .from_id(file, site.start_line, Some(site.start_col))
                        } else {
                            match enclosing {
                                Some(enclosing) if contains(&enclosing.span, &site) => {
                                    enclosing.fact.identity.clone()
                                }
                                _ => format!("{file}#"),
                            }
                        },
                        to: target.identity.to_string(),
                        file: file.to_string(),
                        kind: kind.as_str().to_string(),
                        evidence: provider_range(&span_range(&site), lines)?,
                        resolution: Resolution::Precise,
                    });
                }
            }
            // A type mention may be absent in a described file, but its absence does not prove completeness.
            if (!syntax_files.contains(file) && !file_defs.is_empty())
                || existing_targets.values().any(|s| s.file == file)
            {
                covered
                    .entry(AnalysisCapability::TypeRef)
                    .or_default()
                    .insert(file.to_string());
            }
            if doc.symbols.iter().any(|s| !s.relationships.is_empty()) {
                diagnostics.push(format!(
                    "{file}: SymbolInformation relationships omitted; implementation/override direction and class inheritance are not established by these flags"
                ));
            }
        }
        let files: Vec<String> = sources.keys().map(|path| path.to_string()).collect();
        let mut structural_limits: Vec<String> = LIMITS.iter().map(|l| l.to_string()).collect();
        if documents.len() < files.len() {
            structural_limits
                .push("Some source files are absent, stale or have unknown positions.".to_string());
        }
        let mut symbol_limits = structural_limits.clone();
        symbol_limits.push(
            "Files with syntax symbols keep that provider's symbol set; the artifact supplies only checked matching ranges and relationships."
                .to_string(),
        );
        let mut results: Vec<Ordered<AnalysisResult>> = vec![
            Ordered::new(AnalysisResult {
                capabilities: vec![AnalysisCapability::Symbols],
                status: AnalysisStatus::Partial,
                analyzed_files: placed_files
                    .iter()
                    .filter(|f| !syntax_files.contains(f.as_str()))
                    .cloned()
                    .collect(),
                limitations: symbol_limits,
                resolution: None,
            }),
            Ordered::new(AnalysisResult {
                capabilities: vec![AnalysisCapability::DeclarationRanges],
                status: AnalysisStatus::Partial,
                analyzed_files: placed_files.iter().cloned().collect(),
                limitations: structural_limits,
                resolution: None,
            }),
            Ordered::new(AnalysisResult {
                capabilities: vec![AnalysisCapability::Nesting],
                status: AnalysisStatus::Partial,
                analyzed_files: nesting_files.into_iter().collect(),
                limitations: vec![
                    "Parents require explicit enclosing symbols or matching descriptor prefixes and checked containment; missing parents are omitted."
                        .to_string(),
                ],
                resolution: None,
            }),
        ];
        for kind in RELATIONSHIP_CAPABILITIES {
            let analyzed_files: Vec<String> = covered
                .get(&kind)
                .map(|files| files.iter().cloned().collect())
                .unwrap_or_default();
            results.push(Ordered::with_keys(
                AnalysisResult {
                    capabilities: vec![kind],
                    status: if analyzed_files.is_empty() {
                        AnalysisStatus::Unsupported
                    } else {
                        AnalysisStatus::Partial
                    },
                    analyzed_files,
                    resolution: Some(Resolution::Precise),
                    limitations: vec![if kind == AnalysisCapability::Call {
                        "SCIP occurrence roles do not distinguish calls from callable values."
                    } else {
                        "Only role-backed reads, writes and imports, and mentions of known types, are retained. External and unresolved targets are omitted; relationship coverage is incomplete."
                    }
                    .to_string()],
                },
                &[
                    "capabilities",
                    "status",
                    "analyzedFiles",
                    "resolution",
                    "limitations",
                ],
            ));
        }
        let tool_name = Some(index.metadata.tool_name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("scip");
        let tool_version = Some(index.metadata.tool_version.as_str())
            .filter(|version| !version.is_empty())
            .unwrap_or("unknown");
        Ok(ProviderOutput {
            provider: ID.to_string(),
            version: "1".to_string(),
            tool: format!("{tool_name}@{tool_version}"),
            configuration: format!(
                "artifact-sha256:{};defaultEncoding:{}",
                sha256_hex(&self.bytes),
                manifest
                    .and_then(|m| m.default_encoding)
                    .map_or("explicit", ColumnEncoding::as_str)
            ),
            source_hashes: js_record(source_hashes),
            declarations: definitions.into_values().map(|d| d.fact).collect(),
            relationships,
            blind: Some(blind),
            analysis: vec![Ordered::new(AnalysisReport {
                provider: ID.to_string(),
                capabilities: capabilities(),
                files,
                results,
                version: None,
                configuration: None,
                snapshot: None,
                diagnostics: Some(diagnostics),
            })],
        })
    }
}
