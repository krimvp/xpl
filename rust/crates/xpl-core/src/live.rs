//! Port of `packages/core/src/live.ts`.
//!
//! What a live page shows (ARCHITECTURE §5 "xpl live", §6 "Live"): the status `xpl live` reports at `GET /api/live`
//! (type-only, like `WatchAttention`: the CLI fills it in, the viewer reads it, never embedded in a saved page), and
//! the pure reading of a change record across the levels of a guide: what the change did to each box, lifted from
//! the files under it to the part and the service that hold them (`lift_change`), the boxes of deleted files and
//! folders a map no longer has (`removed_boxes`), and the "What changed" list, part by part (`live_summary`).
//!
//! # How the Rust functions differ in shape (PORTING.md, Decisions 1, 9 and 21)
//!
//! `lint` runs these functions on an explainer nothing has checked, so the change record, a view and a tour
//! come in as the stored JSON (`&Value`) and are read with JavaScript's rules. The answers are typed structs
//! that serialize to the JSON TypeScript builds, key for key.
//!
//! - **Every function that reads the change or walks the levels returns `Result`.** `Err` is the `TypeError`
//!   TypeScript throws on malformed JSON, with its message: a change, a view, a file entry, a hunk or a tour
//!   step that is `null` where an object is read, an `id` that is no text where `startsWith` is called, an
//!   `excludeFiles` entry that is no text, `nodes` that is no list. It is also the `RangeError` of a stored
//!   group whose `parent` chain runs in a loop, at the lookups where TypeScript throws it
//!   (`ExplainerModel::looping_groups`). On an explainer that validation accepted, none of them happens.
//! - **Changed files are told apart by their place in `change.files`** where TypeScript keeps a set of the
//!   objects, and views by their address where it compares objects.
//! - **Lines are counted, not collected.** TypeScript puts changed lines into a `Set` one by one, and V8
//!   throws `RangeError: Set maximum size exceeded` at 16,777,217 entries. The same error comes back here
//!   for the same hunks and ranges, without the memory and the seconds it costs there.
//! - **Boxes nested more than a thousand deep** (members in members, maps opened by boxes) are the
//!   `RangeError` here; TypeScript gives up somewhere near ten thousand.
//!
//! Typed answers do not echo junk (Decision 21). Where a value has not the type a valid file gives it:
//!
//! - a `status` that is none of the four reads as `modified` in a [`LiveFile`] (TypeScript copies the value);
//!   in every test it behaves as in TypeScript, where it equals none of `added`, `deleted` and `renamed`;
//! - an `oldPath` that is not text is left out;
//! - a hunk that is not `null` and has not four whole numbers is left out of the counts and of the status of
//!   a range (TypeScript adds what it finds: `NaN`, or text put end to end);
//! - a line of the cached range of a group's anchor that is text, a list or an object reads as `NaN`
//!   (TypeScript converts it: `"3"` is 3);
//! - a `note` of a tour step that is not text is left out, with its `stepId`;
//! - an `excludeFiles` entry that is a list is skipped (TypeScript reads its entries as characters).

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::anchors::GetText;
use crate::change::{analyze_change, SymbolChange};
use crate::glob::matches_glob;
use crate::ids::{parse_id, ParsedId};
use crate::index_model::{base_name, dir_of, is_test_file, IndexModel};
use crate::languages::code_language_name;
use crate::levels::{zoom_trail, ZoomLevel};
use crate::model::{ExplainerModel, STACK_OVERFLOW_MESSAGE};
use crate::schema::{ChangeHunk, ChangeRecord, ChangeStatus, ChangedFile, ElementId, FilePath};
use crate::string_enum;
use crate::util::{arr, cmp, js_integer, js_slice, js_truthy, str_field, utf16_len};
use crate::Error;

string_enum! {
    /// `LiveStatus.schema`.
    pub enum LiveSchema {
        V1 = "xpl-live@1",
    }
}

string_enum! {
    /// `LiveStatus.state`.
    pub enum LiveState {
        Watching = "watching",
        Building = "building",
        Failed = "failed",
    }
}

string_enum! {
    /// `LiveStatus.base.how`.
    pub enum LiveBaseHow {
        Since = "since",
        MergeBase = "merge-base",
        Start = "start",
    }
}

string_enum! {
    /// `LiveStatus.explanation.backend`.
    pub enum LiveBackend {
        None = "none",
        Claude = "claude",
    }
}

string_enum! {
    /// `LiveStatus.explanation.state`.
    pub enum LiveExplanationState {
        Off = "off",
        Idle = "idle",
        Running = "running",
        Failed = "failed",
    }
}

/// `LiveStatus.base`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveBase {
    pub rev: String,
    pub sha: String,
    pub how: LiveBaseHow,
}

/// `LiveStatus.change`, and `LiveSummary.totals`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTotals {
    pub files: i64,
    pub added: i64,
    pub removed: i64,
}

/// `LiveStatus.explanation`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveExplanation {
    /// `none`: nothing is spawned (the user's own agent writes, `reference/live.md`); `claude`: the installed CLI.
    pub backend: LiveBackend,
    /// `off` with backend none; `idle` between runs; `running` while one runs; `failed` after a run that failed.
    pub state: LiveExplanationState,
    /// When a run of this process last applied an explanation (ISO time); `None` (`null`) otherwise.
    pub explained_at: Option<String>,
    /// The code moved since the explanation was written: the index commit differs from the one of the last applied
    /// explanation (this process's run, else the `provenance.commit` of `tour:live`). False without a change.
    pub stale: bool,
    /// Why the last run failed; `None` (`null`) otherwise.
    pub error: Option<String>,
}

/// The status `xpl live` reports. A `None` here is written as `null`, never left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveStatus {
    pub schema: LiveSchema,
    /// The guide `xpl live` keeps (its name: `live` by default).
    pub guide: String,
    /// `building`: an edit settled and a cycle runs (index, move the guide, record the change, draft); `watching`: the
    /// last cycle finished and the guide matches the code; `failed`: the last cycle failed, the guide keeps the last
    /// good state, and the next edit tries again.
    pub state: LiveState,
    /// When the guide last matched the code (ISO time); `None` before the first cycle finished.
    pub updated_at: Option<String>,
    /// The commit id of the index the guide is on (`wt-35af5f4417` for a working tree); `None` before the first cycle.
    pub index: Option<String>,
    /// What the change is measured from. `rev` is what chose it: the `--since` revision, the default branch whose merge
    /// base it is (`origin/main`), or `HEAD` at the first start. `None` outside git or before the first commit.
    pub base: Option<LiveBase>,
    /// The recorded change (`explainer.change`) in numbers; `None` when the code is the code of the base.
    pub change: Option<LiveTotals>,
    pub explanation: LiveExplanation,
    /// Why the last cycle failed (with `state: "failed"`); `None` otherwise.
    pub error: Option<String>,
}

