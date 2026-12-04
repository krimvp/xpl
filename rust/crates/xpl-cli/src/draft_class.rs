//! Port of `packages/cli/src/draft-class.ts`.
//!
//! `xpl draft class`: the type hierarchy around one class or interface, from the index's `extends` and
//! `implements` references. One map (`view:<name>-types`, `edgeKinds: extends, implements`, no stubs): the types
//! the entry extends or implements, all the way up, then the entry, then the types that extend or implement it,
//! two levels down. Each box gets a summary TODO that carries what the index knows (its kind, what it extends and
//! implements, what extends it, its methods). A tour: the entry, then each type it extends or implements directly,
//! then each that extends or implements it directly. Heuristic references are hints: the arrows say so on the map.
//!
//! Rust only: the patch is a `serde_json::Value` with TypeScript's key order (PORTING.md Decision 29).

use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Value};
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_trim};
use xpl_core::{
    is_test_file, symbol_kind_word, Error, IndexModel, IndexedSymbol, ReferenceKind, Resolution,
    SymbolKind, RESERVED_PREFIXES,
};

use crate::draft::{
    name_list, note, signature, stored_node_ids, todo, tour_step, Draft, DraftInput, DraftKind,
    FreeIds, DRAFT_LIMITS,
};
use crate::format::plural;

/// `CLASS_LIMITS`.
pub struct ClassLimits {
    /// Types above the entry (what it extends or implements, and theirs).
    pub up: usize,
    /// Levels below the entry.
    pub down_depth: usize,
    /// Boxes on the map in all.
    pub boxes: usize,
    /// Tour steps.
    pub steps: usize,
    /// Names in a hint.
    pub hints: usize,
}

pub const CLASS_LIMITS: ClassLimits = ClassLimits {
    up: 6,
    down_depth: 2,
    boxes: 8,
    steps: 8,
    hints: 4,
};

/// Kinds that can be the entry of the draft.
pub const CLASS_ENTRY_KINDS: [SymbolKind; 2] = [SymbolKind::Class, SymbolKind::Interface];
/// Kinds that take part in a type hierarchy.
const TYPE_KINDS: [SymbolKind; 4] = [
    SymbolKind::Class,
    SymbolKind::Interface,
    SymbolKind::Enum,
    SymbolKind::Type,
];

/// `LINKS.has(kind)`.
fn is_link(kind: ReferenceKind) -> bool {
    matches!(kind, ReferenceKind::Extends | ReferenceKind::Implements)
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
}

/// A type linked to another, with how.
#[derive(Clone, Copy)]
struct Link<'m> {
    sym: &'m IndexedSymbol,
    kind: ReferenceKind,
}

/// The types `sym` extends or implements (`up`), or that extend or implement it (`down`), with how. Types in test
/// files are left out unless `tests` (the entry is in one), and reported to `skipped`.
fn links<'m>(
    model: &'m IndexModel,
    sym: &IndexedSymbol,
    direction: Direction,
    tests: bool,
    skipped: &mut IndexSet<String>,
) -> Vec<Link<'m>> {
    let refs = match direction {
        Direction::Up => model.refs_from(&sym.id),
        Direction::Down => model.refs_to(&sym.id),
    };
    let mut out: IndexMap<&str, Link<'m>> = IndexMap::new();
    for r in refs.iter() {
        if !is_link(r.kind) {
            continue;
        }
        let other = model.symbol(if direction == Direction::Up {
            &r.to
        } else {
            &r.from
        });
        let Some(other) = other else { continue };
        if other.id == sym.id || !TYPE_KINDS.contains(&other.kind) || out.contains_key(&*other.id) {
            continue;
        }
        if !tests && is_test_file(&other.file) {
            skipped.insert(other.path.clone());
            continue;
        }
        out.insert(
            &other.id,
            Link {
                sym: other,
                kind: r.kind,
            },
        );
    }
    let mut list: Vec<Link<'m>> = out.into_values().collect();
    list.sort_by(|a, b| by_place(a.sym, b.sym));
    list
}

