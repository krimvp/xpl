//! Port of `packages/indexer/test/resources.test.ts`.
//!
//! `seam_case` stands in for `indexFiles`: it runs the port on what TypeScript's resource pass (and its
//! resolver and HTTP pass) was given for the files of the test, fails where an answer differs from
//! TypeScript's, and returns the resources of TypeScript's index for the assertions below
//! (`tests/common/mod.rs`). When `build_index` is ported, `seam_case` gives way to it.

mod common;

use common::{seam_case, SeamCase};
use serde_json::{json, Value};

/// `index.resources ?? []` as JSON.
fn resources(index: &SeamCase) -> Value {
    serde_json::to_value(&index.resources).expect("JSON")
}

/// `expect.objectContaining(want)`: `have` has every field of `want` with that value. An object in `want` is
/// contained the same way (the tests write `site: expect.objectContaining(..)`).
fn object_containing(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::Object(have), Value::Object(want)) => want.iter().all(|(key, want)| {
            have.get(key)
                .is_some_and(|have| object_containing(have, want))
        }),
        _ => have == want,
    }
}

/// `expect(index.resources).toEqual([expect.objectContaining(..), ..])`.
fn each_contains(index: &SeamCase, want: Value) {
    let have = resources(index);
    let (list, want) = (
        have.as_array().expect("a list"),
        want.as_array().expect("a list"),
    );
    assert!(
        list.len() == want.len()
            && list
                .iter()
                .zip(want)
                .all(|(have, want)| object_containing(have, want)),
        "{have:#} does not contain, one by one, {want:#?}"
    );
}

/// `expect(index.resources).toEqual(expect.arrayContaining([expect.objectContaining(..), ..]))`.
fn some_contain(index: &SeamCase, want: Value) {
    let have = resources(index);
    for want in want.as_array().expect("a list") {
        assert!(
            have.as_array()
                .expect("a list")
                .iter()
                .any(|have| object_containing(have, want)),
            "{have:#} holds nothing that contains {want:#}"
        );
    }
}

