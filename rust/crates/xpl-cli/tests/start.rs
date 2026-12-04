//! Port of `packages/cli/test/start.test.ts`.

mod common;

use std::path::Path;

use common::{
    bundle_of, copy_fixture, is_match, make_temp_dir_named, read_json, write_file, xpl, xpl_json,
    xpl_ts,
};
use regex::Regex;
use serde_json::{json, Value};
use xpl_cli::node_path::join;

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn drafts_from_nested_declarations(fixture: &str, constant: &str, source: &str, parts: &[&str]) {
    let dir = copy_fixture(fixture);
    write_file(&dir, constant, source);
    let started = xpl(
        &dir,
        &[
            "start",
            "audit",
            "--question",
            "How does a job move through this repository?",
            "--audience",
            "A new maintainer",
            "--precise",
            "off",
        ],
    );
    assert_eq!(started.code, 0, "{}", started.err);
    let guide = read_json(&dir, ".explainer/audit.explainer.json");
    assert_eq!(ids(&guide["views"]), ["view:system", "view:overview"]);
    assert_eq!(guide["views"][1]["include"], json!(parts));
    assert_eq!(guide["edges"], json!([]));
    assert_eq!(xpl(&dir, &["validate", "audit"]).code, 0);

    let out = join(&[&make_temp_dir_named("xpl-namespaced-draft-"), "draft.html"]);
    // `xpl bundle` is not ported yet: the TypeScript CLI makes the page.
    let ready = xpl_ts(&dir, &["bundle", "audit", "-o", &out]);
    assert_eq!(ready.code, 1);
    assert!(ready.err.contains("todo-left"), "{}", ready.err);
    assert!(!Path::new(&out).exists());
    let preview = xpl_ts(&dir, &["bundle", "audit", "-o", &out, "--draft"]);
    assert_eq!(preview.code, 0, "{}", preview.err);
    let bundle = bundle_of(&std::fs::read_to_string(&out).expect("the page"));
    assert_eq!(bundle["exportInfo"]["status"], "draft");
}

#[test]
fn drafts_rb_jobrunner_from_nested_declarations_without_adding_relationships() {
    drafts_from_nested_declarations(
        "rb-jobrunner",
        "lib/constants.rb",
        "module Jobrunner\n  EMPTY = 1\nend\n",
        &[
            "file:lib/jobrunner/queue.rb",
            "file:lib/jobrunner/runner.rb",
            "file:lib/jobrunner.rb",
        ],
    );
}

#[test]
fn drafts_php_jobrunner_from_nested_declarations_without_adding_relationships() {
    drafts_from_nested_declarations(
        "php-jobrunner",
        "src/Jobrunner/Constants.php",
        "<?php\nnamespace Jobrunner;\nconst EMPTY = 1;\n",
        &[
            "file:src/Jobrunner/Job.php",
            "file:src/Jobrunner/Queue.php",
            "file:src/Jobrunner/Runner.php",
        ],
    );
}

#[test]
fn creates_an_index_backed_first_guide_and_an_editable_draft_for_its_reader_and_question() {
    let dir = copy_fixture("ts-jobrunner");
    let result = xpl(
        &dir,
        &[
            "start",
            "job-retries",
            "--question",
            "How does a failed job get retried?",
            "--audience",
            "Maintainers",
            "--precise",
            "off",
        ],
    );
    assert_eq!(result.code, 0, "{}", result.err);
    // the draft is applied already: the next line says to apply an edited patch again, and what the viewer
    // cannot edit (the titles and the tour summary hold TODOs too)
    let next = Regex::new(r"(?m)^next: write the TODOs in (\S+) and run `xpl apply job-retries (\S+)`, then `xpl lint job-retries`\. `xpl view job-retries` also edits the step notes \(Edit > Edit the tour\) and box texts \(Edit text\), not the titles or the tour summary$")
        .expect("a pattern");
    let found = next.captures(&result.out).expect("the next line");
    assert_eq!(found[1], found[2]);
    assert!(result
        .out
        .contains("note: the draft guesses the kind of project"));
    assert!(result.out.contains("draft notes:"));
    assert!(result.out.contains("xpl view job-retries"));
    let draft_path = Regex::new(r"draft patch: (.+)")
        .expect("a pattern")
        .captures(&result.out)
        .map(|found| found[1].to_string())
        .expect("the draft patch");
    assert!(Path::new(&draft_path).exists());
    assert!(!draft_path.starts_with(&dir));

    let guide = read_json(&dir, ".explainer/job-retries.explainer.json");
    let patch: Value =
        serde_json::from_str(&std::fs::read_to_string(&draft_path).expect("the patch"))
            .expect("JSON");
    let index = guide["index"]["path"].as_str().expect("an index path");
    assert!(is_match(index, r"^\.explainer/index-"));
    assert!(Path::new(&join(&[&dir, index])).exists());
    assert_eq!(guide["scope"]["audience"], "Maintainers");
    assert_eq!(
        guide["views"][0]["scope"]["question"],
        "How does a failed job get retried?"
    );
    assert_eq!(patch["scope"]["audience"], "Maintainers");
    assert_eq!(xpl(&dir, &["validate", "job-retries"]).code, 0);
    // without --entry it drafted an overview, says so, and names where the path could start
    assert!(result
        .out
        .contains("note: drafted an overview of the whole repository"));
    assert!(result
        .out
        .contains("run `xpl draft path job-retries sym:src/runner.ts#Runner.dispatch -o <file>`"));
    // the command is named once; the draft's note keeps only the room it leaves for the path
    let named: Vec<String> = Regex::new(r"xpl draft path job-retries ([^\s`]+)")
        .expect("a pattern")
        .captures_iter(&result.out)
        .map(|found| found[1].to_string())
        .collect();
    assert_eq!(named, ["sym:src/runner.ts#Runner.dispatch"]);
    assert!(result.out.contains(
        "note: room is left for 2 more steps (9 at most), the main path and its risks\n"
    ));
}

