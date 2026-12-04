//! Port of `packages/cli/test/setup.test.ts`: `xpl doctor` and `xpl skill`.
//!
//! TypeScript stubs `fetch` to test the update check; Rust has no such seam (PORTING.md, decision 30), so that
//! test is ignored and every other `doctor` test sets `XPL_NO_UPDATE_CHECK=1`, offline as the stub makes
//! TypeScript's. A Rust build installs an `sh` launcher, not the Node one: the tests of the Node launcher are
//! ignored, and the launcher a Rust build installs gets a test of its own.

mod common;

use std::path::Path;

use common::{invoke, make_temp_dir, read_json, write_file, InvokeOptions};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn env(pairs: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_string(), Some((*value).to_string())))
        .collect()
}

/// `report.checks.find((check) => check.id === id)`.
fn check<'a>(report: &'a Value, id: &str) -> Option<&'a Value> {
    report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["id"] == id)
}

fn has_go() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("go").exists()))
}

// ─── setup commands ─────────────────────────────────────────────────────────────────────────────

/// `it.each(...)("reports a $status managed skill with the right recovery")`.
fn reports_a_managed_skill_with_the_right_recovery(
    version: &str,
    status: &str,
    order: &str,
    recovery: &str,
) {
    let root = make_temp_dir();
    let skill = format!("{root}/skill");
    let mut files = serde_json::Map::new();
    for (path, body) in [
        ("SKILL.md", "# Skill\n"),
        ("bin/xpl", "#!/usr/bin/env node\n"),
    ] {
        write_file(&skill, path, body);
        files.insert(
            path.to_string(),
            json!(Sha256::digest(body.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()),
        );
    }
    write_file(
        &skill,
        "xpl-install.json",
        &json!({ "version": version, "cli": "/tmp/xpl.mjs", "files": files }).to_string(),
    );
    let result = invoke(
        &["doctor", "--skill-dir", &skill, "--json"],
        InvokeOptions {
            cwd: Some(root.clone()),
            env: env(&[("XPL_NO_UPDATE_CHECK", "1")]),
            ..InvokeOptions::default()
        },
    );
    let report: Value = serde_json::from_str(&result.out).expect("a report");
    let skill_check = check(&report, "skill").expect("a skill check");
    assert_eq!(skill_check["required"], false);
    assert_eq!(skill_check["status"], status);
    assert_eq!(
        skill_check["detail"],
        format!("skill version {version} {order} CLI 0.3.0")
    );
    let text = skill_check["recovery"].as_str().expect("a recovery");
    assert!(text.contains(recovery), "{text}");
    if status == "mismatch" {
        assert!(!text.contains("xpl skill install"));
    }
}

#[test]
fn reports_a_outdated_managed_skill_with_the_right_recovery() {
    reports_a_managed_skill_with_the_right_recovery("0.1.0", "outdated", "<", "xpl skill install");
}

#[test]
fn reports_a_mismatch_managed_skill_with_the_right_recovery() {
    reports_a_managed_skill_with_the_right_recovery("0.4.0", "mismatch", ">", "CLI version 0.4.0");
}

#[test]
#[ignore = "stubs fetch to answer 0.3.1; Rust has no seam to stub the registry (PORTING.md, decision 30)"]
fn reports_a_newer_registry_version_only_from_doctor_and_honors_the_offline_switch() {}

#[test]
#[ignore = "tests the Node launcher; a Rust build installs an sh launcher (see installs_an_sh_launcher_...)"]
fn the_installed_launcher_gives_the_right_warning_for_skill_0_1_0() {}

#[test]
#[ignore = "tests the Node launcher; a Rust build installs an sh launcher (see installs_an_sh_launcher_...)"]
fn the_installed_launcher_gives_the_right_warning_for_skill_0_3_0() {}

/// Not in the TypeScript: the launcher a Rust build installs runs the CLI it was installed from, with the
/// same arguments and exit code, and says what to do when that CLI is gone.
#[test]
fn installs_an_sh_launcher_that_runs_the_cli_it_was_installed_from() {
    let root = make_temp_dir();
    let skill = format!("{root}/skill");
    let installed = invoke(
        &["skill", "install", "--dir", &skill],
        InvokeOptions::default(),
    );
    assert_eq!(installed.code, 0, "{}", installed.err);
    let launcher = format!("{skill}/bin/xpl");
    let cli = read_json(&skill, "xpl-install.json")["cli"]
        .as_str()
        .expect("the cli")
        .to_string();
    // `invoke` runs the command in this process, so the CLI recorded is the test binary: run the real one
    let real = env!("CARGO_BIN_EXE_xpl");
    let run = |env: &[(&str, &str)]| {
        std::process::Command::new(&launcher)
            .arg("--version")
            .env_remove("XPL_CLI")
            .envs(env.iter().copied())
            .output()
            .expect("the launcher runs")
    };
    let version = run(&[("XPL_CLI", real)]);
    assert_eq!(String::from_utf8_lossy(&version.stdout), "0.3.0\n");
    assert!(Path::new(&cli).is_file());
    let gone = run(&[("XPL_CLI", "/nonexistent/xpl")]);
    assert_eq!(gone.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&gone.stderr),
        "xpl: the CLI is unavailable: /nonexistent/xpl does not exist.\nXPL_CLI is set; point it at an xpl binary or unset it.\n"
    );
}

