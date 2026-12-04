//! Port of `packages/cli/src/draft.ts`.
//!
//! `xpl draft`: patch skeletons for the three scopes of the skill, built from the index (and, for a change, the change
//! record) with no LLM. A draft holds the structure the index proves: the boxes of a map, the participants and calls
//! of a sequence, the tour steps in the order the skill asks for, and anchors copied from the index (symbol ranges,
//! reference sites, the hunks of the change). Every text a person must write holds a `TODO: <what to write>`
//! placeholder, so Claude only writes and checks the text; `xpl lint` reports each one left (`todo-left`).
//!
//! - `draft_change`: a map of the change (changed symbols, or their files when there are many; direct callers outside
//!   tests; one group box for the tests), `stubs: none`, overlays whose summaries start with `New:`, `Changed:` or
//!   `Unchanged:`, and a tour in review order (what changes for users, where it enters, one step per changed piece,
//!   who else is affected, tests, risks), with step ids t10, t20, ... so inserted steps keep their order. Every changed file gets at least one anchor (test files too; a deleted file
//!   gets an anchor in the code before the change).
//! - `draft_repo`: two levels, top-down. A system map (`view:system`): the project as one service box (or one box per
//!   program under `services/`, `apps/` or `cmd/`), who reaches it (a web server or CLI framework) and what it relies
//!   on (databases, caches, queues, other systems' APIs), found from the import lines (outside.rs) and anchored there.
//!   Each service box `opens` a map of its inside: 4-8 boxes (top-level directories, or files; in a src layout below
//!   src) plus the outside systems they use, with an arrow from each part that imports one. Both maps have
//!   `excludeFiles` and `stubs: none`; the tour starts on the system map, then zooms into the main service. A library
//!   (no program to run) gets a "Your app" box for the code that calls it.
//! - `draft_path`: a sequence of the entry's outgoing calls (depth 1, source order, at most 6 participants), and a tour
//!   with one step per call after a big-picture step. Several entries: one sequence each, one tour. A method a class
//!   inherits starts at the base that defines it, and self calls follow the class's method order. An entry that only
//!   forwards (`Command.Execute` calls `Command.ExecuteC` and does nothing else) is followed, at most 3 times: its
//!   forwarding call comes first, then the calls of the function it forwards to.
//!
//! `draft_problems` checks a draft for what `xpl apply` does not: ids named in a text that exist nowhere, and focus ids
//! off their step's view.
//!
//! The drafts never overwrite: ids already used in the explainer get a suffix (`view:change-map-2`), and nodes the
//! explainer already stores get no overlay.
//!
//! Rust only. A draft's patch is a `serde_json::Value` (`Draft::patch`), built with its keys in the order the
//! TypeScript object literals write them: `xpl draft` prints the patch, and the typed patch structs of core put some
//! keys in another order (a tour step's `note` and `code`, an anchor's `span` and `role`). The code reads typed
//! values where it can: an anchor is an [`AnchorInput`] until it goes into the patch ([`anchor_value`] writes its keys
//! as the drafts do: `file`, `symbol`, `at`, `span`, `role`). A thrown `Error` is an `Err`; a `TypeError` that
//! TypeScript throws on a malformed explainer (a `null` view or tour) is an `Err` with V8's message.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Map, Value};
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_entries, js_trim, utf16_len};
use xpl_core::{
    analyze_change, base_name, base_path_of, code_language_name, dir_of, implementations_of,
    is_code_language, is_test_file, matches_any_glob, not_analyzed_reason, parse_id,
    symbol_id_for_element_id, AnchorAt, AnchorInput, AnchorRole, ChangeAnalysis, ChangeRecord,
    ChangeStatus, ChangedFile, Error, Explainer, IndexModel, IndexedSymbol, ParsedId, Range,
    Reference, ReferenceKind, Resolution, SourceText, Span, SymbolChange, SymbolKind, TextCache,
    RESERVED_PREFIXES,
};

use crate::control_blocks::{BlockKind, ControlBlock};
use crate::format::{plural, plural_many};
use crate::node_path;
use crate::outside::{
    declared_entry, declared_library, find_outside_systems, is_library, is_readme, own_modules,
    readme_usage, workspace_parents, DeclaredKey, OutsideSystem,
};

/// `DRAFT_LIMITS`.
pub struct DraftLimits {
    /// Boxes on a drafted map (the skill: 4-8).
    pub map_boxes: usize,
    /// Boxes for the callers on a change map.
    pub caller_boxes: usize,
    /// Steps of a change tour (the skill: up to 12).
    pub change_steps: usize,
    /// Calls in a drafted sequence.
    pub path_calls: usize,
    /// Steps of a path tour, the map, the big picture and where to go next included (the skill: 5-8).
    pub path_steps: usize,
    /// Steps of a repo tour, where to go next included (the skill: 6-9).
    pub repo_steps: usize,
    /// Participants of a drafted sequence, the entry included.
    pub participants: usize,
    /// Code ranges per tour step.
    pub code_ranges: usize,
    /// Changed pieces merged into one tour step at most.
    pub merge_small: usize,
    /// A changed piece of at most this many changed lines is small (it may share a step).
    pub small_lines: i64,
    /// Names listed in one TODO hint before "and N more".
    pub names: usize,
    /// Lines of the README the first step of a repo tour shows.
    pub readme_lines: i64,
}

pub const DRAFT_LIMITS: DraftLimits = DraftLimits {
    map_boxes: 8,
    caller_boxes: 3,
    change_steps: 12,
    path_calls: 12,
    path_steps: 8,
    repo_steps: 9,
    participants: 6,
    code_ranges: 2,
    merge_small: 3,
    small_lines: 3,
    names: 6,
    readme_lines: 30,
};

/// `excludeFiles` of a drafted overview: what the skill puts on every overview.
pub const OVERVIEW_EXCLUDE: [&str; 11] = [
    "**/*_test.go",
    "**/test/**",
    "**/tests/**",
    "**/*.test.*",
    "**/test-d/**",
    "**/*.test-d.*",
    "**/test_*.py",
    "**/examples/**",
    "**/_examples/**",
    "docs/**",
    "benchmarks/**",
];

/// Code that is not the design: callers here stay off a change map, files here stay off an overview.
pub const NOT_DESIGN: [&str; 21] = [
    "**/examples/**",
    "**/example/**",
    "**/_examples/**",
    "**/testdata/**",
    "**/benchmarks/**",
    "**/benchmark/**",
    "**/docs/**",
    "**/scripts/**",
    "**/bench/**",
    "**/fixtures/**",
    "**/__fixtures__/**",
    "**/__mocks__/**",
    "**/playground/**",
    "**/playgrounds/**",
    "**/template/**",
    "**/templates/**",
    "**/template-*/**",
    "**/demo/**",
    "**/demos/**",
    "**/sandbox/**",
    "**/sandboxes/**",
];

/// What `not_product` leaves out, in the words of a note.
pub const NOT_PRODUCT_WORDS: &str =
    "tests, examples, fixtures, docs, benchmarks, playgrounds, templates, demos and sandboxes";

/// Code that is not the product, so no map of the project spends a box on it: tests, examples, fixtures, docs,
/// benchmarks, playgrounds, project templates, demos, sandboxes and dot folders (`NOT_PRODUCT_WORDS`).
pub fn not_product(path: &str) -> bool {
    is_test_file(path)
        || matches_any_glob(path, &OVERVIEW_EXCLUDE)
        || matches_any_glob(path, &NOT_DESIGN)
        || path.split('/').any(|segment| segment.starts_with('.'))
}

/// The code files `not_product` leaves out, by the outermost folder that is not the product (`playground`,
/// `packages/create-vite/template-react`), most files first; test files among the product's own files count together.
fn not_product_folders(files: &[&str]) -> Vec<String> {
    let mut count: IndexMap<String, usize> = IndexMap::new();
    for file in files {
        let parts: Vec<&str> = file.split('/').collect();
        let mut i = 1;
        while i < parts.len() && !not_product(&format!("{}/x", parts[..i].join("/"))) {
            i += 1;
        }
        let key = if i < parts.len() {
            tick(&parts[..i].join("/"))
        } else {
            "test files".to_string()
        };
        *count.entry(key).or_insert(0) += 1;
    }
    let mut list: Vec<(String, usize)> = count.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| locale_compare(&a.0, &b.0)));
    list.into_iter()
        .map(|(key, n)| format!("{key} ({n})"))
        .collect()
}

/// `ENTRY_NAMES.test(name)`: file and directory names that usually hold the entry point of a project.
pub fn is_entry_name(name: &str) -> bool {
    matches!(
        name,
        "main"
            | "__main__"
            | "cli"
            | "cmd"
            | "app"
            | "apps"
            | "application"
            | "applications"
            | "index"
            | "server"
    )
}

/// The language of `file` when the index has no references for it (Ruby, PHP): no call can be drawn.
fn no_references(model: &IndexModel, file: Option<&str>) -> Option<String> {
    let language = model.file(file?)?.language.as_str();
    let info = model.index().languages.get(language)?;
    (serde_json::to_value(info.refs).ok()? == json!("none")).then(|| language.to_string())
}

/// A program's `main`: a top-level `main` function, or Java's `main` method of a top-level class.
pub fn is_main_symbol(model: &IndexModel, sym: &IndexedSymbol) -> bool {
    (sym.kind == SymbolKind::Function && sym.path == "main")
        || (sym.kind == SymbolKind::Method
            && sym
                .path
                .strip_suffix(".main")
                .is_some_and(|class| !class.is_empty() && !class.contains('.'))
            && model
                .file(&sym.file)
                .is_some_and(|f| f.language.as_str() == "java"))
}

/// `DraftKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DraftKind {
    Change,
    Repo,
    Path,
    Map,
    Class,
    States,
    Data,
}

pub struct DraftInput<'a> {
    pub explainer: &'a Explainer,
    pub model: &'a IndexModel,
    /// Head text, and (through its second reader) the text at the base of a change.
    pub texts: &'a TextCache<'a>,
    /// The full SHA of each short commit id the explainer records (`provenance.commit`), where git knows it: the
    /// reader of `texts` reads old text at full SHAs only. A map draft uses it to find files that moved.
    pub commits: Option<&'a IndexMap<String, String>>,
}

/// `repo`: where the main path starts when a manifest declares it, and where it is declared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DraftEntry {
    pub id: String,
    pub how: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Draft {
    pub kind: DraftKind,
    /// The `ExplainerPatch`, keys in TypeScript's order.
    pub patch: Value,
    /// What the person running the command should know: what was left out and why. Plain sentences.
    pub notes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<DraftEntry>,
}

// ─── Text ───────────────────────────────────────────────────────────────────────────────────────

pub fn todo(text: &str) -> String {
    format!("TODO: {text}")
}

/// A drawn arrow the draft stores needs a summary (`xpl ready` requires one): what it is for.
fn arrow_summary() -> String {
    todo("one plain sentence: what passes along this arrow and why.")
}

pub fn tick(text: &str) -> String {
    format!("`{text}`")
}

/// A tour note: `### <title>`, a blank line, then the body sentences (a part that starts with a newline: a block).
pub fn note<S: AsRef<str>>(title: &str, body: &[S]) -> String {
    let mut text = String::new();
    for part in body
        .iter()
        .map(AsRef::as_ref)
        .filter(|part| !part.is_empty())
    {
        if !text.is_empty() && !part.starts_with('\n') {
            text.push(' ');
        }
        text.push_str(part);
    }
    format!("### {title}\n\n{text}")
}

/// `` `a`, `b` and `c` `` (at most `max` names, then "and N more").
pub fn name_list<S: AsRef<str>>(names: &[S], max: usize) -> String {
    let unique: IndexSet<&str> = names.iter().map(AsRef::as_ref).collect();
    let shown: Vec<String> = unique.iter().take(max).map(|n| tick(n)).collect();
    join_list(shown, unique.len())
}

/// "a, b and c": names of things that are not code (an outside system), so no code spans.
fn plain_list<S: AsRef<str>>(names: &[S], max: usize) -> String {
    let unique: IndexSet<&str> = names.iter().map(AsRef::as_ref).collect();
    let shown: Vec<String> = unique.iter().take(max).map(|n| n.to_string()).collect();
    join_list(shown, unique.len())
}

fn join_list(shown: Vec<String>, total: usize) -> String {
    let more = total - shown.len();
    if more > 0 {
        return format!("{} and {more} more", shown.join(", "));
    }
    match shown.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// The name a reader knows an element by: a symbol path, a file or directory name.
fn display_name(id: &str) -> String {
    match parse_id(id) {
        ParsedId::Symbol { path, .. } => path.to_string(),
        ParsedId::File { path } | ParsedId::Dir { path } => base_name(path).to_string(),
        _ => id.to_string(),
    }
}

// ─── Ids and stored nodes ───────────────────────────────────────────────────────────────────────

/// A list of an explainer as JavaScript iterates `Array.isArray(x) ? x : []`.
fn list(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// `item?.id` when it is text.
fn id_of(item: &Value) -> Option<&str> {
    item.get("id").and_then(Value::as_str)
}

/// The `TypeError` V8 throws when code reads a property of `null`.
fn null_property(key: &str) -> Error {
    Error::new(format!("Cannot read properties of null (reading '{key}')"))
}

/// Ids already used in the explainer, so a draft never overwrites: `view:x` becomes `view:x-2`.
pub struct FreeIds {
    taken: HashSet<String>,
}

impl FreeIds {
    /// `Err` is the `TypeError` TypeScript throws for a view that is `null`.
    pub fn new(explainer: &Explainer) -> Result<FreeIds, Error> {
        let mut taken = HashSet::new();
        let mut add = |items: Option<&Value>| {
            for item in list(items) {
                if let Some(id) = id_of(item) {
                    taken.insert(id.to_string());
                }
            }
        };
        let map = &explainer.0;
        for key in ["nodes", "edges", "concepts", "views", "tours"] {
            add(map.get(key));
        }
        for view in list(map.get("views")) {
            if view.is_null() {
                return Err(null_property("type"));
            }
            if view.get("type").and_then(Value::as_str) != Some("graph") {
                add(view.get("steps"));
                add(view.get("frames"));
            }
        }
        Ok(FreeIds { taken })
    }

    /// `<prefix>:<slug>`, or `<prefix>:<slug>-2`, `-3`, ... when that is taken.
    pub fn get(&mut self, prefix: &str, slug: &str) -> String {
        let mut id = format!("{prefix}:{slug}");
        let mut n = 2;
        while self.taken.contains(&id) {
            id = format!("{prefix}:{slug}-{n}");
            n += 1;
        }
        self.taken.insert(id.clone());
        id
    }
}

pub fn stored_node_ids(explainer: &Explainer) -> HashSet<String> {
    list(explainer.0.get("nodes"))
        .iter()
        .filter_map(id_of)
        .map(str::to_string)
        .collect()
}

/// An overlay with a TODO summary, unless the explainer already stores the node (its text stays as it is).
fn overlay(
    stored: &HashSet<String>,
    id: &str,
    summary: String,
    anchors: &[Option<AnchorInput>],
) -> Option<Value> {
    if stored.contains(id) {
        return None;
    }
    let list: Vec<Value> = anchors.iter().flatten().map(anchor_value).collect();
    let mut node = Map::new();
    node.insert("id".into(), json!(id));
    node.insert("summary".into(), json!(summary));
    if !list.is_empty() {
        node.insert("anchors".into(), Value::Array(list));
    }
    Some(Value::Object(node))
}

// ─── Anchors ────────────────────────────────────────────────────────────────────────────────────

/// An anchor as the drafts write it: `file`, `symbol`, `at`, `span`, `role` (then `find` and `hash`, which no draft
/// sets).
pub fn anchor_value(anchor: &AnchorInput) -> Value {
    let mut map = Map::new();
    map.insert("file".into(), json!(anchor.file));
    if let Some(symbol) = &anchor.symbol {
        map.insert("symbol".into(), json!(symbol));
    }
    if let Some(at) = anchor.at {
        map.insert("at".into(), json!(at));
    }
    if let Some(span) = &anchor.span {
        map.insert("span".into(), json!({ "from": span.from, "to": span.to }));
    }
    map.insert("role".into(), json!(anchor.role));
    if let Some(find) = &anchor.find {
        map.insert("find".into(), json!(find));
    }
    if let Some(hash) = &anchor.hash {
        map.insert("hash".into(), json!(hash));
    }
    Value::Object(map)
}

fn anchor_values<'a>(anchors: impl IntoIterator<Item = &'a AnchorInput>) -> Value {
    Value::Array(anchors.into_iter().map(anchor_value).collect())
}

/// `lines[n - 1] ?? ""`.
fn line_at(lines: &SourceText, n: i64) -> &str {
    if n < 1 {
        return "";
    }
    lines.line((n - 1) as usize).unwrap_or("")
}

/// `start..end` without the blank lines at either end (a span on a blank line is probably off by one).
fn trim_blank(lines: Option<&SourceText>, mut start: i64, mut end: i64) -> Option<(i64, i64)> {
    if start > end {
        return None;
    }
    let Some(lines) = lines else {
        return Some((start, end));
    };
    let blank = |n: i64| js_trim(line_at(lines, n)).is_empty();
    while start <= end && blank(start) {
        start += 1;
    }
    while end >= start && blank(end) {
        end -= 1;
    }
    (start <= end).then_some((start, end))
}

/// Lines `start..end` (1-based) of a symbol: the whole symbol when they cover it, else a span from its first line.
pub fn symbol_lines(
    texts: &TextCache,
    sym: &IndexedSymbol,
    start: i64,
    end: i64,
    role: AnchorRole,
) -> Option<AnchorInput> {
    let text = texts.lines(&sym.file);
    let (first, last) = trim_blank(
        text.as_deref(),
        start.max(sym.range.start_line),
        end.min(sym.range.end_line),
    )?;
    let whole = first == sym.range.start_line && last == sym.range.end_line;
    Some(AnchorInput {
        symbol: Some(sym.path.clone()),
        span: (!whole).then_some(Span {
            from: first - sym.range.start_line,
            to: last - sym.range.start_line,
        }),
        ..AnchorInput::new(sym.file.clone(), role)
    })
}

/// The first line of a symbol after its decorators (`def handle(...)`, `async send(...)`).
pub fn signature(texts: &TextCache, sym: &IndexedSymbol) -> Option<AnchorInput> {
    static DECORATOR: LazyLock<Regex> = LazyLock::new(|| crate::outside::js_regex(r"^{S}*(@|$)"));
    let text = texts.lines(&sym.file);
    let mut line = sym.range.start_line;
    while line < sym.range.end_line
        && DECORATOR.is_match(text.as_deref().map_or("", |t| line_at(t, line)))
    {
        line += 1;
    }
    symbol_lines(texts, sym, line, line, AnchorRole::Definition)
}

/// Lines `start..end` of a file, as a span from line 1 (no symbol).
fn file_lines(
    texts: &TextCache,
    file: &str,
    start: i64,
    end: i64,
    role: AnchorRole,
) -> Option<AnchorInput> {
    let text = texts.lines(file);
    let end = end.min(text.as_ref().map_or(end, |t| t.line_count() as i64));
    let (first, last) = trim_blank(text.as_deref(), start.max(1), end)?;
    Some(AnchorInput {
        span: Some(Span {
            from: first - 1,
            to: last - 1,
        }),
        ..AnchorInput::new(file, role)
    })
}

/// Lines of the base version of a changed file (an anchor in the code before the change).
fn base_lines(
    texts: &TextCache,
    change: &ChangeRecord,
    file: &ChangedFile,
    start: i64,
    end: i64,
    role: AnchorRole,
) -> Option<AnchorInput> {
    let text = texts.lines_at(&change.base, base_path_of(file))?;
    let (first, last) = trim_blank(Some(&text), start.max(1), end.min(text.line_count() as i64))?;
    Some(AnchorInput {
        at: Some(AnchorAt::Base),
        span: Some(Span {
            from: first - 1,
            to: last - 1,
        }),
        ..AnchorInput::new(file.path.clone(), role)
    })
}

/// The whole symbol (a config key as `config`).
fn definition(sym: &IndexedSymbol, role: AnchorRole) -> AnchorInput {
    AnchorInput {
        symbol: Some(sym.path.clone()),
        ..AnchorInput::new(
            sym.file.clone(),
            if sym.kind == SymbolKind::Key && role == AnchorRole::Definition {
                AnchorRole::Config
            } else {
                role
            },
        )
    }
}

/// `definition(sym)`.
fn whole(sym: &IndexedSymbol) -> AnchorInput {
    definition(sym, AnchorRole::Definition)
}

/// The lines of a reference site, as a span of the symbol the reference starts in (or of its file).
fn site_anchor(
    model: &IndexModel,
    texts: &TextCache,
    from: &str,
    file: &str,
    start_line: i64,
    end_line: i64,
    role: AnchorRole,
) -> Option<AnchorInput> {
    match model.symbol(from) {
        Some(sym) => symbol_lines(texts, sym, start_line, end_line, role),
        None => file_lines(texts, file, start_line, end_line, role),
    }
}

/// Changed lines grouped into runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cluster {
    pub start: i64,
    pub end: i64,
    pub size: i64,
}

/// Changed lines grouped into runs; lines at most `gap` apart join one run.
fn clusters(lines: &[i64], gap: i64) -> Vec<Cluster> {
    let mut sorted: Vec<i64> = lines
        .iter()
        .copied()
        .collect::<IndexSet<i64>>()
        .into_iter()
        .collect();
    sorted.sort();
    let mut out: Vec<Cluster> = Vec::new();
    for line in sorted {
        match out.last_mut() {
            Some(last) if line - last.end <= gap + 1 => {
                last.end = line;
                last.size += 1;
            }
            _ => out.push(Cluster {
                start: line,
                end: line,
                size: 1,
            }),
        }
    }
    out
}

/// Head lines a hunk list touches, by run: added or edited lines, and the line after a pure deletion.
fn hunk_runs(file: &ChangedFile) -> Vec<Cluster> {
    let mut lines: Vec<i64> = Vec::new();
    for hunk in &file.hunks {
        if hunk.new_lines > 0 {
            lines.extend(hunk.new_start..hunk.new_start + hunk.new_lines);
        } else {
            lines.push(hunk.new_start.max(1));
        }
    }
    clusters(&lines, 3)
}

/// Base lines the hunks remove or rewrite, by run.
fn base_runs(file: &ChangedFile) -> Vec<Cluster> {
    let mut lines: Vec<i64> = Vec::new();
    for hunk in &file.hunks {
        lines.extend(hunk.old_start..hunk.old_start + hunk.old_lines);
    }
    clusters(&lines, 3)
}

/// One anchor in a changed file: its first changed run that holds text (in a symbol when the run lies in one, else as
/// a span of the file), the whole file when no run does (a pure rename), or, for a deleted file or one the index does
/// not hold, the first run of the lines the change removes, in the code before the change. None in a file the index
/// leaves out on purpose (`ChangedFile.excluded`: an exported page, a lockfile): its old text would go into the page
/// for nothing a reader can use.
pub fn changed_file_anchor(
    model: &IndexModel,
    texts: &TextCache,
    change: &ChangeRecord,
    file: &ChangedFile,
    role: AnchorRole,
) -> Option<AnchorInput> {
    changed_file_anchor_in(model, texts, change, file, role, &hunk_runs(file))
}

/// `changedFileAnchor` with its `runs` argument.
fn changed_file_anchor_in(
    model: &IndexModel,
    texts: &TextCache,
    change: &ChangeRecord,
    file: &ChangedFile,
    role: AnchorRole,
    runs: &[Cluster],
) -> Option<AnchorInput> {
    if file.status != ChangeStatus::Deleted && model.has_file(&file.path) {
        for run in runs {
            let anchor = match model.innermost_symbol_at(&file.path, run.start) {
                Some(sym) if sym.range.end_line >= run.end => {
                    symbol_lines(texts, sym, run.start, run.end, role)
                }
                _ => file_lines(texts, &file.path, run.start, run.end, role),
            };
            if anchor.is_some() {
                return anchor;
            }
        }
        return Some(AnchorInput::new(file.path.clone(), role));
    }
    if file.status == ChangeStatus::Added || file.excluded.is_some() {
        return None;
    }
    base_runs(file)
        .iter()
        .find_map(|run| base_lines(texts, change, file, run.start, run.end, role))
}

