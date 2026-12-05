//! Owned PR staging. Only this repository is fetched or checked out; input.json is published last.
//!
//! Rust: what TypeScript throws without catching (a Node file error of `realpath`, `lstat`, `mkdir`) is a
//! [`CliError::other`] with Node's message, so `xpl pr` prints it as TypeScript does. `verifyPrCheckout` hashes
//! blobs with SHA-1 for a repository of SHA-1 commits; the workspace has no SHA-1 crate, so [`sha1_hex`] is a
//! plain implementation here.

use std::fs;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::{
    analyze_change, ChangeAnalysis, ChangeRecord, ChangeStatus, IndexModel, LanguageInfo,
};
use xpl_indexer::providers::ProviderMode;
use xpl_indexer::{
    build_index, create_scip_providers, index_providers, write_index, BuildIndexOptions,
    IndexProvider, ScipOptions,
};

use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, fs_error, json_file, to_posix, working_tree_reader, FsError};
use crate::git::{compute_change, git_show_reader};
use crate::node_path::{basename, dirname, is_absolute, join, relative, resolve, SEP};
use crate::pr::{pr_git_options, pr_process, ResolvedPr};

/// `Source`: what a side of a changed file holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Source {
    Absent,
    Text { text: String },
    Unavailable { reason: String },
}

/// One entry of `PrInputManifest.sources`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSource {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub before: Source,
    pub after: Source,
}

/// `PrInputManifest.index.files[]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PrIndexFile {
    pub path: String,
    pub hash: String,
}

/// `PrInputManifest.index`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrInputIndex {
    pub path: String,
    pub commit: String,
    pub sha256: String,
    pub files: Vec<PrIndexFile>,
    pub languages: indexmap::IndexMap<String, LanguageInfo>,
}

/// CLI-only input contract for later creation and version sharing. Prepared is never a ready result.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrInputManifest {
    /// Always 1.
    pub schema_version: i64,
    /// Always `"github-pr-input"`.
    pub kind: String,
    pub prepared_at: String,
    pub pr: ResolvedPr,
    pub change: ChangeRecord,
    pub index: PrInputIndex,
    pub sources: Vec<PrSource>,
    pub analysis: ChangeAnalysis,
    pub warnings: Vec<String>,
}

/// What `preparePr` returns.
#[derive(Clone, Debug)]
pub struct PreparedPr {
    pub directory: String,
    pub repository: String,
    pub manifest_path: String,
    pub manifest: PrInputManifest,
}

const MARKER: &str = ".xpl-pr-owned.json";

fn within(root: &str, path: &str) -> bool {
    let rel = relative(root, path);
    rel.is_empty() || (!is_absolute(&rel) && rel != ".." && !rel.starts_with(&format!("..{SEP}")))
}

/// `await realpath(path)`: Node's error is thrown as it is.
fn real(path: &str) -> CliResult<String> {
    native_realpath(path).map_err(|error| CliError::other(error.message))
}

/// `realpath` of `node:fs/promises`: the system's `realpath(3)`, whose error names the whole path as given
/// (`fsutil::realpath` is `realpathSync`, whose error names the first part that is missing).
pub(crate) fn native_realpath(path: &str) -> Result<String, FsError> {
    std::fs::canonicalize(path)
        .map(|real| xpl_indexer::files::path_text(&real))
        .map_err(|error| fs_error(&error, "realpath", path))
}

/// Resolve existing ancestors before creating anything, so a symlink cannot bypass the outside-tree guard.
fn canonical(path: &str) -> CliResult<String> {
    match native_realpath(path) {
        Ok(real) => Ok(real),
        Err(error) if error.code != "ENOENT" => Err(CliError::other(error.message)),
        Err(error) => {
            let parent = dirname(path);
            if parent == path {
                return Err(CliError::other(error.message));
            }
            Ok(join(&[&canonical(&parent)?, basename(path)]))
        }
    }
}

