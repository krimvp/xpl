//! Port of `packages/cli/src/draft-data.ts`.
//!
//! `xpl draft data`: what data the code keeps and how its types relate. One data-model map (`view:<slug>-data`,
//! `boxText: "members"`): a table per type (class, interface, type, enum), a row per field the index knows, and
//! arrows from a field to the type it holds (`references`) and from a type to what it extends or implements.
//!
//! Which types: those of the scope (the repo, a folder or a file; tests, examples, docs and fixtures left out) that
//! hold or are held by another one; a type with no fields (a function type, an alias) only when it extends or
//! implements one, or one implements it. The linked types fall into groups (types that link to each other). Each group
//! starts at the type that reaches the most others through its fields and heritage (never at one with no fields) and
//! grows along the links: each next box is linked to the boxes already picked, below one of them (a type a box's field
//! holds, or one that implements or extends a box) first, then the most used, then the one with the most types below
//! it. The groups share the box budget (at most 6 boxes, 8 rows a box; a later group keeps room for 2). A type
//! entry (`sym:`) starts there instead, and only types linked to it (two links away at most) join. Each box gets a
//! summary TODO with what the index knows. Field rows get none: a row shows its declaration. A tour: the first type,
//! the next types (each group's first among them), a step on the rest of the map, and where to go next.
//!
//! Rust only: types are compared by address (`std::ptr::eq`) where TypeScript compares the objects; every symbol is
//! one object of the model in both.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ptr;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Map, Value};
use xpl_core::collate::locale_compare;
use xpl_core::util::{utf16_len, utf16_slice};
use xpl_core::{
    base_name, is_test_file, AnchorInput, AnchorRole, Error, IndexModel, IndexedSymbol, Range,
    ReferenceKind, Resolution, SymbolKind, TextCache,
};

use crate::draft::{
    name_list, not_product, note, stored_node_ids, symbol_lines, todo, tour_step, Draft,
    DraftInput, DraftKind, FreeIds,
};
use crate::draft_class::kebab;
use crate::format::{kind_word, plural};
use crate::target::Target;

/// `DATA_LIMITS`.
pub struct DataLimits {
    /// Boxes (types) on the map: the top of the skill's budget for a data map (3-6 tables).
    pub boxes: usize,
    /// Rows (fields) a box.
    pub rows: usize,
    /// Tour steps: the types, the rest of the map, and where to go next.
    pub steps: usize,
    /// Links from a type entry: the types this many links away join.
    pub reach: usize,
    /// Boxes a later group of types keeps, when it has that many.
    pub group: usize,
    /// Names in a hint.
    pub hints: usize,
}

pub const DATA_LIMITS: DataLimits = DataLimits {
    boxes: 6,
    rows: 8,
    steps: 6,
    reach: 2,
    group: 2,
    hints: 4,
};

const TYPE_KINDS: [SymbolKind; 4] = [
    SymbolKind::Class,
    SymbolKind::Interface,
    SymbolKind::Type,
    SymbolKind::Enum,
];

/// `LINK_KINDS[kind]`.
fn link_kind(kind: ReferenceKind) -> Option<LinkKind> {
    match kind {
        ReferenceKind::TypeRef => Some(LinkKind::References),
        ReferenceKind::Extends => Some(LinkKind::Extends),
        ReferenceKind::Implements => Some(LinkKind::Implements),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LinkKind {
    References,
    Extends,
    Implements,
}

impl LinkKind {
    fn as_str(self) -> &'static str {
        match self {
            LinkKind::References => "references",
            LinkKind::Extends => "extends",
            LinkKind::Implements => "implements",
        }
    }
}

/// A field of `from` holds a `to` (`via` the field), or `from` extends or implements `to`.
#[derive(Clone, Copy)]
struct Link<'m> {
    from: &'m IndexedSymbol,
    to: &'m IndexedSymbol,
    kind: LinkKind,
    via: Option<&'m IndexedSymbol>,
    heuristic: bool,
}

fn sym_id(sym: &IndexedSymbol) -> String {
    format!("sym:{}#{}", sym.file, sym.path)
}

fn short_name(sym: &IndexedSymbol) -> &str {
    sym.path.rsplit('.').next().unwrap_or(&sym.path)
}

fn by_place(a: &IndexedSymbol, b: &IndexedSymbol) -> std::cmp::Ordering {
    locale_compare(&a.file, &b.file).then(a.range.start_line.cmp(&b.range.start_line))
}

