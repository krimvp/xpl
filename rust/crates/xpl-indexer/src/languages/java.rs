//! Port of `packages/indexer/src/languages/java.ts`.
//!
//! Java syntax facts. Resolution remains in the shared heuristic resolver.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use xpl_core::util::{cmp, is_js_whitespace, js_slice, js_trim, js_trim_end};
use xpl_core::{AnalysisCapabilities, Error, FileLanguage, FilePath, SymbolKind};

use crate::analysis::{HEURISTIC_SUPPORT, STRUCTURE_SUPPORT};
use crate::ast::{node_span, span_contains, span_line_count};
use crate::languages::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, ImportBinding, LanguagePack,
    PackRefs, PackageScope, RepoView, SiteDraft, SiteKind, Span, SymbolDraft, TypeFact,
    TypeFactKind,
};
use crate::syntax::Node;
use crate::wasm_files::GrammarId;

/// A site, and where its name is: what `classify_site` looks a position up in.
#[derive(Clone, Copy)]
struct LocatedSite {
    kind: SiteKind,
    site: Span,
    name: Span,
}

/// What `extract` found for a tree, kept in `tree.cache()` for `classify_site` (TypeScript's
/// `classificationCache`).
struct Located(Vec<LocatedSite>);

fn type_declaration_kind(node_type: &str) -> Option<SymbolKind> {
    match node_type {
        "class_declaration" => Some(SymbolKind::Class),
        "interface_declaration" => Some(SymbolKind::Interface),
        "enum_declaration" => Some(SymbolKind::Enum),
        "record_declaration" => Some(SymbolKind::Class),
        "annotation_type_declaration" => Some(SymbolKind::Interface),
        _ => None,
    }
}

fn is_type_node(node_type: &str) -> bool {
    matches!(node_type, "type_identifier" | "scoped_type_identifier")
}

const PRIMITIVES: [&str; 10] = [
    "void", "boolean", "byte", "char", "double", "float", "int", "long", "short", "var",
];

fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    node.child_for_field_name(name)
}

fn name_of(node: Option<Node<'_>>) -> Option<&str> {
    let node = node?;
    if is_type_node(node.kind()) || node.is("identifier") {
        return Some(node.text());
    }
    if node.is("generic_type") || node.is("array_type") {
        return name_of(node.named_child(0));
    }
    None
}

fn last_name(node: Node<'_>) -> Node<'_> {
    if node.is("generic_type") || node.is("array_type") {
        if let Some(first) = node.named_child(0) {
            return last_name(first);
        }
    }
    field(node, "name")
        .or_else(|| node.last_named_child())
        .unwrap_or(node)
}

fn receiver(node: Option<Node<'_>>) -> Option<Vec<String>> {
    let Some(node) = node else {
        return Some(Vec::new());
    };
    match node.kind() {
        "this" | "super" | "identifier" | "type_identifier" => Some(vec![node.text().to_string()]),
        "field_access" => {
            let mut base = receiver(field(node, "object"))?;
            let member = field(node, "field")?;
            base.push(member.text().to_string());
            Some(base)
        }
        "scoped_identifier" | "scoped_type_identifier" => {
            Some(node.text().split('.').map(str::to_string).collect())
        }
        "parenthesized_expression" => receiver(node.named_child(0)),
        _ => None,
    }
}

/// The members a class body declares by name, for bare names inside its methods.
struct ClassScope<'t> {
    path: String,
    fields: HashSet<&'t str>,
    methods: HashSet<&'t str>,
}

fn class_scope<'t>(path: &str, declaration: Node<'t>) -> ClassScope<'t> {
    let mut scope = ClassScope {
        path: path.to_string(),
        fields: HashSet::new(),
        methods: HashSet::new(),
    };
    let body = field(declaration, "body");
    let members = body.map(Node::named_children).unwrap_or_default();
    for member in &members {
        if member.is("method_declaration") {
            if let Some(name) = field(*member, "name") {
                scope.methods.insert(name.text());
            }
        } else if member.is("field_declaration") || member.is("constant_declaration") {
            for child in member.named_children() {
                if child.is("variable_declarator") {
                    if let Some(name) = field(child, "name") {
                        scope.fields.insert(name.text());
                    }
                }
            }
        } else if member.is("enum_body_declarations") {
            for inner in member.named_children() {
                if inner.is("method_declaration") {
                    if let Some(name) = field(inner, "name") {
                        scope.methods.insert(name.text());
                    }
                }
            }
        }
    }
    if declaration.is("record_declaration") {
        for param in field(declaration, "parameters")
            .map(Node::named_children)
            .unwrap_or_default()
        {
            if let Some(name) = field(param, "name") {
                scope.fields.insert(name.text());
            }
        }
    }
    if declaration.is("enum_declaration") {
        for member in &members {
            if member.is("enum_constant") {
                if let Some(name) = field(*member, "name") {
                    scope.fields.insert(name.text());
                }
            }
        }
    }
    scope
}