#[test]
fn doctor_reports_installed_tools_without_downloading_a_newer_go_toolchain_or_writing_probe_files()
{
    if !has_go() {
        return; // it.skipIf(!hasGo)
    }
    let root = make_temp_dir();
    write_file(
        &root,
        "go.mod",
        "module example.test/diagnosis\n\ngo 1.99.0\n",
    );
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").expect("the proxy binds");
    let port = proxy.local_addr().expect("an address").port();
    proxy.set_nonblocking(true).expect("a non-blocking proxy");
    let path = |name: &str| format!("{root}/{name}");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_xpl"))
        .args(["doctor", "--json", "--skill-dir", &path("skill")])
        .current_dir(&root)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", path("config"))
        .env("GIT_TRACE2_EVENT", path("git-trace.json"))
        .env("GOTOOLCHAIN", "auto")
        .env("GOPROXY", format!("http://127.0.0.1:{port}"))
        .env("GOSUMDB", "off")
        .env("GOPATH", path("gopath"))
        .env("GOCACHE", path("gocache"))
        .env("npm_config_cache", path("npm-cache"))
        .env("XPL_NO_UPDATE_CHECK", "1")
        .output()
        .expect("xpl runs");
    // 1 only when a required check fails (TypeScript: the artifact, before it is built)
    assert!(matches!(output.status.code(), Some(0 | 1)));
    let report: Value = serde_json::from_slice(&output.stdout).expect("a report");
    let go = check(&report, "go").expect("a go check");
    assert_eq!(go["required"], false);
    assert_eq!(go["status"], "ok");
    assert!(common::is_match(
        go["detail"].as_str().expect("a detail"),
        r"^go version go\d"
    ));
    // no request reached the proxy
    assert!(proxy.accept().is_err());
    let entries: Vec<String> = std::fs::read_dir(&root)
        .expect("the root")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, ["go.mod"]);
}

#[test]
fn doctor_separates_a_missing_selected_authoring_agent_from_optional_precise_tools() {
    let result = invoke(
        &[
            "doctor",
            "--agent",
            "claude",
            "--skill-dir",
            &make_temp_dir(),
            "--json",
        ],
        InvokeOptions {
            env: env(&[("PATH", ""), ("XPL_NO_UPDATE_CHECK", "1")]),
            ..InvokeOptions::default()
        },
    );
    assert_eq!(result.code, 1);
    let report: Value = serde_json::from_str(&result.out).expect("a report");
    assert_eq!(report["ok"], false);
    for (id, required, recovery) in [
        ("agent", true, "Claude Code"),
        ("npx", false, "--precise off"),
        ("skill", true, "xpl skill install"),
    ] {
        let found = check(&report, id).expect(id);
        assert_eq!(found["required"], required, "{id}");
        assert_eq!(found["status"], "missing", "{id}");
        assert!(
            found["recovery"]
                .as_str()
                .is_some_and(|text| text.contains(recovery)),
            "{id}"
        );
    }
}

#[test]
fn rejects_an_unsupported_agent_or_skill_operation_with_a_usage_error() {
    let agent = invoke(&["doctor", "--agent", "unknown"], InvokeOptions::default());
    assert_eq!(agent.code, 2);
    assert!(agent
        .err
        .contains("--agent must be none, claude, codex, pi, droid, or devin"));
    let operation = invoke(&["skill", "remove"], InvokeOptions::default());
    assert_eq!(operation.code, 2);
    assert!(operation.err.contains("skill operation must be install"));
}

/// `it.each(...)("doctor checks the $agent skill at its native path")`.
fn doctor_checks_the_skill_at_its_native_path(agent: &str, scope: &str, suffix: &str) {
    let root = make_temp_dir();
    let home = make_temp_dir();
    let result = invoke(
        &["--root", &root, "doctor", "--agent", agent, "--json"],
        InvokeOptions {
            cwd: Some(root.clone()),
            env: env(&[("HOME", &home), ("PATH", "")]),
            ..InvokeOptions::default()
        },
    );
    assert_eq!(result.code, 1);
    let report: Value = serde_json::from_str(&result.out).expect("a report");
    assert_eq!(report["agent"], agent);
    let agent_check = check(&report, "agent").expect("an agent check");
    if agent == "devin" {
        assert_eq!(agent_check["required"], false);
        assert!(agent_check["detail"]
            .as_str()
            .is_some_and(|text| text.contains("not locally verifiable")));
    } else {
        assert_eq!(agent_check["required"], true);
        assert_eq!(agent_check["status"], "missing");
    }
    let expected_skill = format!(
        "{}/{suffix}",
        if scope == "project" { &root } else { &home }
    );
    let skill = check(&report, "skill").expect("a skill check");
    assert_eq!(skill["required"], true);
    assert_eq!(skill["status"], "missing");
    assert!(skill["recovery"]
        .as_str()
        .is_some_and(|text| text.contains(&Value::from(expected_skill.clone()).to_string())));
}

#[test]
fn doctor_checks_the_claude_skill_at_its_native_path() {
    doctor_checks_the_skill_at_its_native_path("claude", "home", ".claude/skills/code-explainer");
}

#[test]
fn doctor_checks_the_codex_skill_at_its_native_path() {
    doctor_checks_the_skill_at_its_native_path("codex", "home", ".agents/skills/code-explainer");
}

#[test]
fn doctor_checks_the_pi_skill_at_its_native_path() {
    doctor_checks_the_skill_at_its_native_path("pi", "home", ".agents/skills/code-explainer");
}

#[test]
fn doctor_checks_the_droid_skill_at_its_native_path() {
    doctor_checks_the_skill_at_its_native_path("droid", "home", ".agents/skills/code-explainer");
}

#[test]
fn doctor_checks_the_devin_skill_at_its_native_path() {
    doctor_checks_the_skill_at_its_native_path("devin", "project", ".agents/skills/code-explainer");
}
