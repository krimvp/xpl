//! Port of `packages/indexer/src/languages/typescript.ts`.
//!
//! TypeScript / TSX / JavaScript language pack (ARCHITECTURE.md §3).
//!
//! Files: `.ts .mts .cts` (typescript grammar), `.tsx` (tsx grammar) and `.js .mjs .cjs .jsx` (javascript,
//! parsed with the tsx grammar so JSX and TS-ish syntax both work).
//!
//! Symbols (kind; path):
//! - class / abstract class / class expression bound to a const / anonymous default export -> `class`
//! - interface -> `interface`; type alias -> `type`; enum -> `enum` (members are not symbols)
//! - function and generator declarations, `const/let/var` with an arrow/function initialiser -> `function`;
//!   other `const/let/var` declarators (and destructured names) -> `variable`
//! - class members: methods incl. constructor/get/set/abstract -> `method`; fields -> `variable`, except
//!   fields initialised with an arrow/function, which are methods in every way that matters -> `method`;
//!   path `Class.member`; `#private` names keep their `#`
//! - interface members: method signatures -> `method`, property signatures -> `variable`
//! - function declarations nested in functions/methods, and `const/let/var` with an arrow/function initialiser
//!   that are statements of a function body -> `function`, path `outer.inner`
//! - methods and function-valued properties of top-level object literals -> `method`, path `obj.key`
//! - namespaces -> `other`, members are `NS.name`; the declarations of `declare module "x" { }` and
//!   `declare global { }` are listed as if they were top-level (those blocks have no addressable name)
//! - anonymous default exports (`export default class {}`, `export default () => {}`, `export default {...}`,
//!   `export default call()`) -> path `default`; `export default foo` adds no symbol (see `ExportFact`)
//! - body-less overload signatures are skipped when an implementation with the same name follows; ambient
//!   declarations (`declare function f(): void`, `.d.ts` files) have no implementation and are kept
//! - test blocks: statement-level calls of `describe` / `suite` / `context` / `it` / `test` (also `.only`,
//!   `.skip`, `.each(table)(...)`, ...) whose first argument is a string literal (or a template without
//!   substitutions) -> `function`, path = the titles nested by `describe`, each with `.` and `#` replaced by
//!   `_` and whitespace collapsed (`Queue.pop().returns the oldest job`), range = the whole statement. They are
//!   `anchor_only` (see `SymbolDraft`): anchors and outlines see them, name resolution does not. A `describe`
//!   with a computed title is not a symbol, the tests inside are, without it in their path. Found at the top of
//!   the file and inside the callbacks of test blocks, also under `if` / `for` / `try` there; other
//!   declarations inside those callbacks are not symbols. A test block whose path equals a real symbol's is
//!   dropped with what is inside it, so declarations keep their plain paths
//!
//! A symbol's range runs from the first decorator / `export` / `declare` / modifier to the end of the
//! declaration; leading comments are not part of it.
//!
//! Sites: calls (`f()`, `a.b.c()`, `new X()`, `super.m()`, JSX components), imports without bindings
//! (`import "./x"`, `import("./x")`, `require("./x")`), `extends` / `implements`, `type-ref`, `write`, `read`.
//!
//! Reads: a bare identifier in an expression that is not a callee, an assignment target or a declaration, and
//! a member access `a.b` that is not a callee or target either, are `read` sites - when what they name can be
//! a variable of the repository. A bare name is a candidate when the file declares or imports it and no
//! function, block, loop or `catch` around the use binds it (./ts_scope.rs); a member access when its receiver
//! is `this` / `super`, a call or cast, a name of the file, or a local or parameter of known type (a type
//! fact). The resolver decides the rest.
//!
//! How the Rust differs from the TypeScript:
//!
//! - `node.parent` is `parents.parent(node)`: `extract` reads every parent of the tree into a table once
//!   (`ts_scope::Parents`), `classify_site` reads the parents of the nodes above the one it is asked about.
//!   The answers are the same as the tree's, and a walk up the ancestors no longer costs the depth squared.
//! - A draft is named by its position in `drafts` where TypeScript holds the object. The drafts that are test
//!   blocks are the ones with `anchor_only` (TypeScript's `testDrafts` set).
//! - A walk that recurses once per level of the tree stays within `LanguagePack::max_tree_depth` (PORTING.md,
//!   Decisions 19).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use xpl_core::util::{js_slice, js_trim};
use xpl_core::{AnalysisCapabilities, Error, FileLanguage, FilePath, SymbolKind};

use super::ts_modules::{
    paths_config_for, posix_dirname, posix_join, probe_module, repo_path, resolve_bare_specifier,
};
use super::ts_scope::{module_call_of, pattern_names, IdMap, IdSet, LocalScopes, Parents};
use super::types::{
    ClassifiedSite, ConfigurationReader, ExportFact, FileContext, FileFacts, ImportBinding,
    InitCall, LanguagePack, PackRefs, PackageScope, RepoView, SiteDraft, SiteKind, Span,
    SymbolDraft, TypeFact, TypeFactKind,
};
use crate::analysis::{HEURISTIC_SUPPORT, STRUCTURE_SUPPORT};
use crate::ast::{node_span, span_between, span_line_count, SpanIndex};
use crate::syntax::{Node, Point};
use crate::wasm_files::GrammarId;

/// A call/assignment spanning more lines than this is reported by its callee/target only.
const SITE_MAX_LINES: i64 = 10;

/// TypeScript's `FUNCTION_VALUE`.
fn is_function_value_kind(kind: &str) -> bool {
    matches!(
        kind,
        "arrow_function" | "function_expression" | "function" | "generator_function"
    )
}

/// TypeScript's `PROMISE_LIKE`.
fn is_promise_like(name: &str) -> bool {
    matches!(name, "Promise" | "PromiseLike" | "Awaited")
}

/// TypeScript's `HERITAGE_CLAUSES`.
fn is_heritage_clause(kind: &str) -> bool {
    matches!(
        kind,
        "extends_clause" | "implements_clause" | "extends_type_clause"
    )
}

/// TypeScript's `DECLARATION_PARENTS`.
fn is_declaration_parent(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "interface_declaration"
            | "type_alias_declaration"
            | "type_parameter"
            | "mapped_type_clause"
            | "infer_type"
            | "enum_declaration"
    )
}

/// TypeScript's `IDENTIFIER_TYPES`.
fn is_identifier_type(kind: &str) -> bool {
    matches!(
        kind,
        "identifier"
            | "property_identifier"
            | "type_identifier"
            | "private_property_identifier"
            | "shorthand_property_identifier"
            // `super(...)` is a call of the base constructor
            | "super"
    )
}

/// Node types the flat scan looks at (`descendants_of_type` is a single walk).
const SCAN_TYPES: [&str; 22] = [
    "variable_declarator",
    "call_expression",
    "new_expression",
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
    "extends_clause",
    "implements_clause",
    "extends_type_clause",
    "intersection_type",
    "type_identifier",
    "nested_type_identifier",
    "jsx_opening_element",
    "jsx_self_closing_element",
    "required_parameter",
    "optional_parameter",
    // `var` statements: hoisted to the function around them (see `LocalScopes`)
    "variable_declaration",
    // where a member expression is a name, not a value (see `mark_non_value_members`)
    "type_query",
    "nested_identifier",
    // what a `read` can be: a bare name, or the property of a member expression (see `read_shape_of`)
    "identifier",
    "shorthand_property_identifier",
    "member_expression",
];

// ─── Small node helpers ───────────────────────────────────────────────────────────────────────────

/// `a?.id === b.id`.
fn same(a: Option<Node<'_>>, b: Node<'_>) -> bool {
    a.is_some_and(|a| a == b)
}

/// `node?.type === kind`.
fn is_kind(node: Option<Node<'_>>, kind: &str) -> bool {
    node.is_some_and(|node| node.is(kind))
}

fn is_function_value(node: Option<Node<'_>>) -> bool {
    node.is_some_and(|node| is_function_value_kind(node.kind()))
}

