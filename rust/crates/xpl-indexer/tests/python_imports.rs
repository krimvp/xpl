//! Port of `packages/indexer/test/python-imports.test.ts`.
//!
//! Left for whoever ports `build.ts` and the resolver (they read `index.refs`):
//! - "type-only imports give `type-ref` references instead of `import`, for names, modules and star imports";
//! - "indexes modules that import themselves, or that a package star-imports and that import the package
//!   back, without looping";
//! - "Python import cycles do not loop": "a package that star-imports a module which does `from pkg import
//!   submodule`", "two modules that import each other's name";
//! - "Python submodule imports": "modules and subpackages, absolute and relative, with or without an alias",
//!   "a name the package defines wins over a submodule of the same name; ...";
//! - "Python heuristic resolution end to end": all four tests.

mod common;
mod python_support;

use std::collections::HashMap;
use std::rc::Rc;

use common::extract;
use indexmap::IndexSet;
use python_support::{json, src};
use serde_json::{json, Value};
use xpl_core::util::{utf16_len, utf16_slice};
use xpl_core::FilePath;
use xpl_indexer::languages::types::{LanguagePack, PackCache, RepoView};
use xpl_indexer::languages::PYTHON_PACK;

/// The bindings of `source` without their sites, plus the text each site covers.
fn bindings_of(source: &str) -> Value {
    let facts = extract("a.py", source);
    let lines: Vec<&str> = source.split('\n').collect();
    let rows: Vec<Value> = facts
        .imports
        .iter()
        .map(|binding| {
            let s = binding.site;
            let line = lines[(s.start_line - 1) as usize];
            let end = if s.start_line == s.end_line {
                s.end_col as usize
            } else {
                utf16_len(line)
            };
            let mut row = json(binding);
            let fields = row.as_object_mut().unwrap();
            fields.shift_remove("site");
            fields.insert(
                "at".to_string(),
                json!(utf16_slice(line, (s.start_col - 1) as usize, end)),
            );
            row
        })
        .collect();
    Value::Array(rows)
}

// ─── Python import bindings ─────────────────────────────────────────────────────────────────────

#[test]
fn import_a_b_c_binds_the_dotted_name_import_a_b_as_x_binds_x_to_the_module_a_b() {
    assert_eq!(
        bindings_of(&src(&[
            "import a",
            "import a.b.c",
            "import a.b as x",
            "import d, e as f"
        ])),
        json!([
            { "localName": "a", "module": "a", "at": "a" },
            { "localName": "a.b.c", "module": "a.b.c", "at": "a.b.c" },
            { "localName": "x", "module": "a.b", "at": "a.b as x" },
            { "localName": "d", "module": "d", "at": "d" },
            { "localName": "f", "module": "e", "at": "e as f" },
        ])
    );
}

#[test]
fn from_a_b_import_c_d_as_e_binds_names_of_the_module_the_site_is_the_imported_name() {
    assert_eq!(
        bindings_of(&src(&["from a.b import c, d as e"])),
        json!([
            { "localName": "c", "module": "a.b", "importedName": "c", "at": "c" },
            { "localName": "e", "module": "a.b", "importedName": "d", "at": "d as e" },
        ])
    );
}

#[test]
fn relative_imports_keep_their_dots_in_the_module_specifier_from_dot_import_x_binds_the_sibling_module(
) {
    assert_eq!(
        bindings_of(&src(&[
            "from . import x",
            "from .. import y as z",
            "from ..pkg import w",
            "from .m.n import v",
        ])),
        json!([
            // a module path of only dots names a package: x is a module in it
            { "localName": "x", "module": ".x", "at": "x" },
            { "localName": "z", "module": "..y", "at": "y as z" },
            { "localName": "w", "module": "..pkg", "importedName": "w", "at": "w" },
            { "localName": "v", "module": ".m.n", "importedName": "v", "at": "v" },
        ])
    );
}

