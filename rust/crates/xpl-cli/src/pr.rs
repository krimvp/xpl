//! GitHub PR input identities. GitHub access is read-only and uses the configured gh CLI.
//!
//! Rust: `prGitOptions` returns the indexer's [`GitOptions`] (its `env` is the whole environment of the child,
//! its `args` go before the subcommand), the object TypeScript hands to `buildIndex`, `computeChange` and
//! `gitShowReader` as well. `prProcess` is `execFile` with its error messages: a child that fails prints the first
//! line of its stderr, else the `error` of a JSON stdout, else Node's `error.message`.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use xpl_core::util::js_trim;
use xpl_indexer::files::read_utf8;
use xpl_indexer::GitOptions;

use crate::context::{AbortSignal, Env};
use crate::errors::{CliError, CliResult};
use crate::fsutil::json_parse_message;
use crate::git::FULL_SHA;
use crate::node_path::join;

static REPOSITORY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+$").expect("a valid pattern")
});
static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([^/]+/[^/]+)/pull/([0-9]+)/?$").expect("a valid pattern")
});
static SHORTHAND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([^#]+)#([0-9]+)$").expect("a valid pattern"));
static POSITIVE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[1-9][0-9]*$").expect("a valid pattern"));

/// 2^53 - 1.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PrIdentity {
    pub repository: String,
    pub number: i64,
    pub url: String,
}

/// `ResolvedPr["base"]` and `ResolvedPr["head"]`. The repository of a head is `null` when its fork is gone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PrEndpoint {
    pub repository: Option<String>,
    #[serde(rename = "ref")]
    pub ref_: String,
    pub sha: String,
}

/// `ResolvedPr`: the identity, then `base` and `head`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedPr {
    pub repository: String,
    pub number: i64,
    pub url: String,
    pub base: PrEndpoint,
    pub head: PrEndpoint,
}

/// `[".", ".."].includes(repository.split("/")[1])`.
fn dot_name(repository: &str) -> bool {
    matches!(repository.split('/').nth(1), Some("." | ".."))
}

pub fn parse_pr(input: &str, number: Option<&str>) -> CliResult<PrIdentity> {
    let url = PR_URL.captures(input);
    let shorthand = SHORTHAND.captures(input);
    let repository = url
        .as_ref()
        .map(|m| m.get(1).map_or("", |g| g.as_str()))
        .or_else(|| {
            shorthand
                .as_ref()
                .map(|m| m.get(1).map_or("", |g| g.as_str()))
        })
        .unwrap_or(input)
        .to_string();
    let raw = url
        .as_ref()
        .map(|m| m.get(2).map_or("", |g| g.as_str()))
        .or_else(|| {
            shorthand
                .as_ref()
                .map(|m| m.get(2).map_or("", |g| g.as_str()))
        })
        .or(number);
    // `Number(raw)`, and `Number.isSafeInteger` of it
    let n = raw
        .filter(|raw| !raw.is_empty() && POSITIVE.is_match(raw))
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|n| *n <= MAX_SAFE_INTEGER);
    let given_twice = (url.is_some() || shorthand.is_some()) && number.is_some();
    match n {
        Some(n) if REPOSITORY.is_match(&repository) && !dot_name(&repository) && !given_twice => {
            let n = n as i64;
            Ok(PrIdentity {
                url: format!("https://github.com/{repository}/pull/{n}"),
                repository,
                number: n,
            })
        }
        _ => Err(CliError::usage(
            "give a GitHub PR URL, owner/repo#number, or owner/repo followed by a positive PR number",
        )),
    }
}

/// Repository selection overrides excluded from every PR process context.
pub const PR_GIT_OVERRIDES: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_SHALLOW_FILE",
];

