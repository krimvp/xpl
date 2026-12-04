//! Port of `packages/cli/src/commands/lint.ts`.

use indexmap::IndexMap;
use serde_json::{json, Value};
use xpl_core::util::JsonMap;
use xpl_core::{
    apply_patch, validate_explainer, Actor, ApplyOptions, ExplainerModel, Issue, IssueCode,
    IssueSeverity, ValidateMode, ValidateOptions,
};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::commands::apply::{read_patch, ReadPatch};
use crate::context::Ctx;
use crate::errors::CliResult;
use crate::format::{plural, render_issues};
use crate::lint::{
    lint_explainer, LintElementKind, LintFinding, LintRule, LintSeverity, LINT_RULES,
};
use crate::repo::{load_read_explainer, open_workspace, OpenOptions, Workspace};

/// `(tour step)`, `(flow step in view:x)`: what an element is, after its id in the text output.
fn kind_text(f: &LintFinding) -> String {
    match f.kind {
        LintElementKind::Explainer => String::new(),
        LintElementKind::Step => format!(" (step in {})", f.view.as_deref().unwrap_or("a view")),
        LintElementKind::TourStep => " (tour step)".to_string(),
        kind => format!(" ({})", kind.as_str()),
    }
}

/// Findings grouped by element, in the order they were found (the order of the explainer).
fn by_element(findings: &[LintFinding]) -> IndexMap<&str, Vec<&LintFinding>> {
    let mut out: IndexMap<&str, Vec<&LintFinding>> = IndexMap::new();
    for finding in findings {
        out.entry(finding.element_id.as_str())
            .or_default()
            .push(finding);
    }
    out
}

