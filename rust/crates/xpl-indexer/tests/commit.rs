//! Port of `packages/indexer/test/commit.test.ts`.
//!
//! Where TypeScript reads `(await buildIndex({ root })).index.commit`, these tests call
//! `common::index_commit`, which runs the steps of `buildIndex` that decide the commit id: discovery,
//! reading, hashing, `resolve_commit_id`. The same tests run against `build_index` once it is ported.

mod common;

use std::fs;

use common::{empty_dir, git, index_commit, make_dir, make_repo, write_files};
use xpl_indexer::commit::{
    is_work_tree_clean, resolve_commit_id, short_head, validate_commit_id, work_tree_status,
    working_tree_id, CommitIdOptions, PathHash,
};

const SOURCE_FILES: &[(&str, &str)] = &[
    ("src/a.ts", "export const a = 1;\n"),
    ("README.md", "hello\n"),
];

fn ph<'a>(path: &'a str, hash: &'a str) -> PathHash<'a> {
    PathHash { path, hash }
}

fn commit(root: &str) -> String {
    index_commit(root, None).expect("a commit id")
}

fn is_working_tree_id(id: &str) -> bool {
    id.len() == 13
        && id.starts_with("wt-")
        && id[3..].chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

// ─── workingTreeId ──────────────────────────────────────────────────────────────────────────────

#[test]
fn working_tree_id_is_wt_plus_10_hex_chars_independent_of_input_order() {
    let a = working_tree_id(&[
        ph("b.ts", "sha256:bbbbbbbbbbbb"),
        ph("a.ts", "sha256:aaaaaaaaaaaa"),
    ]);
    let b = working_tree_id(&[
        ph("a.ts", "sha256:aaaaaaaaaaaa"),
        ph("b.ts", "sha256:bbbbbbbbbbbb"),
    ]);
    assert!(is_working_tree_id(&a), "{a}");
    assert_eq!(a, b);
}

#[test]
fn working_tree_id_changes_with_a_path_or_a_hash() {
    let base = working_tree_id(&[ph("a.ts", "sha256:aaaaaaaaaaaa")]);
    assert_ne!(base, working_tree_id(&[ph("b.ts", "sha256:aaaaaaaaaaaa")]));
    assert_ne!(base, working_tree_id(&[ph("a.ts", "sha256:bbbbbbbbbbbb")]));
}

// sha256 of "a.ts\0sha256:1\nb.ts\0sha256:2\n", first 10 hex digits
#[test]
fn working_tree_id_hashes_the_sorted_path_nul_hash_newline_list() {
    assert_eq!(
        working_tree_id(&[ph("b.ts", "sha256:2"), ph("a.ts", "sha256:1")]),
        "wt-facfef58a6"
    );
}

// ─── validateCommitId ───────────────────────────────────────────────────────────────────────────

#[test]
fn validate_commit_id_accepts_what_is_safe_in_a_file_name() {
    for id in ["a1b2c3d", "wt-3f1a9c2e4b", "v1.0.0", "feature_x"] {
        assert_eq!(validate_commit_id(id).unwrap(), id);
    }
}

#[test]
fn validate_commit_id_rejects_the_rest() {
    for id in ["", "../evil", "a/b", "a b", "-x", ".hidden"] {
        let error = validate_commit_id(id).expect_err(id);
        assert!(error.to_string().contains("invalid commit id"), "{error}");
    }
}

// ─── commit id of a git repository ──────────────────────────────────────────────────────────────

#[test]
fn it_is_the_first_7_characters_of_head_when_root_is_the_top_level_and_the_tree_is_clean() {
    let dir = make_repo(SOURCE_FILES, true);
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    assert_eq!(commit(dir.path()), &head[..7]);
    assert_eq!(short_head(dir.path(), None).as_deref(), Some(&head[..7]));
    assert_eq!(
        work_tree_status(dir.path(), None, None).unwrap().as_deref(),
        Some("")
    );
}

#[test]
fn it_becomes_wt_hash_when_a_tracked_file_is_modified_and_is_deterministic() {
    let dir = make_repo(SOURCE_FILES, true);
    fs::write(dir.join("src/a.ts"), "export const a = 2;\n").unwrap();
    let first = commit(dir.path());
    let second = commit(dir.path());
    assert!(is_working_tree_id(&first), "{first}");
    assert_eq!(second, first);
    assert_eq!(
        work_tree_status(dir.path(), None, None).unwrap().as_deref(),
        Some(" M src/a.ts")
    );
}

#[test]
fn it_becomes_wt_hash_for_untracked_files_and_depends_on_file_content() {
    let dir = make_repo(SOURCE_FILES, true);
    fs::write(dir.join("new.ts"), "export const n = 1;\n").unwrap();
    let a = commit(dir.path());
    fs::write(dir.join("new.ts"), "export const n = 2;\n").unwrap();
    let b = commit(dir.path());
    assert!(a.starts_with("wt-"), "{a}");
    assert!(b.starts_with("wt-"), "{b}");
    assert_ne!(a, b);
}

#[test]
fn it_distinguishes_whitespace_edits_that_may_alter_semantics_or_line_positions() {
    let dir = make_repo(&[("a.ts", "const x = 1;\nconst y = 2;\n")], true);
    fs::write(dir.join("a.ts"), "  const x = 1;\n\n\tconst y = 2;   \n").unwrap();
    let dirty = commit(dir.path());
    fs::write(dir.join("a.ts"), "const x = 1;\nconst y = 2;\n\n").unwrap();
    let other = commit(dir.path());
    assert_ne!(dirty, other);
}

#[test]
fn it_is_not_changed_by_writing_the_index_the_gitignore_of_dot_explainer_or_explainers() {
    let dir = make_repo(SOURCE_FILES, true);
    let head = git(dir.path(), &["rev-parse", "HEAD"])[..7].to_string();
    assert_eq!(commit(dir.path()), head);
    // what `writeIndex` leaves, and an explainer next to it
    let index = format!(".explainer/index-{head}.json");
    write_files(
        dir.path(),
        &[
            (index.as_str(), "{}\n"),
            (".explainer/.gitignore", "index-*.json\n"),
            (".explainer/x.explainer.json", "{}\n"),
        ],
    );
    assert_eq!(commit(dir.path()), head);
    assert!(is_work_tree_clean(dir.path(), None).unwrap());
}

#[test]
fn files_that_are_never_indexed_do_not_make_the_tree_dirty() {
    let dir = make_repo(SOURCE_FILES, true);
    let head = git(dir.path(), &["rev-parse", "HEAD"])[..7].to_string();
    write_files(
        dir.path(),
        &[
            ("draft.patch.json", "{}\n"),
            ("tour.explainer.json", "{}\n"),
        ],
    );
    assert_eq!(commit(dir.path()), head);
    // a renamed tracked file does: both of its paths are in the status
    git(dir.path(), &["mv", "README.md", "READ.md"]);
    assert_eq!(
        work_tree_status(dir.path(), None, None).unwrap().as_deref(),
        Some("R  READ.md\0README.md")
    );
    assert!(is_working_tree_id(&commit(dir.path())));
}

#[test]
fn it_is_wt_hash_for_a_repository_without_commits() {
    let dir = make_repo(SOURCE_FILES, false);
    assert!(is_working_tree_id(&commit(dir.path())));
}

#[test]
fn it_is_wt_hash_when_root_is_a_subdirectory_of_the_work_tree_even_if_clean() {
    let dir = make_repo(
        &[
            ("pkg/a.ts", "export const a = 1;\n"),
            ("top.ts", "export {};\n"),
        ],
        true,
    );
    let a = commit(&dir.join("pkg"));
    assert!(is_working_tree_id(&a), "{a}");
    // Deterministic: it only depends on the indexed files (paths are relative to the root).
    let copy = make_dir(&[("a.ts", "export const a = 1;\n")]);
    assert_eq!(commit(copy.path()), a);
}

#[test]
fn an_explicit_commit_wins_over_everything() {
    let dir = make_repo(SOURCE_FILES, true);
    assert_eq!(
        index_commit(dir.path(), Some("release-1")).unwrap(),
        "release-1"
    );
    let error = index_commit(dir.path(), Some("../x")).unwrap_err();
    assert!(error.to_string().contains("invalid commit id"), "{error}");
}

// ─── commit id without git ──────────────────────────────────────────────────────────────────────

#[test]
fn without_git_it_is_wt_hash_of_the_files_deterministic_and_content_sensitive() {
    let dir = make_dir(SOURCE_FILES);
    let a = commit(dir.path());
    let b = commit(dir.path());
    assert!(is_working_tree_id(&a), "{a}");
    assert_eq!(b, a);
    fs::write(dir.join("README.md"), "changed\n").unwrap();
    assert_ne!(commit(dir.path()), a);
}

#[test]
fn without_git_it_does_not_depend_on_the_directory_it_lives_in() {
    let one = make_dir(SOURCE_FILES);
    let two = make_dir(SOURCE_FILES);
    assert_eq!(commit(one.path()), commit(two.path()));
}

#[test]
fn resolve_commit_id_works_on_plain_file_lists() {
    let files = [ph("a.ts", "sha256:aaaaaaaaaaaa")];
    let dir = empty_dir();
    fs::create_dir(dir.join("x")).unwrap();
    let options = CommitIdOptions {
        root: dir.path(),
        files: &files,
        ..CommitIdOptions::default()
    };
    assert_eq!(
        resolve_commit_id(&options).unwrap(),
        working_tree_id(&files)
    );
    let explicit = CommitIdOptions {
        commit: Some("abc"),
        ..options
    };
    assert_eq!(resolve_commit_id(&explicit).unwrap(), "abc");
}
