//! Port of `packages/indexer/src/languages/toml.ts`.
//!
//! TOML language pack: every key is a symbol (`kind: "key"`) whose path is the dotted key path, like YAML and
//! JSON (`pyproject.toml`: `[project.scripts]` + `flask = "flask.cli:main"` -> `project.scripts.flask`).
//! No reference sites.
//!
//! - a table header `[a.b]` is the symbol `a.b`, spanning the header and the pairs under it up to the next
//!   header (comments after the last pair belong to what follows, as in YAML). The tables that are only
//!   implied (`a` in `[a.b]`) are not symbols: they have no range of their own, and tables of one name are
//!   not contiguous;
//! - a pair `k = v` is `<table>.k`; a dotted key `x.y = v` is `<table>.x.y` (one symbol, the pair; its prefixes
//!   are not symbols). The range is the whole pair, a multi-line array included;
//! - an array of tables `[[a.b]]` addresses its elements by index, `a.b.0`, `a.b.1`, ..., each element being a
//!   symbol that spans its header and pairs; a table below one belongs to the latest element:
//!   `[[fruits]]` + `[fruits.physical]` -> `fruits.0.physical`; a pair inside is `fruits.0.name`;
//! - inline tables and arrays behave like YAML mappings and sequences: `opts = { a = 1, b = { c = 2 } }` gives
//!   `opts`, `opts.a`, `opts.b`, `opts.b.c`; `xs = [{ k = 1 }]` gives `xs`, `xs.0.k`;
//! - quoted keys are unquoted (`"a b" = 1` -> `a b`); at most 6 levels of keys (indices do not count) and 2000
//!   keys per file, as for YAML.
//!
//! The files are `toml` in the index (`language_for_path` maps `.toml`), and the pack is found by that language.

use std::collections::HashMap;

use xpl_core::util::js_slice;
use xpl_core::{AnalysisCapabilities, Error, FileLanguage, FilePath};

use crate::analysis::STRUCTURE_SUPPORT;
use crate::ast::points_to_span;
use crate::parse::{MAX_TREE_DEPTH, STACK_OVERFLOW_MESSAGE};
use crate::syntax::{Node, Point};
use crate::wasm_files::GrammarId;

use super::json::json_parse_string;
use super::keys::{KeyCollector, MAX_KEY_DEPTH, MAX_NESTING};
use super::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, LanguagePack, PackRefs,
    PackageScope, RepoView, Span,
};

