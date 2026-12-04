//! Port of `packages/indexer/src/languages/python/shapes.ts`.
//!
//! Site shapes: for every kind of reference site, one function that says what a node contributes
//! (`kind`, `name`, the identifier it sits on, the site span). `extract` runs them over all nodes of a kind;
//! `classify_site` runs them over the ancestors of an identifier and keeps the shape whose `name_node` is that
//! identifier. Sharing them is what keeps the two in agreement ("the returned `site` equals what `extract`
//! emits for that site").

use std::collections::HashSet;
use std::rc::Rc;

use xpl_core::util::is_js_whitespace;

use crate::ast::node_span;
use crate::languages::types::SiteKind;
use crate::syntax::Node;

use super::annotations::{annotation_root_of, collect_type_refs};
use super::ast::{
    call_span, named, plain_string, scope_node_of, write_span, SiteShape, DOTTED_NAME,
    SITE_MAX_LINES,
};

// ─── Calls ────────────────────────────────────────────────────────────────────────────────────────

/// `f(...)`, `a.b.f(...)`. `super(...)` is not a reference; `f()()` / `x[0]()` have no name.
pub fn call_shape<'t>(call: Node<'t>, lines: &[&str]) -> Option<SiteShape<'t>> {
    let function = call.child_for_field_name("function")?;
    if import_call_shape(call, lines).is_some() {
        return None;
    }
    if function.is("identifier") {
        if function.text() == "super" {
            return None;
        }
        return Some(SiteShape {
            kind: SiteKind::Call,
            name: function.text().to_string(),
            name_node: function,
            qualifier_node: None,
            qualifier_text: None,
            site: call_span(call, function, lines),
        });
    }
    if function.is("attribute") {
        let attr = function.child_for_field_name("attribute")?;
        let object = function.child_for_field_name("object")?;
        return Some(SiteShape {
            kind: SiteKind::Call,
            name: attr.text().to_string(),
            name_node: attr,
            qualifier_node: Some(object),
            qualifier_text: None,
            site: call_span(call, function, lines),
        });
    }
    None
}

/// `importlib.import_module("a.b")` / `__import__("a.b")` with a literal absolute module name.
pub fn import_call_shape<'t>(call: Node<'t>, lines: &[&str]) -> Option<SiteShape<'t>> {
    let function = call.child_for_field_name("function")?;
    let name_node = if function.is("identifier") && function.text() == "__import__" {
        function
    } else if function.is("attribute")
        && function
            .child_for_field_name("object")
            .is_some_and(|object| object.text() == "importlib")
        && function
            .child_for_field_name("attribute")
            .is_some_and(|attr| attr.text() == "import_module")
    {
        function.child_for_field_name("attribute")?
    } else {
        return None;
    };
    let args = call.child_for_field_name("arguments")?;
    let spec = plain_string(named(args).first().copied())?;
    if !DOTTED_NAME.is_match(spec.text) {
        return None;
    }
    Some(SiteShape {
        kind: SiteKind::Import,
        name: spec.text.to_string(),
        name_node,
        qualifier_node: None,
        qualifier_text: None,
        site: node_span(call, lines),
    })
}

/// A bare decorator (`@retry`, `@app.route`) applies the decorator function: a call. `@retry(3)` is a `call` node.
pub fn decorator_shape<'t>(decorator: Node<'t>, lines: &[&str]) -> Option<SiteShape<'t>> {
    let expr = named(decorator).first().copied()?;
    if expr.is("identifier") {
        return Some(SiteShape {
            kind: SiteKind::Call,
            name: expr.text().to_string(),
            name_node: expr,
            qualifier_node: None,
            qualifier_text: None,
            site: node_span(expr, lines),
        });
    }
    if expr.is("attribute") {
        let attr = expr.child_for_field_name("attribute")?;
        let object = expr.child_for_field_name("object")?;
        return Some(SiteShape {
            kind: SiteKind::Call,
            name: attr.text().to_string(),
            name_node: attr,
            qualifier_node: Some(object),
            qualifier_text: None,
            site: node_span(expr, lines),
        });
    }
    None
}

// ─── Heritage ─────────────────────────────────────────────────────────────────────────────────────

