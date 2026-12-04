//! Port of `packages/indexer/src/languages/python/modules.ts`.
//!
//! `resolve_module` for Python: dotted module names to repository files.
//!
//! Absolute `a.b.c` is looked up as `a/b/c.py` / `a/b/c/__init__.py` (plus `.pyi` stubs) under a list of
//! source roots, the first root that has it wins:
//!
//! 1. the repository root and `src/` (src layout);
//! 2. the directories above the importing file (and their `src/`) that are not packages: Python puts the
//!    directory of a script (and pytest the rootdir of a test) on `sys.path`, so `tests/test_a.py` can
//!    `import helpers` from `tests/helpers.py`. Package directories are skipped: `pkg/queue.py` does not
//!    make `import queue` mean the module next to it;
//! 3. every directory that directly contains a top-level package (`D/pkg/__init__.py`, D not a package
//!    itself), nearest to the importing file first: monorepos with several projects;
//! 4. namespace packages (no `__init__.py`) in any other directory: a dotted name of two or more parts
//!    that ends a repository path (`a.b` -> `libs/x/a/b.py`), the match nearest to the importing file. Not
//!    for names that start like a standard library module (`logging.handlers` is not `myapp/logging/
//!    handlers.py`).
//!
//! Relative specs (`.x`, `..pkg.y`, `.`) start at the directory of the importing file and go up one
//! directory per extra dot; `.` alone is the package itself (`__init__.py`). Anything else - the standard
//! library, third-party packages, names that leave the repository - resolves to nothing.
//!
//! Namespace packages need no `__init__.py`: only the module file has to exist.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use xpl_core::util::{cmp, js_trim, utf16_len};
use xpl_core::FilePath;

use crate::languages::types::RepoView;

use super::ast::DOTTED_NAME;
use super::shapes::only_dots;

fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        None => "",
        Some(i) => &path[..i],
    }
}

fn join(dir: &str, rest: &str) -> String {
    if dir.is_empty() {
        return rest.to_string();
    }
    if rest.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{rest}")
    }
}

/// The files that are the module at `base` (`a/b/c`): package, module, then stubs. `""` is the root package.
/// Never `from` itself: a module does not import itself (`from abc import ABC` in an `abc.py` at the root, or
/// `from dbm import ndbm` in `dbm/__init__.py`, name something else), and a binding that resolved to its own
/// file would have the resolver looking that name up in that file, again and again.
fn probe(base: &str, repo: &dyn RepoView, from: &str) -> Vec<FilePath> {
    let candidates = if base.is_empty() {
        vec!["__init__.py".to_string(), "__init__.pyi".to_string()]
    } else {
        vec![
            format!("{base}/__init__.py"),
            format!("{base}.py"),
            format!("{base}/__init__.pyi"),
            format!("{base}.pyi"),
        ]
    };
    candidates
        .into_iter()
        .filter(|c| c != from && repo.files().contains(c))
        .collect()
}

fn is_package_dir(dir: &str, repo: &dyn RepoView) -> bool {
    if dir.is_empty() {
        repo.files().contains("__init__.py") || repo.files().contains("__init__.pyi")
    } else {
        repo.files().contains(&format!("{dir}/__init__.py"))
            || repo.files().contains(&format!("{dir}/__init__.pyi"))
    }
}

/// `/(^|\/)__init__\.pyi?$/.test(file)`.
pub(super) fn is_init_file(file: &str) -> bool {
    let Some(dir) = file
        .strip_suffix("__init__.py")
        .or_else(|| file.strip_suffix("__init__.pyi"))
    else {
        return false;
    };
    dir.is_empty() || dir.ends_with('/')
}

/// `file` without its `.py` / `.pyi` (`/\.pyi?$/`); `None` when it has neither.
fn strip_py(file: &str) -> Option<&str> {
    file.strip_suffix(".py")
        .or_else(|| file.strip_suffix(".pyi"))
}

/// What `source_roots` found for a repository: TypeScript's `sourceRootCache`.
struct SourceRoots(Vec<String>);

/// Directories that directly contain a top-level package (a package whose parent is not a package).
fn source_roots(repo: &dyn RepoView) -> std::rc::Rc<SourceRoots> {
    repo.cache().get_or_init(|| {
        let mut found: Vec<String> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for file in repo.files() {
            if !is_init_file(file) {
                continue;
            }
            let pkg = dir_of(file);
            if pkg.is_empty() {
                continue; // the repository root is itself a package: nothing above it
            }
            let parent = dir_of(pkg);
            if !is_package_dir(parent, repo) && seen.insert(parent) {
                found.push(parent.to_string());
            }
        }
        found.sort_by(|a, b| cmp(a, b));
        SourceRoots(found)
    })
}

/// Number of leading path segments two directories share.
fn shared_segments(a: &str, b: &str) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    a.split('/')
        .zip(b.split('/'))
        .take_while(|(x, y)| x == y)
        .count()
}

