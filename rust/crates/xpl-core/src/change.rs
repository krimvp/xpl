//! Port of `packages/core/src/change.ts`.
//!
//! The change an explainer is about (`Explainer.change`, written by `xpl change <name> <base>..<head>`): lookups
//! on the record, its shape check, and the change analysis that `xpl change` prints (`analyze_change`): the changed
//! files, the index symbols the change touches, their direct callers and two-edge call paths outside tests,
//! and the tests that reference them. Pure: the CLI runs git and hands the record in.
//!
//! Two kinds of input (PORTING.md, Decisions 21). The lookups and the shape check run on the record as it is
//! stored in an explainer, which nothing has checked yet: they take the JSON (`&Value`). `analyze_change` and
//! `change_status_of_range` take the typed record: TypeScript calls them with a record `xpl change` just made
//! or that validation accepted. The three functions that print the ends of a change take either, through
//! [`ChangeEnds`], and the two that read one changed file take either through [`ChangedFileFields`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::anchors::GetText;
use crate::constants::EXCLUSION_REASONS;
use crate::ids::{element_id_for_symbol_id, symbol_id_for_element_id};
use crate::index_model::{is_test_file, IndexModel};
use crate::schema::{
    ChangeHunk, ChangeRecord, ChangeStatus, ChangedFile, ElementId, ExclusionReason, FileLanguage,
    FilePath, IndexedSymbol, Range, Reference, ReferenceKind, Resolution, SymbolId, SymbolKind,
};
use crate::string_enum;
use crate::text::split_lines;
use crate::util::{
    arr, cmp, is_record, js_integer, js_string, js_trim, js_truthy, str_field, utf16_index_of,
    utf16_slice,
};

pub const CHANGE_STATUSES: [ChangeStatus; 4] = [
    ChangeStatus::Added,
    ChangeStatus::Modified,
    ChangeStatus::Deleted,
    ChangeStatus::Renamed,
];

/// The first 7 characters of a commit SHA, as people write it.
pub fn short_sha(sha: &str) -> &str {
    utf16_slice(sha, 0, 7)
}

/// `base`, `head` and `worktree` of a change record: TypeScript's `Pick<ChangeRecord, "base" | "head" |
/// "worktree">` (Rust only).
///
/// Implemented for the typed [`ChangeRecord`] and for the stored JSON (`Value`). On JSON, a `base` or `head`
/// that is not a string reads as `""` (TypeScript throws or prints the value; a record with such a field
/// fails [`change_shape_issues`] first), and `worktree` counts when it is truthy, as in TypeScript.
pub trait ChangeEnds {
    fn base(&self) -> &str;
    fn head(&self) -> &str;
    fn worktree(&self) -> bool;
}

impl ChangeEnds for ChangeRecord {
    fn base(&self) -> &str {
        &self.base
    }
    fn head(&self) -> &str {
        &self.head
    }
    fn worktree(&self) -> bool {
        self.worktree.is_some()
    }
}

impl ChangeEnds for Value {
    fn base(&self) -> &str {
        str_field(self, "base").unwrap_or("")
    }
    fn head(&self) -> &str {
        str_field(self, "head").unwrap_or("")
    }
    fn worktree(&self) -> bool {
        js_truthy(self.get("worktree"))
    }
}

/// `85c3b74..2284ff0`; `85c3b74..working tree` for a working-tree change.
pub fn describe_change<C: ChangeEnds + ?Sized>(change: &C) -> String {
    let head = if change.worktree() {
        "working tree"
    } else {
        short_sha(change.head())
    };
    format!("{}..{head}", short_sha(change.base()))
}

static COMMIT_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-fA-F]{7,}$").expect("a valid pattern"));

/// Does the change end at the code of this index? A working-tree change: its head is the index commit id. Two
/// commits: the index commit is a short SHA of the head; an index id that is no SHA (`wt-<hash>` of a root below the
/// git top level, an explicit `--commit`) has nothing to compare with, so it matches.
///
/// As in TypeScript, the test for "is a SHA" ignores case and the comparison with the head does not: an
/// index commit `ABCDEF1` never matches a head written in lower case.
pub fn change_matches_index<C: ChangeEnds + ?Sized>(change: &C, index_commit: &str) -> bool {
    if change.worktree() {
        return change.head() == index_commit;
    }
    !COMMIT_ID_RE.is_match(index_commit) || change.head().starts_with(index_commit)
}

/// Where a change ends, for a message: `2284ff0`, or `the working tree of index wt-35af5f4417`.
pub fn change_head_text<C: ChangeEnds + ?Sized>(change: &C) -> String {
    if change.worktree() {
        format!("the working tree of index {}", change.head())
    } else {
        short_sha(change.head()).to_string()
    }
}

/// `Array.isArray(change?.files) ? change.files : []`.
fn files_of(change: Option<&Value>) -> &[Value] {
    arr(change.and_then(|change| change.get("files")))
}

/// The changed file named by `file`: its path, else the old path of a renamed file.
///
/// `change` is `explainer.get("change")`: `None` when the explainer has no change. An entry that is not an
/// object matches nothing.
pub fn changed_file<'a>(change: Option<&'a Value>, file: &str) -> Option<&'a Value> {
    let files = files_of(change);
    files
        .iter()
        .find(|f| str_field(f, "path") == Some(file))
        .or_else(|| {
            files.iter().find(|f| {
                str_field(f, "status") == Some("renamed") && str_field(f, "oldPath") == Some(file)
            })
        })
}

