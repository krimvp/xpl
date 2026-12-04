//! Port of `packages/cli/src/commands/status.ts`.

use std::collections::HashSet;

use indexmap::IndexSet;
use serde_json::{json, Value};
use xpl_core::util::{arr, cmp, js_string, js_trim, js_truthy, set_field, str_field, JsonMap};
use xpl_core::{
    artifact_identity, derive_graph, feedback_context_reason, parse_id, process_flow,
    reresolve_explainer, resolve_stub_policy, validate_explainer, view_content_statuses,
    AnchorOwner, DeriveOptions, DerivedEdge, DerivedGraph, ExplainerModel, GhostKind, IdType,
    IssueCode, ResolveOptions, ResolveReport, StubMode, ValidateMode, ValidateOptions,
};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::commands::resolve::render_resolve_report;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::{list_text, plural, plural_many, render_issues};
use crate::inventory::guide_inventory;
use crate::repo::{load_read_explainer, open_workspace, OpenOptions};
use crate::requests::{read_requests, QueuedRequest};
use crate::watch_state::read_watch_state;

/// A graph view that draws more ghost boxes than this stops in too many places to be read.
pub const CROWDED_GHOSTS: usize = 12;
/// Ghost ids named in the text output (`--json` lists all of them).
const TOP_GHOSTS: usize = 5;
/// Targets named per folded ghost in the text output (`--json` lists all of them).
const TOP_TARGETS: usize = 3;

/// One ghost of [`GhostStatus::list`].
struct GhostEntry {
    id: String,
    kind: GhostKind,
    label: String,
    count: i64,
    direction: Value,
    targets: Vec<(String, i64)>,
}

/// Where a graph view stops: its ghost boxes and the stubs that lead to them.
struct GhostStatus {
    /// The view's stub policy (`view.stubs`, defaults filled in).
    mode: StubMode,
    max: i64,
    /// Ghost boxes drawn, and the stubs (dashed edges) that lead to them.
    total: usize,
    stubs: usize,
    /// More than `CROWDED_GHOSTS` ghosts: too many to read.
    crowded: bool,
    /// Every ghost, the most referenced first: `id` is what `hidden` takes. `targets` is what the ghost stands
    /// for, most referenced first, each with its reference count: the ids `includeAdd` takes. A folded ghost
    /// (`rest`, `more`) is not an element, so its targets are how to expand it; a `target` ghost has just itself.
    list: Vec<GhostEntry>,
    /// Every stub id (`hidden` takes those too).
    stub_ids: Vec<String>,
}

