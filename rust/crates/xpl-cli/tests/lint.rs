//! Port of the `describe("xpl lint")` tests of `packages/cli/test/lint.test.ts`: the command (text output,
//! `--json`, `--strict`, `--patch`, exit codes) on an explainer applied to the TS fixture. The other tests of that
//! file check `lintExplainer` of `lint.ts`, which is core's `lint.rs`: they are not the command's.

mod common;

use std::sync::LazyLock;

use common::{
    clone_dir, indexed_copy, invoke, is_match, patch_path, read_file, repo_root, write_file, xpl,
    xpl_json, InvokeOptions,
};
use serde_json::{json, Value};
use xpl_core::LINT_RULES;

static INDEXED: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&INDEXED);
    assert_eq!(xpl(&demo, &["new", "demo"]).code, 0);
    assert_eq!(xpl(&demo, &["apply", "demo", &patch_path()]).code, 0);
    demo
});

fn last(text: &str) -> &str {
    text.split('\n').next_back().unwrap()
}

fn system_map_findings(json: &Value) -> Vec<Value> {
    json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule"] == "system-map-no-edges")
        .cloned()
        .collect()
}

#[test]
fn warns_on_a_disconnected_system_map_in_lint_and_ready_but_not_a_one_box_map_or_a_connected_map() {
    let dir = clone_dir(&INDEXED);
    assert_eq!(xpl(&dir, &["new", "map-check"]).code, 0);
    let path = ".explainer/map-check.explainer.json";
    let base: Value = serde_json::from_str(&read_file(&dir, path)).unwrap();
    let role_node = |id: &str, role: &str| json!({ "id": id, "kind": "group", "parent": "repo", "label": id, "role": role, "members": [], "provenance": { "origin": "user" } });
    let set_map = |include: &[&str], edges: Value, role: &str, scope: Value| {
        let mut guide = base.clone();
        guide["nodes"] = json!([role_node("grp:one", role), role_node("grp:two", role)]);
        guide["edges"] = edges;
        guide["views"] = json!([{
            "id": "view:system",
            "type": "graph",
            "title": "System map",
            "scope": scope,
            "provenance": { "origin": "user" },
            "include": include,
        }]);
        write_file(&dir, path, &guide.to_string());
    };
    let repo = || json!({ "root": "repo", "depth": 1 });
    let lint = || xpl_json(&dir, &["lint", "map-check", "--warn-only"]).json;

    set_map(&["grp:one", "grp:two"], json!([]), "system", repo());
    let found = system_map_findings(&lint());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["elementId"], "view:system");
    assert_eq!(found[0]["field"], "include");
    assert!(found[0]["message"]
        .as_str()
        .unwrap()
        .contains("has 2 boxes and no arrows"));
    assert!(found[0]["hint"]
        .as_str()
        .unwrap()
        .contains("arrows the code shows"));
    let ready = xpl_json(&dir, &["ready", "map-check"]).json;
    assert!(
        ready["findings"].as_array().unwrap().iter().any(|f| {
            f["code"] == "system-map-no-edges"
                && f["severity"] == "warning"
                && f["elementId"] == "view:system"
                && f["field"] == "include"
                && f["message"].as_str().unwrap().contains("System map")
                && f["hint"]
                    .as_str()
                    .unwrap()
                    .contains("arrows the code shows")
                && f.as_object().unwrap().len() == 6
        }),
        "{}",
        ready["findings"]
    );

    set_map(&["grp:one", "grp:two"], json!([]), "component", repo());
    assert_eq!(system_map_findings(&lint()), Vec::<Value>::new());

    set_map(
        &["grp:one", "grp:two"],
        json!([]),
        "database",
        json!({ "root": "grp:one", "depth": 1 }),
    );
    assert_eq!(system_map_findings(&lint()), Vec::<Value>::new());

    set_map(&["grp:one"], json!([]), "system", repo());
    assert_eq!(system_map_findings(&lint()), Vec::<Value>::new());

    set_map(
        &["grp:one", "grp:two"],
        json!([{ "id": "edge:uses", "kind": "emits", "from": "grp:one", "to": "grp:two", "provenance": { "origin": "user" } }]),
        "system",
        repo(),
    );
    assert_eq!(system_map_findings(&lint()), Vec::<Value>::new());
}

