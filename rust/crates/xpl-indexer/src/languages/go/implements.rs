//! Port of `packages/indexer/src/languages/go/implements.ts`.
//!
//! Implicit interface satisfaction: Go's `LanguagePack::infer_refs`.
//!
//! A Go type implements an interface without saying so, so no site in the code expresses the relation. This
//! pass derives it from the symbols: a named type T (struct, or any other non-interface type) implements an
//! interface I declared anywhere in the repository when T's method set has every method of I.
//!
//! - T's method set is every method declared on T or *T in any file of T's package directory, plus what T
//!   promotes from its embedded fields (struct or interface types resolved in the repository, transitively).
//!   Pointer and value receivers are not told apart: the question is whether `T` or `*T` satisfies I.
//! - I's method set is its own methods plus those of its embedded interfaces, flattened. Empty interfaces are
//!   skipped, and so are interfaces with an embedded element that cannot be resolved (`io.Reader`): their
//!   method set is unknown, and a guess would only produce false edges. `error` is known. Constraint
//!   interfaces (`interface{ ~int | ~string; String() string }`, or embedding one) can only be used as type
//!   constraints and are skipped too.
//! - A method matches by name and, when both signatures are known, by a coarse signature (parameter and result
//!   counts and the shape of their types, see ./signature.rs): `Get(key string) int` is not `Get() error`.
//!   Without the signature check unrelated types that merely share a method name would all be reported.
//! - Unexported method names only count within one package (directory): `interface{ close() }` cannot be
//!   satisfied from another package.
//!
//! The ref goes from T's symbol to I's symbol; its site is T's declaration name (a type symbol's range starts
//! at its name, see ./extract.rs). Embedded fields and interface elements are the `extends` sites the
//! resolver already turned into `extends` refs, which is how they are resolved here.
//!
//! Rust only: the types are held in a list and name each other by position, and `flatten` and
//! `is_constraint` loop where TypeScript recurses, so a long chain of embedded types cannot overflow the
//! stack (PORTING.md, Decisions 7). They visit the types in the order the recursion does.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use xpl_core::util::{cmp, utf16_len};
use xpl_core::{Range, ReferenceKind, SymbolKind};

use crate::languages::types::{InferRefsInput, InferredRef, SiteKind};
use crate::symbols::SymbolEntry;

use super::signature::{is_go_file_data, signatures_compatible, Signature};

/// A method of a method set: `scope` is the package directory of an unexported name, `""` for exported ones.
struct MethodInfo<'a> {
    scope: &'a str,
    sig: Option<Rc<Signature>>,
}

enum Embed {
    /// Position of the target in the list of types.
    Type(usize),
    Error,
    Ignored,
    Unknown,
}

/// The methods declared on one type, by name, with the signature where the file's data has one.
type OwnMethods<'a> = IndexMap<&'a str, Option<Rc<Signature>>>;

struct TypeNode<'a> {
    entry: &'a SymbolEntry,
    id: &'a str,
    dir: &'a str,
    name: &'a str,
    is_interface: bool,
    /// The interface lists types (`~int | string`): a constraint, not an interface.
    type_set: bool,
    /// The methods declared on the type (interface: its own methods), with their signatures.
    own: OwnMethods<'a>,
    embeds: Vec<Embed>,
    /// Flattened method set.
    methods: Option<IndexMap<&'a str, Rc<MethodInfo<'a>>>>,
    /// Some embedded element could not be resolved, so `methods` may be missing names.
    incomplete: bool,
    /// Memoised `is_constraint` (interfaces only).
    constraint: Option<bool>,
}

fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..i],
        None => "",
    }
}

static EXPORTED_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Lu}").expect("a valid pattern"));

fn is_exported(name: &str) -> bool {
    EXPORTED_RE.is_match(name)
}

type SiteKey<'a> = (&'a str, i64, i64, i64, i64);

