//! Port of `packages/indexer/src/tags/rust.ts`.
//!
//! Rust syntax tags and bounded heuristic calls; no macro expansion or precise dispatch.
//!
//! The walks here recurse once per level of the tree, as TypeScript's do. Each function that parses a file
//! calls `check_tree_depth` first: a tree deeper than `MAX_TREE_DEPTH` fails the provider with the error
//! TypeScript reports when its stack overflows (PORTING.md, Decisions 19). A file with syntax errors is
//! never walked, in either implementation.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use xpl_core::util::{is_js_whitespace, js_slice, js_trim};
use xpl_core::{AnalysisCapability, Error, FileLanguage, Resolution, SymbolKind};

use crate::abort::{throw_if_aborted, AbortSignal};
use crate::parse::{check_tree_depth, MAX_TREE_DEPTH};
use crate::providers::{ProviderDeclaration, ProviderRelationship, ProviderSource};
use crate::syntax::{Node, SyntaxTree};
use crate::wasm::{create_parser, GrammarId};

use super::{range, TagsCalls, TagsProfile, TagsProvider};

/// `\s` of a JavaScript regular expression: Unicode white space, the line ends, and U+FEFF.
const S: &str = r"[\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
/// `.` of a JavaScript regular expression: anything but a line end.
const DOT: &str = r"[^\n\r\u{2028}\u{2029}]";
/// The line ends after which `^` matches with the `m` flag.
const LINE_END: &str = r"[\n\r\u{2028}\u{2029}]";

