//! Port of `packages/cli/src/commands/draft.ts`.

use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Map, Value};
use xpl_core::apply::{apply_patch, Actor, ApplyOptions};
use xpl_core::util::{
    arr, js_slice, js_string, js_trim, json_stringify, set_field, utf16_last_index_of,
};
use xpl_core::{
    change_head_text, change_matches_index, schema, short_sha, ChangeRecord, IndexModel,
    IndexedSymbol, SymbolKind,
};
use xpl_indexer::parse::ParserPool;

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::control_blocks::{control_blocks_of, ControlBlock, LineRange};
use crate::draft::{
    continue_step_ids, draft_change, draft_path, draft_problems, draft_repo, follow_forwards,
    inherited_entry, Draft, DraftInput, DraftKind, PathEntry, DRAFT_LIMITS, FORWARD_LINES,
    PATH_ROOM,
};
use crate::draft_class::{draft_class, CLASS_ENTRY_KINDS, CLASS_LIMITS};
use crate::draft_data::{draft_data, DATA_LIMITS};
use crate::draft_map::draft_map;
use crate::draft_states::{draft_states, states_hint};
use crate::errors::{CliError, CliResult};
use crate::format::{plural, plural_many, render_issues, with_article};
use crate::fsutil::{atomic_write, display_path, json_file};
use crate::git::resolve_commit;
use crate::node_path::resolve;
use crate::repo::{load_read_explainer, open_workspace, OpenOptions};
use crate::target::{resolve_target, resolve_target_of, Target, TargetKinds, REPO_TARGET};

const KINDS: [&str; 7] = ["change", "repo", "path", "map", "class", "states", "data"];

/// What a draft holds, for the summary line and `--json`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftCounts {
    pub views: usize,
    /// Graph views (maps).
    pub maps: usize,
    pub boxes: usize,
    /// Of `boxes`, the rows of a data map's tables (included ids whose parent is included).
    pub rows: usize,
    pub participants: usize,
    pub sequence_steps: usize,
    pub overlays: usize,
    pub groups: usize,
    pub tour_steps: usize,
    pub anchors: usize,
    /// `TODO` placeholders to write.
    pub todos: usize,
}

/// Every `TODO` in the text of a patch (each placeholder counts once).
pub fn count_todos(patch: &Value) -> usize {
    json_stringify(patch).matches("TODO").count()
}

/// Every anchor of a patch (element anchors, step anchors, tour step code).
pub fn patch_anchors(patch: &Value) -> Vec<&Value> {
    let mut out: Vec<&Value> = Vec::new();
    for key in ["nodes", "edges", "concepts"] {
        for item in arr(patch.get(key)) {
            out.extend(arr(item.get("anchors")));
        }
    }
    for view in arr(patch.get("views")) {
        if view.get("type").and_then(Value::as_str) == Some("graph") {
            continue;
        }
        for step in arr(view.get("steps")) {
            out.extend(arr(step.get("anchors")));
        }
    }
    for tour in arr(patch.get("tours")) {
        for step in arr(tour.get("steps")) {
            out.extend(arr(step.get("code")));
        }
    }
    out
}

pub fn draft_counts(patch: &Value) -> DraftCounts {
    let views = arr(patch.get("views"));
    let nodes = arr(patch.get("nodes"));
    let mut counts = DraftCounts {
        views: views.len(),
        ..DraftCounts::default()
    };
    for view in views {
        if view.get("type").and_then(Value::as_str) == Some("graph") {
            counts.maps += 1;
            let include: Vec<&str> = arr(view.get("include"))
                .iter()
                .filter_map(Value::as_str)
                .collect();
            counts.boxes += arr(view.get("include")).len();
            if view.get("boxText").and_then(Value::as_str) == Some("members") {
                counts.rows += include
                    .iter()
                    .filter(|id| {
                        // `id.slice(0, id.lastIndexOf("."))`: no dot cuts the last unit off
                        let dot = utf16_last_index_of(id, ".").map_or(-1, |at| at as i64);
                        include.contains(&js_slice(id, 0, Some(dot)))
                    })
                    .count();
            }
        } else {
            counts.participants += arr(view.get("participants")).len();
            counts.sequence_steps += arr(view.get("steps")).len();
        }
    }
    let grp = |n: &&Value| {
        n.get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("grp:"))
    };
    counts.overlays = nodes.iter().filter(|n| !grp(n)).count();
    counts.groups = nodes.iter().filter(grp).count();
    counts.tour_steps = arr(patch.get("tours"))
        .iter()
        .map(|t| arr(t.get("steps")).len())
        .sum();
    counts.anchors = patch_anchors(patch).len();
    counts.todos = count_todos(patch);
    counts
}

