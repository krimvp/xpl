//! Port of `packages/indexer/src/languages/ts-modules.ts`.
//!
//! Module resolution for the TypeScript/JavaScript pack.
//!
//! - `probe_module`: a repository path (`src/util`, `src/util.js`) -> the files it may denote (extension
//!   probing, `.js` -> `.ts` rewriting, directory `index`).
//! - Relative specifiers are probed directly (see typescript.rs).
//! - Bare specifiers are external, *except* when the repository itself defines them: `tsconfig.json` /
//!   `jsconfig.json` `paths` and `baseUrl` (with relative `extends`), and workspace packages whose
//!   `package.json` `name` matches (entry via `exports`, `types`, `module`, `main`; build output such as
//!   `dist/index.js` is mapped back to its source, also through a `tsconfig*.json` `outDir`/`rootDir`, so a
//!   package can import itself by its own name). Packages that live only in `node_modules` stay external.
//!
//! How this file reads JSON: `JSON.parse` is `serde_json` (built with `preserve_order`), and the keys of an
//! object are walked with `js_entries`, which puts integer-like keys first as JavaScript does. Three texts
//! parse in JavaScript and not here, and then count as not valid: a lone surrogate escape (`"\ud800"`), a
//! number beyond a double (`1e999`) and nesting deeper than 128.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;
use xpl_core::util::{cmp, js_entries, js_slice, utf16_len, JsonMap};

use super::types::RepoView;
use crate::files::{node_join, posix_normalize};

/// Extensions a specifier may carry although the file on disk is the TypeScript source.
fn js_to_source(ext: &str) -> &'static [&'static str] {
    match ext {
        ".js" => &[".ts", ".tsx", ".d.ts"],
        ".jsx" => &[".tsx", ".ts"],
        ".mjs" => &[".mts", ".d.mts"],
        ".cjs" => &[".cts", ".d.cts"],
        _ => &[],
    }
}
/// Probe order for an extension-less specifier.
const PROBE_EXTENSIONS: [&str; 10] = [
    ".ts", ".tsx", ".d.ts", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs", ".json",
];

// ─── node:path (Rust only) ────────────────────────────────────────────────────────────────────────

/// `posix.join(first, ...rest)`.
pub(crate) fn posix_join(first: &str, rest: &[&str]) -> String {
    node_join(first, rest)
}

/// `posix.dirname(path)`.
pub(crate) fn posix_dirname(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return ".";
    }
    let has_root = bytes[0] == b'/';
    let mut end = None;
    let mut matched_slash = true;
    for i in (1..bytes.len()).rev() {
        if bytes[i] == b'/' {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            // We saw the first non-path separator
            matched_slash = false;
        }
    }
    match end {
        None if has_root => "/",
        None => ".",
        Some(1) if has_root => "//",
        Some(end) => &path[..end],
    }
}

/// `posix.dirname(path) === "." ? "" : posix.dirname(path)`: the directory of a repository path, `""` at the root.
fn dir_of(path: &str) -> &str {
    match posix_dirname(path) {
        "." => "",
        dir => dir,
    }
}

/// `posix.basename(path)`.
fn posix_basename(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut start = 0;
    let mut end = None;
    let mut matched_slash = true;
    for i in (0..bytes.len()).rev() {
        if bytes[i] == b'/' {
            // If we reached a path separator that was not part of a set of path separators at the end of the
            // string, stop now
            if !matched_slash {
                start = i + 1;
                break;
            }
        } else if end.is_none() {
            // We saw the first non-path separator, mark this as the end of our path component
            matched_slash = false;
            end = Some(i + 1);
        }
    }
    match end {
        None => "",
        Some(end) => &path[start..end],
    }
}

