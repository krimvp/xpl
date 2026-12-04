//! Port of `packages/indexer/test/go-modules.test.ts`.

mod common;

use common::go_java::MapRepo;
use xpl_indexer::languages::go::modules::{parse_go_mod, GoMod, Replace};
use xpl_indexer::languages::types::LanguagePack;
use xpl_indexer::languages::GO_PACK;

fn resolve(spec: &str, from: &str, files: &[(&str, &str)]) -> Vec<String> {
    GO_PACK.resolve_module(spec, from, &MapRepo::new(files))
}

fn go_mod(module: &str, extra: &str) -> String {
    format!("module {module}\n\ngo 1.22\n{extra}")
}

const NONE: [&str; 0] = [];

// ─── resolveModule (Go) ─────────────────────────────────────────────────────────────────────────

fn repo() -> Vec<(&'static str, String)> {
    vec![
        ("go.mod", go_mod("example.com/app", "")),
        ("cmd/app/main.go", "package main\n".to_string()),
        ("internal/queue/queue.go", "package queue\n".to_string()),
        (
            "internal/queue/deadletter.go",
            "package queue\n".to_string(),
        ),
        (
            "internal/queue/queue_test.go",
            "package queue\n".to_string(),
        ),
        ("internal/queue/doc.go", "package queue\n".to_string()),
        ("internal/runner/runner.go", "package runner\n".to_string()),
        (
            "internal/runner/retry_test.go",
            "package runner\n".to_string(),
        ),
        ("internal/empty/README.md", "# empty\n".to_string()),
        ("tools.go", "package tools\n".to_string()),
    ]
}

