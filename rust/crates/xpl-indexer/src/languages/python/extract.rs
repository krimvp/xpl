//! Port of `packages/indexer/src/languages/python/extract.ts`.
//!
//! The Python extractor: symbols (a structural walk over statements), then reference sites, import bindings
//! and type facts (a flat scan over the node types that matter, like the TypeScript pack).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use xpl_core::SymbolKind;

use crate::ast::{node_span, span_between};
use crate::languages::types::{
    ExportFact, FileContext, FileFacts, ImportBinding, InitCall, SiteDraft, SiteKind, SymbolDraft,
    TypeFact, TypeFactKind,
};
use crate::syntax::Node;

use super::annotations::{
    collect_type_refs, is_annotation_root, type_name_of, unwrap_type, TypeMode,
};
use super::ast::{
    is_main_guard, is_overload, is_static_method, last_segment, named, nested_statements,
    params_of, scope_node_of, under_type_checking, SiteShape,
};
use super::exprs::{
    alternatives, chain_of, collapse_dotted, infer_from_init, root_identifier_of, Env, Inferred,
};
use super::modules::is_init_file;
use super::scope::PyScopes;
use super::shapes::{
    bare_read_shape, call_shape, decorator_shape, global_names_of, heritage_shapes,
    import_call_shape, import_statement, member_read_shape, span_holds, write_shapes, ReadEnv,
};

/// Longest function body (in lines) whose `return` statements are inspected.
const RETURN_SCAN_MAX_LINES: usize = 400;
/// Nodes the flat scan looks at (`descendants_of_type` is a single walk).
const SCAN_TYPES: [&str; 9] = [
    "call",
    "decorator",
    "class_definition",
    "function_definition",
    "type",
    "assignment",
    "augmented_assignment",
    // what a `read` can be: a bare name, or the attribute of `a.b` (see `read_shape`)
    "identifier",
    "attribute",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopeKind {
    Module,
    Class,
    Function,
}

struct Scope {
    kind: ScopeKind,
    /// Symbol path of the enclosing class/function; "" at module level.
    path: String,
}

#[derive(Clone)]
struct Receiver {
    name: Rc<str>,
    class_path: Option<String>,
}

struct FnInfo {
    /// The receiver (`self`/`cls` under whatever name) in effect in the function's body.
    receiver: Option<Receiver>,
    param_names: HashSet<String>,
}

/// A type fact from what a declaration says (`declared`, wins) or what its initialiser shows.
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

/// The definition a statement holds: itself, or the class/function under its decorators.
fn definition_of<'t>(stmt: Node<'t>) -> Option<Node<'t>> {
    if stmt.is("decorated_definition") {
        return stmt.child_for_field_name("definition");
    }
    (stmt.is("class_definition") || stmt.is("function_definition")).then_some(stmt)
}

/// `global` names per function node id: the extractor's `globalsCache`, shared with its `PyScopes`.
type GlobalsCache = Rc<RefCell<HashMap<usize, Rc<HashSet<String>>>>>;

fn cached_globals(cache: &GlobalsCache, function: Node<'_>) -> Rc<HashSet<String>> {
    if let Some(names) = cache.borrow().get(&function.id()) {
        return names.clone();
    }
    let names = Rc::new(global_names_of(function));
    cache.borrow_mut().insert(function.id(), names.clone());
    names
}

/// The extractor's answers to `ReadEnv`.
struct ReadSpans<'s> {
    annotation_spans: &'s [(usize, usize)],
    base_spans: &'s [(usize, usize)],
}

impl ReadEnv for ReadSpans<'_> {
    fn in_annotation(&self, index: usize) -> bool {
        span_holds(self.annotation_spans, index)
    }
    fn in_bases(&self, index: usize) -> bool {
        span_holds(self.base_spans, index)
    }
}

/// What `push_fact` tells two facts apart by: `[scopePath, name, kind, typeName, initCall, initChain]`.
type FactKey = (
    String,
    String,
    &'static str,
    Option<String>,
    Option<(Vec<String>, String)>,
    Option<Vec<String>>,
);