/// Every name a method binds for its whole body: parameters, locals, catch and resource names. A lambda's
/// parameters and a for-each variable are bound only inside the lambda or the loop (`loop_or_lambda_names`).
fn bound_names(method: Node<'_>) -> HashSet<&str> {
    fn walk<'t>(node: Node<'t>, names: &mut HashSet<&'t str>) {
        if matches!(
            node.kind(),
            "formal_parameter"
                | "spread_parameter"
                | "catch_formal_parameter"
                | "resource"
                | "variable_declarator"
        ) {
            if let Some(name) = field(node, "name") {
                names.insert(name.text());
            }
        }
        for child in node.named_children() {
            walk(child, names);
        }
    }
    let mut names = HashSet::new();
    walk(method, &mut names);
    names
}

/// The names a lambda's untyped parameters or a for-each variable bind inside it.
fn loop_or_lambda_names(node: Node<'_>) -> Vec<&str> {
    if node.is("enhanced_for_statement") {
        return field(node, "name")
            .map(|name| vec![name.text()])
            .unwrap_or_default();
    }
    if !node.is("lambda_expression") {
        return Vec::new();
    }
    let Some(params) = field(node, "parameters") else {
        return Vec::new();
    };
    if params.is("identifier") {
        return vec![params.text()];
    }
    params
        .named_children()
        .into_iter()
        .filter(|p| p.is("identifier"))
        .map(Node::text)
        .collect()
}

/// `/^[A-Z]/`
fn starts_upper(part: &str) -> bool {
    part.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
}

/// `text.split(".").slice(0, -1)`: the qualifier a dotted name is written with.
fn dotted_qualifier(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = text.split('.').map(str::to_string).collect();
    parts.pop();
    parts
}

struct Qualified {
    qualifier: Vec<String>,
    type_name: String,
}

/// Which members `member_owner` looks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Member {
    Fields,
    Methods,
}

struct Extractor<'a> {
    facts: FileFacts,
    located: Vec<LocatedSite>,
    lines: &'a [&'a str],
    package_aliases: HashMap<String, String>,
    /// Enclosing classes, innermost last, and the names the enclosing method binds. Java resolves a bare
    /// name to a local first, then to a member of the innermost class that declares it.
    classes: Vec<ClassScope<'a>>,
    bound: HashSet<&'a str>,
}

impl<'a> Extractor<'a> {
    fn qualified(&mut self, node: Option<Node<'a>>) -> Option<Qualified> {
        let node = node?;
        if node.is("generic_type") || node.is("array_type") {
            return self.qualified(node.named_child(0));
        }
        if !node.is("scoped_type_identifier") {
            return None;
        }
        let text = node.text();
        let parts: Vec<&str> = text.split('.').collect();
        let class_start = parts.iter().position(|part| starts_upper(part))?;
        if class_start == 0 {
            return None;
        }
        let module = parts[..class_start].join(".");
        let alias = match self.package_aliases.get(&module) {
            Some(alias) => alias.clone(),
            None => {
                let alias = format!("@package:{}", module.replace('.', "/"));
                self.package_aliases.insert(module.clone(), alias.clone());
                self.facts.imports.push(ImportBinding {
                    local_name: alias.clone(),
                    module,
                    imported_name: None,
                    site: node_span(node, self.lines),
                    implicit: true,
                    type_only: false,
                });
                alias
            }
        };
        let classes = &parts[class_start..];
        let mut qualifier = vec![alias.clone()];
        qualifier.extend(classes[..classes.len() - 1].iter().map(|c| c.to_string()));
        Some(Qualified {
            qualifier,
            type_name: format!("{alias}.{}", classes.join(".")),
        })
    }