/// The function node an initialiser evaluates to (arrow / function expression, possibly cast or parenthesised).
fn function_value(node: Option<Node<'_>>) -> Option<Node<'_>> {
    unwrap_value(node).filter(|value| is_function_value_kind(value.kind()))
}

/// Strip parentheses, casts (`as`, `satisfies`, `<T>`), and non-null assertions.
fn unwrap_value(node: Option<Node<'_>>) -> Option<Node<'_>> {
    let mut n = node;
    for _ in 0..8 {
        let Some(node) = n else {
            break;
        };
        match node.kind() {
            "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression" => n = node.named_child(0),
            "type_assertion" => n = node.last_named_child(),
            _ => break,
        }
    }
    n
}

/// Content of a string literal node (between the quotes).
fn string_content(node: Node<'_>) -> &str {
    let text = node.text();
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii() && bytes[bytes.len() - 1].is_ascii() {
        return &text[1..text.len() - 1];
    }
    // `text.length >= 2 ? text.slice(1, -1) : text`, counted in UTF-16 units
    if text.encode_utf16().nth(1).is_some() {
        js_slice(text, 1, Some(-1))
    } else {
        text
    }
}

/// The object type literals a type alias's value is made of: `{...}`, or each `{...}` of an `A & {...}`.
fn object_types_of(value: Option<Node<'_>>) -> Vec<Node<'_>> {
    let Some(value) = value else {
        return Vec::new();
    };
    match value.kind() {
        "object_type" => vec![value],
        "parenthesized_type" => object_types_of(value.named_child(0)),
        "intersection_type" => value
            .named_children()
            .into_iter()
            .flat_map(|child| object_types_of(Some(child)))
            .collect(),
        _ => Vec::new(),
    }
}

/// The name of a class member / object property, or `None` for computed names we cannot spell.
fn member_name(name_node: Option<Node<'_>>) -> Option<String> {
    let name_node = name_node?;
    match name_node.kind() {
        "property_identifier"
        | "private_property_identifier"
        | "identifier"
        | "type_identifier"
        | "number" => Some(name_node.text().to_string()),
        "string" => Some(string_content(name_node).to_string()),
        "computed_property_name" => {
            // `[Symbol.iterator]` -> "@@iterator"; other computed names are not addressable.
            let inner = name_node.named_child(0)?;
            if inner.is("member_expression")
                && inner
                    .child_for_field_name("object")
                    .is_some_and(|object| object.text() == "Symbol")
            {
                let prop = inner.child_for_field_name("property")?;
                return Some(format!("@@{}", prop.text()));
            }
            None
        }
        _ => None,
    }
}

fn last_segment(path: &str) -> &str {
    match path.rfind('.') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// Is this `import` / `export ... from` statement type-only (`import type { A } from`, `export type { A } from`)?
/// tree-sitter-typescript 0.23 cannot parse `export type * from "x"` (TS 5.0): it leaves the keyword in an `ERROR`
/// inside the statement and reads the rest as `export * from "x"`, which is what is looked for here too.
fn is_type_statement(statement: Option<Node<'_>>) -> bool {
    statement.is_some_and(|statement| {
        statement
            .children()
            .into_iter()
            .any(|c| (c.is("type") && !c.is_named()) || (c.is("ERROR") && c.text() == "type"))
    })
}

/// `{ type A }`: an import or export specifier with its own `type` modifier.
fn is_type_specifier(specifier: Node<'_>) -> bool {
    specifier
        .children()
        .into_iter()
        .any(|c| c.is("type") && !c.is_named())
}

// ─── Types and qualifiers ─────────────────────────────────────────────────────────────────────────

/// TypeScript's `OPAQUE_PREDEFINED`.
fn is_opaque_predefined(name: &str) -> bool {
    matches!(name, "any" | "unknown" | "never")
}

/// Nodes that open a block scope for `const`/`let` (TypeScript's `BLOCK_SCOPES`).
fn is_block_scope(kind: &str) -> bool {
    matches!(
        kind,
        "statement_block"
            | "class_static_block"
            | "for_statement"
            | "for_in_statement"
            | "switch_body"
    )
}

/// Nodes that open a function scope (for `var`) (TypeScript's `FUNCTION_SCOPES`).
fn is_function_scope(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
    )
}

/// Owners that are only scopes when they were emitted as symbols (anonymous functions always are)
/// (TypeScript's `DECLARED_OWNERS`).
fn is_declared_owner(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "function_signature"
            | "method_signature"
            | "abstract_method_signature"
    )
}

/// Node types whose parameters are real function scopes (function *types* and call signatures are not)
/// (TypeScript's `PARAMETER_OWNERS`).
fn is_parameter_owner(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
            | "function_signature"
            | "method_signature"
            | "abstract_method_signature"
    )
}

/// `text.replace(/\s+/g, "")`, with JavaScript's `\s`.
fn without_whitespace(text: &str) -> String {
    text.chars()
        .filter(|ch| !xpl_core::util::is_js_whitespace(*ch))
        .collect()
}

/// Base name of a type node: generics stripped, `T | undefined` -> `T`, `Promise<T>` -> `T` if asked.
fn type_name_of(node: Option<Node<'_>>, unwrap_promise: bool, depth: usize) -> Option<String> {
    let node = node?;
    if depth > 8 {
        return None;
    }
    match node.kind() {
        "type_annotation" | "parenthesized_type" | "readonly_type" => {
            type_name_of(node.named_child(0), unwrap_promise, depth + 1)
        }
        "type_identifier" => Some(node.text().to_string()),
        "nested_type_identifier" => Some(without_whitespace(node.text())),
        "generic_type" => {
            let base = type_name_of(node.child_for_field_name("name"), false, depth + 1)
                .filter(|base| !base.is_empty())?;
            if unwrap_promise && is_promise_like(&base) {
                let first = node
                    .child_for_field_name("type_arguments")
                    .and_then(|arguments| arguments.named_child(0))?;
                return type_name_of(Some(first), true, depth + 1);
            }
            Some(base)
        }
        "predefined_type" => {
            let text = node.text();
            let lowercase = !text.is_empty() && text.bytes().all(|b| b.is_ascii_lowercase());
            (!is_opaque_predefined(text) && lowercase).then(|| text.to_string())
        }
        "array_type" | "tuple_type" => Some("Array".to_string()),
        "this_type" => Some("this".to_string()),
        "union_type" => {
            let parts: Vec<Node<'_>> = node
                .named_children()
                .into_iter()
                .filter(|c| !(c.is("literal_type") && matches!(c.text(), "null" | "undefined")))
                .collect();
            match parts.as_slice() {
                [only] => type_name_of(Some(*only), unwrap_promise, depth + 1),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Qualifier segments of a receiver expression (see types.rs), or `None` when it cannot be spelled.
fn chain_of(node: Option<Node<'_>>, depth: usize) -> Option<Vec<String>> {
    let node = node?;
    if depth > 16 {
        return None;
    }
    match node.kind() {
        "this" => Some(vec!["this".to_string()]),
        "super" => Some(vec!["super".to_string()]),
        "identifier" => Some(vec![node.text().to_string()]),
        "parenthesized_expression" | "non_null_expression" | "await_expression" => {
            chain_of(node.named_child(0), depth + 1)
        }
        "as_expression" | "satisfies_expression" => {
            match type_name_of(node.named_child(1), false, 0).filter(|t| !t.is_empty()) {
                Some(type_name) => Some(vec![format!(":{type_name}")]),
                None => chain_of(node.named_child(0), depth + 1),
            }
        }
        "member_expression" => {
            let object = chain_of(node.child_for_field_name("object"), depth + 1);
            let property = node.child_for_field_name("property");
            let (Some(mut object), Some(property)) = (object, property) else {
                return None;
            };
            object.push(property.text().to_string());
            Some(object)
        }
        "call_expression" => {
            let parts = callee_parts(node.child_for_field_name("function"), depth + 1)?;
            Some(called(parts))
        }
        "new_expression" => {
            let parts = callee_parts(node.child_for_field_name("constructor"), depth + 1)?;
            Some(called(parts))
        }
        _ => None,
    }
}

/// `[...parts.qualifier, `${parts.name}()`]`.
fn called(parts: NameParts) -> Vec<String> {
    let mut chain = parts.qualifier;
    chain.push(format!("{}()", parts.name));
    chain
}

#[derive(Clone, Debug)]
struct NameParts {
    name: String,
    qualifier: Vec<String>,
}

/// `name` and `qualifier` of a callee / constructor / assignment target expression.
fn callee_parts(node: Option<Node<'_>>, depth: usize) -> Option<NameParts> {
    let node = node?;
    if depth > 16 {
        return None;
    }
    match node.kind() {
        "identifier" => Some(NameParts {
            name: node.text().to_string(),
            qualifier: Vec::new(),
        }),
        "super" => Some(NameParts {
            name: "constructor".to_string(),
            qualifier: vec!["super".to_string()],
        }),
        "non_null_expression" | "parenthesized_expression" => {
            callee_parts(node.named_child(0), depth + 1)
        }
        "member_expression" => {
            let property = node.child_for_field_name("property");
            let qualifier = chain_of(node.child_for_field_name("object"), depth + 1);
            let (Some(property), Some(qualifier)) = (property, qualifier) else {
                return None;
            };
            Some(NameParts {
                name: property.text().to_string(),
                qualifier,
            })
        }
        _ => None,
    }
}

/// `name` and `qualifier` of a type reference / heritage expression, and the node the site covers.
fn type_ref_parts(node: Option<Node<'_>>) -> Option<(NameParts, Node<'_>)> {
    let node = node?;
    match node.kind() {
        "type_identifier" | "identifier" => Some((
            NameParts {
                name: node.text().to_string(),
                qualifier: Vec::new(),
            },
            node,
        )),
        "nested_type_identifier" => {
            let module = node.child_for_field_name("module")?;
            let name = node.child_for_field_name("name")?;
            Some((
                NameParts {
                    name: name.text().to_string(),
                    qualifier: without_whitespace(module.text())
                        .split('.')
                        .map(str::to_string)
                        .collect(),
                },
                node,
            ))
        }
        "generic_type" => type_ref_parts(node.child_for_field_name("name")),
        "member_expression" => callee_parts(Some(node), 0).map(|parts| (parts, node)),
        _ => None,
    }
}

#[derive(Clone, Debug, Default)]
struct Inferred {
    type_name: Option<String>,
    init_call: Option<InitCall>,
    init_chain: Option<Vec<String>>,
}

impl Inferred {
    fn type_name(name: impl Into<String>) -> Inferred {
        Inferred {
            type_name: Some(name.into()),
            ..Inferred::default()
        }
    }
}

/// A type fact from what a declaration says (`declared`, wins) or what its initialiser shows (`inferred`).
/// `None` when neither tells anything.
fn make_fact(
    scope_path: &str,
    name: &str,
    kind: TypeFactKind,
    declared: Option<String>,
    inferred: Option<Inferred>,
) -> Option<TypeFact> {
    let mut fact = TypeFact::new(scope_path, name, kind);
    let inferred = inferred.unwrap_or_default();
    if let Some(declared) = declared {
        fact.type_name = Some(declared);
    } else if let Some(type_name) = inferred.type_name.filter(|name| !name.is_empty()) {
        fact.type_name = Some(type_name);
    } else if let Some(init_call) = inferred.init_call {
        fact.init_call = Some(init_call);
    } else {
        fact.init_chain = Some(inferred.init_chain?);
    }
    Some(fact)
}

/// The type of an initialiser expression, when it is evident: `new X()`, a call, a literal, `x as T`.
fn infer_from_init(expr: Option<Node<'_>>) -> Option<Inferred> {
    let mut n = expr;
    for _ in 0..8 {
        let Some(node) = n else {
            break;
        };
        match node.kind() {
            "await_expression" | "parenthesized_expression" | "non_null_expression" => {
                n = node.named_child(0);
            }
            "satisfies_expression" => n = node.named_child(0),
            "as_expression" => {
                let cast = type_name_of(node.named_child(1), false, 0);
                if let Some(cast) = cast.filter(|cast| !cast.is_empty()) {
                    return Some(Inferred::type_name(cast));
                }
                n = node.named_child(0);
            }
            "type_assertion" => {
                let cast = type_name_of(node.named_child(0), false, 0);
                if let Some(cast) = cast.filter(|cast| !cast.is_empty()) {
                    return Some(Inferred::type_name(cast));
                }
                n = node.last_named_child();
            }
            _ => break,
        }
    }
    let n = n?;
    match n.kind() {
        "new_expression" => {
            let parts = callee_parts(n.child_for_field_name("constructor"), 0)?;
            let mut segments = parts.qualifier;
            segments.push(parts.name);
            Some(Inferred::type_name(segments.join(".")))
        }
        "call_expression" => {
            let parts = callee_parts(n.child_for_field_name("function"), 0)?;
            Some(Inferred {
                init_call: Some(InitCall {
                    qualifier: parts.qualifier,
                    name: parts.name,
                }),
                ..Inferred::default()
            })
        }
        "member_expression" | "identifier" | "this" => {
            // An alias: `const index = model.index`, `const queue = this.queue`, `const self = this`.
            let chain = chain_of(Some(n), 0)?;
            (chain.len() <= 6).then(|| Inferred {
                init_chain: Some(chain),
                ..Inferred::default()
            })
        }
        "string" | "template_string" => Some(Inferred::type_name("string")),
        "number" => Some(Inferred::type_name("number")),
        "true" | "false" => Some(Inferred::type_name("boolean")),
        "regex" => Some(Inferred::type_name("RegExp")),
        "array" => Some(Inferred::type_name("Array")),
        _ => None,
    }
}

/// Longest function body (in lines) whose `return` statements are inspected.
const RETURN_SCAN_MAX_LINES: usize = 400;

/// What the first `return <expr>` of `function` (not of a nested function) evidently returns.
fn infer_return<'t>(parents: &Parents<'t>, function: Node<'t>, body: Node<'t>) -> Option<Inferred> {
    if body.end_position().row - body.start_position().row > RETURN_SCAN_MAX_LINES {
        return None;
    }
    let mut inspected = 0;
    for statement in body.descendants_of_type(&["return_statement"]) {
        let mut owner = parents.parent(statement);
        while let Some(o) = owner {
            if is_function_scope(o.kind()) {
                break;
            }
            owner = parents.parent(o);
        }
        // a `return` of a nested function
        if !same(owner, function) {
            continue;
        }
        inspected += 1;
        if inspected > 6 {
            break;
        }
        let inferred = infer_from_init(statement.named_child(0));
        if inferred.is_some() {
            return inferred;
        }
    }
    None
}

// ─── Reads (shared by extract and classify_site) ─────────────────────────────────────────────────

/// Parents in which an `identifier` child declares or names something rather than refers to a value
/// (TypeScript's `NON_REFERENCE_PARENTS`).
fn is_non_reference_parent(kind: &str) -> bool {
    matches!(
        kind,
        "pair_pattern"
            | "array_pattern"
            | "object_pattern"
            | "rest_pattern"
            | "catch_clause"
            | "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "function_signature"
            | "enum_declaration"
            | "internal_module"
            | "module"
            | "import_alias"
            | "import_clause"
            | "import_require_clause"
            | "import_specifier"
            | "import_statement"
            | "export_specifier"
            | "namespace_import"
            | "namespace_export"
            | "index_signature"
            | "asserts"
            | "type_predicate"
            | "type_query"
            | "nested_identifier"
            | "nested_type_identifier"
            | "jsx_opening_element"
            | "jsx_closing_element"
            | "jsx_self_closing_element"
            | "jsx_namespace_name"
            | "extends_clause"
            | "implements_clause"
            | "labeled_statement"
    )
}

/// Does this identifier stand for a value (as opposed to a name being declared, a label, a type...)?
fn is_reference_position(id: Node<'_>, parent: Node<'_>) -> bool {
    let is = |field: &str| same(parent.child_for_field_name(field), id);
    let kind = parent.kind();
    if is_non_reference_parent(kind) {
        return false;
    }
    match kind {
        "variable_declarator" | "required_parameter" | "optional_parameter" => is("value"),
        "assignment_pattern" | "object_assignment_pattern" => is("right"),
        "arrow_function" => is("body"),
        "for_in_statement" => is("right"),
        "member_expression" => is("object"),
        "pair" => is("value"),
        _ => true,
    }
}

/// The expression `node` is part of when it is a callee or a target: through parentheses and `!`, is it what a
/// call calls, what an assignment or `++` assigns to (a `write`)? Those are sites of their own kinds.
/// `parent` is `node.parent` (TypeScript's default for it; a caller that has it already passes it).
fn is_callee_or_target<'t>(
    parents: &Parents<'t>,
    node: Node<'t>,
    parent: Option<Node<'t>>,
) -> bool {
    let mut top = node;
    let mut holder = parent;
    while let Some(h) = holder {
        if !(h.is("non_null_expression") || h.is("parenthesized_expression")) {
            break;
        }
        top = h;
        holder = parents.parent(top);
    }
    let Some(holder) = holder else {
        return false;
    };
    let is = |field: &str| same(holder.child_for_field_name(field), top);
    match holder.kind() {
        "call_expression" => is("function"),
        "new_expression" => is("constructor"),
        "assignment_expression"
        | "augmented_assignment_expression"
        | "for_in_statement"
        | "assignment_pattern" => is("left"),
        "update_expression" => is("argument"),
        "pair_pattern" => is("value"),
        "array_pattern"
        | "rest_pattern"
        | "jsx_opening_element"
        | "jsx_closing_element"
        | "jsx_self_closing_element" => true,
        _ => false,
    }
}

/// A `read`, syntactically: what is read, of what, and where.
struct ReadShape<'t> {
    name: &'t str,
    /// The receiver of a member access (`a.b` of `a.b.c`); absent for a bare name.
    object: Option<Node<'t>>,
    site: Span,
    /// The parent of a bare name (a scope of its own when it is an arrow function: `x => x`).
    holder: Option<Node<'t>>,
}

/// The member expression a property leaf is the property of, and its receiver.
fn member_of<'t>(parents: &Parents<'t>, leaf: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    if !leaf.is("property_identifier") && !leaf.is("private_property_identifier") {
        return None;
    }
    let member = parents.parent(leaf).filter(|m| m.is("member_expression"))?;
    if !same(member.child_for_field_name("property"), leaf) {
        return None;
    }
    let object = member.child_for_field_name("object")?;
    Some((member, object))
}

/// The read of `object.<leaf>` (`member` is the member expression), unless it is a callee, a target or a type.
/// `non_value` are the members already known to be names in a type or a module path (see
/// `mark_non_value_members`); without it the ancestors are looked at.
fn member_read<'t>(
    parents: &Parents<'t>,
    leaf: Node<'t>,
    member: Node<'t>,
    object: Node<'t>,
    lines: &[&str],
    non_value: Option<&IdSet>,
) -> Option<ReadShape<'t>> {
    if non_value.is_some_and(|non_value| non_value.contains(&member.id())) {
        return None;
    }
    if is_callee_or_target(parents, member, parents.parent(member)) {
        return None;
    }
    // `a.b` of `typeof a.b.c`, of `namespace a.b.c {}` or of `import x = a.b.c`: not a value
    if non_value.is_none() {
        let mut a = parents.parent(member);
        for _ in 0..3 {
            let Some(ancestor) = a else {
                break;
            };
            if ancestor.is("type_query") || ancestor.is("nested_identifier") {
                return None;
            }
            a = parents.parent(ancestor);
        }
    }
    let whole = node_span(member, lines);
    Some(ReadShape {
        name: leaf.text(),
        object: Some(object),
        site: if span_line_count(&whole) <= SITE_MAX_LINES {
            whole
        } else {
            node_span(leaf, lines)
        },
        holder: None,
    })
}

