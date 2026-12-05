//! Where a Rust build answers differently (PORTING.md, "What the binary carries"): the `node` check says Node
//! is not needed, the `artifact` check hashes the files inside the binary and names the binary, the
//! `grammars` check counts the grammars linked in, and the skill's launcher is run directly (it is an `sh`
//! script; TypeScript runs it with Node).
//!
//! The update check asks the npm registry with `ureq` (PORTING.md, decision 30): it trusts the system's
//! certificates and, like Node's `fetch`, ignores `HTTPS_PROXY`.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;
use ureq::tls::{RootCerts, TlsConfig};
use xpl_core::util::{js_trim, json_quote, json_stringify_pretty};
use xpl_indexer::wasm::{load_language, GRAMMAR_IDS};

use crate::args::{Args, OptionDef};
use crate::command::CommandSpec;
use crate::context::{Ctx, Env};
use crate::embedded;
use crate::errors::{CliError, CliResult};
use crate::fsutil::fs_error;
use crate::node_path::{join, resolve};
use crate::setup::{artifact_path, default_skill_dir, verify_artifact, verify_skill, SetupError};

const REGISTRY_LATEST: &str = "https://registry.npmjs.org/@krimvp%2Fxpl/latest";

pub fn doctor_command() -> CommandSpec {
    CommandSpec::new(
        "doctor",
        "xpl doctor [--agent none|claude|codex|pi|droid|devin] [--skill-dir <folder>]",
        "Check the local setup; download nothing and start no agent",
        run,
    )
    .details([
        "Checks the bundled files and the grammars. A failed check exits 1.",
        "With --agent, it also checks that agent's skill and command. It does not check sign-in.",
        "It reports the versions of git, npx and Go, and checks npm for a newer xpl (XPL_NO_UPDATE_CHECK=1 skips).",
        "It downloads nothing. Offline, index with `xpl index --precise off`.",
    ])
    .option(OptionDef::string("agent", "none|claude|codex|pi|droid|devin", "Chosen authoring agent (default: none)"))
    .option(OptionDef::string("skill-dir", "<folder>", "Installed skill to check (default: Claude's skills folder)"))
}

/// Why a check failed: the error's message, and what `fileErrorDetail` reads of a file error.
struct ProbeError {
    message: String,
    /// `error.code` when it is text (`ENOENT`).
    code: Option<String>,
    /// `error.path` when it is text.
    path: Option<String>,
    /// A `SkillVersionError`: its status and recovery.
    version: Option<(&'static str, String)>,
}

impl ProbeError {
    fn plain(message: impl Into<String>) -> ProbeError {
        ProbeError {
            message: message.into(),
            code: None,
            path: None,
            version: None,
        }
    }
}

impl From<SetupError> for ProbeError {
    fn from(error: SetupError) -> ProbeError {
        ProbeError {
            message: error.message().to_string(),
            code: error.code().map(str::to_string),
            path: error.path().map(str::to_string),
            version: None,
        }
    }
}

/// `fileErrorText`: words for the common file errors, else the message.
fn file_error_text(error: &ProbeError) -> String {
    match error.code.as_deref() {
        Some("ENOENT") => "no such file".to_string(),
        Some("EACCES" | "EPERM") => "permission denied".to_string(),
        Some("EISDIR") => "it is a directory".to_string(),
        _ => error.message.clone(),
    }
}

/// `no such file: /path` for a file system error, else the error's own message.
fn file_error_detail(error: &ProbeError) -> String {
    let text = file_error_text(error);
    match &error.path {
        Some(path) if text != error.message => format!("{text}: {path}"),
        _ => text,
    }
}

static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d+\.\d+\.\d+$").expect("a valid pattern"));

fn compare_versions(left: &str, right: &str) -> Option<i64> {
    let parse = |value: &str| -> Option<Vec<i64>> {
        VERSION_RE.is_match(value).then(|| {
            value
                .split('.')
                // a part too long for an i64 is a number JavaScript rounds; it is still compared
                .map(|part| part.parse::<i64>().unwrap_or(i64::MAX))
                .collect()
        })
    };
    let a = parse(left)?;
    let b = parse(right)?;
    for i in 0..3 {
        if a[i] != b[i] {
            return Some(a[i].saturating_sub(b[i]));
        }
    }
    Some(0)
}

/// `fetch(REGISTRY_LATEST, { signal: AbortSignal.timeout(1500) })`, then `version` of the JSON when it is
/// text. `None` on any error.
fn latest_version() -> Option<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(1500)))
        // Node's fetch connects directly whatever HTTPS_PROXY says
        .proxy(None)
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let mut response = agent.get(REGISTRY_LATEST).call().ok()?;
    let body = response.body_mut().read_to_string().ok()?;
    let latest: serde_json::Value = serde_json::from_str(&body).ok()?;
    latest.get("version")?.as_str().map(str::to_string)
}

