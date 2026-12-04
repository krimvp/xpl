//! Port of `packages/cli/src/commands/update.ts`.
//!
//! `xpl update`: the bookkeeping after work on the code, for a map guide, in one run: `xpl index`, `xpl resolve
//! --write`, `xpl change <since>..HEAD` (with `--since`), and `xpl draft map`. It applies nothing.

use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use crate::args::{ArgValue, Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::{Ctx, Env};
use crate::errors::{CliError, CliResult};
use crate::fsutil::fs_error;
use crate::node_path::{join, resolve};

const PRECISE: [&str; 3] = ["auto", "off", "require"];

pub fn update_command() -> CommandSpec {
    CommandSpec::new(
        "update",
        "xpl update <explainer> [--since <rev>] [-o <file>] [--precise auto|off|require]",
        "After work on the code: index, move the guide, record the change, draft the map again",
        run,
    )
    .details([
        "Runs `xpl index`, `xpl resolve <explainer> --write`, and `xpl draft map <explainer>`.",
        "With --since, it also records the change from that revision to HEAD (`xpl change`): commit your work first.",
        "The draft holds only what changed: new files, boxes of files that are gone, a tour of the changed files.",
        "Nothing is applied. Write the TODOs, then run `xpl lint <explainer> --patch <file>` and `xpl apply`.",
        "Without -o, the draft goes to a new folder outside the repository, and the path is printed.",
        "A step that fails stops the run; the steps before it stay done.",
    ])
    .option(OptionDef::string("since", "<rev>", "Record the change from this revision to HEAD"))
    .option(OptionDef::string("out", "<file>", "Write the draft patch to a file").short('o'))
    .option(OptionDef::string("precise", "auto|off|require", "Reference resolution of the index (default auto)"))
    .positional(PositionalSpec::new("explainer"))
}

/// `os.tmpdir()` on POSIX: `TMPDIR`, `TMP` or `TEMP`, else `/tmp`, without a trailing slash. Read from the
/// command's environment, which is the process's for the binary (Decision 11).
pub fn tmpdir(env: &Env) -> String {
    let path = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| env.get(*name).filter(|value| !value.is_empty()))
        .cloned()
        .unwrap_or_else(|| "/tmp".to_string());
    match path.strip_suffix('/') {
        Some(stripped) if path.len() > 1 => stripped.to_string(),
        _ => path,
    }
}

/// `mkdtemp(prefix)`: a new folder (mode 0700) named the prefix and six random letters and digits.
pub fn mkdtemp(prefix: &str) -> CliResult<String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    loop {
        let seed = format!(
            "{}-{:?}-{}",
            std::process::id(),
            std::time::SystemTime::now(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let digest = <sha2::Sha256 as sha2::Digest>::digest(seed.as_bytes());
        let suffix: String = digest[..6]
            .iter()
            .map(|byte| CHARS[*byte as usize % CHARS.len()] as char)
            .collect();
        let path = format!("{prefix}{suffix}");
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(CliError::other(
                    fs_error(&error, "mkdtemp", &format!("{prefix}XXXXXX")).message,
                ))
            }
        }
    }
}

/// `{ ...ctx, json: false, out: (text) => said.push(text), emit: () => {} }`.
pub fn quiet_ctx(ctx: &Ctx, said: &Arc<Mutex<Vec<String>>>) -> Ctx {
    let said = said.clone();
    ctx.with_json(false)
        .with_out(move |text| {
            said.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(text.to_string())
        })
        .with_emit(|_| {})
}

/// `{ ...quiet, json: true, emit: (data) => (slot = data) }`.
fn capturing(quiet: &Ctx, slot: &Arc<Mutex<Option<Map<String, Value>>>>) -> Ctx {
    let slot = slot.clone();
    quiet.with_json(true).with_emit(move |data| {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = match data {
            Value::Object(map) => Some(map),
            _ => Some(Map::new()),
        }
    })
}

/// `n ?? 0` of a field that TypeScript reads as a number.
fn count(object: &Value, field: &str) -> Value {
    match object.get(field) {
        None | Some(Value::Null) => Value::from(0),
        Some(value) => value.clone(),
    }
}

