//! Port of `packages/core/test/health.test.ts` (all 16 tests), and the comparison with TypeScript: the whole
//! report of every real index (`tests/golden/<name>.health.json`, and `tests/golden/outside/` for the
//! repositories `regenerate.sh` indexes on this machine), and made-up lines for the secret patterns
//! (`tests/golden/health.cases.json`).

mod common;

use std::time::Instant;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    health_check, AnalysisReport, FileLanguage, HealthFinding, HealthReport, IndexModel,
    ReferenceKind,
};

/// Secret-shaped test values are put together from pieces, so this file does not itself hold a string that
/// a scanner (ours, or a host's push protection) would take for a real key.
fn k(parts: &[&str]) -> String {
    parts.concat()
}
fn aws() -> String {
    k(&["AKIA", "Q3EGT5RL7NB2XW4Y"])
}
fn stripe_live() -> String {
    k(&["sk_", "live_", "4eC39HqLyjWDarjtT1zdp7dc"])
}
fn stripe_test() -> String {
    k(&["sk_", "test_", "9xT2mQ7vLp4RzW8nK3bJ6hYd"])
}
fn github() -> String {
    k(&["ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8"])
}
fn slack() -> String {
    k(&["xox", "b-", "1234567890-0987654321-AbCdEfGhIjKlMnOp"])
}
fn google() -> String {
    k(&["AIza", "SyD3x8Q2mN7vL5pR1tW9zK4bJ6hYcF0gE2a"])
}
fn sk_dash() -> String {
    k(&["sk-", "proj-", "Zq8Lm3Np7Rt2Vx6Bc9Df4Gh1Jk5Mn0Pq"])
}
fn jwt() -> String {
    k(&[
        "eyJhbGciOiJIUzI1NiJ9",
        ".",
        "eyJzdWIiOiIxMjM0NTY3ODkwIn0",
        ".",
        "dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
    ])
}
fn password() -> String {
    k(&["Wq9", "zR4tLp2x!"])
}
fn url_password() -> String {
    k(&["Wq9", "zR4tLp2x"])
}
fn pem() -> String {
    k(&["-----BEGIN RSA ", "PRIVATE KEY-----"])
}
fn values() -> Vec<String> {
    vec![
        aws(),
        stripe_live(),
        stripe_test(),
        github(),
        slack(),
        google(),
        sk_dash(),
        jwt(),
        password(),
    ]
}

fn check(files: Vec<FileDecl>, refs: Vec<RefDecl>, symbols: Vec<SymbolDecl>) -> HealthReport {
    let world = make_world(WorldDecl {
        files,
        refs,
        symbols,
        ..Default::default()
    });
    let texts = world_texts(&world);
    health_check(&world.model, &texts)
}

fn check_files(files: Vec<FileDecl>) -> HealthReport {
    check(files, Vec::new(), Vec::new())
}

/// The fields a reader acts on, without the prose.
fn brief<'a>(findings: impl IntoIterator<Item = &'a HealthFinding>) -> Value {
    Value::Array(
        findings
            .into_iter()
            .map(|f| {
                let mut entry = json!({
                    "check": f.check,
                    "severity": f.severity,
                    "at": format!("{}:{}", f.file, f.line),
                    "title": f.title,
                });
                if let Some(hint) = &f.hint {
                    entry["hint"] = json!(hint);
                }
                if f.heuristic.is_some() {
                    entry["heuristic"] = json!(true);
                }
                entry
            })
            .collect(),
    )
}

/// Only the secret checks: a world's other files are entry points, so nothing reads as unused.
fn secret_findings(report: &HealthReport) -> Value {
    brief(
        report
            .findings
            .iter()
            .filter(|f| f.check.as_str() != "unused-file"),
    )
}

fn checks_and_files(report: &HealthReport) -> Vec<String> {
    report
        .findings
        .iter()
        .map(|f| format!("{} {}", f.check, f.file))
        .collect()
}

fn run_symbols(paths: &[&str]) -> Vec<SymbolDecl> {
    paths
        .iter()
        .map(|path| sym(&format!("{path}#run"), 2, 3))
        .collect()
}

// ─── healthCheck: secrets written into code ─────────────────────────────────────────────────────

