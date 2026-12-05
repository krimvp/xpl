//! Local ready versions. Readers follow one atomic symlink; failures retain the previous current version.
//!
//! Rust: a PR result manifest and a retained version manifest are JSON as the file holds them. What TypeScript
//! reads from them with `.` and throws on (`Cannot read properties of undefined`) is [`prop`]; its
//! `isDeepStrictEqual` of parsed JSON is [`deep_equal`]. `pr_link.rs` and `pr_creation.rs` use them too.

use std::fs;
use std::io::Write;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_string, js_truthy, JsonMap};
use xpl_core::{
    artifact_identity, base_file_of, base_path_of, check_readiness, inject_bundle, parse_bundle,
    Explainer, IncludedSource, IndexModel, ReadinessOptions, ReadinessReport, ReadinessScope,
    SerializeOptions, SymbolIndex, TextCache, ViewerBundle, BUNDLE_SCRIPT_ID,
};

use crate::bundle_data::{
    collect_base_files, collect_files, default_index_choice, embed_index, make_bundle, BundleParts,
    CollectOptions, EmbedOptions, FilesChoice,
};
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::fsutil::{fs_error, json_file, json_parse_message, with_file_lock};
use crate::node_path::{basename, dirname, join, resolve, SEP};
use crate::pr::{parse_pr, pr_git_options, pr_process, resolve_pr, PrIdentity};
use crate::pr_checkout::native_realpath;
use crate::pr_checkout::{iso_now, mkdtemp, outside_source_directory, verify_pr_checkout};
use crate::readiness::{describe_readiness, workspace_readiness};
use crate::repo::load_explainer;
use crate::viewer_html::read_viewer_html;

/// `StageOptions`.
#[derive(Clone, Copy, Debug, Default)]
pub struct StageOptions<'a> {
    pub files: Option<FilesChoice>,
    pub note: Option<&'a str>,
    pub require_review: bool,
    /// A path that is not empty (TypeScript tests it for truth).
    pub pr_result: Option<&'a str>,
}

/// `VersionManifest.inputs`: a directory locator, not a replacement for `artifactIdentity`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageInputs {
    pub explainer_sha256: String,
    pub index_sha256: String,
}

/// What `checkedPrResult` returns: the page and bundle `xpl pr finish` wrote, its manifest as the file holds
/// it, and the SHA-256 of that file.
#[derive(Clone, Debug)]
pub struct CheckedPrResult {
    pub html: String,
    pub bundle: ViewerBundle,
    pub manifest: Value,
    pub sha256: String,
}

/// What `stagePreview` returns.
#[derive(Clone, Debug)]
pub struct StagePreview {
    pub bundle: ViewerBundle,
    pub report: ReadinessReport,
    pub inputs: StageInputs,
    pub included_source: IncludedSource,
    pub pr: Option<CheckedPrResult>,
}

/// What `stageVersion` returns. `manifest` is the `VersionManifest` as written (JSON: it carries retained
/// versions and a PR result manifest as their files hold them).
#[derive(Clone, Debug, Serialize)]
pub struct StagedVersion {
    pub directory: String,
    pub current: String,
    pub version: String,
    pub manifest: Value,
}

// ─── JavaScript reads of parsed JSON ────────────────────────────────────────────────────────────────

/// `value.key`: TypeScript throws a TypeError when `value` is undefined or null.
pub(crate) fn prop<'a>(value: Option<&'a Value>, key: &str) -> CliResult<Option<&'a Value>> {
    match value {
        None => Err(CliError::other(format!(
            "Cannot read properties of undefined (reading '{key}')"
        ))),
        Some(Value::Null) => Err(CliError::other(format!(
            "Cannot read properties of null (reading '{key}')"
        ))),
        Some(value) => Ok(value.get(key)),
    }
}

/// `value?.key`.
pub(crate) fn opt<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    value.and_then(|value| value.get(key))
}

/// `a === b` of two parsed JSON values: objects and arrays are equal only to themselves, so never here.
pub(crate) fn strict_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Value::Null), Some(Value::Null)) => true,
        (Some(Value::Bool(a)), Some(Value::Bool(b))) => a == b,
        (Some(Value::Number(a)), Some(Value::Number(b))) => a.as_f64() == b.as_f64(),
        (Some(Value::String(a)), Some(Value::String(b))) => a == b,
        _ => false,
    }
}

