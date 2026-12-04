//! Port of `packages/cli/src/commands/start.ts`.
//!
//! `xpl start`: a first guide in one run: `xpl index`, `xpl new`, `xpl draft repo` (or `draft path` with
//! `--entry`) and `xpl apply` of the draft. The draft and its notes stay outside the repository.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;
use serde_json::{json, Map, Value};
use xpl_core::{is_test_file, IndexModel, IndexedSymbol, ReferenceKind, SymbolKind, TextCache};

use super::update::{mkdtemp, quiet_ctx, tmpdir};
use crate::args::{ArgValue, Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, fs_error, json_file, with_file_lock};
use crate::node_path::join;
use crate::repo::{load_explainer, open_workspace, OpenOptions};

const PRECISE: [&str; 3] = ["auto", "off", "require"];

/// Words of a question that name nothing in the code: question words and common verbs (`put`, `get`, `make`, `run`,
/// `work`), stemmed as `stem` leaves them. Flask's `Scaffold.put` is no answer to "How is Flask put together?".
static STOP_WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    concat!(
        "how why who what when where which while whose the and but for nor not are was were been being has have had ",
        "does did doing done get got gets getting set sets put puts make makes made making take took give gave ",
        "run runs ran running use uses used using work works worked working happen happens happened go goes went ",
        "come came see saw look show tell know need want can could will would shall should may might must ",
        "with from into onto over under about after before then than there their them they this that these those ",
        "its all any each some every other one two first last new old together whole overall part parts piece ",
        "thing things way ways step steps code project repo repository"
    )
    .split(' ')
    .collect()
});

static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("[A-Za-z]{3,}").expect("a regex"));
static IED_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?:ied|ies)$").expect("a regex"));
static ING_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?:ing|ed|es|s)$").expect("a regex"));
static CAMEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("([a-z0-9])([A-Z])").expect("a regex"));
static NON_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[^A-Za-z0-9]+").expect("a regex"));
static NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("a regex"));
static ROOM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(": run `xpl draft path .*$").expect("a regex"));

/// `retried` -> `retry`, `jobs` -> `job`, `failing` -> `fail`: a rough stem, the same for the question and names.
fn stem(word: &str) -> String {
    let lower = word.to_lowercase();
    let y = IED_RE.replace(&lower, "y");
    ING_RE.replace(&y, "").into_owned()
}