#[test]
fn prints_the_findings_grouped_by_element_and_a_count_line_and_exits_1_0_with_warn_only() {
    let result = xpl(&DEMO, &["lint", "demo"]);
    assert_eq!(result.err, "");
    // any finding exits 1, so `xpl lint --patch p && xpl apply x p` stops on it
    assert_eq!(result.code, 1);
    let out = &result.out;
    let lines: Vec<&str> = out.split('\n').collect();
    assert!(is_match(
        lines[0],
        r"^\.explainer/demo\.explainer\.json: \d+ texts checked$"
    ));
    assert!(out.contains("\ntour:intro (tour)\n  summary  tour-summary: no summary"));
    assert!(out.contains("\ntour:intro/t1 (tour step)\n  note  note-heading:"));
    assert!(out.contains("    \"Big picture first: scheduling is two files.\""));
    assert!(out.contains("    fix: start the note with \"### <plain title>\""));
    // the fixture map has two boxes the tour never visits
    assert!(out.contains(
        "  steps  tour-covers-map: 2 boxes of the map view:overview (3 boxes) never come up"
    ));
    assert!(
        is_match(
            last(out),
            r"^\d+ findings in \d+ elements \(tour-summary 1, tour-covers-map 1, note-heading 2.*\); fix them, or keep one on purpose \(say why\) and run with --warn-only$"
        ),
        "{out}"
    );
    let warn_only = xpl(&DEMO, &["lint", "demo", "--warn-only"]);
    assert_eq!(warn_only.code, 0);
    assert!(is_match(
        last(&warn_only.out),
        r"; warnings only \(--warn-only\)$"
    ));
}

#[test]
fn json_lists_the_findings_exit_1_when_there_are_any_strict_too_warn_only_0() {
    let result = xpl_json(&DEMO, &["lint", "demo", "--warn-only"]);
    let json = &result.json;
    assert_eq!(result.code, 0);
    assert_eq!(json["ok"], true);
    assert_eq!(json["total"], json["findings"].as_array().unwrap().len());
    assert_eq!(json["counts"]["tour-summary"], 1);
    let first = &json["findings"][0];
    assert!(first["message"].is_string());
    assert!(first["hint"].is_string());
    assert_eq!(
        first,
        &json!({
            "rule": "tour-summary",
            "elementId": "tour:intro",
            "kind": "tour",
            "field": "summary",
            "quote": "Intro talk",
            "message": first["message"],
            "hint": first["hint"],
        })
    );

    // --strict is the default now, kept for older scripts
    let strict = xpl(&DEMO, &["lint", "demo", "--strict"]);
    assert_eq!(strict.code, 1);
    assert!(!strict.out.contains("warnings only"));
    let plain = xpl_json(&DEMO, &["lint", "demo"]);
    assert_eq!(plain.code, 1);
    assert_eq!(plain.json["ok"], false);
    let strict_json = xpl_json(&DEMO, &["lint", "demo", "--strict"]);
    assert_eq!(strict_json.code, 1);
    assert_eq!(strict_json.json["ok"], false);
}

#[test]
fn a_clean_explainer_ok_and_exits_0() {
    let dir = clone_dir(&DEMO);
    assert_eq!(
        xpl(&dir, &["new", "clean", "--title", "How a job runs"]).code,
        0
    );
    let result = xpl(&dir, &["lint", "clean"]);
    assert_eq!(result.code, 0);
    assert_eq!(
        result.out,
        "ok: .explainer/clean.explainer.json: 1 text checked, no findings"
    );
}

