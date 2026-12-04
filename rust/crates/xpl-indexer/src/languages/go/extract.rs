//! Port of `packages/indexer/src/languages/go/extract.ts`.
//!
//! The Go extractor: symbols, reference sites, import bindings and type facts of one file.
//!
//! Two passes over the syntax tree:
//!
//! 1. structure: the top-level declarations become symbols (functions, methods, types with their fields and
//!    interface methods, `var` / `const` specs), plus the facts that hang off them (field types, result types);
//! 2. a flat scan (`descendants_of_type`) for sites (calls, type names, assignments) and for the facts about
//!    local names (parameters, `:=`, `var`, `range`, type switches).
//!
//! Go specifics worth knowing when reading the code:
//!
//! - A symbol's range never includes doc comments (they are separate sibling nodes). A type declaration's
//!   range starts at the type NAME, not at the `type` keyword: the index stores whole lines only, and
//!   `infer_refs` (./implements.rs) takes the start of a type symbol as the site of its `implements` refs.
//! - The receiver variable of a method is emitted as the qualifier root `"this"`.
//! - Embedded struct fields and embedded interface elements are `extends` sites, not symbols (an embedded
//!   field's "name" is its type's name, and a symbol there would swallow the site the resolver needs to find
//!   the struct's bases).
//! - Local names get a type fact even when their type is unknown, with `visible_in` set to Go's scope of the
//!   name (from the end of the declaration to the end of the enclosing block, statement or case clause;
//!   function body for parameters). That makes locals shadow imports, and bare assignments / calls of
//!   locals are dropped rather than resolved to a same-named package-level symbol.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use xpl_core::{Error, SymbolKind};

use crate::ast::{node_span, span_between, span_contains, SpanIndex};
use crate::languages::types::{
    ExportFact, FileContext, FileFacts, ImportBinding, InitCall, SiteDraft, SiteKind, Span,
    SymbolDraft, TypeFact, TypeFactKind,
};
use crate::syntax::{Node, Point};

use super::modules::assumed_package_names;
use super::shapes::{
    call_parts, call_shape, chain_of, field_nodes, first_named, is_type_param, named_children,
    read_shape, receiver_base_name, receiver_name_of, string_value, type_name_of, type_shape,
    type_specs, write_shapes, SiteShape, TypeParamScopes,
};
use super::signature::{GoFileData, Signature};

/// Node types the flat scan looks at (`descendants_of_type` is a single native call).
const SCAN_TYPES: [&str; 15] = [
    "call_expression",
    "type_identifier",
    "qualified_type",
    "assignment_statement",
    "inc_statement",
    "dec_statement",
    "short_var_declaration",
    "var_spec",
    "parameter_declaration",
    "variadic_parameter_declaration",
    "range_clause",
    "type_switch_statement",
    "receive_statement",
    // the leaves a `read` can sit on (see `read_shape`)
    "identifier",
    "field_identifier",
];

/// Nodes that end the scope of a name declared inside them.
const SCOPE_OWNERS: [&str; 9] = [
    "block",
    "expression_case",
    "default_case",
    "type_case",
    "communication_case",
    "if_statement",
    "for_statement",
    "expression_switch_statement",
    "type_switch_statement",
];

/// Predeclared types and the builtin functions nobody redefines. A site naming one of them refers to the
/// language, not to the repository, so it is not emitted (unless the file itself declares a symbol of that
/// name: `type any = interface{}` in old code). `min`, `max` and `clear` are left out on purpose: code from
/// before Go 1.21 defines its own, in whatever file of the package.
const PREDECLARED: [&str; 22] = [
    "bool",
    "byte",
    "comparable",
    "complex64",
    "complex128",
    "error",
    "float32",
    "float64",
    "int",
    "int8",
    "int16",
    "int32",
    "int64",
    "rune",
    "string",
    "uint",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "uintptr",
    "any",
];
const BUILTIN_FUNCTIONS: [&str; 15] = [
    "append", "cap", "close", "complex", "copy", "delete", "imag", "len", "make", "new", "panic",
    "print", "println", "real", "recover",
];

/// Nested anonymous struct fields are symbols down to this depth.
const MAX_STRUCT_DEPTH: usize = 3;

/// What an initialiser / declaration says about a name's type.
#[derive(Default)]
struct Inferred {
    type_name: Option<String>,
    init_call: Option<InitCall>,
    init_chain: Option<Vec<String>>,
}

impl Inferred {
    fn typed(type_name: String) -> Inferred {
        Inferred {
            type_name: Some(type_name),
            ..Inferred::default()
        }
    }
}

fn scope_owner(declaration: Node<'_>) -> Option<Node<'_>> {
    let mut ancestor = declaration.parent();
    while let Some(node) = ancestor {
        if SCOPE_OWNERS.contains(&node.kind()) {
            return Some(node);
        }
        ancestor = node.parent();
    }
    None
}

/// Is this declaration at package level (not inside any function)?
fn is_package_level(node: Node<'_>) -> bool {
    let mut ancestor = node.parent();
    while let Some(current) = ancestor {
        match current.kind() {
            "source_file" => return true,
            "block" | "func_literal" | "function_declaration" | "method_declaration" => {
                return false
            }
            _ => {}
        }
        ancestor = current.parent();
    }
    true
}

/// One method of the file, for `receiver_at`.
struct MethodSpan<'a> {
    start: Point,
    end: Point,
    receiver: Option<&'a str>,
}

