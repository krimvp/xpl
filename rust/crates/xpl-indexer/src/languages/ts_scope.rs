//! Port of `packages/indexer/src/languages/ts-scope.ts`.
//!
//! Which names are bound locally in TypeScript / JavaScript code (parameters, `let` / `const` / `var`, function
//! and class declarations in a function or block, `catch` parameters, `for` variables): a bare `queue` that is
//! bound around the place it is used is not the module-level variable of the same name, so it is not a `read`
//! of it. The question the pack asks for every candidate identifier, hence the caches: what each scope binds is
//! computed once, and so is the answer for a name around each scope (a question climbs only as far as the
//! nearest scope that has been asked before).
//!
//! Module scope is not local: a name declared at the top of the file is a symbol (or an import binding) and the
//! resolver looks it up. Two kinds of blocks look local but are not, because the pack lists their declarations
//! as module-level symbols: the body of a namespace, and the body of an immediately-invoked function
//! expression (legacy JS, UMD).
//!
//! Rust only: [`Parents`], the parent of every node of a tree in a table. TypeScript reads `node.parent`, which
//! walks down from the root of the tree on every read.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use crate::syntax::Node;

/// Rust only. Hashes a node id (an address): one multiplication.
#[derive(Default)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn write_usize(&mut self, id: usize) {
        let hash = (id as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = hash ^ (hash >> 32);
    }
}

/// A map keyed by `node.id()`. Never iterated.
pub type IdMap<V> = HashMap<usize, V, BuildHasherDefault<IdHasher>>;
/// A set of `node.id()`. Never iterated.
pub type IdSet = HashSet<usize, BuildHasherDefault<IdHasher>>;

/// Rust only: `node.parent` for the nodes of one tree.
///
/// `node.parent()` finds the parent by walking down from the root, in web-tree-sitter and in the native
/// runtime alike, so a walk up the ancestors costs the depth squared, times the number of siblings passed on
/// the way (review finding I8: nested call arguments took cubic time). `extract` asks for parents some ten
/// times per identifier, so it reads the tree once and keeps every parent in a table.
///
/// The table gives the node `node.parent()` gives. For a node without text (a missing token) the runtime
/// takes a path of its own, so those are still asked of the runtime. `tests/typescript_corpus.rs` compares
/// the two for every node of every file it reads.
///
/// `classify_site` asks about one node and the nodes above it: `above` reads those in one walk down from the
/// root, which costs what one `node.parent()` costs.
pub struct Parents<'t> {
    table: IdMap<Node<'t>>,
    /// Every node with text is in the table, so a node that is not there is the root.
    whole: bool,
}

impl<'t> Parents<'t> {
    /// The parents of every node below `root`, read once.
    pub fn of_tree(root: Node<'t>) -> Parents<'t> {
        let mut table = IdMap::default();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            for child in node.children() {
                table.insert(child.id(), node);
                if child.child_count() > 0 {
                    stack.push(child);
                }
            }
        }
        Parents { table, whole: true }
    }

    /// The parents of `node` and of every node above it. Any other node is asked of the runtime.
    ///
    /// The children of a node do not overlap, so at most one of them holds the text of `node`: that one is
    /// the next node on the way down. `node` needs text for that; without it the table stays empty.
    pub fn above(root: Node<'t>, node: Node<'t>) -> Parents<'t> {
        let mut table = IdMap::default();
        let (start, end) = (node.start_index(), node.end_index());
        let mut current = root;
        while start != end && current.id() != node.id() {
            let next = current.children().into_iter().find(|child| {
                child.start_index() <= start
                    && end <= child.end_index()
                    && child.start_index() != child.end_index()
            });
            let Some(next) = next else {
                table.clear();
                break;
            };
            table.insert(next.id(), current);
            current = next;
        }
        Parents {
            table,
            whole: false,
        }
    }

    /// `node.parent`.
    pub fn parent(&self, node: Node<'t>) -> Option<Node<'t>> {
        if node.start_index() == node.end_index() {
            return node.parent();
        }
        match self.table.get(&node.id()) {
            Some(parent) => Some(*parent),
            None if self.whole => None,
            None => node.parent(),
        }
    }
}

fn is_function_like(kind: &str) -> bool {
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

/// The nodes that can bind names for the code inside them (besides the module itself).
fn is_scope(kind: &str) -> bool {
    is_function_like(kind)
        || matches!(
            kind,
            "statement_block"
                | "class_static_block"
                | "for_statement"
                | "for_in_statement"
                | "catch_clause"
                | "switch_body"
        )
}

/// Names bound by a destructuring pattern (`{ a, b: c }`, `[x, y]`, defaults and rest included).
pub fn pattern_names<'t>(pattern: Node<'t>) -> Vec<&'t str> {
    let mut out = Vec::new();
    collect_pattern_names(pattern, &mut out, 0);
    out
}

