//! Port of `packages/core/src/related-files.ts`.
//!
//! The files that belong with a selection without being its code: what the selected code loads, discovers,
//! configures or overrides (the index's `resources`, and stored edges of those kinds), and the files its
//! `config` and `test` anchors point into.
//!
//! # How the Rust shapes differ (PORTING.md, Decision 22)
//!
//! - **`related_files` returns `Result`.** `Err` is what TypeScript throws: the `RangeError` for a group
//!   whose `parent` chain loops, when it is looked up (Decision 9), and the `TypeError` for a stored edge
//!   of one of the four kinds that is drawn here and has an end that is no text, no `provenance`, an
//!   `anchors` that is no list, an anchor that is `null`, or a cached resolution without a range.
//! - **A set is typed** and serialises to TypeScript's object, with the keys in the order TypeScript writes
//!   them for that kind of set. A stored edge's `id`, `label` and `summary` that are no text read as JavaScript
//!   prints them; an anchor's `file` too; its cached `startLine` that is no whole number reads as 0.
//! - **A concept's `related` is read as TypeScript iterates it**: a text is its characters, an entry of a list
//!   that is no text is kept, and asking whether it is a node throws what `parseId` throws (see `Selected`);
//!   a `related` that is neither a list nor a text nor `null` throws that it is not iterable.

use std::borrow::Cow;
use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::focus::{code_focus, element_of, FocusOptions, FocusRange};
use crate::graph::{end_is_node, has_node};
use crate::ids::{element_id_for_symbol_id, parse_id, ParsedId};
use crate::model::ExplainerModel;
use crate::schema::{AnchorRole, FilePath, ResourceKind, ResourceResolution};
use crate::string_enum;
use crate::util::{js_integer, js_string, js_truthy, str_field};
use crate::Error;

string_enum! {
    /// `RelatedFileSet["kind"]`: `ResourceReference["kind"] | "configuration" | "test"`.
    pub enum RelatedKind {
        Loads = "loads",
        Discovers = "discovers",
        Configures = "configures",
        Overrides = "overrides",
        Configuration = "configuration",
        Test = "test",
    }
}

impl From<ResourceKind> for RelatedKind {
    fn from(kind: ResourceKind) -> RelatedKind {
        match kind {
            ResourceKind::Loads => RelatedKind::Loads,
            ResourceKind::Discovers => RelatedKind::Discovers,
            ResourceKind::Configures => RelatedKind::Configures,
            ResourceKind::Overrides => RelatedKind::Overrides,
        }
    }
}

string_enum! {
    /// `RelatedFileSet["resolution"]`.
    pub enum RelatedResolution {
        Static = "static",
        Inferred = "inferred",
        Annotated = "annotated",
    }
}

/// One entry of `RelatedFileSet::evidence`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RelatedEvidence {
    pub file: FilePath,
    pub line: i64,
}

/// Where a set comes from, which decides the order of its keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Resource,
    Edge,
    Anchors,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedFileSet {
    pub id: String,
    pub kind: RelatedKind,
    /// `None`: a stored edge without a label.
    pub label: Option<String>,
    pub files: Vec<FilePath>,
    pub evidence: Vec<RelatedEvidence>,
    pub resolution: RelatedResolution,
    pub pattern: Option<String>,
    pub summary: Option<String>,
    source: Source,
}

impl Serialize for RelatedFileSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("kind", &self.kind)?;
        if let Some(summary) = &self.summary {
            map.serialize_entry("summary", summary)?;
        }
        if let Some(label) = &self.label {
            map.serialize_entry("label", label)?;
        }
        map.serialize_entry("files", &self.files)?;
        if self.source == Source::Resource {
            map.serialize_entry("evidence", &self.evidence)?;
            map.serialize_entry("resolution", &self.resolution)?;
        } else {
            map.serialize_entry("resolution", &self.resolution)?;
            map.serialize_entry("evidence", &self.evidence)?;
        }
        if let Some(pattern) = &self.pattern {
            map.serialize_entry("pattern", pattern)?;
        }
        map.end()
    }
}

