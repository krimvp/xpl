//! Port of `packages/core/src/schema.ts`.
//!
//! Code Explainer — data schema, draft v0
//!
//! Amended by docs/ARCHITECTURE.md §2 (the amendments are marked "(amended)" below).
//!
//! Two files per repo:
//!   index-<commit>.json    SymbolIndex. Static analysis of one commit. Built once, shared by every view.
//!   <name>.explainer.json  Explainer. What Claude and you add on top: labels, explanations, groups,
//!                          edges static analysis can't see, concepts, views, tours.
//!
//! Principles
//!   1. Anchor to symbols, not lines. Line ranges are a cache, re-resolved per commit.
//!   2. Store facts, derive the rest. Structural nodes, static edges, stubs, reverse lookup and
//!      code focus are computed by the viewer from the index (see bottom of file).
//!   3. Every element says who made it (static / llm / user). Regeneration never touches `user`
//!      elements, or fields you edited on other elements.
//!   4. IDs are stable across regenerations: derived from paths where possible, slugs otherwise.
//!   5. Claude can't invent code: every anchor it writes must resolve against the index, and every
//!      llm edge needs evidence anchors at both ends. Otherwise the write is rejected.
//!
//! # How the Rust types relate to the files (PORTING.md, Decisions 1)
//!
//! **The index is typed.** `SymbolIndex` and everything in it are serde structs. Only xpl writes an index,
//! so its shape is fixed; a field this port does not know is dropped on read.
//!
//! **An explainer is a JSON document.** [`Explainer`] wraps the JSON object as it was read, because the
//! TypeScript keeps every key it does not know, keeps keys in the order they were first written (a patch
//! appends new keys at the end of an element, wherever the schema lists them), and validates a file that
//! may hold anything. The structs for what is inside an explainer (`Node`, `Edge`, `GraphView`, `Anchor`, ...)
//! are the shape of a *valid* entry. Use them to build new entries (`serde_json::to_value`) and to read
//! entries that `validateExplainer` accepted ([`decode`]). Do not load a file into them and write it back.
//!
//! **Field order is the order of the JSON keys.** Each struct declares its fields in the order the
//! TypeScript code that creates such an object writes them, which is not always the order of the interface
//! in `schema.ts`. Where the two differ, a comment on the struct says where the order comes from.
//!
//! **Numbers.** Lines, columns, offsets and counts are `i64` (PORTING.md, Decisions 3).

use std::fmt;
use std::ops::{Deref, DerefMut};

use indexmap::IndexMap;
use serde::de::{DeserializeOwned, Error as _};
use serde::ser::{Error as _, SerializeMap};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::util::{arr, str_field, JsonMap};

/// Declares a `Copy` enum whose variants are written as fixed strings: a TypeScript union of string literals.
/// It gets `ALL` (the variants in order), `as_str`, `parse`, `Display` and serde as that string.
///
/// ```
/// xpl_core::string_enum! {
///     /// Who wrote it.
///     pub enum Actor { Llm = "llm", User = "user" }
/// }
/// assert_eq!(Actor::Llm.as_str(), "llm");
/// assert_eq!(Actor::parse("user"), Some(Actor::User));
/// ```
#[macro_export]
macro_rules! string_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident = $text:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$variant_meta])* $variant ),+
        }

        impl $name {
            /// Every value, in the order TypeScript lists them.
            pub const ALL: &'static [$name] = &[ $( $name::$variant ),+ ];

            /// The string TypeScript uses for this value.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( $name::$variant => $text ),+
                }
            }

            /// The value a string names, when it names one.
            pub fn parse(text: &str) -> Option<$name> {
                match text {
                    $( $text => Some($name::$variant), )+
                    _ => None,
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> ::std::result::Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> ::std::result::Result<Self, D::Error> {
                struct Visitor;
                impl ::serde::de::Visitor<'_> for Visitor {
                    type Value = $name;
                    fn expecting(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                        f.write_str(concat!("one of: ", $( $text, " " ),+))
                    }
                    fn visit_str<E: ::serde::de::Error>(self, text: &str) -> ::std::result::Result<$name, E> {
                        $name::parse(text).ok_or_else(|| {
                            E::unknown_variant(text, &[ $( $text ),+ ])
                        })
                    }
                }
                deserializer.deserialize_str(Visitor)
            }
        }
    };
}

// ─── Shared ───────────────────────────────────────────────────────────────────────────────────

/// Repo-relative POSIX path, e.g. "src/runner.ts".
pub type FilePath = String;

/// Dot-separated path inside a file, e.g. "Runner.dispatch". A path that occurs more than once in a
/// file gets "~2", "~3", … appended, in source order. Config keys (YAML/JSON/TOML) are dotted key paths,
/// with sequence items addressed by index, e.g. "retry.maxRetries" or "workers.0.name".
pub type SymbolPath = String;

/// `${FilePath}#${SymbolPath}`, e.g. "src/runner.ts#Runner.dispatch".
///
/// (amended) An empty symbol path, "src/runner.ts#", is the file's *module scope*. It appears only as
/// `Reference.from` / `Reference.to` (top-level code, whole-module imports); `SymbolIndex.symbols`
/// has no entry for it.
pub type SymbolId = String;

/// Versioned hash of source with CRLF canonicalized to LF, e.g. "sha256-v2:3f1a9c…".
pub type Hash = String;

/// (amended) Lines AND columns are 1-based and inclusive. Columns count UTF-16 code units (JS string
/// indices), not bytes or code points.
///
/// Field order: the indexer writes a reference site as `startLine, startCol, endLine, endCol` (the
/// interface in `schema.ts` lists the lines first). A range of whole lines is `startLine, endLine` either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Range {
    /// 1-based, inclusive.
    pub start_line: i64,
    /// (amended) 1-based, inclusive, UTF-16 code units. Omitted = the range covers whole lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_col: Option<i64>,
    /// 1-based, inclusive.
    pub end_line: i64,
    /// (amended) 1-based, inclusive, UTF-16 code units. Omitted = the range covers whole lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_col: Option<i64>,
}

impl Range {
    /// `{ startLine, endLine }`: whole lines.
    pub const fn lines(start_line: i64, end_line: i64) -> Range {
        Range {
            start_line,
            start_col: None,
            end_line,
            end_col: None,
        }
    }
}

string_enum! {
    pub enum Origin {
        /// mechanical fact from the index
        Static = "static",
        /// Claude's interpretation: grouping, naming, "this handles retries"
        Llm = "llm",
        /// written by you; never overwritten
        User = "user",
    }
}

