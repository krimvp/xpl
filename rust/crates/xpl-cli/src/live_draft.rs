//! Port of `packages/cli/src/live-draft.ts`.
//!
//! The structure of the guide `xpl live` keeps, drafted from the index on every cycle with no LLM. Top-down:
//!
//! 1. `draft repo`: the system map (`view:system`: who uses the project, the project, what it relies on), whose
//!    service box `opens` the map of its parts (`view:overview`, or `view:<service>-inside` for each program).
//! 2. `draft map`: one map per folder (`view:map`, `view:map-<path>`) with a box per file. A part box of level 1
//!    that is a folder the map draws gets `opens` to that folder's map, so the reader zooms from the system to a
//!    part, to its files, to the code.
//!
//! `draft repo` makes new ids when it runs on a guide that has them, so it runs here on an empty copy of the guide
//! and its result is merged into what the guide has (`merge_repo_draft`): new boxes, arrows and views are added,
//! stored views get the new parts (`includeAdd`), and what points at a file or folder the index no longer has goes
//! (`includeRemove`, group members, arrows). `draft map` refreshes itself (new files, gone files, moved files keep
//! their text). Neither ever overwrites written text: both are `llm` patches over drafts that skip stored nodes.
//! Drafted tours are left out: the explanation of a change is `tour:live`, written by an agent (`reference/live.md`).
//!
//! Rust only: the guide is read as JSON (it is the result of `apply_patch`, so it is valid); a list that is missing
//! reads as empty.

use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Map, Value};
use xpl_core::apply::{apply_patch, Actor, ApplyOptions};
use xpl_core::live::{is_design_box, DESIGN_VIEW_ID, LIVE_TOUR_ID};
use xpl_core::util::{arr, js_truthy, set_field, str_field};
use xpl_core::{Error, Explainer, IndexModel, Issue, TextCache};

use crate::draft::{draft_repo, DraftInput};
use crate::draft_map::draft_map;

/// A file or folder box whose code the index no longer has.
fn gone_from(model: &IndexModel) -> impl Fn(&str) -> bool + '_ {
    move |id| {
        (id.starts_with("file:") && !model.has_file(&id[5..]))
            || (id.starts_with("dir:") && !model.has_directory(&id[4..]))
    }
}

/// `p?.origin !== "user" && (p?.userFields?.length ?? 0) === 0`.
fn llm_owned(p: Option<&Value>) -> bool {
    p.and_then(|p| p.get("origin")).and_then(Value::as_str) != Some("user")
        && arr(p.and_then(|p| p.get("userFields"))).is_empty()
}

/// An element of a draft whose text nobody wrote: its summary is still the draft's `TODO`.
fn unwritten(e: &Value) -> bool {
    llm_owned(e.get("provenance")) && str_field(e, "summary").unwrap_or("").starts_with("TODO")
}

fn id_of(e: &Value) -> &str {
    str_field(e, "id").unwrap_or("")
}

/// The text entries of a list.
fn texts_of(value: Option<&Value>) -> Vec<&str> {
    arr(value).iter().filter_map(Value::as_str).collect()
}

/// A patch from its parts, each only when it holds something.
fn patch_of(parts: [(&str, Vec<Value>); 4]) -> Value {
    let mut patch = Map::new();
    for (key, list) in parts {
        if !list.is_empty() {
            patch.insert(key.into(), Value::Array(list));
        }
    }
    Value::Object(patch)
}

