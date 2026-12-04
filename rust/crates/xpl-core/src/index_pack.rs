//! Port of `packages/core/src/index-pack.ts`.
//!
//! A compact form of the symbol index for a bundle page (`xpl bundle`). As JSON, an index is mostly the same
//! long strings again and again: every reference spells out both symbol ids and the field names of its site.
//! Packed, each symbol id is written once, in `ids`, and a symbol or a reference is a short array of numbers; on
//! xpl's own index that is about a fifth of the size. Nothing is lost: `unpack_index(pack_index(index))` is equal
//! to `index` (an entry of a shape the packing does not know stays an object, as it was), and `parseBundle`
//! unpacks, so the viewer only ever sees a plain `SymbolIndex`.
//!
//! Two things differ from TypeScript, both only for a file xpl did not write:
//!   - an index entry is typed here, so a key this port does not know is dropped when the index is read, before
//!     packing sees it (TypeScript keeps such an entry as an object, with the key);
//!   - `unpack_index` returns an error for a packed entry that names an id or a kind that is not there, where
//!     TypeScript either throws a `TypeError` or builds an entry with an `undefined` field.

use std::collections::HashMap;
use std::fmt;

use indexmap::IndexMap;
use serde::de::value::MapAccessDeserializer;
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::schema::{
    AnalysisProvenance, AnalysisReport, IndexedFile, IndexedSymbol, LanguageInfo, Ordered,
    PrunedCounts, Range, Reference, ReferenceKind, Resolution, ResourceReference, SymbolIndex,
    SymbolKind,
};
use crate::Error;

pub const INDEX_PACKING: &str = "xpl-index-pack@1";

const SYMBOL_KINDS: [SymbolKind; 9] = [
    SymbolKind::Class,
    SymbolKind::Interface,
    SymbolKind::Function,
    SymbolKind::Method,
    SymbolKind::Type,
    SymbolKind::Variable,
    SymbolKind::Enum,
    SymbolKind::Key,
    SymbolKind::Other,
];
const REF_KINDS: [ReferenceKind; 8] = [
    ReferenceKind::Call,
    ReferenceKind::Import,
    ReferenceKind::Extends,
    ReferenceKind::Implements,
    ReferenceKind::TypeRef,
    ReferenceKind::Read,
    ReferenceKind::Write,
    ReferenceKind::Request,
];

/// `[id, kind, startLine, endLine, hash, parent, provider?]`: `id` and `parent` are positions in `ids` (`parent`
/// -1: none), `kind` a position in `SYMBOL_KINDS`. The file and the path are the id's two parts. Written as a
/// JSON array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedSymbol {
    pub id: usize,
    pub kind: usize,
    pub start_line: i64,
    pub end_line: i64,
    pub hash: String,
    pub parent: i64,
    pub provider: Option<usize>,
}

/// `[from, to, kind, startLine, lines, startCol, endCol, precise, provider?]`: `from` and `to` are positions in
/// `ids`, `kind` one in `REF_KINDS`, `lines` is `endLine - startLine`, a column 0 is none (columns start at 1),
/// `precise` 1 or 0. Written as a JSON array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedRef {
    pub from: usize,
    pub to: usize,
    pub kind: usize,
    pub start_line: i64,
    pub lines: i64,
    pub start_col: i64,
    pub end_col: i64,
    pub precise: i64,
    pub provider: Option<usize>,
}

/// One entry of `PackedIndex.symbols`: an array when the symbol fits the packing, else the symbol as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackedSymbolEntry {
    Packed(PackedSymbol),
    Plain(IndexedSymbol),
}

/// One entry of `PackedIndex.refs`: an array when the reference fits the packing, else the reference as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackedRefEntry {
    Packed(PackedRef),
    Plain(Reference),
}