/// The tour the live agent writes and refreshes: what the change does to the architecture, part by part.
pub const LIVE_TOUR_ID: &str = "tour:live";

/// The design level of a live guide (ARCHITECTURE §6 "Live"): a stored graph view of the design concepts the change
/// touches, boxes `grp:design-<slug>` whose `members` are the files and folders that do each job. It is a second
/// lens on the level under the system map (`design_level`), never opened by a box.
pub const DESIGN_VIEW_ID: &str = "view:design";
pub const DESIGN_PREFIX: &str = "grp:design-";
pub fn is_design_box(id: &str) -> bool {
    id.starts_with(DESIGN_PREFIX)
}
/// The `tour:live` step of a design box: `grp:design-retry` -> `design-retry`.
pub fn design_step_id(r#box: &str) -> String {
    format!(
        "design-{}",
        js_slice(r#box, utf16_len(DESIGN_PREFIX) as i64, None)
    )
}

/// How deep boxes may be nested (members in members, maps opened by boxes) before `held_files` gives up with
/// the error TypeScript gives when its stack is full (PORTING.md, Decision 7).
const MAX_DEPTH: usize = 1000;

/// The most entries a `Set` of V8 holds. TypeScript collects changed lines in sets, one line at a time, so a
/// hunk or a range of more lines than this ends in its `RangeError`. Here the lines are counted, not held.
const SET_MAX: f64 = 16_777_216.0;

fn set_overflow() -> Error {
    Error::new("Set maximum size exceeded")
}

fn stack_overflow() -> Error {
    Error::new(STACK_OVERFLOW_MESSAGE)
}

/// `model.node(id)` throws in TypeScript for a group whose parents run in a loop, and with it `opensView`,
/// `zoomTrail` and `model.label`.
fn not_looping(model: &ExplainerModel<'_>, id: &str) -> Result<(), Error> {
    if model.looping_groups().contains(&id) {
        return Err(stack_overflow());
    }
    Ok(())
}

/// `opensView(model, id)`.
fn opens_view<'a>(model: &ExplainerModel<'a>, id: &str) -> Result<Option<&'a Value>, Error> {
    not_looping(model, id)?;
    Ok(crate::levels::opens_view(model, id))
}

/// `zoomTrail(model, viewId)`. TypeScript looks up the boxes of the graph views in order until one opens the
/// view, so a looping group is its error only when the search reaches it.
fn trail<'a>(model: &ExplainerModel<'a>, view_id: &str) -> Result<Vec<ZoomLevel<'a>>, Error> {
    if model.looping_groups().is_empty() {
        return Ok(zoom_trail(model, view_id));
    }
    let parent_level = |view_id: &str| -> Result<Option<ZoomLevel<'a>>, Error> {
        for view in model.views() {
            if str_field(view, "type") != Some("graph") || str_field(view, "id") == Some(view_id) {
                continue;
            }
            for id in arr(view.get("include")).iter().filter_map(Value::as_str) {
                not_looping(model, id)?;
                if model
                    .node(id)
                    .is_some_and(|node| node.opens() == Some(view_id))
                {
                    return Ok(Some(ZoomLevel {
                        view,
                        r#box: id.to_string(),
                    }));
                }
            }
        }
        Ok(None)
    };
    let mut out: Vec<ZoomLevel<'a>> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::from([view_id]);
    let mut level = parent_level(view_id)?;
    while let Some(found) = level {
        let Some(id) = str_field(found.view, "id") else {
            break;
        };
        if !seen.insert(id) {
            break;
        }
        out.insert(0, found);
        level = parent_level(id)?;
    }
    Ok(out)
}

/// `model.label(id)`.
fn label(model: &ExplainerModel<'_>, id: &str) -> Result<String, Error> {
    not_looping(model, id)?;
    Ok(model.label(id))
}

/// `Cannot read properties of null (reading '<key>')`: what TypeScript throws when it reads `key` of `null`.
fn null_read(key: &str) -> Error {
    Error::new(format!("Cannot read properties of null (reading '{key}')"))
}

// ─── The change across the levels ──────────────────────────────────────────────────────────────

string_enum! {
    /// `BoxChange.status`.
    pub enum BoxChangeStatus {
        New = "new",
        Changed = "changed",
        Inside = "inside",
        Removed = "removed",
    }
}

/// `BoxChange.files`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxChangeFiles {
    pub added: Vec<FilePath>,
    pub changed: Vec<FilePath>,
    pub removed: Vec<FilePath>,
}

/// `BoxChange.lines`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxChangeLines {
    pub added: i64,
    pub removed: i64,
}

/// What a change did to a box. `new`: everything it holds was added (a new file, a new folder, a function whose
/// every line is new); `changed`: its own code changed (a file, a symbol); `inside`: it holds changed code without
/// being new (a part, a service: the change is in there); `removed`: code the change deleted (`removed_boxes`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxChange {
    pub status: BoxChangeStatus,
    /// The changed files it holds, by what happened to them (a rename counts as changed).
    pub files: BoxChangeFiles,
    /// Lines added and removed in them, from the hunks.
    pub lines: BoxChangeLines,
}

string_enum! {
    /// `RemovedBox.kind`.
    pub enum RemovedBoxKind {
        File = "file",
        Dir = "dir",
    }
}

/// A deleted file, or a folder of them, on the map of the folder that held it: it has no box any more.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedBox {
    /// `removed:<path>`: not an element id; the viewer draws it and opens its code from the base.
    pub id: String,
    pub path: FilePath,
    pub kind: RemovedBoxKind,
    /// Its name: `legacy.ts`, `old`.
    pub label: String,
    pub change: BoxChange,
}

/// The id of the removed box of a deleted file or folder.
pub fn removed_id(path: &str) -> String {
    format!("removed:{path}")
}

