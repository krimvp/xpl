//! The indexer: file discovery, the language packs, the resolver and SCIP import.
//!
//! Where a comment in `commit`, `snapshot` or `extraction_cache` says "TypeScript" about xpl itself, it means
//! xpl's Node implementation, removed after merge b1e33af (rust/PORTING.md).

pub mod abort;
pub mod analysis;
pub mod ast;
pub mod build;
pub mod commit;
pub mod extraction_cache;
pub mod files;
pub mod hash;
pub mod http;
pub mod languages;
pub mod parse;
pub mod progress;
pub mod providers;
pub mod repo;
pub mod resolve;
pub mod resources;
pub mod scip;
pub mod snapshot;
pub mod symbols;
pub mod syntax;
pub mod syntax_errors;
pub mod tags;
pub mod tree_sitter;
pub mod wasm;
pub mod wasm_files;

// The crate's public names. A glob exports everything a module declares `pub`, so keep helpers private or
// `pub(crate)`.
#[allow(unused_imports)]
pub use {
    crate::ast::{node_span, points_to_span, span_between, span_contains, SpanIndex},
    crate::build::*,
    crate::commit::{
        is_work_tree_clean, resolve_commit_id, short_head, validate_commit_id, working_tree_id,
        CommitIdOptions,
    },
    crate::extraction_cache::{repository_directory_identities, ExtractionReport},
    crate::files::{
        detect_git, discover_files, file_exclusion, is_lockfile, language_for_path, read_source,
        text_exclusion, DiscoverOptions, DiscoveredFile, Discovery, ExclusionReport, GitInfo,
        GitOptions, FILE_LANGUAGES, MAX_FILE_BYTES,
    },
    crate::hash::FileHasher,
    crate::languages::{
        language_packs, pack_for, pack_for_file, ClassifiedSite, ExportFact, FileContext,
        FileFacts, ImportBinding, LanguagePack, RepoView, SiteDraft, SiteKind, Span, SymbolDraft,
        TypeFact, GO_PACK, JAVA_PACK, JSON_PACK, PYTHON_PACK, TOML_PACK, TYPESCRIPT_PACK,
        YAML_PACK,
    },
    crate::parse::{parse_file, parse_with, with_parsed_file, ParsedFile, ParserPool},
    crate::progress::IndexProgress,
    crate::providers::{
        index_providers, merge_provider, normalize_provider, provider_range, register_provider,
        unregister_provider, IndexProvider, ProviderDeclaration, ProviderInput, ProviderOutput,
        ProviderRange, ProviderRelationship, ProviderSource,
    },
    crate::resolve::heuristic::*,
    crate::scip::artifact::*,
    crate::scip::resolvers::*,
    crate::snapshot::*,
    crate::symbols::{assemble_symbols, AssembledSymbols, SymbolEntry, SymbolLookup},
    crate::tree_sitter::*,
    crate::wasm::*,
};

pub use crate::abort::AbortSignal;
pub use crate::syntax::{Node, Point, Query, SyntaxTree};