/// The files of the anchors of a node of the patch.
fn node_files(node: &Value) -> Vec<String> {
    list(node.get("anchors"))
        .iter()
        .filter_map(|a| a.get("file").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// A tour step with at most `DRAFT_LIMITS.code_ranges` code ranges.
pub fn tour_step<S: AsRef<str>>(
    model: &IndexModel,
    id: &str,
    view: &str,
    focus: &[S],
    note_text: &str,
    code: &[Option<AnchorInput>],
) -> Value {
    let ranges: Vec<&AnchorInput> = code
        .iter()
        .flatten()
        .take(DRAFT_LIMITS.code_ranges)
        .collect();
    let primary = ranges
        .iter()
        .find(|a| a.at != Some(AnchorAt::Base) && model.has_file(&a.file));
    let mut step = Map::new();
    step.insert("id".into(), json!(id));
    step.insert("view".into(), json!(view));
    step.insert(
        "focus".into(),
        json!(focus.iter().map(AsRef::as_ref).collect::<Vec<&str>>()),
    );
    step.insert("note".into(), json!(note_text));
    if !ranges.is_empty() {
        step.insert("code".into(), anchor_values(ranges.iter().copied()));
    }
    if let Some(first) = primary {
        step.insert("editor".into(), json!({ "primary": first.file }));
    }
    Value::Object(step)
}

// ─── Self-check ─────────────────────────────────────────────────────────────────────────────────

/// Fields of a patch that hold text for a reader (ids in them are written by hand, so nothing checks them).
const TEXT_FIELDS: [&str; 6] = ["label", "summary", "detail", "title", "note", "question"];

/// What `xpl apply` does not catch in a draft, and a reader would trip over: an id named in a text or a note that
/// exists nowhere (not in the draft, the explainer or the index), and a tour step whose focus is not on its view (a
/// map's boxes; a sequence's participants and steps). Empty when the draft is sound.
pub fn draft_problems(draft: &Draft, explainer: &Explainer, model: &IndexModel) -> Vec<String> {
    /// An element id written in a text (`grp:ky-changes`, `sym:a.py#f`), up to a space, a quote or a bracket.
    static ID_IN_TEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r#"(?-u:\b)(?:sym|file|dir|grp|view|tour|edge|concept):[^{}`'",;()\[\]]+"#,
            &crate::outside::S[1..crate::outside::S.len() - 1]
        ))
        .expect("a valid pattern")
    });
    static TRAILING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[.:]+$").expect("a valid pattern"));
    let patch = &draft.patch;
    let mut problems: Vec<String> = Vec::new();
    let mut known: HashSet<String> = HashSet::from(["repo".to_string()]);
    let mut views: HashMap<String, &Value> = HashMap::new();
    let empty = Map::new();
    let patch_map = patch.as_object().unwrap_or(&empty);
    for source in [&explainer.0, patch_map] {
        let mut add_all = |items: Option<&Value>| {
            for item in list(items) {
                if let Some(id) = id_of(item) {
                    known.insert(id.to_string());
                }
            }
        };
        for key in ["nodes", "edges", "concepts", "tours", "views"] {
            add_all(source.get(key));
        }
        for view in list(source.get("views")) {
            // a `null` view throws in `FreeIds` before a draft gets here
            views.insert(xpl_core::util::js_string(view.get("id")), view);
            if view.get("type").and_then(Value::as_str) != Some("graph") {
                add_all(view.get("steps"));
            }
        }
    }
    let exists = |id: &str| -> bool {
        if known.contains(id) {
            return true;
        }
        match parse_id(id) {
            ParsedId::File { path } => model.has_file(path),
            ParsedId::Dir { path } => model.has_directory(path),
            ParsedId::Symbol { file, path, .. } => {
                if model
                    .symbol(&symbol_id_for_element_id(id).unwrap_or_default())
                    .is_some()
                {
                    return true;
                }
                // a test named in words ("sym:test/a.ts#limits the body") ends at the first space in a text
                let prefix = format!("{path} ");
                model
                    .symbols_in_file(file)
                    .iter()
                    .any(|s| s.path.starts_with(&prefix))
            }
            _ => false,
        }
    };
    // the texts a person reads: summaries, labels, titles, notes, and what the command prints
    let mut texts: Vec<&str> = draft.notes.iter().map(String::as_str).collect();
    fn collect<'v>(value: &'v Value, key: &str, texts: &mut Vec<&'v str>) {
        match value {
            Value::String(text) => {
                if TEXT_FIELDS.contains(&key) {
                    texts.push(text);
                }
            }
            Value::Array(items) => {
                for item in items {
                    collect(item, key, texts);
                }
            }
            Value::Object(map) => {
                for (k, v) in js_entries(map) {
                    collect(v, k, texts);
                }
            }
            _ => {}
        }
    }
    collect(patch, "", &mut texts);
    let mut dangling: IndexSet<String> = IndexSet::new();
    for text in texts {
        for found in ID_IN_TEXT.find_iter(text) {
            let id = TRAILING.replace(found.as_str(), "").into_owned();
            if !exists(&id) {
                dangling.insert(id);
            }
        }
    }
    for id in &dangling {
        problems.push(format!("{id} is named but exists nowhere"));
    }
    for tour in list(patch.get("tours")) {
        let tour_id = js_string_of(tour.get("id"));
        for step in list(tour.get("steps")) {
            let step_id = js_string_of(step.get("id"));
            let view_id = js_string_of(step.get("view"));
            let Some(view) = step
                .get("view")
                .and_then(Value::as_str)
                .and_then(|v| views.get(v))
            else {
                problems.push(format!(
                    "{tour_id} step {step_id}: its view {view_id} does not exist"
                ));
                continue;
            };
            let graph = view.get("type").and_then(Value::as_str) == Some("graph");
            if graph && view.get("include").is_none() {
                continue;
            }
            let on: HashSet<&str> = if graph {
                list(view.get("include"))
                    .iter()
                    .filter_map(Value::as_str)
                    .collect()
            } else {
                list(view.get("participants"))
                    .iter()
                    .filter_map(Value::as_str)
                    .chain(list(view.get("steps")).iter().filter_map(id_of))
                    .collect()
            };
            for id in list(step.get("focus")).iter().filter_map(Value::as_str) {
                if !on.contains(id) {
                    problems.push(format!(
                        "{tour_id} step {step_id}: focus {id} is not on {}",
                        js_string_of(view.get("id"))
                    ));
                }
            }
        }
    }
    problems
}

/// `${value}` in a template string.
fn js_string_of(value: Option<&Value>) -> String {
    xpl_core::util::js_string(value)
}

// ─── draft change ───────────────────────────────────────────────────────────────────────────────

/// A box of the change map made from changed code: one symbol, a group of small siblings, or a file.
#[derive(Clone)]
struct ChangeBox {
    /// `sym:`, `grp:` (small changes to methods of one class) or `file:`.
    id: String,
    file: String,
    /// Positions in `ChangeAnalysis::symbols`.
    symbols: Vec<usize>,
    /// Changed lines in it.
    lines: i64,
    status: SymbolChange,
}

/// Unchanged code outside tests that calls (or builds) changed code.
struct Caller {
    id: String,
    file: String,
    /// Where it calls, with the changed symbol it reaches (a position in `ChangeAnalysis::symbols`).
    sites: Vec<(i64, usize)>,
    /// It builds the class whose `__call__` / `handle` changed: the analysis says this is a guess.
    guess: bool,
    precise: bool,
}

/// `Math.min(...lines)`: `Infinity` for none.
fn min_line(lines: impl IntoIterator<Item = i64>) -> f64 {
    lines
        .into_iter()
        .map(|n| n as f64)
        .fold(f64::INFINITY, f64::min)
}

/// `a - b` of two numbers in a comparator: `NaN` (`Infinity - Infinity`) counts as equal.
fn by_number(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
}

fn callers_of(analysis: &ChangeAnalysis) -> Vec<Caller> {
    let mut by_id: IndexMap<String, Caller> = IndexMap::new();
    let mut add = |entry: &xpl_core::CallerEntry, target: usize, guess: bool| {
        if entry.changed.is_some() || is_test_file(&entry.file) {
            return;
        }
        // a type annotation or an `import type` line uses the name, but runs nothing: not a caller
        if entry
            .kinds
            .iter()
            .all(|kind| matches!(kind, ReferenceKind::TypeRef | ReferenceKind::Import))
        {
            return;
        }
        let caller = by_id.entry(entry.id.clone()).or_insert_with(|| Caller {
            id: entry.id.clone(),
            file: entry.file.clone(),
            sites: Vec::new(),
            guess,
            precise: false,
        });
        caller.guess = caller.guess && guess;
        caller.precise = caller.precise || entry.resolution == Resolution::Precise;
        for line in &entry.lines {
            caller.sites.push((*line, target));
        }
    };
    for (at, sym) in analysis.symbols.iter().enumerate() {
        for entry in &sym.callers {
            add(entry, at, false);
        }
        for entry in &sym.via_instance {
            add(entry, at, true);
        }
    }
    let targets = |c: &Caller| {
        c.sites
            .iter()
            .map(|s| analysis.symbols[s.1].id.as_str())
            .collect::<HashSet<&str>>()
            .len()
    };
    let aside = |c: &Caller| matches_any_glob(&c.file, &NOT_DESIGN);
    let mut list: Vec<Caller> = by_id.into_values().collect();
    list.sort_by(|a, b| {
        aside(a)
            .cmp(&aside(b))
            .then(a.guess.cmp(&b.guess))
            .then(b.precise.cmp(&a.precise))
            .then(targets(b).cmp(&targets(a)))
            .then_with(|| cmp(&a.file, &b.file))
            .then_with(|| {
                by_number(
                    min_line(a.sites.iter().map(|s| s.0)),
                    min_line(b.sites.iter().map(|s| s.0)),
                )
            })
    });
    list
}

/// The full site of a call from `caller` at `line` (the index knows where a multi-line call ends).
fn caller_site(
    model: &IndexModel,
    texts: &TextCache,
    caller: &Caller,
    line: i64,
) -> Option<AnchorInput> {
    let from = symbol_id_for_element_id(&caller.id).unwrap_or_else(|| format!("{}#", caller.file));
    let end = model
        .refs_from(&from)
        .iter()
        .find(|r| r.site.start_line == line)
        .map_or(line, |r| r.site.end_line);
    site_anchor(
        model,
        texts,
        &from,
        &caller.file,
        line,
        end,
        AnchorRole::CallSite,
    )
}

/// The anchors of a box: its changed lines (up to `max` runs), or the whole symbol when it is new.
fn box_anchors(
    model: &IndexModel,
    texts: &TextCache,
    analysis: &ChangeAnalysis,
    item: &ChangeBox,
    max: usize,
    role: AnchorRole,
) -> Vec<AnchorInput> {
    let mut runs: Vec<(Cluster, Option<&IndexedSymbol>)> = Vec::new();
    for at in &item.symbols {
        let sym = &analysis.symbols[*at];
        for run in clusters(&sym.lines, 3) {
            runs.push((run, model.symbol(&sym.symbol_id)));
        }
    }
    runs.sort_by(|a, b| b.0.size.cmp(&a.0.size).then(a.0.start.cmp(&b.0.start)));
    runs.truncate(max);
    runs.sort_by(|a, b| match (a.1, b.1) {
        (Some(x), Some(y)) if x.file != y.file => cmp(&x.file, &y.file),
        _ => a.0.start.cmp(&b.0.start),
    });
    let mut out = Vec::new();
    for (run, sym) in runs {
        let Some(sym) = sym else { continue };
        let whole = item.status == SymbolChange::New
            || (run.start <= sym.range.start_line && run.end >= sym.range.end_line);
        let anchor = if whole {
            Some(definition(sym, role))
        } else {
            symbol_lines(texts, sym, run.start, run.end, role)
        };
        out.extend(anchor);
    }
    out
}