fn site_key<'a>(from: &'a str, site: &Range) -> SiteKey<'a> {
    (
        from,
        site.start_line,
        site.start_col.unwrap_or(0),
        site.end_line,
        site.end_col.unwrap_or(0),
    )
}

/// The first step of TypeScript's `flatten`: the methods the type declares itself.
fn start_flatten(node: &mut TypeNode<'_>) {
    let mut methods = IndexMap::new();
    for (name, sig) in &node.own {
        methods.insert(
            *name,
            Rc::new(MethodInfo {
                scope: if is_exported(name) { "" } else { node.dir },
                sig: sig.clone(),
            }),
        );
    }
    node.methods = Some(methods);
}

/// The method set of `nodes[start]`, promoted methods included (cycle-safe: a cycle adds nothing). It is left
/// in `methods` of the node, and of every type the node embeds.
fn flatten<'a>(nodes: &mut [TypeNode<'a>], start: usize, error_method: &Rc<MethodInfo<'a>>) {
    if nodes[start].methods.is_some() {
        return;
    }
    start_flatten(&mut nodes[start]);
    // (a type, the next of its embeds to add)
    let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
    while let Some(&(n, i)) = stack.last() {
        let Some(embed) = nodes[n].embeds.get(i) else {
            stack.pop();
            continue;
        };
        match *embed {
            Embed::Type(target) => {
                if nodes[target].methods.is_none() {
                    // comes back to this embed once the target is flattened
                    start_flatten(&mut nodes[target]);
                    stack.push((target, 0));
                    continue;
                }
                // A target that is being flattened further down the stack (a cycle) gives what it has so far.
                if target != n {
                    let promoted = nodes[target].methods.take();
                    if let (Some(promoted), Some(methods)) = (&promoted, &mut nodes[n].methods) {
                        for (name, info) in promoted {
                            if !methods.contains_key(name) {
                                methods.insert(*name, info.clone());
                            }
                        }
                    }
                    nodes[target].methods = promoted;
                }
                if nodes[target].incomplete {
                    nodes[n].incomplete = true;
                }
            }
            Embed::Error => {
                if let Some(methods) = &mut nodes[n].methods {
                    if !methods.contains_key("Error") {
                        methods.insert("Error", error_method.clone());
                    }
                }
            }
            Embed::Unknown => nodes[n].incomplete = true,
            Embed::Ignored => {}
        }
        if let Some(top) = stack.last_mut() {
            top.1 += 1;
        }
    }
}

/// Does the interface declare a type set, itself or through an embedded element?
fn is_constraint(nodes: &mut [TypeNode<'_>], start: usize) -> bool {
    if let Some(constraint) = nodes[start].constraint {
        return constraint;
    }
    nodes[start].constraint = Some(false); // cycle guard
    let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
    while let Some(&(n, i)) = stack.last() {
        if nodes[n].type_set {
            nodes[n].constraint = Some(true);
            stack.pop();
            continue;
        }
        let Some(embed) = nodes[n].embeds.get(i) else {
            stack.pop(); // no embed says so: it stays false
            continue;
        };
        // an interface can only embed interfaces and type sets: a struct or defined type in there is a type set
        let found = match *embed {
            Embed::Type(target) if !nodes[target].is_interface => true,
            Embed::Type(target) => match nodes[target].constraint {
                Some(constraint) => constraint,
                None => {
                    // comes back to this embed once the target is known
                    nodes[target].constraint = Some(false);
                    stack.push((target, 0));
                    continue;
                }
            },
            _ => false,
        };
        if found {
            nodes[n].constraint = Some(true);
            stack.pop();
        } else if let Some(top) = stack.last_mut() {
            top.1 += 1;
        }
    }
    nodes[start].constraint == Some(true)
}

/// Span of the declaration name of a type symbol (whose range starts at the name).
fn name_site(node: &TypeNode<'_>) -> Range {
    let start_line = node.entry.span.start_line;
    let start_col = node.entry.span.start_col;
    Range {
        start_line,
        start_col: Some(start_col),
        end_line: start_line,
        end_col: Some(start_col + utf16_len(node.name) as i64 - 1),
    }
}

/// `FileFacts.data` of one file, as far as this pass reads it.
struct FileData<'a> {
    signatures: HashMap<&'a str, Rc<Signature>>,
    constraints: HashSet<&'a str>,
}

