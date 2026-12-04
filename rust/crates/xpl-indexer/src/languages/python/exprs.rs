//! Port of `packages/indexer/src/languages/python/exprs.ts`.
//!
//! Expressions as receivers and initialisers: the qualifier chain of `a.b().c` (types.rs: "Qualifier segments")
//! and what an initialiser evidently is (`x = Queue()`, `x = await self.pool.lease()`, `x = self.queue`).

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;

use crate::languages::types::InitCall;
use crate::syntax::Node;

use super::ast::named;

/// What the expression helpers need to know about the file around a node.
pub trait Env {
    /// The name of the receiver (`self`/`cls`, whatever it is called) in effect at `node`, if any.
    fn receiver_at(&self, node: Node<'_>) -> Option<Rc<str>>;
    /// Dotted names bound by `import a.b.c` (no alias): `a.b.c.f()` is spelled with the root segment "a.b.c".
    fn dotted(&self) -> &HashSet<String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameParts {
    pub name: String,
    pub qualifier: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inferred {
    pub type_name: Option<String>,
    pub init_call: Option<InitCall>,
    pub init_chain: Option<Vec<String>>,
}

impl Inferred {
    fn type_name(name: impl Into<String>) -> Inferred {
        Inferred {
            type_name: Some(name.into()),
            ..Inferred::default()
        }
    }
}

/// Is `text` the receiver in effect at `node`? (`node.text === env.receiverAt(node)`.)
fn is_receiver(node: Node<'_>, env: &dyn Env) -> bool {
    env.receiver_at(node)
        .is_some_and(|name| *name == *node.text())
}

/// Merge the leading plain segments of `chain` into the longest dotted name bound by an `import a.b.c`
/// statement (`["a", "b", "f()"]` -> `["a.b", "f()"]`). The resolver binds `import a.b.c` under the name
/// "a.b.c" (see the pack's header) and cannot walk submodule attributes.
pub fn collapse_dotted(chain: Vec<String>, env: &dyn Env) -> Vec<String> {
    let dotted = env.dotted();
    if dotted.is_empty() || chain.len() < 2 || chain[0] == "this" || chain[0] == "super" {
        return chain;
    }
    let mut best = 0;
    let mut joined = String::new();
    for (i, segment) in chain.iter().enumerate() {
        if segment.ends_with("()") {
            break;
        }
        if i > 0 {
            joined.push('.');
        }
        joined.push_str(segment);
        if i >= 1 && dotted.contains(&joined) {
            best = i + 1;
        }
    }
    if best < 2 {
        return chain;
    }
    let mut out = Vec::with_capacity(chain.len() - best + 1);
    out.push(chain[..best].join("."));
    out.extend(chain.into_iter().skip(best));
    out
}

/// Qualifier segments of a receiver expression, or `None` when it cannot be spelled (`arr[0].run()`).
pub fn chain_of(node: Option<Node<'_>>, env: &dyn Env, depth: usize) -> Option<Vec<String>> {
    let node = node?;
    if depth > 16 {
        return None;
    }
    match node.kind() {
        "identifier" => Some(vec![if is_receiver(node, env) {
            "this".to_string()
        } else {
            node.text().to_string()
        }]),
        "attribute" => {
            let object = chain_of(node.child_for_field_name("object"), env, depth + 1);
            let attr = node.child_for_field_name("attribute");
            let (Some(mut chain), Some(attr)) = (object, attr) else {
                return None;
            };
            chain.push(attr.text().to_string());
            Some(collapse_dotted(chain, env))
        }
        "call" => {
            let function = node.child_for_field_name("function");
            if function.is_some_and(|f| f.is("identifier") && f.text() == "super") {
                return Some(vec!["super".to_string()]);
            }
            let parts = callee_parts(function, env, depth + 1)?;
            let mut chain = parts.qualifier;
            chain.push(format!("{}()", parts.name));
            Some(chain)
        }
        "await" | "parenthesized_expression" => {
            chain_of(named(node).first().copied(), env, depth + 1)
        }
        _ => None,
    }
}

/// The name a receiver expression starts from (`a` of `a.b().c`, `f` of `f().x`, `super` of `super().m`): the
/// first segment of `chain_of`, without the questions about scopes that spelling it takes (nor the merging of
/// dotted import names). `None` when `chain_of` cannot spell it either.
pub fn root_identifier_of<'t>(node: Option<Node<'t>>, depth: usize) -> Option<&'t str> {
    let node = node?;
    if depth > 16 {
        return None;
    }
    match node.kind() {
        "identifier" => Some(node.text()),
        "attribute" => root_identifier_of(node.child_for_field_name("object"), depth + 1),
        "call" => {
            let function = node.child_for_field_name("function")?;
            if function.is("identifier") {
                return Some(function.text());
            }
            if function.is("attribute") {
                root_identifier_of(function.child_for_field_name("object"), depth + 1)
            } else {
                None
            }
        }
        "await" | "parenthesized_expression" => {
            root_identifier_of(named(node).first().copied(), depth + 1)
        }
        _ => None,
    }
}

/// `name` and `qualifier` of a callee expression (`f`, `a.b.f`).
pub fn callee_parts(node: Option<Node<'_>>, env: &dyn Env, depth: usize) -> Option<NameParts> {
    let node = node?;
    if depth > 16 {
        return None;
    }
    if node.is("identifier") {
        return Some(NameParts {
            name: node.text().to_string(),
            qualifier: Vec::new(),
        });
    }
    if node.is("attribute") {
        let attr = node.child_for_field_name("attribute");
        let qualifier = chain_of(node.child_for_field_name("object"), env, depth + 1);
        return match (attr, qualifier) {
            (Some(attr), Some(qualifier)) => Some(NameParts {
                name: attr.text().to_string(),
                qualifier,
            }),
            _ => None,
        };
    }
    None
}

/// Builtins that are called without an import and whose result is a builtin object: `items = list()` says
/// that `items` is not the repository's `Items` class, which the resolver's name-based guess would pick.
fn builtin_result(name: &str) -> Option<&'static str> {
    Some(match name {
        "list" => "list",
        "dict" => "dict",
        "set" => "set",
        "frozenset" => "frozenset",
        "tuple" => "tuple",
        "str" => "str",
        "bytes" => "bytes",
        "bytearray" => "bytearray",
        "int" => "int",
        "float" => "float",
        "bool" => "bool",
        "complex" => "complex",
        "object" => "object",
        "range" => "range",
        "sorted" => "list",
        "enumerate" => "enumerate",
        "zip" => "zip",
        "map" => "map",
        "filter" => "filter",
        "reversed" => "reversed",
        "open" => "TextIOWrapper",
        _ => return None,
    })
}

