//! The repository a command works on: which symbol index to use (ARCHITECTURE.md §5, "Index
//! selection"), whether it is still current, the working-tree text `get_text` reads, and explainer files.
//!
//! Index selection, in order:
//!   1. `--index <path>` (relative to the working directory, else to the root);
//!   2. for explainer commands: the explainer's own `index.path`, when that file exists (`xpl resolve`
//!      skips this step: it exists to move an explainer to a newer index);
//!   3. the index named after the current commit id (`index-<commit>.json`), see the indexer's
//!      `resolve_commit_id`: short HEAD for a clean top-level git tree, else `wt-<hash>` of the file hashes;
//!   4. the newest `.explainer/index-*.json`.
//!
//! A single candidate is used as it is. Whatever was chosen is compared with the working tree, and a
//! warning names the files that changed since it was built.
//!
//! What differs from TypeScript (PORTING.md, "How a command gets the repository and the index"):
//!
//! - A [`Workspace`] has no `index` and no `texts` field: `ws.index()` is the index inside `ws.model`, and
//!   `ws.texts()` is the cache of `ws.tree`. [`load_index_file`] returns the model for the same reason.
//! - The index is read into typed structs (Decision 1). A file with the right `schema` that lacks a field
//!   xpl always writes is an error here; TypeScript goes on with `undefined`.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use serde_json::Value;
use xpl_core::util::cmp;
use xpl_core::{split_lines, Explainer, IndexModel, SymbolIndex, TextCache, INDEX_SCHEMA};
use xpl_indexer::commit::PathHash;
use xpl_indexer::files::stat_version;
use xpl_indexer::{
    capture_index_inputs, detect_git, discover_files, is_work_tree_clean, resolve_commit_id,
    short_head, CaptureOptions, CommitIdOptions, DiscoverOptions, FileHasher, GitInfo, GitOptions,
};

use crate::context::{Ctx, RepoEnv};
use crate::errors::{CliError, CliResult};
use crate::format::list_text;
use crate::fsutil::{
    display_path, fs_error, parse_json, read_text_file, realpath, working_tree_reader,
};
use crate::git::git_show_reader;
use crate::index_options::{scip_input_paths, scip_providers};
use crate::node_path::{basename, join, resolve, SEP};
use crate::watch_state::{index_digest, read_watch_state, WatchPhase};

pub const EXPLAINER_DIR: &str = ".explainer";
pub const EXPLAINER_SUFFIX: &str = ".explainer.json";

// ─── The working tree ───────────────────────────────────────────────────────────────────────────

/// The files on disk: their text (cached) and, when needed, their hashes and commit id.
///
/// What TypeScript keeps as a promise is computed on first use and kept, a failure included (its message).
pub struct WorkingTree {
    pub root: String,
    pub texts: TextCache<'static>,
    git_info: OnceCell<Option<GitInfo>>,
    commit_id: OnceCell<Result<String, String>>,
    hashes: OnceCell<Result<IndexMap<String, String>, String>>,
}

impl WorkingTree {
    pub fn new(root: &str) -> WorkingTree {
        WorkingTree {
            root: root.to_string(),
            // files at a commit come from git: base anchors read the base commit of a change record with it
            texts: TextCache::with_text_at(
                working_tree_reader(root),
                git_show_reader(root, GitOptions::default()),
            ),
            git_info: OnceCell::new(),
            commit_id: OnceCell::new(),
            hashes: OnceCell::new(),
        }
    }

    fn git(&self) -> Option<&GitInfo> {
        self.git_info
            .get_or_init(|| detect_git(&self.root, None))
            .as_ref()
    }

    /// The commit id `xpl index` would give the tree right now (indexer rules, ARCHITECTURE.md §3).
    pub fn commit(&self) -> CliResult<String> {
        self.commit_id
            .get_or_init(|| {
                let git = self.git();
                if git.is_some_and(|git| git.at_toplevel)
                    && is_work_tree_clean(&self.root, None).map_err(|error| error.message)?
                {
                    if let Some(head) = short_head(&self.root, None) {
                        return Ok(head);
                    }
                }
                let hashes = self.file_hashes().map_err(|error| error.message.clone())?;
                let files: Vec<PathHash<'_>> = hashes
                    .iter()
                    .map(|(path, hash)| PathHash { path, hash })
                    .collect();
                resolve_commit_id(&CommitIdOptions {
                    commit: None,
                    git,
                    files: &files,
                    root: &self.root,
                    git_options: None,
                })
                .map_err(|error| error.message)
            })
            .clone()
            .map_err(CliError::other)
    }

