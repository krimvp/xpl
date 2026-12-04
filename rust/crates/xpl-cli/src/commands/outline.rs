//! Port of `packages/cli/src/commands/outline.ts`.

use serde_json::{json, Value};
use xpl_core::util::JsonMap;
use xpl_core::SymbolKind;

use crate::args::{Args, OptionDef};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::editor_line_count;
use crate::outline_tree::{
    build_outline, outline_has_code, outline_json, outline_notes, render_outline, OutlineOptions,
    OutlineType, SYMBOL_KINDS,
};
use crate::repo::{open_workspace, OpenOptions};
use crate::repo_name::detect_repo_name;
use crate::target::{resolve_target, Target, REPO_TARGET};

/// Lines `xpl outline` prints before it cuts the tree (`--limit 0` prints everything).
pub const DEFAULT_OUTLINE_LINES: i64 = 400;

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub fn outline_command() -> CommandSpec {
    CommandSpec::new(
        "outline",
        "xpl outline [--under <id>] [--depth <n>] [--kind <k,...>] [--keys] [--limit <n>]",
        "List the folders, files and symbols with their kind, lines and fan-in/fan-out",
        run,
    )
    .details([
        "One line per element: <id>  <kind>  <first>-<last line>  in=<fan-in> out=<fan-out>.",
        "Paste the ids into patches (sym:src/a.ts#A.b) or into other commands.",
        "in and out count the references into and out of the subtree, not the ones that stay inside it.",
        "`recursive` marks a symbol that calls itself. [+n] marks n children below the depth limit.",
        "A chain of folders that each hold only one folder (src/main/java/app) is one row.",
        "A field shows as `field` and a Go struct as `struct`; --kind takes both, --json keeps `variable` and `class`.",
        "Ruby modules and PHP namespaces show as `other`; a constant in a class shows as `field`.",
        "With --kind, the folders, files and symbols that hold a match are listed too.",
    ])
    .option(OptionDef::string("under", "<id>", "Start at this dir, file or symbol (default: the repo)"))
    .option(OptionDef::string("depth", "<n>", "Levels below the start (default 2, or down to the first code file; with --kind, all)"))
    .option(OptionDef::boolean("keys", "Also show config keys (yaml/json/toml)"))
    .option(OptionDef::string("kind", "<k,...>", format!("Only these kinds: {}", SYMBOL_KINDS.join(", "))).multiple())
    .option(OptionDef::string("limit", "<n>", format!("Print at most n lines (default {DEFAULT_OUTLINE_LINES}, 0 = no limit)")))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let kinds = parse_kinds(&args.list("kind"))?;
    // the kinds as the user typed them (`field`, not the stored `variable`), for the footer
    let typed_kinds = args
        .list("kind")
        .iter()
        .map(|raw| raw.to_lowercase())
        .collect::<Vec<String>>()
        .join(",");
    // a search by kind is for the matches, wherever they are: no depth limit unless one is given
    let depth = args
        .int("depth")?
        .unwrap_or(if kinds.is_some() { MAX_SAFE_INTEGER } else { 2 });
    let limit = args.int("limit")?.unwrap_or(DEFAULT_OUTLINE_LINES);
    let under = args.str("under");
    let ws = open_workspace(ctx, OpenOptions::default())?;
    let target = match under {
        Some(under) => resolve_target(&ws.model, under)?,
        None => REPO_TARGET,
    };
    // Asking for the keys of a config key (or below), or for the kind `key`, is asking to see them.
    let root_is_key =
        matches!(&target, Target::Symbol { symbol, .. } if symbol.kind == SymbolKind::Key);
    let keys = args.flag("keys")
        || root_is_key
        || kinds
            .as_ref()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "key"));
    let repo_name = detect_repo_name(&ctx.root).name;
    let file_lines = |path: &str| -> Option<i64> {
        let lines = ws.texts().lines(path)?;
        Some(editor_line_count(Some(&lines), lines.line_count() as i64))
    };
    let outline = |levels: i64| {
        build_outline(
            &ws.model,
            target.id(),
            &OutlineOptions {
                depth: levels,
                keys,
                repo_name: &repo_name,
                kinds: kinds.as_deref(),
                file_lines: Some(&file_lines),
            },
        )
    };
    let mut shown = depth;
    let mut tree = outline(shown);
    // the default depth goes on down until a code file shows (deep in src/main/java/<package>, say)
    let deepen = args.int("depth")?.is_none() && kinds.is_none();
    while deepen && !outline_has_code(&tree) && outline_notes(&tree).cut && shown < 8 {
        shown += 1;
        tree = outline(shown);
    }
    if ctx.json {
        let mut data = JsonMap::new();
        data.insert("index".to_string(), json!(ws.index_rel));
        data.insert("commit".to_string(), json!(ws.index().commit));
        // with --kind and no --depth: every level (no number to report)
        if shown != MAX_SAFE_INTEGER {
            data.insert("depth".to_string(), json!(shown));
        }
        if let Some(kinds) = &kinds {
            data.insert("kinds".to_string(), json!(kinds));
        }
        data.insert("tree".to_string(), outline_json(&tree));
        ctx.emit(Value::Object(data));
        return Ok(0);
    }
    let all = render_outline(&tree);
    let total = all.len();
    let mut lines = all;
    if limit > 0 {
        lines.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    if lines.len() < total {
        lines.push(format!(
            "... {} more lines; narrow it with --under <id> or a smaller --depth, or use --limit 0",
            total - lines.len()
        ));
    }
    let notes = outline_notes(&tree);
    let mut legend: Vec<String> = Vec::new();
    if notes.cut {
        legend.push(
            "[+n]: n children below the depth limit (raise --depth, or --under <id> to open one)"
                .to_string(),
        );
    }
    if notes.hidden_keys {
        legend.push("[n keys hidden]: config keys are hidden; --keys lists them".to_string());
    }
    if let Some(kinds) = &kinds {
        // the root may be the match itself (a method asked for by id)
        let matches = !tree.children.is_empty()
            || tree.more > 0
            || (tree.node_type == OutlineType::Symbol && kinds.contains(&tree.kind));
        legend.push(if matches {
            format!("--kind {typed_kinds}: only symbols of these kinds, plus the dirs, files and parent symbols that contain them")
        } else {
            format!(
                "no symbol of kind {} under {}",
                typed_kinds.replace(',', ", "),
                tree.id
            )
        });
    }
    if !legend.is_empty() {
        lines.push(String::new());
        lines.extend(legend);
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}

/// `--kind`: symbol kinds, repeated or comma-separated. A set in the order given.
fn parse_kinds(values: &[String]) -> CliResult<Option<Vec<String>>> {
    if values.is_empty() {
        return Ok(None);
    }
    let mut out: Vec<String> = Vec::new();
    for raw in values {
        // Go's words for what the index stores as a class and a variable (`kind_word`)
        let lower = raw.to_lowercase();
        let kind = match lower.as_str() {
            "struct" => "class".to_string(),
            "field" => "variable".to_string(),
            _ => lower,
        };
        if !SYMBOL_KINDS.contains(&kind.as_str()) {
            return Err(CliError::usage(format!(
                "unknown symbol kind \"{raw}\" (expected: {}; Go: struct, field)",
                SYMBOL_KINDS.join(", ")
            )));
        }
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    Ok(Some(out))
}
