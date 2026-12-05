//! `xpl pr`. The fake `gh` is a shell script on PATH that answers with a file and writes its arguments one per
//! line; git reads `root/` for `https://github.com/team/project.git` through `insteadOf` in its own global
//! configuration. The link tests use a second `sh` stub, [`GITHUB`], that keeps PR comments. The tests of the
//! CI script (`scripts/pr-preview.mjs`) need Node and are ignored by default.

#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use common::{
    git, invoke, make_temp_dir, read_file, read_json, write_file, Invocation, InvokeOptions,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_cli::cli::run_on_big_stack;
use xpl_cli::context::{process_env, Io};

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

// ─── Creation, finish, stage and link ───────────────────────────────────────────────────────────
//
// TypeScript's installed skill runs the source CLI through tsx. Here `bin/xpl` is the launcher of a Rust build
// (`setup::launcher`), bound to `xpl-cli`, an sh script that runs the Rust binary of this build.

const RUST_XPL: &str = env!("CARGO_BIN_EXE_xpl");

struct Installed {
    skill: String,
    cli: String,
    viewer: String,
}

/// `installedSkill()`.
fn installed_skill() -> Installed {
    let dir = make_temp_dir();
    let skill = format!("{dir}/skill");
    copy_tree(
        &format!("{}/skill/code-explainer", common::repo_root()),
        &skill,
    );
    // a small script, as TypeScript's: the installation binds the hash of `cli`, and hashing the debug binary
    // takes seconds
    let cli = format!("{dir}/xpl-cli");
    executable(&cli, &format!("#!/bin/sh\nexec '{RUST_XPL}' \"$@\"\n"));
    executable(&format!("{skill}/bin/xpl"), &xpl_cli::setup::launcher(&cli));
    let mut files = serde_json::Map::new();
    for file in ["SKILL.md", "bin/xpl", "reference/create.md"] {
        let bytes = std::fs::read(format!("{skill}/{file}")).expect("a skill file");
        files.insert(file.to_string(), json!(hex(&Sha256::digest(bytes))));
    }
    write_file(
        &skill,
        "xpl-install.json",
        &json!({ "version": "0.0.0", "cli": cli, "files": files }).to_string(),
    );
    Installed {
        skill,
        cli,
        viewer: common::write_viewer_stub(),
    }
}

fn copy_tree(from: &str, to: &str) {
    std::fs::create_dir_all(to).expect("a folder");
    for entry in std::fs::read_dir(from).expect("a folder").flatten() {
        let target = format!("{to}/{}", entry.file_name().to_string_lossy());
        if entry.file_type().expect("a type").is_dir() {
            copy_tree(&entry.path().to_string_lossy(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("a copy");
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256_of(path: &str) -> String {
    hex(&Sha256::digest(std::fs::read(path).expect("a file")))
}

/// The recorded authoring response of `creation()`, independent of draft prose.
fn recorded_patch() -> Value {
    json!({
        "scope": { "audience": "reviewers" },
        "nodes": [
            { "id": "file:app.ts", "summary": "Changed: app returns two for every call.",
              "anchors": [{ "file": "app.ts", "symbol": "app", "role": "definition" }] },
            { "id": "file:new.ts", "summary": "New: fresh exports the value three.",
              "anchors": [{ "file": "new.ts", "symbol": "fresh", "role": "definition" }] },
            { "id": "file:renamed.ts", "summary": "Unchanged: renamed returns the same string from its new path.",
              "anchors": [{ "file": "renamed.ts", "symbol": "renamed", "role": "definition" }] },
        ],
        "concepts": [{
            "id": "concept:removed-source",
            "label": "Removed export",
            "summary": "The change deletes the gone export from head.",
            "anchors": [{ "file": "gone.ts", "at": "base", "find": "export const gone = 1;", "role": "definition" }],
        }],
        "views": [{
            "id": "view:recorded-change", "type": "graph", "title": "Changed exports",
            "include": ["file:app.ts", "file:new.ts", "file:renamed.ts"], "stubs": { "mode": "none" },
        }],
        "tours": [{
            "id": "tour:recorded-change",
            "title": "Review the changed exports",
            "summary": "The change edits the return value, adds one export, removes one and moves a function to a new file. External importers may fail after the deletion; this fixture contains no tests.",
            "steps": [
                { "id": "app", "view": "view:recorded-change", "focus": ["file:app.ts"],
                  "note": "### Callers receive a different value\nThe caller still invokes app without arguments. Before: the result was one. Now: the result is two.",
                  "code": [
                      { "file": "app.ts", "at": "base", "find": "export function app() { return 1; }", "role": "definition" },
                      { "file": "app.ts", "symbol": "app", "role": "definition" },
                  ] },
                { "id": "new", "view": "view:recorded-change", "focus": ["file:new.ts"],
                  "note": "### A new exported constant\nConsumers can import fresh. No caller of this constant appears in the head snapshot.",
                  "code": [{ "file": "new.ts", "symbol": "fresh", "role": "definition" }] },
                { "id": "renamed", "view": "view:recorded-change", "focus": ["file:renamed.ts"],
                  "note": "### The function moves without changing its body\nThe rename keeps the returned string. Compare old.ts with renamed.ts.",
                  "code": [
                      { "file": "old.ts", "at": "base", "find": "export function renamed() { return 'same'; }", "role": "definition" },
                      { "file": "renamed.ts", "symbol": "renamed", "role": "definition" },
                  ] },
                { "id": "removed", "focus": ["concept:removed-source"], "view": "view:recorded-change",
                  "note": "### The removed export may break external consumers\nHead has no gone.ts. This fixture has no tests and cannot establish behavior for external importers.",
                  "code": [{ "file": "gone.ts", "at": "base", "find": "export const gone = 1;", "role": "definition" }] },
            ],
        }],
    })
}

struct Creation {
    f: Fixture,
    installed: Installed,
    directory: String,
    repository: String,
    handoff: Value,
    /// Variables on top of the fixture's (`XPL_VIEWER_HTML`, and what a test adds).
    more: Vec<(String, String)>,
}

impl Creation {
    fn run(&self, argv: &[&str]) -> Invocation {
        self.run_with(argv, &[])
    }

    fn run_with(&self, argv: &[&str], extra: &[(&str, &str)]) -> Invocation {
        let mut more: Vec<(&str, &str)> = self
            .more
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        more.extend_from_slice(extra);
        self.f.run_in(&self.f.root, argv, &more)
    }

    fn finish(&self) -> Invocation {
        self.run(&[
            "pr",
            "finish",
            &self.directory,
            "--cache-dir",
            &self.f.cache,
            "--json",
        ])
    }

    /// `runInstalled(...args)`: the handoff's command line with `args` and `--json`, in the developer checkout,
    /// whose git variables and an inherited `XPL_CLI` the command must not use.
    fn run_installed(&self, args: &[&str]) -> String {
        let command: Vec<String> = self.handoff["command"]
            .as_array()
            .expect("a command")
            .iter()
            .map(|arg| arg.as_str().expect("text").to_string())
            .collect();
        let root = &self.f.root;
        let mut child = std::process::Command::new(&command[0]);
        child
            .args(&command[1..])
            .args(args)
            .arg("--json")
            .current_dir(root)
            .env("GIT_DIR", format!("{root}/.git"))
            .env("GIT_WORK_TREE", root)
            .env("GIT_INDEX_FILE", format!("{root}/.git/index"))
            .env("XPL_CLI", "/invalid-inherited-cli");
        for (name, value) in self.f.env() {
            child.env(name, value.unwrap_or_default());
        }
        for (name, value) in &self.more {
            child.env(name, value);
        }
        let output = child.output().expect("the installed command runs");
        let out = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "{out}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        out
    }

    fn results(&self) -> Vec<String> {
        names(&self.directory)
            .into_iter()
            .filter(|name| name.starts_with("result-"))
            .collect()
    }
}

/// `afterEach`: staged version folders are read-only; make them removable again.
struct Staged(String);

impl Drop for Staged {
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(&self.0) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with("version-") {
                    let _ = std::fs::set_permissions(
                        entry.path(),
                        std::fs::Permissions::from_mode(0o700),
                    );
                }
            }
        }
    }
}

fn create_args<'a>(
    f: &'a Fixture,
    skill: &'a str,
    name: &'a str,
    question: &'a str,
) -> Vec<&'a str> {
    vec![
        "pr",
        "create",
        "team/project#7",
        "--name",
        name,
        "--audience",
        "reviewers",
        "--question",
        question,
        "--skill-dir",
        skill,
        "--cache-dir",
        &f.cache,
        "--json",
    ]
}