/// Named children without comments (comments are extras and can sit between any two tokens).
fn named(node: Node<'_>) -> Vec<Node<'_>> {
    let mut children = node.named_children();
    children.retain(|c| !c.is("comment"));
    children
}

/// The text of a quoted key without its quotes (`"a\tb"` with its escapes, `'a\b'` literally).
fn unquote(raw: &str) -> String {
    if raw.starts_with('\'') {
        return js_slice(raw, 1, Some(-1)).to_string();
    }
    // TOML escapes JSON does not have (`\xHH`, `\e`): fall back to the raw text
    json_parse_string(raw).unwrap_or_else(|| js_slice(raw, 1, Some(-1)).to_string())
}

/// The segments a key node spells: `a` -> [a], `a."b c".d` -> [a, "b c", d].
///
/// TypeScript recurses once per `dotted_key`, and the grammar nests one of those per dot. A key of some
/// 5,000 segments or more overflows its stack there, and the file loses its symbols. Here the walk is a loop,
/// and a key nested deeper than `MAX_TREE_DEPTH` is that same error (PORTING.md, Decisions 19).
fn key_segments(key: Option<Node<'_>>) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    let mut stack: Vec<(Node<'_>, usize)> = key.map(|key| (key, 1)).into_iter().collect();
    while let Some((key, depth)) = stack.pop() {
        if depth > MAX_TREE_DEPTH {
            return Err(Error::new(STACK_OVERFLOW_MESSAGE));
        }
        match key.kind() {
            "bare_key" => out.push(key.text().to_string()),
            "quoted_key" => out.push(unquote(key.text())),
            "dotted_key" => {
                for part in named(key).into_iter().rev() {
                    stack.push((part, depth + 1));
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Position after the last token of `node` that is not a comment (a pair's trailing comment is not part of it).
fn content_end(node: Node<'_>) -> Point {
    node.children()
        .into_iter()
        .rev()
        .find(|child| !child.is("comment"))
        .map_or_else(|| node.end_position(), Node::end_position)
}

const SEPARATOR: &str = "\u{0}";

struct TomlWalker<'a> {
    keys: KeyCollector,
    /// The index of the latest element of each array of tables, by its logical path (no indices).
    latest: HashMap<String, usize>,
    /// Elements seen so far per array of tables, by its resolved path: a new parent element restarts the count.
    counts: HashMap<String, usize>,
    ctx: &'a FileContext<'a>,
}

impl<'a> TomlWalker<'a> {
    fn new(ctx: &'a FileContext<'a>) -> TomlWalker<'a> {
        TomlWalker {
            keys: KeyCollector::new(),
            latest: HashMap::new(),
            counts: HashMap::new(),
            ctx,
        }
    }

    fn run(&mut self, root: Node<'_>) -> Result<(), Error> {
        for node in named(root) {
            match node.kind() {
                "table" | "table_array_element" => {
                    let logical = key_segments(named(node).first().copied())?;
                    if logical.is_empty() {
                        continue;
                    }
                    // path of the current table (indices included)
                    let table = self.header_path(&logical, node.is("table_array_element"));
                    // keys in it (indices excluded)
                    let table_depth = logical.len();
                    // the path of its symbol, when it has one
                    let mut table_symbol: Option<String> = None;
                    if table_depth <= MAX_KEY_DEPTH {
                        let path = table.join(".");
                        if self.emit(&path, node, None) {
                            table_symbol = Some(path);
                        }
                    } else {
                        self.keys.depth_limited = true;
                    }
                    for pair in named(node) {
                        if pair.is("pair") {
                            self.pair(pair, &table, table_depth, table_symbol.as_deref())?;
                        }
                    }
                }
                "pair" => self.pair(node, &[], 0, None)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// The path of a table header: its segments, with the index of the current element after every one that
    /// names an array of tables (`[fruits.physical]` below `[[fruits]]` is `fruits.0.physical`), and, for
    /// `[[...]]`, the index of the element it starts.
    fn header_path(&mut self, logical: &[String], is_element: bool) -> Vec<String> {
        let mut path: Vec<String> = Vec::new();
        for i in 0..logical.len() {
            path.push(logical[i].clone());
            let key = logical[..=i].join(SEPARATOR);
            if i < logical.len() - 1 {
                if let Some(current) = self.latest.get(&key) {
                    path.push(current.to_string());
                }
            } else if is_element {
                let resolved = path.join(SEPARATOR);
                let next = self.counts.get(&resolved).copied().unwrap_or(0);
                self.counts.insert(resolved, next + 1);
                self.latest.insert(key, next);
                path.push(next.to_string());
            }
        }
        path
    }

    fn emit(&mut self, path: &str, node: Node<'_>, parent_path: Option<&str>) -> bool {
        let start = node.start_position();
        let end = content_end(node);
        let span: Span =
            points_to_span(start.row, start.column, end.row, end.column, self.ctx.lines);
        self.keys.add(path, span, parent_path)
    }

    /// `key = value` (key possibly dotted) under the table `prefix`, whose symbol is `parent`.
    fn pair(
        &mut self,
        node: Node<'_>,
        prefix: &[String],
        depth: usize,
        parent: Option<&str>,
    ) -> Result<(), Error> {
        if prefix.len() > MAX_NESTING {
            self.keys.nesting_limited = true;
            return Ok(());
        }
        let parts = named(node);
        let key = key_segments(parts.first().copied())?;
        if key.is_empty() {
            return Ok(());
        }
        let key_depth = depth + key.len();
        if key_depth > MAX_KEY_DEPTH {
            self.keys.depth_limited = true;
            return Ok(());
        }
        let mut segments = prefix.to_vec();
        segments.extend(key);
        let path = segments.join(".");
        if !self.emit(&path, node, parent) {
            return Ok(());
        }
        // a pair whose only part is its key has no value
        if let Some(value) = parts.last().filter(|_| parts.len() > 1) {
            self.value(*value, &segments, key_depth, &path)?;
        }
        Ok(())
    }

    /// The keys inside an inline table or array value: `segments` is the path of the value.
    fn value(
        &mut self,
        node: Node<'_>,
        segments: &[String],
        depth: usize,
        parent: &str,
    ) -> Result<(), Error> {
        if segments.len() > MAX_NESTING {
            self.keys.nesting_limited = true;
            return Ok(());
        }
        if node.is("inline_table") {
            for pair in named(node) {
                if pair.is("pair") {
                    self.pair(pair, segments, depth, Some(parent))?;
                }
            }
        } else if node.is("array") {
            for (index, item) in named(node).into_iter().enumerate() {
                let mut below = segments.to_vec();
                below.push(index.to_string());
                self.value(item, &below, depth, parent)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct TomlPack;

pub static TOML_PACK: TomlPack = TomlPack;

impl ConfigurationReader for TomlPack {}

impl LanguagePack for TomlPack {
    fn capabilities(&self) -> AnalysisCapabilities {
        STRUCTURE_SUPPORT.clone()
    }
    fn id(&self) -> &'static str {
        "toml"
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Toml]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Toml
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::File
    }
    fn refs(&self) -> PackRefs {
        PackRefs::None
    }

    fn extract(&self, ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        let mut walker = TomlWalker::new(ctx);
        walker.run(ctx.tree.root_node())?;
        Ok(FileFacts {
            warnings: walker.keys.warnings(),
            symbols: walker.keys.drafts,
            ..FileFacts::default()
        })
    }

    fn classify_site(
        &self,
        _ctx: &FileContext<'_>,
        _line: i64,
        _col: i64,
    ) -> Option<ClassifiedSite> {
        None
    }

    fn resolve_module(&self, _spec: &str, _from_file: &str, _repo: &dyn RepoView) -> Vec<FilePath> {
        Vec::new()
    }

    // The walk stops at `MAX_NESTING`, and `key_segments` counts its own depth.
    fn max_tree_depth(&self) -> Option<usize> {
        None
    }
}
