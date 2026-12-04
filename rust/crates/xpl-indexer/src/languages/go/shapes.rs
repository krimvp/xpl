//! Port of `packages/indexer/src/languages/go/shapes.ts`.
//!
//! Syntax helpers of the Go pack that `extract` and `classify_site` share, so both apply exactly the same
//! rules: what a call / composite literal / type name / assignment site is, and which span it covers.
//!
//! A "shape" is the syntactic description of one site. It is built from the node that owns the site (a
//! `call_expression`, an assignment statement, a type name) and knows its `core` node, the identifier or
//! selector expression the site is about. `classify_site` walks from an identifier to its owner and accepts
//! the shape only when the shape's `core` is the very node it started from.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use xpl_core::util::{js_slice, utf16_len};

use crate::ast::{node_span, span_line_count};
use crate::languages::types::{SiteKind, Span};
use crate::syntax::Node;

/// A call / assignment / composite literal spanning more lines than this is reported by its callee/target only.
pub const SITE_MAX_LINES: i64 = 10;

/// The syntactic description of one reference site.
#[derive(Clone, Debug)]
pub struct SiteShape<'t> {
    pub kind: SiteKind,
    /// Last segment: the called function, the type, the assigned field.
    pub name: &'t str,
    /// The node whose text is `name` (what an occurrence of the site points at).
    pub name_node: Node<'t>,
    /// The identifier / selector expression / type node the site is about; identifies the site.
    pub core: Node<'t>,
    /// Receiver expression of a member access (`r.field` in `r.field.M()`); the extractor spells it.
    pub operand: Option<Node<'t>>,
    /// Package qualifier of a qualified type name (already spelled).
    pub qualifier: Option<Vec<String>>,
    pub site: Span,
}

// ─── Small node helpers ───────────────────────────────────────────────────────────────────────────

/// Comments are extras in tree-sitter-go and can sit between any two tokens.
pub fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut children = node.named_children();
    children.retain(|c| !c.is("comment"));
    children
}

pub fn first_named(node: Node<'_>) -> Option<Node<'_>> {
    node.named_children().into_iter().find(|c| !c.is("comment"))
}

/// The nodes in field `field` of `node`, without separators: a field can cover the commas between its
/// elements (`const a, b = 1, 2` has the field `name` on `a`, `,` and `b`).
pub fn field_nodes<'t>(node: Node<'t>, field: &str) -> Vec<Node<'t>> {
    let mut nodes = node.children_for_field_name(field);
    nodes.retain(|c| c.is_named() && !c.is("comment"));
    nodes
}