/// A `SymbolIndex` with `symbols` and `refs` packed. Field order: the index's own keys, then `packing`, `ids`,
/// `symbols`, `refs`, as `packIndex` builds the object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackedIndex {
    pub schema: String,
    pub commit: String,
    pub tool: String,
    pub languages: IndexMap<String, LanguageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    pub files: Vec<IndexedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<Vec<AnalysisProvenance>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<Vec<Ordered<AnalysisReport>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Vec<ResourceReference>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pruned: Option<PrunedCounts>,
    /// `INDEX_PACKING`.
    pub packing: String,
    /// Every symbol id the symbols and references name, once.
    pub ids: Vec<String>,
    pub symbols: Vec<PackedSymbolEntry>,
    pub refs: Vec<PackedRefEntry>,
}

/// Whether a JSON value read from a bundle is a packed index. Then `serde_json::from_value::<PackedIndex>` reads
/// it and `unpack_index` gives the plain index.
pub fn is_packed_index(value: &Value) -> bool {
    value.get("packing").and_then(Value::as_str) == Some(INDEX_PACKING)
}

/// A whole-line range or one with both columns, and nothing else.
fn plain_range(range: &Range, cols: bool) -> bool {
    if cols {
        range.start_col.is_some() && range.end_col.is_some()
    } else {
        range.start_col.is_none() && range.end_col.is_none()
    }
}

/// Where `value` is in `ids`, added at the end when it is new.
fn position<'a>(value: &'a str, ids: &mut Vec<String>, at: &mut HashMap<&'a str, usize>) -> usize {
    *at.entry(value).or_insert_with(|| {
        ids.push(value.to_string());
        ids.len() - 1
    })
}

/// The index in its packed form, for a bundle page. A new object; `index` is not touched.
pub fn pack_index(index: &SymbolIndex) -> PackedIndex {
    let mut ids: Vec<String> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut symbols: Vec<PackedSymbolEntry> = Vec::with_capacity(index.symbols.len());
    for symbol in &index.symbols {
        let kind = SYMBOL_KINDS.iter().position(|kind| *kind == symbol.kind);
        let fits = symbol
            .id
            .split_once('#')
            .is_some_and(|(file, path)| file == symbol.file && path == symbol.path)
            && plain_range(&symbol.range, false);
        let Some(kind) = kind.filter(|_| fits) else {
            symbols.push(PackedSymbolEntry::Plain(symbol.clone()));
            continue;
        };
        let own = position(&symbol.id, &mut ids, &mut at);
        let parent = match &symbol.parent {
            None => -1,
            Some(parent) => position(parent, &mut ids, &mut at) as i64,
        };
        symbols.push(PackedSymbolEntry::Packed(PackedSymbol {
            id: own,
            kind,
            start_line: symbol.range.start_line,
            end_line: symbol.range.end_line,
            hash: symbol.hash.clone(),
            parent,
            provider: symbol.provider,
        }));
    }
    let mut refs: Vec<PackedRefEntry> = Vec::with_capacity(index.refs.len());
    for reference in &index.refs {
        let kind = REF_KINDS.iter().position(|kind| *kind == reference.kind);
        let site = &reference.site;
        let cols = site.start_col.is_some();
        let fits = plain_range(site, cols) && site.start_col.is_none_or(|col| col >= 1);
        let Some(kind) = kind.filter(|_| fits) else {
            refs.push(PackedRefEntry::Plain(reference.clone()));
            continue;
        };
        let from = position(&reference.from, &mut ids, &mut at);
        let to = position(&reference.to, &mut ids, &mut at);
        refs.push(PackedRefEntry::Packed(PackedRef {
            from,
            to,
            kind,
            start_line: site.start_line,
            lines: site.end_line - site.start_line,
            start_col: site.start_col.unwrap_or(0),
            end_col: if cols { site.end_col.unwrap_or(0) } else { 0 },
            precise: i64::from(reference.resolution == Resolution::Precise),
            provider: reference.provider,
        }));
    }
    PackedIndex {
        schema: index.schema.clone(),
        commit: index.commit.clone(),
        tool: index.tool.clone(),
        languages: index.languages.clone(),
        root: index.root.clone(),
        files: index.files.clone(),
        providers: index.providers.clone(),
        analysis: index.analysis.clone(),
        resources: index.resources.clone(),
        pruned: index.pruned,
        packing: INDEX_PACKING.to_string(),
        ids,
        symbols,
        refs,
    }
}

