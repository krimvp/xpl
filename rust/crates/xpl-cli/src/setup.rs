//! Local artifact checks and skill installation. No downloads or agent invocation.
//!
//! What a Rust build does differently (PORTING.md, "What the binary carries"):
//!
//! - The artifact is the binary itself: [`verify_artifact`] hashes the embedded files again
//!   (`embedded::files()`) instead of the files of `dist/`, and [`artifact_path`] is the path of the binary.
//! - `bin/xpl` of an installed skill is an `sh` launcher that runs this binary ([`launcher`]), not the one
//!   the skill carries, which finds the CLI from a checkout. The launcher holds the path it runs, which is
//!   also the `cli` of `xpl-install.json`; `XPL_CLI` overrides it.
//!
//! The errors keep what TypeScript's errors carry: the message, and for a file error Node's `code` and `path`
//! ([`SetupError`]), because `xpl doctor` prints `no such file: <path>` from them.

use std::collections::VecDeque;
use std::fs;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::util::{js_entries, json_stringify_pretty};

use crate::context::Env;
use crate::embedded;
use crate::errors::{CliError, CliResult};
use crate::fsutil::{fs_error, json_parse_message, with_file_lock, FsError};
use crate::node_path::{dirname, is_absolute, join, relative};

/// `skillAgent`: the agents `xpl skill install` and `xpl doctor` know.
pub const SKILL_AGENTS: [&str; 5] = ["claude", "codex", "pi", "droid", "devin"];

/// `defaultSkillDir(env, agent, root)`. `agent` is one of [`SKILL_AGENTS`]; TypeScript's defaults are
/// `"claude"` and the working directory of the process.
pub fn default_skill_dir(env: &Env, agent: &str, root: &str) -> String {
    if agent == "devin" {
        return join(&[root, ".agents/skills/code-explainer"]);
    }
    let home = env.get("HOME").cloned().unwrap_or_else(homedir);
    if agent == "claude" {
        return join(&[&home, ".claude/skills/code-explainer"]);
    }
    join(&[&home, ".agents/skills/code-explainer"])
}

/// `os.homedir()` when `HOME` is not set: the home directory of the user in the password database.
#[allow(deprecated)]
fn homedir() -> String {
    std::env::home_dir()
        .map(|dir| xpl_indexer::files::path_text(&dir))
        .unwrap_or_default()
}

/// An error of this module: Node's file error, or a plain `Error` with its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupError {
    Fs(FsError),
    Plain(String),
}

impl SetupError {
    /// `error.message`.
    pub fn message(&self) -> &str {
        match self {
            SetupError::Fs(error) => &error.message,
            SetupError::Plain(message) => message,
        }
    }

    /// `error.code` of a file error.
    pub fn code(&self) -> Option<&str> {
        match self {
            SetupError::Fs(error) => Some(&error.code),
            SetupError::Plain(_) => None,
        }
    }

    /// `error.path` of a file error. A failed `read` names no path, as in Node.
    pub fn path(&self) -> Option<&str> {
        match self {
            SetupError::Fs(error) if error.syscall != "read" => Some(&error.path),
            _ => None,
        }
    }
}

impl From<FsError> for SetupError {
    fn from(error: FsError) -> SetupError {
        SetupError::Fs(error)
    }
}

/// What TypeScript lets through uncaught: a plain error (`error: <message>`).
impl From<SetupError> for CliError {
    fn from(error: SetupError) -> CliError {
        CliError::other(error.message())
    }
}

fn plain(message: String) -> SetupError {
    SetupError::Plain(message)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub version: String,
    /// Path inside the folder, and its SHA-256 in hex, in the order of the file.
    pub files: IndexMap<String, String>,
    /// The `cli` of `xpl-install.json`, when it is text.
    pub cli: Option<String>,
}

static HASH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-f0-9]{64}$").expect("a valid pattern"));

