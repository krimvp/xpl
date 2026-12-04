//! Port of `packages/indexer/test/files.test.ts`.

mod common;

use std::fs;
use std::os::unix::fs::symlink;

use common::{empty_dir, git, make_dir, make_repo, write_files};
use xpl_core::{ExclusionReason, FileLanguage};
use xpl_indexer::files::{
    detect_git, discover_files, is_lockfile, language_for_path, DiscoverOptions, Discovery,
    ExclusionCount, ExclusionReport, ExclusionScope, MAX_FILE_BYTES,
};

fn discover(root: &str) -> Discovery {
    discover_files(root, &DiscoverOptions::default()).expect("discovery")
}

fn paths_of(discovery: &Discovery) -> Vec<&str> {
    discovery.files.iter().map(|f| f.path.as_str()).collect()
}

fn paths(root: &str) -> Vec<String> {
    discover(root).files.into_iter().map(|f| f.path).collect()
}

fn count(reason: ExclusionReason, count: i64, examples: &[&str]) -> ExclusionCount {
    ExclusionCount {
        reason,
        count,
        examples: examples.iter().map(|e| e.to_string()).collect(),
    }
}

fn only(languages: &[FileLanguage]) -> DiscoverOptions {
    DiscoverOptions {
        languages: Some(languages.to_vec()),
        ..DiscoverOptions::default()
    }
}

#[test]
fn language_for_path_reads_the_extension() {
    let cases = [
        ("src/a.ts", "typescript"),
        ("src/a.mts", "typescript"),
        ("src/a.cts", "typescript"),
        ("types/a.d.ts", "typescript"),
        ("src/App.tsx", "tsx"),
        ("a.js", "javascript"),
        ("a.mjs", "javascript"),
        ("a.cjs", "javascript"),
        ("a.jsx", "javascript"),
        ("app/main.py", "python"),
        ("app/stubs.pyi", "python"),
        ("cmd/main.go", "go"),
        ("config/default.yaml", "yaml"),
        ("ci.yml", "yaml"),
        ("package.json", "json"),
        ("pyproject.toml", "toml"),
        ("crates/core/Cargo.toml", "toml"),
        ("CONFIG.TOML", "toml"),
        ("README.md", "text"),
        ("Dockerfile", "text"),
        ("Makefile", "text"),
        (".gitignore", "text"),
        ("archive.tar.gz", "text"),
        ("UPPER.TS", "typescript"),
    ];
    for (path, language) in cases {
        assert_eq!(language_for_path(path).as_str(), language, "{path}");
    }
}

#[test]
fn is_lockfile_knows_the_lockfile_names() {
    for path in [
        "package-lock.json",
        "sub/dir/package-lock.json",
        "yarn.lock",
        "Cargo.lock",
        "go.sum",
        "pnpm-lock.yaml",
    ] {
        assert!(is_lockfile(path), "{path} is a lockfile");
    }
    for path in [
        "package.json",
        "lock.json",
        "locks.ts",
        "go.mod",
        "src/lockfile.ts",
    ] {
        assert!(!is_lockfile(path), "{path} is not");
    }
}

// ─── discoverFiles in a git work tree ───────────────────────────────────────────────────────────