/// `creation()`: a prepared PR handed to the installed skill, with the recorded patch linted and applied.
fn creation() -> Creation {
    let f = fixture();
    let installed = installed_skill();
    let more = vec![("XPL_VIEWER_HTML".to_string(), installed.viewer.clone())];
    let args = create_args(
        &f,
        &installed.skill,
        "review-change",
        "What changes for app callers?",
    );
    let created = f.run_in(&f.root, &args, &[("XPL_VIEWER_HTML", &installed.viewer)]);
    assert_eq!(created.code, 0, "{}\n{}", created.out, created.err);
    let output = parsed(&created);
    let directory = output["directory"].as_str().unwrap().to_string();
    let creation = Creation {
        handoff: read_json(&directory, "handoff.json"),
        repository: output["repository"].as_str().unwrap().to_string(),
        directory,
        f,
        installed,
        more,
    };
    let patch = write_file(
        &creation.directory,
        "recorded-patch.json",
        &recorded_patch().to_string(),
    );
    creation.run_installed(&["lint", "review-change", "--patch", &patch]);
    creation.run_installed(&["apply", "review-change", &patch]);
    creation
}

#[test]
fn hands_exact_pr_input_to_the_installed_creation_skill_without_starting_a_model() {
    let f = fixture();
    let installed = installed_skill();
    let args = create_args(
        &f,
        &installed.skill,
        "review-change",
        "What changes for app callers?",
    );
    let result = f.run_in(&f.root, &args, &[]);
    assert_eq!(result.code, 0, "{}", result.out);
    let output = parsed(&result);
    let directory = output["directory"].as_str().unwrap();
    let repository = output["repository"].as_str().unwrap();
    let handoff = read_json(directory, "handoff.json");
    assert_eq!(handoff["kind"], json!("github-pr-creation"));
    assert_eq!(handoff["skill"]["cli"], json!(installed.cli));
    let real = std::fs::canonicalize(&installed.skill).unwrap();
    assert_eq!(
        handoff["skill"]["launcher"],
        json!(format!("{}/bin/xpl", real.display()))
    );
    let invocation = handoff["invocation"].as_str().unwrap();
    assert!(
        invocation.starts_with(&format!("explain change {}..{}.", f.base, f.head)),
        "{invocation}"
    );
    assert!(invocation.contains(repository));
    assert!(invocation.contains("Existing guide: review-change"));
    assert!(invocation.contains("What changes for app callers?"));
    assert_eq!(
        read_json(repository, ".explainer/review-change.explainer.json")["change"],
        read_json(directory, "input.json")["change"]
    );
    assert!(read_file(directory, "draft.json").contains("TODO"));
    assert!(names(directory)
        .iter()
        .all(|name| !name.starts_with("result-")));
}

