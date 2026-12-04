//! Port of `packages/core/src/source-files.ts`.
//!
//! Source selection shared by the offline export and readiness rules.
//!
//! # How the Rust shapes differ (PORTING.md, Decision 22)
//!
//! - **`referenced_files` returns `Result`**: `Err` is what `derive_graph`, `code_focus` and `related_files`
//!   return for this explainer, and the `TypeError` TypeScript throws for a tour step that is `null`.
//! - **`base_source_files` returns the changed files as the change record stores them** (`&Value`), as
//!   `change::base_version_files` does.
//! - **Ids and paths are text.** A tour step's `focus` entry that is no text is left out (TypeScript skips
//!   it for the code, and can throw a `TypeError` in `relatedFiles`). A path that is no text names no file.
//! - **One [`Representation`] per view** answers which box stands for an end of a reference, where
//!   TypeScript builds one per element it asks about. The answers are the same.

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

use crate::anchors::{collect_anchors, is_base_anchor};
use crate::change::base_version_files;
use crate::focus::{code_focus, derived_edge_map, view_candidates, DerivedEdgeMap, FocusOptions};
use crate::graph::{
    derive_graph, derived_edge_anchors, excluded_refs, DeriveOptions, DerivedGraph, Representation,
};
use crate::ids::{element_id_for_symbol_id, ref_to_edge_kind, StubDirection};
use crate::index_model::IndexModel;
use crate::model::ExplainerModel;
use crate::related_files::related_files;
use crate::schema::{ElementId, Explainer, FilePath, Reference};
use crate::stubs::Stub;
use crate::util::{arr, cmp, str_field};
use crate::Error;

/// The options of [`referenced_files`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReferencedFilesOptions {
    /// Also the code behind the dashed stubs of graph views (the default). `false` leaves it out, for a
    /// viewer that fetches files on demand.
    pub stubs: bool,
}

impl Default for ReferencedFilesOptions {
    fn default() -> ReferencedFilesOptions {
        ReferencedFilesOptions { stubs: true }
    }
}

/// The files the viewer needs for this explainer, i.e. every file whose code something in it can show:
///
/// - the files of every anchor (elements, sequence steps, tour `code` overrides) and the `editor.primary` of tour
///   steps;
/// - the code of what the views draw (`code_focus` of a view's candidates, as the viewer computes it): the files of
///   the nodes a graph view includes (a directory or group: its files, as many as the viewer focuses at most), of
///   the sites and definitions behind its derived edges, and of a sequence view's participants and steps;
/// - the code of what a tour step can focus;
/// - the dashed stubs of every graph view, one hop out (`derive_graph`'s stubs): what the viewer shows when one is
///   clicked, i.e. the sites of the references that cross the edge of the view there and what they lead to
///   (see `stub_files`; `opts.stubs: false` leaves them out, for a viewer that fetches files on demand).
pub fn referenced_files(
    explainer: &Explainer,
    index: &IndexModel,
    opts: &ReferencedFilesOptions,
) -> Result<Vec<FilePath>, Error> {
    let model = ExplainerModel::new(explainer, index);
    let mut files: HashSet<String> = HashSet::new();
    for site in collect_anchors(explainer) {
        if let Some(file) = str_field(site.anchor, "file") {
            files.insert(file.to_string());
        }
    }
    // The graph of each graph view, by view id: of two views with one id, the later one.
    let mut graphs: IndexMap<&str, DerivedGraph<'_>> = IndexMap::new();
    for view in model.views() {
        let derived = if str_field(view, "type") == Some("graph") {
            Some(derive_graph(view, &model, &DeriveOptions::default())?)
        } else {
            None
        };
        let edges: Option<DerivedEdgeMap<'_, '_>> = derived.as_ref().map(derived_edge_map);
        let options = FocusOptions {
            derived_edges: edges.as_ref(),
        };
        if let Some(derived) = &derived {
            if opts.stubs {
                files.extend(stub_files(view, derived, &model));
            }
        }
        let candidates = view_candidates(view, &model, derived.as_ref())?;
        for focus in code_focus(&candidates, &model, &options)? {
            files.insert(focus.file);
        }
        for link in related_files(&candidates, &model, &[])? {
            files.extend(link.files);
        }
        drop(edges);
        if let (Some(derived), Some(id)) = (derived, str_field(view, "id")) {
            graphs.insert(id, derived);
        }
    }
    let focus_options: HashMap<&str, DerivedEdgeMap<'_, '_>> = graphs
        .iter()
        .map(|(id, graph)| (*id, derived_edge_map(graph)))
        .collect();
    for tour in model.tours() {
        for step in arr(tour.get("steps")) {
            if step.is_null() {
                return Err(Error::new(
                    "Cannot read properties of null (reading 'focus')",
                ));
            }
            let ids: Vec<&str> = arr(step.get("focus"))
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let options = FocusOptions {
                derived_edges: str_field(step, "view").and_then(|view| focus_options.get(view)),
            };
            for focus in code_focus(&ids, &model, &options)? {
                files.insert(focus.file);
            }
            for link in related_files(&ids, &model, &[])? {
                files.extend(link.files);
            }
            // `typeof step.editor?.primary === "string"`
            if let Some(primary) = step
                .get("editor")
                .and_then(|editor| str_field(editor, "primary"))
            {
                files.insert(primary.to_string());
            }
        }
    }
    let mut out: Vec<FilePath> = files
        .into_iter()
        .filter(|file| index.has_file(file))
        .collect();
    out.sort_by(|a, b| cmp(a, b));
    Ok(out)
}