/// A function or method to start the path at, guessed from the words of the question: the one (outside tests) whose
/// name and code hold the most of them (a word in the name counts twice), then the one that makes the most calls.
/// `None` when none holds a word.
fn suggest_entry<'a>(
    model: &'a IndexModel,
    texts: &TextCache<'_>,
    question: &str,
    project: Option<&str>,
) -> Option<&'a IndexedSymbol> {
    // the project's own name is in every question about it, and in much of its code
    let own: HashSet<String> = WORD_RE
        .find_iter(project.unwrap_or(""))
        .map(|word| stem(word.as_str()))
        .collect();
    let common = |word: &str| STOP_WORDS.contains(word) || own.contains(word);
    let mut words: Vec<String> = Vec::new();
    for word in WORD_RE.find_iter(question).map(|word| word.as_str()) {
        if common(&word.to_lowercase()) {
            continue;
        }
        let stemmed = stem(word);
        if utf16_len(&stemmed) >= 3 && !common(&stemmed) && !words.contains(&stemmed) {
            words.push(stemmed);
        }
    }
    let mut best: Option<(&IndexedSymbol, usize, usize)> = None;
    for sym in model.symbols() {
        if (sym.kind != SymbolKind::Function && sym.kind != SymbolKind::Method)
            || is_test_file(&sym.file)
        {
            continue;
        }
        let name = match sym.path.rfind('.') {
            Some(at) => &sym.path[at + 1..],
            None => &sym.path[..],
        };
        let spaced = CAMEL_RE.replace_all(name, "$1 $2");
        let parts: Vec<String> = NON_WORD_RE.split(&spaced).map(stem).collect();
        let body = texts
            .lines(&sym.file)
            .map(|text| {
                let start = (sym.range.start_line - 1).max(0) as usize;
                let end = sym.range.end_line.max(0) as usize;
                text.lines()
                    .skip(start)
                    .take(end.saturating_sub(start))
                    .collect::<Vec<_>>()
                    .join("\n")
                    .to_lowercase()
            })
            .unwrap_or_default();
        let score: usize = words
            .iter()
            .map(|word| {
                usize::from(parts.contains(word)) * 2 + usize::from(body.contains(word.as_str()))
            })
            .sum();
        if score == 0 {
            continue;
        }
        let calls = model
            .refs_from(&sym.id)
            .iter()
            .filter(|reference| reference.kind == ReferenceKind::Call)
            .count();
        if best.is_none_or(|(_, best_score, best_calls)| {
            score > best_score || (score == best_score && calls > best_calls)
        }) {
            best = Some((sym, score, calls));
        }
    }
    best.map(|(sym, _, _)| sym)
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn start_command() -> CommandSpec {
    CommandSpec::new(
        "start",
        "xpl start <name> --question <question> --audience <reader> [--entry <symbol>] [--precise auto|off|require]",
        "Make a first guide and its draft for a question and a reader",
        run,
    )
    .details([
        "Indexes the repository, creates a new guide, drafts a repository map and applies the draft.",
        "--entry starts a call sequence at one indexed function or method instead of a repository map: the path",
        "that answers the question. Without it, the output names where a path could start: a function the question's",
        "words name (not common words or the project's name), else the entry a package.json or pyproject.toml declares.",
        "The draft patch and all draft notes are saved outside the repository. Up to three notes and apply",
        "warnings print here; --json returns the full lists. Review the TODO text and notes before sharing.",
        "With no reference tool installed, use --precise off. It never overwrites a guide.",
        "Next: open the guide with `xpl view <name>`, complete the TODOs, then run `xpl lint <name>`.",
    ])
    .option(OptionDef::string("question", "<question>", "What the guide should explain"))
    .option(OptionDef::string("audience", "<reader>", "Who will read the guide"))
    .option(OptionDef::string("entry", "<symbol>", "Function or method where a path starts"))
    .option(OptionDef::string("precise", "auto|off|require", "Reference resolution (default auto)"))
    .positional(PositionalSpec::new("name"))
}

