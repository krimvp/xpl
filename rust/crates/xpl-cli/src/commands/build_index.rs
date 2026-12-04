//! Port of `packages/cli/src/commands/build-index.ts`: `xpl index`.
//!
//! Rust: the build takes the indexer's own `AbortSignal`. A small thread watches the signal of the command
//! (`Io::watch_signals`: SIGINT, SIGTERM, or the `signal` of a test's `Io`) and aborts the build's; each
//! progress line checks it too, so an abort from inside a callback stops the build at once, as in TypeScript.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fancy_regex::Regex as FancyRegex;
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{json, Value};
use xpl_core::util::cmp;
use xpl_core::{describe_analysis, LanguageInfo, LanguageRefs, HEURISTIC_REFS_LIMIT};
use xpl_indexer::progress::{IndexPhase, IndexProgress};
use xpl_indexer::{build_index, write_index, AbortSignal, BuildIndexOptions};

use crate::args::{Args, OptionDef};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::{plural, plural_many, to_fixed};
use crate::fsutil::{display_path, to_posix};
use crate::index_options::scip_providers;
use crate::node_path::{join, resolve};
use crate::repo::{read_explainer_file, EXPLAINER_DIR, EXPLAINER_SUFFIX};

const PRECISE: [&str; 3] = ["auto", "off", "require"];
/// The limit `@xpl/indexer` records for precise relationship results (analysis.ts).
const PRECISE_LIMIT: &str =
    "A tool can miss a reference, so an empty result does not prove there is none.";

static DETAIL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+) \(([^)]+)\): (.*)$").expect("a valid pattern"));
// a back-reference: `regex` has none
static ALL_FILES_RE: LazyLock<FancyRegex> = LazyLock::new(|| {
    FancyRegex::new(r"^(.*) partial \(([0-9]+)/\2 files analyzed\)\. (.*)$")
        .expect("a valid pattern")
});
static PARTIAL_SYMBOLS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z0-9_-]+)(?: \([^)]+\))?: named symbols(?-u:\b).* partial \(")
        .expect("a valid pattern")
});

/// The coverage lines of `describeAnalysis`, easier to scan: one language per line in name order, the provider
/// only when it is not the language itself (`typescript`, not `typescript (typescript)`), and the file-anchor
/// line of every file first, as `all 13 files`.
pub fn coverage_details(
    details: &[String],
    files: usize,
    languages: &IndexMap<String, LanguageInfo>,
) -> Vec<String> {
    // A language whose every file a precise tool analyzed: its heuristic hints are not what it uses.
    let precise = |language: &str| {
        languages.get(language).is_some_and(|info| {
            info.refs == LanguageRefs::Precise && info.heuristic_files.unwrap_or(0) == 0
        })
    };
    let mut parsed: Vec<(String, String)> = Vec::new();
    for line in details {
        let Some(m) = DETAIL_RE.captures(line) else {
            parsed.push(("~".to_string(), line.clone()));
            continue;
        };
        let (langs, provider, rest) = (&m[1], &m[2], &m[3]);
        if provider == "files" {
            parsed.push((
                String::new(),
                format!("all {}: {rest}", plural(files, "file")),
            ));
            continue;
        }
        if provider == langs && precise(langs) && rest.contains(HEURISTIC_REFS_LIMIT) {
            continue;
        }
        // a tool that analyzed every file but does not report what it may miss: "partial" reads as broken
        let all = ALL_FILES_RE.captures(rest).ok().flatten();
        let text = match all {
            Some(all) if provider != langs && &all[3] == PRECISE_LIMIT => format!(
                "{} precise ({}/{} files analyzed). The tool does not report what it may have missed.",
                &all[1], &all[2], &all[2]
            ),
            _ => rest.to_string(),
        };
        let head = if provider == langs {
            langs.to_string()
        } else {
            format!("{langs} ({provider})")
        };
        parsed.push((langs.to_string(), format!("{head}: {text}")));
    }
    // stable: a language's lines keep their order (symbols, then relationships)
    parsed.sort_by(|a, b| cmp(&a.0, &b.0));
    parsed.into_iter().map(|(_, line)| line).collect()
}