/// `readFileSync(path, "utf8")`, the error as Node throws it.
fn read_text(path: &str) -> Result<String, FsError> {
    crate::fsutil::read_utf8(path)
}

fn inventory(path: &str) -> Result<Inventory, SetupError> {
    let text = read_text(path)?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| plain(json_parse_message(&text).unwrap_or_else(|| error.to_string())))?;
    let invalid = || plain(format!("invalid inventory: {path}"));
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let Some(Value::Object(files)) = value.get("files") else {
        return Err(invalid());
    };
    let mut checked = IndexMap::new();
    for (file, hash) in js_entries(files) {
        let bad = file.is_empty()
            || file
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            || file.contains('\\')
            || is_absolute(file)
            || !hash.as_str().is_some_and(|hash| HASH_RE.is_match(hash));
        if bad {
            return Err(plain(format!("invalid inventory entry: {file}")));
        }
        checked.insert(file.to_string(), hash.as_str().unwrap_or("").to_string());
    }
    Ok(Inventory {
        version: version.to_string(),
        files: checked,
        cli: value.get("cli").and_then(Value::as_str).map(str::to_string),
    })
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn hash_file(path: &str) -> Result<String, SetupError> {
    let stat = fs::symlink_metadata(path).map_err(|error| fs_error(&error, "lstat", path))?;
    if !stat.is_file() {
        return Err(plain(format!("not a regular file: {path}")));
    }
    let bytes = fs::read(path).map_err(|error| fs_error(&error, "open", path))?;
    Ok(sha256(&bytes))
}

fn entry_exists(path: &str) -> Result<bool, SetupError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) => {
            let error = fs_error(&error, "lstat", path);
            if error.code == "ENOENT" {
                Ok(false)
            } else {
                Err(error.into())
            }
        }
    }
}

fn verify_files(root: &str, files: &IndexMap<String, String>) -> Result<(), SetupError> {
    for (file, expected) in files {
        if hash_file(&join(&[root, file]))? != *expected {
            return Err(plain(format!("changed or corrupt file: {file}")));
        }
    }
    Ok(())
}

/// Where the artifact is: the path of the running binary.
pub fn artifact_path() -> String {
    std::env::current_exe()
        .map(|path| xpl_indexer::files::path_text(&path))
        .unwrap_or_default()
}

/// Detect missing/corrupt bundled assets even when runtime overrides are set. In a Rust build the assets are
/// inside the binary: their bytes are hashed again against what the build recorded.
pub fn verify_artifact() -> Result<Inventory, SetupError> {
    let files: IndexMap<String, String> = embedded::files()
        .iter()
        .map(|file| (file.path.to_string(), file.sha256.to_string()))
        .collect();
    for path in [
        "viewer.html",
        "skill/code-explainer/SKILL.md",
        "skill/code-explainer/bin/xpl",
    ] {
        if !files.contains_key(path) {
            return Err(plain(format!("artifact inventory is missing {path}")));
        }
    }
    for file in embedded::files() {
        if sha256(file.bytes) != file.sha256 {
            return Err(plain(format!("changed or corrupt file: {}", file.path)));
        }
    }
    Ok(Inventory {
        version: embedded::VERSION.to_string(),
        files,
        cli: None,
    })
}

/// A managed skill is checked before updating it, so local edits are never discarded.
pub fn verify_skill(target: &str) -> Result<Inventory, SetupError> {
    let stat = fs::symlink_metadata(target).map_err(|error| fs_error(&error, "lstat", target))?;
    if !stat.is_dir() {
        return Err(plain(format!("not a skill directory: {target}")));
    }
    let data = inventory(&join(&[target, "xpl-install.json"]))?;
    let has = |file: &str| data.files.get(file).is_some_and(|hash| !hash.is_empty());
    if !has("SKILL.md") || !has("bin/xpl") || !data.cli.as_deref().is_some_and(is_absolute) {
        return Err(plain(
            "skill installation or CLI launcher binding is missing; rerun xpl skill install"
                .to_string(),
        ));
    }
    verify_files(target, &data.files)?;
    Ok(data)
}