fn label(tag: &str, name: &str, context: Option<&str>) -> String {
    if tag != "impl" {
        return name.to_string();
    }
    let text = match context {
        Some(context) if !context.is_empty() => format!("impl {context} for {name}"),
        _ => format!("impl {name}"),
    };
    // `.replace(/\s+/g, " ")`
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if is_js_whitespace(ch) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

/// The `rust-tags` provider.
pub fn provider() -> TagsProvider {
    TagsProvider::new(TagsProfile {
        id: "rust-tags",
        language: FileLanguage::Rust,
        grammar: GrammarId::Rust,
        version: "tree-sitter-rust@0.24.0/query-v6",
        query: || include_str!("../../../../../packages/indexer/src/tags/rust.scm"),
        kinds: &[
            ("module", SymbolKind::Other),
            ("macro", SymbolKind::Other),
            ("impl", SymbolKind::Other),
        ],
        method_parents: &["impl", "interface"],
        label,
        resolve: None,
        scope: None,
        calls: Some(TagsCalls {
            extract: direct_calls,
            kinds: Some(&[AnalysisCapability::Call, AnalysisCapability::Import]),
            resolve_project: Some(resolve_project),
            limitations: &[
                "Imports cover `mod name;` declarations and `use` paths that start with `crate`, `self`, `super` or the package's own crate name; `#[path]` attributes and re-exports are not followed.",
                "Heuristic calls cover unambiguous same-file root functions and statically identified receivers with explicit crate imports.",
                "Generic receiver calls point to a unique bound trait method; concrete implementation dispatch is not inferred from a generic type.",
                "Unknown, shadowed and ambiguous receivers, nested functions, closures, macros and cfg-dependent dispatch are not resolved.",
                "Bare-call analysis skips bodies containing macros or local imports; receiver calls inside macros are omitted.",
            ],
        }),
        limitations: &[
            "Syntax tags omit macro-generated declarations, tuple positions and local bindings.",
            "Nesting is lexical: impl methods belong to impl blocks; external modules and receiver types are not linked.",
            "Declarations exclude leading attributes and documentation comments; conditional code is included without evaluating cfg.",
        ],
    })
}

fn resolve_project(
    sources: &[ProviderSource],
    declarations: &[ProviderDeclaration],
    eligible: &HashSet<String>,
    signal: Option<&AbortSignal>,
) -> Result<Vec<ProviderRelationship>, Error> {
    let mut refs = module_imports(sources, declarations, eligible, signal)?;
    refs.extend(receiver_calls(sources, declarations, eligible, signal)?);
    Ok(refs)
}

/// `name.replace(/^r#/, "")`
fn spelling(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

fn identity(file: &str, node: Node<'_>) -> String {
    format!("{file}:{}:{}", node.start_index(), node.end_index())
}

fn heuristic(
    from: String,
    to: String,
    kind: &str,
    file: &str,
    node: Node<'_>,
) -> ProviderRelationship {
    ProviderRelationship {
        from,
        to,
        kind: kind.to_string(),
        file: file.to_string(),
        evidence: range(node),
        resolution: Resolution::Heuristic,
    }
}

/// The two closures `names` and `visit` of `directCalls`, and what they collect for one function.
struct BodyWalk<'t> {
    function: Node<'t>,
    shadowed: HashSet<&'t str>,
    unsafe_body: bool,
    calls: Vec<Node<'t>>,
}

impl<'t> BodyWalk<'t> {
    fn names(&mut self, node: Node<'t>) {
        if node.is("identifier") || node.is("shorthand_field_identifier") {
            self.shadowed.insert(spelling(node.text()));
        }
        for child in node.named_children() {
            self.names(child);
        }
    }

    fn visit(&mut self, node: Node<'t>) {
        if node != self.function
            && [
                "function_item",
                "function_signature_item",
                "const_item",
                "static_item",
                "struct_item",
                "enum_item",
                "union_item",
                "type_item",
            ]
            .contains(&node.kind())
        {
            if let Some(name) = node.child_for_field_name("name") {
                self.shadowed.insert(spelling(name.text()));
            }
            return;
        }
        if node.is("closure_expression") {
            return;
        }
        if node.is("macro_invocation") || node.is("use_declaration") {
            self.unsafe_body = true;
        }
        if let Some(pattern) = node.child_for_field_name("pattern") {
            self.names(pattern);
        }
        if node.is("call_expression") {
            self.calls.push(node);
        }
        for child in node.named_children() {
            self.visit(child);
        }
    }
}

/// Resolve the bounded slice before provider normalization checks identities and source ranges.
fn direct_calls(
    root: Node<'_>,
    file: &str,
    declarations: &[ProviderDeclaration],
) -> Result<Vec<ProviderRelationship>, Error> {
    check_tree_depth(root.tree(), MAX_TREE_DEPTH)?;
    let mut functions = root.named_children();
    functions.retain(|node| node.is("function_item"));
    let identities: HashSet<&str> = declarations
        .iter()
        .map(|declaration| declaration.identity.as_str())
        .collect();
    let mut by_name: HashMap<&str, Vec<Node<'_>>> = HashMap::new();
    for function in &functions {
        let name = function
            .child_for_field_name("name")
            .map(|name| spelling(name.text()));
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            by_name.entry(name).or_default().push(*function);
        }
    }
    let mut refs: Vec<ProviderRelationship> = Vec::new();
    for function in &functions {
        if !identities.contains(identity(file, *function).as_str()) {
            continue;
        }
        let mut walk = BodyWalk {
            function: *function,
            shadowed: HashSet::new(),
            unsafe_body: false,
            calls: Vec::new(),
        };
        walk.visit(*function);
        if walk.unsafe_body {
            continue;
        }
        for call in &walk.calls {
            let Some(callee) = call
                .child_for_field_name("function")
                .filter(|callee| callee.is("identifier"))
            else {
                continue;
            };
            if walk.shadowed.contains(spelling(callee.text())) {
                continue;
            }
            let Some([target]) = by_name.get(spelling(callee.text())).map(Vec::as_slice) else {
                continue;
            };
            if !identities.contains(identity(file, *target).as_str()) {
                continue;
            }
            refs.push(heuristic(
                identity(file, *function),
                identity(file, *target),
                "call",
                file,
                *call,
            ));
        }
    }
    Ok(refs)
}

/// Where the files of the module that `file` defines keep their submodules: `src/a.rs` keeps them in `src/a/`.
fn module_dir(file: &str) -> String {
    let slash = file.rfind('/').map_or(0, |at| at + 1);
    if matches!(&file[slash..], "lib.rs" | "main.rs" | "mod.rs") {
        file[..slash].to_string()
    } else {
        format!("{}/", js_slice(file, 0, Some(-3)))
    }
}