#[test]
fn finishes_and_stages_an_exact_ready_pr_snapshot_without_changing_developer_work() {
    let f = creation();
    let root = f.f.root.clone();
    write_file(&root, "app.ts", "staged developer work\n");
    git(&root, &["add", "app.ts"]);
    write_file(&root, "app.ts", "unstaged developer work\n");
    write_file(&root, "notes.txt", "untracked developer notes\n");
    let developer_index = std::fs::read(format!("{root}/.git/index")).unwrap();
    let developer_branch = git(&root, &["symbolic-ref", "HEAD"]);
    let developer_refs = git(&root, &["show-ref"]);

    let git_dir = format!("{root}/.git");
    let index_file = format!("{root}/.git/index");
    let result = f.run_with(
        &[
            "pr",
            "finish",
            &f.directory,
            "--cache-dir",
            &f.f.cache,
            "--json",
        ],
        &[
            ("GIT_DIR", &git_dir),
            ("GIT_WORK_TREE", &root),
            ("GIT_INDEX_FILE", &index_file),
            ("XPL_CLI", "/invalid-inherited-cli"),
        ],
    );
    assert_eq!(result.code, 0, "{}", result.out);
    let output = parsed(&result);
    let out_dir = output["directory"].as_str().unwrap().to_string();
    let manifest_path = output["manifestPath"].as_str().unwrap().to_string();
    let manifest = read_json(&out_dir, "result.json");
    assert_eq!(manifest["kind"], json!("github-pr-result"));
    assert_eq!(manifest["schemaVersion"], json!(1));
    assert_eq!(manifest["status"], json!("ready"));
    for key in ["pr", "observed"] {
        assert_eq!(manifest[key]["base"]["sha"], json!(f.f.base));
        assert_eq!(manifest[key]["head"]["sha"], json!(f.f.head));
    }
    assert_eq!(manifest["readiness"]["ready"], json!(true));
    assert_eq!(manifest["readiness"]["errors"], json!(0));
    assert_eq!(
        manifest["includedSource"],
        json!({
            "head": ["app.ts", "caller.ts", "new.ts", "renamed.ts"],
            "base": ["app.ts", "gone.ts", "renamed.ts"],
        })
    );
    let mut files = vec![&manifest["input"]];
    files.extend(manifest["artifacts"].as_object().unwrap().values());
    for file in files {
        let path = format!("{out_dir}/{}", file["path"].as_str().unwrap());
        assert_eq!(json!(sha256_of(&path)), file["sha256"], "{path}");
    }
    let html = common::bundle_of(&read_file(
        &out_dir,
        manifest["artifacts"]["html"]["path"].as_str().unwrap(),
    ));
    assert_eq!(
        html["files"]["app.ts"],
        json!("export function app() { return 2; }\n")
    );
    assert_eq!(
        html["baseFiles"]["app.ts"],
        json!("export function app() { return 1; }\n")
    );
    assert_eq!(
        html["baseFiles"]["gone.ts"],
        json!("export const gone = 1;\n")
    );
    assert_eq!(
        html["exportInfo"]["report"]["identity"],
        manifest["readiness"]["identity"]
    );
    let mode = std::fs::metadata(&manifest_path)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o222, 0);

    let destination = make_temp_dir();
    let _staged = Staged(destination.clone());
    let missing = f.run(&[
        "stage",
        "review-change",
        "--root",
        &f.repository,
        "--dir",
        &destination,
        "--json",
    ]);
    assert_eq!(missing.code, 1, "{}", missing.out);
    assert!(
        error_of(&missing).contains("require --pr-result"),
        "{}",
        missing.out
    );
    assert!(names(&destination).is_empty());
    for invalid in ["superseded", "input", "html", "explainer", "index", "scope"] {
        let mut changed = manifest.clone();
        match invalid {
            "superseded" => changed["status"] = json!("superseded"),
            "scope" => changed["includedSource"]["head"] = json!([]),
            "input" => changed["input"]["sha256"] = json!("a".repeat(64)),
            other => changed["artifacts"][other]["sha256"] = json!("a".repeat(64)),
        }
        let invalid_path = write_file(&out_dir, "invalid-result.json", &changed.to_string());
        let rejected = f.run(&[
            "stage",
            "review-change",
            "--root",
            &f.repository,
            "--pr-result",
            &invalid_path,
            "--dir",
            &destination,
            "--json",
        ]);
        assert_eq!(rejected.code, 1, "{}", rejected.out);
        let expected = match invalid {
            "superseded" => "requires a ready",
            "scope" => "do not describe",
            _ => "hash changed",
        };
        assert!(
            error_of(&rejected).contains(expected),
            "{invalid}: {}",
            rejected.out
        );
        assert!(names(&destination).is_empty());
    }
    let stage = f.run(&[
        "stage",
        "review-change",
        "--root",
        &f.repository,
        "--pr-result",
        &manifest_path,
        "--dir",
        &destination,
        "--json",
    ]);
    assert_eq!(stage.code, 0, "{}", stage.out);
    let version = read_json(&destination, "current/manifest.json");
    assert_eq!(version["prResult"]["manifest"], manifest);
    assert_eq!(
        version["prResult"]["sha256"],
        json!(sha256_of(&manifest_path))
    );
    assert_eq!(
        version["commits"],
        json!({ "index": f.f.head, "base": f.f.base, "head": f.f.head })
    );
    assert_eq!(version["includedSource"], manifest["includedSource"]);
    let mut staged_bundle = common::bundle_of(&read_file(&destination, "current/index.html"));
    let ready_bundle = common::bundle_of(&read_file(&out_dir, "guide.html"));
    assert_eq!(
        staged_bundle["publication"]["current"]["identity"],
        manifest["readiness"]["identity"]
    );
    staged_bundle.shift_remove("publication");
    assert_eq!(staged_bundle, ready_bundle);
    assert_eq!(
        version["artifacts"]["html"]["sha256"],
        json!(sha256_of(&format!("{destination}/current/index.html")))
    );

    assert_eq!(
        std::fs::read(format!("{root}/.git/index")).unwrap(),
        developer_index
    );
    assert_eq!(git(&root, &["symbolic-ref", "HEAD"]), developer_branch);
    assert_eq!(git(&root, &["show-ref"]), developer_refs);
    assert_eq!(read_file(&root, "app.ts"), "unstaged developer work\n");
    assert_eq!(read_file(&root, "notes.txt"), "untracked developer notes\n");
    let saved = std::fs::read(&manifest_path).unwrap();
    let repeat = f.finish();
    assert_eq!(repeat.code, 0, "{}", repeat.out);
    assert_ne!(parsed(&repeat)["directory"], output["directory"]);
    assert_eq!(std::fs::read(&manifest_path).unwrap(), saved);
}