/// `'text'` for `sh`: a single quote inside is closed, escaped and opened again.
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The `bin/xpl` of a skill installed by a Rust build: an `sh` script that runs the binary `cli`.
pub fn launcher(cli: &str) -> String {
    format!(
        r#"#!/bin/sh
# Launcher for the installed CLI, a native xpl binary.
#
# xpl skill install writes this file with the path of the CLI it ran from (the `cli` of ../xpl-install.json).
# Updates replace it too. XPL_CLI overrides it. It runs the CLI with the same arguments, stdio and exit code.
cli=${{XPL_CLI:-{}}}
if [ ! -f "$cli" ]; then
  echo "xpl: the CLI is unavailable: $cli does not exist." >&2
  if [ -n "$XPL_CLI" ]; then
    echo "XPL_CLI is set; point it at an xpl binary or unset it." >&2
  else
    echo "Reinstall xpl in this environment, then run \`xpl skill install\` to update this launcher." >&2
  fi
  exit 1
fi
exec "$cli" "$@"
"#,
        sh_quote(cli)
    )
}

/// The `bin/xpl.cmd` of an installed skill: the same launcher for `cmd` and PowerShell on Windows.
pub fn cmd_launcher(cli: &str) -> String {
    [
        "@echo off",
        "rem Launcher for the installed CLI, a native xpl binary, for cmd and PowerShell. bin/xpl is the one for sh.",
        "rem xpl skill install writes this file with the path of the CLI it ran from. XPL_CLI overrides it.",
        "setlocal",
        "set \"cli=%XPL_CLI%\"",
        &format!(
            "if not defined cli set \"cli={}\"",
            cli.replace('/', "\\").replace('%', "%%")
        ),
        "if not exist \"%cli%\" echo xpl: the CLI is unavailable: \"%cli%\" does not exist. Reinstall xpl, then run `xpl skill install`.>&2",
        "if not exist \"%cli%\" exit /b 1",
        "\"%cli%\" %*",
        "",
    ]
    .join("\r\n")
}

/// `readdirSync(dir, { recursive: true })`: paths relative to `dir`, each folder's entries in the order the
/// system lists them, the folders read one after the other in the order they were found.
fn read_dir_recursive(dir: &str) -> Result<Vec<String>, SetupError> {
    let mut out = Vec::new();
    let mut queue = VecDeque::from([dir.to_string()]);
    while let Some(path) = queue.pop_front() {
        let entries = fs::read_dir(&path).map_err(|error| fs_error(&error, "scandir", &path))?;
        for entry in entries {
            let entry = entry.map_err(|error| fs_error(&error, "scandir", &path))?;
            let child = join(&[&path, &entry.file_name().to_string_lossy()]);
            out.push(relative(dir, &child));
            // Node's `internalModuleStat` follows links
            if fs::metadata(&child).is_ok_and(|stat| stat.is_dir()) {
                queue.push_back(child);
            }
        }
    }
    Ok(out)
}

/// `mkdtemp(prefix)`: a new folder `<prefix>XXXXXX`, readable by its owner only.
fn mkdtemp(prefix: &str) -> Result<String, FsError> {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    for attempt in 0u64.. {
        let mut seed = {
            use std::hash::{BuildHasher, Hasher};
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(attempt);
            hasher.finish()
        };
        let suffix: String = (0..6)
            .map(|_| {
                let c = CHARS[(seed % CHARS.len() as u64) as usize] as char;
                seed /= CHARS.len() as u64;
                c
            })
            .collect();
        let path = format!("{prefix}{suffix}");
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => {}
            Err(error) => return Err(fs_error(&error, "mkdtemp", &format!("{prefix}XXXXXX"))),
        }
    }
    unreachable!("the loop returns")
}

