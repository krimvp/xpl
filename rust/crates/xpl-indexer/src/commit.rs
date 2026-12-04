//! Port of `packages/indexer/src/commit.ts`.
//!
//! Commit id of an index (ARCHITECTURE.md §3, "Commit id").
//!
//! 1. An explicit `--commit` wins.
//! 2. Otherwise, if the indexed root is the git top-level and the work tree is clean: the first 7 characters
//!    of HEAD.
//! 3. Otherwise `wt-` + the first 10 hex characters of sha256 over the sorted `path\0hash\n` lines of the
//!    indexed files (`hash` = `IndexedFile.hash`). Deterministic, so fixtures living inside a bigger
//!    repository get a stable id.
//!
//! "Clean" uses discovery's path/content filters. Writing generated indexes, guides, patches or exports
//! must not turn a clean tree dirty, or the next watch poll would rebuild solely for its own output.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};
use xpl_core::util::{cmp, js_slice, js_trim};
use xpl_core::{Error, IndexedFile};

use crate::files::{
    is_index_input_file, is_index_input_path, node_fs_error, node_join, run_git, GitInfo,
    GitOptions,
};

/// Characters a commit id may contain: it becomes part of a file name (`index-<commit>.json`).
static COMMIT_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("a constant pattern"));

pub fn validate_commit_id(commit: &str) -> Result<&str, Error> {
    if !COMMIT_ID.is_match(commit) {
        return Err(Error::new(format!(
            "invalid commit id \"{commit}\": use letters, digits, \".\", \"_\" and \"-\" only (it is part of the index file name)"
        )));
    }
    Ok(commit)
}

/// Rust only: the two fields of a file that a commit id reads. TypeScript takes any `{ path, hash }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathHash<'a> {
    pub path: &'a str,
    pub hash: &'a str,
}

impl<'a> From<&'a IndexedFile> for PathHash<'a> {
    fn from(file: &'a IndexedFile) -> PathHash<'a> {
        PathHash {
            path: &file.path,
            hash: &file.hash,
        }
    }
}

/// `wt-` + first 10 hex of sha256 over the sorted `path\0hash\n` list.
pub fn working_tree_id(files: &[PathHash<'_>]) -> String {
    let mut sorted = files.to_vec();
    sorted.sort_by(|a, b| cmp(a.path, b.path));
    let mut hash = Sha256::new();
    for file in sorted {
        hash.update(file.path.as_bytes());
        hash.update(b"\0");
        hash.update(file.hash.as_bytes());
        hash.update(b"\n");
    }
    let mut out = String::from("wt-");
    for byte in &hash.finalize()[..5] {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Short (7 char) HEAD of the work tree at `cwd`, or `None` (no git, no commits).
pub fn short_head(cwd: &str, options: Option<&GitOptions>) -> Option<String> {
    let default = GitOptions::default();
    let out = run_git(cwd, &["rev-parse", "HEAD"], options.unwrap_or(&default))?;
    let head = js_trim(&out);
    if head.len() >= 7 && head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some(head[..7].to_ascii_lowercase())
    } else {
        None
    }
}

/// One file of a `StatusFileCache`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusFileEntry {
    pub version: String,
    pub eligible: Option<bool>,
}

/// Poll-owned eligibility cache: reuse content filters until a file's metadata changes.
pub type StatusFileCache = HashMap<String, StatusFileEntry>;

fn status_input(path: &str, cache: Option<&mut StatusFileCache>) -> Result<Option<bool>, Error> {
    let Some(cache) = cache else {
        return Ok(is_index_input_file(path));
    };
    let mut version = "missing".to_string();
    match fs::symlink_metadata(path) {
        Ok(s) => {
            version = format!(
                "{}:{}:{}:{}:{}",
                s.dev(),
                s.ino(),
                s.size(),
                i128::from(s.mtime()) * 1_000_000_000 + i128::from(s.mtime_nsec()),
                i128::from(s.ctime()) * 1_000_000_000 + i128::from(s.ctime_nsec()),
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new(node_fs_error(&error, "lstat", path))),
    }
    if let Some(previous) = cache.get(path) {
        if previous.version == version {
            return Ok(previous.eligible);
        }
    }
    let eligible = is_index_input_file(path);
    cache.insert(path.to_string(), StatusFileEntry { version, eligible });
    Ok(eligible)
}

/// The exact discovery/staging cleanliness input used by `resolve_commit_id`.
pub fn work_tree_status(
    cwd: &str,
    options: Option<&GitOptions>,
    mut cache: Option<&mut StatusFileCache>,
) -> Result<Option<String>, Error> {
    let default = GitOptions::default();
    let Some(output) = run_git(
        cwd,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
            "--",
            ".",
            ":(exclude).explainer",
        ],
        options.unwrap_or(&default),
    ) else {
        return Ok(None);
    };
    let records: Vec<&str> = output.split('\0').collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < records.len() {
        let record = records[i];
        i += 1;
        if record.is_empty() {
            continue;
        }
        let mut paths = vec![js_slice(record, 3, None)];
        // In -z output a rename/copy's destination precedes its original path.
        if js_slice(record, 0, Some(2)).contains(['R', 'C']) {
            // TypeScript fails on a rename record that is the last one; git never writes that.
            if let Some(original) = records.get(i) {
                paths.push(original);
            }
            i += 1;
        }
        for path in &paths {
            if is_index_input_path(path)
                && status_input(&node_join(cwd, &[path]), cache.as_deref_mut())? != Some(false)
            {
                kept.push(record);
                kept.extend(&paths[1..]);
                break;
            }
        }
    }
    Ok(Some(kept.join("\0")))
}

/// True when no discovery-eligible files differ from HEAD (no modified, staged or untracked files).
pub fn is_work_tree_clean(cwd: &str, options: Option<&GitOptions>) -> Result<bool, Error> {
    let out = work_tree_status(cwd, options, None)?;
    Ok(out.is_some_and(|out| js_trim(&out).is_empty()))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CommitIdOptions<'a> {
    /// Explicit id (`--commit`).
    pub commit: Option<&'a str>,
    /// Result of `detect_git(root)` (`None`: not in a work tree).
    pub git: Option<&'a GitInfo>,
    /// The indexed files, for the working-tree hash.
    pub files: &'a [PathHash<'a>],
    /// Root directory of the index.
    pub root: &'a str,
    pub git_options: Option<&'a GitOptions>,
}

pub fn resolve_commit_id(options: &CommitIdOptions<'_>) -> Result<String, Error> {
    if let Some(commit) = options.commit.filter(|commit| !commit.is_empty()) {
        return validate_commit_id(commit).map(str::to_string);
    }
    if options.git.is_some_and(|git| git.at_toplevel)
        && is_work_tree_clean(options.root, options.git_options)?
    {
        if let Some(head) = short_head(options.root, options.git_options) {
            return Ok(head);
        }
    }
    Ok(working_tree_id(options.files))
}