/// The order to read changed pieces in: from the ones outside code reaches, down the calls between them. Boxes are
/// positions in `boxes`.
fn call_order(boxes: &[ChangeBox], analysis: &ChangeAnalysis) -> Vec<usize> {
    let mut box_of: HashMap<&str, usize> = HashMap::new();
    for (at, item) in boxes.iter().enumerate() {
        for sym in &item.symbols {
            box_of.insert(analysis.symbols[*sym].id.as_str(), at);
        }
    }
    let mut callees: IndexMap<usize, Vec<(usize, f64)>> = IndexMap::new();
    let mut called: HashSet<usize> = HashSet::new();
    for sym in &analysis.symbols {
        let Some(&target) = box_of.get(sym.id.as_str()) else {
            continue;
        };
        for entry in sym.callers.iter().chain(&sym.via_instance) {
            let from = if entry.changed.is_some() {
                box_of.get(entry.id.as_str()).copied()
            } else {
                None
            };
            let Some(from) = from.filter(|from| *from != target) else {
                continue;
            };
            callees
                .entry(from)
                .or_default()
                .push((target, min_line(entry.lines.iter().copied())));
            called.insert(target);
        }
    }
    let reached = |at: usize| {
        boxes[at].symbols.iter().any(|s| {
            let sym = &analysis.symbols[*s];
            sym.callers
                .iter()
                .chain(&sym.via_instance)
                .any(|c| c.changed.is_none())
        })
    };
    // first the pieces outside code reaches, then those that call other pieces, then the biggest
    let mut roots: Vec<usize> = (0..boxes.len()).filter(|at| !called.contains(at)).collect();
    roots.sort_by(|a, b| {
        reached(*b)
            .cmp(&reached(*a))
            .then(callees.contains_key(b).cmp(&callees.contains_key(a)))
            .then(boxes[*b].lines.cmp(&boxes[*a].lines))
            .then(a.cmp(b))
    });
    // depth first: each piece, then the pieces it calls, in the order of the calls
    fn visit(
        at: usize,
        callees: &IndexMap<usize, Vec<(usize, f64)>>,
        seen: &mut HashSet<usize>,
        out: &mut Vec<usize>,
    ) {
        if !seen.insert(at) {
            return;
        }
        out.push(at);
        let mut list = callees.get(&at).cloned().unwrap_or_default();
        list.sort_by(|a, b| by_number(a.1, b.1));
        for (callee, _) in list {
            visit(callee, callees, seen, out);
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        visit(root, &callees, &mut seen, &mut out);
    }
    for at in 0..boxes.len() {
        visit(at, &callees, &mut seen, &mut out);
    }
    out
}

/// The code before the change of the first changed symbol of a run that lost lines: the first hunk inside it that
/// removes or rewrites lines that hold text, as a base anchor. None when every hunk only adds lines.
fn removed_lines(
    texts: &TextCache,
    change: &ChangeRecord,
    analysis: &ChangeAnalysis,
    run: &[&ChangeBox],
) -> Option<AnchorInput> {
    for at in run.iter().flat_map(|item| &item.symbols) {
        let sym = &analysis.symbols[*at];
        let Some(file) = change.files.iter().find(|f| f.path == sym.file) else {
            continue;
        };
        for hunk in &file.hunks {
            let end = hunk.new_start + hunk.new_lines.max(1) - 1;
            if hunk.old_lines == 0
                || end < sym.range.start_line
                || hunk.new_start > sym.range.end_line
            {
                continue;
            }
            let anchor = base_lines(
                texts,
                change,
                file,
                hunk.old_start,
                hunk.old_start + hunk.old_lines - 1,
                AnchorRole::Definition,
            );
            if anchor.is_some() {
                return anchor;
            }
        }
    }
    None
}

/// A unit of callers on the change map: one caller, or the callers of one file.
struct CallerUnit {
    id: String,
    /// Positions in the list of all callers.
    callers: Vec<usize>,
}

/// `/^[_#]/.test(name)`.
fn private_name(name: &str) -> bool {
    name.starts_with('_') || name.starts_with('#')
}

fn is_callable(kind: SymbolKind) -> bool {
    matches!(kind, SymbolKind::Method | SymbolKind::Function)
}

pub fn draft_change(input: &DraftInput, change: &ChangeRecord) -> Result<Draft, Error> {
    let DraftInput {
        explainer,
        model,
        texts,
        ..
    } = *input;
    let l = &DRAFT_LIMITS;
    let get_text = |file: &str| texts.text(file).map(|t| t.as_str().to_string());
    let analysis = analyze_change(change, model, Some(&get_text));
    let symbols = &analysis.symbols;
    let mut ids = FreeIds::new(explainer)?;
    let stored = stored_node_ids(explainer);
    let mut notes: Vec<String> = Vec::new();
    let mut nodes: Vec<Value> = Vec::new();
    let changed_file: HashMap<&str, &ChangedFile> = change
        .files
        .iter()
        .rev()
        .map(|f| (f.path.as_str(), f))
        .collect();
    // `new Map(...)` keeps the last of two entries with one path
    let changed_file = |path: &str| changed_file.get(path).copied();

    // ── the tests: one group box ──
    let test_files: Vec<&xpl_core::ChangedFileSummary> =
        analysis.files.iter().filter(|f| f.test).collect();
    let changed_tests = &analysis.test_symbols;
    let mut test_members: Vec<String> = Vec::new();
    let mut test_anchors: Vec<AnchorInput> = Vec::new();
    let mut test_label = "Tests of this change";
    let test_summary: String;
    if !changed_tests.is_empty() || test_files.iter().any(|f| f.indexed) {
        let news = changed_tests
            .iter()
            .filter(|t| t.status == SymbolChange::New)
            .count();
        for file in &test_files {
            let own: Vec<_> = changed_tests
                .iter()
                .filter(|t| t.file == file.path)
                .collect();
            if !own.is_empty() {
                test_members.extend(own.iter().map(|t| t.id.clone()));
                for t in own.iter().take(3) {
                    if let Some(sym) = model.symbol(&t.symbol_id) {
                        test_anchors.push(definition(sym, AnchorRole::Test));
                    }
                }
            } else if file.indexed {
                test_members.push(format!("file:{}", file.path));
            }
        }
        test_summary = format!(
            "{}: {}",
            if news > 0 { "New" } else { "Changed" },
            todo(&format!(
                "what these tests check ({news} new, {} changed test functions).",
                changed_tests.len() - news
            ))
        );
    } else {
        // no test changed: the tests that use the changed code
        let used: IndexSet<&str> = symbols
            .iter()
            .flat_map(|s| s.tests.iter().map(|t| t.id.as_str()))
            .collect();
        test_members.extend(used.iter().take(8).map(|s| s.to_string()));
        for id in used.iter().take(2) {
            if let Some(sym) = model.symbol(&symbol_id_for_element_id(id).unwrap_or_default()) {
                test_anchors.push(definition(sym, AnchorRole::Test));
            }
        }
        test_label = "Tests that use the changed code";
        test_summary = format!(
            "Unchanged: {}",
            todo("what these tests check, and whether they reach the change.")
        );
    }
    // every changed test file gets an anchor: a changed line, or a removed one for a deleted file
    for file in &test_files {
        if test_anchors.iter().any(|a| a.file == file.path) {
            continue;
        }
        if let Some(anchor) = changed_file(&file.path)
            .and_then(|record| changed_file_anchor(model, texts, change, record, AnchorRole::Test))
        {
            test_anchors.push(anchor);
        }
    }
    let has_test_box = !test_members.is_empty();
    let test_group = has_test_box.then(|| ids.get("grp", "change-tests"));

    // ── the changed code: symbol boxes, files when there are too many ──
    let all_callers = callers_of(&analysis);
    let map_callers: Vec<usize> = (0..all_callers.len())
        .filter(|c| !matches_any_glob(&all_callers[*c].file, &NOT_DESIGN))
        .collect();
    let change_slots = 1usize.max(
        l.map_boxes
            .saturating_sub(usize::from(has_test_box) + map_callers.len().min(2)),
    );
    // every box made, by position; `boxes` holds the positions of those on the map
    let mut arena: Vec<ChangeBox> = symbols
        .iter()
        .enumerate()
        .map(|(at, sym)| ChangeBox {
            id: sym.id.clone(),
            file: sym.file.clone(),
            symbols: vec![at],
            lines: sym.lines.len() as i64,
            status: sym.status,
        })
        .collect();
    let mut boxes: Vec<usize> = (0..arena.len()).collect();
    // small changes to methods of one class (a few lines each) share one group box, and one tour step
    let small_symbol = |item: &ChangeBox| {
        item.symbols.len() == 1
            && item.status == SymbolChange::Changed
            && item.lines <= l.small_lines
            && is_callable(symbols[item.symbols[0]].kind)
    };
    let mut siblings: IndexMap<String, Vec<usize>> = IndexMap::new();
    for at in &boxes {
        let item = &arena[*at];
        let parent = if small_symbol(item) {
            model.parent_symbol(&symbols[item.symbols[0]].symbol_id)
        } else {
            None
        };
        if let Some(parent) = parent.filter(|p| OWNER_KINDS.contains(&p.kind)) {
            siblings.entry(parent.id.clone()).or_default().push(*at);
        }
    }
    for (parent_id, group) in &siblings {
        if group.len() < 2 {
            continue;
        }
        let Some(parent) = model.symbol(parent_id) else {
            continue;
        };
        let merged = ChangeBox {
            id: ids.get("grp", &format!("{}-changes", path_slug(&parent.path))),
            file: parent.file.clone(),
            symbols: group
                .iter()
                .flat_map(|b| arena[*b].symbols.clone())
                .collect(),
            lines: group.iter().map(|b| arena[*b].lines).sum(),
            status: SymbolChange::Changed,
        };
        arena.push(merged);
        splice_in(&mut boxes, group, arena.len() - 1);
    }
    // too many boxes: the file with the most changed pieces becomes one box (its group boxes too)
    let piece = |item: &ChangeBox| item.id.starts_with("sym:") || item.id.starts_with("grp:");
    while boxes.len() > change_slots {
        let mut counts: IndexMap<&str, usize> = IndexMap::new();
        for at in &boxes {
            if piece(&arena[*at]) {
                *counts.entry(arena[*at].file.as_str()).or_insert(0) += 1;
            }
        }
        let mut counted: Vec<(&str, usize)> = counts.into_iter().collect();
        counted.sort_by_key(|c| std::cmp::Reverse(c.1));
        let (file, count) = counted.first().copied().unwrap_or(("", 0));
        if count < 2 {
            break;
        }
        let file = file.to_string();
        let in_file: Vec<usize> = boxes
            .iter()
            .copied()
            .filter(|b| arena[*b].file == file && piece(&arena[*b]))
            .collect();
        let added = analysis
            .files
            .iter()
            .find(|f| f.path == file)
            .is_some_and(|f| f.status == ChangeStatus::Added);
        let merged = ChangeBox {
            id: format!("file:{file}"),
            file,
            symbols: in_file
                .iter()
                .flat_map(|b| arena[*b].symbols.clone())
                .collect(),
            lines: in_file.iter().map(|b| arena[*b].lines).sum(),
            status: if added {
                SymbolChange::New
            } else {
                SymbolChange::Changed
            },
        };
        arena.push(merged);
        splice_in(&mut boxes, &in_file, arena.len() - 1);
    }
    // a group box left off the map is never written: name its members
    let piece_ids = |item: &ChangeBox| -> Vec<String> {
        if item.id.starts_with("grp:") {
            item.symbols
                .iter()
                .map(|s| symbols[*s].id.clone())
                .collect()
        } else {
            vec![item.id.clone()]
        }
    };
    let mut off_map: Vec<usize> = Vec::new();
    if boxes.len() > change_slots {
        let mut by_size = boxes.clone();
        by_size.sort_by(|a, b| arena[*b].lines.cmp(&arena[*a].lines));
        let keep: HashSet<usize> = by_size.into_iter().take(change_slots).collect();
        off_map = boxes
            .iter()
            .copied()
            .filter(|b| !keep.contains(b))
            .collect();
        boxes.retain(|b| keep.contains(b));
        notes.push(format!(
            "{} changed {} left off the map (at most {} boxes): {}",
            off_map.len(),
            if off_map.len() == 1 {
                "piece is"
            } else {
                "pieces are"
            },
            l.map_boxes,
            off_map
                .iter()
                .flat_map(|b| piece_ids(&arena[*b]))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let boxes: Vec<&ChangeBox> = boxes.iter().map(|b| &arena[*b]).collect();
    let position = |item: &ChangeBox| boxes.iter().position(|b| std::ptr::eq(*b, item));

    // ── the callers on the map (not the ones inside a file box: the box shows them) ──
    let file_boxes: HashSet<&str> = boxes
        .iter()
        .filter(|b| b.id.starts_with("file:"))
        .map(|b| b.file.as_str())
        .collect();
    let shown_callers: Vec<usize> = map_callers
        .iter()
        .copied()
        .filter(|c| !file_boxes.contains(all_callers[*c].file.as_str()))
        .collect();
    let caller_slots = (l.map_boxes as i64 - boxes.len() as i64 - i64::from(has_test_box))
        .min(l.caller_boxes as i64)
        .max(0) as usize;
    let changed_files: HashSet<&str> = boxes.iter().map(|b| b.file.as_str()).collect();
    let mut caller_units: Vec<CallerUnit> = shown_callers
        .iter()
        .map(|c| CallerUnit {
            id: all_callers[*c].id.clone(),
            callers: vec![*c],
        })
        .collect();
    if caller_units.len() > caller_slots {
        // callers in one file share a box (unless changed code lives in that file too)
        let mut units: Vec<CallerUnit> = Vec::new();
        for c in &shown_callers {
            let caller = &all_callers[*c];
            let shared =
                !changed_files.contains(caller.file.as_str()) && caller.id.starts_with("sym:");
            let key = if shared {
                format!("file:{}", caller.file)
            } else {
                caller.id.clone()
            };
            let unit = units
                .iter_mut()
                .find(|u| u.id == key || all_callers[u.callers[0]].file == caller.file);
            match unit {
                Some(unit) if shared => {
                    unit.callers.push(*c);
                    unit.id = format!("file:{}", caller.file);
                }
                _ => units.push(CallerUnit {
                    id: caller.id.clone(),
                    callers: vec![*c],
                }),
            }
        }
        caller_units = units;
    }
    caller_units.truncate(caller_slots);
    let unit_of = |c: usize| caller_units.iter().find(|u| u.callers.contains(&c));
    if !all_callers.is_empty() && caller_units.len() < all_callers.len() {
        let off: Vec<&str> = (0..all_callers.len())
            .filter(|c| unit_of(*c).is_none())
            .map(|c| all_callers[c].id.as_str())
            .collect();
        if !off.is_empty() {
            notes.push(format!("callers left off the map: {}", off.join(", ")));
        }
    }
    if all_callers.iter().any(|c| c.guess) {
        notes.push(
            "callers marked as a guess build the class whose call method changed; the index cannot see that call: check them"
                .to_string(),
        );
    }

    if boxes.is_empty() && !has_test_box && caller_units.is_empty() {
        return Err(Error::new(
            "the change touches no indexed code outside tests and no tests: there is nothing to put on a map",
        ));
    }

    // ── the view ──
    let map_id = ids.get("view", "change-map");
    let include: Vec<String> = boxes
        .iter()
        .map(|b| b.id.clone())
        .chain(caller_units.iter().map(|u| u.id.clone()))
        .chain(test_group.clone())
        .collect::<IndexSet<String>>()
        .into_iter()
        .collect();
    let view = json!({
        "id": map_id,
        "type": "graph",
        "title": "What this change touches",
        "scope": { "root": "repo", "depth": 1 },
        "include": include,
        // a changed default value or type is read or named, not called: without these arrows its box floats
        "edgeKinds": ["calls", "reads", "references", "extends", "implements"],
        "stubs": { "mode": "none" },
    });

    // ── overlays ──
    let display = |at: usize| display_name(&symbols[at].id);
    for item in &boxes {
        let tag = if item.status == SymbolChange::New {
            "New"
        } else {
            "Changed"
        };
        if item.id.starts_with("grp:") {
            let names: Vec<String> = item.symbols.iter().map(|s| display(*s)).collect();
            nodes.push(json!({
                "id": item.id,
                "label": todo(&format!("a name for these {} methods", item.symbols.len())),
                "summary": format!("{tag}: {}", todo(&format!("what changes in {}, in one sentence.", name_list(&names, 4)))),
                "members": item.symbols.iter().map(|s| symbols[*s].id.clone()).collect::<Vec<_>>(),
                "anchors": anchor_values(&box_anchors(model, texts, &analysis, item, 3, AnchorRole::Definition)),
            }));
            continue;
        }
        let summary = if item.symbols.len() == 1 {
            format!(
                "{tag}: {}",
                todo(if item.status == SymbolChange::New {
                    "what it does, in one sentence."
                } else {
                    "what it does now, in one sentence."
                })
            )
        } else {
            let names: Vec<String> = item.symbols.iter().map(|s| display(*s)).collect();
            format!(
                "{tag}: {}",
                todo(&format!(
                    "what changes in this file ({} changed symbols: {}).",
                    item.symbols.len(),
                    name_list(&names, 4)
                ))
            )
        };
        let anchors: Vec<Option<AnchorInput>> =
            box_anchors(model, texts, &analysis, item, 3, AnchorRole::Definition)
                .into_iter()
                .map(Some)
                .collect();
        nodes.extend(overlay(&stored, &item.id, summary, &anchors));
    }
    for unit in &caller_units {
        let targets: Vec<String> = unit
            .callers
            .iter()
            .flat_map(|c| all_callers[*c].sites.iter().map(|s| display(s.1)))
            .collect::<IndexSet<String>>()
            .into_iter()
            .collect();
        let guess = unit.callers.iter().all(|c| all_callers[*c].guess);
        let summary = format!(
            "Unchanged: {} {}",
            todo("how this code reaches the change."),
            if guess {
                format!(
                    "The index shows that it builds the class of {}, a guess.",
                    name_list(&targets, 3)
                )
            } else {
                format!("The index shows that it calls {}.", name_list(&targets, 3))
            }
        );
        let sites: Vec<Option<AnchorInput>> = unit
            .callers
            .iter()
            .flat_map(|c| {
                let caller = &all_callers[*c];
                caller
                    .sites
                    .first()
                    .map(|s| caller_site(model, texts, caller, s.0))
            })
            .take(2)
            .collect();
        nodes.extend(overlay(&stored, &unit.id, summary, &sites));
    }
    if let Some(group) = &test_group {
        let mut node = Map::new();
        node.insert("id".into(), json!(group));
        node.insert("label".into(), json!(test_label));
        node.insert("summary".into(), json!(test_summary));
        node.insert("members".into(), json!(test_members));
        if !test_anchors.is_empty() {
            node.insert("anchors".into(), anchor_values(&test_anchors));
        }
        nodes.push(Value::Object(node));
    }

    // ── the tour, in review order ──
    let main_box: Option<&ChangeBox> = {
        let mut sorted: Vec<&ChangeBox> = boxes.clone();
        sorted.sort_by(|a, b| b.lines.cmp(&a.lines).then(position(a).cmp(&position(b))));
        sorted.first().copied()
    };
    let main_focus: String = main_box
        .map(|b| b.id.clone())
        .or_else(|| caller_units.first().map(|u| u.id.clone()))
        .or_else(|| test_group.clone())
        .unwrap_or_else(|| "undefined".to_string());
    // pieces: the changed boxes in call order; small siblings share a step
    let ordered: Vec<&ChangeBox> = call_order(
        &boxes.iter().map(|b| (*b).clone()).collect::<Vec<_>>(),
        &analysis,
    )
    .into_iter()
    .map(|at| boxes[at])
    .collect();
    // where the change enters: the code outside that calls the first piece (else the biggest one, else any)
    let calls_into = |item: Option<&ChangeBox>| -> Option<usize> {
        let item = item?;
        caller_units.iter().position(|u| {
            u.callers.iter().any(|c| {
                all_callers[*c]
                    .sites
                    .iter()
                    .any(|s| item.symbols.contains(&s.1))
            })
        })
    };
    let entry_unit: Option<&CallerUnit> = calls_into(ordered.first().copied())
        .or_else(|| calls_into(main_box))
        .or((!caller_units.is_empty()).then_some(0))
        .map(|at| &caller_units[at]);
    let other_callers: Vec<usize> = (0..all_callers.len())
        .filter(|c| !entry_unit.is_some_and(|u| u.callers.contains(c)))
        .collect();
    // no caller outside tests (a framework, a library or a variable calls it): the changed public function or
    // method closest to callers, else the first changed symbol (the boxes hold no tests)
    let callable = |at: usize| is_callable(symbols[at].kind);
    let is_public = |at: usize| {
        let name = display(at);
        !private_name(name.rsplit('.').next().unwrap_or(""))
    };
    let entry_symbol: Option<usize> = if entry_unit.is_some() {
        None
    } else {
        ordered
            .iter()
            .flat_map(|b| b.symbols.iter().copied())
            .find(|s| callable(*s) && is_public(*s))
            .or_else(|| ordered.first().and_then(|b| b.symbols.first().copied()))
    };
    let entry_box: Option<&ChangeBox> =
        entry_symbol.and_then(|s| ordered.iter().copied().find(|b| b.symbols.contains(&s)));

    let small = |item: &ChangeBox| {
        let kind = symbols[item.symbols[0]].kind;
        item.symbols.len() == 1
            && item.lines <= l.small_lines
            && (item.status == SymbolChange::Changed
                || matches!(kind, SymbolKind::Variable | SymbolKind::Key))
            && matches!(
                kind,
                SymbolKind::Method | SymbolKind::Function | SymbolKind::Variable | SymbolKind::Key
            )
    };
    let parent_of = |item: &ChangeBox| {
        model
            .parent_symbol(&symbols[item.symbols[0]].symbol_id)
            .map_or(String::new(), |p| p.id.clone())
    };
    let mut pieces: Vec<Vec<&ChangeBox>> = Vec::new();
    for item in &ordered {
        if let Some(run) = pieces.last_mut() {
            let last = *run.last().expect("a run is never empty");
            if run.len() < l.merge_small
                && small(last)
                && small(item)
                && last.file == item.file
                && parent_of(last) == parent_of(item)
            {
                run.push(item);
                continue;
            }
        }
        pieces.push(vec![item]);
    }

    // leftovers: changed files that no box or test anchor covers yet (module-level changes, deleted files, ...)
    let covered: HashSet<String> = nodes
        .iter()
        .flat_map(node_files)
        .chain(test_anchors.iter().map(|a| a.file.clone()))
        .collect();
    let mut leftovers: Vec<(String, AnchorInput)> = Vec::new();
    let mut unanchored: Vec<&ChangedFile> = Vec::new();
    for file in &analysis.files {
        if file.test || covered.contains(&file.path) {
            continue;
        }
        let Some(record) = changed_file(&file.path) else {
            continue;
        };
        let runs = if file.outside.is_empty() {
            hunk_runs(record)
        } else {
            clusters(&file.outside, 3)
        };
        match changed_file_anchor_in(model, texts, change, record, AnchorRole::Usage, &runs) {
            Some(anchor) => leftovers.push((file.path.clone(), anchor)),
            None => unanchored.push(record),
        }
    }
    if !unanchored.is_empty() {
        notes.push(format!(
            "no anchor in the changed files the index does not hold: {}",
            unanchored
                .iter()
                .map(|f| format!("{} ({})", f.path, not_analyzed_reason(f.excluded)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let other_steps = 2.min(leftovers.len().div_ceil(l.code_ranges));

    let fixed =
        1 + usize::from(entry_unit.is_some() || entry_box.is_some()) + 1 + 1 + 1 + other_steps;
    let piece_budget = l.change_steps.saturating_sub(fixed);
    let mut skipped: Vec<&ChangeBox> = Vec::new();
    while pieces.len() > piece_budget {
        let size = |run: &Vec<&ChangeBox>| run.iter().map(|b| b.lines).sum::<i64>();
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.sort_by_key(|at| size(&pieces[*at]));
        let smallest = pieces.remove(order[0]);
        skipped.extend(smallest);
    }
    if !skipped.is_empty() {
        notes.push(format!(
            "no tour step of its own (at most {} steps): {}",
            l.change_steps,
            skipped
                .iter()
                .map(|b| b.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let mut steps: Vec<Value> = Vec::new();
    // t10, t20, ...: a step inserted later takes a free number between its neighbours (t15)
    let next = |steps: &Vec<Value>| format!("t{}", (steps.len() + 1) * 10);

    // 1. what changes for users
    let mut top_runs: Vec<(usize, SymbolChange, Cluster)> = boxes
        .iter()
        .flat_map(|item| {
            item.symbols.iter().flat_map(move |sym| {
                clusters(&symbols[*sym].lines, 3)
                    .into_iter()
                    .map(move |run| (*sym, item.status, run))
            })
        })
        .collect();
    top_runs.sort_by_key(|r| std::cmp::Reverse(r.2.size));
    top_runs.truncate(l.code_ranges);
    let first_code: Vec<Option<AnchorInput>> = top_runs
        .iter()
        .filter_map(|(at, status, run)| {
            let sym = model.symbol(&symbols[*at].symbol_id)?;
            Some(if *status == SymbolChange::New {
                Some(whole(sym))
            } else {
                symbol_lines(texts, sym, run.start, run.end, AnchorRole::Definition)
            })
        })
        .collect();
    let also_changed: Vec<String> = off_map
        .iter()
        .map(|b| &arena[*b])
        .chain(skipped.iter().copied())
        .flat_map(piece_ids)
        .map(|id| display_name(&id))
        .collect();
    let code = if first_code.is_empty() {
        leftovers
            .iter()
            .take(1)
            .map(|l| Some(l.1.clone()))
            .collect()
    } else {
        first_code
    };
    steps.push(tour_step(
        model,
        &next(&steps),
        &map_id,
        &[&main_focus],
        &note(
            &todo("what changes for users, as a plain statement"),
            &[
                todo("the behavior change: before, a user saw one thing; now, another. Give an input that shows it."),
                if also_changed.is_empty() {
                    String::new()
                } else {
                    format!(
                        "Also changed: {}. {}",
                        name_list(&also_changed, l.names),
                        todo("say what they change, or why the tour skips them.")
                    )
                },
            ],
        ),
        &code,
    ));

    // 2. where the change enters
    if let Some(unit) = entry_unit {
        let reach: Vec<String> = unit
            .callers
            .iter()
            .flat_map(|c| all_callers[*c].sites.iter().map(|s| display(s.1)))
            .collect();
        let guess = unit.callers.iter().all(|c| all_callers[*c].guess);
        let code: Vec<Option<AnchorInput>> = unit
            .callers
            .iter()
            .flat_map(|c| {
                let caller = &all_callers[*c];
                caller
                    .sites
                    .first()
                    .map(|s| caller_site(model, texts, caller, s.0))
            })
            .collect();
        steps.push(tour_step(
            model,
            &next(&steps),
            &map_id,
            &[&unit.id],
            &note(
                &todo("where the change enters, as a plain statement"),
                &[
                    todo(&format!(
                        "how a request or a call from outside reaches {} through this code.",
                        name_list(&reach, 3)
                    )),
                    if guess {
                        format!(
                            "The index shows that {} builds the class, a guess: {}",
                            tick(&display_name(&unit.id)),
                            todo("check that the changed method runs from here.")
                        )
                    } else {
                        String::new()
                    },
                ],
            ),
            &code,
        ));
    } else if let (Some(entry), Some(entry_box)) = (entry_symbol, entry_box) {
        let sym = model.symbol(&symbols[entry].symbol_id);
        steps.push(tour_step(
            model,
            &next(&steps),
            &map_id,
            &[&entry_box.id],
            &note(
                &todo("where the change enters, as a plain statement"),
                &[
                    format!(
                        "The index shows no caller of {} outside tests.",
                        tick(&display(entry))
                    ),
                    todo("who calls it. Search for its name, or for the line that hands it to a framework or a library. Anchor that line."),
                ],
            ),
            &[sym.and_then(|sym| signature(texts, sym))],
        ));
    }

    // 3+. one step per changed piece
    for run in &pieces {
        let first = run[0];
        let names: Vec<String> = run
            .iter()
            .flat_map(|b| b.symbols.iter().map(|s| display(*s)))
            .collect();
        let fresh = run.iter().all(|b| b.status == SymbolChange::New);
        let before = if fresh {
            None
        } else {
            removed_lines(texts, change, &analysis, run)
        };
        let mut code: Vec<Option<AnchorInput>> = vec![before.clone()];
        if run.len() == 1 {
            code.extend(
                box_anchors(
                    model,
                    texts,
                    &analysis,
                    first,
                    l.code_ranges,
                    AnchorRole::Definition,
                )
                .into_iter()
                .map(Some),
            );
        } else {
            for item in run.iter().take(l.code_ranges) {
                code.extend(
                    box_anchors(model, texts, &analysis, item, 1, AnchorRole::Definition)
                        .into_iter()
                        .map(Some),
                );
            }
        }
        steps.push(tour_step(
            model,
            &next(&steps),
            &map_id,
            &[&first.id],
            &note(
                &todo(if fresh {
                    "what the new code does, as a plain statement"
                } else {
                    "what this piece does differently, as a plain statement"
                }),
                &[
                    if fresh {
                        todo(&format!("what {} adds, and which code uses it.", tick(&names[0])))
                    } else {
                        todo(if before.is_some() {
                            "Before: what the old code did (the first code link shows it). Now: what the new code does."
                        } else {
                            "Before: what the old code did (read it with `xpl show --at base`). Now: what the new code does."
                        })
                    },
                    if names.len() > 1 && !fresh {
                        format!(
                            "{} change in a few lines each: {}",
                            name_list(&names, l.names),
                            todo("say what they have in common, or give each its own step.")
                        )
                    } else {
                        String::new()
                    },
                ],
            ),
            &code,
        ));
    }

    // the other changed files (module-level code, files left off the map, deleted files)
    let in_steps = &leftovers[..leftovers.len().min(other_steps * l.code_ranges)];
    for chunk in in_steps.chunks(l.code_ranges).take(other_steps) {
        let first_path = &chunk[0].0;
        let file_id = format!("file:{first_path}");
        // a step focuses a box of its map: the file when it is one, else the main box
        let focus = if include.contains(&file_id) {
            file_id
        } else {
            main_focus.clone()
        };
        let names: Vec<&str> = chunk.iter().map(|c| base_name(&c.0)).collect();
        let code: Vec<Option<AnchorInput>> = chunk.iter().map(|c| Some(c.1.clone())).collect();
        steps.push(tour_step(
            model,
            &next(&steps),
            &map_id,
            &[&focus],
            &note(
                &todo("what the other changed files do, as a plain statement"),
                &[
                    format!(
                        "Changed outside the boxes of the map: {}.",
                        name_list(&names, l.names)
                    ),
                    todo("say whether each one matters to a reader of this change."),
                ],
            ),
            &code,
        ));
    }
    // leftovers beyond the steps: anchored on an overlay of their file (or, deleted, on the main box)
    for (path, anchor) in &leftovers[in_steps.len()..] {
        let id = format!("file:{path}");
        let host = if model.has_file(path) {
            id
        } else {
            main_focus.clone()
        };
        if let Some(existing) = nodes.iter_mut().find(|n| id_of(n) == Some(host.as_str())) {
            let mut anchors: Vec<Value> = list(existing.get("anchors")).to_vec();
            anchors.push(anchor_value(anchor));
            if let Some(map) = existing.as_object_mut() {
                map.insert("anchors".into(), Value::Array(anchors));
            }
        } else if !stored.contains(&host) {
            nodes.push(json!({
                "id": host,
                "summary": format!("Changed: {}", todo("what changes in this file.")),
                "anchors": [anchor_value(anchor)],
            }));
        } else {
            notes.push(format!(
                "no anchor for {path}: {host} is already explained, so the draft leaves it alone"
            ));
        }
    }

    // who else is affected: always a step, since §5 of explain-change.md asks for more than callers
    if other_callers.is_empty() {
        let entry_name = entry_unit.map(|u| display_name(&u.id));
        // the changed types and the other changed symbols: their readers and siblings are the next place to look
        let shown: Vec<&IndexedSymbol> = (0..symbols.len())
            .filter(|s| !callable(*s))
            .chain((0..symbols.len()).filter(|s| callable(*s)))
            .filter_map(|s| model.symbol(&symbols[s].symbol_id))
            .collect();
        let code: Vec<Option<AnchorInput>> = shown
            .iter()
            .take(l.code_ranges)
            .map(|sym| Some(whole(sym)))
            .collect();
        steps.push(tour_step(
            model,
            &next(&steps),
            &map_id,
            &[&main_focus],
            &note(
                &todo("who else is affected, as a plain statement"),
                &[
                    match &entry_name {
                        Some(name) => format!(
                            "Callers outside tests: none beyond the entry, {} (the index shows no other).",
                            tick(name)
                        ),
                        None => "Callers outside tests: none found in the index.".to_string(),
                    },
                    todo("who reads a changed result or type, and which public entry points expose the change. Which sibling code still works the old way (explain-change.md §5)?"),
                ],
            ),
            &code,
        ));
    } else {
        let on_map = other_callers.iter().find_map(|c| unit_of(*c));
        let names: Vec<String> = other_callers
            .iter()
            .map(|c| display_name(unit_of(*c).map_or(&all_callers[*c].id, |u| &u.id)))
            .collect();
        let guesses: Vec<String> = other_callers
            .iter()
            .filter(|c| all_callers[**c].guess)
            .map(|c| display_name(&all_callers[*c].id))
            .collect();
        let code: Vec<Option<AnchorInput>> = other_callers
            .iter()
            .take(l.code_ranges)
            .map(|c| {
                let caller = &all_callers[*c];
                caller_site(model, texts, caller, caller.sites[0].0)
            })
            .collect();
        steps.push(tour_step(
            model,
            &next(&steps),
            &map_id,
            &[on_map.map_or(&main_focus, |u| &u.id)],
            &note(
                &todo("who else is affected, as a plain statement"),
                &[
                    format!("Callers outside tests: {}.", name_list(&names, l.names)),
                    todo("what each one does with the changed code; anchor the ones that now behave differently."),
                    if guesses.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "{} build the class, a guess: {}",
                            name_list(&guesses, 3),
                            todo("check them.")
                        )
                    },
                ],
            ),
            &code,
        ));
    }

    // tests and gaps
    let untested: Vec<String> = analysis
        .untested
        .iter()
        .map(|id| display_name(id))
        .collect();
    let code: Vec<Option<AnchorInput>> = if test_anchors.is_empty() {
        symbols
            .iter()
            .take(l.code_ranges)
            .map(|s| model.symbol(&s.symbol_id).map(whole))
            .collect()
    } else {
        test_anchors.iter().cloned().map(Some).collect()
    };
    steps.push(tour_step(
        model,
        &next(&steps),
        &map_id,
        &[test_group.as_ref().unwrap_or(&main_focus)],
        &note(
            &todo("what the tests cover, as a plain statement"),
            &[
                todo("which test checks each behavior change, and whether the new branches are tested."),
                if untested.is_empty() {
                    String::new()
                } else {
                    format!(
                        "No indexed test reference found for {}: {}",
                        name_list(&untested, l.names),
                        todo("check whether tests of other code exercise these symbols.")
                    )
                },
            ],
        ),
        &code,
    ));

    // risks and open questions
    let main_sym = main_box.and_then(|b| model.symbol(&symbols[b.symbols[0]].symbol_id));
    let entry_caller = entry_unit.map(|u| &all_callers[u.callers[0]]);
    steps.push(tour_step(
        model,
        &next(&steps),
        &map_id,
        &[&main_focus],
        &note(
            &todo("the worst realistic failure, as a plain statement"),
            &[
                todo("the input that triggers it, checked against the code."),
                todo("edge cases, inputs that still behave the old way, and open questions."),
            ],
        ),
        &[
            main_sym.map(whole),
            entry_caller.and_then(|c| caller_site(model, texts, c, c.sites[0].0)),
        ],
    ));

    let tour_id = ids.get("tour", "change");
    let new_tests = changed_tests
        .iter()
        .filter(|t| t.status == SymbolChange::New)
        .count();
    let summary = [
        todo("what changes for users, in one or two sentences."),
        todo("the worst realistic risk, with the input that triggers it."),
        todo(&format!(
            "what the tests cover ({new_tests} new test functions{}",
            if untested.is_empty() {
                ").".to_string()
            } else {
                format!(
                    "; no indexed test reference found for {}).",
                    plural(untested.len(), "changed symbol")
                )
            }
        )),
    ]
    .join(" ");
    let patch = json!({
        "nodes": nodes,
        "views": [view],
        "tours": [{
            "id": tour_id,
            "title": todo("the change in about 8 plain words, for example: config rejects invalid retry delays"),
            "summary": summary,
            "steps": steps,
        }],
    });
    Ok(Draft {
        kind: DraftKind::Change,
        patch,
        notes,
        entry: None,
    })
}

/// `boxes.filter((b) => !group.includes(b))`, then `boxes.splice(at, 0, merged)` where `at` was the position of
/// `group[0]` before the filter.
fn splice_in(boxes: &mut Vec<usize>, group: &[usize], merged: usize) {
    let at = boxes.iter().position(|b| Some(b) == group.first());
    boxes.retain(|b| !group.contains(b));
    // `splice` with a start past the end appends; `-1` (not found) counts from the end
    let at = match at {
        Some(at) => at.min(boxes.len()),
        None => boxes.len().saturating_sub(1),
    };
    boxes.insert(at, merged);
}

// ─── draft repo ─────────────────────────────────────────────────────────────────────────────────

/// A part of a service map: a folder or a file. Units are compared by identity (`Rc::ptr_eq`), as TypeScript does:
/// a unit two services share is one object.
#[derive(Debug)]
struct Unit {
    id: String,
    path: String,
    dir: bool,
    /// Code files in it (not tests, docs, examples or benchmarks).
    files: Vec<String>,
}

type UnitRef = Rc<Unit>;

/// The key of a unit in a map by identity.
fn key_of(unit: &UnitRef) -> *const Unit {
    Rc::as_ptr(unit)
}

/// The inside of `[...]`: a JavaScript `\s` to put in a character class.
fn s_class() -> &'static str {
    &crate::outside::S[1..crate::outside::S.len() - 1]
}

/// Where the project says what it is: the first paragraph of prose in the README (after the logo, badges and links),
/// else the description in the package metadata, else the metadata file.
pub fn about_anchor(model: &IndexModel, texts: &TextCache) -> Option<AnchorInput> {
    static PROSE: LazyLock<Regex> =
        LazyLock::new(|| crate::outside::js_regex(r"[A-Za-z]{3,}{DOT}*{S}{DOT}*[A-Za-z]{3,}"));
    static NOT_PROSE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:<|!\[|\[!\[|\||-{3,}|={3,}|```|\*\*[A-Z][0-9A-Za-z_ ]*\*\*:)")
            .expect("a valid pattern")
    });
    static HEADING: LazyLock<Regex> = LazyLock::new(|| crate::outside::js_regex(r"^#{1,3}{S}"));
    let root_files = model.dir_children("").files;
    let readme = root_files.iter().find(|f| is_readme(f));
    if let Some(readme) = readme {
        if let Some(lines) = texts.lines(readme) {
            let prose = |line: &str| {
                let text = js_trim(line);
                PROSE.is_match(text) && !NOT_PROSE.is_match(text)
            };
            let count = lines.line_count();
            if let Some(first) = (0..count).find(|i| prose(lines.line(*i).unwrap_or(""))) {
                let mut end = first;
                while end + 1 < count
                    && !js_trim(lines.line(end + 1).unwrap_or("")).is_empty()
                    && end - first < 7
                {
                    end += 1;
                }
                let heading =
                    first > 0 && HEADING.is_match(js_trim(lines.line(first - 1).unwrap_or("")));
                let start = if heading { first - 1 } else { first };
                return Some(AnchorInput {
                    span: Some(Span {
                        from: start as i64,
                        to: end as i64,
                    }),
                    ..AnchorInput::new(readme.clone(), AnchorRole::Usage)
                });
            }
        }
    }
    for (file, key) in [
        ("pyproject.toml", "project.description"),
        ("package.json", "description"),
        ("Cargo.toml", "package.description"),
    ] {
        if model.symbol_at(file, key).is_some() {
            return Some(AnchorInput {
                symbol: Some(key.to_string()),
                ..AnchorInput::new(file, AnchorRole::Config)
            });
        }
    }
    let metadata = root_files.iter().find(|f| {
        matches!(
            f.as_str(),
            "package.json" | "pyproject.toml" | "go.mod" | "Cargo.toml"
        )
    });
    if let Some(metadata) = metadata {
        return Some(AnchorInput::new(metadata.clone(), AnchorRole::Config));
    }
    readme.and_then(|readme| {
        file_lines(
            texts,
            readme,
            1,
            DRAFT_LIMITS.readme_lines,
            AnchorRole::Usage,
        )
    })
}

/// `SERVICE_PARENTS`: folders whose sub-folders are separate programs (`services/orders`, `apps/web`, `cmd/server`).
fn is_service_parent(name: &str) -> bool {
    matches!(name, "services" | "apps" | "cmd" | "svc" | "microservices")
}

/// `text.replace(/\.[^.]+$/, "")`: without its last extension.
fn without_extension(text: &str) -> &str {
    match text.rfind('.') {
        Some(at) if at + 1 < text.len() => &text[..at],
        _ => text,
    }
}

/// A plain slug from a path or a name (`services/order-api` -> `order-api`).
fn slug_of(text: &str) -> String {
    static CAMEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").expect("a valid pattern"));
    static OTHER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^a-z0-9]+").expect("a valid pattern"));
    let spaced = CAMEL.replace_all(without_extension(base_name(text)), "$1-$2");
    let lower = spaced.to_lowercase();
    let dashed = OTHER.replace_all(&lower, "-");
    let slug = dashed.trim_matches('-');
    if slug.is_empty() {
        return "part".to_string();
    }
    if RESERVED_PREFIXES.contains(&slug) {
        format!("{slug}-part")
    } else {
        slug.to_string()
    }
}

/// One map of the inside of a service: its parts, and the parts that were left off.
struct Inside {
    /// The service box on the system map: a `grp:` (the whole repo is one service) or a `dir:` (one of several).
    service: String,
    /// Where the service's code lives ("" for the whole repo).
    root: String,
    units: Vec<UnitRef>,
    off_map: Vec<UnitRef>,
    view_id: String,
}

/// Number the steps of the draft's new tours after the highest `t<n>` the guide's tours already use, so a step copied
/// from one tour into another keeps an id of its own (step ids are never reused). A tour the guide holds keeps its ids.
/// `Err` is the `TypeError` TypeScript throws on a tour or a step that is `null`.
pub fn continue_step_ids(patch: &mut Value, explainer: &Explainer) -> Result<(), Error> {
    let stored = list(explainer.0.get("tours"));
    let mut last: f64 = 0.0;
    for tour in stored {
        if tour.is_null() {
            return Err(null_property("steps"));
        }
        for step in list(tour.get("steps")) {
            if step.is_null() {
                return Err(null_property("id"));
            }
            // `/^t(\d+)$/.exec(step.id)`: the id as text (`String(undefined)` is "undefined")
            let id = xpl_core::util::js_string(step.get("id"));
            if let Some(n) = id
                .strip_prefix('t')
                .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                last = last.max(n.parse::<f64>().unwrap_or(f64::INFINITY));
            }
        }
    }
    if last == 0.0 {
        return Ok(());
    }
    // `new Set(stored.map((t) => t.id))`: the patch's tour ids are text, so only text ids can match
    let known: HashSet<&str> = stored.iter().filter_map(id_of).collect();
    let Some(tours) = patch.get_mut("tours").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for tour in tours {
        if tour
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| known.contains(id))
        {
            continue;
        }
        let Some(steps) = tour.get_mut("steps").and_then(Value::as_array_mut) else {
            continue;
        };
        for step in steps {
            last += 1.0;
            if let Some(map) = step.as_object_mut() {
                map.insert(
                    "id".into(),
                    json!(format!("t{}", xpl_core::util::js_number_to_string(last))),
                );
            }
        }
    }
    Ok(())
}

/// Steps of a repo tour that `draft repo` leaves for the main path and its risks (the skill's spine, parts 3-4).
pub const PATH_ROOM: usize = 2;

/// Where the work of a library's entry goes: from `start`, down the one callee that reaches nearly all (90%) of what the
/// current function reaches, past builders and thin wrappers, until the calls spread out. For ky: createInstance hands
/// each request to createRequest, which hands it to `Ky.create`, which splits the work between `#run`, the constructor
/// and the body reads. A call to a class is a call to its constructor. Only calls inside code files (`is_code`) count.
fn request_path<'m>(
    model: &'m IndexModel,
    is_code: &dyn Fn(&str) -> bool,
    start: &'m IndexedSymbol,
) -> &'m IndexedSymbol {
    let callable = |sym: Option<&'m IndexedSymbol>| -> Option<&'m IndexedSymbol> {
        let sym = sym?;
        if !is_code(&sym.file) {
            return None;
        }
        match sym.kind {
            SymbolKind::Function | SymbolKind::Method => Some(sym),
            SymbolKind::Class => model.symbol(&format!("{}.constructor", sym.id)),
            _ => None,
        }
    };
    let owner = |id: &str| -> Option<&'m IndexedSymbol> {
        // a call from a closure nested in a function is the function's own (createInstance.ky -> createInstance)
        let mut sym = model.symbol(id);
        while let Some(s) = sym {
            if s.kind == SymbolKind::Function
                && model
                    .parent_symbol(&s.id)
                    .is_some_and(|p| p.kind == SymbolKind::Function)
            {
                sym = model.parent_symbol(&s.id);
            } else {
                break;
            }
        }
        sym
    };
    let mut callees: HashMap<&str, IndexSet<&str>> = HashMap::new();
    for r in model.refs() {
        if r.kind != ReferenceKind::Call {
            continue;
        }
        let (Some(from), Some(to)) = (owner(&r.from), callable(model.symbol(&r.to))) else {
            continue;
        };
        if to.id == from.id || !is_code(&from.file) {
            continue;
        }
        callees
            .entry(from.id.as_str())
            .or_default()
            .insert(to.id.as_str());
    }
    // what a function reaches without passing through the path so far (a retry that calls `#run` again reaches
    // nothing new)
    let reach_of = |id: &str, path: &HashSet<&str>| -> usize {
        let mut seen: HashSet<&str> = HashSet::from([id]);
        let mut queue = vec![id];
        while let Some(at) = queue.pop() {
            for next in callees.get(at).into_iter().flatten() {
                if !seen.contains(next) && !path.contains(next) {
                    queue.push(next);
                    seen.insert(next);
                }
            }
        }
        seen.len() - 1
    };
    let mut current = start;
    let mut visited: HashSet<&str> = HashSet::from([start.id.as_str()]);
    loop {
        let total = reach_of(&current.id, &visited);
        let mut ranked: Vec<(&str, usize)> = callees
            .get(current.id.as_str())
            .into_iter()
            .flatten()
            .filter(|id| !visited.contains(*id))
            .map(|id| (*id, reach_of(id, &visited)))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| locale_compare(a.0, b.0)));
        // a leaf is where the work is done, not a step on the way to it
        let Some(&(best, reach)) = ranked.first() else {
            return current;
        };
        if reach == 0 || ((reach + 1) as f64) / (total as f64) < 0.9 {
            return current;
        }
        let Some(next) = model.symbol(best) else {
            return current;
        };
        current = next;
        visited.insert(best);
    }
}

/// A quoted literal in a file that names a settings file of the repository.
struct SettingsLiteral {
    file: String,
    line: i64,
    path: String,
}

/// The quoted literals in `file` that name a settings file of the repository, with their lines (1-based).
fn settings_literals(
    texts: &TextCache,
    file: &str,
    model: &IndexModel,
    is_code: &dyn Fn(&str) -> bool,
) -> Vec<SettingsLiteral> {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r#"["'`]([^"'`{}]+)["'`]"#, s_class())).expect("a valid pattern")
    });
    /// Settings file extensions a literal path can name.
    static SETTINGS_FILE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9A-Za-z_./-]+\.(?:ya?ml|json|toml|ini|conf|cfg|env)$")
            .expect("a valid pattern")
    });
    /// Files a program names for its build or its tools, not for its settings.
    static MANIFEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|/)(?:package(?:-lock)?\.json|tsconfig[0-9A-Za-z_.-]*\.json|composer\.json|pyproject\.toml|Cargo\.toml|go\.mod)$")
            .expect("a valid pattern")
    });
    let mut out = Vec::new();
    let Some(lines) = texts.lines(file) else {
        return out;
    };
    for (i, text) in lines.lines().enumerate() {
        for m in QUOTED.captures_iter(text) {
            let path = node_path::normalize(&m[1]);
            if SETTINGS_FILE.is_match(&path)
                && !MANIFEST.is_match(&path)
                && model.has_file(&path)
                && !is_code(&path)
            {
                out.push(SettingsLiteral {
                    file: file.to_string(),
                    line: i as i64 + 1,
                    path,
                });
            }
        }
    }
    out
}

/// A box of the architecture keeps its id across drafts: the service and the outside systems are the same things.
fn reuse(ids: &mut FreeIds, stored: &HashSet<String>, prefix: &str, slug: &str) -> String {
    let id = format!("{prefix}:{slug}");
    if stored.contains(&id) {
        id
    } else {
        ids.get(prefix, slug)
    }
}

/// The first of the items with the most of `size` (`[...items].sort((a, b) => size(b) - size(a))[0]`).
fn first_max<T, K: Ord>(items: impl IntoIterator<Item = T>, size: impl Fn(&T) -> K) -> Option<T> {
    let mut best: Option<(T, K)> = None;
    for item in items {
        let k = size(&item);
        if best.as_ref().is_none_or(|(_, b)| k > *b) {
            best = Some((item, k));
        }
    }
    best.map(|(item, _)| item)
}

/// An edge of a drafted map.
fn edge_value(
    id: String,
    from: &str,
    to: &str,
    kind: &str,
    label: String,
    anchors: Value,
) -> Value {
    json!({
        "id": id,
        "from": from,
        "to": to,
        "kind": kind,
        "label": label,
        "summary": arrow_summary(),
        "anchors": anchors,
    })
}

pub fn draft_repo(input: &DraftInput) -> Result<Draft, Error> {
    let DraftInput {
        explainer,
        model,
        texts,
        ..
    } = *input;
    let l = &DRAFT_LIMITS;
    let mut ids = FreeIds::new(explainer)?;
    let stored = stored_node_ids(explainer);
    let mut notes: Vec<String> = vec![
        "the draft guesses the kind of project, its users and its entry points from the code and its import lines: check each in the README and the code".to_string(),
    ];

    // asked about the same few hundred files once per reference, and one answer tries every pattern of
    // `not_product`: remember it per path (TypeScript's compiled RegExps are fast enough without)
    let not_product_of: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    let outside = |path: &str| -> bool {
        if let Some(&known) = not_product_of.borrow().get(path) {
            return known;
        }
        let found = not_product(path);
        not_product_of.borrow_mut().insert(path.to_string(), found);
        found
    };
    let is_code_file = |path: &str| {
        model
            .file(path)
            .is_some_and(|f| is_code_language(f.language.as_str()))
    };
    let is_code = |path: &str| is_code_file(path) && !outside(path);
    let code_under = |dir: &str| -> Vec<String> {
        model
            .files_under(dir)
            .iter()
            .filter(|f| is_code(f))
            .cloned()
            .collect()
    };

    let children = |dir: &str| -> Vec<UnitRef> {
        let found = model.dir_children(dir);
        let mut out: Vec<UnitRef> = Vec::new();
        for start in found.dirs {
            if code_under(start).is_empty() {
                continue;
            }
            // a folder that holds one folder and no code of its own is that folder (cmd -> cmd/jobrunner)
            let mut path: &str = start;
            for _ in 0..32 {
                let inner = model.dir_children(path);
                let code_dirs: Vec<&String> = inner
                    .dirs
                    .iter()
                    .filter(|d| !code_under(d).is_empty())
                    .collect();
                if inner.files.iter().any(|f| is_code(f)) || code_dirs.len() != 1 {
                    break;
                }
                path = code_dirs[0];
            }
            out.push(Rc::new(Unit {
                id: format!("dir:{path}"),
                path: path.to_string(),
                dir: true,
                files: code_under(path),
            }));
        }
        for file in found.files {
            // a file of imports and constants only (a package's `__init__.py`) is not a part of its own
            let body = model.symbols_in_file(file).iter().any(|s| {
                !matches!(
                    s.kind,
                    SymbolKind::Variable | SymbolKind::Key | SymbolKind::Other
                )
            });
            if is_code(file) && body {
                out.push(Rc::new(Unit {
                    id: format!("file:{file}"),
                    path: file.clone(),
                    dir: false,
                    files: vec![file.clone()],
                }));
            }
        }
        out
    };

    // references between code files, for ranking
    let file_of = |id: &str| model.file_of_symbol_id(id);
    let mut file_links: HashMap<&str, usize> = HashMap::new();
    let mut file_between: HashMap<(&str, &str), usize> = HashMap::new();
    let mut symbol_in: HashMap<&str, usize> = HashMap::new();
    for r in model.refs() {
        let (Some(from), Some(to)) = (file_of(&r.from), file_of(&r.to)) else {
            continue;
        };
        if from == to || outside(from) || outside(to) {
            continue;
        }
        *file_links.entry(from).or_insert(0) += 1;
        *file_links.entry(to).or_insert(0) += 1;
        *file_between.entry((from, to)).or_insert(0) += 1;
        // fan-in of top-level symbols from other files
        let mut sym = model.symbol(&r.to);
        while let Some(parent) = sym.and_then(|s| model.parent_symbol(&s.id)) {
            sym = Some(parent);
        }
        if let Some(sym) = sym {
            *symbol_in.entry(sym.id.as_str()).or_insert(0) += 1;
        }
    }
    let links = |u: &Unit| -> usize {
        u.files
            .iter()
            .map(|f| file_links.get(f.as_str()).copied().unwrap_or(0))
            .sum()
    };
    let between = |a: &Unit, b: &Unit| -> usize {
        let mut n = 0;
        for from in &a.files {
            for to in &b.files {
                n += file_between
                    .get(&(from.as_str(), to.as_str()))
                    .copied()
                    .unwrap_or(0);
            }
        }
        n
    };

    // the package folders of a monorepo (`packages/*`): one box per package, not one for them all
    let workspaces: HashSet<String> = workspace_parents(texts).into_iter().collect();

    // The parts of the code under `root`: 4-8 boxes, and what did not fit on the map.
    let parts_of = |root: &str| -> (Vec<UnitRef>, Vec<UnitRef>) {
        let mut units = children(root);
        if root.is_empty() && units.iter().any(|u| u.dir && workspaces.contains(&u.path)) {
            units = units
                .into_iter()
                .flat_map(|u| {
                    if u.dir && workspaces.contains(&u.path) {
                        children(&u.path)
                    } else {
                        vec![u]
                    }
                })
                .collect();
        }
        // one folder for the whole tree (src, the package): start below it
        for _ in 0..8 {
            if !(units.len() == 1 && units[0].dir) {
                break;
            }
            units = children(&units[0].path);
        }
        let replace =
            |units: Vec<UnitRef>, biggest: &UnitRef, inner: Vec<UnitRef>| -> Vec<UnitRef> {
                let mut out = Vec::new();
                let mut inner = Some(inner);
                for u in units {
                    if Rc::ptr_eq(&u, biggest) {
                        out.extend(inner.take().unwrap_or_default());
                    } else {
                        out.push(u);
                    }
                }
                out
            };
        // too few boxes: open the biggest folder, while the map stays at most 8 boxes
        for _ in 0..8 {
            if units.len() >= 4 {
                break;
            }
            let Some(biggest) =
                first_max(units.iter().filter(|u| u.dir), |u| u.files.len()).cloned()
            else {
                break;
            };
            let inner = children(&biggest.path);
            if inner.len() <= 1 || units.len() - 1 + inner.len() > l.map_boxes {
                break;
            }
            units = replace(units, &biggest, inner);
        }
        // one folder with most of the code (sympy/ next to bin/, release/ and setup.py): its parts are the map,
        // the eight that are linked the most, whatever else is around it
        for _ in 0..8 {
            let total: usize = units.iter().map(|u| u.files.len()).sum();
            let Some(biggest) =
                first_max(units.iter().filter(|u| u.dir), |u| u.files.len()).cloned()
            else {
                break;
            };
            if biggest.files.len() * 4 < total * 3 {
                break;
            }
            let inner = children(&biggest.path);
            if inner.len() <= 1 {
                break;
            }
            units = replace(units, &biggest, inner);
        }
        let mut off_map: Vec<UnitRef> = Vec::new();
        if units.len() > l.map_boxes {
            let mut ranked = units.clone();
            ranked.sort_by(|a, b| {
                b.dir
                    .cmp(&a.dir)
                    .then(links(b).cmp(&links(a)))
                    .then_with(|| locale_compare(&a.path, &b.path))
            });
            let keep: HashSet<*const Unit> = ranked.iter().take(l.map_boxes).map(key_of).collect();
            off_map = units
                .iter()
                .filter(|u| !keep.contains(&key_of(u)))
                .cloned()
                .collect();
            units.retain(|u| keep.contains(&key_of(u)));
        }
        (units, off_map)
    };

    // ── Level 1: the services. Several programs in `services/`, `apps/` or `cmd/` are one box each; otherwise the
    // whole repo is one service.
    let mut service_roots: Vec<String> = Vec::new();
    for parent in ["", "src"] {
        if !parent.is_empty() && !model.has_directory(parent) {
            continue;
        }
        for dir in model.dir_children(parent).dirs {
            if !is_service_parent(base_name(dir)) {
                continue;
            }
            for service in model.dir_children(dir).dirs {
                if !code_under(service).is_empty() {
                    service_roots.push(service.clone());
                }
            }
        }
    }
    // Programs that hold less than half of the code are the tools of a library (Go's `cmd/` next to the packages
    // they use: hcl, prometheus): the repository stays one service, and its programs are one of its parts.
    let in_services: usize = service_roots
        .iter()
        .map(|root| code_under(root).len())
        .sum();
    let total = code_under("").len();
    let multi = service_roots.len() >= 2 && in_services * 2 >= total;
    let parents_of = |roots: &[String]| -> Vec<String> {
        roots
            .iter()
            .map(|r| dir_of(r).to_string())
            .collect::<IndexSet<String>>()
            .into_iter()
            .collect()
    };
    if service_roots.len() >= 2 && !multi {
        notes.push(format!(
            "{} programs under {} hold {in_services} of {total} code files: drafted as one project whose parts include them, not as separate services",
            service_roots.len(),
            name_list(&parents_of(&service_roots), l.names)
        ));
    }
    let repo_name: String = explainer
        .0
        .get("repo")
        .and_then(|repo| repo.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("the project")
        .to_string();

    let mut insides: Vec<Inside> = Vec::new();
    if multi {
        service_roots.sort_by(|a, b| cmp(a, b));
        for root in &service_roots {
            let (units, off_map) = parts_of(root);
            if units.is_empty() {
                continue;
            }
            insides.push(Inside {
                service: format!("dir:{root}"),
                root: root.clone(),
                units,
                off_map,
                view_id: ids.get("view", &format!("{}-inside", slug_of(root))),
            });
        }
        notes.push(format!(
            "{} services found under {}: one box each on the system map, and one map of the inside of each",
            insides.len(),
            name_list(&parents_of(&service_roots), l.names)
        ));
        // code no service owns (Go's `internal/store` that two programs import) is a part of each service that uses it
        fn shared_under(
            dir: &str,
            children: &dyn Fn(&str) -> Vec<UnitRef>,
            roots: &[String],
        ) -> Vec<UnitRef> {
            children(dir)
                .into_iter()
                .flat_map(|unit| {
                    if roots.contains(&unit.path) {
                        Vec::new()
                    } else if unit.dir
                        && roots
                            .iter()
                            .any(|root| root.starts_with(&format!("{}/", unit.path)))
                    {
                        shared_under(&unit.path, children, roots)
                    } else {
                        vec![unit]
                    }
                })
                .collect()
        }
        let mut unused: Vec<String> = Vec::new();
        for unit in shared_under("", &children, &service_roots) {
            let users: Vec<usize> = (0..insides.len())
                .filter(|i| {
                    insides[*i].units.len() < l.map_boxes
                        && insides[*i].units.iter().any(|u| between(u, &unit) > 0)
                })
                .collect();
            for i in &users {
                insides[*i].units.push(unit.clone());
            }
            if users.is_empty() {
                unused.push(unit.path.clone());
            }
        }
        if !unused.is_empty() {
            notes.push(format!(
                "code outside the services that no service map shows: {}",
                name_list(&unused, l.names)
            ));
        }
    } else {
        let (units, off_map) = parts_of("");
        if !units.is_empty() {
            insides.push(Inside {
                service: reuse(&mut ids, &stored, "grp", &slug_of(&repo_name)),
                root: String::new(),
                units,
                off_map,
                view_id: ids.get("view", "overview"),
            });
        }
    }
    if insides.is_empty() {
        return Err(Error::new(
            "the index has no code files outside tests, docs, examples and benchmarks: there is nothing to put on an overview",
        ));
    }
    for inside in &insides {
        if !inside.off_map.is_empty() {
            notes.push(format!(
                "{} of {} {} left off its map (at most {} boxes); its first step asks to group them",
                plural_many(inside.off_map.len(), "file or folder", "files or folders"),
                if inside.root.is_empty() {
                    &repo_name
                } else {
                    &inside.root
                },
                if inside.off_map.len() == 1 { "is" } else { "are" },
                l.map_boxes
            ));
        }
    }

    // ── What the code talks to outside itself, from its import lines.
    let systems = find_outside_systems(model, texts, &is_code, usize::MAX)?;
    let mut system_ids: HashMap<String, String> = HashMap::new();
    for system in &systems {
        let id = reuse(&mut ids, &stored, "grp", &system.slug);
        system_ids.insert(system.slug.clone(), id);
    }
    let mut unit_of_file: HashMap<&str, UnitRef> = HashMap::new();
    for inside in &insides {
        for unit in &inside.units {
            for f in &unit.files {
                unit_of_file.insert(f.as_str(), unit.clone());
            }
        }
    }
    // Per system: the first import site in each part that imports it (the evidence of its arrows).
    let mut reach: HashMap<&str, Vec<(UnitRef, AnchorInput)>> = HashMap::new();
    for system in &systems {
        let mut seen: HashSet<*const Unit> = HashSet::new();
        let mut found: Vec<(UnitRef, AnchorInput)> = Vec::new();
        for site in &system.sites {
            let Some(unit) = unit_of_file.get(site.file.as_str()) else {
                continue;
            };
            if seen.contains(&key_of(unit)) {
                continue;
            }
            let Some(anchor) =
                file_lines(texts, &site.file, site.line, site.line, AnchorRole::Usage)
            else {
                continue;
            };
            seen.insert(key_of(unit));
            found.push((unit.clone(), anchor));
        }
        if !found.is_empty() {
            reach.insert(system.slug.as_str(), found);
        }
    }
    let linked: Vec<&OutsideSystem> = systems
        .iter()
        .filter(|s| reach.contains_key(s.slug.as_str()))
        .collect();
    let inbound: Vec<&OutsideSystem> = linked.iter().copied().filter(|s| s.inbound).collect();
    let outbound: Vec<&OutsideSystem> = linked.iter().copied().filter(|s| !s.inbound).collect();
    if systems.len() > linked.len() {
        let labels: Vec<&str> = systems
            .iter()
            .filter(|s| !reach.contains_key(s.slug.as_str()))
            .map(|s| s.label.as_str())
            .collect();
        notes.push(format!(
            "{} only imported from files left off the maps: {}",
            plural_many(
                systems.len() - linked.len(),
                "outside system is",
                "outside systems are"
            ),
            plain_list(&labels, l.names)
        ));
    }
    if !linked.is_empty() {
        let bin = linked
            .iter()
            .any(|s| s.sites.iter().any(|site| site.module.starts_with("`bin`")));
        let labels: Vec<String> = linked
            .iter()
            .map(|s| format!("{} ({})", s.label, s.tech))
            .collect();
        notes.push(format!(
            "outside systems found from the import lines{} (hints: check each in the code): {}",
            if bin { " and a package.json `bin`" } else { "" },
            plain_list(&labels, 10)
        ));
    }

    let mut nodes: Vec<Value> = Vec::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut views: Vec<Value> = Vec::new();
    let library = !multi
        && (declared_library(model, texts)
            || (inbound.is_empty() && {
                let code: Vec<&str> = model
                    .files()
                    .iter()
                    .map(|f| f.path.as_str())
                    .filter(|f| is_code(f))
                    .collect();
                is_library(model, texts, &code)
            }));

    // the boxes of the outside systems: no members, anchored at the import lines that use them
    for system in &linked {
        let id = system_ids[&system.slug].clone();
        // a box an earlier draft made keeps its text and its arrows
        if stored.contains(&id) {
            continue;
        }
        let found = &reach[system.slug.as_str()];
        let summary = if system.inbound {
            todo(&format!(
                "one line: who uses the project this way (found: {}), in plain words.",
                system.sites[0].module
            ))
        } else {
            let modules: IndexSet<&str> = system.sites.iter().map(|s| s.module.as_str()).collect();
            todo(&format!(
                "one plain line: what the project keeps in it or asks of it. Name the real system if the code says (found: {}).",
                modules.iter().take(3).copied().collect::<Vec<_>>().join(", ")
            ))
        };
        nodes.push(json!({
            "id": id,
            "label": system.label,
            "role": system.role,
            "tech": system.tech,
            "parent": "repo",
            "summary": summary,
            "anchors": anchor_values(found.iter().map(|r| &r.1)),
        }));
        for (unit, anchor) in found {
            let edge_id = ids.get("edge", &format!("{}-{}", slug_of(&unit.path), system.slug));
            let (from, to) = if system.inbound {
                (id.as_str(), unit.id.as_str())
            } else {
                (unit.id.as_str(), id.as_str())
            };
            edges.push(edge_value(
                edge_id,
                from,
                to,
                "custom",
                todo(if system.inbound {
                    "1-4 words: what they do with it (for example: sends requests)"
                } else {
                    "1-4 words: what passes here (for example: stores orders)"
                }),
                json!([anchor_value(anchor)]),
            ));
        }
    }

    // ── Who starts a program that no web or command-line framework names: a person at its `main` function (Java's
    // `main` method of a top-level class too), one arrow to each part that holds a `main`. And the settings files the
    // code loads (index `resources`): one box, anchored at the file and the line that loads it.
    let mains: Vec<&IndexedSymbol> = if inbound.is_empty() && !library {
        let mut files: Vec<&str> = model
            .files()
            .iter()
            .map(|f| f.path.as_str())
            .filter(|f| is_code(f) && unit_of_file.contains_key(f))
            .collect();
        files.sort_by(|a, b| cmp(a, b));
        files
            .iter()
            .flat_map(|f| {
                model
                    .symbols_in_file(f)
                    .iter()
                    .filter(|s| is_main_symbol(model, s))
                    .take(1)
                    .collect::<Vec<_>>()
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut mains_by_unit: IndexMap<*const Unit, (UnitRef, Vec<&IndexedSymbol>)> = IndexMap::new();
    for sym in &mains {
        let unit = &unit_of_file[sym.file.as_str()];
        mains_by_unit
            .entry(key_of(unit))
            .or_insert_with(|| (unit.clone(), Vec::new()))
            .1
            .push(sym);
    }
    let entry_sym = mains.first().copied();
    let operator_id = entry_sym.map(|_| reuse(&mut ids, &stored, "grp", "operator"));
    if let (Some(entry), Some(operator)) = (entry_sym, &operator_id) {
        if !stored.contains(operator) {
            let files: Vec<&str> = mains.iter().map(|m| m.file.as_str()).collect();
            let place = if mains.len() == 1 {
                format!("it starts at {} in {}", tick(&entry.path), entry.file)
            } else {
                format!(
                    "{} programs start at {}: {}",
                    mains.len(),
                    tick(&entry.path),
                    name_list(&files, l.names)
                )
            };
            nodes.push(json!({
                "id": operator,
                "label": "Operator",
                "role": "person",
                "parent": "repo",
                "summary": todo(&format!("one line: who starts the program and how ({place}). Rename the box if a program, not a person, starts it.")),
                // evidence at both ends of each arrow: every `main` it starts
                "anchors": anchor_values(&mains_by_unit.values().map(|(_, syms)| whole(syms[0])).collect::<Vec<_>>()),
            }));
            for (unit, syms) in mains_by_unit.values() {
                let slug = slug_of(&if mains_by_unit.len() > 1 {
                    unit.path.replace('/', "-")
                } else {
                    unit.path.clone()
                });
                edges.push(edge_value(
                    ids.get("edge", &format!("operator-{slug}")),
                    operator,
                    &unit.id,
                    "custom",
                    todo("1-4 words: how they start it (for example: runs the program)"),
                    json!([anchor_value(&whole(syms[0]))]),
                ));
            }
        }
    }
    struct Load {
        unit: UnitRef,
        anchor: AnchorInput,
        files: Vec<String>,
    }
    let mut loads: Vec<Load> = Vec::new();
    for resource in model.index().resources.iter().flatten() {
        if !matches!(
            resource.kind,
            xpl_core::ResourceKind::Loads | xpl_core::ResourceKind::Configures
        ) {
            continue;
        }
        let from = model.file_of_symbol_id(&resource.from);
        let unit = from.and_then(|f| unit_of_file.get(f));
        let files: Vec<String> = resource
            .files
            .iter()
            .filter(|f| !is_code(f) && !outside(f))
            .cloned()
            .collect();
        let (Some(from), Some(unit)) = (from, unit) else {
            continue;
        };
        if files.is_empty() || loads.iter().any(|l| Rc::ptr_eq(&l.unit, unit)) {
            continue;
        }
        if let Some(anchor) = file_lines(
            texts,
            from,
            resource.site.start_line,
            resource.site.end_line,
            AnchorRole::Usage,
        ) {
            loads.push(Load {
                unit: unit.clone(),
                anchor,
                files,
            });
        }
    }
    // no read call takes a settings path (Go's `path := "config/default.yaml"`, passed on to `os.ReadFile`): a file the
    // code names by a literal path, one per part, is the lead
    let named = loads.is_empty();
    if named {
        for unit in insides.iter().flat_map(|i| i.units.iter()) {
            let found = unit
                .files
                .iter()
                .flat_map(|file| settings_literals(texts, file, model, &is_code))
                .next();
            let Some(found) = found else { continue };
            if loads.iter().any(|l| Rc::ptr_eq(&l.unit, unit)) {
                continue;
            }
            if let Some(anchor) = file_lines(
                texts,
                &found.file,
                found.line,
                found.line,
                AnchorRole::Usage,
            ) {
                loads.push(Load {
                    unit: unit.clone(),
                    anchor,
                    files: vec![found.path],
                });
            }
        }
    }
    let sorted_files = |files: &[String]| -> Vec<String> {
        let mut out = files.to_vec();
        out.sort_by(|a, b| cmp(a, b));
        out
    };
    let mut settings_files: Vec<String> = loads
        .iter()
        .flat_map(|l| l.files.iter().cloned())
        .collect::<IndexSet<String>>()
        .into_iter()
        .collect();
    settings_files.sort_by(|a, b| cmp(a, b));
    let settings_id = (!loads.is_empty()).then(|| reuse(&mut ids, &stored, "grp", "settings"));
    if let Some(settings) = settings_id.as_ref().filter(|id| !stored.contains(*id)) {
        // the box anchors a file of each unit that reads settings, so that each arrow has code at its end
        let anchored: Vec<String> = loads
            .iter()
            .map(|l| sorted_files(&l.files)[0].clone())
            .chain(settings_files.iter().cloned())
            .collect::<IndexSet<String>>()
            .into_iter()
            .take(l.code_ranges.max(loads.len()))
            .collect();
        let kinds: Vec<String> = settings_files
            .iter()
            .map(|f| {
                model
                    .file(f)
                    .map_or("text", |file| file.language.as_str())
                    .to_uppercase()
            })
            .collect::<IndexSet<String>>()
            .into_iter()
            .filter(|k| k != "TEXT")
            .collect();
        let mut anchors: Vec<Value> = anchored
            .iter()
            .map(|file| anchor_value(&AnchorInput::new(file.clone(), AnchorRole::Config)))
            .collect();
        anchors.push(anchor_value(&loads[0].anchor));
        let mut node = Map::new();
        node.insert("id".into(), json!(settings));
        node.insert(
            "label".into(),
            json!(if settings_files.len() == 1 {
                "Settings file"
            } else {
                "Settings files"
            }),
        );
        node.insert("role".into(), json!("storage"));
        if !kinds.is_empty() {
            node.insert("tech".into(), json!(kinds.join(", ")));
        }
        node.insert("parent".into(), json!("repo"));
        node.insert(
            "summary".into(),
            json!(todo(&format!(
                "one line: what the settings decide, in plain words (found: {}).",
                name_list(&settings_files, 3)
            ))),
        );
        node.insert("anchors".into(), Value::Array(anchors));
        nodes.push(Value::Object(node));
        for load in &loads {
            // evidence at both ends: where the unit reads, and the file it reads (the box anchors it)
            let read = sorted_files(&load.files)[0].clone();
            edges.push(edge_value(
                ids.get("edge", &format!("{}-settings", slug_of(&load.unit.path))),
                &load.unit.id,
                settings,
                "custom",
                todo("1-4 words: what it reads (for example: reads the settings)"),
                json!([
                    anchor_value(&load.anchor),
                    anchor_value(&AnchorInput::new(read, AnchorRole::Config))
                ]),
            ));
        }
        notes.push(if named {
            format!("settings files the code names in a string (no call that loads them found): {}; check that the code reads each at run time", name_list(&settings_files, 5))
        } else {
            format!(
                "settings files the code loads (from the index): {}; check that the code reads each at run time",
                name_list(&settings_files, 5)
            )
        });
    }

    let language_of = |files: &[&String]| -> Option<&'static str> {
        let mut count: IndexMap<&'static str, usize> = IndexMap::new();
        for f in files {
            if let Some(name) = model.file(f).and_then(|f| code_language_name(f.language)) {
                *count.entry(name).or_insert(0) += 1;
            }
        }
        first_max(count, |(_, n)| *n).map(|(name, _)| name)
    };

    // ── The services, and the inside of each: the parts and the outside systems they use.
    for inside in &insides {
        let all_files: Vec<&String> = inside.units.iter().flat_map(|u| &u.files).collect();
        let language = language_of(&all_files);
        let mut service = Map::new();
        service.insert("id".into(), json!(inside.service));
        if multi {
            service.insert("role".into(), json!("service"));
            service.insert("opens".into(), json!(inside.view_id));
            if let Some(language) = language {
                service.insert("tech".into(), json!(language));
            }
            service.insert(
                "summary".into(),
                json!(todo(
                    "one line: what this service does, for whom, in plain words."
                )),
            );
        } else {
            service.insert("label".into(), json!(repo_name));
            service.insert(
                "role".into(),
                json!(if library { "system" } else { "service" }),
            );
            service.insert("opens".into(), json!(inside.view_id));
            if let Some(language) = language {
                service.insert("tech".into(), json!(language));
            }
            service.insert("parent".into(), json!("repo"));
            service.insert(
                "members".into(),
                json!(inside
                    .units
                    .iter()
                    .map(|u| u.id.as_str())
                    .collect::<Vec<_>>()),
            );
            service.insert(
                "summary".into(),
                json!(todo(
                    "one line: what the project does, for whom, in plain words."
                )),
            );
        }
        if !stored.contains(&inside.service) {
            nodes.push(Value::Object(service));
        }
        let used: Vec<&&OutsideSystem> = linked
            .iter()
            .filter(|s| {
                reach[s.slug.as_str()]
                    .iter()
                    .any(|r| inside.units.iter().any(|u| Rc::ptr_eq(u, &r.0)))
            })
            .collect();
        let depth = inside
            .units
            .iter()
            .map(|u| u.path.split('/').count())
            .max()
            .unwrap_or(0);
        let include: Vec<String> = inside
            .units
            .iter()
            .map(|u| u.id.clone())
            .chain(used.iter().map(|s| system_ids[&s.slug].clone()))
            .collect();
        views.push(json!({
            "id": inside.view_id,
            "type": "graph",
            "title": todo(&format!(
                "what the map shows, in plain words (for example: inside {}: its parts and what they use)",
                if multi { base_name(&inside.root) } else { &repo_name }
            )),
            "scope": { "root": if multi { inside.service.as_str() } else { "repo" }, "depth": depth },
            "include": include,
            "excludeFiles": OVERVIEW_EXCLUDE,
            "stubs": { "mode": "none" },
        }));
        for unit in &inside.units {
            if nodes.iter().any(|n| id_of(n) == Some(unit.id.as_str())) {
                continue;
            }
            let summary = todo(&if unit.dir {
                format!(
                    "one line: what this part does ({} code {}), in plain words.",
                    unit.files.len(),
                    if unit.files.len() == 1 {
                        "file"
                    } else {
                        "files"
                    }
                )
            } else {
                "one line: what this file does, in plain words.".to_string()
            });
            // a reader of the map knows the part by what it does ("Payments"), not by its folder name ("pay"),
            // and sees it is one component of the service (the level between the service and its code)
            if let Some(Value::Object(mut node)) = overlay(&stored, &unit.id, summary, &[]) {
                node.insert(
                    "label".into(),
                    json!(todo(&format!(
                        "1-3 plain words for this part (now: {})",
                        base_name(&unit.path)
                    ))),
                );
                node.insert("role".into(), json!("component"));
                nodes.push(Value::Object(node));
            }
        }
    }

    let system_view_id = ids.get("view", "system");
    let system_include: Vec<String> = operator_id
        .iter()
        .cloned()
        .chain(inbound.iter().map(|s| system_ids[&s.slug].clone()))
        .chain(insides.iter().map(|i| i.service.clone()))
        .chain(outbound.iter().map(|s| system_ids[&s.slug].clone()))
        .chain(settings_id.iter().cloned())
        .collect();
    views.insert(
        0,
        json!({
            "id": system_view_id,
            "type": "graph",
            "title": todo(&format!("the big picture in plain words (for example: {repo_name}, who uses it and what it relies on)")),
            "scope": { "root": "repo", "depth": 1 },
            "include": system_include,
            "excludeFiles": OVERVIEW_EXCLUDE,
            "stubs": { "mode": "none" },
        }),
    );

    // ── The tour: the big picture, what it relies on, then down one level into the main service.
    let about = about_anchor(model, texts);
    let size_of = |inside: &Inside| -> usize { inside.units.iter().map(|u| u.files.len()).sum() };
    let main: &Inside = {
        let mut sorted: Vec<&Inside> = insides.iter().collect();
        sorted.sort_by(|a, b| {
            size_of(b)
                .cmp(&size_of(a))
                .then_with(|| locale_compare(&a.root, &b.root))
        });
        sorted[0]
    };
    let stem = |path: &str| without_extension(base_name(path)).to_string();
    let main_unit: UnitRef = main
        .units
        .iter()
        .find(|u| is_entry_name(&stem(&u.path)))
        .or_else(|| {
            main.units
                .iter()
                .find(|u| u.files.iter().any(|f| is_entry_name(&stem(f))))
        })
        .or_else(|| first_max(main.units.iter(), |u| links(u)))
        .cloned()
        .expect("a service has parts");
    let reach_from_main = |u: &Unit| between(&main_unit, u);
    let mut others: Vec<UnitRef> = main
        .units
        .iter()
        .filter(|u| !Rc::ptr_eq(u, &main_unit))
        .cloned()
        .collect();
    others.sort_by(|a, b| {
        reach_from_main(b)
            .cmp(&reach_from_main(a))
            .then(links(b).cmp(&links(a)))
            .then_with(|| locale_compare(&a.path, &b.path))
    });
    let order: Vec<UnitRef> = std::iter::once(main_unit.clone()).chain(others).collect();

    let size = |s: &IndexedSymbol| s.range.end_line - s.range.start_line;
    // The top-level symbols of a unit that other files use most.
    let top_symbols = |unit: &Unit, n: usize| -> Vec<&IndexedSymbol> {
        let mut found: Vec<&IndexedSymbol> = unit
            .files
            .iter()
            .flat_map(|file| model.top_level_symbols(file).iter())
            .filter(|s| !matches!(s.kind, SymbolKind::Variable | SymbolKind::Key))
            .collect();
        let fan_in = |s: &IndexedSymbol| symbol_in.get(s.id.as_str()).copied().unwrap_or(0);
        found.sort_by(|a, b| {
            fan_in(b)
                .cmp(&fan_in(a))
                .then(size(b).cmp(&size(a)))
                .then_with(|| locale_compare(&a.id, &b.id))
        });
        found.truncate(n);
        found
    };
    let main_top = top_symbols(&main_unit, 1).first().copied();
    // The functions and methods of a unit that other files call most (the code that does its work), then its top
    // symbols.
    let part_code = |unit: &Unit, n: usize| -> Vec<&IndexedSymbol> {
        let own: HashSet<&str> = unit.files.iter().map(String::as_str).collect();
        let mut calls: IndexMap<&str, usize> = IndexMap::new();
        for r in model.refs() {
            if r.kind != ReferenceKind::Call {
                continue;
            }
            if let (Some(from), Some(to)) = (file_of(&r.from), file_of(&r.to)) {
                if own.contains(to) && !own.contains(from) {
                    *calls.entry(r.to.as_str()).or_insert(0) += 1;
                }
            }
        }
        let mut called: Vec<(&IndexedSymbol, usize)> = calls
            .into_iter()
            .filter_map(|(id, count)| model.symbol(id).map(|sym| (sym, count)))
            .filter(|(sym, _)| is_callable(sym.kind))
            .collect();
        called.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then(size(b.0).cmp(&size(a.0)))
                .then_with(|| locale_compare(&a.0.id, &b.0.id))
        });
        let mut picked: Vec<&IndexedSymbol> = called.into_iter().take(n).map(|c| c.0).collect();
        for sym in top_symbols(unit, n) {
            if picked.len() < n && !picked.iter().any(|p| std::ptr::eq(*p, sym)) {
                picked.push(sym);
            }
        }
        picked
    };

    // ── A library: nobody reaches it through a web server or a command line; the code of an app calls it. A box
    // for that app, anchored where the README shows an import of the project, with an arrow to the service.
    let mut app_id: Option<String> = None;
    if let (true, Some(main_top)) = (library, main_top) {
        let readme = model.dir_children("").files.iter().find(|f| is_readme(f));
        let shown = readme.and_then(|readme| {
            let lines: Vec<String> = texts
                .lines(readme)
                .map(|t| t.lines().map(str::to_string).collect())
                .unwrap_or_default();
            readme_usage(&lines, &own_modules(model, texts))
        });
        let usage = match (readme, &shown) {
            (Some(readme), Some(shown)) => {
                file_lines(texts, readme, shown.line, shown.line, AnchorRole::Usage)
            }
            _ => None,
        };
        // what the app calls: the first name of the README example that is a top-level symbol of the service
        let mut top: HashMap<&str, &IndexedSymbol> = HashMap::new();
        // (in the files of the boxes: the arrow's evidence must lie inside the service)
        for sym in main
            .units
            .iter()
            .flat_map(|u| u.files.iter())
            .flat_map(|f| model.top_level_symbols(f).iter())
        {
            if !top.contains_key(sym.path.as_str()) && sym.kind != SymbolKind::Key {
                top.insert(sym.path.as_str(), sym);
            }
        }
        let named = shown.as_ref().and_then(|shown| {
            shown
                .names
                .iter()
                .find_map(|n| top.get(n.as_str()).copied())
        });
        let callee = signature(texts, named.unwrap_or(main_top));
        if let (Some(usage), Some(callee)) = (usage, callee) {
            let app = reuse(&mut ids, &stored, "grp", "your-app");
            if !stored.contains(&app) {
                nodes.push(json!({
                    "id": app,
                    "label": "Your app",
                    "role": "external",
                    "tech": "your app",
                    "parent": "repo",
                    "summary": todo(&format!("one line: how an app uses {repo_name}, in plain words.")),
                    "anchors": [anchor_value(&usage)],
                }));
                edges.push(edge_value(
                    ids.get("edge", &format!("your-app-{}", slug_of(&repo_name))),
                    &app,
                    &main.service,
                    "calls",
                    todo("1-4 words: what the app calls (for example: ky.get(), ky.post())"),
                    json!([anchor_value(&usage), anchor_value(&callee)]),
                ));
            }
            if let Some(include) = views[0].get_mut("include").and_then(Value::as_array_mut) {
                include.insert(0, json!(app));
            }
            notes.push(format!(
                "{repo_name} looks like a library (no program to run, no web server or command line): \"Your app\" stands for the code that calls it"
            ));
            app_id = Some(app);
        }
    }

    let mut steps: Vec<Value> = Vec::new();
    let next_id = |steps: &Vec<Value>| format!("t{}", steps.len() + 1);
    let other_services: Vec<&str> = insides
        .iter()
        .filter(|i| !std::ptr::eq(*i, main))
        .map(|i| base_name(&i.root))
        .collect();
    let focus: Vec<&str> = std::iter::once(main.service.as_str())
        .chain(app_id.as_deref())
        .chain(operator_id.as_deref())
        .collect();
    let inbound_labels: Vec<&str> = inbound.iter().map(|s| s.label.as_str()).collect();
    steps.push(tour_step(
        model,
        &next_id(&steps),
        &system_view_id,
        &focus,
        &note(
            &todo("what the project is, as a plain statement anyone can follow"),
            &[
                todo("its language, its kind and what it is for, from the README; no code names."),
                todo("check who uses it and where it starts in the code, then delete this line."),
                if !inbound.is_empty() {
                    todo(&format!(
                        "who uses it and how ({}), in one sentence.",
                        plain_list(&inbound_labels, l.names)
                    ))
                } else if app_id.is_some() {
                    todo("how an app uses it (Your app): what the app calls, in one sentence.")
                } else if operator_id.is_some() {
                    todo("who starts the program (Operator) and what they get from it, in one sentence.")
                } else {
                    todo("who uses it and how, in one sentence.")
                },
                if other_services.is_empty() {
                    String::new()
                } else {
                    todo(&format!(
                        "what each of the other services does, one short sentence each: {}.",
                        name_list(&other_services, 10)
                    ))
                },
            ],
        ),
        &[about, main_top.map(whole)],
    ));
    if !outbound.is_empty() || settings_id.is_some() {
        let relied: Vec<(String, &str)> = outbound
            .iter()
            .map(|s| (system_ids[&s.slug].clone(), s.label.as_str()))
            .chain(settings_id.iter().map(|id| (id.clone(), "the settings")))
            .collect();
        let focus: Vec<&str> = relied.iter().map(|r| r.0.as_str()).collect();
        let labels: Vec<&str> = relied.iter().map(|r| r.1).collect();
        let code: Vec<Option<AnchorInput>> = outbound
            .iter()
            .map(|s| Some(reach[s.slug.as_str()][0].1.clone()))
            .chain(settings_id.iter().map(|_| Some(loads[0].anchor.clone())))
            .take(l.code_ranges)
            .collect();
        steps.push(tour_step(
            model,
            &next_id(&steps),
            &system_view_id,
            &focus,
            &note(
                &todo("what the project relies on outside its own code, as a plain statement"),
                &[
                    todo(&format!(
                        "one short sentence per box, in plain words: what it keeps or does for the project ({}).",
                        plain_list(&labels, 10)
                    )),
                    if outbound.is_empty() {
                        String::new()
                    } else {
                        todo("merge boxes that are the same system, and drop one the code only imports.")
                    },
                    if outbound.is_empty() {
                        String::new()
                    } else {
                        todo("for each imported system, whether the default runtime path uses it or it is an optional integration.")
                    },
                ],
            ),
            &code,
        ));
    }

    let off_names: Vec<&str> = main.off_map.iter().map(|u| base_name(&u.path)).collect();
    // a hint for the groups: the box each left-off file shares the most references with
    let mut near: IndexMap<*const Unit, (UnitRef, Vec<&str>)> = IndexMap::new();
    for off in &main.off_map {
        let shared = |u: &Unit| between(off, u) + between(u, off);
        if let Some(best) = first_max(main.units.iter(), |u| shared(u)) {
            if shared(best) > 0 {
                near.entry(key_of(best))
                    .or_insert_with(|| (best.clone(), Vec::new()))
                    .1
                    .push(base_name(&off.path));
            }
        }
    }
    let near_hint: Vec<String> = near
        .values()
        .map(|(unit, files)| {
            format!(
                "- with {}: {}",
                tick(base_name(&unit.path)),
                name_list(files, 4)
            )
        })
        .collect();
    let code: Vec<Option<AnchorInput>> = top_symbols(&main_unit, l.code_ranges)
        .into_iter()
        .map(|s| Some(whole(s)))
        .collect();
    steps.push(tour_step(
        model,
        &next_id(&steps),
        &main.view_id,
        &[&main_unit.id],
        &note(
            &todo(&format!(
                "what is inside {}, as a plain statement",
                if multi { base_name(&main.root) } else { "the project" }
            )),
            &[
                todo("its parts and what each is for, in one or two plain sentences; then the main path through them."),
                if off_names.is_empty() {
                    todo("check that each box is one responsibility; merge or split boxes with grp boxes.")
                } else {
                    format!(
                        "Not on the map: {}. {}{}",
                        name_list(&off_names, 10),
                        todo("make one box per responsibility, and group files with grp boxes."),
                        if near_hint.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "\n\nThe files they share the most references with:\n\n{}",
                                near_hint.join("\n")
                            )
                        }
                    )
                },
            ],
        ),
        &code,
    ));
    // one step per part, inside the skill's budget less the 2 steps for the main path and its risks (with the step on
    // where to go next): the last one takes the parts that are left, together
    let room = (l.repo_steps as i64 - PATH_ROOM as i64 - steps.len() as i64 - 1).max(1) as usize;
    let top_callable = main_top.filter(|s| is_callable(s.kind));
    // where the project says it starts (a library's API, not its secondary tools), in the service the tour opens
    let keys: &[DeclaredKey] = if library {
        &[DeclaredKey::Exports, DeclaredKey::Main]
    } else {
        &[
            DeclaredKey::Bin,
            DeclaredKey::ProjectScripts,
            DeclaredKey::Exports,
            DeclaredKey::Main,
        ]
    };
    let declared = declared_entry(model, texts, &is_code, keys)?;
    let declared_from =
        declared.filter(|d| main.units.iter().any(|u| u.files.contains(&d.symbol.file)));
    // else a guess: a library's main path is the request its entry makes, not the builder that returns the entry
    let path_from: Option<&IndexedSymbol> = match &declared_from {
        Some(d) => Some(d.symbol),
        None => match (library, top_callable) {
            (true, Some(top)) => Some(request_path(model, &is_code, top)),
            _ => top_callable.or(entry_sym),
        },
    };
    let blind = no_references(
        model,
        path_from
            .map(|s| s.file.as_str())
            .or(main_unit.files.first().map(String::as_str)),
    );
    notes.push(format!(
        "room is left for {PATH_ROOM} more steps ({} at most), the main path and its risks: {}",
        l.repo_steps,
        match &blind {
            Some(language) => format!(
                "the index has no references for {language}, so `xpl draft path` cannot draw it; write those steps from `xpl show`"
            ),
            None => format!(
                "run `xpl draft path <explainer> {}`{} and copy the steps you keep",
                path_from.map_or("<entry>".to_string(), |s| format!("sym:{}", s.id)),
                declared_from
                    .as_ref()
                    .map_or(String::new(), |d| format!(" (where {} starts)", d.how))
            ),
        }
    ));
    // over the room, the parts with the fewest references share the last step
    let parts = &order[1..];
    let big: HashSet<*const Unit> = {
        let mut ranked: Vec<usize> = (0..parts.len()).collect();
        ranked.sort_by(|a, b| links(&parts[*b]).cmp(&links(&parts[*a])).then(a.cmp(b)));
        ranked
            .into_iter()
            .take(room - 1)
            .map(|at| key_of(&parts[at]))
            .collect()
    };
    let groups: Vec<Vec<UnitRef>> = if parts.len() > room {
        parts
            .iter()
            .filter(|u| big.contains(&key_of(u)))
            .map(|u| vec![u.clone()])
            .chain(std::iter::once(
                parts
                    .iter()
                    .filter(|u| !big.contains(&key_of(u)))
                    .cloned()
                    .collect(),
            ))
            .collect()
    } else {
        parts.iter().map(|u| vec![u.clone()]).collect()
    };
    for group in &groups {
        if group.len() > 1 {
            let focus: Vec<&str> = group.iter().map(|u| u.id.as_str()).collect();
            let names: Vec<&str> = group.iter().map(|u| base_name(&u.path)).collect();
            let code: Vec<Option<AnchorInput>> = group
                .iter()
                .flat_map(|u| part_code(u, 1))
                .take(l.code_ranges)
                .map(|s| Some(whole(s)))
                .collect();
            steps.push(tour_step(
                model,
                &next_id(&steps),
                &main.view_id,
                &focus,
                &note(
                    &todo("what these smaller parts are for, as a plain statement"),
                    &[todo(&format!(
                        "one short sentence each, in everyday words: {}.",
                        name_list(&names, 10)
                    ))],
                ),
                &code,
            ));
            continue;
        }
        let Some(unit) = group.first() else { continue };
        let inner: Vec<&str> = if unit.dir {
            unit.files.iter().map(|f| base_name(f)).collect()
        } else {
            Vec::new()
        };
        let uses: Vec<&&OutsideSystem> = linked
            .iter()
            .filter(|s| {
                reach[s.slug.as_str()]
                    .iter()
                    .any(|r| Rc::ptr_eq(&r.0, unit))
            })
            .collect();
        let asks: Vec<&str> = uses
            .iter()
            .filter(|s| !s.inbound)
            .map(|s| s.label.as_str())
            .collect();
        let reached_by: Vec<String> = uses
            .iter()
            .filter(|s| s.inbound)
            .map(|s| s.label.to_lowercase())
            .collect();
        let code: Vec<Option<AnchorInput>> = part_code(unit, l.code_ranges)
            .into_iter()
            .map(|s| Some(whole(s)))
            .collect();
        steps.push(tour_step(
            model,
            &next_id(&steps),
            &main.view_id,
            &[&unit.id],
            &note(
                &todo("what this part is for, as a plain statement"),
                &[
                    todo(
                        "its job in everyday words first; then how it connects to the other parts.",
                    ),
                    if asks.is_empty() {
                        String::new()
                    } else {
                        todo(&format!("what it asks of {}.", plain_list(&asks, l.names)))
                    },
                    if reached_by.is_empty() {
                        String::new()
                    } else {
                        todo(&format!(
                            "how {} reach the project here.",
                            plain_list(&reached_by, l.names)
                        ))
                    },
                    if inner.len() > 1 {
                        format!("Files: {}.", name_list(&inner, 5))
                    } else {
                        String::new()
                    },
                ],
            ),
            &code,
        ));
    }

    steps.push(tour_step(
        model,
        &next_id(&steps),
        &system_view_id,
        &[&main.service],
        &note(
            "Where to go next",
            &[todo("the 2-3 parts or questions this tour skipped, and what each answers, one short sentence each.")],
        ),
        // its own code: where the main path starts (with none, the step would show every file of the service)
        &[path_from.map(whole)],
    ));

    let not_product_files: Vec<&str> = model
        .files()
        .iter()
        .map(|f| f.path.as_str())
        .filter(|f| is_code_file(f) && outside(f))
        .collect();
    if !not_product_files.is_empty() {
        notes.push(format!(
            "{} left off the maps as not the product ({NOT_PRODUCT_WORDS}): {}",
            plural_many(not_product_files.len(), "code file is", "code files are"),
            plain_list(&not_product_folders(&not_product_files), l.names)
        ));
    }
    let mut patch = Map::new();
    patch.insert("nodes".into(), Value::Array(nodes));
    if !edges.is_empty() {
        patch.insert("edges".into(), Value::Array(edges));
    }
    patch.insert("views".into(), Value::Array(views));
    patch.insert(
        "tours".into(),
        json!([{
            "id": ids.get("tour", "overview"),
            "title": todo("what the tour covers, in about 8 plain words"),
            "summary": format!(
                "{} {}",
                todo("what the project is and who it is for, in plain words."),
                todo("its main parts and what it relies on (databases, other systems), in one sentence.")
            ),
            "steps": steps,
        }]),
    );
    Ok(Draft {
        kind: DraftKind::Repo,
        patch: Value::Object(patch),
        notes,
        entry: declared_from.map(|d| DraftEntry {
            id: format!("sym:{}", d.symbol.id),
            how: d.how,
        }),
    })
}