#[test]
fn parenthesised_and_multi_line_import_lists() {
    let source = src(&["from a import (", "    b,", "    c as d,", ")"]);
    assert_eq!(
        bindings_of(&source),
        json!([
            { "localName": "b", "module": "a", "importedName": "b", "at": "b" },
            { "localName": "d", "module": "a", "importedName": "c", "at": "c as d" },
        ])
    );
}

#[test]
fn imports_anywhere_in_the_file_are_bindings_in_functions_if_type_checking_try() {
    let source = src(&[
        "if TYPE_CHECKING:",
        "    from .queue import Queue",
        "try:",
        "    import fast",
        "except ImportError:",
        "    fast = None",
        "def f():",
        "    from .late import thing",
    ]);
    let names: Vec<String> = extract("a.py", &source)
        .imports
        .iter()
        .map(|b| b.local_name.clone())
        .collect();
    assert_eq!(names, ["Queue", "fast", "thing"]);
}

#[test]
fn imports_in_the_body_of_if_type_checking_are_type_only_else_branches_not_and_other_conditions_are_not(
) {
    let source = src(&[
        "import typing as t",                 // 1
        "if TYPE_CHECKING:",                  // 2
        "    from .a import A",               // 3
        "    import b.c",                     // 4
        "    if sys.version_info >= (3, 9):", // 5
        "        from .nested import N",      // 6
        "elif t.TYPE_CHECKING:",              // 7
        "    from d import D",                // 8
        "else:",                              // 9
        "    from e import E",                // 10
        "if not TYPE_CHECKING:",              // 11
        "    from f import F",                // 12
        "if (typing.TYPE_CHECKING):",         // 13
        "    from g import G",                // 14
        "if TYPE_CHECKING and other:",        // 15
        "    from h import H",                // 16
        "def f():",                           // 17
        "    from i import I",                // 18
        "if TYPE_CHECKING:",                  // 19
        "    from j import *",                // 20
    ]);
    let facts = extract("a.py", &source);
    let imports: Vec<String> = facts
        .imports
        .iter()
        .map(|b| {
            format!(
                "{}{}",
                b.local_name,
                if b.type_only { " (type)" } else { "" }
            )
        })
        .collect();
    assert_eq!(
        imports,
        [
            "t",
            "A (type)",
            "b.c (type)",
            "N (type)",
            "D (type)",
            "E",
            "F",
            "G (type)",
            "H",
            "I",
        ]
    );
    let exports: Vec<String> = facts
        .exports
        .iter()
        .map(|e| {
            format!(
                "{} {}{}",
                e.name,
                e.module.as_deref().unwrap(),
                if e.type_only { " (type)" } else { "" }
            )
        })
        .collect();
    assert_eq!(exports, ["* j (type)"]);
}

#[test]
fn a_star_import_is_an_export_of_star_and_binds_nothing_from_future_binds_nothing() {
    let source = src(&[
        "from __future__ import annotations",
        "from x import *",
        "from .y import *",
    ]);
    let facts = extract("a.py", &source);
    assert_eq!(json(&facts.imports), json!([]));
    assert_eq!(
        json(&facts.exports),
        json!([
            { "name": "*", "module": "x", "site": { "startLine": 2, "startCol": 1, "endLine": 2, "endCol": 15 } },
            { "name": "*", "module": ".y", "site": { "startLine": 3, "startCol": 1, "endLine": 3, "endCol": 16 } },
        ])
    );
}

// ─── Python package `__init__`: submodules it imports from are attributes of the package ────────