/// The bases of a class (`extends`, site = the base name) and the type arguments of generic bases
/// (`Base[Job]` -> `type-ref` Job). Keyword arguments (`metaclass=`) are not bases.
pub fn heritage_shapes<'t>(class_def: Node<'t>, lines: &[&str]) -> Vec<SiteShape<'t>> {
    let mut out = Vec::new();
    let Some(bases) = class_def.child_for_field_name("superclasses") else {
        return out;
    };
    for base in named(bases) {
        // `metaclass=Singleton`: the class's metaclass, a type reference (not a base)
        if base.is("keyword_argument") {
            let value = base.child_for_field_name("value");
            let is_metaclass = base
                .child_for_field_name("name")
                .is_some_and(|name| name.text() == "metaclass");
            let Some(value) = value.filter(|_| is_metaclass) else {
                continue;
            };
            if value.is("identifier") {
                out.push(SiteShape {
                    kind: SiteKind::TypeRef,
                    name: value.text().to_string(),
                    name_node: value,
                    qualifier_node: None,
                    qualifier_text: None,
                    site: node_span(value, lines),
                });
            } else if value.is("attribute") {
                let attr = value.child_for_field_name("attribute");
                let object = value.child_for_field_name("object");
                if let (Some(attr), Some(object)) = (attr, object) {
                    out.push(SiteShape {
                        kind: SiteKind::TypeRef,
                        name: attr.text().to_string(),
                        name_node: attr,
                        qualifier_node: Some(object),
                        qualifier_text: None,
                        site: node_span(value, lines),
                    });
                }
            }
            continue;
        }
        let mut head = base;
        let mut type_args: Vec<Node<'t>> = Vec::new();
        if base.is("subscript") {
            head = base.child_for_field_name("value").unwrap_or(base);
            type_args = base.children_for_field_name("subscript");
        }
        if head.is("identifier") {
            out.push(SiteShape {
                kind: SiteKind::Extends,
                name: head.text().to_string(),
                name_node: head,
                qualifier_node: None,
                qualifier_text: None,
                site: node_span(head, lines),
            });
        } else if head.is("attribute") {
            let attr = head.child_for_field_name("attribute");
            let object = head.child_for_field_name("object");
            let (Some(attr), Some(object)) = (attr, object) else {
                continue;
            };
            out.push(SiteShape {
                kind: SiteKind::Extends,
                name: attr.text().to_string(),
                name_node: attr,
                qualifier_node: Some(object),
                qualifier_text: None,
                site: node_span(head, lines),
            });
        } else {
            continue;
        }
        for arg in type_args {
            collect_type_refs(Some(arg), lines, &mut out, 0);
        }
    }
    out
}

// ─── Writes ───────────────────────────────────────────────────────────────────────────────────────

/// The names an assignment target binds or mutates, patterns flattened (`self.a, (b, *c) = ...`).
fn targets_of<'t>(left: Node<'t>, out: &mut Vec<Node<'t>>, depth: usize) {
    if depth > 6 {
        return;
    }
    match left.kind() {
        "identifier" | "attribute" => out.push(left),
        "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "parenthesized_expression" => {
            for child in named(left) {
                targets_of(child, out, depth + 1);
            }
        }
        _ => {} // subscripts (`self.d[k] = v`) and the like
    }
}

/// The names a function declares `global` (not counting nested functions).
pub fn global_names_of(function: Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for stmt in function.descendants_of_type(&["global_statement"]) {
        if scope_node_of(stmt) != Some(function) {
            continue;
        }
        for id in stmt.named_children() {
            if id.is("identifier") {
                names.insert(id.text().to_string());
            }
        }
    }
    names
}

/// Is `target` (a plain name) an assignment to a module variable? Inside a function only with a `global`
/// declaration; at module level only augmented assignments (`x += 1`): a plain `x = 1` there is the
/// definition of the variable, which is a symbol of its own.
fn is_module_variable_write(
    assignment: Node<'_>,
    target: Node<'_>,
    globals_of: &dyn Fn(Node<'_>) -> Rc<HashSet<String>>,
) -> bool {
    let Some(scope) = scope_node_of(assignment) else {
        return false;
    };
    if scope.is("function_definition") {
        return globals_of(scope).contains(target.text());
    }
    scope.is("module") && assignment.is("augmented_assignment")
}

/// `write` sites of an `assignment` / `augmented_assignment`: attribute targets (`self.x = ...`,
/// `stats.count += 1`) and module variables (see `is_module_variable_write`).
pub fn write_shapes<'t>(
    assignment: Node<'t>,
    lines: &[&str],
    globals_of: &dyn Fn(Node<'_>) -> Rc<HashSet<String>>,
) -> Vec<SiteShape<'t>> {
    let Some(left) = assignment.child_for_field_name("left") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut targets = Vec::new();
    targets_of(left, &mut targets, 0);
    for target in targets {
        if target.is("attribute") {
            let attr = target.child_for_field_name("attribute");
            let object = target.child_for_field_name("object");
            let (Some(attr), Some(object)) = (attr, object) else {
                continue;
            };
            out.push(SiteShape {
                kind: SiteKind::Write,
                name: attr.text().to_string(),
                name_node: attr,
                qualifier_node: Some(object),
                qualifier_text: None,
                site: write_span(assignment, target, lines),
            });
        } else if is_module_variable_write(assignment, target, globals_of) {
            out.push(SiteShape {
                kind: SiteKind::Write,
                name: target.text().to_string(),
                name_node: target,
                qualifier_node: None,
                qualifier_text: None,
                site: write_span(assignment, target, lines),
            });
        }
    }
    out
}

