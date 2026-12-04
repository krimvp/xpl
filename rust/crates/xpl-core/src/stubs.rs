//! Port of `packages/core/src/stubs.ts`.
//!
//! The stub policy (ARCHITECTURE.md section 4.4): how a graph view draws the places where it stops.
//!
//! A reference (or stored edge) with exactly one end in the view is a *stub*; the box it leads to is a
//! *ghost*. Left alone, every outside element gets its own ghost, and a view of a dozen boxes can end up
//! with sixty of them. `plan_stubs` bounds that:
//!
//!   - outside symbols that live in a file the view shows only in part are folded into one "rest of
//!     <file>" ghost per file (`ghost:rest:file:<path>`);
//!   - the ghosts are ranked by the references that lead to them, and only the first `max` (default 8) stay;
//!     the others are folded into one overflow ghost per direction (`ghost:more:in`, `ghost:more:out`).
//!
//! A folded ghost stands for several elements (`Ghost.targets`, each with its reference count): expanding
//! it means adding one of them to `include`. `GraphView.stubs` picks the mode (`top`, `all`, `none`).
//! `derive_graph` (graph.rs) collects the candidates and calls `plan_stubs`; everything else here is data
//! shapes and the helpers for the ids of folded ghosts.
//!
//! `StubMode` is `schema::StubMode`: TypeScript declares the same union in both files.

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{file_id, ghost_id, parse_id, stub_id, ParsedId, StubDirection};
use crate::model::ExplainerModel;
use crate::schema::{EdgeKind, ElementId, NodeKind, StubMode, SymbolKind};
use crate::string_enum;
use crate::util::cmp;

// ─── Output types ───────────────────────────────────────────────────────────────────────────────

/// One element a ghost box stands for: it joins the view when it is added to `include`.
///
/// Field order: as `targetsOf` writes it (`symbolKind` last).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostTarget {
    pub target: ElementId,
    pub label: String,
    pub kind: NodeKind,
    /// References (and stored edges) that cross the edge of the view there.
    pub count: i64,
    pub kinds: Vec<EdgeKind>,
    /// For symbols: the indexed symbol's kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_kind: Option<SymbolKind>,
}

string_enum! {
    /// `Ghost.kind`.
    pub enum GhostKind {
        Target = "target",
        Rest = "rest",
        More = "more",
    }
}

string_enum! {
    /// `Ghost.direction`.
    pub enum GhostDirection {
        In = "in",
        Out = "out",
        Both = "both",
    }
}

/// A ghost box: where a view stops. A *target* ghost is one element outside the view (clicking it adds
/// that element); a *rest* ghost stands for the outside symbols of a file the view shows in part, a *more*
/// ghost for everything that did not make the cut of `stubs.max`.
///
/// Field order: as `planStubs` writes it (`target` last).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ghost {
    /// Render id: `ghost:<key>`.
    pub id: ElementId,
    /// What the stubs to this ghost carry as `Stub.ghost`: the element the ghost stands for (a target ghost),
    /// `rest:file:<path>`, or `more:in` / `more:out`.
    pub key: String,
    pub kind: GhostKind,
    pub label: String,
    /// Every kind that leaves or enters the view there.
    pub kinds: Vec<EdgeKind>,
    /// Number of references (and stored edges) that lead here.
    pub count: i64,
    /// `in` when every stub enters the view there, `out` when every stub leaves it, else `both`.
    pub direction: GhostDirection,
    /// What it stands for, most referenced first. A target ghost has exactly one.
    pub targets: Vec<GhostTarget>,
    /// Target ghosts: the element that joins the view when the ghost is expanded (`key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<ElementId>,
}

/// A dashed edge to a ghost box: where a view stops.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stub {
    /// `stub:<in|out>:<inside>->ghost:<ghost>`.
    pub id: ElementId,
    pub direction: StubDirection,
    /// The rendered node the stub attaches to.
    pub inside: ElementId,
    /// The ghost the stub leads to (`Ghost.key`): for a target ghost the element it stands for, which
    /// `expand_stub` adds to `include`; for a folded ghost `rest:file:<path>`, `more:in` or `more:out` (not an
    /// element: pick one of `targets` instead).
    pub ghost: String,
    pub ghost_label: String,
    /// The elements this stub leads to, most referenced first (one entry for a target ghost).
    pub targets: Vec<GhostTarget>,
    pub kinds: Vec<EdgeKind>,
    pub count: i64,
}

// ─── Policy ─────────────────────────────────────────────────────────────────────────────────────

pub const STUB_MODES: [StubMode; 3] = [StubMode::Top, StubMode::All, StubMode::None];
/// The mode of a view without `stubs`.
pub const DEFAULT_STUB_MODE: StubMode = StubMode::Top;
/// The ghosts kept by `mode: "top"` when `max` is not given.
pub const DEFAULT_STUB_MAX: i64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedStubPolicy {
    pub mode: StubMode,
    pub max: i64,
}