/// Field order: `applyPatch` creates `{ origin, commit }` and adds `userFields` later, so files hold
/// `origin, commit, userFields` (the interface lists `userFields` before `commit`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    pub origin: Origin,
    /// Commit this element was last generated or checked against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Fields you edited on a static/llm element; regeneration leaves them alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_fields: Option<Vec<String>>,
}

/// The JSON value `true`, for a field that is either `true` or absent (`sketch?: true`, `worktree?: true`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct True;

impl Serialize for True {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(true)
    }
}

impl<'de> Deserialize<'de> for True {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if bool::deserialize(deserializer)? {
            Ok(True)
        } else {
            Err(D::Error::custom("expected true"))
        }
    }
}

/// A typed JSON object that remembers the order its keys were read in (Rust only).
///
/// For the few typed objects whose keys TypeScript writes in a different order at different places: an
/// `AnalysisResult` has `resolution` last when the heuristic resolver reports it, third when a tag query
/// does, fourth when a SCIP artifact does. `keys: None` writes the fields in the order of the struct. With
/// `keys`, the fields named there come first, in that order, then any others. Reading a file sets `keys`
/// when the order differs from the struct's, so a file read and written back does not change.
///
/// It derefs to the value: `result.status` works on an `Ordered<AnalysisResult>`. Equality ignores `keys`.
#[derive(Clone, Debug, Default)]
pub struct Ordered<T> {
    pub value: T,
    pub keys: Option<Vec<String>>,
}

impl<T> Ordered<T> {
    /// The value, written in the order of the struct's fields.
    pub fn new(value: T) -> Ordered<T> {
        Ordered { value, keys: None }
    }

    /// The value, written with these keys first, in this order.
    pub fn with_keys(value: T, keys: &[&str]) -> Ordered<T> {
        Ordered {
            value,
            keys: Some(keys.iter().map(|key| key.to_string()).collect()),
        }
    }
}

impl<T> From<T> for Ordered<T> {
    fn from(value: T) -> Ordered<T> {
        Ordered::new(value)
    }
}

impl<T> Deref for Ordered<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Ordered<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: PartialEq> PartialEq for Ordered<T> {
    fn eq(&self, other: &Ordered<T>) -> bool {
        self.value == other.value
    }
}

impl<T: Serialize> Serialize for Ordered<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(keys) = &self.keys else {
            return self.value.serialize(serializer);
        };
        let Value::Object(fields) = serde_json::to_value(&self.value).map_err(S::Error::custom)?
        else {
            return self.value.serialize(serializer);
        };
        let mut map = serializer.serialize_map(Some(fields.len()))?;
        for key in keys {
            if let Some(value) = fields.get(key) {
                map.serialize_entry(key, value)?;
            }
        }
        for (key, value) in &fields {
            if !keys.contains(key) {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

impl<'de, T: Serialize + DeserializeOwned> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields = JsonMap::deserialize(deserializer)?;
        let keys: Vec<String> = fields.keys().cloned().collect();
        let value = T::deserialize(Value::Object(fields)).map_err(D::Error::custom)?;
        // keep the order only when it is not the struct's own
        let own = match serde_json::to_value(&value) {
            Ok(Value::Object(own)) => own.keys().cloned().collect(),
            _ => Vec::new(),
        };
        let known: Vec<&String> = keys.iter().filter(|key| own.contains(key)).collect();
        let same = known.len() == own.len() && known.iter().zip(&own).all(|(a, b)| *a == b);
        Ok(Ordered {
            value,
            keys: if same { None } else { Some(keys) },
        })
    }
}

/// A typed value from JSON that validation accepted: a stored node as a [`Node`], a view as a [`View`].
/// `None` when the JSON does not have the type's shape (a missing field, a wrong type, an unknown enum value).
/// Keys the type does not know are ignored.
pub fn decode<T: DeserializeOwned>(value: &Value) -> Option<T> {
    T::deserialize(value).ok()
}

// ─── Symbol index (index-<commit>.json) ─────────────────────────────────────────────────────────

/// Field order: as `buildIndex` writes it (`providers`, `analysis`, then `resources`).
///
/// The index file is one line of JSON plus a newline: `serde_json::to_string(&index)` and `"\n"` give the
/// bytes `writeIndex` writes (the round-trip test proves it on real indexes).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolIndex {
    /// `"code-explainer/index@0"` (`INDEX_SCHEMA`).
    pub schema: String,
    pub commit: String,
    /// e.g. "tree-sitter@0.22", "scip-typescript@0.3". Per-language tools: see `languages`.
    pub tool: String,
    /// (amended) Per-language summary, keyed by `IndexedFile.language`: how many files and symbols were
    /// indexed, and how trustworthy the references are.
    pub languages: IndexMap<String, LanguageInfo>,
    /// (amended) Absolute path of the directory the index was built from. Informational only: never
    /// used for resolution (all paths in the index and in explainers are repo-root-relative).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    pub files: Vec<IndexedFile>,
    pub symbols: Vec<IndexedSymbol>,
    pub refs: Vec<Reference>,
    /// Shared identities for optional symbol/reference provenance. Absent on legacy indexes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<Vec<AnalysisProvenance>>,
    /// Provider abilities and observed run coverage. Absent on legacy indexes: coverage is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<Vec<Ordered<AnalysisReport>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Vec<ResourceReference>>,
    /// Set when this index was cut down for a bundle (`xpl bundle` embeds a pruned one by default, see
    /// `pruneIndex`): how many files, symbols and references the full index had. Every file entry is kept, so
    /// `files` only repeats `files.length`; `symbols.length` and `refs.length` say what is left, and `languages`
    /// still describes the full index. Absent on a complete index (everything `xpl index` writes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pruned: Option<PrunedCounts>,
}

/// `SymbolIndex.pruned`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrunedCounts {
    pub files: i64,
    pub symbols: i64,
    pub refs: i64,
}

string_enum! {
    /// Independent source claims and relationship kinds that an analyzer can check.
    pub enum AnalysisCapability {
        FileAnchors = "fileAnchors",
        Symbols = "symbols",
        DeclarationRanges = "declarationRanges",
        Nesting = "nesting",
        Call = "call",
        Import = "import",
        Extends = "extends",
        Implements = "implements",
        TypeRef = "type-ref",
        Read = "read",
        Write = "write",
        Request = "request",
    }
}

string_enum! {
    /// A value of `AnalysisCapabilities`.
    pub enum CapabilitySupport {
        Supported = "supported",
        Partial = "partial",
    }
}

/// Missing keys mean unsupported, never inferred from symbols or references.
pub type AnalysisCapabilities = IndexMap<AnalysisCapability, CapabilitySupport>;

