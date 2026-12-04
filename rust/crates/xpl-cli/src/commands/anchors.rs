//! Port of `packages/cli/src/commands/anchors.ts`.
//!
//! The reports are built as JSON objects (`JsonMap`), field by field in the order the TypeScript sets them,
//! because the order of their keys depends on what is found (a `reason` set late goes last) and because
//! they copy stored values that nothing has checked (`role`, `origin`, a `span` that is junk) as they are.

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{json, Value};
use xpl_core::util::{
    arr, js_strict_equal, js_string, js_trim_end, js_truthy, set_field, str_field, utf16_len,
    JsonMap,
};
use xpl_core::{
    base_lines, code_focus, collect_anchors, derive_graph, derived_edge_map, describe_anchor,
    is_base_anchor, normalize_element_id, parse_id, resolve_with, suggest_ids, AnchorSite,
    AnchorStatus, DeriveOptions, DerivedGraph, Error, Explainer, ExplainerModel, FocusOptions,
    FocusRange, NormalizeIdOptions, ParsedId, SourceText,
};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::{head_units, plural};
use crate::repo::{load_read_explainer, open_workspace, OpenOptions, Workspace};

/// Code lines printed per anchor before `xpl anchors` cuts it (`--full` / `--max-lines 0` print all).
pub const DEFAULT_ANCHOR_LINES: i64 = 12;
/// Longer lines are cut in the text output; `--json` keeps them whole.
const MAX_LINE_CHARS: usize = 200;

/// A value as a template literal prints it (`${value}`).
fn template(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        other => js_string(other),
    }
}

/// `{ ...value }`: the own enumerable keys of a value (a list by index, a string by character).
fn spread(value: &Value) -> Value {
    Value::Object(match value {
        Value::Object(map) => map.clone(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, item)| (i.to_string(), item.clone()))
            .collect(),
        Value::String(text) => text
            .encode_utf16()
            .enumerate()
            .map(|(i, unit)| (i.to_string(), json!(String::from_utf16_lossy(&[unit]))))
            .collect(),
        _ => JsonMap::new(),
    })
}

/// `value.field` where JavaScript throws for `null` and `undefined`: the `TypeError` V8 gives.
fn prop<'v>(value: Option<&'v Value>, field: &str) -> CliResult<Option<&'v Value>> {
    match value {
        None => Err(CliError::other(format!(
            "Cannot read properties of undefined (reading '{field}')"
        ))),
        Some(Value::Null) => Err(CliError::other(format!(
            "Cannot read properties of null (reading '{field}')"
        ))),
        Some(value) => Ok(value.get(field)),
    }
}

/// A whole number of a report (`startLine`, `line`, `offset`), as an `i64`.
fn num(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(0)
}

/// `[a]-[b]` of `rangeText` for a range of a report, whose ends may be any stored value.
fn range_of(range: Option<&Value>) -> String {
    format!(
        "{}-{}",
        template(range.and_then(|r| r.get("startLine"))),
        template(range.and_then(|r| r.get("endLine")))
    )
}

/// Anchors of one element, by element id, in the order the explainer stores them.
fn group_sites(explainer: &Explainer) -> IndexMap<String, Vec<AnchorSite<'_>>> {
    let mut groups: IndexMap<String, Vec<AnchorSite<'_>>> = IndexMap::new();
    for site in collect_anchors(explainer) {
        groups
            .entry(site.element_id.clone())
            .or_default()
            .push(site);
    }
    groups
}

/// A tour step to show by what its focus derives to (it has no `code` override).
#[derive(Clone)]
/// (TypeScript also keeps its id, `tour:intro/t2`, which nothing reads.)
struct DerivedStep<'a> {
    step: &'a Value,
    /// Where the step is stored: `tours[0].steps[1]`.
    path: String,
    origin: Option<Value>,
    /// `tour.provenance?.userFields ?? []`, as stored.
    user_fields: Value,
}

/// One thing to print: the stored anchors of an element, or the derived focus of a tour step.
struct Entry<'a> {
    id: String,
    derived: Option<DerivedStep<'a>>,
}

struct Selection<'a> {
    entries: Vec<Entry<'a>>,
    /// Requested elements that exist but carry no stored anchors, with what they are.
    bare: Vec<Value>,
}

/// Does the viewer use the step's `code`? (An empty override counts as none, like there.)
fn has_code(step: &Value) -> bool {
    step.get("code")
        .and_then(Value::as_array)
        .is_some_and(|code| !code.is_empty())
}

/// `.length > 0` of a stored value: a list or a string with something in it.
fn non_empty(value: &Value) -> bool {
    match value {
        Value::Array(items) => !items.is_empty(),
        Value::String(text) => !text.is_empty(),
        _ => false,
    }
}

