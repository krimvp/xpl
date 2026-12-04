//! Port of `packages/core/src/validate.ts`.
//!
//! Validation (ARCHITECTURE.md section 4.6). `validate_explainer` returns every problem it finds, with a
//! JSON-pointer-ish `path` (`views[1].steps[2].anchors[0]`) and, where there is one, the id of the
//! element it belongs to. Messages are written for Claude to read and fix its patch from.
//!
//! # How the port differs in shape
//!
//! - **The explainer is JSON** (PORTING.md, Decisions 1): every field is read from the stored `Value` with
//!   JavaScript's rules, so a file with any shape reaches every check and gets the issues TypeScript gives.
//! - **What TypeScript throws is an `Err`** (Decisions 7 and 9). `validateExplainer` does not catch, and
//!   these inputs make it throw instead of returning issues; the port returns the same message:
//!   - a stored group whose `parent` chain loops, as soon as a check looks it up
//!     (`Maximum call stack size exceeded`, [`ExplainerModel::stack_overflow`]);
//!   - an edge with a `via` list and an `id` that is no text (`parseId` calls `id.indexOf`);
//!   - a sequence or flow view with a `steps` list and an `id` that is no text (`viewSlug` calls
//!     `id.startsWith`);
//!   - a flow step whose code is not in its `from`, in a view whose `participants` list a value that is no
//!     text before the one that holds the code (`hasNode` parses it);
//!   - a sequence view with a frame that is `null` (`resolveFrames` reads `frame.fromStep`).
//! - **Recursion.** `checkGroupCycles` walks the members of nested groups with a loop, so a chain of groups
//!   thousands deep is checked where TypeScript overflows its stack.
//! - **A cached range of a missing anchor** that is not two whole line numbers (a hand edit) is read as the
//!   comparisons of the evidence rule read it: a fraction counts as the whole lines it covers, and a value
//!   that is no number fails every comparison.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::anchors::{
    describe_anchor, is_base_anchor, resolve_with, stored_symbol_hints, TextCache, ANCHOR_ROLES,
    NO_CHANGE_RECORD,
};
use crate::change::{change_head_text, change_matches_index, change_shape_issues, short_sha};
use crate::constants::{EXPLAINER_SCHEMA, NODE_ROLES};
use crate::graph::{hop_refs, via_hops};
use crate::ids::{
    is_slug, list_ids, normalize_element_id, parse_id, split_symbol_id, suggest_ids, view_slug,
    NormalizeIdOptions, ParsedId, EDGE_KINDS, RESERVED_PREFIXES,
};
use crate::index_model::{IndexModel, SymbolHint};
use crate::model::{CodeLocation, ElementType, ExplainerModel, STACK_OVERFLOW_MESSAGE};
use crate::review::review_shape_issues;
use crate::schema::{AnchorStatus, Explainer, NodeKind, Range, True};
use crate::sequence::{frame_arms, resolve_frames};
use crate::string_enum;
use crate::stubs::{parse_ghost_key, GhostKeyInfo, STUB_MODES};
use crate::util::{
    arr, cmp, is_record, js_entries, js_string, js_trim, js_truthy, json_stringify, str_field,
    utf16_len,
};
use crate::Error;

// ─── Types only ─────────────────────────────────────────────────────────────────────────────────
// `IssueSeverity`, `IssueCode` and `Issue`, exactly as validate.ts declares them, for the code that prints
// issues before the validator is ported (the CLI's format.rs). Whoever ports validate.ts keeps them and
// writes the rest below.

string_enum! {
    /// `IssueSeverity`.
    pub enum IssueSeverity {
        Error = "error",
        Warning = "warning",
    }
}

