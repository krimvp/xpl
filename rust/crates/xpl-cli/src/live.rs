//! Port of `packages/cli/src/live.ts`.
//!
//! `xpl live`: keep one guide in step with the working tree while someone (often an AI agent) changes the code.
//!
//! A cycle runs on start and after every settled source change (the watcher's loop, `settle_builds`): build the
//! index from the captured snapshot and publish it, move the guide to it (`resolve --write`), record the change from
//! the base to the working tree (`xpl change <base> --worktree`), and draft the structure again (`live_draft.rs`),
//! all in one write of the guide under its lock, and only when something changed. A failing cycle keeps the last
//! good guide and waits for the next edit. With an agent (`--backend claude`), once the tree has been quiet for a
//! while, one run writes the TODO texts and `tour:live` (`reference/live.md`); xpl lints and applies its patch as
//! actor `llm`.
//!
//! Rust: TypeScript runs the agent loop and the build loop of `watch()` on one event loop; here the agent loop is a
//! thread, and the state both loops share sits behind a mutex that is held only for short steps (never while an
//! agent or a build runs). A `TextCache` cannot cross threads, so the last good state keeps the captured texts and
//! each step makes its own cache over them.

use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Value};
use xpl_core::util::{arr, delete_field, js_string, json_stringify_pretty_map, set_field};
use xpl_core::{
    apply_patch, base_path_of, create_explainer, has_base_version, lint_explainer,
    reresolve_explainer, short_sha, unassigned_files, Actor, ApplyOptions, ChangeRecord,
    CreateExplainerOptions, Explainer, ExplainerModel, IndexModel, IssueSeverity, LiveBackend,
    LiveBase, LiveBaseHow, LiveExplanation, LiveExplanationState, LiveSchema, LiveState,
    LiveStatus, LiveTotals, ResolveOptions, SymbolIndex, TextCache, LIVE_TOUR_ID,
};
use xpl_indexer::{
    build_index, index_inputs_changed, write_index, BuildIndexOptions, BuildIndexResult,
    GitOptions, IndexInputs,
};

use crate::commands::change::{order_keys, worktree_change};
use crate::context::{AbortSignal, Ctx};
use crate::draft::DraftInput;
use crate::errors::{CliError, CliResult};
use crate::format::plural;
use crate::fsutil::{
    atomic_write, display_path, fs_error, json_file, read_utf8, with_file_lock,
    with_repository_lock,
};
use crate::git::{git_show_reader, is_git_work_tree, merge_base, resolve_commit};
use crate::live_draft::draft_live_structure;
use crate::node_path::join;
use crate::repo::{
    list_explainer_names, read_explainer_file, WorkingTree, Workspace, EXPLAINER_DIR,
    EXPLAINER_SUFFIX,
};
use crate::repo_name::detect_repo_name;
use crate::watch::{capture_inputs, settle_builds, SettleHooks, SettleOptions};
use crate::watch_state::PreciseMode;

/// Seconds of quiet before the agent runs (`--agent-quiet`).
pub const AGENT_QUIET_SECONDS: i64 = 20;

/// Branches whose merge base with HEAD is the base of the change, the first that exists.
const DEFAULT_BRANCHES: [&str; 5] = [
    "origin/HEAD",
    "origin/main",
    "origin/master",
    "main",
    "master",
];

/// What one agent run gets: where things are, the code before the change, and the findings of its last try.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveRun {
    pub root: String,
    pub guide_path: String,
    /// The full SHA of the base, when there is one.
    pub base: Option<String>,
    /// The guide's `change`, as stored.
    pub change: Option<Value>,
    /// The code before the change of each changed file that has some, by its path at head (a deleted file: its
    /// path).
    pub before: IndexMap<String, String>,
    /// `xpl lint` findings of the patch of the first try, for the second; empty on a first try.
    pub findings: Vec<String>,
    /// The source files the change added that no design box holds (`unassigned_files`); empty without a design
    /// level.
    pub unassigned: Vec<String>,
}

/// The background agent: returns one patch (anything; xpl checks it). Tests pass a fake.
pub type LiveAgent = Arc<dyn Fn(&LiveRun, &AbortSignal) -> CliResult<Value> + Send + Sync>;

#[derive(Clone)]
pub struct LiveOptions {
    /// The guide's name (`live` by default).
    pub name: String,
    pub since: Option<String>,
    pub precise: PreciseMode,
    pub backend: LiveBackend,
    /// The agent of `backend: claude`.
    pub agent: Option<LiveAgent>,
    /// Quiet time before an agent run (ms).
    pub agent_quiet_ms: u64,
    pub signal: AbortSignal,
    /// Quiet time before a build, and the poll interval (ms); the watcher's 300 and 500 by default.
    pub quiet_ms: Option<u64>,
    pub poll_ms: Option<u64>,
}