static CARGO_PATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^({DOT}*/)?Cargo\.toml$")).expect("a pattern"));
// `/^\[package\][^[]*?^\s*name\s*=\s*"([^"]+)"/m`. Each `^` is written as the line end before it: the first
// one may also be the start of the text, the second one follows `[package]` and so never is.
static PACKAGE_NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?:\A|{LINE_END})\[package\][^\[]*?{LINE_END}{S}*name{S}*={S}*"([^"]+)""#
    ))
    .expect("a pattern")
});
static CRATE_ROOT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^({DOT}*/)?src/(?:lib|main)\.rs$")).expect("a pattern"));

/// The package name of each `Cargo.toml` among the sources, spelled as Rust code names its crate.
fn crate_names(sources: &[ProviderSource]) -> HashMap<String, String> {
    let mut crates = HashMap::new();
    for source in sources {
        let Some(found) = CARGO_PATH_RE.captures(&source.path) else {
            continue;
        };
        let name = PACKAGE_NAME_RE
            .captures(&source.text)
            .and_then(|found| found.get(1));
        if let Some(name) = name {
            crates.insert(
                name.as_str().replace('-', "_"),
                format!("{}src/", found.get(1).map_or("", |dir| dir.as_str())),
            );
        }
    }
    crates
}

/// The `src/` directory of the crate whose `lib.rs` or `main.rs` is `path`.
fn crate_root(path: &str) -> Option<String> {
    let found = CRATE_ROOT_RE.captures(path)?;
    Some(format!(
        "{}src/",
        found.get(1).map_or("", |dir| dir.as_str())
    ))
}

/// The longest crate root that holds `file`, outside its `bin/`.
fn crate_root_of<'a>(crate_roots: &'a [String], file: &str) -> Option<&'a String> {
    let mut roots: Vec<&String> = crate_roots
        .iter()
        .filter(|root| {
            file.strip_prefix(root.as_str())
                .is_some_and(|rest| !rest.starts_with("bin/"))
        })
        .collect();
    roots.sort_by_key(|root| std::cmp::Reverse(root.encode_utf16().count()));
    roots.first().copied()
}

fn segments(node: Option<Node<'_>>) -> Vec<String> {
    let Some(node) = node else { return Vec::new() };
    if node.is("scoped_identifier") {
        let mut out = segments(node.child_for_field_name("path"));
        out.push(
            node.child_for_field_name("name")
                .map_or(String::new(), |name| name.text().to_string()),
        );
        return out;
    }
    vec![node.text().to_string()]
}

/// `[...prefix, ...segments(node)]`
fn extended(prefix: &[String], node: Option<Node<'_>>) -> Vec<String> {
    let mut path = prefix.to_vec();
    path.extend(segments(node));
    path
}

/// Each imported path of a use tree, with the node that names it.
fn flatten<'t>(node: Node<'t>, prefix: &[String]) -> Vec<(Vec<String>, Node<'t>)> {
    match node.kind() {
        "use_as_clause" => vec![(extended(prefix, node.child_for_field_name("path")), node)],
        "scoped_use_list" => node
            .child_for_field_name("list")
            .map_or_else(Vec::new, Node::named_children)
            .into_iter()
            .flat_map(|child| flatten(child, &extended(prefix, node.child_for_field_name("path"))))
            .collect(),
        "use_list" => node
            .named_children()
            .into_iter()
            .flat_map(|child| flatten(child, prefix))
            .collect(),
        "use_wildcard" => vec![(extended(prefix, node.named_child(0)), node)],
        _ => vec![(extended(prefix, Some(node)), node)],
    }
}