/// The `type_spec` / `type_alias` children of a `type_declaration`.
pub fn type_specs(declaration: Node<'_>) -> Vec<Node<'_>> {
    let mut specs = declaration.named_children();
    specs.retain(|c| c.is("type_spec") || c.is("type_alias"));
    specs
}

/// Text of a string literal node without its quotes (`"a/b"` and `` `a/b` ``).
pub fn string_value(literal: Node<'_>) -> &str {
    let text = literal.text();
    if utf16_len(text) >= 2 {
        js_slice(text, 1, Some(-1))
    } else {
        text
    }
}

// ─── Types ────────────────────────────────────────────────────────────────────────────────────────

/// Base name of a type expression: pointers, parentheses and type arguments stripped, a package qualifier
/// kept (`*pkg.T[int]` -> `pkg.T`). `None` for slices, maps, arrays, channels, functions and literals.
pub fn type_name_of(node: Option<Node<'_>>, depth: usize) -> Option<String> {
    let node = node?;
    if depth > 8 {
        return None;
    }
    match node.kind() {
        "type_identifier" => Some(node.text().to_string()),
        "qualified_type" => {
            let pkg = node.child_for_field_name("package")?;
            let name = node.child_for_field_name("name")?;
            Some(format!("{}.{}", pkg.text(), name.text()))
        }
        "pointer_type" | "parenthesized_type" => {
            let inner = first_named(node)?;
            type_name_of(Some(inner), depth + 1)
        }
        "generic_type" => type_name_of(node.child_for_field_name("type"), depth + 1),
        _ => None,
    }
}

/// The names a type parameter list declares (`[K comparable, V any]` -> K, V).
fn declared_type_params(list: Option<Node<'_>>) -> Vec<&str> {
    let mut out = Vec::new();
    let Some(list) = list else {
        return out;
    };
    for declaration in list.named_children() {
        if !declaration.is("type_parameter_declaration") {
            continue;
        }
        for name in field_nodes(declaration, "name") {
            out.push(name.text());
        }
    }
    out
}

/// Type parameters a declaration node brings into scope (function/type parameters, a generic receiver's).
fn type_params_of(owner: Node<'_>) -> Vec<&str> {
    if !owner.is("method_declaration") {
        return declared_type_params(owner.child_for_field_name("type_parameters"));
    }
    // `func (q *Queue[T]) Pop()`: T is declared by the receiver.
    let mut out = Vec::new();
    let receiver = owner.child_for_field_name("receiver");
    let mut ty = receiver
        .and_then(first_named)
        .and_then(|declaration| declaration.child_for_field_name("type"));
    if ty.is_some_and(|ty| ty.is("pointer_type")) {
        ty = ty.and_then(first_named);
    }
    let Some(ty) = ty.filter(|ty| ty.is("generic_type")) else {
        return out;
    };
    let Some(args) = ty.child_for_field_name("type_arguments") else {
        return out;
    };
    for elem in args.named_children() {
        let inner = if elem.is("type_elem") {
            first_named(elem)
        } else {
            Some(elem)
        };
        if let Some(inner) = inner.filter(|inner| inner.is("type_identifier")) {
            out.push(inner.text());
        }
    }
    out
}

/// Per-file state for `is_type_param`: whether the file has any generics at all, and the parameters of each declaration.
#[derive(Debug, Default)]
pub struct TypeParamScopes<'t> {
    pub enabled: bool,
    pub names: RefCell<HashMap<usize, Rc<Vec<&'t str>>>>,
}

/// Is `name` a type parameter in scope at `node` (`T` inside `func Map[T any]`, `type Box[T any] struct`,
/// `func (q *Queue[T]) Push`)? Such a name refers to no declaration in the repository.
pub fn is_type_param<'t>(node: Node<'t>, name: &str, scopes: Option<&TypeParamScopes<'t>>) -> bool {
    if scopes.is_some_and(|scopes| !scopes.enabled) {
        return false;
    }
    let mut ancestor = node.parent();
    while let Some(owner) = ancestor {
        if matches!(
            owner.kind(),
            "function_declaration" | "method_declaration" | "type_spec" | "type_alias"
        ) {
            let cached = scopes.and_then(|scopes| scopes.names.borrow().get(&owner.id()).cloned());
            let names = match cached {
                Some(names) => names,
                None => {
                    let names = Rc::new(type_params_of(owner));
                    if let Some(scopes) = scopes {
                        scopes.names.borrow_mut().insert(owner.id(), names.clone());
                    }
                    names
                }
            };
            if names.contains(&name) {
                return true;
            }
        }
        ancestor = owner.parent();
    }
    false
}

/// The receiver variable of a method (`q` in `func (q *Queue) Pop()`); `None` when unnamed or `_`.
pub fn receiver_name_of(method: Node<'_>) -> Option<&str> {
    let receiver = method.child_for_field_name("receiver");
    let declaration = receiver.and_then(first_named);
    let name = declaration?.child_for_field_name("name")?;
    (name.text() != "_").then(|| name.text())
}

/// The base type name of a method's receiver (`Queue` for `*Queue`, `Queue[T]`, `(Queue)`).
pub fn receiver_base_name(method: Node<'_>) -> Option<String> {
    let receiver = method.child_for_field_name("receiver");
    let declaration = receiver.and_then(first_named);
    let name = type_name_of(
        declaration.and_then(|declaration| declaration.child_for_field_name("type")),
        0,
    )?;
    (!name.is_empty() && !name.contains('.')).then_some(name)
}

// ─── Qualifier chains ─────────────────────────────────────────────────────────────────────────────