/// `it.each(["head", "base", "unavailable", "source-during-check"])`.
fn keeps_the_previous_local_version_when_pr_changes_at_promotion(failure: &'static str) {
    let f = creation();
    let finish = f.finish();
    assert_eq!(finish.code, 0, "{}", finish.out);
    let ready = parsed(&finish);
    let destination = make_temp_dir();
    let _staged = Staged(destination.clone());
    let manifest_path = ready["manifestPath"].as_str().unwrap().to_string();
    let args = [
        "stage",
        "review-change",
        "--root",
        &f.repository,
        "--pr-result",
        &manifest_path,
        "--dir",
        &destination,
    ];
    let first = f.run(&args);
    assert_eq!(first.code, 0, "{}", first.err);
    let old_html = std::fs::read(format!("{destination}/current/index.html")).unwrap();
    let old_manifest = std::fs::read(format!("{destination}/current/manifest.json")).unwrap();
    let old_versions = names(&destination);

    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let staged = Arc::new(Mutex::new(false));
    let (sink, seen) = (Arc::clone(&errors), Arc::clone(&staged));
    let tools = f.f.tools.clone();
    let repository = f.repository.clone();
    let response = f.f.response.clone();
    let mut io = Io::new(
        move |text: &str| {
            if !text.starts_with("Staged ") {
                return;
            }
            *seen.lock().unwrap() = true;
            match failure {
                "head" | "base" => {
                    let mut response = response.clone();
                    response[failure]["sha"] = json!("a".repeat(40));
                    write_file(&tools, "response.json", &response.to_string());
                }
                "unavailable" => executable(
                    &format!("{tools}/gh"),
                    "#!/bin/sh\nprintf 'access unavailable' >&2\nexit 1\n",
                ),
                _ => executable(
                    &format!("{tools}/gh"),
                    &format!(
                        "#!/bin/sh\nprintf 'export function app() {{ return 99; }}\\n' > '{repository}/app.ts'\ncat \"$GH_DATA\"\n"
                    ),
                ),
            }
        },
        move |text: &str| sink.lock().unwrap().push(text.to_string()),
    );
    io.cwd = Some(f.f.root.clone());
    let mut env = process_env();
    for (name, value) in f.f.env() {
        env.insert(name, value.unwrap_or_default());
    }
    for (name, value) in &f.more {
        env.insert(name.clone(), value.clone());
    }
    io.env = Some(env);
    let argv: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let code = run_on_big_stack(argv, io).unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    let errors = errors.lock().unwrap().join("\n");
    assert!(*staged.lock().unwrap());
    assert_eq!(code, 1, "{errors}");
    assert!(
        errors.contains("previous current version retained"),
        "{errors}"
    );
    let expected = match failure {
        "unavailable" => "access unavailable",
        "source-during-check" => "differs from the raw head blob",
        _ => "superseded",
    };
    assert!(errors.contains(expected), "{errors}");
    assert_eq!(
        std::fs::read(format!("{destination}/current/index.html")).unwrap(),
        old_html
    );
    assert_eq!(
        std::fs::read(format!("{destination}/current/manifest.json")).unwrap(),
        old_manifest
    );
    assert_eq!(names(&destination), old_versions);
}

#[test]
fn keeps_the_previous_local_version_when_pr_head_changes_at_promotion() {
    keeps_the_previous_local_version_when_pr_changes_at_promotion("head");
}

#[test]
fn keeps_the_previous_local_version_when_pr_base_changes_at_promotion() {
    keeps_the_previous_local_version_when_pr_changes_at_promotion("base");
}

#[test]
fn keeps_the_previous_local_version_when_pr_unavailable_changes_at_promotion() {
    keeps_the_previous_local_version_when_pr_changes_at_promotion("unavailable");
}

#[test]
fn keeps_the_previous_local_version_when_pr_source_during_check_changes_at_promotion() {
    keeps_the_previous_local_version_when_pr_changes_at_promotion("source-during-check");
}

/// `it.each(["head", "base"])`.
fn rechecks_an_updated_side_after_export(side: &'static str) {
    let mut f = creation();
    let previous_response = f.f.response.to_string();
    // The API returns updated commits only after local export exists. A pre-export-only check is stale.
    executable(
        &format!("{}/gh", f.f.tools),
        "#!/bin/sh\nfor page in \"$PR_INPUT\"/result-*/guide.html; do\n  if [ -f \"$page\" ]; then cat \"$GH_DATA\"; exit 0; fi\ndone\nprintf '%s' \"$PR_OLD_RESPONSE\"\n",
    );
    f.more.push(("PR_INPUT".to_string(), f.directory.clone()));
    f.more
        .push(("PR_OLD_RESPONSE".to_string(), previous_response));

    let root = f.f.root.clone();
    write_file(&root, "app.ts", "export function app() { return 4; }\n");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "updated PR"]);
    let updated = git(&root, &["rev-parse", "HEAD"]);
    let mut response = f.f.response.clone();
    response[side]["sha"] = json!(updated);
    f.f.respond(response);
    let result = f.finish();
    assert_eq!(result.code, 1, "{}", result.out);
    let output = parsed(&result);
    assert_eq!(output["ok"], json!(false));
    assert_eq!(output["status"], json!("superseded"));
    let out_dir = output["directory"].as_str().unwrap();
    assert_eq!(
        read_json(out_dir, "result.json")["observed"][side]["sha"],
        json!(updated)
    );
    let recorded = if side == "head" { &f.f.head } else { &f.f.base };
    assert_eq!(
        read_json(out_dir, "result.json")["pr"][side]["sha"],
        json!(recorded)
    );
    assert!(!std::path::Path::new(&format!("{}/current.json", f.directory)).exists());
    let next = f.run(&create_args(
        &f.f,
        &f.installed.skill,
        "updated-change",
        "What changed?",
    ));
    assert_eq!(next.code, 0, "{}", next.out);
    let current = parsed(&next);
    assert_ne!(current["directory"], json!(f.directory));
    assert_eq!(
        read_json(current["directory"].as_str().unwrap(), "input.json")["pr"][side]["sha"],
        json!(updated)
    );
    assert_eq!(
        read_json(
            current["repository"].as_str().unwrap(),
            ".explainer/updated-change.explainer.json"
        )["change"][side],
        json!(updated)
    );
}

#[test]
fn rechecks_an_updated_head_after_export_retains_historical_output_and_binds_the_next_creation() {
    rechecks_an_updated_side_after_export("head");
}

#[test]
fn rechecks_an_updated_base_after_export_retains_historical_output_and_binds_the_next_creation() {
    rechecks_an_updated_side_after_export("base");
}