fn outside_developer_tree(ctx: &Ctx, path: &str) -> CliResult<()> {
    let mut roots: Vec<&str> = vec![&ctx.root];
    if ctx.cwd != ctx.root {
        roots.push(&ctx.cwd);
    }
    for root in roots {
        let protected_root = real(root)?;
        // A non-git directory still needs protection.
        let git_root = pr_process(
            "git",
            &["rev-parse".to_string(), "--show-toplevel".to_string()],
            root,
            &ctx.env,
            None,
            None,
        )
        .ok()
        .map(|out| xpl_core::util::js_trim(&out).to_string());
        let inside_git = match git_root.filter(|git_root| !git_root.is_empty()) {
            Some(git_root) => within(&real(&git_root)?, path),
            None => false,
        };
        if within(&protected_root, path) || inside_git {
            return Err(CliError::new(format!(
                "storage {path} is inside the developer checkout. Choose a directory outside it; no source or git state was changed."
            )));
        }
    }
    Ok(())
}

/// `os.homedir()`: Node reads `HOME` of the process.
fn homedir() -> String {
    std::env::var("HOME").unwrap_or_default()
}

pub fn pr_cache_directory(ctx: &Ctx, option: Option<&str>) -> CliResult<String> {
    let default = || {
        let cache = ctx
            .env
            .get("XDG_CACHE_HOME")
            .cloned()
            .unwrap_or_else(|| join(&[&homedir(), ".cache"]));
        join(&[&cache, "xpl", "pr"])
    };
    let option = option.map_or_else(default, str::to_string);
    outside_source_directory(ctx, &option)
}

/// Shared by PR inputs and ready-version storage; checks ancestors before any directory is created.
pub fn outside_source_directory(ctx: &Ctx, option: &str) -> CliResult<String> {
    let path = canonical(&resolve(&ctx.cwd, option))?;
    outside_developer_tree(ctx, &path)?;
    Ok(path)
}

/// SHA-1 of `data`, in hex.
fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut message = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bits.to_be_bytes());
    for chunk in message.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Compare tracked source bytes with raw Git objects; authoring may update only .explainer outputs.
pub fn verify_pr_checkout(
    ctx: &Ctx,
    repository: &str,
    head: &str,
    authoring: bool,
) -> CliResult<()> {
    let options = pr_git_options(&ctx.env, Some(repository));
    let env: crate::context::Env = options
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let git = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        pr_process(
            "git",
            &args,
            repository,
            &env,
            ctx.io.signal.as_ref(),
            Some(&options),
        )
    };
    // Status/diff would run clean filters again and can hide a smudge or line-ending transformation.
    // Compare raw blob IDs instead, before any transformed bytes enter an index claiming this head.
    let out = git(&["ls-tree", "-r", "-z", head])?;
    for entry in out.split('\0').filter(|entry| !entry.is_empty()) {
        // `entry.indexOf("\t")`: -1 makes `slice(0, -1)` and `slice(0)`
        let (meta, path) = match entry.find('\t') {
            Some(tab) => (&entry[..tab], &entry[tab + 1..]),
            None => {
                let mut end = entry.len().saturating_sub(1);
                while !entry.is_char_boundary(end) {
                    end -= 1;
                }
                (&entry[..end], entry)
            }
        };
        let mut parts = meta.split(' ');
        let (mode, kind, blob) = (parts.next(), parts.next(), parts.next());
        if kind != Some("blob") {
            continue; // Submodules are not materialized or indexed.
        }
        if authoring && (path == ".explainer" || path.starts_with(".explainer/")) {
            continue;
        }
        let absolute = join(&[repository, path]);
        let bytes = if mode == Some("120000") {
            fs::read_link(&absolute)
                .map(|target| target.into_os_string().into_encoded_bytes())
                .map_err(|error| CliError::other(fs_error(&error, "readlink", &absolute).message))?
        } else {
            fs::read(&absolute)
                .map_err(|error| CliError::other(fs_error(&error, "open", &absolute).message))?
        };
        let mut object = format!("blob {}\0", bytes.len()).into_bytes();
        object.extend_from_slice(&bytes);
        let actual = if head.len() == 40 {
            sha1_hex(&object)
        } else {
            hex(&Sha256::digest(&object))
        };
        if Some(actual.as_str()) != blob {
            return Err(CliError::new(format!(
                "{path} differs from the raw head blob; checkout filters or line-ending conversion changed the snapshot. Disable that conversion for PR preparation and retry."
            )));
        }
    }
    Ok(())
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `mkdtemp(prefix)`: six random letters and digits after the prefix.
pub(crate) fn mkdtemp(prefix: &str) -> CliResult<String> {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    loop {
        let seed = format!(
            "{}-{:?}-{}",
            std::process::id(),
            std::time::SystemTime::now(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let digest = Sha256::digest(seed.as_bytes());
        let suffix: String = digest[..6]
            .iter()
            .map(|byte| CHARS[*byte as usize % CHARS.len()] as char)
            .collect();
        let path = format!("{prefix}{suffix}");
        // `mkdtemp(3)` makes the folder 0700
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(CliError::other(
                    fs_error(&error, "mkdtemp", &format!("{prefix}XXXXXX")).message,
                ))
            }
        }
    }
}

