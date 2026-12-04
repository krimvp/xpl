//! Port of `packages/cli/src/pr-creation.ts`.
//!
//! Explicit installed-skill handoff and local PR results. No model runner or current-version publisher.
//!
//! Rust: the installed `bin/xpl` of a Rust build is an `sh` launcher (PORTING.md decision 12), so the handoff runs
//! it directly where TypeScript runs `process.execPath <launcher>`: `command` has no Node path, and a failed child
//! is named `<launcher> <subcommand> failed` where TypeScript writes `<node> <launcher> failed`. Manifests read
//! back from disk are JSON as the files hold them (see `stage.rs`).

use serde::Serialize;
use serde_json::{json, Value};
use xpl_core::util::{js_string, js_trim, json_stringify, JsonMap};
use xpl_core::{artifact_identity, parse_bundle};

use crate::context::{Ctx, Env};
use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, fs_error, json_file, to_posix, with_file_lock};
use crate::node_path::{join, relative, resolve};
use crate::pr::{pr_git_options, pr_process, resolve_pr, PR_GIT_OVERRIDES};
use crate::pr_checkout::{iso_now, mkdtemp, owned_pr_directory, verify_pr_checkout, PreparedPr};
use crate::pr_link::recorded_identity;
use crate::setup::{default_skill_dir, verify_skill};
use crate::stage::{
    bundle_data, chmod, included_source, is_text, json_parse, opt, prop, real, sha256,
    strict_equal, symbol_index, to_json, utf8,
};

/// `SkillIdentity`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillIdentity {
    pub directory: String,
    pub launcher: String,
    pub cli: String,
    pub cli_sha256: String,
}

/// What `createPrHandoff` returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrHandoffResult {
    pub handoff_path: String,
    pub invocation: String,
}

/// What `finishPr` returns. `manifest` is the `PrResultManifest` as written: #34 consumes ready results and must
/// recheck their PR before its own current-version publication.
#[derive(Clone, Debug)]
pub struct FinishedPr {
    pub directory: String,
    pub manifest_path: String,
    /// `"ready" | "superseded"`.
    pub status: &'static str,
    pub manifest: Value,
}

/// What `loadInput` returns.
struct LoadedInput {
    repository: String,
    index_path: String,
    manifest: Value,
    input_sha256: String,
}

fn regular_bytes(path: &str, root: Option<&str>) -> CliResult<Vec<u8>> {
    let stat = std::fs::symlink_metadata(path)
        .map_err(|error| CliError::other(fs_error(&error, "lstat", path).message))?;
    let outside = match root {
        Some(root) if stat.is_file() => !real(path)?.starts_with(&format!("{root}/")),
        _ => false,
    };
    if !stat.is_file() || outside {
        return Err(CliError::new(format!(
            "PR artifact is not a regular owned file: {path}"
        )));
    }
    std::fs::read(path).map_err(|error| CliError::other(fs_error(&error, "open", path).message))
}

fn skill_identity(directory: &str) -> CliResult<SkillIdentity> {
    let identity = || -> CliResult<SkillIdentity> {
        let directory = real(directory)?;
        let skill = verify_skill(&directory)?;
        let cli = skill.cli.unwrap_or_default(); // verifySkill requires an absolute CLI binding.
        Ok(SkillIdentity {
            launcher: join(&[&directory, "bin/xpl"]),
            cli_sha256: sha256(&regular_bytes(&cli, None)?),
            directory,
            cli,
        })
    };
    identity().map_err(|error| {
        CliError::new(format!(
            "installed PR creation skill is unavailable: {}. Run xpl skill install --dir <folder> and retry; no agent was started.",
            error.message
        ))
    })
}