/// `path`, `status` and `oldPath` of a changed file, typed ([`ChangedFile`]) or as stored (`Value`): what
/// [`has_base_version`] and [`base_path_of`] read (Rust only).
///
/// On JSON, a field that is not a string reads as absent; a `path` that is not a string reads as `""`.
pub trait ChangedFileFields {
    fn path(&self) -> &str;
    fn status(&self) -> Option<&str>;
    fn old_path(&self) -> Option<&str>;
}

impl ChangedFileFields for ChangedFile {
    fn path(&self) -> &str {
        &self.path
    }
    fn status(&self) -> Option<&str> {
        Some(self.status.as_str())
    }
    fn old_path(&self) -> Option<&str> {
        self.old_path.as_deref()
    }
}

impl ChangedFileFields for Value {
    fn path(&self) -> &str {
        str_field(self, "path").unwrap_or("")
    }
    fn status(&self) -> Option<&str> {
        str_field(self, "status")
    }
    fn old_path(&self) -> Option<&str> {
        str_field(self, "oldPath")
    }
}

/// Does the file have code before the change (modified, renamed or deleted)?
pub fn has_base_version<F: ChangedFileFields + ?Sized>(file: &F) -> bool {
    file.status() != Some("added")
}

/// Where the file lies in the base commit: the old path of a renamed file, else its path.
pub fn base_path_of<F: ChangedFileFields + ?Sized>(file: &F) -> &str {
    match file.old_path() {
        Some(old_path) if file.status() == Some("renamed") => old_path,
        _ => file.path(),
    }
}

/// The changed file a base anchor may point into (`file` is its path or its old path), when it has a base version.
pub fn base_file_of<'a>(change: Option<&'a Value>, file: &str) -> Option<&'a Value> {
    changed_file(change, file).filter(|found| has_base_version(*found))
}

/// The changed files that have a base version (modified, renamed, deleted), in record order.
pub fn base_version_files(change: Option<&Value>) -> Vec<&Value> {
    files_of(change)
        .iter()
        .filter(|f| is_record(f) && has_base_version(*f))
        .collect()
}

/// The paths of the changed files that exist at head (everything but deleted files), in record order.
pub fn head_paths_of(change: Option<&Value>) -> Vec<FilePath> {
    files_of(change)
        .iter()
        .filter(|f| str_field(f, "status") != Some("deleted"))
        .filter_map(|f| str_field(f, "path"))
        .map(str::to_string)
        .collect()
}

/// Why `file` has no base version, with what does (for error messages).
pub fn describe_no_base(change: &Value, file: &str) -> String {
    let found = changed_file(Some(change), file);
    if found.and_then(|f| str_field(f, "status")) == Some("added") {
        return format!(
            "{file} was added by the change {}: it has no code before the change",
            describe_change(change)
        );
    }
    // `Array.prototype.join`: a path that is missing or null prints as nothing
    let with_base: Vec<String> = base_version_files(Some(change))
        .into_iter()
        .map(|f| match f.get("path") {
            None | Some(Value::Null) => String::new(),
            Some(path) => js_string(Some(path)),
        })
        .collect();
    let hint = if with_base.is_empty() {
        " (the change has no file with code before it)".to_string()
    } else {
        format!(
            " (changed files with code before the change: {}{})",
            with_base[..with_base.len().min(8)].join(", "),
            if with_base.len() > 8 { ", ..." } else { "" }
        )
    };
    format!(
        "{file} is not changed by {}, so its code before the change is its current code: anchor it without \"at\"{hint}",
        describe_change(change)
    )
}

static SHA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}(?:[0-9a-f]{24})?$").expect("a valid pattern"));
static WORKTREE_HEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$").expect("a valid pattern"));

/// One problem with the shape of a stored record, with the path of the field (`change.files[2].status`,
/// `review.scope.files`). TypeScript's `{ path: string; message: string }`, which `change_shape_issues` and
/// `review_shape_issues` both return.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ShapeIssue {
    pub path: String,
    pub message: String,
}