string_enum! {
    /// `AnalysisResult.status`.
    pub enum AnalysisStatus {
        Supported = "supported",
        Partial = "partial",
        Unsupported = "unsupported",
        Failed = "failed",
    }
}

/// Field order: as the heuristic resolver's report writes it (`resolution` last). Other places write
/// `resolution` earlier, so a list of results holds [`Ordered`] values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisResult {
    /// Capabilities with the same observed outcome, grouped to avoid repeating file lists.
    pub capabilities: Vec<AnalysisCapability>,
    pub status: AnalysisStatus,
    pub analyzed_files: Vec<FilePath>,
    /// Reader-facing limits; no tool commands, paths to executables, or stack traces.
    pub limitations: Vec<String>,
    /// Relationship resolution, including empty results. Absent on legacy/structural results: unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

/// Field order: as the indexer writes a report (`version`, `configuration`, `snapshot` after `results`, then
/// `diagnostics`). A failed provider writes `diagnostics` before them, so a list of reports holds
/// [`Ordered`] values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisReport {
    /// Stable provider id; labels the source of each reader-facing coverage result.
    pub provider: String,
    /// Advertised abilities, separate from the results of this run.
    pub capabilities: AnalysisCapabilities,
    /// Files in scope, including those not analyzed or whose analysis failed.
    pub files: Vec<FilePath>,
    pub results: Vec<Ordered<AnalysisResult>>,
    /// Optional on legacy indexes. Adapter version and reuse identities for the analyzed snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// Diagnostic detail for authors. Reader summaries use only the results' limitations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Vec<String>>,
}

string_enum! {
    /// `LanguageInfo.refs`.
    pub enum LanguageRefs {
        Precise = "precise",
        Heuristic = "heuristic",
        None = "none",
    }
}

/// (amended) One entry of `SymbolIndex.languages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageInfo {
    /// Number of indexed files of this language.
    pub files: i64,
    /// Number of symbols extracted from them.
    pub symbols: i64,
    /// Where this language's references come from. "precise": resolved by a SCIP indexer.
    /// "heuristic": scope-aware tree-sitter resolver; treat as hints. "none": no references are
    /// extracted for this language (e.g. yaml, json, toml, text).
    /// This is a coarse compatibility label; independent support and run coverage live in `analysis`.
    pub refs: LanguageRefs,
    /// Tool that produced the references, e.g. "scip-typescript@0.4.0".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Only with `refs: "precise"`: how many files of this language keep the heuristic resolver's references
    /// because the precise tool did not describe them (excluded by build constraints or by the tool's own
    /// configuration, unreadable, ...). Other files may also keep heuristic kinds a precise provider cannot
    /// check. Read each reference's resolution and the analysis reports. Absent when the tool described every file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heuristic_files: Option<i64>,
}

string_enum! {
    /// (amended) Values of `IndexedFile.language`. Files with an unknown extension are "text", so
    /// file-relative anchors work anywhere.
    pub enum FileLanguage {
        Typescript = "typescript",
        Tsx = "tsx",
        Javascript = "javascript",
        Python = "python",
        Go = "go",
        Java = "java",
        Rust = "rust",
        Ruby = "ruby",
        Php = "php",
        Yaml = "yaml",
        Json = "json",
        /// TOML config (`pyproject.toml`, `Cargo.toml`): keys are symbols, like YAML and JSON.
        Toml = "toml",
        Text = "text",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedFile {
    pub path: FilePath,
    /// (amended) See FileLanguage.
    pub language: FileLanguage,
    /// Hash of the whole file.
    pub hash: Hash,
    pub lines: i64,
}

/// The analyzer that supplied a checked fact. Optional on legacy indexes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisProvenance {
    pub id: String,
    pub version: String,
}

string_enum! {
    /// `IndexedSymbol.kind`.
    ///
    /// (amended) Adds "enum" and "key". "key" is a config key (YAML/JSON/TOML key); `path` is then
    /// the dotted key path. Type aliases are "type"; Go structs are "class".
    pub enum SymbolKind {
        Class = "class",
        Interface = "interface",
        Function = "function",
        Method = "method",
        Type = "type",
        Variable = "variable",
        Enum = "enum",
        Key = "key",
        Other = "other",
    }
}

/// Field order: as the indexer writes a symbol (`provider` last; the interface lists it first).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedSymbol {
    pub id: SymbolId,
    pub file: FilePath,
    pub path: SymbolPath,
    pub kind: SymbolKind,
    /// (amended) Excludes leading comments (including doc comments) but includes decorators, `export`
    /// and other modifiers. Anchor spans are relative to `range.startLine`.
    pub range: Range,
    /// Hash of the symbol's full lines.
    pub hash: Hash,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SymbolId>,
    /// Position in SymbolIndex.providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<usize>,
}

string_enum! {
    /// `Reference.kind`.
    ///
    /// `read` includes function values/callback registration; only an invocation is a `call`.
    /// (amended) `request`: a web request (`fetch("/api/orders")`, `requests.get(...)`, `http.Get(...)`) whose
    /// method and path match a server route of the repository; `to` is the route's handler (or the module scope of
    /// the file that defines an inline handler). Always `resolution: "heuristic"`.
    pub enum ReferenceKind {
        Call = "call",
        Import = "import",
        Extends = "extends",
        Implements = "implements",
        TypeRef = "type-ref",
        Read = "read",
        Write = "write",
        Request = "request",
    }
}

string_enum! {
    /// `Reference.resolution`.
    ///
    /// (amended) How `to` was determined. "precise": a SCIP indexer resolved it. "heuristic": the
    /// scope-aware tree-sitter resolver guessed it; the viewer draws such edges lighter and Claude
    /// treats them as hints.
    pub enum Resolution {
        Precise = "precise",
        Heuristic = "heuristic",
    }
}

/// `from` mentions `to` at `site` (a range in from's file). Raw material for static edges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    /// Position in SymbolIndex.providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<usize>,
    /// (amended) Innermost symbol enclosing `site`, or the file's module scope ("<file>#", empty
    /// symbol path) for top-level code.
    pub from: SymbolId,
    /// (amended) Referenced symbol, or a module scope ("<file>#") for whole-module imports.
    pub to: SymbolId,
    pub kind: ReferenceKind,
    pub site: Range,
    pub resolution: Resolution,
}

string_enum! {
    /// `ResourceReference.kind`.
    pub enum ResourceKind {
        Loads = "loads",
        Discovers = "discovers",
        Configures = "configures",
        Overrides = "overrides",
    }
}