fn config() -> String {
    [
        format!(r#"const aws = "{}";"#, aws()),
        format!(r#"stripe.setKey("{}");"#, stripe_live()),
        format!(r#"const testKey = "{}";"#, stripe_test()),
        format!(r#"const gh = "{}";"#, github()),
        format!(r#"const slack = "{}";"#, slack()),
        format!(r#"const maps = "{}";"#, google()),
        format!(r#"const ai = "{}";"#, sk_dash()),
        format!(r#"const session = "{}";"#, jwt()),
        format!(r#"const dbPassword = "{}";"#, password()),
        format!(
            r#"const url = "postgres://app:{}@db.internal:5432/app";"#,
            url_password()
        ),
        pem(),
        format!(
            r#"const cache = "redis://:{}@cache.internal:6379/0";"#,
            url_password()
        ),
    ]
    .join("\n")
}

#[test]
fn finds_each_key_shape_and_secret_assignment_at_its_line_with_a_masked_hint_and_never_the_value() {
    let report = check_files(vec![file("src/index.ts").text(&config())]);
    assert_eq!(
        secret_findings(&report),
        json!([
            {
                "check": "secret",
                "severity": "high",
                "at": "src/index.ts:1",
                "title": "AWS access key",
                "hint": "AKIA…",
            },
            {
                "check": "secret",
                "severity": "high",
                "at": "src/index.ts:2",
                "title": "Stripe live secret key",
                "hint": "sk_l…",
            },
            {
                "check": "secret",
                "severity": "high",
                "at": "src/index.ts:4",
                "title": "GitHub token",
                "hint": "ghp_…",
            },
            {
                "check": "secret",
                "severity": "high",
                "at": "src/index.ts:5",
                "title": "Slack token",
                "hint": "xoxb…",
            },
            {
                "check": "secret",
                "severity": "high",
                "at": "src/index.ts:6",
                "title": "Google API key",
                "hint": "AIza…",
            },
            {
                "check": "secret",
                "severity": "high",
                "at": "src/index.ts:7",
                "title": "Secret API key (sk-…)",
                "hint": "sk-p…",
            },
            { "check": "secret", "severity": "high", "at": "src/index.ts:11", "title": "Private key" },
            {
                "check": "secret",
                "severity": "medium",
                "at": "src/index.ts:3",
                "title": "Stripe test secret key",
                "hint": "sk_t…",
            },
            {
                "check": "secret",
                "severity": "medium",
                "at": "src/index.ts:8",
                "title": "JSON web token",
                "hint": "eyJh…",
            },
            {
                "check": "secret",
                "severity": "medium",
                "at": "src/index.ts:9",
                "title": "Hardcoded secret in dbPassword",
                "hint": "Wq9…",
            },
            {
                "check": "secret",
                "severity": "medium",
                "at": "src/index.ts:10",
                "title": "Password in a connection URL",
                "hint": "Wq…",
            },
            {
                "check": "secret",
                "severity": "medium",
                "at": "src/index.ts:12",
                "title": "Password in a connection URL",
                "hint": "Wq…",
            },
        ])
    );
    assert_eq!(
        stored(&report.counts),
        json!({ "high": 7, "medium": 5, "low": 0 })
    );
    // No field of any finding carries a value, only the hint.
    let json = stored(&report).to_string();
    for value in values().into_iter().chain([url_password()]) {
        assert!(!json.contains(&value));
    }
}

#[test]
fn skips_placeholders_environment_lookups_labels_and_short_values() {
    let text = [
        r#"const apiKey = "changeme";"#.to_string(),
        r#"const API_KEY = "<your key>";"#.to_string(),
        "const token = process.env.API_TOKEN;".to_string(),
        r#"password = os.environ["DB_PASSWORD"]"#.to_string(),
        r#"const secret = "xxxxxxxxxxxxxxxx";"#.to_string(),
        r#"const clientSecret = "your-client-secret-here";"#.to_string(),
        r#"const token = "password_reset";"#.to_string(),
        r#"const password = "hunter2";"#.to_string(),
        r#"const password = "Please enter a password";"#.to_string(),
        format!(r#"const tokenizer = "{}";"#, password()),
        r#"export const STORAGE_TOKEN = "app.session.token.v2";"#.to_string(),
        r#"export const REFRESH_TOKEN = "refresh-token-v2";"#.to_string(),
        format!(
            r#"const apiKey = "{}";"#,
            k(&["sk-", "placeholder-xxxxxxxxxxxxxxxx"])
        ),
        r#"const url = "postgres://user:password@localhost/db";"#.to_string(),
        format!(r#"const aws = "{}";"#, k(&["AKIA", "IOSFODNN7EXAMPLE"])),
        format!(r#"if (password === "{}") return;"#, password()),
        format!(r#"const password = "{}";"#, password()),
    ]
    .join("\n");
    // Only the last line, the one real password, is reported.
    assert_eq!(
        secret_findings(&check_files(vec![file("src/index.ts").text(&text)])),
        json!([
            {
                "check": "secret",
                "severity": "medium",
                "at": "src/index.ts:17",
                "title": "Hardcoded secret in password",
                "hint": "Wq9…",
            },
        ])
    );
}

#[test]
fn checks_key_shapes_in_tests_docs_and_fixtures_one_step_lower_and_skips_the_guesswork_there() {
    let text = [
        format!(r#"const aws = "{}";"#, aws()),
        format!(r#"const password = "{}";"#, password()),
    ]
    .join("\n");
    let report = check_files(vec![
        file("src/worker.test.ts").text(&text),
        file("docs/setup.md")
            .text(&text)
            .language(FileLanguage::Text),
        file("fixtures/app/main.py")
            .text(&text)
            .language(FileLanguage::Python),
    ]);
    assert_eq!(
        secret_findings(&report),
        json!([
            {
                "check": "secret",
                "severity": "medium",
                "at": "docs/setup.md:1",
                "title": "AWS access key in test or example code",
                "hint": "AKIA…",
            },
            {
                "check": "secret",
                "severity": "medium",
                "at": "fixtures/app/main.py:1",
                "title": "AWS access key in test or example code",
                "hint": "AKIA…",
            },
            {
                "check": "secret",
                "severity": "medium",
                "at": "src/worker.test.ts:1",
                "title": "AWS access key in test or example code",
                "hint": "AKIA…",
            },
        ])
    );
}

#[test]
fn reads_unquoted_values_in_config_files() {
    let report = check_files(vec![file("config/app.yaml")
        .text(&format!("db:\n  password: {}\n  user: app", password()))
        .language(FileLanguage::Yaml)]);
    assert_eq!(
        secret_findings(&report),
        json!([
            {
                "check": "secret",
                "severity": "medium",
                "at": "config/app.yaml:2",
                "title": "Hardcoded secret in password",
                "hint": "Wq9…",
            },
        ])
    );
}

#[test]
fn scans_a_100_000_character_line_in_linear_time_and_still_finds_the_secret_at_its_end() {
    // Generated and minified files hold such lines (vite's playground has an SVG with an 80,000-letter
    // run). The name, scheme and value patterns once restarted at every letter of a run: quadratic, seconds
    // per line. Linear, the whole check takes milliseconds; the bound is generous.
    let run = 100_000;
    let files = vec![
        file("assets/big.svg")
            .text(&format!("{} password: {}", "x".repeat(run), password()))
            .language(FileLanguage::Text),
        file("src/dotted.ts").text(&format!(
            r#"{} token = "{}";"#,
            "a.".repeat(run / 2),
            password()
        )),
        file("src/dashed.ts").text(&format!(
            r#"{} secret = "{}";"#,
            "ab-".repeat(run / 3),
            password()
        )),
    ];
    // the world is built outside the clock: hashing three files is not what the test is about
    let world = make_world(WorldDecl {
        files,
        ..Default::default()
    });
    let start = Instant::now();
    let report = health_check(&world.model, &world_texts(&world));
    assert!(start.elapsed().as_millis() < 1000);
    let found: Vec<String> = report
        .findings
        .iter()
        .filter(|f| f.check.as_str() != "unused-file")
        .map(|f| format!("{}:{} {}", f.file, f.line, f.title))
        .collect();
    assert_eq!(
        found,
        [
            "assets/big.svg:1 Hardcoded secret in password",
            "src/dashed.ts:1 Hardcoded secret in secret",
            "src/dotted.ts:1 Hardcoded secret in token",
        ]
    );
}

// ─── healthCheck: .env files and browser variables ──────────────────────────────────────────────

#[test]
fn reports_a_committed_env_file_once_at_its_first_secret_and_a_secret_in_a_browser_variable() {
    let env = [
        "# local settings".to_string(),
        "PORT=3000".to_string(),
        format!("DATABASE_PASSWORD={}", password()),
        format!("NEXT_PUBLIC_STRIPE_SECRET={}", stripe_live()),
        format!("VITE_MAPS_KEY={}", google()),
        "NEXT_PUBLIC_SITE_URL=https://example.com".to_string(),
    ]
    .join("\n");
    let report = check_files(vec![file(".env").text(&env).language(FileLanguage::Text)]);
    assert_eq!(
        secret_findings(&report),
        json!([
            {
                "check": "env-file",
                "severity": "high",
                "at": ".env:3",
                "title": "Committed .env file with secrets",
            },
            {
                "check": "browser-secret",
                "severity": "high",
                "at": ".env:4",
                "title": "Secret in browser variable NEXT_PUBLIC_STRIPE_SECRET",
                "hint": "sk_l…",
            },
        ])
    );
    assert!(!stored(&report).to_string().contains(&password()));
}

#[test]
fn flags_a_browser_variable_named_like_a_secret_in_code_and_leaves_public_keys_alone() {
    let text = [
        format!(r#"  REACT_APP_PRIVATE_TOKEN: "{}","#, password()),
        format!(r#"  VITE_API_KEY: "{}","#, google()),
        format!(r#"  PUBLIC_ANON_KEY: "{}","#, jwt()),
    ]
    .join("\n");
    assert_eq!(
        secret_findings(&check_files(vec![file("src/index.ts").text(&text)])),
        json!([
            {
                "check": "browser-secret",
                "severity": "high",
                "at": "src/index.ts:1",
                "title": "Secret in browser variable REACT_APP_PRIVATE_TOKEN",
                "hint": "Wq9…",
            },
        ])
    );
}

#[test]
fn calls_a_env_file_of_settings_and_public_browser_keys_medium_and_skips_example_files() {
    let report = check_files(vec![
        file("app/.env.local")
            .text(&format!("PORT=3000\nPUBLIC_ANON_KEY={}", jwt()))
            .language(FileLanguage::Text),
        file(".env.example")
            .text(&format!("API_KEY={}", password()))
            .language(FileLanguage::Text),
        file(".env.production")
            .text("API_KEY=\n# none yet")
            .language(FileLanguage::Text),
    ]);
    assert_eq!(
        secret_findings(&report),
        json!([
            {
                "check": "env-file",
                "severity": "medium",
                "at": "app/.env.local:1",
                "title": "Committed .env file",
            },
        ])
    );
}

// ─── healthCheck: large and possibly unused files ───────────────────────────────────────────────

#[test]
fn flags_code_files_over_1_000_lines_not_config() {
    let report = check_files(vec![
        file("src/index.ts").lines(1001),
        file("src/main.ts").lines(1000),
        file("data/big.yaml")
            .lines(5000)
            .language(FileLanguage::Yaml),
    ]);
    assert_eq!(
        brief(&report.findings),
        json!([
            {
                "check": "large-file",
                "severity": "low",
                "at": "src/index.ts:1",
                "title": "Very large file (1001 lines)",
            },
        ])
    );
}

#[test]
fn calls_a_code_file_nothing_else_references_possibly_unused_unless_it_is_an_entry_point_test_or_config(
) {
    let paths = [
        "src/main.ts",
        "src/queue.ts",
        "src/orphan.ts",
        "src/self.ts",
        "src/queue.test.ts",
        "scripts/release.ts",
        "vite.config.ts",
        "vite.config-ssr.js",
        "src/types.d.ts",
        "src/__tests_dts__/plugin.ts",
    ];
    let mut files: Vec<FileDecl> = paths.iter().map(|path| file(path)).collect();
    files.push(file("src/reexports.ts"));
    files.push(file("README.md").language(FileLanguage::Text));
    let report = check(
        files,
        vec![
            reference("src/main.ts#", "src/queue.ts#", 1).kind(ReferenceKind::Import),
            reference("src/self.ts#", "src/self.ts#run", 1).kind(ReferenceKind::Call),
        ],
        run_symbols(&paths),
    );
    assert_eq!(
        brief(&report.findings),
        json!([
            {
                "check": "unused-file",
                "severity": "low",
                "at": "src/orphan.ts:1",
                "title": "Possibly unused file",
                "heuristic": true,
            },
            {
                "check": "unused-file",
                "severity": "low",
                "at": "src/self.ts:1",
                "title": "Possibly unused file",
                "heuristic": true,
            },
        ])
    );
}

#[test]
fn never_calls_a_file_that_declares_a_programs_entry_point_unused_whatever_its_name() {
    let entries = vec![
        file("src/main/java/app/Launch.java")
            .language(FileLanguage::Java)
            .text("package app;\nclass Launch {\n  public static void main(String[] args) {}\n}"),
        file("src/main/java/app/Tool.java")
            .language(FileLanguage::Java)
            .text("package app;\nclass Tool {\n  static void main() {}\n}"),
        file("jobs/run_jobs.py")
            .language(FileLanguage::Python)
            .text("def run():\n    pass\nif __name__ == \"__main__\":\n    run()"),
        file("tools/tool.go")
            .language(FileLanguage::Go)
            .text("package main\n\nfunc main() {}"),
        file("src/tool.rs")
            .language(FileLanguage::Rust)
            .text("fn helper() {}\n\nfn main() {}"),
    ];
    let lookalikes = vec![
        // a method called main is not a program entry; neither is a Go `main` outside package main
        file("src/plan.ts").text("export function main() {}\n// 2\n// 3"),
        file("lib/plan.go")
            .language(FileLanguage::Go)
            .text("package plan\n\nfunc main() {}"),
    ];
    let files: Vec<FileDecl> = entries.into_iter().chain(lookalikes).collect();
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let symbols = run_symbols(&paths);
    let report = check(
        files,
        vec![reference("src/plan.ts#run", "src/plan.ts#run", 1).kind(ReferenceKind::Call)],
        symbols,
    );
    assert_eq!(
        checks_and_files(&report),
        ["unused-file lib/plan.go", "unused-file src/plan.ts"]
    );
}

#[test]
fn judges_a_go_file_with_its_package_a_file_nothing_names_is_used_when_its_package_is() {
    let go = |path: &str, text: &str| file(path).language(FileLanguage::Go).text(text);
    let files = vec![
        go("cmd/app/main.go", "package main\n\nfunc main() {}"),
        go("lib/lib.go", "package lib\n\nfunc Run() {}"),
        // a build-tagged variant: its symbols are named by no other file, but it compiles into lib
        go("lib/lib_windows.go", "package lib\n\nfunc init() {}"),
        // a package no file refers to: both its files are reported
        go("dead/dead.go", "package dead\n\nfunc Run() {}"),
        go("dead/extra.go", "package dead\n\nfunc help() {}"),
    ];
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let symbols = run_symbols(&paths);
    let report = check(
        files,
        vec![reference("cmd/app/main.go#run", "lib/lib.go#run", 3).kind(ReferenceKind::Call)],
        symbols,
    );
    assert_eq!(
        checks_and_files(&report),
        ["unused-file dead/dead.go", "unused-file dead/extra.go"]
    );
}

#[test]
fn counts_a_file_that_another_file_names_by_its_path_as_used_html_package_json_a_worker_url() {
    let code = |path: &str| file(path).text("export function run() {}\n// 2\n// 3");
    let files = vec![
        file("web/index.html")
            .language(FileLanguage::Text)
            .text(r#"<script type="module" src="/src/entry.ts"></script>"#),
        file("web/package.json")
            .language(FileLanguage::Json)
            .text(r#"{ "exports": { ".": "./src/api.ts" }, "scripts": { "seed": "node tools/seed.js" } }"#),
        file("web/src/main.ts").text(
            "new Worker(new URL(\"./worker.ts\", import.meta.url));\nconst stale = 1;",
        ),
        // a config names an entry without its extension; a test names one from the project's folder
        file("web/vite.config.ts").text(r#"export default { ssr: { entry: "/src/render" } };"#),
        file("web/test/serve.ts").text(r#"build({ ssr: "src/server-entry.ts" });"#),
        code("web/src/entry.ts"),
        code("web/src/api.ts"),
        code("web/tools/seed.js"),
        code("web/src/worker.ts"),
        code("web/src/render.ts"),
        code("web/src/server-entry.ts"),
        // named in prose, by a bare word, or by a `./` path that leads elsewhere: still unused
        file("web/README.md")
            .language(FileLanguage::Text)
            .text("See `src/stale.ts` and ./src/orphan.ts."),
        file("web/lib/loader.ts").text("load(\"./src/orphan.ts\");\n// 2\n// 3"),
        code("web/src/stale.ts"),
        code("web/src/orphan.ts"),
    ];
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let symbols = run_symbols(&paths);
    let report = check(
        files,
        vec![reference("web/src/main.ts#", "web/lib/loader.ts#run", 1).kind(ReferenceKind::Import)],
        symbols,
    );
    assert_eq!(
        checks_and_files(&report),
        [
            "unused-file web/src/orphan.ts",
            "unused-file web/src/stale.ts"
        ]
    );
}

#[test]
fn cannot_tell_and_says_so_for_a_file_whose_languages_analysis_does_not_follow_imports() {
    let world = make_world(WorldDecl {
        files: vec![
            file("src/runner.rs").language(FileLanguage::Rust),
            file("src/queue.rs").language(FileLanguage::Rust),
            file("src/orphan.ts"),
        ],
        refs: vec![reference("src/runner.rs#run", "src/queue.rs#push", 2).kind(ReferenceKind::Call)],
        symbols: vec![
            sym("src/runner.rs#run", 2, 3),
            sym("src/queue.rs#push", 2, 3),
            sym("src/orphan.ts#run", 2, 3),
        ],
        ..Default::default()
    });
    let analysis: Vec<AnalysisReport> = serde_json::from_value(json!([
        {
            "provider": "rust-tags",
            "capabilities": { "call": "partial" },
            "files": ["src/runner.rs", "src/queue.rs"],
            "results": [
                {
                    "capabilities": ["call"],
                    "status": "partial",
                    "analyzedFiles": ["src/runner.rs", "src/queue.rs"],
                    "limitations": [],
                },
                { "capabilities": ["import"], "status": "unsupported", "analyzedFiles": [], "limitations": [] },
            ],
        },
        {
            "provider": "typescript",
            "capabilities": { "import": "partial" },
            "files": ["src/orphan.ts"],
            "results": [
                {
                    "capabilities": ["call", "import"],
                    "status": "partial",
                    "analyzedFiles": ["src/orphan.ts"],
                    "limitations": [],
                },
            ],
        },
    ]))
    .expect("analysis reports");
    let mut index = world.index.clone();
    index.analysis = Some(analysis.into_iter().map(Into::into).collect());
    let report = health_check(&IndexModel::new(index), &world_texts(&world));
    assert_eq!(
        brief(&report.findings),
        json!([
            {
                "check": "unused-file",
                "severity": "low",
                "at": "src/orphan.ts:1",
                "title": "Possibly unused file",
                "heuristic": true,
            },
        ])
    );
    assert_eq!(
        report.notes,
        ["rust: the index does not follow imports, so xpl cannot tell whether 1 file is unused."]
    );
}

#[test]
fn skips_the_unused_check_with_a_note_when_the_index_has_no_references() {
    let report = check(
        vec![file("src/orphan.ts")],
        Vec::new(),
        vec![sym("src/orphan.ts#run", 2, 3)],
    );
    assert!(report.findings.is_empty());
    assert_eq!(
        report.notes,
        ["the index has no references, so xpl did not check for unused files"]
    );
}

// ─── healthCheck: the report ────────────────────────────────────────────────────────────────────

#[test]
fn orders_findings_by_severity_then_file_and_line_and_counts_the_files_it_read() {
    let report = check(
        vec![
            file("src/main.ts").text(&text_with(
                1200,
                &[(7, &format!(r#"const k = "{}";"#, stripe_test()))],
            )),
            file("src/a.ts").text(&format!(r#"const k = "{}";"#, aws())),
        ],
        vec![reference("src/main.ts#", "src/a.ts#", 1).kind(ReferenceKind::Import)],
        Vec::new(),
    );
    let order: Vec<String> = report
        .findings
        .iter()
        .map(|f| format!("{} {}:{} {}", f.severity, f.file, f.line, f.check))
        .collect();
    assert_eq!(
        order,
        [
            "high src/a.ts:1 secret",
            "medium src/main.ts:7 secret",
            "low src/main.ts:1 large-file",
        ]
    );
    assert_eq!(report.files, 2);
}

// ─── The comparison with TypeScript ─────────────────────────────────────────────────────────────

/// A finding as golden.mts writes it for a made-up line: without its place, with a hash for its prose.
fn brief_finding(f: &HealthFinding) -> Value {
    let prose = xpl_core::hash_text(&format!("{}\n{}", f.explanation, f.fix));
    json!([
        f.check,
        f.severity,
        f.title,
        f.hint,
        f.heuristic,
        prose[prose.len() - 8..],
    ])
}

/// The pieces of a made-up line, joined: no golden file holds a whole key.
fn joined(pieces: &Value) -> String {
    strings(pieces).concat()
}

#[test]
fn finds_in_made_up_lines_what_typescript_finds() {
    let files = golden_list("health.cases.json", "files");
    let lines = golden_list("health.cases.json", "lines");
    let text = lines
        .iter()
        .map(|line| joined(&line[0]))
        .collect::<Vec<_>>()
        .join("\n");
    let languages: Vec<FileLanguage> = files
        .iter()
        .map(|entry| serde_json::from_value(entry[1].clone()).expect("a language"))
        .collect();
    let world = make_world(WorldDecl {
        files: files
            .iter()
            .zip(&languages)
            .map(|(entry, language)| {
                file(entry[0].as_str().expect("a path"))
                    .language(*language)
                    .text(&text)
            })
            .collect(),
        ..Default::default()
    });
    let report = health_check(&world.model, &world_texts(&world));
    // per line and file, in the order of the report
    let mut found: Vec<Vec<Vec<Value>>> = vec![vec![Vec::new(); files.len()]; lines.len()];
    for finding in &report.findings {
        let at = files
            .iter()
            .position(|entry| entry[0] == finding.file.as_str())
            .expect("a file of the world");
        found[finding.line as usize - 1][at].push(brief_finding(finding));
    }
    let mut differences = Differences::default();
    for (n, line) in lines.iter().enumerate() {
        for (at, entry) in files.iter().enumerate() {
            differences.same_text(
                || format!("line {} in {}: {:?}", n + 1, entry[0], joined(&line[0])),
                &json!(found[n][at]),
                &line[1][at],
            );
        }
    }
    differences.same_text(
        || "the counts, the files read and the notes".to_string(),
        &json!({ "counts": report.counts, "files": report.files, "notes": report.notes }),
        &golden_list("health.cases.json", "summary")[0],
    );
    differences.finish();
}

#[test]
fn finds_in_made_up_env_files_what_typescript_finds() {
    let envs = golden_list("health.cases.json", "envs");
    let world = make_world(WorldDecl {
        files: envs
            .iter()
            .map(|env| {
                let lines: Vec<String> = env[1]
                    .as_array()
                    .expect("lines")
                    .iter()
                    .map(joined)
                    .collect();
                file(env[0].as_str().expect("a path"))
                    .language(FileLanguage::Text)
                    .text(&lines.join("\n"))
            })
            .collect(),
        ..Default::default()
    });
    let report = health_check(&world.model, &world_texts(&world));
    let mut differences = Differences::default();
    for env in &envs {
        let found: Vec<Value> = report
            .findings
            .iter()
            .filter(|finding| env[0] == finding.file.as_str())
            .map(|finding| {
                let mut entry = vec![json!(finding.line)];
                entry.extend(brief_finding(finding).as_array().expect("a list").clone());
                Value::Array(entry)
            })
            .collect();
        differences.same_text(|| format!("{}: {}", env[0], env[1]), &json!(found), &env[2]);
    }
    differences.finish();
}

#[test]
fn reports_about_small_worlds_what_typescript_reports() {
    let mut differences = Differences::default();
    for (n, world) in golden_list("health.cases.json", "worlds")
        .iter()
        .enumerate()
    {
        let model = model_of(&world[0]);
        let texts = xpl_core::TextCache::new(|file| world[1].get(file).map(joined));
        differences.same_text(
            || format!("world {n}"),
            &stored(&health_check(&model, &texts)),
            &world[2],
        );
    }
    differences.finish();
}

/// One report per finding, so that a difference names the finding and not the whole report.
fn same_report(differences: &mut Differences, what: &str, actual: &HealthReport, expected: &Value) {
    let actual = stored(actual);
    let (ours, theirs) = (
        actual["findings"].as_array().expect("findings"),
        expected["findings"].as_array().expect("findings"),
    );
    let none = Value::Null;
    for n in 0..ours.len().max(theirs.len()) {
        differences.same_text(
            || format!("{what}: finding {n}"),
            ours.get(n).unwrap_or(&none),
            theirs.get(n).unwrap_or(&none),
        );
    }
    for part in ["counts", "files", "notes"] {
        differences.same_text(|| format!("{what}: {part}"), &actual[part], &expected[part]);
    }
    let keys = |report: &Value| -> Vec<String> {
        report
            .as_object()
            .expect("a report")
            .keys()
            .cloned()
            .collect()
    };
    assert_eq!(
        keys(&actual),
        keys(expected),
        "{what}: the keys of the report"
    );
}

/// The reports golden.mts wrote for one index: with the texts, without them, and for the variants of the
/// index `xpl health` can meet (pruned, without references, without recorded analysis).
fn same_reports(
    differences: &mut Differences,
    name: &str,
    index: &xpl_core::SymbolIndex,
    read: &dyn Fn(&str) -> Option<String>,
    answers: &Value,
) {
    let texts = xpl_core::TextCache::new(read);
    let none = xpl_core::TextCache::new(|_| None);
    let check = |index: xpl_core::SymbolIndex, texts: &xpl_core::TextCache<'_>| {
        health_check(&IndexModel::new(index), texts)
    };
    let variants: [(&str, HealthReport); 5] = [
        ("report", check(index.clone(), &texts)),
        ("none", check(index.clone(), &none)),
        (
            "pruned",
            check(
                xpl_core::SymbolIndex {
                    pruned: Some(xpl_core::PrunedCounts {
                        files: 1,
                        symbols: 2,
                        refs: 3,
                    }),
                    ..index.clone()
                },
                &texts,
            ),
        ),
        (
            "norefs",
            check(
                xpl_core::SymbolIndex {
                    refs: Vec::new(),
                    ..index.clone()
                },
                &texts,
            ),
        ),
        (
            "legacy",
            check(
                xpl_core::SymbolIndex {
                    analysis: None,
                    ..index.clone()
                },
                &texts,
            ),
        ),
    ];
    for (variant, report) in &variants {
        same_report(
            differences,
            &format!("{name}, {variant}"),
            report,
            &answers[*variant][0],
        );
    }
}

#[test]
fn reports_about_the_real_indexes_what_typescript_reports() {
    let mut differences = Differences::default();
    let mut seen = 0;
    for source in golden_sources() {
        let path = golden_dir().join(format!("{}.health.json", source.name));
        // xpl's own report is there only after `regenerate.sh` ran on this machine
        let Ok(text) = std::fs::read_to_string(&path) else {
            assert_eq!(source.name, "xpl", "{} is committed", path.display());
            continue;
        };
        let answers: Value = serde_json::from_str(&text).expect("a golden file");
        same_reports(
            &mut differences,
            &source.name,
            source.index.index(),
            &|file| source.read("real", file),
            &answers,
        );
        seen += 1;
    }
    assert!(seen >= 7, "the reports of the fixtures are committed");
    differences.finish();
}

/// Other repositories of this machine: `regenerate.sh` indexes them into `tests/golden/outside/`, which git
/// ignores. Nothing is compared where it did not run.
#[test]
fn reports_about_other_repositories_what_typescript_reports() {
    let dir = golden_dir().join("outside");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!(
            "no tests/golden/outside: run tests/golden/regenerate.sh to compare other repositories"
        );
        return;
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".health.json").map(str::to_string))
        .collect();
    names.sort();
    if names.is_empty() {
        return;
    }
    let read = |file: String| -> Value {
        let path = dir.join(file);
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let mut differences = Differences::default();
    for name in names {
        let index: xpl_core::SymbolIndex =
            serde_json::from_value(read(format!("{name}.index.json"))).expect("an index");
        let texts = read(format!("{name}.texts.json"));
        same_reports(
            &mut differences,
            &name,
            &index,
            &|file| text_in(&texts, file),
            &read(format!("{name}.health.json")),
        );
    }
    differences.finish();
}