/// `promisify(execFile)(file, args, { env, timeout })`: the standard output, or the error Node gives.
fn execute(
    ctx: &Ctx,
    file: &str,
    args: &[&str],
    env: &Env,
    timeout: Duration,
) -> Result<String, ProbeError> {
    let mut command = Command::new(file);
    command
        .args(args)
        .env_clear()
        .envs(env)
        .current_dir(&ctx.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let code = fs_error(&error, "spawn", file).code;
            return Err(ProbeError {
                message: format!("spawn {file} {code}"),
                code: Some(code),
                path: Some(file.to_string()),
                version: None,
            });
        }
    };
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                // Node ends a command that runs too long with SIGTERM
                terminate(&mut child);
                break child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break None,
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if status.is_some_and(|status| status.success()) {
        return Ok(stdout);
    }
    let cmd = std::iter::once(file)
        .chain(args.iter().copied())
        .collect::<Vec<&str>>()
        .join(" ");
    Err(ProbeError::plain(format!(
        "Command failed: {cmd}\n{stderr}"
    )))
}

#[cfg(unix)]
fn terminate(child: &mut std::process::Child) {
    extern "C" {
        // `int kill(pid_t pid, int sig)`: std can only send SIGKILL.
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: `kill` only sends a signal to the child this function started.
        unsafe {
            kill(pid, SIGTERM);
        }
    }
}

/// Node's `kill("SIGTERM")` on Windows is `TerminateProcess`.
#[cfg(windows)]
fn terminate(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// `${process.platform} ${process.arch}`, in Node's words.
fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "powerpc64" => "ppc64",
        other => other,
    };
    format!("{os} {arch}")
}

#[derive(Serialize)]
struct Check {
    id: String,
    required: bool,
    status: &'static str,
    detail: String,
    recovery: String,
}

#[derive(Default)]
struct Checks(Vec<Check>);

impl Checks {
    fn check(
        &mut self,
        id: &str,
        required: bool,
        recovery: &str,
        probe: impl FnOnce() -> Result<String, ProbeError>,
    ) {
        let item = match probe() {
            Ok(detail) => Check {
                id: id.to_string(),
                required,
                status: "ok",
                detail,
                recovery: recovery.to_string(),
            },
            Err(error) => Check {
                id: id.to_string(),
                required,
                status: error
                    .version
                    .as_ref()
                    .map_or("missing", |(status, _)| status),
                detail: file_error_detail(&error),
                recovery: error
                    .version
                    .as_ref()
                    .map_or_else(|| recovery.to_string(), |(_, recovery)| recovery.clone()),
            },
        };
        self.0.push(item);
    }
}