    fn emit(&mut self, kind: SiteKind, name: Node<'a>, site: Node<'a>, qualifier: Vec<String>) {
        let text = name.text();
        let name_span = node_span(name, self.lines);
        let whole = node_span(site, self.lines);
        let site = if span_line_count(&whole) > 10 {
            name_span
        } else {
            whole
        };
        self.facts.sites.push(SiteDraft::new(
            kind,
            text.rsplit('.').next().unwrap_or(text),
            qualifier,
            site,
        ));
        self.located.push(LocatedSite {
            kind,
            site,
            name: name_span,
        });
    }

    fn type_fact(
        &mut self,
        scope_path: &str,
        name: &str,
        kind: TypeFactKind,
        node: Option<Node<'a>>,
    ) {
        let type_name = match self.qualified(node) {
            Some(qualified) => Some(qualified.type_name),
            None => name_of(node).map(str::to_string),
        };
        if let Some(type_name) = type_name {
            if !type_name.is_empty() && !PRIMITIVES.contains(&type_name.as_str()) {
                let mut fact = TypeFact::new(scope_path, name, kind);
                fact.type_name = Some(type_name);
                self.facts.type_facts.push(fact);
            }
        }
    }

    fn parameters(&mut self, node: Option<Node<'a>>, scope: &str) {
        for param in node.map(Node::named_children).unwrap_or_default() {
            if !param.is("formal_parameter") && !param.is("spread_parameter") {
                continue;
            }
            if let Some(name) = field(param, "name") {
                self.type_fact(
                    scope,
                    name.text(),
                    TypeFactKind::Param,
                    field(param, "type"),
                );
            }
        }
    }

    fn import_node(&mut self, node: Node<'a>) {
        // `.replace(/^import\s+/, "").replace(/;\s*$/, "").trim()`
        let mut raw = node.text();
        if let Some(rest) = raw.strip_prefix("import") {
            let trimmed = rest.trim_start_matches(is_js_whitespace);
            if trimmed.len() < rest.len() {
                raw = trimmed;
            }
        }
        if let Some(rest) = js_trim_end(raw).strip_suffix(';') {
            raw = rest;
        }
        let raw = js_trim(raw);
        let static_import = raw.starts_with("static ");
        let spec = if static_import {
            js_trim(&raw[7..])
        } else {
            raw
        };
        if static_import || spec.ends_with(".*") {
            // The resolver cannot represent static members or wildcard imports as bindings.
            return;
        }
        let parts: Vec<&str> = spec.split('.').collect();
        let split = match parts.iter().position(|part| starts_upper(part)) {
            Some(class_start) if class_start > 0 => class_start,
            _ => parts.len() - 1,
        };
        if split == 0 {
            return;
        }
        let local_name = parts[parts.len() - 1];
        let imported_name = parts[split..].join(".");
        let module = parts[..split].join(".");
        let site = node_span(node, self.lines);
        self.facts.imports.push(ImportBinding {
            local_name: local_name.to_string(),
            module,
            imported_name: Some(imported_name),
            site,
            implicit: false,
            type_only: false,
        });
        self.located.push(LocatedSite {
            kind: SiteKind::Import,
            site,
            name: site,
        });
    }

    /// The qualifier of a type name: its package and outer classes, as written.
    fn type_qualifier(&mut self, node: Node<'a>) -> Vec<String> {
        match self.qualified(Some(node)) {
            Some(qualified) => qualified.qualifier,
            None if node.text().contains('.') => dotted_qualifier(node.text()),
            None => Vec::new(),
        }
    }

    fn heritage(&mut self, node: Node<'a>, kind: SiteKind) {
        // TypeScript's inner `visitType`
        if is_type_node(node.kind()) {
            let name = last_name(node);
            let qualifier = self.type_qualifier(node);
            self.emit(kind, name, node, qualifier);
            return;
        }
        for child in node.named_children() {
            self.heritage(child, kind);
        }
    }

