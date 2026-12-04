//! Port of `packages/cli/test/index.test.ts`.
//!
//! `xpl new` and `xpl validate` are not ported yet: the one test that needs them runs them with the
//! TypeScript CLI (`common::xpl_ts`). The test that cancels a running semantic tool runs the binary as a child
//! process with its own `PATH`, and stops it with SIGINT: TypeScript aborts the `signal` of `run`, and the
//! indexer reads `PATH` and `XPL_SCIP_TIMEOUT_MS` from the environment of the process.

mod common;

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{
    copy_fixture, git, invoke, is_match, read_file, read_json, write_file, xpl, xpl_json, xpl_ts,
};
use indexmap::IndexMap;
use serde_json::{json, Value};
use xpl_cli::cli::run_on_big_stack;
use xpl_cli::commands::build_index::coverage_details;
use xpl_cli::context::{process_env, AbortController, Io};
use xpl_core::{LanguageInfo, LanguageRefs, INDEX_SCHEMA};

// ─── xpl index: coverage lines ──────────────────────────────────────────────────────────────────

/// The lines `describeAnalysis` gives for go-jobrunner indexed with scip-go (10 files, all described).
fn details() -> Vec<String> {
    vec![
        "go (go): calls, imports, inheritance, implementations, type references, reads, writes partial (10/10 files analyzed). References matched by name are hints; some can be missing.".to_string(),
        "go (scip-go): calls, imports, inheritance, implementations, type references, reads, writes partial (10/10 files analyzed). A tool can miss a reference, so an empty result does not prove there is none.".to_string(),
    ]
}

fn go(tool: &str, heuristic_files: Option<i64>) -> IndexMap<String, LanguageInfo> {
    IndexMap::from([(
        "go".to_string(),
        LanguageInfo {
            files: 10,
            symbols: 158,
            refs: LanguageRefs::Precise,
            tool: Some(tool.to_string()),
            heuristic_files,
        },
    )])
}

#[test]
fn a_language_a_precise_tool_analyzed_in_full_reads_as_precise_without_the_heuristic_line_it_replaced(
) {
    assert_eq!(
        coverage_details(&details(), 13, &go("scip-go@0.2.7", None)),
        vec!["go (scip-go): calls, imports, inheritance, implementations, type references, reads, writes precise (10/10 files analyzed). The tool does not report what it may have missed."]
    );
}

#[test]
fn keeps_both_lines_and_partial_when_the_tool_left_files_to_the_heuristic() {
    let some: Vec<String> = details()
        .iter()
        .map(|line| line.replacen("partial (10/10", "partial (7/10", 1))
        .collect();
    let info = go("scip-go@0.2.7", Some(3));
    let expected: Vec<String> = some
        .iter()
        .map(|line| line.replacen("go (go)", "go", 1))
        .collect();
    assert_eq!(coverage_details(&some, 13, &info), expected);
}

// ─── xpl index ──────────────────────────────────────────────────────────────────────────────────

fn index_off(dir: &str, more: &[&str]) -> common::Invocation {
    let mut argv = vec!["index", "--precise", "off"];
    argv.extend_from_slice(more);
    xpl(dir, &argv)
}

fn index_off_json(dir: &str, more: &[&str]) -> common::JsonInvocation {
    let mut argv = vec!["index", "--precise", "off"];
    argv.extend_from_slice(more);
    xpl_json(dir, &argv)
}

#[test]
fn qualifies_texts_absent_references_in_help_because_an_artifact_can_provide_them() {
    let help = invoke(&["index", "--help"], Default::default());
    assert_eq!(help.code, 0);
    let flat = regex::Regex::new(r"\s+")
        .unwrap()
        .replace_all(&help.out, " ");
    assert!(flat
        .contains("`refs: none` (Ruby, PHP, yaml, json, toml, text without an artifact provider)"));
}