/// Qualifier segments of a receiver expression (see types.rs): `r.queue.Pop()` -> ["this", "queue"] inside a
/// method whose receiver variable is `r`. `None` when the expression cannot be spelled (`arr[0].Run()`).
pub fn chain_of(
    node: Option<Node<'_>>,
    receiver: Option<&str>,
    depth: usize,
) -> Option<Vec<String>> {
    let node = node?;
    if depth > 16 {
        return None;
    }
    match node.kind() {
        "identifier" => {
            let text = node.text();
            if text.is_empty() {
                return None; // a MISSING identifier of a syntax error
            }
            Some(vec![if receiver == Some(text) {
                "this".to_string()
            } else {
                text.to_string()
            }])
        }
        "parenthesized_expression" => {
            let inner = first_named(node)?;
            chain_of(Some(inner), receiver, depth + 1)
        }
        "unary_expression" => {
            // `(*p).m()` and `(&x).m()`: dereferencing does not change which members are reachable.
            let operator = node.child_for_field_name("operator").map(Node::text);
            if operator == Some("*") || operator == Some("&") {
                chain_of(node.child_for_field_name("operand"), receiver, depth + 1)
            } else {
                None
            }
        }
        "selector_expression" => {
            let mut object = chain_of(node.child_for_field_name("operand"), receiver, depth + 1)?;
            let field = node.child_for_field_name("field")?;
            object.push(field.text().to_string());
            Some(object)
        }
        "call_expression" => {
            let parts = call_parts(node)?;
            let mut qualifier = match parts.operand {
                Some(operand) => chain_of(Some(operand), receiver, depth + 1)?,
                None => Vec::new(),
            };
            qualifier.push(format!("{}()", parts.name));
            Some(qualifier)
        }
        "composite_literal" => {
            // `Foo{}.M()` / `pkg.Foo{}.M()`: an instance of Foo.
            let ty = node.child_for_field_name("type");
            let named = match ty {
                Some(ty) if ty.is("generic_type") => ty.child_for_field_name("type"),
                other => other,
            }?;
            if named.is("type_identifier") {
                return Some(vec![format!("{}()", named.text())]);
            }
            if named.is("qualified_type") {
                let pkg = named.child_for_field_name("package")?;
                let name = named.child_for_field_name("name")?;
                return Some(vec![pkg.text().to_string(), format!("{}()", name.text())]);
            }
            None
        }
        "type_assertion_expression" => {
            // `x.(Foo).M()`: ":Foo" = a value of declared type Foo.
            let name = type_name_of(node.child_for_field_name("type"), 0)?;
            (!name.is_empty()).then(|| vec![format!(":{name}")])
        }
        _ => None,
    }
}

// ─── Sites owned by expressions ───────────────────────────────────────────────────────────────────

struct Peeled<'t> {
    core: Node<'t>,
    conversion: bool,
}

/// The identifier or selector expression an expression boils down to, peeling parentheses and index
/// expressions (generic instantiation `f[int](x)`, element writes `m[k] = v`). For a callee, `(*T)(x)` is a
/// conversion: the `*T` is peeled too and reported as `conversion`.
fn peel(node: Option<Node<'_>>, for_callee: bool) -> Option<Peeled<'_>> {
    let mut n = node;
    let mut parens = 0;
    let mut conversion = false;
    let mut i = 0;
    while let Some(current) = n {
        if i >= 12 {
            break;
        }
        if current.is("parenthesized_expression") {
            n = first_named(current);
            parens += 1;
        } else if current.is("index_expression") {
            n = current.child_for_field_name("operand");
        } else if for_callee
            && parens > 0
            && !conversion
            && current.is("unary_expression")
            && current
                .child_for_field_name("operator")
                .is_some_and(|operator| operator.text() == "*")
        {
            n = current.child_for_field_name("operand");
            conversion = true;
        } else {
            break;
        }
        i += 1;
    }
    let core = n.filter(|n| n.is("identifier") || n.is("selector_expression"))?;
    Some(Peeled { core, conversion })
}

struct CoreName<'t> {
    name: &'t str,
    name_node: Node<'t>,
    operand: Option<Node<'t>>,
}

