//! Port of `packages/cli/src/commands/pr.ts`.
//!
//! Ported so far: `prepare` and `cleanup`, and the checks of the command line before each action (they need
//! `pr.rs` and `pr_checkout.rs` only). `create`, `finish`, `link` and `check-link` need `pr-creation.ts` and
//! `pr-link.ts`, which are not ported yet: they say so (the block marked below).

use serde_json::json;

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::pr::{parse_pr, resolve_pr};
use crate::pr_checkout::{cleanup_pr, pr_cache_directory, prepare_pr};
use regex::Regex;
use std::sync::LazyLock;

static GUIDE_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("a valid pattern"));

pub fn pr_command() -> CommandSpec {
    CommandSpec::new(
        "pr",
        "xpl pr prepare|check-link <PR> [<number>] [--cache-dir <dir>] [--precise auto|off|require] | xpl pr create <PR> [<number>] --name <guide> --audience <reader> --question <question> [--skill-dir <folder>] [--cache-dir <dir>] [--precise auto|off|require] | xpl pr finish <input-directory> [--note <reason>] [--require-review] [--cache-dir <dir>] | xpl pr cleanup <input-directory> [--cache-dir <dir>] | xpl pr link <staged-dir> --url <base-url> --visibility team|public",
        "Create a source-backed PR guide through the installed skill and check its result",
        run,
    )
    .details([
        "<PR> is a pull request URL, owner/repo#number, or owner/repo and a number. Uses your gh and git access.",
        "prepare fetches base and head into a new checkout outside your tree and writes input.json.",
        "create also needs --name, --audience and --question, and prints the task for your agent.",
        "finish checks the guide's readiness and the PR's commits, then writes result.json.",
        "cleanup removes a marked input folder from the cache.",
        "link points one PR comment at a staged folder; check-link marks that comment outdated after new commits.",
        "Exit codes: 0 done, 1 superseded or failed, 2 invalid input or options.",
    ])
    .option(OptionDef::string("name", "<guide>", "New guide name for create"))
    .option(OptionDef::string("audience", "<reader>", "Who the new guide is for"))
    .option(OptionDef::string("question", "<question>", "The question the new guide answers"))
    .option(OptionDef::string("skill-dir", "<folder>", "The folder of the installed code-explainer skill"))
    .option(OptionDef::string("note", "<reason>", "Finish: write why you keep a warning or leave something out"))
    .option(OptionDef::boolean("require-review", "Finish: fail unless a person reviewed the current text"))
    .option(OptionDef::string("cache-dir", "<dir>", "Folder for checkouts and inputs, outside your checkout"))
    .option(OptionDef::string("precise", "auto|off|require", "Reference analysis of the head (default off)"))
    .option(OptionDef::string("url", "<base-url>", "Link: where the team serves the staged folder"))
    .option(OptionDef::string("visibility", "team|public", "Link: who can read that destination (required)"))
    .positional(PositionalSpec::new("action"))
    .positional(PositionalSpec::new("input"))
    .positional(PositionalSpec::optional("number"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let action = args.positional(0);
    let precise = args
        .choice("precise", &["off", "auto", "require"])?
        .unwrap_or("off");
    if ctx.index_option.is_some() {
        return Err(CliError::usage(
            "xpl pr builds its own head index; --index is not accepted",
        ));
    }
    // `args.positionals[2] || args.str("precise")`: an empty value counts as not given
    let given = |value: Option<&str>| value.is_some_and(|value| !value.is_empty());
    if action == Some("cleanup") {
        if given(args.positional(2)) || given(args.str("precise")) {
            return Err(CliError::usage(
                "cleanup takes one owned directory and no --precise option",
            ));
        }
        let cache = pr_cache_directory(ctx, args.str("cache-dir"))?;
        let input = args.positional(1).unwrap_or_default();
        cleanup_pr(ctx, input, &cache)?;
        if ctx.json {
            ctx.emit(json!({ "cleaned": input }));
        } else {
            ctx.out(&format!("removed owned PR input: {input}"));
        }
        return Ok(0);
    }
    // ─── Not ported yet: link, check-link, finish (pr-link.ts, pr-creation.ts) ──────────────────
    if action == Some("link") {
        let url = args.str("url");
        let visibility = args.choice("visibility", &["team", "public"])?;
        if !given(url) || visibility.is_none() || given(args.positional(2)) {
            return Err(CliError::usage(
                "link takes one staged folder, --url <base-url> and --visibility team|public",
            ));
        }
        return not_ported("pr link");
    }
    if action == Some("check-link") {
        parse_pr(args.positional(1).unwrap_or_default(), args.positional(2))?;
        return not_ported("pr check-link");
    }
    if action == Some("finish") {
        if given(args.positional(2)) || given(args.str("precise")) {
            return Err(CliError::usage(
                "finish takes one owned input directory and no --precise option",
            ));
        }
        pr_cache_directory(ctx, args.str("cache-dir"))?;
        return not_ported("pr finish");
    }
    // ─── End of what is not ported yet ──────────────────────────────────────────────────────────
    if action != Some("prepare") && action != Some("create") {
        return Err(CliError::usage(
            "use xpl pr prepare/create for a GitHub PR, finish for an authored input, cleanup for an owned input, or link/check-link for its preview comment",
        ));
    }
    let blank = |name: &str| {
        args.str(name)
            .is_none_or(|value| xpl_core::util::js_trim(value).is_empty())
    };
    if action == Some("create")
        && (!GUIDE_NAME.is_match(args.str("name").unwrap_or_default())
            || blank("audience")
            || blank("question"))
    {
        return Err(CliError::usage(
            "create requires --name <new-guide>, --audience <reader> and --question <intent>",
        ));
    }
    let input = parse_pr(args.positional(1).unwrap_or_default(), args.positional(2))?;
    let cache = pr_cache_directory(ctx, args.str("cache-dir"))?;
    let pr = resolve_pr(&input, &ctx.cwd, &ctx.env, ctx.io.signal.as_ref())?;
    let prepared = prepare_pr(ctx, &pr, &cache, precise)?;
    // ─── Not ported yet: create hands the input to the installed skill (pr-creation.ts) ─────────
    if action == Some("create") {
        return not_ported("pr create");
    }
    // ─── End of what is not ported yet ──────────────────────────────────────────────────────────
    for warning in &prepared.manifest.warnings {
        ctx.warn(warning);
    }
    if ctx.json {
        ctx.emit(json!({
            "directory": prepared.directory,
            "repository": prepared.repository,
            "manifestPath": prepared.manifest_path,
            "pr": pr,
        }));
    } else {
        ctx.out(&format!(
            "prepared {}\nbase: {}\nhead: {}\nrepository: {}\ninput manifest: {}\nWrote the input only. To hand it to your agent, run `xpl pr create`.",
            pr.url, pr.base.sha, pr.head.sha, prepared.repository, prepared.manifest_path
        ));
    }
    Ok(0)
}