/// The strings of a list the draft emits, `[]` when it is no list.
fn strings(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    }
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let given = args.positional(0).unwrap_or_default();
    let name = given
        .strip_suffix(".explainer.json")
        .unwrap_or(given)
        .to_string();
    if !NAME_RE.is_match(&name) {
        return Err(CliError::usage(
            "guide name must use letters, digits, periods, underscores or hyphens",
        ));
    }
    let question = args
        .str("question")
        .map(|q| xpl_core::util::js_trim(q).to_string());
    let audience = args
        .str("audience")
        .map(|a| xpl_core::util::js_trim(a).to_string());
    let Some(question) = question.filter(|q| !q.is_empty()) else {
        return Err(CliError::usage(
            "what should this guide explain? Pass --question <question>",
        ));
    };
    let Some(audience) = audience.filter(|a| !a.is_empty()) else {
        return Err(CliError::usage(
            "who will read this guide? Pass --audience <reader>",
        ));
    };
    let precise = args.choice("precise", &PRECISE)?.unwrap_or("auto");
    let entry = args
        .str("entry")
        .map(|e| xpl_core::util::js_trim(e).to_string());
    if entry.as_deref() == Some("") {
        return Err(CliError::usage("--entry must name a source symbol"));
    }
    let entry = entry.filter(|e| !e.is_empty());
    if ctx.index_option.is_some() {
        return Err(CliError::usage(
            "xpl start builds its own index; omit --index",
        ));
    }

    let step_output: Arc<Mutex<Vec<String>>> = Arc::default();
    let quiet = quiet_ctx(ctx, &step_output);
    super::build_index::run(
        &quiet,
        &Args::new([("precise", ArgValue::from(precise))], Vec::<String>::new()),
    )?;
    super::new::run(
        &quiet,
        &Args::new(Vec::<(String, ArgValue)>::new(), [name.clone()]),
    )?;
    let guide_path = join(&[&ctx.root, ".explainer", &format!("{name}.explainer.json")]);
    let empty_guide = std::fs::read(&guide_path)
        .map_err(|error| CliError::other(fs_error(&error, "open", &guide_path).message))?;
    let drafted: Arc<Mutex<Option<Map<String, Value>>>> = Arc::default();
    let mut notes: Vec<Value> = Vec::new();
    let mut apply_warnings: Vec<Value> = Vec::new();
    let mut declared: Option<Value> = None;
    let mut paths: Option<(String, String)> = None;
    let attempt = (|| -> CliResult<()> {
        let dir = mkdtemp(&join(&[&tmpdir(&ctx.env), "xpl-first-guide-"]))?;
        let patch_path = join(&[&dir, "draft.patch.json"]);
        let notes_file = join(&[&dir, "draft-notes.json"]);
        paths = Some((patch_path.clone(), notes_file.clone()));
        let slot = drafted.clone();
        let capturing = quiet.with_json(true).with_emit(move |data| {
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = match data {
                Value::Object(map) => Some(map),
                _ => Some(Map::new()),
            }
        });
        let positionals: Vec<String> = match &entry {
            Some(entry) => vec!["path".to_string(), name.clone(), entry.clone()],
            None => vec!["repo".to_string(), name.clone()],
        };
        super::draft::run(
            &capturing,
            &Args::new(
                [
                    ("question", ArgValue::from(question.clone())),
                    ("audience", ArgValue::from(audience.clone())),
                    ("out", ArgValue::from(patch_path.clone())),
                ],
                positionals,
            ),
        )?;
        if let Some(data) = drafted.lock().unwrap_or_else(|e| e.into_inner()).take() {
            notes = strings(data.get("notes"));
            apply_warnings = strings(data.get("applyWarnings"));
            declared = data.get("entry").cloned();
        }
        atomic_write(
            &notes_file,
            &json_file(&json!({ "notes": notes, "applyWarnings": apply_warnings })),
        )
        .map_err(|error| CliError::other(error.message))?;
        let applied = super::apply::run(
            &quiet,
            &Args::new(Vec::<(String, ArgValue)>::new(), [name.clone(), patch_path]),
        )?;
        if applied != 0 {
            let last = step_output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .last()
                .cloned();
            return Err(CliError::new(
                last.unwrap_or_else(|| "the draft could not be applied".to_string()),
            ));
        }
        Ok(())
    })();
    if let Err(error) = attempt {
        with_file_lock(&guide_path, || {
            if std::fs::read(&guide_path).ok().as_deref() == Some(&empty_guide[..]) {
                std::fs::remove_file(&guide_path).map_err(|error| {
                    CliError::other(fs_error(&error, "unlink", &guide_path).message)
                })?;
            }
            Ok(())
        })?;
        return Err(error);
    }
    let (patch_path, notes_file) = paths.unwrap_or_default();

    // without --entry the draft is a map of the whole repository: say so, and where a path could start: a function
    // the question names, else where the project says it starts (the draft's declared entry)
    let mut suggested: Option<(String, String)> = None;
    if entry.is_none() {
        let loaded = load_explainer(&quiet, &name)?;
        let ws = open_workspace(
            &quiet,
            OpenOptions {
                explainer: Some(&loaded),
                ..OpenOptions::default()
            },
        )?;
        let project = loaded
            .explainer
            .0
            .get("repo")
            .and_then(|repo| repo.get("name"))
            .and_then(Value::as_str);
        if let Some(sym) = suggest_entry(&ws.model, ws.texts(), &question, project) {
            suggested = Some((
                format!("sym:{}", sym.id),
                "a guess from the question's words".to_string(),
            ));
        } else if let Some(declared) = declared
            .as_ref()
            .filter(|d| xpl_core::util::js_truthy(Some(d)))
        {
            suggested = Some((
                xpl_core::util::js_string(declared.get("id")),
                format!(
                    "where {} starts; no word of the question names a function",
                    xpl_core::util::js_string(declared.get("how"))
                ),
            ));
        }
    }
    // the path hint below names the command once: the draft's own note on room for the path keeps only the room
    if entry.is_none() {
        notes = notes
            .into_iter()
            .map(|note| match note.as_str() {
                Some(text) if text.starts_with("room is left") => {
                    Value::from(ROOM_RE.replace(text, "").into_owned())
                }
                _ => note,
            })
            .collect();
        atomic_write(
            &notes_file,
            &json_file(&json!({ "notes": notes, "applyWarnings": apply_warnings })),
        )
        .map_err(|error| CliError::other(error.message))?;
    }
    let path_hint = if entry.is_some() {
        None
    } else {
        Some(format!(
            "drafted an overview of the whole repository, not the path that answers the question (no --entry). {}",
            match &suggested {
                Some((id, why)) => format!(
                    "To draft that path, run `xpl draft path {name} {id} -o <file>` ({why}), or pass --entry next time."
                ),
                None => format!(
                    "No word of the question names a function, and no manifest names where the main path starts, so no entry is guessed: find the function the path starts at with `xpl search <word>`, then run `xpl draft path {name} <entry> -o <file>`."
                ),
            }
        ))
    };
    if ctx.json {
        let mut data = Map::new();
        data.insert("name".into(), Value::from(name.clone()));
        data.insert(
            "path".into(),
            Value::from(format!(".explainer/{name}.explainer.json")),
        );
        data.insert(
            "drafted".into(),
            Value::from(if entry.is_some() { "path" } else { "repo" }),
        );
        if let Some((id, _)) = &suggested {
            data.insert("suggestedEntry".into(), Value::from(id.clone()));
        }
        data.insert("draft".into(), Value::from(patch_path));
        data.insert("notesFile".into(), Value::from(notes_file));
        data.insert("notes".into(), Value::Array(notes));
        data.insert("applyWarnings".into(), Value::Array(apply_warnings));
        ctx.emit(Value::Object(data));
    } else {
        let text = |value: &Value| xpl_core::util::js_string(Some(value));
        let mut lines = vec![
            format!("created .explainer/{name}.explainer.json for {audience}"),
            format!("draft patch: {patch_path}"),
            format!("draft notes: {notes_file}"),
        ];
        lines.extend(
            notes
                .iter()
                .take(3)
                .map(|note| format!("note: {}", text(note))),
        );
        if notes.len() > 3 {
            lines.push(format!("note: {} more in {notes_file}", notes.len() - 3));
        }
        lines.extend(
            apply_warnings
                .iter()
                .take(3)
                .map(|warning| format!("apply warning: {}", text(warning))),
        );
        if apply_warnings.len() > 3 {
            lines.push(format!(
                "apply warning: {} more in {notes_file}",
                apply_warnings.len() - 3
            ));
        }
        if let Some(hint) = path_hint {
            lines.push(format!("note: {hint}"));
        }
        // the draft is applied already: an edited patch changes nothing until it is applied again
        // the viewer edits notes and box texts, not the titles or the tour summary the draft leaves TODOs in
        lines.push(format!(
            "next: write the TODOs in {patch_path} and run `xpl apply {name} {patch_path}`, then `xpl lint {name}`. \
             `xpl view {name}` also edits the step notes (Edit > Edit the tour) and box texts (Edit text), not the titles or the tour summary"
        ));
        ctx.out(&lines.join("\n"));
    }
    Ok(0)
}