struct Extractor<'a> {
    ctx: &'a FileContext<'a>,
    drafts: Vec<SymbolDraft>,
    sites: Vec<SiteDraft>,
    /// Sites whose callee / target is a bare identifier: dropped when a local of that name is in scope.
    /// One flag per site of `sites`.
    bare_sites: Vec<bool>,
    imports: Vec<ImportBinding>,
    exports: Vec<ExportFact>,
    type_facts: Vec<TypeFact>,
    lines: &'a [&'a str],
    /// Positions in `drafts`.
    draft_index: SpanIndex<usize>,
    /// Names of the types declared in this file (a method's parent is its receiver type only if it is here).
    declared_types: HashSet<&'a str>,
    /// Names of every top-level symbol of this file.
    declared_names: HashSet<String>,
    /// Names declared here as aliases (`type X = Y`): the same type as Y, so a wildcard in signatures.
    aliases: HashSet<&'a str>,
    /// For `infer_refs`: method signatures and constraint interfaces of this file.
    data: GoFileData,
    /// Scopes of the local names declared in this file, by name.
    local_scopes: HashMap<&'a str, Vec<Span>>,
    /// Once the scan is over the locals are final: a name with many scopes is looked up in an index.
    scan_done: bool,
    local_indexes: RefCell<HashMap<&'a str, SpanIndex<()>>>,
    type_params: TypeParamScopes<'a>,
    /// The methods of the file in source order, for `receiver_at`.
    methods: Vec<MethodSpan<'a>>,
    /// Identifiers and selector fields a `read` may sit on, in source order (decided once every local is known).
    read_leaves: Vec<Node<'a>>,
    /// The names the file's imports bind (packages, not variables).
    import_names: HashSet<&'a str>,
}