    /// `IndexedFile.hash` of every file the indexer would index now.
    pub fn file_hashes(&self) -> CliResult<&IndexMap<String, String>> {
        self.hashes
            .get_or_init(|| {
                let git = self.git().cloned();
                let discovery = discover_files(
                    &self.root,
                    &DiscoverOptions {
                        git: Some(git),
                        ..DiscoverOptions::default()
                    },
                )
                .map_err(|error| error.message)?;
                // discovery read every file's text already
                Ok(discovery
                    .files
                    .into_iter()
                    .map(|file| {
                        let text = file.text.unwrap_or_default();
                        let hash = FileHasher::new(&split_lines(&text)).hash_file();
                        (file.path, hash)
                    })
                    .collect())
            })
            .as_ref()
            .map_err(|message| CliError::other(message.clone()))
    }
}

// ─── Index files ────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct IndexFileInfo {
    pub name: String,
    pub abs: String,
    pub commit: String,
    pub mtime_ms: f64,
}

/// `stat.mtimeMs`: Node computes it as `sec * 1000 + nsec / 1e6`, in doubles. xpl writes the index files,
/// so none is older than 1970.
fn mtime_ms(stat: &std::fs::Metadata) -> f64 {
    let since = stat
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default();
    since.as_secs() as f64 * 1e3 + f64::from(since.subsec_nanos()) / 1e6
}

/// `/^index-.+\.json$/.test(name)`, and the part between: the commit.
fn index_file_commit(name: &str) -> Option<&str> {
    let commit = name.strip_prefix("index-")?.strip_suffix(".json")?;
    // `.+` takes no line terminator
    (!commit.is_empty() && !commit.contains(['\n', '\r', '\u{2028}', '\u{2029}'])).then_some(commit)
}

/// `.explainer/index-*.json`, newest first.
pub fn list_index_files(root: &str) -> Vec<IndexFileInfo> {
    let dir = join(&[root, EXPLAINER_DIR]);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(commit) = index_file_commit(&name) else {
            continue;
        };
        let abs = join(&[&dir, &name]);
        // removed meanwhile: left out
        if let Ok(stat) = std::fs::metadata(&abs) {
            out.push(IndexFileInfo {
                commit: commit.to_string(),
                mtime_ms: mtime_ms(&stat),
                name,
                abs,
            });
        }
    }
    out.sort_by(|a, b| {
        b.mtime_ms
            .partial_cmp(&a.mtime_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| cmp(&b.name, &a.name))
    });
    out
}

struct CachedIndex {
    key: String,
    model: Arc<IndexModel>,
}

/// Insertion order is age: the first entry is the one to drop.
static INDEX_CACHE: Mutex<Vec<(String, CachedIndex)>> = Mutex::new(Vec::new());
const INDEX_CACHE_SIZE: usize = 6;

/// Reads and validates an index file; unchanged files (same mtime, size, inode) come from a small cache.
///
/// Returns the model: `model.index()` is the index, `model.index_arc()` shares it.
pub fn load_index_file(abs: &str) -> CliResult<Arc<IndexModel>> {
    let stat = std::fs::metadata(abs).map_err(|error| {
        CliError::new(format!(
            "cannot read index {abs}: {}",
            fs_error(&error, "stat", abs).message
        ))
    })?;
    let key = stat_version(&stat);
    {
        let cache = INDEX_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, cached)) = cache.iter().find(|(path, _)| path == abs) {
            if cached.key == key {
                return Ok(Arc::clone(&cached.model));
            }
        }
    }
    let text = read_text_file(abs, "index")?;
    let not_an_index = || {
        CliError::new(format!(
            "{abs} is not an xpl symbol index (expected schema \"{INDEX_SCHEMA}\"). Build one with `xpl index`."
        ))
    };
    // The typed read first: it is the fast one, and the only one a good index needs.
    let index: SymbolIndex = match serde_json::from_str::<SymbolIndex>(&text) {
        Ok(index) if index.schema == INDEX_SCHEMA => index,
        Ok(_) => return Err(not_an_index()),
        Err(typed) => {
            let data = parse_json(&text, &format!("index {abs}"))?;
            let schema = data
                .as_object()
                .and_then(|data| data.get("schema"))
                .and_then(Value::as_str);
            if schema != Some(INDEX_SCHEMA) {
                return Err(not_an_index());
            }
            // Rust only: TypeScript reads such a file as it is and fails later, or prints `undefined`
            return Err(CliError::new(format!(
                "{abs} is not a complete xpl symbol index ({typed}). Build one with `xpl index`."
            )));
        }
    };
    let model = Arc::new(IndexModel::new(index));
    let mut cache = INDEX_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(path, _)| path != abs);
    cache.push((
        abs.to_string(),
        CachedIndex {
            key,
            model: Arc::clone(&model),
        },
    ));
    while cache.len() > INDEX_CACHE_SIZE {
        cache.remove(0);
    }
    Ok(model)
}