/// What a fresh `draft repo` (of an empty guide) adds to the guide: boxes, arrows and views it does not have, the new
/// parts of the views it has, and the removal of what points at gone files and folders in every view that is not a
/// folder map (`draft map` cleans those).
fn merge_repo_draft(guide: &Explainer, fresh: &Value, model: &IndexModel) -> Value {
    let gone = gone_from(model);
    let guide_nodes = arr(guide.0.get("nodes"));
    let guide_views = arr(guide.0.get("views"));
    let guide_edges = arr(guide.0.get("edges"));
    let mut nodes: IndexMap<&str, &Value> = IndexMap::new();
    for n in guide_nodes {
        nodes.insert(id_of(n), n);
    }
    let views: IndexSet<&str> = guide_views.iter().map(id_of).collect();
    let mut out_nodes: Vec<Value> = Vec::new();
    let mut out_views: Vec<Value> = Vec::new();
    let mut remove: Vec<Value> = Vec::new();

    for node in arr(fresh.get("nodes")) {
        let Some(stored) = nodes.get(id_of(node)) else {
            out_nodes.push(node.clone());
            continue;
        };
        // a box nobody wrote yet follows its code: its drafted evidence again, so it never drifts
        if unwritten(stored) {
            if let Some(anchors) = node.get("anchors") {
                out_nodes.push(json!({ "id": node["id"], "anchors": anchors }));
            }
        }
        // the service: its parts as the index has them now, and the ones it had that still exist
        if let (Some(fresh_members), Some(stored_members)) =
            (node.get("members"), stored.get("members"))
        {
            let stored_members = texts_of(Some(stored_members));
            let members: IndexSet<&str> = stored_members
                .iter()
                .copied()
                .filter(|m| !gone(m))
                .chain(texts_of(Some(fresh_members)))
                .collect();
            let members: Vec<&str> = members.into_iter().collect();
            if members.join("\0") != stored_members.join("\0") {
                out_nodes.push(json!({ "id": node["id"], "members": members }));
            }
        }
    }
    let fresh_nodes: IndexSet<String> = out_nodes.iter().map(|n| id_of(n).to_string()).collect();
    // groups the fresh draft does not know (the user's): without the members that are gone
    for stored in guide_nodes {
        let id = id_of(stored);
        if fresh_nodes.contains(id) || id.starts_with("grp:map-") || stored.get("members").is_none()
        {
            continue;
        }
        // the design level's own upkeep (`refresh_design`)
        if is_design_box(id) && llm_owned(stored.get("provenance")) {
            continue;
        }
        let all = texts_of(stored.get("members"));
        let members: Vec<&str> = all.iter().copied().filter(|m| !gone(m)).collect();
        if members.len() != all.len() {
            out_nodes.push(json!({ "id": id, "members": members }));
        }
    }

    let mut fresh_views: IndexMap<&str, &Value> = IndexMap::new();
    for v in arr(fresh.get("views")) {
        fresh_views.insert(id_of(v), v);
    }
    for view in arr(fresh.get("views")) {
        if !views.contains(id_of(view)) {
            out_views.push(view.clone());
        }
    }
    for stored in guide_views {
        if str_field(stored, "type") != Some("graph") || id_of(stored).starts_with("view:map") {
            continue;
        }
        let drafted = fresh_views.get(id_of(stored));
        let stored_include = texts_of(stored.get("include"));
        let have: IndexSet<&str> = stored_include.iter().copied().collect();
        let include_add: Vec<&str> = match drafted {
            Some(drafted) if str_field(drafted, "type") == Some("graph") => {
                texts_of(drafted.get("include"))
                    .into_iter()
                    .filter(|id| !have.contains(id))
                    .collect()
            }
            _ => Vec::new(),
        };
        let include_remove: Vec<&str> = stored_include
            .iter()
            .copied()
            .filter(|id| gone(id))
            .collect();
        if !include_add.is_empty() || !include_remove.is_empty() {
            let mut view = Map::new();
            view.insert("id".into(), stored["id"].clone());
            view.insert("type".into(), json!("graph"));
            if !include_add.is_empty() {
                view.insert("includeAdd".into(), json!(include_add));
            }
            if !include_remove.is_empty() {
                view.insert("includeRemove".into(), json!(include_remove));
            }
            out_views.push(Value::Object(view));
        }
    }

    let mut stored_edges: IndexMap<&str, &Value> = IndexMap::new();
    for e in guide_edges {
        stored_edges.insert(id_of(e), e);
    }
    let mut edges: Vec<Value> = Vec::new();
    for e in arr(fresh.get("edges")) {
        match stored_edges.get(id_of(e)) {
            None => edges.push(e.clone()),
            Some(old) => {
                if unwritten(old) {
                    if let Some(anchors) = e.get("anchors") {
                        edges.push(json!({ "id": e["id"], "anchors": anchors }));
                    }
                }
            }
        }
    }
    for edge in guide_edges {
        let ends_gone = gone(str_field(edge, "from").unwrap_or(""))
            || gone(str_field(edge, "to").unwrap_or(""));
        if ends_gone && llm_owned(edge.get("provenance")) {
            remove.push(edge["id"].clone());
        }
    }
    patch_of([
        ("nodes", out_nodes),
        ("edges", edges),
        ("views", out_views),
        ("remove", remove),
    ])
}