fn collect_pattern_names<'t>(pattern: Node<'t>, out: &mut Vec<&'t str>, depth: usize) {
    if depth > 8 {
        return;
    }
    match pattern.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => out.push(pattern.text()),
        "pair_pattern" => {
            if let Some(value) = pattern.child_for_field_name("value") {
                collect_pattern_names(value, out, depth + 1);
            }
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(left) = pattern.child_for_field_name("left") {
                collect_pattern_names(left, out, depth + 1);
            }
        }
        _ => {
            for child in pattern.named_children() {
                collect_pattern_names(child, out, depth + 1);
            }
        }
    }
}

fn is_wrapper(kind: &str) -> bool {
    matches!(
        kind,
        "await_expression"
            | "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
    )
}

/// The call of `require("./x")` or `await import("./x")` that a declarator's value is (one string literal
/// argument), or `None`. Such a declarator binds imports, not local names.
pub fn module_call_of(value: Option<Node<'_>>) -> Option<Node<'_>> {
    let mut n = value;
    let mut i = 0;
    while let Some(node) = n {
        if !(is_wrapper(node.kind()) && i < 8) {
            break;
        }
        n = node.named_child(0);
        i += 1;
    }
    let n = n.filter(|n| n.is("call_expression"))?;
    let function = n.child_for_field_name("function");
    let args = n.child_for_field_name("arguments");
    let is_module =
        function.is_some_and(|f| f.is("import") || (f.is("identifier") && f.text() == "require"));
    let one_string = args.is_some_and(|a| {
        a.named_child_count() == 1 && a.named_child(0).is_some_and(|c| c.is("string"))
    });
    (is_module && one_string).then_some(n)
}

/// The names a declaration statement (`const a = 1, { b } = c;`, `var x;`) binds; import declarators bind none.
fn declared_names<'t>(declaration: Node<'t>, out: &mut HashSet<&'t str>) {
    for declarator in declaration.named_children() {
        if !declarator.is("variable_declarator") {
            continue;
        }
        if module_call_of(declarator.child_for_field_name("value")).is_some() {
            continue;
        }
        if let Some(name) = declarator.child_for_field_name("name") {
            out.extend(pattern_names(name));
        }
    }
}

/// The names the parameters of a function-like node bind.
fn parameter_names<'t>(function: Node<'t>, out: &mut HashSet<&'t str>) {
    // `x => x + 1`
    if let Some(single) = function.child_for_field_name("parameter") {
        out.extend(pattern_names(single));
    }
    let Some(list) = function.child_for_field_name("parameters") else {
        return;
    };
    for parameter in list.named_children() {
        if parameter.is("comment") {
            continue;
        }
        let pattern = if parameter.is("required_parameter") || parameter.is("optional_parameter") {
            parameter
                .child_for_field_name("pattern")
                .or_else(|| parameter.child_for_field_name("name"))
        } else {
            Some(parameter)
        };
        if let Some(pattern) = pattern {
            out.extend(pattern_names(pattern));
        }
    }
}

/// The nearest function-like ancestor of `node`, if any.
fn enclosing_function<'t>(parents: &Parents<'t>, node: Node<'t>) -> Option<Node<'t>> {
    let mut n = parents.parent(node);
    while let Some(ancestor) = n {
        if is_function_like(ancestor.kind()) {
            return Some(ancestor);
        }
        n = parents.parent(ancestor);
    }
    None
}

#[derive(Default)]
pub struct LocalScopes<'t> {
    functions: IdMap<HashSet<&'t str>>,
    blocks: IdMap<HashSet<&'t str>>,
    /// Function-like nodes whose own declarations are module-level symbols (IIFEs): only their parameters are local.
    symbol_functions: IdSet,
    /// The `var` statements of the file, noted while the pack scans it.
    vars: Vec<Node<'t>>,
    /// The `var` names each function hoists, for the whole file (built when first needed).
    hoisted: Option<IdMap<HashSet<&'t str>>>,
    /// Per scope node: whether a name is bound there or around it (answers already found).
    around: IdMap<HashMap<String, bool>>,
}