// ─── Reads ────────────────────────────────────────────────────────────────────────────────────────

/// Nodes that hold several assignment targets (or one, in parentheses).
fn is_target_wrapper(kind: &str) -> bool {
    matches!(
        kind,
        "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "tuple"
            | "list"
            | "parenthesized_expression"
    )
}

/// Is `node` (a name or an attribute) something a statement binds or assigns to: an assignment target
/// (`x = ...`, `self.x += ...`, `a, b = ...`), a `for` / `with ... as` / `del` / walrus target?
fn is_target(node: Node<'_>) -> bool {
    let mut child = node;
    let mut next = node.parent();
    while let Some(n) = next {
        if !is_target_wrapper(n.kind()) {
            return match n.kind() {
                "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                    n.child_for_field_name("left") == Some(child)
                }
                "as_pattern_target" | "delete_statement" => true,
                "named_expression" => n.child_for_field_name("name") == Some(child),
                _ => false,
            };
        }
        child = n;
        next = n.parent();
    }
    false
}

/// The node itself, or the outermost parenthesised expression around it.
fn outermost<'t>(node: Node<'t>) -> Node<'t> {
    let mut top = node;
    while let Some(parent) = top.parent().filter(|p| p.is("parenthesized_expression")) {
        top = parent;
    }
    top
}

/// Is this expression what a call calls or what a bare decorator applies (a `call` site), not a value read?
fn is_callee(node: Node<'_>) -> bool {
    let top = outermost(node);
    let Some(holder) = top.parent() else {
        return false;
    };
    if holder.is("decorator") {
        return true;
    }
    holder.is("call") && holder.child_for_field_name("function") == Some(top)
}

/// Is this part of a base of a class (`class A(mod.Base, Generic[T])`)? Those are `extends` sites (and the
/// `type-ref`s of their type arguments); a keyword argument (`metaclass=M`) is not a base.
fn is_base_class(node: Node<'_>) -> bool {
    let mut child = node;
    let mut next = node.parent();
    while let Some(n) = next {
        if n.is("argument_list") {
            return n.parent().is_some_and(|class| {
                class.is("class_definition")
                    && class.child_for_field_name("superclasses") == Some(n)
            })
                // `metaclass=M` is a type reference (`heritage_shapes`); other keywords (`flag=LIMIT`) are reads
                && (!child.is("keyword_argument")
                    || child
                        .child_for_field_name("name")
                        .is_some_and(|name| name.text() == "metaclass"));
        }
        if n.is("block") || n.is("module") {
            return false;
        }
        child = n;
        next = n.parent();
    }
    false
}

/// Parents in which an identifier declares, imports or names something rather than refers to a value.
fn is_non_reference_parent(kind: &str) -> bool {
    matches!(
        kind,
        "parameters"
            | "lambda_parameters"
            | "typed_parameter"
            | "list_splat_pattern"
            | "dictionary_splat_pattern"
            | "function_definition"
            | "class_definition"
            | "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "aliased_import"
            | "dotted_name"
            | "relative_import"
            | "global_statement"
            | "nonlocal_statement"
            | "delete_statement"
            | "type_alias_statement"
            | "type_parameter"
            | "decorator"
            | "case_pattern"
            | "class_pattern"
            | "keyword_pattern"
            | "union_pattern"
            | "as_pattern_target"
    )
}

/// Does this bare name stand for a value? (The caller has excluded targets and callees.)
fn is_reference_position(id: Node<'_>, parent: Node<'_>) -> bool {
    let is = |field: &str| parent.child_for_field_name(field) == Some(id);
    if is_non_reference_parent(parent.kind()) {
        return false;
    }
    match parent.kind() {
        "attribute" => is("object"),
        "keyword_argument"
        | "named_expression"
        | "default_parameter"
        | "typed_default_parameter" => is("value"),
        _ => true,
    }
}