/// The changed files whose code before the change a page can show (`ViewerBundle.baseFiles`), in record order: a
/// modified or renamed file the index has (its pane marks the removed lines), a deleted file the index would have
/// read (`ChangedFile.excluded` unset; the page shows its old code), and any file a base anchor points into. A file
/// the index leaves out (an exported page over 1 MB, a lockfile) has no pane, so its old text would be dead weight.
pub fn base_source_files<'a>(explainer: &'a Explainer, index: &IndexModel) -> Vec<&'a Value> {
    let anchored: HashSet<&str> = collect_anchors(explainer)
        .into_iter()
        .filter(|site| is_base_anchor(site.anchor))
        .filter_map(|site| str_field(site.anchor, "file"))
        .collect();
    base_version_files(explainer.get("change"))
        .into_iter()
        .filter(|file| {
            let path = str_field(file, "path");
            path.is_some_and(|path| anchored.contains(path))
                || str_field(file, "oldPath").is_some_and(|old| anchored.contains(old))
                || if str_field(file, "status") == Some("deleted") {
                    file.get("excluded").is_none()
                } else {
                    path.is_some_and(|path| index.has_file(path))
                }
        })
        .collect()
}

/// The files behind the dashed stubs of a graph view: what the viewer shows when a stub is clicked, the sites of the
/// references that cross the edge of the view there and what they lead to (`derived_edge_anchors`, as the viewer
/// builds them), not everything a ghost box could open into: a ghost directory joins the view when it is expanded,
/// and its files are fetched on demand under `xpl view` (a static bundle shows them as not included). The references
/// of files the view excludes (`excludeFiles`) do not count, as in `derive_graph`.
fn stub_files(
    view: &Value,
    graph: &DerivedGraph<'_>,
    model: &ExplainerModel<'_>,
) -> HashSet<String> {
    let mut files: HashSet<String> = HashSet::new();
    if graph.stubs.is_empty() {
        return files;
    }
    let include: IndexSet<ElementId> = arr(view.get("include"))
        .iter()
        .filter_map(Value::as_str)
        .filter(|id| model.has_node(id))
        .map(str::to_string)
        .collect();
    let drop_ref = excluded_refs(view, model, &include);
    let mut stubs_inside: HashMap<&str, Vec<&Stub>> = HashMap::new();
    for stub in &graph.stubs {
        stubs_inside
            .entry(stub.inside.as_str())
            .or_default()
            .push(stub);
    }
    let mut crossing: IndexMap<&str, Vec<&Reference>> = IndexMap::new();
    // most references share their ends: what stands for an element in the view is worked out once
    let mut representation = Representation::new(model, &include);
    let mut shown: HashMap<&str, (ElementId, Option<&str>)> = HashMap::new();
    for reference in model.index.refs() {
        let mut repr_of = |id| {
            shown
                .entry(id)
                .or_insert_with(|| {
                    let element = element_id_for_symbol_id(id);
                    let inside = representation.repr(&element);
                    (element, inside)
                })
                .1
        };
        let a = repr_of(reference.from.as_str());
        let b = repr_of(reference.to.as_str());
        let (inside, direction, outside) = match (a, b) {
            (Some(a), None) => (a, StubDirection::Out, reference.to.as_str()),
            (None, Some(b)) => (b, StubDirection::In, reference.from.as_str()),
            _ => continue, // inside the view or outside it, not across
        };
        if drop_ref.as_ref().is_some_and(|drop| drop.drops(reference)) {
            continue;
        }
        let Some(stubs) = stubs_inside.get(inside) else {
            continue;
        };
        let kind = ref_to_edge_kind(reference.kind);
        let outside = shown[outside].0.as_str();
        for stub in stubs {
            if stub.direction != direction || !stub.kinds.contains(&kind) {
                continue;
            }
            if !stub
                .targets
                .iter()
                .any(|t| model.subtree_contains(&t.target, outside))
            {
                continue;
            }
            crossing
                .entry(stub.id.as_str())
                .or_default()
                .push(reference);
        }
    }
    for refs in crossing.values() {
        for anchor in derived_edge_anchors(refs, model.index) {
            files.insert(anchor.file);
        }
    }
    files
}
