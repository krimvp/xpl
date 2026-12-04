//! Port of `packages/indexer/test/resolver-packs.test.ts`.
//!
//! The heuristic resolver is language-agnostic. These tests drive it with hand-written facts and fake
//! packs shaped like the Go pack (directory-scoped packages, receivers, methods declared away from their
//! struct) and the Python pack (dotted imports, `__init__` re-exports, star imports), which is what the
//! real packs will feed it.

mod common;

use std::sync::LazyLock;

use common::{resolve_specs, sp, triples, FileSpec};
use serde_json::json;
use xpl_core::{AnalysisCapabilities, Error, FileLanguage, FilePath};
use xpl_indexer::languages::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, PackRefs, PackageScope,
};
use xpl_indexer::wasm::GrammarId;
use xpl_indexer::{LanguagePack, RepoView};

fn run(files: &[(&str, FileSpec)], pack: &'static dyn LanguagePack) -> Vec<String> {
    triples(&resolve_specs(files, |_| pack).expect("references"))
}

/// The directory of a path: `""` for a file at the root.
fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |slash| &path[..slash])
}

/// A pack shaped like the Go one: a package is a directory, an import path maps to it.
struct GoLike;
static GO_LIKE: GoLike = GoLike;

impl ConfigurationReader for GoLike {}

impl LanguagePack for GoLike {
    fn capabilities(&self) -> AnalysisCapabilities {
        AnalysisCapabilities::default()
    }
    fn id(&self) -> &'static str {
        "go-like"
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Go]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Go
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::Directory
    }
    fn refs(&self) -> PackRefs {
        PackRefs::Heuristic
    }
    fn extract(&self, _ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        Ok(FileFacts::default())
    }
    fn classify_site(&self, _: &FileContext<'_>, _: i64, _: i64) -> Option<ClassifiedSite> {
        None
    }
    fn resolve_module(&self, spec: &str, _from: &str, repo: &dyn RepoView) -> Vec<FilePath> {
        match spec.strip_prefix("example.com/app/") {
            Some(dir) => repo
                .files_in_dir(dir)
                .iter()
                .filter(|f| f.ends_with(".go") && !f.ends_with("_test.go"))
                .cloned()
                .collect(),
            None => Vec::new(),
        }
    }
}

/// A pack shaped like the Python one: dotted modules, packages with `__init__.py`.
struct PyLike;
static PY_LIKE: PyLike = PyLike;

impl ConfigurationReader for PyLike {}

impl LanguagePack for PyLike {
    fn capabilities(&self) -> AnalysisCapabilities {
        AnalysisCapabilities::default()
    }
    fn id(&self) -> &'static str {
        "py-like"
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Python]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Python
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::File
    }
    fn imports_reexport(&self) -> bool {
        true
    }
    fn refs(&self) -> PackRefs {
        PackRefs::Heuristic
    }
    fn extract(&self, _ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        Ok(FileFacts::default())
    }
    fn classify_site(&self, _: &FileContext<'_>, _: i64, _: i64) -> Option<ClassifiedSite> {
        None
    }
    fn resolve_module(&self, spec: &str, from: &str, repo: &dyn RepoView) -> Vec<FilePath> {
        let base = if spec.starts_with('.') {
            let dots = spec.len() - spec.trim_start_matches('.').len();
            let mut dir = dir_of(from);
            for _ in 1..dots {
                dir = dir_of(dir);
            }
            let rest = spec[dots..].replace('.', "/");
            [dir, rest.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("/")
        } else {
            spec.replace('.', "/")
        };
        [format!("{base}.py"), format!("{base}/__init__.py")]
            .into_iter()
            .filter(|p| repo.files().contains(p))
            .collect()
    }
}

fn contains(refs: &[String], wanted: &str) {
    assert!(
        refs.iter().any(|r| r == wanted),
        "{wanted} is not in {refs:#?}"
    );
}

// ─── directory-scoped languages (Go-like) ───────────────────────────────────────────────────────