fn kind_name(kind: DraftKind) -> &'static str {
    match kind {
        DraftKind::Change => "change",
        DraftKind::Repo => "repo",
        DraftKind::Path => "path",
        DraftKind::Map => "map",
        DraftKind::Class => "class",
        DraftKind::States => "states",
        DraftKind::Data => "data",
    }
}

fn summary_line(kind: DraftKind, name: &str, counts: &DraftCounts) -> String {
    let picture = match kind {
        DraftKind::States => format!(
            "a flow of {} (one per state, one per transition)",
            plural(counts.sequence_steps, "step")
        ),
        DraftKind::Path => {
            let sequences = counts.views - counts.maps;
            format!(
                "{}{}",
                if sequences > 1 {
                    format!(
                        "{sequences} sequences of {} in all",
                        plural(counts.sequence_steps, "call")
                    )
                } else {
                    format!(
                        "a sequence of {} between {}",
                        plural(counts.sequence_steps, "call"),
                        plural(counts.participants, "participant")
                    )
                },
                if counts.maps > 0 {
                    format!(
                        " after a map of the {} it crosses",
                        plural(counts.boxes, "file")
                    )
                } else {
                    String::new()
                }
            )
        }
        DraftKind::Data => format!(
            "a data map of {} (a table each) with {} (a row needs no text)",
            plural(counts.boxes - counts.rows, "type"),
            plural(counts.rows, "field row")
        ),
        _ if counts.maps > 1 => format!(
            "{} maps of {} in all",
            counts.maps,
            plural_many(counts.boxes, "box", "boxes")
        ),
        _ => format!("a map of {}", plural_many(counts.boxes, "box", "boxes")),
    };
    format!(
        "draft {} for {name}: {picture}, {}{}, a tour of {}{}, {}, {} to write",
        kind_name(kind),
        plural_many(counts.overlays, "summary", "summaries"),
        if counts.groups > 0 {
            format!(", {}", plural(counts.groups, "group"))
        } else {
            String::new()
        },
        plural(counts.tour_steps, "step"),
        // the step budgets are ceilings: a small type or a quick map takes fewer steps
        if counts.tour_steps > 0 && counts.tour_steps < 5 {
            " (short is right for a small subject: do not pad it)"
        } else {
            ""
        },
        plural(counts.anchors, "anchor"),
        plural(counts.todos, "TODO")
    )
}

/// The symbol a path starts at. A method a class inherits (`sym:url_safe.py#URLSafeTimedSerializer.dumps`) is not a
/// symbol of the index: it starts at the base class that defines it, with the class it was asked on.
fn path_entry<'m>(model: &'m IndexModel, arg: &str) -> CliResult<PathEntry<'m>> {
    static SYM: LazyLock<Regex> = LazyLock::new(|| Regex::new("^sym:").expect("a valid pattern"));
    static DOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\./").expect("a valid pattern"));
    let target = match resolve_target(model, arg) {
        Ok(target) => target,
        Err(error) => {
            let hash = arg.find('#');
            let head = &arg[..hash.unwrap_or(0)];
            let file = DOT.replace(&SYM.replace(head, ""), "").into_owned();
            let inherited = hash.and_then(|at| inherited_entry(model, &file, &arg[at + 1..]));
            return match inherited {
                Some(inherited) => Ok(inherited),
                None => Err(error),
            };
        }
    };
    match target {
        Target::Symbol { symbol, .. } => Ok(PathEntry::new(symbol)),
        other => Err(CliError::new(format!(
            "the entry must be a symbol (a function or a method), not {}: `xpl outline --under {}` lists its symbols",
            other.id(),
            other.id()
        ))),
    }
}

/// A row of the table of kinds in the help: the kind and its arguments, then the text in one column.
fn row(kind: &str) -> String {
    format!("{:<30}", format!("  {kind}"))
}