/// One changed file, as the functions of this module read it from the stored record (Rust only).
struct Changed<'a> {
    path: &'a str,
    /// `""` when it is not text: it equals none of the statuses then, as in TypeScript.
    status: &'a str,
    /// A truthy `oldPath` that is text.
    old_path: Option<&'a str>,
    /// The hunks with four whole numbers, up to the first `null` among them.
    hunks: Vec<ChangeHunk>,
    /// A hunk is `null`: TypeScript throws when it reads it.
    null_hunk: bool,
}

impl Changed<'_> {
    fn added(&self) -> bool {
        self.status == "added"
    }
    fn deleted(&self) -> bool {
        self.status == "deleted"
    }
}

/// The hunks of a file entry, read as `Changed` holds them.
fn read_hunks(file: &Value) -> (Vec<ChangeHunk>, bool) {
    let mut hunks = Vec::new();
    for hunk in arr(file.get("hunks")) {
        if hunk.is_null() {
            return (hunks, true);
        }
        let number = |key: &str| hunk.get(key).and_then(js_integer);
        if let (Some(old_start), Some(old_lines), Some(new_start), Some(new_lines)) = (
            number("oldStart"),
            number("oldLines"),
            number("newStart"),
            number("newLines"),
        ) {
            hunks.push(ChangeHunk {
                old_start,
                old_lines,
                new_start,
                new_lines,
            });
        }
    }
    (hunks, false)
}

/// TypeScript's `files(change)`: the entries of `change.files` that are objects with a `path` that is text.
fn files(change: &Value) -> Result<Vec<Changed<'_>>, Error> {
    if change.is_null() {
        return Err(null_read("files"));
    }
    Ok(arr(change.get("files"))
        .iter()
        .filter_map(|file| {
            let path = str_field(file, "path")?;
            let (hunks, null_hunk) = read_hunks(file);
            Some(Changed {
                path,
                status: str_field(file, "status").unwrap_or(""),
                old_path: str_field(file, "oldPath").filter(|path| !path.is_empty()),
                hunks,
                null_hunk,
            })
        })
        .collect())
}

/// `linesOf(file)`: the lines its hunks add and remove.
fn lines_of(file: &Changed<'_>) -> Result<BoxChangeLines, Error> {
    if file.null_hunk {
        return Err(null_read("newLines"));
    }
    Ok(BoxChangeLines {
        added: file.hunks.iter().map(|h| h.new_lines).sum(),
        removed: file.hunks.iter().map(|h| h.old_lines).sum(),
    })
}

/// `changeStatusOfRange(file, range)` on a file as this module reads it. `start` and `end` are the lines of
/// the range as JavaScript's arithmetic reads them (`line_number`): with a `NaN` every comparison is false,
/// as in TypeScript.
fn status_of_range(
    file: &Changed<'_>,
    start: f64,
    end: f64,
) -> Result<Option<SymbolChange>, Error> {
    if file.deleted() {
        return Ok(None);
    }
    if file.added() {
        return Ok(Some(SymbolChange::New));
    }
    // The lines TypeScript adds to a set one by one, as runs of whole steps from a first line: nothing is
    // built line by line here, so a range or a hunk of a billion lines costs nothing.
    let mut added: Vec<(f64, f64)> = Vec::new();
    let mut at_most = 0.0;
    let mut touched = false;
    for hunk in &file.hunks {
        let new_start = hunk.new_start as f64;
        if hunk.new_lines == 0 {
            if new_start >= start && new_start < end {
                touched = true;
            }
            continue;
        }
        // `Math.max` and `Math.min` give `NaN` when one side is
        let from = if start.is_nan() {
            f64::NAN
        } else {
            start.max(new_start)
        };
        let last = (hunk.new_start.saturating_add(hunk.new_lines) - 1) as f64;
        let to = if end.is_nan() {
            f64::NAN
        } else {
            end.min(last)
        };
        if from > to {
            continue;
        }
        touched = true;
        if hunk.old_lines > 0 {
            return Ok(Some(SymbolChange::Changed));
        }
        // with a `NaN` the loop over the lines does not run
        if from <= to {
            let steps = (to - from).floor();
            added.push((from, steps));
            at_most += steps + 1.0;
            if at_most > SET_MAX && distinct_lines(&added) > SET_MAX {
                return Err(set_overflow());
            }
        }
    }
    if file.null_hunk {
        return Err(null_read("newLines"));
    }
    if distinct_lines(&added) == end - start + 1.0 {
        return Ok(Some(SymbolChange::New));
    }
    Ok(touched.then_some(SymbolChange::Changed))
}

/// How many different numbers the runs hold: each is a first line and the number of whole steps after it.
fn distinct_lines(runs: &[(f64, f64)]) -> f64 {
    // lines of two runs are the same only when the runs start a whole number of steps apart
    let mut runs = runs.to_vec();
    runs.sort_by(|a, b| (a.0.fract().total_cmp(&b.0.fract())).then(a.0.total_cmp(&b.0)));
    let mut count = 0.0;
    let mut covered: Option<(f64, f64)> = None;
    for (from, steps) in runs {
        let to = from + steps;
        match covered {
            Some((phase, end)) if phase == from.fract() => {
                if to > end {
                    count += if from > end { steps + 1.0 } else { to - end };
                    covered = Some((phase, to));
                }
            }
            _ => {
                count += steps + 1.0;
                covered = Some((from.fract(), to));
            }
        }
    }
    count
}

/// A line of a cached range as JavaScript's arithmetic reads it: a number is itself, `null` and `false` are
/// 0, `true` is 1, and a line that is missing is `NaN`. Text, a list and an object are `NaN` too (TypeScript
/// converts them: `"3"` is 3).
fn line_number(range: &Value, key: &str) -> f64 {
    match range.get(key) {
        Some(Value::Number(line)) => line.as_f64().unwrap_or(f64::NAN),
        Some(Value::Null | Value::Bool(false)) => 0.0,
        Some(Value::Bool(true)) => 1.0,
        _ => f64::NAN,
    }
}