// ─── resource relationships ───
#[test]
fn links_a_loader_to_its_json_file_with_the_enclosing_symbol_and_source_site() {
    let index = seam_case(&[
      ("src/config.ts",
        "import { readFileSync } from \"node:fs\";\nexport function load() {\n return JSON.parse(readFileSync(new URL(\"../config/default.json\", import.meta.url), \"utf8\"));\n}".to_string()),
      ("config/default.json", r#"{"retry": 3}"#.to_string()),
    ]);
    each_contains(
        &index,
        json!([
          {
            "from": "src/config.ts#load",
            "files": ["config/default.json"],
            "kind": "loads",
            "site": { "startLine": 3 },
            "resolution": "static",
          },
        ]),
    );
}

#[test]
fn groups_glob_loaded_plugins_and_does_not_include_unrelated_files() {
    let index = seam_case(&[
      ("loader.py",
        "from pathlib import Path\ndef plugins():\n return list(Path(\"plugins\").glob(\"*.py\"))".to_string()),
      ("plugins/a.py", "x = 1".to_string()),
      ("plugins/b.py", "x = 2".to_string()),
      ("plugins/nested/c.py", "x = 3".to_string()),
      ("plugins/readme.txt", "not a plugin".to_string()),
    ]);
    each_contains(
        &index,
        json!([
          {
            "from": "loader.py#plugins",
            "kind": "discovers",
            "pattern": "plugins/*.py",
            "files": ["plugins/a.py", "plugins/b.py"],
          },
        ]),
    );
}

#[test]
fn handles_file_relative_python_paths_and_go_file_reads() {
    let index = seam_case(&[
      ("src/loader.py",
        "from pathlib import Path\ndef load():\n return (Path(__file__).parent / \"settings.json\").read_text()".to_string()),
      ("src/settings.json", "{}".to_string()),
      ("main.go", "package main\nimport \"os\"\nfunc load() { os.ReadFile(\"config.json\") }".to_string()),
      ("config.json", "{}".to_string()),
    ]);
    some_contain(
        &index,
        json!(
          [
            { "from": "src/loader.py#load", "files": ["src/settings.json"] },
            { "from": "main.go#load", "files": ["config.json"] },
          ]
        ),
    );
}

#[test]
fn ignores_comments_arbitrary_strings_dynamic_paths_and_paths_outside_indexed_files() {
    let index = seam_case(&[
      ("src/a.ts",
        "const text = \"config.json\";\n// readFile(\"config.json\")\nfunction load(path: string) { return readFile(path); }\nreadFile(\"../outside.json\");\nreadFile(\"/config.json\");".to_string()),
      ("config.json", "{}".to_string()),
    ]);
    assert_eq!(resources(&index), json!([]));
}

#[test]
fn links_imported_json_and_resolves_file_relative_javascript_globs() {
    let index = seam_case(&[
      ("src/main.ts",
        "import config from \"../config.json\";\nconst plugins = import.meta.glob(\"./plugins/*.ts\");".to_string()),
      ("config.json", "{}".to_string()),
      ("src/plugins/a.ts", "export const a = 1".to_string()),
      ("src/plugins/nested/b.ts", "export const b = 1".to_string()),
    ]);
    some_contain(
        &index,
        json!(
          [
            { "kind": "loads", "files": ["config.json"] },
            {
              "kind": "discovers",
              "pattern": "src/plugins/*.ts",
              "files": ["src/plugins/a.ts"],
            },
          ]
        ),
    );
}

#[test]
fn marks_dynamic_fallback_paths_as_inferred_and_respects_glob_cwd() {
    let index = seam_case(&[
      ("main.ts",
        "loadConfig(process.argv[2] ?? new URL(\"./config.json\", import.meta.url));\nglob(\"*.ts\", { cwd: \"plugins\" });".to_string()),
      ("config.json", "{}".to_string()),
      ("plugins/a.ts", "export const a = 1".to_string()),
      ("other.ts", "export const other = 1".to_string()),
    ]);
    some_contain(
        &index,
        json!(
          [
            { "resolution": "inferred", "files": ["config.json"] },
            { "pattern": "plugins/*.ts", "files": ["plugins/a.ts"] },
          ]
        ),
    );
}

#[test]
fn matches_root_globs_without_accidentally_including_nested_files() {
    let index = seam_case(&[
        ("loader.py", r#"list(Path(".").glob("*.py"))"#.to_string()),
        ("root.py", "x = 1".to_string()),
        ("nested/child.py", "x = 1".to_string()),
    ]);
    assert_eq!(index.resources[0].files, ["loader.py", "root.py"]);
}

#[test]
fn does_not_treat_type_only_json_imports_as_runtime_loads() {
    let index = seam_case(&[
        (
            "src/types.ts",
            r#"import type config from "../config.json";"#.to_string(),
        ),
        ("config.json", "{}".to_string()),
    ]);
    assert_eq!(resources(&index), json!([]));
}

#[test]
fn ignores_absolute_targets_composed_with_relative_base_paths() {
    let index = seam_case(&[
      ("src/loader.ts", r#"readFile(path.resolve("src", "/outside.json"));"#.to_string()),
      ("loader.py",
        "(Path(\"src\") / \"/outside.json\").read_text()\nPath(\"src\").joinpath(\"/outside.json\").read_text()\nopen(os.path.join(\"src\", \"/outside.json\"))".to_string()),
      ("src/outside.json", "{}".to_string()),
    ]);
    assert_eq!(resources(&index), json!([]));
}

#[test]
fn does_not_invent_precedence_or_plugin_activation() {
    let index = seam_case(&[
        (
            "main.ts",
            r#"readFile("defaults.json"); readFile("production.json");"#.to_string(),
        ),
        ("defaults.json", "{}".to_string()),
        ("production.json", "{}".to_string()),
    ]);
    assert_eq!(
        index
            .resources
            .iter()
            .map(|resource| resource.kind.as_str())
            .collect::<Vec<_>>(),
        ["loads", "loads"]
    );
    assert!(resources(&index)
        .as_array()
        .expect("a list")
        .iter()
        .all(|resource| resource.get("active").is_none()));
}
