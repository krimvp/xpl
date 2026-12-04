//! Port of `packages/cli/src/commands/bundle.ts`.

use indexmap::IndexSet;
use serde::Serialize;
use serde_json::{json, Value};
use xpl_core::util::{js_string, json_stringify, JsonMap};
use xpl_core::{
    describe_change as describe_change_range, inject_bundle, pack_index, suggest_ids,
    SerializeOptions,
};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::bundle_data::{
    collect_base_files, collect_files, default_index_choice, describe_drift, embed_index,
    make_bundle, BaseFiles, Boundary, BoundaryReason, BundleParts, CollectOptions, CollectedFiles,
    EmbedOptions, EmbeddedIndex, FilesChoice, IndexChoice, BOUNDARY_MAX,
};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::{format_bytes, list_text, plural};
use crate::fsutil::atomic_write;
use crate::guide_library::{
    guide_snapshot, SnapshotOptions, LIBRARY_MAX_BYTES, LIBRARY_MAX_GUIDES,
};
use crate::node_path::resolve;
use crate::readiness::{describe_readiness, workspace_readiness};
use crate::repo::{load_read_explainer, load_repository_guides};
use crate::viewer_html::read_viewer_html;

/// A page larger than this gets a warning: it opens slowly, and mail and chat refuse it.
const LARGE_BUNDLE_BYTES: usize = 20 * 1024 * 1024;

/// The boundary files added per reason, in a fixed order.
const REASONS: [(BoundaryReason, &str); 3] = [
    (BoundaryReason::Caller, "callers"),
    (BoundaryReason::Callee, "callees"),
    (BoundaryReason::Test, "tests"),
];

/// `boundary +8: callers 5, callees 2, tests 1`, and what the cap cut: `; 3 more cut at --boundary-max 40: a, b, c`.
fn describe_boundary(b: &Boundary) -> String {
    let counts: Vec<String> = REASONS
        .iter()
        .map(|(reason, name)| {
            let n = b.added.iter().filter(|e| e.reason == *reason).count();
            format!("{name} {n}")
        })
        .collect();
    let added = if b.symbols == 0 {
        "boundary +0: no anchored symbols to draw it around".to_string()
    } else {
        format!("boundary +{}: {}", b.added.len(), counts.join(", "))
    };
    if b.cut.is_empty() {
        return added;
    }
    let cut: Vec<&str> = b.cut.iter().map(|e| e.file.as_str()).collect();
    format!(
        "{added}; {} more cut at --boundary-max {}: {}",
        b.cut.len(),
        b.max,
        list_text(&cut, 3)
    )
}

/// `14 of 82 files embedded (referenced: 180 KB of source; --files all adds 68 files, 1.9 MB)`, or with a boundary
/// `20 of 143 files embedded (referenced 12, boundary +8: callers 5, callees 2, tests 1; 210 KB of source; ...)`.
fn describe_files(c: &CollectedFiles) -> String {
    let embedded = c.files.len() as i64;
    let size = format_bytes(c.embedded_bytes);
    if c.choice == FilesChoice::All {
        return format!(
            "{} embedded (all: {size} of source)",
            plural(embedded, "file")
        );
    }
    let what = match (&c.boundary, c.choice) {
        (Some(boundary), FilesChoice::Boundary) => format!(
            "referenced {}, {};",
            c.referenced.unwrap_or(0),
            describe_boundary(boundary)
        ),
        _ => "referenced:".to_string(),
    };
    if embedded >= c.indexed_files {
        return format!(
            "{} embedded ({what} all of them, {size} of source)",
            plural(embedded, "file")
        );
    }
    let rest = c.indexed_files - embedded;
    format!(
        "{embedded} of {} embedded ({what} {size} of source; --files all adds {}, {})",
        plural(c.indexed_files, "file"),
        plural(rest, "file"),
        format_bytes((c.indexed_bytes - c.embedded_bytes).max(0))
    )
}