/// The fields of a type the index knows (its variables), in the order the code declares them.
fn fields_of<'m>(model: &'m IndexModel, ty: &IndexedSymbol) -> Vec<&'m IndexedSymbol> {
    let mut list: Vec<&IndexedSymbol> = model
        .child_symbols(&ty.id)
        .iter()
        .filter(|c| c.kind == SymbolKind::Variable)
        .collect();
    list.sort_by(|a, b| by_place(a, b));
    list
}

/// What a qualified name starts with: a Go type's package (its folder), else its file's name.
fn qualifier(model: &IndexModel, sym: &IndexedSymbol) -> String {
    static EXTENSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\.[^.]+$").expect("a valid pattern"));
    let parts: Vec<&str> = sym.file.split('/').collect();
    if model
        .file(&sym.file)
        .is_some_and(|f| f.language.as_str() == "go")
        && parts.len() > 1
    {
        return parts[parts.len() - 2].to_string();
    }
    EXTENSION
        .replace(parts.last().copied().unwrap_or(&sym.file), "")
        .into_owned()
}

/// Is a type reference the object of an indexed access (`Options['baseUrl']`)? The field holds the type of one member
/// of `Options`, not an `Options`.
fn indexed_access(texts: &TextCache, file: &str, site: &Range) -> bool {
    static ACCESS: LazyLock<Regex> = LazyLock::new(|| {
        let s = &crate::outside::S[1..crate::outside::S.len() - 1];
        Regex::new(&format!(r"^[A-Za-z0-9_$.]+[{s}]*\[[{s}]*[^\]{s}]")).expect("a valid pattern")
    });
    let Some(start_col) = site.start_col else {
        return false;
    };
    let text = texts.lines(file);
    let line = text
        .as_deref()
        .and_then(|t| {
            usize::try_from(site.start_line - 1)
                .ok()
                .and_then(|i| t.line(i))
        })
        .unwrap_or("");
    let from = (start_col - 1).max(0) as usize;
    let rest = if from >= utf16_len(line) {
        ""
    } else {
        utf16_slice(line, from, utf16_len(line))
    };
    ACCESS.is_match(rest)
}

/// Why a type's box has no rows, in the words of its kind and language.
fn no_fields_reason(model: &IndexModel, ty: &IndexedSymbol) -> &'static str {
    if ty.kind == SymbolKind::Interface {
        return "an interface has methods, not fields";
    }
    if ty.kind == SymbolKind::Type {
        return "a type alias holds fields only when it is an object type `{ ... }`";
    }
    if ty.kind == SymbolKind::Enum {
        return "an enum holds values, not fields";
    }
    if model
        .file(&ty.file)
        .is_some_and(|f| f.language.as_str() == "python")
    {
        return "a Python attribute set outside `__init__` is not a field";
    }
    "the index knows no field of it"
}

/// `list.includes(sym)`.
fn has(list: &[&IndexedSymbol], sym: &IndexedSymbol) -> bool {
    list.iter().any(|s| ptr::eq(*s, sym))
}

/// A type with no fields, with the types that link to it.
struct Unboxed<'m> {
    sym: &'m IndexedSymbol,
    by: IndexSet<String>,
}

