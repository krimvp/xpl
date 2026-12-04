//! The syntax tree every pack walks. Rust only: it stands where TypeScript imports `web-tree-sitter`.
//!
//! TypeScript hands web-tree-sitter a JavaScript string, so every offset and column it gets back counts
//! UTF-16 code units, and the index stores those numbers. [`SyntaxTree::parse`] gives the native parser the
//! same UTF-16 text (`Parser::parse_utf16_le`), which runs the same C code web-tree-sitter runs, and
//! [`Node`] halves the byte offsets the way web-tree-sitter does. A pack therefore never converts a
//! position: `start_index()`, `start_position().column` and the rest are already the numbers TypeScript
//! sees. PORTING.md, Decisions 9, has the reasoning and the proof (every node of 3 repositories compared).
//!
//! [`Node`] has the members of web-tree-sitter's `Node` that the TypeScript indexer uses, under snake_case
//! names, each calling the C function web-tree-sitter calls:
//!
//! | TypeScript                         | Rust                                    |
//! | ---------------------------------- | --------------------------------------- |
//! | `node.type`                        | `node.kind()`                           |
//! | `node.text`                        | `node.text()` (a slice of the source)   |
//! | `node.id`                          | `node.id()`                             |
//! | `node.startIndex`, `endIndex`      | `node.start_index()`, `end_index()`     |
//! | `node.startPosition`, `endPosition`| `node.start_position()`, `end_position()` |
//! | `node.parent`                      | `node.parent()`                         |
//! | `node.children`, `namedChildren`   | `node.children()`, `named_children()`   |
//! | `node.child(i)`, `namedChild(i)`   | `node.child(i)`, `named_child(i)`       |
//! | `node.namedChildCount`             | `node.named_child_count()`              |
//! | `node.lastNamedChild`              | `node.last_named_child()`               |
//! | `node.nextSibling`                 | `node.next_sibling()`                   |
//! | `node.childForFieldName(f)`        | `node.child_for_field_name(f)`          |
//! | `node.childrenForFieldName(f)`     | `node.children_for_field_name(f)`       |
//! | `node.descendantsOfType(t)`        | `node.descendants_of_type(&[t])`        |
//! | `node.descendantForPosition(a, b)` | `node.descendant_for_position(a, b)`    |
//! | `node.isNamed`, `isError`, `isMissing`, `hasError` | `is_named()`, `is_error()`, `is_missing()`, `has_error()` |
//! | `a.equals(b)`, `a.id === b.id`     | `a == b`                                |
//! | `node.tree`                        | `node.tree()`                           |
//! | `tree.rootNode`                    | `tree.root_node()`                      |
//! | `new WeakMap<Tree, X>()`           | `tree.cache().get_or_init::<X>(..)`     |
//! | `new Query(language, text)`        | `Query::new(grammar, text)`             |
//!
//! `Node` is `Copy`: pass it by value. A node borrows its tree, so it cannot be stored in a cache that
//! outlives the tree; store `node.id()` or a span.

use std::cell::OnceCell;
use std::fmt;
use std::hash::{Hash, Hasher};

use tree_sitter::StreamingIterator;
use xpl_core::Error;

use crate::languages::types::PackCache;
use crate::wasm::{load_language, GrammarId};

/// A position in the source: 0-based row, and 0-based column in UTF-16 code units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub const fn new(row: usize, column: usize) -> Point {
        Point { row, column }
    }
}

/// The UTF-16 code units web-tree-sitter 0.27.0 hands the parser at a time: its input buffer of 10 KiB, less
/// the two bytes of a terminator.
const INPUT_CHUNK_UNITS: usize = (10 * 1024 - 2) / 2;

/// A parsed file: the native tree and the text it was parsed from.
pub struct SyntaxTree<'s> {
    tree: tree_sitter::Tree,
    source: &'s str,
    /// Byte offset in `source` of each UTF-16 code unit, plus one entry for the end. `None` when the source
    /// is ASCII: then a unit is a byte.
    unit_bytes: Option<Vec<u32>>,
    max_depth: OnceCell<usize>,
    cache: PackCache,
}

