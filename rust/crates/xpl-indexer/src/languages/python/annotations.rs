//! Port of `packages/indexer/src/languages/python/annotations.ts`.
//!
//! Type annotations: which names an annotation mentions (`type-ref` sites) and which single type it declares
//! (`TypeFact.type_name`).
//!
//! tree-sitter-python is inconsistent about the shape of an annotation: it is wrapped in a `type` node, and
//! inside it `list[Job]` is a `generic_type` while `mod.Box[int]` is a `subscript`; `A | None` is a
//! `union_type` or a `binary_operator` depending on its operands. Everything here goes through `unwrap_type`
//! and `app_of` so both shapes behave the same.

use crate::ast::node_span;
use crate::languages::types::SiteKind;
use crate::syntax::Node;

use super::ast::{
    dotted_name, last_segment, named, plain_string, PlainString, SiteShape, DOTTED_NAME,
};

/// `type` wrapper nodes stripped (they nest: `generic_type > type_parameter > type > ...`).
pub fn unwrap_type<'t>(node: Option<Node<'t>>) -> Option<Node<'t>> {
    let mut n = node;
    let mut i = 0;
    while let Some(wrapper) = n.filter(|n| n.is("type") && i < 8) {
        n = named(wrapper).first().copied();
        i += 1;
    }
    n
}

/// `Head[args]`: what `app_of` gives.
struct App<'t> {
    head: Node<'t>,
    args: Vec<Node<'t>>,
}

/// `Head[args]` in either grammar shape. `args` are raw nodes (`type` wrappers for generic_type).
fn app_of<'t>(n: Node<'t>) -> Option<App<'t>> {
    if n.is("generic_type") {
        let children = n.named_children();
        let head = children.iter().find(|c| c.is("identifier")).copied()?;
        let params = children.iter().find(|c| c.is("type_parameter")).copied();
        return Some(App {
            head,
            args: params.map(named).unwrap_or_default(),
        });
    }
    if n.is("subscript") {
        let head = n.child_for_field_name("value")?;
        let mut args = n.children_for_field_name("subscript");
        args.retain(|c| !c.is("comment"));
        return Some(App { head, args });
    }
    None
}

/// A string annotation that is just a (dotted) name: `"Job"`, `"mod.Job"`. Longer expressions are ignored.
fn forward_ref<'t>(n: Node<'t>) -> Option<PlainString<'t>> {
    plain_string(Some(n)).filter(|s| DOTTED_NAME.is_match(s.text))
}

fn is_none(n: Option<Node<'_>>) -> bool {
    n.is_none_or(|n| n.is("none"))
}

/// The operands of a `|` union in either grammar shape, flattened; `None` when `n` is not a union.
fn union_members<'t>(n: Node<'t>, depth: usize) -> Option<Vec<Node<'t>>> {
    if depth > 12 {
        return None;
    }
    if n.is("union_type") {
        let mut out = Vec::new();
        for child in named(n) {
            let Some(inner) = unwrap_type(Some(child)) else {
                continue;
            };
            out.extend(union_members(inner, depth + 1).unwrap_or_else(|| vec![inner]));
        }
        return Some(out);
    }
    if n.is("binary_operator")
        && n.child_for_field_name("operator")
            .is_some_and(|op| op.text() == "|")
    {
        let mut out = Vec::new();
        for side in [
            n.child_for_field_name("left"),
            n.child_for_field_name("right"),
        ] {
            let Some(inner) = unwrap_type(side) else {
                continue;
            };
            out.extend(union_members(inner, depth + 1).unwrap_or_else(|| vec![inner]));
        }
        return Some(out);
    }
    None
}

// ─── The declared type ────────────────────────────────────────────────────────────────────────────