fn id_at(ids: &[String], at: usize) -> Result<&String, Error> {
    ids.get(at).ok_or_else(|| {
        Error::new(format!(
            "The packed index names id {at}, but it lists {} ids.",
            ids.len()
        ))
    })
}

/// The plain index back from its packed form (equal to what was packed). An error when a packed entry names an
/// id or a kind that the packed index does not have (a damaged file).
pub fn unpack_index(packed: PackedIndex) -> Result<SymbolIndex, Error> {
    let ids = &packed.ids;
    let mut symbols: Vec<IndexedSymbol> = Vec::with_capacity(packed.symbols.len());
    for entry in packed.symbols {
        let entry = match entry {
            PackedSymbolEntry::Plain(symbol) => {
                symbols.push(symbol);
                continue;
            }
            PackedSymbolEntry::Packed(entry) => entry,
        };
        let id = id_at(ids, entry.id)?;
        // `id.slice(0, id.indexOf("#"))` and `id.slice(cut + 1)`: without a "#", all but the last character and
        // the whole id
        let (file, path) = match id.split_once('#') {
            Some((file, path)) => (file.to_string(), path.to_string()),
            None => {
                let mut file = id.clone();
                file.pop();
                (file, id.clone())
            }
        };
        let kind = SYMBOL_KINDS.get(entry.kind).ok_or_else(|| {
            Error::new(format!(
                "The packed index names symbol kind {}, which is not a kind.",
                entry.kind
            ))
        })?;
        let parent = match usize::try_from(entry.parent) {
            Ok(parent) => Some(id_at(ids, parent)?.clone()),
            Err(_) if entry.parent == -1 => None,
            Err(_) => {
                return Err(Error::new(format!(
                    "The packed index names id {}, but it lists {} ids.",
                    entry.parent,
                    ids.len()
                )))
            }
        };
        symbols.push(IndexedSymbol {
            id: id.clone(),
            file,
            path,
            kind: *kind,
            range: Range::lines(entry.start_line, entry.end_line),
            hash: entry.hash,
            parent,
            provider: entry.provider,
        });
    }
    let mut refs: Vec<Reference> = Vec::with_capacity(packed.refs.len());
    for entry in packed.refs {
        let entry = match entry {
            PackedRefEntry::Plain(reference) => {
                refs.push(reference);
                continue;
            }
            PackedRefEntry::Packed(entry) => entry,
        };
        let kind = REF_KINDS.get(entry.kind).ok_or_else(|| {
            Error::new(format!(
                "The packed index names reference kind {}, which is not a kind.",
                entry.kind
            ))
        })?;
        let cols = entry.start_col != 0;
        refs.push(Reference {
            provider: entry.provider,
            from: id_at(ids, entry.from)?.clone(),
            to: id_at(ids, entry.to)?.clone(),
            kind: *kind,
            site: Range {
                start_line: entry.start_line,
                start_col: cols.then_some(entry.start_col),
                end_line: entry.start_line + entry.lines,
                end_col: cols.then_some(entry.end_col),
            },
            resolution: if entry.precise == 1 {
                Resolution::Precise
            } else {
                Resolution::Heuristic
            },
        });
    }
    Ok(SymbolIndex {
        schema: packed.schema,
        commit: packed.commit,
        tool: packed.tool,
        languages: packed.languages,
        root: packed.root,
        files: packed.files,
        symbols,
        refs,
        providers: packed.providers,
        analysis: packed.analysis,
        resources: packed.resources,
        pruned: packed.pruned,
    })
}

// ─── JSON form of the entries ───────────────────────────────────────────────────────────────────