/// `name`, its node and (for a selector) the receiver expression of an identifier / selector core.
fn name_of_core(core: Node<'_>) -> Option<CoreName<'_>> {
    if core.is("identifier") {
        return Some(CoreName {
            name: core.text(),
            name_node: core,
            operand: None,
        });
    }
    let name_node = core.child_for_field_name("field")?;
    let operand = core.child_for_field_name("operand")?;
    Some(CoreName {
        name: name_node.text(),
        name_node,
        operand: Some(operand),
    })
}

/// Whole call expression, or only the callee (then its last name) when the call spans more than 10 lines.
fn call_span(call: Node<'_>, core: Node<'_>, name_node: Node<'_>, lines: &[&str]) -> Span {
    let whole = node_span(call, lines);
    if span_line_count(&whole) <= SITE_MAX_LINES {
        return whole;
    }
    let callee = node_span(core, lines);
    if span_line_count(&callee) <= SITE_MAX_LINES {
        callee
    } else {
        node_span(name_node, lines)
    }
}

/// Whole assignment/update statement, or only the target when it spans more than 10 lines.
fn write_span(statement: Node<'_>, target: Node<'_>, lines: &[&str]) -> Span {
    let whole = node_span(statement, lines);
    if span_line_count(&whole) <= SITE_MAX_LINES {
        whole
    } else {
        node_span(target, lines)
    }
}

/// Whole composite literal / conversion, or only its type when it spans more than 10 lines.
fn literal_span(literal: Node<'_>, ty: Node<'_>, lines: &[&str]) -> Span {
    let whole = node_span(literal, lines);
    if span_line_count(&whole) <= SITE_MAX_LINES {
        whole
    } else {
        node_span(ty, lines)
    }
}

/// What a `call_expression` calls: the callee's name, its node and receiver expression (no spans yet).
#[derive(Clone, Copy, Debug)]
pub struct CallParts<'t> {
    /// The identifier / selector expression the callee boils down to.
    pub core: Node<'t>,
    pub name: &'t str,
    pub name_node: Node<'t>,
    /// Receiver expression of `recv.Name(...)`.
    pub operand: Option<Node<'t>>,
    /// `(*T)(x)`: a type conversion, not a call.
    pub conversion: bool,
}

/// The callee of a call (`f`, `pkg.F`, `x.M`, `f[T]`, `(*T)`); `None` for function literals and other computed callees.
pub fn call_parts(call: Node<'_>) -> Option<CallParts<'_>> {
    let peeled = peel(call.child_for_field_name("function"), true)?;
    let parts = name_of_core(peeled.core)?;
    Some(CallParts {
        core: peeled.core,
        name: parts.name,
        name_node: parts.name_node,
        operand: parts.operand,
        conversion: peeled.conversion,
    })
}

/// The site a `call_expression` makes: a `call` of `f`, `pkg.F`, `x.M`, `f[T]`, or - for the conversion
/// `(*T)(x)` - a `type-ref` to T. `None` for calls of function literals and other computed callees.
pub fn call_shape<'t>(call: Node<'t>, lines: &[&str]) -> Option<SiteShape<'t>> {
    let parts = call_parts(call)?;
    Some(SiteShape {
        kind: if parts.conversion {
            SiteKind::TypeRef
        } else {
            SiteKind::Call
        },
        name: parts.name,
        name_node: parts.name_node,
        core: parts.core,
        operand: parts.operand,
        qualifier: None,
        site: if parts.conversion {
            node_span(parts.core, lines)
        } else {
            call_span(call, parts.core, parts.name_node, lines)
        },
    })
}

/// The `write` sites of an assignment (`a.x, b = 1, 2`), `x++` or `x--` statement, one per target.
pub fn write_shapes<'t>(statement: Node<'t>, lines: &[&str]) -> Vec<SiteShape<'t>> {
    let targets: Vec<Node<'t>> = if statement.is("assignment_statement") {
        statement
            .child_for_field_name("left")
            .map(named_children)
            .unwrap_or_default()
    } else {
        first_named(statement).into_iter().collect()
    };
    let mut out: Vec<SiteShape<'t>> = Vec::new();
    for target in targets {
        let Some(peeled) = peel(Some(target), false) else {
            continue;
        };
        let Some(parts) = name_of_core(peeled.core) else {
            continue;
        };
        if parts.name == "_" && peeled.core.is("identifier") {
            continue; // `_ = x` assigns nothing
        }
        // The swap idiom `x[i], x[j] = x[j], x[i]` writes to x twice: one site is enough.
        if out
            .iter()
            .any(|other| other.core.text() == peeled.core.text())
        {
            continue;
        }
        out.push(SiteShape {
            kind: SiteKind::Write,
            name: parts.name,
            name_node: parts.name_node,
            core: peeled.core,
            operand: parts.operand,
            qualifier: None,
            site: write_span(statement, target, lines),
        });
    }
    out
}