fn join_names<T: ToString>(names: &[T]) -> String {
    names
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Problems with the shape of a change record (`Explainer.change`), each with a path below `change`. Empty when it
/// is well formed. The record is written by `xpl change`, so a problem here means the file was edited by hand.
pub fn change_shape_issues(value: &Value) -> Vec<ShapeIssue> {
    let mut out: Vec<ShapeIssue> = Vec::new();
    let mut add = |path: String, message: String| out.push(ShapeIssue { path, message });
    let rerun = "; write it again with `xpl change <name> <base>..<head>`";
    let Some(record) = value.as_object() else {
        add(
            "change".to_string(),
            format!("change must be {{base, head, files}}{rerun}"),
        );
        return out;
    };
    let worktree = record.get("worktree");
    if worktree.is_some_and(|flag| flag != &Value::Bool(true)) {
        add(
            "change.worktree".to_string(),
            format!("change.worktree must be true or absent{rerun}"),
        );
    }
    for key in ["base", "head"] {
        let sha = record.get(key).and_then(Value::as_str);
        if key == "head" && worktree == Some(&Value::Bool(true)) {
            // the index commit id of the working tree (`wt-35af5f4417`), as `xpl index` names it
            if !sha.is_some_and(|sha| WORKTREE_HEAD.is_match(sha)) {
                add(
                    "change.head".to_string(),
                    format!(
                        "change.head of a working-tree change must be an index commit id{rerun}"
                    ),
                );
            }
        } else if !sha.is_some_and(|sha| SHA.is_match(sha)) {
            add(
                format!("change.{key}"),
                format!("change.{key} must be a full commit SHA (40 hex characters){rerun}"),
            );
        }
    }
    let Some(files) = record.get("files").and_then(Value::as_array) else {
        add(
            "change.files".to_string(),
            format!("change.files must be an array{rerun}"),
        );
        return out;
    };
    let mut seen: HashSet<&str> = HashSet::new();
    for (i, file) in files.iter().enumerate() {
        let at = format!("change.files[{i}]");
        let Some(file) = file.as_object() else {
            add(
                at,
                "a changed file must be {path, status, oldPath?, hunks}".to_string(),
            );
            continue;
        };
        match file.get("path").and_then(Value::as_str) {
            None | Some("") => add(
                format!("{at}.path"),
                "path must be a repo-relative path".to_string(),
            ),
            Some(path) => {
                if !seen.insert(path) {
                    add(format!("{at}.path"), format!("{path} is listed twice"));
                }
            }
        }
        let status = file.get("status").and_then(Value::as_str);
        if status.and_then(ChangeStatus::parse).is_none() {
            add(
                format!("{at}.status"),
                format!("status must be one of {}", join_names(&CHANGE_STATUSES)),
            );
        }
        let old_path = file.get("oldPath");
        if status == Some("renamed") {
            if matches!(old_path.and_then(Value::as_str), None | Some("")) {
                add(
                    format!("{at}.oldPath"),
                    "a renamed file needs oldPath, its path at base".to_string(),
                );
            }
        } else if old_path.is_some() {
            add(
                format!("{at}.oldPath"),
                "only a renamed file has oldPath".to_string(),
            );
        }
        if let Some(excluded) = file.get("excluded") {
            if excluded.as_str().and_then(ExclusionReason::parse).is_none() {
                add(
                    format!("{at}.excluded"),
                    format!("excluded must be one of {}", join_names(&EXCLUSION_REASONS)),
                );
            }
        }
        let Some(hunks) = file.get("hunks").and_then(Value::as_array) else {
            add(
                format!("{at}.hunks"),
                "hunks must be an array of {oldStart, oldLines, newStart, newLines}".to_string(),
            );
            continue;
        };
        for (j, hunk) in hunks.iter().enumerate() {
            let ok = is_record(hunk)
                && ["oldStart", "oldLines", "newStart", "newLines"]
                    .iter()
                    .all(|key| hunk.get(key).and_then(js_integer).is_some_and(|n| n >= 0));
            if !ok {
                add(
                    format!("{at}.hunks[{j}]"),
                    "a hunk must be {oldStart, oldLines, newStart, newLines}: whole numbers, 0 or more"
                        .to_string(),
                );
            }
        }
    }
    out
}

// ─── Analysis ───────────────────────────────────────────────────────────────────────────────────

string_enum! {
    /// `"new" | "changed"`: how a symbol is part of a change (`ChangedSymbol.status`, `CallerEntry.changed`).
    pub enum SymbolChange {
        New = "new",
        Changed = "changed",
    }
}

string_enum! {
    /// `CallerEntry.via`.
    pub enum CallerVia {
        Class = "class",
        Instance = "instance",
    }
}

string_enum! {
    /// `TestEntry.via`.
    pub enum TestVia {
        Class = "class",
        Instance = "instance",
        Call = "call",
    }
}

/// One changed file, with its line counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFileSummary {
    pub path: FilePath,
    pub status: ChangeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<FilePath>,
    /// Lines added and removed (from the hunks; 0 and 0 for a binary file or a pure rename).
    pub added: i64,
    pub removed: i64,
    pub hunks: usize,
    /// A test file (`is_test_file`).
    pub test: bool,
    /// In the index (only indexed files have symbols).
    pub indexed: bool,
    /// Changed lines (not blank, not comments) at head that lie in no symbol: imports, module-level code.
    pub outside: Vec<i64>,
}

/// Code that calls (or uses) a changed symbol, one entry per calling symbol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallerEntry {
    /// The calling symbol (`sym:`), or the file (`file:`) for module-level code.
    pub id: ElementId,
    pub file: FilePath,
    /// Lines of the call sites, in order.
    pub lines: Vec<i64>,
    /// Reference kinds of the sites.
    pub kinds: Vec<ReferenceKind>,
    pub resolution: Resolution,
    /// The caller is itself part of the change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<SymbolChange>,
    /// How it reaches the symbol when not by name: `class` = it calls the class, which runs this constructor;
    /// `instance` = it builds an instance of the class, which may call this method later (a heuristic).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<CallerVia>,
}