pub fn draft_command() -> CommandSpec {
    CommandSpec::new(
        "draft",
        "xpl draft change|repo|path|map|class|states|data [explainer] [<entry id> ...] [--audience <reader>] [--question <question>] [-o <file>]",
        "Print a patch skeleton with TODOs to write: a change, repo, path, map, class, states or data",
        run,
    )
    .details([
        "Prints a patch with `TODO: <what to write>` in each text a person writes. `xpl apply` accepts it as it is.".to_string(),
        "Boxes, steps and code links come from the index. Imports suggest the architecture; they do not prove it.".to_string(),
        format!("{}the change map and a review tour (at most {} steps); run `xpl change` first", row("change [explainer]"), DRAFT_LIMITS.change_steps),
        format!("{}a system map, a map of each service's parts, a tour of at most {} steps", row("repo [explainer]"), DRAFT_LIMITS.repo_steps - PATH_ROOM),
        format!("{}the calls an entry makes, framed by its loops and branches; a tour of at most {} steps", row("path [explainer] <entry>"), DRAFT_LIMITS.path_steps),
        format!("{}a map per folder of every code file outside tests; run it again after changes", row("map [explainer]")),
        format!("{}the type hierarchy around a class or an interface (at most {} boxes)", row("class [explainer] <entry>"), CLASS_LIMITS.boxes),
        format!("{}the states of a status type on one flow, with where the code sets and tests each", row("states [explainer] <entry>")),
        format!("{}the types the code keeps and how they link, on one data map (at most {} boxes)", row("data [explainer] [<scope>]"), DATA_LIMITS.boxes),
        "[path] Several path entries make one tour.".to_string(),
        format!("[path] An entry that only forwards (one call, at most {FORWARD_LINES} lines) draws the calls of the one it forwards to."),
        "Ids in the guide are not reused. New tour steps follow the guide's own.".to_string(),
        "Prints the patch, or writes it with -o. Then: `xpl lint <explainer> --patch <file>`, `xpl apply`.".to_string(),
        "[all] Exit codes: 0 ok, 1 no change recorded, an unknown entry or scope, or nothing to draft, 2 usage error.".to_string(),
        "[change] Exit codes: 0 ok, 1 no change recorded or nothing to draft, 2 usage error.".to_string(),
        "[path,class,states] Exit codes: 0 ok, 1 an unknown entry or nothing to draft, 2 usage error.".to_string(),
        "[data] Exit codes: 0 ok, 1 an unknown scope or nothing to draft, 2 usage error.".to_string(),
        "[repo,map] Exit codes: 0 ok, 1 nothing to draft, 2 usage error.".to_string(),
    ])
    .option(OptionDef::string("out", "<file>", "Write the patch to a file").short('o'))
    .option(OptionDef::string("audience", "<reader>", "Who the guide is for"))
    .option(OptionDef::string("question", "<question>", "The question the guide answers"))
    .positional(PositionalSpec::new("change|repo|path|map|class|states|data"))
    .positional(PositionalSpec::optional("explainer"))
    .positional(PositionalSpec::optional("entry").rest())
}

