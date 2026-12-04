//! Port of `packages/indexer/src/languages/python/ast.ts`.
//!
//! tree-sitter-python node helpers shared by the extractor and `classify_site`: pure functions over nodes, no
//! per-file state. Comments are "extras" in the grammar and can show up between any two children, so every
//! traversal of `named_children` goes through `named()`.

use std::sync::LazyLock;

use regex::Regex;

use crate::ast::{node_span, span_line_count};
use crate::languages::types::{SiteKind, Span};
use crate::syntax::Node;

/// A call/assignment spanning more lines than this is reported by its callee/target only.
pub const SITE_MAX_LINES: i64 = 10;

/// A syntactic reference site before its qualifier is spelled: what `extract` turns into a `SiteDraft` and
/// `classify_site` matches an identifier against. `name_node` is the identifier (or string content of a
/// forward reference) a SCIP occurrence would sit on.
#[derive(Clone, Debug)]
pub struct SiteShape<'t> {
    pub kind: SiteKind,
    /// The referenced name: last segment of the callee / type / module.
    pub name: String,
    pub name_node: Node<'t>,
    /// The receiver expression (`a.b` of `a.b.f()`): spelled with `chain_of`, which needs scope information.
    pub qualifier_node: Option<Node<'t>>,
    /// A receiver that is already known as text segments (dotted type names, forward references).
    pub qualifier_text: Option<Vec<String>>,
    pub site: Span,
}

/// `a.b.c` / `a` (no whitespace, no calls).
pub static DOTTED_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[\p{L}_][\p{L}\p{N}_]*(\.[\p{L}_][\p{L}\p{N}_]*)*$").expect("DOTTED_NAME")
});

/// Named children without comments.
pub fn named<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut children = node.named_children();
    children.retain(|c| !c.is("comment"));
    children
}

pub fn last_segment(path: &str) -> &str {
    match path.rfind('.') {
        None => path,
        Some(i) => &path[i + 1..],
    }
}

/// `a.b.c` text of an identifier / attribute chain; `None` for anything else (calls, subscripts, ...).
pub fn dotted_name(node: Option<Node<'_>>, depth: usize) -> Option<String> {
    let node = node?;
    if depth > 16 {
        return None;
    }
    if node.is("identifier") {
        return Some(node.text().to_string());
    }
    if node.is("attribute") {
        let object = dotted_name(node.child_for_field_name("object"), depth + 1);
        let attr = node.child_for_field_name("attribute");
        return match (object, attr) {
            (Some(object), Some(attr)) => Some(format!("{object}.{}", attr.text())),
            _ => None,
        };
    }
    None
}

// ─── Site spans (shared by extract and classify_site) ─────────────────────────────────────────────

/// Whole call expression, or only the callee when the call spans more than 10 lines.
pub fn call_span(call: Node<'_>, callee: Node<'_>, lines: &[&str]) -> Span {
    let whole = node_span(call, lines);
    if span_line_count(&whole) <= SITE_MAX_LINES {
        return whole;
    }
    let callee_span = node_span(callee, lines);
    if span_line_count(&callee_span) <= SITE_MAX_LINES {
        return callee_span;
    }
    let attr = if callee.is("attribute") {
        callee.child_for_field_name("attribute")
    } else {
        None
    };
    node_span(attr.unwrap_or(callee), lines)
}

/// Whole assignment, or only its target when the assignment spans more than 10 lines.
pub fn write_span(assignment: Node<'_>, target: Node<'_>, lines: &[&str]) -> Span {
    let whole = node_span(assignment, lines);
    if span_line_count(&whole) <= SITE_MAX_LINES {
        whole
    } else {
        node_span(target, lines)
    }
}

// ─── Strings ──────────────────────────────────────────────────────────────────────────────────────

/// What `plain_string` gives: the text of the literal and the node that holds it.
#[derive(Clone, Copy, Debug)]
pub struct PlainString<'t> {
    pub text: &'t str,
    pub content: Node<'t>,
}