/// File references from module structure: `mod x;` names `x.rs` (or `x/mod.rs`) beside the declaring module, and
/// a top-level `use` of a path inside this package names the item in its file, or the file when the item is not
/// a unique top-level declaration there. Paths outside the package (`std`, other crates) are left alone.
fn module_imports(
    sources: &[ProviderSource],
    declarations: &[ProviderDeclaration],
    eligible: &HashSet<String>,
    signal: Option<&AbortSignal>,
) -> Result<Vec<ProviderRelationship>, Error> {
    let rust = sources
        .iter()
        .filter(|source| source.language == FileLanguage::Rust && eligible.contains(&source.path));
    let paths: HashSet<&str> = sources
        .iter()
        .filter(|source| source.language == FileLanguage::Rust)
        .map(|s| s.path.as_str())
        .collect();
    let crates = crate_names(sources);
    let mut top_level: HashMap<String, Vec<&ProviderDeclaration>> = HashMap::new();
    for fact in declarations {
        // An impl block is tagged with the name of its type; the import names the type itself.
        if fact.parent.is_some() || fact.path.as_deref() != Some(&fact.name) {
            continue;
        }
        top_level
            .entry(format!("{}\0{}", fact.file, fact.name))
            .or_default()
            .push(fact);
    }
    let module_file = |dir: &str, name: &str| {
        [format!("{dir}{name}.rs"), format!("{dir}{name}/mod.rs")]
            .into_iter()
            .find(|path| paths.contains(path.as_str()))
    };
    // The file that defines the module whose submodules live in `dir`.
    let defining_file = |dir: &str| {
        [
            format!("{dir}lib.rs"),
            format!("{dir}main.rs"),
            format!("{dir}mod.rs"),
            format!("{}.rs", js_slice(dir, 0, Some(-1))),
        ]
        .into_iter()
        .find(|path| paths.contains(path.as_str()))
    };
    let crate_roots: Vec<String> = paths.iter().filter_map(|path| crate_root(path)).collect();
    let mut refs: Vec<ProviderRelationship> = Vec::new();
    let mut parser = create_parser(GrammarId::Rust);
    for source in rust {
        throw_if_aborted(signal)?;
        let Some(tree) = SyntaxTree::parse(&mut parser, &source.text) else {
            continue;
        };
        check_tree_depth(&tree, MAX_TREE_DEPTH)?;
        let file = source.path.as_str();
        let own = module_dir(file);
        let crate_root = crate_root_of(&crate_roots, file);
        let mut add = |to: String, node: Node<'_>| {
            refs.push(heuristic(format!("{file}#"), to, "import", file, node));
        };
        for item in tree.root_node().named_children() {
            if item.is("mod_item") && item.child_for_field_name("body").is_none() {
                let name = item.child_for_field_name("name").map_or("", Node::text);
                if let Some(target) = module_file(&own, name).filter(|target| target != file) {
                    add(format!("{target}#"), item);
                }
                continue;
            }
            if !item.is("use_declaration") {
                continue;
            }
            let Some(argument) = item.child_for_field_name("argument") else {
                continue;
            };
            for (path, node) in flatten(argument, &[]) {
                let head = path.first().map_or("", String::as_str);
                let mut dir: Option<String> = None;
                let mut rest: &[String] = path.get(1..).unwrap_or(&[]);
                if head == "crate" {
                    dir = crate_root.cloned();
                } else if let Some(root) = crates.get(head) {
                    dir = Some(root.clone());
                } else if head == "self" || head == "super" {
                    let mut up = own.clone();
                    rest = &path;
                    while let Some("self" | "super") = rest.first().map(String::as_str) {
                        if rest[0] == "super" {
                            // `dir.replace(/[^/]*\/$/, "")`: without its last directory
                            if let Some(inside) = up.strip_suffix('/') {
                                up.truncate(inside.rfind('/').map_or(0, |at| at + 1));
                            }
                        }
                        rest = &rest[1..];
                    }
                    dir = Some(up);
                }
                let Some(mut dir) = dir else { continue };
                let mut target = if dir == own {
                    Some(file.to_string())
                } else {
                    defining_file(&dir)
                };
                while let Some(first) = rest.first() {
                    let Some(next) = module_file(&dir, first) else {
                        break;
                    };
                    target = Some(next);
                    dir = format!("{dir}{first}/");
                    rest = &rest[1..];
                }
                let Some(target) = target.filter(|target| target != file) else {
                    continue;
                };
                let named = match rest {
                    [name] => top_level.get(&format!("{target}\0{name}")),
                    _ => None,
                };
                add(
                    match named.map(Vec::as_slice) {
                        Some([named]) => named.identity.clone(),
                        _ => format!("{target}#"),
                    },
                    node,
                );
            }
        }
    }
    Ok(refs)
}