impl Serialize for PackedSymbol {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(6 + usize::from(self.provider.is_some())))?;
        seq.serialize_element(&self.id)?;
        seq.serialize_element(&self.kind)?;
        seq.serialize_element(&self.start_line)?;
        seq.serialize_element(&self.end_line)?;
        seq.serialize_element(&self.hash)?;
        seq.serialize_element(&self.parent)?;
        if let Some(provider) = self.provider {
            seq.serialize_element(&provider)?;
        }
        seq.end()
    }
}

impl Serialize for PackedRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(8 + usize::from(self.provider.is_some())))?;
        seq.serialize_element(&self.from)?;
        seq.serialize_element(&self.to)?;
        seq.serialize_element(&self.kind)?;
        seq.serialize_element(&self.start_line)?;
        seq.serialize_element(&self.lines)?;
        seq.serialize_element(&self.start_col)?;
        seq.serialize_element(&self.end_col)?;
        seq.serialize_element(&self.precise)?;
        if let Some(provider) = self.provider {
            seq.serialize_element(&provider)?;
        }
        seq.end()
    }
}

impl Serialize for PackedSymbolEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PackedSymbolEntry::Packed(packed) => packed.serialize(serializer),
            PackedSymbolEntry::Plain(symbol) => symbol.serialize(serializer),
        }
    }
}

impl Serialize for PackedRefEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PackedRefEntry::Packed(packed) => packed.serialize(serializer),
            PackedRefEntry::Plain(reference) => reference.serialize(serializer),
        }
    }
}

/// The next element of a packed entry, or an error that says which one is missing.
fn next<'de, A: SeqAccess<'de>, T: Deserialize<'de>>(
    seq: &mut A,
    at: usize,
    what: &str,
) -> Result<T, A::Error> {
    seq.next_element()?
        .ok_or_else(|| A::Error::invalid_length(at, &what))
}

struct SymbolEntryVisitor;

impl<'de> Visitor<'de> for SymbolEntryVisitor {
    type Value = PackedSymbolEntry;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a packed symbol (an array) or a symbol (an object)")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<PackedSymbolEntry, A::Error> {
        let what = "a packed symbol of 6 or 7 elements";
        let packed = PackedSymbol {
            id: next(&mut seq, 0, what)?,
            kind: next(&mut seq, 1, what)?,
            start_line: next(&mut seq, 2, what)?,
            end_line: next(&mut seq, 3, what)?,
            hash: next(&mut seq, 4, what)?,
            parent: next(&mut seq, 5, what)?,
            provider: seq.next_element()?,
        };
        Ok(PackedSymbolEntry::Packed(packed))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<PackedSymbolEntry, A::Error> {
        IndexedSymbol::deserialize(MapAccessDeserializer::new(map)).map(PackedSymbolEntry::Plain)
    }
}

impl<'de> Deserialize<'de> for PackedSymbolEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(SymbolEntryVisitor)
    }
}

struct RefEntryVisitor;

impl<'de> Visitor<'de> for RefEntryVisitor {
    type Value = PackedRefEntry;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a packed reference (an array) or a reference (an object)")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<PackedRefEntry, A::Error> {
        let what = "a packed reference of 8 or 9 elements";
        let packed = PackedRef {
            from: next(&mut seq, 0, what)?,
            to: next(&mut seq, 1, what)?,
            kind: next(&mut seq, 2, what)?,
            start_line: next(&mut seq, 3, what)?,
            lines: next(&mut seq, 4, what)?,
            start_col: next(&mut seq, 5, what)?,
            end_col: next(&mut seq, 6, what)?,
            precise: next(&mut seq, 7, what)?,
            provider: seq.next_element()?,
        };
        Ok(PackedRefEntry::Packed(packed))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<PackedRefEntry, A::Error> {
        Reference::deserialize(MapAccessDeserializer::new(map)).map(PackedRefEntry::Plain)
    }
}

impl<'de> Deserialize<'de> for PackedRefEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(RefEntryVisitor)
    }
}