/// Top-level names of the standard library (Python 3.11, public ones): never resolved by path suffix.
static STDLIB: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "abc aifc antigravity argparse array ast asynchat asyncio asyncore atexit audioop base64 bdb binascii bisect
builtins bz2 cProfile calendar cgi cgitb chunk cmath cmd code codecs codeop collections colorsys compileall
concurrent configparser contextlib contextvars copy copyreg crypt csv ctypes curses dataclasses datetime dbm
decimal difflib dis distutils doctest email encodings ensurepip enum errno faulthandler fcntl filecmp
fileinput fnmatch fractions ftplib functools gc genericpath getopt getpass gettext glob graphlib grp gzip
hashlib heapq hmac html http idlelib imaplib imghdr imp importlib inspect io ipaddress itertools json keyword
lib2to3 linecache locale logging lzma mailbox mailcap marshal math mimetypes mmap modulefinder msilib msvcrt
multiprocessing netrc nis nntplib nt ntpath nturl2path numbers opcode operator optparse os ossaudiodev
pathlib pdb pickle pickletools pipes pkgutil platform plistlib poplib posix posixpath pprint profile pstats
pty pwd py_compile pyclbr pydoc pydoc_data pyexpat queue quopri random re readline reprlib resource
rlcompleter runpy sched secrets select selectors shelve shlex shutil signal site smtpd smtplib sndhdr socket
socketserver spwd sqlite3 sre_compile sre_constants sre_parse ssl stat statistics string stringprep struct
subprocess sunau symtable sys sysconfig syslog tabnanny tarfile telnetlib tempfile termios textwrap this
threading time timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle turtledemo types
typing unicodedata unittest urllib uu uuid venv warnings wave weakref webbrowser winreg winsound wsgiref
xdrlib xml xmlrpc zipapp zipfile zipimport zlib zoneinfo"
        .split_ascii_whitespace()
        .collect()
});

/// What `suffix_index` built for a repository: TypeScript's `suffixCache`.
struct SuffixIndex(HashMap<String, Vec<String>>);

/// Every dotted suffix of two or more parts of a module's path -> the module's path (`libs/a/b`). Built lazily.
fn suffix_index(repo: &dyn RepoView) -> std::rc::Rc<SuffixIndex> {
    repo.cache().get_or_init(|| {
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        for file in repo.files() {
            let Some(mut base) = strip_py(file) else {
                continue;
            };
            if let Some(package) = base.strip_suffix("/__init__") {
                base = package;
            }
            let parts: Vec<&str> = base.split('/').collect();
            for i in 0..parts.len() - 1 {
                let key = parts[i..].join(".");
                let list = map.entry(key).or_default();
                if !list.iter().any(|b| b == base) {
                    list.push(base.to_string());
                }
            }
        }
        SuffixIndex(map)
    })
}

/// A module found by path suffix in any directory (see 4. above): the candidate nearest to `from_file`.
fn resolve_by_suffix(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
    let mut parts = spec.split('.');
    let first = parts.next().unwrap_or_default();
    if parts.next().is_none() || STDLIB.contains(first) {
        return Vec::new();
    }
    let index = suffix_index(repo);
    let Some(candidates) = index.0.get(spec) else {
        return Vec::new();
    };
    let here = dir_of(from_file);
    let mut nearest: Vec<&String> = candidates.iter().collect();
    nearest.sort_by(|a, b| {
        shared_segments(dir_of(b), here)
            .cmp(&shared_segments(dir_of(a), here))
            .then_with(|| utf16_len(a).cmp(&utf16_len(b)))
            .then_with(|| cmp(a, b))
    });
    for base in nearest {
        let found = probe(base, repo, from_file);
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

fn candidate_roots(from_file: &str, repo: &dyn RepoView) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |root: String| {
        if seen.insert(root.clone()) {
            roots.push(root);
        }
    };
    add(String::new());
    add("src".to_string());
    let mut dir = dir_of(from_file);
    while !dir.is_empty() {
        if !is_package_dir(dir, repo) {
            add(dir.to_string());
            add(format!("{dir}/src"));
        }
        dir = dir_of(dir);
    }
    let here = dir_of(from_file);
    let source = source_roots(repo);
    let mut nearest: Vec<&String> = source.0.iter().collect();
    nearest.sort_by(|a, b| {
        shared_segments(b, here)
            .cmp(&shared_segments(a, here))
            .then_with(|| cmp(a, b))
    });
    for root in nearest {
        add(root.clone());
    }
    roots
}

fn resolve_relative(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
    let dots = spec.bytes().take_while(|b| *b == b'.').count();
    let rest = &spec[dots..];
    if !rest.is_empty() && !DOTTED_NAME.is_match(rest) {
        return Vec::new();
    }
    let mut dir = dir_of(from_file);
    for _ in 1..dots {
        if dir.is_empty() {
            return Vec::new(); // leaves the repository
        }
        dir = dir_of(dir);
    }
    probe(&join(dir, &rest.replace('.', "/")), repo, from_file)
}

fn resolve_absolute(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
    if !DOTTED_NAME.is_match(spec) {
        return Vec::new();
    }
    let rel = spec.replace('.', "/");
    for root in candidate_roots(from_file, repo) {
        let found = probe(&join(&root, &rel), repo, from_file);
        if !found.is_empty() {
            return found;
        }
    }
    resolve_by_suffix(spec, from_file, repo)
}

pub fn resolve_python_module(spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
    let s = js_trim(spec);
    if s.is_empty() {
        return Vec::new();
    }
    if s.starts_with('.') {
        resolve_relative(s, from_file, repo)
    } else {
        resolve_absolute(s, from_file, repo)
    }
}

/// The specifier of the submodule `name` of `module` (`from pkg import name` may import the module
/// `pkg.name`): `pkg` + `sub` -> `pkg.sub`, `.` + `x` -> `.x`, `..pkg` + `y` -> `..pkg.y`.
pub fn python_submodule_spec(module: &str, name: &str) -> Option<String> {
    if !DOTTED_NAME.is_match(name) || name.contains('.') {
        return None;
    }
    Some(if only_dots(module) {
        format!("{module}{name}")
    } else {
        format!("{module}.{name}")
    })
}
