//! Port of `packages/cli/src/commands/refs.ts`.

use serde_json::{json, Value};
use xpl_core::util::JsonMap;

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::CliResult;
use crate::format::plural;
use crate::ref_data::{
    build_ref_tree, parse_kinds, ref_tree_json, render_ref_tree, ImplKind, RefDirection, RefTree,
    RefTreeOptions, DEFAULT_MAX_CHILDREN,
};
use crate::repo::{open_workspace, OpenOptions};
use crate::target::{describe_target, resolve_target};

/// Entries printed by `xpl refs` before it cuts the tree (`--limit 0` prints everything).
pub const DEFAULT_REF_LIMIT: i64 = 200;

pub fn refs_command() -> CommandSpec {
    CommandSpec::new(
        "refs",
        "xpl refs <id> [--in|--out] [--kind <k>] [--depth <n>] [--max-children <n>] [--limit <n>] [--tests]",
        "List the references into or out of a symbol, with where each is",
        run,
    )
    .details([
        "Lists the references that leave (--out, the default) or enter (--in) an element, in source order:",
        "  <kind>  <other id>  (<file>:<line>, <precise|heuristic>)  +<offset>",
        "+<offset> counts lines from the start of the referencing symbol: +34..36 is the span {from: 34, to: 36}.",
        "Kinds: call, import, extends, implements, type-ref, read, write, request (a web request to a route).",
        "Heuristic references are hints, not proof. --depth n expands each other end in turn.",
        "Under a call of an interface or a base method, --out lists its implementations and overrides.",
        "Implementations in test files are left out unless --tests.",
    ])
    .option(OptionDef::boolean("in", "References into the element (who uses it)"))
    .option(OptionDef::boolean("out", "References out of the element (what it uses); the default"))
    .option(OptionDef::string("kind", "<k>", "Only these kinds, comma-separated (call, import, extends, type-ref, ...)").multiple())
    .option(OptionDef::string("depth", "<n>", "Levels to expand (default 1)"))
    .option(OptionDef::string("max-children", "<n>", format!("At most n references under each line of a hierarchy (default {DEFAULT_MAX_CHILDREN}, 0 = all)")))
    .option(OptionDef::string("limit", "<n>", format!("Cut the tree after n lines (default {DEFAULT_REF_LIMIT}, 0 = no limit)")))
    .option(OptionDef::boolean("tests", "Also list implementations in test files (test doubles are hidden by default)"))
    .positional(PositionalSpec::new("id"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let want_in = args.flag("in");
    let want_out = args.flag("out");
    let directions: &[RefDirection] = if want_in && want_out {
        &[RefDirection::Out, RefDirection::In]
    } else if want_in {
        &[RefDirection::In]
    } else {
        &[RefDirection::Out]
    };
    let kinds = parse_kinds(&args.list("kind"))?;
    let depth = args.int_bounds("depth", Some(1), None)?.unwrap_or(1);
    let limit = args.int("limit")?.unwrap_or(DEFAULT_REF_LIMIT);
    let max_children = args.int("max-children")?.unwrap_or(DEFAULT_MAX_CHILDREN);
    let ws = open_workspace(ctx, OpenOptions::default())?;
    let target = resolve_target(&ws.model, args.positional(0).unwrap_or(""))?;

    let trees: Vec<(RefDirection, RefTree)> = directions
        .iter()
        .map(|direction| {
            (
                *direction,
                build_ref_tree(
                    &ws.model,
                    &target,
                    *direction,
                    RefTreeOptions {
                        depth,
                        limit,
                        max_children: Some(max_children),
                        tests: args.flag("tests"),
                        kinds: kinds.as_ref(),
                    },
                ),
            )
        })
        .collect();

    if ctx.json {
        let mut data = JsonMap::new();
        data.insert("id".to_string(), json!(target.id()));
        data.insert("depth".to_string(), json!(depth));
        if let Some(kinds) = &kinds {
            data.insert("kinds".to_string(), kinds.to_json());
        }
        for (direction, tree) in &trees {
            data.insert(
                direction.as_str().to_string(),
                Value::Array(ref_tree_json(&tree.nodes)),
            );
        }
        let mut totals = JsonMap::new();
        for (direction, tree) in &trees {
            totals.insert(direction.as_str().to_string(), json!(tree.total));
        }
        data.insert("totals".to_string(), Value::Object(totals));
        if trees.iter().any(|(_, tree)| tree.more > 0) {
            let mut more = JsonMap::new();
            for (direction, tree) in trees.iter().filter(|(_, tree)| tree.more > 0) {
                more.insert(direction.as_str().to_string(), json!(tree.more));
            }
            data.insert("moreChildren".to_string(), Value::Object(more));
        }
        data.insert(
            "truncated".to_string(),
            json!(trees.iter().any(|(_, tree)| tree.truncated)),
        );
        data.insert(
            "hiddenTestImplementations".to_string(),
            json!(trees
                .iter()
                .map(|(_, tree)| tree.hidden_tests)
                .sum::<usize>()),
        );
        data.insert(
            "hiddenTestOverrides".to_string(),
            json!(trees
                .iter()
                .map(|(_, tree)| tree.hidden_test_overrides)
                .sum::<usize>()),
        );
        ctx.emit(Value::Object(data));
        return Ok(0);
    }

    let mut lines = vec![describe_target(&target, Some(ws.texts()))];
    for (direction, tree) in &trees {
        let direction = *direction;
        if tree.nodes.is_empty() {
            lines.push(format!(
                "{}: none{}",
                direction.as_str(),
                match &kinds {
                    Some(kinds) => format!(" (kind {})", kinds.join()),
                    None => String::new(),
                }
            ));
            continue;
        }
        let hops_of = |kind: ImplKind| {
            tree.nodes
                .iter()
                .filter(|n| n.entry.impl_kind() == Some(kind))
                .count()
        };
        let overrides = if direction == RefDirection::In {
            hops_of(ImplKind::Override)
        } else {
            0
        };
        // `tree.hops - overrides` is a number in TypeScript: it may go below zero
        let via_interface = tree.hops as i64 - overrides as i64;
        let mut via = String::new();
        if via_interface > 0 {
            via.push_str(&format!(", plus {via_interface} via interface"));
        }
        if overrides > 0 {
            via.push_str(&format!(", plus {overrides} via base class"));
        }
        lines.push(format!(
            "{} ({}{via}{}):",
            direction.as_str(),
            tree.total,
            if tree.truncated && tree.total > tree.nodes.len() {
                format!(", first {} shown", tree.nodes.len())
            } else {
                String::new()
            }
        ));
        render_ref_tree(
            &tree.nodes,
            direction,
            target.id(),
            1,
            tree.more,
            &mut lines,
        );
        if tree.truncated {
            lines.push(format!(
                "  ... cut after {limit} lines; use --limit 0, --kind, or a smaller --depth"
            ));
        }
    }
    let hidden: usize = trees.iter().map(|(_, tree)| tree.hidden_tests).sum();
    if hidden > 0 {
        lines.push(format!(
            "({} in test files left out: test doubles; --tests lists them)",
            plural(hidden, "implementation")
        ));
    }
    let overrides: usize = trees
        .iter()
        .map(|(_, tree)| tree.hidden_test_overrides)
        .sum();
    if overrides > 0 {
        lines.push(format!(
            "({} in test files left out: test subclasses; --tests lists them)",
            plural(overrides, "override")
        ));
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}