pub struct Extractor<'a> {
    ctx: FileContext<'a>,
    drafts: Vec<SymbolDraft>,
    sites: Vec<SiteDraft>,
    imports: Vec<ImportBinding>,
    exports: Vec<ExportFact>,
    type_facts: Vec<TypeFact>,
    lines: &'a [&'a str],
    dotted: HashSet<String>,
    /// Class/function definition node id -> the path of the symbol it became.
    symbol_paths: HashMap<usize, String>,
    /// Function node id -> path of the class it is a member of.
    method_class: HashMap<usize, String>,
    fn_cache: RefCell<HashMap<usize, Rc<FnInfo>>>,
    globals_cache: GlobalsCache,
    seen_facts: HashSet<FactKey>,
    /// `(fn id, param)` -> declared/inferred type name of a parameter.
    param_types: HashMap<(usize, String), String>,
    /// Field facts by `${class}\0${field}`: declared ones win over inferred ones (flushed at the end).
    field_declared: IndexMap<String, Vec<TypeFact>>,
    field_inferred: IndexMap<String, Vec<TypeFact>>,
    /// Identifiers and attribute accesses a `read` may sit on, in source order (decided once every fact is known).
    read_names: Vec<Node<'a>>,
    read_members: Vec<Node<'a>>,
    /// The first parameter of every function: what `self` (or whatever a method calls its receiver) can be.
    first_params: HashSet<String>,
    /// Where the annotations and the base class lists of the file are (`[start, end)` indexes, in source order).
    annotation_spans: Vec<(usize, usize)>,
    base_spans: Vec<(usize, usize)>,
    scopes: PyScopes<'static>,

    /// Names the file's imports bind (anywhere in it).
    imported_names: HashSet<String>,
    /// Paths of the variables emitted so far: a conditional assignment does not define a name twice.
    variables: HashSet<String>,
    direct_names: HashMap<String, HashSet<String>>,
}