#[test]
fn fails_closed_on_unavailable_api_access_and_readiness_errors_while_retaining_input_and_authored_work(
) {
    let f = creation();
    write_file(&f.f.tools, "response.json", "not JSON");
    let inaccessible = f.finish();
    assert_eq!(inaccessible.code, 1, "{}", inaccessible.out);
    assert!(
        inaccessible.out.contains("cannot resolve"),
        "{}",
        inaccessible.out
    );
    assert!(f.results().is_empty());
    write_file(&f.f.tools, "response.json", &f.f.response.to_string());
    let patch = write_file(
        &f.directory,
        "unfinished.json",
        &json!({ "views": [{ "id": "view:unfinished", "type": "graph", "title": "TODO", "include": ["file:app.ts"] }] })
            .to_string(),
    );
    f.run_installed(&["apply", "review-change", &patch]);
    let unfinished = f.finish();
    assert_eq!(unfinished.code, 1, "{}", unfinished.out);
    assert!(unfinished.out.contains("TODO"), "{}", unfinished.out);
    assert!(f.results().is_empty());
    assert!(std::path::Path::new(&format!("{}/input.json", f.directory)).exists());
    let views =
        read_json(&f.repository, ".explainer/review-change.explainer.json")["views"].clone();
    let view = views
        .as_array()
        .unwrap()
        .iter()
        .find(|view| view["id"] == "view:unfinished")
        .unwrap();
    assert_eq!(view["title"], json!("TODO"));
}

#[test]
fn refuses_source_bytes_changed_after_creation_even_when_normalized_index_hashes_still_match() {
    let f = creation();
    write_file(
        &f.repository,
        "app.ts",
        "export function app() { return 2; }\r\n",
    );
    let result = f.finish();
    assert_eq!(result.code, 1, "{}", result.out);
    assert!(
        result.out.contains("app.ts differs from the raw head blob"),
        "{}",
        result.out
    );
    assert!(f.results().is_empty());
}

#[test]
fn refuses_changed_installation_bindings_and_tampered_input_indexes_without_publishing_results() {
    let f = creation();
    let binding = read_json(&f.installed.skill, "xpl-install.json");
    let mut changed_binding = binding.clone();
    changed_binding["cli"] = json!("/missing-installed-cli");
    write_file(
        &f.installed.skill,
        "xpl-install.json",
        &changed_binding.to_string(),
    );
    let changed = f.finish();
    assert_eq!(changed.code, 1, "{}", changed.out);
    assert!(
        changed
            .out
            .contains("installed PR creation skill is unavailable"),
        "{}",
        changed.out
    );
    assert!(f.results().is_empty());
    write_file(&f.installed.skill, "xpl-install.json", &binding.to_string());
    let input = read_json(&f.directory, "input.json");
    let index_path = input["index"]["path"].as_str().unwrap();
    let text = read_file(&f.directory, index_path);
    write_file(&f.directory, index_path, &format!("{text} "));
    let tampered = f.finish();
    assert_eq!(tampered.code, 1, "{}", tampered.out);
    assert!(
        tampered.out.contains("PR input index changed"),
        "{}",
        tampered.out
    );
    assert!(f.results().is_empty());
}

// ─── PR preview link ────────────────────────────────────────────────────────────────────────────

/// A `gh api` that keeps the repository and the PR comments in the folder `$GH_STATE`: `repository.json`,
/// and `comments/<id>/association` and `comments/<id>/body` for each comment. [`comments`] reads them.
const GITHUB: &str = r#"#!/bin/sh
state=$GH_STATE
data=$GH_DATA
path= method=GET body= slurp= previous=
for arg in "$@"; do
  case $previous in --method) method=$arg ;; esac
  case $arg in
    repos/*) [ -n "$path" ] || path=$arg ;;
    body=*) [ -n "$body" ] || body=${arg#body=} ;;
    --slurp) slurp=1 ;;
  esac
  previous=$arg
done
comment() { # the JSON of comment $1, its body escaped one character at a time
  printf '{"id":%s,"author_association":"%s","body":"' "$1" "$(cat "$state/comments/$1/association")"
  awk 'function esc(s,  out, i, c) {
      out = ""
      for (i = 1; i <= length(s); i++) {
        c = substr(s, i, 1)
        if (c == "\\") c = "\\\\"; else if (c == "\"") c = "\\\""; else if (c == "\t") c = "\\t"
        out = out c
      }
      return out
    }
    { printf "%s%s", (NR > 1 ? "\\n" : ""), esc($0) }' "$state/comments/$1/body"
  printf '"}'
}
written() { # a push that lands right after a write: the next PR read sees a new head
  if [ -n "$GH_MOVE_AFTER_WRITE" ]; then
    sed "s/\"head\":{\"sha\":\"[0-9a-f]*\"/\"head\":{\"sha\":\"$GH_MOVE_AFTER_WRITE\"/" "$data" >"$data.tmp"
    mv "$data.tmp" "$data"
  fi
}
if { [ "$method" != GET ] && [ -n "$GH_FAIL_WRITES" ]; } || { [ "$method" = DELETE ] && [ -n "$GH_FAIL_DELETE" ]; }; then
  printf 'HTTP 403: Resource not accessible' >&2
  exit 1
fi
case $method:$path:$slurp in
  GET:repos/team/project/pulls/7:) cat "$data" ;;
  GET:repos/team/project:) cat "$state/repository.json" ;;
  'GET:repos/team/project/issues/7/comments?per_page=100:1')
    printf '[['
    separator=
    for id in $(ls "$state/comments" | sort -n); do
      printf '%s' "$separator"
      comment "$id"
      separator=,
    done
    printf ']]'
    ;;
  POST:repos/team/project/issues/7/comments:)
    id=$(($(ls "$state/comments" | wc -l) + 1))
    mkdir "$state/comments/$id"
    printf '%s' "${GH_ASSOCIATION:-OWNER}" >"$state/comments/$id/association"
    printf '%s' "$body" >"$state/comments/$id/body"
    written
    comment "$id"
    ;;
  PATCH:repos/team/project/issues/comments/*:)
    id=${path##*/}
    printf '%s' "$body" >"$state/comments/$id/body"
    written
    comment "$id"
    ;;
  DELETE:repos/team/project/issues/comments/*:)
    rm -r "$state/comments/${path##*/}"
    written
    printf '{}'
    ;;
  *)
    printf 'unexpected gh %s' "$*" >&2
    exit 1
    ;;
esac
"#;