/// `posix.extname(path)`.
fn posix_extname(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut start_dot = None;
    let mut start_part = 0;
    let mut end = None;
    let mut matched_slash = true;
    // Track the state of characters (if any) we see before our first dot and after any path separator we find
    let mut pre_dot_state = 0;
    for i in (0..bytes.len()).rev() {
        let code = bytes[i];
        if code == b'/' {
            if !matched_slash {
                start_part = i + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
        if code == b'.' {
            // If this is our first dot, mark it as the start of our extension
            if start_dot.is_none() {
                start_dot = Some(i);
            } else if pre_dot_state != 1 {
                pre_dot_state = 1;
            }
        } else if start_dot.is_some() {
            // We saw a non-dot and non-path separator before our dot, so we should have a good chance at having
            // a non-empty extension
            pre_dot_state = -1;
        }
    }
    let (Some(start_dot), Some(end)) = (start_dot, end) else {
        return "";
    };
    if pre_dot_state == 0
        // The (right-most) trimmed path component is exactly '..'
        || (pre_dot_state == 1 && start_dot == end - 1 && start_dot == start_part + 1)
    {
        return "";
    }
    &path[start_dot..end]
}

/// `posix.isAbsolute(path)`.
fn posix_is_absolute(path: &str) -> bool {
    path.starts_with('/')
}

/// `posix.resolve(path)`: an absolute, normalised path without a trailing slash. A relative path is resolved
/// against the working directory of the process, as in Node.
fn posix_resolve(path: &str) -> String {
    let absolute = if posix_is_absolute(path) {
        path.to_string()
    } else {
        let cwd = std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "/".to_string());
        format!("{cwd}/{path}")
    };
    let normalized = posix_normalize(&absolute);
    if normalized.len() > 1 && normalized.ends_with('/') {
        normalized[..normalized.len() - 1].to_string()
    } else {
        normalized
    }
}

/// `posix.relative(from, to)`.
fn posix_relative(from: &str, to: &str) -> String {
    if from == to {
        return String::new();
    }
    // Trim leading forward slashes.
    let from = posix_resolve(from);
    let to = posix_resolve(to);
    if from == to {
        return String::new();
    }
    let (f, t) = (from.as_bytes(), to.as_bytes());
    let from_start = 1;
    let from_end = f.len();
    let from_len = from_end - from_start;
    let to_start = 1;
    let to_len = t.len() - to_start;
    // Compare paths to find the longest common path from root
    let length = from_len.min(to_len);
    let mut last_common_sep: Option<usize> = None;
    let mut i = 0;
    while i < length {
        let from_code = f[from_start + i];
        if from_code != t[to_start + i] {
            break;
        } else if from_code == b'/' {
            last_common_sep = Some(i);
        }
        i += 1;
    }
    if i == length {
        if to_len > length {
            if t[to_start + i] == b'/' {
                // We get here if `from` is the exact base path for `to`.
                return to[to_start + i + 1..].to_string();
            }
            if i == 0 {
                // We get here if `from` is the root
                return to[to_start + i..].to_string();
            }
        } else if from_len > length {
            if f[from_start + i] == b'/' {
                // We get here if `to` is the exact base path for `from`.
                last_common_sep = Some(i);
            } else if i == 0 {
                // We get here if `to` is the root.
                last_common_sep = Some(0);
            }
        }
    }
    let mut out = String::new();
    // Generate the relative path based on the path difference between `to` and `from`.
    // (`last_common_sep` is -1 in Node when there is none: `from_start + -1 + 1` is `from_start`.)
    let after_sep = last_common_sep.map_or(0, |sep| sep + 1);
    let mut i = from_start + after_sep;
    while i <= from_end {
        if i == from_end || f[i] == b'/' {
            out.push_str(if out.is_empty() { ".." } else { "/.." });
        }
        i += 1;
    }
    // Lastly, append the rest of the destination (`to`) path that comes after the common path parts.
    let rest = match last_common_sep {
        Some(sep) => to_start + sep,
        None => to_start - 1,
    };
    out.push_str(&to[rest..]);
    out
}

/// Normalise a repo-relative path; `None` if it leaves the repository.
pub fn repo_path(path: &str) -> Option<String> {
    let normalized = posix_normalize(path);
    if normalized == ".." || normalized.starts_with("../") || posix_is_absolute(&normalized) {
        return None;
    }
    Some(if normalized == "." {
        String::new()
    } else {
        normalized
            .strip_suffix('/')
            .unwrap_or(&normalized)
            .to_string()
    })
}

/// Files that `base` (a repo-relative path without or with extension) may denote, best first.
pub fn probe_module(base: &str, repo: &dyn RepoView, directory_only: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |path: &str, out: &mut Vec<String>| {
        if !path.is_empty() && repo.files().contains(path) && !out.iter().any(|p| p == path) {
            out.push(path.to_string());
        }
    };
    if !directory_only {
        let ext = posix_extname(base);
        if !ext.is_empty() {
            // An exact file (also non-code assets such as `./style.css`), then the TypeScript source a `.js` names.
            add(base, &mut out);
            let stem = js_slice(base, 0, Some(-(utf16_len(ext) as i64)));
            for source in js_to_source(ext) {
                add(&format!("{stem}{source}"), &mut out);
            }
        }
        // `./foo` and `./foo.service`: append an extension.
        if out.is_empty() {
            for probe in PROBE_EXTENSIONS {
                add(&format!("{base}{probe}"), &mut out);
            }
        }
    }
    if out.is_empty() {
        for probe in PROBE_EXTENSIONS {
            let path = if base.is_empty() {
                format!("index{probe}")
            } else {
                format!("{base}/index{probe}")
            };
            add(&path, &mut out);
        }
    }
    out
}

// ─── JSONC ────────────────────────────────────────────────────────────────────────────────────────

/// `,(\s*[}\]])` with JavaScript's `\s`.
static TRAILING_COMMA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r",([\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*[}\]])",
    )
    .expect("a valid pattern")
});