string_enum! {
    /// `IssueCode`.
    ///
    /// - `schema`: wrong shape or type of a field, unknown enum value.
    /// - `duplicate-id`, `bad-id`: id namespace and prefix rules.
    /// - `unknown-id`: a referenced id neither exists nor is derivable.
    /// - `anchor-drifted`, `anchor-missing`, `anchor-invalid`: anchor problems.
    /// - `evidence`: an llm edge lacks an anchor inside `from` or `to`.
    /// - `frame`, `cycle`, `step`, `commit`: the remaining structural rules.
    /// - `change`: the change record (`Explainer.change`) is malformed, or its head is not the commit of the index.
    /// - `review`: a stored author-review record has a malformed shape (outdated scopes are retained).
    /// - `protected`: (patches only) a change was skipped because the element or field belongs to the user.
    pub enum IssueCode {
        Schema = "schema",
        DuplicateId = "duplicate-id",
        BadId = "bad-id",
        UnknownId = "unknown-id",
        AnchorInvalid = "anchor-invalid",
        AnchorDrifted = "anchor-drifted",
        AnchorMissing = "anchor-missing",
        Evidence = "evidence",
        Frame = "frame",
        Cycle = "cycle",
        Step = "step",
        Commit = "commit",
        Change = "change",
        Review = "review",
        Protected = "protected",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub severity: IssueSeverity,
    /// JSON-pointer-ish location, e.g. `views[1].steps[2].anchors[0]`. Empty for the whole explainer.
    pub path: String,
    /// The element / view / tour / step the issue belongs to, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<IssueCode>,
    /// Anchor problems (drifted, missing) of an element whose anchors the user owns (origin `user`, or `anchors`
    /// / `steps` in `userFields`). An llm patch cannot repair them, so `applyPatch` never lets them reject one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_locked: Option<True>,
}

// ─── End of the types ───────────────────────────────────────────────────────────────────────────

string_enum! {
    /// `ValidateOptions.mode`.
    ///
    /// `strict` (default): every anchor must resolve `ok` or `moved`, every id must exist. `lenient` (after
    /// regeneration): drifted and missing anchors, and ids of files/directories/symbols that vanished from
    /// the index, are warnings.
    pub enum ValidateMode {
        Strict = "strict",
        Lenient = "lenient",
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ValidateOptions {
    /// `None` is strict, as TypeScript's default.
    pub mode: Option<ValidateMode>,
    /// Ids to treat as existing wherever they are referenced. `applyPatch` passes the elements, views and steps
    /// that the patch tried to create and failed to, so that one error does not become one more error for
    /// every reference to them.
    pub assume_ids: Vec<String>,
}

const ORIGINS: [&str; 3] = ["static", "llm", "user"];
const STEP_KINDS: [&str; 3] = ["call", "return", "async"];
const FRAME_KINDS: [&str; 4] = ["loop", "alt", "opt", "par"];

fn node_kind_of(parsed: &ParsedId<'_>) -> Option<NodeKind> {
    match parsed {
        ParsedId::Repo => Some(NodeKind::Repo),
        ParsedId::Dir { .. } => Some(NodeKind::Dir),
        ParsedId::File { .. } => Some(NodeKind::File),
        ParsedId::Symbol { .. } => Some(NodeKind::Symbol),
        ParsedId::Group { .. } => Some(NodeKind::Group),
        _ => None,
    }
}

/// The longest `scope.audience` that still reads as one line under the title.
pub const AUDIENCE_MAX: usize = 120;

/// Validates an explainer against the index and the current file text. See the file header.
///
/// `Err` is what TypeScript throws instead of returning issues (the file header lists the cases); the CLI
/// prints its message as it prints any error.
pub fn validate_explainer(
    explainer: &Explainer,
    index: &IndexModel,
    texts: &TextCache<'_>,
    opts: &ValidateOptions,
) -> Result<Vec<Issue>, Error> {
    let mut validator = Validator::new(explainer, index, texts, opts);
    validator.run();
    match validator.thrown {
        Some(error) => Err(error),
        None => Ok(validator.issues),
    }
}

/// [`validate_explainer`] for a value that may not be an object at all: TypeScript's
/// `validateExplainer(null, ...)` answers with one issue. Copies the object; a caller that has an
/// [`Explainer`] calls `validate_explainer`.
pub fn validate_json(
    value: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    opts: &ValidateOptions,
) -> Result<Vec<Issue>, Error> {
    match value {
        Value::Object(map) => validate_explainer(&Explainer(map.clone()), index, texts, opts),
        _ => Ok(vec![Issue {
            severity: IssueSeverity::Error,
            path: String::new(),
            element_id: None,
            message: "explainer must be an object".to_string(),
            code: Some(IssueCode::Schema),
            user_locked: None,
        }]),
    }
}

struct CheckedAnchor<'a> {
    anchor: &'a Value,
    range: Option<Range>,
}

/// Ids of the explainer that a mistyped id may have meant (see `Validator::known`).
struct IdPools {
    /// Groups, concepts, stored edges, views, tours and steps.
    all: Vec<String>,
    views: Vec<String>,
    /// Step ids by sequence view id.
    steps: IndexMap<String, Vec<String>>,
}

type HintFn<'a> = Box<dyn Fn(&str, &str) -> Option<SymbolHint> + 'a>;

/// An empty list, for `field ?? []`.
static EMPTY_LIST: Value = Value::Array(Vec::new());

struct Validator<'a, 't> {
    issues: Vec<Issue>,
    /// The first error TypeScript would have thrown; the issues are dropped when there is one.
    thrown: Option<Error>,
    ex: &'a Explainer,
    index: &'a IndexModel,
    texts: &'a TextCache<'t>,
    model: ExplainerModel<'a>,
    strict: bool,
    assumed: IndexSet<&'a str>,
    /// `model.looping_groups()`: looking one of them up throws in TypeScript.
    looping: HashSet<&'a str>,
    hints: OnceCell<HintFn<'a>>,
    pools: Option<IdPools>,
    /// The change record, when it is well formed (base anchors resolve against it).
    change: Option<&'a Value>,
}

impl<'a, 't> Validator<'a, 't> {
    fn new(
        explainer: &'a Explainer,
        index: &'a IndexModel,
        texts: &'a TextCache<'t>,
        opts: &'a ValidateOptions,
    ) -> Validator<'a, 't> {
        let model = ExplainerModel::new(explainer, index);
        let looping = model.looping_groups().iter().copied().collect();
        Validator {
            issues: Vec::new(),
            thrown: None,
            ex: explainer,
            index,
            texts,
            model,
            strict: opts.mode != Some(ValidateMode::Lenient),
            assumed: opts.assume_ids.iter().map(String::as_str).collect(),
            looping,
            hints: OnceCell::new(),
            pools: None,
            change: None,
        }
    }

    // ─── Reporting ──────────────────────────────────────────────────────────────────────────────

    fn push(
        &mut self,
        severity: IssueSeverity,
        path: String,
        message: String,
        element_id: Option<&str>,
        code: IssueCode,
        user_locked: bool,
    ) {
        self.issues.push(Issue {
            severity,
            path,
            // `...(elementId ? { elementId } : {})`
            element_id: element_id.filter(|id| !id.is_empty()).map(str::to_string),
            message,
            code: Some(code),
            user_locked: user_locked.then_some(True),
        });
    }

    fn error(&mut self, path: String, message: String, element_id: Option<&str>, code: IssueCode) {
        self.push(IssueSeverity::Error, path, message, element_id, code, false);
    }

    fn warn(&mut self, path: String, message: String, element_id: Option<&str>, code: IssueCode) {
        self.push(
            IssueSeverity::Warning,
            path,
            message,
            element_id,
            code,
            false,
        );
    }

    /// Something that stopped being true because the code changed: an error, or a warning when lenient.
    fn stale(
        &mut self,
        path: String,
        message: String,
        element_id: Option<&str>,
        code: IssueCode,
        user_locked: bool,
    ) {
        let severity = if self.strict {
            IssueSeverity::Error
        } else {
            IssueSeverity::Warning
        };
        self.push(severity, path, message, element_id, code, user_locked);
    }

    /// TypeScript throws here: remember the first such error (Rust only).
    fn throw(&mut self, message: impl Into<String>) {
        if self.thrown.is_none() {
            self.thrown = Some(Error::new(message));
        }
    }

    // ─── Model lookups as TypeScript makes them (Rust only) ─────────────────────────────────────
    //
    // TypeScript's model throws `RangeError` for a group whose `parent` chain loops (PORTING.md, Decisions 9);
    // these wrappers note the throw at the same lookups.

    fn touch(&mut self, id: &str) {
        if self.looping.contains(id) {
            self.throw(STACK_OVERFLOW_MESSAGE);
        }
    }

    fn has_node(&mut self, id: &str) -> bool {
        self.touch(id);
        self.model.has_node(id)
    }

    /// `model.hasNode(value)` for a value that may be no text: `parseId` throws on it, except on a list.
    fn has_node_value(&mut self, value: &Value) -> bool {
        match value {
            Value::String(id) => self.has_node(id),
            Value::Array(_) => false,
            other => {
                self.throw(method_error(Some(other), "indexOf"));
                false
            }
        }
    }

    /// `model.element(id)?.type`.
    fn element_type(&mut self, id: &str) -> Option<ElementType> {
        if self.model.step(id).is_some()
            || self.model.concept(id).is_some()
            || self.model.edge(id).is_some()
        {
            return self.model.element_type(id);
        }
        match parse_id(id) {
            ParsedId::DerivedEdge { from, to, .. } => {
                if self.has_node(from) {
                    self.touch(to);
                }
            }
            ParsedId::Repo
            | ParsedId::Dir { .. }
            | ParsedId::File { .. }
            | ParsedId::Symbol { .. }
            | ParsedId::Group { .. } => self.touch(id),
            _ => {}
        }
        self.model.element_type(id)
    }

    /// `model.node(id)?.sketch === true`.
    fn is_sketch(&mut self, id: &str) -> bool {
        self.touch(id);
        self.model.node(id).is_some_and(|node| node.sketch())
    }

    // ─── Driver ─────────────────────────────────────────────────────────────────────────────────

    /// The explainer's `scope`: an optional one-line `audience`.
    fn check_explainer_scope(&mut self, scope: &Value) {
        let Some(record) = scope.as_object() else {
            return self.error(
                "scope".into(),
                "scope must be {audience?: string}".into(),
                None,
                IssueCode::Schema,
            );
        };
        if record.keys().any(|key| key != "audience") {
            return self.error(
                "scope".into(),
                "scope must be {audience?: string}".into(),
                None,
                IssueCode::Schema,
            );
        }
        let Some(audience) = record.get("audience") else {
            return;
        };
        match audience.as_str() {
            Some(text) if !js_trim(text).is_empty() => {
                let length = utf16_len(text);
                if length > AUDIENCE_MAX || text.contains('\n') {
                    self.warn(
                        "scope.audience".into(),
                        format!("audience should be one short line (at most {AUDIENCE_MAX} characters, got {length})"),
                        None,
                        IssueCode::Schema,
                    );
                }
            }
            _ => self.error(
                "scope.audience".into(),
                "audience must be a non-empty string".into(),
                None,
                IssueCode::Schema,
            ),
        }
    }

    fn run(&mut self) {
        let ex = self.ex;
        if ex.get("schema").and_then(Value::as_str) != Some(EXPLAINER_SCHEMA) {
            self.error(
                "schema".into(),
                format!(
                    "schema must be \"{EXPLAINER_SCHEMA}\" (got {})",
                    stringify(ex.get("schema"))
                ),
                None,
                IssueCode::Schema,
            );
        }
        if !matches!(ex.get("title"), Some(Value::String(title)) if !title.is_empty()) {
            self.warn(
                "title".into(),
                "title should be a non-empty string".into(),
                None,
                IssueCode::Schema,
            );
        }
        if let Some(scope) = ex.get("scope") {
            self.check_explainer_scope(scope);
        }
        if let Some(review) = ex.get("review") {
            for issue in review_shape_issues(review, true) {
                self.error(issue.path, issue.message, None, IssueCode::Review);
            }
        }
        let repo = ex.get("repo");
        if !repo.is_some_and(|repo| {
            is_record(repo)
                && str_field(repo, "name").is_some()
                && str_field(repo, "commit").is_some()
        }) {
            self.error(
                "repo".into(),
                "repo must be {name: string, url?: string, commit: string}".into(),
                None,
                IssueCode::Schema,
            );
        }
        let index = ex.get("index");
        match index.filter(|index| is_record(index) && str_field(index, "path").is_some()) {
            Some(index) if str_field(index, "commit").is_some() => {
                let commit = str_field(index, "commit").unwrap_or_default();
                if commit != self.index.commit() {
                    let message = format!(
                        "the guide was last resolved against index {commit}, but the index given is {}; run `xpl resolve <explainer> --write` to check its code links again",
                        self.index.commit()
                    );
                    self.warn("index.commit".into(), message, None, IssueCode::Commit);
                }
            }
            _ => self.error(
                "index".into(),
                "index must be {path: string, commit: string}".into(),
                None,
                IssueCode::Schema,
            ),
        }
        for key in ["nodes", "edges", "concepts", "views", "tours"] {
            if !ex.get(key).is_some_and(Value::is_array) {
                self.error(
                    key.into(),
                    format!("{key} must be an array"),
                    None,
                    IssueCode::Schema,
                );
            }
        }
        self.check_change();

        let mut claimed: HashMap<&'a str, String> = HashMap::new();
        for (i, node) in ex.nodes().iter().enumerate() {
            self.check_node(node, i, &mut claimed);
        }
        for (i, edge) in ex.edges().iter().enumerate() {
            self.check_edge(edge, i, &mut claimed);
        }
        for (i, concept) in ex.concepts().iter().enumerate() {
            self.check_concept(concept, i, &mut claimed);
        }
        let mut view_ids: HashMap<&'a str, String> = HashMap::new();
        for (i, view) in ex.views().iter().enumerate() {
            self.check_view(view, i, &mut claimed, &mut view_ids);
        }
        let mut tour_ids: HashMap<&'a str, String> = HashMap::new();
        for (i, tour) in ex.tours().iter().enumerate() {
            self.check_tour(tour, i, &mut tour_ids);
        }
        self.check_group_cycles();
    }

    /// `Explainer.change`: its shape (written by `xpl change`, so a problem means a hand edit), and its head, which must
    /// be the commit of the index in use (a warning: the base anchors still work, but the current code the explainer
    /// shows is not the head of the change).
    fn check_change(&mut self) {
        let Some(change) = self.ex.get("change") else {
            return;
        };
        let problems = change_shape_issues(change);
        let malformed = !problems.is_empty();
        for problem in problems {
            self.error(problem.path, problem.message, None, IssueCode::Change);
        }
        if malformed {
            return;
        }
        self.change = Some(change);
        let commit = self.index.commit();
        if change_matches_index(change, commit) {
            return;
        }
        let message = if js_truthy(change.get("worktree")) {
            format!(
                "the change ends at {}, but the guide's index is {commit}: record the change again with `xpl change <name> <base> --worktree` (`xpl live` does it on every edit)",
                change_head_text(change)
            )
        } else {
            let head = short_sha(str_field(change, "head").unwrap_or_default());
            format!(
                "the change ends at {head}, but the guide's index was built from {commit}: check out {head}, run `xpl index` and `xpl resolve <explainer> --write`, or write the change again with `xpl change <name> <base>..{commit}`"
            )
        };
        self.warn("change.head".into(), message, None, IssueCode::Change);
    }

    // ─── Ids ────────────────────────────────────────────────────────────────────────────────────

    /// Claims an id in the shared element/step namespace; false when it is missing or a duplicate.
    fn claim(
        &mut self,
        id: Option<&'a Value>,
        path: &str,
        claimed: &mut HashMap<&'a str, String>,
    ) -> bool {
        let Some(id) = id.and_then(Value::as_str).filter(|id| !id.is_empty()) else {
            self.error(
                format!("{path}.id"),
                "id must be a non-empty string".into(),
                None,
                IssueCode::Schema,
            );
            return false;
        };
        if let Some(first) = claimed.get(id) {
            let message = format!("duplicate id \"{id}\" (already used at {first}; ids of elements and steps share one namespace)");
            self.error(
                format!("{path}.id"),
                message,
                Some(id),
                IssueCode::DuplicateId,
            );
            return false;
        }
        claimed.insert(id, path.to_string());
        true
    }

    fn check_slug(&mut self, slug: &str, path: &str, id: &str, what: &str) {
        if !is_slug(slug) {
            self.error(
                format!("{path}.id"),
                format!("{what} id \"{id}\" has an invalid slug \"{slug}\" (letters, digits, \".\", \"_\" and \"-\" only; must start with a letter or digit)"),
                Some(id),
                IssueCode::BadId,
            );
        }
    }

    /// What the explainer's own whole-symbol anchors remember about a symbol: finds a renamed one by its size.
    fn hint_for(&self, file: &str, path: &str) -> Option<SymbolHint> {
        let hints = self
            .hints
            .get_or_init(|| Box::new(stored_symbol_hints(self.ex)));
        hints(file, path)
    }

    /// A `sym:`/`file:`/`dir:` id that is not in the index: suggestions from `normalizeElementId`.
    fn describe_missing(&self, id: &str) -> String {
        let hint = |file: &str, path: &str| self.hint_for(file, path);
        let opts = NormalizeIdOptions {
            symbol_hint: Some(&hint),
        };
        match normalize_element_id(id, self.index, opts) {
            Err(error) => error.error,
            Ok(_) => format!("{id} does not exist in the index"),
        }
    }

    /// The ids of this explainer that a mistyped id may have meant, by kind (built once, on the first error).
    fn known(&mut self) -> &IdPools {
        if self.pools.is_none() {
            let ex = self.ex;
            let ids_of = |list: Option<&Value>| -> Vec<String> {
                arr(list)
                    .iter()
                    .filter(|item| is_record(item))
                    .filter_map(|item| str_field(item, "id"))
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
                    .collect()
            };
            let mut steps: IndexMap<String, Vec<String>> = IndexMap::new();
            for view in ex.views() {
                if is_record(view) && matches!(str_field(view, "type"), Some("sequence" | "flow")) {
                    if let Some(id) = str_field(view, "id") {
                        steps.insert(id.to_string(), ids_of(view.get("steps")));
                    }
                }
            }
            let mut all: Vec<String> = ids_of(ex.get("nodes"))
                .into_iter()
                .filter(|id| matches!(parse_id(id), ParsedId::Group { .. }))
                .collect();
            all.extend(ids_of(ex.get("concepts")));
            all.extend(ids_of(ex.get("edges")));
            all.extend(ids_of(ex.get("views")));
            all.extend(ids_of(ex.get("tours")));
            all.extend(steps.values().flatten().cloned());
            all.extend(self.assumed.iter().map(|id| id.to_string()));
            self.pools = Some(IdPools {
                all,
                views: ids_of(ex.get("views")),
                steps,
            });
        }
        self.pools.as_ref().expect("filled above")
    }

    /// `. Did you mean: a, b?` for an id that does not exist, or nothing when no id of the explainer is close.
    fn did_you_mean(&mut self, id: &str) -> String {
        let found = suggest_ids(id, &self.known().all, 3);
        if found.is_empty() {
            String::new()
        } else {
            format!(". Did you mean: {}?", found.join(", "))
        }
    }

    /// For a tour step's unknown view: the closest view ids, else the views there are.
    fn view_hint(&mut self, value: Option<&Value>) -> String {
        let views = &self.known().views;
        let near = match value {
            Some(Value::String(text)) => suggest_ids(text, views, 3),
            _ => Vec::new(),
        };
        if !near.is_empty() {
            return format!(". Did you mean: {}?", near.join(", "));
        }
        if views.is_empty() {
            " (it has no views yet)".to_string()
        } else {
            format!(" (views: {})", list_ids(views, 8))
        }
    }

    /// Checks that `id` is a node id that exists (or is derivable from the index).
    fn ref_node(
        &mut self,
        id: Option<&Value>,
        path: &str,
        element_id: Option<&str>,
        what: &str,
    ) -> bool {
        let Some(id) = id.and_then(Value::as_str).filter(|id| !id.is_empty()) else {
            self.error(
                path.to_string(),
                format!("{what} must be an element id string"),
                element_id,
                IssueCode::Schema,
            );
            return false;
        };
        if self.assumed.contains(id) || self.has_node(id) {
            return true;
        }
        match parse_id(id) {
            ParsedId::Dir { .. } | ParsedId::File { .. } | ParsedId::Symbol { .. } => {
                let message = format!("{what}: {}", self.describe_missing(id));
                self.stale(
                    path.to_string(),
                    message,
                    element_id,
                    IssueCode::UnknownId,
                    false,
                );
            }
            ParsedId::Group { .. } => {
                let message = format!(
                    "{what}: no group {id} in this explainer{}",
                    self.did_you_mean(id)
                );
                self.error(path.to_string(), message, element_id, IssueCode::UnknownId);
            }
            ParsedId::Unknown => {
                let message = format!("{what}: {}", self.describe_not_an_id(id));
                self.error(path.to_string(), message, element_id, IssueCode::UnknownId);
            }
            _ => self.error(
                path.to_string(),
                format!("{what}: {id} is not a node (expected repo, dir:, file:, sym: or grp:)"),
                element_id,
                IssueCode::UnknownId,
            ),
        }
        false
    }

    /// Checks that `id` names any element: a node, stored or derivable edge, concept, or step.
    fn ref_element(
        &mut self,
        id: Option<&Value>,
        path: &str,
        element_id: Option<&str>,
        what: &str,
    ) -> bool {
        let Some(id) = id.and_then(Value::as_str).filter(|id| !id.is_empty()) else {
            self.error(
                path.to_string(),
                format!("{what} must be an element id string"),
                element_id,
                IssueCode::Schema,
            );
            return false;
        };
        if self.assumed.contains(id) || self.element_type(id).is_some() {
            return true;
        }
        let parsed = parse_id(id);
        match parsed {
            ParsedId::Dir { .. } | ParsedId::File { .. } | ParsedId::Symbol { .. } => {
                let message = format!("{what}: {}", self.describe_missing(id));
                self.stale(
                    path.to_string(),
                    message,
                    element_id,
                    IssueCode::UnknownId,
                    false,
                );
            }
            ParsedId::DerivedEdge { from, to, .. } => {
                let end = if !self.has_node(from) { from } else { to };
                self.stale(
                    path.to_string(),
                    format!("{what}: derived edge {id} has an end that does not exist ({end})"),
                    element_id,
                    IssueCode::UnknownId,
                    false,
                );
            }
            ParsedId::Group { .. } | ParsedId::Concept { .. } | ParsedId::Edge { .. } => {
                let message = format!(
                    "{what}: no {} with id {id} in this explainer{}",
                    parsed.id_type().as_str(),
                    self.did_you_mean(id)
                );
                self.error(path.to_string(), message, element_id, IssueCode::UnknownId);
            }
            ParsedId::Step { view, .. } => {
                // the view exists: name its steps; else the step of a view with a similar name and the same number
                let steps = self
                    .known()
                    .steps
                    .get(&format!("view:{view}"))
                    .map(|steps| list_ids(steps, 8));
                let message = match steps {
                    Some(steps) => {
                        format!("{what}: no step {id} in view:{view} (its steps: {steps})")
                    }
                    None => format!(
                        "{what}: no step with id {id} in this explainer{}",
                        self.did_you_mean(id)
                    ),
                };
                self.error(path.to_string(), message, element_id, IssueCode::UnknownId);
            }
            _ => {
                let message = format!("{what}: {}", self.describe_not_an_id(id));
                self.error(path.to_string(), message, element_id, IssueCode::UnknownId);
            }
        }
        false
    }

    /// `"src/a.ts#A.b"` and friends are not ids: say what was probably meant.
    fn describe_not_an_id(&mut self, id: &str) -> String {
        if let Ok(loose) = normalize_element_id(id, self.index, NormalizeIdOptions::default()) {
            if loose != id {
                return format!("\"{id}\" is not an element id. Did you mean: {loose}?");
            }
        }
        let near = suggest_ids(id, &self.known().all, 3);
        if !near.is_empty() {
            return format!(
                "\"{id}\" is not an element id. Did you mean: {}?",
                near.join(", ")
            );
        }
        format!("\"{id}\" is not an element id (expected repo, dir:<path>, file:<path>, sym:<file>#<symbol> or grp:<slug>)")
    }

    /// Like `ref_element`, restricted to edges (stored, or derivable `edge:<kind>:<a>-><b>`).
    fn ref_edge(
        &mut self,
        id: Option<&Value>,
        path: &str,
        element_id: Option<&str>,
        what: &str,
    ) -> bool {
        if !self.ref_element(id, path, element_id, what) {
            return false;
        }
        let id = id.and_then(Value::as_str).unwrap_or_default();
        let kind = self.element_type(id);
        if kind.is_some_and(|kind| kind != ElementType::Edge && kind != ElementType::DerivedEdge) {
            self.error(
                path.to_string(),
                format!("{what}: {id} is not an edge"),
                element_id,
                IssueCode::UnknownId,
            );
            return false;
        }
        true
    }

    // ─── Shared field checks ────────────────────────────────────────────────────────────────────

    fn check_provenance(&mut self, p: &Value, path: &str, element_id: &str) {
        if !is_record(p) {
            return self.error(
                path.to_string(),
                "provenance must be {origin, userFields?, commit?}".into(),
                Some(element_id),
                IssueCode::Schema,
            );
        }
        if !str_field(p, "origin").is_some_and(|origin| ORIGINS.contains(&origin)) {
            self.error(
                format!("{path}.origin"),
                format!("provenance.origin must be one of {}", ORIGINS.join(", ")),
                Some(element_id),
                IssueCode::Schema,
            );
        }
        if let Some(fields) = p.get("userFields") {
            if !fields
                .as_array()
                .is_some_and(|fields| fields.iter().all(Value::is_string))
            {
                self.error(
                    format!("{path}.userFields"),
                    "provenance.userFields must be an array of field names".into(),
                    Some(element_id),
                    IssueCode::Schema,
                );
            }
        }
        if p.get("commit").is_some_and(|commit| !commit.is_string()) {
            self.error(
                format!("{path}.commit"),
                "provenance.commit must be a string".into(),
                Some(element_id),
                IssueCode::Schema,
            );
        }
    }

    fn check_label(
        &mut self,
        value: Option<&Value>,
        path: &str,
        element_id: &str,
        required: bool,
        what: &str,
    ) {
        if value.is_none() && !required {
            return;
        }
        match value {
            Some(Value::String(text)) => {
                if js_trim(text).is_empty() && required {
                    self.warn(
                        format!("{path}.{what}"),
                        format!("{what} is empty"),
                        Some(element_id),
                        IssueCode::Schema,
                    );
                }
            }
            _ => self.error(
                format!("{path}.{what}"),
                format!("{what} must be a string"),
                Some(element_id),
                IssueCode::Schema,
            ),
        }
    }

    fn check_string_field(
        &mut self,
        value: Option<&Value>,
        path: &str,
        element_id: &str,
        name: &str,
    ) {
        if value.is_some_and(|value| !value.is_string()) {
            self.error(
                format!("{path}.{name}"),
                format!("{name} must be a string"),
                Some(element_id),
                IssueCode::Schema,
            );
        }
    }

    /// Resolves and validates every anchor of a list. Anchors that resolve `drifted` / `missing` are
    /// errors in strict mode and warnings in lenient mode.
    ///
    /// `owner` is the provenance of the element whose list it is (`None`: `undefined`), and the field that
    /// holds the anchors.
    fn check_anchors(
        &mut self,
        anchors: &'a Value,
        path: &str,
        element_id: &str,
        owner: Option<(Option<&Value>, &str)>,
    ) -> Vec<CheckedAnchor<'a>> {
        let Some(list) = anchors.as_array() else {
            self.error(
                path.to_string(),
                "anchors must be an array".into(),
                Some(element_id),
                IssueCode::Schema,
            );
            return Vec::new();
        };
        let locked = owner.and_then(|(provenance, field)| locked_by(provenance, field));
        let mut out: Vec<CheckedAnchor<'a>> = Vec::new();
        for (i, anchor) in list.iter().enumerate() {
            let at = format!("{path}[{i}]");
            if !is_record(anchor) {
                self.error(
                    at,
                    "anchor must be an object".into(),
                    Some(element_id),
                    IssueCode::AnchorInvalid,
                );
                continue;
            }
            if str_field(anchor, "file").is_none_or(str::is_empty) {
                self.error(
                    format!("{at}.file"),
                    "anchor.file must be a repo-relative path".into(),
                    Some(element_id),
                    IssueCode::AnchorInvalid,
                );
                continue;
            }
            if !str_field(anchor, "role")
                .is_some_and(|role| ANCHOR_ROLES.iter().any(|known| known.as_str() == role))
            {
                let roles: Vec<&str> = ANCHOR_ROLES.iter().map(|role| role.as_str()).collect();
                self.error(
                    format!("{at}.role"),
                    format!("anchor.role must be one of {}", roles.join(", ")),
                    Some(element_id),
                    IssueCode::AnchorInvalid,
                );
            }
            let symbol = anchor.get("symbol");
            if symbol.is_some_and(|symbol| !symbol.is_string()) {
                self.error(
                    format!("{at}.symbol"),
                    "anchor.symbol must be a string".into(),
                    Some(element_id),
                    IssueCode::AnchorInvalid,
                );
                continue;
            }
            if !anchor.get("hash").is_some_and(Value::is_string) {
                self.error(
                    format!("{at}.hash"),
                    "anchor.hash must be a string".into(),
                    Some(element_id),
                    IssueCode::AnchorInvalid,
                );
            }
            if let Some(base) = anchor.get("at") {
                // what makes a base anchor unusable whatever the code does: errors in every mode
                let symbol = symbol
                    .and_then(Value::as_str)
                    .filter(|symbol| !symbol.is_empty());
                let bad = if base.as_str() != Some("base") {
                    Some(format!(
                        "anchor.at must be \"base\" or absent (got {})",
                        json_stringify(base)
                    ))
                } else if let Some(symbol) = symbol {
                    Some(format!("base anchor {}#{symbol}: a base anchor cannot name a symbol (only the head is indexed); use find or a span from line 1 of the base file", describe_anchor(anchor)))
                } else if self.change.is_none() && self.ex.get("change").is_none() {
                    Some(format!(
                        "base anchor {}: {NO_CHANGE_RECORD}",
                        describe_anchor(anchor)
                    ))
                } else {
                    None
                };
                if let Some(bad) = bad {
                    self.error(at, bad, Some(element_id), IssueCode::AnchorInvalid);
                    continue;
                }
            }
            // `file` is text and `symbol` text or absent, so the anchor resolves
            let result = match resolve_with(anchor, self.index, self.texts, self.change) {
                Ok(result) => result,
                Err(error) => {
                    self.throw(error.message);
                    continue;
                }
            };
            let place = describe_anchor(anchor);
            // Only the user can repair what the user owns: an llm patch skips it, so say who acts.
            let user_fix = locked.as_ref().map(|locked| format!(" This element {locked}, so an llm patch cannot change it (it is skipped): tell the user, or fix it with `xpl apply --actor user`."));
            match result.status {
                AnchorStatus::Missing => {
                    let reason = result.reason.as_deref().unwrap_or("not found");
                    let fix = user_fix.as_deref().unwrap_or(" Re-anchor it to where the code went, or drop it (resend the element without this anchor, or remove the element).");
                    self.stale(
                        at,
                        format!("anchor {place} is missing: {}{fix}", end_sentence(reason)),
                        Some(element_id),
                        IssueCode::AnchorMissing,
                        locked.is_some(),
                    );
                }
                AnchorStatus::Drifted => {
                    let reason = result
                        .reason
                        .as_deref()
                        .unwrap_or("the code changed since it was written");
                    let fix = user_fix.as_deref().unwrap_or(
                        " Re-read the code and rewrite the anchor (and the explanation that depends on it).",
                    );
                    self.stale(
                        at,
                        format!("anchor {place} drifted: {}{fix}", end_sentence(reason)),
                        Some(element_id),
                        IssueCode::AnchorDrifted,
                        locked.is_some(),
                    );
                }
                AnchorStatus::Ok | AnchorStatus::Moved => {}
            }
            let range = if result.status == AnchorStatus::Missing {
                // `anchor.resolved?.range`: the cached range, as the file holds it
                loose_range(
                    anchor
                        .get("resolved")
                        .and_then(|resolved| resolved.get("range")),
                )
            } else {
                Some(result.range)
            };
            out.push(CheckedAnchor { anchor, range });
        }
        out
    }

    /// `field ?? []`, then `check_anchors`.
    fn check_anchor_field(
        &mut self,
        anchors: Option<&'a Value>,
        path: &str,
        element_id: &str,
        owner: Option<(Option<&Value>, &str)>,
    ) -> Vec<CheckedAnchor<'a>> {
        let anchors = match anchors {
            None | Some(Value::Null) => &EMPTY_LIST,
            Some(anchors) => anchors,
        };
        self.check_anchors(anchors, path, element_id, owner)
    }

    // ─── Nodes ──────────────────────────────────────────────────────────────────────────────────

    fn check_node(&mut self, node: &'a Value, i: usize, claimed: &mut HashMap<&'a str, String>) {
        let path = format!("nodes[{i}]");
        if !is_record(node) {
            return self.error(
                path,
                "node must be an object".into(),
                None,
                IssueCode::Schema,
            );
        }
        self.claim(node.get("id"), &path, claimed);
        let node_id = str_field(node, "id").filter(|id| !id.is_empty());
        let id: &str = node_id.unwrap_or(&path);
        let parsed = node_id.map_or(ParsedId::Unknown, parse_id);
        let expected = node_kind_of(&parsed);
        let kind = node.get("kind");
        if let Some(node_id) = node_id {
            match expected {
                None => self.error(
                    format!("{path}.id"),
                    format!("node id \"{node_id}\" must be \"repo\", \"dir:<path>\", \"file:<path>\", \"sym:<file>#<symbol>\" or \"grp:<slug>\""),
                    Some(id),
                    IssueCode::BadId,
                ),
                Some(expected) if kind.and_then(Value::as_str) != Some(expected.as_str()) => self
                    .error(
                        format!("{path}.kind"),
                        format!(
                            "node {node_id} has kind \"{}\" but its id says \"{}\"",
                            js_string(kind),
                            expected.as_str()
                        ),
                        Some(id),
                        IssueCode::BadId,
                    ),
                Some(_) => {}
            }
        }
        if let (ParsedId::Group { slug }, Some(node_id)) = (parsed, node_id) {
            self.check_slug(slug, &path, node_id, "group");
        }

        // Structural overlays must point at something in the index.
        if let Some(node_id) = node_id {
            if matches!(
                parsed,
                ParsedId::Dir { .. } | ParsedId::File { .. } | ParsedId::Symbol { .. }
            ) && !self.has_node(node_id)
            {
                let message = format!("stored node {}", self.describe_missing(node_id));
                self.stale(
                    format!("{path}.id"),
                    message,
                    Some(id),
                    IssueCode::UnknownId,
                    false,
                );
            }
        }

        let group = expected == Some(NodeKind::Group);
        let structural = expected.is_some() && !group;
        self.check_label(node.get("label"), &path, id, !structural, "label");
        self.check_string_field(node.get("summary"), &path, id, "summary");
        self.check_string_field(node.get("detail"), &path, id, "detail");
        self.check_architecture(node, &path, id);
        self.check_sketch(node, &path, id, group);
        match node.get("provenance") {
            None => self.error(
                format!("{path}.provenance"),
                "provenance is required".into(),
                Some(id),
                IssueCode::Schema,
            ),
            Some(provenance) => {
                self.check_provenance(provenance, &format!("{path}.provenance"), id)
            }
        }

        // parent
        let parent = node.get("parent");
        if expected == Some(NodeKind::Repo) {
            if !matches!(parent, Some(Value::Null)) {
                self.error(
                    format!("{path}.parent"),
                    "the repo node's parent must be null".into(),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        } else if matches!(parent, None | Some(Value::Null)) {
            if group {
                self.error(
                    format!("{path}.parent"),
                    format!("group {id} needs a parent (use \"repo\")"),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        } else if group {
            self.ref_node(parent, &format!("{path}.parent"), Some(id), "parent");
        } else if let Some(node_id) = node_id.filter(|_| structural) {
            if self.has_node(node_id) {
                let derived = self.model.parent(node_id);
                if parent.and_then(Value::as_str) != derived.as_deref() {
                    self.warn(
                        format!("{path}.parent"),
                        format!(
                            "stored parent {} is ignored; the structural parent of {id} is {}",
                            js_string(parent),
                            derived.as_deref().unwrap_or("undefined")
                        ),
                        Some(id),
                        IssueCode::Schema,
                    );
                }
            }
        }

        // members
        let members = node.get("members");
        if group {
            match members.and_then(Value::as_array) {
                None => self.error(
                    format!("{path}.members"),
                    format!("group {id} needs members: an array of node ids"),
                    Some(id),
                    IssueCode::Schema,
                ),
                Some(list) => {
                    for (j, member) in list.iter().enumerate() {
                        if node_id.is_some() && member.as_str() == node_id {
                            self.error(
                                format!("{path}.members[{j}]"),
                                format!("group {id} lists itself as a member"),
                                Some(id),
                                IssueCode::Cycle,
                            );
                        } else {
                            self.ref_node(
                                Some(member),
                                &format!("{path}.members[{j}]"),
                                Some(id),
                                "member",
                            );
                        }
                    }
                    // a box with a role may stand for something outside the repo (a database): its anchors are its code;
                    // a sketch is an idea and points at no code on purpose; a box of anchors only (a design box whose code
                    // the change deleted) points at its code
                    let bare = list.is_empty()
                        && node.get("sketch") != Some(&Value::Bool(true))
                        && arr_length(node.get("anchors")) == 0;
                    if bare && node.get("role").is_none() {
                        self.warn(
                            format!("{path}.members"),
                            format!("group {id} has no members"),
                            Some(id),
                            IssueCode::Schema,
                        );
                    }
                    if bare && node.get("role").is_some() {
                        self.warn(
                            format!("{path}.anchors"),
                            format!("{id} has no members and no anchors, so it points at no code: anchor the code that talks to it (where it is configured, or where its client is built)"),
                            Some(id),
                            IssueCode::Schema,
                        );
                    }
                }
            }
        } else if members.is_some() {
            self.warn(
                format!("{path}.members"),
                "members only apply to groups and are ignored here".into(),
                Some(id),
                IssueCode::Schema,
            );
        }

        self.check_anchor_field(
            node.get("anchors"),
            &format!("{path}.anchors"),
            id,
            Some((node.get("provenance"), "anchors")),
        );
    }

    /// `sketch`: an idea linked to no code. Only a group can be one, and it holds no members or anchors, so a box of
    /// the map never passes for checked code without being checked.
    fn check_sketch(&mut self, node: &Value, path: &str, id: &str, group: bool) {
        let Some(sketch) = node.get("sketch") else {
            return;
        };
        if sketch != &Value::Bool(true) {
            return self.error(
                format!("{path}.sketch"),
                "sketch must be true (or left out)".into(),
                Some(id),
                IssueCode::Schema,
            );
        }
        if !group {
            return self.error(
                format!("{path}.sketch"),
                format!("only a group (grp:) can be a sketch: {id} is code"),
                Some(id),
                IssueCode::Schema,
            );
        }
        for field in ["members", "anchors"] {
            if arr_length(node.get(field)) > 0 {
                self.error(
                    format!("{path}.{field}"),
                    format!("{id} is a sketch (an idea, linked to no code): it cannot have {field}; drop sketch to make it a box of code"),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        }
    }

    /// `role`, `tech` and `opens`: the architecture fields of a box.
    fn check_architecture(&mut self, node: &Value, path: &str, id: &str) {
        if let Some(role) = node.get("role") {
            if !role
                .as_str()
                .is_some_and(|role| NODE_ROLES.iter().any(|known| known.as_str() == role))
            {
                let roles: Vec<&str> = NODE_ROLES.iter().map(|role| role.as_str()).collect();
                self.error(
                    format!("{path}.role"),
                    format!(
                        "role {} is not one of {}",
                        json_stringify(role),
                        roles.join(", ")
                    ),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        }
        self.check_string_field(node.get("tech"), path, id, "tech");
        let Some(opens) = node.get("opens") else {
            return;
        };
        match opens.as_str().filter(|opens| !opens.is_empty()) {
            None => self.error(
                format!("{path}.opens"),
                "opens must be a view id".into(),
                Some(id),
                IssueCode::Schema,
            ),
            Some(view) => {
                if self.model.view(view).is_none() && !self.assumed.contains(view) {
                    let message = format!(
                        "opens {} is not a view of this explainer{}",
                        json_stringify(opens),
                        self.view_hint(Some(opens))
                    );
                    self.error(
                        format!("{path}.opens"),
                        message,
                        Some(id),
                        IssueCode::Schema,
                    );
                }
            }
        }
    }

    /// Groups must not (transitively) contain themselves.
    ///
    /// TypeScript recurses through the members (`visit`); this walks the same members in the same order with
    /// a stack of its own, so a deep chain of groups cannot overflow.
    fn check_group_cycles(&mut self) {
        let mut groups: IndexMap<&'a str, &'a Value> = IndexMap::new();
        for node in self.ex.nodes() {
            if let Some(id) = node.as_object().and_then(|_| str_field(node, "id")) {
                if matches!(parse_id(id), ParsedId::Group { .. }) && !groups.contains_key(id) {
                    groups.insert(id, node);
                }
            }
        }
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum State {
            Visiting,
            Done,
        }
        let mut state: HashMap<&'a str, State> = HashMap::new();
        let mut reported: HashSet<String> = HashSet::new();
        let members_of = |id: &str| arr(groups.get(id).and_then(|group| group.get("members")));
        for &start in groups.keys() {
            if state.contains_key(start) {
                continue;
            }
            // each frame: the group being visited and the position of the next member to look at
            let mut stack: Vec<&'a str> = vec![start];
            let mut next: Vec<usize> = vec![0];
            state.insert(start, State::Visiting);
            while let Some(&id) = stack.last() {
                let members = members_of(id);
                let at = next
                    .last_mut()
                    .expect("one position per group on the stack");
                let Some(member) = members.get(*at) else {
                    stack.pop();
                    next.pop();
                    state.insert(id, State::Done);
                    continue;
                };
                *at += 1;
                let Some((&member, _)) = member
                    .as_str()
                    .and_then(|member| groups.get_key_value(member))
                else {
                    continue;
                };
                if member == id {
                    continue;
                }
                match state.get(member) {
                    Some(State::Visiting) => {
                        let first = stack.iter().position(|on| *on == member).unwrap_or(0);
                        let mut cycle: Vec<&str> = stack[first..].to_vec();
                        cycle.push(member);
                        let mut sorted = cycle.clone();
                        sorted.sort_by(|a, b| cmp(a, b));
                        let key = sorted.join("|");
                        if reported.insert(key) {
                            self.error(
                                "nodes".into(),
                                format!("groups contain each other: {}", cycle.join(" -> ")),
                                Some(member),
                                IssueCode::Cycle,
                            );
                        }
                    }
                    Some(State::Done) => {}
                    None => {
                        state.insert(member, State::Visiting);
                        stack.push(member);
                        next.push(0);
                    }
                }
            }
        }
    }

    // ─── Edges ──────────────────────────────────────────────────────────────────────────────────

    fn check_edge(&mut self, edge: &'a Value, i: usize, claimed: &mut HashMap<&'a str, String>) {
        let path = format!("edges[{i}]");
        if !is_record(edge) {
            return self.error(
                path,
                "edge must be an object".into(),
                None,
                IssueCode::Schema,
            );
        }
        self.claim(edge.get("id"), &path, claimed);
        let edge_id = str_field(edge, "id").filter(|id| !id.is_empty());
        let id: &str = edge_id.unwrap_or(&path);
        let parsed = edge_id.map_or(ParsedId::Unknown, parse_id);
        if let Some(edge_id) = edge_id {
            if !matches!(parsed, ParsedId::Edge { .. } | ParsedId::DerivedEdge { .. }) {
                self.error(
                    format!("{path}.id"),
                    format!("edge id \"{edge_id}\" must start with \"edge:\" (stored edges are \"edge:<slug>\")"),
                    Some(id),
                    IssueCode::BadId,
                );
            }
        }
        if let (ParsedId::Edge { slug }, Some(edge_id)) = (parsed, edge_id) {
            self.check_slug(slug, &path, edge_id, "edge");
        }
        let kind = str_field(edge, "kind");
        if !kind.is_some_and(|kind| EDGE_KINDS.iter().any(|known| known.as_str() == kind)) {
            let kinds: Vec<&str> = EDGE_KINDS.iter().map(|kind| kind.as_str()).collect();
            self.error(
                format!("{path}.kind"),
                format!("edge.kind must be one of {}", kinds.join(", ")),
                Some(id),
                IssueCode::Schema,
            );
        }
        if let (
            ParsedId::DerivedEdge {
                kind: derived,
                from,
                to,
            },
            Some(edge_id),
        ) = (parsed, edge_id)
        {
            if kind != Some(derived.as_str())
                || str_field(edge, "from") != Some(from)
                || str_field(edge, "to") != Some(to)
            {
                self.error(
                    path.clone(),
                    format!("edge {edge_id} overlays a derived edge, so its kind, from and to must match the id ({}: {from} -> {to})", derived.as_str()),
                    Some(id),
                    IssueCode::BadId,
                );
            }
        }
        self.check_label(edge.get("label"), &path, id, true, "label");
        self.check_string_field(edge.get("summary"), &path, id, "summary");
        self.check_string_field(edge.get("detail"), &path, id, "detail");
        let from_ok = self.ref_node(edge.get("from"), &format!("{path}.from"), Some(id), "from");
        let to_ok = self.ref_node(edge.get("to"), &format!("{path}.to"), Some(id), "to");
        let provenance = edge.get("provenance");
        match provenance {
            None => self.error(
                format!("{path}.provenance"),
                "provenance is required".into(),
                Some(id),
                IssueCode::Schema,
            ),
            Some(provenance) => {
                self.check_provenance(provenance, &format!("{path}.provenance"), id)
            }
        }
        let checked = self.check_anchor_field(
            edge.get("anchors"),
            &format!("{path}.anchors"),
            id,
            Some((provenance, "anchors")),
        );

        let via = self.check_via(edge, &path, id, from_ok && to_ok);
        let llm = provenance.is_some_and(|provenance| {
            is_record(provenance) && str_field(provenance, "origin") == Some("llm")
        });
        // (a bad via list is reported already: its evidence is checked once it is fixed)
        match via {
            Via::Good(via) if llm => self.check_via_evidence(edge, &via, &checked, &path, id),
            Via::Absent if llm => {
                for (label, ok) in [("from", from_ok), ("to", to_ok)] {
                    if !ok {
                        continue;
                    }
                    let end = str_field(edge, label).unwrap_or_default();
                    // a sketch end is an idea: there is no code to show for it
                    if self.is_sketch(end) {
                        continue;
                    }
                    // evidence is in the current code: an anchor in the code before the change does not count
                    if !self.covers(end, &checked) {
                        let side = if label == "from" { "start" } else { "end" };
                        self.error(
                            format!("{path}.anchors"),
                            format!("llm edge {id} needs an anchor at its {side} ({label}: {end}): {}. An arrow needs code at both ends (e.g. the call site and the target's definition).", describe_inside(end)),
                            Some(id),
                            IssueCode::Evidence,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    /// Does one of the checked anchors in the current code lie inside `end`?
    fn covers(&self, end: &str, checked: &[CheckedAnchor<'_>]) -> bool {
        checked.iter().any(|c| {
            !is_base_anchor(c.anchor)
                && self.model.contains_code(
                    end,
                    &CodeLocation {
                        file: str_field(c.anchor, "file").unwrap_or_default(),
                        symbol: str_field(c.anchor, "symbol"),
                        range: c.range,
                    },
                )
        })
    }

    /// `edge.via`: node ids that resolve, not an end of the edge, each once. The list when it is good and both
    /// ends resolve (its evidence can then be checked hop by hop), `Bad` when it is not, `Absent` without.
    fn check_via(&mut self, edge: &'a Value, path: &str, id: &str, ends_ok: bool) -> Via<'a> {
        let Some(via) = edge.get("via") else {
            return Via::Absent;
        };
        let Some(list) = via.as_array().filter(|list| !list.is_empty()) else {
            self.error(
                format!("{path}.via"),
                "via must be a non-empty array of node ids (what the link passes through)".into(),
                Some(id),
                IssueCode::Schema,
            );
            return Via::Bad;
        };
        // `parseId(edge.id)` throws for an id that is no text (a list parses as nothing)
        let derived = match edge.get("id") {
            Some(Value::String(edge_id)) => {
                matches!(parse_id(edge_id), ParsedId::DerivedEdge { .. })
            }
            Some(Value::Array(_)) => false,
            other => {
                self.throw(method_error(other, "indexOf"));
                false
            }
        };
        if derived {
            self.error(
                format!("{path}.via"),
                format!("edge {id} overlays a derived edge, whose ends are what the index joins; give the path through other code a stored edge (edge:<slug>) instead"),
                Some(id),
                IssueCode::Schema,
            );
            return Via::Bad;
        }
        let mut ok = ends_ok;
        let mut seen: HashSet<&str> = HashSet::new();
        for (j, item) in list.iter().enumerate() {
            let at = format!("{path}.via[{j}]");
            if !self.ref_node(Some(item), &at, Some(id), "via") {
                ok = false;
            } else {
                let text = item.as_str().unwrap_or_default();
                let twice = seen.contains(text);
                if Some(text) == str_field(edge, "from")
                    || Some(text) == str_field(edge, "to")
                    || twice
                {
                    let what = if twice {
                        "listed twice in via"
                    } else {
                        "an end of the edge"
                    };
                    self.error(
                        at,
                        format!("{text} is {what}; via lists only what the link passes through"),
                        Some(id),
                        IssueCode::Schema,
                    );
                    ok = false;
                }
            }
            if let Some(text) = item.as_str() {
                seen.insert(text);
            }
        }
        if ok {
            Via::Good(list.iter().filter_map(Value::as_str).collect())
        } else {
            Via::Bad
        }
    }

    /// The evidence of an llm edge with `via`, hop by hop: a hop the index shows (a reference from inside one end
    /// to inside the other) is its own evidence; any other hop needs an anchor inside each of its ends.
    fn check_via_evidence(
        &mut self,
        edge: &Value,
        via: &[&str],
        checked: &[CheckedAnchor<'_>],
        path: &str,
        id: &str,
    ) {
        let from = str_field(edge, "from").unwrap_or_default();
        let to = str_field(edge, "to").unwrap_or_default();
        for (a, b) in via_hops(from, to, via) {
            if !hop_refs(&self.model, &a, &b).is_empty() {
                continue;
            }
            let missing: Vec<String> = [&a, &b]
                .into_iter()
                .filter(|end| !self.covers(end, checked))
                .map(|end| format!("{end} ({})", describe_inside(end)))
                .collect();
            if missing.is_empty() {
                continue;
            }
            self.error(
                format!("{path}.anchors"),
                format!("llm edge {id}: the index shows no reference from {a} to {b} (one hop of its via path), so that hop needs an anchor inside {}", missing.join(" and inside ")),
                Some(id),
                IssueCode::Evidence,
            );
        }
    }

    /// A flow box names who does the step: its `from`. When the step's code (its first anchor in the current code)
    /// is not inside `from`, the box names the wrong part (the review found a check drawn from the caller whose
    /// code was in the stream it called): a warning that says which participant holds the code.
    fn check_step_owner(&mut self, step: &Value, at: &str, participants: &[Value]) {
        let Some(from) = str_field(step, "from") else {
            return;
        };
        if !self.has_node(from) {
            return;
        }
        let Some(anchor) = arr(step.get("anchors")).iter().find(|a| {
            is_record(a) && str_field(a, "file").is_some() && str_field(a, "at") != Some("base")
        }) else {
            return;
        };
        let file = str_field(anchor, "file").unwrap_or_default();
        let place = CodeLocation {
            file,
            symbol: str_field(anchor, "symbol"),
            range: loose_range(
                anchor
                    .get("resolved")
                    .and_then(|resolved| resolved.get("range")),
            ),
        };
        if self.model.contains_code(from, &place) {
            return;
        }
        // an answer coming back is handled by the one it comes back to
        if str_field(step, "kind") == Some("return") {
            if let Some(to) = str_field(step, "to") {
                if self.has_node(to) && self.model.contains_code(to, &place) {
                    return;
                }
            }
        }
        let mut holder: Option<&str> = None;
        for p in participants {
            if p.as_str() == Some(from) || !self.has_node_value(p) {
                continue;
            }
            let p = p.as_str().unwrap_or_default();
            if self.model.contains_code(p, &place) {
                holder = Some(p);
                break;
            }
        }
        let sid = str_field(step, "id").unwrap_or(at);
        let symbol = anchor.get("symbol");
        let code = if js_truthy(symbol) {
            format!("{file}#{}", js_string(symbol))
        } else {
            file.to_string()
        };
        let advice = match holder {
            Some(holder) => format!("it is in {holder}: make that the step's \"from\""),
            None => format!("make \"from\" the participant whose code it is, or put an anchor inside {from} first"),
        };
        self.warn(
            format!("{at}.from"),
            format!("step {sid} is drawn from {from}, but its code (first anchor, {code}) is not there; {advice}"),
            Some(sid),
            IssueCode::Step,
        );
    }

    // ─── Concepts ───────────────────────────────────────────────────────────────────────────────

    fn check_concept(&mut self, c: &'a Value, i: usize, claimed: &mut HashMap<&'a str, String>) {
        let path = format!("concepts[{i}]");
        if !is_record(c) {
            return self.error(
                path,
                "concept must be an object".into(),
                None,
                IssueCode::Schema,
            );
        }
        self.claim(c.get("id"), &path, claimed);
        let concept_id = str_field(c, "id").filter(|id| !id.is_empty());
        let id: &str = concept_id.unwrap_or(&path);
        let parsed = concept_id.map_or(ParsedId::Unknown, parse_id);
        if let Some(concept_id) = concept_id {
            if !matches!(parsed, ParsedId::Concept { .. }) {
                self.error(
                    format!("{path}.id"),
                    format!("concept id \"{concept_id}\" must start with \"concept:\""),
                    Some(id),
                    IssueCode::BadId,
                );
            }
        }
        if let (ParsedId::Concept { slug }, Some(concept_id)) = (parsed, concept_id) {
            self.check_slug(slug, &path, concept_id, "concept");
        }
        self.check_label(c.get("label"), &path, id, true, "label");
        self.check_string_field(c.get("summary"), &path, id, "summary");
        self.check_string_field(c.get("detail"), &path, id, "detail");
        match c.get("provenance") {
            None => self.error(
                format!("{path}.provenance"),
                "provenance is required".into(),
                Some(id),
                IssueCode::Schema,
            ),
            Some(provenance) => {
                self.check_provenance(provenance, &format!("{path}.provenance"), id)
            }
        }
        if let Some(related) = c.get("related") {
            match related.as_array() {
                None => self.error(
                    format!("{path}.related"),
                    "related must be an array of element ids".into(),
                    Some(id),
                    IssueCode::Schema,
                ),
                Some(list) => {
                    for (j, r) in list.iter().enumerate() {
                        self.ref_element(
                            Some(r),
                            &format!("{path}.related[{j}]"),
                            Some(id),
                            "related",
                        );
                    }
                }
            }
        }
        self.check_anchor_field(
            c.get("anchors"),
            &format!("{path}.anchors"),
            id,
            Some((c.get("provenance"), "anchors")),
        );
    }

    // ─── Views ──────────────────────────────────────────────────────────────────────────────────

    fn check_view(
        &mut self,
        view: &'a Value,
        i: usize,
        claimed: &mut HashMap<&'a str, String>,
        view_ids: &mut HashMap<&'a str, String>,
    ) {
        let path = format!("views[{i}]");
        if !is_record(view) {
            return self.error(
                path,
                "view must be an object".into(),
                None,
                IssueCode::Schema,
            );
        }
        let id: &str = str_field(view, "id").unwrap_or(&path);
        match str_field(view, "id").filter(|id| !id.is_empty()) {
            None => self.error(
                format!("{path}.id"),
                "id must be a non-empty string".into(),
                None,
                IssueCode::Schema,
            ),
            Some(view_id) => {
                if let Some(first) = view_ids.get(view_id) {
                    let message = format!("duplicate view id \"{view_id}\" (also at {first})");
                    self.error(
                        format!("{path}.id"),
                        message,
                        Some(id),
                        IssueCode::DuplicateId,
                    );
                } else {
                    view_ids.insert(view_id, path.clone());
                }
                match parse_id(view_id) {
                    ParsedId::View { slug } => {
                        self.check_slug(slug, &path, view_id, "view");
                        if RESERVED_PREFIXES.contains(&slug) {
                            self.error(
                                format!("{path}.id"),
                                format!("view slug \"{slug}\" is reserved (its step ids would be ambiguous)"),
                                Some(id),
                                IssueCode::BadId,
                            );
                        }
                    }
                    _ => self.error(
                        format!("{path}.id"),
                        format!("view id \"{view_id}\" must start with \"view:\""),
                        Some(id),
                        IssueCode::BadId,
                    ),
                }
            }
        }
        if !view.get("title").is_some_and(Value::is_string) {
            self.error(
                format!("{path}.title"),
                "title must be a string".into(),
                Some(id),
                IssueCode::Schema,
            );
        }
        match view.get("provenance") {
            None => self.error(
                format!("{path}.provenance"),
                "provenance is required".into(),
                Some(id),
                IssueCode::Schema,
            ),
            Some(provenance) => {
                self.check_provenance(provenance, &format!("{path}.provenance"), id)
            }
        }
        self.check_scope(view.get("scope"), &format!("{path}.scope"), id);

        match str_field(view, "type") {
            Some("graph") => self.check_graph_view(view, &path, id),
            Some("sequence" | "flow") => self.check_sequence_view(view, &path, id, claimed),
            _ => self.error(
                format!("{path}.type"),
                "view.type must be \"graph\", \"sequence\" or \"flow\"".into(),
                Some(id),
                IssueCode::Schema,
            ),
        }
    }

    fn check_scope(&mut self, scope: Option<&Value>, path: &str, view_id: &str) {
        let Some(scope) = scope.filter(|scope| is_record(scope)) else {
            return self.error(
                path.to_string(),
                "scope must be {root, depth, question?, entryPoints?}".into(),
                Some(view_id),
                IssueCode::Schema,
            );
        };
        self.ref_node(
            scope.get("root"),
            &format!("{path}.root"),
            Some(view_id),
            "scope.root",
        );
        let depth = scope.get("depth").and_then(Value::as_f64);
        if !depth.is_some_and(|depth| depth.is_finite() && depth.fract() == 0.0 && depth >= 0.0) {
            self.error(
                format!("{path}.depth"),
                "scope.depth must be a non-negative integer".into(),
                Some(view_id),
                IssueCode::Schema,
            );
        }
        if scope
            .get("question")
            .is_some_and(|question| !question.is_string())
        {
            self.error(
                format!("{path}.question"),
                "scope.question must be a string".into(),
                Some(view_id),
                IssueCode::Schema,
            );
        }
        if let Some(entry_points) = scope.get("entryPoints") {
            match entry_points.as_array() {
                None => self.error(
                    format!("{path}.entryPoints"),
                    "scope.entryPoints must be an array of symbol ids (\"file#Symbol.path\")"
                        .into(),
                    Some(view_id),
                    IssueCode::Schema,
                ),
                Some(list) => {
                    for (j, entry) in list.iter().enumerate() {
                        let known = entry
                            .as_str()
                            .is_some_and(|entry| self.index.symbol(entry).is_some());
                        if !known {
                            let message = format!("entry point {} is not a symbol id in the index (form: \"src/a.ts#Class.method\"){}", json_stringify(entry), self.entry_point_hint(entry));
                            self.stale(
                                format!("{path}.entryPoints[{j}]"),
                                message,
                                Some(view_id),
                                IssueCode::UnknownId,
                                false,
                            );
                        }
                    }
                }
            }
        }
    }

    /// `. Did you mean: src/a.ts#Class.run?` for an entry point whose file exists but whose symbol does not.
    fn entry_point_hint(&self, entry: &Value) -> String {
        let Some(entry) = entry.as_str() else {
            return String::new();
        };
        let index = self.index;
        let has_file = |candidate: &str| index.has_file(candidate);
        let parts = split_symbol_id(entry, Some(&has_file));
        if !index.has_file(parts.file) || parts.path.is_empty() {
            return String::new();
        }
        let hint = self.hint_for(parts.file, parts.path).unwrap_or_default();
        let found = index.suggest_symbols(parts.file, parts.path, 3, &hint);
        if found.is_empty() {
            String::new()
        } else {
            let ids: Vec<&str> = found.iter().map(|sym| sym.id.as_str()).collect();
            format!(". Did you mean: {}?", ids.join(", "))
        }
    }

    /// `listOfIds` of `checkGraphView`: an optional list, each item checked, a repeat warned about.
    fn list_of_ids(
        &mut self,
        value: Option<&Value>,
        path: &str,
        id: &str,
        name: &str,
        check: fn(&mut Self, &Value, &str, &str),
    ) {
        let Some(value) = value else {
            return;
        };
        let Some(list) = value.as_array() else {
            return self.error(
                format!("{path}.{name}"),
                format!("{name} must be an array of element ids"),
                Some(id),
                IssueCode::Schema,
            );
        };
        let mut seen = SeenValues::default();
        for (j, item) in list.iter().enumerate() {
            let at = format!("{path}.{name}[{j}]");
            if seen.has(item) {
                self.warn(
                    at.clone(),
                    format!("{} is listed twice", js_string(Some(item))),
                    Some(id),
                    IssueCode::Schema,
                );
            }
            seen.add(item);
            check(self, item, &at, id);
        }
    }

    fn check_graph_view(&mut self, view: &'a Value, path: &str, id: &str) {
        let include = view.get("include");
        if !include.is_some_and(Value::is_array) {
            self.error(
                format!("{path}.include"),
                "include must be an array of node ids".into(),
                Some(id),
                IssueCode::Schema,
            );
        } else {
            self.list_of_ids(include, path, id, "include", |this, item, at, id| {
                this.ref_node(Some(item), at, Some(id), "include");
            });
        }
        self.list_of_ids(
            view.get("hidden"),
            path,
            id,
            "hidden",
            |this, item, at, id| {
                this.ref_hidden(item, at, id);
            },
        );
        if let Some(edge_kinds) = view.get("edgeKinds") {
            let good = edge_kinds.as_array().is_some_and(|kinds| {
                kinds.iter().all(|kind| {
                    kind.as_str()
                        .is_some_and(|kind| EDGE_KINDS.iter().any(|known| known.as_str() == kind))
                })
            });
            if !good {
                let kinds: Vec<&str> = EDGE_KINDS.iter().map(|kind| kind.as_str()).collect();
                self.error(
                    format!("{path}.edgeKinds"),
                    format!("edgeKinds must be an array of {}", kinds.join(", ")),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        }
        if let Some(exclude) = view.get("excludeFiles") {
            match exclude
                .as_array()
                .filter(|patterns| patterns.iter().all(Value::is_string))
            {
                None => self.error(
                    format!("{path}.excludeFiles"),
                    "excludeFiles must be an array of glob patterns on repo-relative paths, e.g. [\"**/*_test.go\", \"**/test/**\"]".into(),
                    Some(id),
                    IssueCode::Schema,
                ),
                Some(patterns) => {
                    for (j, pattern) in patterns.iter().enumerate() {
                        let pattern = pattern.as_str().unwrap_or_default();
                        let at = format!("{path}.excludeFiles[{j}]");
                        if js_trim(pattern).is_empty() {
                            self.warn(at, "empty glob pattern matches nothing".into(), Some(id), IssueCode::Schema);
                        } else if pattern.starts_with('/')
                            || pattern.starts_with("./")
                            || pattern.contains('\\')
                        {
                            self.warn(
                                at,
                                format!("glob pattern \"{pattern}\" is matched against repo-relative POSIX paths (\"src/a.ts\"): drop the leading \"/\" or \"./\" and use \"/\" as the separator"),
                                Some(id),
                                IssueCode::Schema,
                            );
                        }
                    }
                }
            }
        }
        if let Some(stubs) = view.get("stubs") {
            self.check_stub_policy(stubs, &format!("{path}.stubs"), id);
        }
        if let Some(box_text) = view.get("boxText") {
            if !matches!(box_text.as_str(), Some("summary" | "members")) {
                self.error(
                    format!("{path}.boxText"),
                    "boxText must be \"summary\" (each box shows its summary under its label) or \"members\" (a type box shows its fields as rows)".into(),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        }
        if let Some(render) = view.get("render") {
            if render.as_str() != Some("matrix") {
                self.error(
                    format!("{path}.render"),
                    "render must be \"matrix\" (the view opens as a dependency matrix)".into(),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        }
        if let Some(layout) = view.get("layout") {
            match layout.as_object() {
                None => self.error(
                    format!("{path}.layout"),
                    "layout must map ids to {x, y}".into(),
                    Some(id),
                    IssueCode::Schema,
                ),
                Some(layout) => {
                    for (key, pos) in js_entries(layout) {
                        let at = format!("{path}.layout.{key}");
                        self.ref_layout_key(key, &at, id);
                        let number = |name: &str| pos.get(name).is_some_and(Value::is_number);
                        if !is_record(pos) || !number("x") || !number("y") {
                            self.error(
                                at,
                                "layout position must be {x: number, y: number}".into(),
                                Some(id),
                                IssueCode::Schema,
                            );
                        }
                    }
                }
            }
        }
    }

    /// `GraphView.stubs`: `{ mode?: "top" | "all" | "none", max?: a whole number, 0 or more }`.
    fn check_stub_policy(&mut self, stubs: &Value, at: &str, view_id: &str) {
        let Some(record) = stubs.as_object() else {
            return self.error(
                at.to_string(),
                "stubs must be an object like {\"mode\": \"top\", \"max\": 8}".into(),
                Some(view_id),
                IssueCode::Schema,
            );
        };
        for (key, _) in js_entries(record) {
            if key != "mode" && key != "max" {
                self.warn(
                    format!("{at}.{key}"),
                    format!("unknown field \"{key}\" in stubs (mode, max)"),
                    Some(view_id),
                    IssueCode::Schema,
                );
            }
        }
        if let Some(mode) = record.get("mode") {
            if !mode
                .as_str()
                .is_some_and(|mode| STUB_MODES.iter().any(|known| known.as_str() == mode))
            {
                let modes: Vec<String> = STUB_MODES
                    .iter()
                    .map(|mode| format!("\"{}\"", mode.as_str()))
                    .collect();
                self.error(
                    format!("{at}.mode"),
                    format!("stubs.mode must be one of {}", modes.join(", ")),
                    Some(view_id),
                    IssueCode::Schema,
                );
            }
        }
        if let Some(max) = record.get("max") {
            let whole = max
                .as_f64()
                .is_some_and(|max| max.is_finite() && max.fract() == 0.0 && max >= 0.0);
            if !whole {
                self.error(
                    format!("{at}.max"),
                    "stubs.max must be a whole number, 0 or more".into(),
                    Some(view_id),
                    IssueCode::Schema,
                );
            }
        }
    }

    /// Hidden entries: nodes, edges (stored or derived), ghosts and stubs.
    fn ref_hidden(&mut self, item: &Value, at: &str, view_id: &str) {
        let Some(item) = item.as_str() else {
            return self.error(
                at.to_string(),
                "hidden entries must be element id strings".into(),
                Some(view_id),
                IssueCode::Schema,
            );
        };
        match parse_id(item) {
            ParsedId::Ghost { target } => self.ref_ghost_key(target, at, view_id, "hidden ghost"),
            ParsedId::Stub { inside, ghost, .. } => {
                self.ref_node(Some(&Value::from(inside)), at, Some(view_id), "hidden stub");
                self.ref_ghost_key(ghost, at, view_id, "hidden stub");
            }
            _ => {
                self.ref_element(Some(&Value::from(item)), at, Some(view_id), "hidden");
            }
        }
    }

    /// The key of a ghost (`ghost:<key>`, or the end of a stub id): an element outside the view, `rest:file:<path>`
    /// (an indexed file: the rest of it) or `more:in` / `more:out` (the overflow ghosts of `stubs.max`).
    fn ref_ghost_key(&mut self, key: &str, at: &str, view_id: &str, what: &str) {
        let id = match parse_ghost_key(key) {
            GhostKeyInfo::More { .. } => return,
            GhostKeyInfo::Rest { file, .. } => file,
            GhostKeyInfo::Target { target } => target.to_string(),
        };
        self.ref_node(Some(&Value::String(id)), at, Some(view_id), what);
    }

    fn ref_layout_key(&mut self, key: &str, at: &str, view_id: &str) {
        match parse_id(key) {
            ParsedId::Ghost { target } => self.ref_ghost_key(target, at, view_id, "layout key"),
            _ => {
                self.ref_node(Some(&Value::from(key)), at, Some(view_id), "layout key");
            }
        }
    }

    fn check_sequence_view(
        &mut self,
        view: &'a Value,
        path: &str,
        id: &str,
        claimed: &mut HashMap<&'a str, String>,
    ) {
        if !view.get("participants").is_some_and(Value::is_array) {
            self.error(
                format!("{path}.participants"),
                "participants must be an array of node ids (the lifelines, left to right)".into(),
                Some(id),
                IssueCode::Schema,
            );
        }
        let participants: &'a [Value] = arr(view.get("participants"));
        let mut seen_participants = SeenValues::default();
        for (j, p) in participants.iter().enumerate() {
            let at = format!("{path}.participants[{j}]");
            if seen_participants.has(p) {
                self.warn(
                    at.clone(),
                    format!("{} is listed twice", js_string(Some(p))),
                    Some(id),
                    IssueCode::Schema,
                );
            }
            seen_participants.add(p);
            self.ref_node(Some(p), &at, Some(id), "participant");
        }
        let Some(steps) = view.get("steps").and_then(Value::as_array) else {
            return self.error(
                format!("{path}.steps"),
                "steps must be an array".into(),
                Some(id),
                IssueCode::Schema,
            );
        };
        if steps.is_empty() {
            self.warn(
                format!("{path}.steps"),
                "sequence view has no steps".into(),
                Some(id),
                IssueCode::Schema,
            );
        }
        // `viewSlug(view.id)` calls `id.startsWith`
        let view_id = match view.get("id") {
            Some(Value::String(view_id)) => view_id.as_str(),
            other => return self.throw(method_error(other, "startsWith")),
        };
        let slug = view_slug(view_id);
        let mut step_ids: IndexSet<&'a str> = IndexSet::new();
        for (j, step) in steps.iter().enumerate() {
            let at = format!("{path}.steps[{j}]");
            if !is_record(step) {
                self.error(
                    at,
                    "step must be an object".into(),
                    Some(id),
                    IssueCode::Schema,
                );
                continue;
            }
            self.claim(step.get("id"), &at, claimed);
            let step_id = str_field(step, "id").filter(|id| !id.is_empty());
            let sid: &str = step_id.unwrap_or(&at);
            if let Some(step_id) = step_id {
                step_ids.insert(step_id);
                match parse_id(step_id) {
                    ParsedId::Step { view, .. } => {
                        if view != slug {
                            self.warn(
                                format!("{at}.id"),
                                format!("step id \"{step_id}\" should start with the view slug \"{slug}:\""),
                                Some(sid),
                                IssueCode::Step,
                            );
                        }
                    }
                    _ => self.error(
                        format!("{at}.id"),
                        format!("step id \"{step_id}\" must look like \"<view-slug>:<n>\", e.g. \"{slug}:{}\"", j + 1),
                        Some(sid),
                        IssueCode::Step,
                    ),
                }
            }
            if !str_field(step, "kind").is_some_and(|kind| STEP_KINDS.contains(&kind)) {
                self.error(
                    format!("{at}.kind"),
                    format!("step.kind must be one of {}", STEP_KINDS.join(", ")),
                    Some(sid),
                    IssueCode::Step,
                );
            }
            self.check_label(step.get("label"), &at, sid, true, "label");
            self.check_string_field(step.get("summary"), &at, sid, "summary");
            for end in ["from", "to"] {
                let value = step.get(end);
                if self.ref_node(
                    value,
                    &format!("{at}.{end}"),
                    Some(sid),
                    &format!("step {end}"),
                ) {
                    let value = value.and_then(Value::as_str).unwrap_or_default();
                    if !participants.iter().any(|p| p.as_str() == Some(value)) {
                        self.error(
                            format!("{at}.{end}"),
                            format!("step {sid}: {value} is not a participant of {view_id}; add it to participants or use a participant"),
                            Some(sid),
                            IssueCode::Step,
                        );
                    }
                }
            }
            if let Some(edge) = step.get("edge") {
                self.ref_edge(Some(edge), &format!("{at}.edge"), Some(sid), "step edge");
            }
            // a step belongs to its view: the view's provenance says who may rewrite it
            self.check_anchor_field(
                step.get("anchors"),
                &format!("{at}.anchors"),
                sid,
                Some((view.get("provenance"), "steps")),
            );
        }

        let flow = str_field(view, "type") == Some("flow");
        for (j, step) in steps.iter().enumerate() {
            if !is_record(step) {
                continue;
            }
            let at = format!("{path}.steps[{j}]");
            if let Some(shape) = step.get("shape") {
                if !matches!(shape.as_str(), Some("stage" | "decision" | "terminal")) {
                    self.error(
                        format!("{at}.shape"),
                        "shape must be stage, decision or terminal".into(),
                        Some(id),
                        IssueCode::Schema,
                    );
                }
            }
            if let Some(next) = step.get("next") {
                match next.as_array() {
                    None => self.error(
                        format!("{at}.next"),
                        "next must be an array of {step, label?}".into(),
                        Some(id),
                        IssueCode::Schema,
                    ),
                    Some(links) => {
                        for (k, link) in links.iter().enumerate() {
                            self.check_link(
                                link,
                                steps,
                                &step_ids,
                                step,
                                j,
                                &format!("{at}.next[{k}]"),
                                id,
                            );
                        }
                    }
                }
            }
            let terminal = str_field(step, "shape") == Some("terminal");
            if terminal
                && step
                    .get("next")
                    .and_then(Value::as_array)
                    .is_some_and(|links| {
                        links.iter().any(|link| {
                            !is_record(link) || str_field(link, "kind") != Some("return")
                        })
                    })
            {
                self.error(
                    format!("{at}.next"),
                    "terminal stages cannot have outgoing transitions (only \"return\" links, back up to the caller)".into(),
                    Some(id),
                    IssueCode::Schema,
                );
            }
            if flow {
                self.check_step_owner(step, &at, participants);
            }
        }
        if let Some(layout) = view.get("layout") {
            if !matches!(layout.as_str(), Some("code-first" | "diagram")) {
                self.error(
                    format!("{path}.layout"),
                    "layout must be \"code-first\" or \"diagram\"".into(),
                    Some(id),
                    IssueCode::Schema,
                );
            }
        }

        // frames
        let Some(frames) = view.get("frames") else {
            return;
        };
        let Some(frames) = frames.as_array() else {
            return self.error(
                format!("{path}.frames"),
                "frames must be an array".into(),
                Some(id),
                IssueCode::Schema,
            );
        };
        let mut frame_ids: HashMap<&str, String> = HashMap::new();
        for (j, frame) in frames.iter().enumerate() {
            let at = format!("{path}.frames[{j}]");
            if !is_record(frame) {
                self.error(
                    at,
                    "frame must be an object".into(),
                    Some(id),
                    IssueCode::Schema,
                );
                continue;
            }
            match str_field(frame, "id")
                .filter(|frame_id| matches!(parse_id(frame_id), ParsedId::Frame { .. }))
            {
                None => self.error(
                    format!("{at}.id"),
                    format!(
                        "frame id {} must look like \"frame:<slug>\"",
                        stringify(frame.get("id"))
                    ),
                    Some(id),
                    IssueCode::BadId,
                ),
                Some(frame_id) => {
                    if let Some(first) = frame_ids.get(frame_id) {
                        let message =
                            format!("duplicate frame id \"{frame_id}\" (also at {first})");
                        self.error(
                            format!("{at}.id"),
                            message,
                            Some(id),
                            IssueCode::DuplicateId,
                        );
                    } else {
                        frame_ids.insert(frame_id, at.clone());
                    }
                    if let ParsedId::Frame { slug } = parse_id(frame_id) {
                        self.check_slug(slug, &at, frame_id, "frame");
                    }
                }
            }
            if !str_field(frame, "kind").is_some_and(|kind| FRAME_KINDS.contains(&kind)) {
                self.error(
                    format!("{at}.kind"),
                    format!("frame.kind must be one of {}", FRAME_KINDS.join(", ")),
                    Some(id),
                    IssueCode::Frame,
                );
            }
            if !frame.get("label").is_some_and(Value::is_string) {
                self.error(
                    format!("{at}.label"),
                    "frame.label must be a string".into(),
                    Some(id),
                    IssueCode::Frame,
                );
            }
            let known = |this: &mut Self, name: &str| -> Option<usize> {
                let step_id = frame.get(name);
                if let Some(step_id) = step_id
                    .and_then(Value::as_str)
                    .filter(|s| step_ids.contains(s))
                {
                    // `view.steps.findIndex((s) => s?.id === frame[name])`
                    return Some(
                        steps
                            .iter()
                            .position(|s| str_field(s, "id") == Some(step_id))
                            .unwrap_or(0),
                    );
                }
                let list: Vec<&str> = step_ids.iter().copied().collect();
                let list = if list.is_empty() {
                    "none".to_string()
                } else {
                    list.join(", ")
                };
                this.error(
                    format!("{at}.{name}"),
                    format!(
                        "frame {name} \"{}\" is not a step of {view_id} (steps: {list})",
                        js_string(step_id)
                    ),
                    Some(id),
                    IssueCode::Frame,
                );
                None
            };
            let from = known(self, "fromStep");
            let to = known(self, "toStep");
            if let (Some(from), Some(to)) = (from, to) {
                if from > to {
                    self.error(
                        at.clone(),
                        format!(
                            "frame {}: fromStep {} comes after toStep {}",
                            js_string(frame.get("id")),
                            js_string(frame.get("fromStep")),
                            js_string(frame.get("toStep"))
                        ),
                        Some(id),
                        IssueCode::Frame,
                    );
                } else if let Err(arms) = frame_arms(view, frame, from, to) {
                    self.error(format!("{at}.arms"), arms, Some(id), IssueCode::Frame);
                }
            }
        }
        let resolved = match resolve_frames(view) {
            Ok(resolved) => resolved,
            Err(error) => return self.throw(error.message),
        };
        for (a, x) in resolved.iter().enumerate() {
            for y in &resolved[a + 1..] {
                let crossing = x.from < y.from && y.from <= x.to && x.to < y.to;
                if crossing {
                    self.warn(
                        format!("{path}.frames"),
                        format!(
                            "frames {} and {} overlap without nesting; a frame must lie inside another or apart from it",
                            js_string(x.frame.get("id")),
                            js_string(y.frame.get("id"))
                        ),
                        Some(id),
                        IssueCode::Frame,
                    );
                } else if y.from <= x.to
                    && y.to <= x.to
                    && !x.arms.is_empty()
                    && !x
                        .arms
                        .iter()
                        .any(|arm| arm.from <= y.from && y.to <= arm.to)
                {
                    self.warn(
                        format!("{path}.frames"),
                        format!(
                            "frame {} crosses the line between two arms of {}; a frame inside an alt must lie inside one of its arms",
                            js_string(y.frame.get("id")),
                            js_string(x.frame.get("id"))
                        ),
                        Some(id),
                        IssueCode::Frame,
                    );
                }
            }
        }
    }

    /// One transition of a flow step's `next` (the body of the `step.next.forEach` of `checkSequenceView`).
    #[allow(clippy::too_many_arguments)]
    fn check_link(
        &mut self,
        link: &Value,
        steps: &[Value],
        step_ids: &IndexSet<&str>,
        step: &Value,
        j: usize,
        at: &str,
        id: &str,
    ) {
        let malformed = match link.as_object() {
            None => true,
            Some(record) => {
                // a return link may leave out its step: back up one level, to whoever made the call
                let target_bad = match record.get("step") {
                    None => record.get("kind").and_then(Value::as_str) != Some("return"),
                    Some(target) => !target
                        .as_str()
                        .is_some_and(|target| step_ids.contains(target)),
                };
                target_bad
                    || record.get("label").is_some_and(|label| !label.is_string())
                    || record
                        .keys()
                        .any(|key| key != "step" && key != "label" && key != "kind")
            }
        };
        if malformed {
            return self.error(
                at.to_string(),
                "transition must reference a step of this view and have an optional string label (and an optional kind: recurse or return; a return may leave out its step, back to the caller)".into(),
                Some(id),
                IssueCode::Schema,
            );
        }
        let kind = link.get("kind");
        if kind.is_some() && !matches!(kind.and_then(Value::as_str), Some("recurse" | "return")) {
            return self.error(
                format!("{at}.kind"),
                "kind must be \"recurse\" (the steps from the target run again, one level down) or \"return\" (back up one level, to the target, or with no step to the caller)".into(),
                Some(id),
                IssueCode::Schema,
            );
        }
        if kind.and_then(Value::as_str) == Some("recurse") {
            let target = str_field(link, "step");
            let position = steps
                .iter()
                .position(|s| is_record(s) && target.is_some() && str_field(s, "id") == target);
            if position.is_some_and(|position| position > j) {
                self.warn(
                    at.to_string(),
                    format!(
                        "a recurse link runs earlier steps again, one level down, but {} comes after {}; point it at the first step the recursive call runs",
                        js_string(link.get("step")),
                        js_string(step.get("id"))
                    ),
                    Some(id),
                    IssueCode::Step,
                );
            }
        }
    }

    // ─── Tours ──────────────────────────────────────────────────────────────────────────────────

    fn check_tour(&mut self, tour: &'a Value, i: usize, tour_ids: &mut HashMap<&'a str, String>) {
        let path = format!("tours[{i}]");
        if !is_record(tour) {
            return self.error(
                path,
                "tour must be an object".into(),
                None,
                IssueCode::Schema,
            );
        }
        let id: &str = str_field(tour, "id").unwrap_or(&path);
        match str_field(tour, "id").filter(|id| !id.is_empty()) {
            None => self.error(
                format!("{path}.id"),
                "id must be a non-empty string".into(),
                None,
                IssueCode::Schema,
            ),
            Some(tour_id) => {
                if let Some(first) = tour_ids.get(tour_id) {
                    let message = format!("duplicate tour id \"{tour_id}\" (also at {first})");
                    self.error(
                        format!("{path}.id"),
                        message,
                        Some(id),
                        IssueCode::DuplicateId,
                    );
                } else {
                    tour_ids.insert(tour_id, path.clone());
                }
                match parse_id(tour_id) {
                    ParsedId::Tour { slug } => self.check_slug(slug, &path, tour_id, "tour"),
                    _ => self.error(
                        format!("{path}.id"),
                        format!("tour id \"{tour_id}\" must start with \"tour:\""),
                        Some(id),
                        IssueCode::BadId,
                    ),
                }
            }
        }
        if !tour.get("title").is_some_and(Value::is_string) {
            self.error(
                format!("{path}.title"),
                "title must be a string".into(),
                Some(id),
                IssueCode::Schema,
            );
        }
        self.check_string_field(tour.get("summary"), &path, id, "summary");
        // Optional: a tour written before tours had provenance counts as written by the llm.
        if let Some(provenance) = tour.get("provenance") {
            self.check_provenance(provenance, &format!("{path}.provenance"), id);
        }
        let Some(steps) = tour.get("steps").and_then(Value::as_array) else {
            return self.error(
                format!("{path}.steps"),
                "steps must be an array".into(),
                Some(id),
                IssueCode::Schema,
            );
        };
        let mut step_ids: HashMap<&str, String> = HashMap::new();
        for (j, step) in steps.iter().enumerate() {
            let at = format!("{path}.steps[{j}]");
            if !is_record(step) {
                self.error(
                    at,
                    "tour step must be an object".into(),
                    Some(id),
                    IssueCode::Schema,
                );
                continue;
            }
            match str_field(step, "id").filter(|step_id| !step_id.is_empty()) {
                None => self.error(
                    format!("{at}.id"),
                    "tour step id must be a non-empty string".into(),
                    Some(id),
                    IssueCode::Schema,
                ),
                Some(step_id) => {
                    if let Some(first) = step_ids.get(step_id) {
                        let message =
                            format!("duplicate tour step id \"{step_id}\" (also at {first})");
                        self.error(
                            format!("{at}.id"),
                            message,
                            Some(id),
                            IssueCode::DuplicateId,
                        );
                    } else {
                        step_ids.insert(step_id, at.clone());
                    }
                }
            }
            let step_view = step.get("view");
            let view = step_view
                .and_then(Value::as_str)
                .and_then(|view| self.model.view(view));
            let assumed = step_view
                .and_then(Value::as_str)
                .is_some_and(|view| self.assumed.contains(view));
            if view.is_none() && !assumed {
                let message = format!(
                    "tour step view {} is not a view of this explainer{}",
                    stringify(step_view),
                    self.view_hint(step_view)
                );
                self.error(
                    format!("{at}.view"),
                    message,
                    Some(id),
                    IssueCode::UnknownId,
                );
            }
            match step.get("focus").and_then(Value::as_array) {
                None => self.error(
                    format!("{at}.focus"),
                    "focus must be an array of element ids".into(),
                    Some(id),
                    IssueCode::Schema,
                ),
                Some(focus) => {
                    for (k, f) in focus.iter().enumerate() {
                        let fat = format!("{at}.focus[{k}]");
                        if !self.ref_element(Some(f), &fat, Some(id), "focus") {
                            continue;
                        }
                        let owner = f.as_str().and_then(|f| self.model.step_view_id(f));
                        let view_id = view.and_then(|view| str_field(view, "id"));
                        if let (Some(owner), Some(view_id)) = (owner, view_id) {
                            if owner != view_id {
                                self.warn(
                                    fat,
                                    format!("focus step {} belongs to {owner}, not to the tour step's view {view_id}", js_string(Some(f))),
                                    Some(id),
                                    IssueCode::Schema,
                                );
                            }
                        }
                    }
                }
            }
            // a tour step's code belongs to its tour: the tour's provenance says who may rewrite it
            if let Some(code) = step.get("code") {
                self.check_anchors(
                    code,
                    &format!("{at}.code"),
                    id,
                    Some((tour.get("provenance"), "steps")),
                );
            }
            if step.get("note").is_some_and(|note| !note.is_string()) {
                self.error(
                    format!("{at}.note"),
                    "note must be a string".into(),
                    Some(id),
                    IssueCode::Schema,
                );
            }
            if let Some(editor) = step.get("editor") {
                if !is_record(editor) {
                    self.error(
                        format!("{at}.editor"),
                        "editor must be {dimOthers?, hideFileTree?, primary?}".into(),
                        Some(id),
                        IssueCode::Schema,
                    );
                } else if let Some(primary) = str_field(editor, "primary") {
                    if !self.index.has_file(primary) {
                        self.stale(
                            format!("{at}.editor.primary"),
                            format!("editor.primary {primary} is not a file in the index"),
                            Some(id),
                            IssueCode::UnknownId,
                            false,
                        );
                    }
                }
            }
        }
    }
}

/// What `checkVia` returns: the list, `false`, or `undefined`.
enum Via<'a> {
    Good(Vec<&'a str>),
    Bad,
    Absent,
}

/// A `Set` of JSON values with JavaScript's `SameValueZero`: equal primitives are the same, an object or a
/// list is never the same as another one (each JSON value is its own object).
#[derive(Default)]
struct SeenValues<'v> {
    strings: HashSet<&'v str>,
    numbers: Vec<f64>,
    booleans: [bool; 2],
    null: bool,
}

impl<'v> SeenValues<'v> {
    fn has(&self, value: &Value) -> bool {
        match value {
            Value::Null => self.null,
            Value::Bool(flag) => self.booleans[usize::from(*flag)],
            Value::Number(number) => number
                .as_f64()
                .is_some_and(|number| self.numbers.contains(&number)),
            Value::String(text) => self.strings.contains(text.as_str()),
            Value::Array(_) | Value::Object(_) => false,
        }
    }

    fn add(&mut self, value: &'v Value) {
        match value {
            Value::Null => self.null = true,
            Value::Bool(flag) => self.booleans[usize::from(*flag)] = true,
            Value::Number(number) => self.numbers.extend(number.as_f64()),
            Value::String(text) => {
                self.strings.insert(text);
            }
            Value::Array(_) | Value::Object(_) => {}
        }
    }
}

/// `JSON.stringify(value)` in a template literal: `undefined` for a missing value.
fn stringify(value: Option<&Value>) -> String {
    value.map_or_else(|| "undefined".to_string(), json_stringify)
}

/// The `TypeError` V8 throws for `id.<method>(...)` on a value that is no text (`id` is the parameter's name
/// in `parseId` and `viewSlug`).
fn method_error(value: Option<&Value>, method: &str) -> String {
    match value {
        None => format!("Cannot read properties of undefined (reading '{method}')"),
        Some(Value::Null) => format!("Cannot read properties of null (reading '{method}')"),
        Some(_) => format!("id.{method} is not a function"),
    }
}

/// The range a stored `resolved.range` gives `containsCode` (`where.range`), read as its comparisons read it:
/// `None` when it is falsy; the lines when they are numbers; a range that no comparison accepts when a line
/// is no number (`NaN`). A fraction is rounded inwards, which keeps every comparison with a whole line the same.
fn loose_range(value: Option<&Value>) -> Option<Range> {
    if !js_truthy(value) {
        return None;
    }
    let line = |name: &str| js_to_number(value.and_then(|value| value.as_object()?.get(name)));
    let (start, end) = (line("startLine"), line("endLine"));
    if start.is_nan() || end.is_nan() {
        return Some(Range::lines(i64::MAX, i64::MAX));
    }
    // `as` saturates
    Some(Range::lines(start.ceil() as i64, end.floor() as i64))
}

/// `Number(value)` for a JSON value (`ToNumber`); `None` is `undefined`.
fn js_to_number(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => string_to_number(text),
        Some(Value::Array(_)) => string_to_number(&js_string(value)),
        Some(Value::Object(_)) => f64::NAN,
    }
}

/// `Number(text)`: white space around, decimal with an optional exponent, `0x`/`0o`/`0b`, `Infinity`.
fn string_to_number(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let radix = |prefix: [&str; 2], radix: u32| {
        prefix
            .iter()
            .find_map(|prefix| text.strip_prefix(prefix))
            .map(|digits| {
                if digits.is_empty() {
                    f64::NAN
                } else {
                    u64::from_str_radix(digits, radix).map_or(f64::NAN, |n| n as f64)
                }
            })
    };
    if let Some(n) = radix(["0x", "0X"], 16)
        .or_else(|| radix(["0o", "0O"], 8))
        .or_else(|| radix(["0b", "0B"], 2))
    {
        return n;
    }
    let unsigned = text.trim_start_matches(['+', '-']);
    if unsigned == "Infinity" && text.len() - unsigned.len() <= 1 {
        return if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let decimal = text.len() - unsigned.len() <= 1
        && !unsigned.is_empty()
        && unsigned
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
        && unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.');
    if decimal {
        text.parse::<f64>().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// Why an llm patch cannot rewrite `field` of an element with this provenance (`None`: it can).
fn locked_by(provenance: Option<&Value>, field: &str) -> Option<String> {
    let provenance = provenance.filter(|provenance| is_record(provenance))?;
    if str_field(provenance, "origin") == Some("user") {
        return Some("is user-authored".to_string());
    }
    let fields = arr(provenance.get("userFields"));
    if provenance.get("userFields").is_some_and(Value::is_array)
        && fields.iter().any(|f| f.as_str() == Some(field))
    {
        return Some(format!("has its {field} edited by the user"));
    }
    None
}

/// `text` with a full stop, unless it already ends a sentence (a "did you mean ...?" hint does).
fn end_sentence(text: &str) -> String {
    if text.ends_with(['.', '?', '!']) {
        text.to_string()
    } else {
        format!("{text}.")
    }
}

fn describe_inside(end: &str) -> String {
    match parse_id(end) {
        ParsedId::File { path } => format!("a place in {path}"),
        ParsedId::Dir { path } => format!("a place under {path}/"),
        ParsedId::Symbol { symbol_id, .. } => {
            format!("a place in {symbol_id} (or a symbol inside it)")
        }
        ParsedId::Group { .. } => {
            "a place in one of the group's members, or in one of its own anchors".to_string()
        }
        _ => "a place in the code it stands for".to_string(),
    }
}

fn arr_length(value: Option<&Value>) -> usize {
    arr(value).len()
}