#[test]
fn from_dot_sub_import_x_declares_sub_a_re_export_of_the_module_once_not_for_two_dots_or_a_b() {
    let source = src(&[
        "from .queue import Queue",
        "from .queue import Job",
        "from .runner.core import Runner",
        "from . import worker",
        "from ..up import x",
        "from pkg.abs import y",
        "import plain",
    ]);
    let facts = extract("pkg/__init__.py", &source);
    assert_eq!(
        json(&facts.exports),
        json!([
            { "name": "queue", "module": ".queue" },
            { "name": "runner", "module": ".runner" },
        ])
    );
    // ordinary modules have no such attributes to declare
    assert_eq!(json(&extract("pkg/other.py", &source).exports), json!([]));
    assert_eq!(extract("pkg/__init__.pyi", &source).exports.len(), 2);
}

#[test]
fn but_not_when_the_file_binds_defines_or_star_imports_that_name() {
    let source = src(&[
        "from .config import config",
        "from .settings import *",
        "from .helpers import go",
        "helpers = 1",
        "from .models import Model",
        "def models(): ...",
        "from .free import Free",
    ]);
    let facts = extract("pkg/__init__.py", &source);
    let named: Vec<_> = facts.exports.iter().filter(|e| e.name != "*").collect();
    assert_eq!(json(&named), json!([{ "name": "free", "module": ".free" }]));
}

// ─── resolveModule ──────────────────────────────────────────────────────────────────────────────

/// A `RepoView` over `paths` (no file contents).
struct Repo {
    files: IndexSet<FilePath>,
    by_dir: HashMap<String, Vec<FilePath>>,
    cache: PackCache,
}

fn repo_of(paths: &[&str]) -> Repo {
    let files: IndexSet<FilePath> = paths.iter().map(|path| path.to_string()).collect();
    let mut by_dir: HashMap<String, Vec<FilePath>> = HashMap::new();
    for path in &files {
        let dir = path.rfind('/').map_or("", |slash| &path[..slash]);
        by_dir
            .entry(dir.to_string())
            .or_default()
            .push(path.clone());
    }
    for list in by_dir.values_mut() {
        list.sort_by(|a, b| xpl_core::util::cmp(a, b));
    }
    Repo {
        files,
        by_dir,
        cache: PackCache::default(),
    }
}

impl RepoView for Repo {
    fn root(&self) -> &str {
        "/repo"
    }
    fn files(&self) -> &IndexSet<FilePath> {
        &self.files
    }
    fn files_in_dir(&self, dir: &str) -> &[FilePath] {
        self.by_dir.get(dir).map_or(&[], |list| list.as_slice())
    }
    fn read_text(&self, _path: &str) -> Option<Rc<str>> {
        None
    }
    fn cache(&self) -> &PackCache {
        &self.cache
    }
}

fn resolve(spec: &str, from: &str, repo: &Repo) -> Vec<String> {
    PYTHON_PACK.resolve_module(spec, from, repo)
}

const NONE: [&str; 0] = [];

// ─── Python resolveModule: absolute dotted modules ──────────────────────────────────────────────

fn absolute_repo() -> Repo {
    repo_of(&[
        "jobrunner/__init__.py",
        "jobrunner/queue.py",
        "jobrunner/sub/__init__.py",
        "jobrunner/sub/deep.py",
        "tests/test_a.py",
    ])
}

#[test]
fn resolves_modules_and_packages_against_the_repository_root() {
    let repo = absolute_repo();
    assert_eq!(
        resolve("jobrunner.queue", "tests/test_a.py", &repo),
        ["jobrunner/queue.py"]
    );
    assert_eq!(
        resolve("jobrunner", "tests/test_a.py", &repo),
        ["jobrunner/__init__.py"]
    );
    assert_eq!(
        resolve("jobrunner.sub", "tests/test_a.py", &repo),
        ["jobrunner/sub/__init__.py"]
    );
    assert_eq!(
        resolve("jobrunner.sub.deep", "tests/test_a.py", &repo),
        ["jobrunner/sub/deep.py"]
    );
}