/// `plural(n, ...)` of a JSON number.
fn plural_of(n: &Value, one: &str, many: Option<&str>) -> String {
    let text = xpl_core::util::js_string(Some(n));
    let word = if text == "1" {
        one.to_string()
    } else {
        many.map_or_else(|| format!("{one}s"), str::to_string)
    };
    format!("{text} {word}")
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let name = args.positional(0).unwrap_or_default().to_string();
    let since = args
        .str("since")
        .map(|since| xpl_core::util::js_trim(since).to_string());
    if since.as_deref() == Some("") {
        return Err(CliError::usage(
            "--since must name a revision (e.g. HEAD~1 or main)",
        ));
    }
    let precise = args.choice("precise", &PRECISE)?.unwrap_or("auto");
    if ctx.index_option.is_some() {
        return Err(CliError::usage(
            "xpl update builds its own index; omit --index",
        ));
    }

    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let quiet = quiet_ctx(ctx, &said);
    let step = |what: &str, run: &dyn Fn() -> CliResult| -> CliResult<()> {
        said.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let code = run()?;
        if code != 0 {
            let lines = said.lock().unwrap_or_else(|e| e.into_inner()).join("\n");
            return Err(CliError::new(
                xpl_core::util::js_trim(&format!("{what} failed:\n{lines}")).to_string(),
            )
            .code(code));
        }
        Ok(())
    };

    step("xpl index", &|| {
        super::build_index::run(
            &quiet,
            &Args::new([("precise", ArgValue::from(precise))], Vec::<String>::new()),
        )
    })?;
    let resolved: Arc<Mutex<Option<Map<String, Value>>>> = Arc::default();
    step("xpl resolve --write", &|| {
        super::resolve::run(
            &capturing(&quiet, &resolved),
            &Args::new([("write", ArgValue::from(true))], [name.clone()]),
        )
    })?;
    let change: Arc<Mutex<Option<Map<String, Value>>>> = Arc::default();
    if let Some(since) = since.as_deref().filter(|since| !since.is_empty()) {
        step(&format!("xpl change {since}..HEAD"), &|| {
            super::change::run(
                &capturing(&quiet, &change),
                &Args::new(
                    Vec::<(String, ArgValue)>::new(),
                    [name.clone(), format!("{since}..HEAD")],
                ),
            )
        })?;
    }
    let out = match args.str("out").filter(|out| !out.is_empty()) {
        Some(out) => resolve(&ctx.cwd, out),
        None => join(&[
            &mkdtemp(&join(&[&tmpdir(&ctx.env), "xpl-update-"]))?,
            "map.patch.json",
        ]),
    };
    let draft: Arc<Mutex<Option<Map<String, Value>>>> = Arc::default();
    step("xpl draft map", &|| {
        super::draft::run(
            &capturing(&quiet, &draft),
            &Args::new(
                [("out", ArgValue::from(out.clone()))],
                ["map", name.as_str()],
            ),
        )
    })?;

    let take = |slot: &Arc<Mutex<Option<Map<String, Value>>>>| {
        slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    };
    let resolved = Value::Object(take(&resolved).unwrap_or_default());
    let change = take(&change).map(Value::Object);
    let draft = Value::Object(take(&draft).unwrap_or_default());
    let counts = match draft.get("counts") {
        None | Some(Value::Null) => json!({}),
        Some(counts) => counts.clone(),
    };
    let notes: Vec<Value> = match draft.get("notes") {
        Some(Value::Array(notes)) => notes.clone(),
        _ => Vec::new(),
    };
    if ctx.json {
        ctx.emit(json!({
            "resolved": resolved,
            "change": change.clone().unwrap_or(Value::Null),
            "draft": { "out": out, "counts": counts, "notes": notes },
        }));
        return Ok(0);
    }
    let anchors = match resolved.get("counts") {
        None | Some(Value::Null) => json!({}),
        Some(counts) => counts.clone(),
    };
    let record = change.as_ref().and_then(|change| change.get("change"));
    let totals = change
        .as_ref()
        .and_then(|change| change.get("analysis"))
        .and_then(|analysis| analysis.get("totals"));
    let truthy = |field: &str| xpl_core::util::js_truthy(anchors.get(field));
    let base = record.and_then(|record| record.get("base"));
    let head = record.and_then(|record| record.get("head"));
    let mut lines = vec![format!(
        "index: built; {name} moved to it{}",
        if truthy("drifted") || truthy("missing") {
            format!(
                " ({}, {}: `xpl status {name}`)",
                plural_of(&count(&anchors, "drifted"), "drifted anchor", None),
                plural_of(&count(&anchors, "missing"), "missing anchor", None)
            )
        } else {
            String::new()
        }
    )];
    lines.push(
        if xpl_core::util::js_truthy(base) && xpl_core::util::js_truthy(head) {
            let short = |value: Option<&Value>| {
                let text = xpl_core::util::js_string(value);
                xpl_core::util::js_slice(&text, 0, Some(7)).to_string()
            };
            let files = totals.map_or(Value::from(0), |totals| count(totals, "files"));
            format!(
                "change: {} since {}, {}",
                short(head),
                short(base),
                plural_of(&files, "file", None)
            )
        } else {
            "change: none recorded (pass --since <rev> to record one)".to_string()
        },
    );
    lines.push(format!("draft: {out}"));
    lines.push(format!(
        "  {}, {}, {} to write",
        plural_of(&count(&counts, "overlays"), "new box", Some("new boxes")),
        plural_of(&count(&counts, "tourSteps"), "tour step", None),
        plural_of(&count(&counts, "todos"), "TODO", None)
    ));
    for note in &notes {
        lines.push(format!("note: {}", xpl_core::util::js_string(Some(note))));
    }
    lines.push(format!(
        "next: write each TODO, then `xpl lint {name} --patch {out}` and `xpl apply {name} {out}`"
    ));
    ctx.out(&lines.join("\n"));
    Ok(0)
}