/// `recovery.replace(/^[A-Z](?=[a-z ])/, (c) => c.toLowerCase())`: a hint after a colon starts in lower case.
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(first), Some(second))
            if first.is_ascii_uppercase() && (second.is_ascii_lowercase() || second == ' ') =>
        {
            format!("{}{}", first.to_ascii_lowercase(), &text[1..])
        }
        _ => text.to_string(),
    }
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let agent = args.str("agent").unwrap_or("none");
    if !["none", "claude", "codex", "pi", "droid", "devin"].contains(&agent) {
        return Err(CliError::usage(
            "--agent must be none, claude, codex, pi, droid, or devin",
        ));
    }
    let timeout = Duration::from_millis(5000);
    let mut checks = Checks::default();
    // A native binary needs no Node: the row keeps its place
    checks.check("node", true, "", || {
        Ok("not needed (native binary)".to_string())
    });
    checks.check("artifact", true, "Reinstall xpl.", || {
        let data = verify_artifact()?;
        Ok(format!(
            "{}, {} files verified in {}",
            data.version,
            data.files.len(),
            artifact_path()
        ))
    });
    checks.check("grammars", true, "Reinstall xpl.", || {
        for id in GRAMMAR_IDS {
            let _ = load_language(*id);
        }
        Ok(format!("{} grammars loaded", GRAMMAR_IDS.len()))
    });
    let selected_agent = if agent == "none" { "claude" } else { agent };
    let skill = resolve(
        &ctx.cwd,
        &args.str("skill-dir").map_or_else(
            || default_skill_dir(&ctx.env, selected_agent, &ctx.root),
            str::to_string,
        ),
    );
    // (Claude Code is the default agent: with none given, the command does not name it)
    let install_command = format!(
        "xpl skill install{} --dir {}",
        if agent == "none" {
            String::new()
        } else {
            format!(" --agent {selected_agent}")
        },
        json_quote(&skill)
    );
    checks.check(
        "skill",
        agent != "none",
        &format!("Run {install_command}; rerun after CLI updates. Move local edits aside first."),
        || {
            let data = verify_skill(&skill)?;
            let version = embedded::VERSION;
            if data.version != version {
                let order = compare_versions(&data.version, version);
                let older = order.is_some_and(|order| order < 0);
                return Err(ProbeError {
                    version: Some(if older {
                        ("outdated", format!("Run {install_command}; move local edits aside first."))
                    } else {
                        (
                            "mismatch",
                            format!(
                                "Install CLI version {} or newer; this older CLI cannot repair the installed skill.",
                                data.version
                            ),
                        )
                    }),
                    ..ProbeError::plain(format!(
                        "skill version {} {} CLI {version}",
                        data.version,
                        match order {
                            None => "differs from",
                            Some(order) if order < 0 => "<",
                            Some(_) => ">",
                        }
                    ))
                });
            }
            // the launcher is an `sh` script, and `bin/xpl.cmd` on Windows: it runs as it is, not with Node
            let launcher = if cfg!(windows) { "bin/xpl.cmd" } else { "bin/xpl" };
            let stdout = execute(ctx, &join(&[&skill, launcher]), &["--version"], &ctx.env, timeout)?;
            if js_trim(&stdout) != data.version {
                return Err(ProbeError::plain(
                    "skill launcher version differs from the installed skill",
                ));
            }
            Ok(format!("{skill} (CLI {})", data.version))
        },
    );
    for (id, recovery) in [
        (
            "git",
            "Install git for local git-range explanations. Reading, fast indexing and export also work outside git.",
        ),
        (
            "npx",
            "Install npm (with npx) for optional TS/Python precise tool bootstrap. It may need network access; use xpl index --precise off offline.",
        ),
        (
            "go",
            "Install Go for optional scip-go bootstrap (Go >=1.25; older versions may download it). Modules/tools may need network access; use xpl index --precise off offline.",
        ),
    ] {
        checks.check(id, false, recovery, || {
            let mut env = ctx.env.clone();
            if id == "go" {
                for (name, value) in [
                    ("GOTOOLCHAIN", "local"),
                    ("GOENV", "off"),
                    // Go 1.23+ opens telemetry before handling `version`. No user config directory
                    // leaves telemetry off, without writing a mode file or changing the user's settings.
                    ("HOME", ""),
                    ("XDG_CONFIG_HOME", ""),
                    ("APPDATA", ""),
                    ("TEST_TELEMETRY_DIR", ""),
                ] {
                    env.insert(name.to_string(), value.to_string());
                }
            } else if id == "git" {
                let traces: Vec<String> = env
                    .keys()
                    .filter(|key| key.starts_with("GIT_TRACE"))
                    .cloned()
                    .collect();
                for key in traces {
                    env.insert(key, "0".to_string());
                }
                for key in ["GIT_TRACE2", "GIT_TRACE2_EVENT", "GIT_TRACE2_PERF"] {
                    env.insert(key.to_string(), "0".to_string());
                }
            }
            let arg = if id == "go" { "version" } else { "--version" };
            let stdout = execute(ctx, id, &[arg], &env, timeout)?;
            Ok(js_trim(&stdout).to_string())
        });
    }
    if agent != "none" && agent != "devin" {
        let label = match agent {
            "claude" => "Claude Code",
            "droid" => "Factory Droid",
            "codex" => "Codex",
            _ => "Pi",
        };
        checks.check(
            "agent",
            true,
            &format!("Install {label}; authenticate it and configure provider access separately. xpl does not start an authoring worker."),
            || {
                let stdout = execute(ctx, agent, &["--version"], &ctx.env, timeout)?;
                Ok(format!(
                    "{}; authentication/provider access not checked",
                    js_trim(&stdout)
                ))
            },
        );
    }
    if agent == "devin" {
        checks.0.push(Check {
            id: "agent".to_string(),
            required: false,
            status: "ok",
            detail: "Devin cloud skill loading and provider access are not locally verifiable."
                .to_string(),
            recovery: "Check the skill in Devin's project settings and confirm it is available in the session."
                .to_string(),
        });
    }
    if ctx.env.get("XPL_NO_UPDATE_CHECK").map(String::as_str) != Some("1") {
        // Offline diagnosis keeps working without a registry response.
        if let Some(latest) = latest_version() {
            let version = embedded::VERSION;
            if compare_versions(version, &latest).is_some_and(|order| order < 0) {
                checks.0.push(Check {
                    id: "update".to_string(),
                    required: false,
                    status: "outdated",
                    detail: format!("CLI {version} < latest {latest}"),
                    recovery:
                        "Run npm update -g @krimvp/xpl, then xpl skill install for your agent."
                            .to_string(),
                });
            }
        }
    }
    let checks = checks.0;
    let ok = !checks
        .iter()
        .any(|item| item.required && item.status != "ok");
    let network_lines = [
        "Reading, `xpl index --precise off` and HTML export need no network. Only doctor's update check reaches the",
        "npm registry (XPL_NO_UPDATE_CHECK=1 turns it off). Precise indexing and your agent's sign-in may need the network.",
    ];
    let network = network_lines.join(" ");
    if ctx.json {
        let report = serde_json::json!({
            "ok": ok,
            "platform": platform(),
            "agent": agent,
            "checks": checks,
            "network": network,
        });
        ctx.out(&json_stringify_pretty(&report));
    } else {
        ctx.out(&format!(
            "setup: {} ({}; {})",
            if ok { "ready" } else { "needs repair" },
            platform(),
            if agent == "none" {
                "no agent given: the skill check uses Claude Code's folder".to_string()
            } else {
                format!("agent {agent}")
            }
        ));
        for item in &checks {
            ctx.out(&format!(
                "{} {} {}: {}",
                item.status,
                if item.required {
                    "required"
                } else {
                    "optional"
                },
                item.id,
                item.detail
            ));
            // (a hint after a colon starts in lower case, as lint's and ready's do)
            if item.status != "ok" {
                ctx.out(&format!("  recovery: {}", lower_first(&item.recovery)));
            }
        }
        ctx.out(&network_lines.join("\n"));
    }
    Ok(if ok { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::compare_versions;

    #[test]
    fn compares_versions_part_by_part_and_only_x_y_z() {
        // the registry case of setup.test.ts, then its two skill cases against CLI 0.3.0
        assert!(compare_versions("0.3.0", "0.3.1").is_some_and(|order| order < 0));
        assert!(compare_versions("0.1.0", "0.3.0").is_some_and(|order| order < 0));
        assert!(compare_versions("0.4.0", "0.3.0").is_some_and(|order| order > 0));
        assert_eq!(compare_versions("0.3.0", "0.3.0"), Some(0));
        // numbers, not text: 0.3.10 is newer than 0.3.9
        assert!(compare_versions("0.3.9", "0.3.10").is_some_and(|order| order < 0));
        // a prerelease is not x.y.z: no order, so no update row
        assert_eq!(compare_versions("0.3.0", "0.4.0-beta.1"), None);
    }
}