struct Method<'a> {
    fact: &'a ProviderDeclaration,
    owner: String,
    is_trait: bool,
    return_type: Option<String>,
}

struct Call<'a, 't> {
    file: &'a str,
    from: &'a str,
    node: Node<'t>,
    receiver: Node<'t>,
    name: &'t str,
    owner: Rc<str>,
    bounds: Rc<HashMap<String, String>>,
    imports: Rc<HashMap<String, String>>,
    ambiguous_imports: Rc<HashSet<String>>,
    locals: HashMap<String, String>,
}

/// `typeName` of `receiverCalls`.
fn type_name(text: &str) -> Option<&str> {
    // `.trim().replace(/^[:&\s]*(?:mut\s+)?/, "")`
    let mut rest =
        js_trim(text).trim_start_matches(|ch| ch == ':' || ch == '&' || is_js_whitespace(ch));
    if let Some(after) = rest.strip_prefix("mut") {
        let trimmed = after.trim_start_matches(is_js_whitespace);
        if trimmed.len() < after.len() {
            rest = trimmed;
        }
    }
    let head = rest.split('<').next().unwrap_or("");
    // `/^[A-Z]\w*$/`
    let mut chars = head.chars();
    (chars.next().is_some_and(|ch| ch.is_ascii_uppercase())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
    .then_some(head)
}

static CRATE_USE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^use{S}+crate::([A-Za-z0-9_:]+)::(\{{[^}}]+\}}|[A-Z][A-Za-z0-9_]*){S}*;"
    ))
    .expect("a pattern")
});

/// `walk` of `receiverCalls`: the fields of a struct, by name.
fn walk(part: Node<'_>, members: &mut HashMap<String, String>) {
    if part.is("field_declaration") {
        let name = part.child_for_field_name("name").map(Node::text);
        let field_type = part.child_for_field_name("type").map(Node::text);
        if let (Some(name), Some(field_type)) = (name, field_type) {
            if !name.is_empty() && !field_type.is_empty() {
                members.insert(name.to_string(), field_type.to_string());
            }
        }
    }
    for child in part.named_children() {
        walk(child, members);
    }
}

fn taint<'t>(part: Node<'t>, tainted: &mut HashSet<&'t str>) {
    if part.is("identifier") {
        tainted.insert(part.text());
    }
    for child in part.named_children() {
        taint(child, tainted);
    }
}

fn find_tainted<'t>(part: Node<'t>, tainted: &mut HashSet<&'t str>) {
    if part.is("assignment_expression") {
        if let Some(left) = part
            .child_for_field_name("left")
            .filter(|left| left.is("identifier"))
        {
            tainted.insert(left.text());
        }
    }
    if ["let_condition", "match_arm", "for_expression"].contains(&part.kind()) {
        if let Some(pattern) = part.child_for_field_name("pattern") {
            taint(pattern, tainted);
        }
    }
    for child in part.named_children() {
        find_tainted(child, tainted);
    }
}

/// What the closures of `receiverCalls` share, for all files.
struct Receivers<'a, 't> {
    by_identity: HashMap<&'a str, &'a ProviderDeclaration>,
    methods: Vec<Method<'a>>,
    fields: HashMap<String, HashMap<String, String>>,
    ambiguous_fields: HashSet<String>,
    calls: Vec<Call<'a, 't>>,
}

/// What `visit` closes over for one file.
struct InFile<'a> {
    file: &'a str,
    imports: Rc<HashMap<String, String>>,
    ambiguous_imports: Rc<HashSet<String>>,
}

/// What `inFunction` closes over for one method.
struct InMethod<'x, 'a, 't> {
    function: Node<'t>,
    fact: &'a ProviderDeclaration,
    owner: &'x Rc<str>,
    bounds: &'x Rc<HashMap<String, String>>,
    tainted: &'x HashSet<&'t str>,
    scope: &'x InFile<'a>,
}

