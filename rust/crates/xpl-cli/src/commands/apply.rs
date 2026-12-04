//! Port of `packages/cli/src/commands/apply.ts`.

use std::io::{IsTerminal, Read};

use serde_json::{json, Value};
use xpl_core::util::json_stringify_pretty_map;
use xpl_core::{apply_patch, Actor, ApplyOptions, Explainer, IssueCode, IssueSeverity};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::{issue_summary, plural, render_issues};
use crate::fsutil::{atomic_write, parse_json, read_text_file, with_file_lock};
use crate::node_path::resolve;
use crate::repo::{
    load_explainer, open_workspace, resolve_explainer_path, LoadedExplainer, OpenOptions,
};

/// What `save` of [`with_locked_explainer`] is: write the next explainer in place of the loaded one.
pub type Save<'a> = &'a dyn Fn(&Explainer) -> CliResult<()>;

/// Both ordinary apply and reviewed revision acceptance load and publish under the same lock.
pub fn with_locked_explainer<T>(
    ctx: &Ctx,
    name: &str,
    job: impl FnOnce(&LoadedExplainer, Save<'_>) -> CliResult<T>,
) -> CliResult<T> {
    with_file_lock(&resolve_explainer_path(ctx, name)?, || {
        let loaded = load_explainer(ctx, name)?;
        let save = |next: &Explainer| -> CliResult<()> {
            atomic_write(&loaded.abs, &explainer_file(next))?;
            Ok(())
        };
        job(&loaded, &save)
    })
}

/// `jsonFile(explainer)`: an explainer as it is written.
pub fn explainer_file(explainer: &Explainer) -> String {
    format!("{}\n", json_stringify_pretty_map(&explainer.0))
}

fn default_read_stdin(arg: &str) -> CliResult<String> {
    if std::io::stdin().is_terminal() {
        return Err(CliError::new(format!(
            "the patch should come from stdin (`{arg}`), but stdin is a terminal: pipe the JSON in, or pass a file"
        )));
    }
    let mut bytes = Vec::new();
    // `for await (const chunk of process.stdin)`: a read error is thrown as it is
    std::io::stdin()
        .lock()
        .read_to_end(&mut bytes)
        .map_err(|error| CliError::other(error.to_string()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What [`read_patch`] returns: the patch, and where it came from (`stdin` or the file as given).
pub struct ReadPatch {
    pub patch: Value,
    pub label: String,
}

/// The patch of `<file|->`; `arg` is how the command spells stdin, for the error when stdin is a terminal.
/// TypeScript's default for `arg` is `"-"`.
pub fn read_patch(ctx: &Ctx, source: &str, arg: &str) -> CliResult<ReadPatch> {
    if source == "-" {
        let text = match &ctx.io.read_stdin {
            Some(read) => read()?,
            None => default_read_stdin(arg)?,
        };
        return Ok(ReadPatch {
            patch: parse_json(&text, "the patch on stdin")?,
            label: "stdin".to_string(),
        });
    }
    let path = resolve(&ctx.cwd, source);
    Ok(ReadPatch {
        patch: parse_json(
            &read_text_file(&path, "patch file")?,
            &format!("patch {source}"),
        )?,
        label: source.to_string(),
    })
}

pub fn apply_command() -> CommandSpec {
    CommandSpec::new(
        "apply",
        "xpl apply <explainer> <patch.json|-> [--actor llm|user] [--dry-run]",
        "Validate and apply a patch; print issues; exit 1 on error",
        run,
    )
    .details([
        "Checks a patch (JSON) and merges it into .explainer/<explainer>.explainer.json.",
        "On any error, nothing is written. `-` reads the patch from stdin; --dry-run only checks.",
        "Every error names the path into the patch and says how to fix it. A rejection exits 1.",
        "Elements, views and tours merge by id: fields you send replace, fields you omit stay.",
        "Arrays and objects replace wholesale: send the whole list. null clears an optional field.",
        "--actor llm (the default) never changes what the user wrote; such fields get a `protected` warning.",
        "The patch format, with templates and examples: reference/patch-format.md in the code-explainer skill.",
        "Exit codes: 0 applied or dry run passed; 1 rejected, everything protected, or fatal error; 2 usage error.",
    ])
    .option(OptionDef::string("actor", "llm|user", "Who is writing (default llm): llm never touches user-authored elements"))
    .option(OptionDef::boolean("dry-run", "Check the patch and print what would change; write nothing"))
    .positional(PositionalSpec::new("explainer"))
    .positional(PositionalSpec::new("patch.json|-"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let actor_name = args.choice("actor", &["llm", "user"])?.unwrap_or("llm");
    let actor = Actor::parse(actor_name).unwrap_or(Actor::Llm);
    let dry_run = args.flag("dry-run");
    let name = args.positional(0).unwrap_or_default();
    resolve_explainer_path(ctx, name)?;
    let ReadPatch { patch, label } = read_patch(ctx, args.positional(1).unwrap_or_default(), "-")?;
    with_locked_explainer(ctx, name, |loaded, save| {
        let ws = open_workspace(
            ctx,
            OpenOptions {
                explainer: Some(loaded),
                ..OpenOptions::default()
            },
        )?;
        let result = apply_patch(
            &loaded.explainer,
            &patch,
            &ws.model,
            ws.texts(),
            &ApplyOptions { actor },
        )?;
        let errors = result
            .issues
            .iter()
            .filter(|issue| issue.severity == IssueSeverity::Error)
            .count();
        let protected_issues: Vec<_> = result
            .issues
            .iter()
            .filter(|issue| issue.code == Some(IssueCode::Protected))
            .collect();
        let protected_ids: Vec<String> = xpl_core::util::unique(
            protected_issues
                .iter()
                .filter_map(|issue| issue.element_id.clone()),
        );
        // Everything the patch changes belongs to the user: that is not "no changes", it is a refusal.
        let all_protected = result.ok && result.changed.is_empty() && !protected_issues.is_empty();
        let write = result.ok && !dry_run && !result.changed.is_empty();
        if write {
            save(&result.explainer)?;
        }

        if ctx.json {
            let mut data = json!({
                "ok": result.ok && !all_protected,
                "applied": write,
                "dryRun": dry_run,
                "actor": actor_name,
                "path": loaded.rel,
                "changed": result.changed,
                "issues": serde_json::to_value(&result.issues).unwrap_or_default(),
            });
            let object = data.as_object_mut().expect("an object literal");
            if !protected_ids.is_empty() {
                object.insert("protectedIds".to_string(), json!(protected_ids));
            }
            if result.ok {
                if all_protected {
                    object.insert(
                        "error".to_string(),
                        Value::from(format!(
                            "nothing applied: {}",
                            protected_summary(&protected_ids)
                        )),
                    );
                }
            } else {
                object.insert(
                    "error".to_string(),
                    Value::from(format!(
                        "patch rejected: {}, nothing applied",
                        plural(errors, "error")
                    )),
                );
            }
            ctx.emit(data);
            return Ok(if result.ok && !all_protected { 0 } else { 1 });
        }

        let mut lines: Vec<String> = Vec::new();
        if !result.ok {
            lines.push(format!(
                "rejected: {}, nothing was applied to {} (patch from {label})",
                plural(errors, "error"),
                loaded.rel
            ));
            lines.extend(render_issues(&result.issues, Some(&loaded.name)));
            ctx.out(&lines.join("\n"));
            return Ok(1);
        }
        if all_protected {
            lines.push(format!(
                "nothing was applied to {} (patch from {label}): {}",
                loaded.rel,
                protected_summary(&protected_ids)
            ));
            lines.extend(render_issues(&result.issues, Some(&loaded.name)));
            lines.push(PROTECTED_ADVICE.join("\n"));
            ctx.out(&lines.join("\n"));
            return Ok(1);
        }
        if result.changed.is_empty() {
            lines.push(format!(
                "no changes: the patch matches {}{}",
                loaded.rel,
                if dry_run { " (dry run)" } else { "" }
            ));
        } else if dry_run {
            lines.push(format!(
                "dry run: the patch is valid and would change {} in {}; nothing written",
                plural(result.changed.len(), "id"),
                loaded.rel
            ));
        } else {
            lines.push(format!(
                "applied to {} (actor {actor_name}): {} changed",
                loaded.rel,
                plural(result.changed.len(), "id")
            ));
        }
        if !result.changed.is_empty() {
            lines.push("changed:".to_string());
            lines.extend(result.changed.iter().map(|id| format!("  {id}")));
        }
        if !result.issues.is_empty() {
            lines.push(format!("issues ({}):", issue_summary(&result.issues)));
            lines.extend(render_issues(&result.issues, Some(&loaded.name)));
        }
        // The warnings that matter most go last, where they are read.
        if !protected_ids.is_empty() {
            lines.push(format!(
                "skipped as protected ({}): the user owns those parts, so they stay as the user left them. \
                 That is not an error and not something to work around: {PROTECTED_ADVICE_SHORT}",
                protected_ids.join(", ")
            ));
        }
        ctx.out(&lines.join("\n"));
        Ok(0)
    })
}

/// "everything this patch changes is owned by the user (protected): a, b"
fn protected_summary(ids: &[String]) -> String {
    format!(
        "everything this patch would change is owned by the user (skipped as protected): {}",
        ids.join(", ")
    )
}

const PROTECTED_ADVICE_SHORT: &str =
    "put new content in a new view (new slug) or new elements, grow a user-curated view with includeAdd, or ask the user.";

const PROTECTED_ADVICE: [&str; 4] = [
    "what to do: the user's edits win over Claude's.",
    "  - new nodes for a view the user curated: put them in a NEW view (new slug), or add them with `includeAdd` (allowed even when the user owns `include`; a whole `include` and `includeRemove` are not),",
    "  - a summary or anchors the user rewrote: leave them, or ask the user (`--actor user` only for a change the user dictates),",
    "  - never re-create an element under another id to replace theirs.",
];
