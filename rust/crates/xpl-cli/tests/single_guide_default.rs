//! Port of `packages/cli/test/single-guide-default.test.ts`. Every test runs `lint`, `ready`, `status`,
//! `bundle` and `draft` besides the commands ported so far, so each is ignored until those are ported.
//! `xpl new` runs in the TypeScript CLI until it is ported.

mod common;

use common::{
    indexed_copy, invoke, make_temp_dir, write_file, xpl, xpl_ts, InvokeOptions, STUB_VIEWER_HTML,
};
use serde_json::Value;

const READS: [&[&str]; 8] = [
    &["validate"],
    &["lint"],
    &["ready"],
    &["status"],
    &["bundle", "-o", "guide.html", "--draft"],
    &["anchors"],
    &["draft", "repo"],
    &["resolve"],
];

// ─── commands with no explainer argument ────────────────────────────────────────────────────────

#[test]
#[ignore = "needs xpl lint, ready, status, bundle, draft"]
fn uses_the_only_explainer_and_reports_which_one_was_selected() {
    let dir = indexed_copy("ts-jobrunner");
    assert_eq!(xpl_ts(&dir, &["new", "demo"]).code, 0);
    let viewer = write_file(&make_temp_dir(), "viewer.html", STUB_VIEWER_HTML);
    for argv in READS {
        let run = |args: &[&str]| {
            invoke(
                args,
                InvokeOptions {
                    cwd: Some(dir.clone()),
                    env: vec![("XPL_VIEWER_HTML".into(), Some(viewer.clone()))],
                    ..InvokeOptions::default()
                },
            )
        };
        let result = run(&[argv, &["--json"]].concat());
        // the name goes after the command (and after the kind of a draft)
        let at = if argv[0] == "draft" { 2 } else { 1 };
        let explicit = run(&[&argv[..at], &["demo"], &argv[at..], &["--json"]].concat());
        assert!(result.err.contains("using demo"), "{}", argv[0]);
        assert_eq!(result.code, explicit.code, "{}", argv[0]);
        let parse = |text: &str| serde_json::from_str::<Value>(text).expect("JSON");
        assert_eq!(parse(&result.out), parse(&explicit.out), "{}", argv[0]);
    }
}

#[test]
#[ignore = "needs xpl lint, ready, status, bundle, draft"]
fn lists_choices_when_several_explainers_exist() {
    let dir = indexed_copy("ts-jobrunner");
    assert_eq!(xpl_ts(&dir, &["new", "alpha"]).code, 0);
    assert_eq!(xpl_ts(&dir, &["new", "beta"]).code, 0);
    for argv in READS {
        let result = xpl(&dir, argv);
        assert_eq!(result.code, 2, "{}", argv[0]);
        assert!(result.err.contains("alpha, beta"), "{}", argv[0]);
        assert!(result.err.contains("xpl"), "{}", argv[0]);
    }
}

#[test]
#[ignore = "needs xpl lint, ready, status, bundle, draft"]
fn points_to_creation_when_there_is_no_explainer() {
    let dir = indexed_copy("ts-jobrunner");
    for argv in READS {
        let result = xpl(&dir, argv);
        assert_eq!(result.code, 2, "{}", argv[0]);
        assert!(result.err.contains("xpl new"), "{}", argv[0]);
    }
}

#[test]
#[ignore = "needs xpl new, apply"]
fn keeps_the_commands_that_create_or_patch_a_guide_explicit() {
    let dir = indexed_copy("ts-jobrunner");
    assert_eq!(xpl_ts(&dir, &["new", "demo"]).code, 0);
    for argv in [&["apply"][..], &["new"]] {
        let result = xpl(&dir, argv);
        assert_eq!(result.code, 2, "{}", argv[0]);
        assert!(result.err.contains("missing <"), "{}", argv[0]);
    }
}