/// `FancyCircle` -> `fancy-circle`, `QUEUED` -> `queued`; empty when no letter or digit is left.
pub fn kebab(name: &str) -> String {
    static CAMEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").expect("a valid pattern"));
    static OTHER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^a-z0-9]+").expect("a valid pattern"));
    let split = CAMEL.replace_all(name, "$1-$2").to_lowercase();
    let dashed = OTHER.replace_all(&split, "-");
    dashed.trim_matches('-').to_string()
}

/// `RESERVED_PREFIXES.includes(slug)`.
pub(crate) fn is_reserved(slug: &str) -> bool {
    RESERVED_PREFIXES.contains(&slug)
}

pub fn draft_class(input: &DraftInput, entry: &IndexedSymbol) -> Result<Draft, Error> {
    static ABSTRACT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?-u:\b)abstract(?-u:\b)").expect("a valid pattern"));
    static OVERLOAD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"~[0-9]+$").expect("a valid pattern"));
    let model = input.model;
    let texts = input.texts;
    let mut ids = FreeIds::new(input.explainer)?;
    let stored = stored_node_ids(input.explainer);
    let mut notes: Vec<String> = Vec::new();
    // test helpers (a fake that embeds the real type) are not part of the design: left off unless the entry is one
    let tests = is_test_file(&entry.file);
    let skipped = std::cell::RefCell::new(IndexSet::<String>::new());
    let links_of = |sym: &IndexedSymbol, direction: Direction| {
        links(model, sym, direction, tests, &mut skipped.borrow_mut())
    };
    // Go has no inheritance: what the index calls `extends` there is an embedded type
    let go = |sym: &IndexedSymbol| {
        model
            .file(&sym.file)
            .is_some_and(|f| f.language.as_str() == "go")
    };

    // ── Up: what the entry extends or implements, breadth first, nearest first.
    let mut up: Vec<&IndexedSymbol> = Vec::new();
    let mut seen: IndexSet<String> = IndexSet::from([entry.id.clone()]);
    let mut level: Vec<&IndexedSymbol> = vec![entry];
    while !level.is_empty() && up.len() < CLASS_LIMITS.up {
        let mut next: Vec<&IndexedSymbol> = Vec::new();
        for sym in &level {
            for Link { sym: base, .. } in links_of(sym, Direction::Up) {
                if seen.contains(&base.id) || up.len() >= CLASS_LIMITS.up {
                    continue;
                }
                seen.insert(base.id.clone());
                up.push(base);
                next.push(base);
            }
        }
        level = next;
    }
    // ── Down: what extends or implements it, two levels, while the map has room.
    let mut down: Vec<&IndexedSymbol> = Vec::new();
    let mut left = 0usize;
    level = vec![entry];
    let mut depth = 0;
    while depth < CLASS_LIMITS.down_depth && !level.is_empty() {
        let mut next: Vec<&IndexedSymbol> = Vec::new();
        for sym in &level {
            for Link { sym: sub, .. } in links_of(sym, Direction::Down) {
                if seen.contains(&sub.id) {
                    continue;
                }
                seen.insert(sub.id.clone());
                if 1 + up.len() + down.len() >= CLASS_LIMITS.boxes {
                    left += 1;
                    continue;
                }
                down.push(sub);
                next.push(sub);
            }
        }
        level = next;
        depth += 1;
    }
    if up.is_empty() && down.is_empty() {
        return Err(Error::new(format!(
            "{} extends and implements nothing the index knows, and nothing extends or implements it: there is no hierarchy to draw",
            sym_id(entry)
        )));
    }
    if !skipped.borrow().is_empty() {
        let mut names: Vec<String> = skipped.borrow().iter().cloned().collect();
        names.sort_by(|a, b| cmp(a, b));
        notes.push(format!(
            "left off the map: {} (a type in a test file)",
            name_list(&names, DRAFT_LIMITS.names)
        ));
    }
    if left > 0 {
        notes.push(format!(
            "{} below are left off the map (at most {} boxes)",
            plural(left, "more type"),
            CLASS_LIMITS.boxes
        ));
    }

    let boxes: Vec<&IndexedSymbol> = up
        .iter()
        .rev()
        .copied()
        .chain(std::iter::once(entry))
        .chain(down.iter().copied())
        .collect();
    let on_map: IndexSet<&str> = boxes.iter().map(|s| s.id.as_str()).collect();
    let hint = |sym: &IndexedSymbol| -> String {
        let first_line = texts
            .lines(&sym.file)
            .and_then(|t| {
                usize::try_from(sym.range.start_line - 1)
                    .ok()
                    .and_then(|i| t.line(i).map(str::to_string))
            })
            .unwrap_or_default();
        let first = js_trim(&first_line);
        let mut parts: Vec<String> = vec![if ABSTRACT.is_match(first)
            && sym.kind == SymbolKind::Class
        {
            "abstract class".to_string()
        } else {
            symbol_kind_word(
                model.file(&sym.file).map(|f| f.language.as_str()),
                sym.kind.as_str(),
                None,
            )
            .unwrap_or(sym.kind.as_str())
            .to_string()
        }];
        let ups = links_of(sym, Direction::Up);
        let downs = links_of(sym, Direction::Down);
        let named = |list: &[Link], kind: ReferenceKind| -> Vec<String> {
            list.iter()
                .filter(|l| l.kind == kind)
                .map(|l| short_name(l.sym).to_string())
                .collect()
        };
        let mut add = |label: &str, names: Vec<String>| {
            if !names.is_empty() {
                parts.push(format!("{label} {}", name_list(&names, CLASS_LIMITS.hints)));
            }
        };
        add(
            if go(sym) { "embeds" } else { "extends" },
            named(&ups, ReferenceKind::Extends),
        );
        add("implements", named(&ups, ReferenceKind::Implements));
        add(
            if go(sym) {
                "embedded by"
            } else {
                "extended by"
            },
            named(&downs, ReferenceKind::Extends),
        );
        add("implemented by", named(&downs, ReferenceKind::Implements));
        // methods by name: overloads once (`name~2` is the index's second `name`), constructors left out
        let methods: IndexSet<String> = model
            .child_symbols(&sym.id)
            .iter()
            .filter(|c| c.kind == SymbolKind::Method || c.kind == SymbolKind::Function)
            .map(|c| OVERLOAD.replace(short_name(c), "").into_owned())
            .filter(|name| name != short_name(sym) && name != "constructor" && name != "__init__")
            .collect();
        add("methods:", methods.into_iter().collect());
        parts.join("; ")
    };

    let mut nodes: Vec<Value> = Vec::new();
    for sym in &boxes {
        let id = sym_id(sym);
        if stored.contains(&id) {
            continue;
        }
        nodes.push(json!({
            "id": id,
            "summary": todo(&format!("one plain sentence: what this type is for ({}).", hint(sym))),
        }));
    }

    let kebabbed = kebab(short_name(entry));
    let slug = if kebabbed.is_empty() {
        "type".to_string()
    } else {
        kebabbed
    };
    let base = if is_reserved(&slug) {
        format!("{slug}-class")
    } else {
        slug
    };
    let view_id = ids.get("view", &format!("{base}-types"));

    let mut steps: Vec<Value> = vec![tour_step(
        model,
        "t1",
        &view_id,
        &[sym_id(entry)],
        &note(
            &todo(&format!(
                "what {} is for, as a plain statement",
                short_name(entry)
            )),
            &[todo(
                "its job in one or two sentences, and what the types around it add or share.",
            )],
        ),
        &[signature(texts, entry)],
    )];
    let direct: Vec<(Link, Direction)> = links_of(entry, Direction::Up)
        .into_iter()
        .map(|l| (l, Direction::Up))
        .chain(
            links_of(entry, Direction::Down)
                .into_iter()
                .map(|l| (l, Direction::Down)),
        )
        .filter(|(l, _)| on_map.contains(l.sym.id.as_str()))
        .collect();
    // the last step is "Where to go next"
    for (link, way) in direct.iter().take(CLASS_LIMITS.steps - 2) {
        let name = short_name(link.sym);
        let entry_name = short_name(entry);
        let text = if *way == Direction::Up {
            let how = if link.kind == ReferenceKind::Extends && go(entry) {
                "embeds"
            } else {
                link.kind.as_str()
            };
            note(
                &todo(&format!(
                    "what {entry_name} gets from {name}, as a plain statement"
                )),
                &[todo(&format!(
                    "what {name} promises or provides ({entry_name} {how} it)."
                ))],
            )
        } else {
            let how = if link.kind == ReferenceKind::Extends {
                if go(link.sym) {
                    "embeds"
                } else {
                    "extends"
                }
            } else {
                "implements"
            };
            note(
                &todo(&format!(
                    "what {name} changes or adds, as a plain statement"
                )),
                &[todo(&format!(
                    "how it differs from {entry_name} (it {how} it)."
                ))],
            )
        };
        let id = format!("t{}", steps.len() + 1);
        steps.push(tour_step(
            model,
            &id,
            &view_id,
            &[sym_id(link.sym)],
            &text,
            &[signature(texts, link.sym)],
        ));
    }
    // the boxes no step visits are named on the first step, so the tour covers the whole map
    let visited: IndexSet<String> = steps
        .iter()
        .flat_map(|step| {
            step.get("focus")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    let others: Vec<&str> = boxes
        .iter()
        .filter(|sym| !visited.contains(&sym_id(sym)))
        .map(|sym| sym.path.as_str())
        .collect();
    if !others.is_empty() {
        if let Some(Value::Object(first)) = steps.first_mut() {
            let text = first
                .get("note")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            first.insert(
                "note".into(),
                json!(format!("{text} Also on the map: {}.", others.join(", "))),
            );
        }
    }
    if direct.len() > steps.len() - 1 {
        notes.push(format!(
            "{} direct types have no tour step (at most {} steps)",
            direct.len() - (steps.len() - 1),
            CLASS_LIMITS.steps
        ));
    }
    let id = format!("t{}", steps.len() + 1);
    steps.push(tour_step::<&str>(
        model,
        &id,
        &view_id,
        &[],
        &note(
            "Where to go next",
            &[todo(
                "which type to use when, and what to read next, one short sentence each.",
            )],
        ),
        &[],
    ));
    if boxes.iter().any(|sym| {
        model
            .refs_from(&sym.id)
            .iter()
            .chain(model.refs_to(&sym.id).iter())
            .any(|r| is_link(r.kind) && r.resolution == Resolution::Heuristic)
    }) {
        notes.push(
            "some arrows come from heuristic references: check each in the code before you explain it"
                .to_string(),
        );
    }

    let entry_name = short_name(entry);
    let tour_id = ids.get("tour", &format!("{base}-types"));
    let patch = json!({
        "nodes": nodes,
        "views": [{
            "id": view_id,
            "type": "graph",
            "title": todo(&format!(
                "what the map shows, in plain words (for example: {entry_name} and the types around it)"
            )),
            "scope": { "root": sym_id(entry), "depth": 1 },
            "include": boxes.iter().map(|s| sym_id(s)).collect::<Vec<String>>(),
            "edgeKinds": ["extends", "implements"],
            "stubs": { "mode": "none" },
        }],
        "tours": [{
            "id": tour_id,
            "title": todo("what the tour covers, in about 8 plain words"),
            "summary": format!(
                "{} {}",
                todo(&format!("what {entry_name} is for and who uses it, in plain words.")),
                todo("what the types around it share and how they differ, in one sentence.")
            ),
            "steps": steps,
        }],
    });
    Ok(Draft {
        kind: DraftKind::Class,
        patch,
        notes,
        entry: None,
    })
}