impl<'s> SyntaxTree<'s> {
    /// Parse `source` with a parser from `create_parser`. `None` when the parser has no grammar set.
    pub fn parse(parser: &mut tree_sitter::Parser, source: &'s str) -> Option<SyntaxTree<'s>> {
        let units: Vec<u16> = source.encode_utf16().collect();
        // web-tree-sitter gives the parser the text in pieces of `INPUT_CHUNK_UNITS`, each starting where the
        // lexer asks. The lexer reads a surrogate pair that the end of a piece cuts in two as two lone
        // surrogates, which is a syntax error in most grammars. Give the same pieces, for the same tree.
        let mut read = |offset: usize, _: tree_sitter::Point| {
            let start = offset.min(units.len());
            &units[start..(start + INPUT_CHUNK_UNITS).min(units.len())]
        };
        let tree = parser.parse_utf16_le_with_options(&mut read, None, None)?;
        let unit_bytes = if source.is_ascii() {
            None
        } else {
            let mut table = Vec::with_capacity(units.len() + 1);
            for (byte, ch) in source.char_indices() {
                // Both halves of a surrogate pair point at the start of the character: a slice can then
                // never cut one in two.
                for _ in 0..ch.len_utf16() {
                    table.push(byte as u32);
                }
            }
            table.push(source.len() as u32);
            Some(table)
        };
        Some(SyntaxTree {
            tree,
            source,
            unit_bytes,
            max_depth: OnceCell::new(),
            cache: PackCache::default(),
        })
    }

    pub fn root_node(&self) -> Node<'_> {
        Node {
            raw: self.tree.root_node(),
            tree: self,
        }
    }

    /// The text the tree was parsed from.
    pub fn source(&self) -> &'s str {
        self.source
    }

    /// Facts a pack derives once per tree. Stands in for TypeScript's `WeakMap<Tree, X>`.
    pub fn cache(&self) -> &PackCache {
        &self.cache
    }

    /// How deep the tree nests: 1 for a root without children. A walk that recurses once per level needs this
    /// much stack; `parse_file` refuses a tree that is deeper than `MAX_TREE_DEPTH` (PORTING.md, Decisions 14).
    pub fn max_depth(&self) -> usize {
        *self.max_depth.get_or_init(|| {
            let mut cursor = self.tree.walk();
            let mut depth = 1;
            let mut max = 1;
            loop {
                if cursor.goto_first_child() {
                    depth += 1;
                    max = max.max(depth);
                    continue;
                }
                loop {
                    if cursor.goto_next_sibling() {
                        break;
                    }
                    if !cursor.goto_parent() {
                        return max;
                    }
                    depth -= 1;
                }
            }
        })
    }

    /// `source.slice(start, end)` for UTF-16 offsets. Offsets outside the text give what is there.
    fn slice(&self, start: usize, end: usize) -> &'s str {
        let byte = |unit: usize| match &self.unit_bytes {
            None => unit.min(self.source.len()),
            Some(table) => table[unit.min(table.len() - 1)] as usize,
        };
        let (from, to) = (byte(start), byte(end));
        self.source.get(from..to).unwrap_or("")
    }
}

impl fmt::Debug for SyntaxTree<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SyntaxTree({:?})", self.root_node())
    }
}

/// One node of a [`SyntaxTree`]. See the table in the module header.
#[derive(Clone, Copy)]
pub struct Node<'t> {
    raw: tree_sitter::Node<'t>,
    tree: &'t SyntaxTree<'t>,
}

impl<'t> Node<'t> {
    fn wrap(self, raw: tree_sitter::Node<'t>) -> Node<'t> {
        Node {
            raw,
            tree: self.tree,
        }
    }

    /// A number that is the same for two handles of one node and differs between nodes of one tree.
    pub fn id(self) -> usize {
        self.raw.id()
    }

    /// The node type: `node.type`. `"ERROR"` for an error node.
    pub fn kind(self) -> &'t str {
        self.raw.kind()
    }