#[test]
fn writes_explainer_index_commit_json_and_prints_path_commit_and_per_language_summary() {
    let dir = copy_fixture("ts-jobrunner");
    let result = index_off(&dir, &[]);
    assert_eq!(result.err, "");
    assert_eq!(result.code, 0);
    let out = &result.out;

    let file = regex::Regex::new(r"index written: (\S+)")
        .unwrap()
        .captures(out)
        .map(|m| m[1].to_string())
        .expect("the path");
    assert!(is_match(
        &file,
        r"^\.explainer/index-wt-[0-9a-f]{10}\.json$"
    ));
    assert!(Path::new(&format!("{dir}/{file}")).exists());

    let index = read_json(&dir, &file);
    assert_eq!(index["schema"], INDEX_SCHEMA);
    assert!(out.contains(&format!("commit: {}", index["commit"].as_str().unwrap())));
    assert!(out.contains(&format!(
        "files: {}",
        index["files"].as_array().unwrap().len()
    )));
    assert!(is_match(
        out,
        r"typescript\s+8 files\s+\d+ symbols\s+refs: heuristic"
    ));
    assert!(is_match(out, r"yaml\s+1 file\s+16 symbols\s+refs: none"));
    assert_eq!(index["languages"]["typescript"]["refs"], "heuristic");
    // one plain line per limited language under the table; the coverage report waits for --verbose
    assert!(out.contains(
        "\ntext: file only; no symbols or references.\ntypescript: references matched by name; some can be missing.\n"
    ));
    assert!(!out.contains("Analysis coverage"));
    assert!(!out.contains("Fresh work"));
    let verbose = index_off(&dir, &["--verbose"]).out;
    assert!(
        verbose.contains("Analysis coverage: 12 files; some analysis is limited or unavailable.")
    );
    // one line per language, in name order, the provider only when it is not the language
    let from = verbose.find("Analysis coverage:").unwrap();
    let block = verbose[from..].split("\n\n").next().unwrap();
    let coverage: Vec<&str> = block.split('\n').skip(1).collect();
    assert_eq!(
        coverage[0],
        "all 12 files: file anchors supported (12/12 files analyzed)."
    );
    assert!(coverage.contains(&"text: named symbols, full declaration ranges, nesting, calls, imports, inheritance, implementations, type references, reads, writes unsupported (0/1 files analyzed). Only file anchors are available; named symbols and references are unavailable."));
    let order: Vec<&str> = coverage[1..]
        .iter()
        .map(|line| line.split(':').next().unwrap())
        .collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
    assert!(!verbose.contains("typescript (typescript)"));
    assert!(index["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "src/runner.ts#Runner.dispatch"));
}

#[test]
fn writes_explainer_gitignore_for_the_generated_indexes() {
    let dir = copy_fixture("ts-jobrunner");
    index_off(&dir, &[]);
    assert!(read_file(&dir, ".explainer/.gitignore").contains("index-*.json"));
}

#[test]
fn json_prints_the_summary_as_data() {
    let dir = copy_fixture("ts-jobrunner");
    let result = index_off_json(&dir, &[]);
    let json = &result.json;
    assert_eq!(result.code, 0);
    assert_eq!(json["ok"], true);
    assert_eq!(
        json["path"],
        format!(".explainer/index-{}.json", json["commit"].as_str().unwrap())
    );
    assert_eq!(json["files"], 12);
    assert!(json["symbols"].as_i64().unwrap() > 100);
    assert_eq!(json["languages"]["typescript"]["files"], 8);
    assert_eq!(json["languages"]["typescript"]["refs"], "heuristic");
    let files = json["analysis"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["provider"] == "files")
        .unwrap();
    assert_eq!(files["capabilities"], json!({ "fileAnchors": "supported" }));
    let names: Vec<String> = fs::read_dir(format!("{dir}/.explainer"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&format!("index-{}.json", json["commit"].as_str().unwrap())));
}

#[test]
fn reports_bounded_exclusions_from_enumerated_source_candidates() {
    let dir = copy_fixture("ts-jobrunner");
    write_file(&dir, "large.txt", &"x".repeat(1024 * 1024 + 1));
    write_file(&dir, "binary.dat", "a\0b");
    write_file(&dir, "binary2.dat", "a\0b");
    write_file(&dir, "binary3.dat", "a\0b");
    write_file(&dir, "binary4.dat", "a\0b");
    write_file(&dir, "go.sum", "ignored dependency lock\n");
    write_file(&dir, "draft.patch.json", "{}\n");
    let human = index_off(&dir, &[]);
    assert_eq!(human.code, 0);
    assert!(human.out.contains("Excluded from walked files:"));
    assert!(human
        .out
        .contains("4 binary (binary.dat, binary2.dat, binary3.dat, …)"));
    assert!(human.out.contains("1 oversized (large.txt)"));
    assert!(human.out.contains("1 lockfile (go.sum)"));
    assert!(human.out.contains("1 generated (draft.patch.json)"));
    assert!(human
        .out
        .contains("Directories skipped by the walk are not counted."));
    let result = index_off_json(&dir, &[]);
    assert_eq!(
        result.json["exclusions"],
        json!({
            "scope": "walked files",
            "reasons": [
                { "reason": "generated", "count": 1, "examples": ["draft.patch.json"] },
                { "reason": "lockfile", "count": 1, "examples": ["go.sum"] },
                { "reason": "oversized", "count": 1, "examples": ["large.txt"] },
                { "reason": "binary", "count": 4, "examples": ["binary.dat", "binary2.dat", "binary3.dat"] },
            ],
        })
    );
}

fn extraction_is(value: &Value, enabled: bool, hits: i64, misses: i64) {
    assert_eq!(value["enabled"], enabled, "{value}");
    assert_eq!(value["hits"], hits, "{value}");
    assert_eq!(value["misses"], misses, "{value}");
}

#[test]
fn reports_scoped_cache_work_and_no_cache_performs_extraction_without_touching_cached_facts() {
    let dir = copy_fixture("ts-jobrunner");
    let first = index_off_json(&dir, &[]);
    assert_eq!(first.code, 0);
    extraction_is(&first.json["extraction"], true, 0, 11);
    let warm = index_off_json(&dir, &[]);
    extraction_is(&warm.json["extraction"], true, 11, 0);
    assert_eq!(
        warm.json["extraction"]["scope"],
        "file-local tree-sitter and tags; excludes resolution and semantic tools"
    );
    assert_eq!(warm.json["work"]["semanticRuns"], 0);
    let clean = index_off_json(&dir, &["--no-cache"]);
    assert_eq!(clean.code, 0);
    extraction_is(&clean.json["extraction"], false, 0, 11);
    let human = index_off(&dir, &["--verbose"]);
    assert!(is_match(
        &human.out,
        r"Extraction \(cache enabled\): 11 hits, 0 misses of the 11 files with a grammar, [\d.]+ ms wall; file-local tree-sitter and tags only\."
    ));
    assert!(human.out.contains("semantic providers 0 runs"));
}

#[test]
fn commit_names_the_index_file_and_the_commit() {
    let dir = copy_fixture("ts-jobrunner");
    let result = index_off(&dir, &["--commit", "v1.0"]);
    assert_eq!(result.code, 0);
    assert!(result
        .out
        .contains("index written: .explainer/index-v1.0.json"));
    assert_eq!(
        read_json(&dir, ".explainer/index-v1.0.json")["commit"],
        "v1.0"
    );
}

#[test]
fn rejects_a_bad_commit_id_and_a_bad_precise_value() {
    let dir = copy_fixture("ts-jobrunner");
    let commit = index_off(&dir, &["--commit", "no spaces/allowed"]);
    assert_eq!(commit.code, 1);
    assert!(commit.err.contains("invalid commit id"));
    let precise = xpl(&dir, &["index", "--precise", "maybe"]);
    assert_eq!(precise.code, 2);
    assert!(precise
        .err
        .contains("--precise must be one of auto, off, require"));
}

#[test]
fn uses_the_short_head_as_commit_id_for_a_clean_top_level_git_tree() {
    let dir = copy_fixture("ts-jobrunner");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    let head = git(&dir, &["rev-parse", "HEAD"])[..7].to_string();
    let result = index_off_json(&dir, &[]);
    assert_eq!(result.code, 0);
    assert_eq!(result.json["commit"], head.as_str());
    // .explainer/ does not make the tree dirty: indexing again gives the same id
    let again = index_off_json(&dir, &[]);
    assert_eq!(again.json["commit"], head.as_str());
}

#[test]
fn prints_the_indexers_warnings_stderr_or_in_json_and_still_succeeds() {
    let dir = copy_fixture("ts-jobrunner");
    write_file(&dir, "src/broken.ts", "export function (((\n");
    let result = index_off(&dir, &[]);
    assert_eq!(result.code, 0);
    assert!(is_match(
        &result.err,
        r"^warning: 1 file\(s\) have syntax errors.*src/broken\.ts"
    ));
    assert!(result.out.contains("index written:"));
    let json = index_off_json(&dir, &[]);
    assert_eq!(json.err, "");
    assert!(json.json["warnings"][0]
        .as_str()
        .unwrap()
        .contains("src/broken.ts"));
}

#[test]
fn hints_which_explainers_must_move_to_the_new_index() {
    let dir = copy_fixture("ts-jobrunner");
    index_off(&dir, &[]);
    assert_eq!(xpl_ts(&dir, &["new", "demo"]).code, 0);
    write_file(&dir, "src/extra.ts", "export const extra = 1;\n");
    let out = index_off(&dir, &[]).out;
    assert!(out.contains("hint: 1 guide (demo) is bound to another index"));
    assert!(out.contains("run `xpl resolve demo --write` to move it"));
    let json = index_off_json(&dir, &[]).json;
    assert_eq!(json["explainersToResolve"], json!(["demo"]));
    // and validate names the same command, with the guide's name, so it runs as printed
    let path = json["path"].as_str().unwrap();
    let validated = xpl_ts(&dir, &["validate", "demo", "--lenient", "--index", path]);
    assert!(validated
        .out
        .contains("run `xpl resolve demo --write` to check its code links again"));
}

// ─── index progress and cancellation ────────────────────────────────────────────────────────────

/// `run(argv, { cwd, isTTY: true, signal, out, err })`, with `on_err` called on each line of stderr.
fn run_tty(
    dir: &str,
    argv: &[&str],
    controller: Option<&AbortController>,
    on_err: impl Fn(&str) + Send + Sync + 'static,
) -> (i32, Vec<String>, Vec<String>) {
    let out = Arc::new(Mutex::new(Vec::<String>::new()));
    let err = Arc::new(Mutex::new(Vec::<String>::new()));
    let (o, e) = (Arc::clone(&out), Arc::clone(&err));
    let mut io = Io::new(
        move |text: &str| o.lock().unwrap().push(text.to_string()),
        move |text: &str| {
            e.lock().unwrap().push(text.to_string());
            on_err(text);
        },
    );
    io.cwd = Some(dir.to_string());
    io.env = Some(process_env());
    io.is_tty = true;
    io.signal = controller.map(|controller| controller.signal.clone());
    let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_string()).collect();
    let code = run_on_big_stack(argv, io).expect("no panic");
    let out = out.lock().unwrap().clone();
    let err = err.lock().unwrap().clone();
    (code, out, err)
}

#[test]
fn reports_bounded_phase_and_file_progress_only_for_interactive_human_output() {
    let dir = copy_fixture("ts-jobrunner");
    for json in [false, true] {
        let mut argv = vec!["index", "--precise", "off"];
        if json {
            argv.push("--json");
        }
        let (code, out, err) = run_tty(&dir, &argv, None, |_| {});
        assert_eq!(code, 0);
        if json {
            assert_eq!(err, Vec::<String>::new());
            let parsed: Value = serde_json::from_str(&out.join("\n")).unwrap();
            assert_eq!(parsed["ok"], true);
        } else {
            assert!(
                err.contains(&"index: Extracting 12/12 files".to_string()),
                "{err:?}"
            );
            assert!(err.contains(&"index: Writing index".to_string()));
            assert!(err.len() <= 10, "{err:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn cancels_a_running_semantic_tool_without_publishing_an_index() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
    let dir = copy_fixture("ts-jobrunner");
    let marker = format!("{dir}/provider-started");
    let node = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v node"])
            .output()
            .expect("sh runs")
            .stdout,
    )
    .expect("a path");
    let script = write_file(
        &dir,
        "npx",
        &format!(
            "#!{}\nimport('node:fs').then(fs => fs.writeFileSync({}, 'started'));\nsetInterval(() => {{}}, 1000);\n",
            node.trim(),
            serde_json::to_string(&marker).unwrap()
        ),
    );
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_xpl"))
        .args(["index", "--precise", "require", "--commit", "cancelled"])
        .current_dir(&dir)
        .env("PATH", &dir)
        .env("XPL_SCIP_TIMEOUT_MS", "3000")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("xpl runs");
    let started = Instant::now();
    while !Path::new(&marker).exists() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the tool never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let cancelled_at = Instant::now();
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(killed.success());
    let output = child.wait_with_output().expect("xpl ends");
    assert_eq!(output.status.code(), Some(130));
    assert!(cancelled_at.elapsed() < Duration::from_millis(1500));
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("Indexing canceled"));
    // stderr is not a terminal: no progress, but one line says a SCIP tool runs (it can take a minute)
    let lines: Vec<&str> = err
        .lines()
        .filter(|line| line.starts_with("index: "))
        .collect();
    assert_eq!(
        lines,
        vec!["index: running scip-typescript for precise references (it can take a minute; `--precise off` skips it)"]
    );
    assert!(!Path::new(&format!("{dir}/.explainer/index-cancelled.json")).exists());
}

fn cancellation_preserves_the_last_complete_index(previous: bool, phase: &str) {
    let dir = copy_fixture("ts-jobrunner");
    let path = ".explainer/index-stable.json";
    if previous {
        index_off(&dir, &["--commit", "stable"]);
    }
    let before = previous.then(|| read_file(&dir, path));
    write_file(&dir, "new.ts", "export const newSymbol = 1;\n");
    let controller = AbortController::new();
    let abort = controller.clone();
    let prefix = format!("index: {phase}");
    let (code, _, err) = run_tty(
        &dir,
        &["index", "--precise", "off", "--commit", "stable"],
        Some(&controller),
        move |text| {
            if text.starts_with(&prefix) {
                abort.abort();
            }
        },
    );
    assert_eq!(code, 130);
    assert!(err.join("\n").contains("Indexing canceled"));
    if let Some(before) = before {
        assert_eq!(read_file(&dir, path), before);
    } else {
        assert!(!Path::new(&format!("{dir}/{path}")).exists());
    }
    let temps: Vec<String> = fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert_eq!(temps, Vec::<String>::new());
}

#[test]
fn cancellation_preserves_the_last_complete_index_previous_false_phase_extracting() {
    cancellation_preserves_the_last_complete_index(false, "Extracting");
}

#[test]
fn cancellation_preserves_the_last_complete_index_previous_true_phase_extracting() {
    cancellation_preserves_the_last_complete_index(true, "Extracting");
}

#[test]
fn cancellation_preserves_the_last_complete_index_previous_false_phase_writing_index() {
    cancellation_preserves_the_last_complete_index(false, "Writing index");
}

#[test]
fn cancellation_preserves_the_last_complete_index_previous_true_phase_writing_index() {
    cancellation_preserves_the_last_complete_index(true, "Writing index");
}
