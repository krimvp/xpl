//! Port of `packages/cli/test/guides.test.ts`. `xpl new` and `xpl apply` are not ported yet: they run in the
//! TypeScript CLI (`xpl_ts`).

mod common;

use common::{indexed_copy, make_temp_dir, read_file, write_file, xpl, xpl_json, xpl_ts};
use serde_json::json;

#[test]
fn lists_local_guides_by_recorded_title_audience_question_and_snapshot_without_requiring_an_index_or_service(
) {
    let dir = indexed_copy("ts-jobrunner");
    assert_eq!(
        xpl_ts(
            &dir,
            &[
                "new",
                "unhelpful-name",
                "--title",
                "How do failed jobs retry?"
            ]
        )
        .code,
        0
    );
    let patch = write_file(
        &make_temp_dir(),
        "guide-patch.json",
        &json!({
            "scope": { "audience": "Queue maintainers" },
            "views": [{
                "id": "view:retry",
                "type": "graph",
                "title": "Retry",
                "include": [],
                "scope": { "root": "repo", "depth": 3, "question": "When do jobs return to the queue?" },
            }],
        })
        .to_string(),
    );
    let applied = xpl_ts(&dir, &["apply", "unhelpful-name", &patch]);
    assert_eq!(applied.code, 0, "{}{}", applied.err, applied.out);
    let stored: serde_json::Value =
        serde_json::from_str(&read_file(&dir, ".explainer/unhelpful-name.explainer.json"))
            .expect("JSON");
    std::fs::remove_file(format!(
        "{dir}/{}",
        stored["index"]["path"].as_str().expect("a path")
    ))
    .expect("the index goes");
    let result = xpl_json(&dir, &["guides"]);
    assert_eq!(result.code, 0);
    assert_eq!(result.json["errors"], json!([]));
    assert_eq!(
        result.json["guides"],
        json!([{
            "id": "unhelpful-name",
            "path": ".explainer/unhelpful-name.explainer.json",
            "title": "How do failed jobs retry?",
            "audience": "Queue maintainers",
            "kind": "question",
            "roots": ["repo"],
            "questions": ["When do jobs return to the queue?"],
            "commit": stored["repo"]["commit"],
            "indexCommit": stored["index"]["commit"],
        }])
    );
    let text = xpl(&dir, &["guides"]);
    assert!(text.out.contains("How do failed jobs retry?"));
    assert!(text.out.contains("Queue maintainers"));
    assert!(text.out.contains("When do jobs return to the queue?"));
}

#[test]
fn reports_unreadable_malformed_and_escaping_guides_separately_from_an_empty_library() {
    let dir = make_temp_dir();
    assert_eq!(
        xpl(&dir, &["guides"]).out,
        "no local guides; make one with `xpl start <name> --question <question> --audience <reader>`"
    );
    let outside = make_temp_dir();
    let secret = write_file(&outside, "private.json", r#"{"title":"outside content"}"#);
    write_file(&dir, ".explainer/broken.explainer.json", "not json");
    write_file(
        &dir,
        ".explainer/wrong.explainer.json",
        r#"{"schema":"other","title":42}"#,
    );
    std::os::unix::fs::symlink(&secret, format!("{dir}/.explainer/escape.explainer.json"))
        .expect("a link");
    let result = xpl_json(&dir, &["guides"]);
    assert_eq!(result.code, 1);
    assert_eq!(
        result.json["guides"],
        json!([{
            "id": "wrong",
            "path": ".explainer/wrong.explainer.json",
            "metadataError": "invalid guide metadata",
        }])
    );
    let ids: Vec<&str> = result.json["errors"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|e| e["id"].as_str().expect("an id"))
        .collect();
    assert_eq!(ids, ["broken", "escape", "wrong"]);
    assert!(result.json["errors"][1]["error"]
        .as_str()
        .expect("a message")
        .contains("guide path leaves its repository"));
    assert!(!result.json.to_string().contains("outside content"));
}

#[test]
fn loads_the_discovered_guide_when_its_legal_name_collides_with_a_repository_json_path() {
    let dir = indexed_copy("ts-jobrunner");
    assert_eq!(
        xpl_ts(&dir, &["new", "retry.json", "--title", "Retry guide"]).code,
        0
    );
    assert_eq!(
        xpl_ts(&dir, &["new", "decoy", "--title", "Root JSON decoy"]).code,
        0
    );
    std::fs::copy(
        format!("{dir}/.explainer/decoy.explainer.json"),
        format!("{dir}/retry.json"),
    )
    .expect("a copy");
    std::fs::remove_file(format!("{dir}/.explainer/decoy.explainer.json")).expect("it goes");

    let result = xpl_json(&dir, &["guides"]);
    assert_eq!(result.code, 0);
    assert_eq!(result.json["errors"], json!([]));
    let guides: Vec<serde_json::Value> = result.json["guides"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|g| json!({ "id": g["id"], "title": g["title"], "path": g["path"] }))
        .collect();
    assert_eq!(
        guides,
        [
            json!({ "id": "retry.json", "title": "Retry guide", "path": ".explainer/retry.json.explainer.json" })
        ]
    );
}

#[test]
fn reports_a_failed_inventory_read_instead_of_claiming_the_library_is_empty() {
    let dir = make_temp_dir();
    write_file(&dir, ".explainer", "not a directory");
    let result = xpl(&dir, &["guides"]);
    assert_eq!(result.code, 1);
    assert!(
        result.err.contains("cannot list repository guides"),
        "{}",
        result.err
    );
    assert_eq!(result.out, "");
}

#[test]
fn does_not_enumerate_an_escaping_or_dangling_guide_directory() {
    let outside = make_temp_dir();
    write_file(&outside, "outside-title.explainer.json", "{}");
    for target in [outside.clone(), format!("{outside}/missing")] {
        let dir = make_temp_dir();
        std::os::unix::fs::symlink(&target, format!("{dir}/.explainer")).expect("a link");
        let result = xpl(&dir, &["guides"]);
        assert_eq!(result.code, 1);
        assert!(
            result.err.contains("cannot list repository guides"),
            "{}",
            result.err
        );
        assert_eq!(result.out, "");
        assert!(!result.err.contains("outside-title"));
    }
}