impl<'a, 't> Receivers<'a, 't> {
    fn visit(&mut self, node: Node<'t>, scope: &InFile<'a>) {
        let file = scope.file;
        if node.is("struct_item") {
            let owner = node.child_for_field_name("name").map(Node::text);
            if let Some(owner) = owner.filter(|owner| !owner.is_empty()) {
                let mut members = HashMap::new();
                walk(node, &mut members);
                let key = format!("{file}#{owner}");
                match self.fields.entry(key) {
                    Entry::Occupied(taken) => {
                        self.ambiguous_fields.insert(taken.key().clone());
                    }
                    Entry::Vacant(free) => {
                        free.insert(members);
                    }
                }
            }
        }
        if node.is("impl_item") || node.is("trait_item") {
            let is_trait = node.is("trait_item");
            let Some(owner) = type_name(
                node.child_for_field_name(if is_trait { "name" } else { "type" })
                    .map_or("", Node::text),
            ) else {
                return;
            };
            let owner: Rc<str> = Rc::from(owner);
            let mut bounds = HashMap::new();
            for parameter in node
                .child_for_field_name("type_parameters")
                .map_or_else(Vec::new, Node::named_children)
            {
                let name = parameter.child_for_field_name("name").map(Node::text);
                let bound_text = parameter
                    .child_for_field_name("bounds")
                    .map_or("", Node::text);
                let bound = if bound_text.contains('+') {
                    None
                } else {
                    type_name(bound_text)
                };
                if let (Some(name), Some(bound)) = (name.filter(|name| !name.is_empty()), bound) {
                    bounds.insert(name.to_string(), bound.to_string());
                }
            }
            let bounds = Rc::new(bounds);
            for function in node
                .named_children()
                .into_iter()
                .flat_map(Node::named_children)
                .filter(|child| child.is("function_item") || child.is("function_signature_item"))
            {
                let Some(fact) = self
                    .by_identity
                    .get(identity(file, function).as_str())
                    .copied()
                else {
                    continue;
                };
                self.methods.push(Method {
                    fact,
                    owner: owner.to_string(),
                    is_trait,
                    return_type: type_name(
                        function
                            .child_for_field_name("return_type")
                            .map_or("", Node::text),
                    )
                    .map(str::to_string),
                });
                if !function.is("function_item") {
                    continue;
                }
                let mut locals: HashMap<String, String> = HashMap::new();
                let mut tainted: HashSet<&'t str> = HashSet::new();
                find_tainted(function, &mut tainted);
                let method = InMethod {
                    function,
                    fact,
                    owner: &owner,
                    bounds: &bounds,
                    tainted: &tainted,
                    scope,
                };
                self.in_function(function, &mut locals, &method);
            }
            return;
        }
        for child in node.named_children() {
            self.visit(child, scope);
        }
    }