fn kv(bin: bool) -> String {
    let dir = make_temp_dir_named("xpl-start-words-");
    write_file(
        &dir,
        "package.json",
        &format!(
            "{{ \"name\": \"kv\"{} }}\n",
            if bin {
                ", \"bin\": { \"kv\": \"dist/kv.js\" }"
            } else {
                ""
            }
        ),
    );
    write_file(
        &dir,
        "src/main.ts",
        "import { run } from \"./cli.js\";\n\nrun(process.argv);\n",
    );
    write_file(
        &dir,
        "src/cli.ts",
        "import { put } from \"./store.js\";\n\nexport function run(argv: string[]): number {\n  put(argv[0]!, argv[1]!);\n  return 0;\n}\n",
    );
    write_file(
        &dir,
        "src/store.ts",
        "const kv = new Map<string, string>();\n\nexport function put(key: string, value: string): void {\n  kv.set(key, value);\n}\n\nexport function get(key: string): string | undefined {\n  return kv.get(key);\n}\n",
    );
    dir
}

#[test]
fn names_no_entry_from_common_words_or_the_projects_name_it_names_where_the_bin_starts_or_says_none_was_found(
) {
    let start = |dir: &str| {
        xpl(
            dir,
            &[
                "start",
                "guide",
                "--question",
                "How is kv put together?",
                "--audience",
                "A new contributor",
                "--precise",
                "off",
            ],
        )
    };
    let declared = start(&kv(true));
    assert_eq!(declared.code, 0, "{}", declared.err);
    assert!(declared.out.contains(
        "note: drafted an overview of the whole repository, not the path that answers the question (no --entry). To draft that path, run `xpl draft path guide sym:src/cli.ts#run -o <file>` (where the `bin` of `package.json` starts; no word of the question names a function), or pass --entry next time.\n"
    ), "{}", declared.out);
    let none = start(&kv(false));
    assert_eq!(none.code, 0, "{}", none.err);
    assert!(none.out.contains(
        "note: drafted an overview of the whole repository, not the path that answers the question (no --entry). No word of the question names a function, and no manifest names where the main path starts, so no entry is guessed: find the function the path starts at with `xpl search <word>`, then run `xpl draft path guide <entry> -o <file>`.\n"
    ), "{}", none.out);
}

#[test]
fn starts_a_path_draft_at_a_named_source_symbol() {
    let dir = copy_fixture("ts-jobrunner");
    let result = xpl(
        &dir,
        &[
            "start",
            "dispatch",
            "--question",
            "What happens after dispatch?",
            "--audience",
            "New maintainers",
            "--entry",
            "src/runner.ts#Runner.dispatch",
            "--precise",
            "off",
        ],
    );
    assert_eq!(result.code, 0, "{}", result.err);
    let guide = read_json(&dir, ".explainer/dispatch.explainer.json");
    assert_eq!(guide["views"][0]["type"], "sequence");
    assert_eq!(
        guide["views"][0]["scope"]["question"],
        "What happens after dispatch?"
    );
    assert_eq!(xpl(&dir, &["validate", "dispatch"]).code, 0);
}

#[test]
fn requires_a_question_and_reader_before_creating_files() {
    let dir = copy_fixture("ts-jobrunner");
    let result = xpl(&dir, &["start", "first"]);
    assert_eq!(result.code, 2);
    assert!(result.err.contains("--question <question>"));
    assert!(!Path::new(&join(&[&dir, ".explainer"])).exists());

    let json = xpl_json(
        &dir,
        &[
            "start",
            "first",
            "--question",
            "What runs?",
            "--audience",
            "Maintainers",
            "--precise",
            "off",
        ],
    );
    assert_eq!(json.code, 0);
    assert_eq!(json.json["ok"], true);
    assert_eq!(json.json["name"], "first");
    assert_eq!(json.json["path"], ".explainer/first.explainer.json");
    assert!(Path::new(json.json["draft"].as_str().expect("a draft")).exists());
    assert!(json.json["notes"]
        .as_array()
        .expect("notes")
        .contains(&json!("the draft guesses the kind of project, its users and its entry points from the code and its import lines: check each in the README and the code")));
    assert!(Path::new(json.json["notesFile"].as_str().expect("a notes file")).exists());
}

#[test]
fn leaves_no_guide_after_an_unknown_entry_so_the_author_can_retry() {
    let dir = copy_fixture("ts-jobrunner");
    let result = xpl(
        &dir,
        &[
            "start",
            "retry",
            "--question",
            "What runs?",
            "--audience",
            "Maintainers",
            "--entry",
            "src/runner.ts#NotThere",
            "--precise",
            "off",
        ],
    );
    assert_eq!(result.code, 1);
    assert!(result.err.contains("NotThere"));
    assert!(!Path::new(&join(&[&dir, ".explainer/retry.explainer.json"])).exists());
}