/// Explainers bound to another index than `commit`: they need `xpl resolve <explainer> --write`.
fn explainers_needing_resolve(root: &str, commit: &str) -> Vec<String> {
    let dir = join(&[root, EXPLAINER_DIR]);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(EXPLAINER_SUFFIX))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for name in names {
        // an unreadable explainer is `xpl validate`'s business
        if let Ok(explainer) = read_explainer_file(&join(&[&dir, &name])) {
            let bound = explainer
                .0
                .get("index")
                .and_then(|index| index.get("commit"))
                .and_then(Value::as_str);
            if bound != Some(commit) {
                out.push(name[..name.len() - EXPLAINER_SUFFIX.len()].to_string());
            }
        }
    }
    out.sort_by(|a, b| cmp(a, b));
    out
}

/// How far the references of a language can be trusted: `none`, `heuristic`, `precise (scip-python@0.6.6)`,
/// and when the precise tool did not describe every file (build constraints, its own exclusions), how many it
/// did: `precise 64/82 (scip-python@0.6.6), 18 heuristic`. The references of those files are hints.
pub fn describe_refs(info: &LanguageInfo) -> String {
    if info.refs != LanguageRefs::Precise {
        return info.refs.as_str().to_string();
    }
    let tool = match info.tool.as_deref().filter(|tool| !tool.is_empty()) {
        Some(tool) => format!(" ({tool})"),
        None => String::new(),
    };
    let heuristic = info.heuristic_files.unwrap_or(0);
    if heuristic <= 0 {
        return format!("precise{tool}");
    }
    format!(
        "precise {}/{}{tool}, {heuristic} heuristic",
        (info.files - heuristic).max(0),
        info.files
    )
}

/// One plain line per language whose code links are limited (`xpl index` without --verbose): references
/// matched by name, or a file with no symbols. Config languages (yaml, json, toml) have no references by
/// design: the table says `refs: none`, and nothing more is needed.
pub fn limit_lines(languages: &IndexMap<String, LanguageInfo>) -> Vec<String> {
    languages
        .iter()
        .filter_map(|(name, info)| {
            let heuristic = info.heuristic_files.unwrap_or(0);
            if info.refs == LanguageRefs::Heuristic {
                Some(format!(
                    "{name}: references matched by name; some can be missing."
                ))
            } else if info.refs == LanguageRefs::Precise && heuristic > 0 {
                Some(format!(
                    "{name}: references of {} matched by name; some can be missing.",
                    plural(heuristic, "file")
                ))
            } else if info.symbols == 0 && info.refs == LanguageRefs::None {
                Some(format!("{name}: file only; no symbols or references."))
            } else {
                None
            }
        })
        .collect()
}

pub fn index_command() -> CommandSpec {
    CommandSpec::new(
        "index",
        "xpl index [--precise auto|off|require] [--commit <c>] [--no-cache] [--scip <artifact|manifest.json>] [--verbose]",
        "Build and write the symbol index; print the languages and the excluded files",
        run,
    )
    .details([
        "Writes .explainer/index-<commit>.json: the commit is the short HEAD of a clean git tree, else wt-<hash>.",
        "Each language line ends with how far its references can be trusted.",
        "`refs: precise (tool)`: a language tool resolved them. `refs: heuristic`: matched by name; check calls.",
        "`refs: none` (Ruby, PHP, yaml, json, toml, text without an artifact provider): no references.",
        "--precise auto runs a SCIP tool when it can, else matches by name and warns; require fails instead.",
        "--scip reads a SCIP artifact you made. Facts of unchanged files come from .explainer/cache.",
        "Ctrl+C stops the build (exit 130). The old index stays until the new one is complete.",
    ])
    .option(OptionDef::boolean("no-cache", "Extract every file without reading or writing the facts cache"))
    .option(OptionDef::string("scip", "<artifact|manifest.json>", "Read declarations and references from a SCIP artifact"))
    .option(OptionDef::string("precise", "auto|off|require", "auto (default): SCIP when it can run; off: never; require: fail without it"))
    .option(OptionDef::string("commit", "<c>", "Commit id to record instead of the computed one"))
    .option(OptionDef::boolean("verbose", "Also print the cache, timing and coverage lines"))
}