/// A test that references a changed symbol: a test function (or method), or a test file for module-level code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestEntry {
    pub id: ElementId,
    pub file: FilePath,
    /// References from it to the symbol (or, `via`, to its class).
    pub refs: i64,
    pub kinds: Vec<ReferenceKind>,
    /// The test is itself part of the change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<SymbolChange>,
    /// How it reaches the symbol when not by name: `class` = it calls the class of a constructor; `instance` = it
    /// builds the class of a method (a guess: it may never call the method); `call` = it calls `through`, a
    /// function or method outside tests that calls the symbol (one call between them, as for callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<TestVia>,
    /// With `via: "call"`: the function or method between the test and the symbol.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<ElementId>,
}

/// `ChangedSymbol.indirectCalls`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IndirectCalls {
    pub paths: Vec<(Reference, Reference)>,
    pub truncated: bool,
}

/// A symbol of the index that the change touches.
///
/// Field order: as `analyzeChange` builds it (`tests` before `indirectCalls`; the interface lists them the
/// other way round).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedSymbol {
    pub id: ElementId,
    pub symbol_id: SymbolId,
    pub file: FilePath,
    pub kind: SymbolKind,
    pub range: Range,
    /// `new`: every line of it was added; `changed`: some lines were.
    pub status: SymbolChange,
    /// Lines of it that the change added or edited (at head); a pure deletion inside it counts its line.
    pub lines: Vec<i64>,
    /// Direct callers outside test files (depth 1); for a variable or key, the code that reads or writes it.
    pub callers: Vec<CallerEntry>,
    /// Methods reached through an instance (`__call__`, `handle`): the code that builds one. A heuristic.
    pub via_instance: Vec<CallerEntry>,
    /// Test functions and test files that reference it (directly, through its class, or through an instance).
    pub tests: Vec<TestEntry>,
    /// Two indexed call sites, upstream caller first. No instance guesses or dynamic dispatch expansion.
    pub indirect_calls: IndirectCalls,
}

/// A changed symbol in a test file: a [`ChangedSymbol`] without callers and tests (TypeScript's
/// `Omit<ChangedSymbol, "callers" | "viaInstance" | "indirectCalls" | "tests">`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedTestSymbol {
    pub id: ElementId,
    pub symbol_id: SymbolId,
    pub file: FilePath,
    pub kind: SymbolKind,
    pub range: Range,
    pub status: SymbolChange,
    pub lines: Vec<i64>,
}

/// `ChangeAnalysis.totals`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ChangeTotals {
    pub files: usize,
    pub added: i64,
    pub removed: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeAnalysis {
    pub base: String,
    pub head: String,
    pub files: Vec<ChangedFileSummary>,
    pub totals: ChangeTotals,
    /// Changed symbols outside test files, in file and line order.
    pub symbols: Vec<ChangedSymbol>,
    /// Changed symbols in test files (tests the change adds or edits: top-level functions and methods of classes, not
    /// the helpers nested in them), in file and line order, without callers.
    pub test_symbols: Vec<ChangedTestSymbol>,
    /// Ids of the changed symbols (outside tests) that no test references.
    pub untested: Vec<ElementId>,
}

/// Methods that code reaches through an instance, not by name: what builds the instance may call them later.
pub const INSTANCE_ENTRY_METHODS: [&str; 2] = ["__call__", "handle"];
/// Constructors: calling the class runs them.
pub const CONSTRUCTOR_METHODS: [&str; 3] = ["__init__", "__new__", "constructor"];

/// Which reference kinds count as "using" a symbol of this kind.
fn use_kinds(kind: SymbolKind) -> &'static [ReferenceKind] {
    use ReferenceKind::{Call, Extends, Implements, Read, TypeRef, Write};
    match kind {
        SymbolKind::Variable | SymbolKind::Key => &[Read, Write],
        SymbolKind::Type | SymbolKind::Interface | SymbolKind::Enum => {
            &[TypeRef, Extends, Implements, Read]
        }
        SymbolKind::Other => &[Call, Read, Write, TypeRef, Extends, Implements],
        _ => &[Call],
    }
}

/// Is a line nothing but a comment or blank (by the file's language)?
fn blank_or_comment(text: &str, language: Option<FileLanguage>) -> bool {
    use FileLanguage::{Go, Javascript, Php, Python, Ruby, Text, Toml, Tsx, Typescript, Yaml};
    let line = js_trim(text);
    if line.is_empty() {
        return true;
    }
    match language {
        Some(Python | Ruby | Yaml | Toml | Text) => line.starts_with('#'),
        Some(Typescript | Tsx | Javascript | Go | Php) => {
            line.starts_with("//")
                || line.starts_with("/*")
                || line.starts_with('*')
                || line == "*/"
                || (language == Some(Php) && line.starts_with('#'))
        }
        _ => false,
    }
}

/// The new-side lines the hunks added or edited, and the lines after which a pure deletion happened.
fn hunk_lines(hunks: &[ChangeHunk]) -> (BTreeSet<i64>, Vec<i64>) {
    let mut lines = BTreeSet::new();
    let mut deletions = Vec::new();
    for hunk in hunks {
        if hunk.new_lines > 0 {
            lines.extend(hunk.new_start..hunk.new_start.saturating_add(hunk.new_lines));
        } else {
            deletions.push(hunk.new_start);
        }
    }
    (lines, deletions)
}

