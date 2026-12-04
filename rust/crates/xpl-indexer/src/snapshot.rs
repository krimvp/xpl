//! Port of `packages/indexer/src/snapshot.ts`.
//!
//! Source and local configuration captured for a watched build. Recheck revision before publishing.
//!
//! Rust: TypeScript keeps what `indexInputsChanged` compares against in a `WeakMap` keyed by the snapshot;
//! here the snapshot holds it in a private field. A snapshot built by hand has none, and `index_inputs_changed`
//! answers `true` for it, as TypeScript does for an object it never saw.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, Mutex, PoisonError};

use indexmap::IndexMap;
use sha2::{Digest, Sha256};
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_trim, json_stringify};
use xpl_core::Error;

use crate::build::{build_index, BuildIndexOptions};
use crate::commit::{work_tree_status, StatusFileCache};
use crate::files::{
    detect_git, discover_files, node_fs_error, read_utf8, run_git, DiscoverOptions, GitOptions,
};
use crate::languages::types::RepoView;
use crate::providers::{index_providers, IndexProvider, ProviderMode, ProviderSource};
use crate::repo::SourceRepoView;
use crate::scip::node::path;
use crate::scip::resolvers::ScipConfigurationError;

#[derive(Clone, Debug)]
pub struct IndexInputs {
    pub root: String,
    /// Captured clean HEAD label; absent means derive the id from captured files, never live staging.
    pub clean_head: Option<String>,
    pub sources: Vec<ProviderSource>,
    /// Includes ignored local configuration; missing paths read as `None`.
    pub texts: IndexMap<String, String>,
    /// Content/discovery/HEAD identity: touching a file alone does not start a build.
    pub fingerprint: String,
    /// Includes ctime/mtime/inode, so a changed-and-restored input supersedes a running build.
    pub revision: String,
    observation: Option<Arc<Observation>>,
}

impl IndexInputs {
    /// A snapshot made by hand (tests, a caller that froze its own inputs): `index_inputs_changed` always
    /// answers `true` for it.
    pub fn new(
        root: String,
        clean_head: Option<String>,
        sources: Vec<ProviderSource>,
        texts: IndexMap<String, String>,
        fingerprint: String,
        revision: String,
    ) -> IndexInputs {
        IndexInputs {
            root,
            clean_head,
            sources,
            texts,
            fingerprint,
            revision,
            observation: None,
        }
    }
}

/// What `capture_index_inputs` saw, for `index_inputs_changed`.
#[derive(Debug)]
struct Observation {
    root: String,
    paths: Vec<String>,
    git_options: Option<GitOptions>,
    signature: String,
    status_files: Mutex<StatusFileCache>,
}

/// Options of `capture_index_inputs`.
#[derive(Default)]
pub struct CaptureOptions<'a> {
    pub root: &'a str,
    pub git_options: Option<GitOptions>,
    /// Supplied provider artifact and manifest paths, including ignored or external files.
    pub input_paths: &'a [String],
    /// Match the subsequent build's selection, but run only pure configuration readers. Default "off".
    pub precise: Option<&'a str>,
    pub providers: Option<Vec<Arc<dyn IndexProvider>>>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `${dev}:${ino}:${size}:${mtimeNs}:${ctimeNs}` of a `stat` with `bigint: true`.
fn signature(s: &fs::Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        s.dev(),
        s.ino(),
        s.size(),
        i128::from(s.mtime()) * 1_000_000_000 + i128::from(s.mtime_nsec()),
        i128::from(s.ctime()) * 1_000_000_000 + i128::from(s.ctime_nsec()),
    )
}

fn not_found(error: &io::Error) -> bool {
    error.raw_os_error() == Some(2)
}

/// An error of the capture: a file operation that failed (with Node's `code`), or one of its own.
struct CaptureError {
    enoent: bool,
    error: Error,
}

impl CaptureError {
    fn fs(error: &io::Error, syscall: &str, path: &str) -> CaptureError {
        CaptureError {
            enoent: not_found(error),
            error: Error::new(node_fs_error(error, syscall, path)),
        }
    }

    fn own(message: String) -> CaptureError {
        CaptureError {
            enoent: false,
            error: Error::new(message),
        }
    }
}