/// Child commands include legacy helpers that read process.env; bind that process to the owned repository.
fn installed_command(
    ctx: &Ctx,
    repository: &str,
    index_path: &str,
    skill: &Value,
    args: &[String],
) -> CliResult<String> {
    let current = skill_identity(&js_string(opt(Some(skill), "directory")))?;
    if json_stringify(&to_json(&current)) != json_stringify(skill) {
        return Err(CliError::new(
            "installed CLI binding changed during PR creation; create the handoff again with the installation you mean",
        ));
    }
    let mut env: Env = pr_git_options(&ctx.env, None)
        .env
        .unwrap_or_default()
        .into_iter()
        .collect();
    for (name, value) in [
        ("XPL_CLI", current.cli.clone()),
        ("GIT_DIR", join(&[repository, ".git"])),
        ("GIT_WORK_TREE", repository.to_string()),
        ("GIT_CONFIG_COUNT", "2".to_string()),
        ("GIT_CONFIG_KEY_0", "core.hooksPath".to_string()),
        ("GIT_CONFIG_VALUE_0", "/dev/null".to_string()),
        ("GIT_CONFIG_KEY_1", "core.fsmonitor".to_string()),
        ("GIT_CONFIG_VALUE_1", "false".to_string()),
    ] {
        env.insert(name.to_string(), value);
    }
    env.shift_remove("GIT_CONFIG_PARAMETERS");
    let mut all: Vec<String> = args.to_vec();
    all.extend(
        ["--root", repository, "--index", index_path, "--json"]
            .iter()
            .map(|arg| arg.to_string()),
    );
    pr_process(
        &current.launcher,
        &all,
        repository,
        &env,
        ctx.io.signal.as_ref(),
        None,
    )
}

fn load_input(ctx: &Ctx, directory: &str, cache: &str) -> CliResult<LoadedInput> {
    let directory = owned_pr_directory(ctx, directory, cache)?;
    let repository = join(&[&directory, "repository"]);
    let git = join(&[&repository, ".git"]);
    if real(&repository)? != repository
        || !std::fs::symlink_metadata(&git)
            .map_err(|error| CliError::other(fs_error(&error, "lstat", &git).message))?
            .is_dir()
    {
        return Err(CliError::new(
            "PR repository no longer belongs to its owned input",
        ));
    }
    let bytes = regular_bytes(&join(&[&directory, "input.json"]), Some(&directory))?;
    let manifest = json_parse(&utf8(&bytes))?;
    let m = Some(&manifest);
    if !is_text(prop(m, "kind")?, "github-pr-input")
        || !strict_equal(opt(m, "schemaVersion"), Some(&json!(1)))
        || !strict_equal(
            prop(opt(m, "change"), "head")?,
            prop(prop(opt(m, "pr"), "head")?, "sha")?,
        )
        || !strict_equal(
            prop(opt(m, "change"), "base")?,
            prop(prop(opt(m, "pr"), "base")?, "sha")?,
        )
        || !strict_equal(
            prop(opt(m, "index"), "commit")?,
            opt(opt(opt(m, "pr"), "head"), "sha"),
        )
    {
        return Err(CliError::new(
            "PR input identity is invalid; prepare the PR again",
        ));
    }
    let index_path = resolve(&directory, &js_string(opt(opt(m, "index"), "path")));
    if !index_path.starts_with(&format!("{repository}/"))
        || !is_text(
            opt(opt(m, "index"), "sha256"),
            &sha256(&regular_bytes(&index_path, Some(&repository))?),
        )
    {
        return Err(CliError::new(
            "PR input index changed; prepare the PR again instead of relabeling source",
        ));
    }
    let options = pr_git_options(&ctx.env, Some(&repository));
    let env: Env = options
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let head = pr_process(
        "git",
        &["rev-parse".to_string(), "HEAD".to_string()],
        &repository,
        &env,
        ctx.io.signal.as_ref(),
        Some(&options),
    )?;
    if !is_text(opt(opt(opt(m, "pr"), "head"), "sha"), js_trim(&head)) {
        return Err(CliError::new(
            "owned checkout HEAD changed; prepare the PR again",
        ));
    }
    Ok(LoadedInput {
        repository,
        index_path,
        input_sha256: sha256(&bytes),
        manifest,
    })
}