#[test]
fn standard_library_third_party_and_unknown_modules_resolve_to_nothing() {
    let repo = absolute_repo();
    for spec in [
        "os",
        "os.path",
        "asyncio",
        "numpy.linalg",
        "jobrunner.missing",
        "jobrunner.queue.Queue",
    ] {
        assert_eq!(resolve(spec, "tests/test_a.py", &repo), NONE, "{spec}");
    }
}

#[test]
fn malformed_specifiers_resolve_to_nothing() {
    let repo = absolute_repo();
    for spec in ["", " ", "a..b", "a-b", "1a", "a.", "..."] {
        assert_eq!(resolve(spec, "tests/test_a.py", &repo), NONE, "{spec:?}");
    }
}

#[test]
fn prefers_a_package_to_a_module_of_the_same_name_and_lists_stubs_after_their_source() {
    let both = repo_of(&["a.py", "a.pyi", "b/__init__.py", "b.py", "only/stub.pyi"]);
    assert_eq!(resolve("a", "x.py", &both), ["a.py", "a.pyi"]);
    assert_eq!(resolve("b", "x.py", &both), ["b/__init__.py", "b.py"]);
    assert_eq!(resolve("only.stub", "x.py", &both), ["only/stub.pyi"]);
}

#[test]
fn only_returns_files_that_are_in_the_repository() {
    assert_eq!(
        resolve(
            "jobrunner.queue",
            "x.py",
            &repo_of(&["jobrunner/__init__.py"])
        ),
        NONE
    );
}

// ─── Python resolveModule: source roots ─────────────────────────────────────────────────────────

#[test]
fn src_layout_app_core_is_src_app_core_py_from_anywhere() {
    let repo = repo_of(&[
        "src/app/__init__.py",
        "src/app/core.py",
        "tests/test_core.py",
        "src/app/sub/x.py",
    ]);
    assert_eq!(
        resolve("app.core", "tests/test_core.py", &repo),
        ["src/app/core.py"]
    );
    assert_eq!(
        resolve("app", "tests/test_core.py", &repo),
        ["src/app/__init__.py"]
    );
    assert_eq!(
        resolve("app.core", "src/app/sub/x.py", &repo),
        ["src/app/core.py"]
    );
    assert_eq!(
        resolve("app.sub.x", "tests/test_core.py", &repo),
        ["src/app/sub/x.py"]
    );
}

#[test]
fn namespace_packages_need_no_init_py() {
    let repo = repo_of(&["ns/mod.py", "ns/sub/deep.py", "main.py"]);
    assert_eq!(resolve("ns.mod", "main.py", &repo), ["ns/mod.py"]);
    assert_eq!(resolve("ns.sub.deep", "main.py", &repo), ["ns/sub/deep.py"]);
    assert_eq!(resolve("ns", "main.py", &repo), NONE); // a namespace has no file of its own
}

#[test]
fn a_script_or_test_can_import_the_modules_in_its_own_directory_a_package_module_cannot_import_its_siblings(
) {
    let repo = repo_of(&[
        "tests/test_a.py",
        "tests/helpers.py",
        "pkg/__init__.py",
        "pkg/a.py",
        "pkg/queue.py",
        "pkg/sub/inner.py",
    ]);
    assert_eq!(
        resolve("helpers", "tests/test_a.py", &repo),
        ["tests/helpers.py"]
    );
    // `import queue` inside a package is the standard library, not the module next to it
    assert_eq!(resolve("queue", "pkg/a.py", &repo), NONE);
    assert_eq!(resolve("pkg.queue", "pkg/a.py", &repo), ["pkg/queue.py"]);
    // a directory of a package that has no __init__ of its own is a script directory again
    assert_eq!(
        resolve("inner", "pkg/sub/other.py", &repo),
        ["pkg/sub/inner.py"]
    );
}