/// Classify a head range conservatively from the diff. Only pure insertions prove that a declaration
/// is new. A replacement may rewrite an existing one-line field/function, even when every head line
/// is added; without a base symbol index it must remain changed.
pub fn change_status_of_range(file: &ChangedFile, range: &Range) -> Option<SymbolChange> {
    match file.status {
        ChangeStatus::Deleted => return None,
        ChangeStatus::Added => return Some(SymbolChange::New),
        _ => {}
    }
    let mut added: BTreeSet<i64> = BTreeSet::new();
    let mut touched = false;
    for hunk in &file.hunks {
        if hunk.new_lines == 0 {
            if hunk.new_start >= range.start_line && hunk.new_start < range.end_line {
                touched = true;
            }
            continue;
        }
        let from = range.start_line.max(hunk.new_start);
        let to = range
            .end_line
            .min(hunk.new_start.saturating_add(hunk.new_lines) - 1);
        if from > to {
            continue;
        }
        touched = true;
        if hunk.old_lines > 0 {
            return Some(SymbolChange::Changed);
        }
        added.extend(from..=to);
    }
    if added.len() as i64 == range.end_line - range.start_line + 1 {
        return Some(SymbolChange::New);
    }
    touched.then_some(SymbolChange::Changed)
}

fn is_callable(kind: SymbolKind) -> bool {
    matches!(kind, SymbolKind::Function | SymbolKind::Method)
}