impl GhostStatus {
    fn to_value(&self) -> Value {
        json!({
            "mode": self.mode.as_str(),
            "max": self.max,
            "total": self.total,
            "stubs": self.stubs,
            "crowded": self.crowded,
            "list": self.list.iter().map(|g| json!({
                "id": g.id,
                "kind": g.kind.as_str(),
                "label": g.label,
                "count": g.count,
                "direction": g.direction,
                "targets": g.targets.iter().map(|(id, count)| json!({ "id": id, "count": count })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "stubIds": self.stub_ids,
        })
    }
}

struct ViewStatus {
    id: String,
    view_type: Option<Value>,
    title: Option<Value>,
    /// Nodes shown (graph: included nodes; sequence: participants).
    nodes_total: i64,
    nodes_unexplained: Vec<String>,
    /// Graph views: edges shown. `stored` ones (llm/user) need a summary; static ones may have one.
    edges_total: i64,
    edges_unexplained: Vec<(String, bool)>,
    /// Graph views: where the view stops.
    ghosts: Option<GhostStatus>,
    /// Sequence views.
    steps_total: i64,
    steps_unexplained: Vec<Value>,
}

impl ViewStatus {
    fn is_graph(&self) -> bool {
        self.view_type.as_ref().and_then(Value::as_str) == Some("graph")
    }

    fn type_text(&self) -> String {
        js_string(self.view_type.as_ref())
    }

    fn to_value(&self) -> Value {
        let mut map = JsonMap::new();
        map.insert("id".into(), json!(self.id));
        if let Some(view_type) = &self.view_type {
            map.insert("type".into(), view_type.clone());
        }
        if let Some(title) = &self.title {
            map.insert("title".into(), title.clone());
        }
        map.insert(
            "nodes".into(),
            json!({ "total": self.nodes_total, "unexplained": self.nodes_unexplained }),
        );
        map.insert(
            "edges".into(),
            json!({
                "total": self.edges_total,
                "unexplained": self.edges_unexplained.iter().map(|(id, stored)| json!({ "id": id, "stored": stored })).collect::<Vec<_>>(),
            }),
        );
        map.insert(
            "steps".into(),
            json!({ "total": self.steps_total, "unexplained": self.steps_unexplained }),
        );
        if let Some(ghosts) = &self.ghosts {
            map.insert("ghosts".into(), ghosts.to_value());
        }
        Value::Object(map)
    }
}

/// A tour, and the steps that no longer point at anything (their focus ids, or their view, are gone).
struct TourStatus {
    id: Value,
    title: Option<Value>,
    steps: usize,
    unresolved: Vec<UnresolvedStep>,
}

struct UnresolvedStep {
    step: Value,
    focus: Vec<String>,
    missing_view: Option<String>,
}

impl TourStatus {
    fn to_value(&self) -> Value {
        let mut map = JsonMap::new();
        map.insert("id".into(), self.id.clone());
        if let Some(title) = &self.title {
            map.insert("title".into(), title.clone());
        }
        map.insert("steps".into(), json!(self.steps));
        map.insert(
            "unresolved".into(),
            Value::Array(
                self.unresolved
                    .iter()
                    .map(|step| {
                        let mut entry = JsonMap::new();
                        entry.insert("step".into(), step.step.clone());
                        entry.insert("focus".into(), json!(step.focus));
                        if let Some(view) = &step.missing_view {
                            entry.insert("missingView".into(), json!(view));
                        }
                        Value::Object(entry)
                    })
                    .collect(),
            ),
        );
        Value::Object(map)
    }
}

/// `stubs` is the view's own field (`view.stubs`), as stored: the defaults are filled in here.
fn ghost_status(graph: &DerivedGraph<'_>, stubs: Option<&Value>) -> GhostStatus {
    let policy = resolve_stub_policy(stubs);
    let mut ghosts: Vec<_> = graph.ghosts.iter().collect();
    ghosts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| cmp(&a.id, &b.id)));
    GhostStatus {
        mode: policy.mode,
        max: policy.max,
        total: graph.ghosts.len(),
        stubs: graph.stubs.len(),
        crowded: graph.ghosts.len() > CROWDED_GHOSTS,
        list: ghosts
            .into_iter()
            .map(|g| GhostEntry {
                id: g.id.clone(),
                kind: g.kind,
                label: g.label.clone(),
                count: g.count,
                direction: serde_json::to_value(g.direction).unwrap_or_default(),
                targets: g
                    .targets
                    .iter()
                    .map(|t| (t.target.clone(), t.count))
                    .collect(),
            })
            .collect(),
        stub_ids: graph.stubs.iter().map(|s| s.id.clone()).collect(),
    }
}

fn tour_statuses(model: &ExplainerModel<'_>) -> Vec<TourStatus> {
    model
        .tours()
        .iter()
        .map(|tour| {
            let steps = arr(tour.get("steps"));
            let mut unresolved = Vec::new();
            for step in steps {
                let focus: Vec<String> = arr(step.get("focus"))
                    .iter()
                    .filter(|id| match id.as_str() {
                        Some(id) => !model.has_element(id),
                        None => true,
                    })
                    .map(|id| js_string(Some(id)))
                    .collect();
                let missing_view = match step.get("view") {
                    None => None,
                    Some(Value::String(view)) if model.view(view).is_some() => None,
                    Some(view) => Some(js_string(Some(view))),
                };
                if !focus.is_empty() || missing_view.is_some() {
                    unresolved.push(UnresolvedStep {
                        step: step.get("id").cloned().unwrap_or(Value::Null),
                        focus,
                        missing_view,
                    });
                }
            }
            TourStatus {
                id: tour.get("id").cloned().unwrap_or(Value::Null),
                title: tour.get("title").cloned(),
                steps: steps.len(),
                unresolved,
            }
        })
        .collect()
}

/// A summary that is still a draft's placeholder (`TODO: ...`): not explained yet.
fn is_todo(text: Option<&str>) -> bool {
    // `/^\s*TODO\b/`
    text.is_some_and(|text| {
        let rest = xpl_core::util::js_trim_start(text);
        rest.strip_prefix("TODO").is_some_and(|after| {
            !after
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    })
}

fn is_todo_value(value: Option<&Value>) -> bool {
    is_todo(value.and_then(Value::as_str))
}

/// Keys that tell values apart as a JavaScript `Set` does.
fn set_key(value: &Value) -> String {
    match value {
        Value::String(text) => format!("s{text}"),
        other => format!("v{}", xpl_core::util::json_stringify(other)),
    }
}

/// `[...new Set([...list, ...ids])]`.
fn add<T: Clone>(list: &[T], ids: &[T], key: impl Fn(&T) -> String) -> Vec<T> {
    let mut seen = HashSet::new();
    list.iter()
        .chain(ids)
        .filter(|item| seen.insert(key(item)))
        .cloned()
        .collect()
}

/// What each view shows and what of it has no summary yet. A summary that still starts with `TODO` (a draft's
/// placeholder) counts as none: `to do: 0 with no text` means the text is written.
fn view_statuses(model: &ExplainerModel<'_>) -> CliResult<Vec<ViewStatus>> {
    let mut out = Vec::new();
    for status in view_content_statuses(model)? {
        let view = model.view(status.id).unwrap_or(&Value::Null);
        let mut result = ViewStatus {
            id: status.id.to_string(),
            view_type: status.view_type.cloned(),
            title: status.title.cloned(),
            nodes_total: status.nodes.total,
            nodes_unexplained: status.nodes.unexplained.clone(),
            edges_total: status.edges.total,
            edges_unexplained: status
                .edges
                .unexplained
                .iter()
                .map(|e| (e.id.clone(), e.stored))
                .collect(),
            ghosts: None,
            steps_total: status.steps.total,
            steps_unexplained: status.steps.unexplained.clone(),
        };
        if str_field(view, "type") == Some("graph") {
            let graph = derive_graph(view, model, &DeriveOptions::default())?;
            let nodes: Vec<String> = graph
                .nodes
                .iter()
                .filter(|n| is_todo(model.node(&n.id).and_then(|node| node.summary())))
                .map(|n| n.id.clone())
                .collect();
            let edges: Vec<(String, bool)> = graph
                .edges
                .iter()
                .filter(|e| {
                    is_todo(e.summary.as_deref())
                        && !status.edges.unexplained.iter().any(|u| u.id == e.id)
                })
                .map(|e| (e.id.clone(), e.stored))
                .collect();
            result.nodes_unexplained = add(&result.nodes_unexplained, &nodes, |id| id.clone());
            result.edges_unexplained.extend(edges);
            result.ghosts = Some(ghost_status(&graph, view.get("stubs")));
        } else {
            let participants: Vec<String> = arr(view.get("participants"))
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| is_todo(model.node(id).and_then(|node| node.summary())))
                .map(str::to_string)
                .collect();
            let steps: Vec<Value> = arr(view.get("steps"))
                .iter()
                .filter(|s| is_todo_value(s.get("summary")))
                .map(|s| s.get("id").cloned().unwrap_or(Value::Null))
                .collect();
            result.nodes_unexplained =
                add(&result.nodes_unexplained, &participants, |id| id.clone());
            result.steps_unexplained = add(&result.steps_unexplained, &steps, set_key);
        }
        out.push(result);
    }
    Ok(out)
}

/// Ids of the edges the views show without a summary, at most `max`, then how many more there are.
fn edge_ids(ids: &[String], max: usize) -> String {
    if ids.len() <= max {
        ids.join(", ")
    } else {
        format!(
            "{}, ... +{} more (--json lists all)",
            ids[..max].join(", "),
            ids.len() - max
        )
    }
}

/// `sym:a.go#T.m ×9, file:b.go ×5, sym:c.go#f ×4, ... +2 more`: what a ghost stands for, at most `TOP_TARGETS`.
fn targets_text(targets: &[(String, i64)]) -> String {
    let shown: Vec<String> = targets
        .iter()
        .take(TOP_TARGETS)
        .map(|(id, count)| format!("{id} ×{count}"))
        .collect();
    if targets.len() > TOP_TARGETS {
        format!(
            "{}, ... +{} more",
            shown.join(", "),
            targets.len() - TOP_TARGETS
        )
    } else {
        shown.join(", ")
    }
}

/// The text lines about where a graph view stops: counts, the most referenced ghosts, what each folded ghost
/// stands for, a crowding warning.
fn ghost_lines(g: &GhostStatus) -> Vec<String> {
    let policy = if g.mode == StubMode::Top {
        format!("top {}", g.max)
    } else {
        g.mode.as_str().to_string()
    };
    if g.total == 0 {
        return vec![if g.mode == StubMode::None {
            "  outside this map: none drawn (stubs: none)".to_string()
        } else {
            "  outside this map: none (nothing leaves the view)".to_string()
        }];
    }
    let shown: Vec<String> = g
        .list
        .iter()
        .take(TOP_GHOSTS)
        .map(|ghost| format!("{} ×{}", ghost.id, ghost.count))
        .collect();
    let mut lines = vec![format!(
        "  outside this map: {} for {} (stubs: {policy}), most referenced: {}{}",
        plural_many(g.total, "dashed box", "dashed boxes"),
        plural(g.stubs, "arrow"),
        shown.join(", "),
        if g.list.len() > TOP_GHOSTS {
            format!(
                ", ... +{} more (--json lists all, and the stub ids)",
                g.list.len() - TOP_GHOSTS
            )
        } else {
            String::new()
        }
    )];
    // A folded ghost is not an element, so `includeAdd` needs one of the elements it stands for.
    for ghost in &g.list {
        if ghost.kind != GhostKind::Target {
            lines.push(format!(
                "    {} ×{} → {}",
                ghost.id,
                ghost.count,
                targets_text(&ghost.targets)
            ));
        }
    }
    if g.crowded {
        lines.push(format!(
            "  warning: {} dashed boxes outside this map: this view stops in too many places to read (more than {CROWDED_GHOSTS}). {}put ghost ids in \"hidden\" (`status --json`: views[].ghosts.list), or add \"excludeFiles\"",
            g.total,
            if g.mode == StubMode::All {
                "Set \"stubs\": {\"mode\": \"top\"} (what a view without \"stubs\" does: the 8 most referenced ghosts, the rest folded), ".to_string()
            } else {
                format!("Lower \"stubs\": {{\"max\": {}}} to 8 or fewer, ", g.max)
            }
        ));
    }
    lines
}

/// `t3 (focus: sym:a#gone, edge:x)`, `t5 (view view:gone is gone)`.
fn unresolved_step(step: &UnresolvedStep) -> String {
    let mut parts = Vec::new();
    if !step.focus.is_empty() {
        parts.push(format!("focus: {}", step.focus.join(", ")));
    }
    if let Some(view) = &step.missing_view {
        parts.push(format!("view {view} is gone"));
    }
    format!("{} ({})", js_string(Some(&step.step)), parts.join("; "))
}

fn tour_lines(tours: &[TourStatus]) -> Vec<String> {
    let mut lines = vec![format!("tours ({}):", tours.len())];
    for tour in tours {
        lines.push(format!(
            "  {} ({}): {}",
            js_string(Some(&tour.id)),
            plural(tour.steps, "step"),
            if tour.unresolved.is_empty() {
                "every focus id resolves".to_string()
            } else {
                format!(
                    "{} at something that is gone: {}",
                    if tour.unresolved.len() == 1 {
                        "1 step points".to_string()
                    } else {
                        format!("{} steps point", tour.unresolved.len())
                    },
                    tour.unresolved
                        .iter()
                        .map(unresolved_step)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        ));
    }
    lines
}

/// Drifted elements, split by who can repair them: an llm element whose drifted anchors the user owns
/// (`anchors`, or `steps` for a step) and every element that is not llm-owned wait for the user.
fn drift_counts(report: &ResolveReport) -> (usize, usize) {
    let locked = |d: &&xpl_core::DriftedElement| {
        let field = if d.owner == AnchorOwner::Step {
            "steps"
        } else {
            "anchors"
        };
        d.user_fields.iter().any(|f| f == field)
    };
    (
        report.drifted.len() + report.drifted_other.len(),
        report.drifted.iter().filter(locked).count() + report.drifted_other.len(),
    )
}

/// Stored overlays of derived edges (`edge:<kind>:<a>-><b>`) that no graph view derives now: the ends of a
/// derived id follow the view's `include`, so an overlay can end up on an id that means nothing any more.
/// (Hidden edges count as derived: hiding is the user's choice, not a stale id.)
fn stale_overlays(model: &ExplainerModel<'_>) -> CliResult<Vec<String>> {
    let mut derived: HashSet<String> = HashSet::new();
    for view in model.views() {
        if str_field(view, "type") != Some("graph") {
            continue;
        }
        let unhidden = with_no_hidden(view);
        for edge in derive_graph(&unhidden, model, &DeriveOptions::default())?.edges {
            derived.insert(edge.id);
        }
    }
    Ok(model
        .stored_edges()
        .iter()
        .filter_map(|edge| str_field(edge, "id"))
        .filter(|id| parse_id(id).id_type() == IdType::DerivedEdge && !derived.contains(*id))
        .map(str::to_string)
        .collect())
}

/// `{ ...view, hidden: [] }`.
fn with_no_hidden(view: &Value) -> Value {
    let mut view = view.clone();
    if let Some(map) = view.as_object_mut() {
        set_field(map, "hidden", json!([]));
    }
    view
}

fn unexplained_concepts(model: &ExplainerModel<'_>) -> Vec<Value> {
    model
        .concepts()
        .iter()
        .filter(|c| {
            !str_field(c, "summary").is_some_and(|s| !js_trim(s).is_empty())
                || is_todo_value(c.get("summary"))
        })
        .map(|c| c.get("id").cloned().unwrap_or(Value::Null))
        .collect()
}

/// An edge a graph view draws, or one its `hidden` takes out (`status --view`).
struct DrawnEdge {
    id: String,
    kind: Option<String>,
    from: String,
    to: String,
    /// Index references it stands for (1 for a stored edge).
    count: i64,
    /// `stored`: an edge of the explainer (llm or user); `derived`: from the index, `overlay` when it has a
    /// stored overlay.
    stored_origin: bool,
    overlay: bool,
    label: Option<String>,
    summary: bool,
}

impl DrawnEdge {
    fn to_value(&self) -> Value {
        let mut map = JsonMap::new();
        map.insert("id".into(), json!(self.id));
        if let Some(kind) = &self.kind {
            map.insert("kind".into(), json!(kind));
        }
        map.insert("from".into(), json!(self.from));
        map.insert("to".into(), json!(self.to));
        map.insert("count".into(), json!(self.count));
        map.insert(
            "origin".into(),
            json!(if self.stored_origin {
                "stored"
            } else {
                "derived"
            }),
        );
        if self.overlay {
            map.insert("overlay".into(), json!(true));
        }
        if let Some(label) = &self.label {
            map.insert("label".into(), json!(label));
        }
        map.insert("summary".into(), json!(self.summary));
        Value::Object(map)
    }
}

/// A link a flow or sequence view draws: a step to the next (flow `next`), or a message (sequence).
struct DrawnLink {
    /// The fields as TypeScript writes them: `id`, `from`, `to`, `kind`, `label`.
    value: JsonMap,
}

/// What a hidden id that is no arrow of the view hides.
#[derive(Clone, Copy, PartialEq)]
enum HiddenIs {
    Box,
    Stub,
    Ghost,
    FoldedEdge,
    Unknown,
}

impl HiddenIs {
    fn as_str(self) -> &'static str {
        match self {
            HiddenIs::Box => "box",
            HiddenIs::Stub => "stub",
            HiddenIs::Ghost => "ghost",
            HiddenIs::FoldedEdge => "folded edge",
            HiddenIs::Unknown => "unknown",
        }
    }

    fn words(self) -> &'static str {
        match self {
            HiddenIs::Box => "a box",
            HiddenIs::Stub => "a stub",
            HiddenIs::Ghost => "a ghost box",
            HiddenIs::FoldedEdge => "a stored edge that is no arrow of its own here: on this map it is part of another arrow between the same boxes, or its ends are not on it; hiding it does nothing, hide that arrow instead",
            HiddenIs::Unknown => "matches nothing this view would draw now: remove it from hidden",
        }
    }
}

/// One entry of `hidden`: the arrow it takes out, else what it is.
struct HiddenEntry {
    id: Value,
    edge: Option<DrawnEdge>,
    is: Option<HiddenIs>,
}

#[derive(Default)]
struct ViewEdges {
    /// Graph views: the edges drawn, most references first.
    drawn: Option<Vec<DrawnEdge>>,
    /// Graph views: each `hidden` id, with the arrow it takes out (`edge`), else what it is: a box, a stub or a
    /// ghost box it hides, a stored edge that is no arrow of its own on this view (hiding it does nothing), or
    /// nothing.
    hidden: Option<Vec<HiddenEntry>>,
    /// Flow and sequence views: the links between steps.
    links: Option<Vec<DrawnLink>>,
}

impl ViewEdges {
    fn to_value(&self) -> Value {
        let mut map = JsonMap::new();
        if let Some(drawn) = &self.drawn {
            map.insert(
                "drawn".into(),
                Value::Array(drawn.iter().map(DrawnEdge::to_value).collect()),
            );
        }
        if let Some(hidden) = &self.hidden {
            map.insert(
                "hidden".into(),
                Value::Array(
                    hidden
                        .iter()
                        .map(|h| {
                            let mut entry = JsonMap::new();
                            entry.insert("id".into(), h.id.clone());
                            if let Some(edge) = &h.edge {
                                entry.insert("edge".into(), edge.to_value());
                            }
                            if let Some(is) = h.is {
                                entry.insert("is".into(), json!(is.as_str()));
                            }
                            Value::Object(entry)
                        })
                        .collect(),
                ),
            );
        }
        if let Some(links) = &self.links {
            map.insert(
                "links".into(),
                Value::Array(
                    links
                        .iter()
                        .map(|l| Value::Object(l.value.clone()))
                        .collect(),
                ),
            );
        }
        Value::Object(map)
    }
}

fn drawn_edge(edge: &DerivedEdge<'_>) -> DrawnEdge {
    let derived = parse_id(&edge.id).id_type() == IdType::DerivedEdge;
    DrawnEdge {
        id: edge.id.clone(),
        kind: edge.kind.map(|kind| kind.as_str().to_string()),
        from: edge.from.clone(),
        to: edge.to.clone(),
        count: edge.count,
        stored_origin: !derived,
        overlay: derived && edge.stored,
        label: edge.label.clone().filter(|label| !label.is_empty()),
        summary: edge
            .summary
            .as_deref()
            .is_some_and(|s| !js_trim(s).is_empty()),
    }
}

/// What one view draws (`status --view`): its edges and hidden ids, or its step links.
fn view_edges(view: &Value, model: &ExplainerModel<'_>) -> CliResult<ViewEdges> {
    match str_field(view, "type") {
        Some("graph") => {
            let graph = derive_graph(view, model, &DeriveOptions::default())?;
            let unhidden = with_no_hidden(view);
            let all = derive_graph(&unhidden, model, &DeriveOptions::default())?;
            let by_count = |a: &DrawnEdge, b: &DrawnEdge| {
                b.count.cmp(&a.count).then_with(|| cmp(&a.id, &b.id))
            };
            let mut drawn: Vec<DrawnEdge> = graph.edges.iter().map(drawn_edge).collect();
            drawn.sort_by(by_count);
            let stubs: HashSet<&str> = all.stubs.iter().map(|s| s.id.as_str()).collect();
            let ghosts: HashSet<&str> = all.ghosts.iter().map(|g| g.id.as_str()).collect();
            let hidden = arr(view.get("hidden"))
                .iter()
                .map(|id| {
                    let text = id.as_str();
                    // the last edge of an id wins, as in `new Map(...)`
                    let edge = text.and_then(|text| all.edges.iter().rev().find(|e| e.id == text));
                    if let Some(edge) = edge {
                        return HiddenEntry {
                            id: id.clone(),
                            edge: Some(drawn_edge(edge)),
                            is: None,
                        };
                    }
                    let is = match text {
                        Some(text) if model.has_node(text) => HiddenIs::Box,
                        Some(text) if stubs.contains(text) => HiddenIs::Stub,
                        Some(text) if ghosts.contains(text) => HiddenIs::Ghost,
                        Some(text)
                            if model
                                .stored_edges()
                                .iter()
                                .any(|stored| str_field(stored, "id") == Some(text)) =>
                        {
                            HiddenIs::FoldedEdge
                        }
                        _ => HiddenIs::Unknown,
                    };
                    HiddenEntry {
                        id: id.clone(),
                        edge: None,
                        is: Some(is),
                    }
                })
                .collect();
            Ok(ViewEdges {
                drawn: Some(drawn),
                hidden: Some(hidden),
                links: None,
            })
        }
        Some("flow") => {
            let flow = process_flow(view)?;
            Ok(ViewEdges {
                links: Some(
                    flow.transitions
                        .iter()
                        .map(|t| {
                            let mut value = JsonMap::new();
                            value.insert("id".into(), json!(t.id));
                            value.insert("from".into(), json!(t.from));
                            if let Some(to) = &t.to {
                                value.insert("to".into(), json!(to));
                            }
                            if let Some(kind) = t.kind {
                                value.insert("kind".into(), json!(kind.as_str()));
                            }
                            if let Some(label) = &t.label {
                                value.insert("label".into(), label.clone());
                            }
                            DrawnLink { value }
                        })
                        .collect(),
                ),
                ..ViewEdges::default()
            })
        }
        _ => Ok(ViewEdges {
            links: Some(
                arr(view.get("steps"))
                    .iter()
                    .map(|step| {
                        let mut value = JsonMap::new();
                        for key in ["id", "from", "to", "kind"] {
                            if let Some(field) = step.get(key) {
                                value.insert(key.into(), field.clone());
                            }
                        }
                        if js_truthy(step.get("label")) {
                            value.insert(
                                "label".into(),
                                step.get("label").cloned().unwrap_or_default(),
                            );
                        }
                        DrawnLink { value }
                    })
                    .collect(),
            ),
            ..ViewEdges::default()
        }),
    }
}

/// `edge:calls:a->b  calls  a → b  ×3  derived (overlay)  "label"  no summary`
fn drawn_edge_line(edge: &DrawnEdge) -> String {
    let mut parts = vec![
        edge.id.clone(),
        edge.kind.clone().unwrap_or_default(),
        format!("{} → {}", edge.from, edge.to),
        format!("×{}", edge.count),
        if edge.stored_origin {
            "stored".to_string()
        } else if edge.overlay {
            "found in the code (stored text on it)".to_string()
        } else {
            "found in the code".to_string()
        },
    ];
    if let Some(label) = &edge.label {
        parts.push(format!("\"{label}\""));
    }
    if !edge.summary {
        parts.push("no summary".to_string());
    }
    parts.join("  ")
}

fn view_edge_lines(edges: &ViewEdges) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(drawn) = &edges.drawn {
        let stored = drawn.iter().filter(|e| e.stored_origin).count();
        lines.push(format!(
            "  arrows drawn ({}: {stored} stored, {} found in the code), most references first:",
            drawn.len(),
            drawn.len() - stored
        ));
        lines.extend(
            drawn
                .iter()
                .map(|edge| format!("    {}", drawn_edge_line(edge))),
        );
    }
    if let Some(hidden) = &edges.hidden {
        lines.push(if hidden.is_empty() {
            "  hidden: none".to_string()
        } else {
            format!("  hidden ({}):", hidden.len())
        });
        lines.extend(hidden.iter().map(|h| match &h.edge {
            Some(edge) => format!("    {}", drawn_edge_line(edge)),
            None => format!(
                "    {}  ({})",
                js_string(Some(&h.id)),
                h.is.unwrap_or(HiddenIs::Unknown).words()
            ),
        }));
    }
    if let Some(links) = &edges.links {
        lines.push(format!("  links ({}):", links.len()));
        for link in links {
            let field = |key: &str| link.value.get(key);
            let mut parts = vec![
                format!("    {}", js_string(field("id"))),
                format!(
                    "{} → {}",
                    js_string(field("from")),
                    match field("to") {
                        None | Some(Value::Null) => "(back to the caller)".to_string(),
                        to => js_string(to),
                    }
                ),
            ];
            if js_truthy(field("kind")) {
                parts.push(js_string(field("kind")));
            }
            if js_truthy(field("label")) {
                parts.push(format!("\"{}\"", js_string(field("label"))));
            }
            lines.push(parts.join("  "));
        }
    }
    lines
}

pub fn status_command() -> CommandSpec {
    CommandSpec::new(
        "status",
        "xpl status [explainer] [--view <id>] [--all]",
        "List what a guide still needs: boxes with no text, changed or missing code links, reader requests, tour problems",
        run,
    )
    .details([
        "The to-do list of a guide. It changes nothing.",
        "It lists the boxes, arrows and steps that a view shows with no text, and the tours with no summary.",
        "It lists drifted and missing code links, ids that are gone, and reader requests from the viewer.",
        "Per map, it counts what lies outside it: the dashed boxes and the arrows to them.",
        "--view <id> shows one view and the arrows (or step links) it draws.",
        "--all checks every guide in the repository against the current index.",
        "With one guide in the repository, leave out its name.",
    ])
    .option(OptionDef::boolean("all", "Check every guide in the repository against the current index; write nothing"))
    .option(OptionDef::string("view", "<id>", "Only this view: the arrows (or step links) it draws and what its `hidden` list leaves out"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    if args.flag("all") {
        if args.positional(0).is_some() || args.str("view").is_some_and(|view| !view.is_empty()) {
            return Err(CliError::usage(
                "--all cannot be combined with a guide name or --view",
            ));
        }
        let ws = open_workspace(ctx, OpenOptions::default())?;
        let guides = guide_inventory(ctx, &ws.model, ws.texts())?;
        let watch = read_watch_state(&ctx.root)?;
        if ctx.json {
            ctx.emit(json!({
                "index": { "path": ws.index_rel, "commit": ws.index().commit },
                "stale": ws.stale.as_ref().map(|stale| stale.message.clone()),
                "watch": watch,
                "guides": guides,
            }));
        } else {
            let mut lines = vec![format!(
                "repository guides: index {}{}",
                ws.index().commit,
                if ws.stale.is_some() {
                    " (out of date)"
                } else {
                    ""
                }
            )];
            for g in &guides {
                lines.push(match &g.result {
                    Err(error) => format!("{}: needs attention ({error})", g.name),
                    Ok(report) => format!(
                        "{}: {}; {} moved, {} drifted, {} missing",
                        g.name,
                        if g.attention {
                            "needs attention"
                        } else {
                            "unchanged prose"
                        },
                        report.anchors.counts.moved,
                        report.anchors.counts.drifted,
                        report.anchors.counts.missing
                    ),
                });
            }
            ctx.out(&lines.join("\n"));
        }
        return Ok(0);
    }
    let loaded = load_read_explainer(ctx, args.positional(0), "status")?;
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            ..OpenOptions::default()
        },
    )?;
    let model = ExplainerModel::new(&loaded.explainer, &ws.model);
    if let Some(view_id) = args.str("view") {
        let Some(view) = model.view(view_id) else {
            let ids: Vec<String> = model
                .views()
                .iter()
                .map(|v| js_string(v.get("id")))
                .collect();
            let ids = ids.join(", ");
            return Err(CliError::new(format!(
                "no view {view_id} in {}; its views: {}",
                loaded.rel,
                if ids.is_empty() { "none" } else { &ids }
            )));
        };
        let statuses = view_statuses(&model)?;
        let Some(status) = statuses.iter().find(|v| v.id == view_id) else {
            return Err(CliError::other(
                "Cannot read properties of undefined (reading 'nodes')",
            ));
        };
        let edges = view_edges(view, &model)?;
        if ctx.json {
            let mut value = status.to_value();
            if let Some(map) = value.as_object_mut() {
                map.insert("edges".into(), edges.to_value());
            }
            ctx.emit(json!({ "path": loaded.rel, "view": value }));
            return Ok(0);
        }
        let mut lines = vec![
            format!(
                "{} ({}): {}",
                js_string(view.get("id")),
                js_string(view.get("type")),
                js_string(view.get("title"))
            ),
            format!(
                "  {}: {}{}",
                if str_field(view, "type") == Some("graph") {
                    "boxes"
                } else {
                    "participants"
                },
                status.nodes_total,
                if status.nodes_unexplained.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({} without summary: {})",
                        status.nodes_unexplained.len(),
                        list_text(&status.nodes_unexplained, 8)
                    )
                }
            ),
        ];
        lines.extend(view_edge_lines(&edges));
        if let Some(ghosts) = &status.ghosts {
            lines.extend(ghost_lines(ghosts));
        }
        ctx.out(&lines.join("\n"));
        return Ok(0);
    }
    let views = view_statuses(&model)?;
    let concepts = unexplained_concepts(&model);
    let (_, report) = reresolve_explainer(
        &loaded.explainer,
        &ws.model,
        ws.texts(),
        &ResolveOptions::default(),
    )?;
    let broken: Vec<_> = validate_explainer(
        &loaded.explainer,
        &ws.model,
        ws.texts(),
        &ValidateOptions {
            mode: Some(ValidateMode::Lenient),
            ..ValidateOptions::default()
        },
    )?
    .into_iter()
    .filter(|issue| issue.code == Some(IssueCode::UnknownId))
    .collect();
    let stale = stale_overlays(&model)?;
    let tours = tour_statuses(&model);
    let (drifted, drifted_user_owned) = drift_counts(&report);
    let queue = read_requests(&ctx.root);
    if let Some(error) = &queue.error {
        ctx.warn(error);
    }
    let requests: Vec<QueuedRequest> = queue
        .requests
        .into_iter()
        .filter(|r| {
            r.explainer.as_ref().is_none_or(|e| *e == loaded.name)
                && r.outcome.status != xpl_core::FeedbackStatus::Addressed
                && r.outcome.status != xpl_core::FeedbackStatus::Rejected
        })
        .collect();