string_enum! {
    /// `ResourceReference.resolution`.
    pub enum ResourceResolution {
        Static = "static",
        Inferred = "inferred",
    }
}

/// Field order: as the indexer writes it (`pattern` last; the interface lists it before `resolution`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceReference {
    pub from: SymbolId,
    pub files: Vec<FilePath>,
    pub kind: ResourceKind,
    pub site: Range,
    pub resolution: ResourceResolution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

// ─── Anchors ────────────────────────────────────────────────────────────────────────────────────

string_enum! {
    /// `Anchor.at`.
    pub enum AnchorAt {
        Base = "base",
    }
}

/// `Anchor.span`: 0-based line offsets, inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    pub from: i64,
    pub to: i64,
}

/// `Anchor.resolved`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub commit: String,
    pub range: Range,
    pub status: AnchorStatus,
}

/// A pointer into code, resolved by (file, symbol). `span` narrows to lines relative to the
/// symbol's first line, so edits above the symbol don't break it. Without `symbol`, span is
/// relative to the file (use for config files and other symbol-less text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    /// For a base anchor (`at: "base"`): the changed file's `ChangedFile.path` (for a renamed file the new path; a
    /// patch may name the old one, it is stored as the new one), the key of `ViewerBundle.baseFiles`.
    pub file: FilePath,
    /// `"base"`: the anchor points at the code before the change, the base commit of `Explainer.change`
    /// (read with `git show <base>:<file>`). It has no `symbol` (there is no index of the base commit): its
    /// `span` counts from line 1 of the base file, and `resolved.range` and `resolved.commit` are lines and
    /// commit of the base. Only allowed in a changed file that has a base version (modified, renamed,
    /// deleted). Absent: the current code (the head), like every other anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<AnchorAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<SymbolPath>,
    /// 0-based line offsets, inclusive. Omit = whole symbol / file.
    ///
    /// (amended) Offsets are relative to the symbol's start line (which excludes leading comments and
    /// includes decorators/modifiers; see IndexedSymbol.range), or to file line 1 when `symbol` is
    /// absent, and must lie inside the symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    pub role: AnchorRole,
    /// Hash of the anchored text when last resolved; how drift is detected.
    pub hash: Hash,
    /// Resolution cache. Rewritten on every re-resolve; never hand-edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Resolved>,
}

string_enum! {
    pub enum AnchorRole {
        /// where the thing lives
        Definition = "definition",
        /// where it's invoked (arrows)
        CallSite = "call-site",
        /// other notable references
        Usage = "usage",
        /// config/env that shapes behaviour
        Config = "config",
        /// tests that exercise it
        Test = "test",
    }
}

string_enum! {
    pub enum AnchorStatus {
        /// found, text unchanged
        Ok = "ok",
        /// found at a new range, text unchanged
        Moved = "moved",
        /// found, text changed; explanation may be stale
        Drifted = "drifted",
        /// symbol gone; fix or drop explicitly
        Missing = "missing",
    }
}

// ─── Elements (everything clickable) ────────────────────────────────────────────────────────────

/// Structural: "repo" | "dir:<path>" | "file:<path>" | "sym:<file>#<symbolPath>".
/// Stored: "grp:<slug>" | "concept:<slug>" | "edge:<slug>" (llm/user edges). Derived (never stored):
/// "edge:<kind>:<fromId>-><toId>". Sequence steps share this namespace ("<view-slug>:<n>").
pub type ElementId = String;

string_enum! {
    /// `Node.kind`.
    pub enum NodeKind {
        Repo = "repo",
        Dir = "dir",
        File = "file",
        Symbol = "symbol",
        Group = "group",
    }
}

/// A box. The hierarchy is repo → dir → file → symbol, plus groups that cluster things across
/// folders (e.g. "Scheduling" spanning three files).
///
/// Structural nodes (dir/file/symbol) are derived from the index and only stored here to attach
/// something: a label, an explanation, extra anchors. Groups are always stored.
///
/// IDs:  "repo" | "dir:src/core" | "file:src/runner.ts" | "sym:src/runner.ts#Runner.dispatch"
///       | "grp:<slug>"  (slug chosen once, then kept)
///
/// Field order: as `applyPatch` creates a node (`createElement` in apply.ts), not the interface's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: ElementId,
    pub kind: NodeKind,
    pub label: String,
    /// One or two sentences. Generated lazily when first opened, then cached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Longer markdown. Also lazy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Null only for "repo". Always written, as `null` when there is none.
    pub parent: Option<ElementId>,
    /// Groups only: what the group clusters. Members keep their structural parent. A group with a `role` may
    /// have none: an outside system (a database, an external API) is not code in the repo, so its box is
    /// anchored at the code that talks to it (its `anchors`) instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<ElementId>>,
    /// (amended) What the box is in the architecture, for architecture maps (a system map, the inside of one
    /// service). The viewer draws each role with its own shape (a cylinder for a database, a dashed box for
    /// an outside system) and names the role instead of the kind of code. Absent: a box of code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<NodeRole>,
    /// (amended) The technology, in 1-3 words ("PostgreSQL", "REST API", "Go service"). Shown on the box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tech: Option<String>,
    /// (amended) A view that shows what is inside this box: the next level down (a service's components, a
    /// component's code). The viewer opens it when the reader zooms into the box, and shows the way back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
    /// (amended) A sketch: an idea of the big picture, from a description or from reading, linked to no code. Only a
    /// group can be one, and it holds no members and no anchors, so it never passes for checked code. An llm edge
    /// needs no evidence at an end that is a sketch. The viewer draws it dashed, with a "sketch" badge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sketch: Option<True>,
    pub anchors: Vec<Anchor>,
    pub provenance: Provenance,
}

string_enum! {
    /// (amended) The role of a box on an architecture map (`Node.role`), in the spirit of the C4 model: a
    /// system map shows people, services and data stores; the map of one service shows its components.
    ///
    /// - `person`: a user or another team that uses the system.
    /// - `system`: a whole system, yours or a neighbour's, drawn as one box.
    /// - `service`: a program that runs on its own (a web server, a worker, a CLI).
    /// - `component`: a part of a service with one responsibility (handlers, domain logic, a client).
    /// - `database`, `cache`, `queue`, `storage`: where data is kept or passed on.
    /// - `external`: a system outside the repo that the code calls (a payment API, an identity provider).
    pub enum NodeRole {
        Person = "person",
        System = "system",
        Service = "service",
        Component = "component",
        Database = "database",
        Cache = "cache",
        Queue = "queue",
        Storage = "storage",
        External = "external",
    }
}