    fn member_owner(&self, name: &str, kind: Member) -> Option<&ClassScope<'a>> {
        if self.bound.contains(name) && kind == Member::Fields {
            return None;
        }
        self.classes.iter().rev().find(|scope| match kind {
            Member::Fields => scope.fields.contains(name),
            Member::Methods => scope.methods.contains(name),
        })
    }

    fn symbol(
        &mut self,
        path: String,
        kind: SymbolKind,
        node: Node<'a>,
        name: Node<'a>,
        parent: &str,
    ) {
        let mut draft = SymbolDraft::new(path, kind, node_span(node, self.lines));
        draft.identifier = Some(node_span(name, self.lines));
        if !parent.is_empty() {
            draft.parent_path = Some(parent.to_string());
        }
        self.facts.symbols.push(draft);
    }

    fn visit(&mut self, node: Node<'a>, owner: &str, type_owner: &str) {
        if node.is("package_declaration") {
            return;
        }
        if node.is("import_declaration") {
            return self.import_node(node);
        }
        if let Some(declaration_kind) = type_declaration_kind(node.kind()) {
            let Some(name) = field(node, "name") else {
                return;
            };
            let path = if owner.is_empty() {
                name.text().to_string()
            } else {
                format!("{owner}.{}", name.text())
            };
            self.symbol(path.clone(), declaration_kind, node, name, owner);
            self.classes.push(class_scope(&path, node));
            // a record's components are its fields
            if node.is("record_declaration") {
                for param in field(node, "parameters")
                    .map(Node::named_children)
                    .unwrap_or_default()
                {
                    if let Some(component) = field(param, "name") {
                        self.type_fact(
                            &path,
                            component.text(),
                            TypeFactKind::Field,
                            field(param, "type"),
                        );
                    }
                }
            }
            let outer_bound = std::mem::take(&mut self.bound);
            for child in node.named_children() {
                if child.is("superclass") || child.is("extends_interfaces") {
                    self.heritage(child, SiteKind::Extends);
                } else if child.is("super_interfaces") {
                    self.heritage(child, SiteKind::Implements);
                } else {
                    // TypeScript skips `child !== name`, which compares two wrapper objects and is always
                    // true: the name is visited too. It is an identifier, and nothing comes of it.
                    self.visit(child, &path, &path);
                }
            }
            self.bound = outer_bound;
            self.classes.pop();
            return;
        }
        if matches!(
            node.kind(),
            "method_declaration" | "constructor_declaration" | "compact_constructor_declaration"
        ) {
            let Some(name) = field(node, "name") else {
                return;
            };
            if type_owner.is_empty() {
                return;
            }
            let path = format!("{type_owner}.{}", name.text());
            self.symbol(path.clone(), SymbolKind::Method, node, name, type_owner);
            self.parameters(field(node, "parameters"), &path);
            if node.is("method_declaration") {
                self.type_fact(
                    &path,
                    name.text(),
                    TypeFactKind::Return,
                    field(node, "type"),
                );
            }
            let outer_bound = std::mem::replace(&mut self.bound, bound_names(node));
            for child in node.named_children() {
                // the name too, as above
                self.visit(child, &path, type_owner);
            }
            self.bound = outer_bound;
            return;
        }
        // an interface constant (`Pool SHARED = …;`) is a field of the interface
        if node.is("constant_declaration") && !type_owner.is_empty() {
            for child in node.named_children() {
                let name = if child.is("variable_declarator") {
                    field(child, "name")
                } else {
                    None
                };
                if let Some(name) = name {
                    self.type_fact(
                        type_owner,
                        name.text(),
                        TypeFactKind::Field,
                        field(node, "type"),
                    );
                }
            }
        }
        if node.is("field_declaration") && !type_owner.is_empty() {
            let declared_type = field(node, "type");
            for child in node.named_children() {
                if !child.is("variable_declarator") {
                    continue;
                }
                let Some(name) = field(child, "name") else {
                    continue;
                };
                self.symbol(
                    format!("{type_owner}.{}", name.text()),
                    SymbolKind::Variable,
                    node,
                    name,
                    type_owner,
                );
                self.type_fact(type_owner, name.text(), TypeFactKind::Field, declared_type);
            }
        }
        if node.is("enum_constant") && !type_owner.is_empty() {
            if let Some(name) = field(node, "name") {
                self.symbol(
                    format!("{type_owner}.{}", name.text()),
                    SymbolKind::Variable,
                    node,
                    name,
                    type_owner,
                );
            }
        }
        if node.is("local_variable_declaration") && !owner.is_empty() {
            let declared_type = field(node, "type");
            for child in node.named_children() {
                if child.is("variable_declarator") {
                    if let Some(name) = field(child, "name") {
                        self.type_fact(owner, name.text(), TypeFactKind::Local, declared_type);
                    }
                }
            }
        }
        // A for-each variable has the type it declares, inside its loop only.
        if node.is("enhanced_for_statement") && !owner.is_empty() {
            let name = field(node, "name");
            let ty = field(node, "type");
            let type_name = match self.qualified(ty) {
                Some(qualified) => Some(qualified.type_name),
                None => name_of(ty).map(str::to_string),
            };
            if let (Some(name), Some(type_name)) = (name, type_name) {
                if !type_name.is_empty() && !PRIMITIVES.contains(&type_name.as_str()) {
                    let mut fact = TypeFact::new(owner, name.text(), TypeFactKind::Local);
                    fact.type_name = Some(type_name);
                    fact.visible_in = Some(node_span(node, self.lines));
                    self.facts.type_facts.push(fact);
                }
            }
        }
        if node.is("method_invocation") {
            let name = field(node, "name");
            let object = field(node, "object");
            let mut qualifier = receiver(object);
            match (name, object) {
                (Some(name), None) => {
                    // `backoffDelay(…)`: a method of the innermost enclosing class that declares it
                    if let Some(declaring) = self.member_owner(name.text(), Member::Methods) {
                        qualifier = Some(vec![format!(":{}", declaring.path)]);
                    }
                }
                (_, Some(object))
                    if object.is("identifier")
                        && qualifier.as_ref().is_some_and(|q| q.len() == 1) =>
                {
                    // `pool.lease()` with no local `pool`: the field of the innermost class that declares it
                    if let Some(declaring) = self.member_owner(object.text(), Member::Fields) {
                        qualifier = Some(vec![
                            format!(":{}", declaring.path),
                            object.text().to_string(),
                        ]);
                    }
                }
                _ => {}
            }
            if let (Some(name), Some(qualifier)) = (name, qualifier) {
                self.emit(SiteKind::Call, name, node, qualifier);
            }
        } else if node.is("object_creation_expression") {
            if let Some(ty) = field(node, "type") {
                let name = last_name(ty);
                let qualifier = self.type_qualifier(ty);
                self.emit(SiteKind::Call, name, node, qualifier);
            }
        } else if node.is("field_access") {
            let member = field(node, "field");
            let qualifier = receiver(field(node, "object"));
            let parent = node.parent();
            let left = parent
                .filter(|parent| parent.is("assignment_expression"))
                .and_then(|parent| field(parent, "left"));
            let assigned = left.is_some_and(|left| {
                left.start_index() == node.start_index() && left.end_index() == node.end_index()
            });
            if let (Some(member), Some(qualifier)) = (member, qualifier) {
                match parent.filter(|_| assigned) {
                    Some(assignment) => self.emit(SiteKind::Write, member, assignment, qualifier),
                    None => self.emit(SiteKind::Read, member, node, qualifier),
                }
            }
        } else if is_type_node(node.kind()) {
            let outside = node.parent().is_some_and(|parent| {
                !matches!(
                    parent.kind(),
                    "object_creation_expression"
                        | "superclass"
                        | "super_interfaces"
                        | "extends_interfaces"
                        | "scoped_type_identifier"
                )
            });
            if outside {
                let name = last_name(node);
                let qualifier = self.type_qualifier(node);
                self.emit(SiteKind::TypeRef, name, node, qualifier);
            }
            if node.is("scoped_type_identifier") {
                return;
            }
        }
        let inner = loop_or_lambda_names(node);
        // a lambda parameter or a for-each variable hides a field of the same name inside it only
        let outer_bound = if inner.is_empty() {
            None
        } else {
            let outer = self.bound.clone();
            self.bound.extend(inner);
            Some(outer)
        };
        for child in node.named_children() {
            self.visit(child, owner, type_owner);
        }
        if let Some(outer) = outer_bound {
            self.bound = outer;
        }
    }
}