fn immutable(path: &str, text: &str) -> CliResult<()> {
    atomic_write(path, text)?;
    chmod(path, 0o444)
}

/// `'arg'` for a POSIX shell: a single quote inside becomes `'"'"'`.
fn shell_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\"'\"'"))
}

pub fn create_pr_handoff(
    ctx: &Ctx,
    prepared: &PreparedPr,
    name: &str,
    audience: &str,
    question: &str,
    skill_dir: Option<&str>,
) -> CliResult<PrHandoffResult> {
    let skill_dir = skill_dir.map_or_else(
        || default_skill_dir(&ctx.env, "claude", &ctx.cwd),
        str::to_string,
    );
    let skill = skill_identity(&resolve(&ctx.cwd, &skill_dir))?;
    let skill_value = to_json(&skill);
    let repository = prepared.repository.as_str();
    let index_path = resolve(&prepared.directory, &prepared.manifest.index.path);
    let pr = &prepared.manifest.pr;
    let range = format!("{}..{}", pr.base.sha, pr.head.sha);
    let draft = join(&[&prepared.directory, "draft.json"]);
    let commands: Vec<Vec<String>> = [
        vec![
            "new",
            name,
            "--title",
            &format!("PR #{}: {question}", pr.number),
            "--repo",
            &pr.repository,
            "--url",
            &pr.url,
        ],
        vec!["change", name, &range],
        vec![
            "draft",
            "change",
            name,
            "--audience",
            audience,
            "--question",
            question,
            "-o",
            &draft,
        ],
    ]
    .iter()
    .map(|command| command.iter().map(|arg| arg.to_string()).collect())
    .collect();
    for command in &commands {
        installed_command(ctx, repository, &index_path, &skill_value, command)?;
    }
    let mut command: Vec<String> = vec!["env".to_string()];
    for key in PR_GIT_OVERRIDES.iter().chain(&["GIT_CONFIG_PARAMETERS"]) {
        command.push("-u".to_string());
        command.push(key.to_string());
    }
    command.extend([
        format!("GIT_DIR={}", join(&[repository, ".git"])),
        format!("GIT_WORK_TREE={repository}"),
        format!("XPL_CLI={}", skill.cli),
        "GIT_CONFIG_COUNT=2".to_string(),
        "GIT_CONFIG_KEY_0=core.hooksPath".to_string(),
        "GIT_CONFIG_VALUE_0=/dev/null".to_string(),
        "GIT_CONFIG_KEY_1=core.fsmonitor".to_string(),
        "GIT_CONFIG_VALUE_1=false".to_string(),
        // Rust: the launcher runs itself; TypeScript puts `process.execPath` before it
        skill.launcher.clone(),
        "--root".to_string(),
        repository.to_string(),
        "--index".to_string(),
        index_path.clone(),
    ]);
    let shell_command = command
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<String>>()
        .join(" ");
    let directory = &prepared.directory;
    let invocation = format!(
        "explain change {range}. Root: {repository}. Audience: {audience}. Question: {question}. Existing guide: {name}. Read the installed skill at {}/SKILL.md and reference/create.md. Run every authoring command with this owned Git prefix: {shell_command} <command arguments>. This calls the installed launcher {} bound to {}; preserve the existing head index. Input evidence: {directory}/input.json. Draft: {directory}/draft.json. Write patches outside the repository, then lint and apply through the launcher. Finish with xpl pr finish {directory} --cache-dir {} after the accuracy pass. Source is read-only; no model or service is started by this handoff.",
        skill.directory,
        skill.launcher,
        skill.cli,
        resolve(directory, "..")
    );
    let input = join(&[directory, "input.json"]);
    let input_bytes = std::fs::read(&input)
        .map_err(|error| CliError::other(fs_error(&error, "open", &input).message))?;
    let handoff = json!({
        "schemaVersion": 1,
        "kind": "github-pr-creation",
        "inputSha256": sha256(&input_bytes),
        "name": name,
        "skill": skill_value,
        "invocation": invocation,
        "command": command,
        "commands": commands,
    });
    let handoff_path = join(&[directory, "handoff.json"]);
    immutable(&handoff_path, &json_file(&handoff))?;
    Ok(PrHandoffResult {
        handoff_path,
        invocation,
    })
}