/// The state folder of [`GITHUB`], with comment 1, a spoofed marker that `NONE` wrote.
fn github_comments(f: &Fixture, private: bool) -> String {
    let body = format!(
        "<!-- xpl-pr-preview {{\"head\":\"{}\",\"base\":\"{}\",\"version\":\"version-x\",\"url\":\"https://evil.example\",\"visibility\":\"public\"}} -->\nspoofed",
        f.head, f.base
    );
    let state = format!("{}/github", f.tools);
    write_file(
        &state,
        "repository.json",
        &json!({ "private": private }).to_string(),
    );
    set_comments(
        &state,
        &[json!({ "id": 1, "author_association": "NONE", "body": body })],
    );
    executable(&format!("{}/gh", f.tools), GITHUB);
    state
}

/// The comments of a state folder, by id.
fn comments(state: &str) -> Vec<Value> {
    let dir = format!("{state}/comments");
    let mut ids: Vec<u64> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .parse()
                .unwrap()
        })
        .collect();
    ids.sort();
    ids.iter()
        .map(|id| {
            json!({
                "id": id,
                "author_association": read_file(&dir, &format!("{id}/association")),
                "body": read_file(&dir, &format!("{id}/body")),
            })
        })
        .collect()
}

/// Replace the comments of a state folder.
fn set_comments(state: &str, comments: &[Value]) {
    let dir = format!("{state}/comments");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for comment in comments {
        let id = &comment["id"];
        write_file(
            &dir,
            &format!("{id}/association"),
            comment["author_association"].as_str().unwrap(),
        );
        write_file(
            &dir,
            &format!("{id}/body"),
            comment["body"].as_str().unwrap(),
        );
    }
}

struct Linked {
    c: Creation,
    state: String,
    destination: String,
    manifest_path: String,
    _staged: Staged,
}

impl Linked {
    fn stage(&self) -> String {
        let result = self.c.run(&[
            "stage",
            "review-change",
            "--root",
            &self.c.repository,
            "--pr-result",
            &self.manifest_path,
            "--dir",
            &self.destination,
            "--json",
        ]);
        assert_eq!(result.code, 0, "{}", result.out);
        parsed(&result)["version"].as_str().unwrap().to_string()
    }

    fn run(&self, argv: &[&str], extra: &[(&str, &str)]) -> Invocation {
        self.c.run_with(argv, extra)
    }
}

/// `staged()`.
fn staged() -> Linked {
    let mut c = creation();
    let finish = c.finish();
    assert_eq!(finish.code, 0, "{}", finish.out);
    let state = github_comments(&c.f, true);
    c.more.push(("GH_STATE".to_string(), state.clone()));
    let destination = make_temp_dir();
    Linked {
        manifest_path: parsed(&finish)["manifestPath"]
            .as_str()
            .unwrap()
            .to_string(),
        c,
        state,
        _staged: Staged(destination.clone()),
        destination,
    }
}

#[test]
fn keeps_one_pr_comment_on_the_current_preview_and_marks_it_outdated_when_the_head_moves() {
    let mut f = staged();
    let first = f.stage();
    let link = |f: &Linked| {
        f.run(
            &[
                "pr",
                "link",
                &f.destination,
                "--url",
                "https://previews.example/pr-7/",
                "--visibility",
                "team",
                "--json",
            ],
            &[],
        )
    };
    let (head, base) = (f.c.f.head.clone(), f.c.f.base.clone());

    let linked = link(&f);
    assert_eq!(linked.code, 0, "{}", linked.out);
    let output = parsed(&linked);
    assert_eq!(output["action"], json!("created"));
    assert_eq!(
        output["current"],
        json!("https://previews.example/pr-7/current/index.html")
    );
    assert_eq!(
        output["version"],
        json!(format!("https://previews.example/pr-7/{first}/index.html"))
    );
    let listed = comments(&f.state);
    let spoofed = listed[0].clone();
    assert!(spoofed["body"].as_str().unwrap().contains("spoofed"));
    assert_eq!(
        listed[1]["body"],
        json!([
            format!("<!-- xpl-pr-preview {{\"head\":\"{head}\",\"base\":\"{base}\",\"version\":\"{first}\",\"url\":\"https://previews.example/pr-7\",\"visibility\":\"team\"}} -->"),
            format!("**Code explainer preview** for head `{}` (base `{}`).", &head[..7], &base[..7]),
            String::new(),
            format!("[Open the current preview](https://previews.example/pr-7/current/index.html) · [This version](https://previews.example/pr-7/{first}/index.html)"),
            String::new(),
            "Readers: team. Updated in place by `xpl pr link`.".to_string(),
        ]
        .join("\n"))
    );
    // GitHub or another tool may append to the body; the marker alone decides whether the link changed.
    let mut listed = comments(&f.state);
    let appended = format!(
        "{}\n\n---\nappended signature",
        listed[1]["body"].as_str().unwrap()
    );
    listed[1]["body"] = json!(appended);
    set_comments(&f.state, &listed);
    let unchanged = link(&f);
    assert_eq!(parsed(&unchanged)["action"], json!("unchanged"));
    assert_eq!(comments(&f.state), listed);

    let second = f.stage();
    let relinked = link(&f);
    assert_eq!(
        parsed(&relinked)["action"],
        json!("updated"),
        "{}",
        relinked.out
    );
    let ids: Vec<Value> = comments(&f.state).iter().map(|c| c["id"].clone()).collect();
    assert_eq!(ids, [json!(1), json!(2)]);
    assert!(comments(&f.state)[1]["body"]
        .as_str()
        .unwrap()
        .contains(&format!("/pr-7/{second}/index.html")));

    let mut response = f.c.f.response.clone();
    response["head"]["sha"] = json!("b".repeat(40));
    f.c.f.respond(response);
    let refused = link(&f);
    assert_eq!(refused.code, 1);
    assert!(
        error_of(&refused).contains("PR moved since this version was staged"),
        "{}",
        refused.out
    );
    assert!(comments(&f.state)[1]["body"]
        .as_str()
        .unwrap()
        .contains(&format!("/pr-7/{second}/index.html")));

    let check = f.run(&["pr", "check-link", "team/project#7", "--json"], &[]);
    assert_eq!(check.code, 0, "{}", check.out);
    assert_eq!(parsed(&check)["action"], json!("outdated"));
    assert_eq!(comments(&f.state)[0], spoofed);
    let b = "b".repeat(40);
    assert_eq!(
        comments(&f.state)[1]["body"],
        json!([
            format!("<!-- xpl-pr-preview {{\"head\":\"{head}\",\"base\":\"{base}\",\"version\":\"{second}\",\"url\":\"https://previews.example/pr-7\",\"visibility\":\"team\",\"outdated\":{{\"head\":\"{b}\",\"base\":\"{base}\"}}}} -->"),
            format!("**Outdated code explainer preview.** It describes head `{}` (base `{}`); the PR is now at head `bbbbbbb` (base `{}`).", &head[..7], &base[..7], &base[..7]),
            String::new(),
            format!("[The last published version](https://previews.example/pr-7/{second}/index.html) stays readable. Publish the new head with `xpl pr create`, `xpl pr finish`, `xpl stage` and `xpl pr link`."),
        ]
        .join("\n"))
    );
    let repeat = f.run(&["pr", "check-link", "team/project#7", "--json"], &[]);
    assert_eq!(parsed(&repeat)["action"], json!("unchanged"));
}