string_enum! {
    /// `Edge.kind`.
    ///
    /// (amended) Adds "references": lifted type-refs (`Reference.kind === "type-ref"`), and "requests": lifted
    /// web requests (`Reference.kind === "request"`).
    pub enum EdgeKind {
        Calls = "calls",
        Imports = "imports",
        Extends = "extends",
        Implements = "implements",
        References = "references",
        Reads = "reads",
        Writes = "writes",
        Requests = "requests",
        Emits = "emits",
        Loads = "loads",
        Discovers = "discovers",
        Configures = "configures",
        Overrides = "overrides",
        Custom = "custom",
    }
}

/// An arrow that static analysis can't produce, or a static one you want to label/explain.
/// Typical llm edges: event bus emit → handler, DI wiring, HTTP client → route, queue producer →
/// consumer. These need anchors at BOTH ends (e.g. emit call-site + handler definition), which
/// is the evidence for the claim.
///
/// IDs:  "edge:<kind>:<from>-><to>" for static; "edge:<slug>" for llm/user.
///
/// Field order: as `applyPatch` creates an edge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub id: ElementId,
    pub from: ElementId,
    pub to: ElementId,
    pub kind: EdgeKind,
    pub label: String,
    /// One or two sentences. Generated lazily when first opened, then cached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Longer markdown. Also lazy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// (amended) "A reaches C through B": elements (nodes: symbols, files, groups) the link passes through, in
    /// order, that the view does not draw as boxes. The map draws one arrow from `from` to `to`, marked "via B".
    /// Evidence of an llm edge with `via` is per hop (`from` → via[0] → … → `to`): a hop that the index shows (a
    /// reference from inside one end to inside the other) needs no anchors; any other hop needs an anchor inside
    /// each of its two ends, like an llm edge without `via`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Vec<ElementId>>,
    pub anchors: Vec<Anchor>,
    pub provenance: Provenance,
}

/// A cross-cutting idea that isn't one box: "retry policy", "idempotency", "backpressure".
///
/// Field order: as `applyPatch` creates a concept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Concept {
    pub id: ElementId,
    pub label: String,
    /// One or two sentences. Generated lazily when first opened, then cached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Longer markdown. Also lazy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub anchors: Vec<Anchor>,
    /// Diagram elements to co-highlight when the concept is selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related: Option<Vec<ElementId>>,
    pub provenance: Provenance,
}

// ─── Views ──────────────────────────────────────────────────────────────────────────────────────

/// How a view was made. "No slice" and "slice" are the same recipe:
///   whole repo → { root: "repo", depth: 1 }
///   slice      → { root: "repo", depth: 3, question: "...", entryPoints: [...] }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub root: ElementId,
    pub depth: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_points: Option<Vec<SymbolId>>,
}

string_enum! {
    /// `GraphView.type`.
    pub enum GraphViewType {
        Graph = "graph",
    }
}

string_enum! {
    /// `GraphView.boxText`.
    pub enum BoxText {
        Summary = "summary",
        Members = "members",
    }
}

string_enum! {
    /// `GraphView.render`.
    pub enum Render {
        Matrix = "matrix",
    }
}

/// A value of `GraphView.layout`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

/// A box-and-arrow diagram. `include` is the source of truth for what's shown; `scope` records
/// how it was made so it can be regenerated. If a node and its children are both included, the
/// node renders as a container. Expanding a stub adds nodes to `include`.
///
/// Field order: as `applyPatch` creates a graph view (`createView` in apply.ts).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphView {
    pub id: String,
    pub r#type: GraphViewType,
    pub title: String,
    pub scope: Scope,
    pub include: Vec<ElementId>,
    /// (amended) Which derived (static) edge kinds this view shows. Default when omitted:
    /// ["calls", "extends", "implements"] (see DEFAULT_EDGE_KINDS). Stored edges are always shown,
    /// whatever their kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_kinds: Option<Vec<EdgeKind>>,
    /// Curation: derived nodes/edges you don't want shown here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<Vec<ElementId>>,
    /// (amended) Glob patterns on repo-relative paths, e.g. `["*_test.go", "test/**"]`: a double star crosses
    /// directories, `*` stays inside one path segment, `?` is one character, and a pattern without a slash also
    /// matches the file name at any depth (see glob.rs). Derived edges and stubs are computed without the
    /// references that start or end in a matching file, so an edge that exists only through test files
    /// disappears, and so does a stub that leads only to them. What is not filtered: nodes in `include` (they
    /// always show, and so do the edges of a file or symbol the view includes by name), stored (llm/user)
    /// edges, and the references of files that do not match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_files: Option<Vec<String>>,
    /// (amended) How many of the places where the view stops are drawn: a ghost box for what lies outside,
    /// with dashed stubs from the boxes that reach it. Default when omitted: `{ mode: "top", max: 8 }`, so
    /// a crowded view stays readable (see StubPolicy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stubs: Option<StubPolicy>,
    /// (amended) What a box shows under its label. `"summary"`: its summary (one or two sentences), wrapped on a few
    /// lines, so a reader can scan what every box does without opening it (a map of a whole project). Containers keep
    /// their header. `"members"`: a data-model view. A box of a type (a class, interface, type or enum symbol) whose
    /// included children are boxes without children of their own draws them as rows of one table, each with the type
    /// its declaration line names (`attempts: number`). Each row is its own element: a click shows its code, and the
    /// caret in it lights the row. Arrows come from the rows and from the type's own declaration (`extends`,
    /// `implements`); a reference from code inside the type that the view does not show (a method's body, say) draws
    /// no arrow, since the view is about the data the types hold. Absent: the label and its badge only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_text: Option<BoxText>,
    /// (amended) How the view opens. `"matrix"`: as a dependency matrix, one row and one column per box and the
    /// arrows in the cells, for a map too dense to read as boxes and arrows. Absent: boxes and arrows. The
    /// reader can switch between the two either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<Render>,
    /// Finite positions relative to the rendered container's stable origin (canvas for roots).
    /// Negative children expand the frame around that origin. Everything else is auto-laid-out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<IndexMap<ElementId, Position>>,
    pub provenance: Provenance,
}

string_enum! {
    /// `StubPolicy.mode`.
    pub enum StubMode {
        Top = "top",
        All = "all",
        None = "none",
    }
}