/// `new Date().toISOString()`.
pub fn iso_now() -> String {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    iso_time(since.as_millis() as i64)
}

/// `new Date(millis).toISOString()`.
pub fn iso_time(millis: i64) -> String {
    let (days, ms) = (millis.div_euclid(86_400_000), millis.rem_euclid(86_400_000));
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Adds lines to `.explainer/.gitignore` (the managed file `xpl index` writes) when they are missing.
fn ignore_in_explainer_dir(root: &str, lines: &[&str]) -> CliResult<()> {
    let path = join(&[root, EXPLAINER_DIR, ".gitignore"]);
    with_repository_lock(root, &path, || {
        let existing = if std::path::Path::new(&path).exists() {
            read_utf8(&path)?
        } else {
            String::new()
        };
        let missing: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| {
                !existing
                    .split('\n')
                    .map(|l| l.strip_suffix('\r').unwrap_or(l))
                    .any(|l| xpl_core::util::js_trim(l) == *line)
            })
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let sep = if !existing.is_empty() && !existing.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        let text = format!("{existing}{sep}{}\n", missing.join("\n"));
        std::fs::write(&path, text).map_err(|error| fs_error(&error, "open", &path))?;
        Ok(())
    })
}

/// The base of the change: `--since` (remembered), else the merge base with the default branch when HEAD is past
/// it, else the base remembered from an earlier start (while it is still an ancestor of HEAD), else HEAD now
/// (remembered, so commits made during the session stay in the change). `None` outside git or before the first
/// commit.
fn choose_base(ctx: &Ctx, name: &str, since: Option<&str>) -> CliResult<Option<LiveBase>> {
    if !is_git_work_tree(&ctx.root) {
        if since.is_some() {
            return Err(CliError::new(format!(
                "--since needs git: {} is not in a git work tree",
                ctx.root
            )));
        }
        return Ok(None);
    }
    let state_path = join(&[&ctx.root, EXPLAINER_DIR, "live", &format!("{name}.json")]);
    let remember = |sha: &str| -> CliResult<()> {
        ignore_in_explainer_dir(&ctx.root, &["live/"])?;
        atomic_write(
            &state_path,
            &json_file(&json!({ "schema": "xpl-live-state@1", "base": sha })),
        )?;
        Ok(())
    };
    if let Some(since) = since {
        let Some(sha) = resolve_commit(&ctx.root, since) else {
            return Err(CliError::new(format!(
                "\"{since}\" is not a commit of this repository (`git rev-parse {since}` found nothing)"
            )));
        };
        remember(&sha)?;
        return Ok(Some(LiveBase {
            rev: since.to_string(),
            sha,
            how: LiveBaseHow::Since,
        }));
    }
    let Some(head) = resolve_commit(&ctx.root, "HEAD") else {
        return Ok(None);
    };
    for branch in DEFAULT_BRANCHES {
        let Some(tip) = resolve_commit(&ctx.root, branch) else {
            continue;
        };
        if let Some(from) = merge_base(&ctx.root, &tip, &head) {
            if from != head {
                return Ok(Some(LiveBase {
                    rev: branch.to_string(),
                    sha: from,
                    how: LiveBaseHow::MergeBase,
                }));
            }
        }
        break;
    }
    // no state yet, or unreadable: start from HEAD
    let saved = std::fs::read(&state_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if let Some(Value::Object(saved)) = saved {
        if let Some(Value::String(base)) = saved.get("base") {
            if let Some(sha) = resolve_commit(&ctx.root, base) {
                if merge_base(&ctx.root, &sha, &head).as_deref() == Some(sha.as_str()) {
                    return Ok(Some(LiveBase {
                        rev: "HEAD".to_string(),
                        sha,
                        how: LiveBaseHow::Start,
                    }));
                }
            }
        }
    }
    remember(&head)?;
    Ok(Some(LiveBase {
        rev: "HEAD".to_string(),
        sha: head,
        how: LiveBaseHow::Start,
    }))
}

/// Texts still to write in the guide: labels and summaries that start with `TODO`.
fn todo_count(explainer: &Explainer) -> usize {
    let mut n = 0;
    for list in ["nodes", "edges", "views", "tours"] {
        for item in arr(explainer.0.get(list)) {
            for field in ["label", "title", "summary"] {
                if let Some(Value::String(text)) = item.get(field) {
                    if text.starts_with("TODO") {
                        n += 1;
                    }
                }
            }
        }
    }
    n
}

/// A finding on an agent's patch: its line, and whether it is an error.
struct PatchFinding {
    text: String,
    error: bool,
}

/// Lint findings on what an agent's patch changed, except the ones a live tour cannot meet by design (it covers
/// the changed parts, not every box or file); `error` for a `TODO` left.
fn patch_findings(
    explainer: &Explainer,
    model: &IndexModel,
    changed: &[String],
) -> CliResult<Vec<PatchFinding>> {
    // a tour step is `<tour id>/<step id>` in both lists; a file id has slashes of its own
    let owner = |id: &str| -> String {
        if id.starts_with("tour:") {
            id.split('/').next().unwrap_or("").to_string()
        } else {
            id.to_string()
        }
    };
    let touched: IndexSet<String> = changed.iter().map(|id| owner(id)).collect();
    let explainer_model = ExplainerModel::new(explainer, model);
    let result = lint_explainer(explainer, Some(&explainer_model))?;
    Ok(result
        .findings
        .iter()
        .filter(|f| {
            touched.contains(&owner(&f.element_id))
                && f.rule.as_str() != "tour-covers-map"
                && f.rule.as_str() != "change-not-shown"
        })
        .map(|f| PatchFinding {
            text: xpl_core::util::js_trim(&format!(
                "{} {} ({}): {} {}",
                f.element_id,
                f.field,
                f.rule.as_str(),
                f.message,
                f.hint
            ))
            .to_string(),
            error: f.severity.is_some(),
        })
        .collect())
}

/// `tours.find((t) => t.id === LIVE_TOUR_ID)` of a stored guide, with what TypeScript throws on a malformed list.
fn live_tour(explainer: &Explainer, name: &str) -> Result<Option<usize>, String> {
    match explainer.0.get("tours") {
        Some(Value::Array(tours)) => {
            for (at, tour) in tours.iter().enumerate() {
                match tour {
                    Value::Null => {
                        return Err("Cannot read properties of null (reading 'id')".to_string())
                    }
                    tour if tour.get("id").and_then(Value::as_str) == Some(LIVE_TOUR_ID) => {
                        return Ok(Some(at))
                    }
                    _ => {}
                }
            }
            Ok(None)
        }
        None => Err("Cannot read properties of undefined (reading 'find')".to_string()),
        Some(_) => Err(format!("{name}.tours.find is not a function")),
    }
}

/// `tour.provenance?.commit`, when it is text.
fn provenance_commit(tour: &Value) -> Option<&str> {
    tour.get("provenance")
        .and_then(|provenance| provenance.get("commit"))
        .and_then(Value::as_str)
}

/// `tour:live` as the cycle left it, with the commit its text was written at: moving the guide to a new index and
/// drafting the structure again can touch the tour (a gone file leaves its focus) and stamp it with the new index
/// commit, which would make an explanation of older code read as current (`LiveStatus.explanation.stale`).
fn keep_explained_at(after: Explainer, before: Option<&Explainer>) -> CliResult<Explainer> {
    let commit = match before {
        Some(before) => match live_tour(before, "before").map_err(CliError::other)? {
            Some(at) => arr(before.0.get("tours"))
                .get(at)
                .and_then(provenance_commit)
                .map(str::to_string),
            None => None,
        },
        None => None,
    };
    let tour_at = live_tour(&after, "after").map_err(CliError::other)?;
    let Some(commit) = commit.filter(|commit| !commit.is_empty()) else {
        return Ok(after);
    };
    let Some(tour_at) = tour_at else {
        return Ok(after);
    };
    let tour = &arr(after.0.get("tours"))[tour_at];
    let provenance = match tour.get("provenance") {
        Some(provenance) if xpl_core::util::js_truthy(Some(provenance)) => provenance.clone(),
        _ => return Ok(after),
    };
    if provenance.get("commit").and_then(Value::as_str) == Some(commit.as_str()) {
        return Ok(after);
    }
    let mut after = after;
    if let Some(Value::Array(tours)) = after.0.get_mut("tours") {
        let mut tour = tours[tour_at].clone();
        // `{ ...t, provenance: { ...tour.provenance!, commit } }`
        let mut provenance = match provenance {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        set_field(&mut provenance, "commit", Value::String(commit));
        if let Value::Object(tour) = &mut tour {
            set_field(tour, "provenance", Value::Object(provenance));
        }
        tours[tour_at] = tour;
    }
    Ok(after)
}

/// The last good state: the guide as written, and the index and texts it is on.
#[derive(Clone)]
struct Current {
    explainer: Explainer,
    model: Arc<IndexModel>,
    /// The captured texts of the index (`inputs.texts`).
    texts: Arc<IndexMap<String, String>>,
}

/// `new TextCache((p) => inputs.texts.get(p), gitShowReader(ctx.root))`.
fn texts_of(root: &str, texts: &Arc<IndexMap<String, String>>) -> TextCache<'static> {
    let texts = texts.clone();
    TextCache::with_text_at(
        move |path: &str| texts.get(path).cloned(),
        git_show_reader(root, GitOptions::default()),
    )
}

/// What the loops of one live session share.
struct State {
    status: LiveStatus,
    current: Option<Current>,
    published: Option<String>,
    latest: Option<String>,
    edited_at: Instant,
    /// Index commits: the last one an agent run started on, and the last one whose explanation was applied.
    attempted: Option<String>,
    explained: Option<String>,
    own_indexes: IndexSet<String>,
    looping: bool,
}

struct Inner {
    ctx: Ctx,
    options: LiveOptions,
    guide_path: String,
    guide_rel: String,
    base: Option<LiveBase>,
    state: Mutex<State>,
}

/// One live session (`openLive`). [`Live::watch`] blocks; the other methods may be called from any thread.
#[derive(Clone)]
pub struct Live {
    pub guide_path: String,
    inner: Arc<Inner>,
}

static SHORT_COMMIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{7,39}$").expect("a valid pattern"));

pub fn open_live(ctx: &Ctx, options: LiveOptions) -> CliResult<Live> {
    let guide_path = join(&[
        &ctx.root,
        EXPLAINER_DIR,
        &format!("{}{EXPLAINER_SUFFIX}", options.name),
    ]);
    let guide_rel = display_path(&ctx.root, &guide_path);
    let base = choose_base(ctx, &options.name, options.since.as_deref())?;
    let status = LiveStatus {
        schema: LiveSchema::V1,
        guide: options.name.clone(),
        state: LiveState::Building,
        updated_at: None,
        index: None,
        base: base.clone(),
        change: None,
        explanation: LiveExplanation {
            backend: options.backend,
            state: if options.backend == LiveBackend::None {
                LiveExplanationState::Off
            } else {
                LiveExplanationState::Idle
            },
            explained_at: None,
            stale: false,
            error: None,
        },
        error: None,
    };
    Ok(Live {
        guide_path: guide_path.clone(),
        inner: Arc::new(Inner {
            ctx: ctx.clone(),
            options,
            guide_path,
            guide_rel,
            base,
            state: Mutex::new(State {
                status,
                current: None,
                published: None,
                latest: None,
                edited_at: Instant::now(),
                attempted: None,
                explained: None,
                own_indexes: IndexSet::new(),
                looping: false,
            }),
        }),
    })
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Removes the index files this process made that no guide is bound to any more (one per edit otherwise).
    fn prune_indexes(&self, keep: &str) -> CliResult<()> {
        let root = &self.ctx.root;
        let mut bound: IndexSet<String> = IndexSet::new();
        for guide in list_explainer_names(root)? {
            // an unreadable guide binds nothing we know of
            if let Ok(explainer) = read_explainer_file(&join(&[
                root,
                EXPLAINER_DIR,
                &format!("{guide}{EXPLAINER_SUFFIX}"),
            ])) {
                if let Some(path) = explainer
                    .0
                    .get("index")
                    .and_then(|index| index.get("path"))
                    .and_then(Value::as_str)
                {
                    bound.insert(path.to_string());
                }
            }
        }
        let mut state = self.lock();
        let own: Vec<String> = state.own_indexes.iter().cloned().collect();
        for abs in own {
            if abs == keep || bound.contains(&display_path(root, &abs)) {
                continue;
            }
            let _ = std::fs::remove_file(&abs);
            state.own_indexes.shift_remove(&abs);
        }
        Ok(())
    }

    /// The full SHAs of the short commit ids the guide's file boxes record, for boxes whose file is gone.
    fn commits_of(
        &self,
        explainer: &Explainer,
        model: &IndexModel,
    ) -> CliResult<IndexMap<String, String>> {
        let mut commits: IndexMap<String, String> = IndexMap::new();
        let nodes = match explainer.0.get("nodes") {
            Some(Value::Array(nodes)) => nodes.as_slice(),
            // a string iterates its characters, which have no provenance
            Some(Value::String(_)) => &[],
            _ => {
                return Err(CliError::other("explainer.nodes is not iterable"));
            }
        };
        for node in nodes {
            if node.is_null() {
                return Err(CliError::other(
                    "Cannot read properties of null (reading 'provenance')",
                ));
            }
            let commit = node
                .get("provenance")
                .filter(|provenance| !provenance.is_null())
                .and_then(|provenance| provenance.get("commit"));
            if !xpl_core::util::js_truthy(commit) {
                continue;
            }
            let text = js_string(commit);
            if commits.contains_key(&text) || !SHORT_COMMIT_RE.is_match(&text) {
                continue;
            }
            let id = match node.get("id") {
                Some(Value::String(id)) => id,
                None => {
                    return Err(CliError::other(
                        "Cannot read properties of undefined (reading 'startsWith')",
                    ))
                }
                Some(_) => return Err(CliError::other("node.id.startsWith is not a function")),
            };
            if !id.starts_with("file:") || model.has_file(&id[5..]) {
                continue;
            }
            if !commit.is_some_and(Value::is_string) {
                return Err(CliError::other("rev.startsWith is not a function"));
            }
            if let Some(full) = resolve_commit(&self.ctx.root, &text) {
                commits.insert(text, full);
            }
        }
        Ok(commits)
    }

    /// Publish the index of `inputs`, then bring the guide to it. False when the inputs moved meanwhile.
    fn publish(&self, index: SymbolIndex, inputs: &IndexInputs) -> CliResult<bool> {
        let ctx = &self.ctx;
        let root = &ctx.root;
        let signal = &self.options.signal;
        let index_path = join(&[root, EXPLAINER_DIR, &format!("index-{}.json", index.commit)]);
        let gitignore = join(&[root, EXPLAINER_DIR, ".gitignore"]);
        let written = with_repository_lock(root, &index_path, || {
            with_repository_lock(root, &gitignore, || {
                if signal.aborted() || index_inputs_changed(inputs)? {
                    return Ok(None);
                }
                // only an index this process made is its to remove later
                if !std::path::Path::new(&index_path).exists() {
                    self.lock().own_indexes.insert(index_path.clone());
                }
                Ok(Some(write_index(root, &index, None)?))
            })
        })?;
        let Some(written) = written else {
            return Ok(false);
        };
        let model = Arc::new(IndexModel::new(index));
        let captured = Arc::new(inputs.texts.clone());
        let mut tree = WorkingTree::new(root);
        tree.texts = texts_of(root, &captured);
        let ws = Workspace {
            env: ctx.clone(),
            root: root.clone(),
            index_file: written.clone(),
            index_rel: display_path(root, &written),
            model: model.clone(),
            tree: Rc::new(tree),
            stale: None,
        };
        let texts = ws.texts();
        let change: Option<ChangeRecord> = match &self.base {
            Some(base) => worktree_change(ctx, &ws, &base.sha)?,
            None => None,
        };
        // git read the working tree as it is now: the record is of these inputs only when nothing moved since
        if index_inputs_changed(inputs)? {
            return Ok(false);
        }
        let guide_path = &self.guide_path;
        let name = &self.options.name;
        let mut before: Option<Explainer> = None;
        let next = with_file_lock(guide_path, || {
            let exists = std::path::Path::new(guide_path).exists();
            let mut explainer = if exists {
                let read = read_explainer_file(guide_path)?;
                before = Some(read.clone());
                read
            } else {
                let repo = detect_repo_name(root);
                let created = create_explainer(CreateExplainerOptions {
                    title: &format!("Live view of {}", repo.name),
                    repo_name: &repo.name,
                    repo_url: None,
                    index: &model,
                    index_path: &display_path(root, &written),
                });
                // made by `xpl live`, so generated state: never committed
                ignore_in_explainer_dir(root, &[&format!("{name}{EXPLAINER_SUFFIX}")])?;
                created
            };
            let commits = self.commits_of(&explainer, &model)?;
            explainer = reresolve_explainer(
                &explainer,
                &model,
                texts,
                &ResolveOptions {
                    index_path: Some(display_path(root, &written)),
                },
            )?
            .0;
            match &change {
                Some(change) => {
                    let mut map = explainer.0;
                    set_field(
                        &mut map,
                        "change",
                        serde_json::to_value(change).unwrap_or(Value::Null),
                    );
                    explainer = Explainer(order_keys(&map));
                }
                None => {
                    delete_field(&mut explainer.0, "change");
                }
            }
            explainer = draft_live_structure(&DraftInput {
                explainer: &explainer,
                model: &model,
                texts,
                commits: Some(&commits),
            })?
            .0;
            explainer = keep_explained_at(explainer, before.as_ref())?;
            let text = format!("{}\n", json_stringify_pretty_map(&explainer.0));
            if !exists || read_utf8(guide_path)? != text {
                atomic_write(guide_path, &text)?;
            }
            Ok(explainer)
        })?;
        {
            let mut state = self.lock();
            state.current = Some(Current {
                explainer: next.clone(),
                model: model.clone(),
                texts: captured,
            });
            state.published = Some(inputs.fingerprint.clone());
        }
        self.prune_indexes(&index_path)?;
        {
            let mut state = self.lock();
            let status = &mut state.status;
            status.state = LiveState::Watching;
            status.error = None;
            status.updated_at = Some(iso_now());
            status.index = Some(model.index().commit.clone());
            status.change = change.as_ref().map(|change| LiveTotals {
                files: change.files.len() as i64,
                added: change
                    .files
                    .iter()
                    .map(|f| f.hunks.iter().map(|h| h.new_lines).sum::<i64>())
                    .sum(),
                removed: change
                    .files
                    .iter()
                    .map(|f| f.hunks.iter().map(|h| h.old_lines).sum::<i64>())
                    .sum(),
            });
        }
        self.report(before.as_ref(), &next);
        Ok(true)
    }

    fn report(&self, before: Option<&Explainer>, after: &Explainer) {
        let ctx = &self.ctx;
        if ctx.json {
            // one JSON result per cycle of the loop; `--once` prints its own
            if self.lock().looping {
                let live = serde_json::to_value(self.snapshot()).unwrap_or(Value::Null);
                ctx.emit(json!({ "live": live }));
            }
            return;
        }
        let ids = |explainer: &Explainer| -> IndexSet<String> {
            arr(explainer.0.get("nodes"))
                .iter()
                .map(|node| js_string(node.get("id")))
                .collect()
        };
        let was = before.map(ids).unwrap_or_default();
        let now = ids(after);
        let added: Vec<&str> = now
            .iter()
            .filter(|id| !was.contains(*id))
            .map(String::as_str)
            .collect();
        let removed: Vec<&str> = was
            .iter()
            .filter(|id| !now.contains(*id))
            .map(String::as_str)
            .collect();
        let (index, change) = {
            let state = self.lock();
            (
                state.status.index.clone().unwrap_or_default(),
                state.status.change,
            )
        };
        let mut lines = vec![format!(
            "live: {} on index {index}; {}",
            self.guide_rel,
            match (&self.base, change) {
                (None, _) => "no base to compare with (no git commit)".to_string(),
                (Some(base), Some(change)) => format!(
                    "changed since {} ({}): {}, +{} -{}",
                    short_sha(&base.sha),
                    base.rev,
                    plural(change.files, "file"),
                    change.added,
                    change.removed
                ),
                (Some(base), None) =>
                    format!("no change since {} ({})", short_sha(&base.sha), base.rev),
            }
        )];
        if before.is_some() && !added.is_empty() {
            lines.push(format!("  new boxes: {}", added.join(", ")));
        }
        if before.is_some() && !removed.is_empty() {
            lines.push(format!("  removed boxes: {}", removed.join(", ")));
        }
        ctx.out(&lines.join("\n"));
    }

    /// The commit id of the last explanation: this process's last applied run, else the guide's `tour:live`.
    fn snapshot(&self) -> LiveStatus {
        let from_file = read_explainer_file(&self.guide_path)
            .ok()
            .and_then(|explainer| {
                let at = live_tour(&explainer, "explainer").ok()?;
                Some(at.and_then(|at| {
                    arr(explainer.0.get("tours"))
                        .get(at)
                        .and_then(provenance_commit)
                        .map(str::to_string)
                }))
            });
        let state = self.lock();
        let tour_commit = match from_file {
            Some(commit) => commit,
            None => state.current.as_ref().and_then(|current| {
                arr(current.explainer.0.get("tours"))
                    .iter()
                    .find(|t| t.get("id").and_then(Value::as_str) == Some(LIVE_TOUR_ID))
                    .and_then(provenance_commit)
                    .map(str::to_string)
            }),
        };
        let status = &state.status;
        let stale = status.change.is_some()
            && status.index.is_some()
            && state.explained != status.index
            && tour_commit != status.index;
        let mut snapshot = status.clone();
        snapshot.explanation.stale = stale;
        snapshot
    }

    fn failed(&self, message: &str) {
        let mut state = self.lock();
        if state.status.state != LiveState::Failed || state.status.error.as_deref() != Some(message)
        {
            self.ctx.warn(&format!(
                "live: the guide stays as it was; the next edit tries again: {message}"
            ));
        }
        state.status.state = LiveState::Failed;
        state.status.error = Some(message.to_string());
    }

    /// Runs the agent once on the current state and applies its patch as `llm`. A rejection or a lint finding on
    /// what it changed gives a second try with the findings; that one is applied unless it is rejected or leaves a
    /// TODO.
    fn explain(&self, force: bool) {
        let ctx = &self.ctx;
        let Some(agent) = self.options.agent.clone() else {
            return;
        };
        let (current, commit) = {
            let state = self.lock();
            let Some(current) = state.current.clone() else {
                return;
            };
            if state.status.state != LiveState::Watching {
                return;
            }
            (current, state.status.index.clone().unwrap_or_default())
        };
        let due = force || {
            let (attempted, edited_at) = {
                let state = self.lock();
                (state.attempted.clone(), state.edited_at)
            };
            attempted.as_deref() != Some(commit.as_str())
                && edited_at.elapsed() >= Duration::from_millis(self.options.agent_quiet_ms)
                && (self.snapshot().explanation.stale || todo_count(&current.explainer) > 0)
        };
        if !due {
            return;
        }
        {
            let mut state = self.lock();
            state.attempted = Some(commit.clone());
            state.status.explanation.state = LiveExplanationState::Running;
            state.status.explanation.error = None;
        }
        match self.run_agent(&agent, &current) {
            Ok(()) => {
                {
                    let mut state = self.lock();
                    state.explained = Some(commit.clone());
                    state.status.explanation.state = LiveExplanationState::Idle;
                    state.status.explanation.explained_at = Some(iso_now());
                }
                if !ctx.json {
                    ctx.out(&format!("live: the agent explained index {commit}"));
                }
            }
            Err(error) => {
                {
                    let mut state = self.lock();
                    state.status.explanation.state = LiveExplanationState::Failed;
                    state.status.explanation.error = Some(error.message.clone());
                }
                ctx.warn(&format!(
                    "live: the agent run failed; the next edit tries again: {}",
                    error.message
                ));
            }
        }
    }

    /// The `try` part of `explain`.
    fn run_agent(&self, agent: &LiveAgent, current: &Current) -> CliResult<()> {
        let ctx = &self.ctx;
        let change = current.explainer.0.get("change").cloned();
        let mut before: IndexMap<String, String> = IndexMap::new();
        {
            let texts = texts_of(&ctx.root, &current.texts);
            let base = js_string(change.as_ref().and_then(|change| change.get("base")));
            for file in arr(change.as_ref().and_then(|change| change.get("files"))) {
                if !has_base_version(file) {
                    continue;
                }
                if let Some(text) = texts.text_at(&base, base_path_of(file)) {
                    before.insert(js_string(file.get("path")), text.as_str().to_string());
                }
            }
        }
        let unassigned =
            unassigned_files(&ExplainerModel::new(&current.explainer, &current.model))?;
        let mut findings: Vec<String> = Vec::new();
        let mut attempt = 1;
        loop {
            let patch = agent(
                &LiveRun {
                    root: ctx.root.clone(),
                    guide_path: self.guide_path.clone(),
                    base: self.base.as_ref().map(|base| base.sha.clone()),
                    change: change.clone(),
                    before: before.clone(),
                    findings: findings.clone(),
                    unassigned: unassigned.clone(),
                },
                &self.options.signal,
            )?;
            struct Outcome {
                findings: Vec<String>,
                rejected: bool,
                warnings: Vec<String>,
            }
            let result = with_file_lock(&self.guide_path, || {
                let Some(current) = self.lock().current.clone() else {
                    return Err(CliError::other(
                        "Cannot read properties of undefined (reading 'model')",
                    ));
                };
                let texts = texts_of(&ctx.root, &current.texts);
                let guide = read_explainer_file(&self.guide_path)?;
                let applied = apply_patch(
                    &guide,
                    &patch,
                    &current.model,
                    &texts,
                    &ApplyOptions { actor: Actor::Llm },
                )?;
                if !applied.ok {
                    let errors: Vec<String> = applied
                        .issues
                        .iter()
                        .filter(|i| i.severity == IssueSeverity::Error)
                        .take(10)
                        .map(|i| format!("{}: {}", i.path, i.message))
                        .collect();
                    return Ok(Outcome {
                        findings: errors,
                        rejected: true,
                        warnings: Vec::new(),
                    });
                }
                let found = patch_findings(&applied.explainer, &current.model, &applied.changed)?;
                // the first try gets every finding back; the second is applied unless a TODO is left
                if found.iter().any(|f| f.error) || (attempt == 1 && !found.is_empty()) {
                    return Ok(Outcome {
                        findings: found.into_iter().map(|f| f.text).collect(),
                        rejected: false,
                        warnings: Vec::new(),
                    });
                }
                if !applied.changed.is_empty() {
                    atomic_write(
                        &self.guide_path,
                        &format!("{}\n", json_stringify_pretty_map(&applied.explainer.0)),
                    )?;
                }
                if let Some(current) = self.lock().current.as_mut() {
                    current.explainer = applied.explainer;
                }
                Ok(Outcome {
                    findings: Vec::new(),
                    rejected: false,
                    warnings: found.into_iter().map(|f| f.text).collect(),
                })
            })?;
            if result.findings.is_empty() {
                if !result.warnings.is_empty() {
                    let shown: Vec<&str> =
                        result.warnings.iter().take(3).map(String::as_str).collect();
                    ctx.warn(&format!(
                        "live: applied the agent's patch with {}: {}",
                        plural(result.warnings.len(), "lint finding"),
                        shown.join("; ")
                    ));
                }
                return Ok(());
            }
            if attempt >= 2 {
                let shown: Vec<&str> = result.findings.iter().take(3).map(String::as_str).collect();
                return Err(CliError::new(format!(
                    "the agent's patch {}, so nothing was applied: {}",
                    if result.rejected {
                        "does not apply"
                    } else {
                        "leaves a TODO"
                    },
                    shown.join("; ")
                )));
            }
            findings = result.findings;
            attempt += 1;
        }
    }
}

/// The hooks of the build loop of `watch()`.
struct Loop<'a> {
    inner: &'a Inner,
}

