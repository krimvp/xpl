//! Port of `packages/cli/src/commands/new.ts`.

use serde_json::{json, Value};
use xpl_core::util::js_trim;
use xpl_core::{create_explainer, CreateExplainerOptions};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::commands::apply::explainer_file;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, display_path, with_file_lock};
use crate::node_path::join;
use crate::repo::{open_workspace, OpenOptions, EXPLAINER_DIR, EXPLAINER_SUFFIX};
use crate::repo_name::{detect_repo_name, RepoName};

/// `job-runner` -> `Job runner`.
fn humanize(name: &str) -> String {
    let mut spaced = String::new();
    let mut in_run = false;
    for c in name.chars() {
        if matches!(c, '.' | '_' | '-') {
            if !in_run {
                spaced.push(' ');
            }
            in_run = true;
        } else {
            spaced.push(c);
            in_run = false;
        }
    }
    let words = js_trim(&spaced);
    let mut chars = words.chars();
    match chars.next() {
        None => name.to_string(),
        Some(first) => first.to_uppercase().chain(chars).collect(),
    }
}

/// `/^[A-Za-z0-9][A-Za-z0-9._-]*$/`
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn new_command() -> CommandSpec {
    CommandSpec::new(
        "new",
        "xpl new <name> [--title <title>] [--repo <name>] [--url <url>]",
        "Create an empty guide, .explainer/<name>.explainer.json, bound to the index",
        run,
    )
    .details([
        "Creates an empty guide bound to the index. It does not overwrite a file that exists.",
        "Fill it with `xpl apply <name> patch.json`.",
        "The repository name is --repo, else package.json, go.mod, pyproject.toml, Cargo.toml, pom.xml, the git remote or the folder.",
        "--url records where the repository lives. xpl never takes it from the git remote, which can hold secrets.",
    ])
    .option(OptionDef::string("title", "<title>", "Guide title (default: the name, humanized)"))
    .option(OptionDef::string("repo", "<name>", "Repository name (default: read from the project files, git or the folder)"))
    .option(OptionDef::string("url", "<url>", "Repository URL to record (default: none)"))
    .positional(PositionalSpec::new("name"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let given = args.positional(0).unwrap_or_default();
    let name = given.strip_suffix(EXPLAINER_SUFFIX).unwrap_or(given);
    if !valid_name(name) {
        return Err(CliError::usage(format!(
            "invalid guide name \"{given}\": use letters, digits, \".\", \"_\" and \"-\", starting with a letter or digit"
        )));
    }
    let path = join(&[
        &ctx.root,
        EXPLAINER_DIR,
        &format!("{name}{EXPLAINER_SUFFIX}"),
    ]);
    let rel = display_path(&ctx.root, &path);
    let exists = || std::fs::metadata(&path).is_ok();
    let refuse = || {
        CliError::new(format!(
            "{rel} already exists; not overwriting it. Pick another name, or change it with `xpl apply {name} patch.json`."
        ))
    };
    if exists() {
        return Err(refuse());
    }
    let repo_option = args.str("repo");
    if repo_option.is_some_and(|repo| js_trim(repo).is_empty()) {
        return Err(CliError::usage("--repo must not be empty"));
    }
    let url = args.str("url").map(js_trim);
    if url == Some("") {
        return Err(CliError::usage("--url must not be empty"));
    }
    let ws = open_workspace(ctx, OpenOptions::default())?;
    let title = match args.str("title") {
        Some(title) => title.to_string(),
        None => humanize(name),
    };
    let repo = match repo_option {
        Some(repo) => RepoName {
            name: js_trim(repo).to_string(),
            source: "--repo".to_string(),
        },
        None => detect_repo_name(&ctx.root),
    };
    let explainer = create_explainer(CreateExplainerOptions {
        title: &title,
        repo_name: &repo.name,
        repo_url: url,
        index: &ws.model,
        index_path: &ws.index_rel,
    });
    with_file_lock(&path, || {
        if exists() {
            return Err(refuse());
        }
        atomic_write(&path, &explainer_file(&explainer))?;
        Ok(())
    })?;
    if ctx.json {
        let mut repo_value = json!({ "name": repo.name, "source": repo.source });
        if let (Some(url), Some(object)) = (url, repo_value.as_object_mut()) {
            object.insert("url".to_string(), Value::from(url));
        }
        ctx.emit(json!({
            "path": rel,
            "name": name,
            "title": title,
            "repo": repo_value,
            "index": { "path": ws.index_rel, "commit": ws.index().commit },
        }));
        return Ok(0);
    }
    ctx.out(
        &[
            format!(
                "created {rel} (title \"{title}\", index {}, commit {})",
                ws.index_rel,
                ws.index().commit
            ),
            format!(
                "repo: {} ({}){}",
                repo.name,
                repo.source,
                url.map(|url| format!(", {url}")).unwrap_or_default()
            ),
            format!(
                "next: `xpl draft path|repo|map|data|... {name} -o <file>` drafts the structure; write its TODOs, then `xpl apply {name} <file>`"
            ),
        ]
        .join("\n"),
    );
    Ok(0)
}