/// The read of the bare name `leaf` (an `identifier` or `shorthand_property_identifier`), unless it is not a value.
fn bare_read<'t>(
    parents: &Parents<'t>,
    leaf: Node<'t>,
    name: &'t str,
    lines: &[&str],
) -> Option<ReadShape<'t>> {
    let parent = parents.parent(leaf)?;
    if !is_reference_position(leaf, parent) || is_callee_or_target(parents, leaf, Some(parent)) {
        return None;
    }
    Some(ReadShape {
        name,
        object: None,
        site: node_span(leaf, lines),
        holder: Some(parent),
    })
}

/// The read `leaf` (an `identifier`, `shorthand_property_identifier`, or the property of a member expression)
/// makes, if any. Purely syntactic: whether the name is local or resolves to a variable is decided elsewhere.
fn read_shape_of<'t>(
    parents: &Parents<'t>,
    leaf: Node<'t>,
    lines: &[&str],
) -> Option<ReadShape<'t>> {
    if leaf.is("identifier") || leaf.is("shorthand_property_identifier") {
        return bare_read(parents, leaf, leaf.text(), lines);
    }
    let (member, object) = member_of(parents, leaf)?;
    member_read(parents, leaf, member, object, lines, None)
}

// ─── Site spans (shared by extract and classify_site) ────────────────────────────────────────────

/// Whole call expression, or only the callee when the call spans more than 10 lines.
fn call_span(call: Node<'_>, callee: Node<'_>, lines: &[&str]) -> Span {
    let whole = node_span(call, lines);
    if span_line_count(&whole) <= SITE_MAX_LINES {
        return whole;
    }
    let callee_span = node_span(callee, lines);
    if span_line_count(&callee_span) <= SITE_MAX_LINES {
        return callee_span;
    }
    let property = if callee.is("member_expression") {
        callee.child_for_field_name("property")
    } else {
        None
    };
    node_span(property.unwrap_or(callee), lines)
}

/// Whole assignment/update expression, or only its target when it spans more than 10 lines.
fn write_span(expr: Node<'_>, target: Node<'_>, lines: &[&str]) -> Span {
    let whole = node_span(expr, lines);
    if span_line_count(&whole) <= SITE_MAX_LINES {
        whole
    } else {
        node_span(target, lines)
    }
}

/// Is this `type_identifier`/nested node the name part of a heritage clause (extends/implements)?
fn heritage_kind<'t>(parents: &Parents<'t>, node: Node<'t>) -> Option<SiteKind> {
    let mut top = node;
    loop {
        let parent = parents.parent(top)?;
        let kind = parent.kind();
        if kind == "nested_type_identifier"
            || (kind == "generic_type" && same(parent.child_for_field_name("name"), top))
        {
            top = parent;
            continue;
        }
        if kind == "intersection_type" && is_alias_intersection(parents, parent) {
            return Some(SiteKind::Extends);
        }
        if !is_heritage_clause(kind) {
            return None;
        }
        return Some(if kind == "implements_clause" {
            SiteKind::Implements
        } else {
            SiteKind::Extends
        });
    }
}

/// The nodes that name a type (`Base`, `ns.Base`, `Base<T>`): what an `extends` site can point at
/// (TypeScript's `TYPE_NAME_NODES`).
fn is_type_name_node(kind: &str) -> bool {
    matches!(
        kind,
        "type_identifier" | "nested_type_identifier" | "generic_type"
    )
}

/// Is this intersection the value of a type alias (`type X = Base & { ... }`, also inside parentheses)? Its named
/// types are what `X` extends, as `interface X extends Base` says; an intersection elsewhere is a type use.
fn is_alias_intersection<'t>(parents: &Parents<'t>, node: Node<'t>) -> bool {
    let mut top = node;
    let mut parent = parents.parent(top);
    while let Some(p) = parent {
        if !(p.is("parenthesized_type") || p.is("intersection_type")) {
            break;
        }
        top = p;
        parent = parents.parent(top);
    }
    parent.is_some_and(|p| {
        p.is("type_alias_declaration") && same(p.child_for_field_name("value"), top)
    })
}

/// Is this `type_identifier` a use of a type parameter (`T` inside `class C<T>`, `<T>(x: T) => …`)?
/// `name` is the node's text unless the caller says otherwise.
fn is_type_parameter_ref<'t>(parents: &Parents<'t>, node: Node<'t>, name: &str) -> bool {
    let mut ancestor = parents.parent(node);
    while let Some(a) = ancestor {
        if let Some(parameters) = a.child_for_field_name("type_parameters") {
            let declares = parameters.named_children().into_iter().any(|p| {
                p.is("type_parameter")
                    && p.child_for_field_name("name")
                        .is_some_and(|n| n.text() == name)
            });
            if declares {
                return true;
            }
        }
        ancestor = parents.parent(a);
    }
    false
}

fn is_declaration_name<'t>(parents: &Parents<'t>, node: Node<'t>) -> bool {
    let Some(parent) = parents.parent(node) else {
        return false;
    };
    let kind = parent.kind();
    if kind == "infer_type" {
        return true;
    }
    is_declaration_parent(kind) && same(parent.child_for_field_name("name"), node)
}

/// JSX tag name -> a callee, for components (capitalised names and member expressions).
fn jsx_component(element: Node<'_>) -> Option<NameParts> {
    let name = element.child_for_field_name("name")?;
    match name.kind() {
        "identifier" => {
            let text = name.text();
            text.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
                .then(|| NameParts {
                    name: text.to_string(),
                    qualifier: Vec::new(),
                })
        }
        "member_expression" => callee_parts(Some(name), 0),
        _ => None,
    }
}

// ─── Test blocks ──────────────────────────────────────────────────────────────────────────────────

/// Functions that open a test or a suite when called with a title (Mocha, Jest, Vitest, node:test, Jasmine).
fn is_test_function(name: &str) -> bool {
    matches!(name, "describe" | "suite" | "context" | "it" | "test")
}

/// Members of those functions: `it.only(...)`, `test.skip(...)`, `describe.each(table)(...)`, `it.skipIf(c)(...)`.
fn is_test_modifier(name: &str) -> bool {
    matches!(
        name,
        "only"
            | "skip"
            | "todo"
            | "concurrent"
            | "sequential"
            | "serial"
            | "shuffle"
            | "fails"
            | "failing"
            | "each"
            | "skipIf"
            | "runIf"
    )
}

/// `describe("A", () => {...})` and friends, as far as the pack cares.
struct TestBlock<'t> {
    /// The title as a path segment; `None` when it is not a plain literal (`describe(Foo.name, ...)`).
    segment: Option<String>,
    /// The callback: the last function among the arguments.
    callback: Option<Node<'t>>,
}

static ESCAPED_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\[nrt]").expect("a valid pattern"));
/// `\\(.)`: JavaScript's `.` stops at a line terminator.
static ESCAPED_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\([^\n\r\u{2028}\u{2029}])").expect("a valid pattern"));
/// `\s+` with JavaScript's `\s`.
static WHITESPACE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+",
    )
    .expect("a valid pattern")
});

/// A title as a symbol path segment: `.` and `#` become `_` (they are path syntax), whitespace is collapsed.
fn title_segment(raw: &str) -> String {
    let spaced = ESCAPED_SPACE_RE.replace_all(raw, " ");
    let unescaped = ESCAPED_RE.replace_all(&spaced, "$1");
    let plain = unescaped.replace(['.', '#'], "_");
    let collapsed = WHITESPACE_RE.replace_all(&plain, " ");
    js_trim(&collapsed).to_string()
}

/// The literal title of a test: a string, or a template without substitutions; `None` otherwise.
fn literal_title(node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    let literal = node.is("string")
        || (node.is("template_string")
            && !node
                .named_children()
                .into_iter()
                .any(|c| c.is("template_substitution")));
    if !literal {
        return None;
    }
    Some(title_segment(string_content(node))).filter(|segment| !segment.is_empty())
}

/// Is `call` a call of a test function (`it("x", fn)`, `describe.only("x", fn)`, `it.each(table)("x %s", fn)`)?
/// The callee is a test function, optionally followed by modifiers, and for the curried forms
/// (`.each(table)(...)`, `.skipIf(c)(...)`) that call itself is the callee.
fn test_block_of(call: Node<'_>) -> Option<TestBlock<'_>> {
    let mut callee = call.child_for_field_name("function");
    if is_kind(callee, "call_expression") {
        callee = callee.and_then(|c| c.child_for_field_name("function"));
    }
    for _ in 0..4 {
        let Some(member) = callee.filter(|c| c.is("member_expression")) else {
            break;
        };
        let property = member.child_for_field_name("property")?;
        if !is_test_modifier(property.text()) {
            return None;
        }
        callee = member.child_for_field_name("object");
    }
    let callee = callee?;
    if !callee.is("identifier") || !is_test_function(callee.text()) {
        return None;
    }
    let args: Vec<Node<'_>> = call
        .child_for_field_name("arguments")?
        .named_children()
        .into_iter()
        .filter(|c| !c.is("comment"))
        .collect();
    let first = *args.first()?;
    let block = TestBlock {
        segment: literal_title(Some(first)),
        callback: args
            .iter()
            .rev()
            .copied()
            .find(|arg| is_function_value(Some(*arg))),
    };
    // A computed title only makes a test block when a callback follows: `test(x)` is any function.
    (block.segment.is_some() || block.callback.is_some()).then_some(block)
}

/// The statements directly inside a compound statement (blocks, `if` branches, loop bodies, `try` parts).
fn child_statements(stmt: Node<'_>) -> Vec<Node<'_>> {
    let fields = |names: &[&str]| -> Vec<Node<'_>> {
        names
            .iter()
            .filter_map(|name| stmt.child_for_field_name(name))
            .collect()
    };
    match stmt.kind() {
        "statement_block" | "else_clause" => stmt
            .named_children()
            .into_iter()
            .filter(|c| !c.is("comment"))
            .collect(),
        "if_statement" => fields(&["consequence", "alternative"]),
        "for_statement" | "for_in_statement" | "while_statement" | "do_statement"
        | "catch_clause" | "finally_clause" => fields(&["body"]),
        "try_statement" => fields(&["body", "handler", "finalizer"]),
        _ => Vec::new(),
    }
}

// ─── The extractor ────────────────────────────────────────────────────────────────────────────────

struct Scope {
    /// Prefix for member paths: `""` at module level, `"NS."` inside a namespace.
    prefix: String,
    parent_path: Option<String>,
}

struct Unwrapped<'t> {
    node: Option<Node<'t>>,
    is_default: bool,
}