/// One git context for owned fetches and the shared indexing/diff/source helpers.
pub fn pr_git_options(env: &Env, repository: Option<&str>) -> GitOptions {
    let mut child_env = env.clone();
    for (name, value) in [
        ("GH_PROMPT_DISABLED", "1"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GCM_INTERACTIVE", "Never"),
    ] {
        child_env.insert(name.to_string(), value.to_string());
    }
    // A caller's repository overrides must never redirect owned reads or writes into their checkout.
    for name in PR_GIT_OVERRIDES {
        child_env.shift_remove(name);
    }
    let mut args: Vec<String> = [
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
    ]
    .map(str::to_string)
    .to_vec();
    if let Some(repository) = repository.filter(|repository| !repository.is_empty()) {
        args.push(format!("--git-dir={}", join(&[repository, ".git"])));
        args.push(format!("--work-tree={repository}"));
    }
    GitOptions {
        signal: None,
        env: Some(child_env.into_iter().collect()),
        args,
    }
}

/// `maxBuffer` of `prProcess`.
const MAX_BUFFER: usize = 32 * 1024 * 1024;
/// `timeout` of `prProcess`.
const TIMEOUT: Duration = Duration::from_millis(120_000);

/// How a child ended, as `execFile` reports it.
enum Outcome {
    Exited(bool),
    TimedOut,
    Aborted,
}

#[cfg(unix)]
fn terminate(child: &mut std::process::Child) {
    extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    // SAFETY: `kill` only sends a signal; a child that is gone already makes it fail, which is fine.
    unsafe {
        kill(child.id() as i32, 15);
    }
}

/// Node's `kill("SIGTERM")` on Windows is `TerminateProcess`.
#[cfg(windows)]
fn terminate(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// A real process boundary: no shell, no prompts, bounded time and output.
pub fn pr_process(
    command: &str,
    args: &[String],
    cwd: &str,
    env: &Env,
    signal: Option<&AbortSignal>,
    git_options: Option<&GitOptions>,
) -> CliResult<String> {
    let operation = args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .cloned()
        .unwrap_or_default();
    let own;
    let options = match git_options {
        Some(options) => options,
        None => {
            own = pr_git_options(env, None);
            &own
        }
    };
    let child_env: Vec<(String, String)> = if command == "git" {
        options.env.clone().unwrap_or_default()
    } else {
        let mut child_env = env.clone();
        child_env.insert("GH_PROMPT_DISABLED".to_string(), "1".to_string());
        child_env.into_iter().collect()
    };
    let mut all: Vec<String> = Vec::new();
    if command == "git" {
        all.extend(options.args.iter().cloned());
    }
    all.extend(args.iter().cloned());
    let failed = |message: &str| CliError::new(format!("{command} {operation} failed: {message}"));
    // `error.message` of `execFile` for a child that ran: the command line, then its stderr
    let command_failed =
        |stderr: &str| format!("Command failed: {command} {}\n{stderr}", all.join(" "));

    if signal.is_some_and(AbortSignal::aborted) {
        return Err(failed("The operation was aborted"));
    }
    let spawned = Command::new(command)
        .args(&all)
        .current_dir(cwd)
        .env_clear()
        .envs(child_env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            let code = match error.kind() {
                std::io::ErrorKind::NotFound => "ENOENT".to_string(),
                std::io::ErrorKind::PermissionDenied => "EACCES".to_string(),
                _ => error.to_string(),
            };
            // a missing `cwd` is reported as the command being missing, as Node does
            return Err(failed(&format!("spawn {command} {code}")));
        }
    };
    let pipe = |mut reader: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = reader.read_to_end(&mut bytes);
            bytes
        })
    };
    let stdout = child.stdout.take().map(|out| pipe(Box::new(out)));
    let stderr = child.stderr.take().map(|err| pipe(Box::new(err)));
    let started = Instant::now();
    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Outcome::Exited(status.success()),
            Ok(None) => {}
            Err(_) => break Outcome::Exited(false),
        }
        if signal.is_some_and(AbortSignal::aborted) {
            terminate(&mut child);
            let _ = child.wait();
            break Outcome::Aborted;
        }
        if started.elapsed() >= TIMEOUT {
            terminate(&mut child);
            let _ = child.wait();
            break Outcome::TimedOut;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let stdout = stdout
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    let stderr = read_utf8(
        &stderr
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default(),
    );
    let stdout_text = read_utf8(&stdout);
    let error = match outcome {
        Outcome::Exited(true) if stdout.len() <= MAX_BUFFER => return Ok(stdout_text),
        Outcome::Exited(true) => "stdout maxBuffer length exceeded".to_string(),
        Outcome::Exited(false) | Outcome::TimedOut => command_failed(&stderr),
        Outcome::Aborted => "The operation was aborted".to_string(),
    };
    let first = js_trim(&stderr)
        .split('\n')
        .next()
        .unwrap_or("")
        .to_string();
    let message = if !first.is_empty() {
        first
    } else if let Some(child) = child_error(&stdout_text) {
        child
    } else {
        error
    };
    Err(failed(&message))
}

