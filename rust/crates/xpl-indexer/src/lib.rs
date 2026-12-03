//! Rust port of `packages/indexer` (`@xpl/indexer`). One module per TypeScript source file.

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
pub mod syntax_errors;
pub mod tags;
pub mod tree_sitter;
pub mod wasm;
pub mod wasm_files;