/// Where annotations and class bases are in a file, as the extractor has seen them: the questions "is this in an
/// annotation?" and "could this be in the bases of a class?" that every read asks are answered by position
/// instead of by walking up the tree (`parent` is a walk down from the root). Spans are `[start, end)` indexes,
/// disjoint and in source order.
pub trait ReadEnv {
    fn in_annotation(&self, index: usize) -> bool;
    /// A necessary condition of being in a base class list: `is_base_class` decides.
    fn in_bases(&self, index: usize) -> bool;
}

/// The span containing `index`, by binary search (`spans` sorted, disjoint).
pub fn span_holds(spans: &[(usize, usize)], index: usize) -> bool {
    let mut lo: isize = 0;
    let mut hi: isize = spans.len() as isize - 1;
    while lo <= hi {
        let mid = (lo + hi) >> 1;
        let (start, end) = spans[mid as usize];
        if index < start {
            hi = mid - 1;
        } else if index >= end {
            lo = mid + 1;
        } else {
            return true;
        }
    }
    false
}

/// The `read` of the bare name `leaf` (an identifier whose text is `name`), if it is one: in a value position
/// that is not a callee (a call), an assignment target (a write), a declaration, an import, a type annotation or
/// a class base. Purely syntactic: whether the name is local, or resolves to a variable, is decided elsewhere.
/// The cheap tests come first: every `parent` is a walk down from the root of the tree.
pub fn bare_read_shape<'t>(
    leaf: Node<'t>,
    name: &str,
    lines: &[&str],
    env: Option<&dyn ReadEnv>,
) -> Option<SiteShape<'t>> {
    let parent = leaf.parent()?;
    if parent.is("attribute") && parent.child_for_field_name("attribute") == Some(leaf) {
        return None; // the attribute of `a.b` is `member_read_shape`'s
    }
    if !is_reference_position(leaf, parent) || is_callee(leaf) || is_target(leaf) {
        return None;
    }
    if env.is_none_or(|env| env.in_bases(leaf.start_index())) && is_base_class(leaf) {
        return None;
    }
    if match env {
        Some(env) => env.in_annotation(leaf.start_index()),
        None => annotation_root_of(leaf).is_some(),
    } {
        return None;
    }
    Some(SiteShape {
        kind: SiteKind::Read,
        name: name.to_string(),
        name_node: leaf,
        qualifier_node: None,
        qualifier_text: None,
        site: node_span(leaf, lines),
    })
}

/// The `read` of the attribute of `attribute` (`a.b`: `b` of `a`), unless the access is a callee, a target, a
/// class base or part of an annotation.
pub fn member_read_shape<'t>(
    attribute: Node<'t>,
    leaf: Node<'t>,
    object: Node<'t>,
    lines: &[&str],
    env: Option<&dyn ReadEnv>,
) -> Option<SiteShape<'t>> {
    if is_callee(attribute) || is_target(attribute) {
        return None;
    }
    if env.is_none_or(|env| env.in_bases(attribute.start_index())) && is_base_class(attribute) {
        return None;
    }
    if match env {
        Some(env) => env.in_annotation(leaf.start_index()),
        None => annotation_root_of(leaf).is_some(),
    } {
        return None;
    }
    let whole = node_span(attribute, lines);
    let line_count = whole.end_line - whole.start_line + 1;
    Some(SiteShape {
        kind: SiteKind::Read,
        name: leaf.text().to_string(),
        name_node: leaf,
        qualifier_node: Some(object),
        qualifier_text: None,
        site: if line_count <= SITE_MAX_LINES {
            whole
        } else {
            node_span(leaf, lines)
        },
    })
}

/// The `read` an identifier makes, if any: a bare name (`bare_read_shape`) or the attribute of `a.b` (`member_read_shape`).
pub fn read_shape<'t>(leaf: Node<'t>, lines: &[&str]) -> Option<SiteShape<'t>> {
    if !leaf.is("identifier") {
        return None;
    }
    let parent = leaf.parent()?;
    if parent.is("attribute") && parent.child_for_field_name("attribute") == Some(leaf) {
        let object = parent.child_for_field_name("object")?;
        return member_read_shape(parent, leaf, object, lines, None);
    }
    bare_read_shape(leaf, leaf.text(), lines, None)
}