/// The text and content node of a plain string literal (`"x"`, `'x'`, `r"x"`, triple-quoted): no f-string
/// interpolation, no bytes, a single content piece. `None` for anything else.
pub fn plain_string<'t>(node: Option<Node<'t>>) -> Option<PlainString<'t>> {
    let node = node?;
    if !node.is("string") {
        return None;
    }
    let start = node.child(0)?;
    if !start.is("string_start") || !is_plain_string_start(start.text()) {
        return None;
    }
    let mut content: Option<Node<'t>> = None;
    for child in node.named_children() {
        if child.is("string_content") {
            if content.is_some() {
                return None;
            }
            content = Some(child);
        } else if child.is("interpolation") {
            return None;
        }
    }
    content.map(|content| PlainString {
        text: content.text(),
        content,
    })
}

/// `/^[rRuU]?("""|'''|"|')$/`.
fn is_plain_string_start(text: &str) -> bool {
    let quotes = text.strip_prefix(['r', 'R', 'u', 'U']).unwrap_or(text);
    matches!(quotes, "\"\"\"" | "'''" | "\"" | "'")
}

// ─── Definitions and decorators ───────────────────────────────────────────────────────────────────

/// `@a.b(...)`-style decorator expressions of a `decorated_definition`.
fn decorator_expressions<'t>(decorated: Node<'t>) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    for child in decorated.named_children() {
        if !child.is("decorator") {
            continue;
        }
        if let Some(expr) = named(child).first() {
            out.push(*expr);
        }
    }
    out
}

/// Last segment of every decorator's name (`@a.b.c(1)` -> `c`), in source order.
pub fn decorator_names(def: Node<'_>) -> Vec<String> {
    let Some(decorated) = def.parent().filter(|p| p.is("decorated_definition")) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for mut expr in decorator_expressions(decorated) {
        if expr.is("call") {
            expr = expr.child_for_field_name("function").unwrap_or(expr);
        }
        if let Some(name) = dotted_name(Some(expr), 0) {
            names.push(last_segment(&name).to_string());
        }
    }
    names
}

pub fn is_static_method(def: Node<'_>) -> bool {
    decorator_names(def)
        .iter()
        .any(|n| n == "staticmethod" || n == "abstractstaticmethod")
}

pub fn is_overload(def: Node<'_>) -> bool {
    decorator_names(def).iter().any(|n| n == "overload")
}

/// `if __name__ == "__main__":` (either operand order).
pub fn is_main_guard(stmt: Node<'_>) -> bool {
    if !stmt.is("if_statement") {
        return false;
    }
    let Some(cond) = stmt
        .child_for_field_name("condition")
        .filter(|c| c.is("comparison_operator"))
    else {
        return false;
    };
    if !cond.children().iter().any(|c| c.is("==")) {
        return false;
    }
    let operands = named(cond);
    if operands.len() != 2 {
        return false;
    }
    let is_name = |n: Node<'_>| n.is("identifier") && n.text() == "__name__";
    let is_main = |n: Node<'_>| plain_string(Some(n)).is_some_and(|s| s.text == "__main__");
    (is_name(operands[0]) && is_main(operands[1])) || (is_main(operands[0]) && is_name(operands[1]))
}

/// `TYPE_CHECKING`, `typing.TYPE_CHECKING`, `t.TYPE_CHECKING`, parenthesised or not (not `not TYPE_CHECKING`).
fn is_type_checking_condition(condition: Option<Node<'_>>) -> bool {
    let mut n = condition;
    while let Some(inner) = n.filter(|n| n.is("parenthesized_expression")) {
        n = named(inner).first().copied();
    }
    let Some(n) = n else {
        return false;
    };
    if n.is("identifier") {
        return n.text() == "TYPE_CHECKING";
    }
    n.is("attribute")
        && n.child_for_field_name("attribute")
            .is_some_and(|attr| attr.text() == "TYPE_CHECKING")
}