    fn in_function(
        &mut self,
        part: Node<'t>,
        locals: &mut HashMap<String, String>,
        method: &InMethod<'_, 'a, 't>,
    ) {
        let file = method.scope.file;
        if part != method.function
            && (part.is("function_item")
                || part.is("closure_expression")
                || part.is("macro_invocation"))
        {
            return;
        }
        if part.is("block") {
            let mut scope = locals.clone();
            for child in part.named_children() {
                self.in_function(child, &mut scope, method);
            }
            return;
        }
        if part.is("let_declaration") {
            let value = part.child_for_field_name("value");
            if let Some(value) = value {
                self.in_function(value, locals, method);
            }
            let name = part
                .child_for_field_name("pattern")
                .map(Node::text)
                .filter(|name| !name.is_empty());
            let declared = type_name(part.child_for_field_name("type").map_or("", Node::text));
            match (name, declared) {
                (Some(name), Some(declared)) if !method.tainted.contains(name) => {
                    locals.insert(name.to_string(), declared.to_string());
                }
                (Some(name), _) => {
                    locals.remove(name);
                    let callee = value
                        .filter(|value| value.is("call_expression"))
                        .and_then(|value| value.child_for_field_name("function"));
                    let base = callee
                        .filter(|callee| callee.is("field_expression"))
                        .and_then(|callee| callee.child_for_field_name("value"));
                    let field = base
                        .filter(|base| {
                            base.is("field_expression")
                                && base
                                    .child_for_field_name("value")
                                    .is_some_and(|value| value.is("self"))
                        })
                        .and_then(|base| base.child_for_field_name("field"))
                        .map(Node::text)
                        .filter(|field| !field.is_empty());
                    let key = format!("{file}#{}", method.owner);
                    let owner_type = field
                        .filter(|_| !self.ambiguous_fields.contains(&key))
                        .and_then(|field| self.fields.get(&key)?.get(field));
                    let called = callee
                        .and_then(|callee| callee.child_for_field_name("field"))
                        .map(Node::text)
                        .filter(|called| !called.is_empty());
                    if let (Some(owner_type), Some(called)) = (owner_type, called) {
                        if !method.tainted.contains(name) {
                            locals.insert(name.to_string(), format!("@{owner_type}.{called}"));
                        }
                    }
                }
                (None, _) => {}
            }
            return;
        }
        if part.is("assignment_expression") {
            if let Some(left) = part
                .child_for_field_name("left")
                .filter(|left| left.is("identifier"))
            {
                locals.remove(left.text());
            }
        }
        if part.is("call_expression") {
            if let Some(callee) = part
                .child_for_field_name("function")
                .filter(|callee| callee.is("field_expression"))
            {
                let receiver = callee.child_for_field_name("value");
                let name = callee
                    .child_for_field_name("field")
                    .map(Node::text)
                    .filter(|name| !name.is_empty());
                if let (Some(receiver), Some(name)) = (receiver, name) {
                    self.calls.push(Call {
                        file,
                        from: &method.fact.identity,
                        node: part,
                        receiver,
                        name,
                        owner: Rc::clone(method.owner),
                        bounds: Rc::clone(method.bounds),
                        imports: Rc::clone(&method.scope.imports),
                        ambiguous_imports: Rc::clone(&method.scope.ambiguous_imports),
                        locals: locals.clone(),
                    });
                }
            }
        }
        for child in part.named_children() {
            self.in_function(child, locals, method);
        }
    }
}