/// `2 tours without a summary, 5 sentences over 25 words, ...`: the count per rule, in rule order.
fn count_line(findings: &[LintFinding]) -> String {
    let mut counts: IndexMap<LintRule, usize> = IndexMap::new();
    for f in findings {
        *counts.entry(f.rule).or_default() += 1;
    }
    LINT_RULES
        .iter()
        .filter_map(|(rule, _)| counts.get(rule).map(|n| format!("{} {n}", rule.as_str())))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A warning `xpl apply` would print with the patch. `from_patch` is false for a warning the guide had before the
/// patch (an index binding, older drift, older errors elsewhere): the patch cannot fix it, so it does not fail
/// lint.
struct ApplyIssue {
    issue: Issue,
    from_patch: bool,
}

impl ApplyIssue {
    fn to_value(&self) -> Value {
        let mut value = serde_json::to_value(&self.issue).unwrap_or_default();
        if let Some(map) = value.as_object_mut() {
            map.insert("fromPatch".into(), json!(self.from_patch));
        }
        value
    }
}

/// What the subject line and `--json` say about the patch.
struct PatchInfo {
    source: String,
    changed: Vec<String>,
    protected_ids: Vec<String>,
}

pub fn lint_command() -> CommandSpec {
    CommandSpec::new(
        "lint",
        "xpl lint [explainer] [--patch <file|->] [--warn-only] [--strict]",
        "Check the reader-facing text and the tour order; --patch checks a patch before you apply it",
        run,
    )
    .details([
        "Checks the text a reader sees against the writing rules of the skill (reference/writing.md).",
        "It also checks the tour: the big picture first, every box visited, where to go next at the end.",
        "Each finding names the element, the field, a short quote and a fix. The rules are listed in cli.md.",
        "--patch lints the guide as it would be after `xpl apply` and prints the warnings apply would print; nothing is written.",
        "Warnings the guide had before the patch (an old index binding) come last and do not change the exit code.",
        "Exit codes: 0 no findings; 1 any finding or a warning the patch causes (with --warn-only, only todo-left), or a rejected patch; 2 usage.",
    ])
    .option(OptionDef::string("patch", "<file|->", "Lint the guide as it would be after this patch (`-`: stdin); nothing is written"))
    .option(OptionDef::boolean("warn-only", "Exit 0 when every finding is a warning (a todo-left error still exits 1)"))
    .option(OptionDef::boolean("strict", "Exit 1 when there is any finding (the default; kept for older scripts)"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let strict = !args.flag("warn-only");
    let patch_source = args.str("patch");
    let read = match patch_source {
        None => None,
        Some(source) => Some(read_patch(ctx, source, "--patch -")?),
    };
    let loaded = load_read_explainer(ctx, args.positional(0), "lint")?;

    let mut explainer = loaded.explainer.clone();
    let mut ws: Option<Workspace> = None;
    let mut patch_info: Option<PatchInfo> = None;
    let mut apply_issues: Vec<ApplyIssue> = Vec::new();
    if let Some(ReadPatch { patch, label }) = &read {
        // The merge of `xpl apply` (core `applyPatch`), on a copy in memory: nothing is written.
        let opened = open_workspace(
            ctx,
            OpenOptions {
                explainer: Some(&loaded),
                ..OpenOptions::default()
            },
        )?;
        let result = apply_patch(
            &loaded.explainer,
            patch,
            &opened.model,
            opened.texts(),
            &ApplyOptions { actor: Actor::Llm },
        )?;
        if !result.ok {
            let errors = result
                .issues
                .iter()
                .filter(|issue| issue.severity == IssueSeverity::Error)
                .count();
            // the rejection as `xpl apply` prints it
            if ctx.json {
                ctx.emit(json!({
                    "ok": false,
                    "path": loaded.rel,
                    "patch": label,
                    "strict": strict,
                    "changed": [],
                    "issues": serde_json::to_value(&result.issues).unwrap_or_default(),
                    "error": format!("patch rejected: {}, nothing applied", plural(errors, "error")),
                }));
                return Ok(1);
            }
            let mut lines = vec![format!(
                "rejected: {}, nothing was applied to {} (patch from {label})",
                plural(errors, "error"),
                loaded.rel
            )];
            lines.extend(render_issues(&result.issues, Some(&loaded.name)));
            lines.push(format!(
                "nothing linted: fix the patch, then run `xpl lint {} --patch {}` again",
                loaded.name,
                patch_source.unwrap_or_default()
            ));
            ctx.out(&lines.join("\n"));
            return Ok(1);
        }
        let protected_ids = xpl_core::util::unique(
            result
                .issues
                .iter()
                .filter(|issue| issue.code == Some(IssueCode::Protected))
                .filter_map(|issue| issue.element_id.clone()),
        );
        patch_info = Some(PatchInfo {
            source: label.clone(),
            changed: result.changed.clone(),
            protected_ids,
        });
        let key = |issue: &Issue| {
            format!(
                "{}|{}|{}",
                issue.code.map(|code| code.as_str()).unwrap_or(""),
                issue.element_id.as_deref().unwrap_or(""),
                issue.message
            )
        };
        let before: std::collections::HashSet<String> = validate_explainer(
            &loaded.explainer,
            &opened.model,
            opened.texts(),
            &ValidateOptions {
                mode: Some(ValidateMode::Strict),
                ..ValidateOptions::default()
            },
        )?
        .iter()
        .map(key)
        .collect();
        apply_issues = result
            .issues
            .iter()
            .filter(|issue| issue.code != Some(IssueCode::Protected))
            .map(|issue| ApplyIssue {
                // the summary of older errors elsewhere has no path; an index binding is never the patch's
                from_patch: issue.code != Some(IssueCode::Commit)
                    && !issue.path.is_empty()
                    && !before.contains(&key(issue)),
                issue: issue.clone(),
            })
            .collect();
        explainer = result.explainer;
        ws = Some(opened);
    }

    // The index (when there is one) gives the boxes and arrows of each map; lint works without it.
    if ws.is_none() {
        ws = open_workspace(
            ctx,
            OpenOptions {
                explainer: Some(&loaded),
                skip_freshness_check: true,
                ..OpenOptions::default()
            },
        )
        .ok();
    }
    let model = ws
        .as_ref()
        .map(|ws| ExplainerModel::new(&explainer, &ws.model));
    let result = lint_explainer(&explainer, model.as_ref())?;
    let (findings, checked) = (&result.findings, result.checked);
    let errors = findings
        .iter()
        .filter(|f| f.severity == Some(LintSeverity::Error))
        .count();
    let patch_issues: Vec<Issue> = apply_issues
        .iter()
        .filter(|issue| issue.from_patch)
        .map(|issue| issue.issue.clone())
        .collect();
    let guide_issues: Vec<Issue> = apply_issues
        .iter()
        .filter(|issue| !issue.from_patch)
        .map(|issue| issue.issue.clone())
        .collect();
    let code = if (if strict {
        findings.len() + patch_issues.len()
    } else {
        errors
    }) > 0
    {
        1
    } else {
        0
    };
    let mut counts = JsonMap::new();
    for f in findings {
        let count = counts
            .get(f.rule.as_str())
            .and_then(Value::as_u64)
            .unwrap_or(0);
        counts.insert(f.rule.as_str().to_string(), json!(count + 1));
    }

    if ctx.json {
        let mut data = JsonMap::new();
        data.insert("ok".into(), json!(code == 0));
        data.insert("path".into(), json!(loaded.rel));
        if let Some(info) = &patch_info {
            data.insert("patch".into(), json!(info.source));
            data.insert("changed".into(), json!(info.changed));
            if !info.protected_ids.is_empty() {
                data.insert("protectedIds".into(), json!(info.protected_ids));
            }
            if !apply_issues.is_empty() {
                data.insert(
                    "applyIssues".into(),
                    Value::Array(apply_issues.iter().map(ApplyIssue::to_value).collect()),
                );
            }
        }
        data.insert("strict".into(), json!(strict));
        data.insert("checked".into(), json!(checked));
        data.insert("total".into(), json!(findings.len()));
        data.insert("counts".into(), Value::Object(counts));
        data.insert(
            "findings".into(),
            serde_json::to_value(findings).unwrap_or_default(),
        );
        ctx.emit(Value::Object(data));
        return Ok(code);
    }

    // `.explainer/x.explainer.json with patch p.json (3 ids changed, nothing written)`
    let subject = match &patch_info {
        Some(info) => format!(
            "{} with patch {} ({} changed, nothing written{})",
            loaded.rel,
            info.source,
            plural(info.changed.len(), "id"),
            if info.protected_ids.is_empty() {
                String::new()
            } else {
                format!("; skipped as protected: {}", info.protected_ids.join(", "))
            }
        ),
        None => loaded.rel.clone(),
    };
    let mut apply_lines: Vec<String> = Vec::new();
    if !patch_issues.is_empty() {
        apply_lines.push(String::new());
        apply_lines.push(format!(
            "`xpl apply` would warn ({}); fix {} in the patch now, because ids never change once applied:",
            patch_issues.len(),
            if patch_issues.len() == 1 { "it" } else { "them" }
        ));
        apply_lines.extend(render_issues(&patch_issues, Some(&loaded.name)));
    }
    if !guide_issues.is_empty() {
        apply_lines.push(String::new());
        apply_lines.push(format!(
            "`xpl apply` will also warn ({}), about the guide, not this patch:",
            guide_issues.len()
        ));
        apply_lines.extend(render_issues(&guide_issues, Some(&loaded.name)));
    }
    if findings.is_empty() {
        let mut lines = vec![format!(
            "{}{subject}: {} checked, no findings",
            if code == 0 && patch_issues.is_empty() {
                "ok: "
            } else {
                ""
            },
            plural(checked, "text")
        )];
        lines.extend(apply_lines);
        ctx.out(&lines.join("\n"));
        return Ok(code);
    }
    let mut lines = vec![format!("{subject}: {} checked", plural(checked, "text"))];
    let grouped = by_element(findings);
    for (element_id, list) in &grouped {
        lines.push(String::new());
        lines.push(format!("{element_id}{}", kind_text(list[0])));
        for f in list {
            lines.push(format!(
                "  {}  {}{}: {}",
                f.field,
                if f.severity == Some(LintSeverity::Error) {
                    "error "
                } else {
                    ""
                },
                f.rule.as_str(),
                f.message
            ));
            lines.push(format!("    \"{}\"", f.quote));
            lines.push(format!("    fix: {}", f.hint));
        }
    }
    let elements = grouped.len();
    lines.push(String::new());
    lines.push(format!(
        "{} in {} ({}){}",
        plural(findings.len(), "finding"),
        plural(elements, "element"),
        count_line(findings),
        if strict {
            if errors > 0 {
                format!("; {} (todo-left)", plural(errors, "error"))
            } else {
                "; fix them, or keep one on purpose (say why) and run with --warn-only".to_string()
            }
        } else if errors > 0 {
            format!(
                "; {} (todo-left): exit 1 even with --warn-only",
                plural(errors, "error")
            )
        } else {
            "; warnings only (--warn-only)".to_string()
        }
    ));
    lines.extend(apply_lines);
    ctx.out(&lines.join("\n"));
    Ok(code)
}