/// `value === text`.
pub(crate) fn is_text(value: Option<&Value>, text: &str) -> bool {
    value.and_then(Value::as_str) == Some(text)
}

/// `isDeepStrictEqual` of two parsed JSON values: key order does not count, a missing key equals no key.
pub(crate) fn deep_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| deep_equal(Some(a), Some(b)))
        }
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.contains_key(key) && deep_equal(Some(value), b.get(key)))
        }
        _ => strict_equal(a, b),
    }
}

/// `JSON.parse(text)`, with the message Node gives.
pub(crate) fn json_parse(text: &str) -> CliResult<Value> {
    serde_json::from_str(text).map_err(|error| {
        CliError::other(json_parse_message(text).unwrap_or_else(|| error.to_string()))
    })
}

/// The text of `<script id="xpl-data" type="application/json">…</script>`: the first one, up to the first end tag.
pub(crate) fn bundle_data(html: &str) -> Option<&str> {
    let open = format!("<script id=\"{BUNDLE_SCRIPT_ID}\" type=\"application/json\">");
    let start = html.find(&open)? + open.len();
    let end = html[start..].find("</script>")?;
    Some(&html[start..start + end])
}

/// A JSON value of a serializable struct.
pub(crate) fn to_json<T: Serialize + ?Sized>(value: &T) -> Value {
    serde_json::to_value(value).expect("a report is JSON")
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `Buffer.toString()`: UTF-8, a bad sequence as U+FFFD.
pub(crate) fn utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `await realpath(path)`: Node's error is thrown as it is.
pub(crate) fn real(path: &str) -> CliResult<String> {
    native_realpath(path).map_err(|error| CliError::other(error.message))
}

/// `Object.keys(value).sort()`.
fn sorted_keys(value: Option<&Value>) -> CliResult<Vec<String>> {
    let mut keys: Vec<String> = match value {
        None | Some(Value::Null) => {
            return Err(CliError::other(
                "Cannot convert undefined or null to object",
            ))
        }
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        Some(Value::Array(items)) => (0..items.len()).map(|at| at.to_string()).collect(),
        Some(Value::String(text)) => (0..text.encode_utf16().count())
            .map(|at| at.to_string())
            .collect(),
        Some(_) => Vec::new(),
    };
    keys.sort_by(|a, b| cmp(a, b));
    Ok(keys)
}

pub(crate) fn included_source(bundle: &ViewerBundle) -> CliResult<IncludedSource> {
    let base = match bundle.get("baseFiles") {
        None | Some(Value::Null) => Vec::new(),
        some => sorted_keys(some)?,
    };
    Ok(IncludedSource {
        head: sorted_keys(bundle.get("files"))?,
        base,
    })
}

fn regular_bytes(path: &str, root: Option<&str>) -> CliResult<Vec<u8>> {
    let stat = fs::symlink_metadata(path)
        .map_err(|error| CliError::other(fs_error(&error, "lstat", path).message))?;
    let outside = match root {
        Some(root) if stat.is_file() => !real(path)?.starts_with(&format!("{root}{SEP}")),
        _ => false,
    };
    if !stat.is_file() || outside {
        return Err(CliError::new(format!(
            "staging input is not a regular file within its recorded directory: {path}"
        )));
    }
    fs::read(path).map_err(|error| CliError::other(fs_error(&error, "open", path).message))
}

/// The explainer and the index of a bundle that TypeScript reads as they are.
fn snapshot_parts(bundle: &ViewerBundle) -> CliResult<(Explainer, IndexModel)> {
    let explainer = match bundle.get("explainer") {
        Some(Value::Object(map)) => Explainer(map.clone()),
        _ => Explainer(JsonMap::new()),
    };
    Ok((
        explainer,
        IndexModel::new(symbol_index(bundle.get("index"))?),
    ))
}

/// A parsed index as a `SymbolIndex`. Rust: an index that is not one is an error here; TypeScript reads what
/// is there.
pub(crate) fn symbol_index(value: Option<&Value>) -> CliResult<SymbolIndex> {
    serde_json::from_value(value.cloned().unwrap_or(Value::Null))
        .map_err(|error| CliError::other(format!("invalid index: {error}")))
}

fn checked_pr_result(ctx: &Ctx, path: &str, options: &StageOptions) -> CliResult<CheckedPrResult> {
    let path = resolve(&ctx.cwd, path);
    let bytes = regular_bytes(&path, None)?;
    let manifest = json_parse(&utf8(&bytes))?;
    let m = Some(&manifest);
    if !js_truthy(m)
        || !strict_equal(opt(m, "schemaVersion"), Some(&json!(1)))
        || !is_text(opt(m, "kind"), "github-pr-result")
        || !is_text(opt(m, "status"), "ready")
        || !js_truthy(opt(opt(m, "readiness"), "ready"))
    {
        return Err(CliError::new(
            "PR staging requires a ready #33 result manifest; prepared or superseded results cannot become current",
        ));
    }
    let manifest_pr = opt(m, "pr");
    let pr = prop(manifest_pr, "url")
        .and_then(|url| parse_pr(&js_string(url), None))
        .map_err(|error| {
            CliError::new(format!(
                "PR result has an invalid identity: {}",
                error.message
            ))
        })?;
    if !is_text(opt(manifest_pr, "repository"), &pr.repository)
        || !strict_equal(opt(manifest_pr, "number"), Some(&json!(pr.number)))
        || !deep_equal(opt(m, "observed"), manifest_pr)
    {
        return Err(CliError::new(
            "PR result identity does not match its ready observation",
        ));
    }
    let directory = real(&dirname(&path))?;
    let file = |entry: Option<&Value>, root: &str| -> CliResult<Vec<u8>> {
        let entry_path = opt(entry, "path").and_then(Value::as_str);
        let hash = js_string(opt(entry, "sha256"));
        let hex = hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let (true, Some(entry_path), true) = (js_truthy(entry), entry_path, hex) else {
            return Err(CliError::new("PR result has an invalid file identity"));
        };
        let content = regular_bytes(&resolve(&directory, entry_path), Some(root))?;
        if sha256(&content) != hash {
            return Err(CliError::new(format!(
                "PR result hash changed: {entry_path}"
            )));
        }
        Ok(content)
    };
    let input = json_parse(&utf8(&file(opt(m, "input"), &real(&dirname(&directory))?)?))?;
    let artifacts = prop(m, "artifacts")?;
    let html = utf8(&file(prop(artifacts, "html")?, &directory)?);
    let explainer_bytes = file(prop(artifacts, "explainer")?, &directory)?;
    let index_bytes = file(prop(artifacts, "index")?, &directory)?;
    let Some(data) = bundle_data(&html) else {
        return Err(CliError::new("PR result HTML has no checked xpl bundle"));
    };
    let bundle = parse_bundle(data)?;
    let index = json_parse(&utf8(&index_bytes))?;
    let invalid =
        || CliError::new("PR result artifacts do not describe the recorded ready snapshot");
    let i = Some(&input);
    if !strict_equal(prop(i, "schemaVersion")?, Some(&json!(1)))
        || !is_text(opt(i, "kind"), "github-pr-input")
        || !deep_equal(opt(i, "pr"), manifest_pr)
        || !is_text(opt(opt(i, "index"), "sha256"), &sha256(&index_bytes))
    {
        return Err(invalid());
    }
    let head_sha = prop(prop(manifest_pr, "head")?, "sha")?;
    if !strict_equal(prop(opt(i, "index"), "commit")?, head_sha)
        || !strict_equal(prop(Some(&index), "commit")?, head_sha)
    {
        return Err(invalid());
    }
    let explainer = bundle.get("explainer");
    let change = prop(explainer, "change")?;
    if !deep_equal(opt(i, "change"), change)
        || !strict_equal(opt(change, "head"), head_sha)
        || !strict_equal(
            prop(change, "base")?,
            prop(prop(manifest_pr, "base")?, "sha")?,
        )
        || !deep_equal(Some(&json_parse(&utf8(&explainer_bytes))?), explainer)
    {
        return Err(invalid());
    }
    let (snapshot, model) = snapshot_parts(&bundle)?;
    let readiness = prop(m, "readiness")?;
    let identity = prop(readiness, "identity")?;
    let export_info = bundle.get("exportInfo");
    if !deep_equal(
        Some(&to_json(&artifact_identity(
            &snapshot,
            &symbol_index(Some(&index))?,
        ))),
        identity,
    ) || !deep_equal(
        Some(&to_json(&artifact_identity(&snapshot, model.index()))),
        identity,
    ) || !deep_equal(opt(export_info, "report"), readiness)
        || !is_text(opt(export_info, "status"), "ready")
        || js_truthy(bundle.get("server"))
        || js_truthy(bundle.get("sourceWarning"))
        || !deep_equal(
            Some(&to_json(&included_source(&bundle)?)),
            opt(m, "includedSource"),
        )
    {
        return Err(invalid());
    }
    let report = {
        let change = snapshot
            .get("change")
            .filter(|change| js_truthy(Some(change)));
        let base_commit = change
            .and_then(|change| change.get("base"))
            .and_then(Value::as_str);
        let files = bundle.get("files");
        let base_files = bundle.get("baseFiles");
        let texts = TextCache::with_text_at(
            |file| opt(files, file).and_then(Value::as_str).map(str::to_string),
            |commit, file| {
                let changed = change.and_then(|change| base_file_of(Some(change), file))?;
                if Some(commit) != base_commit || base_path_of(changed) != file {
                    return None;
                }
                let path = changed.get("path").and_then(Value::as_str)?;
                opt(base_files, path)
                    .and_then(Value::as_str)
                    .map(str::to_string)
            },
        );
        check_readiness(
            &snapshot,
            &model,
            &texts,
            &ReadinessOptions {
                require_review: options.require_review
                    || opt(opt(readiness, "review"), "required") == Some(&Value::Bool(true)),
                ..ReadinessOptions::new(ReadinessScope::EmbeddedSnapshot)
            },
        )?
    };
    if !report.ready {
        return Err(CliError::new(describe_readiness(&report)).extra("readiness", to_json(&report)));
    }
    // A result stays tied to its prepared source tree; it cannot relabel a different working checkout.
    let repository = real(&join(&[&dirname(&directory), "repository"]))?;
    if real(&ctx.root)? != repository {
        return Err(CliError::new(format!(
            "stage this PR guide with --root {repository}; keep its prepared checkout for freshness checks"
        )));
    }
    let git_options = pr_git_options(&ctx.env, Some(&repository));
    let env = git_options
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let head = pr_process(
        "git",
        &["rev-parse".to_string(), "HEAD".to_string()],
        &repository,
        &env,
        ctx.io.signal.as_ref(),
        Some(&git_options),
    )?;
    let head_sha = head_sha.and_then(Value::as_str).unwrap_or_default();
    if xpl_core::util::js_trim(&head) != head_sha {
        return Err(CliError::new(
            "prepared PR checkout HEAD changed; prepare the PR again",
        ));
    }
    verify_pr_checkout(ctx, &repository, head_sha, true)?;
    Ok(CheckedPrResult {
        html,
        bundle,
        manifest,
        sha256: sha256(&bytes),
    })
}

/// `^https://github\.com/[^/]+/[^/]+/pull/[1-9]\d*/?$`
fn is_pr_url(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("https://github.com/") else {
        return false;
    };
    let mut parts = rest.splitn(4, '/');
    let (Some(owner), Some(name), Some("pull"), Some(number)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let number = number.strip_suffix('/').unwrap_or(number);
    !owner.is_empty()
        && !name.is_empty()
        && number.starts_with(|c: char| ('1'..='9').contains(&c))
        && number.chars().all(|c| c.is_ascii_digit())
}

pub fn stage_preview(ctx: &Ctx, name: &str, options: &StageOptions) -> CliResult<StagePreview> {
    let loaded = load_explainer(ctx, name)?;
    let pr = match options.pr_result {
        Some(path) => Some(checked_pr_result(ctx, path, options)?),
        None => None,
    };
    if pr.is_none() {
        // `loaded.explainer.repo.url ?? ""`
        let url = prop(loaded.explainer.get("repo"), "url")?
            .filter(|url| !url.is_null())
            .map_or_else(String::new, |url| js_string(Some(url)));
        let owned = || -> CliResult<bool> {
            let marker = join(&[&dirname(&real(&ctx.root)?), ".xpl-pr-owned.json"]);
            Ok(fs::symlink_metadata(marker).is_ok())
        };
        if is_pr_url(&url) || owned()? {
            return Err(CliError::new(
                "PR guides require --pr-result <ready-result.json> from xpl pr finish before staging",
            ));
        }
    }
    let pr_readiness = pr.as_ref().and_then(|pr| pr.manifest.get("readiness"));
    let checked = workspace_readiness(
        ctx,
        &loaded,
        options
            .note
            .or_else(|| opt(pr_readiness, "decisionNote").and_then(Value::as_str)),
        options.require_review
            || opt(opt(pr_readiness, "review"), "required") == Some(&Value::Bool(true)),
    )?;
    let (ws, explainer, report) = (&checked.ws, &checked.explainer, checked.report.clone());
    if !report.ready {
        return Err(CliError::new(describe_readiness(&report)).extra("readiness", to_json(&report)));
    }
    let inputs = StageInputs {
        explainer_sha256: sha256(&regular_bytes(&loaded.abs, None)?),
        index_sha256: sha256(&regular_bytes(&ws.index_file, None)?),
    };
    let bundle = match &pr {
        Some(pr) => {
            let m = Some(&pr.manifest);
            if !deep_equal(
                Some(&to_json(&report.identity)),
                opt(opt(m, "readiness"), "identity"),
            ) || !strict_equal(
                Some(&json!(inputs.index_sha256)),
                opt(opt(opt(m, "artifacts"), "index"), "sha256"),
            ) {
                return Err(CliError::new(
                    "PR guide or index differs from its ready result; run xpl pr finish again",
                ));
            }
            pr.bundle.clone()
        }
        None => {
            let files = collect_files(&CollectOptions {
                choice: Some(options.files.unwrap_or(FilesChoice::Referenced)),
                ..CollectOptions::new(&ctx.root, &ws.model, ws.texts(), explainer)
            })?;
            let index = embed_index(&EmbedOptions {
                index: ws.index(),
                model: Some(&ws.model),
                explainer,
                files: &files.paths,
                choice: Some(default_index_choice(files.choice)),
            })?;
            let base = collect_base_files(explainer, &ws.model, ws.texts());
            let mut bundle = make_bundle(BundleParts {
                explainer: explainer.clone(),
                index: to_json(&*index.index),
                files: files.files,
                base_files: base.map(|base| base.files),
                mode: None,
                tour: None,
                server: None,
            });
            bundle.insert(
                "exportInfo".to_string(),
                json!({ "status": "ready", "report": to_json(&report) }),
            );
            bundle
        }
    };
    Ok(StagePreview {
        included_source: included_source(&bundle)?,
        bundle,
        report,
        inputs,
        pr,
    })
}

/// `crypto.randomUUID()`: a version 4 UUID.
fn random_uuid() -> String {
    let seed = format!(
        "{}-{:?}-{:?}",
        std::process::id(),
        std::time::SystemTime::now(),
        std::thread::current().id()
    );
    let mut bytes: [u8; 16] = Sha256::digest(seed.as_bytes())[..16]
        .try_into()
        .expect("16 bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// `/^version-[A-Za-z0-9_-]+$/`
pub(crate) fn is_version_name(text: &str) -> bool {
    text.strip_prefix("version-").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

/// `writeFile(path, text, { flag: "wx", mode: 0o444 })`.
fn write_new(path: &str, text: &str) -> CliResult<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o444);
    // Node on Windows: a mode without the write bit makes the file read-only
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::attributes(&mut options, 0x1);
    let mut file = options
        .open(path)
        .map_err(|error| CliError::other(fs_error(&error, "open", path).message))?;
    file.write_all(text.as_bytes())
        .map_err(|error| CliError::other(fs_error(&error, "write", path).message))
}

pub(crate) fn chmod(path: &str, mode: u32) -> CliResult<()> {
    #[cfg(unix)]
    let permissions = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(mode);
    // Node on Windows: the owner's write bit sets or clears the read-only attribute, nothing else
    #[cfg(windows)]
    let permissions = {
        let mut permissions = fs::metadata(path)
            .map_err(|error| CliError::other(fs_error(&error, "chmod", path).message))?
            .permissions();
        permissions.set_readonly(mode & 0o200 == 0);
        permissions
    };
    fs::set_permissions(path, permissions)
        .map_err(|error| CliError::other(fs_error(&error, "chmod", path).message))
}

/// The fields of a `PublishedVersion` that a retained manifest holds, as it holds them.
fn published_fields(old: &Value) -> Value {
    let mut entry = JsonMap::new();
    for key in [
        "version",
        "createdAt",
        "commits",
        "identity",
        "includedSource",
        "review",
    ] {
        if let Some(value) = old.get(key) {
            entry.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(entry)
}

/// `previous.sort((a, b) => b.createdAt.localeCompare(a.createdAt) || a.version.localeCompare(b.version))`.
/// Rust: a `createdAt` that is not text fails the sort whichever entry holds it.
fn sort_previous(previous: &mut [Value]) -> CliResult<()> {
    if previous.len() > 1
        && previous
            .iter()
            .any(|entry| !entry.get("createdAt").is_some_and(Value::is_string))
    {
        return Err(CliError::other(
            "b.createdAt.localeCompare is not a function",
        ));
    }
    let text = |entry: &Value, key: &str| js_string(entry.get(key));
    previous.sort_by(|a, b| {
        locale_compare(&text(b, "createdAt"), &text(a, "createdAt"))
            .then_with(|| locale_compare(&text(a, "version"), &text(b, "version")))
    });
    Ok(())
}

/// `rm(path, { recursive: true, force: true })`.
fn remove_all(path: &str) -> CliResult<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(stat) if stat.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(CliError::other(fs_error(&error, "rm", path).message))
        }
        _ => Ok(()),
    }
}

/// One attempt of `stageVersion` inside its lock, after the version folder exists: everything in its `try`.
fn stage_attempt(
    ctx: &Ctx,
    name: &str,
    destination: &str,
    options: &StageOptions,
    preview: &StagePreview,
    directory: &str,
    pointer: &str,
) -> CliResult<StagedVersion> {
    let current = join(&[destination, "current"]);
    let version = basename(directory).to_string();
    let explainer = preview.bundle.get("explainer");
    let change = opt(explainer, "change").filter(|change| js_truthy(Some(change)));
    let mut commits = JsonMap::new();
    commits.insert(
        "index".to_string(),
        opt(preview.bundle.get("index"), "commit")
            .cloned()
            .unwrap_or(Value::Null),
    );
    if let Some(change) = change {
        for key in ["base", "head"] {
            if let Some(value) = change.get(key) {
                commits.insert(key.to_string(), value.clone());
            }
        }
    }
    let mut current_version = JsonMap::new();
    current_version.insert("version".to_string(), json!(version));
    current_version.insert("createdAt".to_string(), json!(iso_now()));
    current_version.insert("commits".to_string(), Value::Object(commits));
    current_version.insert("identity".to_string(), to_json(&preview.report.identity));
    current_version.insert(
        "includedSource".to_string(),
        to_json(&preview.included_source),
    );
    if let Some(review) = &preview.report.review {
        current_version.insert("review".to_string(), to_json(review));
    }
    let mut previous: Vec<Value> = Vec::new();
    let mut entries: Vec<String> = fs::read_dir(destination)
        .map_err(|error| CliError::other(fs_error(&error, "scandir", destination).message))?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort_by(|a, b| cmp(a, b));
    for entry in entries {
        if !is_version_name(&entry) || entry == version {
            continue;
        }
        let old = json_parse(&utf8(&regular_bytes(
            &join(&[destination, &entry, "manifest.json"]),
            Some(destination),
        )?))?;
        let o = Some(&old);
        if !is_text(prop(o, "kind")?, "xpl-ready-version")
            || !is_text(opt(o, "version"), &entry)
            || !js_truthy(prop(opt(o, "readiness"), "ready")?)
        {
            return Err(CliError::new(format!(
                "invalid retained version manifest: {entry}"
            )));
        }
        previous.push(published_fields(&old));
    }
    sort_previous(&mut previous)?;
    let viewer;
    let page = match &preview.pr {
        Some(pr) => pr.html.as_str(),
        None => {
            viewer = read_viewer_html(&ctx.env)?;
            &*viewer
        }
    };
    let mut bundle = preview.bundle.clone();
    bundle.insert(
        "publication".to_string(),
        json!({ "current": Value::Object(current_version.clone()), "previous": previous }),
    );
    let html = inject_bundle(page, &bundle, &SerializeOptions { pack_index: true })?;
    let mut manifest = current_version;
    manifest.insert("schemaVersion".to_string(), json!(1));
    manifest.insert("kind".to_string(), json!("xpl-ready-version"));
    manifest.insert("inputs".to_string(), to_json(&preview.inputs));
    manifest.insert(
        "artifacts".to_string(),
        json!({ "html": { "path": "index.html", "sha256": sha256(html.as_bytes()) } }),
    );
    manifest.insert("readiness".to_string(), to_json(&preview.report));
    if let Some(pr) = &preview.pr {
        manifest.insert(
            "prResult".to_string(),
            json!({ "sha256": pr.sha256, "manifest": pr.manifest }),
        );
    }
    let manifest = Value::Object(manifest);
    // Check retained metadata with the same reader contract before it can become current.
    parse_bundle(bundle_data(&html).unwrap_or_default())?;
    write_new(&join(&[directory, "index.html"]), &html)?;
    write_new(&join(&[directory, "manifest.json"]), &json_file(&manifest))?;
    chmod(directory, 0o555)?;
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&version, pointer);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&version, pointer);
    linked.map_err(|error| CliError::other(fs_error(&error, "symlink", pointer).message))?;
    if !ctx.json {
        ctx.out(&format!(
            "Staged {version}; rechecking readiness before promotion."
        ));
    }
    if let Some(pr) = &preview.pr {
        let recorded = pr.manifest.get("pr");
        let identity = PrIdentity {
            repository: js_string(opt(recorded, "repository")),
            number: opt(recorded, "number")
                .and_then(Value::as_f64)
                .unwrap_or_default() as i64,
            url: js_string(opt(recorded, "url")),
        };
        let observed = resolve_pr(&identity, &ctx.cwd, &ctx.env, ctx.io.signal.as_ref())?;
        if !is_text(opt(opt(recorded, "base"), "sha"), &observed.base.sha)
            || !is_text(opt(opt(recorded, "head"), "sha"), &observed.head.sha)
        {
            return Err(CliError::new(
                "PR result is superseded: GitHub base or head changed; prepare and finish the new input before staging",
            ));
        }
    }
    let fresh = stage_preview(ctx, name, options)?;
    if fresh.inputs != preview.inputs
        || fresh.report.identity != preview.report.identity
        || !deep_equal(
            Some(&Value::Object(fresh.bundle.clone())),
            Some(&Value::Object(preview.bundle.clone())),
        )
        || fresh.pr.as_ref().map(|pr| &pr.sha256) != preview.pr.as_ref().map(|pr| &pr.sha256)
    {
        return Err(CliError::new(
            "guide, index or included source changed during staging; retry with a fresh preview",
        ));
    }
    if ctx
        .io
        .signal
        .as_ref()
        .is_some_and(|signal| signal.aborted())
    {
        return Err(CliError::other("This operation was aborted"));
    }
    fs::rename(pointer, &current).map_err(|error| {
        CliError::other(fs_error(&error, "rename", &format!("{pointer}' -> '{current}")).message)
    })?;
    Ok(StagedVersion {
        directory: directory.to_string(),
        current: join(&[&current, "index.html"]),
        version,
        manifest,
    })
}

