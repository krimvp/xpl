//! Port of `packages/indexer/src/languages/python/scope.ts`.
//!
//! Which names are local in Python code: a bare `limit` that is a parameter, is assigned in the function, or is
//! a comprehension or class-body name around the use is not the module-level variable of the same name, so it is
//! not a `read` of it. Python's rules, as far as they matter here:
//!
//! - a function's locals are its parameters and every name assigned anywhere in its body (`=`, `+=`, `x: int`,
//!   `for`, `with ... as`, `except ... as`, `:=`, nested `def` / `class`), unless declared `global`;
//! - a lambda's are its parameters; a comprehension's are its `for` targets;
//! - a class body's names are visible in the body itself but not in the functions inside it;
//! - default values, decorators and annotations of a function are evaluated outside it;
//! - `import` inside a function is not counted: the resolver binds imports file-wide and knows better;
//! - module scope is not local: its names are symbols or import bindings.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::syntax::Node;

use super::ast::{named, params_of, scope_node_of};

fn is_comprehension(kind: &str) -> bool {
    matches!(
        kind,
        "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression"
    )
}

/// Wrappers of an assignment target that hold several targets.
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
            | "as_pattern_target"
    )
}

/// The names an assignment target binds: `x`, `(a, b)`, `[c, *d]`; attribute and subscript targets bind none.
fn target_names(target: Option<Node<'_>>, out: &mut HashSet<String>, depth: usize) {
    let Some(target) = target else {
        return;
    };
    if depth > 6 {
        return;
    }
    if target.is("identifier") {
        out.insert(target.text().to_string());
    } else if is_target_wrapper(target.kind()) {
        for child in named(target) {
            target_names(Some(child), out, depth + 1);
        }
    }
}

/// Binding statements below `scope` that belong to it (not to a def, class or lambda nested in it).
const BINDING_NODES: [&str; 7] = [
    "assignment",
    "augmented_assignment",
    "for_statement",
    "as_pattern",
    "named_expression",
    "function_definition",
    "class_definition",
];

/// The names a function declares `global`: TypeScript's `(fn: Node) => ReadonlySet<string>`.
pub type GlobalsOf<'a> = Box<dyn for<'n> Fn(Node<'n>) -> Rc<HashSet<String>> + 'a>;

pub struct PyScopes<'a> {
    functions: RefCell<HashMap<usize, Rc<HashSet<String>>>>,
    classes: RefCell<HashMap<usize, Rc<HashSet<String>>>>,
    globals_of: GlobalsOf<'a>,
}

impl<'a> PyScopes<'a> {
    pub fn new(globals_of: GlobalsOf<'a>) -> PyScopes<'a> {
        PyScopes {
            functions: RefCell::new(HashMap::new()),
            classes: RefCell::new(HashMap::new()),
            globals_of,
        }
    }

    /// The function, lambda, comprehension or class node that binds `name` around `id`, or `None` when the
    /// name is not local there (module level, a builtin, `global`).
    pub fn binding_scope<'t>(&self, id: Node<'t>, name: &str) -> Option<Node<'t>> {
        let mut crossed_function = false;
        let mut child = id;
        let mut next = id.parent();
        while let Some(n) = next {
            match n.kind() {
                "module" => return None,
                "function_definition" => {
                    // Defaults, annotations and decorators run in the scope around the function.
                    if n.child_for_field_name("body") == Some(child) {
                        if (self.globals_of)(n).contains(name) {
                            return None;
                        }
                        if self.function_names(n).contains(name) {
                            return Some(n);
                        }
                        crossed_function = true;
                    }
                }
                "lambda" => {
                    if n.child_for_field_name("body") == Some(child) {
                        if params_of(n).iter().any(|p| p.name == name) {
                            return Some(n);
                        }
                        crossed_function = true;
                    }
                }
                "class_definition" => {
                    // A class body's names are not visible inside the functions defined in it.
                    if !crossed_function
                        && n.child_for_field_name("body") == Some(child)
                        && self.class_names(n).contains(name)
                    {
                        return Some(n);
                    }
                }
                kind => {
                    if is_comprehension(kind) {
                        for clause in n.named_children() {
                            if !clause.is("for_in_clause") {
                                continue;
                            }
                            let mut names = HashSet::new();
                            target_names(clause.child_for_field_name("left"), &mut names, 0);
                            if names.contains(name) {
                                return Some(n);
                            }
                        }
                        crossed_function = true;
                    }
                }
            }
            child = n;
            next = n.parent();
        }
        None
    }

    /// Parameters and the names bound in the body.
    fn function_names(&self, function: Node<'_>) -> Rc<HashSet<String>> {
        if let Some(names) = self.functions.borrow().get(&function.id()) {
            return names.clone();
        }
        let mut found = HashSet::new();
        for p in params_of(function) {
            found.insert(p.name.to_string());
        }
        Self::body_names(function, &mut found);
        let names = Rc::new(found);
        self.functions
            .borrow_mut()
            .insert(function.id(), names.clone());
        names
    }

    fn class_names(&self, class: Node<'_>) -> Rc<HashSet<String>> {
        if let Some(names) = self.classes.borrow().get(&class.id()) {
            return names.clone();
        }
        let mut found = HashSet::new();
        Self::body_names(class, &mut found);
        let names = Rc::new(found);
        self.classes.borrow_mut().insert(class.id(), names.clone());
        names
    }

    /// What the statements of `owner`'s body bind (see `BINDING_NODES`), minus what nested scopes bind.
    fn body_names(owner: Node<'_>, out: &mut HashSet<String>) {
        let Some(body) = owner.child_for_field_name("body") else {
            return;
        };
        for node in body.descendants_of_type(&BINDING_NODES) {
            if scope_node_of(node) != Some(owner) {
                continue;
            }
            match node.kind() {
                "assignment" | "augmented_assignment" | "for_statement" => {
                    target_names(node.child_for_field_name("left"), out, 0);
                }
                "as_pattern" => target_names(node.child_for_field_name("alias"), out, 0),
                "named_expression" => {
                    if let Some(name) = node.child_for_field_name("name") {
                        out.insert(name.text().to_string());
                    }
                }
                _ => {
                    // a nested def or class binds its name here (its own body is another scope)
                    if let Some(name) = node.child_for_field_name("name") {
                        out.insert(name.text().to_string());
                    }
                }
            }
        }
    }
}