fn parse_kind(kind: &str) -> Option<DraftKind> {
    Some(match kind {
        "change" => DraftKind::Change,
        "repo" => DraftKind::Repo,
        "path" => DraftKind::Path,
        "map" => DraftKind::Map,
        "class" => DraftKind::Class,
        "states" => DraftKind::States,
        "data" => DraftKind::Data,
        _ => return None,
    })
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    static NOT_A_NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("[:#/]").expect("a valid pattern"));
    static SYM: LazyLock<Regex> = LazyLock::new(|| Regex::new("^sym:").expect("a valid pattern"));
    static SHORT_SHA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[0-9a-f]{7,39}$").expect("a valid pattern"));
    static STALE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("^index for ((?s:.)+) does not match its current text").expect("a valid pattern")
    });
    let first = args.positional(0);
    let Some(kind) = first.filter(|k| KINDS.contains(k)).and_then(parse_kind) else {
        return Err(CliError::usage(format!(
            "unknown draft \"{}\": use change, repo, path, map, class, states or data",
            first.unwrap_or("undefined")
        )));
    };
    // a guide name never holds `:`, `#` or `/`: a second argument that does is the entry, for the only guide
    let second = args.positional(1);
    let named = second.is_some_and(|s| !NOT_A_NAME.is_match(s));
    let entry_args: Vec<&str> = args
        .positionals
        .iter()
        .skip(if named { 2 } else { 1 })
        .map(String::as_str)
        .collect();
    let entry_arg = entry_args.first().copied();
    if kind == DraftKind::Path && entry_arg.is_none() {
        return Err(CliError::usage(
            "missing <entry>: the symbol the path starts at, e.g. sym:src/runner.ts#Runner.dispatch",
        ));
    }
    if kind == DraftKind::Class && entry_args.len() != 1 {
        return Err(CliError::usage(
            "draft class takes one <entry>: a class or an interface, e.g. sym:src/queue.ts#Queue",
        ));
    }
    if kind == DraftKind::States && entry_args.len() != 1 {
        return Err(CliError::usage(
            "draft states takes one <entry>: a type that enumerates states, e.g. sym:src/status.ts#Status",
        ));
    }
    if kind == DraftKind::Data && entry_args.len() > 1 {
        return Err(CliError::usage(
            "draft data takes one <scope> at most: a folder, a file or a type, e.g. dir:src or sym:src/queue.ts#Job",
        ));
    }
    if !matches!(
        kind,
        DraftKind::Path | DraftKind::Class | DraftKind::States | DraftKind::Data
    ) {
        if let Some(entry_arg) = entry_arg {
            return Err(CliError::usage(format!(
                "unexpected argument \"{entry_arg}\": only draft path, class, states and data take an entry"
            )));
        }
    }
    let loaded = load_read_explainer(ctx, if named { second } else { None }, "draft")?;
    let change = loaded
        .explainer
        .0
        .get("change")
        .filter(|c| xpl_core::util::js_truthy(Some(c)));
    if kind == DraftKind::Change && change.is_none() {
        return Err(CliError::new(format!(
            "{} has no change recorded: run `xpl change {} <base>..<head>` first (e.g. main..HEAD), then `xpl draft change {}`",
            loaded.rel, loaded.name, loaded.name
        )));
    }
    let ws = open_workspace(
        ctx,
        OpenOptions {
            explainer: Some(&loaded),
            ..OpenOptions::default()
        },
    )?;
    let model: &IndexModel = &ws.model;
    let texts = ws.texts();
    if let Some(change) = change.filter(|_| kind == DraftKind::Change) {
        let commit = &ws.index().commit;
        if !change_matches_index(change, commit) {
            ctx.warn(&format!(
                "the recorded change ends at {}, but the index is {commit}: the draft uses the symbols of {commit}. {}",
                change_head_text(change),
                if xpl_core::ChangeEnds::worktree(change) {
                    format!(
                        "Run `xpl index` and record the change again (`xpl change {} <base> --worktree`).",
                        loaded.name
                    )
                } else {
                    format!(
                        "Check out {} and run `xpl index`, or record the change again.",
                        short_sha(xpl_core::ChangeEnds::head(change))
                    )
                }
            ));
        }
    }
    let mut entries: Vec<PathEntry> = Vec::new();
    if kind == DraftKind::Path {
        // the loops and branches of each function the path draws, from its syntax tree: the frames of its sequence
        let pool = ParserPool::new();
        let blocks_of = |sym: &IndexedSymbol| -> Option<Vec<ControlBlock>> {
            let language = model.file(&sym.file)?.language;
            let lines = texts.lines(&sym.file)?;
            let source = lines.lines().collect::<Vec<_>>().join("\n");
            // no grammar to read the file with: a sequence without frames
            control_blocks_of(
                &pool,
                &sym.file,
                language,
                &source,
                LineRange {
                    start: sym.range.start_line,
                    end: sym.range.end_line,
                },
            )
            .ok()
        };
        let input = DraftInput {
            explainer: &loaded.explainer,
            model,
            texts,
            commits: None,
        };
        for arg in &entry_args {
            let entry = path_entry(model, arg)?;
            let blocks = blocks_of(entry.symbol);
            let entry = PathEntry {
                blocks: blocks.or(entry.blocks.clone()),
                ..entry
            };
            entries.push(follow_forwards(&input, entry, &blocks_of)?);
        }
    }
    let mut class_entry: Option<&IndexedSymbol> = None;
    if kind == DraftKind::Class {
        let target = resolve_target(model, entry_arg.unwrap_or_default())?;
        let sym = match &target {
            Target::Symbol { symbol, .. } => Some(*symbol),
            _ => None,
        };
        match sym.filter(|sym| CLASS_ENTRY_KINDS.contains(&sym.kind)) {
            Some(sym) => class_entry = Some(sym),
            None => {
                return Err(CliError::new(format!(
                    "the entry must be a class or an interface, not {} ({}): `xpl outline --kind class,interface` lists them",
                    target.id(),
                    with_article(sym.map_or(target.type_name(), |s| s.kind.as_str()))
                )))
            }
        }
    }
    let mut states_entry: Option<&IndexedSymbol> = None;
    if kind == DraftKind::States {
        let arg = entry_arg.unwrap_or_default();
        let hash = xpl_core::util::utf16_index_of(arg, "#", 0);
        let file = match hash {
            Some(at) if at > 0 => SYM
                .replace(xpl_core::util::utf16_slice(arg, 0, at), "")
                .into_owned(),
            _ => String::new(),
        };
        let hint = states_hint(model.file(&file).map(|f| f.language.as_str()));
        let target = resolve_target_of(
            model,
            arg,
            Some(TargetKinds {
                kinds: &[SymbolKind::Enum, SymbolKind::Type, SymbolKind::Class],
                kind_hint: hint,
            }),
        )?;
        match target {
            Target::Symbol { symbol, .. } => states_entry = Some(symbol),
            other => {
                return Err(CliError::new(format!(
                    "the entry must be a type that enumerates states, not {}: `xpl outline --kind enum,type,class` lists them",
                    other.id()
                )))
            }
        }
    }

    let data_scope: Target = match (kind, entry_arg) {
        (DraftKind::Data, Some(arg)) => resolve_target(model, arg)?,
        _ => REPO_TARGET,
    };

    // A map finds moved files by their text at the commit their box was written at: git reads it by full SHA.
    let mut commits: IndexMap<String, String> = IndexMap::new();
    if kind == DraftKind::Map {
        let nodes = match loaded.explainer.0.get("nodes") {
            Some(Value::Array(items)) => items.as_slice(),
            _ => &[],
        };
        for node in nodes {
            if node.is_null() {
                return Err(CliError::other(
                    "Cannot read properties of null (reading 'provenance')",
                ));
            }
            let commit = node.get("provenance").and_then(|p| p.get("commit"));
            if !xpl_core::util::js_truthy(commit) {
                continue;
            }
            let commit = js_string(commit);
            if commits.contains_key(&commit) {
                continue;
            }
            // `node.id.startsWith(...)` on an id that is no text: what V8 throws
            let id = match node.get("id") {
                Some(Value::String(id)) => id.as_str(),
                None => {
                    return Err(CliError::other(
                        "Cannot read properties of undefined (reading 'startsWith')",
                    ))
                }
                Some(Value::Null) => {
                    return Err(CliError::other(
                        "Cannot read properties of null (reading 'startsWith')",
                    ))
                }
                Some(_) => return Err(CliError::other("node.id.startsWith is not a function")),
            };
            if !id.starts_with("file:") {
                continue;
            }
            if model.has_file(&id[5..]) || !SHORT_SHA.is_match(&commit) {
                continue;
            }
            if let Some(full) = resolve_commit(&ws.root, &commit) {
                commits.insert(commit, full);
            }
        }
    }
    let input = DraftInput {
        explainer: &loaded.explainer,
        model,
        texts,
        commits: Some(&commits),
    };
    let drafted: Result<Draft, xpl_core::Error> = match kind {
        DraftKind::Change => match change.and_then(schema::decode::<ChangeRecord>) {
            Some(record) => draft_change(&input, &record),
            None => Err(xpl_core::Error::new(
                "the change record is malformed: record the change again with `xpl change`",
            )),
        },
        DraftKind::Repo => draft_repo(&input),
        DraftKind::Map => draft_map(&input),
        DraftKind::Class => draft_class(&input, class_entry.expect("checked above")),
        DraftKind::States => draft_states(&input, states_entry.expect("checked above")),
        DraftKind::Data => draft_data(&input, &data_scope),
        DraftKind::Path => draft_path(&input, &entries),
    };
    let mut draft =
        drafted.map_err(|error| CliError::new(format!("nothing to draft: {}", error.message)))?;
    let audience = args.str("audience").map(js_trim);
    let question = args.str("question").map(js_trim);
    if audience == Some("") || question == Some("") {
        return Err(CliError::usage(
            "--audience and --question must contain text",
        ));
    }
    if let Some(patch) = draft.patch.as_object_mut() {
        if let Some(audience) = audience {
            let mut scope = match patch.get("scope") {
                Some(Value::Object(scope)) => scope.clone(),
                _ => Map::new(),
            };
            set_field(&mut scope, "audience", json!(audience));
            set_field(patch, "scope", Value::Object(scope));
        }
        if let Some(question) = question {
            if let Some(Value::Array(views)) = patch.get_mut("views") {
                for view in views {
                    if let Some(Value::Object(scope)) = view.get_mut("scope") {
                        set_field(scope, "question", json!(question));
                    }
                }
            }
            if let Some(Value::Array(tours)) = patch.get_mut("tours") {
                for tour in tours {
                    if let Some(tour) = tour.as_object_mut() {
                        set_field(
                            tour,
                            "summary",
                            json!(format!(
                                "TODO: answer {}{}. State the scope and excluded behavior.",
                                xpl_core::util::json_quote(question),
                                audience.map_or(String::new(), |a| format!(" for {a}"))
                            )),
                        );
                    }
                }
            }
        }
    }

    continue_step_ids(&mut draft.patch, &loaded.explainer)?;
    // The draft must apply as it is: check it the way `xpl apply` does, in memory.
    let check = apply_patch(
        &loaded.explainer,
        &draft.patch,
        model,
        texts,
        &ApplyOptions { actor: Actor::Llm },
    )?;
    if !check.ok {
        // the code moved since `xpl index`: not a bug of the draft
        let stale: IndexSet<Option<String>> = check
            .issues
            .iter()
            .filter(|issue| issue.severity.as_str() == "error")
            .map(|issue| STALE.captures(&issue.message).map(|c| c[1].to_string()))
            .collect();
        let issues = serde_json::to_value(&check.issues).unwrap_or(Value::Null);
        if !stale.is_empty() && stale.iter().all(Option::is_some) {
            let files: Vec<String> = stale.into_iter().flatten().collect();
            return Err(CliError::new(format!(
                "the draft cannot be built: the code changed after `xpl index` ({}). Run `xpl index`, then `xpl resolve {} --write`, and draft again.",
                files.join(", "),
                loaded.name
            ))
            .code(1)
            .extra("issues", issues));
        }
        let mut lines = vec![format!(
            "the draft does not apply to {} (a bug in xpl draft; please report it):",
            loaded.rel
        )];
        lines.extend(render_issues(&check.issues, Some(&loaded.name)));
        return Err(CliError::new(lines.join("\n"))
            .code(1)
            .extra("issues", issues));
    }
    // and what apply does not check: no id named that exists nowhere, every focus on its step's view
    let problems = draft_problems(&draft, &loaded.explainer, model);
    if !problems.is_empty() {
        let mut lines =
            vec!["the draft is not sound (a bug in xpl draft; please report it):".to_string()];
        lines.extend(problems);
        return Err(CliError::new(lines.join("\n")).code(1));
    }
    let warnings: Vec<String> = check
        .issues
        .iter()
        .map(|issue| {
            format!(
                "{}: {}",
                issue.path,
                issue.message.replace("<explainer>", &loaded.name)
            )
        })
        .collect();
    let counts = draft_counts(&draft.patch);
    let out_option = args.str("out");
    let out_path = out_option.map(|out| resolve(&ctx.cwd, out));
    if let Some(out_path) = &out_path {
        atomic_write(out_path, &json_file(&draft.patch))?;
    }
    let notes: Vec<String> = draft
        .notes
        .iter()
        .map(|n| n.replace("<explainer>", &loaded.name))
        .collect();

    if ctx.json {
        let mut data = Map::new();
        data.insert("kind".into(), json!(kind_name(kind)));
        data.insert("path".into(), json!(loaded.rel));
        if let Some(out_path) = &out_path {
            data.insert("out".into(), json!(display_path(&ctx.cwd, out_path)));
        }
        data.insert("counts".into(), json!(counts));
        data.insert("notes".into(), json!(notes));
        if let Some(entry) = &draft.entry {
            data.insert("entry".into(), json!(entry));
        }
        if !warnings.is_empty() {
            data.insert("applyWarnings".into(), json!(warnings));
        }
        data.insert("patch".into(), draft.patch);
        ctx.emit(Value::Object(data));
        return Ok(0);
    }
    let target = out_option.unwrap_or("<file>");
    let mut lines = vec![summary_line(kind, &loaded.name, &counts)];
    lines.extend(notes.iter().map(|n| format!("note: {n}")));
    lines.extend(
        warnings
            .iter()
            .map(|w| format!("warning (when you apply): {w}")),
    );
    lines.push(format!(
        "next: {}write each TODO, then `xpl lint {} --patch {target}` and `xpl apply {} {target}`",
        if out_option.is_some() {
            ""
        } else {
            "save the patch to a file outside the repo (or use -o), "
        },
        loaded.name,
        loaded.name
    ));
    if let Some(out) = out_option.filter(|_| out_path.is_some()) {
        let mut all = vec![format!("wrote {out}")];
        all.extend(lines);
        ctx.out(&all.join("\n"));
    } else {
        ctx.out(&xpl_core::util::json_stringify_pretty(&draft.patch));
        for line in &lines {
            ctx.io.err(line);
        }
    }
    Ok(0)
}
