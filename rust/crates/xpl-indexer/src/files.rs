//! File discovery (ARCHITECTURE.md §3, "Files").
//!
//! `git ls-files --cached --others --exclude-standard` when the root is inside a git work tree (restricted
//! to the root's subtree, paths made root-relative), otherwise a directory walk that skips well-known build
//! and dependency directories and dot-directories. Binary files, files over 1 MB and lockfiles are dropped.
//! Everything else is a file of the index; unknown extensions are language "text".
//!
//! Deliberate refinements of §3, all in the direction of "never index generated or foreign content":
//! `.explainer/` is excluded in git mode too (it holds our own index and explainers, which would otherwise
//! feed back into the working-tree commit id); `node_modules` is excluded in git mode (an untracked,
//! un-ignored one would swamp the index); `pnpm-lock.yaml` and `npm-shrinkwrap.json` count as lockfiles.
//!
//! Rust only, and used by the modules around this one: [`read_utf8`] (how every source file becomes text),
//! [`node_join`] (`path.join`) and [`node_fs_error`] (the message Node gives a failed file operation).
//! PORTING.md, Decisions 11 and 12.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_trim, utf16_slice};
use xpl_core::{string_enum, Error, ExclusionReason, FileLanguage, FilePath, EXCLUSION_REASONS};

use crate::abort::{throw_if_aborted, AbortSignal};

/// Files larger than this are not indexed (`changeOmissions` in core tells readers "1 MB").
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// How much of a file is inspected for NUL bytes.
pub const BINARY_SNIFF_BYTES: usize = 8192;

/// Directory names the non-git walk never enters (dot-directories are skipped as well).
pub const WALK_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "dist",
    "build",
    "out",
    "vendor",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    ".explainer",
];

/// Every value `IndexedFile.language` can take.
pub const FILE_LANGUAGES: &[FileLanguage] = &[
    FileLanguage::Typescript,
    FileLanguage::Tsx,
    FileLanguage::Javascript,
    FileLanguage::Python,
    FileLanguage::Go,
    FileLanguage::Java,
    FileLanguage::Rust,
    FileLanguage::Ruby,
    FileLanguage::Php,
    FileLanguage::Yaml,
    FileLanguage::Json,
    FileLanguage::Toml,
    FileLanguage::Text,
];

fn extension_language(extension: &str) -> Option<FileLanguage> {
    Some(match extension {
        ".ts" | ".mts" | ".cts" => FileLanguage::Typescript,
        ".tsx" => FileLanguage::Tsx,
        ".js" | ".mjs" | ".cjs" | ".jsx" => FileLanguage::Javascript,
        ".py" | ".pyi" => FileLanguage::Python,
        ".go" => FileLanguage::Go,
        ".java" => FileLanguage::Java,
        ".rs" => FileLanguage::Rust,
        ".rb" => FileLanguage::Ruby,
        ".php" => FileLanguage::Php,
        ".yaml" | ".yml" => FileLanguage::Yaml,
        ".json" => FileLanguage::Json,
        ".toml" => FileLanguage::Toml,
        _ => return None,
    })
}

/// The part of `path` after its last `/`.
fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Language of a file by extension (case-insensitive); anything unknown is "text".
pub fn language_for_path(path: &str) -> FileLanguage {
    let base = base_name(path);
    let Some(dot) = base.rfind('.') else {
        return FileLanguage::Text;
    };
    extension_language(&base[dot..].to_lowercase()).unwrap_or(FileLanguage::Text)
}

/// `*-lock.json`, `*.lock`, `go.sum` (+ `pnpm-lock.yaml`, `npm-shrinkwrap.json`).
pub fn is_lockfile(path: &str) -> bool {
    let base = base_name(path);
    base.ends_with("-lock.json")
        || base.ends_with(".lock")
        || base == "go.sum"
        || base == "pnpm-lock.yaml"
        || base == "npm-shrinkwrap.json"
}

