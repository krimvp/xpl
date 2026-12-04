//! Port of `packages/indexer/src/languages/go/classify.ts`.
//!
//! `classify_site` for Go: which kind of reference site the identifier at a position is, with the same
//! rules and the same site span `extract` uses (both go through ./shapes.rs).
//!
//! One deliberate difference: `extract` cannot express every receiver (`arr[0].Run()`, `handlers[k].Run()`)
//! and drops those sites, and it drops bare calls / assignments / reads of names that are local variables. A SCIP
//! occurrence has been resolved precisely already, so `classify_site` classifies those by syntax alone.

use crate::ast::node_span;
use crate::languages::types::{ClassifiedSite, FileContext, SiteKind};
use crate::syntax::{Node, Point};

use super::shapes::{read_shape, shape_of_leaf};

/// Leaves that can sit inside an import spec: the alias, `_`, `.` and the quoted path.
const IMPORT_LEAVES: [&str; 12] = [
    "import_spec",
    "package_identifier",
    "blank_identifier",
    "dot",
    ".", // the token inside `dot`
    "interpreted_string_literal",
    "interpreted_string_literal_content",
    "raw_string_literal",
    "raw_string_literal_content",
    "escape_sequence",
    "\"",
    "`",
];

/// The import spec a leaf belongs to (`import str "strings"`, `. "os"`, `_ "embed"`), if any.
fn import_spec_of(leaf: Node<'_>) -> Option<Node<'_>> {
    if !IMPORT_LEAVES.contains(&leaf.kind()) {
        return None;
    }
    let mut node = Some(leaf);
    for _ in 0..4 {
        let current = node?;
        if current.is("import_spec") {
            return Some(current);
        }
        if current.is("import_declaration") || current.is("source_file") {
            return None;
        }
        node = current.parent();
    }
    None
}

/// A 1-based line or column as the 0-based number web-tree-sitter hands to the parser: a 32-bit value, so
/// that `0` (one before the first) wraps as it does there and finds nothing.
fn zero_based(value: i64) -> usize {
    value as u32 as usize
}

pub fn classify_go_site(ctx: &FileContext<'_>, line: i64, col: i64) -> Option<ClassifiedSite> {
    let leaf = ctx.tree.root_node().descendant_for_position(
        Point::new(zero_based(line - 1), zero_based(col - 1)),
        Point::new(zero_based(line - 1), zero_based(col)),
    )?;
    if let Some(spec) = import_spec_of(leaf) {
        return Some(ClassifiedSite {
            kind: SiteKind::Import,
            site: node_span(spec, ctx.lines),
            bare: false,
        });
    }
    let shape = shape_of_leaf(leaf, ctx.lines, None).or_else(|| read_shape(leaf, ctx.lines))?;
    Some(ClassifiedSite {
        kind: shape.kind,
        site: shape.site,
        bare: shape.kind == SiteKind::Read && shape.operand.is_none(),
    })
}