pub fn draft_data(input: &DraftInput, scope: &Target) -> Result<Draft, Error> {
    static EXTENSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\.[^.]+$").expect("a valid pattern"));
    let model = input.model;
    let texts = input.texts;
    let mut ids = FreeIds::new(input.explainer)?;
    let stored = stored_node_ids(input.explainer);
    let mut notes: Vec<String> = Vec::new();

    // ── The types of the scope (a type entry: of the whole repo, near it).
    let entry: Option<&IndexedSymbol> = match scope {
        Target::Symbol { symbol, .. } => Some(symbol),
        _ => None,
    };
    if let Some(entry) = entry.filter(|e| !TYPE_KINDS.contains(&e.kind)) {
        return Err(Error::new(format!(
            "{} is {} {}: a data map starts at a type (a class, interface, type or enum), a folder or a file",
            scope.id(),
            if entry.kind == SymbolKind::Interface {
                "an"
            } else {
                "a"
            },
            entry.kind.as_str()
        )));
    }
    let scope_path: &str = match scope {
        Target::Dir { path, .. } | Target::File { path, .. } => path,
        _ => "",
    };
    let off_map = not_product;
    // what the scope names itself stays in, even in a folder the map leaves out elsewhere (fixtures/)
    let asked = !scope_path.is_empty() && off_map(scope_path);
    let in_scope = |path: &str| {
        (match scope {
            Target::File { .. } => path == scope_path,
            Target::Dir { .. } => path.starts_with(&format!("{scope_path}/")),
            _ => true,
        }) && (asked || !off_map(path))
    };
    let candidates: Vec<&IndexedSymbol> = model
        .symbols()
        .iter()
        .filter(|s| TYPE_KINDS.contains(&s.kind) && in_scope(&s.file))
        .collect();
    let mut is_candidate: HashSet<&str> = candidates.iter().map(|s| s.id.as_str()).collect();
    if let Some(entry) = entry {
        is_candidate.insert(&entry.id);
    }

    // ── The links between them: a type extends or implements one, or one of its fields holds one. (A type that
    // only names another in its own definition, a function type, holds nothing.)
    let mut links: Vec<Link> = Vec::new();
    let types: Vec<&IndexedSymbol> = candidates.iter().copied().chain(entry).collect();
    for ty in &types {
        let froms: Vec<&IndexedSymbol> = std::iter::once(*ty).chain(fields_of(model, ty)).collect();
        for from in froms {
            for r in model.refs_from(&from.id).iter() {
                let Some(kind) = link_kind(r.kind) else {
                    continue;
                };
                if (kind == LinkKind::References) == ptr::eq(from, *ty) {
                    continue;
                }
                let Some(to) = model.symbol(&r.to) else {
                    continue;
                };
                if to.id == ty.id || !is_candidate.contains(to.id.as_str()) {
                    continue;
                }
                if kind == LinkKind::References && indexed_access(texts, &from.file, &r.site) {
                    continue;
                }
                links.push(Link {
                    from: ty,
                    to,
                    kind,
                    via: (!ptr::eq(from, *ty)).then_some(from),
                    heuristic: r.resolution == Resolution::Heuristic,
                });
            }
        }
    }
    // A type with no fields is a table with no rows: a box only when it takes part in a hierarchy (an interface a
    // type implements). Held only, its name shows as the type of the rows that hold it.
    let has_fields = |s: &IndexedSymbol| !fields_of(model, s).is_empty();
    let original = links.clone();
    let in_hierarchy = |s: &IndexedSymbol| {
        original
            .iter()
            .any(|l| l.kind != LinkKind::References && (ptr::eq(l.from, s) || ptr::eq(l.to, s)))
    };
    // Such a type, with the types that link to it.
    let mut unboxed: IndexMap<String, Unboxed> = IndexMap::new();
    links.retain(|l| {
        for (s, other) in [(l.from, l.to), (l.to, l.from)] {
            if entry.is_some_and(|e| ptr::eq(s, e)) || has_fields(s) || in_hierarchy(s) {
                continue;
            }
            unboxed
                .entry(s.id.clone())
                .or_insert_with(|| Unboxed {
                    sym: s,
                    by: IndexSet::new(),
                })
                .by
                .insert(other.id.clone());
            return false;
        }
        true
    });
    let mut neighbours: IndexMap<String, IndexSet<String>> = IndexMap::new();
    for link in &links {
        for (a, b) in [(&link.from.id, &link.to.id), (&link.to.id, &link.from.id)] {
            neighbours.entry(a.clone()).or_default().insert(b.clone());
        }
    }
    for id in neighbours.keys() {
        unboxed.shift_remove(id);
    }
    // how much the code outside tests uses each type
    let uses = |sym: &IndexedSymbol| {
        model
            .refs_to(&sym.id)
            .iter()
            .filter(|r| !is_test_file(model.file_of_symbol_id(&r.from).unwrap_or("")))
            .count()
    };
    let mut symbol_by_id: IndexMap<&str, &IndexedSymbol> = IndexMap::new();
    for s in candidates.iter().copied().chain(entry) {
        symbol_by_id.insert(&s.id, s);
    }

    let mut pool: Vec<&IndexedSymbol> = symbol_by_id
        .values()
        .copied()
        .filter(|s| neighbours.contains_key(&s.id))
        .collect();
    if let Some(entry) = entry {
        if !neighbours.contains_key(&entry.id) {
            let python = model
                .file(&entry.file)
                .is_some_and(|f| f.language.as_str() == "python");
            return Err(Error::new(format!(
                "{} holds no other type in its fields, and no type holds it, extends it or implements it: there is no data model to draw{}",
                scope.id(),
                if python {
                    format!(
                        " (only the attributes `__init__` sets on `self` are fields; `xpl outline --under {}` lists them)",
                        scope.id()
                    )
                } else {
                    format!(" (`xpl outline --under {}` lists its fields)", scope.id())
                }
            )));
        }
        // the types a few links from the entry
        let mut near: HashSet<String> = HashSet::from([entry.id.clone()]);
        let mut level: Vec<String> = vec![entry.id.clone()];
        for _ in 0..DATA_LIMITS.reach {
            level = level
                .iter()
                .flat_map(|id| neighbours.get(id).into_iter().flatten().cloned())
                .filter(|id| !near.contains(id))
                .collect();
            for id in &level {
                near.insert(id.clone());
            }
        }
        pool.retain(|s| near.contains(&s.id));
    }
    if pool.is_empty() {
        let place = match scope {
            Target::Repo => "the repository".to_string(),
            _ => scope.id().to_string(),
        };
        return Err(Error::new(format!(
            "no type in {place} holds another one in a field, extends one or implements one: there is no data model to draw (`xpl outline --kind class,interface,type` lists the types)"
        )));
    }

    // ── The groups: types joined by links. Each starts at the type that reaches the most others (along a field to the
    // type it holds, or up a hierarchy), never at one with no fields; then one no type holds; then the most used.
    let used: HashMap<&str, usize> = pool.iter().map(|s| (s.id.as_str(), uses(s))).collect();
    let rank = |a: &IndexedSymbol, b: &IndexedSymbol| {
        let ua = used.get(a.id.as_str()).copied().unwrap_or(0) as i64;
        let ub = used.get(b.id.as_str()).copied().unwrap_or(0) as i64;
        (ub - ua).cmp(&0).then_with(|| by_place(a, b))
    };
    // "Down" a link: from a type to the type its field holds, and from a base or an interface to the types that extend
    // or implement it (a field of the interface's type holds one of them).
    let mut down: HashMap<String, Vec<String>> = HashMap::new();
    for l in &links {
        let (a, b) = if l.kind == LinkKind::References {
            (&l.from.id, &l.to.id)
        } else {
            (&l.to.id, &l.from.id)
        };
        down.entry(a.clone()).or_default().push(b.clone());
    }
    // How many types lie below `s`, leaving out those in `skip`.
    let reach = |s: &IndexedSymbol, skip: &HashSet<String>| -> usize {
        let mut seen: HashSet<&str> = HashSet::from([s.id.as_str()]);
        let mut queue: VecDeque<&str> = VecDeque::from([s.id.as_str()]);
        while let Some(at) = queue.pop_front() {
            for next in down.get(at).into_iter().flatten() {
                if seen.contains(next.as_str()) || skip.contains(next) {
                    continue;
                }
                seen.insert(next);
                queue.push_back(next);
            }
        }
        seen.len() - 1
    };
    let held_by = |s: &IndexedSymbol| {
        links
            .iter()
            .any(|l| ptr::eq(l.to, s) && l.kind == LinkKind::References)
    };
    let no_skip: HashSet<String> = HashSet::new();
    let mut groups: Vec<Vec<&IndexedSymbol>> = Vec::new();
    let mut grouped: HashSet<String> = HashSet::new();
    let mut ranked = pool.clone();
    ranked.sort_by(|a, b| rank(a, b));
    for s in ranked {
        if grouped.contains(&s.id) {
            continue;
        }
        let mut group: Vec<&IndexedSymbol> = Vec::new();
        let mut queue: VecDeque<&IndexedSymbol> = VecDeque::from([s]);
        grouped.insert(s.id.clone());
        while let Some(next) = queue.pop_front() {
            group.push(next);
            for id in neighbours.get(&next.id).into_iter().flatten() {
                let n = pool.iter().find(|p| &p.id == id);
                if let Some(n) = n {
                    if !grouped.contains(id) {
                        grouped.insert(id.clone());
                        queue.push_back(n);
                    }
                }
            }
        }
        let reaches: HashMap<&str, usize> = group
            .iter()
            .map(|g| (g.id.as_str(), reach(g, &no_skip)))
            .collect();
        group.sort_by(|a, b| {
            (has_fields(b) as i64 - has_fields(a) as i64)
                .cmp(&0)
                .then_with(|| {
                    (reaches[b.id.as_str()] as i64 - reaches[a.id.as_str()] as i64).cmp(&0)
                })
                .then_with(|| (held_by(a) as i64 - held_by(b) as i64).cmp(&0))
                .then_with(|| rank(a, b))
        });
        groups.push(group);
    }
    // the entry's group first; otherwise the largest
    let has_entry = |g: &[&IndexedSymbol]| entry.is_some_and(|e| has(g, e)) as i64;
    groups.sort_by(|a, b| {
        (has_entry(b) - has_entry(a))
            .cmp(&0)
            .then_with(|| (b.len() as i64 - a.len() as i64).cmp(&0))
    });

    // ── Pick the boxes, group by group: the first type, then along the links. A later group keeps room for a few.
    let mut picked: Vec<&IndexedSymbol> = Vec::new();
    let mut on_map: HashSet<String> = HashSet::new();
    let mut firsts: Vec<&IndexedSymbol> = Vec::new();
    let mut cut: Vec<&IndexedSymbol> = Vec::new();
    let mut apart: Vec<Vec<&IndexedSymbol>> = Vec::new();
    let keep = |g: &[&IndexedSymbol]| DATA_LIMITS.group.min(g.len()) as i64;
    for (i, group) in groups.iter().enumerate() {
        let room = DATA_LIMITS.boxes as i64 - picked.len() as i64;
        if room < keep(group) {
            apart.push(group.clone());
            continue;
        }
        let later: i64 = groups[i + 1..].iter().map(|g| keep(g)).sum();
        let share = keep(group).max((group.len() as i64).min(room - later));
        let first = match entry {
            Some(e) if has(group, e) => e,
            _ => group[0],
        };
        let mut mine: Vec<&IndexedSymbol> = vec![first];
        on_map.insert(first.id.clone());
        while (mine.len() as i64) < share {
            let links_to = |s: &IndexedSymbol| {
                neighbours
                    .get(&s.id)
                    .into_iter()
                    .flatten()
                    .filter(|id| on_map.contains(*id))
                    .count() as i64
            };
            // below a box first, then the most used, then the one with the most types below it
            let below = |s: &IndexedSymbol| {
                mine.iter()
                    .any(|m| down.get(&m.id).is_some_and(|d| d.contains(&s.id)))
                    as i64
            };
            let mut options: Vec<&IndexedSymbol> = group
                .iter()
                .copied()
                .filter(|s| !on_map.contains(&s.id) && links_to(s) > 0)
                .collect();
            options.sort_by(|a, b| {
                (below(b) - below(a))
                    .cmp(&0)
                    .then_with(|| rank(a, b))
                    .then_with(|| (reach(b, &on_map) as i64 - reach(a, &on_map) as i64).cmp(&0))
                    .then_with(|| (links_to(b) - links_to(a)).cmp(&0))
            });
            let Some(next) = options.first().copied() else {
                break;
            };
            mine.push(next);
            on_map.insert(next.id.clone());
        }
        picked.extend(mine.iter().copied());
        firsts.push(first);
        cut.extend(group.iter().copied().filter(|s| !on_map.contains(&s.id)));
    }

    // ── Names: a short name, qualified by its package or file where two types the draft names share it.
    // the types with no fields that a box holds: their names show in its rows
    let mut unboxed_held: Vec<&IndexedSymbol> = unboxed
        .values()
        .filter(|u| u.by.iter().any(|id| on_map.contains(id)))
        .map(|u| u.sym)
        .collect();
    let named: Vec<&IndexedSymbol> = picked
        .iter()
        .chain(cut.iter())
        .chain(apart.iter().flatten())
        .chain(unboxed_held.iter())
        .copied()
        .collect();
    let all_names: Vec<&str> = named.iter().map(|s| short_name(s)).collect();
    let clash: HashSet<&str> = all_names
        .iter()
        .copied()
        .filter(|n| all_names.iter().filter(|m| *m == n).count() > 1)
        .collect();
    let name_of = |s: &IndexedSymbol| -> String {
        if clash.contains(short_name(s)) {
            format!("{}.{}", qualifier(model, s), short_name(s))
        } else {
            short_name(s).to_string()
        }
    };
    let names = |list: &[&IndexedSymbol]| -> String {
        let shown: Vec<String> = list
            .iter()
            .map(|s| name_of(s))
            .take(DATA_LIMITS.hints)
            .collect();
        format!(
            "{}{}",
            shown.join(", "),
            if list.len() > DATA_LIMITS.hints {
                ", …"
            } else {
                ""
            }
        )
    };

    if !cut.is_empty() {
        notes.push(format!(
            "{} left off the map (at most {} boxes): {}",
            plural(cut.len(), "more linked type"),
            DATA_LIMITS.boxes,
            names(&cut)
        ));
    }
    for group in &apart {
        notes.push(format!(
            "{} in a group not linked to the map's types: {} (`xpl draft data <explainer> {}` maps them)",
            plural(group.len(), "more type"),
            names(group),
            sym_id(group[0])
        ));
    }
    // types with no fields, by why they have none
    unboxed_held.sort_by(|a, b| by_place(a, b));
    let mut unboxed_by: IndexMap<&str, Vec<&IndexedSymbol>> = IndexMap::new();
    for s in &unboxed_held {
        unboxed_by
            .entry(no_fields_reason(model, s))
            .or_default()
            .push(s);
    }
    for (why, list) in &unboxed_by {
        let one = list.len() == 1;
        notes.push(format!(
            "{}: no fields, so {} not on the map ({why}); {} as the type of the rows that hold {}",
            list.iter()
                .map(|s| name_of(s))
                .collect::<Vec<_>>()
                .join(", "),
            if one { "it is" } else { "they are" },
            if one {
                "its name shows"
            } else {
                "their names show"
            },
            if one { "it" } else { "them" }
        ));
    }

    // ── Rows: the fields of each box, those that link to another box first when there are too many.
    let drawn: Vec<Link> = links
        .iter()
        .copied()
        .filter(|l| on_map.contains(&l.from.id) && on_map.contains(&l.to.id))
        .collect();
    let mut rows_of: HashMap<String, Vec<&IndexedSymbol>> = HashMap::new();
    for ty in &picked {
        let fields = fields_of(model, ty);
        let linking: HashSet<&str> = drawn
            .iter()
            .filter(|l| ptr::eq(l.from, *ty))
            .filter_map(|l| l.via.map(|v| v.id.as_str()))
            .collect();
        let mut rows: Vec<&IndexedSymbol> = fields
            .iter()
            .copied()
            .filter(|f| linking.contains(f.id.as_str()))
            .chain(
                fields
                    .iter()
                    .copied()
                    .filter(|f| !linking.contains(f.id.as_str())),
            )
            .take(DATA_LIMITS.rows)
            .collect();
        rows.sort_by(|a, b| by_place(a, b));
        let count = rows.len();
        rows_of.insert(ty.id.clone(), rows);
        if fields.len() > count {
            notes.push(format!(
                "{} of {} left off its table (at most {} rows)",
                plural(fields.len() - count, "field"),
                name_of(ty),
                DATA_LIMITS.rows
            ));
        }
    }
    for ty in picked.iter().filter(|t| rows_of[&t.id].is_empty()) {
        notes.push(format!(
            "{}: no fields the index knows, so its box has no rows ({})",
            name_of(ty),
            no_fields_reason(model, ty)
        ));
    }
    if drawn.iter().any(|l| l.heuristic) {
        notes.push(
            "some arrows come from heuristic references: check each in the code before you explain it"
                .to_string(),
        );
    }

    // ── Summaries: what the index knows of each type.
    let tick =
        |list: Vec<&IndexedSymbol>| -> Vec<String> { list.iter().map(|s| name_of(s)).collect() };
    let hint = |ty: &IndexedSymbol| -> String {
        // (its fields are on its table: the hint counts them)
        let fields = fields_of(model, ty).len();
        let kind = kind_word(model, ty);
        let mut parts: Vec<String> = vec![if fields > 0 {
            format!("{kind}, {}", plural(fields, "field"))
        } else {
            kind.to_string()
        }];
        let mut add = |label: &str, list: Vec<String>| {
            if !list.is_empty() {
                parts.push(format!("{label} {}", name_list(&list, DATA_LIMITS.hints)));
            }
        };
        let from: Vec<&Link> = drawn.iter().filter(|l| ptr::eq(l.from, ty)).collect();
        let into: Vec<&Link> = drawn.iter().filter(|l| ptr::eq(l.to, ty)).collect();
        fn pick<'m>(list: &[&Link<'m>], kind: LinkKind, to: bool) -> Vec<&'m IndexedSymbol> {
            list.iter()
                .filter(|l| l.kind == kind)
                .map(|l| if to { l.to } else { l.from })
                .collect()
        }
        add("holds", tick(pick(&from, LinkKind::References, true)));
        add("extends", tick(pick(&from, LinkKind::Extends, true)));
        add("implements", tick(pick(&from, LinkKind::Implements, true)));
        add("held by", tick(pick(&into, LinkKind::References, false)));
        add("extended by", tick(pick(&into, LinkKind::Extends, false)));
        add(
            "implemented by",
            tick(pick(&into, LinkKind::Implements, false)),
        );
        // a field of the type's own type draws no arrow (it would start and end on one table): say it here
        add(
            "holds its own type in",
            fields_of(model, ty)
                .iter()
                .filter(|f| {
                    model
                        .refs_from(&f.id)
                        .iter()
                        .any(|r| r.kind == ReferenceKind::TypeRef && r.to == ty.id)
                })
                .map(|f| short_name(f).to_string())
                .collect(),
        );
        parts.join("; ")
    };
    // What a type is about: what it holds, or for a type with no fields, what it promises.
    let about = |ty: &IndexedSymbol| -> &'static str {
        if has_fields(ty) {
            "what it holds"
        } else if ty.kind == SymbolKind::Interface {
            "what it promises (its methods)"
        } else {
            "what it stands for"
        }
    };
    let mut nodes: Vec<Value> = Vec::new();
    for ty in &picked {
        let id = sym_id(ty);
        if stored.contains(&id) {
            continue;
        }
        let mut node = Map::new();
        node.insert("id".into(), json!(id));
        if clash.contains(short_name(ty)) {
            node.insert("label".into(), json!(name_of(ty)));
        }
        node.insert(
            "summary".into(),
            json!(todo(&format!(
                "one plain sentence: {} and what for ({}).",
                about(ty),
                hint(ty)
            ))),
        );
        nodes.push(Value::Object(node));
    }

    // ── The view.
    let slug = match (entry, scope) {
        (Some(entry), _) => kebab(short_name(entry)),
        (None, Target::Repo) => String::new(),
        (None, _) => kebab(&EXTENSION.replace(base_name(scope_path), "")),
    };
    let base = if slug.is_empty() {
        "data".to_string()
    } else {
        format!("{slug}-data")
    };
    let view_id = ids.get("view", &base);
    let include: Vec<String> = picked
        .iter()
        .flat_map(|ty| std::iter::once(sym_id(ty)).chain(rows_of[&ty.id].iter().map(|r| sym_id(r))))
        .collect();

    // ── The tour: the first type, the next ones (each group's first among them) in map order, the rest of the map,
    // and where to go next.
    // The type's lines down to its last row: its header and its fields, not its methods.
    let head = |ty: &IndexedSymbol| -> Option<AnchorInput> {
        let rows = &rows_of[&ty.id];
        let end = rows
            .last()
            .map_or(ty.range.start_line, |r| r.range.end_line);
        symbol_lines(texts, ty, ty.range.start_line, end, AnchorRole::Definition)
    };
    let first = picked[0];
    // one step a type while they fit with the step on where to go next; else one step takes the rest of the map
    let type_steps = if picked.len() < DATA_LIMITS.steps {
        picked.len()
    } else {
        DATA_LIMITS.steps - 2
    };
    let mut stepped: Vec<&IndexedSymbol> = Vec::new();
    for s in firsts.iter().take(type_steps) {
        if !has(&stepped, s) {
            stepped.push(s);
        }
    }
    for ty in &picked {
        if stepped.len() < type_steps && !has(&stepped, ty) {
            stepped.push(ty);
        }
    }
    let mut steps: Vec<Value> = vec![tour_step(
        model,
        "t1",
        &view_id,
        &[sym_id(first)],
        &note(
            &todo("what data this code keeps, as a plain statement"),
            &[todo(&format!(
                "{} and what for, and how the other types hang on it (the big picture, in two sentences).",
                about(first).replacen("what it", &format!("what {}", name_of(first)), 1)
            ))],
        ),
        &[head(first)],
    )];
    for (at, ty) in picked.iter().enumerate() {
        if ptr::eq(*ty, first) || !has(&stepped, ty) {
            continue;
        }
        // how it joined: a field of a type before it holds it, or it holds one of them, or extends one
        let before: HashSet<&str> = picked[..at].iter().map(|s| s.id.as_str()).collect();
        let link = drawn.iter().find(|l| {
            (ptr::eq(l.to, *ty) && before.contains(l.from.id.as_str()))
                || (ptr::eq(l.from, *ty) && before.contains(l.to.id.as_str()))
        });
        let name = name_of(ty);
        let how = match link {
            None => {
                if has(&firsts, ty) {
                    " (a separate group: no field or hierarchy links it to the types before it)"
                        .to_string()
                } else {
                    String::new()
                }
            }
            Some(link) if ptr::eq(link.to, *ty) => match link.via {
                Some(via) => format!(
                    " ({} holds it in `{}`)",
                    name_of(link.from),
                    short_name(via)
                ),
                None => format!(" ({} {} it)", name_of(link.from), link.kind.as_str()),
            },
            Some(link) => match link.via {
                Some(via) => format!(" (it holds {} in `{}`)", name_of(link.to), short_name(via)),
                None => format!(" (it {} {})", link.kind.as_str(), name_of(link.to)),
            },
        };
        let via = link.and_then(|l| l.via);
        let id = format!("t{}", steps.len() + 1);
        steps.push(tour_step(
            model,
            &id,
            &view_id,
            &[sym_id(ty)],
            &note(
                &todo(&format!(
                    "{}, as a plain statement",
                    about(ty).replacen("what it", &format!("what {name}"), 1)
                )),
                &[todo(&format!(
                    "what it is for and how it links to the types before it{how}."
                ))],
            ),
            &[
                head(ty),
                via.and_then(|via| {
                    symbol_lines(
                        texts,
                        via,
                        via.range.start_line,
                        via.range.end_line,
                        AnchorRole::Usage,
                    )
                }),
            ],
        ));
    }
    let rest: Vec<&IndexedSymbol> = picked
        .iter()
        .copied()
        .filter(|t| !has(&stepped, t))
        .collect();
    if !rest.is_empty() {
        let id = format!("t{}", steps.len() + 1);
        let focus: Vec<String> = rest.iter().map(|s| sym_id(s)).collect();
        let code: Vec<Option<AnchorInput>> = rest.iter().take(2).map(|t| head(t)).collect();
        steps.push(tour_step(
            model,
            &id,
            &view_id,
            &focus,
            &note(
                &todo("what the rest of the map adds, as a plain statement"),
                &[format!(
                    "{} On the map: {}.",
                    todo("what these types hold, in one or two sentences."),
                    rest.iter()
                        .map(|s| name_of(s))
                        .collect::<Vec<_>>()
                        .join(", ")
                )],
            ),
            &code,
        ));
    }
    let left_off: Vec<&IndexedSymbol> = cut.iter().chain(apart.iter().flatten()).copied().collect();
    let id = format!("t{}", steps.len() + 1);
    let next_text = if left_off.is_empty() {
        todo("where the code changes this data, and what to read for it, one short sentence each (`xpl refs <field> --in --kind write` lists the writers).")
    } else {
        let listed = names(&left_off);
        let listed = if listed.ends_with('…') {
            listed
        } else {
            format!("{listed}.")
        };
        format!(
            "{} Left off: {listed}",
            todo("the types left off the map and what each would answer, one short sentence each.")
        )
    };
    steps.push(tour_step::<&str>(
        model,
        &id,
        &view_id,
        &[],
        &note("Where to go next", &[next_text]),
        &[],
    ));

    let tour_id = ids.get("tour", &base);
    let patch = json!({
        "nodes": nodes,
        "views": [{
            "id": view_id,
            "type": "graph",
            "title": todo(&format!(
                "what data the map shows, in plain words (for example: the {} and what it holds)",
                name_of(first)
            )),
            "scope": { "root": scope.id(), "depth": 1 },
            "include": include,
            "edgeKinds": ["references", "extends", "implements"],
            "boxText": "members",
            "stubs": { "mode": "none" },
        }],
        "tours": [{
            "id": tour_id,
            "title": todo("what the tour covers, in about 8 plain words"),
            "summary": format!(
                "{} {}",
                todo("what data this code keeps and who uses it, in plain words."),
                todo("which type holds which, in one sentence.")
            ),
            "steps": steps,
        }],
    });
    Ok(Draft {
        kind: DraftKind::Data,
        patch,
        notes,
        entry: None,
    })
}
