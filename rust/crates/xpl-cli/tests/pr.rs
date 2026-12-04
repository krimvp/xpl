//! Port of the tests of `packages/cli/test/pr.test.ts` that need only `xpl pr prepare` and `xpl pr cleanup`
//! (`pr.rs`, `pr_checkout.rs`). The fake `gh` is a shell script on PATH that answers with a file and writes its
//! arguments one per line (TypeScript's writes a JSON array); git reads `root/` for
//! `https://github.com/team/project.git` through `insteadOf` in its own global configuration.
//!
//! The tests of `pr create`, `pr finish`, `pr link`, `pr check-link` and the CI preview script are at the end,
//! ignored: those actions are not ported.

mod common;

use std::os::unix::fs::PermissionsExt;

use common::{
    git, invoke, make_temp_dir, read_file, read_json, write_file, Invocation, InvokeOptions,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct Fixture {
    root: String,
    base: String,
    head: String,
    tools: String,
    cache: String,
    response: Value,
}

const GH: &str = "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$GH_ARGS\"\ncat \"$GH_DATA\"\n";

fn executable(path: &str, text: &str) {
    std::fs::write(path, text).expect("a script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("a mode");
}

/// `fixture()`: a repository whose head edits, adds, deletes and renames a file, served as PR 7.
fn fixture() -> Fixture {
    let root = make_temp_dir();
    write_file(&root, "app.ts", "export function app() { return 1; }\n");
    write_file(
        &root,
        "caller.ts",
        "import { app } from './app.js';\nexport function call() { return app(); }\n",
    );
    write_file(&root, "gone.ts", "export const gone = 1;\n");
    write_file(
        &root,
        "old.ts",
        "export function renamed() { return 'same'; }\n",
    );
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "base"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    write_file(&root, "app.ts", "export function app() { return 2; }\n");
    write_file(&root, "new.ts", "export const fresh = 3;\n");
    std::fs::remove_file(format!("{root}/gone.ts")).expect("the file goes");
    std::fs::rename(format!("{root}/old.ts"), format!("{root}/renamed.ts")).expect("a rename");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "head"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let tools = make_temp_dir();
    executable(&format!("{tools}/gh"), GH);
    let response = json!({
        "number": 7,
        "base": { "sha": base, "ref": "main", "repo": { "full_name": "team/project" } },
        "head": { "sha": head, "ref": "feature", "repo": { "full_name": "team/project" } },
    });
    write_file(&tools, "response.json", &response.to_string());
    write_file(
        &tools,
        "gitconfig",
        &format!("[url \"file://{root}\"]\n\tinsteadOf = https://github.com/team/project.git\n"),
    );
    Fixture {
        root,
        base,
        head,
        tools,
        cache: make_temp_dir(),
        response,
    }
}

impl Fixture {
    fn env(&self) -> Vec<(String, Option<String>)> {
        let path = std::env::var("PATH").unwrap_or_default();
        [
            ("PATH", format!("{}:{path}", self.tools)),
            ("GH_DATA", format!("{}/response.json", self.tools)),
            ("GH_ARGS", format!("{}/args.txt", self.tools)),
            ("GIT_CONFIG_GLOBAL", format!("{}/gitconfig", self.tools)),
            ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), Some(value)))
        .collect()
    }

    /// `xpl <argv>` in `cwd` with the fixture's environment and `more` on top.
    fn run_in(&self, cwd: &str, argv: &[&str], more: &[(&str, &str)]) -> Invocation {
        let mut env = self.env();
        env.extend(
            more.iter()
                .map(|(name, value)| ((*name).to_string(), Some((*value).to_string()))),
        );
        invoke(
            argv,
            InvokeOptions {
                cwd: Some(cwd.to_string()),
                env,
                ..InvokeOptions::default()
            },
        )
    }

    fn prepare(&self, more: &[&str]) -> Invocation {
        let argv = [
            &[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                &self.cache,
                "--json",
            ][..],
            more,
        ]
        .concat();
        self.run_in(&self.root, &argv, &[])
    }

    fn respond(&mut self, response: Value) {
        write_file(&self.tools, "response.json", &response.to_string());
        self.response = response;
    }

    /// A new head commit, which the answer of `gh` then names.
    fn commit_head(&mut self, message: &str) -> String {
        git(&self.root, &["add", "-A", "-f"]);
        git(&self.root, &["commit", "-qm", message]);
        let head = git(&self.root, &["rev-parse", "HEAD"]);
        let mut response = self.response.clone();
        response["head"]["sha"] = Value::from(head.clone());
        self.respond(response);
        head
    }
}