static PLAIN_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}_][\p{L}\p{N}_]*$").expect("PLAIN_NAME"));

/// A qualifier segment that is a plain name: not `this`/`super`, not a call result, not a dotted import root.
fn is_module_or_class_name(segment: &str) -> bool {
    segment != "this" && segment != "super" && PLAIN_NAME.is_match(segment)
}

fn unwrap_value<'t>(expr: Option<Node<'t>>) -> Option<Node<'t>> {
    let mut n = expr;
    let mut i = 0;
    while let Some(wrapper) =
        n.filter(|n| i < 8 && (n.is("await") || n.is("parenthesized_expression")))
    {
        n = named(wrapper).first().copied();
        i += 1;
    }
    n
}

/// The values an expression may evaluate to: `a or b` -> a, b; `x if c else y` -> x, y (the defaulting
/// idioms `self.queue = queue or Queue()`); anything else is itself. Parentheses and `await` are looked through.
pub fn alternatives<'t>(expr: Option<Node<'t>>, depth: usize) -> Vec<Node<'t>> {
    let Some(n) = unwrap_value(expr) else {
        return Vec::new();
    };
    if depth < 4
        && n.is("boolean_operator")
        && n.child_for_field_name("operator")
            .is_some_and(|op| op.text() == "or")
    {
        let mut out = alternatives(n.child_for_field_name("left"), depth + 1);
        out.extend(alternatives(n.child_for_field_name("right"), depth + 1));
        return out;
    }
    if depth < 4 && n.is("conditional_expression") {
        let parts = named(n); // consequence, condition, alternative
        if parts.len() == 3 {
            let mut out = alternatives(Some(parts[0]), depth + 1);
            out.extend(alternatives(Some(parts[2]), depth + 1));
            return out;
        }
    }
    vec![n]
}