impl<'a> Extractor<'a> {
    pub fn new(ctx: &FileContext<'a>) -> Extractor<'a> {
        let globals_cache: GlobalsCache = Rc::default();
        let for_scopes = globals_cache.clone();
        Extractor {
            ctx: *ctx,
            drafts: Vec::new(),
            sites: Vec::new(),
            imports: Vec::new(),
            exports: Vec::new(),
            type_facts: Vec::new(),
            lines: ctx.lines,
            dotted: HashSet::new(),
            symbol_paths: HashMap::new(),
            method_class: HashMap::new(),
            fn_cache: RefCell::new(HashMap::new()),
            globals_cache,
            seen_facts: HashSet::new(),
            param_types: HashMap::new(),
            field_declared: IndexMap::new(),
            field_inferred: IndexMap::new(),
            read_names: Vec::new(),
            read_members: Vec::new(),
            first_params: HashSet::new(),
            annotation_spans: Vec::new(),
            base_spans: Vec::new(),
            scopes: PyScopes::new(Box::new(move |function| {
                cached_globals(&for_scopes, function)
            })),
            imported_names: HashSet::new(),
            variables: HashSet::new(),
            direct_names: HashMap::new(),
        }
    }

    pub fn run(mut self) -> FileFacts {
        let root = self.ctx.tree.root_node();
        // Imports first: `import a.b.c` changes how later qualifiers are spelled, and an imported name is not
        // defined by the fallback assignment that stands in for it (`except ImportError: x = None`).
        for stmt in root.descendants_of_type(&["import_statement", "import_from_statement"]) {
            self.on_import(stmt);
        }
        self.imported_names = self.imports.iter().map(|i| i.local_name.clone()).collect();
        self.visit_statements(
            &named(root),
            &Scope {
                kind: ScopeKind::Module,
                path: String::new(),
            },
            true,
            true,
        );
        self.scan(root);
        self.flush_fields();
        self.submodule_exports(root);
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

    fn fn_info(&self, function: Node<'_>) -> Rc<FnInfo> {
        if let Some(info) = self.fn_cache.borrow().get(&function.id()) {
            return info.clone();
        }
        let params = params_of(function);
        let param_names: HashSet<String> = params.iter().map(|p| p.name.to_string()).collect();
        let mut receiver: Option<Receiver> = None;
        let outer = scope_node_of(function);
        if let Some(class) =
            outer.filter(|o| function.is("function_definition") && o.is("class_definition"))
        {
            // A method: its first parameter is the receiver, whatever it is called, unless it is static.
            if let Some(first) = params.first() {
                if !first.splat && !is_static_method(function) {
                    receiver = Some(Receiver {
                        name: Rc::from(first.name),
                        class_path: self.symbol_paths.get(&class.id()).cloned(),
                    });
                }
            }
        } else if let Some(outer) = outer.filter(|o| o.is("function_definition") || o.is("lambda"))
        {
            // A nested function or lambda sees the receiver of the method around it unless it shadows the name.
            if let Some(inherited) = &self.fn_info(outer).receiver {
                if !param_names.contains(&*inherited.name) {
                    receiver = Some(inherited.clone());
                }
            }
        }
        let info = Rc::new(FnInfo {
            receiver,
            param_names,
        });
        self.fn_cache
            .borrow_mut()
            .insert(function.id(), info.clone());
        info
    }

    fn globals_of(&self, function: Node<'_>) -> Rc<HashSet<String>> {
        cached_globals(&self.globals_cache, function)
    }

    // ── symbols ────────────────────────────────────────────────────────────────────────────────────

    fn emit(&mut self, path: &str, kind: SymbolKind, node: Node<'_>, parent_path: &str) {
        let mut draft = SymbolDraft::new(path, kind, span_between(node, node, self.lines));
        if !parent_path.is_empty() {
            draft.parent_path = Some(parent_path.to_string());
        }
        self.drafts.push(draft);
    }

    /// `direct`: the statements are the body of the scope itself, not of an `if`/`try`/`for`... inside it.
    /// Assignments there are conditional definitions (`if CACHE: cacheit = ...` / `else: cacheit = ...`): the
    /// first one is the variable, unless the name is defined directly in the scope or imported in the file
    /// (`try: import x` / `except: x = None`: the fallback must not shadow the import it stands in for).
    ///
    /// `assigns`: in an `if` / `try` / `with` (not a loop): its assignments are conditional definitions.
    fn visit_statements(&mut self, stmts: &[Node<'a>], scope: &Scope, direct: bool, assigns: bool) {
        // Names that have an implementation: `@overload` stubs of them are not symbols.
        let mut implemented: HashSet<&str> = HashSet::new();
        for stmt in stmts {
            let Some(def) = definition_of(*stmt) else {
                continue;
            };
            let name = if def.is("function_definition") {
                def.child_for_field_name("name")
            } else {
                None
            };
            if let Some(name) = name {
                if !is_overload(def) {
                    implemented.insert(name.text());
                }
            }
        }
        if direct && scope.kind != ScopeKind::Function {
            let mut names: HashSet<String> = HashSet::new();
            for stmt in stmts {
                let name =
                    match definition_of(*stmt).and_then(|def| def.child_for_field_name("name")) {
                        Some(name) => Some(name.text()),
                        None => direct_target(*stmt),
                    };
                if let Some(name) = name.filter(|name| !name.is_empty()) {
                    names.insert(name.to_string());
                }
            }
            self.direct_names.insert(scope.path.clone(), names);
        }
        for stmt in stmts {
            self.visit_statement(*stmt, scope, &implemented, direct, assigns);
        }
    }

    fn visit_statement(
        &mut self,
        stmt: Node<'a>,
        scope: &Scope,
        implemented: &HashSet<&str>,
        direct: bool,
        assigns: bool,
    ) {
        if let Some(def) = definition_of(stmt) {
            self.definition(stmt, def, scope, implemented);
            return;
        }
        match stmt.kind() {
            "expression_statement" => {
                if scope.kind != ScopeKind::Function && (direct || assigns) {
                    self.assignment_symbol(stmt, scope, direct);
                }
            }
            "type_alias_statement" => {
                if direct && scope.kind != ScopeKind::Function {
                    self.type_alias_symbol(stmt, scope);
                }
            }
            kind => {
                // if/try/with/for/while/match: their definitions belong to the scope around them. The `__main__`
                // guard is the script's own body, not module API.
                if !is_main_guard(stmt) {
                    let nested = nested_statements(stmt);
                    // a loop's assignments are its temporaries, not definitions of the scope
                    if !nested.is_empty() {
                        self.visit_statements(
                            &nested,
                            scope,
                            false,
                            assigns && is_conditional_block(kind),
                        );
                    }
                }
            }
        }
    }

    fn definition(
        &mut self,
        outer: Node<'a>,
        def: Node<'a>,
        scope: &Scope,
        implemented: &HashSet<&str>,
    ) {
        let Some(name_node) = def.child_for_field_name("name") else {
            return;
        };
        let name = name_node.text();
        if def.is("function_definition") && is_overload(def) && implemented.contains(name) {
            return;
        }
        let path = if scope.path.is_empty() {
            name.to_string()
        } else {
            format!("{}.{name}", scope.path)
        };
        let body = def.child_for_field_name("body");
        self.symbol_paths.insert(def.id(), path.clone());
        if def.is("class_definition") {
            self.emit(&path, SymbolKind::Class, outer, &scope.path);
            if let Some(body) = body {
                let class = Scope {
                    kind: ScopeKind::Class,
                    path,
                };
                self.visit_statements(&named(body), &class, true, true);
            }
            return;
        }
        let is_method = scope.kind == ScopeKind::Class;
        let kind = if is_method {
            SymbolKind::Method
        } else {
            SymbolKind::Function
        };
        self.emit(&path, kind, outer, &scope.path);
        if is_method {
            self.method_class.insert(def.id(), scope.path.clone());
        }
        let Some(body) = body else {
            return;
        };
        if is_method && name == "__init__" {
            self.constructor_fields(def, body, &scope.path);
        }
        let function = Scope {
            kind: ScopeKind::Function,
            path,
        };
        self.visit_statements(&named(body), &function, true, true);
    }

    /// `x = 1`, `x: int = 1`, `x: int`, and each name of `x, y = ...` / `(x, y) = ...`, at module or class level.
    /// A conditional one (`direct` false) only for a name not imported in the file nor defined yet in the scope.
    fn assignment_symbol(&mut self, stmt: Node<'a>, scope: &Scope, direct: bool) {
        let Some(assignment) = named(stmt).first().copied().filter(|a| a.is("assignment")) else {
            return;
        };
        let names: Vec<&str> = match assignment.child_for_field_name("left") {
            Some(left) if left.is("identifier") => vec![left.text()],
            Some(left) if left.is("pattern_list") || left.is("tuple_pattern") => named(left)
                .into_iter()
                .filter(|n| n.is("identifier"))
                .map(|n| n.text())
                .collect(),
            _ => Vec::new(),
        };
        // a defined name of the scope (a direct `x = ...` comes first whatever the order)
        for name in names {
            let path = if scope.path.is_empty() {
                name.to_string()
            } else {
                format!("{}.{name}", scope.path)
            };
            if !direct && (self.variables.contains(&path) || self.imported_names.contains(name)) {
                continue;
            }
            if !direct && self.defined_directly(scope, name) {
                continue;
            }
            self.variables.insert(path.clone());
            self.emit(&path, SymbolKind::Variable, stmt, &scope.path);
        }
    }

    /// The attributes `__init__` sets on its receiver (`self._ready: list[Job] = []`, `self.x = ...`) are the
    /// class's fields, as the TypeScript and Go packs index a class's or struct's fields: a `variable` child of
    /// the class, over the assignment's lines. Once per name, the first assignment, and not when the class body
    /// defines the name already (a declared field, a property). Assignments in nested functions do not count.
    fn constructor_fields(&mut self, def: Node<'a>, body: Node<'a>, class_path: &str) {
        let params = params_of(def);
        let Some(receiver) = params.first().filter(|p| !p.splat) else {
            return;
        };
        if is_static_method(def) {
            return;
        }
        self.constructor_walk(&named(body), receiver.name, class_path);
    }

    /// The `walk` of `constructor_fields`.
    fn constructor_walk(&mut self, stmts: &[Node<'a>], receiver: &str, class_path: &str) {
        for stmt in stmts {
            if definition_of(*stmt).is_some() {
                continue;
            }
            if !stmt.is("expression_statement") {
                self.constructor_walk(&nested_statements(*stmt), receiver, class_path);
                continue;
            }
            let Some(assignment) = named(*stmt).first().copied().filter(|a| a.is("assignment"))
            else {
                continue;
            };
            let targets: Vec<Node<'a>> = match assignment.child_for_field_name("left") {
                Some(left) if left.is("pattern_list") || left.is("tuple_pattern") => named(left),
                Some(left) => vec![left],
                None => Vec::new(),
            };
            for target in targets {
                if !target.is("attribute") {
                    continue;
                }
                let object = target.child_for_field_name("object");
                let attr = target.child_for_field_name("attribute");
                let (Some(object), Some(attr)) = (object, attr) else {
                    continue;
                };
                if !object.is("identifier") || object.text() != receiver {
                    continue;
                }
                let path = format!("{class_path}.{}", attr.text());
                let defined = self
                    .direct_names
                    .get(class_path)
                    .is_some_and(|names| names.contains(attr.text()));
                if defined || self.variables.contains(&path) {
                    continue;
                }
                self.variables.insert(path.clone());
                self.emit(&path, SymbolKind::Variable, *stmt, class_path);
            }
        }
    }

    /// Is `name` assigned or defined by a statement directly in the scope's body (any position)?
    fn defined_directly(&self, scope: &Scope, name: &str) -> bool {
        self.direct_names
            .get(&scope.path)
            .is_some_and(|names| names.contains(name))
    }

    /// `type Pair = tuple[int, int]` (PEP 695).
    fn type_alias_symbol(&mut self, stmt: Node<'a>, scope: &Scope) {
        let mut target = unwrap_type(stmt.child_for_field_name("left"));
        if let Some(generic) = target.filter(|t| t.is("generic_type")) {
            target = named(generic).into_iter().find(|c| c.is("identifier"));
        }
        let Some(target) = target.filter(|t| t.is("identifier")) else {
            return;
        };
        let path = if scope.path.is_empty() {
            target.text().to_string()
        } else {
            format!("{}.{}", scope.path, target.text())
        };
        self.emit(&path, SymbolKind::Type, stmt, &scope.path);
    }

    // ── imports ────────────────────────────────────────────────────────────────────────────────────

    fn on_import(&mut self, stmt: Node<'a>) {
        let statement = import_statement(stmt);
        // Imports under `if TYPE_CHECKING:` exist for the type checker: their references are `type-ref`s.
        let type_only = under_type_checking(stmt);
        for entry in statement.entries {
            if stmt.is("import_statement") && entry.binding.local_name.contains('.') {
                self.dotted.insert(entry.binding.local_name.clone());
            }
            self.imports.push(ImportBinding {
                local_name: entry.binding.local_name,
                module: entry.binding.module,
                imported_name: entry.binding.imported_name,
                site: node_span(entry.node, self.lines),
                implicit: false,
                type_only,
            });
        }
        if let Some(module) = statement.star {
            self.exports.push(ExportFact {
                name: "*".to_string(),
                module: Some(module),
                site: Some(node_span(stmt, self.lines)),
                type_only,
                ..ExportFact::default()
            });
        }
    }

    /// Importing from a submodule binds it in its package: after `from .queue import Queue` in `pkg/__init__.py`
    /// the package has an attribute `queue`, the module. Declaring that as a re-export lets the resolver see
    /// `from pkg import queue` as the module (it looks names up in the package's files and knows nothing of its
    /// submodules otherwise). Not when the file itself binds or defines the name, or star-imports that module:
    /// the name then means what the code says (`from .config import config`).
    fn submodule_exports(&mut self, root: Node<'a>) {
        if !is_init_file(self.ctx.file) {
            return;
        }
        let mut taken: HashSet<String> =
            self.imports.iter().map(|b| b.local_name.clone()).collect();
        for draft in &self.drafts {
            if !draft.path.contains('.') {
                taken.insert(draft.path.clone());
            }
        }
        let stars: HashSet<String> = self
            .exports
            .iter()
            .filter(|e| e.name == "*")
            .filter_map(|e| e.module.clone())
            .collect();
        for stmt in root.descendants_of_type(&["import_from_statement"]) {
            let module = stmt.child_for_field_name("module_name");
            let Some(sub) = module
                .filter(|m| m.is("relative_import"))
                .and_then(|m| SUBMODULE.captures(m.text()))
                .and_then(|found| found.get(1))
                .map(|sub| sub.as_str())
            else {
                continue;
            };
            if taken.contains(sub) || stars.contains(&format!(".{sub}")) {
                continue;
            }
            taken.insert(sub.to_string()); // once per submodule
            self.exports.push(ExportFact {
                name: sub.to_string(),
                module: Some(format!(".{sub}")),
                ..ExportFact::default()
            });
        }
    }

    // ── the flat scan ──────────────────────────────────────────────────────────────────────────────

    fn scan(&mut self, root: Node<'a>) {
        let mut assignments: Vec<Node<'a>> = Vec::new();
        for n in root.descendants_of_type(&SCAN_TYPES) {
            match n.kind() {
                "call" => self.on_call(n),
                "decorator" => {
                    if let Some(shape) = decorator_shape(n, self.lines) {
                        self.push_shape(shape);
                    }
                }
                "class_definition" => {
                    if let Some(bases) = n.child_for_field_name("superclasses") {
                        self.base_spans
                            .push((bases.start_index(), bases.end_index()));
                    }
                    for shape in heritage_shapes(n, self.lines) {
                        self.push_shape(shape);
                    }
                }
                "function_definition" => {
                    if let Some(first) = params_of(n).first().filter(|p| !p.splat) {
                        self.first_params.insert(first.name.to_string());
                    }
                    self.on_function(n);
                }
                "type" => {
                    if is_annotation_root(n) {
                        self.annotation_spans.push((n.start_index(), n.end_index()));
                        let mut shapes = Vec::new();
                        collect_type_refs(Some(n), self.lines, &mut shapes, 0);
                        for shape in shapes {
                            self.push_shape(shape);
                        }
                    }
                }
                "assignment" | "augmented_assignment" => {
                    let shapes = write_shapes(n, self.lines, &|function| self.globals_of(function));
                    for shape in shapes {
                        self.push_shape(shape);
                    }
                    if n.is("assignment") {
                        assignments.push(n);
                    }
                }
                "identifier" => self.read_names.push(n),
                "attribute" => self.read_members.push(n),
                _ => {}
            }
        }
        // Parameter types are known by now: `self.queue = queue` copies the type of `queue`.
        for assignment in assignments {
            self.on_assignment_facts(assignment);
        }
        self.on_reads();
    }

    // ── reads ──────────────────────────────────────────────────────────────────────────────────────

    fn on_reads(&mut self) {
        if self.read_names.is_empty() && self.read_members.is_empty() {
            return;
        }
        // What the file declares or imports: a bare name can only be a read when it is one of these (or when a
        // star import may have brought it in).
        let mut bare: HashSet<&str> = HashSet::new();
        let mut roots: HashSet<&str> = HashSet::new();
        for draft in &self.drafts {
            let name = last_segment(&draft.path);
            roots.insert(name);
            // a variable, or a class or function used as a value (a callback, `isinstance(x, C)`)
            if matches!(
                draft.kind,
                SymbolKind::Variable | SymbolKind::Class | SymbolKind::Function
            ) {
                bare.insert(name);
            }
        }
        for binding in &self.imports {
            bare.insert(&binding.local_name);
            roots.insert(&binding.local_name);
        }
        let any_bare = self.exports.iter().any(|e| e.name == "*");
        // Locals and parameters with a type fact, by function: their members can be resolved.
        let mut typed: HashSet<String> = HashSet::new();
        let mut typed_names: HashSet<&str> = HashSet::new();
        for fact in &self.type_facts {
            if matches!(fact.kind, TypeFactKind::Local | TypeFactKind::Param) {
                typed.insert(format!("{}\0{}", fact.scope_path, fact.name));
                typed_names.insert(&fact.name);
            }
        }
        // The names a receiver can start with: `import a.b.c` binds "a.b.c", which spells `a.b.c.x` (see `collapse_dotted`).
        let mut heads: HashSet<&str> = HashSet::new();
        for name in &roots {
            heads.insert(name.split('.').next().unwrap_or_default());
        }
        let env = ReadSpans {
            annotation_spans: &self.annotation_spans,
            base_spans: &self.base_spans,
        };
        // Cheapest tests first: every `parent` is a walk down from the root of the tree, and most names are locals.
        let mut reads: Vec<(usize, SiteDraft)> = Vec::new();
        if any_bare || !bare.is_empty() {
            for leaf in &self.read_names {
                let name = leaf.text();
                if !any_bare && !bare.contains(name) {
                    continue;
                }
                let Some(shape) = bare_read_shape(*leaf, name, self.lines, Some(&env)) else {
                    continue;
                };
                if self.scopes.binding_scope(*leaf, name).is_none() {
                    reads.push((
                        leaf.start_index(),
                        SiteDraft::new(SiteKind::Read, name, Vec::new(), shape.site),
                    ));
                }
            }
        }
        for member in &self.read_members {
            let leaf = member.child_for_field_name("attribute");
            let object = member.child_for_field_name("object");
            let (Some(leaf), Some(object)) = (leaf, object) else {
                continue;
            };
            // a receiver that cannot be `self`, is not declared in the file and is no typed local resolves to nothing
            let Some(root_name) = root_identifier_of(Some(object), 0) else {
                continue;
            };
            if root_name != "super"
                && !self.first_params.contains(root_name)
                && !heads.contains(root_name)
                && !typed_names.contains(root_name)
            {
                continue;
            }
            let Some(shape) = member_read_shape(*member, leaf, object, self.lines, Some(&env))
            else {
                continue;
            };
            let Some(chain) = chain_of(Some(object), self, 0) else {
                continue;
            };
            let root = chain[0].as_str();
            let mut ok = root == "this" || root == "super";
            if !ok {
                let called = root.ends_with("()");
                let name = root.strip_suffix("()").unwrap_or(root);
                if let Some(scope) = self.scopes.binding_scope(leaf, name) {
                    let path = if scope.is("function_definition") {
                        self.symbol_paths.get(&scope.id())
                    } else {
                        None
                    };
                    ok = !called
                        && path.is_some_and(|path| typed.contains(&format!("{path}\0{name}")));
                } else {
                    ok = roots.contains(name);
                }
            }
            if ok {
                reads.push((
                    leaf.start_index(),
                    SiteDraft::new(SiteKind::Read, shape.name, chain, shape.site),
                ));
            }
        }
        // in source order, by the name being read (an outer attribute access starts before its inner ones)
        reads.sort_by_key(|(at, _)| *at);
        self.sites.extend(reads.into_iter().map(|(_, site)| site));
    }

    fn push_shape(&mut self, shape: SiteShape<'_>) {
        if shape.name.is_empty() {
            return; // a MISSING identifier of a syntax error
        }
        let mut qualifier: Vec<String> = Vec::new();
        if let Some(qualifier_node) = shape.qualifier_node {
            let Some(chain) = chain_of(Some(qualifier_node), self, 0) else {
                return; // `arr[0].run()`: a receiver we cannot spell
            };
            qualifier = chain;
        } else if let Some(qualifier_text) = shape.qualifier_text {
            qualifier = collapse_dotted(qualifier_text, self);
        }
        let mut site = SiteDraft::new(shape.kind, shape.name, qualifier, shape.site);
        if shape.kind == SiteKind::Call
            && site.qualifier.is_empty()
            && shape.name_node.is("identifier")
        {
            // a parameter, a local or a nested `def`: never the module-level function of the same name
            let binder = self.scopes.binding_scope(shape.name_node, &site.name);
            if binder.is_some_and(|b| b.is("function_definition") || b.is("lambda")) {
                site.local = true;
            }
        }
        self.sites.push(site);
    }

    fn on_call(&mut self, call: Node<'a>) {
        if let Some(dynamic_import) = import_call_shape(call, self.lines) {
            self.sites.push(SiteDraft::new(
                SiteKind::Import,
                dynamic_import.name,
                Vec::new(),
                dynamic_import.site,
            ));
            return;
        }
        if let Some(shape) = call_shape(call, self.lines) {
            self.push_shape(shape);
        }
    }

    // ── type facts ─────────────────────────────────────────────────────────────────────────────────

    fn push_fact(&mut self, fact: TypeFact) {
        let key: FactKey = (
            fact.scope_path.clone(),
            fact.name.clone(),
            fact.kind.as_str(),
            fact.type_name.clone(),
            fact.init_call
                .as_ref()
                .map(|call| (call.qualifier.clone(), call.name.clone())),
            fact.init_chain.clone(),
        );
        if !self.seen_facts.insert(key) {
            return;
        }
        self.type_facts.push(fact);
    }

    fn add_field(
        &mut self,
        class_path: &str,
        name: &str,
        declared: Option<String>,
        inferred: Option<Inferred>,
    ) {
        let is_declared = declared.is_some();
        let Some(fact) = make_fact(class_path, name, TypeFactKind::Field, declared, inferred)
        else {
            return;
        };
        let bucket = if is_declared {
            &mut self.field_declared
        } else {
            &mut self.field_inferred
        };
        bucket
            .entry(format!("{class_path}\0{name}"))
            .or_default()
            .push(fact);
    }

    /// Declared field types win over what assignments show; each distinct fact is emitted once.
    fn flush_fields(&mut self) {
        let declared = std::mem::take(&mut self.field_declared);
        let inferred = std::mem::take(&mut self.field_inferred);
        for fact in declared.values().flatten() {
            self.push_fact(fact.clone());
        }
        for (key, facts) in inferred {
            if !declared.contains_key(&key) {
                for fact in facts {
                    self.push_fact(fact);
                }
            }
        }
    }

    /// Parameter and return facts of a function (or method) that is a symbol.
    fn on_function(&mut self, function: Node<'a>) {
        let Some(path) = self.symbol_paths.get(&function.id()).cloned() else {
            return;
        };
        let skip_receiver =
            self.method_class.contains_key(&function.id()) && !is_static_method(function);
        for (i, p) in params_of(function).into_iter().enumerate() {
            if p.splat || (i == 0 && skip_receiver) {
                continue;
            }
            let declared = p
                .r#type
                .and_then(|annotation| type_name_of(Some(annotation), TypeMode::Value, 0));
            let inferred = if declared.is_none() {
                infer_from_init(p.value, self)
            } else {
                None
            };
            let Some(fact) = make_fact(&path, p.name, TypeFactKind::Param, declared, inferred)
            else {
                continue;
            };
            if let Some(type_name) = &fact.type_name {
                self.param_types
                    .insert((function.id(), p.name.to_string()), type_name.clone());
            }
            self.push_fact(fact);
        }
        if last_segment(&path) == "__init__" {
            return;
        }
        let return_type = function.child_for_field_name("return_type");
        let declared = return_type.and_then(|t| type_name_of(Some(t), TypeMode::Return, 0));
        // Without an annotation a function returns what its body shows: `return Widget()`, `return self.pool`.
        let inferred = if return_type.is_some() {
            None
        } else {
            self.infer_return(function)
        };
        let fact = make_fact(
            &path,
            last_segment(&path),
            TypeFactKind::Return,
            declared,
            inferred,
        );
        if let Some(fact) = fact {
            self.push_fact(fact);
        }
    }

    /// What the first evident `return <expr>` of `function` (not of a nested function) returns.
    fn infer_return(&self, function: Node<'a>) -> Option<Inferred> {
        let body = function.child_for_field_name("body")?;
        if body.end_position().row - body.start_position().row > RETURN_SCAN_MAX_LINES {
            return None;
        }
        let mut inspected = 0;
        for stmt in body.descendants_of_type(&["return_statement"]) {
            if scope_node_of(stmt) != Some(function) {
                continue; // a `return` of a nested function
            }
            inspected += 1;
            if inspected > 6 {
                break;
            }
            let inferred = infer_from_init(named(stmt).first().copied(), self);
            if inferred.is_some() {
                return inferred;
            }
        }
        None
    }

    /// Local, module-variable and field facts of an assignment: `x = Queue()`, `x: Job = ...` (local or module
    /// level), `queue: Queue = ...` in a class body, `self.queue: Queue = ...` / `self.queue = Queue()` /
    /// `self.queue = queue` (a typed parameter) in a method (fields of the method's class).
    fn on_assignment_facts(&mut self, n: Node<'a>) {
        let left = n.child_for_field_name("left");
        let scope = scope_node_of(n);
        let (Some(left), Some(scope)) = (left, scope) else {
            return;
        };
        let type_node = n.child_for_field_name("type");
        let right = n.child_for_field_name("right");
        let declared = type_node.and_then(|t| type_name_of(Some(t), TypeMode::Value, 0));

        if left.is("identifier") {
            let inferred = if declared.is_none() {
                infer_from_init(right, self)
            } else {
                None
            };
            if scope.is("class_definition") {
                if let Some(class_path) = self.symbol_paths.get(&scope.id()).cloned() {
                    self.add_field(&class_path, left.text(), declared, inferred);
                }
                return;
            }
            let scope_path = if scope.is("module") {
                Some(String::new())
            } else if scope.is("function_definition") {
                self.symbol_paths.get(&scope.id()).cloned()
            } else {
                None
            };
            let Some(scope_path) = scope_path else {
                return;
            };
            let fact = make_fact(
                &scope_path,
                left.text(),
                TypeFactKind::Local,
                declared,
                inferred,
            );
            if let Some(fact) = fact {
                self.push_fact(fact);
            }
            return;
        }

        if !left.is("attribute") || !scope.is("function_definition") {
            return;
        }
        let object = left.child_for_field_name("object");
        let attr = left.child_for_field_name("attribute");
        let info = self.fn_info(scope);
        let (Some(object), Some(attr), Some(receiver)) = (object, attr, &info.receiver) else {
            return;
        };
        if !object.is("identifier") || *receiver.name != *object.text() {
            return;
        }
        let Some(class_path) = &receiver.class_path else {
            return;
        };
        let inferred = if declared.is_none() {
            self.field_inference(right, scope)
        } else {
            None
        };
        self.add_field(class_path, attr.text(), declared, inferred);
    }

    /// What `self.x = <right>` shows about the field. A field fact is evaluated from the class, where the
    /// method's parameters and locals are not visible: a typed parameter contributes its type, and an
    /// initialiser that starts from a parameter says nothing. `q or Queue()` offers both alternatives.
    fn field_inference(&self, right: Option<Node<'a>>, method: Node<'a>) -> Option<Inferred> {
        let alternative = alternatives(right, 0);
        if alternative.len() == 1 {
            return self.field_value(alternative[0], method);
        }
        for each in alternative {
            if let Some(inferred) = self.field_value(each, method) {
                if inferred.type_name.is_some() || inferred.init_call.is_some() {
                    return Some(inferred);
                }
            }
        }
        None
    }

    fn field_value(&self, value: Node<'a>, method: Node<'a>) -> Option<Inferred> {
        if value.is("identifier") {
            let type_name = self
                .param_types
                .get(&(method.id(), value.text().to_string()));
            if let Some(type_name) = type_name {
                return Some(Inferred {
                    type_name: Some(type_name.clone()),
                    ..Inferred::default()
                });
            }
        }
        let inferred = infer_from_init(Some(value), self)?;
        let root: Option<&str> = match &inferred.init_call {
            Some(InitCall { qualifier, name }) => Some(qualifier.first().unwrap_or(name)),
            None => inferred
                .init_chain
                .as_ref()
                .and_then(|chain| chain.first())
                .map(String::as_str),
        };
        if root
            .is_some_and(|root| root != "this" && self.fn_info(method).param_names.contains(root))
        {
            return None;
        }
        Some(inferred)
    }
}

// ── Env ──────────────────────────────────────────────────────────────────────────────────────────

impl Env for Extractor<'_> {
    fn receiver_at(&self, node: Node<'_>) -> Option<Rc<str>> {
        let scope = scope_node_of(node)?;
        if !scope.is("function_definition") && !scope.is("lambda") {
            return None;
        }
        self.fn_info(scope)
            .receiver
            .as_ref()
            .map(|receiver| receiver.name.clone())
    }

    fn dotted(&self) -> &HashSet<String> {
        &self.dotted
    }
}

/// `/^\.([\p{L}_][\p{L}\p{N}_]*)/u`: the submodule a relative import names first (`.queue` of `.queue.jobs`).
static SUBMODULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\.([\p{L}_][\p{L}\p{N}_]*)").expect("SUBMODULE"));

/// The name a direct `x = ...` statement assigns (single-name targets only).
fn direct_target<'t>(stmt: Node<'t>) -> Option<&'t str> {
    if !stmt.is("expression_statement") {
        return None;
    }
    let assignment = named(stmt).first().copied()?;
    let left = if assignment.is("assignment") {
        assignment.child_for_field_name("left")
    } else {
        None
    };
    left.filter(|left| left.is("identifier"))
        .map(|left| left.text())
}

/// Blocks whose assignments are conditional definitions of the scope around them (not loops or `match`).
fn is_conditional_block(kind: &str) -> bool {
    matches!(
        kind,
        "if_statement"
            | "try_statement"
            | "with_statement"
            // the clauses of those (a loop's `else` is under the loop, which already turned assignments off)
            | "elif_clause"
            | "else_clause"
            | "except_clause"
            | "except_group_clause"
            | "finally_clause"
    )
}