/// Bare special forms that say nothing about the type (`x: Final = 3` has the type of `3`).
fn is_no_info(name: &str) -> bool {
    matches!(
        name,
        "Any"
            | "Final"
            | "ClassVar"
            | "InitVar"
            | "TypeAlias"
            | "Required"
            | "NotRequired"
            | "ReadOnly"
            | "Unpack"
    )
}

/// Wrappers whose first argument is the type.
fn is_transparent(name: &str) -> bool {
    matches!(
        name,
        "Annotated" | "ClassVar" | "Final" | "InitVar" | "Required" | "NotRequired" | "ReadOnly"
    )
}

/// Return annotations that wrap the interesting type in their first argument.
fn is_return_first(name: &str) -> bool {
    matches!(
        name,
        "Awaitable"
            | "Iterator"
            | "AsyncIterator"
            | "Iterable"
            | "AsyncIterable"
            | "Generator"
            | "AsyncGenerator"
    )
}

fn simple_name(name: &str) -> Option<String> {
    let last = last_segment(name);
    if is_no_info(last) {
        return None;
    }
    Some(if last == "Self" { "this" } else { name }.to_string())
}

/// `type_name_of`'s `mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeMode {
    Value,
    Return,
}

/// The base name of the type an annotation declares: generics stripped, `Optional[T]` / `T | None` /
/// `Union[T, None]` reduced to `T`, `Annotated[T, ...]` / `ClassVar[T]` / `Final[T]` unwrapped, `Self` -> "this",
/// dotted names kept (`mod.Job`), forward references (`"Job"`) resolved. With `TypeMode::Return` also
/// `Awaitable[T]`, `Coroutine[Any, Any, T]`, `Iterator[T]`, `AsyncIterator[T]`, ... -> `T`. `None` when
/// the annotation names no single type (`A | B`, `Any`, `None`, a callable type).
pub fn type_name_of(node: Option<Node<'_>>, mode: TypeMode, depth: usize) -> Option<String> {
    let n = unwrap_type(node)?;
    if depth > 8 {
        return None;
    }
    match n.kind() {
        "identifier" | "attribute" => simple_name(&dotted_name(Some(n), 0)?),
        "string" => simple_name(forward_ref(n)?.text),
        "generic_type" | "subscript" => {
            let app = app_of(n)?;
            let head = dotted_name(Some(app.head), 0)?;
            let base = last_segment(&head);
            if base == "Optional" {
                return type_name_of(app.args.first().copied(), mode, depth + 1);
            }
            if base == "Union" {
                let members: Vec<Option<Node<'_>>> =
                    app.args.iter().map(|arg| unwrap_type(Some(*arg))).collect();
                return single(&members, mode, depth);
            }
            if is_transparent(base) {
                return type_name_of(app.args.first().copied(), mode, depth + 1);
            }
            if mode == TypeMode::Return {
                if is_return_first(base) {
                    return type_name_of(app.args.first().copied(), mode, depth + 1);
                }
                if base == "Coroutine" {
                    return type_name_of(app.args.last().copied(), mode, depth + 1);
                }
            }
            simple_name(&head)
        }
        "union_type" | "binary_operator" => {
            let members: Vec<Option<Node<'_>>> =
                union_members(n, 0)?.into_iter().map(Some).collect();
            single(&members, mode, depth)
        }
        _ => None,
    }
}

/// The type name of the only non-`None` member, if there is exactly one.
fn single(members: &[Option<Node<'_>>], mode: TypeMode, depth: usize) -> Option<String> {
    let mut rest = members.iter().filter(|m| !is_none(**m));
    match (rest.next(), rest.next()) {
        (Some(only), None) => type_name_of(*only, mode, depth + 1),
        _ => None,
    }
}

// ─── The names an annotation mentions ─────────────────────────────────────────────────────────────

fn name_shape<'t>(n: Node<'t>, lines: &[&str]) -> Option<SiteShape<'t>> {
    if n.is("identifier") {
        return Some(SiteShape {
            kind: SiteKind::TypeRef,
            name: n.text().to_string(),
            name_node: n,
            qualifier_node: None,
            qualifier_text: None,
            site: node_span(n, lines),
        });
    }
    if n.is("attribute") {
        let dotted = dotted_name(Some(n), 0)?;
        let attr = n.child_for_field_name("attribute")?;
        let mut parts: Vec<String> = dotted.split('.').map(str::to_string).collect();
        parts.pop();
        return Some(SiteShape {
            kind: SiteKind::TypeRef,
            name: attr.text().to_string(),
            name_node: attr,
            qualifier_node: None,
            qualifier_text: Some(parts),
            site: node_span(n, lines),
        });
    }
    None
}

