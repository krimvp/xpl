//! Port of `packages/core/src/implementations.ts`.
//!
//! Implementations: who implements an interface (or one of its methods), and which interface method a
//! method implements. `xpl refs` uses it to hop through interfaces: a call to `JobQueue.Requeue` ends at a
//! declaration without a body, and what runs is the implementation.
//!
//! The index has two kinds of `implements` reference:
//!
//! - type level: `Queue implements JobQueue` (a TS `implements` clause, or the implicit interface
//!   satisfaction of Go, inferred from the method sets). Members are not linked then, so the members of an
//!   implementing type are matched by name: `JobQueue.Requeue` is implemented by `Queue.Requeue`. Go methods
//!   may sit in another file of the package, so the files next to the type are searched too.
//! - member level: `Impl.run implements Base.run`, from a precise (SCIP) index. Used as they are.
//!
//! An interface that extends another one passes its implementers on to it (whoever implements `ReadCloser`
//! implements `Reader`). Overriding a method of a base class is an `extends` relation, not an implementation:
//! `overrides_of` and `overridden_by` (below) answer it for the languages whose calls dispatch at run time.
//!
//! The walks over `extends` references are loops with a stack here, where TypeScript recurses, so that a
//! very long chain cannot overflow the call stack (PORTING.md, Decisions 7). They visit in the same order.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde::Serialize;

use crate::change::name_of;
use crate::index_model::{dir_of, IndexModel};
use crate::schema::{FileLanguage, IndexedSymbol, ReferenceKind, Resolution, SymbolId, SymbolKind};
use crate::util::cmp;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Implementation {
    /// The implementing symbol (`implementations_of`) or the implemented one (`implemented_by`).
    pub id: SymbolId,
    /// How sure the index is: the resolution of the `implements` reference the answer rests on.
    pub resolution: Resolution,
}

/// Members that can implement or be implemented: methods, and fields / properties.
fn is_member_kind(kind: SymbolKind) -> bool {
    matches!(kind, SymbolKind::Method | SymbolKind::Variable)
}

fn parent_path_of(path: &str) -> &str {
    path.rfind('.').map_or("", |dot| &path[..dot])
}

/// The file itself, then the other files of its directory that have the same language (a Go package).
fn neighbours<'a>(index: &'a IndexModel, file: &'a str) -> Vec<&'a str> {
    let language = index.file(file).map(|f| f.language);
    let mut out = vec![file];
    out.extend(
        index
            .dir_children(dir_of(file))
            .files
            .iter()
            .map(String::as_str)
            .filter(|f| *f != file && index.file(f).map(|f| f.language) == language),
    );
    out
}

/// The symbol `path` in `file`, or in the files next to it (Go declares methods anywhere in the package).
fn find_near<'a>(index: &'a IndexModel, file: &str, path: &str) -> Option<&'a IndexedSymbol> {
    neighbours(index, file)
        .into_iter()
        .find_map(|candidate| index.symbol_at(candidate, path))
}

/// The type a member belongs to: its parent symbol, else the type of that name declared next to it.
fn owner_of<'a>(index: &'a IndexModel, sym: &IndexedSymbol) -> Option<&'a IndexedSymbol> {
    if let Some(parent) = index.parent_symbol(&sym.id) {
        return Some(parent);
    }
    let path = parent_path_of(&sym.path);
    if path.is_empty() {
        None
    } else {
        find_near(index, &sym.file, path)
    }
}

/// `type` and the interfaces it extends, transitively.
fn interface_closure<'a>(index: &'a IndexModel, ty: &'a IndexedSymbol) -> Vec<&'a IndexedSymbol> {
    let mut out = vec![ty];
    let mut seen: HashSet<&str> = HashSet::from([ty.id.as_str()]);
    let mut stack = vec![index.refs_from(&ty.id).iter()];
    while let Some(refs) = stack.last_mut() {
        let Some(reference) = refs.next() else {
            stack.pop();
            continue;
        };
        if reference.kind != ReferenceKind::Extends {
            continue;
        }
        let target = index
            .symbol(&reference.to)
            .filter(|target| target.kind == SymbolKind::Interface);
        if let Some(target) = target.filter(|target| seen.insert(&target.id)) {
            out.push(target);
            stack.push(index.refs_from(&target.id).iter());
        }
    }
    out
}

type Found = IndexMap<SymbolId, Implementation>;