/// Where `root` sits inside a git work tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    /// Real path of the work tree's top-level directory.
    pub toplevel: String,
    /// Real path of the indexed root.
    pub root: String,
    /// True when the root is the top-level directory itself.
    pub at_toplevel: bool,
}

/// Optional process context for git reads in a caller-owned repository. Defaults retain normal git discovery.
#[derive(Clone, Debug, Default)]
pub struct GitOptions {
    pub signal: Option<AbortSignal>,
    /// The whole environment of the git process; `None` = the environment of this process.
    pub env: Option<Vec<(String, String)>>,
    /// Global git arguments, before the subcommand (for example --git-dir and --work-tree).
    pub args: Vec<String>,
}

/// TypeScript's `maxBuffer`: more output than this is a failure.
const MAX_GIT_OUTPUT_BYTES: usize = 512 * 1024 * 1024;

/// Run git in `cwd`; gives stdout, or `None` when git fails or is not installed.
pub fn run_git(cwd: &str, args: &[&str], options: &GitOptions) -> Option<String> {
    if options.signal.as_ref().is_some_and(AbortSignal::aborted) {
        return None;
    }
    let mut command = Command::new("git");
    command
        .args(&options.args)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if let Some(env) = &options.env {
        command.env_clear().envs(env.iter().map(|(k, v)| (k, v)));
    }
    // Never write the index lock just to answer a read-only question.
    command.env("GIT_OPTIONAL_LOCKS", "0");
    let output = command.output().ok()?;
    if !output.status.success() || output.stdout.len() > MAX_GIT_OUTPUT_BYTES {
        return None;
    }
    if options.signal.as_ref().is_some_and(AbortSignal::aborted) {
        return None;
    }
    Some(read_utf8(&output.stdout))
}

/// Detect whether `root` is inside a git work tree.
pub fn detect_git(root: &str, options: Option<&GitOptions>) -> Option<GitInfo> {
    let default = GitOptions::default();
    let out = run_git(
        root,
        &["rev-parse", "--is-inside-work-tree", "--show-toplevel"],
        options.unwrap_or(&default),
    )?;
    let mut lines = out.split('\n');
    let inside = lines.next()?;
    let toplevel = lines.next().filter(|line| !line.is_empty())?;
    if js_trim(inside) != "true" {
        return None;
    }
    let real_top = real_path(js_trim(toplevel))?;
    let real_root = real_path(root)?;
    Some(GitInfo {
        at_toplevel: real_top == real_root,
        toplevel: real_top,
        root: real_root,
    })
}

fn real_path(path: &str) -> Option<String> {
    Some(path_text(&fs::canonicalize(path).ok()?))
}

/// A file that passed every filter. `abs` is where to read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredFile {
    /// Root-relative POSIX path.
    pub path: FilePath,
    pub abs: String,
    pub language: FileLanguage,
    /// The text the content filters read (absent with `content: false`).
    pub text: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DiscoverOptions {
    pub signal: Option<AbortSignal>,
    /// False returns path candidates without reading/filtering content, for metadata polling.
    pub content: bool,
    /// Only files of these languages are returned.
    pub languages: Option<Vec<FileLanguage>>,
    /// Result of `detect_git(root)`: `Some(None)` = "not in a work tree, do not ask git"; `None` = detect it.
    pub git: Option<Option<GitInfo>>,
    pub git_options: Option<GitOptions>,
}