// ─── Workspace: the chosen index plus the working tree ──────────────────────────────────────────

pub struct Workspace {
    pub env: RepoEnv,
    pub root: String,
    /// Absolute path of the chosen index file.
    pub index_file: String,
    /// Root-relative POSIX path of the index file (what `Explainer.index.path` holds).
    pub index_rel: String,
    pub model: Arc<IndexModel>,
    pub tree: Rc<WorkingTree>,
    /// How the index differs from the working tree; `None` when it matches (or the check was skipped).
    pub stale: Option<Staleness>,
}

impl Workspace {
    /// `ws.index`.
    pub fn index(&self) -> &SymbolIndex {
        self.model.index()
    }

    /// `ws.texts`: working-tree text (cached).
    pub fn texts(&self) -> &TextCache<'static> {
        &self.tree.texts
    }
}

/// `Default` is TypeScript's `{}`.
#[derive(Clone, Default)]
pub struct OpenOptions<'a> {
    /// Strict validation/export must check even when XPL_SKIP_STALE_CHECK is set.
    pub require_fresh_index: bool,
    /// For explainer commands: prefer the explainer's own index.
    pub explainer: Option<&'a LoadedExplainer>,
    /// `xpl resolve`: ignore the explainer's own index (it is the old one by definition).
    pub skip_explainer_index: bool,
    /// Skip the comparison with the working tree (default: check and warn).
    pub skip_freshness_check: bool,
    /// Compare, but leave the warning to the caller (it decides between a warning and a refusal).
    pub defer_stale_warning: bool,
    pub tree: Option<Rc<WorkingTree>>,
}

/// An environment switch: set and not "0" / "false".
fn env_flag(value: Option<&String>) -> bool {
    value.is_some_and(|value| !value.is_empty() && value != "0" && value.to_lowercase() != "false")
}

fn is_file(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|stat| stat.is_file())
}

fn resolve_option(env: &RepoEnv, option: &str) -> CliResult<String> {
    let candidates = [resolve(&env.cwd, option), resolve(&env.root, option)];
    for candidate in &candidates {
        if is_file(candidate) {
            return Ok(candidate.clone());
        }
    }
    Err(CliError::new(format!(
        "index file \"{option}\" not found (looked in {})",
        candidates.join(" and ")
    )))
}

/// The third argument of `chooseIndexFile`.
#[derive(Clone, Copy, Default)]
pub struct ChooseOptions<'a> {
    pub explainer: Option<&'a LoadedExplainer>,
    pub skip_explainer_index: bool,
}

pub fn choose_index_file(
    env: &RepoEnv,
    tree: &WorkingTree,
    opts: ChooseOptions<'_>,
) -> CliResult<String> {
    if let Some(option) = &env.index_option {
        return resolve_option(env, option);
    }
    let watched = read_watch_state(&env.root)?;
    if let Some(watched) = &watched {
        if let (true, Some(index)) = (watched.state != WatchPhase::Stopped, &watched.index) {
            return resolve_option(env, &index.path);
        }
    }
    if let Some(explainer) = opts.explainer.filter(|_| !opts.skip_explainer_index) {
        let path = explainer
            .explainer
            .0
            .get("index")
            .and_then(|index| index.get("path"))
            .and_then(Value::as_str);
        if let Some(path) = path.filter(|path| !path.is_empty()) {
            let abs = resolve(&env.root, path);
            if is_file(&abs) {
                return Ok(abs);
            }
        }
    }
    let mut candidates = list_index_files(&env.root);
    if candidates.is_empty() {
        return Err(CliError::new(format!(
            "no symbol index found in {}. Run `xpl index` first (from the repository root, or pass --root <dir>).",
            join(&[&env.root, EXPLAINER_DIR])
        )));
    }
    if candidates.len() == 1 {
        return Ok(candidates.remove(0).abs);
    }
    let current = tree.commit()?;
    let at = candidates
        .iter()
        .position(|candidate| candidate.commit == current)
        .unwrap_or(0);
    Ok(candidates.remove(at).abs)
}