impl<'t> LocalScopes<'t> {
    pub fn new() -> LocalScopes<'t> {
        LocalScopes::default()
    }

    /// The function `function` is an immediately-invoked function whose declarations the pack lists as module-level.
    pub fn mark_symbol_scope(&mut self, function: Node<'t>) {
        self.symbol_functions.insert(function.id());
    }

    /// A `var` statement of the file: it declares its names in the function around it, wherever in it it is.
    pub fn note_var(&mut self, declaration: Node<'t>) {
        self.vars.push(declaration);
    }

    /// Is `name` bound in a function, block, loop or `catch` around a node (not at module level)? The scopes
    /// examined are those from `first` up: the node's parent (TypeScript's default for `first`; a caller that
    /// has it already passes it).
    pub fn is_bound(&mut self, parents: &Parents<'t>, name: &str, first: Option<Node<'t>>) -> bool {
        // scopes passed on the way up that do not bind the name themselves
        let mut unbound: Vec<usize> = Vec::new();
        let mut answer = false;
        let mut n = first;
        while let Some(scope) = n {
            let kind = scope.kind();
            if kind == "program" {
                break;
            }
            if is_scope(kind) {
                let known = self
                    .around
                    .get(&scope.id())
                    .and_then(|names| names.get(name));
                if let Some(known) = known {
                    answer = *known;
                    break;
                }
                if self.binds(parents, scope, kind, name) {
                    answer = true;
                    self.remember(scope.id(), name, true);
                    break;
                }
                unbound.push(scope.id());
            }
            n = parents.parent(scope);
        }
        // the scopes passed have the answer of the scope that decided it (or of the module: not bound)
        for id in unbound {
            self.remember(id, name, answer);
        }
        answer
    }

    fn remember(&mut self, scope: usize, name: &str, bound: bool) {
        self.around
            .entry(scope)
            .or_default()
            .insert(name.to_string(), bound);
    }

    /// Does the scope node `n` itself bind `name` for the code inside it?
    fn binds(&mut self, parents: &Parents<'t>, n: Node<'t>, kind: &str, name: &str) -> bool {
        match kind {
            "statement_block" | "class_static_block" => {
                !self.is_symbol_block(parents, n) && self.block_names(n).contains(name)
            }
            "for_statement" => {
                let init = n.child_for_field_name("initializer");
                match init {
                    Some(init)
                        if init.is("lexical_declaration") || init.is("variable_declaration") =>
                    {
                        let mut names = HashSet::new();
                        declared_names(init, &mut names);
                        names.contains(name)
                    }
                    _ => false,
                }
            }
            "for_in_statement" => {
                let left = n.child_for_field_name("left");
                left.is_some_and(|left| {
                    n.child_for_field_name("kind").is_some() && pattern_names(left).contains(&name)
                })
            }
            "catch_clause" => n
                .child_for_field_name("parameter")
                .is_some_and(|parameter| pattern_names(parameter).contains(&name)),
            "switch_body" => self.block_names(n).contains(name),
            _ => is_function_like(kind) && self.function_names(parents, n).contains(name),
        }
    }

    /// The body of a namespace, or of an IIFE that is module scope for the pack.
    fn is_symbol_block(&self, parents: &Parents<'t>, block: Node<'t>) -> bool {
        let Some(parent) = parents.parent(block) else {
            return false;
        };
        let kind = parent.kind();
        if kind == "internal_module" || kind == "module" {
            return true;
        }
        is_function_like(kind) && self.symbol_functions.contains(&parent.id())
    }

    /// Parameters, the function's own name (a function expression sees itself) and hoisted `var`s.
    fn function_names(&mut self, parents: &Parents<'t>, function: Node<'t>) -> &HashSet<&'t str> {
        let id = function.id();
        if !self.functions.contains_key(&id) {
            let mut found = HashSet::new();
            parameter_names(function, &mut found);
            if function.is("function_expression") || function.is("generator_function") {
                if let Some(name) = function.child_for_field_name("name") {
                    found.insert(name.text());
                }
            }
            if !self.symbol_functions.contains(&id) {
                if let Some(hoisted) = self.hoisted_by(parents, function) {
                    found.extend(hoisted.iter().copied());
                }
            }
            self.functions.insert(id, found);
        }
        &self.functions[&id]
    }

    /// The `var` names declared in `function`'s body, not counting the functions inside it.
    ///
    /// The table is built from the `var` statements noted when it is first asked for, as in TypeScript: the
    /// pack asks while it scans, so a `var` statement further down the file than the first question is in no
    /// function's list.
    fn hoisted_by(
        &mut self,
        parents: &Parents<'t>,
        function: Node<'t>,
    ) -> Option<&HashSet<&'t str>> {
        if self.hoisted.is_none() {
            let mut by_function: IdMap<HashSet<&'t str>> = IdMap::default();
            for declaration in &self.vars {
                let Some(owner) = enclosing_function(parents, *declaration) else {
                    continue;
                };
                declared_names(*declaration, by_function.entry(owner.id()).or_default());
            }
            self.hoisted = Some(by_function);
        }
        self.hoisted.as_ref()?.get(&function.id())
    }

    /// `let` / `const` / `var`, function, class and enum declarations that are statements of the block.
    fn block_names(&mut self, block: Node<'t>) -> &HashSet<&'t str> {
        self.blocks.entry(block.id()).or_insert_with(|| {
            let mut found = HashSet::new();
            let statements = if block.is("switch_body") {
                block
                    .named_children()
                    .into_iter()
                    .flat_map(Node::named_children)
                    .collect()
            } else {
                block.named_children()
            };
            for stmt in statements {
                match stmt.kind() {
                    "lexical_declaration" | "variable_declaration" => {
                        declared_names(stmt, &mut found);
                    }
                    "function_declaration"
                    | "generator_function_declaration"
                    | "class_declaration"
                    | "abstract_class_declaration"
                    | "enum_declaration" => {
                        if let Some(name) = stmt.child_for_field_name("name") {
                            found.insert(name.text());
                        }
                    }
                    _ => {}
                }
            }
            found
        })
    }
}