/// (amended) The stub policy of a graph view (`GraphView.stubs`): how many ghost boxes it draws where it
/// stops. Every reference or stored edge with exactly one end in the view is a stub; the ghost is what it
/// leads to.
///
/// - `"top"` (the default): at most `max` ghosts, the ones most references lead to. Outside symbols that
///   live in a file the view shows only in part are folded into one "rest of <file>" ghost per file
///   (`ghost:rest:file:<path>`), and the ghosts beyond `max` into one "N more" ghost per direction
///   (`ghost:more:in`, `ghost:more:out`). A folded ghost is not expanded by one click: it offers the
///   elements it stands for, each with its reference count, and adding one of them expands the view.
/// - `"all"`: every ghost, one per outside element, however many that are (a crowded view).
/// - `"none"`: no stubs and no ghosts; edges that leave the view are simply not drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StubPolicy {
    /// Default `"top"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<StubMode>,
    /// With `mode: "top"`: how many ghosts are kept, most referenced first (ties by id), before the rest are
    /// folded away. A whole number, 0 or more; default 8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
}

string_enum! {
    /// `SequenceView.type`.
    pub enum SequenceViewType {
        Sequence = "sequence",
        Flow = "flow",
    }
}

string_enum! {
    /// `SequenceView.layout`.
    pub enum SequenceLayout {
        CodeFirst = "code-first",
        Diagram = "diagram",
    }
}

/// A sequence diagram: ordered messages between lifelines.
///
/// Field order: as `applyPatch` creates a sequence view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceView {
    pub id: String,
    pub r#type: SequenceViewType,
    pub title: String,
    pub scope: Scope,
    /// Lifelines, left to right.
    pub participants: Vec<ElementId>,
    pub steps: Vec<SequenceStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<Vec<SequenceFrame>>,
    /// (amended) How Read and Explore lay the view out. `"code-first"`: the code is the main pane and the diagram
    /// a narrow outline beside it that follows the selection and the caret (made for the steps of one function).
    /// `"diagram"`: the diagram is the main pane. Absent: code-first when the view has at least 3 steps and
    /// every step's code (current, not base anchors) is in one file, else the diagram.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<SequenceLayout>,
    pub provenance: Provenance,
}

string_enum! {
    /// `SequenceStep.kind`.
    pub enum StepKind {
        Call = "call",
        Return = "return",
        Async = "async",
    }
}

string_enum! {
    /// `SequenceStep.shape`.
    pub enum StepShape {
        Stage = "stage",
        Decision = "decision",
        Terminal = "terminal",
    }
}

/// One arrow in a sequence diagram. Clickable like any element. Anchors are usually the exact
/// call-site in `from` plus the definition in `to`, so clicking highlights both files.
/// IDs must be unique within the explainer and are never renumbered (tours point at them).
///
/// Field order: the order `applyPatch` writes a new step in (`edge` before `anchors`; `summary`, `shape`,
/// `next` last), which is not the order of the TypeScript interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceStep {
    pub id: String,
    pub from: ElementId,
    pub to: ElementId,
    pub label: String,
    pub kind: StepKind,
    /// The edge this message instantiates, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<ElementId>,
    pub anchors: Vec<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<StepShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Vec<FlowLink>>,
}

string_enum! {
    /// `FlowLink.kind`.
    pub enum FlowLinkKind {
        Recurse = "recurse",
        Return = "return",
    }
}

/// A transition of a flow step (`SequenceStep.next`): to `step`, taken when `label` says.
///
/// (amended) `kind` marks a transition that changes the level of a recursive function:
/// - `"recurse"`: the step calls the function again, and the steps from `step` (an earlier step, often the
///   first of the function) run again, one level down. It does not end the step: a step whose `next` has only
///   recurse links still goes on to the next step in the list.
/// - `"return"`: the call returns, back up one level, and the caller goes on at `step` (the step that made the
///   call, or the step that uses the result). Without `step`, back to whoever made the call: the step that
///   recursed one level up, or at the top the code that first called the function (drawn as an arrow out of
///   the step). A terminal step may have return links.
///
/// Absent: an ordinary transition, at the same level.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowLink {
    /// The step it goes to; only a `return` link may leave it out (back to the caller).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FlowLinkKind>,
}

string_enum! {
    /// `SequenceFrame.kind`.
    pub enum FrameKind {
        Loop = "loop",
        Alt = "alt",
        Opt = "opt",
        Par = "par",
    }
}

/// loop / alt / opt / par block spanning a run of steps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceFrame {
    pub id: String,
    pub kind: FrameKind,
    pub label: String,
    pub from_step: String,
    pub to_step: String,
    /// (amended) An `alt` frame only: its alternatives, top to bottom, two or more. They split the frame's steps
    /// with no gap and no overlap: the first starts at `fromStep`, each next one at the step after the one before
    /// ends, and the last ends at `toStep`. The sequence diagram draws a dashed line between two arms and each
    /// arm's condition in brackets; `label` then names what the frame decides. An arm has no id and no anchors:
    /// its code is the code of its steps (a click on its condition selects them). Absent: one label, no lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arms: Option<Vec<SequenceArm>>,
}

/// One alternative of an `alt` frame (`SequenceFrame.arms`): when it runs, and its steps (inclusive).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceArm {
    /// The condition, short: "retries left", "else".
    pub label: String,
    pub from_step: String,
    pub to_step: String,
}

/// `GraphView | SequenceView`, told apart by `type` (which stays where each view writes it, second).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum View {
    Graph(GraphView),
    Sequence(SequenceView),
}

impl View {
    pub fn id(&self) -> &str {
        match self {
            View::Graph(view) => &view.id,
            View::Sequence(view) => &view.id,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            View::Graph(view) => &view.title,
            View::Sequence(view) => &view.title,
        }
    }

    pub fn scope(&self) -> &Scope {
        match self {
            View::Graph(view) => &view.scope,
            View::Sequence(view) => &view.scope,
        }
    }

    pub fn provenance(&self) -> &Provenance {
        match self {
            View::Graph(view) => &view.provenance,
            View::Sequence(view) => &view.provenance,
        }
    }
}

impl From<GraphView> for View {
    fn from(view: GraphView) -> View {
        View::Graph(view)
    }
}

impl From<SequenceView> for View {
    fn from(view: SequenceView) -> View {
        View::Sequence(view)
    }
}

// ─── Tours (presentation) ───────────────────────────────────────────────────────────────────────

