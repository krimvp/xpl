//! Port of `packages/cli/src/commands/validate.ts`.

use serde_json::{json, Value};
use xpl_core::{
    validate_explainer, Issue, IssueCode, IssueSeverity, ValidateMode, ValidateOptions,
};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::CliResult;
use crate::format::{issue_summary, render_issues};
use crate::repo::{load_read_explainer, open_workspace, OpenOptions};

pub fn validate_command() -> CommandSpec {
    CommandSpec::new(
        "validate",
        "xpl validate [explainer] [--lenient]",
        "Check a guide against the index",
        run,
    )
    .details([
        "Checks the guide's ids, references and code links against the index and the files. A code link must",
        "still resolve (ok or moved), and an arrow your agent added must have one. The index must match the",
        "working tree: run `xpl index` and `xpl resolve <explainer> --write` after you change code. --lenient",
        "makes drifted or missing code links and a stale index warnings. With one guide in the repository,",
        "leave out its name.",
        "Exit codes: 0 no errors (warnings allowed), 1 errors, 2 usage error.",
    ])
    .option(OptionDef::boolean("lenient", "Drifted and missing code links, and gone ids, are warnings, not errors"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let loaded = load_read_explainer(ctx, args.positional(0), "validate")?;
    let mode = if args.flag("lenient") {
        ValidateMode::Lenient
    } else {
        ValidateMode::Strict
    };
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            defer_stale_warning: true,
            require_fresh_index: mode == ValidateMode::Strict,
            ..OpenOptions::default()
        },
    )?;
    let mut issues = validate_explainer(
        &loaded.explainer,
        &ws.model,
        ws.texts(),
        &ValidateOptions {
            mode: Some(mode),
            ..ValidateOptions::default()
        },
    )?;
    // the issue of a stale index is written with its keys in TypeScript's order: `code` before `message`
    let mut stale_issue = None;
    if let Some(stale) = &ws.stale {
        let severity = if mode == ValidateMode::Strict {
            IssueSeverity::Error
        } else {
            IssueSeverity::Warning
        };
        stale_issue = Some(json!({
            "severity": severity.as_str(),
            "path": "index",
            "code": "commit",
            "message": stale.message,
        }));
        issues.insert(
            0,
            Issue {
                severity,
                path: "index".to_string(),
                element_id: None,
                message: stale.message.clone(),
                code: Some(IssueCode::Commit),
                user_locked: None,
            },
        );
    }
    let errors = issues
        .iter()
        .filter(|issue| issue.severity == IssueSeverity::Error)
        .count();
    if ctx.json {
        let listed: Vec<Value> = issues
            .iter()
            .enumerate()
            .map(|(i, issue)| match (&stale_issue, i) {
                (Some(stale), 0) => stale.clone(),
                _ => serde_json::to_value(issue).unwrap_or(Value::Null),
            })
            .collect();
        ctx.emit(json!({
            "ok": errors == 0,
            "path": loaded.rel,
            "mode": mode.as_str(),
            "index": ws.index_rel,
            "errors": errors,
            "warnings": issues.len() - errors,
            "issues": listed,
        }));
        return Ok(if errors == 0 { 0 } else { 1 });
    }
    if issues.is_empty() {
        ctx.out(&format!(
            "ok: {} is valid ({}, index {}); no errors, no warnings",
            loaded.rel,
            mode.as_str(),
            ws.index().commit
        ));
        return Ok(0);
    }
    let mut lines = vec![format!(
        "{} ({}, index {}): {}",
        loaded.rel,
        mode.as_str(),
        ws.index().commit,
        issue_summary(&issues)
    )];
    lines.extend(render_issues(&issues, Some(&loaded.name)));
    ctx.out(&lines.join("\n"));
    Ok(if errors == 0 { 0 } else { 1 })
}