/// `JSON.parse(text)`, `None` where it throws.
fn json_parse(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// Parse JSON with comments and trailing commas (tsconfig style). `None` if it is not valid.
pub fn parse_jsonc(text: &str) -> Option<Value> {
    // TypeScript walks the UTF-16 units of the text. Everything it compares with is ASCII, and a byte of a
    // longer UTF-8 sequence is never ASCII, so the bytes are walked here.
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;
    // Start of the stretch of plain text not copied to `out` yet.
    let mut plain = 0;
    while i < n {
        let c = bytes[i];
        if c == b'"' {
            let mut j = i + 1;
            while j < n && bytes[j] != b'"' {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            // `text.slice(i, j + 1)` is copied with the plain text around it. A backslash as the last
            // character leaves `j` one past the end.
            i = (j + 1).min(n);
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            out.push_str(&text[plain..i]);
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            plain = i;
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            out.push_str(&text[plain..i]);
            i = match text[i + 2..].find("*/") {
                Some(end) => i + 2 + end + 2,
                None => n,
            };
            plain = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[plain..]);
    let without_commas = TRAILING_COMMA_RE.replace_all(&out, "$1");
    json_parse(
        without_commas
            .strip_prefix('\u{feff}')
            .unwrap_or(&without_commas),
    )
}

/// How deep `read_project_configuration` follows `extends` and `references` (Rust only: TypeScript recurses
/// until its stack overflows; a chain this long is no real project).
const MAX_CONFIGURATION_DEPTH: usize = 1000;

/// scip-typescript@0.4.0 src/main.ts delegates these local probes to TypeScript's config loader.
///
/// TypeScript's `seen` defaults to a new set: pass `&mut HashSet::new()`.
pub fn read_project_configuration(
    repo: &dyn RepoView,
    path: &str,
    seen: &mut HashSet<String>,
) -> bool {
    read_project_configuration_at(repo, path, seen, 0)
}

fn read_project_configuration_at(
    repo: &dyn RepoView,
    path: &str,
    seen: &mut HashSet<String>,
    depth: usize,
) -> bool {
    if seen.contains(path) || depth > MAX_CONFIGURATION_DEPTH {
        return true;
    }
    let Some(text) = repo.read_text(path) else {
        return false;
    };
    seen.insert(path.to_string());
    let Some(config) = parse_jsonc(&text) else {
        return true;
    };
    let Some(config) = config.as_object() else {
        return true;
    };
    let target_of = |entry: &str| {
        if posix_is_absolute(entry) {
            posix_relative(repo.root(), entry)
        } else {
            posix_normalize(&posix_join(posix_dirname(path), &[entry]))
        }
    };
    // TypeScript 5.9.3 lib/typescript.js getExtendsConfigPath: exact local path, then .json;
    // a local extends is never a directory's tsconfig. Package extends are external dependencies.
    let extended: Vec<&Value> = match config.get("extends") {
        Some(Value::Array(list)) => list.iter().collect(),
        Some(other) => vec![other],
        None => Vec::new(),
    };
    for entry in extended {
        let Some(entry) = entry.as_str() else {
            continue;
        };
        if !(entry.starts_with("./") || entry.starts_with("../") || posix_is_absolute(entry)) {
            continue;
        }
        let target = target_of(entry);
        if !read_project_configuration_at(repo, &target, seen, depth + 1)
            && !target.ends_with(".json")
        {
            read_project_configuration_at(repo, &format!("{target}.json"), seen, depth + 1);
        }
    }
    // src/main.ts indexSingleProject: reference directories select tsconfig.json;
    // a reference naming a JSON file selects that file, without probing a sibling <dir>.json.
    if let Some(Value::Array(references)) = config.get("references") {
        for reference in references {
            let Some(path) = reference
                .as_object()
                .and_then(|r| r.get("path"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let target = target_of(path);
            let target = if target.ends_with(".json") {
                target
            } else {
                format!("{target}/tsconfig.json")
            };
            read_project_configuration_at(repo, &target, seen, depth + 1);
        }
    }
    true
}

// ─── tsconfig paths / baseUrl ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathsConfig {
    /// Directory (repo-relative) `baseUrl` points at, if the config sets one.
    pub base_url_dir: Option<String>,
    pub paths: Option<IndexMap<String, Vec<String>>>,
    /// Directory of the config that declared `paths` (targets resolve against `baseUrl`, else this).
    pub paths_dir: Option<String>,
}

/// TypeScript's `configCache`: per repository, the configuration of each directory asked about.
#[derive(Default)]
struct ConfigCache(RefCell<HashMap<String, Option<Rc<PathsConfig>>>>);

fn read_paths_config(repo: &dyn RepoView, path: &str, depth: usize) -> Option<PathsConfig> {
    let text = repo.read_text(path);
    let text = text.filter(|_| depth <= 6)?;
    let json = parse_jsonc(&text)?;
    let json = json.as_object()?;
    let dir = dir_of(path);
    let mut result = PathsConfig::default();
    let extended: Vec<&Value> = match json.get("extends") {
        Some(entry @ Value::String(_)) => vec![entry],
        Some(Value::Array(list)) => list.iter().collect(),
        _ => Vec::new(),
    };
    for entry in extended {
        let Some(entry) = entry.as_str() else {
            continue;
        };
        // packages (@tsconfig/...) are external
        if !entry.starts_with('.') {
            continue;
        }
        let Some(target) = repo_path(&posix_join(dir, &[entry])) else {
            continue;
        };
        let parent = read_paths_config(repo, &target, depth + 1)
            .or_else(|| read_paths_config(repo, &format!("{target}.json"), depth + 1))
            .or_else(|| read_paths_config(repo, &format!("{target}/tsconfig.json"), depth + 1));
        if let Some(parent) = parent {
            // `{ ...result, ...parent }`: what the parent sets replaces what is there
            if parent.base_url_dir.is_some() {
                result.base_url_dir = parent.base_url_dir;
            }
            if parent.paths.is_some() {
                result.paths = parent.paths;
            }
            if parent.paths_dir.is_some() {
                result.paths_dir = parent.paths_dir;
            }
        }
    }
    if let Some(options) = json.get("compilerOptions").and_then(Value::as_object) {
        if let Some(base_url) = options.get("baseUrl").and_then(Value::as_str) {
            if let Some(base) = repo_path(&posix_join(dir, &[base_url])) {
                result.base_url_dir = Some(base);
            }
        }
        if let Some(configured) = options.get("paths").and_then(Value::as_object) {
            let mut paths: IndexMap<String, Vec<String>> = IndexMap::new();
            for (key, value) in js_entries(configured) {
                // `paths[key] = ...` on a JavaScript object: the key `__proto__` sets no property
                if key == "__proto__" {
                    continue;
                }
                if let Some(list) = value.as_array() {
                    paths.insert(
                        key.clone(),
                        list.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect(),
                    );
                }
            }
            result.paths = Some(paths);
            result.paths_dir = Some(dir.to_string());
        }
    }
    Some(result)
}

/// The paths/baseUrl configuration that applies to `from_file` (nearest tsconfig.json / jsconfig.json).
pub fn paths_config_for(repo: &dyn RepoView, from_file: &str) -> Option<Rc<PathsConfig>> {
    let cache = repo.cache().get_or_init(ConfigCache::default);
    let mut dir = dir_of(from_file).to_string();
    let mut visited: Vec<String> = Vec::new();
    let remember = |visited: Vec<String>, config: Option<Rc<PathsConfig>>| {
        let mut cache = cache.0.borrow_mut();
        for d in visited {
            cache.insert(d, config.clone());
        }
    };
    loop {
        let cached = cache.0.borrow().get(&dir).cloned();
        if let Some(cached) = cached {
            remember(visited, cached.clone());
            return cached;
        }
        visited.push(dir.clone());
        for name in ["tsconfig.json", "jsconfig.json"] {
            let path = if dir.is_empty() {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            };
            if let Some(config) = read_paths_config(repo, &path, 0) {
                let config = Rc::new(config);
                remember(visited, Some(config.clone()));
                return Some(config);
            }
        }
        if dir.is_empty() {
            break;
        }
        dir = dir_of(&dir).to_string();
    }
    remember(visited, None);
    None
}

/// `target.replace("*", replacement)`: the first `*` only. In the replacement `$$`, `$&`, `` $` `` and `$'`
/// mean what they mean to JavaScript (a dollar sign, the `*`, the text before it, the text after it).
fn replace_star(target: &str, replacement: &str) -> String {
    let Some(at) = target.find('*') else {
        return target.to_string();
    };
    let (before, after) = (&target[..at], &target[at + 1..]);
    let mut out = String::with_capacity(target.len() + replacement.len());
    out.push_str(before);
    let bytes = replacement.as_bytes();
    let mut literal = 0;
    let mut i = 0;
    while i + 1 < bytes.len() {
        let substitute = match (bytes[i], bytes[i + 1]) {
            (b'$', b'$') => Some("$"),
            (b'$', b'&') => Some("*"),
            (b'$', b'`') => Some(before),
            (b'$', b'\'') => Some(after),
            _ => None,
        };
        match substitute {
            Some(text) => {
                out.push_str(&replacement[literal..i]);
                out.push_str(text);
                i += 2;
                literal = i;
            }
            None => i += 1,
        }
    }
    out.push_str(&replacement[literal..]);
    out.push_str(after);
    out
}

fn push_unique(out: &mut Vec<String>, files: Vec<String>) {
    for f in files {
        if !out.contains(&f) {
            out.push(f);
        }
    }
}

fn resolve_with_paths(spec: &str, config: &PathsConfig, repo: &dyn RepoView) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(paths) = &config.paths {
        struct Best<'a> {
            key: &'a str,
            capture: &'a str,
            prefix: usize,
        }
        let mut best: Option<Best<'_>> = None;
        for key in paths.keys() {
            let Some(star) = key.find('*') else {
                if key == spec && best.as_ref().is_none_or(|b| utf16_len(key) > b.prefix) {
                    best = Some(Best {
                        key,
                        capture: "",
                        prefix: utf16_len(key),
                    });
                }
                continue;
            };
            let prefix = &key[..star];
            let suffix = &key[star + 1..];
            if spec.len() >= prefix.len() + suffix.len()
                && spec.starts_with(prefix)
                && spec.ends_with(suffix)
                && best.as_ref().is_none_or(|b| utf16_len(prefix) > b.prefix)
            {
                best = Some(Best {
                    key,
                    capture: &spec[prefix.len()..spec.len() - suffix.len()],
                    prefix: utf16_len(prefix),
                });
            }
        }
        if let Some(best) = best {
            let root = config
                .base_url_dir
                .as_deref()
                .or(config.paths_dir.as_deref())
                .unwrap_or("");
            for target in paths.get(best.key).map_or(&[][..], Vec::as_slice) {
                let joined = posix_join(root, &[&replace_star(target, best.capture)]);
                if let Some(path) = repo_path(&joined) {
                    push_unique(&mut out, probe_module(&path, repo, false));
                }
            }
        }
    }
    if out.is_empty() {
        if let Some(base_url_dir) = &config.base_url_dir {
            if let Some(path) = repo_path(&posix_join(base_url_dir, &[spec])) {
                push_unique(&mut out, probe_module(&path, repo, false));
            }
        }
    }
    out
}

// ─── workspace packages ───────────────────────────────────────────────────────────────────────────

struct WorkspacePackage {
    name: String,
    dir: String,
    json: JsonMap,
}

/// TypeScript's `packageCache`: the packages of a repository by name, in the order they were found.
struct WorkspacePackages(IndexMap<String, WorkspacePackage>);

fn workspace_packages(repo: &dyn RepoView) -> Rc<WorkspacePackages> {
    repo.cache().get_or_init(|| {
        let mut packages: IndexMap<String, WorkspacePackage> = IndexMap::new();
        let mut manifests: Vec<&String> = repo
            .files()
            .iter()
            .filter(|f| *f == "package.json" || f.ends_with("/package.json"))
            .collect();
        manifests.sort_by(|a, b| cmp(a, b));
        for path in manifests {
            if path.split('/').any(|part| part == "node_modules") {
                continue;
            }
            let Some(text) = repo.read_text(path) else {
                continue;
            };
            let Some(Value::Object(json)) = json_parse(&text) else {
                continue;
            };
            let Some(name) = json.get("name").and_then(Value::as_str) else {
                continue;
            };
            if packages.contains_key(name) {
                continue;
            }
            let name = name.to_string();
            packages.insert(
                name.clone(),
                WorkspacePackage {
                    name,
                    dir: dir_of(path).to_string(),
                    json,
                },
            );
        }
        WorkspacePackages(packages)
    })
}

/// Condition names, in the order we prefer them (types first: we index sources, not output).
const CONDITIONS: [&str; 6] = ["types", "import", "module", "node", "default", "require"];

/// Every string an `exports`/`imports` target can stand for, most preferred first.
fn target_strings(target: &Value, capture: &str, depth: usize) -> Vec<String> {
    if depth > 6 {
        return Vec::new();
    }
    match target {
        Value::String(target) => vec![replace_star(target, capture)],
        Value::Array(list) => list
            .iter()
            .flat_map(|t| target_strings(t, capture, depth + 1))
            .collect(),
        Value::Object(map) => {
            let entries = js_entries(map);
            let preferred = CONDITIONS
                .iter()
                .filter_map(|c| entries.iter().find(|(key, _)| key.as_str() == *c));
            let others = entries
                .iter()
                .filter(|(key, _)| !CONDITIONS.contains(&key.as_str()));
            preferred
                .chain(others)
                .flat_map(|(_, value)| target_strings(value, capture, depth + 1))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The `exports` (or `imports`) entry for `key` (`.`, `./x`, `#x`), honouring `*` patterns.
fn subpath_targets(map: &JsonMap, key: &str) -> Vec<String> {
    if let Some(target) = map.get(key) {
        return target_strings(target, "", 0);
    }
    // (pattern, capture, UTF-16 index of the pattern's `*`)
    let mut best: Option<(&str, &str, usize)> = None;
    for (pattern, _) in js_entries(map) {
        let Some(star) = pattern.find('*') else {
            continue;
        };
        let prefix = &pattern[..star];
        let suffix = &pattern[star + 1..];
        if key.len() >= prefix.len() + suffix.len()
            && key.starts_with(prefix)
            && key.ends_with(suffix)
            && best.is_none_or(|(_, _, best_star)| utf16_len(prefix) > best_star)
        {
            best = Some((
                pattern,
                &key[prefix.len()..key.len() - suffix.len()],
                utf16_len(prefix),
            ));
        }
    }
    match best {
        Some((pattern, capture, _)) => map
            .get(pattern)
            .map_or_else(Vec::new, |target| target_strings(target, capture, 0)),
        None => Vec::new(),
    }
}

/// Build-output directories mapped back to source directories.
const OUTPUT_DIRS: [&str; 6] = ["dist", "lib", "build", "out", "esm", "cjs"];

/// TypeScript's `outDirCache`: per repository and package folder, `outDir` -> `rootDir`.
#[derive(Default)]
struct OutDirCache(RefCell<HashMap<String, Rc<HashMap<String, String>>>>);

/// `/^tsconfig.*\.json$/.test(name)`: JavaScript's `.` stops at a line terminator.
fn is_tsconfig_name(name: &str) -> bool {
    name.strip_prefix("tsconfig")
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|middle| !middle.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
}

/// `outDir` -> `rootDir` of the `tsconfig*.json` files in a package's own folder (`distribution` ->
/// `source`), so an `exports` target in build output that is not in the repository maps to its source.
fn tsconfig_out_dirs(pkg_dir: &str, repo: &dyn RepoView) -> Rc<HashMap<String, String>> {
    let by_dir = repo.cache().get_or_init(OutDirCache::default);
    if let Some(dirs) = by_dir.0.borrow().get(pkg_dir) {
        return dirs.clone();
    }
    let mut dirs: HashMap<String, String> = HashMap::new();
    for path in repo.files() {
        if dir_of(path) != pkg_dir || !is_tsconfig_name(posix_basename(path)) {
            continue;
        }
        let json = parse_jsonc(repo.read_text(path).as_deref().unwrap_or(""));
        let options = json
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|json| json.get("compilerOptions"))
            .and_then(Value::as_object);
        let dir_option =
            |name: &str| match options.and_then(|o| o.get(name)).and_then(Value::as_str) {
                Some(dir) => repo_path(&posix_join(".", &[dir])),
                None => Some(String::new()),
            };
        let out = dir_option("outDir");
        let root = dir_option("rootDir");
        if let (Some(out), Some(root)) = (out, root) {
            if !out.is_empty() && !out.contains('/') {
                dirs.insert(out, root);
            }
        }
    }
    let dirs = Rc::new(dirs);
    by_dir
        .0
        .borrow_mut()
        .insert(pkg_dir.to_string(), dirs.clone());
    dirs
}

/// `path.replace(/\.d\.ts$/, "")`.
fn without_d_ts(path: &str) -> &str {
    path.strip_suffix(".d.ts").unwrap_or(path)
}

/// The source file(s) a package-relative target (`./dist/index.js`, `./src/index.ts`) stands for.
fn target_to_sources(pkg_dir: &str, target: &str, repo: &dyn RepoView) -> Vec<String> {
    let Some(path) = repo_path(&posix_join(pkg_dir, &[target])) else {
        return Vec::new();
    };
    let direct = probe_module(&path, repo, false);
    if !direct.is_empty() {
        return direct;
    }
    let Some(rel) = repo_path(&posix_join(".", &[target])) else {
        return Vec::new();
    };
    let mut parts = rel.split('/');
    // `"".split("/")` is `[""]`: there is always a first part
    let first = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    let join_rest = |middle: &str| {
        let mut segments = vec![middle];
        segments.extend(rest.iter().copied());
        repo_path(&posix_join(pkg_dir, &segments))
    };
    if let Some(out_dir) = tsconfig_out_dirs(pkg_dir, repo).get(first) {
        let files = match join_rest(out_dir) {
            Some(mapped) => probe_module(without_d_ts(&mapped), repo, false),
            None => Vec::new(),
        };
        if !files.is_empty() {
            return files;
        }
    }
    if OUTPUT_DIRS.contains(&first) {
        for source in ["src", "source", ""] {
            let Some(mapped) = join_rest(source) else {
                continue;
            };
            let files = probe_module(without_d_ts(&mapped), repo, false);
            if !files.is_empty() {
                return files;
            }
        }
    }
    Vec::new()
}

fn resolve_workspace(spec: &str, repo: &dyn RepoView) -> Vec<String> {
    let packages = workspace_packages(repo);
    if packages.0.is_empty() {
        return Vec::new();
    }
    // The longest package name that is the specifier or a prefix of it (`@scope/pkg/sub`).
    let mut found: Option<&WorkspacePackage> = None;
    for pkg in packages.0.values() {
        let names_it = spec == pkg.name
            || spec
                .strip_prefix(pkg.name.as_str())
                .is_some_and(|rest| rest.starts_with('/'));
        if names_it && found.is_none_or(|m| utf16_len(&pkg.name) > utf16_len(&m.name)) {
            found = Some(pkg);
        }
    }
    let Some(WorkspacePackage { name, dir, json }) = found else {
        return Vec::new();
    };
    // "" or "/x/y"
    let sub = &spec[name.len()..];
    let mut out: Vec<String> = Vec::new();
    if let Some(exports) = json.get("exports") {
        let key = if sub.is_empty() {
            ".".to_string()
        } else {
            format!(".{sub}")
        };
        let subpaths = exports
            .as_object()
            .filter(|map| map.keys().any(|k| k.starts_with('.')));
        let targets = match subpaths {
            Some(map) => subpath_targets(map, &key),
            None if sub.is_empty() => {
                let mut map = JsonMap::new();
                map.insert(".".to_string(), exports.clone());
                subpath_targets(&map, &key)
            }
            None => Vec::new(),
        };
        for target in targets {
            push_unique(&mut out, target_to_sources(dir, &target, repo));
        }
        if !out.is_empty() {
            return out;
        }
    }
    if sub.is_empty() {
        for field in ["types", "typings", "module", "main"] {
            if let Some(value) = json.get(field).and_then(Value::as_str) {
                push_unique(&mut out, target_to_sources(dir, value, repo));
            }
        }
        for entry in ["src/index", "index"] {
            let path = repo_path(&posix_join(dir, &[entry])).unwrap_or_default();
            push_unique(&mut out, probe_module(&path, repo, false));
        }
    } else {
        for root in ["", "src"] {
            if let Some(path) = repo_path(&posix_join(dir, &[root, sub])) {
                push_unique(&mut out, probe_module(&path, repo, false));
            }
        }
    }
    out
}

/// `package.json` `imports` (`#internal/x`) of the nearest package.json above `from_file`.
fn resolve_subpath_import(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<String> {
    let mut dir = dir_of(from_file).to_string();
    loop {
        let manifest = if dir.is_empty() {
            "package.json".to_string()
        } else {
            format!("{dir}/package.json")
        };
        // an unreadable manifest: keep looking upwards
        let json = repo.read_text(&manifest).and_then(|text| json_parse(&text));
        if let Some(imports) = json
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|json| json.get("imports"))
        {
            let mut out: Vec<String> = Vec::new();
            let targets = imports
                .as_object()
                .map_or_else(Vec::new, |map| subpath_targets(map, spec));
            for target in targets {
                push_unique(&mut out, target_to_sources(&dir, &target, repo));
            }
            return out;
        }
        if dir.is_empty() {
            return Vec::new();
        }
        dir = dir_of(&dir).to_string();
    }
}

/// Repository files a bare specifier stands for (tsconfig `paths`/`baseUrl`, workspace packages, `#imports`).
pub fn resolve_bare_specifier(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<String> {
    if spec.starts_with('#') {
        return resolve_subpath_import(spec, from_file, repo);
    }
    if let Some(config) = paths_config_for(repo, from_file) {
        let via_paths = resolve_with_paths(spec, &config, repo);
        if !via_paths.is_empty() {
            return via_paths;
        }
    }
    resolve_workspace(spec, repo)
}