/// Is `node` inside the body of an `if TYPE_CHECKING:` (or `elif`)? That constant is False at run time: what
/// the block imports is there for type checkers only. The `else` branch runs, so it does not count.
pub fn under_type_checking(node: Node<'_>) -> bool {
    let mut child = node;
    let mut next = node.parent();
    while let Some(n) = next {
        if (n.is("if_statement") || n.is("elif_clause"))
            && n.child_for_field_name("consequence") == Some(child)
            && is_type_checking_condition(n.child_for_field_name("condition"))
        {
            return true;
        }
        child = n;
        next = n.parent();
    }
    false
}

fn is_clause(kind: &str) -> bool {
    matches!(
        kind,
        "elif_clause"
            | "else_clause"
            | "except_clause"
            | "except_group_clause"
            | "finally_clause"
            | "case_clause"
    )
}

fn is_compound(kind: &str) -> bool {
    matches!(
        kind,
        "if_statement"
            | "try_statement"
            | "with_statement"
            | "for_statement"
            | "while_statement"
            | "match_statement"
    ) || is_clause(kind)
}

/// The statements nested one level down in a compound statement (`if`/`try`/`with`/`for`/`while`/`match`,
/// with their `elif`/`else`/`except`/`finally`/`case` clauses), flattened; empty for anything else. They
/// live in the same scope as the statement itself, so definitions in them are members of that scope.
pub fn nested_statements<'t>(stmt: Node<'t>) -> Vec<Node<'t>> {
    if !is_compound(stmt.kind()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for child in named(stmt) {
        if child.is("block") {
            out.extend(named(child));
        } else if is_clause(child.kind()) {
            out.push(child);
        }
    }
    out
}

// ─── Parameters ───────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
pub struct Param<'t> {
    pub name: &'t str,
    pub node: Node<'t>,
    /// The `type` node of an annotation.
    pub r#type: Option<Node<'t>>,
    /// The default value.
    pub value: Option<Node<'t>>,
    /// `*args` / `**kwargs`.
    pub splat: bool,
}

/// The named parameters of a `function_definition` or `lambda`, in order (separators and patterns skipped).
pub fn params_of<'t>(function: Node<'t>) -> Vec<Param<'t>> {
    let Some(list) = function.child_for_field_name("parameters") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in named(list) {
        match p.kind() {
            "identifier" => out.push(Param {
                name: p.text(),
                node: p,
                r#type: None,
                value: None,
                splat: false,
            }),
            "typed_parameter" => {
                let inner = named(p).into_iter().find(|c| !c.is("type"));
                match inner {
                    Some(inner) if inner.is("identifier") => out.push(Param {
                        name: inner.text(),
                        node: p,
                        r#type: p.child_for_field_name("type"),
                        value: None,
                        splat: false,
                    }),
                    Some(inner) => {
                        if let Some(id) = named(inner).into_iter().find(|c| c.is("identifier")) {
                            out.push(Param {
                                name: id.text(),
                                node: p,
                                r#type: None,
                                value: None,
                                splat: true,
                            });
                        }
                    }
                    None => {}
                }
            }
            "default_parameter" | "typed_default_parameter" => {
                let Some(name) = p
                    .child_for_field_name("name")
                    .filter(|n| n.is("identifier"))
                else {
                    continue;
                };
                out.push(Param {
                    name: name.text(),
                    node: p,
                    r#type: p.child_for_field_name("type"),
                    value: p.child_for_field_name("value"),
                    splat: false,
                });
            }
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                if let Some(id) = named(p).into_iter().find(|c| c.is("identifier")) {
                    out.push(Param {
                        name: id.text(),
                        node: p,
                        r#type: None,
                        value: None,
                        splat: true,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// The nearest enclosing `function_definition` / `lambda` / `class_definition` / `module` above `node`.
pub fn scope_node_of<'t>(node: Node<'t>) -> Option<Node<'t>> {
    let mut next = node.parent();
    while let Some(n) = next {
        if matches!(
            n.kind(),
            "function_definition" | "lambda" | "class_definition" | "module"
        ) {
            return Some(n);
        }
        next = n.parent();
    }
    None
}