/// `summed(status, held)`: `held` are places in `all`.
fn summed(
    status: BoxChangeStatus,
    all: &[Changed<'_>],
    held: impl IntoIterator<Item = usize>,
) -> Result<BoxChange, Error> {
    let mut out = BoxChange {
        status,
        files: BoxChangeFiles::default(),
        lines: BoxChangeLines::default(),
    };
    for at in held {
        let file = &all[at];
        let list = if file.added() {
            &mut out.files.added
        } else if file.deleted() {
            &mut out.files.removed
        } else {
            &mut out.files.changed
        };
        list.push(file.path.to_string());
        let lines = lines_of(file)?;
        out.lines.added += lines.added;
        out.lines.removed += lines.removed;
    }
    Ok(out)
}

/// The changed files a box holds: a file its own, a symbol the files whose hunks touch its lines, a folder the
/// files under it (deleted ones by their path), a group its members' and the code its own anchors point at, and any
/// box that opens a map the files of that map's boxes, so a change deep in a file reaches the part and the service
/// above it.
///
/// The files are places in `all`, in the order TypeScript's set holds them.
fn held_files(
    model: &ExplainerModel<'_>,
    all: &[Changed<'_>],
    id: &str,
    seen: &mut HashSet<String>,
    depth: usize,
) -> Result<IndexSet<usize>, Error> {
    let mut out: IndexSet<usize> = IndexSet::new();
    if seen.contains(id) {
        return Ok(out);
    }
    if depth > MAX_DEPTH {
        return Err(stack_overflow());
    }
    seen.insert(id.to_string());
    match parse_id(id) {
        ParsedId::Repo => {
            out.extend(0..all.len());
            return Ok(out);
        }
        ParsedId::File { path } => {
            out.extend((0..all.len()).filter(|at| all[*at].path == path));
        }
        ParsedId::Dir { path } => {
            let under = format!("{path}/");
            out.extend((0..all.len()).filter(|at| all[*at].path.starts_with(&under)));
        }
        ParsedId::Symbol {
            symbol_id, file, ..
        } => {
            let sym = model.index.symbol(symbol_id);
            for (at, changed) in all.iter().enumerate() {
                let Some(sym) = sym else { continue };
                if changed.path == file
                    && status_of_range(
                        changed,
                        sym.range.start_line as f64,
                        sym.range.end_line as f64,
                    )?
                    .is_some()
                {
                    out.insert(at);
                }
            }
        }
        ParsedId::Group { .. } => {
            for member in model.members(id) {
                out.extend(held_files(model, all, member, seen, depth + 1)?);
            }
            not_looping(model, id)?;
            let anchors = model.node(id).map_or(&[][..], |node| node.anchors());
            for anchor in anchors {
                if !anchor.is_object() {
                    continue;
                }
                let anchored = |changed: &Changed<'_>| {
                    anchor.get("file").and_then(Value::as_str) == Some(changed.path)
                };
                // code the box held before the change that the change deleted (moved without `git mv`, or gone)
                if str_field(anchor, "at") == Some("base") {
                    out.extend(
                        (0..all.len()).filter(|at| anchored(&all[*at]) && all[*at].deleted()),
                    );
                    continue;
                }
                // `anchor.resolved?.range`
                let range = match anchor.get("resolved") {
                    None | Some(Value::Null) => None,
                    Some(resolved) => resolved.get("range"),
                };
                for (at, changed) in all.iter().enumerate() {
                    if !anchored(changed) {
                        continue;
                    }
                    let holds = match range.filter(|range| js_truthy(Some(range))) {
                        None => true,
                        Some(range) => status_of_range(
                            changed,
                            line_number(range, "startLine"),
                            line_number(range, "endLine"),
                        )?
                        .is_some(),
                    };
                    if holds {
                        out.insert(at);
                    }
                }
            }
        }
        _ => return Ok(out),
    }
    if let Some(opened) = opens_view(model, id)?.filter(|view| is_graph(view)) {
        for inner in arr(opened.get("include")).iter().filter_map(Value::as_str) {
            out.extend(held_files(model, all, inner, seen, depth + 1)?);
        }
        // what the map no longer draws counts too: a deleted part is a change of the service
        for gone in deleted_on(model, all, opened)? {
            out.extend(gone.held);
        }
    }
    Ok(out)
}

/// `view.type === "graph"`.
fn is_graph(view: &Value) -> bool {
    str_field(view, "type") == Some("graph")
}

/// Whether a box is wholly new: a new file or symbol, a folder all of whose files are new, a group of new members.
fn wholly_new(
    model: &ExplainerModel<'_>,
    all: &[Changed<'_>],
    id: &str,
    held: &IndexSet<usize>,
    added: &HashSet<&str>,
) -> bool {
    match parse_id(id) {
        ParsedId::Dir { path } => {
            let under = model.index.files_under(path);
            !under.is_empty() && under.iter().all(|path| added.contains(path.as_str()))
        }
        ParsedId::Group { .. } => {
            let members = model.members(id);
            !members.is_empty()
                && members
                    .iter()
                    .all(|member| whole_status(model, member, added))
                && held.iter().all(|at| all[*at].added())
        }
        _ => false,
    }
}

/// `wholeStatus(model, id, added) === "new"`.
fn whole_status(model: &ExplainerModel<'_>, id: &str, added: &HashSet<&str>) -> bool {
    match parse_id(id) {
        ParsedId::File { path } => added.contains(path),
        ParsedId::Dir { path } => {
            let under = model.index.files_under(path);
            !under.is_empty() && under.iter().all(|path| added.contains(path.as_str()))
        }
        _ => false,
    }
}

/// What the change did to each of `ids` that it touched (absent: untouched). A file or a symbol says what happened
/// to its own code; anything else that holds changed files (a folder, a group, a box that opens a map) is `new` when
/// all of it is new, else `inside`, with the counts of what it holds. Lifting goes down through `members` and `opens`,
/// so the service box on the system map counts every changed file of its parts.
///
/// `change` is the stored record (`explainer.get("change")`). The map keeps the order of `ids`, as
/// TypeScript's `Map` does.
pub fn lift_change<I>(
    model: &ExplainerModel<'_>,
    change: &Value,
    ids: I,
) -> Result<IndexMap<ElementId, BoxChange>, Error>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    lift(model, &files(change)?, ids)
}

/// `liftChange` over the files already read.
fn lift<I>(
    model: &ExplainerModel<'_>,
    all: &[Changed<'_>],
    ids: I,
) -> Result<IndexMap<ElementId, BoxChange>, Error>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let added: HashSet<&str> = all
        .iter()
        .filter(|file| file.added())
        .map(|file| file.path)
        .collect();
    let mut out: IndexMap<ElementId, BoxChange> = IndexMap::new();
    for id in ids {
        let id = id.as_ref();
        let held = held_files(model, all, id, &mut HashSet::new(), 0)?;
        let Some(own) = held.first().map(|at| &all[*at]) else {
            continue;
        };
        let status = match parse_id(id) {
            ParsedId::File { .. } => {
                if own.deleted() {
                    continue;
                }
                if own.added() {
                    BoxChangeStatus::New
                } else {
                    BoxChangeStatus::Changed
                }
            }
            ParsedId::Symbol { symbol_id, .. } => {
                let status = match model.index.symbol(symbol_id) {
                    Some(sym) => status_of_range(
                        own,
                        sym.range.start_line as f64,
                        sym.range.end_line as f64,
                    )?,
                    None => None,
                };
                if status == Some(SymbolChange::New) {
                    BoxChangeStatus::New
                } else {
                    BoxChangeStatus::Changed
                }
            }
            ParsedId::Group { .. }
                if model.members(id).is_empty() && held.iter().all(|at| all[*at].deleted()) =>
            {
                // a box of only code the change deleted (a design box whose files are gone)
                BoxChangeStatus::Removed
            }
            _ => {
                if wholly_new(model, all, id, &held, &added) {
                    BoxChangeStatus::New
                } else {
                    BoxChangeStatus::Inside
                }
            }
        };
        out.insert(id.to_string(), summed(status, all, held)?);
    }
    Ok(out)
}

/// The parent folder of each file and folder box of a view: the folders whose deleted files belong on it.
fn view_folders(view: &Value) -> Result<HashSet<&str>, Error> {
    if view.is_null() {
        return Err(null_read("include"));
    }
    let mut out = HashSet::new();
    for id in arr(view.get("include")).iter().filter_map(Value::as_str) {
        match parse_id(id) {
            ParsedId::File { path } | ParsedId::Dir { path } => {
                out.insert(dir_of(path));
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The deleted files and folders a graph view would draw if they still existed: a deleted file whose folder is
/// the folder the view's file and folder boxes are in, or, for a whole folder that is gone, that folder as one
/// box. A deleted file inside a folder that is still a box of the view is counted on that box (`lift_change`),
/// never drawn twice. Files the view's `excludeFiles` leaves out are left out. Sorted by path.
pub fn removed_boxes(
    model: &ExplainerModel<'_>,
    change: &Value,
    view: &Value,
) -> Result<Vec<RemovedBox>, Error> {
    let all = files(change)?;
    removed(model, &all, view)
}

/// `removedBoxes` over the files already read.
fn removed(
    model: &ExplainerModel<'_>,
    all: &[Changed<'_>],
    view: &Value,
) -> Result<Vec<RemovedBox>, Error> {
    deleted_on(model, all, view)?
        .into_iter()
        .map(|gone| {
            Ok(RemovedBox {
                id: removed_id(&gone.path),
                label: base_name(&gone.path).to_string(),
                kind: gone.kind,
                change: summed(BoxChangeStatus::Removed, all, gone.held)?,
                path: gone.path,
            })
        })
        .collect()
}

/// What `deletedOn` returns for one deleted file or folder; `held` are places in `all`.
struct Gone {
    path: FilePath,
    kind: RemovedBoxKind,
    held: Vec<usize>,
}

/// `matchesAnyGlob(path, exclude)` for the raw `excludeFiles` of a view: an entry that is no text is the
/// `TypeError` TypeScript throws when it reaches it.
fn excluded(path: &str, exclude: &[Value]) -> Result<bool, Error> {
    for pattern in exclude {
        match pattern {
            Value::String(pattern) => {
                if matches_glob(path, pattern) {
                    return Ok(true);
                }
            }
            Value::Null => return Err(null_read("length")),
            Value::Array(_) => {}
            // it reads as a pattern without characters, which only the empty path matches
            _ if path.is_empty() => return Ok(true),
            _ => return Err(Error::new("pattern.includes is not a function")),
        }
    }
    Ok(false)
}

fn deleted_on(
    model: &ExplainerModel<'_>,
    all: &[Changed<'_>],
    view: &Value,
) -> Result<Vec<Gone>, Error> {
    let folders = view_folders(view)?;
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    let exclude = arr(view.get("excludeFiles"));
    let mut by_path: IndexMap<&str, (RemovedBoxKind, Vec<usize>)> = IndexMap::new();
    for (at, file) in all.iter().enumerate() {
        if !file.deleted() || excluded(file.path, exclude)? {
            continue;
        }
        if folders.contains(dir_of(file.path)) {
            by_path.insert(file.path, (RemovedBoxKind::File, vec![at]));
            continue;
        }
        // the folder right under one of the view's folders, when nothing of it is left
        let mut dir = dir_of(file.path);
        while !dir.is_empty() {
            if !folders.contains(dir_of(dir)) {
                dir = dir_of(dir);
                continue;
            }
            if !model.index.has_directory(dir) {
                by_path
                    .entry(dir)
                    .or_insert_with(|| (RemovedBoxKind::Dir, Vec::new()))
                    .1
                    .push(at);
            }
            break;
        }
    }
    let mut found: Vec<Gone> = by_path
        .into_iter()
        .map(|(path, (kind, held))| Gone {
            path: path.to_string(),
            kind,
            held,
        })
        .collect();
    found.sort_by(|a, b| cmp(&a.path, &b.path));
    Ok(found)
}

/// The words a box shows for what the change did to it: "New", "Changed", "Removed", "2 changed · 1 new".
pub fn box_change_words(change: &BoxChange) -> String {
    match change.status {
        BoxChangeStatus::New => "New".to_string(),
        BoxChangeStatus::Changed => "Changed".to_string(),
        BoxChangeStatus::Removed => "Removed".to_string(),
        BoxChangeStatus::Inside => {
            let BoxChangeFiles {
                added,
                changed,
                removed,
            } = &change.files;
            let words: Vec<String> = [
                (changed.len(), "changed"),
                (added.len(), "new"),
                (removed.len(), "removed"),
            ]
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, word)| format!("{count} {word}"))
            .collect();
            if words.is_empty() {
                "Changed".to_string()
            } else {
                words.join(" · ")
            }
        }
    }
}

// ─── What changed, part by part ────────────────────────────────────────────────────────────────

/// `LiveFile.box`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveFileBox {
    pub id: String,
    pub view: String,
}

/// One entry of `LiveFile.symbols`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSymbol {
    pub name: String,
    pub status: SymbolChange,
}

/// A changed file in the "What changed" list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveFile {
    pub path: FilePath,
    pub status: ChangeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<FilePath>,
    pub added: i64,
    pub removed: i64,
    /// Where its box is: the deepest map that draws it (a removed box for a deleted file); absent when none does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#box: Option<LiveFileBox>,
    /// The functions, methods, classes and other symbols the change touched in it, in line order.
    pub symbols: Vec<LiveSymbol>,
}

/// A part of the project (a box of the level under the system map) that the change touched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LivePart {
    /// The part's box (`dir:`, `file:`), or a `removed:` box.
    pub id: String,
    /// The view it is a box of.
    pub view: String,
    pub label: String,
    pub change: BoxChange,
    /// The note of its `tour:live` step (`part-<path slug>`), when the explanation has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub files: Vec<LiveFile>,
}

/// A design box of `view:design` that the change touched, in "What changed".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDesignBox {
    pub id: ElementId,
    pub label: String,
    pub change: BoxChange,
    /// The note of its `tour:live` step (`design-<slug>`), when the explanation has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub files: Vec<LiveFile>,
}

