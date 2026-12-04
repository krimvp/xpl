//! Port of `packages/indexer/src/wasm.ts`: the grammars, ready to parse with.
//!
//! TypeScript reads a `.wasm` file per grammar at run time, once per process. Here each grammar is a crate
//! that is linked in, so there is nothing to initialise and nothing that can be missing:
//!
//! ```ignore
//! use xpl_indexer::syntax::SyntaxTree;
//! use xpl_indexer::wasm::{create_parser, GrammarId};
//!
//! let mut parser = create_parser(GrammarId::Typescript);
//! let tree = SyntaxTree::parse(&mut parser, source_text);   // Option<SyntaxTree>
//! // ... walk tree.root_node() ...
//! ```
//!
//! Most code does not call this module: `ParserPool` (parse.rs) keeps one parser per grammar, and
//! `with_parsed_file` hands a pack its tree.
//!
//! Node positions (`start_index`, `start_position().column`, ...) are UTF-16 code unit offsets into the
//! source text, as in TypeScript, matching the schema's column convention. `syntax.rs` sees to that; a
//! native `tree_sitter::Tree` got any other way counts bytes and must not reach a pack.
//!
//! No port: `initParser` (nothing to initialise), `loadedWasmMatches` (a linked grammar cannot change while
//! the process runs), and the "wasm file not found" error.

use tree_sitter::{Language, Parser};
use xpl_core::Error;

pub use crate::wasm_files::*;

/// The grammar for `id`. `Language` values are cheap handles to static tables.
pub fn load_language(id: GrammarId) -> Language {
    match id {
        GrammarId::Typescript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        GrammarId::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        GrammarId::Python => tree_sitter_python::LANGUAGE.into(),
        GrammarId::Rust => tree_sitter_rust::LANGUAGE.into(),
        GrammarId::Ruby => tree_sitter_ruby::LANGUAGE.into(),
        GrammarId::Go => tree_sitter_go::LANGUAGE.into(),
        GrammarId::Java => tree_sitter_java::LANGUAGE.into(),
        // The grammar of a `.php` file (HTML text with `<?php` tags), as `tree-sitter-php.wasm` is.
        GrammarId::Php => tree_sitter_php::LANGUAGE_PHP.into(),
        GrammarId::Yaml => tree_sitter_yaml::LANGUAGE.into(),
        GrammarId::Json => tree_sitter_json::LANGUAGE.into(),
        GrammarId::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
    }
}

/// The grammar id a string names. TypeScript's `loadLanguage` rejects any other string with this message.
pub fn grammar_id(id: &str) -> Result<GrammarId, Error> {
    GrammarId::parse(id).ok_or_else(|| {
        let ids: Vec<&str> = GRAMMAR_IDS.iter().map(|id| id.as_str()).collect();
        Error::new(format!(
            "unknown grammar \"{id}\" (expected one of {})",
            ids.join(", ")
        ))
    })
}

/// A new parser with the grammar for `id` already set. Dropping it frees it.
pub fn create_parser(id: GrammarId) -> Parser {
    let mut parser = Parser::new();
    // The grammar crates are pinned to versions this runtime reads; `tests/syntax.rs` parses with each one.
    let set = parser.set_language(&load_language(id));
    debug_assert!(
        set.is_ok(),
        "grammar {id} does not fit the tree-sitter runtime"
    );
    parser
}