/// The type of an initialiser expression, when it is evident: a call, an alias, a literal, `cls(...)`. Of
/// several alternatives (`a or Queue()`) the first with an evident type (not a plain alias) counts; which
/// of two aliases a value is cannot be told.
pub fn infer_from_init(expr: Option<Node<'_>>, env: &dyn Env) -> Option<Inferred> {
    let alternative = alternatives(expr, 0);
    if alternative.len() == 1 {
        return infer_value(alternative[0], env);
    }
    for each in alternative {
        let inferred = infer_value(each, env);
        if let Some(inferred) = inferred {
            if inferred.type_name.is_some() || inferred.init_call.is_some() {
                return Some(inferred);
            }
        }
    }
    None
}

fn infer_value(n: Node<'_>, env: &dyn Env) -> Option<Inferred> {
    match n.kind() {
        "call" => {
            let function = n.child_for_field_name("function");
            if let Some(function) = function.filter(|f| f.is("identifier")) {
                if function.text() == "super" {
                    return None;
                }
                // `cls(...)` in a classmethod (or `__new__`) builds an instance of the class itself.
                if is_receiver(function, env) {
                    return Some(Inferred::type_name("this"));
                }
            }
            let parts = callee_parts(function, env, 0)?;
            if parts.qualifier.is_empty() {
                if let Some(builtin) = builtin_result(&parts.name) {
                    return Some(Inferred::type_name(builtin));
                }
            }
            // `Queue()` / `mod.Queue()`: by convention an instantiation, so the type is the class named. Anything
            // else is a call whose result the resolver works out from the callee's return type.
            if parts.name.starts_with(|c: char| c.is_ascii_uppercase())
                && parts.qualifier.iter().all(|s| is_module_or_class_name(s))
            {
                let mut path = parts.qualifier;
                path.push(parts.name);
                return Some(Inferred::type_name(path.join(".")));
            }
            Some(Inferred {
                init_call: Some(InitCall {
                    qualifier: parts.qualifier,
                    name: parts.name,
                }),
                ..Inferred::default()
            })
        }
        "identifier" => Some(if is_receiver(n, env) {
            Inferred::type_name("this")
        } else {
            Inferred {
                init_chain: Some(vec![n.text().to_string()]),
                ..Inferred::default()
            }
        }),
        "attribute" => {
            let chain = chain_of(Some(n), env, 0)?;
            (chain.len() <= 6).then(|| Inferred {
                init_chain: Some(chain),
                ..Inferred::default()
            })
        }
        "string" | "concatenated_string" => Some(Inferred::type_name("str")),
        "integer" => Some(Inferred::type_name("int")),
        "float" => Some(Inferred::type_name("float")),
        "true" | "false" => Some(Inferred::type_name("bool")),
        "list" | "list_comprehension" => Some(Inferred::type_name("list")),
        "dictionary" | "dictionary_comprehension" => Some(Inferred::type_name("dict")),
        "set" | "set_comprehension" => Some(Inferred::type_name("set")),
        "tuple" => Some(Inferred::type_name("tuple")),
        _ => None,
    }
}