/// `GraphView.stubs` with the defaults filled in; anything that is not a mode or a count is ignored.
/// `None` is a view without `stubs`.
pub fn resolve_stub_policy(value: Option<&Value>) -> ResolvedStubPolicy {
    let given = value.filter(|value| value.is_object());
    let mode = given
        .and_then(|given| given.get("mode"))
        .and_then(Value::as_str)
        .and_then(StubMode::parse)
        .unwrap_or(DEFAULT_STUB_MODE);
    let max = given
        .and_then(|given| given.get("max"))
        .and_then(Value::as_f64)
        .filter(|max| *max >= 0.0)
        // `Math.floor`; a count too large for an integer stays larger than any number of ghosts
        .map_or(DEFAULT_STUB_MAX, |max| max.floor() as i64);
    ResolvedStubPolicy { mode, max }
}

// ─── Ids of folded ghosts ───────────────────────────────────────────────────────────────────────

pub const MORE_IN: &str = "more:in";
pub const MORE_OUT: &str = "more:out";

const REST_PREFIX: &str = "rest:file:";

/// `rest:file:<path>`: the key of the ghost for what a partly shown file holds outside the view.
pub fn rest_ghost_key(path: &str) -> String {
    format!("{REST_PREFIX}{path}")
}

/// `more:in` / `more:out`: the key of the overflow ghost of a direction.
pub fn more_ghost_key(direction: StubDirection) -> &'static str {
    match direction {
        StubDirection::In => MORE_IN,
        StubDirection::Out => MORE_OUT,
    }
}

/// What a ghost key stands for. The parts borrow from the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhostKeyInfo<'a> {
    Target { target: &'a str },
    Rest { path: &'a str, file: ElementId },
    More { direction: StubDirection },
}

impl GhostKeyInfo<'_> {
    /// `info.kind`.
    pub fn kind(&self) -> GhostKind {
        match self {
            GhostKeyInfo::Target { .. } => GhostKind::Target,
            GhostKeyInfo::Rest { .. } => GhostKind::Rest,
            GhostKeyInfo::More { .. } => GhostKind::More,
        }
    }
}

/// What a ghost key (`Stub.ghost`, or the part of a `ghost:<key>` id after the prefix) stands for. Node ids
/// start with `repo`, `dir:`, `file:`, `sym:` or `grp:`, so `rest:` and `more:` cannot be mistaken for them.
pub fn parse_ghost_key(key: &str) -> GhostKeyInfo<'_> {
    if key == MORE_IN {
        return GhostKeyInfo::More {
            direction: StubDirection::In,
        };
    }
    if key == MORE_OUT {
        return GhostKeyInfo::More {
            direction: StubDirection::Out,
        };
    }
    match key.strip_prefix(REST_PREFIX) {
        Some(path) if !path.is_empty() => GhostKeyInfo::Rest {
            path,
            file: file_id(path),
        },
        _ => GhostKeyInfo::Target { target: key },
    }
}

/// True for the keys of folded ghosts: they are not elements, so they cannot be added to a view.
pub fn is_folded_ghost_key(key: &str) -> bool {
    parse_ghost_key(key).kind() != GhostKind::Target
}

// ─── The plan ───────────────────────────────────────────────────────────────────────────────────

/// Stubs of one `(direction, inside, target)` before any folding: `target` is what a plain ghost would be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StubCandidate {
    pub direction: StubDirection,
    pub inside: ElementId,
    /// The highest structural ancestor of the outside end that holds no node of the view (or a group).
    pub target: ElementId,
    pub kinds: IndexSet<EdgeKind>,
    pub count: i64,
}

pub struct StubPlanOptions<'m, 'a> {
    pub model: &'m ExplainerModel<'a>,
    pub policy: ResolvedStubPolicy,
    /// True for an element that holds a node of the view (or is a member of an included group).
    pub covered: &'m dyn Fn(&str) -> bool,
    /// `view.hidden`: node, ghost and stub ids.
    pub hidden: &'m IndexSet<String>,
}

/// What `plan_stubs` returns: TypeScript's `{ stubs, ghosts }`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StubPlan {
    pub stubs: Vec<Stub>,
    pub ghosts: Vec<Ghost>,
}

struct Item<'c> {
    candidate: &'c StubCandidate,
    /// The ghost after folding symbols into their file.
    key: String,
    /// The ghost it is drawn with: `key`, or an overflow ghost.
    r#final: String,
}