static GO_REFS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let files = [
        (
            "internal/queue/queue.go",
            FileSpec {
                symbols: vec![
                    ("Queue", "class", 1, 3, None),
                    ("Queue.Pop", "method", 5, 9, Some("Queue")),
                    ("New", "function", 11, 13, None),
                ],
                sites: vec![
                    ("call", "this", "Len", 6), // q.Len() inside Pop, receiver normalised to `this`
                    ("call", "", "helper", 7),  // same-package function in another file
                    ("call", "", "Queue", 12),  // composite-literal style construction inside New
                ],
                type_facts: json!([
                    { "scopePath": "New", "name": "New", "kind": "return", "typeName": "Queue" }
                ]),
                ..FileSpec::default()
            },
        ),
        (
            "internal/queue/extra.go",
            FileSpec {
                symbols: vec![
                    // the struct lives in queue.go: no parent in this file
                    ("Queue.Len", "method", 1, 3, Some("Queue")),
                    ("helper", "function", 5, 7, None),
                ],
                ..FileSpec::default()
            },
        ),
        (
            "cmd/main.go",
            FileSpec {
                symbols: vec![("main", "function", 1, 10, None)],
                imports: vec![("queue", "example.com/app/internal/queue", None, 1)],
                sites: vec![
                    ("call", "queue", "New", 3),
                    ("call", "q", "Pop", 4),
                    ("call", "q", "Len", 5),
                    ("type-ref", "queue", "Queue", 6),
                    ("call", "r.q", "Pop", 7),
                ],
                type_facts: json!([
                    {
                        "scopePath": "main",
                        "name": "q",
                        "kind": "local",
                        "initCall": { "qualifier": ["queue"], "name": "New" }
                    },
                    { "scopePath": "main", "name": "r", "kind": "local", "typeName": "Runner" }
                ]),
                ..FileSpec::default()
            },
        ),
        (
            "cmd/runner.go",
            FileSpec {
                symbols: vec![
                    ("Runner", "class", 1, 4, None),
                    ("Runner.Run", "method", 6, 10, Some("Runner")),
                ],
                imports: vec![("queue", "example.com/app/internal/queue", None, 1)],
                sites: vec![("call", "this.q", "Pop", 8)],
                type_facts: json!([
                    { "scopePath": "Runner", "name": "q", "kind": "field", "typeName": "queue.Queue" }
                ]),
                ..FileSpec::default()
            },
        ),
    ];
    run(&files, &GO_LIKE)
});

#[test]
fn resolves_package_qualified_calls_through_the_import_to_any_file_of_the_package() {
    contains(
        &GO_REFS,
        "cmd/main.go#main -> internal/queue/queue.go#New (call)",
    );
}

#[test]
fn uses_a_calls_return_type_for_a_local_and_finds_methods_declared_in_another_file_of_the_package()
{
    contains(
        &GO_REFS,
        "cmd/main.go#main -> internal/queue/queue.go#Queue.Pop (call)",
    );
    contains(
        &GO_REFS,
        "cmd/main.go#main -> internal/queue/extra.go#Queue.Len (call)",
    );
}

#[test]
fn the_receiver_this_finds_the_struct_in_the_same_package_and_its_methods_and_helpers_across_files()
{
    contains(
        &GO_REFS,
        "internal/queue/queue.go#Queue.Pop -> internal/queue/extra.go#Queue.Len (call)",
    );
    contains(
        &GO_REFS,
        "internal/queue/queue.go#Queue.Pop -> internal/queue/extra.go#helper (call)",
    );
    contains(
        &GO_REFS,
        "internal/queue/queue.go#New -> internal/queue/queue.go#Queue (call)",
    );
}

#[test]
fn qualified_type_names_resolve_through_the_package_import() {
    contains(
        &GO_REFS,
        "cmd/main.go#main -> internal/queue/queue.go#Queue (type-ref)",
    );
}

#[test]
fn field_types_written_as_pkg_type_resolve_both_from_the_same_file_and_via_another_structs_local() {
    contains(
        &GO_REFS,
        "cmd/runner.go#Runner.Run -> internal/queue/queue.go#Queue.Pop (call)",
    );
}

#[test]
fn symbols_of_other_directories_are_not_visible_without_an_import() {
    let local = run(
        &[
            (
                "a/a.go",
                FileSpec {
                    symbols: vec![("f", "function", 1, 5, None)],
                    sites: vec![("call", "", "g", 2)],
                    ..FileSpec::default()
                },
            ),
            (
                "b/b.go",
                FileSpec {
                    symbols: vec![("g", "function", 1, 5, None)],
                    ..FileSpec::default()
                },
            ),
        ],
        &GO_LIKE,
    );
    assert_eq!(local, Vec::<String>::new());
}

// ─── file-scoped languages with re-exports and star imports (Python-like) ───────────────────────