/// `LiveSummary.design`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveDesign {
    pub view: String,
    pub boxes: Vec<LiveDesignBox>,
    pub outside: Vec<LiveFile>,
}

/// The "What changed" list. TypeScript builds the object with `design` first, so it is the first field here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSummary {
    /// With a design level: its changed boxes in the order of the view, and the changed files in none of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<LiveDesign>,
    pub totals: LiveTotals,
    /// The changed parts, in the order of their view.
    pub parts: Vec<LivePart>,
    /// Changed files no part holds (tests, settings, files outside the maps).
    pub elsewhere: Vec<LiveFile>,
}

/// The slug of a path in ids that name it (`view:map-src-store`, step `part-src-store`).
pub fn path_slug(path: &str) -> String {
    // `.replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "")`: every run of other characters is one dash,
    // and no dash stays at an end
    let mut out = String::new();
    let mut gap = false;
    for ch in path.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(ch);
        } else {
            gap = true;
        }
    }
    out
}

/// The top map of a guide: `view:system`, else the first graph view no box opens (the design level aside).
fn top_view<'a>(model: &ExplainerModel<'a>) -> Result<Option<&'a Value>, Error> {
    if let Some(system) = model.view("view:system").filter(|view| is_graph(view)) {
        return Ok(Some(system));
    }
    for view in model.views() {
        // a view the model lists has an id that is text
        let Some(id) = str_field(view, "id") else {
            continue;
        };
        if is_graph(view) && id != DESIGN_VIEW_ID && trail(model, id)?.is_empty() {
            return Ok(Some(view));
        }
    }
    Ok(None)
}