fn fold_key(target: &str, opts: &StubPlanOptions<'_, '_>) -> String {
    match parse_id(target) {
        ParsedId::Symbol {
            file, symbol_id, ..
        } => {
            let file = opts
                .model
                .index
                .symbol(symbol_id)
                .map_or(file, |sym| sym.file.as_str());
            if (opts.covered)(&file_id(file)) {
                rest_ghost_key(file)
            } else {
                target.to_string()
            }
        }
        ParsedId::File { path } if (opts.covered)(target) => rest_ghost_key(path),
        _ => target.to_string(),
    }
}

/// Removed by `hidden` before the ranking: a hidden box, ghost or stub frees its place for the next one.
fn hidden_early(item: &Item<'_>, opts: &StubPlanOptions<'_, '_>) -> bool {
    let hidden = opts.hidden;
    if hidden.is_empty() {
        return false;
    }
    let StubCandidate {
        direction,
        inside,
        target,
        ..
    } = item.candidate;
    hidden.contains(inside)
        || hidden.contains(target)
        || hidden.contains(&ghost_id(target))
        || hidden.contains(&ghost_id(&item.key))
        || hidden.contains(&stub_id(*direction, inside, target))
        || hidden.contains(&stub_id(*direction, inside, &item.key))
        || matches!(parse_ghost_key(&item.key), GhostKeyInfo::Rest { file, .. } if hidden.contains(&file))
}

fn sorted_kinds(kinds: IndexSet<EdgeKind>) -> Vec<EdgeKind> {
    let mut out: Vec<EdgeKind> = kinds.into_iter().collect();
    out.sort_by(|a, b| cmp(a.as_str(), b.as_str()));
    out
}

fn targets_of(items: &[&Item<'_>], model: &ExplainerModel<'_>) -> Vec<GhostTarget> {
    let mut by_target: IndexMap<&str, (i64, IndexSet<EdgeKind>)> = IndexMap::new();
    for item in items {
        let entry = by_target.entry(&item.candidate.target).or_default();
        entry.0 += item.candidate.count;
        entry.1.extend(item.candidate.kinds.iter().copied());
    }
    let mut out: Vec<GhostTarget> = Vec::new();
    for (target, (count, kinds)) in by_target {
        let node = model.node(target);
        out.push(GhostTarget {
            target: target.to_string(),
            label: model.label(target),
            kind: node.as_ref().map_or(NodeKind::Symbol, |node| node.kind),
            count,
            kinds: sorted_kinds(kinds),
            symbol_kind: node.and_then(|node| node.symbol_kind),
        });
    }
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| cmp(&a.label, &b.label))
            .then_with(|| cmp(&a.target, &b.target))
    });
    out
}