/// `value?.includes(word) === true` for a stored `userFields`.
fn includes(value: Option<&Value>, word: &str) -> bool {
    match value {
        Some(Value::Array(items)) => items.iter().any(|item| item.as_str() == Some(word)),
        Some(Value::String(text)) => text.contains(word),
        _ => false,
    }
}

fn derived_step<'a>(
    model: &ExplainerModel<'a>,
    tour: &'a Value,
    step: &'a Value,
) -> DerivedStep<'a> {
    let ti = model
        .tours()
        .iter()
        .position(|t| js_strict_equal(t.get("id"), tour.get("id")))
        .map_or(-1, |i| i as i64);
    let si = arr(tour.get("steps"))
        .iter()
        .position(|s| js_strict_equal(s.get("id"), step.get("id")))
        .map_or(-1, |i| i as i64);
    let provenance = tour.get("provenance").filter(|p| !p.is_null());
    DerivedStep {
        step,
        path: format!("tours[{ti}].steps[{si}]"),
        origin: provenance.and_then(|p| p.get("origin")).cloned(),
        user_fields: match provenance.and_then(|p| p.get("userFields")) {
            None | Some(Value::Null) => json!([]),
            Some(fields) => fields.clone(),
        },
    }
}

/// Turns what was typed into what to print: an element id as it is (`concept:x`, `dispatch:3`, `tour:intro/t2`), a
/// view (its steps), a tour (its steps: those with `code` show the stored anchors, the others their derived focus),
/// a tour step without `code` (its derived focus), or a structural id in any of the loose forms of the other
/// commands (`src/runner.ts#Runner.dispatch`).
fn select<'a>(
    inputs: &[String],
    groups: &IndexMap<String, Vec<AnchorSite<'a>>>,
    model: &ExplainerModel<'a>,
    ws: &Workspace,
    name: &str,
) -> CliResult<Selection<'a>> {
    let mut entries: Vec<Entry<'a>> = Vec::new();
    let mut bare: Vec<Value> = Vec::new();
    let add = |entries: &mut Vec<Entry<'a>>, entry: Entry<'a>| {
        if !entries.iter().any(|known| known.id == entry.id) {
            entries.push(entry);
        }
    };
    for input in inputs {
        let input = input.as_str();
        if groups.contains_key(input) {
            add(
                &mut entries,
                Entry {
                    id: input.to_string(),
                    derived: None,
                },
            );
            continue;
        }
        let parsed = parse_id(input);
        if let ParsedId::View { .. } = parsed {
            let view = model.view(input);
            let kind = view.and_then(|view| str_field(view, "type"));
            if let (Some(view), Some("sequence" | "flow")) = (view, kind) {
                let steps: Vec<&str> = arr(view.get("steps"))
                    .iter()
                    .filter_map(|s| str_field(s, "id"))
                    .collect();
                let with_anchors: Vec<&str> = steps
                    .into_iter()
                    .filter(|id| groups.contains_key(*id))
                    .collect();
                for id in &with_anchors {
                    add(
                        &mut entries,
                        Entry {
                            id: (*id).to_string(),
                            derived: None,
                        },
                    );
                }
                if with_anchors.is_empty() {
                    bare.push(json!({ "id": input, "type": "sequence view", "note": "none of its steps has an anchor" }));
                }
                continue;
            }
            if view.is_some() {
                bare.push(json!({ "id": input, "type": "graph view", "note": "a graph view has no anchors of its own" }));
                continue;
            }
        }
        if let ParsedId::Tour { .. } = parsed {
            if let Some(tour) = model.tour(input) {
                let steps = arr(tour.get("steps"));
                if steps.is_empty() {
                    bare.push(json!({ "id": input, "type": "tour", "note": "it has no steps" }));
                }
                for step in steps {
                    let id = format!("{}/{}", template(tour.get("id")), template(step.get("id")));
                    if has_code(step) && groups.contains_key(&id) {
                        add(&mut entries, Entry { id, derived: None });
                    } else {
                        let derived = derived_step(model, tour, step);
                        add(
                            &mut entries,
                            Entry {
                                id,
                                derived: Some(derived),
                            },
                        );
                    }
                }
                continue;
            }
            // `tour:intro/t2`: one step of a tour; with a `code` override it is in `groups`, else it is derived
            if let Some(slash) = input.rfind('/') {
                if let Some(owner) = model.tour(&input[..slash]) {
                    let steps = match prop(Some(owner), "steps")? {
                        Some(Value::Array(steps)) => steps.as_slice(),
                        other => {
                            return Err(match other {
                                None | Some(Value::Null) => CliError::other(format!(
                                    "Cannot read properties of {} (reading 'find')",
                                    if other.is_none() { "undefined" } else { "null" }
                                )),
                                _ => CliError::other("owner?.steps.find is not a function"),
                            })
                        }
                    };
                    let wanted = &input[slash + 1..];
                    if let Some(step) = steps.iter().find(|s| str_field(s, "id") == Some(wanted)) {
                        let derived = derived_step(model, owner, step);
                        add(
                            &mut entries,
                            Entry {
                                id: input.to_string(),
                                derived: Some(derived),
                            },
                        );
                        continue;
                    }
                }
            }
        }
        let loose = normalize_element_id(input, &ws.model, NormalizeIdOptions::default());
        if let Ok(id) = &loose {
            if groups.contains_key(id) {
                add(
                    &mut entries,
                    Entry {
                        id: id.clone(),
                        derived: None,
                    },
                );
                continue;
            }
        }
        let wanted = loose.as_deref().unwrap_or(input);
        if let Some(element) = model.element(wanted) {
            bare.push(json!({ "id": wanted, "type": element.element_type().as_str() }));
            continue;
        }
        let mut known: Vec<String> = groups.keys().cloned().collect();
        let ids_of = |list: &[&Value]| -> Vec<String> {
            list.iter()
                .filter_map(|entry| str_field(entry, "id"))
                .map(str::to_string)
                .collect()
        };
        known.extend(ids_of(model.concepts()));
        known.extend(ids_of(model.stored_edges()));
        known.extend(ids_of(model.groups()));
        known.extend(ids_of(model.views()));
        known.extend(ids_of(model.tours()));
        for view in model.views() {
            if str_field(view, "type") != Some("graph") {
                // `v.steps.map(...)`: TypeScript throws for a view without a list of steps
                let steps = match view.get("steps") {
                    Some(Value::Array(steps)) => steps,
                    None => {
                        return Err(CliError::other(
                            "Cannot read properties of undefined (reading 'map')",
                        ))
                    }
                    Some(Value::Null) => {
                        return Err(CliError::other(
                            "Cannot read properties of null (reading 'map')",
                        ))
                    }
                    Some(_) => return Err(CliError::other("v.steps.map is not a function")),
                };
                known.extend(
                    steps
                        .iter()
                        .filter_map(|s| str_field(s, "id"))
                        .map(str::to_string),
                );
            }
        }
        let needle = input.to_lowercase();
        let mut near: Vec<String> = Vec::new();
        for id in suggest_ids(input, &known, 3).into_iter().chain(
            known
                .iter()
                .filter(|id| {
                    let lower = id.to_lowercase();
                    lower.contains(&needle) || needle.contains(&lower)
                })
                .cloned(),
        ) {
            if !near.contains(&id) {
                near.push(id);
            }
        }
        near.truncate(5);
        let message = format!(
            "no element \"{input}\" in {name}{}",
            if near.is_empty() {
                ". `xpl anchors <explainer>` without ids lists every element with anchors."
                    .to_string()
            } else {
                format!(". Did you mean: {}?", near.join(", "))
            }
        );
        let mut error = CliError::new(message).code(1);
        if !near.is_empty() {
            error = error.extra("candidates", near);
        }
        return Err(error);
    }
    Ok(Selection { entries, bare })
}