/// The views of the parts: the maps the boxes of the top map open (`view:system` -> `view:overview`). The top map
/// is `view:system`, else the first graph view no box opens. A guide whose top map opens nothing has its parts on
/// the top map itself.
pub fn part_views<'a>(model: &ExplainerModel<'a>) -> Result<Vec<&'a Value>, Error> {
    let Some(top) = top_view(model)? else {
        return Ok(Vec::new());
    };
    let mut out: Vec<&'a Value> = Vec::new();
    for id in arr(top.get("include")).iter().filter_map(Value::as_str) {
        if let Some(opened) = opens_view(model, id)?.filter(|view| is_graph(view)) {
            if !out.iter().any(|known| std::ptr::eq(*known, opened)) {
                out.push(opened);
            }
        }
    }
    Ok(if out.is_empty() { vec![top] } else { out })
}

/// `Array.isArray(tour?.steps) ? tour.steps : []`.
fn steps_of(tour: Option<&Value>) -> &[Value] {
    arr(tour.and_then(|tour| tour.get("steps")))
}

/// `steps.find((s) => s.id === id)`.
fn step_with_id<'t>(steps: &'t [Value], id: &str) -> Result<Option<&'t Value>, Error> {
    for step in steps {
        if step.is_null() {
            return Err(null_read("id"));
        }
        if str_field(step, "id") == Some(id) {
            return Ok(Some(step));
        }
    }
    Ok(None)
}

/// TypeScript's `partNote(tour, path, id)`.
fn part_note<'t>(
    tour: Option<&'t Value>,
    path: &str,
    id: &str,
) -> Result<Option<&'t Value>, Error> {
    let steps = steps_of(tour);
    if let Some(found) = step_with_id(steps, &format!("part-{}", path_slug(path)))? {
        return Ok(Some(found));
    }
    for step in steps {
        // `s.id.startsWith("part-")`
        let step_id = match step.get("id") {
            Some(Value::String(step_id)) => step_id,
            None => {
                return Err(Error::new(
                    "Cannot read properties of undefined (reading 'startsWith')",
                ))
            }
            Some(Value::Null) => return Err(null_read("startsWith")),
            Some(_) => return Err(Error::new("s.id.startsWith is not a function")),
        };
        if step_id.starts_with("part-")
            && arr(step.get("focus"))
                .iter()
                .any(|focus| focus.as_str() == Some(id))
        {
            return Ok(Some(step));
        }
    }
    Ok(None)
}

/// `...(step?.note ? { note: step.note, stepId: step.id } : {})`.
fn note_of(step: Option<&Value>) -> (Option<String>, Option<String>) {
    let Some(step) = step else {
        return (None, None);
    };
    match str_field(step, "note").filter(|note| !note.is_empty()) {
        Some(note) => (
            Some(note.to_string()),
            str_field(step, "id").map(str::to_string),
        ),
        None => (None, None),
    }
}