/// The analysis of a change against the index of its head (ARCHITECTURE.md, `xpl change`):
///
/// - files with their +/- line counts;
/// - changed symbols: for each line the change added or edited (and each place where it only removed lines), the
///   innermost index symbol around it; a function nested in a function counts as part of the outer one. A class
///   counts only for lines of its own (not for blank lines or comments between its methods). A symbol all of whose
///   lines were purely inserted is `new`; replacement hunks are conservatively `changed`;
/// - for each changed symbol outside tests: its direct callers outside test files (references of kind `call`; for a
///   variable or key the reads and writes; for a type its uses), the code inside it excluded; for a constructor
///   (`__init__`, `constructor`) the calls of its class too (`via: "class"`); for a method reached through an
///   instance (`__call__`, `handle`) the code that builds the class, as a heuristic (`viaInstance`);
/// - one extra indexed call hop through a function or method, preserving both reference sites and labels,
///   capped at 100 paths and 1000 inspected references per changed symbol; no dynamic wiring is inferred;
/// - the tests that reference it: test functions (or test files, for an import) with a reference of any kind to it,
///   or to its class for a constructor or an instance method; for any other method, a test that calls its class
///   (builds one: a guess, `via: "instance"`); for a function or method, a test that calls one of its direct
///   callers outside tests (`via: "call"`, the same one extra hop as the call paths);
/// - `untested`: the changed symbols that none of these tests reach.
///
/// `get_text` (the head text) is used to skip blank and comment lines; without it every changed line counts.
/// A file it cannot read (`None`) counts every changed line too.
pub fn analyze_change(
    change: &ChangeRecord,
    index: &IndexModel,
    get_text: Option<&GetText<'_>>,
) -> ChangeAnalysis {
    let mut files: Vec<ChangedFileSummary> = Vec::new();
    // Changed symbols of every file, with the lines that touch them.
    let mut touched: Touched<'_> = IndexMap::new();
    let changed_files: HashMap<&str, &ChangedFile> = change
        .files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();

    for file in &change.files {
        let indexed = file.status != ChangeStatus::Deleted && index.has_file(&file.path);
        let mut summary = ChangedFileSummary {
            path: file.path.clone(),
            status: file.status,
            old_path: file.old_path.clone(),
            added: file.hunks.iter().map(|h| h.new_lines).sum(),
            removed: file.hunks.iter().map(|h| h.old_lines).sum(),
            hunks: file.hunks.len(),
            test: is_test_file(&file.path),
            indexed,
            outside: Vec::new(),
        };
        if !indexed {
            files.push(summary);
            continue;
        }
        let language = index.file(&file.path).map(|f| f.language);
        let raw = get_text.and_then(|get_text| get_text(&file.path));
        let text: Option<Vec<&str>> = raw.as_deref().map(split_lines);
        let quiet = |line: i64| -> bool {
            text.as_ref().is_some_and(|text| {
                let at = usize::try_from(line - 1).ok();
                blank_or_comment(at.and_then(|at| text.get(at)).unwrap_or(&""), language)
            })
        };
        let (lines, deletions) = hunk_lines(&file.hunks);
        let mut outside: BTreeSet<i64> = BTreeSet::new();
        for line in lines {
            let sym = index.innermost_symbol_at(&file.path, line);
            // blank lines and comments count inside a function, not in the gaps of a class or at module level
            if quiet(line) && !sym.is_some_and(|sym| is_callable(sym.kind)) {
                continue;
            }
            match sym {
                Some(sym) => touch(index, &mut touched, sym, line),
                None => {
                    outside.insert(line);
                }
            }
        }
        for at in deletions {
            // lines were removed between `after` and `after + 1` (0: at the top): the symbol that holds both lost them
            let after = at.max(1);
            let mut sym = index.innermost_symbol_at(&file.path, after);
            while let Some(held) = sym {
                if held.range.start_line <= after && held.range.end_line > after {
                    break;
                }
                sym = index.parent_symbol(&held.id);
            }
            match sym {
                Some(sym) => touch(index, &mut touched, sym, after),
                None => {
                    outside.insert(after);
                }
            }
        }
        summary.outside = outside.into_iter().collect();
        files.push(summary);
    }

    let status_of = |sym: &IndexedSymbol| -> SymbolChange {
        changed_files
            .get(sym.file.as_str())
            .and_then(|file| change_status_of_range(file, &sym.range))
            .unwrap_or(SymbolChange::Changed)
    };
    let changed_status: IndexMap<&str, SymbolChange> = touched
        .values()
        .map(|(sym, _)| (sym.id.as_str(), status_of(sym)))
        .collect();
    // Is a symbol part of the change: changed itself, inside a new symbol (new too), or holding a changed one (a
    // function whose nested function changed)?
    let change_of = |id: &str| -> Option<SymbolChange> {
        if let Some(own) = changed_status.get(id) {
            return Some(*own);
        }
        let mut cur = index.symbol(id).and_then(|sym| sym.parent.as_deref());
        let mut hops = 0;
        while let Some(at) = cur {
            if hops >= 64 {
                break;
            }
            if changed_status.get(at) == Some(&SymbolChange::New) {
                return Some(SymbolChange::New);
            }
            cur = index.symbol(at).and_then(|sym| sym.parent.as_deref());
            hops += 1;
        }
        changed_status
            .keys()
            .any(|changed| *changed != id && index.symbol_within(changed, id))
            .then_some(SymbolChange::Changed)
    };

    let mut entries: Vec<&(&IndexedSymbol, BTreeSet<i64>)> = touched.values().collect();
    entries.sort_by(|a, b| {
        cmp(&a.0.file, &b.0.file)
            .then(a.0.range.start_line.cmp(&b.0.range.start_line))
            .then_with(|| cmp(&a.0.id, &b.0.id))
    });

    let mut symbols: Vec<ChangedSymbol> = Vec::new();
    let mut test_symbols: Vec<ChangedTestSymbol> = Vec::new();
    for (sym, lines) in entries {
        let status = changed_status
            .get(sym.id.as_str())
            .copied()
            .unwrap_or(SymbolChange::Changed);
        let range = Range::lines(sym.range.start_line, sym.range.end_line);
        let lines: Vec<i64> = lines.iter().copied().collect();
        if is_test_file(&sym.file) {
            // the tests themselves: top-level functions and methods of test classes, not the helpers nested in them
            let parent = index.parent_symbol(&sym.id);
            if parent.is_none_or(|parent| parent.kind == SymbolKind::Class) {
                test_symbols.push(ChangedTestSymbol {
                    id: element_id_for_symbol_id(&sym.id),
                    symbol_id: sym.id.clone(),
                    file: sym.file.clone(),
                    kind: sym.kind,
                    range,
                    status,
                    lines,
                });
            }
            continue;
        }
        let related = relations(sym, index, &change_of);
        symbols.push(ChangedSymbol {
            id: element_id_for_symbol_id(&sym.id),
            symbol_id: sym.id.clone(),
            file: sym.file.clone(),
            kind: sym.kind,
            range,
            status,
            lines,
            callers: related.callers,
            via_instance: related.via_instance,
            tests: related.tests,
            indirect_calls: indirect_calls(sym, index),
        });
    }

    ChangeAnalysis {
        base: change.base.clone(),
        head: change.head.clone(),
        totals: ChangeTotals {
            files: files.len(),
            added: files.iter().map(|f| f.added).sum(),
            removed: files.iter().map(|f| f.removed).sum(),
        },
        files,
        untested: symbols
            .iter()
            .filter(|s| s.tests.is_empty())
            .map(|s| s.id.clone())
            .collect(),
        symbols,
        test_symbols,
    }
}

/// The changed symbols found so far, with the lines that touch each.
type Touched<'a> = IndexMap<&'a str, (&'a IndexedSymbol, BTreeSet<i64>)>;

/// Count `line` for the symbol around it.
fn touch<'a>(
    index: &'a IndexModel,
    touched: &mut Touched<'a>,
    inner: &'a IndexedSymbol,
    line: i64,
) {
    // a function nested in a function is part of it: nothing outside can call it
    let mut sym = inner;
    let mut parent = index.parent_symbol(&sym.id);
    let mut hops = 0;
    while let Some(outer) = parent {
        if hops >= 64 || !is_callable(outer.kind) {
            break;
        }
        sym = outer;
        parent = index.parent_symbol(&sym.id);
        hops += 1;
    }
    touched
        .entry(sym.id.as_str())
        .or_insert_with(|| (sym, BTreeSet::new()))
        .1
        .insert(line);
}

/// The id of the test a reference belongs to, with the symbol it stands for, when it is one.
struct TestOwner {
    id: ElementId,
    symbol_id: Option<SymbolId>,
}