/// `range.startLine` and `range.endLine` of a range to print the code of.
#[derive(Clone, Copy)]
struct Lines {
    start_line: i64,
    end_line: i64,
}

/// The code of an anchor's lines (or of a derived range): the head and, when there are more than `cap` lines, the
/// tail after an elision, so that the end of a span can be checked too (an off-by-one there is the usual mistake).
#[allow(clippy::too_many_arguments)]
fn attach_lines(
    report: &mut JsonMap,
    ws: &Workspace,
    file: &str,
    base: i64,
    range: Lines,
    cap: i64,
    change: Option<&Value>,
) {
    let at_base = report.get("at").and_then(Value::as_str) == Some("base");
    let lines: Option<std::rc::Rc<SourceText>> = if at_base {
        base_lines(ws.texts(), change, file)
    } else {
        ws.texts().lines(file)
    };
    let Some(lines) = lines else {
        if report.get("reason").is_none_or(Value::is_null) {
            let reason = if at_base {
                format!("cannot read {file} at the base commit of the change")
            } else {
                format!("cannot read {file} from the working tree")
            };
            set_field(report, "reason", json!(reason));
        }
        return;
    };
    let first = range.start_line.max(1);
    let last = (lines.line_count() as i64).min(range.end_line);
    let wanted = (last - first + 1).max(0);
    let mut shown: Vec<Value> = Vec::new();
    let mut push = |line: i64| {
        let text = usize::try_from(line - 1)
            .ok()
            .and_then(|i| lines.line(i))
            .unwrap_or("");
        shown.push(json!({ "line": line, "offset": line - base, "text": text }));
    };
    // Cutting two lines to write "2 lines elided" is no saving: the cap gives way to a couple of lines more.
    if cap > 0 && wanted > cap + 2 {
        let tail = if cap >= 3 { cap / 3 } else { 0 };
        let head = cap - tail;
        for line in first..first + head {
            push(line);
        }
        for line in last - tail + 1..=last {
            push(line);
        }
        set_field(
            report,
            "elided",
            json!({ "startLine": first + head, "endLine": last - tail }),
        );
        set_field(report, "moreLines", json!(wanted - cap));
    } else {
        for line in first..=last {
            push(line);
        }
    }
    set_field(report, "lines", Value::Array(shown));
}