/// `change 85c3b74..2284ff0: 2 changed files in (1 added to the selection), code before the change of 2 (14.1 KB)`.
fn describe_change(c: &CollectedFiles, base: &BaseFiles, range: &str) -> String {
    let changed = c.changed.as_ref();
    let added = match changed {
        Some(changed) if !changed.added.is_empty() => format!(
            " ({} added to the selection: {})",
            changed.added.len(),
            list_text(&changed.added, 3)
        ),
        _ => String::new(),
    };
    let mut parts = vec![
        format!(
            "change {range}: {} in{added}",
            plural(changed.map_or(0, |changed| changed.files), "changed file")
        ),
        format!(
            "code before the change of {} ({})",
            plural(base.files.len() as i64, "file"),
            format_bytes(base.bytes)
        ),
    ];
    if !base.missing.is_empty() {
        parts.push(format!(
            "base text unreadable for {}",
            list_text(&base.missing, 3)
        ));
    }
    parts.join(", ")
}

/// `index 1.3 MB as JSON (0.3 MB packed), pruned from 9.4 MB`: the size as JSON, then packed in the page; without
/// `pruned from` when the whole index is embedded.
fn describe_index(e: &EmbeddedIndex<'_>) -> String {
    let pruned = if e.pruned {
        format!(", pruned from {}", format_bytes(e.full_bytes))
    } else {
        String::new()
    };
    format!(
        "index {} as JSON ({} packed){pruned}",
        format_bytes(e.bytes),
        format_bytes(e.packed_bytes)
    )
}

pub fn bundle_command() -> CommandSpec {
    CommandSpec::new(
        "bundle",
        "xpl bundle [explainer] -o <out.html> [--mode explore|present] [--tour <id>] [--files referenced|boundary|all] [--boundary-max <n>] [--embed-index full|pruned] [--include-guides <id,id>] [--draft] [--note <reason>] [--require-review] [--allow-drift]",
        "Check readiness, then write one self-contained HTML file",
        run,
    )
    .details([
        "Runs the `xpl ready` check, then writes one HTML file with the viewer, the guide, the index and the code.",
        "The file works offline. Errors block it (exit 1, nothing written); --draft writes a labeled preview.",
        "--files referenced (the default) embeds the files the guide shows. boundary adds callers, callees and tests.",
        "--files all embeds every indexed file. A recorded change embeds its changed files and their old code.",
        "--embed-index pruned (the default) keeps only what the embedded files and the views need.",
        "A stale index or drifted code links block it: run `xpl index` and `xpl resolve <explainer> --write`.",
        "--tour <id> starts that tour in present mode. -o is relative to the working directory.",
    ])
    .option(OptionDef::string("out", "<out.html>", "Output file (required)").short('o'))
    .option(OptionDef::string("mode", "explore|present", "Initial mode (default explore)"))
    .option(OptionDef::string("tour", "<id>", "Initial tour for present mode (tour:intro or intro)"))
    .option(OptionDef::string("files", "referenced|boundary|all", "Files to embed: referenced (default), boundary (plus neighbours) or all"))
    .option(OptionDef::string("boundary-max", "<n>", format!("With --files boundary: add at most n files (default {BOUNDARY_MAX})")))
    .option(OptionDef::string("embed-index", "full|pruned", "Index to embed: pruned (default: what the page needs) or full"))
    .option(OptionDef::string("include-guides", "<id,id>", "Embed up to 8 other ready guides (20 MiB at most)"))
    .option(OptionDef::boolean("draft", "Write a page marked draft, even with readiness errors"))
    .option(OptionDef::string("note", "<reason>", "Write why you keep a warning or leave something out"))
    .option(OptionDef::boolean("require-review", "Fail unless a person reviewed the current text"))
    .option(OptionDef::boolean("allow-drift", "Write a page marked draft when code links drifted or are missing"))
    .positional(PositionalSpec::optional("explainer"))
}

fn to_json<T: Serialize + ?Sized>(value: &T) -> Value {
    serde_json::to_value(value).expect("a report is JSON")
}

/// `ids.includes(id)` for the tour ids, which are whatever the file holds (`t.id`).
fn has_id(ids: &[Option<&Value>], id: &str) -> bool {
    ids.iter()
        .any(|candidate| matches!(candidate, Some(Value::String(text)) if text == id))
}