    // What the skill must do: nodes, stored edges, steps, concepts and tours without a summary (or with a TODO
    // one), each id once (a box on two maps is one summary to write).
    let untold_tours: Vec<Value> = model
        .tours()
        .iter()
        .filter(|t| {
            !str_field(t, "summary").is_some_and(|s| !js_trim(s).is_empty())
                || is_todo_value(t.get("summary"))
        })
        .map(|t| t.get("id").cloned().unwrap_or(Value::Null))
        .collect();
    let mut unexplained: IndexSet<String> = IndexSet::new();
    for v in &views {
        for id in &v.nodes_unexplained {
            unexplained.insert(set_key(&json!(id)));
        }
        for (id, stored) in &v.edges_unexplained {
            if *stored {
                unexplained.insert(set_key(&json!(id)));
            }
        }
        for id in &v.steps_unexplained {
            unexplained.insert(set_key(id));
        }
    }
    for id in concepts.iter().chain(&untold_tours) {
        unexplained.insert(set_key(id));
    }
    let todo = json!({
        "unexplained": unexplained.len(),
        "drifted": drifted,
        "driftedUserOwned": drifted_user_owned,
        "missing": report.missing.len(),
        "requests": requests.len(),
        "broken": broken.len(),
    });

    if ctx.json {
        ctx.emit(json!({
            "path": loaded.rel,
            "index": { "path": ws.index_rel, "commit": ws.index().commit },
            "todo": todo,
            "views": views.iter().map(ViewStatus::to_value).collect::<Vec<_>>(),
            "concepts": { "unexplained": concepts },
            "tours": tours.iter().map(TourStatus::to_value).collect::<Vec<_>>(),
            "anchors": { "total": report.total, "counts": report.counts },
            "drifted": report.drifted,
            "driftedOther": report.drifted_other,
            "missing": report.missing,
            "broken": broken,
            "staleOverlays": stale,
            "requests": requests,
        }));
        return Ok(0);
    }