#[test]
fn refuses_untrusted_exposed_or_stale_links_and_keeps_the_previous_link_when_a_write_fails() {
    let f = staged();
    let first = f.stage();
    let dest = f.destination.clone();
    let args = [
        "pr",
        "link",
        dest.as_str(),
        "--url",
        "https://previews.example/7",
        "--json",
    ];
    let team = [&args[..], &["--visibility", "team"]].concat();

    assert_eq!(f.run(&args, &[]).code, 2);
    let secret = [
        "pr",
        "link",
        &dest,
        "--url",
        "https://user:token@previews.example/7",
        "--visibility",
        "team",
    ];
    assert_eq!(f.run(&secret, &[]).code, 2);
    let query = [
        "pr",
        "link",
        &dest,
        "--url",
        "https://previews.example/7?x=1#y",
        "--visibility",
        "team",
    ];
    assert_eq!(f.run(&query, &[]).code, 2);
    let exposed = f.run(&[&args[..], &["--visibility", "public"]].concat(), &[]);
    assert_eq!(exposed.code, 1);
    assert!(
        error_of(&exposed).contains("private repository"),
        "{}",
        exposed.out
    );
    let before = comments(&f.state);
    let outsider = f.run(&team, &[("GH_ASSOCIATION", "CONTRIBUTOR")]);
    assert_eq!(outsider.code, 1);
    assert_eq!(
        error_of(&outsider),
        "only an owner, member or collaborator of team/project can keep the PR link; the comment was removed"
    );
    assert_eq!(comments(&f.state), before);
    let stuck = f.run(
        &team,
        &[("GH_ASSOCIATION", "CONTRIBUTOR"), ("GH_FAIL_DELETE", "1")],
    );
    assert_eq!(stuck.code, 1);
    assert!(
        error_of(&stuck).contains("removing its comment 2 failed"),
        "{}",
        stuck.out
    );
    let ids: Vec<Value> = comments(&f.state).iter().map(|c| c["id"].clone()).collect();
    assert_eq!(ids, [json!(1), json!(2)]);
    let mut listed = comments(&f.state);
    listed.pop();
    set_comments(&f.state, &listed);

    assert_eq!(f.run(&team, &[]).code, 0);
    let linked = comments(&f.state);
    assert!(linked[1]["body"]
        .as_str()
        .unwrap()
        .contains(&format!("/7/{first}/index.html")));
    f.stage();
    let failed = f.run(&team, &[("GH_FAIL_WRITES", "1")]);
    assert_eq!(failed.code, 1);
    assert!(
        error_of(&failed).contains("Resource not accessible"),
        "{}",
        failed.out
    );
    assert!(
        error_of(&failed).contains("previous PR link is unchanged"),
        "{}",
        failed.out
    );
    assert_eq!(comments(&f.state), linked);
    assert_eq!(
        read_json(&f.destination, "current/manifest.json")["readiness"]["ready"],
        json!(true)
    );

    let c = "c".repeat(40);
    let raced = f.run(&team, &[("GH_MOVE_AFTER_WRITE", &c)]);
    assert_eq!(raced.code, 1);
    assert!(
        error_of(&raced).contains("the PR moved while linking"),
        "{}",
        raced.out
    );
    assert!(comments(&f.state)[1]["body"]
        .as_str()
        .unwrap()
        .contains("**Outdated code explainer preview.** It describes head"));
}

// ─── CI PR preview workflow (scripts/pr-preview.mjs, run with Node) ─────────────────────────────

fn preview_script() -> String {
    format!("{}/scripts/pr-preview.mjs", common::repo_root())
}