fn mkdir_recursive(dir: &str) -> Result<(), FsError> {
    fs::create_dir_all(dir).map_err(|error| fs_error(&error, "mkdir", dir))
}

fn rename(from: &str, to: &str) -> Result<(), FsError> {
    fs::rename(from, to).map_err(|error| {
        let mut failed = fs_error(&error, "rename", from);
        failed.message = format!("{} -> '{to}'", failed.message);
        failed
    })
}

#[cfg(unix)]
fn chmod(path: &str, mode: u32) -> Result<(), FsError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| fs_error(&error, "chmod", path))
}

#[cfg(not(unix))]
fn chmod(_path: &str, _mode: u32) -> Result<(), FsError> {
    Ok(())
}

pub fn install_skill(target: &str) -> CliResult<()> {
    let data = verify_artifact()?;
    let cli = artifact_path();
    mkdir_recursive(&dirname(target))?;
    with_file_lock(target, || {
        if entry_exists(target)? {
            let checked = (|| -> Result<(), SetupError> {
                let previous = verify_skill(target)?;
                let mut unexpected = Vec::new();
                for path in read_dir_recursive(target)? {
                    let abs = join(&[target, &path]);
                    let stat = fs::symlink_metadata(&abs)
                        .map_err(|error| fs_error(&error, "lstat", &abs))?;
                    if !stat.is_dir()
                        && path != "xpl-install.json"
                        && !previous.files.contains_key(&path.replace('\\', "/"))
                    {
                        unexpected.push(path);
                    }
                }
                if !unexpected.is_empty() {
                    return Err(plain(format!("unmanaged files: {}", unexpected.join(", "))));
                }
                Ok(())
            })();
            if let Err(error) = checked {
                return Err(CliError::new(format!(
                    "Will not replace {target}: {}. Move this directory aside to preserve it, then rerun xpl skill install.",
                    error.message()
                )));
            }
        }
        let stage = mkdtemp(&join(&[&dirname(target), ".xpl-skill-"]))?;
        let next = join(&[&stage, "next"]);
        let backup = join(&[&stage, "previous"]);
        let mut installed = false;
        let result = (|| -> CliResult<()> {
            let script = launcher(&cli);
            let cmd_script = cmd_launcher(&cli);
            let mut files: IndexMap<String, String> = IndexMap::new();
            for (file, embedded) in embedded::skill_files() {
                // the repository's `bin/xpl` finds the CLI from the checkout: the installed skill gets one
                // that runs the binary it was installed from
                let bytes: &[u8] = match file {
                    "bin/xpl" => script.as_bytes(),
                    "bin/xpl.cmd" => cmd_script.as_bytes(),
                    _ => embedded.bytes,
                };
                files.insert(file.to_string(), sha256(bytes));
                let path = join(&[&next, file]);
                mkdir_recursive(&dirname(&path))?;
                fs::write(&path, bytes).map_err(|error| fs_error(&error, "copyfile", &path))?;
            }
            chmod(&join(&[&next, "bin/xpl"]), 0o755)?;
            verify_files(&next, &files)?;
            let record = json!({ "version": data.version, "cli": cli, "files": files });
            let path = join(&[&next, "xpl-install.json"]);
            fs::write(&path, format!("{}\n", json_stringify_pretty(&record)))
                .map_err(|error| fs_error(&error, "open", &path))?;
            if fs::metadata(target).is_ok() {
                rename(target, &backup)?;
            }
            match rename(&next, target) {
                Ok(()) => {
                    installed = true;
                    Ok(())
                }
                Err(error) => {
                    if fs::metadata(&backup).is_ok() {
                        rename(&backup, target)?;
                    }
                    Err(error.into())
                }
            }
        })();
        // If rollback itself failed, keep the previous skill for manual recovery.
        if installed || fs::metadata(&backup).is_err() {
            let _ = fs::remove_dir_all(&stage);
        }
        result
    })
}