#[test]
fn git_excludes_xpl_pages_guides_and_patch_files_while_keeping_ordinary_html_source() {
    let dir = make_repo(
        &[
            (
                "index.html",
                "<html><head><title>Application</title></head></html>",
            ),
            ("guide.explainer.json", r#"{"schema":"code-explainer@0"}"#),
            ("revision.patch.json", r#"{"nodes":[]}"#),
            (
                "walkthrough.html",
                r#"<html><script id="xpl-data" type="application/json">{"schema":"code-explainer/bundle@0","files":{}}</script></html>"#,
            ),
        ],
        true,
    );
    assert_eq!(paths(dir.path()), ["index.html"]);
}

#[test]
fn git_lists_tracked_and_untracked_files_minus_ignored_ones_sorted_and_posix() {
    let dir = make_repo(
        &[
            (".gitignore", "ignored.ts\nbuild-output/\n"),
            ("src/b.ts", "export const b = 1;\n"),
            ("src/a.ts", "export const a = 1;\n"),
            ("README.md", "# hi\n"),
        ],
        true,
    );
    write_files(
        dir.path(),
        &[
            ("src/untracked.ts", "export const u = 1;\n"),
            ("ignored.ts", "x\n"),
            ("build-output/x.ts", "x\n"),
        ],
    );
    let result = discover(dir.path());
    assert!(result.used_git);
    assert_eq!(
        paths_of(&result),
        [
            ".gitignore",
            "README.md",
            "src/a.ts",
            "src/b.ts",
            "src/untracked.ts"
        ]
    );
    let language = |path: &str| {
        result
            .files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.language)
    };
    assert_eq!(language("src/a.ts"), Some(FileLanguage::Typescript));
    assert_eq!(language("README.md"), Some(FileLanguage::Text));
    // the text read for the content checks is kept, and the absolute path is under the root
    let a = result.files.iter().find(|f| f.path == "src/a.ts").unwrap();
    assert_eq!(a.text.as_deref(), Some("export const a = 1;\n"));
    assert_eq!(a.abs, dir.join("src/a.ts"));
}

#[test]
fn git_is_restricted_to_the_subtree_of_the_root_and_paths_are_root_relative() {
    let dir = make_repo(
        &[
            ("top.ts", "export {};\n"),
            ("pkg/one.ts", "export {};\n"),
            ("pkg/nested/two.ts", "export {};\n"),
            ("other/three.ts", "export {};\n"),
        ],
        true,
    );
    write_files(dir.path(), &[("pkg/untracked.ts", "export {};\n")]);
    assert_eq!(
        paths(&dir.join("pkg")),
        ["nested/two.ts", "one.ts", "untracked.ts"]
    );
    let info = detect_git(&dir.join("pkg"), None).expect("inside a work tree");
    assert!(!info.at_toplevel);
    assert_eq!(info.toplevel, dir.path());
    assert_eq!(info.root, dir.join("pkg"));
    assert!(detect_git(dir.path(), None).unwrap().at_toplevel);
}

#[test]
fn git_skips_files_deleted_from_the_work_tree_but_still_tracked_and_submodule_like_directories() {
    let dir = make_repo(
        &[("a.ts", "export {};\n"), ("gone.ts", "export {};\n")],
        true,
    );
    fs::remove_file(dir.join("gone.ts")).unwrap();
    // a nested repository is listed by git as a directory entry
    fs::create_dir(dir.join("nested")).unwrap();
    git(&dir.join("nested"), &["init", "-q"]);
    fs::write(dir.join("nested/x.ts"), "export {};\n").unwrap();
    assert_eq!(paths(dir.path()), ["a.ts"]);
}

#[test]
fn git_applies_the_content_filters_binary_oversize_lockfiles_symlinks() {
    let max = MAX_FILE_BYTES as usize;
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("ok.ts", b"export {};\n".to_vec()),
        ("package-lock.json", b"{}\n".to_vec()),
        ("yarn.lock", b"x\n".to_vec()),
        ("go.sum", b"x\n".to_vec()),
        ("image.bin", vec![1, 2, 0, 3, 4]),
        ("big.txt", vec![b'x'; max + 1]),
        ("just-fits.txt", vec![b'y'; max]),
        ("empty.txt", Vec::new()),
    ];
    let dir = make_repo(&files, true);
    symlink("ok.ts", dir.join("link.ts")).unwrap();
    let result = discover(dir.path());
    assert_eq!(paths_of(&result), ["empty.txt", "just-fits.txt", "ok.ts"]);
    assert_eq!(
        result.exclusions,
        ExclusionReport {
            scope: ExclusionScope::GitCandidates,
            reasons: vec![
                count(
                    ExclusionReason::Lockfile,
                    3,
                    &["go.sum", "package-lock.json", "yarn.lock"]
                ),
                count(ExclusionReason::Oversized, 1, &["big.txt"]),
                count(ExclusionReason::Binary, 1, &["image.bin"]),
                count(ExclusionReason::NonFile, 1, &["link.ts"]),
            ],
        }
    );
}

#[test]
fn git_only_sniffs_the_first_8_kb_for_nul_bytes() {
    let mut late = vec![0x61u8; 9000];
    late.push(0);
    late.extend([0x61u8; 10]);
    let mut early = vec![0x61u8; 100];
    early.push(0);
    early.extend(vec![0x61u8; 9000]);
    let dir = make_repo(&[("late-nul.txt", late), ("early-nul.txt", early)], true);
    assert_eq!(paths(dir.path()), ["late-nul.txt"]);
}

#[test]
fn git_never_indexes_dot_explainer_or_node_modules_even_when_tracked() {
    let dir = make_repo(
        &[
            ("a.ts", "export {};\n"),
            (".explainer/x.explainer.json", "{}\n"),
            (".explainer/.gitignore", "index-*.json\n"),
            ("node_modules/pkg/index.js", "module.exports = 1;\n"),
            ("sub/.explainer/y.json", "{}\n"),
        ],
        true,
    );
    let result = discover(dir.path());
    assert_eq!(paths_of(&result), ["a.ts"]);
    // xpl's own folder is not a candidate a person left out: the report does not list it (its cache grows on
    // every run); a nested one is someone's copy and stays listed
    let generated: Vec<&ExclusionCount> = result
        .exclusions
        .reasons
        .iter()
        .filter(|r| r.reason == ExclusionReason::Generated)
        .collect();
    assert_eq!(
        generated,
        [&count(
            ExclusionReason::Generated,
            1,
            &["sub/.explainer/y.json"]
        )]
    );
}

#[test]
fn git_keeps_dot_directories_that_git_tracks_unlike_the_walk() {
    let dir = make_repo(
        &[
            (".github/workflows/ci.yml", "on: push\n"),
            ("a.ts", "export {};\n"),
        ],
        true,
    );
    assert_eq!(paths(dir.path()), [".github/workflows/ci.yml", "a.ts"]);
}