fn sum(items: &[&Item<'_>]) -> i64 {
    items.iter().map(|item| item.candidate.count).sum()
}

fn kinds_of(items: &[&Item<'_>]) -> Vec<EdgeKind> {
    let mut kinds: IndexSet<EdgeKind> = IndexSet::new();
    for item in items {
        kinds.extend(item.candidate.kinds.iter().copied());
    }
    sorted_kinds(kinds)
}

/// Decides which ghosts a view draws and which stubs lead to them (see the header). `mode: "none"` draws
/// none; `"all"` one plain ghost per candidate target; `"top"` folds the symbols of partly shown files
/// (and a partly shown file itself) into `rest:file:<path>`, keeps the `max` ghosts with the most
/// references (ties by key) and folds the others into `more:in` / `more:out`, by the direction of their
/// stubs. Hidden ids (`view.hidden`) are honoured on the way: before the ranking for boxes, ghosts and
/// stubs as they are without folding, afterwards for the overflow ghosts. Both lists are sorted by id.
pub fn plan_stubs(candidates: &[StubCandidate], opts: &StubPlanOptions<'_, '_>) -> StubPlan {
    let StubPlanOptions {
        model,
        policy,
        hidden,
        ..
    } = opts;
    if policy.mode == StubMode::None {
        return StubPlan::default();
    }

    let mut items: Vec<Item<'_>> = Vec::new();
    for candidate in candidates {
        let key = if policy.mode == StubMode::Top {
            fold_key(&candidate.target, opts)
        } else {
            candidate.target.clone()
        };
        let item = Item {
            candidate,
            r#final: key.clone(),
            key,
        };
        if !hidden_early(&item, opts) {
            items.push(item);
        }
    }

    if policy.mode == StubMode::Top {
        let mut totals: IndexMap<&str, i64> = IndexMap::new();
        for item in &items {
            *totals.entry(&item.key).or_default() += item.candidate.count;
        }
        if totals.len() as i64 > policy.max {
            let mut ranked: Vec<(&str, i64)> = totals.into_iter().collect();
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| cmp(a.0, b.0)));
            // `.slice(0, policy.max)`: a negative count (no policy that `resolve_stub_policy` gives) counts from the end
            let count = ranked.len() as i64;
            let end = if policy.max < 0 {
                (count + policy.max).max(0)
            } else {
                policy.max.min(count)
            };
            let kept: IndexSet<String> = ranked
                .into_iter()
                .take(end as usize)
                .map(|(key, _)| key.to_string())
                .collect();
            for item in &mut items {
                if !kept.contains(&item.key) {
                    item.r#final = more_ghost_key(item.candidate.direction).to_string();
                }
            }
            items.retain(|item| {
                item.r#final == item.key
                    || !(hidden.contains(&ghost_id(&item.r#final))
                        || hidden.contains(&stub_id(
                            item.candidate.direction,
                            &item.candidate.inside,
                            &item.r#final,
                        )))
            });
        }
    }

    // Ghosts, by the key they are drawn with.
    let mut by_ghost: IndexMap<&str, Vec<&Item<'_>>> = IndexMap::new();
    for item in &items {
        by_ghost.entry(&item.r#final).or_default().push(item);
    }
    let mut ghosts: Vec<Ghost> = Vec::new();
    for (key, list) in &by_ghost {
        let targets = targets_of(list, model);
        let enters = list
            .iter()
            .any(|item| item.candidate.direction == StubDirection::In);
        let leaves = list
            .iter()
            .any(|item| item.candidate.direction == StubDirection::Out);
        let info = parse_ghost_key(key);
        ghosts.push(Ghost {
            id: ghost_id(key),
            key: key.to_string(),
            kind: info.kind(),
            label: match &info {
                GhostKeyInfo::Target { target } => model.label(target),
                GhostKeyInfo::Rest { file, .. } => format!("rest of {}", model.label(file)),
                GhostKeyInfo::More { .. } => format!("+{} more", targets.len()),
            },
            kinds: kinds_of(list),
            count: sum(list),
            direction: match (enters, leaves) {
                (true, true) => GhostDirection::Both,
                (true, false) => GhostDirection::In,
                _ => GhostDirection::Out,
            },
            targets,
            target: match info {
                GhostKeyInfo::Target { target } => Some(target.to_string()),
                _ => None,
            },
        });
    }
    disambiguate_rest_labels(&mut ghosts);
    ghosts.sort_by(|a, b| cmp(&a.id, &b.id));

    // Stubs: one per (direction, inside, ghost).
    let mut by_stub: IndexMap<String, Vec<&Item<'_>>> = IndexMap::new();
    for item in &items {
        let id = stub_id(
            item.candidate.direction,
            &item.candidate.inside,
            &item.r#final,
        );
        by_stub.entry(id).or_default().push(item);
    }
    let mut stubs: Vec<Stub> = Vec::new();
    for (id, list) in by_stub {
        let first = list[0];
        let ghost_label = ghosts
            .iter()
            .find(|ghost| ghost.key == first.r#final)
            .map_or_else(|| first.r#final.clone(), |ghost| ghost.label.clone());
        stubs.push(Stub {
            id,
            direction: first.candidate.direction,
            inside: first.candidate.inside.clone(),
            ghost: first.r#final.clone(),
            ghost_label,
            targets: targets_of(&list, model),
            kinds: kinds_of(&list),
            count: sum(&list),
        });
    }
    stubs.sort_by(|a, b| cmp(&a.id, &b.id));
    StubPlan { stubs, ghosts }
}

/// Two files with the same name (`__init__.py`) would both read "rest of __init__.py": such labels take as
/// many trailing path segments as it needs to tell them apart.
fn disambiguate_rest_labels(ghosts: &mut [Ghost]) {
    let mut seen: IndexMap<String, Vec<usize>> = IndexMap::new();
    for (at, ghost) in ghosts.iter().enumerate() {
        if ghost.kind == GhostKind::Rest {
            seen.entry(ghost.label.clone()).or_default().push(at);
        }
    }
    for group in seen.values() {
        if group.len() < 2 {
            continue;
        }
        let segments: Vec<Vec<String>> = group
            .iter()
            .map(|at| match parse_ghost_key(&ghosts[*at].key) {
                GhostKeyInfo::Rest { path, .. } => path.split('/').map(str::to_string).collect(),
                _ => Vec::new(),
            })
            .collect();
        let longest = segments.iter().map(Vec::len).max().unwrap_or(0);
        let mut depth = 2;
        loop {
            let labels: Vec<String> = segments
                .iter()
                .map(|parts| parts[parts.len().saturating_sub(depth)..].join("/"))
                .collect();
            let distinct: IndexSet<&String> = labels.iter().collect();
            if distinct.len() == labels.len() || depth >= longest {
                for (at, label) in group.iter().zip(&labels) {
                    ghosts[*at].label = format!("rest of {label}");
                }
                break;
            }
            depth += 1;
        }
    }
}