impl Default for DiscoverOptions {
    fn default() -> DiscoverOptions {
        DiscoverOptions {
            signal: None,
            content: true,
            languages: None,
            git: None,
            git_options: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovery {
    pub files: Vec<DiscoveredFile>,
    /// True when the file list came from git.
    pub used_git: bool,
    pub warnings: Vec<String>,
    pub exclusions: ExclusionReport,
}

string_enum! {
    /// `ExclusionReport.scope`.
    pub enum ExclusionScope {
        GitCandidates = "git candidates",
        WalkedFiles = "walked files",
        SnapshotUnavailable = "snapshot unavailable",
    }
}

/// One line of an `ExclusionReport`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExclusionCount {
    pub reason: ExclusionReason,
    pub count: i64,
    pub examples: Vec<String>,
}

/// Only enumerated candidates are counted; ignored files and skipped walk directories are unseen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExclusionReport {
    pub scope: ExclusionScope,
    pub reasons: Vec<ExclusionCount>,
}

/// Paths git lists for `root` (tracked + untracked, minus ignored), relative to `root`.
fn git_paths(root: &str, options: Option<&GitOptions>) -> Option<Vec<String>> {
    let default = GitOptions::default();
    let out = run_git(
        root,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
        options.unwrap_or(&default),
    )?;
    Some(
        out.split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// Every file below `root`, root-relative, skipping `WALK_SKIP_DIRS` and dot-directories.
fn walk_paths(
    root: &str,
    warnings: &mut Vec<String>,
    signal: Option<&AbortSignal>,
) -> Result<Vec<String>, Error> {
    /// One directory being read: its entries (name, is directory, is file), sorted by name as Node lists them.
    struct Visit {
        dir_abs: String,
        dir_rel: String,
        entries: std::vec::IntoIter<(String, bool, bool)>,
    }
    fn visit(dir_abs: String, dir_rel: String, warnings: &mut Vec<String>) -> Option<Visit> {
        let mut entries = Vec::new();
        let read = fs::read_dir(&dir_abs).and_then(|dir| {
            for entry in dir {
                let entry = entry?;
                let kind = entry.file_type()?;
                entries.push((
                    entry.file_name().to_string_lossy().into_owned(),
                    kind.is_dir(),
                    kind.is_file(),
                ));
            }
            Ok(())
        });
        if let Err(error) = read {
            let shown = if dir_rel.is_empty() { "." } else { &dir_rel };
            warnings.push(format!(
                "cannot read directory {shown}: {}",
                node_fs_error(&error, "scandir", &dir_abs)
            ));
            return None;
        }
        entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        Some(Visit {
            dir_abs,
            dir_rel,
            entries: entries.into_iter(),
        })
    }

    let mut out = Vec::new();
    // A stack instead of recursion: directories can nest as deep as the file system lets them.
    let mut stack = Vec::new();
    throw_if_aborted(signal)?;
    stack.extend(visit(root.to_string(), String::new(), warnings));
    while let Some(top) = stack.last_mut() {
        let Some((name, is_dir, is_file)) = top.entries.next() else {
            stack.pop();
            continue;
        };
        throw_if_aborted(signal)?;
        let rel = if top.dir_rel.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", top.dir_rel)
        };
        if is_dir {
            if WALK_SKIP_DIRS.contains(&name.as_str()) || name.starts_with('.') {
                continue;
            }
            let abs = node_join(&top.dir_abs, &[&name]);
            throw_if_aborted(signal)?;
            stack.extend(visit(abs, rel, warnings));
        } else if is_file {
            out.push(rel);
        }
    }
    Ok(out)
}

/// Shared discovery and cleanliness exclusions; generated output cannot dirty an index.
pub fn is_index_input_path(path: &str) -> bool {
    path_exclusion(path).is_none()
}

/// `/<suffix>$/i` for an ASCII suffix: JavaScript's `i` flag never lets a non-ASCII character match an
/// ASCII one.
fn ends_with_ignore_ascii_case(text: &str, suffix: &str) -> bool {
    let (text, suffix) = (text.as_bytes(), suffix.as_bytes());
    text.len() >= suffix.len() && text[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// `/\.html?$/i`.
fn is_html_path(path: &str) -> bool {
    ends_with_ignore_ascii_case(path, ".html") || ends_with_ignore_ascii_case(path, ".htm")
}

fn path_exclusion(path: &str) -> Option<ExclusionReason> {
    let has_segment = |name: &str| path.split('/').any(|segment| segment == name);
    if has_segment(".explainer") {
        return Some(ExclusionReason::Generated);
    }
    if path.ends_with('/') || has_segment("node_modules") || has_segment(".git") {
        return Some(ExclusionReason::Dependency);
    }
    if is_lockfile(path) {
        return Some(ExclusionReason::Lockfile);
    }
    if ends_with_ignore_ascii_case(path, ".explainer.json")
        || ends_with_ignore_ascii_case(path, ".patch.json")
    {
        return Some(ExclusionReason::Generated);
    }
    None
}

/// Content eligibility shared with Git cleanliness. `None` retains unreadable/deleted changes.
pub fn is_index_input_file(abs: &str) -> Option<bool> {
    match read_candidate(abs) {
        Ok(_) => Some(true),
        Err(ExclusionReason::Unreadable) => None,
        Err(_) => Some(false),
    }
}

/// The page `xpl bundle` writes carries this: such a page is generated, not source.
const BUNDLE_MARK: &str =
    "<script id=\"xpl-data\" type=\"application/json\">{\"schema\":\"code-explainer/bundle@0\"";

/// Why discovery leaves out the file at `path` (relative to `root`, on disk), or `None` when it would index it:
/// the same rules as `discover_files`, for one file.
pub fn file_exclusion(root: &str, path: &str) -> Option<ExclusionReason> {
    if let Some(reason) = path_exclusion(path) {
        return Some(reason);
    }
    let parts: Vec<&str> = path.split('/').collect();
    read_candidate(&node_join(root, &parts)).err()
}

/// The same rules for a file's text that is not on disk (`git show <base>:<path>` of a deleted file): its path, its
/// size in UTF-8 bytes, a NUL byte in its first `BINARY_SNIFF_BYTES`, the mark of an exported page.
pub fn text_exclusion(path: &str, text: &str) -> Option<ExclusionReason> {
    if let Some(reason) = path_exclusion(path) {
        return Some(reason);
    }
    if text.len() as u64 > MAX_FILE_BYTES {
        return Some(ExclusionReason::Oversized);
    }
    // TypeScript looks at the first 8192 UTF-16 code units here, and at the first 8192 bytes of a file.
    if utf16_slice(text, 0, BINARY_SNIFF_BYTES).contains('\0') {
        return Some(ExclusionReason::Binary);
    }
    if is_html_path(path) && text.contains(BUNDLE_MARK) {
        return Some(ExclusionReason::Generated);
    }
    None
}

/// Why a candidate is not a text file within the limits, or its text. Cheap checks first (lstat, size), then
/// one whole read: a NUL in the first `BINARY_SNIFF_BYTES` is binary, an exported explainer page is generated.
/// Discovery keeps the text, so the build does not open the file a second time.
fn read_candidate(abs: &str) -> Result<String, ExclusionReason> {
    // deleted since git listed it, or unreadable
    let info = fs::symlink_metadata(abs).map_err(|_| ExclusionReason::Unreadable)?;
    if !info.is_file() {
        return Err(ExclusionReason::NonFile);
    }
    if info.len() > MAX_FILE_BYTES {
        return Err(ExclusionReason::Oversized);
    }
    let bytes = fs::read(abs).map_err(|_| ExclusionReason::Unreadable)?;
    if bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
        return Err(ExclusionReason::Binary);
    }
    let text = read_utf8(&bytes);
    if is_html_path(abs) && text.contains(BUNDLE_MARK) {
        return Err(ExclusionReason::Generated);
    }
    Ok(text)
}

/// The files of the index for `root`, sorted by path. Deleted-but-still-tracked files, directories
/// (submodules), symlinks, binaries, oversize files and lockfiles are excluded and reported.
pub fn discover_files(root: &str, options: &DiscoverOptions) -> Result<Discovery, Error> {
    let signal = options.signal.as_ref();
    throw_if_aborted(signal)?;
    let mut warnings = Vec::new();
    let git = match &options.git {
        Some(git) => git.clone(),
        None => detect_git(root, options.git_options.as_ref()),
    };
    let mut candidates = None;
    if git.is_some() {
        candidates = git_paths(root, options.git_options.as_ref());
    }
    let used_git = candidates.is_some();
    throw_if_aborted(signal)?;
    let mut candidates = match candidates {
        Some(candidates) => candidates,
        None => walk_paths(root, &mut warnings, signal)?,
    };
    let mut excluded: HashMap<ExclusionReason, (i64, Vec<String>)> = HashMap::new();
    fn record(
        excluded: &mut HashMap<ExclusionReason, (i64, Vec<String>)>,
        reason: ExclusionReason,
        path: &str,
    ) {
        let entry = excluded.entry(reason).or_default();
        entry.0 += 1;
        if entry.1.len() < 3 {
            entry.1.push(path.to_string());
        }
    }
    let exclusions = |excluded: &HashMap<ExclusionReason, (i64, Vec<String>)>| ExclusionReport {
        scope: if used_git {
            ExclusionScope::GitCandidates
        } else {
            ExclusionScope::WalkedFiles
        },
        reasons: EXCLUSION_REASONS
            .iter()
            .filter_map(|reason| {
                let (count, examples) = excluded.get(reason)?;
                Some(ExclusionCount {
                    reason: *reason,
                    count: *count,
                    examples: examples.clone(),
                })
            })
            .collect(),
    };

    let wanted: Option<HashSet<FileLanguage>> = options
        .languages
        .as_ref()
        .map(|languages| languages.iter().copied().collect());
    let mut selected: Vec<DiscoveredFile> = Vec::new();
    candidates.sort_by(|a, b| cmp(a, b));
    candidates.dedup();
    for path in candidates {
        let language = language_for_path(&path);
        if wanted
            .as_ref()
            .is_some_and(|wanted| !wanted.contains(&language))
        {
            continue;
        }
        if let Some(reason) = path_exclusion(&path) {
            // xpl's own folder (indexes, cache, guides) is not a candidate anybody left out: not reported
            if !path.starts_with(".explainer/") {
                record(&mut excluded, reason, &path);
            }
            continue;
        }
        let parts: Vec<&str> = path.split('/').collect();
        let abs = node_join(root, &parts);
        selected.push(DiscoveredFile {
            path,
            abs,
            language,
            text: None,
        });
    }

    if !options.content {
        selected.sort_by(|a, b| locale_compare(&a.path, &b.path));
        selected.dedup_by(|b, a| a.path == b.path);
        return Ok(Discovery {
            files: selected,
            used_git,
            warnings,
            exclusions: exclusions(&excluded),
        });
    }

    // Content filters (stat, read, NUL sniff). TypeScript reads 64 files at a time and asks the signal
    // between batches.
    let mut kept: Vec<DiscoveredFile> = Vec::new();
    const BATCH: usize = 64;
    for (i, mut file) in selected.into_iter().enumerate() {
        if i % BATCH == 0 {
            throw_if_aborted(signal)?;
        }
        match read_candidate(&file.abs) {
            Err(reason) => record(&mut excluded, reason, &file.path),
            Ok(text) => {
                file.text = Some(text);
                kept.push(file);
            }
        }
    }
    kept.sort_by(|a, b| cmp(&a.path, &b.path));
    // git can list the same path twice (merge conflicts); keep one.
    kept.dedup_by(|b, a| a.path == b.path);
    Ok(Discovery {
        files: kept,
        used_git,
        warnings,
        exclusions: exclusions(&excluded),
    })
}

/// A discovered file as UTF-8 text (a leading BOM is kept: columns must match the file on disk).
pub fn read_source(file: &DiscoveredFile) -> Result<String, Error> {
    match &file.text {
        Some(text) => Ok(text.clone()),
        None => match fs::read(&file.abs) {
            Ok(bytes) => Ok(read_utf8(&bytes)),
            Err(error) => Err(Error::new(node_fs_error(&error, "open", &file.abs))),
        },
    }
}

// ─── Rust only ──────────────────────────────────────────────────────────────────────────────────

/// Bytes as text, the way Node's `buffer.toString("utf8")` and `readFileSync(path, "utf8")` give it: every
/// maximal invalid sequence becomes one U+FFFD, and a leading BOM stays. Every source file, every git output
/// and every configuration file a pack reads goes through this function, so that columns and hashes are the
/// ones TypeScript computes (PORTING.md, Decisions 11; tests/golden.rs compares it with Node byte for byte).
pub fn read_utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `path.join(base, ...parts)` of Node on POSIX: empty parts are dropped, the rest is joined with `/` and
/// normalised (`.` and empty segments go, `..` takes a segment away).
pub fn node_join(base: &str, parts: &[&str]) -> String {
    let mut joined = String::new();
    for part in std::iter::once(base).chain(parts.iter().copied()) {
        if part.is_empty() {
            continue;
        }
        if !joined.is_empty() {
            joined.push('/');
        }
        joined.push_str(part);
    }
    posix_normalize(&joined)
}

/// `path.posix.normalize(path)`.
pub fn posix_normalize(path: &str) -> String {
    crate::scip::node::path::normalize(path)
}

/// The `errno` of a failed file operation.
#[cfg(unix)]
pub fn errno(error: &io::Error) -> Option<i32> {
    error.raw_os_error()
}

/// Windows reports its own error codes. The kind of the error gives the errno that Node reports for it
/// (libuv maps "access denied" to `EPERM`).
#[cfg(windows)]
pub fn errno(error: &io::Error) -> Option<i32> {
    match error.kind() {
        io::ErrorKind::NotFound => Some(2),
        io::ErrorKind::PermissionDenied => Some(1),
        io::ErrorKind::AlreadyExists => Some(17),
        io::ErrorKind::NotADirectory => Some(20),
        io::ErrorKind::IsADirectory => Some(21),
        _ => None,
    }
}

/// `${dev}:${ino}:${size}:${mtimeNs}:${ctimeNs}` of a `stat` with `bigint: true`. It changes when the file does.
#[cfg(unix)]
pub fn stat_version(s: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!(
        "{}:{}:{}:{}:{}",
        s.dev(),
        s.ino(),
        s.size(),
        i128::from(s.mtime()) * 1_000_000_000 + i128::from(s.mtime_nsec()),
        i128::from(s.ctime()) * 1_000_000_000 + i128::from(s.ctime_nsec()),
    )
}

/// Windows: std gives no inode and no change time, so the size, the last write and the creation time.
#[cfg(windows)]
pub fn stat_version(s: &fs::Metadata) -> String {
    use std::os::windows::fs::MetadataExt;
    format!(
        "{}:{}:{}",
        s.file_size(),
        s.last_write_time(),
        s.creation_time()
    )
}

/// The `message` of the error Node throws for a failed file operation:
/// `ENOENT: no such file or directory, open '/x/a.ts'`.
pub fn node_fs_error(error: &io::Error, syscall: &str, path: &str) -> String {
    let (code, text) = match errno(error) {
        Some(1) => ("EPERM", "operation not permitted"),
        Some(2) => ("ENOENT", "no such file or directory"),
        Some(5) => ("EIO", "i/o error"),
        Some(13) => ("EACCES", "permission denied"),
        Some(17) => ("EEXIST", "file already exists"),
        Some(20) => ("ENOTDIR", "not a directory"),
        Some(21) => ("EISDIR", "illegal operation on a directory"),
        Some(23) => ("ENFILE", "file table overflow"),
        Some(24) => ("EMFILE", "too many open files"),
        Some(36) => ("ENAMETOOLONG", "name too long"),
        Some(40) => ("ELOOP", "too many symbolic links encountered"),
        _ => return format!("{error}, {syscall} '{path}'"),
    };
    format!("{code}: {text}, {syscall} '{path}'")
}

/// A path as the `&str` the functions of this module take. Paths that are not UTF-8 lose the bytes that are not.
#[cfg(unix)]
pub fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Windows: with `/` between the parts, and without the `\\?\` that `canonicalize` puts before a drive.
#[cfg(windows)]
pub fn path_text(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .replace('\\', "/")
}
