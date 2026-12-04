//! Port of `packages/cli/test/index-selection.test.ts`.
//!
//! Which index file a command reads, and what it says when that index does not match the working tree.
//! The indexes are built by the TypeScript CLI until `xpl index` is ported (`common::build_index`).

mod common;

use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use common::{
    build_index, clone_dir, copy_fixture, edit_file, git, index_files, indexed_copy, invoke,
    patch_path, read_file, read_json, strings, write_file, xpl, xpl_json, xpl_ts, InvokeOptions,
};
use serde_json::{json, Value};

static BASE: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

static BASE_COMMIT: LazyLock<String> = LazyLock::new(|| {
    let result = xpl_json(base(), &["outline", "--depth", "0"]);
    text(&result.json["commit"]).to_string()
});

fn base() -> &'static str {
    BASE.as_str()
}

fn base_commit() -> &'static str {
    BASE_COMMIT.as_str()
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

/// `json.warnings?.join("\n")`.
fn warnings(json: &Value) -> String {
    strings(&json["warnings"]).join("\n")
}

/// `xpl index --precise off <more> --json`: the commit id of the index it wrote.
fn index_commit(dir: &str, more: &[&str]) -> String {
    let mut argv = more.to_vec();
    argv.push("--json");
    let result = build_index(dir, &argv);
    let json: Value = serde_json::from_str(&result.out)
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", result.out));
    text(&json["commit"]).to_string()
}

/// Puts `runner.ts` in a new state, and indexes it. Returns the new commit id.
fn reindex_with(dir: &str, marker: &str) -> String {
    edit_file(dir, "src/runner.ts", |text| {
        text.replacen(
            "export type Logger",
            &format!("// {marker}\nexport type Logger"),
            1,
        )
    });
    index_commit(dir, &[])
}

/// `utimesSync(file, later, later)` with `later` one minute from now.
fn make_newer(dir: &str, commit: &str) {
    let later = SystemTime::now() + Duration::from_millis(60_000);
    let file = std::fs::File::options()
        .write(true)
        .open(format!("{dir}/.explainer/index-{commit}.json"))
        .expect("the index file");
    file.set_modified(later).expect("the time is set");
}

fn init_repository(dir: &str) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

// ─── index selection ────────────────────────────────────────────────────────────────────────────

#[test]
fn rejects_freshness_after_blank_lines_move_symbols_even_with_the_same_index_commit_label() {
    let dir = clone_dir(base());
    edit_file(&dir, "src/runner.ts", |text| format!("\n\n{text}"));
    let old_path = format!(".explainer/index-{}.json", base_commit());
    let result = xpl_json(&dir, &["outline", "--depth", "0", "--index", &old_path]);
    assert!(warnings(&result.json).contains("1 changed (src/runner.ts)"));
    let rebuilt = index_commit(&dir, &[]);
    assert_ne!(rebuilt, base_commit());
    // Reusing a commit label (or a legacy wt-id collision) cannot bypass source verification.
    let mut old = read_json(&dir, &old_path);
    old["commit"] = json!(rebuilt);
    write_file(&dir, &old_path, &old.to_string());
    let relabeled = xpl_json(&dir, &["outline", "--depth", "0", "--index", &old_path]);
    assert!(warnings(&relabeled.json).contains("1 changed (src/runner.ts)"));
}

#[test]
fn uses_the_index_of_the_current_commit_id_even_when_another_one_is_newer() {
    let dir = clone_dir(base());
    let original = read_file(&dir, "src/runner.ts");
    let other = reindex_with(&dir, "state B");
    assert_ne!(other, base_commit());
    assert_eq!(index_files(&dir).len(), 2);
    // back to the original text: the tree is state A again, and index B is the newer file
    write_file(&dir, "src/runner.ts", &original);
    make_newer(&dir, &other);

    let result = xpl_json(&dir, &["outline", "--depth", "0"]);
    assert_eq!(result.json["commit"], base_commit());
    assert_eq!(result.err, ""); // no stale warning: the index matches the tree
}

#[test]
fn falls_back_to_the_newest_index_and_warns_when_none_matches_the_tree() {
    let dir = clone_dir(base());
    let b = reindex_with(&dir, "state B");
    edit_file(&dir, "src/runner.ts", |text| {
        text.replacen("state B", "state C", 1)
    });
    make_newer(&dir, &b);
    let result = xpl_json(&dir, &["outline", "--depth", "0"]);
    assert_eq!(result.json["commit"], b.as_str());
    assert_eq!(result.err, "");
    let human = xpl(&dir, &["outline", "--depth", "0"]);
    assert!(human.err.contains(&format!("warning: index {b}")));
    assert!(human.err.contains("1 changed (src/runner.ts)"));
    assert!(human.err.contains("run `xpl index`"));
}