/// `stored.status` as `health` in `describeOne` ranks it: ok and moved alike, then drifted, then the rest.
fn health(status: Option<&Value>) -> u8 {
    match status.and_then(Value::as_str) {
        Some("ok" | "moved") => 0,
        Some("drifted") => 1,
        _ => 2,
    }
}

/// `value > 0` for a stored line number.
fn above_zero(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n > 0.0),
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => js_trim_end(text.trim_start())
            .parse::<f64>()
            .is_ok_and(|n| n > 0.0),
        _ => false,
    }
}

fn describe_one(
    site: &AnchorSite<'_>,
    ws: &Workspace,
    cap: i64,
    change: Option<&Value>,
) -> CliResult<JsonMap> {
    let anchor = site.anchor;
    let at_base = is_base_anchor(anchor);
    let resolved = resolve_with(anchor, &ws.model, ws.texts(), change)?;
    // a moved span has new offsets: show those (`xpl resolve --write` stores them)
    let shown_span: Option<Value> = match resolved.span {
        Some(span) => Some(json!({ "from": span.from, "to": span.to })),
        None => anchor.get("span").cloned(),
    };
    let mut report = JsonMap::new();
    report.insert("path".into(), json!(site.path));
    if let Some(role) = anchor.get("role") {
        report.insert("role".into(), role.clone());
    }
    if let Some(file) = anchor.get("file") {
        report.insert("file".into(), file.clone());
    }
    if at_base {
        report.insert("at".into(), json!("base"));
    }
    if let Some(symbol) = anchor.get("symbol") {
        report.insert("symbol".into(), symbol.clone());
    }
    if let Some(span) = &shown_span {
        report.insert("span".into(), spread(span));
    }
    let mut place = JsonMap::new();
    if let Some(file) = anchor.get("file") {
        place.insert("file".into(), file.clone());
    }
    if at_base {
        place.insert("at".into(), json!("base"));
    }
    if let Some(symbol) = anchor.get("symbol") {
        place.insert("symbol".into(), symbol.clone());
    }
    if let Some(span) = &shown_span {
        place.insert("span".into(), span.clone());
    }
    report.insert(
        "where".into(),
        json!(describe_anchor(&Value::Object(place))),
    );
    report.insert("status".into(), json!(resolved.status.as_str()));
    let stored = anchor
        .get("resolved")
        .filter(|stored| js_truthy(Some(stored)));
    if resolved.status == AnchorStatus::Missing {
        if let Some(stored) = stored {
            let range = prop(Some(stored), "range")?;
            if above_zero(prop(range, "startLine")?) {
                set_field(&mut report, "range", spread(range.unwrap_or(&Value::Null)));
            }
        }
        let reason = resolved
            .reason
            .clone()
            .unwrap_or_else(|| "missing".to_string());
        set_field(&mut report, "reason", json!(reason));
        return Ok(report);
    }
    set_field(
        &mut report,
        "range",
        json!({ "startLine": resolved.range.start_line, "endLine": resolved.range.end_line }),
    );
    if resolved.status == AnchorStatus::Drifted && js_truthy(anchor.get("span")) {
        set_field(&mut report, "approximate", json!(true));
    }
    if let Some(reason) = resolved
        .reason
        .as_deref()
        .filter(|reason| !reason.is_empty())
    {
        if resolved.status == AnchorStatus::Drifted {
            set_field(&mut report, "reason", json!(reason));
        }
    }
    // `ok` and `moved` are the same news (the code is where it is): only a change of lines or of health counts
    if let Some(stored) = stored {
        let now = health(Some(&json!(resolved.status.as_str())));
        let changed = health(stored.get("status")) != now || {
            let range = prop(Some(stored), "range")?;
            let start = prop(range, "startLine")?;
            let end = prop(range, "endLine")?;
            !js_strict_equal(start, Some(&json!(resolved.range.start_line)))
                || !js_strict_equal(end, Some(&json!(resolved.range.end_line)))
        };
        if changed {
            let mut copy = JsonMap::new();
            if let Some(status) = stored.get("status") {
                copy.insert("status".into(), status.clone());
            }
            copy.insert(
                "range".into(),
                stored.get("range").map_or(json!({}), spread),
            );
            set_field(&mut report, "stored", Value::Object(copy));
        }
    }

    let file = template(anchor.get("file"));
    let base = if at_base {
        1
    } else if js_truthy(anchor.get("symbol")) {
        ws.model
            .symbol_at(&file, &template(anchor.get("symbol")))
            .map_or(1, |symbol| symbol.range.start_line)
    } else {
        1
    };
    let range = Lines {
        start_line: resolved.range.start_line,
        end_line: resolved.range.end_line,
    };
    attach_lines(&mut report, ws, &file, base, range, cap, change);
    Ok(report)
}