/// Field order: as `applyPatch` creates a tour (`summary` before `steps`, `provenance` last).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tour {
    pub id: String,
    pub title: String,
    /// What the tour is about, in 2-5 sentences of markdown: the answer first, then up to four reasons (for a
    /// change: what changes in behaviour, the risk, the tests). Readers see it first, under the tour title.
    /// Optional; `null` in a patch clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub steps: Vec<TourStep>,
    /// (amended) Who made the tour and what the user edited on it, like every other element. An `llm` patch never
    /// changes or removes a tour with `origin: "user"` (one made in the viewer's tour panel), nor a field listed in
    /// `userFields` (`title`, `summary`, `steps`) of a tour the user edited, nor removes a tour that carries
    /// `userFields`.
    /// Optional: a tour without it (written before tours had provenance) counts as `origin: "llm"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TourStep {
    pub id: String,
    pub view: String,
    /// Nodes, edges, concepts or sequence steps to highlight.
    pub focus: Vec<ElementId>,
    /// Override which code is shown. Default: union of the focused elements' anchors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Vec<Anchor>>,
    /// Caption / speaker note, markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<TourEditor>,
}

/// `TourStep.editor`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TourEditor {
    /// Grey out unfocused code. Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dim_others: Option<bool>,
    /// Default true in present mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_file_tree: Option<bool>,
    /// File to open first when focus spans several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<FilePath>,
}

// ─── Explainer (<name>.explainer.json) ──────────────────────────────────────────────────────────

/// `ReviewScope.content`: `"all"`, or a list of ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewContent {
    All,
    Ids(Vec<String>),
}

impl Serialize for ReviewContent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ReviewContent::All => serializer.serialize_str("all"),
            ReviewContent::Ids(ids) => ids.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ReviewContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(text) if text == "all" => Ok(ReviewContent::All),
            value @ Value::Array(_) => Vec::<String>::deserialize(value)
                .map(ReviewContent::Ids)
                .map_err(D::Error::custom),
            _ => Err(D::Error::custom("expected \"all\" or an array of ids")),
        }
    }
}

string_enum! {
    /// `ReviewScope.source`.
    pub enum ReviewSource {
        Anchored = "anchored",
        Repository = "repository",
    }
}

/// Exact stored content and evidence inspected by an author; no implicit runtime coverage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewScope {
    /// All stored content, or non-empty node/edge/concept/view/tour IDs (not their dependencies).
    pub content: ReviewContent,
    /// Attached anchors only, or also the full indexed file manifest.
    pub source: ReviewSource,
    /// Additional whole indexed files explicitly inspected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<FilePath>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFingerprint {
    /// `"xpl-review@1"`.
    pub version: String,
    pub content_hash: Hash,
    pub evidence_hash: Hash,
}

/// Self-reported author inspection, not authenticated identity or automatic semantic verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRecord {
    pub reviewer: String,
    pub reviewed_at: String,
    pub scope: ReviewScope,
    pub omissions: Vec<String>,
    pub fingerprint: ReviewFingerprint,
    /// Index commit at recording time. Narrow reviews can remain current across later commits.
    pub source_commit: String,
}

/// `Explainer.repo`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainerRepo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub commit: String,
}

/// `Explainer.index`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainerIndex {
    pub path: String,
    pub commit: String,
}

/// An explainer file in memory: the JSON object as it was read (the `Explainer` of `schema.ts`).
///
/// It is a JSON document, not a struct, because that is what the TypeScript works on and what a user can
/// tell apart on disk (measured on the real CLI, see PORTING.md, Decisions 1):
///
/// - a key xpl does not know, at any depth, passes validation and is still there after `xpl apply`;
/// - keys stay in the order they were first written: a patch appends a new key at the end of an element;
/// - a file with a wrong type in it must reach `validateExplainer`, which reports each problem by path.
///
/// So validation, `applyPatch`, the model and lint read and change the `serde_json::Value` inside (see the
/// field helpers in `util`). The typed structs of this module are for entries known to be valid ([`decode`])
/// and for building new ones. [`ExplainerData`] is the typed shape of the whole file.
///
/// Write it with `util::json_stringify_pretty` plus a newline; that gives a committed file back byte for byte.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Explainer(pub JsonMap);

impl Explainer {
    /// The explainer a parsed file holds. `Err` gives the value back when it is not a JSON object (the CLI
    /// then says "does not contain a JSON object").
    pub fn from_value(value: Value) -> Result<Explainer, Value> {
        match value {
            Value::Object(map) => Ok(Explainer(map)),
            other => Err(other),
        }
    }

    /// The document as a JSON value (a copy), to write or to embed.
    pub fn to_value(&self) -> Value {
        Value::Object(self.0.clone())
    }

    /// The document as a JSON value, giving up the explainer.
    pub fn into_value(self) -> Value {
        Value::Object(self.0)
    }

    /// A new document from typed parts, with the keys in the order of [`ExplainerData`].
    pub fn from_data(data: &ExplainerData) -> Explainer {
        match serde_json::to_value(data) {
            Ok(Value::Object(map)) => Explainer(map),
            // a struct of strings, numbers and lists always becomes an object
            _ => Explainer(JsonMap::new()),
        }
    }

    /// The whole document as typed data; `None` when any part does not have its type's shape.
    /// Only for a document that validation accepted.
    pub fn data(&self) -> Option<ExplainerData> {
        ExplainerData::deserialize(&self.0).ok()
    }

    /// `explainer[key]`: `None` is `undefined`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// `explainer.title` when it is a string.
    pub fn title(&self) -> Option<&str> {
        self.0.get("title").and_then(Value::as_str)
    }

    /// `explainer.repo.name` when it is a string.
    pub fn repo_name(&self) -> Option<&str> {
        self.0.get("repo").and_then(|repo| str_field(repo, "name"))
    }

    /// `explainer.repo.commit` when it is a string.
    pub fn repo_commit(&self) -> Option<&str> {
        self.0
            .get("repo")
            .and_then(|repo| str_field(repo, "commit"))
    }

    /// `explainer.index.path` when it is a string.
    pub fn index_path(&self) -> Option<&str> {
        self.0
            .get("index")
            .and_then(|index| str_field(index, "path"))
    }

    /// `explainer.index.commit` when it is a string.
    pub fn index_commit(&self) -> Option<&str> {
        self.0
            .get("index")
            .and_then(|index| str_field(index, "commit"))
    }

    /// `explainer.change` as a typed record; `None` when absent or malformed (`changeShapeIssues` says why).
    pub fn change(&self) -> Option<ChangeRecord> {
        self.0.get("change").and_then(decode)
    }

    /// The entries of `explainer.nodes`; empty when it is absent or not an array. Entries can be anything.
    pub fn nodes(&self) -> &[Value] {
        arr(self.0.get("nodes"))
    }

    /// The entries of `explainer.edges`; see [`Explainer::nodes`].
    pub fn edges(&self) -> &[Value] {
        arr(self.0.get("edges"))
    }