/// The design level (`grp:design-*` boxes on `view:design`, written by the agent) kept true to the code. For each
/// design box nobody edited: a member that was renamed, or moved without `git mv` (an added file has the text it had
/// at the base), follows its file; a member file or folder the change deleted leaves `members` and stays as code
/// before the change (a whole-file base anchor per deleted file), so the box counts it as removed; a member that is
/// gone and never was at the base goes. A base anchor whose file the change no longer deletes becomes a member again
/// when the file exists, else it goes (it would be "not changed by" the change). Without a change record the design
/// level goes, with `tour:live`. A new file under a `dir:` member needs nothing: the box holds the folder. The design
/// map gets `stubs: none` unless it says otherwise.
fn refresh_design(guide: &Explainer, model: &IndexModel, texts: &TextCache) -> Value {
    let guide_nodes = arr(guide.0.get("nodes"));
    let guide_views = arr(guide.0.get("views"));
    let boxes: Vec<&Value> = guide_nodes
        .iter()
        .filter(|n| is_design_box(id_of(n)) && llm_owned(n.get("provenance")))
        .collect();
    let change = guide.0.get("change").filter(|c| js_truthy(Some(c)));
    let Some(change) = change else {
        // with nothing to explain, the explanation goes: `tour:live` and the design level it walks, together
        let tour = arr(guide.0.get("tours"))
            .iter()
            .find(|t| id_of(t) == LIVE_TOUR_ID);
        if tour.is_some_and(|t| !llm_owned(t.get("provenance"))) {
            return json!({});
        }
        let view = guide_views.iter().find(|v| id_of(v) == DESIGN_VIEW_ID);
        let mut remove: Vec<Value> = Vec::new();
        if let Some(tour) = tour {
            remove.push(tour["id"].clone());
        }
        remove.extend(boxes.iter().map(|n| n["id"].clone()));
        if let Some(view) = view.filter(|v| llm_owned(v.get("provenance"))) {
            remove.push(view["id"].clone());
        }
        return patch_of([
            ("nodes", Vec::new()),
            ("edges", Vec::new()),
            ("views", Vec::new()),
            ("remove", remove),
        ]);
    };
    let files = arr(change.get("files"));
    fn status(f: &Value) -> &str {
        str_field(f, "status").unwrap_or("")
    }
    let path_of = |f: &Value| str_field(f, "path").unwrap_or("").to_string();
    let deleted: IndexSet<String> = files
        .iter()
        .filter(|f| status(f) == "deleted")
        .map(path_of)
        .collect();
    // where a file went: a rename, or a move without `git mv` (a deleted file whose text an added file has)
    let mut followed: IndexMap<String, String> = IndexMap::new();
    for f in files {
        if status(f) == "renamed" {
            if let Some(old) = str_field(f, "oldPath").filter(|o| !o.is_empty()) {
                followed.insert(old.to_string(), path_of(f));
            }
        }
    }
    let added: Vec<String> = files
        .iter()
        .filter(|f| status(f) == "added")
        .map(path_of)
        .collect();
    let base = str_field(change, "base").unwrap_or("undefined");
    let moved_to = |path: &str| -> Option<String> {
        let old = texts.text_at(base, path);
        let same: Vec<&String> = match old {
            None => Vec::new(),
            Some(old) => added
                .iter()
                .filter(|f| texts.text(f).is_some_and(|t| t.as_str() == old.as_str()))
                .collect(),
        };
        (same.len() == 1).then(|| same[0].clone())
    };
    let mut nodes: Vec<Value> = Vec::new();
    for b in &boxes {
        if b.get("sketch") == Some(&Value::Bool(true)) {
            continue;
        }
        let mut members: Vec<String> = Vec::new();
        let mut removed: Vec<String> = Vec::new();
        for member in texts_of(b.get("members")) {
            if let Some(path) = member.strip_prefix("file:") {
                let to = followed.get(path).cloned().or_else(|| {
                    if deleted.contains(path) {
                        moved_to(path)
                    } else {
                        None
                    }
                });
                if model.has_file(path) {
                    members.push(member.to_string());
                } else if let Some(to) = to.filter(|to| model.has_file(to)) {
                    members.push(format!("file:{to}"));
                } else if deleted.contains(path) {
                    removed.push(path.to_string());
                }
            } else if let Some(path) = member.strip_prefix("dir:") {
                if model.has_directory(path) {
                    members.push(member.to_string());
                } else {
                    removed.extend(
                        deleted
                            .iter()
                            .filter(|f| f.starts_with(&format!("{path}/")))
                            .cloned(),
                    );
                }
            } else {
                members.push(member.to_string());
            }
        }
        let stored_anchors = arr(b.get("anchors"));
        let mut anchors: Vec<Value> = Vec::new();
        for a in stored_anchors {
            let file = str_field(a, "file").unwrap_or("");
            if str_field(a, "at") == Some("base") && !deleted.contains(file) {
                if model.has_file(file) {
                    members.push(format!("file:{file}"));
                }
                continue;
            }
            let mut anchor = Map::new();
            for key in ["file", "role"] {
                if let Some(value) = a.get(key) {
                    anchor.insert(key.into(), value.clone());
                }
            }
            for key in ["at", "symbol", "span"] {
                if js_truthy(a.get(key)) {
                    anchor.insert(key.into(), a[key].clone());
                }
            }
            anchors.push(Value::Object(anchor));
        }
        let mut held: IndexSet<String> = anchors
            .iter()
            .filter(|a| str_field(a, "at") == Some("base"))
            .filter_map(|a| str_field(a, "file").map(str::to_string))
            .collect();
        for path in removed {
            if !held.contains(&path) {
                held.insert(path.clone());
                anchors.push(json!({ "file": path, "at": "base", "role": "definition" }));
            }
        }
        let unique: Vec<String> = members
            .into_iter()
            .collect::<IndexSet<String>>()
            .into_iter()
            .collect();
        let same = unique.join("\0") == texts_of(b.get("members")).join("\0")
            && anchors.len() == stored_anchors.len();
        if !same {
            nodes.push(json!({ "id": b["id"], "members": unique, "anchors": anchors }));
        }
    }
    // the design map draws its boxes only: the dashed boxes of code outside it would be folders again
    let view = guide_views.iter().find(|v| id_of(v) == DESIGN_VIEW_ID);
    let views: Vec<Value> = match view {
        Some(view)
            if str_field(view, "type") == Some("graph")
                && view.get("stubs").is_none()
                && llm_owned(view.get("provenance")) =>
        {
            vec![json!({ "id": DESIGN_VIEW_ID, "type": "graph", "stubs": { "mode": "none" } })]
        }
        _ => Vec::new(),
    };
    patch_of([
        ("nodes", nodes),
        ("edges", Vec::new()),
        ("views", views),
        ("remove", Vec::new()),
    ])
}