/// `export`/`declare`/namespace wrappers stripped: the declaration node inside a statement.
fn unwrap_statement(stmt: Node<'_>) -> Unwrapped<'_> {
    let mut node = Some(stmt);
    let mut is_default = false;
    for _ in 0..4 {
        let Some(current) = node else {
            break;
        };
        match current.kind() {
            "export_statement" => {
                is_default = current.children().into_iter().any(|c| c.is("default"));
                if let Some(declaration) = current.child_for_field_name("declaration") {
                    node = Some(declaration);
                    continue;
                }
                return match current.child_for_field_name("value") {
                    Some(value) => Unwrapped {
                        node: Some(value),
                        is_default: true,
                    },
                    None => Unwrapped {
                        node: None,
                        is_default,
                    },
                };
            }
            "ambient_declaration" => {
                node = current
                    .named_children()
                    .into_iter()
                    .find(|c| !c.is("comment"));
            }
            "expression_statement" => {
                let inner = current.named_child(0);
                if is_kind(inner, "internal_module") || is_kind(inner, "module") {
                    node = inner;
                    continue;
                }
                return Unwrapped {
                    node: None,
                    is_default,
                };
            }
            _ => break,
        }
    }
    Unwrapped { node, is_default }
}

/// The body of an immediately-invoked function expression statement: `(function () {...})()`, `!(() => {...})()`.
fn iife_body(stmt: Node<'_>) -> Option<Node<'_>> {
    if !stmt.is("expression_statement") {
        return None;
    }
    let mut expr = stmt.named_child(0);
    if is_kind(expr, "unary_expression") {
        expr = expr.and_then(|e| e.child_for_field_name("argument"));
    }
    if is_kind(expr, "await_expression") {
        expr = expr.and_then(|e| e.named_child(0));
    }
    while is_kind(expr, "parenthesized_expression") {
        expr = expr.and_then(|e| e.named_child(0));
    }
    let expr = expr.filter(|e| e.is("call_expression"))?;
    let mut function = expr.child_for_field_name("function");
    while is_kind(function, "parenthesized_expression") {
        function = function.and_then(|f| f.named_child(0));
    }
    let function = function.filter(|f| is_function_value_kind(f.kind()))?;
    function
        .child_for_field_name("body")
        .filter(|body| body.is("statement_block"))
}

/// What a declaration's annotation says (`Extractor::declared_type`).
enum Declared {
    /// No annotation, or one `type_name_of` cannot name: TypeScript's `undefined`.
    Undefined,
    /// The annotation names a type parameter in scope: TypeScript's `null`.
    TypeParameter,
    Name(String),
}

impl Declared {
    /// `declared ? undefined : infer()`: the initialiser is looked at when the annotation gave no name.
    fn or_infer(&self, infer: impl FnOnce() -> Option<Inferred>) -> Option<Inferred> {
        match self {
            Declared::Name(name) if !name.is_empty() => None,
            _ => infer(),
        }
    }

    /// The `declared` argument of `make_fact`, once `TypeParameter` has been dealt with.
    fn name(self) -> Option<String> {
        match self {
            Declared::Name(name) => Some(name),
            _ => None,
        }
    }
}

/// What `scope_of` answers: the path of the symbol around a node (`""`: module scope) and its draft.
struct ScopeOf {
    path: String,
    draft: Option<usize>,
}

/// The type of a parameter, kept for `this.f = param` in a constructor.
struct ParamFact {
    type_name: Option<String>,
    init_call: Option<InitCall>,
    init_chain: Option<Vec<String>>,
}

struct Extractor<'a> {
    root: Node<'a>,
    parents: Parents<'a>,
    /// The drafts that are test blocks are the ones with `anchor_only`.
    drafts: Vec<SymbolDraft>,
    sites: Vec<SiteDraft>,
    imports: Vec<ImportBinding>,
    type_facts: Vec<TypeFact>,
    exports: Vec<ExportFact>,
    lines: &'a [&'a str],
    /// Positions in `drafts`.
    draft_index: SpanIndex<usize>,
    draft_by_path: HashMap<String, usize>,
    /// Declarator node id -> the symbol declared by it (so its initialiser's locals get the right scope).
    own_declarators: IdMap<usize>,
    /// Call nodes already consumed as `const x = require(...)` bindings.
    handled: IdSet,
    /// Function-like nodes that own a symbol (their parameters are scoped to it).
    function_nodes: IdSet,
    field_facts: HashSet<String>,
    param_facts: HashMap<String, ParamFact>,
    /// The bare names (`identifier` leaves) and the member expressions that may be reads, in source order
    /// (decided once every fact is known).
    read_names: Vec<Node<'a>>,
    read_members: Vec<Node<'a>>,
    /// Member expressions that are names in a type (`typeof a.b`) or a module path (`namespace a.b`).
    non_value_members: IdSet,
    scopes: LocalScopes<'a>,
}