impl<'a> Extractor<'a> {
    fn new(ctx: &'a FileContext<'a>) -> Extractor<'a> {
        Extractor {
            ctx,
            drafts: Vec::new(),
            sites: Vec::new(),
            bare_sites: Vec::new(),
            imports: Vec::new(),
            exports: Vec::new(),
            type_facts: Vec::new(),
            lines: ctx.lines,
            draft_index: SpanIndex::new([]),
            declared_types: HashSet::new(),
            declared_names: HashSet::new(),
            aliases: HashSet::new(),
            data: GoFileData::default(),
            local_scopes: HashMap::new(),
            scan_done: false,
            local_indexes: RefCell::new(HashMap::new()),
            type_params: TypeParamScopes {
                enabled: true,
                names: RefCell::new(HashMap::new()),
            },
            methods: Vec::new(),
            read_leaves: Vec::new(),
            import_names: HashSet::new(),
        }
    }

    fn run(mut self) -> Result<FileFacts, Error> {
        let root = self.ctx.tree.root_node();
        // Type parameters are only looked for in files that have generics (a cheap native scan).
        self.type_params.enabled = !root
            .descendants_of_type(&["type_parameter_list", "generic_type"])
            .is_empty();
        let top_level = root.named_children();
        for node in &top_level {
            if !node.is("type_declaration") {
                continue;
            }
            for spec in type_specs(*node) {
                let Some(name) = spec.child_for_field_name("name") else {
                    continue;
                };
                self.declared_types.insert(name.text());
                if spec.is("type_alias") {
                    self.aliases.insert(name.text());
                }
            }
        }
        for node in &top_level {
            if node.is("method_declaration") {
                self.methods.push(MethodSpan {
                    start: node.start_position(),
                    end: node.end_position(),
                    receiver: receiver_name_of(*node),
                });
            }
        }
        for node in &top_level {
            self.top_level(*node);
        }
        for draft in &self.drafts {
            if !draft.path.contains('.') {
                self.declared_names.insert(draft.path.clone());
            }
        }
        self.draft_index = SpanIndex::new(
            self.drafts
                .iter()
                .enumerate()
                .map(|(i, draft)| (draft.range, i)),
        );
        self.scan(root);
        let sites = std::mem::take(&mut self.sites);
        let sites = sites
            .into_iter()
            .enumerate()
            .filter(|(i, site)| !self.shadowed(*i, site))
            .map(|(_, site)| site)
            .collect();
        let data =
            serde_json::to_value(&self.data).map_err(|error| Error::new(error.to_string()))?;
        Ok(FileFacts {
            symbols: self.drafts,
            sites,
            imports: self.imports,
            type_facts: self.type_facts,
            exports: self.exports,
            warnings: Vec::new(),
            data: Some(data),
        })
    }

    // ── symbols ────────────────────────────────────────────────────────────────────────────────────

    fn emit(
        &mut self,
        path: String,
        kind: SymbolKind,
        first: Node<'a>,
        last: Node<'a>,
        parent_path: Option<&str>,
    ) {
        let mut draft = SymbolDraft::new(path, kind, span_between(first, last, self.lines));
        draft.parent_path = parent_path.map(str::to_string);
        self.drafts.push(draft);
    }

    fn top_level(&mut self, node: Node<'a>) {
        match node.kind() {
            "import_declaration" => self.import_declaration(node),
            "function_declaration" => self.function_declaration(node),
            "method_declaration" => self.method_declaration(node),
            "type_declaration" => self.type_declaration(node),
            "const_declaration" => {
                let mut specs = node.named_children();
                specs.retain(|c| c.is("const_spec"));
                self.value_declaration(node, &specs);
            }
            "var_declaration" => {
                let mut specs: Vec<Node<'a>> = Vec::new();
                for child in node.named_children() {
                    if child.is("var_spec") {
                        specs.push(child);
                    } else if child.is("var_spec_list") {
                        for spec in child.named_children() {
                            if spec.is("var_spec") {
                                specs.push(spec);
                            }
                        }
                    }
                }
                self.value_declaration(node, &specs);
            }
            "ERROR" => {
                for child in node.named_children() {
                    self.top_level(child);
                }
            }
            _ => {}
        }
    }

    fn function_declaration(&mut self, node: Node<'a>) {
        let Some(name) = node.child_for_field_name("name") else {
            return;
        };
        let name = name.text();
        if name.is_empty() || name == "_" {
            return;
        }
        self.emit(name.to_string(), SymbolKind::Function, node, node, None);
        self.return_fact(name, name, node.child_for_field_name("result"));
    }

    fn method_declaration(&mut self, node: Node<'a>) {
        let name = node.child_for_field_name("name");
        let owner = receiver_base_name(node);
        let (Some(name), Some(owner)) = (name, owner) else {
            return;
        };
        let name = name.text();
        if name.is_empty() || name == "_" {
            return;
        }
        let path = format!("{owner}.{name}");
        let parent = self
            .declared_types
            .contains(owner.as_str())
            .then_some(owner.as_str());
        self.emit(path.clone(), SymbolKind::Method, node, node, parent);
        self.return_fact(&path, name, node.child_for_field_name("result"));
        let signature = self.signature(node);
        self.data.signatures.insert(path, signature);
    }

    fn type_declaration(&mut self, declaration: Node<'a>) {
        let grouped = declaration.children().iter().any(|c| c.is("("));
        for spec in type_specs(declaration) {
            let Some(name_node) = spec.child_for_field_name("name") else {
                continue;
            };
            let path = name_node.text();
            if path.is_empty() || path == "_" {
                continue;
            }
            let ty = spec.child_for_field_name("type");
            let kind = match ty.map(Node::kind) {
                Some("struct_type") => SymbolKind::Class,
                Some("interface_type") => SymbolKind::Interface,
                _ => SymbolKind::Type,
            };
            self.emit(
                path.to_string(),
                kind,
                name_node,
                if grouped { spec } else { declaration },
                None,
            );
            match ty {
                Some(ty) if ty.is("struct_type") => self.struct_fields(ty, path, 0),
                Some(ty) if ty.is("interface_type") => {
                    self.interface_methods(ty, path);
                    if self.declares_type_set(ty) {
                        self.data.constraints.push(path.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    /// Does the interface list types (`~int | string`, `int`, `comparable`)? Then it is a constraint.
    fn declares_type_set(&self, iface: Node<'a>) -> bool {
        for elem in iface.named_children() {
            if !elem.is("type_elem") {
                continue;
            }
            let parts = named_children(elem);
            if parts.len() != 1 {
                return true; // a union
            }
            let only = parts[0];
            if only.is("negated_type") {
                return true; // ~T
            }
            // a lone name: an embedded interface, unless it is a predeclared type that is no interface
            if only.is("type_identifier") {
                let name = only.text();
                if name == "comparable"
                    || (PREDECLARED.contains(&name) && name != "error" && name != "any")
                {
                    return true;
                }
            } else if !only.is("qualified_type") && !only.is("generic_type") {
                return true; // a literal type: []byte, map[K]V, ...
            }
        }
        false
    }

    /// Fields of a struct type: `Type.field` symbols (embedded fields are `extends` sites, see the file comment).
    fn struct_fields(&mut self, structure: Node<'a>, path: &str, depth: usize) {
        let Some(list) = structure
            .named_children()
            .into_iter()
            .find(|c| c.is("field_declaration_list"))
        else {
            return;
        };
        for field in list.named_children() {
            if !field.is("field_declaration") {
                continue;
            }
            let ty = field.child_for_field_name("type");
            let names = field_nodes(field, "name");
            if names.is_empty() {
                // Embedded: the field is named like its type (`*pkg.T[int]` -> T).
                if depth == 0 {
                    self.embedded_field_fact(path, ty);
                }
                continue;
            }
            for (i, name) in names.iter().enumerate() {
                let text = name.text();
                if text == "_" || text.is_empty() {
                    continue;
                }
                let member_path = format!("{path}.{text}");
                // `a, b int`: each name's range starts at the name, so a definition is attributed to its own field.
                self.emit(
                    member_path.clone(),
                    SymbolKind::Variable,
                    if i == 0 { field } else { *name },
                    field,
                    Some(path),
                );
                if depth == 0 {
                    self.field_fact(path, text, ty);
                }
                if let Some(ty) = ty.filter(|ty| ty.is("struct_type")) {
                    if depth < MAX_STRUCT_DEPTH {
                        self.struct_fields(ty, &member_path, depth + 1);
                    }
                }
            }
        }
    }

    fn interface_methods(&mut self, iface: Node<'a>, path: &str) {
        for member in iface.named_children() {
            if !member.is("method_elem") {
                continue;
            }
            let Some(name) = member.child_for_field_name("name") else {
                continue;
            };
            let name = name.text();
            if name.is_empty() || name == "_" {
                continue;
            }
            let member_path = format!("{path}.{name}");
            self.emit(
                member_path.clone(),
                SymbolKind::Method,
                member,
                member,
                Some(path),
            );
            self.return_fact(&member_path, name, member.child_for_field_name("result"));
            let signature = self.signature(member);
            self.data.signatures.insert(member_path, signature);
        }
    }

    // ── signatures ─────────────────────────────────────────────────────────────────────────────────

    /// The coarse signature of a method declaration / interface method (see ./signature.rs).
    fn signature(&self, method: Node<'a>) -> Signature {
        let result = method.child_for_field_name("result");
        Signature {
            params: self.parameter_types(method.child_for_field_name("parameters")),
            results: match result {
                Some(result) if result.is("parameter_list") => self.parameter_types(Some(result)),
                Some(result) => vec![self.signature_type(Some(result), 0)],
                None => Vec::new(),
            },
        }
    }

    /// One entry per parameter: `a, b int` is two ints, `...T` is a variadic.
    fn parameter_types(&self, list: Option<Node<'a>>) -> Vec<String> {
        let mut out = Vec::new();
        let Some(list) = list else {
            return out;
        };
        for declaration in named_children(list) {
            let ty = self.signature_type(declaration.child_for_field_name("type"), 0);
            if declaration.is("variadic_parameter_declaration") {
                out.push(format!("...{ty}"));
            } else if declaration.is("parameter_declaration") {
                let count = field_nodes(declaration, "name").len().max(1);
                for _ in 0..count {
                    out.push(ty.clone());
                }
            }
        }
        out
    }

    /// A type as a comparable string: package qualifiers and type arguments dropped, pointers and composite
    /// shapes kept, and `?` for what cannot be told (type parameters, local aliases, anything unusual).
    fn signature_type(&self, node: Option<Node<'a>>, depth: usize) -> String {
        let unknown = || "?".to_string();
        let Some(node) = node else {
            return unknown();
        };
        if depth > 6 {
            return unknown();
        }
        match node.kind() {
            "type_identifier" => {
                let name = node.text();
                if self.aliases.contains(name) || is_type_param(node, name, Some(&self.type_params))
                {
                    return unknown();
                }
                match name {
                    "uint8" => "byte",
                    "int32" => "rune",
                    name => name,
                }
                .to_string()
            }
            "qualified_type" => node
                .child_for_field_name("name")
                .map_or_else(unknown, |name| name.text().to_string()),
            "generic_type" => self.signature_type(node.child_for_field_name("type"), depth + 1),
            "pointer_type" => {
                let inner = first_named(node);
                format!("*{}", self.signature_type(inner, depth + 1))
            }
            "parenthesized_type" => self.signature_type(first_named(node), depth + 1),
            "slice_type" => format!(
                "[]{}",
                self.signature_type(node.child_for_field_name("element"), depth + 1)
            ),
            "array_type" => format!(
                "[{}]{}",
                node.child_for_field_name("length").map_or("", Node::text),
                self.signature_type(node.child_for_field_name("element"), depth + 1)
            ),
            "map_type" => format!(
                "map[{}]{}",
                self.signature_type(node.child_for_field_name("key"), depth + 1),
                self.signature_type(node.child_for_field_name("value"), depth + 1)
            ),
            "channel_type" => format!(
                "chan {}",
                self.signature_type(node.child_for_field_name("value"), depth + 1)
            ),
            "function_type" => {
                let results = match node.child_for_field_name("result") {
                    Some(result) if result.is("parameter_list") => {
                        self.parameter_types(Some(result))
                    }
                    Some(result) => vec![self.signature_type(Some(result), depth + 1)],
                    None => Vec::new(),
                };
                format!(
                    "func({})({})",
                    self.parameter_types(node.child_for_field_name("parameters"))
                        .join(","),
                    results.join(",")
                )
            }
            "interface_type" => if named_children(node).is_empty() {
                "any"
            } else {
                "interface"
            }
            .to_string(),
            "struct_type" => "struct".to_string(),
            _ => unknown(),
        }
    }

    /// `var` / `const` specs: one variable per name; a group's specs are ranged one by one.
    fn value_declaration(&mut self, declaration: Node<'a>, specs: &[Node<'a>]) {
        let grouped = declaration.children().iter().any(|c| c.is("("))
            || declaration
                .named_children()
                .iter()
                .any(|c| c.is("var_spec_list"));
        for spec in specs {
            let holder = if grouped { *spec } else { declaration };
            // `a, b = 1, 2`: each name's range starts at the name, so a definition is attributed to its own symbol.
            for (i, name) in field_nodes(*spec, "name").into_iter().enumerate() {
                let text = name.text();
                if text.is_empty() || text == "_" {
                    continue;
                }
                self.emit(
                    text.to_string(),
                    SymbolKind::Variable,
                    if i == 0 { holder } else { name },
                    holder,
                    None,
                );
            }
        }
    }

    // ── facts hanging off declarations ─────────────────────────────────────────────────────────────

    /// `type_name_of` for a declaration's type; `None` when the type has no name (slice, map, function...) or
    /// names a type parameter in scope, which says nothing about the declared name.
    fn declared_type_name(&self, ty: Node<'a>) -> Option<String> {
        let name = type_name_of(Some(ty), 0)?;
        if name.is_empty() {
            return None;
        }
        if !name.contains('.') && is_type_param(ty, &name, Some(&self.type_params)) {
            return None;
        }
        Some(name)
    }

    fn field_fact(&mut self, struct_path: &str, name: &str, ty: Option<Node<'a>>) {
        if let Some(type_name) = ty.and_then(|ty| self.declared_type_name(ty)) {
            let mut fact = TypeFact::new(struct_path, name, TypeFactKind::Field);
            fact.type_name = Some(type_name);
            self.type_facts.push(fact);
        }
    }

    fn embedded_field_fact(&mut self, struct_path: &str, ty: Option<Node<'a>>) {
        let Some(type_name) = ty.and_then(|ty| self.declared_type_name(ty)) else {
            return;
        };
        let name = match type_name.rfind('.') {
            Some(dot) => &type_name[dot + 1..],
            None => type_name.as_str(),
        };
        let mut fact = TypeFact::new(struct_path, name, TypeFactKind::Field);
        fact.type_name = Some(type_name.clone());
        self.type_facts.push(fact);
    }

    /// The declared type of the first result, unless it is `error` (the value `x, err := f()` binds to `x`).
    fn return_fact(&mut self, path: &str, name: &str, result: Option<Node<'a>>) {
        let Some(result) = result else {
            return;
        };
        let first = if result.is("parameter_list") {
            first_named(result).and_then(|first| first.child_for_field_name("type"))
        } else {
            Some(result)
        };
        let Some(type_name) = first.and_then(|first| self.declared_type_name(first)) else {
            return;
        };
        if type_name == "error" {
            return;
        }
        let mut fact = TypeFact::new(path, name, TypeFactKind::Return);
        fact.type_name = Some(type_name);
        self.type_facts.push(fact);
    }

    // ── imports ────────────────────────────────────────────────────────────────────────────────────

    fn import_declaration(&mut self, declaration: Node<'a>) {
        for child in declaration.named_children() {
            if child.is("import_spec") {
                self.import_spec(child);
            } else if child.is("import_spec_list") {
                for spec in child.named_children() {
                    if spec.is("import_spec") {
                        self.import_spec(spec);
                    }
                }
            }
        }
    }

    fn import_spec(&mut self, spec: Node<'a>) {
        let Some(path) = spec.child_for_field_name("path") else {
            return;
        };
        let module = string_value(path);
        if module.is_empty() {
            return;
        }
        let alias = spec.child_for_field_name("name");
        let site = node_span(spec, self.lines);
        let local_names = match alias {
            Some(alias) => vec![alias.text()],
            None => assumed_package_names(module),
        };
        for local_name in local_names {
            self.imports.push(ImportBinding {
                local_name: local_name.to_string(),
                module: module.to_string(),
                imported_name: None,
                site,
                implicit: false,
                type_only: false,
            });
            self.import_names.insert(local_name);
        }
        // `import . "pkg"` brings every exported name of pkg into the file: like a star import.
        if alias.is_some_and(|alias| alias.is("dot")) {
            self.exports.push(ExportFact {
                name: "*".to_string(),
                module: Some(module.to_string()),
                site: Some(site),
                ..ExportFact::default()
            });
        }
    }

    // ── the flat scan ──────────────────────────────────────────────────────────────────────────────

    fn scan(&mut self, root: Node<'a>) {
        for n in root.descendants_of_type(&SCAN_TYPES) {
            match n.kind() {
                "call_expression" => {
                    if let Some(shape) = call_shape(n, self.lines) {
                        self.push_shape(shape);
                    }
                }
                "type_identifier" | "qualified_type" => self.on_type_name(n),
                "assignment_statement" | "inc_statement" | "dec_statement" => {
                    for shape in write_shapes(n, self.lines) {
                        self.push_shape(shape);
                    }
                }
                "short_var_declaration" => self.on_short_var_declaration(n),
                "var_spec" => self.on_var_spec(n),
                "parameter_declaration" | "variadic_parameter_declaration" => self.on_parameter(n),
                "range_clause" => self.on_range(n),
                "type_switch_statement" => self.on_type_switch(n),
                "receive_statement" => self.on_receive(n),
                "identifier" | "field_identifier" => self.read_leaves.push(n),
                _ => {}
            }
        }
        self.scan_done = true;
        for leaf in std::mem::take(&mut self.read_leaves) {
            self.on_read(leaf);
        }
    }

    /// A read of a package variable or of a field. Bare names that are locals are dropped with the other bare
    /// sites (`shadowed`); the names of the language, the receiver and the packages of the file's imports are
    /// not variables to read.
    fn on_read(&mut self, leaf: Node<'a>) {
        if leaf.is("identifier") {
            // What is dropped below for a bare name, asked before the walk up the tree that `read_shape` takes
            // (most names are locals): the names of the language, the packages of the imports, the receiver, and
            // the locals in scope (the sites `shadowed` would remove at the end).
            let name = leaf.text();
            if !self.declared_names.contains(name)
                && (PREDECLARED.contains(&name)
                    || BUILTIN_FUNCTIONS.contains(&name)
                    || self.import_names.contains(name))
            {
                return;
            }
            let at = node_span(leaf, self.lines);
            if self.is_local_at(name, at.start_line, at.start_col) {
                return;
            }
            if self.receiver_at(leaf) == Some(name) {
                return;
            }
        }
        let Some(shape) = read_shape(leaf, self.lines) else {
            return;
        };
        self.push_shape(shape);
    }

    fn on_type_name(&mut self, n: Node<'a>) {
        if n.is("type_identifier") {
            if n.parent().is_some_and(|p| p.is("qualified_type")) {
                return; // reported as the qualified name
            }
            // `int`, `string`, ...: the language's own types (`error` stays: it can be embedded in an interface).
            let text = n.text();
            if text != "error" && PREDECLARED.contains(&text) && !self.declared_names.contains(text)
            {
                return;
            }
        }
        if let Some(shape) = type_shape(n, self.lines, Some(&self.type_params)) {
            self.push_shape(shape);
        }
    }

    /// The variable a method's receiver is bound to at `node` (`q` in `func (q *Queue) Pop()`), if any and if
    /// no local of the same name (a closure's parameter, a `:=`) hides it there.
    fn receiver_at(&self, node: Node<'a>) -> Option<&'a str> {
        let at = node.start_position();
        // Methods do not nest and are in source order: binary search for the last one starting at or before `at`.
        let found = self
            .methods
            .partition_point(|method| method.start <= at)
            .checked_sub(1)?;
        let method = &self.methods[found];
        let receiver = method.receiver.filter(|receiver| !receiver.is_empty())?;
        if at >= method.end {
            return None;
        }
        if self.is_local_at(receiver, at.row as i64 + 1, at.column as i64 + 1) {
            None
        } else {
            Some(receiver)
        }
    }

    fn chain(&self, node: Node<'a>) -> Option<Vec<String>> {
        chain_of(Some(node), self.receiver_at(node), 0)
    }

    fn push_shape(&mut self, shape: SiteShape<'a>) {
        let qualifier = match shape.qualifier {
            Some(ref qualifier) => qualifier.clone(),
            None => match shape.operand {
                Some(operand) => {
                    let Some(qualifier) = self.chain(operand) else {
                        return; // a receiver that cannot be spelled (`arr[0].Run()`)
                    };
                    qualifier
                }
                None => Vec::new(),
            },
        };
        if qualifier.is_empty() && self.is_language_name(&shape) {
            return;
        }
        let bare = matches!(
            shape.kind,
            SiteKind::Call | SiteKind::Write | SiteKind::Read
        ) && qualifier.is_empty()
            && shape.core.is("identifier");
        self.sites.push(SiteDraft::new(
            shape.kind, shape.name, qualifier, shape.site,
        ));
        self.bare_sites.push(bare);
    }

    /// `int`, `error`, `len(...)`, `string(b)`: names of the language itself (see PREDECLARED).
    fn is_language_name(&self, shape: &SiteShape<'a>) -> bool {
        if self.declared_names.contains(shape.name) {
            return false;
        }
        if shape.kind == SiteKind::TypeRef {
            return PREDECLARED.contains(&shape.name);
        }
        if shape.kind == SiteKind::Call && shape.core.is("identifier") {
            return BUILTIN_FUNCTIONS.contains(&shape.name) || PREDECLARED.contains(&shape.name);
        }
        false
    }

    /// Is `name` already a variable of the scope that ends where `scope` ends, at the 1-based position?
    fn declared_in_scope(&self, name: &str, scope: &Span, line: i64, col: i64) -> bool {
        self.local_scopes.get(name).is_some_and(|scopes| {
            scopes.iter().any(|s| {
                s.end_line == scope.end_line
                    && s.end_col == scope.end_col
                    && span_contains(s, line, col)
            })
        })
    }

    /// Is a local variable called `name` in scope at the 1-based position?
    fn is_local_at(&self, name: &str, line: i64, col: i64) -> bool {
        let Some((key, scopes)) = self.local_scopes.get_key_value(name) else {
            return false;
        };
        if !self.scan_done || scopes.len() <= 8 {
            return scopes.iter().any(|scope| span_contains(scope, line, col));
        }
        // `err` has a scope in nearly every function; every use of it asks
        let mut indexes = self.local_indexes.borrow_mut();
        let index = indexes
            .entry(key)
            .or_insert_with(|| SpanIndex::new(scopes.iter().map(|span| (*span, ()))));
        index.innermost(line, col).is_some()
    }

    /// A bare `name(...)` / `name = ...` where a local `name` is in scope refers to the local, not a package-level symbol.
    fn shadowed(&self, index: usize, site: &SiteDraft) -> bool {
        self.bare_sites[index]
            && self.is_local_at(&site.name, site.site.start_line, site.site.start_col)
    }

    // ── local names ────────────────────────────────────────────────────────────────────────────────

    /// Path of the symbol a declaration at `node` belongs to (`""` outside any symbol).
    fn scope_path_of(&self, node: Node<'a>) -> String {
        let start = node.start_position();
        self.draft_index
            .innermost(start.row as i64 + 1, start.column as i64 + 1)
            .map(|&i| self.drafts[i].path.clone())
            .unwrap_or_default()
    }

    /// From the end of `declaration` to the end of the block / statement / clause it is declared in.
    fn scope_after(&self, declaration: Node<'a>) -> Option<Span> {
        let owner = scope_owner(declaration)?;
        let end = node_span(owner, self.lines);
        let declared = declaration.end_position();
        Some(Span {
            start_line: declared.row as i64 + 1,
            start_col: declared.column as i64 + 1,
            end_line: end.end_line,
            end_col: end.end_col,
        })
    }

    fn declare_local(
        &mut self,
        name_node: Node<'a>,
        scope: Span,
        kind: TypeFactKind,
        info: Option<Inferred>,
    ) {
        let name = name_node.text();
        if name.is_empty() || name == "_" {
            return;
        }
        let mut fact = TypeFact::new(self.scope_path_of(name_node), name, kind);
        fact.visible_in = Some(scope);
        Self::apply_inferred(&mut fact, info);
        self.type_facts.push(fact);
        self.local_scopes.entry(name).or_default().push(scope);
    }

    fn apply_inferred(fact: &mut TypeFact, info: Option<Inferred>) {
        let Some(info) = info else {
            return;
        };
        if info.type_name.is_some() {
            fact.type_name = info.type_name;
        } else if info.init_call.is_some() {
            fact.init_call = info.init_call;
        } else if info.init_chain.is_some() {
            fact.init_chain = info.init_chain;
        }
    }

    fn on_short_var_declaration(&mut self, n: Node<'a>) {
        let left = n.child_for_field_name("left");
        let right = n.child_for_field_name("right");
        let scope = self.scope_after(n);
        let (Some(left), Some(scope)) = (left, scope) else {
            return;
        };
        let names = named_children(left);
        let values = right.map(named_children).unwrap_or_default();
        let at = n.start_position();
        for (i, name_node) in names.iter().enumerate() {
            if !name_node.is("identifier") {
                continue;
            }
            // `x, err := f()` where `err` is already declared in this very scope (or is a parameter / named
            // result) assigns to it: no new variable.
            if self.declared_in_scope(
                name_node.text(),
                &scope,
                at.row as i64 + 1,
                at.column as i64 + 1,
            ) {
                continue;
            }
            // `a, b := x, y` pairs them up; `v, err := f()` / `v, ok := x.(T)` types the first name only.
            let value = if values.len() == names.len() {
                values.get(i)
            } else if i == 0 {
                values.first()
            } else {
                None
            };
            let info = value.and_then(|value| self.infer_from_init(*value));
            self.declare_local(*name_node, scope, TypeFactKind::Local, info);
        }
    }

    fn on_var_spec(&mut self, n: Node<'a>) {
        let names = field_nodes(n, "name");
        let ty = n.child_for_field_name("type");
        let values = n
            .child_for_field_name("value")
            .map(named_children)
            .unwrap_or_default();
        let package_level = is_package_level(n);
        let scope = if package_level {
            None
        } else {
            self.scope_after(n)
        };
        if !package_level && scope.is_none() {
            return;
        }
        for (i, name_node) in names.iter().enumerate() {
            let mut info: Option<Inferred> = None;
            if let Some(ty) = ty {
                if let Some(type_name) = self.declared_type_name(ty) {
                    info = Some(Inferred::typed(type_name));
                }
            } else {
                let value = if values.len() == names.len() {
                    values.get(i)
                } else if i == 0 {
                    values.first()
                } else {
                    None
                };
                if let Some(value) = value {
                    info = self.infer_from_init(*value);
                }
            }
            if let Some(scope) = scope {
                self.declare_local(*name_node, scope, TypeFactKind::Local, info);
            } else if name_node.text() != "_" && !name_node.text().is_empty() {
                // Package level: visible in the whole package (facts are per file, so other files do not see it).
                let mut fact = TypeFact::new("", name_node.text(), TypeFactKind::Local);
                Self::apply_inferred(&mut fact, info);
                self.type_facts.push(fact);
            }
        }
    }

    fn on_parameter(&mut self, n: Node<'a>) {
        let Some(list) = n.parent() else {
            return;
        };
        let Some(owner) = list.parent() else {
            return;
        };
        if !owner.is("function_declaration")
            && !owner.is("method_declaration")
            && !owner.is("func_literal")
        {
            return;
        }
        // Parameters and named results; not the receiver, not function *types*.
        if owner.child_for_field_name("parameters") != Some(list)
            && owner.child_for_field_name("result") != Some(list)
        {
            return;
        }
        let Some(body) = owner.child_for_field_name("body") else {
            return;
        };
        let ty = if n.is("parameter_declaration") {
            n.child_for_field_name("type")
        } else {
            None
        };
        let type_name = ty.and_then(|ty| self.declared_type_name(ty));
        // A parameter is in scope in the function body only (its type in the signature is not shadowed by it).
        let scope = node_span(body, self.lines);
        for name_node in field_nodes(n, "name") {
            self.declare_local(
                name_node,
                scope,
                TypeFactKind::Param,
                type_name.clone().map(Inferred::typed),
            );
        }
    }

    fn on_range(&mut self, n: Node<'a>) {
        if !n.children().iter().any(|c| c.is(":=")) {
            return;
        }
        let left = n.child_for_field_name("left");
        let body = n
            .parent()
            .filter(|parent| parent.is("for_statement"))
            .and_then(|parent| parent.child_for_field_name("body"));
        let (Some(left), Some(body)) = (left, body) else {
            return;
        };
        let scope = node_span(body, self.lines);
        for name_node in named_children(left) {
            if name_node.is("identifier") {
                self.declare_local(name_node, scope, TypeFactKind::Local, None);
            }
        }
    }

    /// `switch v := x.(type) { case *A: ... }`: in a single-type clause `v` has that type.
    fn on_type_switch(&mut self, n: Node<'a>) {
        let alias = n.child_for_field_name("alias");
        let name_node = alias.and_then(|alias| named_children(alias).first().copied());
        let Some(name_node) = name_node.filter(|name_node| name_node.is("identifier")) else {
            return;
        };
        for clause in n.named_children() {
            if !clause.is("type_case") && !clause.is("default_case") {
                continue;
            }
            let types = if clause.is("type_case") {
                field_nodes(clause, "type")
            } else {
                Vec::new()
            };
            let type_name = if types.len() == 1 {
                self.declared_type_name(types[0])
            } else {
                None
            };
            self.declare_local(
                name_node,
                node_span(clause, self.lines),
                TypeFactKind::Local,
                type_name.map(Inferred::typed),
            );
        }
    }

    /// `case v := <-ch:` of a select statement.
    fn on_receive(&mut self, n: Node<'a>) {
        if !n.children().iter().any(|c| c.is(":=")) {
            return;
        }
        let left = n.child_for_field_name("left");
        let clause = n.parent();
        let (Some(left), Some(clause)) = (left, clause) else {
            return;
        };
        let scope = node_span(clause, self.lines);
        for name_node in named_children(left) {
            if name_node.is("identifier") {
                self.declare_local(name_node, scope, TypeFactKind::Local, None);
            }
        }
    }

    /// What an initialiser evidently is: `&T{}`, `T{}`, `new(T)`, `f()`, `pkg.New()`, `x.(T)`, `T(x)`, an alias.
    fn infer_from_init(&self, expr: Node<'a>) -> Option<Inferred> {
        let mut n = Some(expr);
        let mut i = 0;
        while let Some(current) = n {
            if i >= 8 {
                break;
            }
            if current.is("parenthesized_expression") {
                n = first_named(current);
            } else if current.is("unary_expression")
                && matches!(
                    current.child_for_field_name("operator").map(Node::text),
                    Some("&" | "*")
                )
            {
                n = current.child_for_field_name("operand");
            } else {
                break;
            }
            i += 1;
        }
        let n = n?;
        match n.kind() {
            "composite_literal" => self
                .declared_type_name(n.child_for_field_name("type").unwrap_or(n))
                .map(Inferred::typed),
            "type_conversion_expression" | "type_assertion_expression" => n
                .child_for_field_name("type")
                .and_then(|ty| self.declared_type_name(ty))
                .map(Inferred::typed),
            "call_expression" => {
                let function = n
                    .child_for_field_name("function")
                    .filter(|function| function.is("identifier"))
                    .map(Node::text);
                if function == Some("new") {
                    return n
                        .child_for_field_name("arguments")
                        .and_then(first_named)
                        .and_then(|ty| self.declared_type_name(ty))
                        .map(Inferred::typed);
                }
                if function == Some("make") {
                    return None;
                }
                let parts = call_parts(n)?;
                let mut qualifier = match parts.operand {
                    Some(operand) => self.chain(operand)?,
                    None => Vec::new(),
                };
                // `(*T)(x)` is a conversion: the value has type T.
                if parts.conversion {
                    qualifier.push(parts.name.to_string());
                    return Some(Inferred::typed(qualifier.join(".")));
                }
                Some(Inferred {
                    init_call: Some(InitCall {
                        qualifier,
                        name: parts.name.to_string(),
                    }),
                    ..Inferred::default()
                })
            }
            "identifier" | "selector_expression" => {
                // An alias: `q := r.queue`, `w := worker`.
                let chain = self.chain(n)?;
                (chain.len() <= 6).then(|| Inferred {
                    init_chain: Some(chain),
                    ..Inferred::default()
                })
            }
            _ => None,
        }
    }
}

/// Extract the facts of one parsed Go file.
pub fn extract_go(ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
    Extractor::new(ctx).run()
}
