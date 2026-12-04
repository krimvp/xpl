//! Port of `packages/cli/test/health.test.ts`. The index is built by the TypeScript CLI until `xpl index`
//! is ported ([`common::index_dir`]); `xpl health` runs in Rust.

mod common;

use std::sync::LazyLock;

use common::{index_dir, indexed_copy, lines, make_temp_dir_named, write_file, xpl, xpl_json};
use serde_json::{json, Value};

/// Put together from pieces, so this file holds no string a scanner takes for a real key.
static AWS: LazyLock<String> = LazyLock::new(|| ["AKIA", "Q3EGT5RL7NB2XW4Y"].join(""));
static PASSWORD: LazyLock<String> = LazyLock::new(|| ["Wq9", "zR4tLp2x!"].join(""));

static DIR: LazyLock<String> = LazyLock::new(|| {
    let dir = make_temp_dir_named("xpl-health-");
    write_file(
        &dir,
        "src/index.ts",
        "import { push } from \"./queue\";\npush();\n",
    );
    write_file(&dir, "src/queue.ts", "export function push(): void {}\n");
    write_file(
        &dir,
        "src/orphan.ts",
        &format!(
            "export const region = \"eu\";\nexport const key = \"{}\";\n",
            *AWS
        ),
    );
    write_file(
        &dir,
        ".env",
        &format!("PORT=3000\nDB_PASSWORD={}\n", *PASSWORD),
    );
    index_dir(&dir);
    dir
});

// ─── xpl health ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn prints_findings_by_severity_with_file_line_masked_hint_why_and_fix_and_exits_0() {
    let result = xpl(&DIR, &["health"]);
    assert_eq!(result.code, 0, "{}", result.err);
    assert_eq!(
        lines(&result.out),
        [
            "Health of 4 files: a quick check, not a security audit.",
            "2 high, 0 medium, 1 low",
            "",
            "High (2)",
            "  .env:2           Committed .env file with secrets",
            "    Why: .env files hold local settings and secrets, and are meant to stay on one machine. This one is in the project's files, so its values are shared with everyone who gets the code.",
            "    Fix: Add .env files to .gitignore, remove this one from the repository, change the secrets in it, and commit a .env.example with empty values instead.",
            "  src/orphan.ts:2  AWS access key (AKIA…)",
            "    Why: A key written into the code works for anyone who can read the code or its history, and code gets copied, shared and published.",
            "    Fix: Revoke the key and make a new one, then read it from an environment variable or a secret store, never from the code.",
            "",
            "Low (1)",
            "  src/orphan.ts:1  Possibly unused file",
            "    Why: Nothing else in the project refers to this file or names its path, so it may be left over. This is a guess from the index: code loaded through an alias, a pattern, a framework or from outside the project is not seen.",
            "    Fix: Check whether anything still uses it, and delete it if nothing does.",
        ]
    );
}

#[test]
fn json_gives_the_same_findings_in_the_ok_envelope() {
    let result = xpl_json(&DIR, &["health"]);
    assert_eq!(result.code, 0);
    let json = result.json;
    assert_eq!(json["ok"], true);
    assert_eq!(json["note"], "a quick check, not a security audit");
    assert_eq!(json["counts"], json!({ "high": 2, "medium": 0, "low": 1 }));
    let findings: Vec<Value> = json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            json!([
                f["check"],
                f["severity"],
                format!("{}:{}", f["file"].as_str().unwrap_or_default(), f["line"]),
                f.get("hint").cloned().unwrap_or(Value::Null),
            ])
        })
        .collect();
    assert_eq!(
        findings,
        [
            json!(["env-file", "high", ".env:2", null]),
            json!(["secret", "high", "src/orphan.ts:2", "AKIA…"]),
            json!(["unused-file", "low", "src/orphan.ts:1", null]),
        ]
    );
}

#[test]
fn never_prints_a_secret_value() {
    for result in [xpl(&DIR, &["health"]), xpl(&DIR, &["health", "--json"])] {
        assert!(result.out.contains("AKIA…"));
        for value in [&*AWS, &*PASSWORD] {
            assert!(!result.out.contains(value.as_str()));
            assert!(!result.err.contains(value.as_str()));
        }
    }
}

/// `json.findings.map((f) => `${f.check} ${f.file}`)`.
fn checks(json: &Value) -> Vec<String> {
    json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            format!(
                "{} {}",
                f["check"].as_str().unwrap_or_default(),
                f["file"].as_str().unwrap_or_default()
            )
        })
        .collect()
}

// ─── xpl health on Rust ─────────────────────────────────────────────────────────────────────────

#[test]
fn counts_mod_declarations_and_crate_imports_as_uses_so_no_used_module_reads_as_unused() {
    let dir = make_temp_dir_named("xpl-health-rs-");
    write_file(
        &dir,
        "Cargo.toml",
        "[package]\nname = \"job-runner\"\nversion = \"0.1.0\"\n",
    );
    write_file(&dir, "src/lib.rs", "pub mod config;\npub mod runner;\n");
    write_file(
        &dir,
        "src/main.rs",
        "use job_runner::runner::Runner;\n\nfn main() {}\n",
    );
    // config.rs is reached only through `pub mod config;` in lib.rs
    write_file(&dir, "src/runner.rs", "pub struct Runner;\n");
    write_file(&dir, "src/config.rs", "pub struct Settings;\n");
    write_file(&dir, "src/orphan.rs", "pub struct Left;\n");
    index_dir(&dir);
    let result = xpl_json(&dir, &["health"]);
    assert_eq!(result.code, 0);
    assert_eq!(checks(&result.json), ["unused-file src/orphan.rs"]);
    assert_eq!(result.json["notes"], json!([]));
}

// ─── xpl health on Java ─────────────────────────────────────────────────────────────────────────

#[test]
fn does_not_call_main_java_the_program_s_entry_point_unused() {
    let dir = indexed_copy("java-jobrunner");
    let result = xpl_json(&dir, &["health"]);
    assert_eq!(result.code, 0);
    assert!(checks(&result.json).is_empty());
    assert_eq!(result.json["notes"], json!([]));
}