/// `/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name)`.
fn is_guide_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `JSON.stringify(value)`: `None` for undefined.
fn stringify(value: Option<&Value>) -> Option<String> {
    value.map(json_stringify)
}

pub fn finish_pr(
    ctx: &Ctx,
    directory: &str,
    cache: &str,
    note: Option<&str>,
    require_review: bool,
) -> CliResult<FinishedPr> {
    let directory = owned_pr_directory(ctx, directory, cache)?;
    with_file_lock(&join(&[&directory, "result.json"]), || {
        let input = load_input(ctx, &directory, cache)?;
        let input_manifest = Some(&input.manifest);
        let head_sha = js_string(opt(opt(opt(input_manifest, "pr"), "head"), "sha"));
        verify_pr_checkout(ctx, &input.repository, &head_sha, true)?;
        let handoff = json_parse(&utf8(&regular_bytes(
            &join(&[&directory, "handoff.json"]),
            Some(&directory),
        )?))?;
        let h = Some(&handoff);
        if !is_text(prop(h, "kind")?, "github-pr-creation")
            || !strict_equal(opt(h, "schemaVersion"), Some(&json!(1)))
            || !is_text(opt(h, "inputSha256"), &input.input_sha256)
            || !is_guide_name(&js_string(opt(h, "name")))
        {
            return Err(CliError::new(
                "PR creation handoff does not match its immutable input",
            ));
        }
        let name = js_string(opt(h, "name"));
        let skill = opt(h, "skill").cloned().unwrap_or(Value::Null);
        let explainer_path = join(&[
            &input.repository,
            ".explainer",
            &format!("{name}.explainer.json"),
        ]);
        let explainer_bytes = regular_bytes(&explainer_path, Some(&input.repository))?;
        let authored = json_parse(&utf8(&explainer_bytes))?;
        let a = Some(&authored);
        let authored_path = match opt(opt(a, "index"), "path") {
            None | Some(Value::Null) => String::new(),
            Some(path) => js_string(Some(path)),
        };
        if stringify(prop(a, "change")?) != stringify(opt(input_manifest, "change"))
            || !strict_equal(
                opt(opt(a, "index"), "commit"),
                opt(opt(input_manifest, "index"), "commit"),
            )
            || resolve(&input.repository, &authored_path) != input.index_path
        {
            return Err(CliError::new(
                "guide no longer records this exact PR input change and index; restore the recorded range before finishing",
            ));
        }
        let result_directory = mkdtemp(&join(&[&directory, "result-"]))?;
        let attempt = || -> CliResult<FinishedPr> {
            let html_path = join(&[&result_directory, "guide.html"]);
            let mut args: Vec<String> = ["bundle", &name, "-o", &html_path, "--files", "boundary"]
                .iter()
                .map(|arg| arg.to_string())
                .collect();
            if let Some(note) = note.filter(|note| !note.is_empty()) {
                args.extend(["--note".to_string(), note.to_string()]);
            }
            if require_review {
                args.push("--require-review".to_string());
            }
            installed_command(ctx, &input.repository, &input.index_path, &skill, &args)?;
            let html = utf8(&regular_bytes(&html_path, Some(&result_directory))?);
            let Some(data) = bundle_data(&html) else {
                return Err(CliError::new(
                    "installed CLI export has no checked xpl bundle",
                ));
            };
            let bundle = parse_bundle(data)?;
            let export_info = bundle.get("exportInfo");
            let report = opt(export_info, "report");
            let explainer = bundle.get("explainer");
            let not_ready = || {
                CliError::new("installed CLI did not export this PR as a checked ready snapshot")
            };
            if !is_text(opt(export_info, "status"), "ready")
                || !xpl_core::util::js_truthy(prop(report, "ready")?)
                || stringify(prop(explainer, "change")?) != stringify(opt(input_manifest, "change"))
            {
                return Err(not_ready());
            }
            let snapshot = match explainer {
                Some(Value::Object(map)) => xpl_core::Explainer(map.clone()),
                _ => xpl_core::Explainer(JsonMap::new()),
            };
            let identity = artifact_identity(&snapshot, &symbol_index(bundle.get("index"))?);
            if Some(json_stringify(&to_json(&identity))) != stringify(opt(report, "identity")) {
                return Err(not_ready());
            }
            // Never copy newer authored text beside an older export or promote a changed input index.
            if sha256(&regular_bytes(&explainer_path, Some(&input.repository))?)
                != sha256(&explainer_bytes)
                || !is_text(
                    opt(opt(input_manifest, "index"), "sha256"),
                    &sha256(&regular_bytes(&input.index_path, Some(&input.repository))?),
                )
            {
                return Err(CliError::new(
                    "guide or input index changed during export; finish again after authoring stops",
                ));
            }
            let explainer_file = join(&[&result_directory, "guide.explainer.json"]);
            let index_file = join(&[&result_directory, "index.json"]);
            immutable(
                &explainer_file,
                &json_file(&explainer.cloned().unwrap_or(Value::Null)),
            )?;
            immutable(
                &index_file,
                &utf8(&regular_bytes(&input.index_path, Some(&input.repository))?),
            )?;
            chmod(&html_path, 0o444)?;
            verify_pr_checkout(ctx, &input.repository, &head_sha, true)?;
            let recorded = opt(input_manifest, "pr");
            let observed = resolve_pr(
                &recorded_identity(recorded),
                &ctx.cwd,
                &ctx.env,
                ctx.io.signal.as_ref(),
            )?;
            let status = if is_text(opt(opt(recorded, "base"), "sha"), &observed.base.sha)
                && is_text(opt(opt(recorded, "head"), "sha"), &observed.head.sha)
            {
                "ready"
            } else {
                "superseded"
            };
            let file = |path: &str| -> CliResult<Value> {
                Ok(json!({
                    "path": to_posix(&relative(&result_directory, path)),
                    "sha256": sha256(&regular_bytes(path, None)?),
                }))
            };
            let manifest = json!({
                "schemaVersion": 1,
                "kind": "github-pr-result",
                "status": status,
                "input": {
                    "path": to_posix(&relative(&result_directory, &join(&[&directory, "input.json"]))),
                    "sha256": input.input_sha256,
                },
                "pr": recorded.cloned().unwrap_or(Value::Null),
                "checkedAt": iso_now(),
                "observed": to_json(&observed),
                "skill": skill,
                "readiness": report.cloned().unwrap_or(Value::Null),
                "artifacts": {
                    "explainer": file(&explainer_file)?,
                    "index": file(&index_file)?,
                    "html": file(&html_path)?,
                },
                "includedSource": to_json(&included_source(&bundle)?),
            });
            if ctx
                .io
                .signal
                .as_ref()
                .is_some_and(|signal| signal.aborted())
            {
                return Err(CliError::other("This operation was aborted"));
            }
            let manifest_path = join(&[&result_directory, "result.json"]);
            immutable(&manifest_path, &json_file(&manifest))?;
            Ok(FinishedPr {
                directory: result_directory.clone(),
                manifest_path,
                status,
                manifest,
            })
        };
        attempt().map_err(|error| {
            // `rm(resultDirectory, { recursive: true, force: true })`; its own error is TypeScript's to throw
            let _ = std::fs::remove_dir_all(&result_directory);
            CliError::new(format!(
                "PR result was not promoted: {}. The input and the guide you wrote are kept; fix the cause or prepare the updated PR, then retry.",
                error.message
            ))
        })
    })
}