    /// `node.type === kind`.
    pub fn is(self, kind: &str) -> bool {
        self.raw.kind() == kind
    }

    /// The source text of the node.
    pub fn text(self) -> &'t str {
        self.tree.slice(self.start_index(), self.end_index())
    }

    /// Offset of the first UTF-16 code unit of the node in the source.
    pub fn start_index(self) -> usize {
        self.raw.start_byte() / 2
    }

    /// Offset just after the last UTF-16 code unit of the node.
    pub fn end_index(self) -> usize {
        self.raw.end_byte() / 2
    }

    pub fn start_position(self) -> Point {
        let point = self.raw.start_position();
        Point::new(point.row, point.column / 2)
    }

    pub fn end_position(self) -> Point {
        let point = self.raw.end_position();
        Point::new(point.row, point.column / 2)
    }

    /// The tree walks down from the root to find a parent, as web-tree-sitter does: cost grows with depth.
    pub fn parent(self) -> Option<Node<'t>> {
        self.raw.parent().map(|raw| self.wrap(raw))
    }

    pub fn children(self) -> Vec<Node<'t>> {
        let mut cursor = self.raw.walk();
        self.raw
            .children(&mut cursor)
            .map(|raw| self.wrap(raw))
            .collect()
    }

    pub fn named_children(self) -> Vec<Node<'t>> {
        let mut cursor = self.raw.walk();
        self.raw
            .named_children(&mut cursor)
            .map(|raw| self.wrap(raw))
            .collect()
    }

    pub fn child(self, index: usize) -> Option<Node<'t>> {
        self.raw
            .child(u32::try_from(index).ok()?)
            .map(|raw| self.wrap(raw))
    }

    pub fn named_child(self, index: usize) -> Option<Node<'t>> {
        self.raw
            .named_child(u32::try_from(index).ok()?)
            .map(|raw| self.wrap(raw))
    }

    pub fn child_count(self) -> usize {
        self.raw.child_count() as usize
    }

    pub fn named_child_count(self) -> usize {
        self.raw.named_child_count()
    }

    pub fn last_named_child(self) -> Option<Node<'t>> {
        self.named_child(self.named_child_count().checked_sub(1)?)
    }

    pub fn next_sibling(self) -> Option<Node<'t>> {
        self.raw.next_sibling().map(|raw| self.wrap(raw))
    }

    /// The first child the grammar gives the field `name`; `None` when there is none or the grammar has no
    /// such field.
    pub fn child_for_field_name(self, name: &str) -> Option<Node<'t>> {
        self.raw.child_by_field_name(name).map(|raw| self.wrap(raw))
    }

    /// Every child with the field `name`, in source order.
    pub fn children_for_field_name(self, name: &str) -> Vec<Node<'t>> {
        let mut found = Vec::new();
        let Some(field) = self.raw.language().field_id_for_name(name) else {
            return found;
        };
        let mut cursor = self.raw.walk();
        if !cursor.goto_first_child() {
            return found;
        }
        loop {
            if cursor.field_id() == Some(field) {
                found.push(self.wrap(cursor.node()));
            }
            if !cursor.goto_next_sibling() {
                return found;
            }
        }
    }

    /// This node and every node below it whose type is one of `kinds`, in source order (a parent before
    /// its children).
    ///
    /// Two things web-tree-sitter does, kept here:
    ///
    /// - a node that ends at the very start of the file (row 0, column 0) is left out with everything below
    ///   it: the root of an empty file is never returned;
    /// - when `"ERROR"` is one of `kinds`, only error nodes are returned and the other kinds are ignored
    ///   (its C code stops comparing at the first symbol number above the node's, and `ERROR` has the
    ///   highest number and is put first).
    pub fn descendants_of_type(self, kinds: &[&str]) -> Vec<Node<'t>> {
        let only_errors = kinds.contains(&"ERROR");
        let wanted = |node: tree_sitter::Node<'_>| {
            if only_errors {
                node.is_error()
            } else {
                kinds.contains(&node.kind())
            }
        };
        let mut found = Vec::new();
        let mut cursor = self.raw.walk();
        let mut visited_children = false;
        loop {
            if !visited_children {
                let descendant = cursor.node();
                let end = descendant.end_position();
                let skip = end.row == 0 && end.column == 0;
                if !skip && wanted(descendant) {
                    found.push(self.wrap(descendant));
                }
                if !skip && cursor.goto_first_child() {
                    continue;
                }
            }
            if cursor.goto_next_sibling() {
                visited_children = false;
            } else if cursor.goto_parent() {
                visited_children = true;
            } else {
                return found;
            }
        }
    }

    /// The smallest node below this one (or this one) that spans `start` to `end`.
    pub fn descendant_for_position(self, start: Point, end: Point) -> Option<Node<'t>> {
        let native = |point: Point| tree_sitter::Point::new(point.row, point.column * 2);
        self.raw
            .descendant_for_point_range(native(start), native(end))
            .map(|raw| self.wrap(raw))
    }

    pub fn is_named(self) -> bool {
        self.raw.is_named()
    }

    pub fn is_error(self) -> bool {
        self.raw.is_error()
    }

    pub fn is_missing(self) -> bool {
        self.raw.is_missing()
    }

    /// True when this node or a node below it is an error or is missing.
    pub fn has_error(self) -> bool {
        self.raw.has_error()
    }

    pub fn tree(self) -> &'t SyntaxTree<'t> {
        self.tree
    }
}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl Eq for Node<'_> {}

