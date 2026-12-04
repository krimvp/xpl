//! Port of `packages/cli/src/commands/guides.ts`.

use serde_json::json;

use crate::args::Args;
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::CliResult;
use crate::guide_library::{local_guide_catalog, CatalogGuide};

pub fn guides_command() -> CommandSpec {
    CommandSpec::new(
        "guides",
        "xpl guides",
        "List the local guides with their title, question, reader and commits",
        run,
    )
    .details([
        "Lists each guide in .explainer/ with its title, question, reader and the commits it was made from.",
        "It needs no index and no service. The list does not say whether a guide is ready or up to date:",
        "run `xpl ready` or `xpl status <name>` for that. A guide with bad metadata is still listed, by its",
        "file, and reported. Exit codes: 0 a list (also an empty one), 1 a file unreadable or with bad metadata.",
    ])
}

pub fn run(ctx: &Ctx, _args: &Args) -> CliResult {
    let catalog = local_guide_catalog(ctx)?;
    if ctx.json {
        ctx.emit(json!({ "ok": catalog.errors.is_empty(), "guides": catalog.guides, "errors": catalog.errors }));
    } else {
        let mut lines: Vec<String> = catalog
            .guides
            .iter()
            .map(|g| match g {
                CatalogGuide::Invalid { id, path, .. } => format!("{id}\n  {path}"),
                CatalogGuide::Guide {
                    descriptor: g,
                    path,
                } => {
                    let mut lines = vec![format!(
                        "{}  (scope: {}; source {}; index {})",
                        g.title, g.kind, g.commit, g.index_commit
                    )];
                    if let Some(audience) = g
                        .audience
                        .as_deref()
                        .filter(|audience| !audience.is_empty())
                    {
                        lines.push(format!("  audience: {audience}"));
                    }
                    lines.extend(g.questions.iter().map(|q| format!("  question: {q}")));
                    lines.push(format!("  {path}"));
                    lines.join("\n")
                }
            })
            .collect();
        lines.extend(
            catalog
                .errors
                .iter()
                .map(|e| format!("{}: unavailable ({})", e.id, e.error)),
        );
        ctx.out(&if lines.is_empty() {
            "no local guides; make one with `xpl start <name> --question <question> --audience <reader>`".to_string()
        } else {
            lines.join("\n")
        });
    }
    Ok(if catalog.errors.is_empty() { 0 } else { 1 })
}