#[test]
fn index_picks_a_specific_file_relative_to_the_cwd_or_to_root_and_still_checks_it() {
    let dir = clone_dir(base());
    let b = reindex_with(&dir, "state B"); // the tree now matches B
    let a = format!(".explainer/index-{}.json", base_commit());

    let via_cwd = xpl_json(&dir, &["outline", "--depth", "0", "--index", &a]);
    assert_eq!(via_cwd.json["commit"], base_commit());
    let first = text(&via_cwd.json["warnings"][0]);
    assert!(first.contains("does not match the working tree"));
    assert!(first.contains("1 changed (src/runner.ts)"));

    let via_root = xpl_json(
        "/",
        &["outline", "--depth", "0", "--root", &dir, "--index", &a],
    );
    assert_eq!(via_root.json["commit"], base_commit());

    let explicit_b = xpl(
        &dir,
        &[
            "outline",
            "--depth",
            "0",
            "--index",
            &format!(".explainer/index-{b}.json"),
        ],
    );
    assert_eq!(explicit_b.err, "");
}

#[test]
fn index_errors_missing_file_not_an_index() {
    let dir = clone_dir(base());
    let missing = xpl(&dir, &["outline", "--index", "nope.json"]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.contains("index file \"nope.json\" not found"));
    write_file(&dir, "other.json", "{\"schema\": \"something-else\"}");
    let wrong = xpl(&dir, &["outline", "--index", "other.json"]);
    assert_eq!(wrong.code, 1);
    assert!(wrong.err.contains("is not an xpl symbol index"));
    write_file(&dir, "broken.json", "{ nope");
    let broken = xpl(&dir, &["outline", "--index", "broken.json"]);
    assert_eq!(broken.code, 1);
    assert!(broken.err.contains("is not valid JSON"));
}

// (port/clib) `validate` and `resolve` are ported; `new` and `apply` run in the TypeScript CLI until they are
#[test]
fn explainer_commands_use_the_explainers_own_index_resolve_moves_to_the_newest() {
    let dir = clone_dir(base());
    assert_eq!(xpl_ts(&dir, &["new", "demo"]).code, 0);
    assert_eq!(xpl_ts(&dir, &["apply", "demo", &patch_path()]).code, 0);
    let b = reindex_with(&dir, "state B");

    // validate / status / apply keep using the explainer's index (A), and say what to do about it
    let validate = xpl_json(&dir, &["validate", "demo"]);
    assert_eq!(
        validate.json["index"],
        format!(".explainer/index-{}.json", base_commit())
    );
    assert_eq!(validate.code, 1);
    let issues = validate.json["issues"].as_array().expect("the issues");
    assert!(!issues.is_empty());
    let message = text(&issues[0]["message"]);
    assert!(message.contains("xpl resolve demo --write"));
    // the index of the current tree is there: no "run `xpl index`"
    assert!(message.contains(&format!(
        "Line numbers and offsets may be off. An index of the current tree exists (.explainer/index-{b}.json): run `xpl resolve demo --write` to move the guide to it."
    )));
    assert!(!message.contains("run `xpl index`"));

    // resolve looks at the code as it is now: the newest / current index
    let resolve = xpl_json(&dir, &["resolve", "demo"]);
    assert_eq!(
        resolve.json["index"],
        json!({ "path": format!(".explainer/index-{b}.json"), "commit": b })
    );
    assert!(resolve.json.get("warnings").is_none());
    assert!(resolve.json["moved"].as_i64().expect("a number") > 0);

    // --index overrides the explainer's index for every command
    let forced = xpl_json(
        &dir,
        &[
            "validate",
            "demo",
            "--index",
            &format!(".explainer/index-{b}.json"),
            "--lenient",
        ],
    );
    assert_eq!(forced.json["index"], format!(".explainer/index-{b}.json"));
}