/// The types that implement `type_id`, directly or through an interface that extends it.
fn implementers(index: &IndexModel, type_id: &str) -> Vec<Implementation> {
    let mut out = Found::new();
    let mut seen: HashSet<&str> = HashSet::from([type_id]);
    let mut stack = vec![index.refs_to(type_id).iter()];
    while let Some(refs) = stack.last_mut() {
        let Some(reference) = refs.next() else {
            stack.pop();
            continue;
        };
        let Some(from) = index.symbol(&reference.from) else {
            continue;
        };
        if reference.kind == ReferenceKind::Implements {
            add(&mut out, &from.id, reference.resolution);
        } else if reference.kind == ReferenceKind::Extends
            && from.kind == SymbolKind::Interface
            && seen.insert(&from.id)
        {
            stack.push(index.refs_to(&from.id).iter());
        }
    }
    out.into_values().collect()
}

/// Keeps the better resolution when an id is found twice.
fn add(out: &mut Found, id: &str, resolution: Resolution) {
    let better = out.get(id).is_none_or(|known| {
        known.resolution == Resolution::Heuristic && resolution == Resolution::Precise
    });
    if better {
        out.insert(
            id.to_string(),
            Implementation {
                id: id.to_string(),
                resolution,
            },
        );
    }
}

fn sorted(index: &IndexModel, out: Found, skip: &str) -> Vec<Implementation> {
    let mut list: Vec<Implementation> = out.into_values().filter(|imp| imp.id != skip).collect();
    list.sort_by(|a, b| {
        let x = index.symbol(&a.id);
        let y = index.symbol(&b.id);
        cmp(
            x.map_or("", |x| x.file.as_str()),
            y.map_or("", |y| y.file.as_str()),
        )
        .then(
            x.map_or(0, |x| x.range.start_line)
                .cmp(&y.map_or(0, |y| y.range.start_line)),
        )
        .then_with(|| cmp(&a.id, &b.id))
    });
    list
}

/// What implements `id`, sorted by file and line: for an interface (or any type) its implementers; for a
/// method or property of one, the same-named members of the implementing types, plus the members that
/// member-level `implements` references name. Empty for anything that nothing implements.
pub fn implementations_of(index: &IndexModel, id: &str) -> Vec<Implementation> {
    let Some(sym) = index.symbol(id) else {
        return Vec::new();
    };
    let mut out = Found::new();
    // member-level references into it, and type-level ones (with the interfaces that extend it)
    for reference in index.refs_to(id) {
        if reference.kind == ReferenceKind::Implements && index.symbol(&reference.from).is_some() {
            add(&mut out, &reference.from, reference.resolution);
        }
    }
    if !is_member_kind(sym.kind) {
        for imp in implementers(index, id) {
            add(&mut out, &imp.id, imp.resolution);
        }
        return sorted(index, out, id);
    }
    if let Some(owner) = owner_of(index, sym) {
        let name = name_of(&sym.path);
        for imp in implementers(index, &owner.id) {
            let member = index
                .symbol(&imp.id)
                .and_then(|ty| find_near(index, &ty.file, &format!("{}.{name}", ty.path)));
            if let Some(member) = member {
                add(&mut out, &member.id, imp.resolution);
            }
        }
    }
    sorted(index, out, id)
}

/// What `id` implements, sorted by file and line: for a method or property, the interface members it
/// implements (member-level references, or the same-named member of an interface its type implements); for a
/// type, the interfaces it implements. Empty when it implements nothing.
pub fn implemented_by(index: &IndexModel, id: &str) -> Vec<Implementation> {
    let Some(sym) = index.symbol(id) else {
        return Vec::new();
    };
    let mut out = Found::new();
    for reference in index.refs_from(id) {
        if reference.kind == ReferenceKind::Implements && index.symbol(&reference.to).is_some() {
            add(&mut out, &reference.to, reference.resolution);
        }
    }
    if is_member_kind(sym.kind) {
        if let Some(owner) = owner_of(index, sym) {
            let name = name_of(&sym.path);
            for reference in index.refs_from(&owner.id) {
                if reference.kind != ReferenceKind::Implements {
                    continue;
                }
                let Some(iface) = index.symbol(&reference.to) else {
                    continue;
                };
                for ty in interface_closure(index, iface) {
                    let member = index.symbol_at(&ty.file, &format!("{}.{name}", ty.path));
                    if let Some(member) = member {
                        add(&mut out, &member.id, reference.resolution);
                    }
                }
            }
        }
    }
    sorted(index, out, id)
}

// ─── Overrides ────────────────────────────────────────────────────────────────────────────────────