#[test]
#[ignore = "runs scripts/pr-preview.mjs, which needs Node: cargo test -p xpl-cli --test pr -- --ignored"]
fn refuses_invalid_settings_before_authoring_or_publishing() {
    for (key, value, message) in [
        (
            "XPL_PR",
            "team/project#7; touch /tmp/unexpected",
            "XPL_PR must be owner/repo#number",
        ),
        (
            "XPL_AUTHOR_TOKEN",
            "",
            "Configure XPL_AUTHOR_TOKEN before publishing a preview",
        ),
        (
            "XPL_PUBLISH_TOKEN",
            "",
            "Configure XPL_PUBLISH_TOKEN before publishing a preview",
        ),
        (
            "XPL_READ_TOKEN",
            "",
            "Configure XPL_READ_TOKEN before publishing a preview",
        ),
        (
            "XPL_PREVIEW_DIR",
            "relative",
            "XPL_PREVIEW_DIR must be an absolute path",
        ),
        (
            "XPL_PREVIEW_URL",
            "https://secret:password@example.com",
            "XPL_PREVIEW_URL must be an HTTP(S) URL without credentials, query or fragment",
        ),
    ] {
        let root = make_temp_dir();
        let node = String::from_utf8(
            std::process::Command::new("sh")
                .args(["-c", "command -v node"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let node = node.trim();
        let mut env = vec![
            ("XPL_PR", "team/project#7"),
            ("XPL_CLI", "/unused-cli"),
            ("XPL_SKILL_DIR", "/unused-skill"),
            ("XPL_AUTHOR", node),
            ("XPL_CACHE_DIR", &root),
            ("XPL_PREVIEW_DIR", &root),
            ("XPL_PREVIEW_URL", "https://previews.example"),
            ("XPL_READ_TOKEN", "read"),
            ("XPL_PUBLISH_TOKEN", "publish"),
            ("XPL_AUTHOR_TOKEN", "author"),
        ];
        env.retain(|(name, _)| *name != key);
        env.push((key, value));
        let result = std::process::Command::new(node)
            .arg(preview_script())
            .env_clear()
            .envs(env)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{key}");
        assert_eq!(String::from_utf8_lossy(&result.stderr).trim(), message);
        assert!(names(&root).is_empty());
    }
}

#[test]
#[ignore = "runs scripts/pr-preview.mjs, which needs Node: cargo test -p xpl-cli --test pr -- --ignored"]
fn authors_publishes_and_updates_one_comment_a_moving_head_preserves_the_previous_current() {
    let f = creation();
    let state = github_comments(&f.f, true);
    let destination = make_temp_dir();
    let pr_destination = format!("{destination}/pr-7");
    let tools = &f.f.tools;
    let data = format!("{tools}/response.json");
    let quoted = |text: &str| serde_json::to_string(text).unwrap();
    let agent = format!("{tools}/author");
    executable(
        &agent,
        &format!(
            "#!/usr/bin/env node
const fs = require('node:fs');
const {{ execFileSync }} = require('node:child_process');
if (process.env.GH_TOKEN || process.env.XPL_PUBLISH_TOKEN || process.env.UNRELATED_SECRET) throw Error('publication credentials leaked');
if (process.env.XPL_AUTHOR_TOKEN !== 'author-secret') throw Error('missing explicit author credential');
const handoff = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
execFileSync(handoff.command[0], [...handoff.command.slice(1), 'apply', handoff.name, {}], {{env: process.env}});
if (fs.existsSync({})) {{ console.error('author-secret'); process.exit(12); }}
if (fs.existsSync({})) {{
  const pr = JSON.parse(fs.readFileSync({}, 'utf8'));
  pr.head.sha = 'a'.repeat(40);
  fs.writeFileSync({}, JSON.stringify(pr));
}}
",
            quoted(&format!("{}/recorded-patch.json", f.directory)),
            quoted(&format!("{tools}/fail-author")),
            quoted(&format!("{tools}/move-head")),
            quoted(&data),
            quoted(&data),
        ),
    );
    // The CI script runs `node $XPL_CLI`: a JavaScript file that runs the Rust binary.
    let node_cli = write_file(
        tools,
        "xpl-cli.cjs",
        &format!(
            "const {{ spawnSync }} = require('node:child_process');\nconst child = spawnSync({}, process.argv.slice(2), {{ stdio: 'inherit' }});\nprocess.exit(child.status ?? 1);\n",
            quoted(RUST_XPL)
        ),
    );
    // Test GitHub executable reads its state from fixed paths, like the real gh credential helper.
    let sh_quoted = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let gh = std::fs::read_to_string(format!("{tools}/gh"))
        .unwrap()
        .replacen(
            "state=$GH_STATE\ndata=$GH_DATA\n",
            &format!(
                "PATH={}\nstate={}\ndata={}\n",
                sh_quoted(&std::env::var("PATH").unwrap_or_default()),
                sh_quoted(&state),
                sh_quoted(&data)
            ),
            1,
        )
        .replacen(
            "if { [ \"$method\" != GET ]",
            "if [ \"$method\" != GET ] && [ \"$GH_TOKEN\" != publish-secret ]; then printf 'wrong write credential' >&2; exit 1; fi\nif { [ \"$method\" != GET ]",
            1,
        );
    assert!(gh.contains("publish-secret") && gh.contains(&sh_quoted(&state)));
    executable(&format!("{tools}/gh"), &gh);
    let _staged = Staged(pr_destination.clone());
    let publish = || {
        let mut command = std::process::Command::new("node");
        command.arg(preview_script()).current_dir(&f.f.root);
        for (name, value) in f.f.env() {
            command.env(name, value.unwrap_or_default());
        }
        for (name, value) in &f.more {
            command.env(name, value);
        }
        command.envs([
            ("GH_STATE", state.as_str()),
            ("XPL_CLI", node_cli.as_str()),
            ("XPL_SKILL_DIR", f.installed.skill.as_str()),
            ("XPL_AUTHOR", agent.as_str()),
            ("XPL_AUTHOR_TOKEN", "author-secret"),
            ("XPL_READ_TOKEN", "read-secret"),
            ("XPL_PUBLISH_TOKEN", "publish-secret"),
            ("UNRELATED_SECRET", "must-not-leak"),
            ("XPL_PREVIEW_DIR", destination.as_str()),
            ("XPL_PREVIEW_URL", "https://previews.example"),
            ("XPL_PR", "team/project#7"),
            ("XPL_CACHE_DIR", f.f.cache.as_str()),
        ]);
        let output = command.output().unwrap();
        let out = String::from_utf8_lossy(&output.stdout).into_owned();
        let err = String::from_utf8_lossy(&output.stderr).into_owned();
        if output.status.success() {
            Ok(serde_json::from_str::<Value>(&out).unwrap_or_else(|_| panic!("{out}\n{err}")))
        } else {
            Err(err)
        }
    };
    let first = publish().unwrap();
    assert_eq!(first["action"], json!("created"));
    let ids = || {
        comments(&state)
            .iter()
            .map(|c| c["id"].clone())
            .collect::<Vec<Value>>()
    };
    assert_eq!(ids(), [json!(1), json!(2)]);
    let second = publish().unwrap();
    assert_eq!(second["action"], json!("updated"));
    assert_eq!(ids(), [json!(1), json!(2)]);
    let previous = read_file(&pr_destination, "current/manifest.json");
    write_file(tools, "fail-author", "");
    let comments_before_failure = comments(&state);
    let failed = publish().unwrap_err();
    assert!(failed.contains("Preview failed during author"), "{failed}");
    assert_eq!(
        read_file(&pr_destination, "current/manifest.json"),
        previous
    );
    assert_eq!(comments(&state), comments_before_failure);
    std::fs::remove_file(format!("{tools}/fail-author")).unwrap();
    write_file(tools, "move-head", "");
    let moved = publish().unwrap_err();
    assert!(moved.contains("Preview failed during finish"), "{moved}");
    assert_eq!(
        read_file(&pr_destination, "current/manifest.json"),
        previous
    );
    assert!(comments(&state)[1]["body"]
        .as_str()
        .unwrap()
        .contains("outdated"));
}