/// The record `analyzeChange` gets. TypeScript reads `path` of every entry of `change.files` first and then the
/// hunks of each, so a `null` among the entries, or among the hunks of one, is its `TypeError`, and a file with
/// more new lines than a set holds is its `RangeError` (`analyze_change` is not asked about such a file: it
/// would build the lines one by one).
fn typed_change(change: &Value, index: &IndexModel) -> Result<ChangeRecord, Error> {
    let entries = arr(change.get("files"));
    if entries.iter().any(Value::is_null) {
        return Err(null_read("path"));
    }
    let mut files = Vec::new();
    for entry in entries {
        let (hunks, null_hunk) = read_hunks(entry);
        if null_hunk {
            return Err(null_read("newLines"));
        }
        // an entry without a path that is text is in no index: the analysis says nothing about it
        let Some(path) = str_field(entry, "path") else {
            continue;
        };
        // the analysis holds every new line of a file of the index in one set
        if str_field(entry, "status") != Some("deleted") && index.has_file(path) {
            let runs: Vec<(f64, f64)> = hunks
                .iter()
                .filter(|hunk| hunk.new_lines > 0)
                .map(|hunk| (hunk.new_start as f64, (hunk.new_lines - 1) as f64))
                .collect();
            let at_most: f64 = runs.iter().map(|(_, steps)| steps + 1.0).sum();
            if at_most > SET_MAX && distinct_lines(&runs) > SET_MAX {
                return Err(set_overflow());
            }
        }
        files.push(ChangedFile {
            path: path.to_string(),
            status: status_of(str_field(entry, "status").unwrap_or("")),
            old_path: str_field(entry, "oldPath").map(str::to_string),
            hunks,
            excluded: None,
        });
    }
    Ok(ChangeRecord {
        base: str_field(change, "base").unwrap_or("").to_string(),
        head: str_field(change, "head").unwrap_or("").to_string(),
        worktree: None,
        files,
    })
}

/// A status as a typed answer holds it: what is none of the four reads as `modified`.
fn status_of(status: &str) -> ChangeStatus {
    ChangeStatus::parse(status).unwrap_or(ChangeStatus::Modified)
}

/// The "What changed" list of a live page: the totals, then each changed part of the level under the system map
/// (removed ones too) with its changed files, each with the symbols it touched and where its box is, and the note of
/// the part's step in `tour` (`tour:live`) when there is one. Files no part holds come last.
///
/// `change` is the stored record and `tour` the stored tour (`model.tour(LIVE_TOUR_ID)`).
pub fn live_summary(
    model: &ExplainerModel<'_>,
    change: &Value,
    tour: Option<&Value>,
    get_text: Option<&GetText<'_>>,
) -> Result<LiveSummary, Error> {
    let all = files(change)?;
    let analysis = analyze_change(&typed_change(change, model.index)?, model.index, get_text);
    let mut symbols: HashMap<&str, Vec<LiveSymbol>> = HashMap::new();
    let touched = analysis
        .symbols
        .iter()
        .map(|sym| (&sym.file, &sym.symbol_id, sym.status))
        .chain(
            analysis
                .test_symbols
                .iter()
                .map(|sym| (&sym.file, &sym.symbol_id, sym.status)),
        );
    for (file, symbol_id, status) in touched {
        // `sym.symbolId.slice(sym.symbolId.indexOf("#") + 1)`
        let name = symbol_id
            .split_once('#')
            .map_or(symbol_id.as_str(), |(_, name)| name);
        symbols.entry(file.as_str()).or_default().push(LiveSymbol {
            name: name.to_string(),
            status,
        });
    }

    // where each changed file is drawn: the deepest map with its box
    let graphs: Vec<(&str, &Value)> = model
        .views()
        .iter()
        .filter(|view| is_graph(view))
        .filter_map(|view| Some((str_field(view, "id")?, *view)))
        .collect();
    let mut depth: HashMap<&str, usize> = HashMap::new();
    for (id, _) in &graphs {
        depth.insert(id, trail(model, id)?.len());
    }
    struct Place<'p> {
        id: String,
        view: &'p str,
        depth: usize,
    }
    let mut r#where: HashMap<&str, Place<'_>> = HashMap::new();
    for (view_id, view) in &graphs {
        let d = depth.get(view_id).copied().unwrap_or(0);
        let mut place = |path, id: String| {
            if r#where.get(path).is_none_or(|known| d > known.depth) {
                r#where.insert(
                    path,
                    Place {
                        id,
                        view: view_id,
                        depth: d,
                    },
                );
            }
        };
        let include: HashSet<&str> = arr(view.get("include"))
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for file in &all {
            let id = format!("file:{}", file.path);
            if include.contains(id.as_str()) {
                place(file.path, id);
            }
        }
        for gone in deleted_on(model, &all, view)? {
            // `removedBoxes` sums the lines of every box before any is placed
            for at in &gone.held {
                lines_of(&all[*at])?;
            }
            if gone.kind == RemovedBoxKind::File {
                // the box of a deleted file holds that file: its path is the path of the entry
                place(all[gone.held[0]].path, removed_id(&gone.path));
            }
        }
    }
    let file_row = |file: &Changed<'_>| -> Result<LiveFile, Error> {
        let lines = lines_of(file)?;
        Ok(LiveFile {
            path: file.path.to_string(),
            status: status_of(file.status),
            old_path: if file.status == "renamed" {
                file.old_path.map(str::to_string)
            } else {
                None
            },
            added: lines.added,
            removed: lines.removed,
            r#box: r#where.get(file.path).map(|place| LiveFileBox {
                id: place.id.clone(),
                view: place.view.to_string(),
            }),
            symbols: symbols.get(file.path).cloned().unwrap_or_default(),
        })
    };
    let rows_of = |paths: &dyn Fn(&str) -> bool| -> Result<Vec<LiveFile>, Error> {
        all.iter()
            .filter(|file| paths(file.path))
            .map(&file_row)
            .collect()
    };

    let mut parts: Vec<LivePart> = Vec::new();
    let mut held: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    for view in part_views(model)? {
        let view_id = str_field(view, "id").unwrap_or("");
        let include: Vec<&str> = arr(view.get("include"))
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| !seen.contains(*id))
            .collect();
        let lifted = lift(model, &all, &include)?;
        let mut rows: Vec<LivePart> = Vec::new();
        for id in &include {
            let Some(box_change) = lifted.get(*id) else {
                continue;
            };
            seen.insert(id.to_string());
            let path = match parse_id(id) {
                ParsedId::File { path } | ParsedId::Dir { path } => path,
                _ => id,
            };
            let (note, step_id) = note_of(part_note(tour, path, id)?);
            let mine = &box_change.files;
            rows.push(LivePart {
                id: id.to_string(),
                view: view_id.to_string(),
                label: label(model, id)?,
                change: box_change.clone(),
                note,
                step_id,
                files: rows_of(&|path| {
                    [&mine.changed, &mine.added, &mine.removed]
                        .iter()
                        .any(|list| list.iter().any(|held| held == path))
                })?,
            });
        }
        for r#box in removed(model, &all, view)? {
            if !seen.insert(r#box.id.clone()) {
                continue;
            }
            let (note, step_id) = note_of(part_note(tour, &r#box.path, &r#box.id)?);
            let files =
                rows_of(&|path| r#box.change.files.removed.iter().any(|gone| gone == path))?;
            rows.push(LivePart {
                id: r#box.id,
                view: view_id.to_string(),
                label: r#box.label,
                change: r#box.change,
                note,
                step_id,
                files,
            });
        }
        for row in &rows {
            held.extend(row.files.iter().map(|file| file.path.clone()));
        }
        parts.extend(rows);
    }
    let mut design: Option<LiveDesign> = None;
    if let Some(level) = design_level(model)? {
        let ids: Vec<&str> = arr(level.view.get("include"))
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| is_design_box(id))
            .collect();
        let lifted = lift(model, &all, &ids)?;
        let steps = steps_of(tour);
        let mut in_box: HashSet<&str> = HashSet::new();
        let mut boxes: Vec<LiveDesignBox> = Vec::new();
        for id in &ids {
            let Some(box_change) = lifted.get(*id) else {
                continue;
            };
            let mine: HashSet<&str> = [
                &box_change.files.changed,
                &box_change.files.added,
                &box_change.files.removed,
            ]
            .iter()
            .flat_map(|list| list.iter().map(String::as_str))
            .collect();
            in_box.extend(mine.iter().copied());
            let (note, step_id) = note_of(step_with_id(steps, &design_step_id(id))?);
            boxes.push(LiveDesignBox {
                id: id.to_string(),
                label: label(model, id)?,
                change: box_change.clone(),
                note,
                step_id,
                files: rows_of(&|path| mine.contains(path))?,
            });
        }
        design = Some(LiveDesign {
            view: str_field(level.view, "id").unwrap_or("").to_string(),
            boxes,
            outside: rows_of(&|path| !in_box.contains(path))?,
        });
    }
    let mut totals = LiveTotals {
        files: all.len() as i64,
        ..LiveTotals::default()
    };
    for file in &all {
        totals.added += lines_of(file)?.added;
    }
    for file in &all {
        totals.removed += lines_of(file)?.removed;
    }
    Ok(LiveSummary {
        design,
        totals,
        parts,
        elsewhere: rows_of(&|path| !held.contains(path))?,
    })
}