impl<'a> Extractor<'a> {
    fn new(ctx: &FileContext<'a>) -> Extractor<'a> {
        let root = ctx.tree.root_node();
        Extractor {
            root,
            parents: Parents::of_tree(root),
            drafts: Vec::new(),
            sites: Vec::new(),
            imports: Vec::new(),
            type_facts: Vec::new(),
            exports: Vec::new(),
            lines: ctx.lines,
            draft_index: SpanIndex::new([]),
            draft_by_path: HashMap::new(),
            own_declarators: IdMap::default(),
            handled: IdSet::default(),
            function_nodes: IdSet::default(),
            field_facts: HashSet::new(),
            param_facts: HashMap::new(),
            read_names: Vec::new(),
            read_members: Vec::new(),
            non_value_members: IdSet::default(),
            scopes: LocalScopes::new(),
        }
    }

    fn run(mut self) -> FileFacts {
        let root = self.root;
        self.visit_statements(
            &root.named_children(),
            &Scope {
                prefix: String::new(),
                parent_path: None,
            },
        );
        self.drop_colliding_tests();
        // Facts belong to the real symbol around them: a test block is not a scope of names.
        let real = || {
            self.drafts
                .iter()
                .enumerate()
                .filter(|(_, d)| !d.anchor_only)
        };
        let draft_index = SpanIndex::new(real().map(|(i, d)| (d.range, i)));
        let mut draft_by_path = HashMap::new();
        for (i, draft) in real() {
            draft_by_path.entry(draft.path.clone()).or_insert(i);
        }
        self.draft_index = draft_index;
        self.draft_by_path = draft_by_path;
        self.scan(root);
        FileFacts {
            symbols: self.drafts,
            sites: self.sites,
            imports: self.imports,
            type_facts: self.type_facts,
            exports: self.exports,
            warnings: Vec::new(),
            data: None,
        }
    }

    // ── symbols ────────────────────────────────────────────────────────────────────────────────────

    /// The position of the new draft in `drafts`.
    fn emit(
        &mut self,
        path: impl Into<String>,
        kind: SymbolKind,
        first: Node<'a>,
        last: Node<'a>,
        parent_path: Option<&str>,
    ) -> usize {
        let mut draft = SymbolDraft::new(path, kind, span_between(first, last, self.lines));
        draft.parent_path = parent_path.map(str::to_string);
        self.drafts.push(draft);
        self.drafts.len() - 1
    }

    // ── test blocks ────────────────────────────────────────────────────────────────────────────────

    /// `stmt` as a test block (`describe(...)`, `it(...)`), or a compound statement with some inside: emits the
    /// symbols and reports whether the statement held any test call (then it is not a declaration).
    fn nested_test(&mut self, stmt: Node<'a>, parent_path: Option<&str>, depth: usize) -> bool {
        if depth > 24 {
            return false;
        }
        if stmt.is("expression_statement") {
            let call = stmt.named_child(0).filter(|c| c.is("call_expression"));
            let Some(block) = call.and_then(test_block_of) else {
                return false;
            };
            self.test_block(stmt, &block, parent_path, depth);
            return true;
        }
        let mut found = false;
        for child in child_statements(stmt) {
            if self.nested_test(child, parent_path, depth + 1) {
                found = true;
            }
        }
        found
    }

    fn test_block(
        &mut self,
        range: Node<'a>,
        block: &TestBlock<'a>,
        parent_path: Option<&str>,
        depth: usize,
    ) {
        let own_path = block.segment.as_ref().map(|segment| match parent_path {
            None => segment.clone(),
            Some(parent) => format!("{parent}.{segment}"),
        });
        if let Some(path) = &own_path {
            let draft = self.emit(
                path.as_str(),
                SymbolKind::Function,
                range,
                range,
                parent_path,
            );
            self.drafts[draft].anchor_only = true;
        }
        let path = own_path.as_deref().or(parent_path);
        let Some(body) = block.callback.and_then(|c| c.child_for_field_name("body")) else {
            return;
        };
        if body.is("call_expression") {
            // `describe("x", () => it("y", () => {}))`
            if let Some(inner) = test_block_of(body) {
                self.test_block(body, &inner, path, depth + 1);
            }
        } else {
            for stmt in child_statements(body) {
                self.nested_test(stmt, path, depth + 1);
            }
        }
    }

    /// Test blocks whose path is a real symbol's are dropped, with everything inside them: the framework numbers
    /// duplicate paths in source order, and a `describe("build")` above `function build` would turn the function
    /// into `build~2`.
    fn drop_colliding_tests(&mut self) {
        if !self.drafts.iter().any(|draft| draft.anchor_only) {
            return;
        }
        let real: HashSet<String> = self
            .drafts
            .iter()
            .filter(|draft| !draft.anchor_only)
            .map(|draft| draft.path.clone())
            .collect();
        let mut dropped: HashSet<String> = HashSet::new();
        // Where each draft is after the drop (`own_declarators` holds positions).
        let mut moved: Vec<usize> = Vec::with_capacity(self.drafts.len());
        let mut kept: Vec<SymbolDraft> = Vec::with_capacity(self.drafts.len());
        for draft in std::mem::take(&mut self.drafts) {
            moved.push(kept.len());
            if draft.anchor_only
                && (real.contains(&draft.path)
                    || draft
                        .parent_path
                        .as_ref()
                        .is_some_and(|parent| dropped.contains(parent)))
            {
                dropped.insert(draft.path);
                continue;
            }
            kept.push(draft);
        }
        self.drafts = kept;
        for draft in self.own_declarators.values_mut() {
            *draft = moved[*draft];
        }
    }

    fn visit_statements(&mut self, stmts: &[Node<'a>], scope: &Scope) {
        // Names that have an implementation, to recognise overload signatures.
        let mut implemented: HashSet<&'a str> = HashSet::new();
        for stmt in stmts {
            let Some(node) = unwrap_statement(*stmt).node else {
                continue;
            };
            if node.is("function_declaration") || node.is("generator_function_declaration") {
                if let Some(name) = node.child_for_field_name("name") {
                    implemented.insert(name.text());
                }
            }
        }
        for stmt in stmts {
            self.visit_statement(*stmt, scope, &implemented);
        }
    }

    fn visit_statement(&mut self, stmt: Node<'a>, scope: &Scope, implemented: &HashSet<&'a str>) {
        if stmt.is("import_statement") {
            self.import_statement(stmt);
            return;
        }
        if stmt.is("comment") {
            return;
        }
        // `(function () { ... })();` and friends: the definitions inside are the module's (legacy JS, UMD).
        if let Some(iife) = iife_body(stmt) {
            if let Some(function) = self.parents.parent(iife) {
                self.scopes.mark_symbol_scope(function);
            }
            self.visit_statements(&iife.named_children(), scope);
            return;
        }
        if scope.prefix.is_empty() && self.nested_test(stmt, None, 0) {
            return;
        }
        let unwrapped = unwrap_statement(stmt);
        if stmt.is("export_statement") {
            self.export_statement(stmt, &unwrapped);
        }
        let Some(node) = unwrapped.node else {
            return;
        };
        let prefix = scope.prefix.as_str();
        let parent = scope.parent_path.as_deref();

        match node.kind() {
            "class_declaration" | "abstract_class_declaration" => {
                if let Some(name) = node.child_for_field_name("name") {
                    self.class_symbol(stmt, node, format!("{prefix}{}", name.text()), parent);
                }
            }
            "class" => {
                if unwrapped.is_default {
                    self.class_symbol(stmt, node, format!("{prefix}default"), parent);
                }
            }
            "interface_declaration" => {
                let Some(name) = node.child_for_field_name("name") else {
                    return;
                };
                let path = format!("{prefix}{}", name.text());
                self.emit(path.as_str(), SymbolKind::Interface, stmt, stmt, parent);
                if let Some(body) = node.child_for_field_name("body") {
                    self.interface_body(body, &path);
                }
            }
            "type_alias_declaration" => {
                let Some(name) = node.child_for_field_name("name") else {
                    return;
                };
                let path = format!("{prefix}{}", name.text());
                self.emit(path.as_str(), SymbolKind::Type, stmt, stmt, parent);
                // `type X = { a: T }` and `type X = A & { a: T }` hold fields like an interface.
                for literal in object_types_of(node.child_for_field_name("value")) {
                    self.interface_body(literal, &path);
                }
            }
            "enum_declaration" => {
                if let Some(name) = node.child_for_field_name("name") {
                    let path = format!("{prefix}{}", name.text());
                    self.emit(path, SymbolKind::Enum, stmt, stmt, parent);
                }
            }
            "function_declaration" | "generator_function_declaration" => {
                let Some(name) = node.child_for_field_name("name") else {
                    return;
                };
                let path = format!("{prefix}{}", name.text());
                self.emit(path.as_str(), SymbolKind::Function, stmt, stmt, parent);
                self.function_like(node, &path);
            }
            "function_signature" => {
                let Some(name) = node.child_for_field_name("name") else {
                    return;
                };
                // an overload of a function implemented below
                if implemented.contains(name.text()) {
                    return;
                }
                let path = format!("{prefix}{}", name.text());
                self.emit(path.as_str(), SymbolKind::Function, stmt, stmt, parent);
                self.function_like(node, &path);
            }
            "lexical_declaration" | "variable_declaration" => self.declarators(stmt, node, scope),
            "internal_module" | "module" => self.namespace_symbol(stmt, node, scope),
            "statement_block" => {
                // `declare global { ... }`: its declarations are the globals of this scope.
                if stmt.is("ambient_declaration") {
                    self.visit_statements(&node.named_children(), scope);
                }
            }
            _ => {
                if unwrapped.is_default {
                    self.default_value(stmt, node, scope);
                }
            }
        }
    }

    fn class_symbol(
        &mut self,
        outer: Node<'a>,
        cls: Node<'a>,
        path: String,
        parent_path: Option<&str>,
    ) {
        self.emit(path.as_str(), SymbolKind::Class, outer, outer, parent_path);
        if let Some(body) = cls.child_for_field_name("body") {
            self.class_body(body, &path);
        }
    }

    fn class_body(&mut self, body: Node<'a>, class_path: &str) {
        let members = body.named_children();
        let mut implemented: HashSet<String> = HashSet::new();
        for member in &members {
            if !member.is("method_definition") {
                continue;
            }
            if let Some(name) = member_name(member.child_for_field_name("name")) {
                implemented.insert(name);
            }
        }
        // In the TypeScript grammar the decorators of a method are siblings that precede it.
        let mut first_decorator: Option<Node<'a>> = None;
        for member in members {
            if member.is("decorator") {
                first_decorator.get_or_insert(member);
                continue;
            }
            if member.is("comment") {
                continue;
            }
            let first = first_decorator.take().unwrap_or(member);
            match member.kind() {
                "method_definition" | "abstract_method_signature" | "method_signature" => {
                    let Some(name) = member_name(member.child_for_field_name("name")) else {
                        continue;
                    };
                    // overload signature
                    if member.is("method_signature") && implemented.contains(&name) {
                        continue;
                    }
                    let path = format!("{class_path}.{name}");
                    self.emit(
                        path.as_str(),
                        SymbolKind::Method,
                        first,
                        member,
                        Some(class_path),
                    );
                    self.function_like(member, &path);
                }
                "public_field_definition" => {
                    let Some(name) = member_name(member.child_for_field_name("name")) else {
                        continue;
                    };
                    let path = format!("{class_path}.{name}");
                    if let Some(function) = function_value(member.child_for_field_name("value")) {
                        self.emit(
                            path.as_str(),
                            SymbolKind::Method,
                            first,
                            member,
                            Some(class_path),
                        );
                        self.function_like(function, &path);
                    } else {
                        self.emit(path, SymbolKind::Variable, first, member, Some(class_path));
                        self.declared_field_fact(
                            class_path,
                            &name,
                            member.child_for_field_name("type"),
                            member.child_for_field_name("value"),
                        );
                    }
                }
                // static blocks, index signatures
                _ => {}
            }
        }
    }

    fn interface_body(&mut self, body: Node<'a>, path: &str) {
        for member in body.named_children() {
            if !member.is("method_signature") && !member.is("property_signature") {
                continue;
            }
            let Some(name) = member_name(member.child_for_field_name("name")) else {
                continue;
            };
            let member_path = format!("{path}.{name}");
            if member.is("method_signature") {
                self.emit(
                    member_path.as_str(),
                    SymbolKind::Method,
                    member,
                    member,
                    Some(path),
                );
                self.function_like(member, &member_path);
            } else {
                self.emit(
                    member_path,
                    SymbolKind::Variable,
                    member,
                    member,
                    Some(path),
                );
                self.declared_field_fact(path, &name, member.child_for_field_name("type"), None);
            }
        }
    }

    fn namespace_symbol(&mut self, outer: Node<'a>, module: Node<'a>, scope: &Scope) {
        let Some(name_node) = module.child_for_field_name("name") else {
            return;
        };
        if name_node.is("string") {
            // `declare module "x" { ... }`: an ambient module has no addressable name (it is a file path), so its
            // declarations are listed as this scope's own.
            if let Some(ambient) = module.child_for_field_name("body") {
                self.visit_statements(&ambient.named_children(), scope);
            }
            return;
        }
        let path = format!("{}{}", scope.prefix, without_whitespace(name_node.text()));
        self.emit(
            path.as_str(),
            SymbolKind::Other,
            outer,
            outer,
            scope.parent_path.as_deref(),
        );
        if let Some(body) = module.child_for_field_name("body") {
            self.visit_statements(
                &body.named_children(),
                &Scope {
                    prefix: format!("{path}."),
                    parent_path: Some(path),
                },
            );
        }
    }

    /// `const/let/var` declarators (one symbol each; the statement's range is split between them).
    fn declarators(&mut self, outer: Node<'a>, declaration: Node<'a>, scope: &Scope) {
        let list: Vec<Node<'a>> = declaration
            .named_children()
            .into_iter()
            .filter(|c| c.is("variable_declarator"))
            .collect();
        let parent = scope.parent_path.as_deref();
        for (i, declarator) in list.iter().copied().enumerate() {
            // `const x = require("./x")` and `const { x } = await import("./x")` bind imports; they define no x.
            if module_call_of(declarator.child_for_field_name("value")).is_some() {
                continue;
            }
            let first = if i == 0 { outer } else { declarator };
            let last = if i == list.len() - 1 {
                outer
            } else {
                declarator
            };
            let Some(name_node) = declarator.child_for_field_name("name") else {
                continue;
            };
            if !name_node.is("identifier") {
                for name in pattern_names(name_node) {
                    let path = format!("{}{name}", scope.prefix);
                    self.emit(path, SymbolKind::Variable, first, last, parent);
                }
                continue;
            }
            let path = format!("{}{}", scope.prefix, name_node.text());
            let value = unwrap_value(declarator.child_for_field_name("value"));
            if let Some(function) = function_value(value) {
                let draft = self.emit(path.as_str(), SymbolKind::Function, first, last, parent);
                self.own_declarators.insert(declarator.id(), draft);
                self.function_like(function, &path);
            } else if let Some(class) = value.filter(|v| v.is("class")) {
                let draft = self.emit(path.as_str(), SymbolKind::Class, first, last, parent);
                self.own_declarators.insert(declarator.id(), draft);
                if let Some(body) = class.child_for_field_name("body") {
                    self.class_body(body, &path);
                }
            } else {
                let draft = self.emit(path.as_str(), SymbolKind::Variable, first, last, parent);
                self.own_declarators.insert(declarator.id(), draft);
                if let Some(object) = value.filter(|v| v.is("object")) {
                    self.object_members(object, &path);
                }
            }
        }
    }

    /// Methods and function-valued properties of an object literal that initialises a top-level const.
    fn object_members(&mut self, object: Node<'a>, path: &str) {
        for member in object.named_children() {
            if member.is("method_definition") {
                let Some(name) = member_name(member.child_for_field_name("name")) else {
                    continue;
                };
                let member_path = format!("{path}.{name}");
                self.emit(
                    member_path.as_str(),
                    SymbolKind::Method,
                    member,
                    member,
                    Some(path),
                );
                self.function_like(member, &member_path);
            } else if member.is("pair") {
                let name = member_name(member.child_for_field_name("key"));
                let function = function_value(member.child_for_field_name("value"));
                let (Some(name), Some(function)) = (name, function) else {
                    continue;
                };
                let member_path = format!("{path}.{name}");
                self.emit(
                    member_path.as_str(),
                    SymbolKind::Method,
                    member,
                    member,
                    Some(path),
                );
                self.function_like(function, &member_path);
            }
        }
    }

    /// `export default <expression>` of something that is not a named declaration.
    fn default_value(&mut self, outer: Node<'a>, value: Node<'a>, scope: &Scope) {
        // `export default foo`: an alias, see export_statement
        let Some(v) = unwrap_value(Some(value)).filter(|v| !v.is("identifier")) else {
            return;
        };
        let path = format!("{}default", scope.prefix);
        let parent = scope.parent_path.as_deref();
        if is_function_value(Some(v)) {
            self.emit(path.as_str(), SymbolKind::Function, outer, outer, parent);
            self.function_like(v, &path);
        } else if v.is("class") {
            self.emit(path.as_str(), SymbolKind::Class, outer, outer, parent);
            if let Some(body) = v.child_for_field_name("body") {
                self.class_body(body, &path);
            }
        } else {
            self.emit(path.as_str(), SymbolKind::Variable, outer, outer, parent);
            if v.is("object") {
                self.object_members(v, &path);
            }
        }
    }

    /// Return-type fact of a function-like node and its nested function declarations.
    fn function_like(&mut self, function: Node<'a>, path: &str) {
        self.function_nodes.insert(function.id());
        let return_type = function.child_for_field_name("return_type");
        let declared = match self.declared_type(return_type, true) {
            Declared::Name(name) if name != "void" && name != "undefined" => Some(name),
            _ => None,
        };
        let body = function.child_for_field_name("body");
        // Without a declared return type a function returns what its body shows: `() => new Widget()`,
        // `getPool() { return this.pool; }`.
        let mut inferred = None;
        if let (None, Some(body)) = (return_type, body) {
            inferred = if body.is("statement_block") {
                infer_return(&self.parents, function, body)
            } else {
                infer_from_init(Some(body))
            };
        }
        let fact = make_fact(
            path,
            last_segment(path),
            TypeFactKind::Return,
            declared,
            inferred,
        );
        self.type_facts.extend(fact);
        let Some(body) = body.filter(|body| body.is("statement_block")) else {
            return;
        };
        for stmt in body.named_children() {
            if stmt.is("lexical_declaration") || stmt.is("variable_declaration") {
                self.nested_function_values(stmt, path);
                continue;
            }
            if !stmt.is("function_declaration") && !stmt.is("generator_function_declaration") {
                continue;
            }
            let Some(name) = stmt.child_for_field_name("name") else {
                continue;
            };
            let nested = format!("{path}.{}", name.text());
            self.emit(
                nested.as_str(),
                SymbolKind::Function,
                stmt,
                stmt,
                Some(path),
            );
            self.function_like(stmt, &nested);
        }
    }

    /// `const patch = (n) => { ... }` in a function body: a nested function like a declaration (`outer.patch`).
    /// Closure-style code keeps its whole logic in these (vue's renderer: `patch`, `patchChildren`, ... inside
    /// `baseCreateRenderer`). Other locals are not symbols.
    fn nested_function_values(&mut self, declaration: Node<'a>, path: &str) {
        let list: Vec<Node<'a>> = declaration
            .named_children()
            .into_iter()
            .filter(|c| c.is("variable_declarator"))
            .collect();
        for (i, declarator) in list.iter().copied().enumerate() {
            let name = declarator.child_for_field_name("name");
            let function = function_value(unwrap_value(declarator.child_for_field_name("value")));
            let (Some(name), Some(function)) = (name.filter(|n| n.is("identifier")), function)
            else {
                continue;
            };
            let nested = format!("{path}.{}", name.text());
            let first = if i == 0 { declaration } else { declarator };
            let last = if i == list.len() - 1 {
                declaration
            } else {
                declarator
            };
            let draft = self.emit(
                nested.as_str(),
                SymbolKind::Function,
                first,
                last,
                Some(path),
            );
            self.own_declarators.insert(declarator.id(), draft);
            self.function_like(function, &nested);
        }
    }

    /// `type_name_of` for a declaration's annotation. `TypeParameter`: the annotation names a type parameter in
    /// scope (`x: T`), which says nothing about x and must not be replaced by a guess from the initialiser.
    fn declared_type(&self, annotation: Option<Node<'a>>, unwrap_promise: bool) -> Declared {
        let (Some(name), Some(annotation)) =
            (type_name_of(annotation, unwrap_promise, 0), annotation)
        else {
            return Declared::Undefined;
        };
        let first = name.split('.').next().unwrap_or("");
        if is_type_parameter_ref(&self.parents, annotation, first) {
            Declared::TypeParameter
        } else {
            Declared::Name(name)
        }
    }

    fn declared_field_fact(
        &mut self,
        class_path: &str,
        name: &str,
        annotation: Option<Node<'a>>,
        init: Option<Node<'a>>,
    ) {
        let declared = self.declared_type(annotation, false);
        if matches!(declared, Declared::TypeParameter) {
            return;
        }
        let inferred = declared.or_infer(|| infer_from_init(init));
        let Some(fact) = make_fact(
            class_path,
            name,
            TypeFactKind::Field,
            declared.name(),
            inferred,
        ) else {
            return;
        };
        self.type_facts.push(fact);
        self.field_facts.insert(format!("{class_path}\0{name}"));
    }

    // ── imports and exports (statement level) ──────────────────────────────────────────────────────

    fn import_statement(&mut self, stmt: Node<'a>) {
        let type_only = is_type_statement(Some(stmt));
        let named = stmt.named_children();
        if let Some(require) = named.iter().find(|c| c.is("import_require_clause")) {
            let id = require.named_child(0);
            let source = require.child_for_field_name("source");
            if let (Some(id), Some(source)) = (id, source) {
                self.imports.push(ImportBinding {
                    local_name: id.text().to_string(),
                    module: string_content(source).to_string(),
                    imported_name: None,
                    site: node_span(*require, self.lines),
                    implicit: false,
                    type_only,
                });
            }
            return;
        }
        let Some(source) = stmt.child_for_field_name("source") else {
            return;
        };
        let module = string_content(source);
        let Some(clause) = named.iter().find(|c| c.is("import_clause")) else {
            self.sites.push(SiteDraft::new(
                SiteKind::Import,
                module,
                Vec::new(),
                node_span(stmt, self.lines),
            ));
            return;
        };
        for part in clause.named_children() {
            match part.kind() {
                "identifier" => self.imports.push(ImportBinding {
                    local_name: part.text().to_string(),
                    module: module.to_string(),
                    imported_name: Some("default".to_string()),
                    site: node_span(part, self.lines),
                    implicit: false,
                    type_only,
                }),
                "namespace_import" => {
                    if let Some(id) = part.named_child(0) {
                        self.imports.push(ImportBinding {
                            local_name: id.text().to_string(),
                            module: module.to_string(),
                            imported_name: None,
                            site: node_span(part, self.lines),
                            implicit: false,
                            type_only,
                        });
                    }
                }
                "named_imports" => {
                    for spec in part.named_children() {
                        if !spec.is("import_specifier") {
                            continue;
                        }
                        let alias = spec.child_for_field_name("alias");
                        let Some(name) = spec.child_for_field_name("name") else {
                            continue;
                        };
                        self.imports.push(ImportBinding {
                            local_name: alias.unwrap_or(name).text().to_string(),
                            module: module.to_string(),
                            imported_name: Some(name.text().to_string()),
                            site: node_span(spec, self.lines),
                            implicit: false,
                            type_only: type_only || is_type_specifier(spec),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn export_statement(&mut self, stmt: Node<'a>, unwrapped: &Unwrapped<'a>) {
        let source = stmt.child_for_field_name("source");
        let named = stmt.named_children();
        let clause = named.iter().find(|c| c.is("export_clause"));
        if let Some(source) = source {
            let module = string_content(source);
            let namespace_export = named.iter().find(|c| c.is("namespace_export"));
            let type_only = is_type_statement(Some(stmt));
            if let Some(clause) = clause {
                for spec in clause.named_children() {
                    if !spec.is("export_specifier") {
                        continue;
                    }
                    let alias = spec.child_for_field_name("alias");
                    let Some(name) = spec.child_for_field_name("name") else {
                        continue;
                    };
                    self.exports.push(ExportFact {
                        name: alias.unwrap_or(name).text().to_string(),
                        local_name: None,
                        module: Some(module.to_string()),
                        imported_name: Some(name.text().to_string()),
                        site: Some(node_span(spec, self.lines)),
                        type_only: type_only || is_type_specifier(spec),
                    });
                }
            } else if let Some(namespace_export) = namespace_export {
                if let Some(id) = namespace_export.named_child(0) {
                    self.exports.push(ExportFact {
                        name: id.text().to_string(),
                        local_name: None,
                        module: Some(module.to_string()),
                        imported_name: None,
                        site: Some(node_span(stmt, self.lines)),
                        type_only,
                    });
                }
            } else {
                self.exports.push(ExportFact {
                    name: "*".to_string(),
                    local_name: None,
                    module: Some(module.to_string()),
                    imported_name: None,
                    site: Some(node_span(stmt, self.lines)),
                    type_only,
                });
            }
            return;
        }
        if let Some(clause) = clause {
            for spec in clause.named_children() {
                if !spec.is("export_specifier") {
                    continue;
                }
                let alias = spec.child_for_field_name("alias");
                // `export { X }` too: an imported `X` is exported only by such a clause
                let Some(name) = spec.child_for_field_name("name") else {
                    continue;
                };
                self.exports.push(ExportFact {
                    name: alias.unwrap_or(name).text().to_string(),
                    local_name: Some(name.text().to_string()),
                    type_only: is_type_statement(Some(stmt)) || is_type_specifier(spec),
                    ..ExportFact::default()
                });
            }
            return;
        }
        if let (true, Some(node)) = (unwrapped.is_default, unwrapped.node) {
            let local_name = match node.child_for_field_name("name") {
                Some(named) if !node.is("class") => Some(named.text()),
                _ if node.is("identifier") => Some(node.text()),
                _ => None,
            };
            if let Some(local_name) = local_name {
                self.exports.push(ExportFact {
                    name: "default".to_string(),
                    local_name: Some(local_name.to_string()),
                    ..ExportFact::default()
                });
            }
        }
    }

    // ── the flat scan: sites, bindings from require(), parameter and local facts ───────────────────

    fn scan(&mut self, root: Node<'a>) {
        let mut assignments: Vec<Node<'a>> = Vec::new();
        for n in root.descendants_of_type(&SCAN_TYPES) {
            match n.kind() {
                "variable_declarator" => self.on_declarator(n),
                "call_expression" => self.on_call(n),
                "new_expression" => self.on_new(n),
                "assignment_expression" => {
                    self.on_assignment(n);
                    assignments.push(n);
                }
                "augmented_assignment_expression" => self.on_assignment(n),
                "update_expression" => self.on_update(n),
                "extends_clause" => {
                    for value in n.children_for_field_name("value") {
                        self.heritage(SiteKind::Extends, value);
                    }
                }
                "implements_clause" => {
                    for implemented in n.named_children() {
                        if !implemented.is("comment") {
                            self.heritage(SiteKind::Implements, implemented);
                        }
                    }
                }
                "extends_type_clause" => {
                    for extended in n.children_for_field_name("type") {
                        self.heritage(SiteKind::Extends, extended);
                    }
                }
                "intersection_type" => {
                    if is_alias_intersection(&self.parents, n) {
                        for part in n.named_children() {
                            if is_type_name_node(part.kind()) {
                                self.heritage(SiteKind::Extends, part);
                            }
                        }
                    }
                }
                "type_identifier" | "nested_type_identifier" => self.on_type_ref(n),
                "jsx_opening_element" | "jsx_self_closing_element" => self.on_jsx(n),
                "required_parameter" | "optional_parameter" => self.on_parameter(n),
                "variable_declaration" => self.scopes.note_var(n),
                "type_query" | "nested_identifier" => self.mark_non_value_members(n),
                "identifier" | "shorthand_property_identifier" => self.read_names.push(n),
                "member_expression" => self.read_members.push(n),
                _ => {}
            }
        }
        for assignment in assignments {
            self.on_constructor_assignment(assignment);
        }
        self.on_reads();
    }

    // ── reads ──────────────────────────────────────────────────────────────────────────────────────

    /// `a.b` of `typeof a.b.c`, `namespace a.b.c {}` and `import x = a.b.c`: the tree has member expressions for
    /// them, and they are not reads of `a`.
    fn mark_non_value_members(&mut self, n: Node<'a>) {
        let mut cur = if n.is("type_query") {
            n.named_child(0)
        } else {
            n.child_for_field_name("object")
        };
        for _ in 0..32 {
            let Some(node) = cur else {
                break;
            };
            match node.kind() {
                "member_expression" => {
                    self.non_value_members.insert(node.id());
                    cur = node.child_for_field_name("object");
                }
                // `typeof a.b<string>`
                "instantiation_expression" | "non_null_expression" => cur = node.named_child(0),
                _ => break,
            }
        }
    }

    fn on_reads(&mut self) {
        if self.read_names.is_empty() && self.read_members.is_empty() {
            return;
        }
        // What the file declares or imports: a bare name can only be a variable read when it is one of these.
        let mut bare: HashSet<&str> = HashSet::new();
        let mut roots: HashSet<&str> = HashSet::new();
        let mut nested_functions: HashSet<&str> = HashSet::new();
        for draft in &self.drafts {
            if draft.anchor_only {
                continue;
            }
            let name = last_segment(&draft.path);
            roots.insert(name);
            // a variable, or a class, enum or function used as a value (a callback, `x instanceof C`)
            if matches!(
                draft.kind,
                SymbolKind::Variable | SymbolKind::Class | SymbolKind::Enum | SymbolKind::Function
            ) {
                bare.insert(name);
            }
            // functions nested in functions: bound locally, a value use is still theirs (`SiteDraft.local`)
            if draft.kind == SymbolKind::Function && draft.parent_path.is_some() {
                nested_functions.insert(name);
            }
        }
        for binding in &self.imports {
            bare.insert(&binding.local_name);
            roots.insert(&binding.local_name);
        }
        // Locals and parameters with a type fact, by name (their members can be resolved): where each is visible.
        struct Typed {
            always: bool,
            spans: Vec<(Span, ())>,
            index: Option<SpanIndex<()>>,
        }
        let mut typed: HashMap<&str, Typed> = HashMap::new();
        for fact in &self.type_facts {
            if fact.kind != TypeFactKind::Local && fact.kind != TypeFactKind::Param {
                continue;
            }
            let entry = typed.entry(&fact.name).or_insert(Typed {
                always: false,
                spans: Vec::new(),
                index: None,
            });
            match fact.visible_in {
                Some(span) => entry.spans.push((span, ())),
                None => entry.always = true,
            }
        }
        let has_fact = |typed: &mut HashMap<&str, Typed>, name: &str, site: &Span| -> bool {
            let Some(entry) = typed.get_mut(name) else {
                return false;
            };
            if entry.always {
                return true;
            }
            // minified code has thousands of locals called `a`
            let spans = &entry.spans;
            entry
                .index
                .get_or_insert_with(|| SpanIndex::new(spans.iter().copied()))
                .innermost(site.start_line, site.start_col)
                .is_some()
        };
        // Cheapest tests first: most names are locals.
        let mut reads: Vec<(usize, SiteDraft)> = Vec::new();
        if !bare.is_empty() {
            for leaf in &self.read_names {
                let name = leaf.text();
                if !bare.contains(name) {
                    continue;
                }
                let Some(shape) = bare_read(&self.parents, *leaf, name, self.lines) else {
                    continue;
                };
                let bound = self.scopes.is_bound(&self.parents, name, shape.holder);
                if bound && !nested_functions.contains(name) {
                    continue;
                }
                let mut site = SiteDraft::new(SiteKind::Read, name, Vec::new(), shape.site);
                site.local = bound;
                reads.push((leaf.start_index(), site));
            }
        }
        for member in &self.read_members {
            let leaf = member.child_for_field_name("property");
            let object = member.child_for_field_name("object");
            let (Some(leaf), Some(object)) = (leaf, object) else {
                continue;
            };
            let Some(chain) = chain_of(Some(object), 0) else {
                continue;
            };
            let root = chain[0].as_str();
            let called = root.ends_with("()");
            let root_name = if called {
                &root[..root.len() - 2]
            } else {
                root
            };
            let special = root == "this" || root == "super" || root.starts_with(':');
            // a receiver that is neither declared in the file nor a local with a known type resolves to nothing
            if !special && !roots.contains(root_name) && !typed.contains_key(root_name) {
                continue;
            }
            let Some(shape) = member_read(
                &self.parents,
                leaf,
                *member,
                object,
                self.lines,
                Some(&self.non_value_members),
            ) else {
                continue;
            };
            let ok = special
                || if self
                    .scopes
                    .is_bound(&self.parents, root_name, self.parents.parent(*member))
                {
                    !called && has_fact(&mut typed, root_name, &shape.site)
                } else {
                    roots.contains(root_name)
                };
            if ok {
                let name = shape.name;
                let site = shape.site;
                reads.push((
                    leaf.start_index(),
                    SiteDraft::new(SiteKind::Read, name, chain, site),
                ));
            }
        }
        // in source order, by the name being read (an outer member expression starts before its inner ones)
        reads.sort_by_key(|(at, _)| *at);
        self.sites.extend(reads.into_iter().map(|(_, site)| site));
    }

    fn push_site(&mut self, kind: SiteKind, parts: NameParts, site: Span) {
        self.sites
            .push(SiteDraft::new(kind, parts.name, parts.qualifier, site));
    }

    /// `this.sites.at(-1)!.local = true`.
    fn mark_last_local(&mut self) {
        if let Some(last) = self.sites.last_mut() {
            last.local = true;
        }
    }

    /// `this.scopes.isBound(node, node.text)`.
    fn is_bound(&mut self, node: Node<'a>) -> bool {
        self.scopes
            .is_bound(&self.parents, node.text(), self.parents.parent(node))
    }

    fn on_call(&mut self, n: Node<'a>) {
        if self.handled.contains(&n.id()) {
            return;
        }
        let Some(function) = n.child_for_field_name("function") else {
            return;
        };
        if function.is("import") || (function.is("identifier") && function.text() == "require") {
            let arguments = n.child_for_field_name("arguments");
            let arg = arguments.and_then(|a| a.named_child(0));
            if let Some(arg) = arg.filter(|arg| {
                arg.is("string") && arguments.is_some_and(|a| a.named_child_count() == 1)
            }) {
                self.sites.push(SiteDraft::new(
                    SiteKind::Import,
                    string_content(arg),
                    Vec::new(),
                    node_span(n, self.lines),
                ));
            }
            return;
        }
        let Some(mut parts) = callee_parts(Some(function), 0) else {
            return;
        };
        let alias = if function.is("identifier") {
            own_name_of(&self.parents, function)
        } else {
            None
        };
        let aliased = alias.is_some();
        if let Some(alias) = alias {
            parts.name = alias.to_string();
        }
        self.push_site(SiteKind::Call, parts, call_span(n, function, self.lines));
        if !aliased && function.is("identifier") && self.is_bound(function) {
            self.mark_last_local();
        }
    }

    fn on_new(&mut self, n: Node<'a>) {
        let constructor = n.child_for_field_name("constructor");
        let (Some(mut parts), Some(constructor)) = (callee_parts(constructor, 0), constructor)
        else {
            return;
        };
        if constructor.is("identifier") {
            if let Some(alias) = own_name_of(&self.parents, constructor) {
                parts.name = alias.to_string();
            }
        }
        self.push_site(SiteKind::Call, parts, call_span(n, constructor, self.lines));
    }

    fn on_assignment(&mut self, n: Node<'a>) {
        let left = n.child_for_field_name("left");
        let (Some(parts), Some(left)) = (callee_parts(left, 0), left) else {
            return;
        };
        self.push_site(SiteKind::Write, parts, write_span(n, left, self.lines));
        if left.is("identifier") && self.is_bound(left) {
            self.mark_last_local();
        }
    }

    fn on_update(&mut self, n: Node<'a>) {
        let argument = n.child_for_field_name("argument");
        let (Some(parts), Some(argument)) = (callee_parts(argument, 0), argument) else {
            return;
        };
        self.push_site(SiteKind::Write, parts, write_span(n, argument, self.lines));
        if argument.is("identifier") && self.is_bound(argument) {
            self.mark_last_local();
        }
    }

    fn heritage(&mut self, kind: SiteKind, node: Node<'a>) {
        if let Some((parts, site_node)) = type_ref_parts(Some(node)) {
            self.push_site(kind, parts, node_span(site_node, self.lines));
        }
    }

    fn on_type_ref(&mut self, n: Node<'a>) {
        if n.is("type_identifier") {
            // reported as the qualified name
            if is_kind(self.parents.parent(n), "nested_type_identifier") {
                return;
            }
            if is_declaration_name(&self.parents, n)
                || is_type_parameter_ref(&self.parents, n, n.text())
            {
                return;
            }
        }
        if heritage_kind(&self.parents, n).is_some() {
            return;
        }
        if let Some((parts, _)) = type_ref_parts(Some(n)) {
            self.push_site(SiteKind::TypeRef, parts, node_span(n, self.lines));
        }
    }

    fn on_jsx(&mut self, n: Node<'a>) {
        let Some(parts) = jsx_component(n) else {
            return;
        };
        let whole = node_span(n, self.lines);
        let site = match n.child_for_field_name("name") {
            Some(name) if span_line_count(&whole) > SITE_MAX_LINES => node_span(name, self.lines),
            _ => whole,
        };
        self.push_site(SiteKind::Call, parts, site);
    }

    /// The symbol path a declaration at `node` belongs to (module scope: "").
    fn scope_of(&self, node: Node<'a>, own_declarator: Option<Node<'a>>) -> ScopeOf {
        let start = node.start_position();
        let mut draft = self
            .draft_index
            .innermost(start.row as i64 + 1, start.column as i64 + 1)
            .copied();
        if let (Some(found), Some(own)) = (draft, own_declarator) {
            if self.own_declarators.get(&own.id()) == Some(&found) {
                // The declarator's own symbol contains it; the variable itself lives in the enclosing scope.
                draft = self.drafts[found]
                    .parent_path
                    .as_ref()
                    .and_then(|parent| self.draft_by_path.get(parent).copied());
            }
        }
        ScopeOf {
            path: draft.map_or_else(String::new, |d| self.drafts[d].path.clone()),
            draft,
        }
    }

    /// Where a variable declared by `declarator` is in scope, or `None` at module level.
    fn declared_scope_span(&self, declarator: Node<'a>) -> Option<Span> {
        let parent = self.parents.parent(declarator);
        let is_var = is_kind(parent, "variable_declaration");
        let mut ancestor = parent;
        while let Some(a) = ancestor {
            let kind = a.kind();
            if kind == "program" {
                return None;
            }
            if if is_var {
                is_function_scope(kind)
            } else {
                is_block_scope(kind)
            } {
                return Some(node_span(a, self.lines));
            }
            ancestor = self.parents.parent(a);
        }
        None
    }

    fn on_declarator(&mut self, d: Node<'a>) {
        let name_node = d.child_for_field_name("name");
        let value_node = d.child_for_field_name("value");
        // `const x = require("./y")` / `const { a, b: c } = require("./y")` / `const { a } = await import("./y")`
        if let Some(call) = module_call_of(value_node) {
            let arg = call
                .child_for_field_name("arguments")
                .and_then(|a| a.named_child(0));
            if let (Some(arg), Some(name_node)) = (arg, name_node) {
                let module = string_content(arg);
                self.handled.insert(call.id());
                let mut binding = |local: &str, imported: Option<&str>, site: Node<'a>| {
                    self.imports.push(ImportBinding {
                        local_name: local.to_string(),
                        module: module.to_string(),
                        imported_name: imported.map(str::to_string),
                        site: node_span(site, self.lines),
                        implicit: false,
                        type_only: false,
                    });
                };
                if name_node.is("identifier") {
                    binding(name_node.text(), None, d);
                } else if name_node.is("object_pattern") {
                    for part in name_node.named_children() {
                        if part.is("shorthand_property_identifier_pattern") {
                            binding(part.text(), Some(part.text()), part);
                        } else if part.is("pair_pattern") {
                            let key = part.child_for_field_name("key");
                            let value = part.child_for_field_name("value");
                            if let (Some(key), Some(value)) =
                                (key, value.filter(|v| v.is("identifier")))
                            {
                                binding(value.text(), Some(key.text()), part);
                            }
                        }
                    }
                }
                return;
            }
        }
        let Some(name_node) = name_node.filter(|n| n.is("identifier")) else {
            return;
        };
        let value = unwrap_value(value_node);
        // it is a function/class symbol
        if is_function_value(value) || is_kind(value, "class") {
            return;
        }
        let declared = self.declared_type(d.child_for_field_name("type"), false);
        if matches!(declared, Declared::TypeParameter) {
            return;
        }
        let inferred = declared.or_infer(|| infer_from_init(value_node));
        let Some(mut fact) = make_fact(
            &self.scope_of(d, Some(d)).path,
            name_node.text(),
            TypeFactKind::Local,
            declared.name(),
            inferred,
        ) else {
            return;
        };
        fact.visible_in = self.declared_scope_span(d);
        self.type_facts.push(fact);
    }

    fn on_parameter(&mut self, n: Node<'a>) {
        let Some(pattern) = n
            .child_for_field_name("pattern")
            .filter(|p| p.is("identifier"))
        else {
            return;
        };
        let owner = self
            .parents
            .parent(n)
            .and_then(|list| self.parents.parent(list));
        let Some(owner) = owner.filter(|o| is_parameter_owner(o.kind())) else {
            return;
        };
        // Parameters of overload signatures (which are not symbols) belong to nobody.
        if is_declared_owner(owner.kind()) && !self.function_nodes.contains(&owner.id()) {
            return;
        }
        let declared = self.declared_type(n.child_for_field_name("type"), false);
        if matches!(declared, Declared::TypeParameter) {
            return;
        }
        let scope = self.scope_of(n, None);
        let inferred = declared.or_infer(|| infer_from_init(n.child_for_field_name("value")));
        let Some(mut fact) = make_fact(
            &scope.path,
            pattern.text(),
            TypeFactKind::Param,
            declared.name(),
            inferred,
        ) else {
            return;
        };
        fact.visible_in = Some(node_span(owner, self.lines));
        self.param_facts.insert(
            format!("{}\0{}", scope.path, pattern.text()),
            ParamFact {
                type_name: fact.type_name.clone(),
                init_call: fact.init_call.clone(),
                init_chain: fact.init_chain.clone(),
            },
        );
        // Parameter properties (`constructor(private pool: WorkerPool)`) are fields of the class as well.
        let is_property = n.children().into_iter().any(|c| {
            matches!(
                c.kind(),
                "accessibility_modifier" | "override_modifier" | "readonly"
            )
        });
        let class_path = scope
            .draft
            .and_then(|draft| self.drafts[draft].parent_path.clone());
        let field = match class_path {
            Some(class_path) if is_property && last_segment(&scope.path) == "constructor" => {
                let mut field =
                    TypeFact::new(class_path.as_str(), pattern.text(), TypeFactKind::Field);
                field.type_name = fact.type_name.clone();
                field.init_call = fact.init_call.clone();
                field.init_chain = fact.init_chain.clone();
                self.field_facts
                    .insert(format!("{class_path}\0{}", pattern.text()));
                Some(field)
            }
            _ => None,
        };
        self.type_facts.push(fact);
        self.type_facts.extend(field);
    }

    /// `this.f = new X()` / `this.f = typedParam` inside a constructor: a field type when none is declared.
    fn on_constructor_assignment(&mut self, n: Node<'a>) {
        let Some(left) = n
            .child_for_field_name("left")
            .filter(|left| left.is("member_expression"))
        else {
            return;
        };
        if !is_kind(left.child_for_field_name("object"), "this") {
            return;
        }
        let Some(property) = left.child_for_field_name("property") else {
            return;
        };
        let scope = self.scope_of(n, None);
        let class_path = scope
            .draft
            .and_then(|draft| self.drafts[draft].parent_path.clone());
        let Some(class_path) = class_path.filter(|_| last_segment(&scope.path) == "constructor")
        else {
            return;
        };
        let key = format!("{class_path}\0{}", property.text());
        if self.field_facts.contains(&key) {
            return;
        }
        let right = n.child_for_field_name("right");
        // `this.f = param`: the field has the parameter's type (the parameter is not visible from the class).
        let param = right
            .filter(|right| right.is("identifier"))
            .and_then(|right| {
                self.param_facts
                    .get(&format!("{}\0{}", scope.path, right.text()))
            });
        let inferred = match param {
            Some(param) => Some(Inferred {
                type_name: param.type_name.clone(),
                init_call: param.init_call.clone(),
                init_chain: param.init_chain.clone(),
            }),
            None => infer_from_init(right),
        };
        let Some(fact) = make_fact(
            &class_path,
            property.text(),
            TypeFactKind::Field,
            None,
            inferred,
        ) else {
            return;
        };
        self.type_facts.push(fact);
        self.field_facts.insert(key);
    }
}

// ─── classify_site ────────────────────────────────────────────────────────────────────────────────

/// The node whose span is the site of the import binding that `id` is part of (`None`: not an import).
fn import_site_node<'t>(parents: &Parents<'t>, id: Node<'t>) -> Option<Node<'t>> {
    let mut node = Some(id);
    for _ in 0..4 {
        let current = node?;
        match current.kind() {
            "import_specifier" | "namespace_import" | "import_require_clause" => {
                return Some(current);
            }
            // the default binding
            "import_clause" => return same(parents.parent(id), current).then_some(id),
            "export_specifier" => {
                let statement = parents.parent(current).and_then(|p| parents.parent(p));
                return statement
                    .filter(|s| {
                        s.is("export_statement") && s.child_for_field_name("source").is_some()
                    })
                    .map(|_| current);
            }
            "import_statement" | "export_statement" | "program" => return None,
            _ => {}
        }
        node = parents.parent(current);
    }
    None
}

/// The statement an import/export specifier (or default binding) is part of.
fn statement_of<'t>(parents: &Parents<'t>, node: Node<'t>) -> Option<Node<'t>> {
    let mut n = Some(node);
    while let Some(current) = n {
        if current.is("import_statement") || current.is("export_statement") {
            return Some(current);
        }
        n = parents.parent(current);
    }
    None
}

/// `import` for a binding of a run-time import, `type-ref` for `import type` / `{ type A }` ones.
fn import_kind<'t>(parents: &Parents<'t>, specifier: Node<'t>) -> SiteKind {
    if is_type_specifier(specifier) || is_type_statement(statement_of(parents, specifier)) {
        SiteKind::TypeRef
    } else {
        SiteKind::Import
    }
}

/// The module specifier string of a type-only `import ... from "x"` / `export ... from "x"`, if `node` is in it.
fn type_only_source<'t>(parents: &Parents<'t>, node: Node<'t>) -> Option<Node<'t>> {
    let mut n = Some(node);
    for _ in 0..3 {
        let current = n?;
        if !current.is("string") {
            n = parents.parent(current);
            continue;
        }
        let statement = parents.parent(current)?;
        if (statement.is("import_statement") || statement.is("export_statement"))
            && same(statement.child_for_field_name("source"), current)
        {
            return is_type_statement(Some(statement)).then_some(current);
        }
        return None;
    }
    None
}

fn classify_identifier<'t>(
    parents: &Parents<'t>,
    id: Node<'t>,
    lines: &[&str],
) -> Option<ClassifiedSite> {
    let parent = parents.parent(id)?;
    let classified = |kind: SiteKind, site: Span| ClassifiedSite {
        kind,
        site,
        bare: false,
    };
    let is_property =
        parent.is("member_expression") && same(parent.child_for_field_name("property"), id);

    // Imports (including `export { x } from "..."`); type-only ones are type references.
    if let Some(import_node) = import_site_node(parents, id) {
        return Some(classified(
            import_kind(parents, import_node),
            node_span(import_node, lines),
        ));
    }

    // Calls: `f()`, `a.b.f()`, `new X()`, `new ns.X()`.
    let callee = if is_property {
        Some(parent)
    } else if id.is("identifier") || id.is("super") {
        Some(id)
    } else {
        None
    };
    if let Some(callee) = callee {
        if let Some(holder) = parents.parent(callee) {
            if holder.is("call_expression") && same(holder.child_for_field_name("function"), callee)
            {
                return Some(classified(SiteKind::Call, call_span(holder, callee, lines)));
            }
            if holder.is("new_expression")
                && same(holder.child_for_field_name("constructor"), callee)
            {
                return Some(classified(SiteKind::Call, call_span(holder, callee, lines)));
            }
            // JSX components: <Foo />, <ns.Foo>
            if (holder.is("jsx_opening_element") || holder.is("jsx_self_closing_element"))
                && same(holder.child_for_field_name("name"), callee)
                && jsx_component(holder).is_some()
            {
                let whole = node_span(holder, lines);
                return Some(classified(
                    SiteKind::Call,
                    if span_line_count(&whole) <= SITE_MAX_LINES {
                        whole
                    } else {
                        node_span(callee, lines)
                    },
                ));
            }
        }
    }

    // Heritage: `extends X`, `extends ns.X`, `implements X`, `interface I extends X`.
    {
        let top = if is_property { parent } else { id };
        let in_extends = parents.parent(top).is_some_and(|holder| {
            holder.is("extends_clause")
                && holder
                    .children_for_field_name("value")
                    .into_iter()
                    .any(|v| v == top)
        });
        if in_extends {
            return Some(classified(SiteKind::Extends, node_span(top, lines)));
        }
    }
    if id.is("type_identifier") {
        if let Some(heritage) = heritage_kind(parents, id) {
            let mut top = id;
            while let Some(above) = parents.parent(top) {
                if !(above.is("nested_type_identifier") || above.is("generic_type")) {
                    break;
                }
                if above.is("generic_type") && !same(above.child_for_field_name("name"), top) {
                    break;
                }
                top = above;
            }
            let site_node = type_ref_parts(Some(top)).map_or(id, |(_, site_node)| site_node);
            return Some(classified(heritage, node_span(site_node, lines)));
        }
        let nested = parent.is("nested_type_identifier");
        if is_declaration_name(parents, id)
            || (!nested && is_type_parameter_ref(parents, id, id.text()))
        {
            return None;
        }
        let site_node = if nested { parent } else { id };
        return Some(classified(SiteKind::TypeRef, node_span(site_node, lines)));
    }

    // Writes: `x = …`, `this.x = …`, `x += …`, `x++`.
    {
        let target = if is_property { parent } else { id };
        if let Some(holder) = parents.parent(target) {
            if (holder.is("assignment_expression") || holder.is("augmented_assignment_expression"))
                && same(holder.child_for_field_name("left"), target)
            {
                return Some(classified(
                    SiteKind::Write,
                    write_span(holder, target, lines),
                ));
            }
            if holder.is("update_expression")
                && same(holder.child_for_field_name("argument"), target)
            {
                return Some(classified(
                    SiteKind::Write,
                    write_span(holder, target, lines),
                ));
            }
        }
    }

    // Reads: whether the name is local, or a variable, is for the caller to know (SCIP has resolved it).
    let read = read_shape_of(parents, id, lines)?;
    Some(ClassifiedSite {
        kind: SiteKind::Read,
        site: read.site,
        bare: read.object.is_none(),
    })
}

// ─── Module resolution ────────────────────────────────────────────────────────────────────────────

/// `/^[a-z][a-z0-9+.-]*:/i`
static SCHEME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?i-u:[a-z][a-z0-9+.-]*):").expect("a valid pattern"));
/// `/[?#].*$/`: JavaScript's `.` stops at a line terminator.
static QUERY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[?#][^\n\r\u{2028}\u{2029}]*$").expect("a valid pattern"));

fn resolve_typescript_module(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
    // `node:fs`, `https://...`: never repository files.
    if SCHEME_RE.is_match(spec) {
        return Vec::new();
    }
    // Anything but a relative specifier is external, unless the repository defines it itself
    // (tsconfig `paths`/`baseUrl`, workspace packages, package.json `imports`).
    if !(spec == "." || spec == ".." || spec.starts_with("./") || spec.starts_with("../")) {
        return resolve_bare_specifier(spec, from_file, repo);
    }
    let clean = QUERY_RE.replace(spec, "");
    let clean = clean.as_ref();
    // leaves the repository
    let Some(joined) = repo_path(&posix_join(posix_dirname(from_file), &[clean])) else {
        return Vec::new();
    };
    // `/(^|\/)\.\.?$/`
    let last = clean.rsplit('/').next().unwrap_or(clean);
    let directory_only =
        clean == "." || clean == ".." || clean.ends_with('/') || last == "." || last == "..";
    probe_module(&joined, repo, directory_only)
}

// ─── Syntax errors in types ───────────────────────────────────────────────────────────────────────

/// Nodes that hold a type expression. tree-sitter-typescript 0.23 (the last release) cannot parse a labelled
/// tuple element whose label is a type keyword (`[symbol: string]`, `[string: string]`, `[any: T]`, valid
/// TypeScript): it reports an `ERROR` inside the tuple and carries on, so everything outside the tuple is intact.
/// An error inside one of these nodes cannot have cost a symbol. Interface bodies, type literals' members and
/// class bodies are deliberately not here: an error directly in them may have swallowed a member.
fn is_type_container(kind: &str) -> bool {
    matches!(
        kind,
        "type_annotation"
            | "type_arguments"
            | "type_parameters"
            | "type_alias_declaration"
            | "tuple_type"
            | "union_type"
            | "intersection_type"
            | "array_type"
            | "function_type"
            | "constructor_type"
            | "generic_type"
            | "conditional_type"
            | "mapped_type_clause"
            | "index_type_query"
            | "lookup_type"
            | "template_literal_type"
            | "readonly_type"
            | "parenthesized_type"
            | "infer_type"
            | "type_query"
            | "type_predicate"
            | "type_predicate_annotation"
            | "opting_type_annotation"
            | "omitting_type_annotation"
            | "asserts_annotation"
    )
}

fn error_in_type_position(error: Node<'_>) -> bool {
    // `export type * from "x"` / `export type * as ns from "x"`: the keyword alone is the error, the statement
    // around it is read as the export it is (see `is_type_statement`).
    if error.is_error() && error.text() == "type" && is_kind(error.parent(), "export_statement") {
        return true;
    }
    let mut n = error.parent();
    while let Some(ancestor) = n {
        if is_type_container(ancestor.kind()) {
            return true;
        }
        n = ancestor.parent();
    }
    false
}

// ─── The pack ─────────────────────────────────────────────────────────────────────────────────────

/// TypeScript's `typescriptPack`.
#[derive(Debug)]
pub struct TypescriptPack;

pub static TYPESCRIPT_PACK: TypescriptPack = TypescriptPack;

impl ConfigurationReader for TypescriptPack {
    fn read_configuration(&self, file: &str, repo: &dyn RepoView) {
        paths_config_for(repo, file);
    }
}

impl LanguagePack for TypescriptPack {
    fn capabilities(&self) -> AnalysisCapabilities {
        STRUCTURE_SUPPORT
            .iter()
            .chain(HEURISTIC_SUPPORT.iter())
            .map(|(capability, support)| (*capability, *support))
            .collect()
    }

    fn id(&self) -> &'static str {
        "typescript"
    }

    fn languages(&self) -> &'static [FileLanguage] {
        &[
            FileLanguage::Typescript,
            FileLanguage::Tsx,
            FileLanguage::Javascript,
        ]
    }

    fn grammar_for(&self, language: FileLanguage) -> GrammarId {
        if language == FileLanguage::Typescript {
            GrammarId::Typescript
        } else {
            GrammarId::Tsx
        }
    }

    fn package_scope(&self) -> PackageScope {
        PackageScope::File
    }

    fn refs(&self) -> PackRefs {
        PackRefs::Heuristic
    }

    fn extract(&self, ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        Ok(Extractor::new(ctx).run())
    }

    fn classify_site(&self, ctx: &FileContext<'_>, line: i64, col: i64) -> Option<ClassifiedSite> {
        // A position before the start of the file names no node.
        let row = usize::try_from(line - 1).ok()?;
        let column = usize::try_from(col - 1).ok()?;
        let node = ctx
            .tree
            .root_node()
            .descendant_for_position(Point::new(row, column), Point::new(row, column + 1))?;
        let parents = Parents::above(ctx.tree.root_node(), node);
        if !is_identifier_type(node.kind()) {
            // The module specifier of `import type * as ns from "x"`: a type reference to the module (redundant
            // when the same statement names what it imports; the SCIP mapper decides).
            let source = type_only_source(&parents, node)?;
            return Some(ClassifiedSite {
                kind: SiteKind::TypeRef,
                site: node_span(source, ctx.lines),
                bare: false,
            });
        }
        classify_identifier(&parents, node, ctx.lines)
    }

    fn resolve_module(&self, spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
        resolve_typescript_module(spec, from_file, repo)
    }

    fn error_in_type_position(&self, error: Node<'_>) -> bool {
        error_in_type_position(error)
    }
}

/// The declared name a function or class expression's own name stands for, when `id` uses that own name from
/// inside it: `const fib = function inner(n) { return inner(n - 1); }` calls `fib`, `const Anon = class Self {
/// make() { return new Self(); } }` constructs `Anon`. `None` for any other name.
///
/// An empty declared name counts as none: TypeScript tests the result for truth.
fn own_name_of<'t>(parents: &Parents<'t>, id: Node<'t>) -> Option<&'t str> {
    let text = id.text();
    let mut n = parents.parent(id);
    while let Some(ancestor) = n {
        n = parents.parent(ancestor);
        if !matches!(
            ancestor.kind(),
            "function_expression" | "generator_function" | "class"
        ) {
            continue;
        }
        if !ancestor
            .child_for_field_name("name")
            .is_some_and(|name| name.text() == text)
        {
            continue;
        }
        let mut holder = n;
        while let Some(h) = holder {
            if !(h.is("parenthesized_expression") || h.is("as_expression")) {
                break;
            }
            holder = parents.parent(h);
        }
        let declared = holder
            .filter(|h| h.is("variable_declarator"))
            .and_then(|h| h.child_for_field_name("name"))?;
        return (declared.is("identifier")
            && declared.text() != text
            && !declared.text().is_empty())
        .then(|| declared.text());
    }
    None
}