/// The files `id` stands for: a file, the files under a folder, a group's members' files, else the files of
/// its code.
///
/// TypeScript recurses into a group's members with the ids it has seen; this walks the same ids in the same
/// order from a list (PORTING.md, Decision 7).
fn target_files(id: &str, model: &ExplainerModel<'_>) -> Result<Vec<FilePath>, Error> {
    let mut out: Vec<FilePath> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut open: Vec<std::slice::Iter<'_, &str>> = Vec::new();
    let mut at: Option<&str> = Some(id);
    loop {
        if let Some(id) = at.take() {
            if seen.insert(id) {
                match parse_id(id) {
                    ParsedId::File { path } => out.push(path.to_string()),
                    ParsedId::Dir { path } => {
                        out.extend(model.index.files_under(path).iter().cloned())
                    }
                    ParsedId::Repo => out.extend(model.index.files_under("").iter().cloned()),
                    ParsedId::Group { .. } => open.push(model.members(id).iter()),
                    _ => out.extend(
                        code_focus(&[id], model, &FocusOptions::default())?
                            .into_iter()
                            .map(|range| range.file),
                    ),
                }
            }
        }
        let Some(members) = open.last_mut() else {
            break;
        };
        match members.next() {
            Some(member) => at = Some(member),
            None => {
                open.pop();
            }
        }
    }
    Ok(out)
}

/// TypeScript's `parseId(id)` for an end of a stored edge, which can be anything: the id when it is
/// text, `None` for an array (it has an `indexOf` and names nothing), and the `TypeError` otherwise.
pub(crate) fn end_id(end: Option<&Value>) -> Result<Option<&str>, Error> {
    match end {
        None => Err(Error::new(
            "Cannot read properties of undefined (reading 'indexOf')",
        )),
        Some(Value::Null) => Err(Error::new(
            "Cannot read properties of null (reading 'indexOf')",
        )),
        Some(Value::String(id)) => Ok(Some(id)),
        Some(Value::Array(_)) => Ok(None),
        Some(_) => Err(Error::new("id.indexOf is not a function")),
    }
}

/// An entry of TypeScript's `selected`, a `Set` of the ids asked about and what the `related` of the concepts
/// among them hold, compared as a `Set` compares (SameValueZero): text and other values that are no object by
/// value, a list or an object by which entry of the file it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Selected<'v> {
    Id(Cow<'v, str>),
    /// The bits of the number, with -0 as 0.
    Number(u64),
    Bool(bool),
    Null,
    List(*const Value),
    Object(*const Value),
}

impl<'v> Selected<'v> {
    fn of(value: &'v Value) -> Selected<'v> {
        match value {
            Value::String(id) => Selected::Id(Cow::Borrowed(id)),
            Value::Number(n) => Selected::Number((n.as_f64().unwrap_or(0.0) + 0.0).to_bits()),
            Value::Bool(b) => Selected::Bool(*b),
            Value::Null => Selected::Null,
            Value::Array(_) => Selected::List(value),
            Value::Object(_) => Selected::Object(value),
        }
    }

    /// `model.hasNode(id)`: the id when it names a node. `parseId` throws for what has no `indexOf`; a list
    /// has one and is no node.
    fn node(&self, model: &ExplainerModel<'_>) -> Result<Option<&str>, Error> {
        match self {
            Selected::Id(id) => Ok(has_node(model, id)?.then_some(id.as_ref())),
            Selected::List(_) => Ok(None),
            Selected::Null => Err(Error::new(
                "Cannot read properties of null (reading 'indexOf')",
            )),
            _ => Err(Error::new("id.indexOf is not a function")),
        }
    }
}

/// `edge.anchors.filter(...).map(...)`: where the anchors of the head point, and what TypeScript throws for
/// an `anchors` that is no list or holds what is no anchor.
fn edge_evidence(edge: &Value) -> Result<Vec<RelatedEvidence>, Error> {
    let anchors = match edge.get("anchors") {
        Some(Value::Array(anchors)) => anchors,
        None => {
            return Err(Error::new(
                "Cannot read properties of undefined (reading 'filter')",
            ))
        }
        Some(Value::Null) => {
            return Err(Error::new(
                "Cannot read properties of null (reading 'filter')",
            ))
        }
        Some(_) => return Err(Error::new("edge.anchors.filter is not a function")),
    };
    // `anchor.resolved?.`
    fn resolved(anchor: &Value) -> Option<&Value> {
        anchor.get("resolved").filter(|r| !r.is_null())
    }
    let mut kept: Vec<&Value> = Vec::new();
    for anchor in anchors {
        if anchor.is_null() {
            return Err(Error::new(
                "Cannot read properties of null (reading 'resolved')",
            ));
        }
        let missing = resolved(anchor).and_then(|r| str_field(r, "status")) == Some("missing");
        if !missing && str_field(anchor, "at") != Some("base") {
            kept.push(anchor);
        }
    }
    let mut out: Vec<RelatedEvidence> = Vec::new();
    for anchor in kept {
        // `anchor.resolved?.range.startLine ?? 1`
        let line = match resolved(anchor) {
            None => 1,
            Some(resolved) => match resolved.get("range") {
                None => {
                    return Err(Error::new(
                        "Cannot read properties of undefined (reading 'startLine')",
                    ))
                }
                Some(Value::Null) => {
                    return Err(Error::new(
                        "Cannot read properties of null (reading 'startLine')",
                    ))
                }
                Some(range) => match range.get("startLine") {
                    None | Some(Value::Null) => 1,
                    Some(line) => js_integer(line).unwrap_or(0),
                },
            },
        };
        out.push(RelatedEvidence {
            file: text_of(anchor.get("file")),
            line,
        });
    }
    Ok(out)
}

/// A stored value as text: itself, or what JavaScript prints for it.
fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        other => js_string(other),
    }
}