#[test]
fn follows_from_x_import_y_in_init_py_when_importing_from_the_package() {
    let refs = run(
        &[
            (
                "pkg/__init__.py",
                FileSpec {
                    imports: vec![("Queue", ".queue", Some("Queue"), 1)],
                    ..FileSpec::default()
                },
            ),
            (
                "pkg/queue.py",
                FileSpec {
                    symbols: vec![
                        ("Queue", "class", 1, 10, None),
                        ("Queue.pop", "method", 2, 4, Some("Queue")),
                    ],
                    ..FileSpec::default()
                },
            ),
            (
                "app.py",
                FileSpec {
                    symbols: vec![("main", "function", 3, 10, None)],
                    imports: vec![("Queue", "pkg", Some("Queue"), 1)],
                    sites: vec![("call", "", "Queue", 4)],
                    ..FileSpec::default()
                },
            ),
        ],
        &PY_LIKE,
    );
    contains(&refs, "app.py# -> pkg/queue.py#Queue (import)");
    contains(&refs, "app.py#main -> pkg/queue.py#Queue (call)");
    contains(&refs, "pkg/__init__.py# -> pkg/queue.py#Queue (import)");
}

#[test]
fn dotted_namespace_imports_import_pkg_queue_as_q_q_queue() {
    let refs = run(
        &[
            (
                "pkg/queue.py",
                FileSpec {
                    symbols: vec![("Queue", "class", 1, 10, None)],
                    ..FileSpec::default()
                },
            ),
            (
                "app.py",
                FileSpec {
                    symbols: vec![("main", "function", 3, 10, None)],
                    imports: vec![("q", "pkg.queue", None, 1)],
                    sites: vec![("call", "q", "Queue", 4)],
                    ..FileSpec::default()
                },
            ),
        ],
        &PY_LIKE,
    );
    contains(&refs, "app.py# -> pkg/queue.py# (import)");
    contains(&refs, "app.py#main -> pkg/queue.py#Queue (call)");
}

#[test]
fn star_imports_make_the_targets_names_visible_from_x_import_star() {
    let refs = run(
        &[
            (
                "x.py",
                FileSpec {
                    symbols: vec![("helper", "function", 1, 3, None)],
                    ..FileSpec::default()
                },
            ),
            (
                "app.py",
                FileSpec {
                    symbols: vec![("main", "function", 3, 10, None)],
                    exports: json!([{ "name": "*", "module": "x", "site": sp(1) }]),
                    sites: vec![("call", "", "helper", 4)],
                    ..FileSpec::default()
                },
            ),
        ],
        &PY_LIKE,
    );
    contains(&refs, "app.py#main -> x.py#helper (call)");
    contains(&refs, "app.py# -> x.py# (import)");
}

#[test]
fn self_normalised_to_this_reaches_methods_and_base_class_methods_extends_sites_give_the_bases() {
    let refs = run(
        &[
            (
                "base.py",
                FileSpec {
                    symbols: vec![
                        ("Base", "class", 1, 6, None),
                        ("Base.shared", "method", 2, 3, Some("Base")),
                    ],
                    ..FileSpec::default()
                },
            ),
            (
                "child.py",
                FileSpec {
                    symbols: vec![
                        ("Child", "class", 1, 10, None),
                        ("Child.run", "method", 3, 8, Some("Child")),
                    ],
                    imports: vec![("Base", "base", Some("Base"), 1)],
                    sites: vec![("extends", "", "Base", 1), ("call", "this", "shared", 5)],
                    ..FileSpec::default()
                },
            ),
        ],
        &PY_LIKE,
    );
    contains(&refs, "child.py#Child -> base.py#Base (extends)");
    contains(&refs, "child.py#Child.run -> base.py#Base.shared (call)");
}

#[test]
fn type_facts_written_as_annotations_drive_self_f_m_in_file_scoped_languages_too() {
    let refs = run(
        &[
            (
                "queue.py",
                FileSpec {
                    symbols: vec![
                        ("Queue", "class", 1, 10, None),
                        ("Queue.pop", "method", 2, 4, Some("Queue")),
                    ],
                    ..FileSpec::default()
                },
            ),
            (
                "runner.py",
                FileSpec {
                    symbols: vec![
                        ("Runner", "class", 1, 10, None),
                        ("Runner.run", "method", 3, 8, Some("Runner")),
                    ],
                    imports: vec![("Queue", "queue", Some("Queue"), 1)],
                    sites: vec![("call", "this.queue", "pop", 5)],
                    type_facts: json!([
                        { "scopePath": "Runner", "name": "queue", "kind": "field", "typeName": "Queue" }
                    ]),
                    ..FileSpec::default()
                },
            ),
        ],
        &PY_LIKE,
    );
    contains(&refs, "runner.py#Runner.run -> queue.py#Queue.pop (call)");
}