/// The test function a reference from a test file belongs to: its top-level function, or a method of a test class.
fn test_owner(index: &IndexModel, from: &str) -> TestOwner {
    // innermost first; TypeScript builds the list outermost first and stops at 64 entries
    let mut chain: Vec<&IndexedSymbol> = Vec::new();
    let mut sym = index.symbol(from);
    while let Some(at) = sym {
        if chain.len() >= 64 {
            break;
        }
        chain.push(at);
        sym = index.parent_symbol(&at.id);
    }
    let Some(top) = chain.last() else {
        let file = index
            .file_of_symbol_id(from)
            .unwrap_or_else(|| utf16_slice(from, 0, utf16_index_of(from, "#", 0).unwrap_or(0)));
        return TestOwner {
            id: format!("file:{file}"),
            symbol_id: None,
        };
    };
    let owner = match chain.len().checked_sub(2).map(|at| chain[at]) {
        Some(second) if top.kind == SymbolKind::Class => second,
        _ => top,
    };
    TestOwner {
        id: element_id_for_symbol_id(&owner.id),
        symbol_id: Some(owner.id.clone()),
    }
}

/// The last part of a symbol path without its `~2` counter: `dispatch` of `Runner.dispatch~2`.
pub(crate) fn name_of(path: &str) -> &str {
    let name = path.rsplit('.').next().unwrap_or(path);
    // `.replace(/~\d+$/, "")`
    let digits = name.trim_end_matches(|c: char| c.is_ascii_digit());
    match digits.strip_suffix('~') {
        Some(stem) if digits.len() < name.len() => stem,
        _ => name,
    }
}

struct Relations {
    callers: Vec<CallerEntry>,
    via_instance: Vec<CallerEntry>,
    tests: Vec<TestEntry>,
}

/// What `relations` collects while it scans (the closures of the TypeScript function).
struct RelationScan<'a> {
    index: &'a IndexModel,
    change_of: &'a dyn Fn(&str) -> Option<SymbolChange>,
    callers: IndexMap<ElementId, CallerEntry>,
    instance: IndexMap<ElementId, CallerEntry>,
    tests: IndexMap<ElementId, TestEntry>,
}

impl RelationScan<'_> {
    fn add_caller(&mut self, into_instance: bool, reference: &Reference, via: Option<CallerVia>) {
        let Some(file) = self.index.file_of_symbol_id(&reference.from) else {
            return;
        };
        let id = element_id_for_symbol_id(&reference.from);
        let index = self.index;
        let change_of = self.change_of;
        let into = if into_instance {
            &mut self.instance
        } else {
            &mut self.callers
        };
        let entry = into.entry(id.clone()).or_insert_with(|| CallerEntry {
            id,
            file: file.to_string(),
            lines: Vec::new(),
            kinds: Vec::new(),
            resolution: reference.resolution,
            changed: index
                .symbol(&reference.from)
                .and_then(|_| change_of(&reference.from)),
            via,
        });
        if !entry.lines.contains(&reference.site.start_line) {
            entry.lines.push(reference.site.start_line);
        }
        if !entry.kinds.contains(&reference.kind) {
            entry.kinds.push(reference.kind);
        }
        if reference.resolution == Resolution::Precise {
            entry.resolution = Resolution::Precise;
        }
    }

    fn add_test(&mut self, reference: &Reference, via: Option<TestVia>, through: Option<&str>) {
        let Some(file) = self.index.file_of_symbol_id(&reference.from) else {
            return;
        };
        let owner = test_owner(self.index, &reference.from);
        let change_of = self.change_of;
        let entry = self
            .tests
            .entry(owner.id.clone())
            .or_insert_with(|| TestEntry {
                id: owner.id,
                file: file.to_string(),
                refs: 0,
                kinds: Vec::new(),
                changed: owner.symbol_id.as_deref().and_then(change_of),
                via,
                // `...(through ? { through } : {})`
                through: through.filter(|id| !id.is_empty()).map(str::to_string),
            });
        entry.refs += 1;
        if !entry.kinds.contains(&reference.kind) {
            entry.kinds.push(reference.kind);
        }
    }

    /// A guess adds a test that no closer reference found, and never adds to the count of one that it did.
    fn guess_test(&mut self, reference: &Reference, via: TestVia, through: Option<&str>) {
        let file = self.index.file_of_symbol_id(&reference.from);
        if reference.kind != ReferenceKind::Call || !file.is_some_and(is_test_file) {
            return;
        }
        let held = self.tests.get(&test_owner(self.index, &reference.from).id);
        if held.is_none_or(|held| held.via == Some(via)) {
            self.add_test(reference, Some(via), through);
        }
    }
}

