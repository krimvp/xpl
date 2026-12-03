//! Port of `packages/cli/src/repo-name.ts`.
//!
//! The name an explainer gives the repository (`Explainer.repo.name`, the label of the repo node) when
//! `xpl new` is not told with `--repo`. In this order:
//!
//!   1. `name` in package.json
//!   2. the last element of the module path in go.mod (`example.com/jobrunner/v2` -> `jobrunner`)
//!   3. `name` under `[project]` in pyproject.toml
//!   4. `name` under `[package]` in Cargo.toml
//!   5. the project's `artifactId` in pom.xml
//!   6. the base name of the git remote (`origin`, else the first one), without `.git`
//!   7. the name of the directory

use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value;
use xpl_core::util::js_trim;

use crate::fsutil::read_utf8;
use crate::node_path::{basename, join};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoName {
    pub name: String,
    /// Where it came from: `package.json`, `go.mod`, `pyproject.toml`, `Cargo.toml`, `pom.xml`, `git remote`,
    /// `directory name`.
    pub source: String,
}

// `\s` and `\S` of a JavaScript regular expression: Unicode white space, the line ends, and U+FEFF.
const S: &str = r"[\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
const NOT_S: &str = r"[^\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
// `.` of a JavaScript regular expression: anything but a line end.
const DOT: &str = r"[^\n\r\u{2028}\u{2029}]";

fn re(pattern: &str) -> Regex {
    let pattern = pattern
        .replace(r"\s", S)
        .replace(r"\S", NOT_S)
        .replace("~.", DOT);
    Regex::new(&pattern).expect("a valid pattern")
}

fn read(root: &str, file: &str) -> Option<String> {
    read_utf8(&join(&[root, file])).ok()
}

/// `name` of a package.json, when it has a non-empty one.
fn from_package_json(text: Option<&str>) -> Option<String> {
    let data: Value = serde_json::from_str(text?).ok()?;
    let name = js_trim(data.as_object()?.get("name")?.as_str()?);
    (!name.is_empty()).then(|| name.to_string())
}