// ─── draft path ─────────────────────────────────────────────────────────────────────────────────

/// Kinds of symbol that own methods: a call to one of their methods goes to them as a participant.
const OWNER_KINDS: [SymbolKind; 3] = [SymbolKind::Class, SymbolKind::Interface, SymbolKind::Enum];

/// The class (or interface) a method belongs to; a Go method may be declared in another file of its package.
fn owner_of<'m>(model: &'m IndexModel, sym: &IndexedSymbol) -> Option<&'m IndexedSymbol> {
    if let Some(parent) = model.parent_symbol(&sym.id) {
        return OWNER_KINDS.contains(&parent.kind).then_some(parent);
    }
    let dot = sym.path.rfind('.')?;
    let type_path = &sym.path[..dot];
    let siblings = model.dir_children(dir_of(&sym.file)).files;
    for file in std::iter::once(&sym.file).chain(siblings) {
        if let Some(owner) = model.symbol_at(file, type_path) {
            return OWNER_KINDS.contains(&owner.kind).then_some(owner);
        }
    }
    None
}

/// Kinds of symbol a call can only convert to or build data of: no code of theirs runs (Go's `nodeTyp(t)`).
const TYPE_KINDS: [SymbolKind; 3] = [SymbolKind::Type, SymbolKind::Interface, SymbolKind::Enum];