#[test]
fn monorepos_a_package_under_any_directory_is_found_nearest_project_first() {
    let repo = repo_of(&[
        "libs/common/common/__init__.py",
        "libs/common/common/util.py",
        "services/web/web/__init__.py",
        "services/web/web/app.py",
        "a/lib/dup/__init__.py",
        "b/lib/dup/__init__.py",
        "b/main.py",
        "a/main.py",
    ]);
    assert_eq!(
        resolve("common.util", "services/web/web/app.py", &repo),
        ["libs/common/common/util.py"]
    );
    assert_eq!(
        resolve("common", "services/web/web/app.py", &repo),
        ["libs/common/common/__init__.py"]
    );
    assert_eq!(
        resolve("dup", "b/main.py", &repo),
        ["b/lib/dup/__init__.py"]
    );
    assert_eq!(
        resolve("dup", "a/main.py", &repo),
        ["a/lib/dup/__init__.py"]
    );
}

#[test]
fn the_ancestors_src_directories_count_services_api_tests_imports_services_api_src_app() {
    let repo = repo_of(&[
        "services/api/src/app/models.py",
        "services/api/tests/test_x.py",
    ]);
    assert_eq!(
        resolve("app.models", "services/api/tests/test_x.py", &repo),
        ["services/api/src/app/models.py"]
    );
}

#[test]
fn namespace_packages_in_any_other_directory_are_found_by_path_suffix_nearest_first() {
    let repo = repo_of(&[
        "libs/shared/shared/models.py",
        "libs/shared/shared/sub/deep.py",
        "svc/app/main.py",
        "a/ns/mod.py",
        "e/g/ns/mod.py",
        "e/f/x.py",
    ]);
    assert_eq!(
        resolve("shared.models", "svc/app/main.py", &repo),
        ["libs/shared/shared/models.py"]
    );
    assert_eq!(
        resolve("shared.sub.deep", "svc/app/main.py", &repo),
        ["libs/shared/shared/sub/deep.py"]
    );
    assert_eq!(resolve("ns.mod", "e/f/x.py", &repo), ["e/g/ns/mod.py"]); // shares `e` with the importer
    assert_eq!(resolve("ns.mod", "svc/app/main.py", &repo), ["a/ns/mod.py"]); // shortest path among equals
}

#[test]
fn path_suffix_resolution_needs_two_parts_and_never_applies_to_standard_library_names() {
    let repo = repo_of(&[
        "myapp/__init__.py",
        "myapp/logging/__init__.py",
        "myapp/logging/handlers.py",
        "libs/x/helpers.py",
        "svc/main.py",
    ]);
    assert_eq!(resolve("logging.handlers", "svc/main.py", &repo), NONE); // the standard library's
    assert_eq!(
        resolve("myapp.logging.handlers", "svc/main.py", &repo),
        ["myapp/logging/handlers.py"]
    );
    assert_eq!(resolve("helpers", "svc/main.py", &repo), NONE); // a single name needs a source root
    assert_eq!(
        resolve("x.helpers", "svc/main.py", &repo),
        ["libs/x/helpers.py"]
    );
}

#[test]
fn the_repository_root_wins_over_deeper_roots() {
    let repo = repo_of(&["util.py", "scripts/util.py", "scripts/run.py"]);
    assert_eq!(resolve("util", "scripts/run.py", &repo), ["util.py"]);
}

// ─── Python resolveModule: relative imports ─────────────────────────────────────────────────────

fn relative_repo() -> Repo {
    repo_of(&[
        "pkg/__init__.py",
        "pkg/a.py",
        "pkg/x.py",
        "pkg/sub/__init__.py",
        "pkg/sub/b.py",
        "pkg/sub/mod.py",
        "pkg/other.py",
        "top.py",
        "helper.py",
    ])
}

#[test]
fn dot_x_is_a_sibling_dot_is_the_package_itself() {
    let repo = relative_repo();
    assert_eq!(resolve(".x", "pkg/a.py", &repo), ["pkg/x.py"]);
    assert_eq!(resolve(".", "pkg/a.py", &repo), ["pkg/__init__.py"]);
    assert_eq!(resolve(".sub", "pkg/a.py", &repo), ["pkg/sub/__init__.py"]);
    assert_eq!(resolve(".sub.mod", "pkg/a.py", &repo), ["pkg/sub/mod.py"]);
}