/// A range of the derived focus, spelled like an anchor: the symbol that holds it and the offsets inside.
fn describe_derived(
    focus: &FocusRange,
    step: &DerivedStep<'_>,
    ws: &Workspace,
    cap: i64,
) -> JsonMap {
    let file = focus.file.as_str();
    let range = focus.range;
    let mut symbol = ws.model.innermost_symbol_at(file, range.start_line);
    while let Some(found) = symbol.filter(|s| s.range.end_line < range.end_line) {
        symbol = ws.model.parent_symbol(&found.id);
    }
    let base = symbol.map_or(1, |symbol| symbol.range.start_line);
    let whole = match symbol {
        Some(symbol) => {
            range.start_line == symbol.range.start_line && range.end_line == symbol.range.end_line
        }
        None => {
            range.start_line == 1
                && range.end_line
                    == ws
                        .model
                        .file(file)
                        .map_or(range.end_line, |file| file.lines)
        }
    };
    let span = (!whole).then(|| {
        json!({
            "from": (range.start_line - base).max(0),
            "to": (range.end_line - base).max(0),
        })
    });
    let mut report = JsonMap::new();
    report.insert("path".into(), json!(format!("{}.focus", step.path)));
    if let Some(role) = focus.role {
        report.insert("role".into(), json!(role.as_str()));
    }
    report.insert("file".into(), json!(file));
    if let Some(symbol) = symbol {
        report.insert("symbol".into(), json!(symbol.path));
    }
    if let Some(span) = &span {
        report.insert("span".into(), span.clone());
    }
    let mut place = JsonMap::new();
    place.insert("file".into(), json!(file));
    if let Some(symbol) = symbol {
        place.insert("symbol".into(), json!(symbol.path));
    }
    if let Some(span) = &span {
        place.insert("span".into(), span.clone());
    }
    report.insert(
        "where".into(),
        json!(describe_anchor(&Value::Object(place))),
    );
    report.insert("status".into(), json!(focus.status.as_str()));
    report.insert(
        "range".into(),
        json!({ "startLine": range.start_line, "endLine": range.end_line }),
    );
    report.insert("derived".into(), json!(true));
    report.insert("from".into(), json!(focus.element_id));
    let lines = Lines {
        start_line: range.start_line,
        end_line: range.end_line,
    };
    attach_lines(&mut report, ws, file, base, lines, cap, None);
    report
}

/// What [`describe_derived_step`] finds.
struct DerivedFound {
    ranges: Vec<JsonMap>,
    no_code: Vec<Value>,
    focus: Vec<Value>,
}

/// What the viewer shows for a tour step without `code`: the code of its focus, in the view's own terms.
fn describe_derived_step(
    step: &DerivedStep<'_>,
    model: &ExplainerModel<'_>,
    ws: &Workspace,
    cap: i64,
    options: &FocusOptions<'_, '_>,
) -> CliResult<DerivedFound> {
    let focus_ids = arr(step.step.get("focus"));
    // one element at a time, like the viewer: every range says which focus id it comes from
    let mut ranges: Vec<FocusRange> = Vec::new();
    for id in focus_ids {
        if let Some(id) = id.as_str() {
            ranges.extend(code_focus(&[id], model, options)?);
        }
    }
    let no_code: Vec<Value> = focus_ids
        .iter()
        .filter(|id| {
            !ranges
                .iter()
                .any(|range| id.as_str() == Some(range.element_id.as_str()))
        })
        .cloned()
        .collect();
    Ok(DerivedFound {
        ranges: ranges
            .iter()
            .map(|range| describe_derived(range, step, ws, cap))
            .collect(),
        no_code,
        focus: focus_ids.to_vec(),
    })
}

