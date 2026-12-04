//! Port of `packages/cli/src/commands/health.ts`.

use indexmap::IndexMap;
use serde_json::{json, Value};
use xpl_core::util::{set_field, utf16_len};
use xpl_core::{health_check, HealthFinding, HealthSeverity, HEALTH_LARGE_FILE_LINES};

use crate::args::Args;
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::CliResult;
use crate::format::plural;
use crate::repo::{open_workspace, OpenOptions};

const DISCLAIMER: &str = "a quick check, not a security audit";

pub fn health_command() -> CommandSpec {
    CommandSpec::new(
        "health",
        "xpl health",
        "Check quickly for committed secrets, files over 1,000 lines and files that may be unused",
        run,
    )
    .details([
        "Lists common problems, each with its file and line, a severity, why it matters and a fix.".to_string(),
        "It finds keys and passwords in the code (masked), secrets sent to the browser and committed .env files.".to_string(),
        format!("It also finds code files over {} lines and code files nothing else uses: a guess from the index's references and the file paths other files name (an HTML script tag, package.json); a Go file counts with its package.", locale_en(HEALTH_LARGE_FILE_LINES)),
        "Run `xpl index` first. Tests, fixtures, docs and examples get a lower severity for key shapes.".to_string(),
        "It is a quick check, not a security audit. Exit codes: 0 a report, 1 no index, 2 usage error.".to_string(),
    ])
}

/// `n.toLocaleString("en")` for a whole number: groups of three digits, separated by commas.
fn locale_en(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

pub fn run(ctx: &Ctx, _args: &Args) -> CliResult {
    let ws = open_workspace(ctx, OpenOptions::default())?;
    let report = health_check(&ws.model, ws.texts());
    if ctx.json {
        let mut data = json!({
            "index": ws.index_rel,
            "commit": ws.index().commit,
            "note": DISCLAIMER,
        });
        if let (Value::Object(data), Ok(Value::Object(report))) =
            (&mut data, serde_json::to_value(&report))
        {
            for (key, value) in report {
                set_field(data, &key, value);
            }
        }
        ctx.emit(data);
        return Ok(0);
    }
    let counts = report.counts;
    let mut lines = vec![
        format!("Health of {}: {DISCLAIMER}.", plural(report.files, "file")),
        format!(
            "{} high, {} medium, {} low",
            counts.high, counts.medium, counts.low
        ),
    ];
    for severity in [
        HealthSeverity::High,
        HealthSeverity::Medium,
        HealthSeverity::Low,
    ] {
        let findings: Vec<&HealthFinding> = report
            .findings
            .iter()
            .filter(|f| f.severity == severity)
            .collect();
        if !findings.is_empty() {
            lines.push(String::new());
            lines.extend(section(severity, &findings));
        }
    }
    for note in &report.notes {
        lines.push(String::new());
        lines.push(format!("note: {note}"));
    }
    if report.findings.is_empty() {
        lines.push(String::new());
        lines.push("No findings. A clean report does not mean the code is safe.".to_string());
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}

/// `text.padEnd(width)`, counting UTF-16 units.
fn pad_end(text: &str, width: usize) -> String {
    let len = utf16_len(text);
    format!("{text}{}", " ".repeat(width.saturating_sub(len)))
}

/// One severity: findings that share an explanation are listed together, then why and the fix once.
fn section(severity: HealthSeverity, findings: &[&HealthFinding]) -> Vec<String> {
    let mut groups: IndexMap<&str, Vec<&HealthFinding>> = IndexMap::new();
    for finding in findings {
        groups
            .entry(finding.explanation.as_str())
            .or_default()
            .push(finding);
    }
    let width = findings
        .iter()
        .map(|f| utf16_len(&format!("{}:{}", f.file, f.line)))
        .max()
        .unwrap_or(0);
    let name = severity.as_str();
    let mut chars = name.chars();
    let title = match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    };
    let mut out = vec![format!("{title} ({})", findings.len())];
    for group in groups.values() {
        for f in group {
            let hint = match &f.hint {
                Some(hint) => format!(" ({hint})"),
                None => String::new(),
            };
            out.push(format!(
                "  {}  {}{hint}",
                pad_end(&format!("{}:{}", f.file, f.line), width),
                f.title
            ));
        }
        out.push(format!("    Why: {}", group[0].explanation));
        out.push(format!("    Fix: {}", group[0].fix));
    }
    out
}