/// Is this `top` the type of an embedded field / an embedded interface element (not a union or `~T`)?
fn is_embedded_position(top: Node<'_>) -> bool {
    let Some(parent) = top.parent() else {
        return false;
    };
    if parent.is("field_declaration") {
        return parent.child_for_field_name("type") == Some(top)
            && field_nodes(parent, "name").is_empty();
    }
    parent.is("type_elem")
        && parent.parent().is_some_and(|p| p.is("interface_type"))
        && named_children(parent).len() == 1
}

/// The site a type name makes. `t` is a `type_identifier` or a whole `qualified_type` (never the name part of
/// one): a declaration name and a type parameter make none; a composite literal's type is a `call` (of the
/// struct, like `new T()`), and so is the type of a `f[T](x)` conversion; an embedded field / interface element
/// is `extends`; anything else is a `type-ref`.
pub fn type_shape<'t>(
    t: Node<'t>,
    lines: &[&str],
    scopes: Option<&TypeParamScopes<'t>>,
) -> Option<SiteShape<'t>> {
    let name_node: Node<'t>;
    let qualifier: Vec<String>;
    if t.is("type_identifier") {
        name_node = t;
        qualifier = Vec::new();
    } else if t.is("qualified_type") {
        name_node = t.child_for_field_name("name")?;
        let pkg = t.child_for_field_name("package")?;
        qualifier = vec![pkg.text().to_string()];
    } else {
        return None;
    }
    // `Box[int]`: the type name is the `type` child of a generic_type.
    let mut top = t;
    let mut above = top.parent();
    while let Some(parent) = above {
        if !(parent.is("generic_type") && parent.child_for_field_name("type") == Some(top)) {
            break;
        }
        top = parent;
        above = top.parent();
    }
    let parent = above?;
    if (parent.is("type_spec") || parent.is("type_alias"))
        && parent.child_for_field_name("name") == Some(t)
    {
        return None; // the declared name
    }
    if t.is("type_identifier") && is_type_param(t, t.text(), scopes) {
        return None;
    }

    let name = name_node.text();
    if (parent.is("composite_literal") || parent.is("type_conversion_expression"))
        && parent.child_for_field_name("type") == Some(top)
    {
        // `T{...}` constructs a T. `f[int](x)` with one argument is read by tree-sitter as a conversion to the
        // instantiated type `f[int]`, but is far more often a call of the generic function f.
        return Some(SiteShape {
            kind: SiteKind::Call,
            name,
            name_node,
            core: t,
            operand: None,
            qualifier: Some(qualifier),
            site: literal_span(parent, t, lines),
        });
    }
    Some(SiteShape {
        kind: if is_embedded_position(top) {
            SiteKind::Extends
        } else {
            SiteKind::TypeRef
        },
        name,
        name_node,
        core: t,
        operand: None,
        qualifier: Some(qualifier),
        site: node_span(t, lines),
    })
}

/// Is this bare name in a value position, rather than being declared, assigned, labelled or used as a key?
fn is_value_position(id: Node<'_>) -> bool {
    let Some(parent) = id.parent() else {
        return false;
    };
    let is = |field: &str| parent.child_for_field_name(field) == Some(id);
    match parent.kind() {
        "function_declaration"
        | "parameter_declaration"
        | "variadic_parameter_declaration"
        | "type_parameter_declaration"
        | "var_spec"
        | "const_spec"
        | "inc_statement"
        | "dec_statement"
        | "labeled_statement" => false,
        "call_expression" => !is("function"),
        "selector_expression" => is("operand"),
        "expression_list" => {
            // `a, b := ...` and `a, b = ...` declare or assign what is on the left; `for i := range`, `case v := <-ch`
            // and `switch t := x.(type)` declare theirs.
            let holder = parent.parent();
            let side = |field: &str| {
                holder.is_some_and(|holder| holder.child_for_field_name(field) == Some(parent))
            };
            match holder.map(Node::kind) {
                Some("short_var_declaration" | "assignment_statement") => side("right"),
                Some("range_clause" | "receive_statement") => !side("left"),
                Some("type_switch_statement") => !side("alias"),
                _ => true,
            }
        }
        "literal_element" => {
            // `T{Field: v}`: the key is a field name (or, in a map literal, an expression we cannot tell from it)
            let holder = parent.parent();
            !holder.is_some_and(|holder| {
                holder.is("keyed_element") && holder.child_for_field_name("key") == Some(parent)
            })
        }
        _ => true,
    }
}