/// How an index differs from the working tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staleness {
    /// `index X (path) does not match the working tree (Y): 2 changed (a, b)`.
    pub head: String,
    /// The warning commands print: `head`, what it means and what to run.
    pub message: String,
}

/// Why the index does not match the working tree, or `None` when it does.
pub fn staleness_of(
    env: &RepoEnv,
    tree: &WorkingTree,
    index: &SymbolIndex,
    index_file: &str,
    explainer: Option<&LoadedExplainer>,
) -> CliResult<Option<Staleness>> {
    let watched = read_watch_state(&env.root)?;
    if let Some(watched) = watched.filter(|watched| {
        watched.state != WatchPhase::Stopped
            && watched.index.as_ref().map(|index| index.path.as_str())
                == Some(display_path(&env.root, index_file).as_str())
    }) {
        let mut reason = if watched.stale {
            Some(format!(
                "watch {}{}",
                watched.state,
                match watched.error.as_deref().filter(|error| !error.is_empty()) {
                    Some(error) => format!(": {error}"),
                    None => String::new(),
                }
            ))
        } else if watched.precise.is_none() {
            Some("watch record lacks provider selection; restart the watched service".to_string())
        } else {
            None
        };
        if reason.is_none() && watched.index_digest != index_digest(index) {
            reason = Some("watched index was replaced outside its checked publication".to_string());
        }
        if reason.is_none() {
            let fingerprint = || -> CliResult<String> {
                let input_paths = scip_input_paths(watched.scip.as_deref())?;
                let providers = match watched.scip.as_deref().filter(|scip| !scip.is_empty()) {
                    Some(scip) => Some(scip_providers(scip)?),
                    None => None,
                };
                let inputs = capture_index_inputs(CaptureOptions {
                    root: &env.root,
                    git_options: None,
                    input_paths: &input_paths,
                    precise: watched.precise.map(|precise| precise.as_str()),
                    providers,
                })?;
                Ok(inputs.fingerprint)
            };
            match fingerprint() {
                Ok(fingerprint) => {
                    if Some(&fingerprint) != watched.fingerprint.as_ref() {
                        reason = Some(
                            "source or discovery/provider configuration changed since the watched snapshot"
                                .to_string(),
                        );
                    }
                }
                Err(error) => reason = Some(error.message.clone()),
            }
        }
        // `if (reason)`: an empty message is no reason
        if let Some(reason) = reason.filter(|reason| !reason.is_empty()) {
            let head = format!(
                "index {} ({}) is out of date: {reason}",
                index.commit,
                display_path(&env.root, index_file)
            );
            return Ok(Some(Staleness {
                message: format!(
                    "{head}. Waiting for a checked watch build; stop the service to use manual indexing."
                ),
                head,
            }));
        }
    }
    // A commit label is not evidence of identical source or line positions (including legacy indexes).
    let hashes = tree.file_hashes()?;
    let mut changed: Vec<&str> = Vec::new();
    let mut removed: Vec<&str> = Vec::new();
    let mut known: HashSet<&str> = HashSet::new();
    for file in &index.files {
        known.insert(&file.path);
        match hashes.get(&file.path) {
            None => removed.push(&file.path),
            Some(hash) if *hash != file.hash => changed.push(&file.path),
            Some(_) => {}
        }
    }
    let mut added: Vec<&str> = hashes
        .keys()
        .map(String::as_str)
        .filter(|path| !known.contains(path))
        .collect();
    added.sort_by(|a, b| cmp(a, b));
    if changed.len() + removed.len() + added.len() == 0 {
        return Ok(None);
    }

    // only the message names the tree's commit id (a git status: not worth it on a matching index)
    let current = tree.commit()?;
    let mut parts: Vec<String> = Vec::new();
    if !changed.is_empty() {
        parts.push(format!(
            "{} changed ({})",
            changed.len(),
            list_text(&changed, 3)
        ));
    }
    if !added.is_empty() {
        parts.push(format!("{} new ({})", added.len(), list_text(&added, 3)));
    }
    if !removed.is_empty() {
        parts.push(format!(
            "{} deleted ({})",
            removed.len(),
            list_text(&removed, 3)
        ));
    }
    let head = format!(
        "index {} ({}) does not match the working tree ({current}): {}",
        index.commit,
        display_path(&env.root, index_file),
        parts.join(", ")
    );
    let newer = list_index_files(&env.root)
        .into_iter()
        .find(|candidate| candidate.commit == current && candidate.abs != index_file);
    // with an index of the current tree at hand, `xpl index` is not the step to take
    let mut message = match &newer {
        Some(newer) => format!(
            "{head}. Line numbers and offsets may be off. An index of the current tree exists ({}){}",
            display_path(&env.root, &newer.abs),
            match explainer {
                Some(explainer) => format!(
                    ": run `xpl resolve {} --write` to move the guide to it",
                    explainer.name
                ),
                None => ": pass it with --index".to_string(),
            }
        ),
        None => format!("{head}. Line numbers and offsets may be off; run `xpl index`"),
    };
    if let (None, Some(explainer)) = (&newer, explainer) {
        message.push_str(&format!(", then `xpl resolve {} --write`", explainer.name));
    }
    Ok(Some(Staleness {
        head,
        message: format!("{message}."),
    }))
}

