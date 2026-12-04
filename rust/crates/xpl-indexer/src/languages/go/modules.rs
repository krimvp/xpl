//! Port of `packages/indexer/src/languages/go/modules.ts`.
//!
//! Go modules: import path -> package directory (ARCHITECTURE.md §3, "Go module path from `go.mod` -> package
//! dir").
//!
//! Every `go.mod` of the repository is read (and cached per repository view): its `module` path maps
//! `module/path/x` to the directory `x` next to the go.mod, and local `replace` directives (`replace a/b =>
//! ../b`) map their target. A repository with several modules (a workspace, a monorepo) resolves imports
//! between them. The standard library and external modules resolve to nothing.

use std::sync::LazyLock;

use indexmap::IndexSet;
use regex::Regex;
use xpl_core::util::{cmp, is_js_whitespace, js_trim, utf16_len};
use xpl_core::FilePath;

use crate::files::{node_join, posix_normalize};
use crate::languages::types::RepoView;

/// The first character that cannot be part of an identifier.
static NOT_IDENTIFIER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}_]").expect("a valid pattern"));

/// `go-redis` -> `redis`, `yaml.v3` -> `yaml`, `mypkg-go` -> `mypkg`: what goimports takes for a package name.
fn identifier_base(element: &str) -> &str {
    let base = element.strip_prefix("go-").unwrap_or(element);
    let name = match NOT_IDENTIFIER_RE.find(base) {
        Some(cut) => &base[..cut.start()],
        None => base,
    };
    if name.is_empty() {
        element
    } else {
        name
    }
}

/// `/^v\d+$/`
fn is_major_version(element: &str) -> bool {
    element
        .strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// The package name(s) an import without an alias is assumed to have, derived from the import path like
/// goimports does (the `package` clause of the target is not consulted: `extract` cannot see other files): the
/// last path element, minus a `go-` prefix and anything from the first character that cannot be part of an
/// identifier (`gopkg.in/yaml.v3` -> `yaml`). A last element `vN` is ambiguous: `example.com/x/redis/v9` is the
/// major version of package `redis`, while a directory called `v1` (`example.com/x/api/v1`) is package `v1`.
/// Both names are returned for it, the version-suffix reading first.
pub fn assumed_package_names(import_path: &str) -> Vec<&str> {
    let parts: Vec<&str> = import_path.split('/').collect();
    let last = parts[parts.len() - 1];
    if is_major_version(last) && parts.len() > 1 {
        return vec![identifier_base(parts[parts.len() - 2]), last];
    }
    vec![identifier_base(last)]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replace {
    /// Module path being replaced.
    pub from: String,
    /// Repository directory it is replaced by.
    pub dir: String,
}

/// What one `go.mod` says that matters here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoMod {
    /// Repository-relative directory of the go.mod (`""` = the root).
    pub dir: String,
    pub module: String,
    pub replaces: Vec<Replace>,
}

fn is_quote(ch: char) -> bool {
    ch == '"' || ch == '`'
}

/// `s.replace(/^["`]|["`]$/g, "")`: one quote off the start, and one off the end of what is left.
fn unquote(s: &str) -> &str {
    let s = s.strip_prefix(is_quote).unwrap_or(s);
    s.strip_suffix(is_quote).unwrap_or(s)
}

/// `dir` joined with `path`, in repository form (`""` for the root).
fn join_dir(dir: &str, path: &str) -> String {
    let joined = posix_normalize(&node_join(dir, &[path]));
    if joined == "." {
        String::new()
    } else {
        joined
    }
}

/// `s.trim().split(/\s+/)[0] ?? ""`
fn first_word(s: &str) -> &str {
    js_trim(s).split(is_js_whitespace).next().unwrap_or("")
}

/// `old [version] => new [version]`, local targets only.
fn parse_replace(spec: &str, dir: &str) -> Option<Replace> {
    let arrow = spec.find("=>")?;
    let from = unquote(first_word(&spec[..arrow]));
    let to = unquote(first_word(&spec[arrow + 2..]));
    if from.is_empty()
        || !(to == "." || to == ".." || to.starts_with("./") || to.starts_with("../"))
    {
        return None;
    }
    Some(Replace {
        from: from.to_string(),
        dir: join_dir(dir, to),
    })
}

/// JavaScript's `\s`, which `regex` spells differently (U+FEFF is in, U+0085 is out).
const JS_S: &str = r"\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
/// The characters JavaScript's `.` does not match.
const JS_NEWLINES: &str = r"\n\r\u{2028}\u{2029}";

/// `/\r?\n/`
static LINE_BREAK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\r?\n").expect("a valid pattern"));
/// `/\/\/.*$/`
static COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"//[^{JS_NEWLINES}]*$")).expect("a valid pattern"));
/// `/^module\s+(\S+)/`
static MODULE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^module[{JS_S}]+([^{JS_S}]+)")).expect("a valid pattern")
});
/// `/^replace\s*\(\s*$/`
static REPLACE_BLOCK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^replace[{JS_S}]*\([{JS_S}]*$")).expect("a valid pattern")
});
/// `/^replace\s+(.+)$/`
static REPLACE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^replace[{JS_S}]+([^{JS_NEWLINES}]+)$")).expect("a valid pattern")
});