fn extract_java(ctx: &FileContext<'_>) -> (FileFacts, Vec<LocatedSite>) {
    let mut extractor = Extractor {
        facts: FileFacts::default(),
        located: Vec::new(),
        lines: ctx.lines,
        package_aliases: HashMap::new(),
        classes: Vec::new(),
        bound: HashSet::new(),
    };
    extractor.visit(ctx.tree.root_node(), "", "");
    (extractor.facts, extractor.located)
}

/// JavaScript's `\s`, which `regex` spells differently (U+FEFF is in, U+0085 is out).
const JS_S: &str = r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";

static PACKAGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let identifier = r"[$_\p{ID_Start}][$_\p{ID_Continue}]*";
    Regex::new(&format!(
        r"(?-u:\b)package{JS_S}+({identifier}(?:{JS_S}*\.{JS_S}*{identifier})*){JS_S}*;"
    ))
    .expect("a valid pattern")
});

fn declared_package(source: Option<&str>) -> Option<String> {
    let source = source.filter(|source| !source.is_empty())?;
    let bytes = source.as_bytes();
    let len = bytes.len();
    // The source with comments and literals blanked out: a space for each UTF-16 unit, line breaks kept.
    let mut visible = String::with_capacity(len);
    let char_len = |at: usize| source[at..].chars().next().map_or(1, char::len_utf8);
    let mut i = 0;
    while i < len {
        let start = i;
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            i = source[i + 2..].find('\n').map_or(len, |at| i + 2 + at);
        } else if rest.starts_with(b"/*") {
            i = source[i + 2..].find("*/").map_or(len, |at| i + 2 + at + 2);
        } else if rest[0] == b'"' || rest[0] == b'\'' {
            let quote: &[u8] = if rest.starts_with(b"\"\"\"") {
                b"\"\"\""
            } else {
                &rest[..1]
            };
            i += quote.len();
            while i < len && !bytes[i..].starts_with(quote) {
                // a backslash takes the next code unit with it
                i += if bytes[i] == b'\\' {
                    1 + if i + 1 < len { char_len(i + 1) } else { 1 }
                } else {
                    char_len(i)
                };
            }
            i = len.min(i + quote.len());
        } else {
            let end = i + char_len(i);
            visible.push_str(&source[i..end]);
            i = end;
            continue;
        }
        for ch in source[start..i].chars() {
            if ch == '\n' {
                visible.push('\n');
            } else {
                for _ in 0..ch.len_utf16() {
                    visible.push(' ');
                }
            }
        }
    }
    let name = PACKAGE_RE.captures(&visible)?.get(1)?.as_str();
    Some(name.chars().filter(|ch| !is_js_whitespace(*ch)).collect())
}