fn read_file_data(data: &Value) -> FileData<'_> {
    let mut signatures = HashMap::new();
    if let Some(Value::Object(map)) = data.get("signatures") {
        for (path, signature) in map {
            if let Ok(signature) = Signature::deserialize(signature) {
                signatures.insert(path.as_str(), Rc::new(signature));
            }
        }
    }
    let constraints = data
        .get("constraints")
        .and_then(Value::as_array)
        .map(|paths| paths.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    FileData {
        signatures,
        constraints,
    }
}

pub fn infer_go_implements(input: &InferRefsInput<'_>) -> Vec<InferredRef> {
    let go_files: HashSet<&str> = input.files.iter().map(|f| f.path.as_str()).collect();
    let mut data_of: HashMap<&str, FileData<'_>> = HashMap::new();
    for file in input.files {
        if is_go_file_data(file.data.as_ref()) {
            if let Some(data) = &file.data {
                data_of.insert(file.path.as_str(), read_file_data(data));
            }
        }
    }

    // 1. Named types and the methods declared on them, per package directory.
    let mut types: IndexMap<&str, TypeNode<'_>> = IndexMap::new();
    let mut methods_of: HashMap<(&str, &str), OwnMethods<'_>> = HashMap::new();
    for entry in input.entries {
        let symbol = &entry.symbol;
        if !go_files.contains(symbol.file.as_str()) {
            continue;
        }
        let dir = dir_of(&symbol.file);
        let base_path = entry.base_path.as_str();
        match base_path.find('.') {
            None => {
                if !matches!(
                    symbol.kind,
                    SymbolKind::Interface | SymbolKind::Class | SymbolKind::Type
                ) {
                    continue;
                }
                types.insert(
                    symbol.id.as_str(),
                    TypeNode {
                        entry,
                        id: symbol.id.as_str(),
                        dir,
                        name: base_path,
                        is_interface: symbol.kind == SymbolKind::Interface,
                        type_set: data_of
                            .get(symbol.file.as_str())
                            .is_some_and(|data| data.constraints.contains(base_path)),
                        own: IndexMap::new(),
                        embeds: Vec::new(),
                        methods: None,
                        incomplete: false,
                        constraint: None,
                    },
                );
            }
            Some(dot) => {
                if symbol.kind != SymbolKind::Method || base_path[dot + 1..].contains('.') {
                    continue;
                }
                let name = &base_path[dot + 1..];
                let sig = data_of
                    .get(symbol.file.as_str())
                    .and_then(|data| data.signatures.get(base_path))
                    .cloned();
                let methods = methods_of.entry((dir, &base_path[..dot])).or_default();
                match methods.get_mut(name) {
                    // the first known signature of a name stays
                    Some(known) => {
                        if known.is_none() {
                            *known = sig;
                        }
                    }
                    None => {
                        methods.insert(name, sig);
                    }
                }
            }
        }
    }
    let mut nodes: Vec<TypeNode<'_>> = Vec::with_capacity(types.len());
    let mut position: HashMap<&str, usize> = HashMap::with_capacity(types.len());
    for (id, mut node) in types {
        if let Some(methods) = methods_of.get(&(node.dir, node.name)) {
            for (name, sig) in methods {
                node.own.insert(*name, sig.clone());
            }
        }
        position.insert(id, nodes.len());
        nodes.push(node);
    }

    // 2. Embedded fields / interface elements: the `extends` sites, resolved through the refs the resolver made.
    let mut extends_refs: HashMap<SiteKey<'_>, &str> = HashMap::new();
    for reference in input.refs {
        if reference.kind == ReferenceKind::Extends {
            extends_refs.insert(
                site_key(&reference.from, &reference.site),
                reference.to.as_str(),
            );
        }
    }
    for file in input.files {
        for site in &file.sites {
            if site.kind != SiteKind::Extends {
                continue;
            }
            let owner = input.lookup.innermost_entry(
                &file.path,
                site.site.start_line,
                Some(site.site.start_col),
            );
            let Some(&node) = owner.and_then(|owner| position.get(owner.symbol.id.as_str())) else {
                continue;
            };
            let to = extends_refs.get(&site_key(nodes[node].id, &site.site.range()));
            let target = to.and_then(|to| position.get(to));
            let embed = if let Some(&target) = target {
                Embed::Type(target)
            } else if site.qualifier.is_empty() && site.name == "error" {
                Embed::Error
            } else if site.qualifier.is_empty() && site.name == "any" {
                Embed::Ignored
            } else {
                Embed::Unknown
            };
            nodes[node].embeds.push(embed);
        }
    }

    // What `error` requires: `Error() string`.
    let error_method = Rc::new(MethodInfo {
        scope: "",
        sig: Some(Rc::new(Signature {
            params: Vec::new(),
            results: vec!["string".to_string()],
        })),
    });

    // 3. Which concrete type has which method names.
    let mut by_method: HashMap<&str, Vec<usize>> = HashMap::new();
    for node in 0..nodes.len() {
        if nodes[node].is_interface {
            continue;
        }
        flatten(&mut nodes, node, &error_method);
        if let Some(methods) = &nodes[node].methods {
            for name in methods.keys() {
                by_method.entry(name).or_default().push(node);
            }
        }
    }

    // 4. Every interface with a known, non-empty method set against the types that have its rarest method.
    let mut out: Vec<InferredRef> = Vec::new();
    let mut interfaces: Vec<usize> = (0..nodes.len())
        .filter(|&node| nodes[node].is_interface)
        .collect();
    interfaces.sort_by(|&a, &b| cmp(nodes[a].id, nodes[b].id));
    for iface in interfaces {
        flatten(&mut nodes, iface, &error_method);
        let size = nodes[iface].methods.as_ref().map_or(0, IndexMap::len);
        if size == 0 || nodes[iface].incomplete || is_constraint(&mut nodes, iface) {
            continue;
        }
        let Some(required) = &nodes[iface].methods else {
            continue;
        };
        let mut rarest: Option<&str> = None;
        let mut rarest_count = usize::MAX;
        for name in required.keys() {
            let count = by_method.get(name).map_or(0, Vec::len);
            if count < rarest_count {
                rarest = Some(name);
                rarest_count = count;
            }
        }
        let candidates = rarest
            .and_then(|rarest| by_method.get(rarest))
            .map_or(&[][..], Vec::as_slice);
        for &candidate in candidates {
            // every type that is no interface was flattened in step 3
            let Some(have) = &nodes[candidate].methods else {
                continue;
            };
            let mut satisfied = true;
            for (name, want) in required {
                let ok = have.get(name).is_some_and(|found| {
                    (want.scope.is_empty() || found.scope == want.scope)
                        && match (&want.sig, &found.sig) {
                            (Some(want), Some(found)) => signatures_compatible(want, found),
                            _ => true,
                        }
                });
                if !ok {
                    satisfied = false;
                    break;
                }
            }
            if satisfied {
                out.push(InferredRef {
                    from: nodes[candidate].id.to_string(),
                    to: nodes[iface].id.to_string(),
                    kind: ReferenceKind::Implements,
                    site: name_site(&nodes[candidate]),
                });
            }
        }
    }
    out.sort_by(|a, b| cmp(&a.from, &b.from).then_with(|| cmp(&a.to, &b.to)));
    out
}