#[test]
fn unknown_options_exit_2_an_unknown_explainer_exits_1() {
    let omitted = xpl(&DEMO, &["lint"]);
    assert!(omitted.err.contains("using demo"));
    assert_eq!(omitted.code, xpl(&DEMO, &["lint", "demo"]).code);
    assert_eq!(xpl(&DEMO, &["lint", "demo", "--loud"]).code, 2);
    let missing = xpl(&DEMO, &["lint", "nope"]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.contains("no guide \"nope\""));
    let help = invoke(&["lint", "--help"], InvokeOptions::default());
    assert_eq!(help.code, 0);
    assert!(help
        .out
        .contains("Usage: xpl lint [explainer] [--patch <file|->] [--warn-only] [--strict]"));
    // the help is short; the CLI reference lists every rule
    let reference = std::fs::read_to_string(format!(
        "{}/skill/code-explainer/reference/cli.md",
        repo_root()
    ))
    .unwrap();
    for (rule, _) in LINT_RULES {
        assert!(reference.contains(&format!("`{rule}`")), "{rule}");
    }
}

// ─── --patch ────────────────────────────────────────────────────────────────────────────────────

fn fix() -> Value {
    json!({
        "tours": [{
            "id": "tour:intro",
            "summary": "Jobs wait in a queue until a runner takes them. Failed jobs come back later.",
        }],
    })
}

#[test]
fn lints_the_explainer_as_it_would_be_after_the_patch_and_writes_nothing() {
    let dir = clone_dir(&DEMO);
    let before = read_file(&dir, ".explainer/demo.explainer.json");
    write_file(&dir, "fix.json", &fix().to_string());
    let result = xpl(&dir, &["lint", "demo", "--patch", "fix.json"]);
    // the notes still have findings
    assert_eq!(result.code, 1);
    assert!(is_match(
        result.out.split('\n').next().unwrap(),
        r"^\.explainer/demo\.explainer\.json with patch fix\.json \(1 id changed, nothing written\): \d+ texts checked$"
    ));
    assert!(!result.out.contains("tour-summary"));
    assert!(result.out.contains("note-heading"));
    assert_eq!(read_file(&dir, ".explainer/demo.explainer.json"), before);

    // the same from stdin, and --json says what the patch changed
    let json = invoke(
        &["lint", "demo", "--patch", "-", "--json", "--warn-only"],
        InvokeOptions {
            cwd: Some(dir.clone()),
            stdin: Some(fix().to_string()),
            ..InvokeOptions::default()
        },
    );
    assert_eq!(json.code, 0);
    let parsed: Value = serde_json::from_str(&json.out).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["patch"], "stdin");
    assert_eq!(parsed["changed"], json!(["tour:intro"]));
    assert!(parsed["counts"].get("tour-summary").is_none());
    assert_eq!(read_file(&dir, ".explainer/demo.explainer.json"), before);
}

#[test]
fn a_patch_that_apply_would_reject_prints_the_rejection_and_exits_1() {
    let dir = clone_dir(&DEMO);
    let bad = json!({ "tours": [{ "id": "tour:intro", "sumary": "typo" }] });
    write_file(&dir, "bad.json", &bad.to_string());
    let lint = xpl(&dir, &["lint", "demo", "--patch", "bad.json"]);
    let apply = xpl(&dir, &["apply", "demo", "bad.json", "--dry-run"]);
    assert_eq!(lint.code, 1);
    assert_eq!(apply.code, 1);
    // the rejection lines are the ones apply prints
    let lines: Vec<&str> = lint.out.split('\n').collect();
    assert_eq!(
        lines[..lines.len() - 1],
        apply.out.split('\n').collect::<Vec<_>>()[..]
    );
    assert_eq!(
        last(&lint.out),
        "nothing linted: fix the patch, then run `xpl lint demo --patch bad.json` again"
    );
    let json = xpl_json(&dir, &["lint", "demo", "--patch", "bad.json"]);
    assert_eq!(json.code, 1);
    assert_eq!(json.json["ok"], false);
    assert_eq!(
        json.json["error"],
        "patch rejected: 1 error, nothing applied"
    );
    // a patch file that cannot be read is a fatal error, as in apply
    let missing = xpl(&dir, &["lint", "demo", "--patch", "nope.json"]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.contains("cannot read patch file"));
}