/// `new Date().toISOString()`.
pub(crate) fn iso_now() -> String {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let millis = since.as_millis() as i64;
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

/// Is there a symlink anywhere below `dir` (`readdir(dir, { recursive: true, withFileTypes: true })`)?
fn has_symlink(dir: &str) -> CliResult<bool> {
    let entries = fs::read_dir(dir)
        .map_err(|error| CliError::other(fs_error(&error, "scandir", dir).message))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| CliError::other(fs_error(&error, "scandir", dir).message))?;
        let kind = entry
            .file_type()
            .map_err(|error| CliError::other(fs_error(&error, "scandir", dir).message))?;
        if kind.is_symlink() {
            return Ok(true);
        }
        if kind.is_dir() && has_symlink(&xpl_indexer::files::path_text(&entry.path()))? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn error_message(error: &CliError) -> String {
    error.message.clone()
}

pub fn prepare_pr(ctx: &Ctx, pr: &ResolvedPr, cache: &str, precise: &str) -> CliResult<PreparedPr> {
    fs::create_dir_all(cache)
        .map_err(|error| CliError::other(fs_error(&error, "mkdir", cache).message))?;
    let directory = mkdtemp(&join(&[cache, "input-"]))?;
    let repository = join(&[&directory, "repository"]);
    match prepare_in(ctx, pr, cache, precise, &directory, &repository) {
        Ok(prepared) => Ok(prepared),
        Err(error) => {
            if let Err(cleanup) = remove_tree(&directory, true) {
                return Err(CliError::new(format!(
                    "PR preparation failed: {}. Cleanup also failed: {}. Remove owned input with xpl pr cleanup {directory} --cache-dir {cache}.",
                    error_message(&error),
                    error_message(&cleanup)
                )));
            }
            Err(CliError::new(format!(
                "PR preparation failed: {}. Owned input removed; no ready output was written. Retry after fixing access, fetch or indexing.",
                error_message(&error)
            )))
        }
    }
}

/// `rm(path, { recursive: true, force })`.
fn remove_tree(path: &str, force: bool) -> CliResult<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(stat) if stat.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match removed {
        Ok(()) => Ok(()),
        Err(error) if force && error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(CliError::other(fs_error(&error, "rm", path).message)),
    }
}

