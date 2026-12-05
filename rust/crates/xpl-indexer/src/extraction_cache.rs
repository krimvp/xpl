//! File-local facts only. Default builds rerun resolution, normalization and semantic tools.
//! Bump EXTRACTION_REVISION when extraction, resource or HTTP sites, or diagnostics change (see ARCHITECTURE §3).
//! SHA-256 addresses entries; exact stored input comparison handles address collisions. A separate checksum
//! detects damaged payloads. Missing/invalid entries and failed writes never affect the published index.
//!
//! The Rust and the TypeScript indexer share the directory (`.explainer/cache/extraction-v1/`) and never
//! share an entry (PORTING.md, Decisions 13). An entry is found by the hash of its `input`, and is taken only
//! when the stored `input` is the one asked for. The `input` of this implementation starts with
//! `"format":"xpl-extraction-rust@1"` and names the crates that parsed the file; TypeScript's starts with
//! `"format":"xpl-extraction@1"` and names `.wasm` files with their hashes. So neither can produce the
//! other's `input`: each sees the other's files as files it did not ask for, and leaves them alone.

use std::cell::{Cell, OnceCell, RefCell};
use std::fs;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::util::json_stringify;
use xpl_core::Error;

use crate::files::{errno, node_fs_error, node_join};
use crate::providers::ProviderSource;
use crate::wasm_files::{grammar_crate, GrammarId, RUNTIME_CRATE};

/// The revision of the facts the Rust indexer extracts. It counts on its own: an entry TypeScript wrote is
/// never read (see the module header), so the two numbers need not agree.
const EXTRACTION_REVISION: i64 = 1;
const CACHE_FORMAT: &str = "xpl-extraction-rust@1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractionProfile {
    pub provider: String,
    pub version: String,
    pub grammar: GrammarId,
    /// File-local options only. Project configuration belongs to fresh resolution/semantic analysis.
    pub configuration: String,
}

/// `ExtractionReport.scope`.
pub const EXTRACTION_SCOPE: &str =
    "file-local tree-sitter and tags; excludes resolution and semantic tools";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractionReport {
    pub enabled: bool,
    /// Directory alias or inspection failure. Incidental metadata, never part of the saved index.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypass_reason: Option<String>,
    pub scope: &'static str,
    pub hits: i64,
    pub misses: i64,
    pub write_failures: i64,
    pub wall_ms: f64,
}