/// `suggestIds(wanted, ids)` over ids read from an unchecked file. `parseId` calls `id.indexOf` on each one that is
/// not the wanted text: a list has that method (and is no id), anything else that is no text throws.
fn suggest_tour_ids(wanted: &str, ids: &[Option<&Value>]) -> CliResult<Vec<String>> {
    let mut known: Vec<&str> = Vec::new();
    let mut seen: Vec<Option<&Value>> = Vec::new();
    for id in ids {
        // `new Set(known)`: by identity, which for a value read from JSON is equality only of primitives
        let primitive = !matches!(id, Some(Value::Array(_) | Value::Object(_)));
        if primitive && seen.contains(id) {
            continue;
        }
        seen.push(*id);
        match id {
            Some(Value::String(text)) => known.push(text),
            Some(Value::Array(_)) => {}
            None => {
                return Err(CliError::other(
                    "Cannot read properties of undefined (reading 'indexOf')",
                ))
            }
            Some(Value::Null) => {
                return Err(CliError::other(
                    "Cannot read properties of null (reading 'indexOf')",
                ))
            }
            Some(_) => return Err(CliError::other("id.indexOf is not a function")),
        }
    }
    Ok(suggest_ids(wanted, known, 3))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let out = match args.str("out") {
        Some(out) if !out.is_empty() => out,
        _ => return Err(CliError::usage("missing -o <out.html>")),
    };
    let mode_option = args.choice("mode", &["explore", "present"])?;
    let choice = args
        .choice("files", &["referenced", "boundary", "all"])?
        .and_then(FilesChoice::parse);
    let boundary_max = args.int("boundary-max")?;
    if boundary_max.is_some() && choice != Some(FilesChoice::Boundary) {
        return Err(CliError::usage("--boundary-max needs --files boundary"));
    }
    let index_option = args
        .choice("embed-index", &["full", "pruned"])?
        .and_then(IndexChoice::parse);
    let included: Vec<String> = args
        .str("include-guides")
        .unwrap_or("")
        .split(',')
        .map(xpl_core::util::js_trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect::<IndexSet<String>>()
        .into_iter()
        .collect();
    if included.len() > LIBRARY_MAX_GUIDES {
        return Err(CliError::usage(format!(
            "--include-guides accepts at most {LIBRARY_MAX_GUIDES} additional guides"
        )));
    }
    let loaded = load_read_explainer(ctx, args.positional(0), "bundle")?;

    let mut tour: Option<String> = None;
    if let Some(tour_option) = args.str("tour") {
        let tours = match loaded.explainer.get("tours") {
            Some(Value::Array(tours)) => tours.as_slice(),
            _ => &[],
        };
        let mut ids: Vec<Option<&Value>> = Vec::new();
        for t in tours {
            match t {
                Value::Null => {
                    return Err(CliError::other(
                        "Cannot read properties of null (reading 'id')",
                    ))
                }
                other => ids.push(other.get("id")),
            }
        }
        let prefixed = format!("tour:{tour_option}");
        tour = [tour_option.to_string(), prefixed]
            .into_iter()
            .find(|id| has_id(&ids, id));
        if tour.is_none() {
            let near = suggest_tour_ids(tour_option, &ids)?;
            // `ids.join(", ")`: undefined and null join as ""
            let listed: Vec<String> = ids
                .iter()
                .map(|id| match id {
                    None | Some(Value::Null) => String::new(),
                    Some(id) => js_string(Some(id)),
                })
                .collect();
            return Err(CliError::new(format!(
                "no tour \"{tour_option}\" in {}{}{}",
                loaded.rel,
                if near.is_empty() {
                    String::new()
                } else {
                    format!(". Did you mean: {}?", near.join(", "))
                },
                if listed.is_empty() {
                    " (it has no tours yet)".to_string()
                } else {
                    format!(" (tours: {})", listed.join(", "))
                }
            )));
        }
    }
    let mode = mode_option
        .unwrap_or(if tour.is_some() { "present" } else { "explore" })
        .to_string();

    let html = read_viewer_html(&ctx.env)?;
    let checked = workspace_readiness(ctx, &loaded, args.str("note"), args.flag("require-review"))?;
    let (ws, explainer, drift, report) = (
        &checked.ws,
        &checked.explainer,
        &checked.drift,
        &checked.report,
    );
    let draft = args.flag("draft") || args.flag("allow-drift");
    if let Some(stale) = ws.stale.as_ref().filter(|_| !args.flag("draft")) {
        return Err(CliError::new(format!(
            "{} Refusing to export source with an outdated index; --allow-drift only permits drift against a current index.",
            stale.message
        ))
        .code(1)
        .extra("stale", stale.head.clone())
        .extra("readiness", to_json(report)));
    }
    let stale = describe_drift(drift);
    if !stale.is_empty() {
        let fix = format!(
            "run `xpl resolve {} --write` and fix what it lists: re-explain the drifted elements, re-anchor or drop the missing anchors",
            loaded.name
        );
        if !draft {
            return Err(CliError::new(format!(
                "{} does not match the code: {stale}, so the page would point at the wrong code. To fix it, {fix}, then bundle again; --allow-drift writes the page anyway, with a warning on it",
                loaded.rel
            ))
            .code(1)
            .extra("drift", to_json(drift))
            .extra("readiness", to_json(report)));
        }
        ctx.warn(&format!(
            "{stale}: the page says so, but the reader will see code that may not match the text (to fix it, {fix})"
        ));
    }
    if !report.ready && !draft {
        return Err(CliError::new(format!(
            "{}\nRepair these findings, or use --draft for a labeled preview.",
            describe_readiness(report)
        ))
        .code(1)
        .extra("readiness", to_json(report)));
    }
    if !report.findings.is_empty() {
        ctx.warn(&describe_readiness(report));
    }
    let collected = collect_files(&CollectOptions {
        choice,
        boundary_max,
        ..CollectOptions::new(&ctx.root, &ws.model, ws.texts(), explainer)
    })?;
    let embedded_index = embed_index(&EmbedOptions {
        index: ws.index(),
        model: Some(&ws.model),
        explainer,
        files: &collected.paths,
        choice: Some(index_option.unwrap_or_else(|| default_index_choice(collected.choice))),
    })?;
    let base = collect_base_files(&loaded.explainer, &ws.model, ws.texts());
    if let Some(base) = base.as_ref().filter(|base| !base.missing.is_empty()) {
        ctx.warn(&format!(
            "the code before the change could not be read for {} (git show failed): the reader will see no \"before\" for {}",
            list_text(&base.missing, 3),
            if base.missing.len() == 1 { "it" } else { "them" }
        ));
    }
    let mut bundle = make_bundle(BundleParts {
        explainer: explainer.clone(),
        // packed already, as `inject_bundle` would: the unpacked index as JSON values is five times the size
        index: to_json(&pack_index(&embedded_index.index)),
        files: collected.files.clone(),
        base_files: base.as_ref().map(|base| base.files.clone()),
        mode: Some(mode.clone()),
        tour: tour.clone(),
        server: None,
    });
    if let Some(stale) = &ws.stale {
        bundle.insert("sourceWarning".to_string(), json!(stale.message));
    }
    bundle.insert(
        "exportInfo".to_string(),
        json!({ "status": if draft { "draft" } else { "ready" }, "report": to_json(report) }),
    );
    bundle.insert("guideId".to_string(), json!(loaded.name));
    if !included.is_empty() {
        let entries = load_repository_guides(ctx)?;
        let mut guides: Vec<Value> = Vec::new();
        let mut bytes = 0;
        for id in &included {
            if *id == loaded.name {
                continue;
            }
            let Some(entry) = entries.iter().find(|entry| entry.name == *id) else {
                return Err(CliError::new(format!(
                    "no local guide \"{id}\"; list keys with xpl guides"
                )));
            };
            let other = match &entry.loaded {
                Ok(other) => other,
                Err(error) => return Err(CliError::new(format!("{id}: {error}"))),
            };
            let snapshot = Value::Object(guide_snapshot(
                ctx,
                other,
                &SnapshotOptions {
                    draft,
                    choice,
                    index_choice: index_option,
                    boundary_max,
                    note: args.str("note"),
                    require_review: args.flag("require-review"),
                },
            )?);
            bytes += json_stringify(&snapshot).len();
            if bytes > LIBRARY_MAX_BYTES {
                return Err(CliError::new(
                    "Included guides exceed the 20 MiB library limit. Include fewer guides or fewer source files.",
                ));
            }
            guides.push(snapshot);
        }
        bundle.insert("guides".to_string(), Value::Array(guides));
    }
    // the index packed: a fifth of its size as plain JSON (the viewer unpacks it, `parseBundle`)
    let page = inject_bundle(&html, &bundle, &SerializeOptions { pack_index: true })?;
    let target = resolve(&ctx.cwd, out);
    atomic_write(&target, &page)?;
    let bytes = page.len();
    let embedded = collected.files.len();
    if bytes > LARGE_BUNDLE_BYTES {
        ctx.warn(&format!(
            "the page is {}: a page this large opens slowly and is hard to send{}",
            format_bytes(bytes as i64),
            if collected.choice == FilesChoice::Referenced {
                ""
            } else {
                "; --files referenced embeds only the files the guide points at"
            }
        ));
    }

    if ctx.json {
        let mut files = JsonMap::new();
        files.insert("embedded".to_string(), json!(embedded));
        files.insert("choice".to_string(), json!(collected.choice.as_str()));
        if let Some(referenced) = collected.referenced {
            files.insert("referenced".to_string(), json!(referenced));
        }
        if let Some(boundary) = &collected.boundary {
            files.insert("boundary".to_string(), to_json(boundary));
        }
        files.insert("embeddedBytes".to_string(), json!(collected.embedded_bytes));
        files.insert("indexed".to_string(), json!(collected.indexed_files));
        files.insert("indexedBytes".to_string(), json!(collected.indexed_bytes));

        let mut data = JsonMap::new();
        data.insert("readiness".to_string(), to_json(report));
        data.insert(
            "exportStatus".to_string(),
            json!(if draft { "draft" } else { "ready" }),
        );
        data.insert("path".to_string(), json!(out));
        data.insert("absolutePath".to_string(), json!(target));
        data.insert("bytes".to_string(), json!(bytes));
        data.insert("mode".to_string(), json!(mode));
        if let Some(tour) = &tour {
            data.insert("tour".to_string(), json!(tour));
        }
        data.insert("anchors".to_string(), to_json(drift));
        data.insert("files".to_string(), Value::Object(files));
        if let (Some(base), Some(changed)) = (&base, &collected.changed) {
            let record = loaded.explainer.get("change");
            let mut change = JsonMap::new();
            for key in ["base", "head"] {
                if let Some(value) = record.and_then(|record| record.get(key)) {
                    change.insert(key.to_string(), value.clone());
                }
            }
            change.insert("changedFiles".to_string(), json!(changed.files));
            change.insert("addedToSelection".to_string(), json!(changed.added));
            let base_files: Vec<&String> = base.files.keys().collect();
            change.insert("baseFiles".to_string(), json!(base_files));
            change.insert("baseBytes".to_string(), json!(base.bytes));
            if !base.missing.is_empty() {
                change.insert("baseMissing".to_string(), json!(base.missing));
            }
            data.insert("change".to_string(), Value::Object(change));
        }
        data.insert(
            "index".to_string(),
            json!({
                "path": ws.index_rel,
                "commit": ws.index().commit,
                "choice": embedded_index.choice.as_str(),
                "pruned": embedded_index.pruned,
                "bytes": embedded_index.bytes,
                "fullBytes": embedded_index.full_bytes,
                "packedBytes": embedded_index.packed_bytes,
                "symbols": to_json(&embedded_index.symbols),
                "refs": to_json(&embedded_index.refs),
            }),
        );
        ctx.emit(Value::Object(data));
        return Ok(0);
    }
    let change_text = match (&base, loaded.explainer.get("change")) {
        (Some(base), Some(change)) => format!(
            ", {}",
            describe_change(&collected, base, &describe_change_range(change))
        ),
        _ => String::new(),
    };
    ctx.out(&format!(
        "wrote {out} ({}): {}, {}{change_text}, {}, mode {mode}{}{}",
        format_bytes(bytes as i64),
        loaded.rel,
        describe_files(&collected),
        describe_index(&embedded_index),
        tour.as_ref()
            .map_or(String::new(), |tour| format!(", tour {tour}")),
        if draft { ", draft preview" } else { "" }
    ));
    Ok(0)
}