/// What the recording reader of `capture_index_inputs` keeps.
struct Recording {
    paths: IndexMap<String, Option<String>>,
    values: IndexMap<String, (String, String)>,
    texts: IndexMap<String, String>,
    attempted: HashSet<String>,
    configuration_error: Option<Error>,
}

pub fn capture_index_inputs(options: CaptureOptions<'_>) -> Result<IndexInputs, Error> {
    let root = path::resolve(&[options.root]);
    let git_options = options.git_options.clone();
    let git = detect_git(&root, git_options.as_ref());
    let discovery = discover_files(
        &root,
        &DiscoverOptions {
            git: Some(git.clone()),
            git_options: git_options.clone(),
            ..DiscoverOptions::default()
        },
    )?;
    if !discovery.warnings.is_empty() {
        return Err(Error::new(discovery.warnings.join("; ")));
    }
    let mut paths: IndexMap<String, Option<String>> = discovery
        .files
        .iter()
        .map(|f| (f.abs.clone(), Some(f.path.clone())))
        .collect();
    let default_options = GitOptions::default();
    let run = |args: &[&str]| {
        run_git(
            &root,
            args,
            git_options.as_ref().unwrap_or(&default_options),
        )
    };
    // Parent ignore rules and git's local/global exclusions affect discovery without being indexed.
    if git.is_some() {
        let mut dir = root.clone();
        loop {
            paths.insert(
                path::join(&[&dir, ".gitignore"]),
                (dir == root).then(|| ".gitignore".to_string()),
            );
            let parent = path::dirname(&dir);
            if parent == dir {
                break;
            }
            dir = parent;
        }
        if let Some(exclude) =
            run(&["rev-parse", "--git-path", "info/exclude"]).filter(|e| !e.is_empty())
        {
            paths.insert(path::resolve(&[&root, js_trim(&exclude)]), None);
        }
        let global_exclude =
            run(&["config", "--path", "--get", "core.excludesFile"]).filter(|e| !e.is_empty());
        let global = match global_exclude {
            Some(file) => path::resolve(&[&root, js_trim(&file)]),
            None => {
                let config = match std::env::var("XDG_CONFIG_HOME") {
                    Ok(config) => config,
                    Err(_) => path::join(&[&std::env::var("HOME").unwrap_or_default(), ".config"]),
                };
                path::join(&[&config, "git", "ignore"])
            }
        };
        paths.insert(global, None);
    }
    for input in options.input_paths {
        let abs = path::resolve(&[input]);
        paths.entry(abs).or_insert(None);
    }
    let discovered: HashSet<&str> = discovery.files.iter().map(|f| f.abs.as_str()).collect();
    let mut values: IndexMap<String, (String, String)> = IndexMap::new();
    let mut texts: IndexMap<String, String> = IndexMap::new();
    let mut ordered: Vec<(String, Option<String>)> = paths.clone().into_iter().collect();
    ordered.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    for (abs, rel) in ordered {
        let read = (|| -> Result<(Vec<u8>, String), CaptureError> {
            let before = fs::metadata(&abs).map_err(|e| CaptureError::fs(&e, "stat", &abs))?;
            if !before.is_file() {
                return Err(CaptureError::own(format!(
                    "index input is not a file: {abs}"
                )));
            }
            let bytes = fs::read(&abs).map_err(|e| CaptureError::fs(&e, "open", &abs))?;
            let after = fs::metadata(&abs).map_err(|e| CaptureError::fs(&e, "stat", &abs))?;
            if signature(&before) != signature(&after) {
                return Err(CaptureError::own(format!(
                    "index input changed during capture: {abs}"
                )));
            }
            Ok((bytes, signature(&after)))
        })();
        let (bytes, version) = match read {
            Ok((bytes, version)) => (Some(bytes), version),
            Err(error) if !error.enoent => return Err(error.error),
            Err(_) => {
                if discovered.contains(abs.as_str()) {
                    return Err(Error::new(format!(
                        "source disappeared during capture: {abs}"
                    )));
                }
                (None, "missing".to_string())
            }
        };
        if let (Some(bytes), Some(rel)) = (&bytes, &rel) {
            texts.insert(rel.clone(), read_utf8(bytes));
        }
        let digest = bytes.as_deref().map_or("missing".to_string(), sha256_hex);
        values.insert(abs, (digest, version));
    }
    let sources: Vec<ProviderSource> = discovery
        .files
        .iter()
        .map(|f| ProviderSource {
            path: f.path.clone(),
            language: f.language,
            text: texts.get(&f.path).cloned().unwrap_or_default(),
        })
        .collect();
    // Run the real resolver with a recording reader. Capture successful and missing reads alike,
    // so config chains of any filename and future pack readers have the same frozen view as a clean build.
    let recording = Mutex::new(Recording {
        paths,
        values,
        texts,
        attempted: HashSet::new(),
        configuration_error: None,
    });
    let get_text = |path: &str| -> Option<String> {
        let mut state = recording.lock().unwrap_or_else(PoisonError::into_inner);
        if state.texts.contains_key(path) || state.attempted.contains(path) {
            return state.texts.get(path).cloned();
        }
        state.attempted.insert(path.to_string());
        let abs = path::resolve(&[&root, path]);
        let mut bytes: Option<Vec<u8>> = None;
        let mut version = "missing".to_string();
        let read = (|| -> Result<(), CaptureError> {
            let before = fs::metadata(&abs).map_err(|e| CaptureError::fs(&e, "stat", &abs))?;
            // A directory is an absent config candidate too; replacing it with a file changes priority.
            if before.is_file() {
                bytes = Some(fs::read(&abs).map_err(|e| CaptureError::fs(&e, "open", &abs))?);
            }
            let after = fs::metadata(&abs).map_err(|e| CaptureError::fs(&e, "stat", &abs))?;
            if signature(&before) != signature(&after) {
                return Err(CaptureError::own(format!(
                    "configuration changed during capture: {abs}"
                )));
            }
            version = signature(&after);
            Ok(())
        })();
        if let Err(error) = read {
            if !error.enoent {
                state.configuration_error = Some(error.error);
            }
        }
        state.paths.insert(abs.clone(), Some(path.to_string()));
        let digest = match &bytes {
            Some(bytes) => sha256_hex(bytes),
            None if version == "missing" => "missing".to_string(),
            None => "not-file".to_string(),
        };
        state.values.insert(abs, (digest, version));
        if let Some(bytes) = &bytes {
            state.texts.insert(path.to_string(), read_utf8(bytes));
        }
        state.texts.get(path).cloned()
    };
    let frozen = IndexInputs::new(
        root.clone(),
        None,
        sources.clone(),
        IndexMap::new(),
        String::new(),
        String::new(),
    );
    build_index(BuildIndexOptions {
        precise: Some("off"),
        git_options: git_options.clone(),
        get_text: Some(&get_text),
        snapshot: Some(&frozen),
        ..BuildIndexOptions::new(&root)
    })?;
    let source_paths: Vec<String> = sources.iter().map(|s| s.path.clone()).collect();
    let repo = SourceRepoView::new(&root, &source_paths, Some(Box::new(get_text)));
    for provider in options.providers.unwrap_or_else(index_providers) {
        if provider.mode() != ProviderMode::Syntax && options.precise.unwrap_or("off") == "off" {
            continue;
        }
        for source in &sources {
            if provider.languages().contains(&source.language) {
                provider.read_configuration(&source.path, &repo);
                if let Some(error) = repo.cache().get::<ScipConfigurationError>() {
                    return Err(Error::new(error.0.clone()));
                }
            }
        }
    }
    drop(repo);
    let Recording {
        paths,
        values,
        texts,
        configuration_error,
        ..
    } = recording
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(error) = configuration_error {
        return Err(error);
    }
    let mut content = Sha256::new();
    let mut revision = Sha256::new();
    let listed: Vec<serde_json::Value> = discovery
        .files
        .iter()
        .map(|f| serde_json::json!([f.path, f.language.as_str()]))
        .collect();
    let discovered = json_stringify(&serde_json::Value::Array(listed));
    content.update(discovered.as_bytes());
    revision.update(discovered.as_bytes());
    let mut sorted: Vec<(&String, &(String, String))> = values.iter().collect();
    sorted.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    for (abs, (digest, version)) in sorted {
        content.update(format!("{abs}\0{digest}\n").as_bytes());
        revision.update(format!("{abs}\0{digest}\0{version}\n").as_bytes());
    }
    let _ = paths;
    let dependencies: Vec<String> = values.keys().cloned().collect();
    let mut status_files = StatusFileCache::new();
    let observation = observe_inputs(
        &root,
        &dependencies,
        git_options.as_ref(),
        &mut status_files,
    )?;
    for (abs, (_, version)) in &values {
        if observation.versions.get(abs) != Some(version) {
            return Err(Error::new(format!(
                "index input changed during capture: {abs}"
            )));
        }
    }
    content.update(observation.git_state.as_bytes());
    revision.update(observation.git_state.as_bytes());
    let clean_head = match (&git, observation.clean, &observation.head) {
        (Some(git), true, Some(head)) if git.at_toplevel => {
            Some(head.chars().take(7).collect::<String>().to_lowercase())
        }
        _ => None,
    };
    Ok(IndexInputs {
        root: root.clone(),
        clean_head,
        sources,
        texts,
        fingerprint: hex(content.finalize().as_slice()),
        revision: hex(revision.finalize().as_slice()),
        observation: Some(Arc::new(Observation {
            root,
            paths: dependencies,
            git_options,
            signature: observation.signature,
            status_files: Mutex::new(status_files),
        })),
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Metadata only: no source/configuration bytes are read on an unchanged idle poll.
pub fn index_inputs_changed(snapshot: &IndexInputs) -> Result<bool, Error> {
    let Some(previous) = &snapshot.observation else {
        return Ok(true);
    };
    let mut status_files = previous
        .status_files
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let observed = observe_inputs(
        &previous.root,
        &previous.paths,
        previous.git_options.as_ref(),
        &mut status_files,
    )?;
    Ok(observed.signature != previous.signature)
}

struct Observed {
    versions: IndexMap<String, String>,
    git_state: String,
    signature: String,
    clean: bool,
    head: Option<String>,
}

fn observe_inputs(
    root: &str,
    dependencies: &[String],
    git_options: Option<&GitOptions>,
    status_files: &mut StatusFileCache,
) -> Result<Observed, Error> {
    let git = detect_git(root, git_options);
    let discovery = discover_files(
        root,
        &DiscoverOptions {
            git: Some(git.clone()),
            git_options: git_options.cloned(),
            content: false,
            ..DiscoverOptions::default()
        },
    )?;
    if !discovery.warnings.is_empty() {
        return Err(Error::new(discovery.warnings.join("; ")));
    }
    let mut paths: Vec<String> = discovery
        .files
        .iter()
        .map(|f| f.abs.clone())
        .chain(dependencies.iter().cloned())
        .collect::<indexmap::IndexSet<String>>()
        .into_iter()
        .collect();
    paths.sort_by(|a, b| cmp(a, b));
    let mut versions: IndexMap<String, String> = IndexMap::new();
    for path in &paths {
        let version = match fs::metadata(path) {
            Ok(s) => signature(&s),
            Err(error) if not_found(&error) => "missing".to_string(),
            Err(error) => return Err(Error::new(node_fs_error(&error, "stat", path))),
        };
        versions.insert(path.clone(), version);
    }
    let default_options = GitOptions::default();
    let options = git_options.unwrap_or(&default_options);
    let (head, config, status) = match &git {
        Some(_) => (
            run_git(root, &["rev-parse", "HEAD"], options),
            run_git(root, &["config", "--list", "--show-origin", "-z"], options),
            work_tree_status(root, git_options, Some(status_files))?,
        ),
        None => (
            Some("no-git".to_string()),
            Some(String::new()),
            Some(String::new()),
        ),
    };
    let cleanliness = match &status {
        None => "unavailable",
        Some(status) if js_trim(status).is_empty() => "clean",
        Some(_) => "dirty",
    };
    let git_state = format!(
        "{}\0{}\0{cleanliness}",
        head.as_deref().unwrap_or("unborn"),
        config.as_deref().unwrap_or("")
    );
    let mut hash = Sha256::new();
    hash.update(git_state.as_bytes());
    for path in &paths {
        hash.update(format!("{path}\0{}\n", versions[path]).as_bytes());
    }
    let clean = status.as_deref().is_some_and(|s| js_trim(s).is_empty());
    let parsed_head = head.as_deref().map(js_trim);
    let head = parsed_head
        .filter(|h| h.len() >= 7 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string);
    Ok(Observed {
        versions,
        git_state,
        signature: hex(hash.finalize().as_slice()),
        clean,
        head,
    })
}