/// Parse a `go.mod` located in repository directory `dir`; `None` when it has no `module` line.
pub fn parse_go_mod(text: &str, dir: &str) -> Option<GoMod> {
    let mut module: Option<String> = None;
    let mut replaces: Vec<Replace> = Vec::new();
    let mut in_replace_block = false;
    for raw in LINE_BREAK_RE.split(text) {
        let line = match COMMENT_RE.find(raw) {
            Some(comment) => &raw[..comment.start()],
            None => raw,
        };
        let line = js_trim(line);
        if line.is_empty() {
            continue;
        }
        if in_replace_block {
            if line.starts_with(')') {
                in_replace_block = false;
            } else if let Some(replace) = parse_replace(line, dir) {
                replaces.push(replace);
            }
            continue;
        }
        if let Some(module_line) = MODULE_RE.captures(line) {
            if module.is_none() {
                module = Some(unquote(&module_line[1]).to_string());
            }
            continue;
        }
        if REPLACE_BLOCK_RE.is_match(line) {
            in_replace_block = true;
            continue;
        }
        if let Some(replace_line) = REPLACE_RE.captures(line) {
            if let Some(replace) = parse_replace(&replace_line[1], dir) {
                replaces.push(replace);
            }
        }
    }
    module.map(|module| GoMod {
        dir: dir.to_string(),
        module,
        replaces,
    })
}

/// The part of `spec` below `base` (`""` when equal), or `None` when `spec` is not `base` or inside it.
fn below<'a>(spec: &'a str, base: &str) -> Option<&'a str> {
    if spec == base {
        return Some("");
    }
    spec.strip_prefix(base)?.strip_prefix('/')
}

fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..i],
        None => "",
    }
}

/// Number of leading path segments two directories share.
fn shared_segments(a: &str, b: &str) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    a.split('/')
        .zip(b.split('/'))
        .take_while(|(a, b)| a == b)
        .count()
}

/// All go.mod files of a repository view.
struct GoModules {
    mods: Vec<GoMod>,
}

impl GoModules {
    fn new(repo: &dyn RepoView) -> GoModules {
        let mut mods: Vec<GoMod> = Vec::new();
        for path in repo.files() {
            if path != "go.mod" && !path.ends_with("/go.mod") {
                continue;
            }
            let Some(text) = repo.read_text(path) else {
                continue;
            };
            if let Some(module) = parse_go_mod(&text, dir_of(path)) {
                mods.push(module);
            }
        }
        mods.sort_by(|a, b| cmp(&a.dir, &b.dir));
        GoModules { mods }
    }