fn sha256(value: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(value) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn missing_path(error: &io::Error) -> bool {
    // ENOENT or ENOTDIR
    matches!(errno(error), Some(2 | 20))
}

/// `"<device>:<inode>"`: the same for every path that reaches one directory.
#[cfg(unix)]
fn directory_identity(_path: &str, info: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", info.dev(), info.ino())
}

/// Windows: std gives no file index, so the real path, with links and junctions resolved.
#[cfg(windows)]
fn directory_identity(path: &str, _info: &fs::Metadata) -> String {
    fs::canonicalize(path).map_or_else(|_| path.to_string(), |real| crate::files::path_text(&real))
}

/// Include empty and ignored directories: new output can also change Git's clean-tree decision.
///
/// The map is from a directory's identity (`directory_identity`) to its path below `root` (`"."` for the
/// root), in the order the directories were met.
pub fn repository_directory_identities(root: &str) -> Result<IndexMap<String, String>, Error> {
    let mut directories: IndexMap<String, String> = IndexMap::new();
    // A stack instead of recursion; a directory's children are pushed last-first, so they are visited in
    // the order TypeScript's recursion visits them.
    let mut stack = vec![String::new()];
    while let Some(path) = stack.pop() {
        let abs = node_join(root, &[&path]);
        let info = match fs::metadata(&abs) {
            Ok(info) => info,
            // Deleted or dangling directory link.
            Err(error) if !path.is_empty() && missing_path(&error) => continue,
            Err(error) => return Err(Error::new(node_fs_error(&error, "stat", &abs))),
        };
        if !info.is_dir() {
            continue;
        }
        let identity = directory_identity(&abs, &info);
        if directories.contains_key(&identity) {
            continue; // Directory aliases must not make the census recurse forever.
        }
        directories.insert(
            identity,
            if path.is_empty() {
                ".".to_string()
            } else {
                path.clone()
            },
        );
        let mut names: Vec<String> = Vec::new();
        let listed = fs::read_dir(&abs).and_then(|dir| {
            for entry in dir {
                let entry = entry?;
                let kind = entry.file_type()?;
                if kind.is_dir() || kind.is_symlink() {
                    names.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
            Ok(())
        });
        if let Err(error) = listed {
            return Err(Error::new(node_fs_error(&error, "scandir", &abs)));
        }
        names.sort_by(|a, b| b.as_bytes().cmp(a.as_bytes()));
        for name in names {
            if path.is_empty() && (name == ".explainer" || name == ".git") {
                continue;
            }
            stack.push(if path.is_empty() {
                name
            } else {
                node_join(&path, &[&name])
            });
        }
    }
    Ok(directories)
}

/// One instance per build.
pub struct ExtractionCache {
    report: RefCell<ExtractionReport>,
    root: String,
    directory: String,
    /// The census of the repository's directories, taken once; `None` when it failed.
    directories: OnceCell<Option<IndexMap<String, String>>>,
    /// Lookups running now, and since when one has: `wall_ms` counts overlapping lookups once.
    active: Cell<u32>,
    active_since: Cell<Option<Instant>>,
}

/// The cache directory and its two parents, below the root, outermost first.
const CACHE_PATHS: [&[&str]; 3] = [
    &[".explainer"],
    &[".explainer", "cache"],
    &[".explainer", "cache", "extraction-v1"],
];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl ExtractionCache {
    pub fn new(root: &str, enabled: bool) -> ExtractionCache {
        ExtractionCache {
            directory: node_join(root, CACHE_PATHS[2]),
            root: root.to_string(),
            report: RefCell::new(ExtractionReport {
                enabled,
                bypass_reason: None,
                scope: EXTRACTION_SCOPE,
                hits: 0,
                misses: 0,
                write_failures: 0,
                wall_ms: 0.0,
            }),
            directories: OnceCell::new(),
            active: Cell::new(0),
            active_since: Cell::new(None),
        }
    }

    /// What the cache did so far.
    pub fn report(&self) -> ExtractionReport {
        self.report.borrow().clone()
    }

    /// Symlinks, mounts and other aliases share one device/inode check, independent of path shape.
    fn safe_location(&self) -> bool {
        if !self.report.borrow().enabled {
            return false;
        }
        let directories = self
            .directories
            .get_or_init(|| repository_directory_identities(&self.root).ok());
        let Some(directories) = directories else {
            let mut report = self.report.borrow_mut();
            report.enabled = false;
            report.bypass_reason =
                Some("cannot inspect repository directory identities".to_string());
            return false;
        };
        for parts in CACHE_PATHS {
            let relative = parts.join("/");
            let path = node_join(&self.root, parts);
            match fs::metadata(&path) {
                Ok(info) => {
                    let Some(alias) = directories.get(&directory_identity(&path, &info)) else {
                        continue;
                    };
                    self.report.borrow_mut().bypass_reason =
                        Some(format!("{relative} aliases repository directory {alias}"));
                }
                Err(error) => {
                    if missing_path(&error) {
                        return true;
                    }
                    self.report.borrow_mut().bypass_reason =
                        Some(format!("cannot inspect cache directory {relative}"));
                }
            }
            self.report.borrow_mut().enabled = false;
            return false;
        }
        true
    }

    /// What parsed the file: the tree-sitter runtime and the grammar crate, with their versions. TypeScript
    /// hashes the two `.wasm` files here.
    fn fingerprint(grammar: GrammarId) -> String {
        let crates: Vec<Value> = [RUNTIME_CRATE, grammar_crate(grammar)]
            .iter()
            .map(|source| json!({ "crate": source.name, "version": source.version }))
            .collect();
        json_stringify(&Value::Array(crates))
    }

    /// The facts of one file: read from the cache when an entry for exactly this input is there, else made by
    /// `extract` and stored. `reusable` says whether a value may be stored and read back (TypeScript's
    /// default: always). `on_identity` is given the exact versioned input when reuse is safe.
    ///
    /// An `Err` of `extract` is returned as it is, and nothing is stored.
    pub fn extract<T: Serialize + DeserializeOwned>(
        &self,
        source: &ProviderSource,
        profile: &ExtractionProfile,
        extract: impl FnOnce() -> Result<T, Error>,
        reusable: impl Fn(&T) -> bool,
        on_identity: Option<&mut dyn FnMut(&str)>,
    ) -> Result<T, Error> {
        if self.active.get() == 0 {
            self.active_since.set(Some(Instant::now()));
        }
        self.active.set(self.active.get() + 1);
        let result = self.extract_timed(source, profile, extract, reusable, on_identity);
        self.active.set(self.active.get() - 1);
        if self.active.get() == 0 {
            if let Some(since) = self.active_since.take() {
                self.report.borrow_mut().wall_ms += since.elapsed().as_secs_f64() * 1000.0;
            }
        }
        result
    }

    fn extract_timed<T: Serialize + DeserializeOwned>(
        &self,
        source: &ProviderSource,
        profile: &ExtractionProfile,
        extract: impl FnOnce() -> Result<T, Error>,
        reusable: impl Fn(&T) -> bool,
        on_identity: Option<&mut dyn FnMut(&str)>,
    ) -> Result<T, Error> {
        let fingerprint = self
            .safe_location()
            .then(|| Self::fingerprint(profile.grammar));
        let mut input = serde_json::Map::new();
        input.insert("format".to_string(), json!(CACHE_FORMAT));
        input.insert("revision".to_string(), json!(EXTRACTION_REVISION));
        input.insert("indexer".to_string(), json!(env!("CARGO_PKG_VERSION")));
        input.insert("provider".to_string(), json!(profile.provider));
        input.insert("version".to_string(), json!(profile.version));
        input.insert("grammar".to_string(), json!(profile.grammar.as_str()));
        input.insert("configuration".to_string(), json!(profile.configuration));
        if let Some(fingerprint) = &fingerprint {
            input.insert("fingerprint".to_string(), json!(fingerprint));
        }
        input.insert("path".to_string(), json!(source.path));
        input.insert("language".to_string(), json!(source.language.as_str()));
        input.insert("source".to_string(), json!(source.text));
        let input = json_stringify(&Value::Object(input));
        let target = node_join(
            &self.directory,
            &[&format!("{}.json", sha256(input.as_bytes()))],
        );
        if fingerprint.is_some() {
            if let Some(on_identity) = on_identity {
                on_identity(&input);
            }
            // Missing, truncated, invalid or incompatible entry: extract from the captured source.
            if let Some(value) = read_entry::<T>(&target, &input) {
                if reusable(&value) {
                    self.report.borrow_mut().hits += 1;
                    return Ok(value);
                }
            }
        }
        self.report.borrow_mut().misses += 1;
        let value = extract()?;
        if fingerprint.is_some() && reusable(&value) && self.safe_location() {
            let temp = format!(
                "{target}.{}-{}-{}.tmp",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_nanos()),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            );
            if write_entry(&self.directory, &temp, &target, &input, &value).is_none() {
                self.report.borrow_mut().write_failures += 1;
            }
            let _ = fs::remove_file(&temp);
        }
        Ok(value)
    }
}

fn checksum(input: &str, payload: &str) -> String {
    sha256(format!("{input}\0{payload}").as_bytes())
}

/// The value of the entry at `target`, when the file is a whole entry for exactly `input`.
fn read_entry<T: DeserializeOwned>(target: &str, input: &str) -> Option<T> {
    let entry: Value = serde_json::from_slice(&fs::read(target).ok()?).ok()?;
    let entry = entry.as_object()?;
    if entry.get("input")?.as_str()? != input {
        return None;
    }
    let payload = entry.get("payload")?.as_str()?;
    if entry.get("checksum")?.as_str()? != checksum(input, payload) {
        return None;
    }
    serde_json::from_str(payload).ok()
}

/// Write the entry to `temp`, then move it to `target`. `None` when any step failed.
fn write_entry<T: Serialize>(
    directory: &str,
    temp: &str,
    target: &str,
    input: &str,
    value: &T,
) -> Option<()> {
    let payload = serde_json::to_string(value).ok()?;
    fs::create_dir_all(directory).ok()?;
    let entry =
        json!({ "input": input, "payload": payload, "checksum": checksum(input, &payload) });
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)
        .ok()?;
    io::Write::write_all(&mut file, json_stringify(&entry).as_bytes()).ok()?;
    drop(file);
    fs::rename(temp, target).ok()
}