fn borrowed<'a>(files: &'a [(&'a str, String)]) -> Vec<(&'a str, &'a str)> {
    files
        .iter()
        .map(|(path, text)| (*path, text.as_str()))
        .collect()
}

#[test]
fn maps_module_path_x_to_the_directory_x_below_the_go_mod_and_returns_every_go_file_of_the_package()
{
    let repo = repo();
    assert_eq!(
        resolve(
            "example.com/app/internal/runner",
            "cmd/app/main.go",
            &borrowed(&repo)
        ),
        ["internal/runner/runner.go"]
    );
}

#[test]
fn puts_the_file_named_like_the_directory_first_doc_go_last() {
    let repo = repo();
    assert_eq!(
        resolve(
            "example.com/app/internal/queue",
            "cmd/app/main.go",
            &borrowed(&repo)
        ),
        [
            "internal/queue/queue.go",
            "internal/queue/deadletter.go",
            "internal/queue/doc.go",
        ]
    );
}

#[test]
fn excludes_test_go_files_unless_the_importer_is_a_test() {
    let repo = repo();
    let from_test = resolve(
        "example.com/app/internal/queue",
        "internal/runner/retry_test.go",
        &borrowed(&repo),
    );
    assert_eq!(
        from_test,
        [
            "internal/queue/queue.go",
            "internal/queue/deadletter.go",
            "internal/queue/doc.go",
            "internal/queue/queue_test.go",
        ]
    );
}

#[test]
fn the_module_path_itself_is_the_package_in_the_modules_root_directory() {
    let repo = repo();
    assert_eq!(
        resolve("example.com/app", "cmd/app/main.go", &borrowed(&repo)),
        ["tools.go"]
    );
}

#[test]
fn the_standard_library_external_modules_and_unknown_or_empty_directories_resolve_to_nothing() {
    let repo = repo();
    for spec in [
        "fmt",
        "net/http",
        "github.com/other/lib/x",
        "example.com/app/internal/nothing",
        "example.com/app/internal/empty",
        "example.com/apple",
        "C",
        "",
    ] {
        assert_eq!(
            resolve(spec, "cmd/app/main.go", &borrowed(&repo)),
            NONE,
            "{spec}"
        );
    }
}

#[test]
fn without_a_go_mod_nothing_is_a_repository_package() {
    let repo = repo();
    let no_mod: Vec<(&str, &str)> = borrowed(&repo)
        .into_iter()
        .filter(|(path, _)| *path != "go.mod")
        .collect();
    assert_eq!(
        resolve(
            "example.com/app/internal/runner",
            "cmd/app/main.go",
            &no_mod
        ),
        NONE
    );
}

#[test]
fn a_go_mod_in_a_subdirectory_maps_imports_below_its_own_module_path() {
    let module = go_mod("example.com/svc", "");
    let files = [
        ("svc/go.mod", module.as_str()),
        ("svc/api/api.go", "package api\n"),
        ("svc/cmd/main.go", "package main\n"),
    ];
    assert_eq!(
        resolve("example.com/svc/api", "svc/cmd/main.go", &files),
        ["svc/api/api.go"]
    );
}

#[test]
fn several_modules_in_one_repository_resolve_each_other_the_longest_module_path_wins() {
    let root = go_mod("example.com/mono", "");
    let lib = go_mod("example.com/mono/lib", "");
    let files = [
        ("go.mod", root.as_str()),
        ("app/main.go", "package main\n"),
        ("lib/util/util.go", "package decoy\n"), // what the root module's path alone would name
        ("libs/lib/go.mod", lib.as_str()),
        ("libs/lib/lib.go", "package lib\n"),
        ("libs/lib/util/util.go", "package util\n"),
    ];
    assert_eq!(
        resolve("example.com/mono/lib/util", "app/main.go", &files),
        ["libs/lib/util/util.go"]
    );
    assert_eq!(
        resolve("example.com/mono/lib", "app/main.go", &files),
        ["libs/lib/lib.go"]
    );
    assert_eq!(
        resolve("example.com/mono/app", "libs/lib/lib.go", &files),
        ["app/main.go"]
    );
}

#[test]
fn follows_local_replace_directives_of_the_importers_module_single_line_and_block_form() {
    let app = go_mod(
        "example.com/app",
        &[
            "require example.com/dep v1.0.0",
            "replace example.com/dep => ../dep",
            "replace (",
            "\texample.com/other v1.2.3 => ../other/v2 // local copy",
            "\texample.com/remote => example.com/fork v1.0.0",
            ")",
        ]
        .join("\n"),
    );
    let dep = go_mod("example.com/dep", "");
    let files = [
        ("app/go.mod", app.as_str()),
        ("app/main.go", "package main\n"),
        ("dep/go.mod", dep.as_str()),
        ("dep/dep.go", "package dep\n"),
        ("dep/sub/sub.go", "package sub\n"),
        ("other/v2/other.go", "package other\n"),
    ];
    assert_eq!(
        resolve("example.com/dep", "app/main.go", &files),
        ["dep/dep.go"]
    );
    assert_eq!(
        resolve("example.com/dep/sub", "app/main.go", &files),
        ["dep/sub/sub.go"]
    );
    assert_eq!(
        resolve("example.com/other/sub", "app/main.go", &files),
        NONE
    );
    assert_eq!(
        resolve("example.com/other", "app/main.go", &files),
        ["other/v2/other.go"]
    );
    // replacements by another module version are not repository directories
    assert_eq!(resolve("example.com/remote", "app/main.go", &files), NONE);
}

#[test]
fn reads_each_go_mod_once_per_repository_view() {
    let repo = repo();
    let view = MapRepo::new(&borrowed(&repo));
    for spec in [
        "example.com/app/internal/queue",
        "example.com/app/internal/runner",
        "fmt",
    ] {
        GO_PACK.resolve_module(spec, "cmd/app/main.go", &view);
    }
    assert_eq!(*view.reads.borrow(), ["go.mod"]);
}

#[test]
fn only_returns_files_present_in_the_repository() {
    let module = go_mod("example.com/app", "");
    let files = [
        ("go.mod", module.as_str()),
        ("x/x.go", "package x\n"),
        ("x/data.json", "{}"),
    ];
    assert_eq!(resolve("example.com/app/x", "main.go", &files), ["x/x.go"]);
}

// ─── parseGoMod ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn reads_the_module_path_ignoring_comments_quotes_and_crlf_line_endings() {
    assert_eq!(
        parse_go_mod(
            "// header\r\nmodule \"example.com/quoted\" // trailing\r\n\r\ngo 1.22\r\n",
            "sub"
        ),
        Some(GoMod {
            dir: "sub".to_string(),
            module: "example.com/quoted".to_string(),
            replaces: vec![],
        })
    );
    assert_eq!(parse_go_mod("go 1.22\n", ""), None);
}

#[test]
fn collects_local_replace_directives_relative_to_the_go_mod_remote_ones_are_dropped() {
    let module = parse_go_mod(
        &[
            "module example.com/app",
            "replace example.com/a => ./vendored/a",
            "replace example.com/b v1.0.0 => ../b",
            "replace (",
            "\texample.com/c => ./c",
            "\texample.com/d => example.com/d2 v2.0.0",
            ")",
        ]
        .join("\n"),
        "svc",
    );
    let replace = |from: &str, dir: &str| Replace {
        from: from.to_string(),
        dir: dir.to_string(),
    };
    assert_eq!(
        module.unwrap().replaces,
        [
            replace("example.com/a", "svc/vendored/a"),
            replace("example.com/b", "b"),
            replace("example.com/c", "svc/c"),
        ]
    );
}