fn render_code(report: &JsonMap) -> Vec<String> {
    let lines = arr(report.get("lines"));
    let abs_width = lines
        .iter()
        .map(|l| num(l.get("line")))
        .max()
        .unwrap_or(0)
        .to_string()
        .len();
    let off_width = lines
        .iter()
        .map(|l| num(l.get("offset")))
        .fold(0, i64::max)
        .to_string()
        .len();
    let elided_range = report.get("elided");
    let elision = || -> String {
        let start = template(elided_range.and_then(|e| e.get("startLine")));
        let end = template(elided_range.and_then(|e| e.get("endLine")));
        let file = template(report.get("file"));
        let show = if report.get("at").and_then(Value::as_str) == Some("base") {
            format!("xpl show --at base {file}")
        } else {
            let symbol = if js_truthy(report.get("symbol")) {
                format!("#{}", template(report.get("symbol")))
            } else {
                String::new()
            };
            format!("xpl show {file}{symbol}")
        };
        format!(
            "... {} lines elided ({start}-{end}); --full shows all, or `{show} --lines {start}-{end}`",
            template(report.get("moreLines"))
        )
    };
    let elided_end = elided_range.map(|e| num(e.get("endLine")));
    let mut out: Vec<String> = Vec::new();
    let mut elided = false;
    for l in lines {
        let line = num(l.get("line"));
        // the elision sits between the head and the tail: before the first line after the cut
        if let Some(end) = elided_end {
            if !elided && line > end {
                out.push(elision());
                elided = true;
            }
        }
        let raw = l.get("text").and_then(Value::as_str).unwrap_or("");
        let length = utf16_len(raw);
        let text = if length > MAX_LINE_CHARS {
            format!(
                "{}…[+{} chars]",
                head_units(raw, MAX_LINE_CHARS),
                length - MAX_LINE_CHARS
            )
        } else {
            raw.to_string()
        };
        let row = format!(
            "{:>abs_width$} {:>off_width$}│ {text}",
            line,
            num(l.get("offset"))
        );
        out.push(js_trim_end(&row).to_string());
    }
    if elided_end.is_some() && !elided {
        out.push(elision()); // no tail: the cut is the end
    }
    out
}

fn render_anchor(a: &JsonMap, n: usize, name: &str) -> Vec<String> {
    let status = template(a.get("status"));
    let mut parts = vec![
        format!("{n}. {}", template(a.get("role"))),
        template(a.get("where")),
        status.clone(),
    ];
    if js_truthy(a.get("range")) {
        let label = if status == "missing" {
            "last known lines"
        } else {
            "lines"
        };
        parts.push(format!("{label} {}", range_of(a.get("range"))));
    }
    if a.get("at").and_then(Value::as_str) == Some("base") {
        parts.push("[before the change]".to_string());
    }
    if js_truthy(a.get("derived")) {
        parts.push(format!("[derived from {}]", template(a.get("from"))));
    }
    let mut out = vec![format!("  {}", parts.join("  "))];
    if js_truthy(a.get("approximate")) {
        out.push(
            "     (approximate: the text changed, so these are only the lines where the span used to sit; re-read the code)"
                .to_string(),
        );
    }
    if let Some(stored) = a.get("stored").filter(|s| js_truthy(Some(s))) {
        out.push(format!(
            "     (the guide file still says {}, lines {}: run `xpl resolve {name} --write`)",
            template(stored.get("status")),
            range_of(stored.get("range"))
        ));
    }
    if js_truthy(a.get("reason")) {
        out.push(format!("     {}", template(a.get("reason"))));
    }
    if !arr(a.get("lines")).is_empty() {
        out.extend(
            render_code(a)
                .into_iter()
                .map(|line| format!("     {line}")),
        );
    }
    out
}

fn header_of(e: &JsonMap) -> String {
    let count = arr(e.get("anchors")).len();
    let id = template(e.get("id"));
    if js_truthy(e.get("derived")) {
        let tail = if includes(e.get("userFields"), "steps") {
            ", steps owned by the user"
        } else {
            ""
        };
        return format!(
            "{id}  (tour step in {}, no code override: what its focus shows, derived{tail})  {}",
            template(e.get("view")),
            plural(count, "range")
        );
    }
    let kind_value = template(e.get("type"));
    let kind = if kind_value == "step" && js_truthy(e.get("view")) {
        format!("step in {}", template(e.get("view")))
    } else {
        kind_value.clone()
    };
    let owner = if js_truthy(e.get("origin")) {
        format!(", {}", template(e.get("origin")))
    } else {
        String::new()
    };
    let field = if kind_value == "step" || kind_value == "tour-step" {
        "steps"
    } else {
        "anchors"
    };
    let locked = if includes(e.get("userFields"), field) {
        ", anchors owned by the user"
    } else {
        ""
    };
    format!("{id}  ({kind}{owner}{locked})  {}", plural(count, "anchor"))
}