pub fn open_workspace(env: &RepoEnv, opts: OpenOptions<'_>) -> CliResult<Workspace> {
    let tree = opts
        .tree
        .clone()
        .unwrap_or_else(|| Rc::new(WorkingTree::new(&env.root)));
    let index_file = choose_index_file(
        env,
        &tree,
        ChooseOptions {
            explainer: opts.explainer,
            skip_explainer_index: opts.skip_explainer_index,
        },
    )?;
    let model = load_index_file(&index_file)?;
    // XPL_SKIP_STALE_CHECK=1: skip hashing the working tree (it costs about a second per 5000 files).
    let mut stale = None;
    if opts.require_fresh_index
        || (!opts.skip_freshness_check && !env_flag(env.env.get("XPL_SKIP_STALE_CHECK")))
    {
        stale = staleness_of(env, &tree, model.index(), &index_file, opts.explainer)?;
        if let Some(stale) = stale.as_ref().filter(|_| !opts.defer_stale_warning) {
            env.warn(&stale.message);
        }
    }
    Ok(Workspace {
        env: env.clone(),
        root: env.root.clone(),
        index_rel: display_path(&env.root, &index_file),
        index_file,
        model,
        tree,
        stale,
    })
}

// ─── Explainer files ────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedExplainer {
    /// Absolute path of the file.
    pub abs: String,
    /// Display path (root-relative when inside the root).
    pub rel: String,
    /// File name without `.explainer.json`.
    pub name: String,
    pub explainer: Explainer,
}

pub fn explainer_name(path: &str) -> String {
    let base = basename(path);
    match base.strip_suffix(EXPLAINER_SUFFIX) {
        Some(name) => name.to_string(),
        None => base.strip_suffix(".json").unwrap_or(base).to_string(),
    }
}

fn list_explainer_paths(root: &str) -> CliResult<Vec<String>> {
    let dir = join(&[root, EXPLAINER_DIR]);
    let cannot = |message: &str| CliError::new(format!("cannot list repository guides: {message}"));
    if let Err(error) = std::fs::symlink_metadata(&dir) {
        let error = fs_error(&error, "lstat", &dir);
        if error.code == "ENOENT" {
            return Ok(Vec::new());
        }
        return Err(cannot(&error.message));
    }
    let canonical_root = realpath(root).map_err(|error| cannot(&error.message))?;
    let canonical_dir = realpath(&dir).map_err(|error| cannot(&error.message))?;
    if canonical_dir != canonical_root
        && !canonical_dir.starts_with(&format!("{canonical_root}{SEP}"))
    {
        return Err(cannot("guide directory leaves its repository"));
    }
    let entries = std::fs::read_dir(&dir)
        .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
        .map_err(|error| cannot(&fs_error(&error, "scandir", &dir).message))?;
    let mut names: Vec<String> = entries
        .iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(EXPLAINER_SUFFIX))
        .collect();
    names.sort_by(|a, b| cmp(a, b));
    Ok(names.iter().map(|name| join(&[&dir, name])).collect())
}

pub fn list_explainer_names(root: &str) -> CliResult<Vec<String>> {
    Ok(list_explainer_paths(root)?
        .iter()
        .map(|path| explainer_name(path))
        .collect())
}