pub fn stage_version(
    ctx: &Ctx,
    name: &str,
    destination: &str,
    options: &StageOptions,
    preview: &StagePreview,
) -> CliResult<StagedVersion> {
    let destination = outside_source_directory(ctx, destination)?;
    let current = join(&[&destination, "current"]);
    let mut promoted: Option<StagedVersion> = None;
    let result = with_file_lock(&current, || {
        // Recheck canonical storage after waiting for a writer; source aliases must never become output.
        if outside_source_directory(ctx, &destination)? != destination {
            return Err(CliError::new(
                "staging directory changed while waiting for its lock",
            ));
        }
        let directory = mkdtemp(&join(&[&destination, "version-"]))?;
        let pointer = join(&[&destination, &format!(".current-{}", random_uuid())]);
        match stage_attempt(
            ctx,
            name,
            &destination,
            options,
            preview,
            &directory,
            &pointer,
        ) {
            Ok(staged) => {
                promoted = Some(staged.clone());
                Ok(staged)
            }
            Err(error) => {
                remove_all(&pointer)?;
                chmod(&directory, 0o700)?;
                remove_all(&directory)?;
                let wrapped = CliError::new(format!(
                    "staging failed; previous current version retained: {}",
                    error.message
                ));
                Err(if error.is_cli() {
                    wrapped.extras(error.extra.clone())
                } else {
                    wrapped
                })
            }
        }
    });
    match (result, promoted) {
        (Ok(staged), _) => Ok(staged),
        (Err(error), None) => Err(error),
        (Err(error), Some(staged)) => {
            // The atomic rename committed the version. Lock cleanup cannot turn it into a failed promotion.
            ctx.warn(&format!(
                "version promoted, but could not release {current}.lock: {}. Verify the writer stopped, remove the lock directory and retry future staging.",
                error.message
            ));
            Ok(staged)
        }
    }
}