/// The guide with its structure drafted again against `input.model`: the merged `draft repo`, then `draft map`
/// (without the tours it would start), then the upkeep of the design level (`refresh_design`; when the guide records
/// no change, `tour:live` goes with it). Each step is applied as actor `llm`. `Err` when a step does not apply (a bug
/// in a draft: the index is the snapshot's), or what a draft or `apply_patch` throws.
pub fn draft_live_structure(input: &DraftInput) -> Result<(Explainer, Vec<Issue>), Error> {
    let model = input.model;
    let texts = input.texts;
    let mut explainer = input.explainer.clone();
    let mut issues: Vec<Issue> = Vec::new();
    let mut apply = |explainer: &mut Explainer, what: &str, patch: &Value| -> Result<(), Error> {
        if patch.as_object().is_some_and(Map::is_empty) {
            return Ok(());
        }
        let result = apply_patch(
            explainer,
            patch,
            model,
            texts,
            &ApplyOptions { actor: Actor::Llm },
        )?;
        if !result.ok {
            let errors: Vec<String> = result
                .issues
                .iter()
                .filter(|i| i.severity.as_str() == "error")
                .take(3)
                .map(|i| format!("{}: {}", i.path, i.message))
                .collect();
            return Err(Error::new(format!(
                "the {what} draft does not apply (a bug in xpl live; please report it): {}",
                errors.join("; ")
            )));
        }
        issues.extend(result.issues);
        *explainer = result.explainer;
        Ok(())
    };
    let mut blank = explainer.0.clone();
    for key in ["nodes", "edges", "views", "concepts", "tours"] {
        set_field(&mut blank, key, json!([]));
    }
    let blank = Explainer(blank);
    let repo = draft_repo(&DraftInput {
        explainer: &blank,
        ..*input
    })?;
    let merged = merge_repo_draft(&explainer, &repo.patch, model);
    apply(&mut explainer, "repo", &merged)?;

    let mut map = draft_map(&DraftInput {
        explainer: &explainer,
        ..*input
    })?
    .patch;
    // refreshes of the tours the guide has stay (they drop what is gone); new tours are not drafted
    let tours: IndexSet<&str> = arr(explainer.0.get("tours")).iter().map(id_of).collect();
    let kept: Vec<Value> = arr(map.get("tours"))
        .iter()
        .filter(|t| tours.contains(id_of(t)))
        .cloned()
        .collect();
    if let Some(map) = map.as_object_mut() {
        if kept.is_empty() {
            xpl_core::util::delete_field(map, "tours");
        } else {
            set_field(map, "tours", Value::Array(kept));
        }
    }
    apply(&mut explainer, "map", &map)?;
    let design = refresh_design(&explainer, model, texts);
    apply(&mut explainer, "design", &design)?;
    Ok((explainer, issues))
}