// (port/clib) `validate` is ported; `new` runs in the TypeScript CLI until it is
#[test]
fn falls_back_to_selection_when_the_explainers_index_file_is_gone() {
    let dir = clone_dir(base());
    assert_eq!(xpl_ts(&dir, &["new", "demo"]).code, 0);
    let b = reindex_with(&dir, "state B");
    std::fs::remove_file(format!("{dir}/.explainer/index-{}.json", base_commit()))
        .expect("the file goes");
    let result = xpl_json(&dir, &["validate", "demo", "--lenient"]);
    assert_eq!(result.json["index"], format!(".explainer/index-{b}.json"));
}

// ─── staleness warning ──────────────────────────────────────────────────────────────────────────

#[test]
fn names_changed_new_and_deleted_files() {
    let dir = clone_dir(base());
    edit_file(&dir, "src/queue.ts", |text| format!("{text}// changed\n"));
    write_file(&dir, "src/extra.ts", "export const extra = 1;\n");
    std::fs::remove_file(format!("{dir}/src/bus.ts")).expect("the file goes");
    let result = xpl(&dir, &["outline", "--depth", "0"]);
    assert_eq!(result.code, 0);
    let err = &result.err;
    assert!(err.contains(&format!("warning: index {}", base_commit())));
    assert!(err.contains("1 changed (src/queue.ts)"));
    assert!(err.contains("1 new (src/extra.ts)"));
    assert!(err.contains("1 deleted (src/bus.ts)"));
    assert!(err.contains("Line numbers and offsets may be off; run `xpl index`"));
}

#[test]
fn is_silent_when_the_tree_matches_and_ignores_changes_to_explainer() {
    let dir = clone_dir(base());
    write_file(&dir, ".explainer/notes.explainer.json", "{}");
    let result = xpl(&dir, &["outline", "--depth", "0"]);
    assert_eq!(result.err, "");
}

#[test]
fn xpl_skip_stale_check_1_skips_the_comparison() {
    let dir = clone_dir(base());
    edit_file(&dir, "src/queue.ts", |text| format!("{text}// changed\n"));
    let skipped = invoke(
        &["outline", "--depth", "0", "--root", &dir],
        InvokeOptions {
            cwd: Some(dir.clone()),
            env: vec![("XPL_SKIP_STALE_CHECK".to_string(), Some("1".to_string()))],
            ..InvokeOptions::default()
        },
    );
    assert_eq!(skipped.code, 0);
    assert_eq!(skipped.err, "");
    assert!(xpl(&dir, &["outline", "--depth", "0"])
        .err
        .contains("does not match"));
}

#[test]
fn goes_into_the_json_result_instead_of_stderr() {
    let dir = clone_dir(base());
    edit_file(&dir, "src/queue.ts", |text| format!("{text}// changed\n"));
    let result = xpl_json(&dir, &["outline", "--depth", "0"]);
    assert_eq!(result.err, "");
    let warnings = strings(&result.json["warnings"]);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("src/queue.ts"));
}

#[test]
fn clean_git_tree_no_warning_at_head_a_warning_once_a_file_changes() {
    let dir = copy_fixture("ts-jobrunner");
    init_repository(&dir);
    let head: String = git(&dir, &["rev-parse", "HEAD"]).chars().take(7).collect();
    assert_eq!(build_index(&dir, &[]).code, 0);

    let clean = xpl_json(&dir, &["outline", "--depth", "0"]);
    assert_eq!(clean.json["commit"], head.as_str());
    assert_eq!(clean.err, "");
    assert!(clean.json.get("warnings").is_none());

    edit_file(&dir, "src/queue.ts", |text| format!("{text}// dirty\n"));
    let dirty = xpl(&dir, &["outline", "--depth", "0"]);
    assert!(dirty.err.contains(&format!("warning: index {head}")));
    assert!(dirty.err.contains("1 changed (src/queue.ts)"));

    // indexing the dirty tree gives a wt- id that matches it
    let fresh = index_commit(&dir, &[]);
    assert!(fresh.starts_with("wt-"));
    let after = xpl(&dir, &["outline", "--depth", "0"]);
    assert_eq!(after.err, "");
}

#[test]
fn an_index_with_a_custom_commit_label_is_fresh_as_long_as_the_files_match() {
    let dir = copy_fixture("ts-jobrunner");
    init_repository(&dir);
    assert_eq!(build_index(&dir, &["--commit", "release-1"]).code, 0);
    let result = xpl_json(&dir, &["outline", "--depth", "0"]);
    assert_eq!(result.json["commit"], "release-1");
    assert_eq!(result.err, "");
    assert!(result.json.get("warnings").is_none());
}