fn child_error(stdout: &str) -> Option<String> {
    let value: Value = serde_json::from_str(stdout).ok()?;
    value.get("error")?.as_str().map(str::to_string)
}

/// `side` of the GitHub response: `base` or `head`.
fn endpoint(data: &Value, side: &str) -> CliResult<PrEndpoint> {
    let raw = data
        .get(side)
        .filter(|raw| xpl_core::util::js_truthy(Some(raw)));
    let Some(item) = raw.filter(|raw| raw.is_object() || raw.is_array()) else {
        return Err(CliError::new(format!("GitHub PR response has no {side}")));
    };
    // `repo === null ? null : repo && typeof repo === "object" && "full_name" in repo ? repo.full_name : undefined`
    let repository: Result<Option<&str>, ()> = match item.get("repo") {
        Some(Value::Null) => Ok(None),
        Some(Value::Object(repo)) => match repo.get("full_name") {
            Some(Value::String(name)) => Ok(Some(name)),
            _ => Err(()),
        },
        _ => Err(()),
    };
    let sha = item.get("sha").and_then(Value::as_str);
    let ref_ = item.get("ref").and_then(Value::as_str);
    let invalid = || {
        CliError::new(format!(
            "GitHub PR response has an invalid {side} commit or repository"
        ))
    };
    let (Some(sha), Some(ref_)) = (sha, ref_) else {
        return Err(invalid());
    };
    if !FULL_SHA.is_match(sha) || ref_.is_empty() {
        return Err(invalid());
    }
    let repository = match repository {
        Ok(None) => None,
        Ok(Some(name)) if REPOSITORY.is_match(name) && !dot_name(name) => Some(name.to_string()),
        _ => return Err(invalid()),
    };
    Ok(PrEndpoint {
        repository,
        ref_: ref_.to_string(),
        sha: sha.to_string(),
    })
}

pub fn resolve_pr(
    pr: &PrIdentity,
    cwd: &str,
    env: &Env,
    signal: Option<&AbortSignal>,
) -> CliResult<ResolvedPr> {
    let value = pr_process(
        "gh",
        &[
            "api".to_string(),
            "--hostname".to_string(),
            "github.com".to_string(),
            format!("repos/{}/pulls/{}", pr.repository, pr.number),
        ],
        cwd,
        env,
        signal,
        None,
    )
    .and_then(|out| {
        serde_json::from_str::<Value>(&out).map_err(|error| {
            CliError::other(json_parse_message(&out).unwrap_or_else(|| error.to_string()))
        })
    })
    .map_err(|error| {
        CliError::new(format!(
            "cannot resolve {}: {}. Check existing gh access to the repository and PR, then retry.",
            pr.url, error.message
        ))
    })?;
    if !xpl_core::util::js_truthy(Some(&value)) || !(value.is_object() || value.is_array()) {
        return Err(CliError::new("GitHub PR response is not an object"));
    }
    let base = endpoint(&value, "base")?;
    let head = endpoint(&value, "head")?;
    let number_matches = value
        .get("number")
        .and_then(Value::as_f64)
        .is_some_and(|number| number == pr.number as f64);
    let base_repository = base.repository.clone();
    let repository_matches = base_repository
        .as_deref()
        .is_some_and(|repository| repository.to_lowercase() == pr.repository.to_lowercase());
    if !number_matches || !repository_matches {
        return Err(CliError::new(
            "GitHub PR response does not match the requested repository and PR number",
        ));
    }
    let repository = base_repository.unwrap_or_default();
    Ok(ResolvedPr {
        url: format!("https://github.com/{repository}/pull/{}", pr.number),
        repository,
        number: pr.number,
        base,
        head,
    })
}