/// Resolve only receivers whose type and visible declaration are explicit in the source snapshot.
fn receiver_calls(
    sources: &[ProviderSource],
    declarations: &[ProviderDeclaration],
    eligible: &HashSet<String>,
    signal: Option<&AbortSignal>,
) -> Result<Vec<ProviderRelationship>, Error> {
    let mut parser = create_parser(GrammarId::Rust);
    let rust_sources: Vec<&ProviderSource> = sources
        .iter()
        .filter(|source| source.language == FileLanguage::Rust && eligible.contains(&source.path))
        .collect();
    let crate_roots: Vec<String> = rust_sources
        .iter()
        .filter_map(|source| crate_root(&source.path))
        .collect();
    // The nodes of a call live as long as its tree: parse every file before the first walk. TypeScript
    // parses a file right before it walks it, which gives the same facts.
    let mut trees: Vec<(&ProviderSource, SyntaxTree<'_>)> = Vec::new();
    for source in &rust_sources {
        throw_if_aborted(signal)?;
        let Some(tree) = SyntaxTree::parse(&mut parser, &source.text) else {
            continue;
        };
        check_tree_depth(&tree, MAX_TREE_DEPTH)?;
        trees.push((*source, tree));
    }
    let mut receivers = Receivers {
        by_identity: declarations
            .iter()
            .map(|fact| (fact.identity.as_str(), fact))
            .collect(),
        methods: Vec::new(),
        fields: HashMap::new(),
        ambiguous_fields: HashSet::new(),
        calls: Vec::new(),
    };
    for (source, tree) in &trees {
        let file = source.path.as_str();
        let crate_root = crate_root_of(&crate_roots, file);
        let mut imports: HashMap<String, String> = HashMap::new();
        let mut ambiguous_imports: HashSet<String> = HashSet::new();
        for use_declaration in tree
            .root_node()
            .named_children()
            .into_iter()
            .filter(|node| node.is("use_declaration"))
        {
            let Some(found) = CRATE_USE_RE.captures(use_declaration.text()) else {
                continue;
            };
            let module_path = found[1].replace("::", "/");
            // `.replace(/[{}\s]/g, "")`
            let names: String = found[2]
                .chars()
                .filter(|ch| *ch != '{' && *ch != '}' && !is_js_whitespace(*ch))
                .collect();
            for name in names.split(',') {
                let Some(crate_root) = crate_root else {
                    ambiguous_imports.insert(name.to_string());
                    continue;
                };
                let target = format!("{crate_root}{module_path}.rs");
                if imports.get(name).is_some_and(|known| *known != target) {
                    ambiguous_imports.insert(name.to_string());
                } else {
                    imports.insert(name.to_string(), target);
                }
            }
        }
        let scope = InFile {
            file,
            imports: Rc::new(imports),
            ambiguous_imports: Rc::new(ambiguous_imports),
        };
        receivers.visit(tree.root_node(), &scope);
    }
    let Receivers {
        methods,
        fields,
        ambiguous_fields,
        calls,
        ..
    } = receivers;
    let plain = |method: &Method<'_>| {
        !method.is_trait
            && !method
                .fact
                .path
                .as_deref()
                .is_some_and(|path| path.contains(" for "))
    };
    let mut refs: Vec<ProviderRelationship> = Vec::new();
    for call in &calls {
        throw_if_aborted(signal)?;
        let receiver = call.receiver;
        let mut receiver_type: Option<&str> = None;
        if receiver.is("self") {
            receiver_type = Some(&*call.owner);
        } else if receiver.is("identifier") {
            receiver_type = call.locals.get(receiver.text()).map(String::as_str);
        } else if receiver.is("field_expression")
            && receiver
                .child_for_field_name("value")
                .is_some_and(|value| value.is("self"))
        {
            let field = receiver
                .child_for_field_name("field")
                .map(Node::text)
                .filter(|field| !field.is_empty());
            let key = format!("{}#{}", call.file, call.owner);
            receiver_type = field
                .filter(|_| !ambiguous_fields.contains(&key))
                .and_then(|field| fields.get(&key)?.get(field))
                .map(String::as_str);
        }
        let Some(mut receiver_type) = receiver_type.filter(|found| !found.is_empty()) else {
            continue;
        };
        let mut inferred_file: Option<&str> = None;
        if let Some(inferred) = receiver_type.strip_prefix('@') {
            let mut parts = inferred.split('.');
            let owner = parts.next().unwrap_or("");
            let name = parts.next();
            if !owner.is_empty() && call.ambiguous_imports.contains(owner) {
                continue;
            }
            // `(owner && call.imports.get(owner)) ?? call.file`: an empty owner names no file
            let target_file = if owner.is_empty() {
                ""
            } else {
                call.imports.get(owner).map_or(call.file, String::as_str)
            };
            let providers: Vec<&Method<'_>> = methods
                .iter()
                .filter(|method| {
                    method.fact.file == target_file
                        && method.owner == owner
                        && Some(method.fact.name.as_str()) == name
                        && plain(method)
                })
                .collect();
            let [provider] = providers.as_slice() else {
                continue;
            };
            inferred_file = Some(&provider.fact.file);
            match provider.return_type.as_deref() {
                Some(returned) if !returned.is_empty() => receiver_type = returned,
                _ => continue,
            }
        }
        let generic_trait = call.bounds.get(receiver_type).map(String::as_str);
        let Some(target_type) = generic_trait.or_else(|| type_name(receiver_type)) else {
            continue;
        };
        if call.ambiguous_imports.contains(target_type) {
            continue;
        }
        let target_file = inferred_file
            .or_else(|| call.imports.get(target_type).map(String::as_str))
            .unwrap_or(call.file);
        let targets: Vec<&Method<'_>> = methods
            .iter()
            .filter(|method| {
                method.fact.file == target_file
                    && method.owner == target_type
                    && method.fact.name == call.name
                    && if generic_trait.is_some() {
                        method.is_trait
                    } else {
                        plain(method)
                    }
            })
            .collect();
        let [target] = targets.as_slice() else {
            continue;
        };
        refs.push(heuristic(
            call.from.to_string(),
            target.fact.identity.clone(),
            "call",
            call.file,
            call.node,
        ));
    }
    Ok(refs)
}