/// The `type-ref` sites inside an annotation (or any type expression, e.g. the arguments of a generic base
/// class): every name in a type position. `Literal[...]` arguments and the metadata of `Annotated[T, ...]`
/// are values, not types, and are skipped; string annotations count when they are a plain (dotted) name.
pub fn collect_type_refs<'t>(
    node: Option<Node<'t>>,
    lines: &[&str],
    out: &mut Vec<SiteShape<'t>>,
    depth: usize,
) {
    let Some(n) = unwrap_type(node) else {
        return;
    };
    if depth > 12 {
        return;
    }
    match n.kind() {
        "identifier" | "attribute" => {
            if let Some(shape) = name_shape(n, lines) {
                out.push(shape);
            }
        }
        "string" => {
            let Some(reference) = forward_ref(n) else {
                return;
            };
            let mut parts: Vec<String> = reference.text.split('.').map(str::to_string).collect();
            let name = parts.pop().unwrap_or_default();
            out.push(SiteShape {
                kind: SiteKind::TypeRef,
                name,
                name_node: reference.content,
                qualifier_node: None,
                qualifier_text: Some(parts),
                site: node_span(reference.content, lines),
            });
        }
        "generic_type" | "subscript" => {
            let Some(app) = app_of(n) else {
                return;
            };
            if let Some(head) = name_shape(app.head, lines) {
                out.push(head);
            }
            let dotted = dotted_name(Some(app.head), 0).unwrap_or_default();
            let base = last_segment(&dotted);
            if base == "Literal" {
                return;
            }
            let args = if base == "Annotated" {
                &app.args[..app.args.len().min(1)]
            } else {
                &app.args[..]
            };
            for arg in args {
                collect_type_refs(Some(*arg), lines, out, depth + 1);
            }
        }
        "union_type" | "list" | "tuple" => {
            for child in named(n) {
                collect_type_refs(Some(child), lines, out, depth + 1);
            }
        }
        "binary_operator"
            if n.child_for_field_name("operator")
                .is_some_and(|op| op.text() == "|") =>
        {
            collect_type_refs(n.child_for_field_name("left"), lines, out, depth + 1);
            collect_type_refs(n.child_for_field_name("right"), lines, out, depth + 1);
        }
        _ => {}
    }
}

/// Is `type` the annotation of a parameter, return value, variable or type alias (the root of an annotation)?
pub fn is_annotation_root(r#type: Node<'_>) -> bool {
    let Some(parent) = r#type.parent() else {
        return false;
    };
    match parent.kind() {
        "typed_parameter" | "typed_default_parameter" | "assignment" => {
            parent.child_for_field_name("type") == Some(r#type)
        }
        "function_definition" => parent.child_for_field_name("return_type") == Some(r#type),
        "type_alias_statement" => parent.child_for_field_name("right") == Some(r#type),
        _ => false,
    }
}

/// The annotation `node` is part of, if any (nearest enclosing annotation root).
pub fn annotation_root_of<'t>(node: Node<'t>) -> Option<Node<'t>> {
    let mut next = Some(node);
    while let Some(n) = next {
        if n.is("type") && is_annotation_root(n) {
            return Some(n);
        }
        if n.is("block") || n.is("module") {
            return None;
        }
        next = n.parent();
    }
    None
}