fn prepare_in(
    ctx: &Ctx,
    pr: &ResolvedPr,
    cache: &str,
    precise: &str,
    directory: &str,
    repository: &str,
) -> CliResult<PreparedPr> {
    let git_options = pr_git_options(&ctx.env, Some(repository));
    let env: crate::context::Env = git_options
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let git = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        pr_process(
            "git",
            &args,
            repository,
            &env,
            ctx.io.signal.as_ref(),
            Some(&git_options),
        )
    };
    let marker = join(&[directory, MARKER]);
    {
        let mut file = open_exclusive(&marker)?;
        let text = json_file(&json!({
            "kind": "xpl-pr-owned",
            "schemaVersion": 1,
            "directory": directory,
            "cache": cache,
        }));
        file.write_all(text.as_bytes())
            .map_err(|error| CliError::other(fs_error(&error, "write", &marker).message))?;
    }
    fs::create_dir(repository)
        .map_err(|error| CliError::other(fs_error(&error, "mkdir", repository).message))?;
    git(&["init", "--quiet", "--template="])?;
    let base_repository = pr.base.repository.clone().unwrap_or_default();
    let remote = format!("https://github.com/{base_repository}.git");
    let fetch = |url: &str, git_ref: &str| {
        git(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--depth=1",
            url,
            git_ref,
        ])
    };
    fetch(&remote, &pr.base.sha)?;
    // GitHub's PR ref can remain available after a fork is deleted or is inaccessible directly.
    let mut attempts: Vec<(String, String)> = vec![
        (remote.clone(), pr.head.sha.clone()),
        (remote.clone(), format!("refs/pull/{}/head", pr.number)),
    ];
    if let Some(head_repository) = pr
        .head
        .repository
        .as_deref()
        .filter(|head| !head.is_empty() && *head != base_repository)
    {
        attempts.push((
            format!("https://github.com/{head_repository}.git"),
            pr.head.sha.clone(),
        ));
    }
    let mut failures: Vec<String> = Vec::new();
    let mut found = false;
    for (url, git_ref) in &attempts {
        let attempt = (|| -> CliResult<()> {
            fetch(url, git_ref)?;
            let actual = git(&[
                "rev-parse",
                "--verify",
                &format!("{}^{{commit}}", pr.head.sha),
            ])?;
            if xpl_core::util::js_trim(&actual) != pr.head.sha {
                return Err(CliError::new(
                    "fetched commit does not match the resolved head",
                ));
            }
            Ok(())
        })();
        match attempt {
            Ok(()) => {
                found = true;
                break;
            }
            Err(error) => {
                failures.push(error_message(&error));
                if ctx
                    .io
                    .signal
                    .as_ref()
                    .is_some_and(|signal| signal.aborted())
                {
                    return Err(CliError::other("This operation was aborted"));
                }
            }
        }
    }
    if !found {
        return Err(CliError::new(format!(
            "cannot fetch exact head {}; the PR ref may have moved or fork access may be unavailable. {}. Resolve the PR again or check existing git access.",
            pr.head.sha,
            failures.join("; ")
        )));
    }
    git(&[
        "-c",
        "submodule.recurse=false",
        "checkout",
        "--quiet",
        "--detach",
        &pr.head.sha,
    ])?;
    verify_pr_checkout(ctx, repository, &pr.head.sha, false)?;
    // Index writes must not follow a repository-supplied .explainer symlink out of owned storage.
    let explainer_path = join(&[repository, ".explainer"]);
    let explainer_dir = match fs::symlink_metadata(&explainer_path) {
        Ok(stat) => Some(stat),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(CliError::other(
                fs_error(&error, "lstat", &explainer_path).message,
            ))
        }
    };
    if explainer_dir.as_ref().is_some_and(|stat| !stat.is_dir()) {
        return Err(CliError::new(
            "PR head .explainer is not a regular directory; refusing index writes through it",
        ));
    }
    if explainer_dir.is_some() && has_symlink(&explainer_path)? {
        return Err(CliError::new(
            "PR head .explainer contains a symlink; refusing index writes through it",
        ));
    }
    // Fresh inputs cannot reuse repository-supplied generated facts.
    let mut providers: Vec<Arc<dyn IndexProvider>> = index_providers()
        .into_iter()
        .filter(|provider| provider.mode() == ProviderMode::Syntax)
        .collect();
    providers.extend(create_scip_providers(&ScipOptions {
        env: Some(env.clone()),
        ..ScipOptions::default()
    }));
    let result = build_index(BuildIndexOptions {
        precise: Some(precise),
        commit: Some(&pr.head.sha),
        cache: false,
        git_options: Some(git_options.clone()),
        providers: Some(providers),
        ..BuildIndexOptions::new(repository)
    })?;
    let index_path = write_index(repository, &result.index, None)?;
    let change = compute_change(repository, &pr.base.sha, &pr.head.sha, Some(&git_options))?;
    let read = git_show_reader(repository, git_options.clone());
    let source = |sha: &str, path: &str| -> Source {
        match read(sha, path) {
            None => Source::Unavailable {
                reason: "git could not read this entry as a file (for example, a submodule)"
                    .to_string(),
            },
            Some(text) if text.contains('\0') => Source::Unavailable {
                reason: "binary source is not embedded".to_string(),
            },
            Some(text) => Source::Text { text },
        }
    };
    let sources: Vec<PrSource> = change
        .files
        .iter()
        .map(|file| {
            let old_path = file.old_path.clone().filter(|old| !old.is_empty());
            PrSource {
                path: file.path.clone(),
                before: if file.status == ChangeStatus::Added {
                    Source::Absent
                } else {
                    source(&pr.base.sha, old_path.as_deref().unwrap_or(&file.path))
                },
                after: if file.status == ChangeStatus::Deleted {
                    Source::Absent
                } else {
                    source(&pr.head.sha, &file.path)
                },
                old_path,
            }
        })
        .collect();
    let mut warnings = result.warnings.clone();
    for file in &sources {
        for (side, value) in [("before", &file.before), ("after", &file.after)] {
            if let Source::Unavailable { reason } = value {
                warnings.push(format!("{} {side}: {reason}", file.path));
            }
        }
    }
    let index_bytes = fs::read(&index_path)
        .map_err(|error| CliError::other(fs_error(&error, "open", &index_path).message))?;
    let model = IndexModel::new(result.index.clone());
    let reader = working_tree_reader(repository);
    let get_text = |file: &str| reader(file);
    let analysis = analyze_change(&change, &model, Some(&get_text as &xpl_core::GetText));
    let manifest = PrInputManifest {
        schema_version: 1,
        kind: "github-pr-input".to_string(),
        prepared_at: iso_now(),
        pr: pr.clone(),
        index: PrInputIndex {
            path: to_posix(&relative(directory, &index_path)),
            commit: result.index.commit.clone(),
            sha256: hex(&Sha256::digest(&index_bytes)),
            files: result
                .index
                .files
                .iter()
                .map(|file| PrIndexFile {
                    path: file.path.clone(),
                    hash: file.hash.clone(),
                })
                .collect(),
            languages: result.index.languages.clone(),
        },
        change,
        sources,
        analysis,
        warnings,
    };
    if ctx
        .io
        .signal
        .as_ref()
        .is_some_and(|signal| signal.aborted())
    {
        return Err(CliError::other("This operation was aborted"));
    }
    let manifest_path = join(&[directory, "input.json"]);
    let value = serde_json::to_value(&manifest).unwrap_or(Value::Null);
    atomic_write(&manifest_path, &json_file(&value))?;
    set_mode(&manifest_path, 0o444)?;
    Ok(PreparedPr {
        directory: directory.to_string(),
        repository: repository.to_string(),
        manifest_path,
        manifest,
    })
}