    let id_texts = |ids: &[Value]| -> Vec<String> {
        ids.iter()
            .map(|id| match id {
                Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect()
    };
    let mut lines = vec![
        format!(
            "{}: index {}, {}, {}",
            loaded.rel,
            ws.index().commit,
            plural(views.len(), "view"),
            plural(model.concepts().len(), "concept")
        ),
        format!(
            "to do: {} with no text, {drifted} changed code links{}, {} missing code links, {}{}",
            unexplained.len(),
            if drifted_user_owned > 0 {
                format!(" ({drifted_user_owned} user-owned: ask the user)")
            } else {
                String::new()
            },
            report.missing.len(),
            plural(requests.len(), "request"),
            if broken.is_empty() {
                String::new()
            } else {
                format!(", {}", plural(broken.len(), "broken reference"))
            }
        ),
    ];
    if views.is_empty() {
        lines.push(String::new());
        lines.push("no views yet: apply a patch with a graph or sequence view".to_string());
    }
    for view in &views {
        lines.push(String::new());
        lines.push(format!(
            "{} ({}): {}",
            view.id,
            view.type_text(),
            js_string(view.title.as_ref())
        ));
        let shown = if view.is_graph() {
            "boxes"
        } else {
            "participants"
        };
        lines.push(if view.nodes_unexplained.is_empty() {
            format!("  {shown}: all {} have text", view.nodes_total)
        } else {
            format!(
                "  {shown} without summary ({} of {}): {}",
                view.nodes_unexplained.len(),
                view.nodes_total,
                list_text(&view.nodes_unexplained, 8)
            )
        });
        if view.is_graph() {
            let stored: Vec<String> = view
                .edges_unexplained
                .iter()
                .filter(|(_, stored)| *stored)
                .map(|(id, _)| id.clone())
                .collect();
            let static_edges: Vec<String> = view
                .edges_unexplained
                .iter()
                .filter(|(_, stored)| !*stored)
                .map(|(id, _)| id.clone())
                .collect();
            lines.push(format!(
                "  arrows: {} shown; {}{}",
                view.edges_total,
                if stored.is_empty() {
                    "every stored arrow has text".to_string()
                } else {
                    format!(
                        "stored without summary ({}): {}",
                        stored.len(),
                        list_text(&stored, 8)
                    )
                },
                if static_edges.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; {} found in the code without summary (optional): {}",
                        static_edges.len(),
                        edge_ids(&static_edges, 8)
                    )
                }
            ));
            if let Some(ghosts) = &view.ghosts {
                lines.extend(ghost_lines(ghosts));
            }
        } else {
            lines.push(if view.steps_unexplained.is_empty() {
                format!("  steps: all {} have text", view.steps_total)
            } else {
                format!(
                    "  steps without summary ({} of {}): {}",
                    view.steps_unexplained.len(),
                    view.steps_total,
                    list_text(&id_texts(&view.steps_unexplained), 12)
                )
            });
        }
    }
    if !concepts.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "concepts without summary ({}): {}",
            concepts.len(),
            list_text(&id_texts(&concepts), 8)
        ));
    }
    if !untold_tours.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "tours without summary ({}): {}",
            untold_tours.len(),
            list_text(&id_texts(&untold_tours), 8)
        ));
    }
    if !tours.is_empty() {
        lines.push(String::new());
        lines.extend(tour_lines(&tours));
    }
    if !report.drifted.is_empty() || !report.missing.is_empty() || !report.drifted_other.is_empty()
    {
        lines.push(String::new());
        lines.extend(render_resolve_report(&report));
    }
    if !broken.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "broken references ({}): ids that no longer exist in the index. Repair each with a patch \
             (`includeRemove` drops a stale include entry; resend members, participants or steps without it), or remove the element:",
            broken.len()
        ));
        lines.extend(
            render_issues(&broken, None)
                .into_iter()
                .map(|line| format!("  {line}")),
        );
    }
    if !stale.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "warning: stale arrow overlays ({}): stored text for arrows found in the code that no map draws now \
             (their ids follow the view's include, and the code may have changed), so they are ignored. \
             Write the text again on the current ids (`status --json`: views[].edges.unexplained) or remove it:",
            stale.len()
        ));
        lines.extend(stale.iter().map(|id| format!("  {id}")));
    }
    if !requests.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "requests queued by the viewer ({}; record selected outcomes with xpl feedback --outcomes):",
            requests.len()
        ));
        let current = artifact_identity(&loaded.explainer, ws.index());
        for r in &requests {
            let details = [
                format!("{} ", r.kind.as_str()),
                r.element_id.clone(),
                r.view
                    .as_deref()
                    .filter(|view| !view.is_empty())
                    .map(|view| format!("  (in {view})"))
                    .unwrap_or_default(),
                r.label
                    .as_deref()
                    .filter(|label| !label.is_empty())
                    .map(|label| format!("  [{label}]"))
                    .unwrap_or_default(),
                r.note
                    .as_deref()
                    .filter(|note| !note.is_empty())
                    .map(|note| format!("  \"{note}\""))
                    .unwrap_or_default(),
            ];
            lines.push(format!("  {}  {}", r.at, details.join("")));
            let context_reason = feedback_context_reason(r, &current)
                .or_else(|| ws.stale.as_ref().map(|stale| stale.message.clone()))
                .filter(|reason| !reason.is_empty());
            lines.push(format!(
                "    {}  {}: {}{}",
                r.id,
                r.outcome.status.as_str(),
                r.outcome.reason,
                context_reason
                    .map(|reason| format!(" (outdated context: {reason})"))
                    .unwrap_or_default()
            ));
        }
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}