/// Last element of the `module` path of a go.mod, skipping a major-version suffix (`/v2`).
fn from_go_mod(text: Option<&str>) -> Option<String> {
    static MODULE_RE: LazyLock<Regex> =
        LazyLock::new(|| re(r#"^\s*module\s+(?:"([^"]+)"|`([^`]+)`|(\S+))"#));
    for line in text?.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(found) = MODULE_RE.captures(line) else {
            continue;
        };
        let path = found
            .get(1)
            .or(found.get(2))
            .or(found.get(3))
            .map_or("", |m| m.as_str())
            .trim_end_matches('/');
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        let last = parts.last().copied()?;
        let major = last.len() > 1
            && last.starts_with('v')
            && last[1..].bytes().all(|b| b.is_ascii_digit());
        if major && parts.len() > 1 {
            return Some(parts[parts.len() - 2].to_string());
        }
        return Some(last.to_string());
    }
    None
}

/// `name = "..."` in one table of a TOML file (a small reader: no other TOML is needed).
fn from_toml_table(text: Option<&str>, wanted: &str) -> Option<String> {
    static HEADER_RE: LazyLock<Regex> = LazyLock::new(|| re(r"^\[\s*([^\]]+?)\s*\]\s*(?:#~.*)?$"));
    static NAME_RE: LazyLock<Regex> =
        LazyLock::new(|| re(r#"^name\s*=\s*(?:"([^"]*)"|'([^']*)')"#));
    let mut table = String::new();
    for raw in text?.split('\n') {
        let line = js_trim(raw.strip_suffix('\r').unwrap_or(raw));
        if let Some(header) = HEADER_RE.captures(line) {
            table = header[1].to_string();
            continue;
        }
        if table != wanted {
            continue;
        }
        if let Some(name) = NAME_RE.captures(line) {
            let value = js_trim(name.get(1).or(name.get(2)).map_or("", |m| m.as_str()));
            return (!value.is_empty()).then(|| value.to_string());
        }
    }
    None
}

/// The project's own `<artifactId>` in a pom.xml: not the parent's, not a dependency's or a plugin's.
fn from_pom(text: Option<&str>) -> Option<String> {
    static COMMENT_RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)<!--.*?-->"));
    // the back-reference of the TypeScript pattern, written out: one alternative per element name
    static NESTED_RE: LazyLock<Regex> = LazyLock::new(|| {
        let names = [
            "parent",
            "dependencies",
            "dependencyManagement",
            "build",
            "profiles",
            "modules",
        ];
        let alternatives: Vec<String> = names
            .iter()
            .map(|name| format!(r"<{name}(?-u:\b).*?</{name}>"))
            .collect();
        re(&format!("(?s){}", alternatives.join("|")))
    });
    static ARTIFACT_RE: LazyLock<Regex> =
        LazyLock::new(|| re(r"<artifactId>\s*([^<\s]+)\s*</artifactId>"));
    let own = COMMENT_RE.replace_all(text?, "");
    let own = NESTED_RE.replace_all(&own, "");
    Some(ARTIFACT_RE.captures(&own)?[1].to_string())
}

/// `git <args>` in `root`: its output without the white space around it, or `None` when git fails, is
/// missing, or takes more than 5 seconds. Reads the environment of the process, as the TypeScript does.
fn git(root: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(5000);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut stdout = Vec::new();
    std::io::Read::read_to_end(&mut child.stdout.take()?, &mut stdout).ok()?;
    Some(js_trim(&String::from_utf8_lossy(&stdout)).to_string())
}

/// `https://host/acme/widget.git`, `git@host:acme/widget.git`, `/srv/git/widget/` -> `widget`.
pub fn remote_base_name(url: &str) -> Option<String> {
    let cleaned = js_trim(url).trim_end_matches(['/', '\\']);
    let cleaned = cleaned.strip_suffix(".git").unwrap_or(cleaned);
    let last = cleaned.rsplit(['/', ':', '\\']).next()?;
    (!last.is_empty()).then(|| last.to_string())
}

fn from_git_remote(root: &str) -> Option<String> {
    let mut url = git(root, &["remote", "get-url", "origin"]).filter(|url| !url.is_empty());
    if url.is_none() {
        let remotes = git(root, &["remote"])?;
        // `split(/\s+/)[0]`: the output is trimmed, so the first word, or nothing
        let first = remotes
            .split(|c: char| xpl_core::util::is_js_whitespace(c))
            .next()
            .filter(|first| !first.is_empty())?;
        url = git(root, &["remote", "get-url", first]).filter(|url| !url.is_empty());
    }
    remote_base_name(&url?)
}

/// The repository name for `root` (see the file header for the order of the sources).
pub fn detect_repo_name(root: &str) -> RepoName {
    let from_files = [
        (
            "package.json",
            from_package_json(read(root, "package.json").as_deref()),
        ),
        ("go.mod", from_go_mod(read(root, "go.mod").as_deref())),
        (
            "pyproject.toml",
            from_toml_table(read(root, "pyproject.toml").as_deref(), "project"),
        ),
        (
            "Cargo.toml",
            from_toml_table(read(root, "Cargo.toml").as_deref(), "package"),
        ),
        ("pom.xml", from_pom(read(root, "pom.xml").as_deref())),
    ];
    for (source, name) in from_files {
        // `if (name)`: an empty name counts as none
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            return RepoName {
                name,
                source: source.to_string(),
            };
        }
    }
    if let Some(name) = from_git_remote(root) {
        return RepoName {
            name,
            source: "git remote".to_string(),
        };
    }
    let name = basename(root);
    RepoName {
        name: if name.is_empty() { "repo" } else { name }.to_string(),
        source: "directory name".to_string(),
    }
}