#[test]
fn prints_the_warnings_xpl_apply_would_print_a_step_id_without_its_view_slug_before_the_ids_are_fixed(
) {
    let dir = clone_dir(&DEMO);
    assert_eq!(
        xpl(&dir, &["new", "clean", "--title", "How a job runs"]).code,
        0
    );
    let patch = json!({
        "views": [{
            "id": "view:retry-flow",
            "type": "flow",
            "title": "How the runner retries a job",
            "participants": ["file:src/runner.ts"],
            "steps": [{
                "id": "retry:1",
                "kind": "call",
                "from": "file:src/runner.ts",
                "to": "file:src/runner.ts",
                "label": "Run the job",
                "anchors": [],
            }],
        }],
    });
    write_file(&dir, "flow.json", &patch.to_string());
    let lint = xpl(&dir, &["lint", "clean", "--patch", "flow.json"]);
    assert_eq!(lint.code, 1);
    assert_eq!(
        lint.out.split('\n').collect::<Vec<_>>(),
        [
            ".explainer/clean.explainer.json with patch flow.json (1 id changed, nothing written): 3 texts checked, no findings",
            "",
            "`xpl apply` would warn (1); fix it in the patch now, because ids never change once applied:",
            "warning views[0].steps[0].id [retry:1]: step id \"retry:1\" should start with the view slug \"retry-flow:\"",
        ]
    );
    assert_eq!(
        xpl(
            &dir,
            &["lint", "clean", "--patch", "flow.json", "--warn-only"]
        )
        .code,
        0
    );
    let json = xpl_json(&dir, &["lint", "clean", "--patch", "flow.json"]).json;
    assert_eq!(json["ok"], false);
    assert_eq!(json["total"], 0);
    let issues = json["applyIssues"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["severity"], "warning");
    assert_eq!(issues[0]["path"], "views[0].steps[0].id");
}

#[test]
fn an_apply_warning_about_the_guide_not_the_patch_a_stale_index_binding_is_shown_apart_and_does_not_fail_lint(
) {
    let dir = clone_dir(&DEMO);
    assert_eq!(
        xpl(&dir, &["new", "clean", "--title", "How a job runs"]).code,
        0
    );
    let file = ".explainer/clean.explainer.json";
    let mut guide: Value = serde_json::from_str(&read_file(&dir, file)).unwrap();
    guide["index"]["commit"] = json!("0000000");
    write_file(&dir, file, &serde_json::to_string_pretty(&guide).unwrap());
    write_file(
        &dir,
        "title.json",
        &json!({ "title": "How the runner runs a job" }).to_string(),
    );
    let lint = xpl(&dir, &["lint", "clean", "--patch", "title.json"]);
    assert_eq!(lint.code, 0);
    let lines: Vec<&str> = lint.out.split('\n').collect();
    assert_eq!(
        lines[..3],
        [
            "ok: .explainer/clean.explainer.json with patch title.json (1 id changed, nothing written): 1 text checked, no findings",
            "",
            "`xpl apply` will also warn (1), about the guide, not this patch:",
        ]
    );
    assert!(is_match(
        lines[3],
        r"^warning index\.commit: the guide was last resolved against index 0000000, but the index given is "
    ));
    assert_eq!(lines.len(), 4);
    let json = xpl_json(&dir, &["lint", "clean", "--patch", "title.json"]);
    assert_eq!(json.code, 0);
    assert_eq!(json.json["ok"], true);
    let issues = json.json["applyIssues"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["severity"], "warning");
    assert_eq!(issues[0]["path"], "index.commit");
    assert_eq!(issues[0]["fromPatch"], false);
}

#[test]
fn the_exit_code_counts_the_findings_after_the_patch_lint_patch_and_apply_stops_on_one() {
    let dir = clone_dir(&DEMO);
    write_file(&dir, "fix.json", &fix().to_string());
    assert_eq!(xpl(&dir, &["lint", "demo", "--patch", "fix.json"]).code, 1);
    assert_eq!(
        xpl(&dir, &["lint", "demo", "--patch", "fix.json", "--strict"]).code,
        1
    );
    assert_eq!(
        xpl(
            &dir,
            &["lint", "demo", "--patch", "fix.json", "--warn-only"]
        )
        .code,
        0
    );
}