/// `writeFile(path, data, { flag: "wx", mode: 0o600 })`.
fn open_exclusive(path: &str) -> CliResult<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(|error| CliError::other(fs_error(&error, "open", path).message))
}

/// `chmod(path, mode)`.
fn set_mode(path: &str, mode: u32) -> CliResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|error| CliError::other(fs_error(&error, "chmod", path).message))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

static INPUT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^input-[A-Za-z0-9]+$").expect("a valid pattern"));

/// Validate ownership without removing an input; creation and cleanup share the same boundary.
pub fn owned_pr_directory(ctx: &Ctx, directory: &str, cache: &str) -> CliResult<String> {
    let directory = resolve(&ctx.cwd, directory);
    let refused = || {
        CliError::new(
            "cleanup needs an owned input directory directly under --cache-dir; symlinks are refused",
        )
    };
    if dirname(&directory) != cache || !INPUT_NAME.is_match(basename(&directory)) {
        return Err(refused());
    }
    let stat = fs::symlink_metadata(&directory)
        .map_err(|error| CliError::other(fs_error(&error, "lstat", &directory).message))?;
    if stat.file_type().is_symlink() || real(&directory)? != directory {
        return Err(refused());
    }
    outside_developer_tree(ctx, &directory)?;
    let marker: Value = fs::read(join(&[&directory, MARKER]))
        .ok()
        .and_then(|bytes| serde_json::from_str(&xpl_indexer::files::read_utf8(&bytes)).ok())
        .ok_or_else(|| {
            CliError::new("cleanup refused: the xpl PR ownership marker is missing or invalid")
        })?;
    let field = |key: &str| marker.as_object().and_then(|marker| marker.get(key));
    let matches = field("kind") == Some(&json!("xpl-pr-owned"))
        && field("schemaVersion").and_then(Value::as_f64) == Some(1.0)
        && field("directory").and_then(Value::as_str) == Some(directory.as_str())
        && field("cache").and_then(Value::as_str) == Some(cache);
    if !matches {
        return Err(CliError::new(
            "cleanup refused: directory does not match its xpl PR ownership marker",
        ));
    }
    Ok(directory)
}

pub fn cleanup_pr(ctx: &Ctx, directory: &str, cache: &str) -> CliResult<()> {
    remove_tree(&owned_pr_directory(ctx, directory, cache)?, false)
}