/// Languages whose method calls dispatch on the class of the object at run time, so that a call of a base class's
/// method may run a subclass's override (TS / JS, Python). Go is not one: embedding promotes methods, and a call
/// on the embedded type never runs the outer type's method of the same name.
const VIRTUAL_LANGUAGES: [FileLanguage; 4] = [
    FileLanguage::Typescript,
    FileLanguage::Tsx,
    FileLanguage::Javascript,
    FileLanguage::Python,
];

/// Constructors are not overridden in this sense: `new Base()` or `super().__init__()` never runs a subclass's.
const CONSTRUCTORS: [&str; 3] = ["constructor", "__init__", "__new__"];

/// The class a method of a dispatching language belongs to, and the method's name; `None` otherwise.
fn overridable<'a>(
    index: &'a IndexModel,
    sym: &'a IndexedSymbol,
) -> Option<(&'a IndexedSymbol, &'a str)> {
    let language = index.file(&sym.file).map(|file| file.language)?;
    if sym.kind != SymbolKind::Method || !VIRTUAL_LANGUAGES.contains(&language) {
        return None;
    }
    let name = name_of(&sym.path);
    if CONSTRUCTORS.contains(&name) {
        return None;
    }
    let owner = index.parent_symbol(&sym.id)?;
    (owner.kind == SymbolKind::Class).then_some((owner, name))
}

/// `resolution === "precise" && ref.resolution === "precise" ? "precise" : "heuristic"`.
fn weaker(a: Resolution, b: Resolution) -> Resolution {
    if a == Resolution::Precise && b == Resolution::Precise {
        Resolution::Precise
    } else {
        Resolution::Heuristic
    }
}

/// The methods of subclasses (transitively) that override `id`, a method of a class, sorted by file and line. A
/// call of `id` may run any of them. Empty for anything else, and for Go.
pub fn overrides_of(index: &IndexModel, id: &str) -> Vec<Implementation> {
    let Some((owner, name)) = index.symbol(id).and_then(|sym| overridable(index, sym)) else {
        return Vec::new();
    };
    let mut out = Found::new();
    let mut seen: HashSet<&str> = HashSet::from([owner.id.as_str()]);
    let mut stack = vec![(index.refs_to(&owner.id).iter(), Resolution::Precise)];
    while let Some((refs, resolution)) = stack.last_mut() {
        let Some(reference) = refs.next() else {
            stack.pop();
            continue;
        };
        if reference.kind != ReferenceKind::Extends {
            continue;
        }
        let sub = index
            .symbol(&reference.from)
            .filter(|sub| sub.kind == SymbolKind::Class);
        let Some(sub) = sub.filter(|sub| seen.insert(&sub.id)) else {
            continue;
        };
        let via = weaker(*resolution, reference.resolution);
        let member = index.symbol_at(&sub.file, &format!("{}.{name}", sub.path));
        if let Some(member) = member.filter(|member| member.kind == SymbolKind::Method) {
            add(&mut out, &member.id, via);
        }
        stack.push((index.refs_to(&sub.id).iter(), via));
    }
    sorted(index, out, id)
}

/// The method that `id` overrides: the nearest base class (breadth first, bases in their order) that has a
/// method of that name. At most one; empty for anything else, and for Go.
pub fn overridden_by(index: &IndexModel, id: &str) -> Vec<Implementation> {
    let Some((owner, name)) = index.symbol(id).and_then(|sym| overridable(index, sym)) else {
        return Vec::new();
    };
    let mut seen: HashSet<&str> = HashSet::from([owner.id.as_str()]);
    let mut level = vec![(owner, Resolution::Precise)];
    while !level.is_empty() {
        let mut next = Vec::new();
        for (cls, resolution) in level {
            for reference in index.refs_from(&cls.id) {
                if reference.kind != ReferenceKind::Extends {
                    continue;
                }
                let base = index
                    .symbol(&reference.to)
                    .filter(|base| base.kind == SymbolKind::Class);
                let Some(base) = base.filter(|base| seen.insert(&base.id)) else {
                    continue;
                };
                let via = weaker(resolution, reference.resolution);
                let member = index.symbol_at(&base.file, &format!("{}.{name}", base.path));
                if let Some(member) = member.filter(|member| member.kind == SymbolKind::Method) {
                    return vec![Implementation {
                        id: member.id.clone(),
                        resolution: via,
                    }];
                }
                next.push((base, via));
            }
        }
        level = next;
    }
    Vec::new()
}