impl SettleHooks for Loop<'_> {
    fn observe(&mut self, inputs: &IndexInputs) -> CliResult<()> {
        let mut state = self.inner.lock();
        if state.latest.as_ref() != Some(&inputs.fingerprint) {
            state.edited_at = Instant::now();
        }
        state.latest = Some(inputs.fingerprint.clone());
        Ok(())
    }

    fn wanted(&self) -> bool {
        let state = self.inner.lock();
        state.latest != state.published
    }

    fn building(&mut self, _inputs: &IndexInputs) -> CliResult<()> {
        self.inner.lock().status.state = LiveState::Building;
        Ok(())
    }

    fn publish(&mut self, result: BuildIndexResult, inputs: &IndexInputs) -> CliResult<bool> {
        for warning in &result.warnings {
            self.inner.ctx.warn(warning);
        }
        self.inner.publish(result.index, inputs)
    }

    fn superseded(&mut self) -> CliResult<()> {
        Ok(())
    }

    fn failed(&mut self, error: CliError) -> CliResult<()> {
        self.inner.failed(&error.message);
        Ok(())
    }
}

impl Live {
    /// `live.status()`.
    pub fn status(&self) -> LiveStatus {
        self.inner.snapshot()
    }

    /// One cycle now, from a fresh capture (`--once`, and the first cycle). `Err` when it fails.
    pub fn cycle(&self) -> CliResult<()> {
        let inner = &self.inner;
        inner.lock().status.state = LiveState::Building;
        let result = (|| -> CliResult<()> {
            let options = &inner.options;
            let inputs = capture_inputs(&inner.ctx.root, options.precise, None)?;
            inner.lock().latest = Some(inputs.fingerprint.clone());
            let result = build_index(BuildIndexOptions {
                precise: Some(options.precise.as_str()),
                snapshot: Some(&inputs),
                ..BuildIndexOptions::new(&inner.ctx.root)
            })?;
            for warning in &result.warnings {
                inner.ctx.warn(warning);
            }
            if !inner.publish(result.index, &inputs)? {
                return Err(CliError::new(
                    "the code changed while the guide was being updated: run it again",
                ));
            }
            Ok(())
        })();
        if let Err(error) = &result {
            inner.failed(&error.message);
        }
        result
    }

    /// One agent run now, when one is due or `force` (`--once`).
    pub fn explain(&self, force: bool) {
        self.inner.explain(force);
    }

    /// The loops: cycles after settled edits, and agent runs after quiet. Returns when the signal aborts.
    pub fn watch(&self) -> CliResult<()> {
        let inner = &self.inner;
        inner.lock().looping = true;
        let signal = inner.options.signal.clone();
        let poll = Duration::from_millis(inner.options.poll_ms.unwrap_or(500));
        let agent_loop = {
            let inner = inner.clone();
            let signal = signal.clone();
            std::thread::spawn(move || {
                while !signal.aborted() {
                    inner.explain(false);
                    signal.wait_timeout(poll);
                }
            })
        };
        let settled = settle_builds(
            &inner.ctx,
            &SettleOptions {
                precise: inner.options.precise,
                scip: None,
                signal: &signal,
                quiet_ms: inner.options.quiet_ms,
                poll_ms: inner.options.poll_ms,
            },
            &mut Loop { inner },
        );
        let _ = agent_loop.join();
        settled
    }
}