fn names(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn parsed(result: &Invocation) -> Value {
    serde_json::from_str(&result.out)
        .unwrap_or_else(|error| panic!("not JSON ({error}): {}\n{}", result.out, result.err))
}

fn error_of(result: &Invocation) -> String {
    parsed(result)["error"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn paths(list: &Value) -> Vec<&str> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|file| file["path"].as_str().expect("a path"))
        .collect()
}

#[test]
fn ignores_inherited_developer_git_overrides_for_indexing_changes_and_source_reads() {
    let f = fixture();
    let developer = make_temp_dir();
    write_file(&developer, "developer.ts", "export const developer = 99;\n");
    git(&developer, &["init", "-q", "-b", "developer"]);
    git(&developer, &["add", "."]);
    git(
        &developer,
        &["commit", "-qm", "unrelated developer repository"],
    );
    write_file(&developer, "developer.ts", "dirty developer work\n");
    let index = std::fs::read(format!("{developer}/.git/index")).expect("the git index");
    let (git_dir, index_file) = (
        format!("{developer}/.git"),
        format!("{developer}/.git/index"),
    );
    let result = f.run_in(
        &developer,
        &[
            "pr",
            "prepare",
            "team/project#7",
            "--cache-dir",
            &f.cache,
            "--json",
        ],
        &[
            ("GIT_DIR", &git_dir),
            ("GIT_WORK_TREE", &developer),
            ("GIT_INDEX_FILE", &index_file),
        ],
    );
    assert_eq!(result.code, 0, "{}", result.out);
    let output = parsed(&result);
    let directory = output["directory"].as_str().expect("a directory");
    let manifest = read_json(directory, "input.json");
    assert_eq!(
        paths(&manifest["change"]["files"]),
        ["app.ts", "gone.ts", "new.ts", "renamed.ts"]
    );
    let new = manifest["sources"]
        .as_array()
        .expect("sources")
        .iter()
        .find(|file| file["path"] == "new.ts");
    assert_eq!(
        new.expect("new.ts")["after"],
        json!({ "state": "text", "text": "export const fresh = 3;\n" })
    );
    let saved = read_json(
        directory,
        manifest["index"]["path"].as_str().expect("a path"),
    );
    assert_eq!(
        paths(&saved["files"]),
        ["app.ts", "caller.ts", "new.ts", "renamed.ts"]
    );
    assert_eq!(saved["commit"], f.head.as_str());
    assert_eq!(
        git(
            output["repository"].as_str().expect("a repository"),
            &["rev-parse", "HEAD"]
        ),
        f.head
    );
    assert_eq!(
        std::fs::read(format!("{developer}/.git/index")).expect("the git index"),
        index
    );
    assert_eq!(
        read_file(&developer, "developer.ts"),
        "dirty developer work\n"
    );
    assert_eq!(
        git(&developer, &["symbolic-ref", "HEAD"]),
        "refs/heads/developer"
    );
}

#[test]
fn refuses_smudge_transformed_checkout_bytes_before_indexing_or_publishing_input() {
    let mut f = fixture();
    write_file(&f.root, ".gitattributes", "new.ts filter=transform\n");
    git(&f.root, &["add", ".gitattributes"]);
    let head = f.commit_head("select a configured smudge filter");
    let config = read_file(&f.tools, "gitconfig");
    write_file(
        &f.tools,
        "gitconfig",
        &format!("{config}[filter \"transform\"]\n\tsmudge = sed s/fresh/transformed/g\n\tclean = cat\n\trequired = true\n"),
    );
    let result = f.prepare(&[]);
    assert_eq!(result.code, 1, "{}", result.out);
    assert!(
        error_of(&result).contains("new.ts differs from the raw head blob"),
        "{}",
        result.out
    );
    assert!(names(&f.cache).is_empty());
    assert_eq!(
        git(&f.root, &["show", &format!("{head}:new.ts")]),
        "export const fresh = 3;"
    );
}

#[test]
fn rejects_non_github_and_ambiguous_inputs_before_fetching() {
    let root = make_temp_dir();
    for input in [
        "https://example.com/a/b/pull/1",
        "https://github.com/a/b/issues/1",
        "a/b#0",
        "a/b#1/extra",
    ] {
        let result = invoke(
            &["pr", "prepare", input, "--json"],
            InvokeOptions {
                cwd: Some(root.clone()),
                ..InvokeOptions::default()
            },
        );
        assert_eq!(result.code, 2, "{input}");
        assert!(
            error_of(&result).contains("GitHub PR"),
            "{input}: {}",
            result.out
        );
    }
}

#[test]
fn prepares_exact_commits_head_analysis_and_changed_source_without_touching_a_dirty_checkout() {
    let f = fixture();
    write_file(&f.root, "app.ts", "staged work\n");
    git(&f.root, &["add", "app.ts"]);
    write_file(&f.root, "app.ts", "unstaged work\n");
    write_file(&f.root, "untracked.txt", "local work\n");
    let branch = git(&f.root, &["symbolic-ref", "HEAD"]);
    let refs = git(&f.root, &["show-ref"]);
    let index = std::fs::read(format!("{}/.git/index", f.root)).expect("the git index");
    let status = git(&f.root, &["status", "--porcelain=v1"]);
    let result = f.run_in(
        &f.root,
        &[
            "pr",
            "prepare",
            "team/project",
            "7",
            "--cache-dir",
            &f.cache,
            "--json",
        ],
        &[],
    );
    assert_eq!(result.code, 0, "{}{}", result.err, result.out);
    let output = parsed(&result);
    let directory = output["directory"].as_str().expect("a directory");
    let repository = output["repository"].as_str().expect("a repository");
    let manifest = read_json(directory, "input.json");
    assert_eq!(manifest["kind"], "github-pr-input");
    assert_eq!(manifest["pr"]["base"]["sha"], f.base.as_str());
    assert_eq!(manifest["pr"]["head"]["sha"], f.head.as_str());
    assert_eq!(git(repository, &["rev-parse", "HEAD"]), f.head);
    assert_eq!(
        git(repository, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "HEAD"
    );
    let statuses: Vec<(&str, &str)> = manifest["change"]["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|file| {
            (
                file["path"].as_str().expect("a path"),
                file["status"].as_str().expect("a status"),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("app.ts", "modified"),
            ("gone.ts", "deleted"),
            ("new.ts", "added"),
            ("renamed.ts", "renamed")
        ]
    );
    let sources: Vec<(Value, Value)> = manifest["sources"]
        .as_array()
        .expect("sources")
        .iter()
        .map(|file| (file["before"].clone(), file["after"].clone()))
        .collect();
    let text = |text: &str| json!({ "state": "text", "text": text });
    let absent = json!({ "state": "absent" });
    assert_eq!(
        sources,
        [
            (
                text("export function app() { return 1; }\n"),
                text("export function app() { return 2; }\n")
            ),
            (text("export const gone = 1;\n"), absent.clone()),
            (absent, text("export const fresh = 3;\n")),
            (
                text("export function renamed() { return 'same'; }\n"),
                text("export function renamed() { return 'same'; }\n")
            ),
        ]
    );
    let saved = read_json(
        directory,
        manifest["index"]["path"].as_str().expect("a path"),
    );
    assert_eq!(saved["commit"], f.head.as_str());
    assert_eq!(saved["languages"]["typescript"]["refs"], "heuristic");
    let app = manifest["analysis"]["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .find(|symbol| symbol["id"] == "sym:app.ts#app")
        .expect("app");
    assert_eq!(app["callers"][0]["resolution"], "heuristic");
    assert_eq!(
        read_file(&f.tools, "args.txt"),
        "api\n--hostname\ngithub.com\nrepos/team/project/pulls/7\n"
    );
    assert_eq!(git(&f.root, &["symbolic-ref", "HEAD"]), branch);
    assert_eq!(git(&f.root, &["show-ref"]), refs);
    assert_eq!(
        std::fs::read(format!("{}/.git/index", f.root)).expect("the git index"),
        index
    );
    assert_eq!(git(&f.root, &["status", "--porcelain=v1"]), status);
    assert_eq!(read_file(&f.root, "app.ts"), "unstaged work\n");
    assert_eq!(read_file(&f.root, "untracked.txt"), "local work\n");
    assert!(!names(repository).contains(&"input.json".to_string()));
}

#[test]
fn refuses_index_output_through_a_pr_supplied_symlink_and_removes_failed_staging() {
    let mut f = fixture();
    let victim = write_file(&f.tools, "victim", "keep this file\n");
    std::fs::create_dir_all(format!("{}/.explainer", f.root)).expect("a folder");
    std::os::unix::fs::symlink(&victim, format!("{}/.explainer/.gitignore", f.root))
        .expect("a link");
    git(&f.root, &["add", ".explainer/.gitignore"]);
    f.commit_head("unsafe index output");
    let result = f.prepare(&[]);
    assert_eq!(result.code, 1, "{}", result.out);
    assert!(error_of(&result).contains("symlink"), "{}", result.out);
    assert_eq!(read_file(&f.tools, "victim"), "keep this file\n");
    assert!(names(&f.cache).is_empty());
}

#[test]
fn rejects_misbound_api_identities_and_reports_unavailable_gh_access_without_staging() {
    let mut f = fixture();
    let original = f.response.clone();
    let mut responses = vec![original.clone(), original.clone(), original.clone()];
    responses[0]["number"] = json!(8);
    responses[1]["base"]["repo"]["full_name"] = json!("other/project");
    responses[2]["head"]["sha"] = json!("1234567");
    for response in responses {
        f.respond(response);
        let result = f.run_in(
            &f.root,
            &[
                "pr",
                "prepare",
                "https://github.com/team/project/pull/7",
                "--cache-dir",
                &f.cache,
                "--json",
            ],
            &[],
        );
        assert_eq!(result.code, 1, "{}", result.out);
        assert!(
            error_of(&result).contains("GitHub PR response"),
            "{}",
            result.out
        );
        assert!(names(&f.cache).is_empty());
    }
    executable(
        &format!("{}/gh", f.tools),
        "#!/bin/sh\nprintf 'repository access denied' >&2\nexit 1\n",
    );
    let denied = f.prepare(&[]);
    assert_eq!(denied.code, 1);
    assert!(
        error_of(&denied).contains("Check existing gh access"),
        "{}",
        denied.out
    );
    assert!(
        error_of(&denied).contains("repository access denied"),
        "{}",
        denied.out
    );
    assert!(names(&f.cache).is_empty());
}

#[test]
fn fetches_an_inaccessible_fork_via_its_pr_ref_but_refuses_a_ref_that_moved_past_the_resolved_head()
{
    let mut f = fixture();
    git(&f.root, &["update-ref", "refs/pull/7/head", &f.head]);
    let real = String::from_utf8_lossy(
        &std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .expect("sh runs")
            .stdout,
    )
    .trim()
    .to_string();
    executable(
        &format!("{}/git", f.tools),
        &format!(
            "#!/bin/sh\nfor last; do :; done\ncase \" $* \" in *\" fetch \"*) if [ \"$last\" = \"$DENIED_HEAD\" ]; then echo 'simulated inaccessible fork SHA' >&2; exit 1; fi;; esac\nexec {real} \"$@\"\n"
        ),
    );
    let mut response = f.response.clone();
    response["head"]["repo"] = Value::Null;
    f.respond(response);
    let argv = [
        "pr",
        "prepare",
        "team/project#7",
        "--cache-dir",
        &f.cache,
        "--json",
    ];
    let good = f.run_in(&f.root, &argv, &[("DENIED_HEAD", &f.head)]);
    assert_eq!(good.code, 0, "{}", good.out);
    let output = parsed(&good);
    let directory = output["directory"].as_str().expect("a directory");
    assert_eq!(
        read_json(directory, "input.json")["pr"]["head"]["repository"],
        Value::Null
    );
    assert_eq!(
        git(
            output["repository"].as_str().expect("a repository"),
            &["rev-parse", "HEAD"]
        ),
        f.head
    );
    let retained = names(&f.cache);
    // The only advertised PR ref now names the base; the old resolved head cannot be fetched.
    git(&f.root, &["update-ref", "refs/pull/7/head", &f.base]);
    let bad = f.run_in(&f.root, &argv, &[("DENIED_HEAD", &f.head)]);
    assert_eq!(bad.code, 1);
    assert!(
        error_of(&bad).contains(&format!("cannot fetch exact head {}", f.head)),
        "{}",
        bad.out
    );
    assert!(
        error_of(&bad).contains("Owned input removed; no ready output was written"),
        "{}",
        bad.out
    );
    assert_eq!(names(&f.cache), retained);
}

#[test]
fn retains_immutable_old_inputs_when_a_new_head_is_prepared_and_cleans_only_owned_storage() {
    let mut f = fixture();
    let first = f.prepare(&[]);
    assert_eq!(first.code, 0, "{}", first.out);
    let old = parsed(&first);
    let (old_directory, manifest_path) = (
        old["directory"].as_str().expect("a directory").to_string(),
        old["manifestPath"]
            .as_str()
            .expect("a manifest")
            .to_string(),
    );
    let original = std::fs::read(&manifest_path).expect("the manifest");
    let manifest: Value = serde_json::from_slice(&original).expect("JSON");
    let mode = std::fs::metadata(&manifest_path)
        .expect("the manifest")
        .permissions()
        .mode();
    assert_eq!(mode & 0o222, 0);
    let index = std::fs::read(format!(
        "{old_directory}/{}",
        manifest["index"]["path"].as_str().expect("a path")
    ))
    .expect("the index");
    let sha: String = Sha256::digest(&index)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(manifest["index"]["sha256"], sha.as_str());
    write_file(&f.root, "app.ts", "export function app() { return 4; }\n");
    let new_head = f.commit_head("new head");
    let second = f.prepare(&[]);
    assert_eq!(second.code, 0, "{}", second.out);
    let next = parsed(&second);
    let next_directory = next["directory"].as_str().expect("a directory").to_string();
    assert_ne!(next_directory, old_directory);
    assert_eq!(
        read_json(&next_directory, "input.json")["pr"]["head"]["sha"],
        new_head.as_str()
    );
    assert_eq!(
        std::fs::read(&manifest_path).expect("the manifest"),
        original
    );
    let cleanup = |directory: &str| {
        invoke(
            &[
                "pr",
                "cleanup",
                directory,
                "--cache-dir",
                &f.cache,
                "--json",
            ],
            InvokeOptions {
                cwd: Some(f.root.clone()),
                ..InvokeOptions::default()
            },
        )
    };
    let unowned = format!("{}/input-unowned", f.cache);
    write_file(&unowned, "keep.txt", "keep\n");
    let refused = cleanup(&unowned);
    assert_eq!(refused.code, 1);
    assert!(
        error_of(&refused).contains("ownership marker"),
        "{}",
        refused.out
    );
    assert_eq!(read_file(&unowned, "keep.txt"), "keep\n");
    let alias = format!("{}/input-alias", f.cache);
    std::os::unix::fs::symlink(&old_directory, &alias).expect("a link");
    let symlink = cleanup(&alias);
    assert_eq!(symlink.code, 1);
    assert!(
        error_of(&symlink).contains("symlinks are refused"),
        "{}",
        symlink.out
    );
    let cleaned = cleanup(&old_directory);
    assert_eq!(cleaned.code, 0, "{}", cleaned.out);
    let mut expected = vec![
        "input-alias".to_string(),
        "input-unowned".to_string(),
        next_directory
            .rsplit('/')
            .next()
            .expect("a name")
            .to_string(),
    ];
    expected.sort();
    assert_eq!(names(&f.cache), expected);
    assert_eq!(
        read_json(&next_directory, "input.json")["pr"]["head"]["sha"],
        new_head.as_str()
    );
}

#[test]
fn rejects_storage_inside_the_developer_tree_including_symlink_aliases_from_outside_it() {
    let f = fixture();
    std::os::unix::fs::symlink(&f.root, format!("{}/alias", f.tools)).expect("a link");
    for cache in [
        format!("{}/owned", f.root),
        format!("{}/alias/owned", f.tools),
    ] {
        let result = f.run_in(
            &f.root,
            &[
                "pr",
                "prepare",
                "team/project#7",
                "--cache-dir",
                &cache,
                "--json",
            ],
            &[],
        );
        assert_eq!(result.code, 1, "{}", result.out);
        assert!(
            error_of(&result).contains("inside the developer checkout"),
            "{}",
            result.out
        );
    }
    assert_eq!(git(&f.root, &["status", "--porcelain=v1"]), "");
    assert_eq!(
        names(&f.tools),
        ["alias", "gh", "gitconfig", "response.json"]
    );
}

#[test]
fn removes_failed_base_fetch_and_required_index_staging_with_no_input_manifest_published() {
    let mut f = fixture();
    let mut response = f.response.clone();
    response["base"]["sha"] = json!("a".repeat(40));
    write_file(&f.tools, "response.json", &response.to_string());
    let base_failure = f.prepare(&[]);
    assert_eq!(base_failure.code, 1);
    assert!(
        error_of(&base_failure).contains("fetch"),
        "{}",
        base_failure.out
    );
    assert!(names(&f.cache).is_empty());
    for name in ["app.ts", "caller.ts", "new.ts", "renamed.ts"] {
        std::fs::remove_file(format!("{}/{name}", f.root)).expect("the file goes");
    }
    write_file(&f.root, "main.rs", "fn main() {}\n");
    f.commit_head("Rust-only head");
    let index_failure = f.prepare(&["--precise", "require"]);
    assert_eq!(index_failure.code, 1);
    assert!(
        error_of(&index_failure).contains("rust"),
        "{}",
        index_failure.out
    );
    assert!(
        error_of(&index_failure).contains("no ready output was written"),
        "{}",
        index_failure.out
    );
    assert!(names(&f.cache).is_empty());
}

// ─── Actions that are not ported ────────────────────────────────────────────────────────────────

#[test]
#[ignore = "needs xpl pr create"]
fn hands_exact_pr_input_to_the_installed_creation_skill_without_starting_a_model() {}

#[test]
#[ignore = "needs xpl pr finish"]
fn finishes_and_stages_an_exact_ready_pr_snapshot_without_changing_developer_work() {}

#[test]
#[ignore = "needs xpl pr finish"]
fn keeps_the_previous_local_version_when_pr_changes_at_promotion() {}

#[test]
#[ignore = "needs xpl pr finish"]
fn rechecks_an_updated_side_after_export_retains_historical_output_and_binds_the_next_creation() {}

#[test]
#[ignore = "needs xpl pr finish"]
fn fails_closed_on_unavailable_api_access_and_readiness_errors_while_retaining_input_and_authored_work(
) {
}

#[test]
#[ignore = "needs xpl pr finish"]
fn refuses_source_bytes_changed_after_creation_even_when_normalized_index_hashes_still_match() {}

#[test]
#[ignore = "needs xpl pr finish"]
fn refuses_changed_installation_bindings_and_tampered_input_indexes_without_publishing_results() {}

#[test]
#[ignore = "needs xpl pr link"]
fn keeps_one_pr_comment_on_the_current_preview_and_marks_it_outdated_when_the_head_moves() {}

#[test]
#[ignore = "needs xpl pr link"]
fn refuses_untrusted_exposed_or_stale_links_and_keeps_the_previous_link_when_a_write_fails() {}

#[test]
#[ignore = "needs xpl pr create (scripts/pr-preview.mjs)"]
fn refuses_invalid_settings_before_authoring_or_publishing() {}

#[test]
#[ignore = "needs xpl pr create, finish and link (scripts/pr-preview.mjs)"]
fn authors_publishes_and_updates_one_comment_a_moving_head_preserves_the_previous_current() {}