// ─── Imports ──────────────────────────────────────────────────────────────────────────────────────

/// `Omit<ImportBinding, "site">`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportEntryBinding {
    pub local_name: String,
    pub module: String,
    pub imported_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ImportEntry<'t> {
    /// The node whose span is the binding's site: the `aliased_import`, else the `dotted_name`.
    pub node: Node<'t>,
    pub binding: ImportEntryBinding,
}

#[derive(Clone, Debug, Default)]
pub struct ImportStatement<'t> {
    pub entries: Vec<ImportEntry<'t>>,
    /// `from x import *`: the module `x` of the `ExportFact` `{ name: "*", module }`.
    pub star: Option<String>,
}

/// `text.replace(/\s+/g, "")`.
fn compact(text: &str) -> String {
    text.chars().filter(|ch| !is_js_whitespace(*ch)).collect()
}

/// `/^\.+$/.test(module)`.
pub(super) fn only_dots(module: &str) -> bool {
    !module.is_empty() && module.bytes().all(|b| b == b'.')
}

/// The names an import statement brings into scope. `import a.b.c` binds "a.b.c" (the dotted name is how
/// the module is written in the code that uses it), `import a.b as x` binds `x` to the module `a.b`,
/// `from m import c as d` binds `d` to `c` of `m`. `from __future__` binds nothing.
///
/// `from . import x` / `from .. import x` (a module path of only dots) import a sibling module far more often
/// than a name defined in `__init__.py`, so they bind `x` to the module `.x` / `..x` (a namespace binding).
/// Looked up as a name of the package instead, the resolver cannot see submodules, and a package whose
/// `__init__` star-imports a module that does `from . import x` sends its lookup around in circles.
pub fn import_statement<'t>(stmt: Node<'t>) -> ImportStatement<'t> {
    let mut result = ImportStatement::default();
    if stmt.is("import_statement") {
        for item in stmt.children_for_field_name("name") {
            if item.is("dotted_name") {
                let name = compact(item.text());
                result.entries.push(ImportEntry {
                    node: item,
                    binding: ImportEntryBinding {
                        local_name: name.clone(),
                        module: name,
                        imported_name: None,
                    },
                });
            } else if item.is("aliased_import") {
                let name = item.child_for_field_name("name");
                let alias = item.child_for_field_name("alias");
                if let (Some(name), Some(alias)) = (name, alias) {
                    result.entries.push(ImportEntry {
                        node: item,
                        binding: ImportEntryBinding {
                            local_name: alias.text().to_string(),
                            module: compact(name.text()),
                            imported_name: None,
                        },
                    });
                }
            }
        }
    } else if stmt.is("import_from_statement") {
        let Some(module_node) = stmt.child_for_field_name("module_name") else {
            return result;
        };
        let module = compact(module_node.text());
        let of_package = only_dots(&module);
        let binding = |local_name: String, name: String| {
            if of_package {
                ImportEntryBinding {
                    local_name,
                    module: format!("{module}{name}"),
                    imported_name: None,
                }
            } else {
                ImportEntryBinding {
                    local_name,
                    module: module.clone(),
                    imported_name: Some(name),
                }
            }
        };
        for item in stmt.children_for_field_name("name") {
            if item.is("dotted_name") {
                let name = compact(item.text());
                result.entries.push(ImportEntry {
                    node: item,
                    binding: binding(name.clone(), name),
                });
            } else if item.is("aliased_import") {
                let name = item.child_for_field_name("name");
                let alias = item.child_for_field_name("alias");
                if let (Some(name), Some(alias)) = (name, alias) {
                    result.entries.push(ImportEntry {
                        node: item,
                        binding: binding(alias.text().to_string(), compact(name.text())),
                    });
                }
            }
        }
        if stmt
            .named_children()
            .iter()
            .any(|c| c.is("wildcard_import"))
        {
            result.star = Some(module);
        }
    }
    result
}

/// The binding site node (`ImportEntry.node`) of the imported name `id` is part of: the identifiers of
/// `import a.b`, `from m import c`, `from m import c as d` (name and alias); not those of the module path
/// `from a.b import ...`.
pub fn import_site_node_of<'t>(id: Node<'t>) -> Option<Node<'t>> {
    let mut item = id;
    for _ in 0..3 {
        let parent = item.parent()?;
        if parent.is("import_statement") || parent.is("import_from_statement") {
            return parent
                .children_for_field_name("name")
                .contains(&item)
                .then_some(item);
        }
        item = parent;
    }
    None
}