/// `LOG_CALL`: names of calls that write a log line (`log`, `_log`, `logf`, `console.debug`): drawn, but they rank
/// last for a tour step, after calls that change state or data.
fn is_log_call(name: &str) -> bool {
    static LOG_CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^_*(?i-u:log|logf|logger|debug|debugf|trace|tracef|info|infof|warn|warnf|warning|print|printf|println|console)$")
            .expect("a valid pattern")
    });
    LOG_CALL.is_match(name)
}

/// The classes a class extends, in the order its declaration names them.
fn bases_of<'m>(model: &'m IndexModel, cls: &IndexedSymbol) -> Vec<&'m IndexedSymbol> {
    let mut refs: Vec<&Reference> = model
        .refs_from(&cls.id)
        .iter()
        .filter(|r| r.kind == ReferenceKind::Extends)
        .collect();
    refs.sort_by(|a, b| {
        a.site.start_line.cmp(&b.site.start_line).then(
            a.site
                .start_col
                .unwrap_or(0)
                .cmp(&b.site.start_col.unwrap_or(0)),
        )
    });
    let mut out: Vec<&IndexedSymbol> = Vec::new();
    for r in refs {
        if let Some(base) = model.symbol(&r.to) {
            if base.id != cls.id && !out.iter().any(|o| std::ptr::eq(*o, base)) {
                out.push(base);
            }
        }
    }
    out
}