// ─── The design level ──────────────────────────────────────────────────────────────────────────

/// What `design_level` returns: the design view and the view it is a lens of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesignLevel<'a> {
    pub view: &'a Value,
    pub of: &'a Value,
}

/// The design level of a guide and the view it is a lens of: the map of the parts (`view:overview`) when the system
/// map has one service, else the system map itself (several programs, or parts drawn on it). `None` without a
/// graph view `view:design`.
pub fn design_level<'a>(model: &ExplainerModel<'a>) -> Result<Option<DesignLevel<'a>>, Error> {
    let view = model.view(DESIGN_VIEW_ID);
    let top = top_view(model)?;
    let (Some(view), Some(top)) = (view.filter(|view| is_graph(view)), top) else {
        return Ok(None);
    };
    let parts = part_views(model)?;
    let of = match parts.as_slice() {
        [only] if !std::ptr::eq(*only, view) => only,
        _ => top,
    };
    Ok(Some(DesignLevel { view, of }))
}

/// `zoom_trail` on a live page: the design level sits on the trail of the view it is a lens of.
pub fn live_trail<'a>(
    model: &ExplainerModel<'a>,
    view_id: &str,
) -> Result<Vec<ZoomLevel<'a>>, Error> {
    if view_id == DESIGN_VIEW_ID {
        if let Some(level) = design_level(model)? {
            // a view the model lists has an id that is text
            return trail(model, str_field(level.of, "id").unwrap_or(""));
        }
    }
    trail(model, view_id)
}

/// The files a design box holds now: its `file:` members and the files under its `dir:` members.
///
/// In the order TypeScript's `Set` holds them.
pub fn design_files(model: &ExplainerModel<'_>, r#box: &str) -> IndexSet<FilePath> {
    let mut out: IndexSet<FilePath> = IndexSet::new();
    for member in model.members(r#box) {
        match parse_id(member) {
            ParsedId::File { path } => {
                out.insert(path.to_string());
            }
            ParsedId::Dir { path } => {
                out.extend(model.index.files_under(path).iter().cloned());
            }
            _ => {}
        }
    }
    out
}

/// The source files the change added that no design box holds (not tests, and not what the level the design is a
/// lens of leaves out with `excludeFiles`): what the agent still has to place. Empty without a design level.
pub fn unassigned_files(model: &ExplainerModel<'_>) -> Result<Vec<FilePath>, Error> {
    let level = design_level(model)?;
    let change = model.explainer.get("change");
    let (Some(level), Some(change)) = (level, change.filter(|change| js_truthy(Some(change))))
    else {
        return Ok(Vec::new());
    };
    let mut held: HashSet<FilePath> = HashSet::new();
    // `for (const node of model.explainer.nodes) if (isDesignBox(node.id)) ...`
    let nodes = match model.explainer.get("nodes") {
        Some(Value::Array(nodes)) => nodes.as_slice(),
        // text is iterable: its characters have no `id`
        Some(Value::String(text)) if !text.is_empty() => {
            return Err(Error::new(
                "Cannot read properties of undefined (reading 'startsWith')",
            ))
        }
        Some(Value::String(_)) => &[],
        _ => return Err(Error::new("model.explainer.nodes is not iterable")),
    };
    for node in nodes {
        let id = match node {
            Value::Null => return Err(null_read("id")),
            node => match node.get("id") {
                Some(Value::String(id)) => id,
                None => {
                    return Err(Error::new(
                        "Cannot read properties of undefined (reading 'startsWith')",
                    ))
                }
                Some(Value::Null) => return Err(null_read("startsWith")),
                Some(_) => return Err(Error::new("id.startsWith is not a function")),
            },
        };
        if is_design_box(id) {
            held.extend(design_files(model, id));
        }
    }
    let exclude = arr(level.of.get("excludeFiles"));
    let mut out = Vec::new();
    for file in files(change)? {
        let code = model
            .index
            .file(file.path)
            .is_some_and(|indexed| code_language_name(indexed.language).is_some());
        if file.added()
            && code
            && !is_test_file(file.path)
            && !excluded(file.path, exclude)?
            && !held.contains(file.path)
        {
            out.push(file.path.to_string());
        }
    }
    Ok(out)
}