#[test]
fn relative_imports_from_an_init_py_start_in_that_package() {
    let repo = relative_repo();
    assert_eq!(resolve(".x", "pkg/__init__.py", &repo), ["pkg/x.py"]);
    assert_eq!(
        resolve(".b", "pkg/sub/__init__.py", &repo),
        ["pkg/sub/b.py"]
    );
}

#[test]
fn every_extra_dot_goes_up_one_directory() {
    let repo = relative_repo();
    assert_eq!(resolve("..other", "pkg/sub/b.py", &repo), ["pkg/other.py"]);
    assert_eq!(resolve("..", "pkg/sub/b.py", &repo), ["pkg/__init__.py"]);
    assert_eq!(
        resolve("..sub.mod", "pkg/sub/b.py", &repo),
        ["pkg/sub/mod.py"]
    );
    assert_eq!(resolve("...top", "pkg/sub/b.py", &repo), ["top.py"]);
    assert_eq!(resolve("...helper", "pkg/sub/b.py", &repo), ["helper.py"]);
}

#[test]
fn imports_that_leave_the_repository_or_name_nothing_resolve_to_nothing() {
    let repo = relative_repo();
    assert_eq!(resolve("....x", "pkg/sub/b.py", &repo), NONE);
    assert_eq!(resolve("...x", "pkg/a.py", &repo), NONE);
    assert_eq!(resolve(".missing", "pkg/a.py", &repo), NONE);
    assert_eq!(resolve(".", "top.py", &repo), NONE); // the root is not a package here
    assert_eq!(resolve(".a-b", "pkg/a.py", &repo), NONE);
}

// ─── Python resolveModule: a module never resolves to the importing file itself ─────────────────

#[test]
fn a_module_never_resolves_to_the_importing_file_itself() {
    let repo = repo_of(&[
        "abc.py",
        "dbm/__init__.py",
        "dbm/ndbm.py",
        "pkg/__init__.py",
        "pkg/a.py",
    ]);
    assert_eq!(resolve("abc", "abc.py", &repo), NONE);
    assert_eq!(resolve("dbm", "dbm/__init__.py", &repo), NONE);
    assert_eq!(
        resolve("dbm.ndbm", "dbm/__init__.py", &repo),
        ["dbm/ndbm.py"]
    );
    assert_eq!(resolve(".a", "pkg/a.py", &repo), NONE);
    assert_eq!(resolve("pkg.a", "pkg/a.py", &repo), NONE);
    assert_eq!(resolve(".", "pkg/__init__.py", &repo), NONE);
    // other files see them
    assert_eq!(resolve("abc", "pkg/a.py", &repo), ["abc.py"]);
    assert_eq!(resolve("dbm", "pkg/a.py", &repo), ["dbm/__init__.py"]);
}

// ─── Python submodule imports: `from pkg import sub` may import the module pkg.sub ──────────────

#[test]
fn submodule_spec_spells_the_submodule_dotted_after_a_name_appended_after_dots() {
    let spec = |module: &str, name: &str| PYTHON_PACK.submodule_spec(module, name);
    assert_eq!(spec("pkg", "sub").as_deref(), Some("pkg.sub"));
    assert_eq!(spec("a.b", "c").as_deref(), Some("a.b.c"));
    assert_eq!(spec(".", "x").as_deref(), Some(".x"));
    assert_eq!(spec("..", "x").as_deref(), Some("..x"));
    assert_eq!(spec("..pkg", "y").as_deref(), Some("..pkg.y"));
    assert_eq!(spec("pkg", "a.b"), None);
    assert_eq!(spec("pkg", ""), None);
}