/// The order in which a class and its bases are searched for a method (Python's C3 order; for single inheritance,
/// the class, its base, the base's base, ...). The class comes first.
pub fn method_order<'m>(model: &'m IndexModel, cls: &'m IndexedSymbol) -> Vec<&'m IndexedSymbol> {
    fn linearize<'m>(
        model: &'m IndexModel,
        c: &'m IndexedSymbol,
        depth: usize,
        memo: &mut HashMap<String, Vec<&'m IndexedSymbol>>,
    ) -> Vec<&'m IndexedSymbol> {
        if let Some(known) = memo.get(&c.id) {
            return known.clone();
        }
        let bases = if depth > 32 {
            Vec::new()
        } else {
            bases_of(model, c)
        };
        let mut seqs: Vec<Vec<&IndexedSymbol>> = bases
            .iter()
            .map(|b| linearize(model, b, depth + 1, memo))
            .chain(std::iter::once(bases.clone()))
            .filter(|s| !s.is_empty())
            .collect();
        let has =
            |list: &[&IndexedSymbol], x: &IndexedSymbol| list.iter().any(|y| std::ptr::eq(*y, x));
        let mut out = vec![c];
        while seqs.iter().any(|s| !s.is_empty()) {
            let head = seqs.iter().filter_map(|s| s.first().copied()).find(|h| {
                !seqs.iter().any(|s| {
                    s.iter()
                        .position(|x| std::ptr::eq(*x, *h))
                        .is_some_and(|at| at > 0)
                })
            });
            let Some(head) = head else {
                // no consistent order: the bases depth first
                for s in &seqs {
                    for x in s {
                        if !has(&out, x) {
                            out.push(x);
                        }
                    }
                }
                break;
            };
            out.push(head);
            for s in &mut seqs {
                if s.first().is_some_and(|f| std::ptr::eq(*f, head)) {
                    s.remove(0);
                }
            }
        }
        memo.insert(c.id.clone(), out.clone());
        out
    }
    linearize(model, cls, 0, &mut HashMap::new())
}

/// The method `name` as a class has it: its own, else the first base (in method order) that defines it.
fn method_of<'m>(
    model: &'m IndexModel,
    cls: &'m IndexedSymbol,
    name: &str,
) -> Option<&'m IndexedSymbol> {
    method_order(model, cls).into_iter().find_map(|c| {
        model
            .symbol_at(&c.file, &format!("{}.{name}", c.path))
            .filter(|m| m.kind == SymbolKind::Method)
    })
}

/// A method asked for on a class that inherits it: where it is defined, and the class it was asked on.
#[derive(Clone, Debug)]
pub struct PathEntry<'m> {
    pub symbol: &'m IndexedSymbol,
    /// The class the method was asked on (`URLSafeTimedSerializer`), when it inherits the method from a base.
    pub via: Option<&'m IndexedSymbol>,
    /// The loops and branches in the entry's body (from its syntax tree): the frames of its sequence.
    pub blocks: Option<Vec<ControlBlock>>,
    /// The entries that only forward to this one, the one asked for first, each with its forwarding call.
    pub forwarded_by: Option<Vec<Forward<'m>>>,
    /// Why following stopped at an entry that forwards too: the next one is on the path already, or the bound.
    pub stopped: Option<Stopped<'m>>,
}

impl<'m> PathEntry<'m> {
    /// `{ symbol }`.
    pub fn new(symbol: &'m IndexedSymbol) -> PathEntry<'m> {
        PathEntry {
            symbol,
            via: None,
            blocks: None,
            forwarded_by: None,
            stopped: None,
        }
    }
}

/// An entry that only forwards, with its forwarding call.
#[derive(Clone, Debug)]
pub struct Forward<'m> {
    pub entry: PathEntry<'m>,
    pub reference: &'m Reference,
}

#[derive(Clone, Copy, Debug)]
pub struct Stopped<'m> {
    pub to: &'m IndexedSymbol,
    pub cycle: bool,
}

/// `Class.method` in `file` when the class does not define the method but one of its bases does
/// (`sym:url_safe.py#URLSafeTimedSerializer.dumps` -> `Serializer.dumps`); None otherwise.
pub fn inherited_entry<'m>(model: &'m IndexModel, file: &str, path: &str) -> Option<PathEntry<'m>> {
    let dot = path.rfind('.')?;
    let cls = model
        .symbol_at(file, &path[..dot])
        .filter(|c| c.kind == SymbolKind::Class)?;
    let method = method_of(model, cls, &path[dot + 1..])?;
    Some(PathEntry {
        via: Some(cls),
        ..PathEntry::new(method)
    })
}

#[derive(Clone)]
struct Call<'m> {
    reference: &'m Reference,
    callee: &'m IndexedSymbol,
    participant: String,
    /// Reached through an interface: the one implementation outside tests the index knows.
    hop: bool,
    /// Found by the method order of the class the entry runs on (`self.dump_payload` -> the mixin's).
    dispatched: Option<&'m IndexedSymbol>,
    /// How much the call matters: what it reaches and how much code is behind it.
    score: f64,
    /// A method of the entry's own class: the class's lifeline, which it folds into when lifelines run out.
    class_lane: Option<String>,
}

/// `text.replace(/\s+/g, " ")`.
fn fold_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if xpl_core::util::is_js_whitespace(ch) {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(ch);
            space = false;
        }
    }
    out
}

/// `text.slice(start, end)` of UTF-16 code units, as text.
fn units_text(text: &[u16], start: usize, end: usize) -> String {
    String::from_utf16_lossy(&text[start.min(text.len())..end.min(text.len())])
}

/// `/[\p{L}\p{N}_$]/u.test(text[at])` for one code unit.
fn is_name_unit(unit: u16) -> bool {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_$]$").expect("a valid pattern"));
    char::from_u32(u32::from(unit)).is_some_and(|c| NAME.is_match(c.encode_utf8(&mut [0; 4])))
}

/// `pop()`, `run(job, opts)`, `Options{…}`: the call as written at the site, its arguments cut when long.
fn call_label(texts: &TextCache, file: &str, site: &Range, name: &str) -> String {
    let mut text = String::new();
    if let Some(lines) = texts.lines(file) {
        let mut parts: Vec<String> = Vec::new();
        for line in site.start_line..=site.end_line {
            let mut row: &str = line_at(&lines, line);
            if line == site.end_line {
                if let Some(end) = site.end_col {
                    row = xpl_core::util::js_slice(row, 0, Some(end));
                }
            }
            if line == site.start_line {
                if let Some(start) = site.start_col {
                    row = xpl_core::util::js_slice(row, start - 1, None);
                }
            }
            parts.push(js_trim(row).to_string());
        }
        text = js_trim(&fold_whitespace(&parts.join(" "))).to_string();
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    // the first `name(` that is a whole name (`f(f(x))`, `new Node([new Node()])`: the outer call), to its own `)`
    let needle = format!("{name}(");
    let mut paren = None;
    let mut from = 0;
    while let Some(at) = xpl_core::util::utf16_index_of(&text, &needle, from) {
        if at == 0 || !is_name_unit(units[at - 1]) {
            paren = Some(at);
            break;
        }
        from = at + 1;
    }
    let Some(paren) = paren else {
        return if text.contains(&format!("{name}{{")) {
            format!("{name}{{…}}")
        } else {
            format!("{name}()")
        };
    };
    let open = paren + utf16_len(name);
    let Some(close) = matching_close(&units, open) else {
        return format!("{name}(…)");
    };
    let args = if close > open {
        js_trim(&units_text(&units, open + 1, close)).to_string()
    } else {
        String::new()
    };
    let shown = if utf16_len(&args) > 32 {
        short_args(&args)
    } else {
        args
    };
    format!("{name}({shown})")
}

/// Long arguments, cut: a name stays, a call keeps its own name (`job, backoffDelay(…)`, so the step says what it
/// computes), anything else is `…`. All of it is `…` when even that is long.
fn short_args(args: &str) -> String {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}_$][\p{L}\p{N}_$.]*$").expect("a valid pattern"));
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        crate::outside::js_regex(r"(?s)^(?:new{S}+)?([\p{L}_$][\p{L}\p{N}_$]*){S}*\(.*\)$")
    });
    let units: Vec<u16> = args.encode_utf16().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i <= units.len() {
        let c = units.get(i).copied();
        let quote = matches!(c, Some(0x22 | 0x27 | 0x60));
        if quote || matches!(c, Some(0x28 | 0x5B | 0x7B)) {
            let end = if quote {
                closing_quote(&units, i)
            } else {
                matching_close(&units, i)
            };
            let Some(end) = end else {
                return "…".to_string();
            };
            i = end;
        } else if c == Some(0x2C) || i == units.len() {
            parts.push(js_trim(&units_text(&units, start, i)).to_string());
            start = i + 1;
        }
        i += 1;
    }
    let short: Vec<String> = parts
        .iter()
        .map(|part| {
            if NAME.is_match(part) && utf16_len(part) <= 16 {
                return part.clone();
            }
            match CALL.captures(part) {
                Some(call) => format!("{}(…)", &call[1]),
                None => "…".to_string(),
            }
        })
        .collect();
    let text = short.join(", ");
    if utf16_len(&text) > 32 || short.iter().all(|part| part == "…") {
        "…".to_string()
    } else {
        text
    }
}