/// The `read` a leaf makes, if any: a bare name, or the field of a selector `x.f`, in a value position that is
/// not a callee (a call) or an assignment target (a write). Purely syntactic: whether the name is local, or
/// resolves to a variable, is decided elsewhere.
pub fn read_shape<'t>(leaf: Node<'t>, lines: &[&str]) -> Option<SiteShape<'t>> {
    if !leaf.is("identifier") && !leaf.is("field_identifier") {
        return None;
    }
    if leaf.is("identifier") && !is_value_position(leaf) {
        return None;
    }
    if shape_of_leaf(leaf, lines, None).is_some() {
        return None; // a call or a write
    }
    if leaf.is("identifier") {
        if leaf.text().is_empty() {
            return None; // a MISSING identifier of a syntax error
        }
        return Some(SiteShape {
            kind: SiteKind::Read,
            name: leaf.text(),
            name_node: leaf,
            core: leaf,
            operand: None,
            qualifier: None,
            site: node_span(leaf, lines),
        });
    }
    let selector = leaf
        .parent()
        .filter(|p| p.is("selector_expression") && p.child_for_field_name("field") == Some(leaf))?;
    let operand = selector.child_for_field_name("operand")?;
    let whole = node_span(selector, lines);
    Some(SiteShape {
        kind: SiteKind::Read,
        name: leaf.text(),
        name_node: leaf,
        core: selector,
        operand: Some(operand),
        qualifier: None,
        site: if span_line_count(&whole) <= SITE_MAX_LINES {
            whole
        } else {
            node_span(leaf, lines)
        },
    })
}

/// The shape of the site an identifier / field identifier / type identifier leaf belongs to, if any: the
/// inverse of the scan the extractor does (owner node -> shape), shared with `classify_site`.
pub fn shape_of_leaf<'t>(
    leaf: Node<'t>,
    lines: &[&str],
    scopes: Option<&TypeParamScopes<'t>>,
) -> Option<SiteShape<'t>> {
    if leaf.is("type_identifier") {
        let t = leaf
            .parent()
            .filter(|p| p.is("qualified_type"))
            .unwrap_or(leaf);
        return type_shape(t, lines, scopes);
    }
    if !leaf.is("identifier") && !leaf.is("field_identifier") {
        return None;
    }
    let mut core = leaf;
    if leaf.is("field_identifier") {
        core = leaf.parent().filter(|p| {
            p.is("selector_expression") && p.child_for_field_name("field") == Some(leaf)
        })?;
    }
    // Climb the wrappers `peel` looks through.
    let mut top = core;
    let mut holder = top.parent();
    for _ in 0..12 {
        let Some(p) = holder else {
            break;
        };
        if p.is("parenthesized_expression")
            || (p.is("index_expression") && p.child_for_field_name("operand") == Some(top))
            || (p.is("unary_expression")
                && p.child_for_field_name("operator")
                    .is_some_and(|operator| operator.text() == "*")
                && p.parent()
                    .is_some_and(|pp| pp.is("parenthesized_expression")))
        {
            top = p;
            holder = top.parent();
            continue;
        }
        break;
    }
    let holder = holder?;
    if holder.is("call_expression") && holder.child_for_field_name("function") == Some(top) {
        return call_shape(holder, lines).filter(|shape| shape.core == core);
    }
    let mut statement: Option<Node<'t>> = None;
    if holder.is("expression_list") {
        if let Some(assignment) = holder.parent().filter(|p| {
            p.is("assignment_statement") && p.child_for_field_name("left") == Some(holder)
        }) {
            statement = Some(assignment);
        }
    } else if holder.is("inc_statement") || holder.is("dec_statement") {
        statement = Some(holder);
    }
    write_shapes(statement?, lines)
        .into_iter()
        .find(|s| s.core == core)
}