impl Hash for Node<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.raw.id().hash(state);
    }
}

impl fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (start, end) = (self.start_position(), self.end_position());
        write!(
            f,
            "{{{} ({}, {}) - ({}, {})}}",
            self.kind(),
            start.row,
            start.column,
            end.row,
            end.column
        )
    }
}

/// A tree-sitter query (the `.scm` text of a tags provider), compiled for one grammar.
pub struct Query {
    inner: tree_sitter::Query,
}

/// One capture of a match: `@name` in the query text gives `name == "name"`.
#[derive(Clone, Copy, Debug)]
pub struct QueryCapture<'a> {
    pub name: &'a str,
    pub node: Node<'a>,
}

/// One match of one pattern of the query.
#[derive(Clone, Debug)]
pub struct QueryMatch<'a> {
    /// Position of the pattern in the query text.
    pub pattern_index: usize,
    pub captures: Vec<QueryCapture<'a>>,
}

impl Query {
    pub fn new(grammar: GrammarId, text: &str) -> Result<Query, Error> {
        tree_sitter::Query::new(&load_language(grammar), text)
            .map(|inner| Query { inner })
            .map_err(|error| Error::new(error.to_string()))
    }

    /// Every match below `node`, in the order web-tree-sitter's `query.matches(node)` returns them.
    pub fn matches<'a>(&'a self, node: Node<'a>) -> Vec<QueryMatch<'a>> {
        let names = self.inner.capture_names();
        let tree = node.tree;
        // A text predicate (`#eq?`, `#match?`) reads the text of a node as UTF-8.
        let text = move |raw: tree_sitter::Node<'_>| {
            std::iter::once(
                tree.slice(raw.start_byte() / 2, raw.end_byte() / 2)
                    .as_bytes(),
            )
        };
        let mut cursor = tree_sitter::QueryCursor::new();
        let mut matches = cursor.matches(&self.inner, node.raw, text);
        let mut found = Vec::new();
        while let Some(m) = matches.next() {
            found.push(QueryMatch {
                pattern_index: m.pattern_index,
                captures: m
                    .captures()
                    .iter()
                    .map(|capture| QueryCapture {
                        name: names[capture.index as usize],
                        node: node.wrap(capture.node),
                    })
                    .collect(),
            });
        }
        found
    }
}