/// The index of the quote that closes the one at `open`, or None.
fn closing_quote(text: &[u16], open: usize) -> Option<usize> {
    let mut i = open + 1;
    while i < text.len() {
        if text[i] == u16::from(b'\\') {
            i += 1;
        } else if text[i] == text[open] {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The index of the bracket that closes the one at `open` (strings skipped), or None when the text ends first.
fn matching_close(text: &[u16], open: usize) -> Option<usize> {
    let mut depth: i64 = 0;
    let mut quote: Option<u16> = None;
    let mut i = open;
    while i < text.len() {
        let c = text[i];
        match quote {
            Some(q) => {
                if c == u16::from(b'\\') {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                0x22 | 0x27 | 0x60 => quote = Some(c),
                0x28 | 0x5B | 0x7B => depth += 1,
                0x29 | 0x5D | 0x7D => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// The symbol whose code runs for a callee: a class's constructor when it has one.
fn runs_for<'m>(model: &'m IndexModel, callee: &'m IndexedSymbol) -> &'m IndexedSymbol {
    if callee.kind != SymbolKind::Class {
        return callee;
    }
    ["__init__", "constructor", "__new__"]
        .iter()
        .find_map(|name| model.symbol_at(&callee.file, &format!("{}.{name}", callee.path)))
        .unwrap_or(callee)
}

/// `path.slice(path.lastIndexOf(".") + 1)`.
fn last_segment(path: &str) -> &str {
    path.rfind('.').map_or(path, |dot| &path[dot + 1..])
}

/// For a method of a base class that subclasses (outside tests) override: their names, since the code that runs may
/// be theirs (the index has the `extends` references, not which one runs).
fn overrides_hint(model: &IndexModel, callee: &IndexedSymbol) -> String {
    let Some(owner) = owner_of(model, callee) else {
        return String::new();
    };
    if callee.kind != SymbolKind::Method {
        return String::new();
    }
    let name = last_segment(&callee.path);
    let overrides: Vec<String> = model
        .refs_to(&owner.id)
        .iter()
        .filter(|r| r.kind == ReferenceKind::Extends)
        .filter_map(|r| model.symbol(&r.from))
        .filter(|sub| !is_test_file(&sub.file))
        .filter(|sub| {
            model
                .symbol_at(&sub.file, &format!("{}.{name}", sub.path))
                .is_some()
        })
        .map(|sub| format!("{}.{name}", sub.path))
        .collect();
    if overrides.is_empty() {
        return String::new();
    }
    format!(
        " Subclasses override it: {}; {}",
        name_list(&overrides, 4),
        todo("say which one runs here, and anchor it.")
    )
}

/// `text.replace(/~\d+$/, "")`.
fn without_overload(text: &str) -> &str {
    match text.rfind('~') {
        Some(at) if at + 1 < text.len() && text[at + 1..].bytes().all(|b| b.is_ascii_digit()) => {
            &text[..at]
        }
        _ => text,
    }
}

/// A view slug from a symbol path: its last two segments (`Runner.dispatch` -> `runner-dispatch`).
pub fn path_slug(path: &str) -> String {
    static CAMEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").expect("a valid pattern"));
    static OTHER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^a-z0-9]+").expect("a valid pattern"));
    let segments: Vec<&str> = path.split('.').collect();
    let last_two = segments[segments.len().saturating_sub(2)..].join("-");
    let spaced = CAMEL.replace_all(without_overload(&last_two), "$1-$2");
    let lower = spaced.to_lowercase();
    let dashed = OTHER.replace_all(&lower, "-");
    let slug = dashed.trim_matches('-');
    if slug.is_empty() {
        return "path".to_string();
    }
    if RESERVED_PREFIXES.contains(&slug) {
        format!("{slug}-path")
    } else {
        slug.to_string()
    }
}

/// Lines of a symbol.
fn line_count(sym: &IndexedSymbol) -> i64 {
    1 + sym.range.end_line - sym.range.start_line
}

/// Lines of code in a symbol's body: after its first line, not blank and not only closing brackets.
fn body_lines(texts: &TextCache, sym: &IndexedSymbol) -> usize {
    let Some(lines) = texts.lines(&sym.file) else {
        return 0;
    };
    (sym.range.start_line + 1..=sym.range.end_line)
        .filter(|line| {
            !line_at(&lines, *line).chars().all(|c| {
                xpl_core::util::is_js_whitespace(c)
                    || matches!(c, '{' | '}' | '(' | ')' | '[' | ']' | ';')
            })
        })
        .count()
}

/// Is a call on the entry's main path: in no arm of a branch it writes (the code after an `if` that leaves early is the
/// main path; a loop body is too)? An arm starts at its body, so a call in its condition is outside it.
fn on_main_path(blocks: &[ControlBlock], line: i64, col: i64) -> bool {
    !blocks.iter().any(|block| {
        block.kind == BlockKind::Branch
            && block.arms.iter().any(|arm| {
                !arm.implicit
                    && (line > arm.start || (line == arm.start && col >= arm.start_col))
                    && line <= arm.end
            })
    })
}

/// How many symbols of the repository (outside tests) a symbol reaches through calls, at most 3 calls deep.
fn reach_of(model: &IndexModel, start: &IndexedSymbol, skip: &HashSet<&str>) -> usize {
    let mut seen: HashSet<&str> = HashSet::from([start.id.as_str()]);
    let mut frontier: Vec<&str> = vec![start.id.as_str()];
    let mut depth = 0;
    while depth < 3 && !frontier.is_empty() && seen.len() < 60 {
        let mut next: Vec<&str> = Vec::new();
        for id in &frontier {
            for r in model.refs_from(id).iter() {
                if r.kind != ReferenceKind::Call
                    || seen.contains(r.to.as_str())
                    || skip.contains(r.to.as_str())
                {
                    continue;
                }
                let Some(sym) = model.symbol(&r.to) else {
                    continue;
                };
                if is_test_file(&sym.file) {
                    continue;
                }
                seen.insert(r.to.as_str());
                next.push(r.to.as_str());
            }
        }
        frontier = next;
        depth += 1;
    }
    seen.len() - 1
}

/// A step of a drafted sequence (`PatchSequenceStep`, keys in the order the draft writes them).
#[derive(Clone)]
struct SeqStep {
    id: String,
    from: String,
    to: String,
    label: String,
    summary: String,
    anchors: Vec<AnchorInput>,
}

impl SeqStep {
    fn value(&self) -> Value {
        json!({
            "id": self.id,
            "from": self.from,
            "to": self.to,
            "label": self.label,
            "kind": "call",
            "summary": self.summary,
            "anchors": anchor_values(&self.anchors),
        })
    }
}

/// An arm of a drafted `alt`.
struct FrameArm {
    label: String,
    from_step: String,
    to_step: String,
}

/// `implicitArms`: the part of a frame that is the code after an `if` that leaves early (its calls are the path).
enum Rest {
    /// The arm at this position.
    Arm(usize),
    /// The whole frame: an `opt` after a skipping guard.
    Whole,
}

/// A drafted `SequenceFrame`.
struct Frame {
    id: String,
    kind: &'static str,
    label: String,
    from_step: String,
    to_step: String,
    arms: Option<Vec<FrameArm>>,
    rest: Option<Rest>,
}

impl Frame {
    fn value(&self) -> Value {
        let mut map = Map::new();
        map.insert("id".into(), json!(self.id));
        map.insert("kind".into(), json!(self.kind));
        map.insert("label".into(), json!(self.label));
        map.insert("fromStep".into(), json!(self.from_step));
        map.insert("toStep".into(), json!(self.to_step));
        if let Some(arms) = &self.arms {
            let arms: Vec<Value> = arms
                .iter()
                .map(|a| json!({ "label": a.label, "fromStep": a.from_step, "toStep": a.to_step }))
                .collect();
            map.insert("arms".into(), Value::Array(arms));
        }
        Value::Object(map)
    }

    /// The steps `implicitArms` maps the frame to.
    fn rest(&self) -> Option<(&str, &str)> {
        match self.rest.as_ref()? {
            Rest::Whole => Some((&self.from_step, &self.to_step)),
            Rest::Arm(at) => self
                .arms
                .as_ref()
                .and_then(|arms| arms.get(*at))
                .map(|a| (a.from_step.as_str(), a.to_step.as_str())),
        }
    }
}

/// One sequence of a path draft: the view, its participants and calls, and what was left out.
struct PathSequence<'m> {
    /// Where the calls are: the entry, or what it forwards to.
    entry: PathEntry<'m>,
    /// The entry asked for: `entry`, or the first that forwards to it.
    origin: PathEntry<'m>,
    /// The participant id of `origin`.
    entry_id: String,
    view_id: String,
    view: Value,
    frames: Vec<Frame>,
    participants: Vec<String>,
    /// The calls of `entry`, each with its sequence step (the forwarding calls before them have no tour step).
    calls: Vec<(Call<'m>, SeqStep)>,
    /// The ids of the steps of the forwarding calls.
    forward_steps: Vec<String>,
    /// Callees of `entry` that are not drawn (helpers, conversions, guards) or drawn once for several calls.
    skipped: usize,
    notes: Vec<String>,
}

/// `Serializer.dumps`, or `URLSafeTimedSerializer.dumps` for a method asked on a class that inherits it.
fn asked_name(entry: &PathEntry) -> String {
    match entry.via {
        Some(via) => format!("{}.{}", via.path, last_segment(&entry.symbol.path)),
        None => entry.symbol.path.clone(),
    }
}

/// The lightest call of a list: the lowest score, the later one of two equal.
fn lightest(calls: &[Call], list: &[usize]) -> usize {
    let mut best = list[0];
    for at in list {
        if calls[*at].score <= calls[best].score {
            best = *at;
        }
    }
    best
}

/// `Err` is the message of a sequence that cannot be drawn.
fn path_sequence<'m>(
    input: &DraftInput<'m>,
    entry: &PathEntry<'m>,
    ids: &mut FreeIds,
) -> Result<PathSequence<'m>, String> {
    let model: &'m IndexModel = input.model;
    let texts = input.texts;
    let l = &DRAFT_LIMITS;
    let mut notes: Vec<String> = Vec::new();
    let sym = entry.symbol;
    let entry_id = format!("sym:{}", sym.id);
    let forwards: &[Forward<'m>] = entry.forwarded_by.as_deref().unwrap_or(&[]);
    let origin = forwards.first().map_or(entry, |f| &f.entry);
    let asked = asked_name(origin);
    if !forwards.is_empty() {
        let to: Vec<String> = forwards
            .iter()
            .map(|f| asked_name(&f.entry))
            .chain(std::iter::once(sym.path.clone()))
            .skip(1)
            .map(|name| tick(&name))
            .collect();
        notes.push(format!(
            "{} only forwards to {}; the sequence shows the calls of {}",
            tick(&asked),
            to.join(", which only forwards to "),
            tick(&sym.path)
        ));
    }
    if let Some(stopped) = &entry.stopped {
        let to = tick(&stopped.to.path);
        notes.push(if stopped.cycle {
            format!(
                "{} forwards back to {to}, already on the path: the sequence stops at {}",
                tick(&sym.path),
                tick(&sym.path)
            )
        } else {
            format!(
                "followed {FORWARD_HOPS} forwards at most: {} only forwards to {to} too; `xpl draft path <explainer> sym:{} -o <file>` draws the calls of {to}",
                tick(&sym.path),
                stopped.to.id
            )
        });
    }

    // the entry and what it contains (nested functions are part of it)
    let mut inside: IndexSet<&str> = IndexSet::new();
    fn walk<'m>(model: &'m IndexModel, s: &'m IndexedSymbol, inside: &mut IndexSet<&'m str>) {
        inside.insert(&s.id);
        for child in model.child_symbols(&s.id).iter() {
            walk(model, child, inside);
        }
    }
    walk(model, sym, &mut inside);
    let entry_owner = owner_of(model, sym);
    // the class the entry runs on: the one it was asked on, else its own
    let runtime = entry.via.or(entry_owner);
    let family: HashSet<&str> = runtime
        .map(|r| {
            method_order(model, r)
                .into_iter()
                .map(|c| c.id.as_str())
                .collect()
        })
        .unwrap_or_default();
    if let Some(via) = origin.via {
        notes.insert(
            0,
            format!(
                "{asked} is inherited: it resolves to sym:{}, the first class in {}'s method order that defines it. The path starts there, and its calls to methods of {} and its bases go where that order finds them",
                origin.symbol.id, via.path, via.path
            ),
        );
    }

    let mut refs: Vec<&'m Reference> = inside
        .iter()
        .flat_map(|id| model.refs_from(id).iter())
        // a call out of the entry, or back into it (recursion)
        .filter(|r| {
            r.kind == ReferenceKind::Call
                && (!inside.contains(r.to.as_str()) || r.to == sym.id)
                && model.symbol(&r.to).is_some()
        })
        .collect();
    refs.sort_by(|a, b| {
        a.site
            .start_line
            .cmp(&b.site.start_line)
            .then(
                a.site
                    .start_col
                    .unwrap_or(0)
                    .cmp(&b.site.start_col.unwrap_or(0)),
            )
            .then_with(|| locale_compare(&a.to, &b.to))
    });

    let blocks: &[ControlBlock] = entry.blocks.as_deref().unwrap_or(&[]);
    let mut all: Vec<Call<'m>> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    // Callees called more than once: one step each, at the first call.
    let mut repeated: IndexMap<String, usize> = IndexMap::new();
    let mut built: Vec<String> = Vec::new();
    let mut helpers: Vec<String> = Vec::new();
    let mut guards: Vec<String> = Vec::new();
    // the conditions of the branches: the code on an arm's first line before its body (`if result.OK() {`)
    let guard_at = |line: i64, col: i64| {
        blocks.iter().any(|block| {
            block.kind == BlockKind::Branch
                && block.arms.iter().any(|arm| {
                    !arm.implicit
                        && arm.condition != "else"
                        && arm.start == line
                        && col < arm.start_col
                })
        })
    };
    let push_once = |list: &mut Vec<String>, path: &str| {
        if !list.iter().any(|p| p == path) {
            list.push(path.to_string());
        }
    };
    for r in refs {
        let Some(mut callee) = model.symbol(&r.to) else {
            continue;
        };
        let mut hop = false;
        let mut dispatched: Option<&IndexedSymbol> = None;
        let recursion = callee.id == sym.id;
        let declared = if recursion {
            None
        } else {
            owner_of(model, callee)
        };
        if declared.is_some_and(|d| d.kind == SymbolKind::Interface)
            || callee.kind == SymbolKind::Interface
        {
            // a call through an interface: what runs is the implementation, when the index knows one outside tests
            let impls: Vec<&IndexedSymbol> = implementations_of(model, &callee.id)
                .iter()
                .filter_map(|imp| model.symbol(&imp.id))
                .filter(|s| !is_test_file(&s.file))
                .collect();
            if impls.len() == 1 {
                callee = impls[0];
                hop = true;
            }
        } else if let (Some(runtime), Some(declared)) = (runtime, declared) {
            if family.contains(declared.id.as_str()) && callee.kind == SymbolKind::Method {
                // a method of the class the entry runs on: the one its method order finds (a mixin's override)
                let name = last_segment(&callee.path);
                if let Some(found) = method_of(model, runtime, name) {
                    if found.id != callee.id {
                        dispatched = Some(found);
                        callee = found;
                    }
                }
            }
        }
        if !recursion && inside.contains(callee.id.as_str()) {
            continue;
        }
        // a conversion to a type, or data built from a type with no constructor: no code of the repo runs
        if !recursion
            && (TYPE_KINDS.contains(&callee.kind)
                || (callee.kind == SymbolKind::Class
                    && std::ptr::eq(runs_for(model, callee), callee)))
        {
            push_once(&mut built, &callee.path);
            continue;
        }
        let owner = if callee.kind == SymbolKind::Class {
            Some(callee)
        } else {
            owner_of(model, callee)
        };
        let runs = runs_for(model, callee);
        // a helper of the entry's own class (or of a class it inherits from), or of its file, that is one line and calls
        // nothing: not worth an arrow
        let own = match owner {
            Some(owner) => {
                Some(owner.id.as_str()) == entry_owner.map(|o| o.id.as_str())
                    || family.contains(owner.id.as_str())
            }
            None => callee.file == sym.file && callee.kind == SymbolKind::Function,
        };
        // a one-liner that only calls other one-liners (`isNonArrayObject` calls `isObject`) is a one-liner too
        let calls_more = model.refs_from(&runs.id).iter().any(|c| {
            if c.kind != ReferenceKind::Call || c.to == runs.id {
                return false;
            }
            let one_liner = model
                .symbol(&c.to)
                .is_some_and(|t| is_callable(t.kind) && body_lines(texts, t) <= 1);
            !one_liner
        });
        if !recursion && own && body_lines(texts, runs) <= 1 && !calls_more {
            push_once(&mut helpers, &runs.path);
            continue;
        }
        // a one-line check that is the whole point of a branch's condition: the frame's guard says it
        let col = r.site.start_col.unwrap_or(1);
        if !recursion
            && body_lines(texts, runs) <= 1
            && !calls_more
            && guard_at(r.site.start_line, col)
        {
            push_once(&mut guards, &runs.path);
            continue;
        }
        // each recursive call is drawn (they usually recurse on different inputs); other callees once, at the first
        // call, and again at the first call on the main path (in no branch arm) when the first was in a branch: the
        // `delay` of an early exit and the `delay` of the main path both show
        let main = on_main_path(blocks, r.site.start_line, col);
        let main_key = format!("{}\0main", callee.id);
        if !recursion && (seen.contains(&main_key) || (seen.contains(&callee.id) && !main)) {
            *repeated.entry(callee.id.clone()).or_insert(1) += 1;
            continue;
        }
        seen.insert(callee.id.clone());
        if main {
            seen.insert(main_key);
        }
        // a method of the entry's own class is a lifeline of its own (`Ky.#run` calls `Ky.#retry`): the class's
        // lifeline would stand for the entry too. A method of another class goes to the lifeline of its class, a
        // function to its own; only recursion is a call of the entry to itself.
        let participant = if recursion {
            entry_id.clone()
        } else {
            let lane = match owner {
                Some(owner) if !own => owner,
                _ => callee,
            };
            format!("sym:{}", lane.id)
        };
        let skip: HashSet<&str> = HashSet::from([sym.id.as_str()]);
        let score = if recursion {
            1000.0
        } else if is_log_call(last_segment(&callee.path)) {
            0.0
        } else {
            3.0 * reach_of(model, runs, &skip).min(20) as f64
                + line_count(runs).min(60) as f64 / 6.0
                + if participant.starts_with(&format!("sym:{}#", sym.file)) {
                    0.0
                } else {
                    2.0
                }
        };
        let class_lane = match owner {
            Some(owner) if !recursion && own && participant == format!("sym:{}", callee.id) => {
                Some(format!("sym:{}", owner.id))
            }
            _ => None,
        };
        all.push(Call {
            reference: r,
            callee,
            participant,
            hop,
            dispatched,
            score,
            class_lane,
        });
    }
    if !repeated.is_empty() {
        notes.push(format!(
            "called more than once, drawn at the first call (and at the first on the main path): {}",
            repeated
                .iter()
                .map(|(id, n)| format!(
                    "{} ({n} calls)",
                    model.symbol(id).map_or(id.as_str(), |s| s.path.as_str())
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !built.is_empty() {
        notes.push(format!(
            "not drawn, a conversion to a type or data built from it (no code of it runs): {}",
            built.join(", ")
        ));
    }
    if !helpers.is_empty() {
        notes.push(format!(
            "not drawn, one-line helpers that call nothing or only other one-liners: {}",
            helpers.join(", ")
        ));
    }
    if !guards.is_empty() {
        notes.push(format!(
            "not drawn, one-line checks that a branch's condition makes: {}",
            guards.join(", ")
        ));
    }
    if all.is_empty() {
        let blind = no_references(model, Some(&sym.file));
        return Err(if built.len() + helpers.len() + guards.len() > 0 {
            format!(
                "{entry_id} makes no call worth drawing, every call it makes is left out ({}): start from a callee with more code, or explain it in a guide step",
                notes.join("; ")
            )
        } else if let Some(language) = blind {
            format!(
                "{language}: the index has no references for this language, so there is no call to draw; write the steps by hand from `xpl show {}`",
                sym.file
            )
        } else {
            format!(
                "{entry_id} makes no call the index knows (calls into libraries outside the repository are not indexed): there is nothing to draw"
            )
        });
    }

    // what matters least goes first: the call that reaches the least code, the later one first
    let mut calls: Vec<usize> = (0..all.len()).collect();
    let mut dropped: Vec<usize> = Vec::new();
    let call_room = l.path_calls as i64 - forwards.len() as i64;
    while calls.len() as i64 > call_room {
        let drop = lightest(&all, &calls);
        dropped.push(drop);
        calls.retain(|c| *c != drop);
    }
    let participants_of = |all: &[Call], calls: &[usize]| -> Vec<String> {
        std::iter::once(entry_id.clone())
            .chain(
                calls
                    .iter()
                    .map(|c| all[*c].participant.clone())
                    .filter(|p| *p != entry_id)
                    .collect::<IndexSet<String>>(),
            )
            .collect()
    };
    let lane_room = l.participants as i64 - forwards.len() as i64;
    // Over the lifeline cap, the entry's own methods that matter least fold into one lifeline for their class
    // (the first ones keep their own), so their calls stay: the cap folds lifelines before it drops calls.
    let mut folded: Vec<usize> = Vec::new();
    while participants_of(&all, &calls).len() as i64 > lane_room {
        let own: Vec<usize> = calls
            .iter()
            .copied()
            .filter(|c| {
                all[*c]
                    .class_lane
                    .as_ref()
                    .is_some_and(|lane| *lane != all[*c].participant)
            })
            .collect();
        let shown = participants_of(&all, &calls);
        let lane_shown = own.iter().any(|c| {
            all[*c]
                .class_lane
                .as_ref()
                .is_some_and(|lane| shown.contains(lane))
        });
        // folding the one method left into a new class lifeline would not save one
        let lanes: HashSet<&str> = own.iter().map(|c| all[*c].participant.as_str()).collect();
        if lanes.len() < if lane_shown { 1 } else { 2 } {
            break;
        }
        let least = all[lightest(&all, &own)].participant.clone();
        for c in &calls {
            if all[*c].participant != least {
                continue;
            }
            let lane = all[*c].class_lane.clone().unwrap_or_default();
            all[*c].participant = lane;
            folded.push(*c);
        }
    }
    if let Some(first) = folded.first() {
        let owner = owner_of(model, all[*first].callee).map_or("undefined", |o| o.path.as_str());
        let mut order = folded.clone();
        order.sort_by_key(|c| calls.iter().position(|x| x == c));
        notes.push(format!(
            "methods of {owner} drawn on one lifeline for the class (at most {} participants): {}",
            l.participants,
            order
                .iter()
                .map(|c| all[*c].callee.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    while participants_of(&all, &calls).len() as i64 > lane_room {
        // the participant whose calls matter least goes
        let mut weight: IndexMap<&str, f64> = IndexMap::new();
        for c in &calls {
            let call = &all[*c];
            if call.participant == entry_id {
                continue;
            }
            let w = weight.entry(call.participant.as_str()).or_insert(0.0);
            *w = w.max(call.score);
        }
        let order = participants_of(&all, &calls);
        let position = |p: &str| order.iter().position(|o| o == p);
        let mut ranked: Vec<(&str, f64)> = weight.into_iter().collect();
        ranked.sort_by(|a, b| by_number(a.1, b.1).then(position(b.0).cmp(&position(a.0))));
        let Some(least) = ranked.first().map(|(p, _)| p.to_string()) else {
            break;
        };
        dropped.extend(
            calls
                .iter()
                .copied()
                .filter(|c| all[*c].participant == least),
        );
        calls.retain(|c| all[*c].participant != least);
    }
    if !dropped.is_empty() {
        notes.push(format!(
            "calls left out of the sequence (at most {} calls and {} participants), the ones that reach the least code: {}",
            l.path_calls,
            l.participants,
            dropped
                .iter()
                .map(|c| all[*c].callee.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // the entries that only forward come first, each a lifeline, so the reader sees where the path starts
    let participants: Vec<String> = forwards
        .iter()
        .map(|f| format!("sym:{}", f.entry.symbol.id))
        .chain(participants_of(&all, &calls))
        .collect::<IndexSet<String>>()
        .into_iter()
        .collect();

    let view_id = ids.get("view", &path_slug(&asked));
    let step_slug = view_id["view:".len()..].to_string();
    // The name a call site calls (`ExecuteC` of `c.ExecuteC()`).
    let called_name = |r: &Reference| -> String {
        let after = r.to.find('#').map_or(r.to.as_str(), |at| &r.to[at + 1..]);
        without_overload(after.rsplit('.').next().unwrap_or("")).to_string()
    };
    let forward_steps: Vec<SeqStep> = forwards
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let to = forwards.get(i + 1).map_or(sym, |n| n.entry.symbol);
            let file = &f.entry.symbol.file;
            let r = f.reference;
            SeqStep {
                id: format!("{step_slug}:{}", i + 1),
                from: format!("sym:{}", f.entry.symbol.id),
                to: format!("sym:{}", to.id),
                label: call_label(texts, file, &r.site, &called_name(r)),
                summary: todo(&format!(
                    "why {} hands over to {} (it does nothing else), in one sentence.",
                    tick(&f.entry.symbol.path),
                    tick(&to.path)
                )),
                anchors: site_anchor(
                    model,
                    texts,
                    &r.from,
                    file,
                    r.site.start_line,
                    r.site.end_line,
                    AnchorRole::CallSite,
                )
                .into_iter()
                .chain(std::iter::once(whole(to)))
                .collect(),
            }
        })
        .collect();
    let steps: Vec<(Call<'m>, SeqStep)> = calls
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let call = all[*c].clone();
            let name = called_name(call.reference);
            let site = site_anchor(
                model,
                texts,
                &call.reference.from,
                &sym.file,
                call.reference.site.start_line,
                call.reference.site.end_line,
                AnchorRole::CallSite,
            );
            let recursion = call.callee.id == sym.id;
            let anchors: Vec<AnchorInput> = site
                .into_iter()
                .chain((!recursion).then(|| whole(runs_for(model, call.callee))))
                .collect();
            let what = if recursion {
                "what this call into itself does (one level down: on what input, and when it stops)."
            } else if call.hop {
                "what happens at this call, with its condition (the call goes through an interface)."
            } else {
                "what happens at this call, with its condition."
            };
            let hint = match call.dispatched {
                Some(dispatched) => format!(
                    " The index points at {}; {} runs {} (its method order).",
                    tick(model.symbol(&call.reference.to).map_or("", |s| s.path.as_str())),
                    entry
                        .via
                        .or(runtime)
                        .map_or("undefined", |c| c.path.as_str()),
                    tick(&dispatched.path)
                ),
                None if recursion => String::new(),
                None => overrides_hint(model, call.callee),
            };
            let step = SeqStep {
                id: format!("{step_slug}:{}", forwards.len() + i + 1),
                from: entry_id.clone(),
                to: call.participant.clone(),
                label: call_label(texts, &sym.file, &call.reference.site, &name),
                summary: todo(what) + &hint,
                anchors,
            };
            (call, step)
        })
        .collect();

    let frames = path_frames(blocks, &steps, &step_slug, ids);

    let mut view = Map::new();
    view.insert("id".into(), json!(view_id));
    view.insert("type".into(), json!("sequence"));
    view.insert(
        "title".into(),
        json!(todo(&format!(
            "what this sequence shows, in plain words (it starts at {})",
            tick(&asked)
        ))),
    );
    view.insert(
        "scope".into(),
        json!({
            "root": "repo",
            "depth": 2,
            "question": todo("the question this path answers"),
            "entryPoints": [origin.symbol.id],
        }),
    );
    view.insert("participants".into(), json!(participants));
    view.insert(
        "steps".into(),
        Value::Array(
            forward_steps
                .iter()
                .map(SeqStep::value)
                .chain(steps.iter().map(|s| s.1.value()))
                .collect(),
        ),
    );
    if !frames.is_empty() {
        view.insert(
            "frames".into(),
            Value::Array(frames.iter().map(Frame::value).collect()),
        );
    }
    Ok(PathSequence {
        entry: entry.clone(),
        origin: origin.clone(),
        entry_id: format!("sym:{}", origin.symbol.id),
        view_id,
        view: Value::Object(view),
        frames,
        participants,
        calls: steps,
        forward_steps: forward_steps.into_iter().map(|s| s.id).collect(),
        skipped: repeated.len() + built.len() + helpers.len() + guards.len(),
        notes,
    })
}

/// Forwards a path follows at most (`ExecuteContext` -> `Execute` -> `ExecuteC`).
pub const FORWARD_HOPS: usize = 3;
/// Lines of code an entry that only forwards has at most (Go's `_, err := c.ExecuteC()` and `return err`).
pub const FORWARD_LINES: usize = 3;

/// The call an entry only forwards with: its body has at most `FORWARD_LINES` lines of code, and the one call the
/// index knows of it is drawn, outside loops and branches (a call in an `if`'s condition counts: Go's `main`
/// with `if err := run(); err != nil {`). None for anything else, recursion included.
fn forward_of<'m>(
    input: &DraftInput<'m>,
    entry: &PathEntry<'m>,
) -> Result<Option<Call<'m>>, Error> {
    if body_lines(input.texts, entry.symbol) > FORWARD_LINES {
        return Ok(None);
    }
    let bare = PathEntry {
        symbol: entry.symbol,
        via: entry.via,
        blocks: entry.blocks.clone(),
        forwarded_by: None,
        stopped: None,
    };
    let mut ids = FreeIds::new(input.explainer)?;
    let Ok(seq) = path_sequence(input, &bare, &mut ids) else {
        return Ok(None);
    };
    if seq.calls.len() != 1 || seq.skipped > 0 || !seq.frames.is_empty() {
        return Ok(None);
    }
    let call = seq.calls.into_iter().next().map(|c| c.0);
    Ok(call.filter(|call| call.callee.id != entry.symbol.id))
}

/// The entry whose calls a path draws: past the entries that only forward (`Command.Execute`, whose one line calls
/// `Command.ExecuteC`), at most `FORWARD_HOPS` of them, to the first that does more. A forward back to an entry on
/// the path stops there, and so does one to a function with no call to draw. `blocks_of` reads the loops and
/// branches of each function it reaches. `Err` is what TypeScript throws (a malformed explainer).
pub fn follow_forwards<'m>(
    input: &DraftInput<'m>,
    entry: PathEntry<'m>,
    blocks_of: &dyn Fn(&IndexedSymbol) -> Option<Vec<ControlBlock>>,
) -> Result<PathEntry<'m>, Error> {
    let model: &'m IndexModel = input.model;
    let mut current = entry;
    loop {
        let Some(call) = forward_of(input, &current)? else {
            return Ok(current);
        };
        let target = runs_for(model, call.callee);
        let mut chain: Vec<Forward<'m>> = current.forwarded_by.clone().unwrap_or_default();
        chain.push(Forward {
            entry: current.clone(),
            reference: call.reference,
        });
        if chain.iter().any(|f| f.entry.symbol.id == target.id) {
            current.stopped = Some(Stopped {
                to: target,
                cycle: true,
            });
            return Ok(current);
        }
        if chain.len() > FORWARD_HOPS {
            current.stopped = Some(Stopped {
                to: target,
                cycle: false,
            });
            return Ok(current);
        }
        // a method of the class the path runs on keeps that class (a subclass's override still wins)
        let owner = owner_of(model, target);
        let via = match (current.via, owner) {
            (Some(via), Some(owner))
                if method_order(model, via)
                    .iter()
                    .any(|c| std::ptr::eq(*c, owner)) =>
            {
                Some(via)
            }
            _ => None,
        };
        let next = PathEntry {
            symbol: target,
            via,
            blocks: blocks_of(target),
            forwarded_by: Some(chain),
            stopped: None,
        };
        let mut ids = FreeIds::new(input.explainer)?;
        if path_sequence(input, &next, &mut ids).is_err() {
            return Ok(current);
        }
        current = next;
    }
}

/// Frames of a drafted sequence, at most this many (the outermost first).
const MAX_FRAMES: usize = 5;

/// The frames around the drawn calls: a `loop` around the calls in a loop, an `alt` around the calls of a branch whose
/// calls sit in two or more of its arms (with an arm per arm that has calls), an `opt` around the calls of a branch
/// that has calls in one arm only. Each label is a TODO that quotes the code that decides.
fn path_frames(
    blocks: &[ControlBlock],
    steps: &[(Call, SeqStep)],
    slug: &str,
    ids: &mut FreeIds,
) -> Vec<Frame> {
    let line_of = |s: &(Call, SeqStep)| s.0.reference.site.start_line;
    // a call on an arm's first line counts only from the column where the arm's body starts
    let within = |start: i64, end: i64, start_col: i64| -> Vec<usize> {
        (0..steps.len())
            .filter(|at| {
                let s = &steps[*at];
                let line = line_of(s);
                line <= end
                    && (line > start
                        || (line == start
                            && s.0.reference.site.start_col.unwrap_or(1) >= start_col))
            })
            .collect()
    };
    let step_id = |at: usize| steps[at].1.id.clone();
    let mut frames: Vec<Frame> = Vec::new();
    for block in blocks {
        if frames.len() >= MAX_FRAMES {
            break;
        }
        let code = tick(&block.condition);
        let kind: &'static str;
        let in_frame: Vec<usize>;
        let label: String;
        let mut arms: Option<Vec<FrameArm>> = None;
        if block.kind == BlockKind::Loop {
            in_frame = within(block.start, block.end, 1);
            kind = "loop";
            label = todo(&format!(
                "what repeats and until when, in a few words (now: {code})"
            ));
        } else {
            let with_calls: Vec<(&crate::control_blocks::Arm, Vec<usize>)> = block
                .arms
                .iter()
                .map(|arm| (arm, within(arm.start, arm.end, arm.start_col)))
                .filter(|a| !a.1.is_empty())
                .collect();
            if with_calls.is_empty() {
                continue;
            }
            let guard =
                (with_calls.len() == 1 && with_calls[0].0.implicit).then(|| with_calls[0].0);
            // a guard that returns with no drawn call (`if err != nil { return err }`) frames nothing: the code after
            // it is the path itself. One that skips the rest of a loop body (`if (!job) { sleep(); continue }`) makes
            // that rest an opt, so the skip is not lost.
            let skips = guard
                .is_some_and(|g| matches!(g.leaves_with.as_deref(), Some("continue" | "break")));
            if guard.is_some() && !skips {
                continue;
            }
            in_frame = with_calls
                .iter()
                .flat_map(|a| a.1.iter().copied())
                .collect();
            kind = if with_calls.len() >= 2 { "alt" } else { "opt" };
            // the frame names the decision; each arm quotes the code that picks it (so no code is quoted twice)
            label = if kind == "alt" {
                todo("what is decided, in 2-4 words (the decision; each arm says its condition)")
            } else if let Some(guard) = guard {
                todo(&format!(
                    "when the rest of the loop body runs, in a few words (the code: {code} skips it with `{}`)",
                    guard.leaves_with.as_deref().unwrap_or("undefined")
                ))
            } else {
                todo(&format!(
                    "when these calls run, in a few words (now: {code})"
                ))
            };
            // each arm runs from its first call to the call before the next arm (a call in an `else if` condition
            // stays with the arm above it): the arms split the frame's steps, as validation wants
            if kind == "alt" {
                arms = Some(
                    with_calls
                        .iter()
                        .enumerate()
                        .map(|(n, (arm, calls))| FrameArm {
                            label: if arm.implicit {
                                todo(&format!(
                                    "otherwise, in a few words (the code after {code}, which leaves early)"
                                ))
                            } else if arm.condition == "else" {
                                todo("otherwise, in a few words")
                            } else {
                                todo(&format!(
                                    "the condition, in a few words (now: {})",
                                    tick(&arm.condition)
                                ))
                            },
                            from_step: step_id(calls[0]),
                            to_step: match with_calls.get(n + 1) {
                                // `order[order.indexOf(next) - 1]`: the step before the next arm's first
                                Some(next) => match next.1[0].checked_sub(1) {
                                    Some(at) => step_id(at),
                                    None => "undefined".to_string(),
                                },
                                None => step_id(*in_frame.last().expect("an alt has calls")),
                            },
                        })
                        .collect(),
                );
            }
        }
        let (Some(first), Some(last)) = (in_frame.first(), in_frame.last()) else {
            continue;
        };
        let last_implicit = block.arms.last().is_some_and(|a| a.implicit);
        let mut rest = None;
        if last_implicit {
            if let Some(arms) = arms.as_ref().filter(|a| !a.is_empty()) {
                rest = Some(Rest::Arm(arms.len() - 1));
            }
        }
        // the opt after a skipping guard is all "rest": its calls are the main path, not a branch of the tour
        if kind == "opt" && last_implicit {
            rest = Some(Rest::Whole);
        }
        frames.push(Frame {
            id: ids.get("frame", &format!("{slug}-{kind}")),
            kind,
            label,
            from_step: step_id(*first),
            to_step: step_id(*last),
            arms,
            rest,
        });
    }
    frames
}

/// A sequence per entry (the calls each one makes, depth 1), and one tour: the big picture, then a step per main
/// call of each sequence. Two entries answer a question with two halves (`dumps`, then `loads`) in one tour.
pub fn draft_path(input: &DraftInput, entries: &[PathEntry]) -> Result<Draft, Error> {
    static LISTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"called more than once|calls left out of the sequence")
            .expect("a valid pattern")
    });
    static CALL_COUNT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r" \([0-9]+ calls\)$").expect("a valid pattern"));
    static NOW: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"now: (`[^`]+`)").expect("a valid pattern"));
    let model = input.model;
    let l = &DRAFT_LIMITS;
    let mut ids = FreeIds::new(input.explainer)?;
    let stored = stored_node_ids(input.explainer);
    let mut notes: Vec<String> = Vec::new();
    let mut sequences: Vec<PathSequence> = Vec::new();
    for entry in entries {
        let seq = path_sequence(input, entry, &mut ids).map_err(Error::new)?;
        for n in &seq.notes {
            notes.push(if entries.len() > 1 {
                format!("{}: {n}", tick(&seq.view_id))
            } else {
                n.clone()
            });
        }
        sequences.push(seq);
    }
    let Some(first) = sequences.first() else {
        // `sequences[0]!.view` on no entries
        return Err(Error::new(
            "Cannot read properties of undefined (reading 'view')",
        ));
    };

    // the tour stays inside the skill's budget (at most `path_steps` steps): the map of the files (when the path
    // crosses two or more), a big-picture step per sequence and the step on where to go next; the main calls of each
    // sequence share what is left
    let files: Vec<&str> = sequences
        .iter()
        .flat_map(|seq| seq.participants.iter())
        .filter_map(|id| model.file_of_symbol_id(id.get("sym:".len()..).unwrap_or("")))
        .filter(|f| !is_test_file(f))
        .collect::<IndexSet<&str>>()
        .into_iter()
        .collect();
    let crosses_files = files.len() >= 2;
    let n = sequences.len() as f64;
    let per_sequence = ((l.path_steps as f64 - if crosses_files { 2.0 } else { 1.0 } - n) / n)
        .floor()
        .max(1.0) as usize;
    let mut nodes: Vec<Value> = Vec::new();
    let mut overlaid: HashSet<String> = HashSet::new();
    let mut tour_steps: Vec<Value> = Vec::new();
    let next = |steps: &Vec<Value>| format!("t{}", steps.len() + 1);
    for (index, seq) in sequences.iter().enumerate() {
        for id in &seq.participants {
            if !overlaid.insert(id.clone()) {
                continue;
            }
            nodes.extend(overlay(
                &stored,
                id,
                todo("one sentence: what it does on this path."),
                &[],
            ));
        }
        // a branch (an alt or opt frame, the outermost one) is one tour step: its calls together, how it decides
        let order: Vec<&str> = seq.calls.iter().map(|c| c.1.id.as_str()).collect();
        let index_of = |id: &str| {
            order
                .iter()
                .position(|o| *o == id)
                .map_or(-1, |at| at as i64)
        };
        let holds = |from: &str, to: &str, step: &str| {
            index_of(from) <= index_of(step) && index_of(step) <= index_of(to)
        };
        // (a step in the arm after an early exit is on the main path, not in that branch)
        let branch_of = |step: &str| -> Option<usize> {
            seq.frames.iter().position(|f| {
                f.kind != "loop"
                    && holds(&f.from_step, &f.to_step, step)
                    && !f.rest().is_some_and(|(from, to)| holds(from, to, step))
            })
        };
        struct Group {
            calls: Vec<usize>,
            frame: Option<usize>,
        }
        let mut groups: Vec<Group> = Vec::new();
        for (at, call) in seq.calls.iter().enumerate() {
            let frame = branch_of(&call.1.id);
            match groups.last_mut() {
                Some(last) if frame.is_some() && last.frame == frame => last.calls.push(at),
                _ => groups.push(Group {
                    calls: vec![at],
                    frame,
                }),
            }
        }
        // a branch with two outcomes says how the path ends: it keeps its step before any single call
        // (an opt is one of the outcomes too: the success path keeps its step before a log line)
        let weight = |g: &Group| {
            g.calls
                .iter()
                .map(|c| seq.calls[*c].0.score)
                .fold(f64::NEG_INFINITY, f64::max)
                + match g.frame.map(|f| seq.frames[f].kind) {
                    Some("alt") => 1000.0,
                    Some("opt") => 500.0,
                    _ => 0.0,
                }
        };
        let mut main: Vec<Group> = groups;
        let mut quiet: Vec<usize> = Vec::new();
        while main.len() > per_sequence {
            let mut drop = 0;
            for (at, g) in main.iter().enumerate() {
                if weight(g) <= weight(&main[drop]) {
                    drop = at;
                }
            }
            let group = main.remove(drop);
            quiet.extend(group.calls);
        }
        let quiet_names: Vec<&str> = quiet
            .iter()
            .map(|c| seq.calls[*c].0.callee.path.as_str())
            .collect();
        if !quiet.is_empty() {
            notes.push(format!(
                "{}calls without a tour step of their own (at most {}): {}",
                if sequences.len() > 1 {
                    format!("{}: ", tick(&seq.view_id))
                } else {
                    String::new()
                },
                plural(per_sequence, "call step"),
                quiet_names.join(", ")
            ));
        }
        let start = asked_name(&seq.origin);
        let focus: Vec<&str> = std::iter::once(seq.entry_id.as_str())
            .chain(seq.forward_steps.iter().map(String::as_str))
            .collect();
        let mut body: Vec<String> = vec![
            todo("where this path starts, what it ends with, and which call decides the outcome."),
            // author instructions are TODOs, so that `todo-left` stops them from reaching a reader
            todo("check the conditions, repeated calls and left-out branches in the code, then delete this line."),
        ];
        for text in seq.notes.iter().filter(|text| LISTED.is_match(text)) {
            let tail = match text.rfind(": ") {
                Some(at) => &text[at + 2..],
                None => xpl_core::util::js_slice(text, 1, None),
            };
            let targets: Vec<String> = tail
                .split(", ")
                .map(|name| tick(&CALL_COUNT.replace(name, "")))
                .collect();
            let targets = targets.join(", ");
            body.push(if text.starts_with("called more than once") {
                todo(&format!(
                    "say if these repeated calls matter, or delete this line: {targets}."
                ))
            } else {
                todo(&format!(
                    "say what these left-out calls do, or delete this line: {targets}."
                ))
            });
        }
        body.push(if quiet_names.is_empty() {
            String::new()
        } else {
            format!(
                "Calls without a step of their own: {}. {}",
                name_list(&quiet_names, l.names),
                todo("say what they do in one sentence, or drop this one.")
            )
        });
        // where the reader asked, then where the calls are when it only forwards
        let mut code: Vec<Option<AnchorInput>> = vec![Some(whole(seq.origin.symbol))];
        if seq
            .entry
            .forwarded_by
            .as_ref()
            .is_some_and(|f| !f.is_empty())
        {
            code.push(Some(whole(seq.entry.symbol)));
        }
        tour_steps.push(tour_step(
            model,
            &next(&tour_steps),
            &seq.view_id,
            &focus,
            &note(
                &if index == 0 {
                    todo("the answer to the question, as a plain statement")
                } else {
                    todo(&format!(
                        "the next part of the answer, from {}, as a plain statement",
                        tick(&start)
                    ))
                },
                &body,
            ),
            &code,
        ));
        for group in &main {
            let step = &seq.calls[group.calls[0]].1;
            let frame = group.frame.map(|f| &seq.frames[f]);
            // a branch whose other arm is the rest of the path (an early exit): its step is about the arm it holds, so
            // two nested branches do not share one heading
            let arm = frame.and_then(|f| {
                f.arms.as_ref().and_then(|arms| {
                    arms.iter().find(|a| {
                        group
                            .calls
                            .iter()
                            .all(|c| holds(&a.from_step, &a.to_step, &seq.calls[*c].1.id))
                    })
                })
            });
            let arm_code = match (frame, arm) {
                (Some(f), Some(arm)) if f.rest.is_some() => {
                    NOW.captures(&arm.label).map(|c| c[1].to_string())
                }
                _ => None,
            };
            let focus: Vec<&str> = group
                .calls
                .iter()
                .map(|c| seq.calls[*c].1.id.as_str())
                .collect();
            let (text, code): (String, Vec<Option<AnchorInput>>) = if frame.is_some() {
                let labels: Vec<&str> = group
                    .calls
                    .iter()
                    .map(|c| seq.calls[*c].1.label.as_str())
                    .collect();
                (
                    note(
                        &todo(&match &arm_code {
                            Some(code) => format!(
                                "what happens in this arm (the code: {code}), as a plain statement"
                            ),
                            None => "what this branch decides, as a plain statement".to_string(),
                        }),
                        &[todo(&format!(
                            "when each call runs ({}), in one short sentence each.",
                            name_list(&labels, l.names)
                        ))],
                    ),
                    group
                        .calls
                        .iter()
                        .take(l.code_ranges)
                        .map(|c| seq.calls[*c].1.anchors.first().cloned())
                        .collect(),
                )
            } else {
                (
                    note(
                        &todo("what this call does on this path, as a plain statement"),
                        &[todo(
                            "why this call matters here, and the condition under which it runs.",
                        )],
                    ),
                    step.anchors.iter().cloned().map(Some).collect(),
                )
            };
            tour_steps.push(tour_step(
                model,
                &next(&tour_steps),
                &seq.view_id,
                &focus,
                &text,
                &code,
            ));
        }
    }

    let tour_slug = first.view_id["view:".len()..].to_string();

    // Where the path sits: when it crosses files, a small map of them comes first (the big picture before the calls).
    let mut views: Vec<Value> = sequences.iter().map(|s| s.view.clone()).collect();
    let file_ids: Vec<String> = files.iter().map(|f| format!("file:{f}")).collect();
    let mut map_id: Option<String> = None;
    if files.len() >= 2 {
        let id = ids.get("view", &format!("{tour_slug}-files"));
        let depth = files
            .iter()
            .map(|f| f.split('/').count())
            .max()
            .unwrap_or(0);
        views.push(json!({
            "id": id,
            "type": "graph",
            "title": todo("where this path runs, in plain words (for example: the files a job passes through)"),
            "scope": { "root": "repo", "depth": depth },
            "include": file_ids,
            // the path is calls: what implements or extends what is another question (and points the other way)
            "edgeKinds": ["calls"],
            "stubs": { "mode": "none" },
        }));
        // the map shows each file as a box: each needs its summary, like the participants
        for file_id in &file_ids {
            nodes.extend(overlay(
                &stored,
                file_id,
                todo("one sentence: what this file is for on this path."),
                &[],
            ));
        }
        tour_steps.insert(
            0,
            tour_step(
                model,
                "t0",
                &id,
                &file_ids,
                &note(
                    &todo("where this path runs in the project, as a plain statement"),
                    &[todo("what each part is for, one short sentence each, in path order. Name a part in plain words (the runner), not by its file.")],
                ),
                &[Some(whole(first.origin.symbol))],
            ),
        );
        map_id = Some(id);
    }
    tour_steps.push(tour_step::<&str>(
        model,
        "t-next",
        map_id.as_deref().unwrap_or(&first.view_id),
        // no focus: the step points away from the map, at what the tour skipped
        &[],
        &note(
            "Where to go next",
            &[todo("the 2-3 calls or questions this tour skipped, and what each answers, one short sentence each.")],
        ),
        &[],
    ));
    for (i, step) in tour_steps.iter_mut().enumerate() {
        if let Some(map) = step.as_object_mut() {
            map.insert("id".into(), json!(format!("t{}", i + 1)));
        }
    }

    let patch = json!({
        "nodes": nodes,
        "views": views,
        "tours": [{
            "id": ids.get("tour", &tour_slug),
            "title": todo("the question this tour answers, in about 8 plain words"),
            "summary": format!(
                "{} {}",
                todo("the answer in one sentence, in plain words."),
                todo("then up to four reasons, and what the tour leaves out.")
            ),
            "steps": tour_steps,
        }],
    });
    Ok(Draft {
        kind: DraftKind::Path,
        patch,
        notes,
        entry: None,
    })
}