pub fn anchors_command() -> CommandSpec {
    CommandSpec::new(
        "anchors",
        "xpl anchors [explainer] [<id> ...] [--full] [--max-lines <n>]",
        "Print each code link of an element with its lines and code",
        run,
    )
    .details([
        "Prints each anchor of each element with anchors (or of the ids you give) and its code:",
        "  <n>. <role>  <file>#<symbol> +<from>..<to>  <status>  lines <a>-<b>",
        "The status is ok, moved, drifted or missing, against the index and the working tree.",
        "Use it after `xpl apply` to check that each span covers the code you meant.",
        "A base anchor prints as `<file>@base`, with the code before the change. A long anchor is cut to 12 lines.",
        "A tour step without `code` shows the code of what it focuses, marked `derived`.",
        "With one guide in the repository, leave out its name; the first id then holds `:` or `#`.",
    ])
    .option(OptionDef::boolean("full", "Print every line of every anchor (no cap)"))
    .option(OptionDef::string("max-lines", "<n>", format!("Cut each anchor's code to n lines, head and tail (default {DEFAULT_ANCHOR_LINES}, 0 = no limit)")))
    .positional(PositionalSpec::optional("explainer"))
    .positional(PositionalSpec::optional("id").rest())
}

/// A guide name never holds `:` or `#`.
fn is_guide_name(arg: &str) -> bool {
    !arg.contains(':') && !arg.contains('#')
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let cap = if args.flag("full") {
        0
    } else {
        args.int("max-lines")?.unwrap_or(DEFAULT_ANCHOR_LINES)
    };
    // a guide name never holds `:` or `#`: a first argument that does is an id of the only guide
    let named = args.positional(0).is_some_and(is_guide_name);
    let loaded = load_read_explainer(
        ctx,
        if named { args.positional(0) } else { None },
        "anchors",
    )?;
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            ..OpenOptions::default()
        },
    )?;
    let model = ExplainerModel::new(&loaded.explainer, &ws.model);
    let groups = group_sites(&loaded.explainer);
    let requested: Vec<String> = args.positionals[usize::from(named)..].to_vec();
    let selection = if requested.is_empty() {
        Selection {
            entries: groups
                .keys()
                .map(|id| Entry {
                    id: id.clone(),
                    derived: None,
                })
                .collect(),
            bare: Vec::new(),
        }
    } else {
        select(&requested, &groups, &model, &ws, &loaded.name)?
    };

    // the derived edges of a graph view are what its stubs and edges focus: computed once per view
    let mut graphs: HashMap<String, Result<Option<DerivedGraph<'_>>, Error>> = HashMap::new();
    for entry in &selection.entries {
        let Some(step) = &entry.derived else {
            continue;
        };
        let view_id = step.step.get("view").and_then(Value::as_str).unwrap_or("");
        if graphs.contains_key(view_id) {
            continue;
        }
        let graph = match model.view(view_id) {
            Some(view) if str_field(view, "type") == Some("graph") => {
                derive_graph(view, &model, &DeriveOptions::default()).map(Some)
            }
            _ => Ok(None),
        };
        graphs.insert(view_id.to_string(), graph);
    }
    let edge_maps: HashMap<&str, _> = graphs
        .iter()
        .filter_map(|(id, graph)| match graph {
            Ok(Some(graph)) => Some((id.as_str(), derived_edge_map(graph))),
            _ => None,
        })
        .collect();

    let change = loaded.explainer.get("change");
    let mut elements: Vec<JsonMap> = Vec::new();
    for entry in &selection.entries {
        let mut element = JsonMap::new();
        if let Some(step) = &entry.derived {
            let view_id = step.step.get("view").and_then(Value::as_str).unwrap_or("");
            if let Some(Err(error)) = graphs.get(view_id) {
                return Err(error.clone().into());
            }
            let options = FocusOptions {
                derived_edges: edge_maps.get(view_id),
            };
            let found = describe_derived_step(step, &model, &ws, cap, &options)?;
            element.insert("id".into(), json!(entry.id));
            element.insert("type".into(), json!("tour-step"));
            if let Some(view) = step.step.get("view") {
                element.insert("view".into(), view.clone());
            }
            if let Some(origin) = &step.origin {
                element.insert("origin".into(), origin.clone());
            }
            if non_empty(&step.user_fields) {
                element.insert("userFields".into(), step.user_fields.clone());
            }
            element.insert("derived".into(), json!(true));
            element.insert("focus".into(), Value::Array(found.focus));
            if !found.no_code.is_empty() {
                element.insert("noCode".into(), Value::Array(found.no_code));
            }
            element.insert(
                "anchors".into(),
                Value::Array(found.ranges.into_iter().map(Value::Object).collect()),
            );
        } else {
            let sites = &groups[&entry.id];
            let first = &sites[0];
            element.insert("id".into(), json!(entry.id));
            element.insert("type".into(), json!(first.owner.as_str()));
            if let Some(view) = &first.view_id {
                element.insert("view".into(), json!(view));
            }
            if let Some(origin) = &first.origin_value {
                element.insert("origin".into(), origin.clone());
            }
            if !first.user_fields.is_empty() {
                element.insert("userFields".into(), json!(first.user_fields));
            }
            let mut anchors = Vec::new();
            for site in sites {
                anchors.push(Value::Object(describe_one(site, &ws, cap, change)?));
            }
            element.insert("anchors".into(), Value::Array(anchors));
        }
        elements.push(element);
    }
    let mut counts: IndexMap<&str, usize> = ["ok", "moved", "drifted", "missing"]
        .into_iter()
        .map(|s| (s, 0))
        .collect();
    let mut total = 0;
    let mut stored = 0;
    let mut derived_ranges = 0;
    for element in &elements {
        let anchors = arr(element.get("anchors"));
        if js_truthy(element.get("derived")) {
            derived_ranges += anchors.len();
        } else {
            stored += 1;
            for a in anchors {
                if let Some(count) = a
                    .get("status")
                    .and_then(Value::as_str)
                    .and_then(|status| counts.get_mut(status))
                {
                    *count += 1;
                }
                total += 1;
            }
        }
    }
    let derived_steps = elements
        .iter()
        .filter(|element| js_truthy(element.get("derived")))
        .count();

    if ctx.json {
        let mut data = json!({
            "path": loaded.rel,
            "index": { "path": ws.index_rel, "commit": ws.index().commit },
            "maxLines": cap,
            "anchors": { "total": total, "counts": counts },
            "elements": elements,
        });
        if !selection.bare.is_empty() {
            if let Value::Object(data) = &mut data {
                data.insert("withoutAnchors".into(), Value::Array(selection.bare));
            }
        }
        ctx.emit(data);
        return Ok(0);
    }

    let mut lines: Vec<String> = Vec::new();
    for element in &elements {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(header_of(element));
        for (i, a) in arr(element.get("anchors")).iter().enumerate() {
            if let Value::Object(a) = a {
                lines.extend(render_anchor(a, i + 1, &loaded.name));
            }
        }
        let derived = js_truthy(element.get("derived"));
        let no_code = arr(element.get("noCode"));
        if derived {
            for id in no_code {
                lines.push(format!(
                    "  no code for {}: it has no anchors, or none that resolves",
                    template(Some(id))
                ));
            }
        }
        if derived && arr(element.get("anchors")).is_empty() && no_code.is_empty() {
            lines.push("  the focus is empty: this step shows no code".to_string());
        }
    }
    for b in &selection.bare {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        let note = match b.get("note").and_then(Value::as_str) {
            Some(note) if !note.is_empty() => format!(": {note}"),
            _ => String::new(),
        };
        lines.push(format!(
            "{}  ({})  no stored anchors{note}",
            template(b.get("id")),
            template(b.get("type"))
        ));
    }
    if elements.is_empty() && selection.bare.is_empty() {
        lines.push(format!("{} has no anchors yet", loaded.rel));
    }
    if total > 0 || derived_ranges > 0 {
        let summary = if total > 0 {
            format!(
                "{} of {}: ok {}, moved {}, drifted {}, missing {}",
                plural(total, "anchor"),
                plural(stored, "element"),
                counts["ok"],
                counts["moved"],
                counts["drifted"],
                counts["missing"]
            )
        } else {
            String::new()
        };
        let derived_note = if derived_steps > 0 {
            format!(
                "{} of {} without a code override (not stored anchors)",
                plural(derived_ranges, "derived range"),
                plural(derived_steps, "tour step")
            )
        } else {
            String::new()
        };
        lines.push(String::new());
        lines.push(
            [summary, derived_note]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<String>>()
                .join("; "),
        );
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}