/// The files of each declared package of a repository (TypeScript's `packageCache`).
struct Packages(IndexMap<String, Vec<FilePath>>);

fn packages(repo: &dyn RepoView) -> std::rc::Rc<Packages> {
    repo.cache().get_or_init(|| {
        let mut mapping: IndexMap<String, Vec<FilePath>> = IndexMap::new();
        for path in repo.files() {
            if !path.ends_with(".java") {
                continue;
            }
            let source = repo.read_text(path);
            let name = declared_package(source.as_deref()).unwrap_or_default();
            mapping.entry(name).or_default().push(path.clone());
        }
        for files in mapping.values_mut() {
            files.sort_by(|a, b| cmp(a, b));
        }
        Packages(mapping)
    })
}

#[derive(Debug)]
pub struct JavaPack;

pub static JAVA_PACK: JavaPack = JavaPack;

impl ConfigurationReader for JavaPack {}

impl LanguagePack for JavaPack {
    fn id(&self) -> &'static str {
        "java"
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Java]
    }
    fn capabilities(&self) -> AnalysisCapabilities {
        let mut capabilities = STRUCTURE_SUPPORT.clone();
        capabilities.extend(
            HEURISTIC_SUPPORT
                .iter()
                .map(|(kind, support)| (*kind, *support)),
        );
        capabilities
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Java
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::Named
    }
    fn package_name(&self, file: &str, repo: &dyn RepoView) -> String {
        declared_package(repo.read_text(file).as_deref()).unwrap_or_else(|| {
            // `file.slice(0, file.lastIndexOf("/"))`: without a slash that is `slice(0, -1)`, the path less
            // its last character.
            let dir = match file.rfind('/') {
                Some(slash) => &file[..slash],
                None => js_slice(file, 0, Some(-1)),
            };
            format!("@default/{dir}")
        })
    }
    fn refs(&self) -> PackRefs {
        PackRefs::Heuristic
    }
    fn extract(&self, ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        let (facts, located) = extract_java(ctx);
        ctx.tree.cache().set(Located(located));
        Ok(facts)
    }
    fn classify_site(&self, ctx: &FileContext<'_>, line: i64, col: i64) -> Option<ClassifiedSite> {
        let located = ctx
            .tree
            .cache()
            .get_or_init(|| Located(extract_java(ctx).1));
        let found = located
            .0
            .iter()
            .find(|located| span_contains(&located.name, line, col))?;
        Some(ClassifiedSite {
            kind: found.kind,
            site: found.site,
            bare: false,
        })
    }
    fn resolve_module(&self, spec: &str, _from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
        packages(repo).0.get(spec).cloned().unwrap_or_default()
    }
}