pub fn related_files<S: AsRef<str>>(
    ids: &[S],
    model: &ExplainerModel<'_>,
    extra_focus: &[FocusRange],
) -> Result<Vec<RelatedFileSet>, Error> {
    let index = model.index;
    let no_edges = FocusOptions::default();
    // `new Map(entries)`: the place of the first range with a key, the value of the last
    let mut by_key: IndexMap<(String, i64, i64, Option<AnchorRole>), FocusRange> = IndexMap::new();
    for range in code_focus(ids, model, &no_edges)?
        .into_iter()
        .chain(extra_focus.iter().cloned())
    {
        by_key.insert(
            (
                range.file.clone(),
                range.range.start_line,
                range.range.end_line,
                range.role,
            ),
            range,
        );
    }
    let focus: Vec<FocusRange> = by_key.into_values().collect();
    let configuration: HashSet<&str> = focus
        .iter()
        .filter(|range| range.role == Some(AnchorRole::Config))
        .map(|range| range.file.as_str())
        .collect();
    let mut selected: IndexSet<Selected<'_>> = ids
        .iter()
        .map(|id| Selected::Id(Cow::Borrowed(id.as_ref())))
        .collect();
    for id in ids {
        // `for (const related of model.concept(id)?.related ?? [])`
        match model.concept(id.as_ref()).and_then(|c| c.get("related")) {
            None | Some(Value::Null) => {}
            Some(Value::Array(related)) => selected.extend(related.iter().map(Selected::of)),
            Some(Value::String(text)) => selected.extend(
                text.chars()
                    .map(|c| Selected::Id(Cow::Owned(c.to_string()))),
            ),
            Some(other) => {
                let what = match other {
                    Value::Number(_) => format!("number {}", js_string(Some(other))),
                    Value::Bool(_) => format!("boolean {}", js_string(Some(other))),
                    _ => "object".to_string(),
                };
                return Err(Error::new(format!(
                    "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
                )));
            }
        }
    }
    // `[...selected].some((id) => id === target || (hasNode(id) && hasNode(target) && subtreeContains(id, target)))`
    let contains = |target: &str| -> Result<bool, Error> {
        for id in &selected {
            if matches!(id, Selected::Id(id) if id == target) {
                return Ok(true);
            }
            if let Some(id) = id.node(model)? {
                if has_node(model, target)? && model.subtree_contains(id, target) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    // The same for an end of a stored edge, which can be anything.
    let contains_end = |end: Option<&Value>| -> Result<bool, Error> {
        for id in &selected {
            if end.map(Selected::of).as_ref() == Some(id) {
                return Ok(true);
            }
            if let Some(id) = id.node(model)? {
                if end_is_node(model, end)?.is_some_and(|target| model.subtree_contains(id, target))
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    let mut result: Vec<RelatedFileSet> = Vec::new();
    for (i, resource) in index.index().resources.iter().flatten().enumerate() {
        let Some(file) = index
            .file_of_symbol_id(&resource.from)
            .filter(|file| !file.is_empty())
        else {
            continue;
        };
        if !contains(&element_id_for_symbol_id(&resource.from))?
            && !focus.iter().any(|range| {
                range.file == file
                    && range.range.start_line <= resource.site.start_line
                    && range.range.end_line >= resource.site.end_line
            })
        {
            continue;
        }
        let files: Vec<FilePath> = resource
            .files
            .iter()
            .filter(|path| index.has_file(path))
            .cloned()
            .collect();
        let Some(first) = files.first() else {
            continue;
        };
        result.push(RelatedFileSet {
            id: format!("resource:{i}"),
            kind: resource.kind.into(),
            label: Some(resource.pattern.clone().unwrap_or_else(|| first.clone())),
            evidence: vec![RelatedEvidence {
                file: file.to_string(),
                line: resource.site.start_line,
            }],
            resolution: match resource.resolution {
                ResourceResolution::Static => RelatedResolution::Static,
                ResourceResolution::Inferred => RelatedResolution::Inferred,
            },
            pattern: resource
                .pattern
                .clone()
                .filter(|pattern| !pattern.is_empty()),
            summary: None,
            files,
            source: Source::Resource,
        });
    }
    for edge in model.stored_edges() {
        let Some(kind) = str_field(edge, "kind")
            .and_then(RelatedKind::parse)
            .filter(|kind| !matches!(kind, RelatedKind::Configuration | RelatedKind::Test))
        else {
            continue;
        };
        let (from, to) = (edge.get("from"), edge.get("to"));
        let configured_file = |end: Option<&Value>| -> Result<bool, Error> {
            let Some(id) = end.and_then(Value::as_str) else {
                return Ok(false);
            };
            Ok(kind == RelatedKind::Overrides
                && code_focus(&[id], model, &no_edges)?
                    .iter()
                    .any(|range| configuration.contains(range.file.as_str())))
        };
        let outgoing = contains_end(from)? || configured_file(from)?;
        let incoming = contains_end(to)? || configured_file(to)?;
        let named = edge
            .get("id")
            .is_some_and(|id| selected.contains(&Selected::of(id)));
        if !named && !outgoing && !incoming {
            continue;
        }
        let target = if kind == RelatedKind::Configures && incoming {
            from
        } else if outgoing || named {
            to
        } else {
            from
        };
        let Some(target) = end_id(target)? else {
            continue; // an array: it has no files
        };
        let files: Vec<FilePath> = target_files(target, model)?
            .into_iter()
            .collect::<IndexSet<FilePath>>()
            .into_iter()
            .filter(|file| index.has_file(file))
            .collect();
        if files.is_empty() {
            continue;
        }
        let summary = edge
            .get("summary")
            .filter(|summary| js_truthy(Some(summary)));
        let label = if kind == RelatedKind::Overrides && incoming && !outgoing {
            element_of(model, target)?;
            Some(format!("Overridden by {}", model.label(target)))
        } else {
            edge.get("label").map(|label| text_of(Some(label)))
        };
        let resolution = match edge.get("provenance") {
            None => {
                return Err(Error::new(
                    "Cannot read properties of undefined (reading 'origin')",
                ))
            }
            Some(Value::Null) => {
                return Err(Error::new(
                    "Cannot read properties of null (reading 'origin')",
                ))
            }
            Some(provenance) if str_field(provenance, "origin") == Some("llm") => {
                RelatedResolution::Inferred
            }
            Some(_) => RelatedResolution::Annotated,
        };
        result.push(RelatedFileSet {
            id: text_of(edge.get("id")),
            kind,
            label,
            files,
            evidence: edge_evidence(edge)?,
            resolution,
            pattern: None,
            summary: summary.map(|summary| text_of(Some(summary))),
            source: Source::Edge,
        });
    }
    for role in [AnchorRole::Config, AnchorRole::Test] {
        let ranges: Vec<&FocusRange> = focus
            .iter()
            .filter(|range| range.role == Some(role) && index.has_file(&range.file))
            .collect();
        let files: IndexSet<&str> = ranges.iter().map(|range| range.file.as_str()).collect();
        for file in files {
            if result
                .iter()
                .any(|set| set.files.iter().any(|path| path == file))
            {
                continue;
            }
            result.push(RelatedFileSet {
                id: format!("anchor:{role}:{file}"),
                kind: if role == AnchorRole::Config {
                    RelatedKind::Configuration
                } else {
                    RelatedKind::Test
                },
                label: Some(file.to_string()),
                files: vec![file.to_string()],
                evidence: ranges
                    .iter()
                    .filter(|range| range.file == file)
                    .map(|range| RelatedEvidence {
                        file: file.to_string(),
                        line: range.range.start_line,
                    })
                    .collect(),
                resolution: RelatedResolution::Annotated,
                pattern: None,
                summary: None,
                source: Source::Anchors,
            });
        }
    }
    Ok(result)
}