fn relations(
    sym: &IndexedSymbol,
    index: &IndexModel,
    change_of: &dyn Fn(&str) -> Option<SymbolChange>,
) -> Relations {
    let kinds = use_kinds(sym.kind);
    let name = name_of(&sym.path);
    let parent = index.parent_symbol(&sym.id);
    let class = parent.filter(|parent| parent.kind == SymbolKind::Class);
    let via_class = class.filter(|_| CONSTRUCTOR_METHODS.contains(&name));
    let via_instance = class.filter(|_| INSTANCE_ENTRY_METHODS.contains(&name));

    let mut scan = RelationScan {
        index,
        change_of,
        callers: IndexMap::new(),
        instance: IndexMap::new(),
        tests: IndexMap::new(),
    };
    let scan_target = |scan: &mut RelationScan, target: &IndexedSymbol, via: Option<CallerVia>| {
        for reference in index.refs_to(&target.id) {
            if index.symbol_within(&reference.from, &target.id)
                || index.symbol_within(&reference.from, &sym.id)
            {
                continue;
            }
            let Some(file) = index.file_of_symbol_id(&reference.from) else {
                continue;
            };
            let call = reference.kind == ReferenceKind::Call;
            if is_test_file(file) {
                let via = via.map(|via| match via {
                    CallerVia::Class => TestVia::Class,
                    CallerVia::Instance => TestVia::Instance,
                });
                scan.add_test(reference, via, None);
            } else if via == Some(CallerVia::Instance) {
                if call {
                    scan.add_caller(true, reference, via);
                }
            } else if via == Some(CallerVia::Class) {
                if call {
                    scan.add_caller(false, reference, via);
                }
            } else if kinds.contains(&reference.kind) {
                scan.add_caller(false, reference, None);
            }
        }
    };
    scan_target(&mut scan, sym, None);
    if let Some(class) = via_class {
        scan_target(&mut scan, class, Some(CallerVia::Class));
    }
    if let Some(class) = via_instance {
        scan_target(&mut scan, class, Some(CallerVia::Instance));
    }
    if is_callable(sym.kind) {
        // one call between a test and the symbol, as for the call paths of callers
        let caller_ids: Vec<ElementId> = scan.callers.keys().cloned().collect();
        for caller_id in caller_ids {
            let wrapper = symbol_id_for_element_id(&caller_id).and_then(|id| index.symbol(&id));
            let Some(wrapper) = wrapper.filter(|wrapper| is_callable(wrapper.kind)) else {
                continue;
            };
            for reference in index.refs_to(&wrapper.id) {
                scan.guess_test(reference, TestVia::Call, Some(&caller_id));
            }
        }
    }
    if via_class.is_none() && via_instance.is_none() && sym.kind == SymbolKind::Method {
        if let Some(class) = class {
            // a test that builds the class of a changed method may run it: a guess, as for an instance method
            for reference in index.refs_to(&class.id) {
                scan.guess_test(reference, TestVia::Instance, None);
            }
        }
    }
    // a test file that imports the symbol and also uses it in its tests: the tests say more than the import
    let with_symbols: HashSet<FilePath> = scan
        .tests
        .values()
        .filter(|t| t.id.starts_with("sym:"))
        .map(|t| t.file.clone())
        .collect();
    let mut via_instance: Vec<CallerEntry> = scan
        .instance
        .into_values()
        .filter(|entry| !scan.callers.contains_key(&entry.id))
        .collect();
    let mut callers: Vec<CallerEntry> = scan.callers.into_values().collect();
    let mut tests: Vec<TestEntry> = scan
        .tests
        .into_values()
        .filter(|t| t.id.starts_with("sym:") || !with_symbols.contains(&t.file))
        .collect();
    callers.sort_by(|a, b| cmp(&a.file, &b.file).then_with(|| cmp(&a.id, &b.id)));
    via_instance.sort_by(|a, b| cmp(&a.file, &b.file).then_with(|| cmp(&a.id, &b.id)));
    tests.sort_by(|a, b| cmp(&a.file, &b.file).then_with(|| cmp(&a.id, &b.id)));
    Relations {
        callers,
        via_instance,
        tests,
    }
}

/// Follow one extra call edge, with bounded work and the original evidence for each hop.
fn indirect_calls(sym: &IndexedSymbol, index: &IndexModel) -> IndirectCalls {
    let mut paths: Vec<(Reference, Reference)> = Vec::new();
    if !is_callable(sym.kind) {
        return IndirectCalls {
            paths,
            truncated: false,
        };
    }
    let mut inspected = 0;
    for downstream in index.refs_to(&sym.id) {
        inspected += 1;
        if inspected > 1000 {
            return IndirectCalls {
                paths,
                truncated: true,
            };
        }
        if downstream.kind != ReferenceKind::Call || index.symbol_within(&downstream.from, &sym.id)
        {
            continue;
        }
        let Some(wrapper) = index
            .symbol(&downstream.from)
            .filter(|wrapper| !is_test_file(&wrapper.file) && is_callable(wrapper.kind))
        else {
            continue;
        };
        for upstream in index.refs_to(&wrapper.id) {
            inspected += 1;
            if inspected > 1000 {
                return IndirectCalls {
                    paths,
                    truncated: true,
                };
            }
            let file = index.file_of_symbol_id(&upstream.from);
            if upstream.kind != ReferenceKind::Call
                || !file.is_some_and(|file| !is_test_file(file))
                || index.symbol_within(&upstream.from, &sym.id)
                || index.symbol_within(&upstream.from, &wrapper.id)
            {
                continue;
            }
            if paths.len() == 100 {
                return IndirectCalls {
                    paths,
                    truncated: true,
                };
            }
            paths.push((upstream.clone(), downstream.clone()));
        }
    }
    IndirectCalls {
        paths,
        truncated: false,
    }
}