/// `demo`, `demo.explainer.json`, `.explainer/demo.explainer.json` or any path to the file.
pub fn resolve_explainer_path(env: &RepoEnv, arg: &str) -> CliResult<String> {
    let path_like = arg.contains('/') || arg.contains('\\') || arg.ends_with(".json");
    let mut candidates: Vec<String> = Vec::new();
    if path_like {
        candidates.push(resolve(&env.cwd, arg));
        candidates.push(resolve(&env.root, arg));
    }
    let file = if arg.ends_with(EXPLAINER_SUFFIX) {
        arg.to_string()
    } else {
        format!("{arg}{EXPLAINER_SUFFIX}")
    };
    if !path_like || !arg.contains('/') {
        candidates.push(join(&[&env.root, EXPLAINER_DIR, &file]));
    }
    for candidate in &candidates {
        if is_file(candidate) {
            return Ok(candidate.clone());
        }
    }
    let existing = list_explainer_names(&env.root)?;
    let looked: Vec<String> = candidates
        .iter()
        .map(|candidate| display_path(&env.root, candidate))
        .collect();
    Err(CliError::new(format!(
        "no guide \"{arg}\" (looked for {}). {}",
        looked.join(", "),
        if existing.is_empty() {
            format!("There are none yet; create one with `xpl new {arg}`.")
        } else {
            format!("Guides here: {}.", existing.join(", "))
        }
    )))
}

pub fn read_explainer_file(abs: &str) -> CliResult<Explainer> {
    let data = parse_json(&read_text_file(abs, "explainer")?, abs)?;
    Explainer::from_value(data).map_err(|_| {
        CliError::new(format!(
            "{abs} does not contain a JSON object (expected a guide)"
        ))
    })
}

pub fn load_explainer(env: &RepoEnv, arg: &str) -> CliResult<LoadedExplainer> {
    let abs = resolve_explainer_path(env, arg)?;
    Ok(LoadedExplainer {
        rel: display_path(&env.root, &abs),
        name: explainer_name(&abs),
        explainer: read_explainer_file(&abs)?,
        abs,
    })
}

/// Read commands may use the sole repository guide; writes still call `load_explainer` with a name.
pub fn load_read_explainer(
    ctx: &Ctx,
    arg: Option<&str>,
    command: &str,
) -> CliResult<LoadedExplainer> {
    match arg {
        Some(arg) => load_explainer(ctx, arg),
        None => load_explainer(ctx, &only_explainer_name(ctx, command)?),
    }
}

/// The name of the repository's only explainer, reported on stderr; a usage error when there are none or several.
pub fn only_explainer_name(ctx: &Ctx, command: &str) -> CliResult<String> {
    let mut names = list_explainer_names(&ctx.root)?;
    if names.is_empty() {
        return Err(CliError::usage(
            "no guides found; create one with `xpl new <name>`",
        ));
    }
    if names.len() > 1 {
        return Err(CliError::usage(format!(
            "supply a guide name for xpl {command}; guides here: {}",
            names.join(", ")
        )));
    }
    ctx.io.err(&format!("using {}", names[0]));
    Ok(names.remove(0))
}

/// One entry of [`load_repository_guides`]: `{ name, loaded }` or `{ name, error }`.
#[derive(Clone, Debug, PartialEq)]
pub struct RepositoryGuide {
    pub name: String,
    /// `Err` is the message of what went wrong with this file.
    pub loaded: Result<LoadedExplainer, String>,
}

/// Load the discovered files for catalog and evidence readers; neither metadata nor an index gates loading.
pub fn load_repository_guides(env: &RepoEnv) -> CliResult<Vec<RepositoryGuide>> {
    Ok(list_explainer_paths(&env.root)?
        .into_iter()
        .map(|abs| {
            let name = explainer_name(&abs);
            let load = || -> Result<LoadedExplainer, String> {
                let canonical = realpath(&abs).map_err(|error| error.message)?;
                let real_root = realpath(&env.root).map_err(|error| error.message)?;
                if !canonical.starts_with(&format!("{real_root}{SEP}")) {
                    return Err("guide path leaves its repository".to_string());
                }
                Ok(LoadedExplainer {
                    rel: display_path(&env.root, &abs),
                    name: name.clone(),
                    explainer: read_explainer_file(&canonical)
                        .map_err(|error| error.message.clone())?,
                    abs: abs.clone(),
                })
            };
            RepositoryGuide {
                loaded: load(),
                name,
            }
        })
        .collect())
}