    fn size(&self) -> usize {
        self.mods.len()
    }

    /// The go.mod that governs files of `dir`: the one in the closest ancestor directory.
    fn nearest(&self, dir: &str) -> Option<&GoMod> {
        let mut best: Option<&GoMod> = None;
        for module in &self.mods {
            let covers = module.dir.is_empty()
                || dir == module.dir
                || dir
                    .strip_prefix(module.dir.as_str())
                    .is_some_and(|rest| rest.starts_with('/'));
            if covers && best.is_none_or(|best| utf16_len(&module.dir) > utf16_len(&best.dir)) {
                best = Some(module);
            }
        }
        best
    }

    /// Repository directories the import path `spec` (used in a file of `from_dir`) may name, best first.
    fn dirs_for(&self, spec: &str, from_dir: &str) -> Vec<String> {
        let mut out: IndexSet<String> = IndexSet::new();
        // A local `replace` of the importer's module wins.
        if let Some(nearest) = self.nearest(from_dir) {
            for replace in &nearest.replaces {
                if let Some(rest) = below(spec, &replace.from) {
                    out.insert(join_dir(&replace.dir, rest));
                }
            }
        }
        // Then the module whose path is the longest prefix of the import path (the closest one on a tie).
        let mut matches: Vec<(&GoMod, &str)> = Vec::new();
        for module in &self.mods {
            if let Some(rest) = below(spec, &module.module) {
                matches.push((module, rest));
            }
        }
        matches.sort_by(|a, b| {
            utf16_len(&b.0.module)
                .cmp(&utf16_len(&a.0.module))
                .then_with(|| {
                    shared_segments(&b.0.dir, from_dir).cmp(&shared_segments(&a.0.dir, from_dir))
                })
        });
        for (module, rest) in matches {
            out.insert(join_dir(&module.dir, rest));
        }
        out.into_iter().collect()
    }
}

/// `posix.basename(path)`
fn basename(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    &path[path.rfind('/').map_or(0, |i| i + 1)..]
}

/// The `.go` files of a package directory, best import target first: the file named like the directory
/// (`queue/queue.go`), then the other files, `doc.go` last. Test files only when the importer is a test.
fn package_files(repo: &dyn RepoView, dir: &str, include_tests: bool) -> Vec<FilePath> {
    let all: Vec<&FilePath> = repo
        .files_in_dir(dir)
        .iter()
        .filter(|f| f.ends_with(".go"))
        .collect();
    let namesake = format!("{}.go", if dir.is_empty() { "" } else { basename(dir) });
    let rank = |file: &str| -> u8 {
        let base = basename(file);
        if base == namesake {
            0
        } else if base == "doc.go" {
            2
        } else {
            1
        }
    };
    let mut production: Vec<&FilePath> = all
        .iter()
        .copied()
        .filter(|f| !f.ends_with("_test.go"))
        .collect();
    // stable: files of one rank keep their order
    production.sort_by_key(|file| rank(file));
    let mut out: Vec<FilePath> = production.into_iter().cloned().collect();
    if include_tests {
        out.extend(
            all.iter()
                .copied()
                .filter(|f| f.ends_with("_test.go"))
                .cloned(),
        );
    }
    out
}

/// The repository files of the package an import path names, as seen from `from_file`: every `.go` file of the
/// package directory (test files only for test importers), or `[]` for the standard library and external modules.
pub fn resolve_go_module(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
    let modules = repo.cache().get_or_init(|| GoModules::new(repo));
    if modules.size() == 0 || spec.is_empty() {
        return Vec::new();
    }
    let include_tests = from_file.ends_with("_test.go");
    for dir in modules.dirs_for(spec, dir_of(from_file)) {
        let files = package_files(repo, &dir, include_tests);
        if !files.is_empty() {
            return files;
        }
    }
    Vec::new()
}