/// `Date.now()`.
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis())
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let precise = args.choice("precise", &PRECISE)?.unwrap_or("auto");
    let commit = args.str("commit");
    let scip = args.str("scip");
    if scip.is_some_and(|scip| !scip.is_empty()) && precise == "off" {
        return Err(CliError::new("--scip requires --precise auto or require"));
    }
    let watch = ctx.io.watch_signals();
    let signal = AbortSignal::new();
    let done = AtomicBool::new(false);
    let last: Mutex<(String, u128)> = Mutex::new((String::new(), 0));
    // TypeScript's signal is `AbortSignal.any([ctx.io.signal, abort.signal])`: an abort during a progress
    // line (a test aborts from `err`) stops the build at the check that follows it
    let stop = watch.signal();
    let sync = || {
        if stop.aborted() {
            signal.abort();
        }
    };
    let report = |event: IndexProgress| {
        if ctx.json {
            return;
        }
        // a SCIP tool can run for a minute: say so even when stderr is not a terminal (an agent's shell)
        let tool = match event.phase {
            IndexPhase::Provider => event.provider.as_deref(),
            _ => None,
        };
        if let Some(tool) =
            tool.filter(|tool| tool.starts_with("scip-") && *tool != "scip-artifact")
        {
            ctx.io.err(&format!(
                "index: running {tool} for precise references (it can take a minute; `--precise off` skips it)"
            ));
            return;
        }
        if !ctx.io.is_tty {
            return;
        }
        let phase = match event.provider.as_deref().filter(|p| !p.is_empty()) {
            Some(provider) => format!("{} {provider}", event.phase),
            None => event.phase.to_string(),
        };
        let now = now_ms();
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if phase == last.0 && now - last.1 < 1000 && event.completed != event.total {
            return;
        }
        *last = (phase.clone(), now);
        let files = match event.total {
            None => String::new(),
            Some(total) => format!(
                " {}/{total} files",
                event
                    .completed
                    .map_or("undefined".to_string(), |n| n.to_string())
            ),
        };
        ctx.io.err(&format!("index: {phase}{files}"));
    };
    let progress = |event: IndexProgress| {
        report(event);
        sync();
    };
    let built = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if stop.wait_timeout(Duration::from_millis(25)) {
                    signal.abort();
                    return;
                }
            }
        });
        let result = (|| -> CliResult<_> {
            let providers = match scip.filter(|scip| !scip.is_empty()) {
                Some(scip) => Some(scip_providers(&resolve(&ctx.cwd, scip))?),
                None => None,
            };
            let result = build_index(BuildIndexOptions {
                signal: Some(&signal),
                on_progress: Some(&progress),
                precise: Some(precise),
                cache: !args.flag("no-cache"),
                providers,
                commit,
                ..BuildIndexOptions::new(&ctx.root)
            })?;
            signal.throw_if_aborted()?;
            if !ctx.json && ctx.io.is_tty {
                ctx.io.err("index: Writing index");
                sync();
            }
            let path = write_index(&ctx.root, &result.index, Some(&signal))?;
            Ok((result, path))
        })();
        done.store(true, Ordering::SeqCst);
        result
    });
    let aborted = signal.aborted() || stop.aborted();
    drop(watch);
    let (result, path) = match built {
        Ok(built) => built,
        Err(_) if aborted => {
            return Err(CliError::new(
                "Indexing canceled: xpl wrote no index and kept the last complete one.",
            )
            .code(130))
        }
        Err(error) => return Err(CliError::new(error.message.clone())),
    };
    let index = &result.index;
    let rel = to_posix(&display_path(&ctx.root, &path));
    for warning in &result.warnings {
        ctx.warn(warning);
    }
    let stale = explainers_needing_resolve(&ctx.root, &index.commit);
    let (extraction, work, exclusions) = (&result.extraction, &result.work, &result.exclusions);

    if ctx.json {
        let mut data = json!({
            "path": rel,
            "absolutePath": path,
            "commit": index.commit,
            "tool": index.tool,
            "files": index.files.len(),
            "symbols": index.symbols.len(),
            "refs": index.refs.len(),
            "languages": index.languages,
        });
        // `analysis: undefined` is left out
        if let Some(analysis) = &index.analysis {
            data["analysis"] = json!(analysis);
        }
        for (key, value) in [
            ("exclusions", json!(exclusions)),
            ("extraction", json!(extraction)),
            (
                "work",
                json!({
                    "heuristicResolutionMs": work.heuristic_resolution_ms,
                    "semanticMs": work.semantic_ms,
                    "semanticRuns": work.semantic_runs,
                }),
            ),
        ] {
            data[key] = value;
        }
        if !stale.is_empty() {
            data["explainersToResolve"] = json!(stale);
        }
        ctx.emit(data);
        return Ok(0);
    }
    let width = index
        .languages
        .keys()
        .map(|name| xpl_core::util::utf16_len(name))
        .max()
        .unwrap_or(0)
        .max(8);
    let mut lines: Vec<String> = vec![
        format!("index written: {rel}"),
        format!(
            "commit: {}  files: {}  symbols: {}  refs: {}",
            index.commit,
            index.files.len(),
            index.symbols.len(),
            index.refs.len()
        ),
        String::new(),
    ];
    for (name, info) in &index.languages {
        lines.push(format!(
            "{}  {}  {}  refs: {}",
            pad_end(name, width),
            pad_end(&plural(info.files, "file"), 9),
            pad_end(&plural(info.symbols, "symbol"), 12),
            describe_refs(info)
        ));
    }
    let verbose = args.flag("verbose");
    let coverage = describe_analysis(index);
    if !verbose {
        let details = coverage_details(&coverage.details, index.files.len(), &index.languages);
        let failed: Vec<String> = details
            .iter()
            .filter(|line| line.contains(" failed ("))
            .cloned()
            .collect();
        // symbols found by tags (Rust, Ruby, PHP): some declarations have no symbol
        let partial_symbols: Vec<String> = details
            .iter()
            .filter_map(|line| {
                PARTIAL_SYMBOLS_RE.captures(line).map(|m| {
                    format!(
                        "{}: some symbols can be missing (partial extraction).",
                        &m[1]
                    )
                })
            })
            .collect();
        let mut limits = partial_symbols;
        limits.extend(limit_lines(&index.languages));
        limits.extend(failed);
        if !limits.is_empty() {
            lines.push(String::new());
            lines.extend(limits);
        }
    }
    if verbose {
        lines.push(String::new());
        lines.push(format!(
            "Extraction ({}): {}, {} of the {} with a grammar, {} ms wall; file-local tree-sitter and tags only.",
            if extraction.enabled { "cache enabled" } else { "cache disabled" },
            plural(extraction.hits, "hit"),
            plural_many(extraction.misses, "miss", "misses"),
            plural(extraction.hits + extraction.misses, "file"),
            to_fixed(extraction.wall_ms, 1)
        ));
    }
    if extraction.write_failures != 0 {
        lines.push(format!(
            "Cache writes failed: {}; fresh facts were used.",
            extraction.write_failures
        ));
    }
    if let Some(reason) = extraction
        .bypass_reason
        .as_deref()
        .filter(|r| !r.is_empty())
    {
        lines.push(format!("Cache bypassed: {reason}."));
    }
    if verbose {
        lines.push(format!(
            "Fresh work: heuristic resolution {} ms wall; semantic providers {} runs, {} ms wall.",
            to_fixed(work.heuristic_resolution_ms, 1),
            work.semantic_runs,
            to_fixed(work.semantic_ms, 1)
        ));
        lines.push(String::new());
        lines.push(coverage.summary.clone());
        lines.extend(coverage_details(
            &coverage.details,
            index.files.len(),
            &index.languages,
        ));
    }
    let excluded: Vec<String> = exclusions
        .reasons
        .iter()
        .map(|reason| {
            format!(
                "{} {} ({}{})",
                reason.count,
                reason.reason,
                reason.examples.join(", "),
                if reason.count > reason.examples.len() as i64 {
                    ", …"
                } else {
                    ""
                }
            )
        })
        .collect();
    lines.push(String::new());
    lines.push(if excluded.is_empty() {
        "Excluded files: none.".to_string()
    } else {
        format!(
            "Excluded from {}: {}.",
            exclusions.scope,
            excluded.join("; ")
        )
    });
    lines.push(
        match exclusions.scope.as_str() {
            "git candidates" => "Git-ignored files are not counted.",
            "walked files" => "Directories skipped by the walk are not counted.",
            _ => "Snapshot inputs do not include discovery exclusions.",
        }
        .to_string(),
    );
    if !stale.is_empty() {
        let one = stale.len() == 1;
        lines.push(String::new());
        lines.push(format!(
            "hint: {} ({}) {} bound to another index; run {} to move {} to this one.",
            plural(stale.len(), "guide"),
            stale.join(", "),
            if one { "is" } else { "are" },
            stale
                .iter()
                .map(|name| format!("`xpl resolve {name} --write`"))
                .collect::<Vec<_>>()
                .join(", "),
            if one { "it" } else { "them" }
        ));
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}

/// `text.padEnd(width)`, counting UTF-16 units.
fn pad_end(text: &str, width: usize) -> String {
    let len = xpl_core::util::utf16_len(text);
    format!("{text}{}", " ".repeat(width.saturating_sub(len)))
}
