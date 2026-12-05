//! The indexer: file discovery, the language packs, the resolver and SCIP import. It began as a port of the
//! TypeScript `@xpl/indexer`, one module per source file; where a comment says "TypeScript", it means that
//! implementation, removed after merge b1e33af (rust/PORTING.md).
//!
//! Two modules have no TypeScript file: `syntax` (the syntax tree, where TypeScript imports
//! `web-tree-sitter`) and `abort` (JavaScript's `AbortSignal`).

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

// The exports of `index.ts`, in its order. A module that is not ported yet exports nothing, which is what the
// `allow` is for; its line is here already so that the people porting it do not all have to edit this file.
// A name `index.ts` exports from such a module must be `pub` in the module; anything else it declares `pub`
// is exported too, so keep helpers private or `pub(crate)`.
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

// Rust only.
pub use crate::abort::AbortSignal;
pub use crate::syntax::{Node, Point, Query, SyntaxTree};