    /// The entries of `explainer.concepts`; see [`Explainer::nodes`].
    pub fn concepts(&self) -> &[Value] {
        arr(self.0.get("concepts"))
    }

    /// The entries of `explainer.views`; see [`Explainer::nodes`].
    pub fn views(&self) -> &[Value] {
        arr(self.0.get("views"))
    }

    /// The entries of `explainer.tours`; see [`Explainer::nodes`].
    pub fn tours(&self) -> &[Value] {
        arr(self.0.get("tours"))
    }
}

impl Deref for Explainer {
    type Target = JsonMap;
    fn deref(&self) -> &JsonMap {
        &self.0
    }
}

impl DerefMut for Explainer {
    fn deref_mut(&mut self) -> &mut JsonMap {
        &mut self.0
    }
}

impl fmt::Display for Explainer {
    /// The file's text without the final newline: `JSON.stringify(explainer, null, 2)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::util::json_stringify_pretty_map(&self.0))
    }
}

/// The fields of an explainer, typed: the interface `Explainer` of `schema.ts`. For building a new
/// explainer ([`Explainer::from_data`]) and for reading one that is valid ([`Explainer::data`]).
/// A stored file is an [`Explainer`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainerData {
    /// `"code-explainer@0"` (`EXPLAINER_SCHEMA`).
    pub schema: String,
    pub title: String,
    pub repo: ExplainerRepo,
    /// The index this file was last resolved against. (amended) `path` is repo-root-relative, e.g.
    /// ".explainer/index-wt-3f1a9c2e4b.json"; `commit` is that index's commit id (a short git hash, an
    /// explicit `--commit`, or "wt-<hash>" for a dirty work tree).
    pub index: ExplainerIndex,
    /// (amended) Who the page is for and how deep it goes: shown under the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ExplainerScope>,
    /// Absent on legacy explainers: unchecked. Written only by user patches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewRecord>,
    /// The change this explainer is about (a PR or MR), when there is one: written by `xpl change <name>
    /// <base>..<head>` (or `<base> --worktree`, and `xpl live`), never by patches. `head` is the commit the index was
    /// built from; for a working-tree change, the index commit id itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<ChangeRecord>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub concepts: Vec<Concept>,
    pub views: Vec<View>,
    pub tours: Vec<Tour>,
}

/// (amended) The explainer as a whole (`Explainer.scope`); not a view's `Scope`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainerScope {
    /// One short line: who the page is for and at what level ("Overview, for anyone new to ky", "Deep dive, for
    /// engineers working on chi's router"). The viewer shows it under the title; absent, it shows nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
}

// ─── Change record (Explainer.change) ───────────────────────────────────────────────────────────

/// The change between two commits, as git computes it (`git diff -M`), or (amended) between a commit and the working
/// tree (`worktree: true`: `git diff -M <base>` plus the untracked files the index holds).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRecord {
    /// Full commit SHA of the code before the change.
    pub base: String,
    /// Full commit SHA of the code after the change: the commit the index was built from. With `worktree`, the commit
    /// id of that index instead (`wt-35af5f4417`): the working tree has no commit.
    pub head: String,
    /// (amended) The head is the working tree the index was built from, not a commit. Absent for two commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<True>,
    /// Every changed file, in git's order (sorted by path).
    pub files: Vec<ChangedFile>,
}

string_enum! {
    /// `ChangedFile.status`.
    pub enum ChangeStatus {
        Added = "added",
        Modified = "modified",
        Deleted = "deleted",
        Renamed = "renamed",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    /// Path at head; for a deleted file the path it had at base.
    pub path: FilePath,
    pub status: ChangeStatus,
    /// Renamed files only: the path at base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<FilePath>,
    /// `git diff -U0` hunks: 1-based lines as git prints them (`@@ -oldStart,oldLines +newStart,newLines @@`).
    pub hunks: Vec<ChangeHunk>,
    /// Why `xpl index` leaves the file out, when it does: at head, or for a deleted file at base. Written by
    /// `xpl change`; absent in records made before it was written, and for a file the index has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded: Option<ExclusionReason>,
}

string_enum! {
    /// Why file discovery leaves a file out of the index (`@xpl/indexer` `discoverFiles`).
    pub enum ExclusionReason {
        Generated = "generated",
        Dependency = "dependency",
        Lockfile = "lockfile",
        Oversized = "oversized",
        Binary = "binary",
        NonFile = "non-file",
        Unreadable = "unreadable",
    }
}

/// One hunk of a diff without context lines. `oldLines` lines starting at `oldStart` in the base were replaced by
/// `newLines` lines starting at `newStart` in the head. A count of 0 means a pure insertion or deletion; the start is
/// then the line after which it happened (git's convention).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeHunk {
    pub old_start: i64,
    pub old_lines: i64,
    pub new_start: i64,
    pub new_lines: i64,
}

/* ───────────────────────────────────────────────────────────────────────────────────────────────
 * Derived by the viewer (never stored)
 *
 * - Structural nodes: every dir/file/symbol in the index is a node ("dir:…", "file:…", "sym:…").
 *   A stored Node with the same id overlays label/summary/anchors on top.
 * - Static edges: index refs lifted to the level a view shows (symbol→symbol calls become
 *   file→file when files are shown), for the kinds in the view's `edgeKinds`. Anchors: the ref
 *   sites + the target's definition. Refs to or from a module scope ("<file>#") lift to the file.
 *   Edges built only from heuristic refs are drawn lighter.
 * - Stubs: edges from an included node to a non-included one, drawn to ghost boxes (by default the 8 most
 *   referenced; the others are folded, see StubPolicy). Clicking a ghost expands it, or offers what it folds.
 * - Code focus of a selection: union of its anchors. A structural node with no anchors falls
 *   back to its own range (symbol), whole file (file) or its files (dir).
 * - Reverse lookup (code → elements): interval index over resolved anchor ranges. Innermost
 *   range wins; ties highlight all matches.
 *
 * Regeneration on a new commit
 *   1. Build the new index.
 *   2. Re-resolve every anchor → ok | moved | drifted | missing.
 *   3. Re-explain only llm elements with drifted anchors, skipping userFields and origin "user".
 *   4. Surface missing anchors for fixing; never drop them silently.
 *
 * Validation on every write by Claude
 *   - Every anchor resolves to "ok" against the current index.
 *   - Every referenced ElementId exists in the file or is derivable from the index.
 *   - llm edges carry anchors at both ends.
 * ─────────────────────────────────────────────────────────────────────────────────────────────── */
