//! Port of `packages/indexer/src/languages/python/classify.ts`.
//!
//! `classify_site` for Python: what kind of reference site does the identifier at a position belong to?
//! It runs the same shape functions as `extract` (./shapes.rs) on the ancestors of the identifier and keeps
//! the shape whose `name_node` is that identifier, so kind and span always agree with the extracted sites.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast::node_span;
use crate::languages::types::{ClassifiedSite, FileContext, SiteKind};
use crate::syntax::{Node, Point, SyntaxTree};

use super::annotations::{collect_type_refs, is_annotation_root};
use super::ast::{under_type_checking, SiteShape};
use super::shapes::{
    call_shape, decorator_shape, global_names_of, heritage_shapes, import_call_shape,
    import_site_node_of, read_shape, write_shapes,
};

/// Ancestors examined above an identifier (a type name can sit a few generics deep).
const MAX_CLIMB: usize = 32;

/// `global` declarations per function, cached per tree (SCIP asks about thousands of positions per file).
#[derive(Default)]
struct GlobalsByTree(RefCell<HashMap<usize, Rc<HashSet<String>>>>);

fn globals_cache(tree: &SyntaxTree<'_>) -> impl Fn(Node<'_>) -> Rc<HashSet<String>> {
    let per_function = tree.cache().get_or_init(GlobalsByTree::default);
    move |function: Node<'_>| {
        if let Some(names) = per_function.0.borrow().get(&function.id()) {
            return names.clone();
        }
        let names = Rc::new(global_names_of(function));
        per_function
            .0
            .borrow_mut()
            .insert(function.id(), names.clone());
        names
    }
}

pub fn classify_python_site(ctx: &FileContext<'_>, line: i64, col: i64) -> Option<ClassifiedSite> {
    // A position before the first line or column names no node. (TypeScript hands the negative number to
    // tree-sitter, which finds no identifier there either.)
    let row = usize::try_from(line - 1).ok()?;
    let column = usize::try_from(col - 1).ok()?;
    let node = ctx
        .tree
        .root_node()
        .descendant_for_position(Point::new(row, column), Point::new(row, column + 1))?;
    // `string_content`: the name inside a forward reference (`x: "Job"`).
    if !node.is("identifier") && !node.is("string_content") {
        return None;
    }
    let lines = ctx.lines;

    if node.is("identifier") {
        if let Some(imported) = import_site_node_of(node) {
            // Imports under `if TYPE_CHECKING:` are for the type checker, like `import type` (see `on_import`).
            return Some(ClassifiedSite {
                kind: if under_type_checking(imported) {
                    SiteKind::TypeRef
                } else {
                    SiteKind::Import
                },
                site: node_span(imported, lines),
                bare: false,
            });
        }
    }

    let mut next = Some(node);
    let mut depth = 0;
    while let Some(n) = next.filter(|_| depth < MAX_CLIMB) {
        if n.is("block") || n.is("module") {
            break; // statements are not part of an expression
        }
        let mut shapes: Vec<SiteShape<'_>> = Vec::new();
        match n.kind() {
            "call" => {
                shapes.extend(call_shape(n, lines).or_else(|| import_call_shape(n, lines)));
            }
            "decorator" => shapes.extend(decorator_shape(n, lines)),
            "assignment" | "augmented_assignment" => {
                shapes = write_shapes(n, lines, &globals_cache(ctx.tree));
            }
            "type" => {
                if is_annotation_root(n) {
                    collect_type_refs(Some(n), lines, &mut shapes, 0);
                }
            }
            "argument_list" => {
                if let Some(class) = n.parent().filter(|parent| {
                    parent.is("class_definition")
                        && parent.child_for_field_name("superclasses") == Some(n)
                }) {
                    shapes = heritage_shapes(class, lines);
                }
            }
            _ => {}
        }
        if let Some(hit) = shapes
            .iter()
            .find(|s| s.name_node == node && !s.name.is_empty())
        {
            return Some(ClassifiedSite {
                kind: hit.kind,
                site: hit.site,
                bare: false,
            });
        }
        depth += 1;
        next = n.parent();
    }
    // Reads: whether the name is local, or a variable, is for the caller to know (SCIP has resolved it).
    let read = read_shape(node, lines)?;
    Some(ClassifiedSite {
        kind: SiteKind::Read,
        site: read.site,
        bare: read.qualifier_node.is_none(),
    })
}