#[test]
fn git_handles_unusual_file_names_without_quoting_them() {
    let dir = make_repo(
        &[
            ("with space.ts", "export {};\n"),
            ("h\u{e9}llo.ts", "export {};\n"),
            (
                "\u{65e5}\u{672c}\u{8a9e}/\u{30d5}\u{30a1}\u{30a4}\u{30eb}.ts",
                "export {};\n",
            ),
            ("quote'\"s.ts", "export {};\n"),
        ],
        true,
    );
    assert_eq!(
        paths(dir.path()),
        [
            "h\u{e9}llo.ts",
            "quote'\"s.ts",
            "with space.ts",
            "\u{65e5}\u{672c}\u{8a9e}/\u{30d5}\u{30a1}\u{30a4}\u{30eb}.ts",
        ]
    );
}

#[test]
fn git_filters_by_language() {
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("a.ts", b"export {};\n".to_vec()),
        ("b.py", b"x = 1\n".to_vec()),
        ("c.json", b"{}\n".to_vec()),
        ("d.md", b"x\n".to_vec()),
        ("binary.ts", vec![0, 1]),
        ("binary.py", vec![0, 1]),
        ("draft.patch.json", b"{}\n".to_vec()),
    ];
    let dir = make_repo(&files, true);
    let both = discover_files(
        dir.path(),
        &only(&[FileLanguage::Python, FileLanguage::Text]),
    )
    .unwrap();
    assert_eq!(paths_of(&both), ["b.py", "d.md"]);
    let python = discover_files(dir.path(), &only(&[FileLanguage::Python])).unwrap();
    assert_eq!(paths_of(&python), ["b.py"]);
    assert_eq!(
        python.exclusions.reasons,
        [count(ExclusionReason::Binary, 1, &["binary.py"])]
    );
}

#[test]
fn git_finds_toml_files_as_their_own_language() {
    let dir = make_repo(
        &[
            ("pyproject.toml", "[project]\n"),
            ("d.md", "x\n"),
            ("e.txt", "y\n"),
        ],
        true,
    );
    let toml = discover_files(dir.path(), &only(&[FileLanguage::Toml])).unwrap();
    let found: Vec<(&str, FileLanguage)> = toml
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.language))
        .collect();
    assert_eq!(found, [("pyproject.toml", FileLanguage::Toml)]);
    let text = discover_files(dir.path(), &only(&[FileLanguage::Text])).unwrap();
    assert_eq!(paths_of(&text), ["d.md", "e.txt"]);
}

// ─── discoverFiles without git (walk) ───────────────────────────────────────────────────────────

#[test]
fn walk_skips_build_and_dependency_directories_and_dot_directories() {
    let dir = make_dir(&[
        ("src/main.ts", "export {};\n"),
        ("src/nested/deep.ts", "export {};\n"),
        ("README.md", "x\n"),
        (".hidden/secret.ts", "x\n"),
        (".github/workflows/ci.yml", "x\n"),
        ("node_modules/pkg/index.js", "x\n"),
        ("dist/out.js", "x\n"),
        ("build/out.js", "x\n"),
        ("out/x.js", "x\n"),
        ("vendor/lib.go", "package v\n"),
        ("target/debug/x.rs", "x\n"),
        ("__pycache__/a.pyc", "x\n"),
        (".venv/lib/x.py", "x\n"),
        ("venv/lib/x.py", "x\n"),
        (".explainer/x.explainer.json", "{}\n"),
        ("src/dist/keep-me-not.ts", "x\n"),
        (".eslintrc.json", "{}\n"),
    ]);
    let result = discover(dir.path());
    assert!(!result.used_git);
    assert_eq!(
        paths_of(&result),
        [
            ".eslintrc.json",
            "README.md",
            "src/main.ts",
            "src/nested/deep.ts"
        ]
    );
    assert_eq!(result.exclusions.scope, ExclusionScope::WalkedFiles);
}

#[test]
fn walk_applies_the_same_content_filters_and_sorts_by_path() {
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("z.ts", b"export {};\n".to_vec()),
        ("a.ts", b"export {};\n".to_vec()),
        ("package-lock.json", b"{}\n".to_vec()),
        ("bin.dat", vec![0, 1, 2]),
    ];
    let dir = make_dir(&files);
    assert_eq!(paths(dir.path()), ["a.ts", "z.ts"]);
}

#[test]
fn walk_returns_an_empty_list_for_an_empty_directory() {
    assert!(paths(empty_dir().path()).is_empty());
}

#[test]
fn the_walk_can_be_forced_even_inside_a_work_tree() {
    let dir = make_repo(&[("a.ts", "export {};\n"), (".hidden/b.ts", "x\n")], true);
    // TypeScript: `discoverFiles(dir, { git: undefined })`
    let forced = discover_files(
        dir.path(),
        &DiscoverOptions {
            git: Some(None),
            ..DiscoverOptions::default()
        },
    )
    .unwrap();
    assert!(!forced.used_git);
    assert_eq!(paths_of(&forced), ["a.ts"]);
}
