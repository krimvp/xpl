//! Port of `packages/indexer/src/parse.ts`.
//!
//! Parsing helpers on top of wasm.rs: one parser per grammar, reused across files, and a `FileContext`
//! builder. Nothing has to be freed by hand: dropping a `ParserPool` frees its parsers, dropping a
//! `ParsedFile` frees its tree (TypeScript's `dispose()`).

use std::cell::RefCell;
use std::collections::HashMap;

use xpl_core::{split_lines, Error, FileLanguage};

use crate::languages::pack_for_file;
use crate::languages::types::{FileContext, LanguagePack};
use crate::syntax::SyntaxTree;
use crate::wasm::create_parser;
use crate::wasm_files::GrammarId;

/// Rust only. The deepest syntax tree a pack is given unless it says otherwise
/// (`LanguagePack::max_tree_depth`). PORTING.md, Decisions 14.
///
/// A walk that recurses once per level of the tree needs stack in proportion to this number. In TypeScript
/// such a file overflows the JavaScript stack somewhere between 1,500 and 9,500 levels, depending on the pack.
pub const MAX_TREE_DEPTH: usize = 4000;

/// Rust only. The stack a thread needs to run packs on trees up to `MAX_TREE_DEPTH` deep: 64 KiB per level,
/// far more than a walk of several functions per level uses. The CLI runs its work on a thread this big
/// (PORTING.md, Decisions 7); the main thread of a process and the threads of the test runner are smaller.
pub const PACK_STACK_BYTES: usize = 256 * 1024 * 1024;

/// Rust only. The message of JavaScript's `RangeError` for a stack overflow.
pub const STACK_OVERFLOW_MESSAGE: &str = "Maximum call stack size exceeded";

/// Rust only. Fail, with the error TypeScript reports when its stack overflows, when `tree` nests deeper than
/// `limit`. `parse_file` calls it for a pack; code that walks a tree it parsed itself (a tags provider) calls
/// it before a recursive walk.
pub fn check_tree_depth(tree: &SyntaxTree<'_>, limit: usize) -> Result<(), Error> {
    if tree.max_depth() > limit {
        return Err(Error::new(STACK_OVERFLOW_MESSAGE));
    }
    Ok(())
}

/// Reusable parsers, one per grammar.
#[derive(Default)]
pub struct ParserPool {
    parsers: RefCell<HashMap<GrammarId, ::tree_sitter::Parser>>,
}

impl ParserPool {
    pub fn new() -> ParserPool {
        ParserPool::default()
    }

    /// Parse `source` with the grammar `id`.
    pub fn parse<'s>(&self, id: GrammarId, source: &'s str) -> Result<SyntaxTree<'s>, Error> {
        let mut parsers = self.parsers.borrow_mut();
        let parser = parsers.entry(id).or_insert_with(|| create_parser(id));
        SyntaxTree::parse(parser, source)
            .ok_or_else(|| Error::new(format!("tree-sitter ({id}) returned no tree")))
    }
}

/// A parsed file with its language pack. Dropping it frees the syntax tree.
pub struct ParsedFile<'s> {
    file: &'s str,
    language: FileLanguage,
    source: &'s str,
    lines: Vec<&'s str>,
    tree: SyntaxTree<'s>,
    pub pack: &'static dyn LanguagePack,
}

impl ParsedFile<'_> {
    /// What `LanguagePack::extract` and `classify_site` take.
    pub fn ctx(&self) -> FileContext<'_> {
        FileContext {
            file: self.file,
            language: self.language,
            source: self.source,
            lines: &self.lines,
            tree: &self.tree,
        }
    }
}

/// Parse `source` as `language` with the registered pack. Returns `None` when the file has no pack (plain
/// text). This is the "reparse helper" a SCIP importer uses to run `pack.classify_site` on a file.
///
/// Fails when the tree nests deeper than the pack takes (`check_tree_depth`): TypeScript parses such a file
/// and then overflows its stack in the pack, and its callers report that error the same way.
pub fn parse_file<'s>(
    pool: &ParserPool,
    file: &'s str,
    language: FileLanguage,
    source: &'s str,
) -> Result<Option<ParsedFile<'s>>, Error> {
    let Some(pack) = pack_for_file(file, language) else {
        return Ok(None);
    };
    parse_with(pool, pack, file, language, source).map(Some)
}

/// Rust only: `parse_file` for a caller that holds the pack already (the tests of a pack, before and after
/// it is registered).
pub fn parse_with<'s>(
    pool: &ParserPool,
    pack: &'static dyn LanguagePack,
    file: &'s str,
    language: FileLanguage,
    source: &'s str,
) -> Result<ParsedFile<'s>, Error> {
    let tree = pool.parse(pack.grammar_for(language), source)?;
    if let Some(limit) = pack.max_tree_depth() {
        check_tree_depth(&tree, limit)?;
    }
    Ok(ParsedFile {
        file,
        language,
        source,
        lines: split_lines(source),
        tree,
        pack,
    })
}

/// `parse_file`, run `f` on the context. `None` if there is no pack.
pub fn with_parsed_file<T>(
    pool: &ParserPool,
    file: &str,
    language: FileLanguage,
    source: &str,
    f: impl FnOnce(&FileContext<'_>, &'static dyn LanguagePack) -> T,
) -> Result<Option<T>, Error> {
    let Some(parsed) = parse_file(pool, file, language, source)? else {
        return Ok(None);
    };
    Ok(Some(f(&parsed.ctx(), parsed.pack)))
}
