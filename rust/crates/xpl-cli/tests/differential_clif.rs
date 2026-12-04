//! The differential test of `apply`, `new`, `lint`, `feedback`, `revise` and `status`: the Rust binary and the
//! TypeScript CLI run the same command lines, and stdout, stderr, the exit code and the files a command leaves
//! must be equal, byte for byte.
//!
//! The directories are copies of the fixtures, indexed by the TypeScript CLI (`index --precise off`), with the
//! guides they commit, a guide `draft repo` writes for each, and in `ts-jobrunner` the guide of the unit tests
//! (`demo`) with anchors the user owns, and a guide that is ready (`ready`), so that a review can be accepted.
//! `XPL_DIFF_REPOS` adds real repositories (`<checkout>[@<revision>]`, comma-separated, as in
//! `differential_commands.rs`); `XPL_DIFF_ONLY` keeps the directories it names.
//!
//! What to run comes from the data: the guides of each directory and the ids they hold, the files of the
//! index. Patches are made from them: valid ones, ones apply rejects, and ones that touch what the user owns
//! (after a `--actor user` patch). Feedback files, outcomes, proposals and decisions are made from the ids too.
//! Each case is a list of command lines run one after the other in a fresh copy at the same path (a review
//! goes select, proposal, decisions, accept), and the files under `.explainer/` and `out/` are compared after
//! each line. The run id a `revise --select --json` prints is put in place of `{run}` in the lines after it.
//!
//! Known differences, normalized here: a run id is a random UUID and an outcome is stamped with the time, so
//! UUIDs become `<uuid>` and times of today become `<time>`, in the output and in the files.
//!
//! By default `ts-jobrunner` runs every case of its first guide and a few of each other guide, and the few on
//! its broken copies (stale, moved, drifted, gone, no index, a guide that is no JSON, a request queue that is no
//! JSON); the other fixtures and the real repositories run the few on their first guide. `XPL_DIFF_FULL=1` runs every case, with every flag, everywhere.
//! Without the TypeScript CLI (see `common::typescript_cli`) the test says so and passes.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use common::{
    clone_dir, fixtures_dir, full_index, git, index_dir, index_files, indexed_copy_with_guides,
    make_temp_dir_named, patch_path, read_file, typescript_cli, write_file, xpl_ts, xpl_ts_with,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::{artifact_identity, Explainer, FEEDBACK_SCHEMA};

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn ts(dir: &str, argv: &[&str]) {
    let result = xpl_ts(dir, argv);
    assert_eq!(result.code, 0, "xpl {argv:?} in {dir}: {}", result.err);
}

fn full() -> bool {
    std::env::var("XPL_DIFF_FULL").is_ok_and(|value| !value.is_empty() && value != "0")
}

// ─── The directories ────────────────────────────────────────────────────────────────────────────

struct Corpus {
    name: String,
    dir: String,
    /// A real repository: fewer cases, on fewer copies.
    big: bool,
}

fn guides(dir: &str) -> Vec<(String, Value)> {
    let mut names: Vec<String> = std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".explainer.json"))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|file| {
            let text = read_file(dir, &format!(".explainer/{file}"));
            let guide = serde_json::from_str(&text).ok()?;
            Some((file.trim_end_matches(".explainer.json").to_string(), guide))
        })
        .collect()
}

/// Adds the guide `draft repo` writes, as `draft`, when there is something to draft.
fn add_draft(dir: &str) {
    ts(dir, &["new", "draft"]);
    let patch = format!("{}/draft.json", make_temp_dir_named("xpl-diff-patch-"));
    if xpl_ts(dir, &["draft", "repo", "draft", "-o", &patch]).code == 0 {
        ts(dir, &["apply", "draft", &patch]);
    }
}

/// `ts-jobrunner`'s guide of the unit tests, with a summary and an include the user owns.
fn add_demo(dir: &str) {
    ts(dir, &["new", "demo", "--title", "Job runner"]);
    ts(dir, &["apply", "demo", &patch_path()]);
    let user = json!({
        "nodes": [{ "id": "sym:src/runner.ts#Runner.dispatch", "summary": "Mine: the loop." }],
        "views": [{ "id": "view:overview", "type": "graph", "include": ["grp:scheduling", "file:src/worker.ts", "file:src/metrics.ts", "file:src/bus.ts"] }],
    });
    let result = xpl_ts_with(
        dir,
        &["apply", "demo", "-", "--actor", "user"],
        Some(&user.to_string()),
    );
    assert_eq!(result.code, 0, "{}", result.out);
}

/// `ts-jobrunner`'s guide of the revision tests: small enough to be ready, so a review can be accepted.
fn add_ready(dir: &str) {
    ts(dir, &["new", "ready", "--title", "Dispatch guide"]);
    let patch = json!({
        "nodes": [
            {
                "id": "sym:src/runner.ts#Runner.dispatch",
                "summary": "Dispatch runs a queued job.",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }],
            },
            { "id": "file:src/queue.ts", "summary": "Queue holds pending jobs." },
        ],
        "views": [{
            "id": "view:dispatch",
            "type": "graph",
            "title": "Dispatch",
            "scope": { "root": "repo", "depth": 1 },
            "edgeKinds": [],
            "stubs": { "mode": "none" },
            "include": ["sym:src/runner.ts#Runner.dispatch", "file:src/queue.ts"],
        }],
    });
    let user = json!({ "nodes": [{ "id": "sym:src/runner.ts#Runner.dispatch", "label": "My dispatch label" }] });
    for (patch, flags) in [(patch, &[][..]), (user, &["--actor", "user"][..])] {
        let argv = [&["apply", "ready", "-"][..], flags].concat();
        let result = xpl_ts_with(dir, &argv, Some(&patch.to_string()));
        assert_eq!(result.code, 0, "{}", result.out);
    }
    ts(dir, &["ready", "ready"]);
}

fn fixtures() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixtures_dir())
        .expect("the fixtures")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with("-jobrunner"))
        .collect();
    names.sort();
    names
}

fn fixture_corpus(name: &str) -> Corpus {
    let dir = indexed_copy_with_guides(name);
    add_draft(&dir);
    if name == "ts-jobrunner" {
        add_demo(&dir);
        add_ready(&dir);
    }
    Corpus {
        name: name.to_string(),
        dir,
        big: false,
    }
}

fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// A real repository: `git archive <revision>` of a checkout, unpacked, committed, indexed, with a drafted guide.
fn repository_corpus(entry: &str) -> Corpus {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let name = repository_name(entry);
    let dir = make_temp_dir_named(&format!("xpl-diff-{name}-"));
    let mut archive = Command::new("git")
        .args(["-C", path, "archive", revision])
        .stdout(Stdio::piped())
        .spawn()
        .expect("git runs");
    let unpacked = Command::new("tar")
        .args(["-x", "-C", &dir])
        .stdin(archive.stdout.take().expect("the archive"))
        .status()
        .expect("tar runs");
    assert!(
        archive.wait().expect("git ends").success() && unpacked.success(),
        "git archive {revision} of {path} failed"
    );
    for file in index_files(&dir) {
        std::fs::remove_file(format!("{dir}/.explainer/{file}")).expect("the file goes");
    }
    // a repository again, so that the index has a commit and `new` reads git
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "snapshot"]);
    index_dir(&dir);
    add_draft(&dir);
    Corpus {
        name: name.to_string(),
        dir,
        big: true,
    }
}

/// The file most anchors point at, by the `file` fields of the guides.
fn anchored_file(dir: &str) -> Option<String> {
    fn walk(value: &Value, counts: &mut BTreeMap<String, usize>) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(file)) = map.get("file") {
                    if map.contains_key("role") || map.contains_key("symbol") {
                        *counts.entry(file.clone()).or_default() += 1;
                    }
                }
                map.values().for_each(|value| walk(value, counts));
            }
            Value::Array(items) => items.iter().for_each(|value| walk(value, counts)),
            _ => {}
        }
    }
    let mut counts = BTreeMap::new();
    for (_, guide) in guides(dir) {
        walk(&guide, &mut counts);
    }
    counts
        .into_iter()
        .filter(|(file, _)| Path::new(&format!("{dir}/{file}")).is_file())
        .max_by_key(|(_, count)| *count)
        .map(|(file, _)| file)
}

/// The broken copies of a directory, by name. The directory itself is `base`.
fn variants(corpus: &Corpus, every: bool) -> Vec<(&'static str, String)> {
    let dir = &corpus.dir;
    let mut list = vec![("base", dir.clone())];
    if !every {
        return list;
    }
    let edit = |label: &'static str, change: &dyn Fn(&str, &str), reindex: bool| {
        let copy = clone_dir(dir);
        if let Some(file) = anchored_file(&copy) {
            change(&copy, &file);
        }
        if reindex {
            index_dir(&copy);
        }
        (label, copy)
    };
    let text = |copy: &str, file: &str| read_file(copy, file);
    list.push(edit(
        "stale",
        &|copy, file| {
            write_file(copy, file, &format!("\n{}", text(copy, file)));
        },
        false,
    ));
    list.push(edit(
        "moved",
        &|copy, file| {
            write_file(copy, file, &format!("\n\n\n{}", text(copy, file)));
        },
        true,
    ));
    if corpus.big {
        return list;
    }
    list.push(edit(
        "drifted",
        &|copy, file| {
            // every seventh line twice: symbols change size and text, spans their lines
            let content = text(copy, file);
            let mut out = Vec::new();
            for (i, line) in content.split('\n').enumerate() {
                out.push(line);
                if i % 7 == 3 {
                    out.push(line);
                }
            }
            write_file(copy, file, &out.join("\n"));
        },
        true,
    ));
    list.push(edit(
        "gone",
        &|copy, file| std::fs::remove_file(format!("{copy}/{file}")).expect("the file goes"),
        true,
    ));
    let no_index = clone_dir(dir);
    for file in index_files(&no_index) {
        std::fs::remove_file(format!("{no_index}/.explainer/{file}")).expect("the file goes");
    }
    list.push(("no-index", no_index));
    if let Some((first, _)) = guides(dir).first() {
        let bad = clone_dir(dir);
        write_file(
            &bad,
            &format!(".explainer/{first}.explainer.json"),
            "{ nope",
        );
        list.push(("not-json", bad));
    }
    let queue = clone_dir(dir);
    write_file(&queue, ".explainer/requests.json", "{ not json");
    list.push(("bad-queue", queue));
    list
}

// ─── The command lines ──────────────────────────────────────────────────────────────────────────

const COLUMNS: [&str; 6] = ["apply", "new", "lint", "feedback", "revise", "status"];

#[derive(Clone)]
struct Step {
    argv: Vec<String>,
    stdin: Option<String>,
}

/// Command lines run one after the other in a fresh copy of `template`.
struct Case {
    corpus: String,
    variant: &'static str,
    template: String,
    steps: Vec<Step>,
}

fn step(argv: &[&str]) -> Step {
    Step {
        argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
        stdin: None,
    }
}

fn piped(argv: &[&str], stdin: &str) -> Step {
    Step {
        stdin: Some(stdin.to_string()),
        ..step(argv)
    }
}

/// Every id a guide holds, tour steps as `<tour>/<step>`, in the order they appear.
fn guide_ids(guide: &Value) -> Vec<String> {
    fn walk(value: &Value, tour: Option<&str>, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                let id = map.get("id").and_then(Value::as_str);
                if let Some(id) = id {
                    out.push(match tour {
                        Some(tour) if !id.contains(':') => format!("{tour}/{id}"),
                        _ => id.to_string(),
                    });
                }
                let inner = id.filter(|id| id.starts_with("tour:")).or(tour);
                map.values().for_each(|value| walk(value, inner, out));
            }
            Value::Array(items) => items.iter().for_each(|value| walk(value, tour, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(guide, None, &mut out);
    let mut seen = BTreeSet::new();
    out.retain(|id| seen.insert(id.clone()));
    out
}

/// The ids of one list of a guide (`nodes`, `concepts`, `views`, ...).
fn list_ids(guide: &Value, list: &str) -> Vec<String> {
    guide[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["id"].as_str().map(str::to_string))
        .collect()
}

/// A patch that changes the text of `id`, by the list it is in; `None` for an id a patch cannot name alone.
fn text_patch(guide: &Value, id: &str, text: &str) -> Option<Value> {
    for (list, field) in [
        ("nodes", "summary"),
        ("concepts", "summary"),
        ("edges", "summary"),
        ("tours", "summary"),
    ] {
        if list_ids(guide, list).iter().any(|known| known == id) {
            return Some(json!({ list: [{ "id": id, field: text }] }));
        }
    }
    let view = guide["views"]
        .as_array()?
        .iter()
        .find(|view| view["id"] == id)?;
    Some(json!({ "views": [{ "id": id, "type": view["type"], "title": text }] }))
}

/// The ids a patch can name alone: nodes, concepts, edges, views and tours.
fn patchable(guide: &Value) -> Vec<String> {
    ["nodes", "concepts", "views", "edges", "tours"]
        .iter()
        .flat_map(|list| list_ids(guide, list))
        .collect()
}

/// The files of the index, sorted.
fn indexed_files(dir: &str) -> Vec<String> {
    let index = full_index(dir);
    let mut files: Vec<String> = serde_json::to_value(&index).expect("an index")["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| file["path"].as_str().map(str::to_string))
        .collect();
    files.sort();
    files
}

/// A symbol id of the index and its near miss (the last letter changed), when there is one.
fn symbol_and_near_miss(dir: &str) -> Option<(String, String, String)> {
    let index = serde_json::to_value(full_index(dir)).expect("an index");
    let symbol = index["symbols"].as_array()?.iter().find(|symbol| {
        symbol["name"].as_str().is_some_and(|name| name.len() > 2)
            && symbol["file"].as_str().is_some()
    })?;
    let file = symbol["file"].as_str()?.to_string();
    let name = symbol["qualifiedName"]
        .as_str()
        .or(symbol["name"].as_str())?
        .to_string();
    let mut near = name.clone();
    let last = near.pop()?;
    near.push(if last == 'x' { 'y' } else { 'x' });
    Some((file, name, near))
}

fn identity(dir: &str, guide: &Value) -> Value {
    let explainer = Explainer(guide.as_object().expect("a guide").clone());
    serde_json::to_value(artifact_identity(&explainer, &full_index(dir))).expect("an identity")
}

const AT: &str = "2026-10-04T12:00:00.000Z";

fn pending() -> Value {
    json!({ "revision": 0, "status": "pending", "reason": "Awaiting an explicit revision pass.", "at": AT })
}

/// Writes an input file of the cases (a patch, a feedback file, ...) outside every copy, and returns its path.
fn input(inputs: &str, name: &str, value: &Value) -> String {
    write_file(inputs, name, &value.to_string())
}

#[allow(clippy::too_many_lines)]
/// The cases of the guides of `dir`. `every`: every flag with every input; `light`: the first guide only, with
/// a few of the inputs that are wrong.
fn guide_cases(
    corpus: &Corpus,
    dir: &str,
    inputs: &str,
    every: bool,
    light: bool,
) -> Vec<Vec<Step>> {
    let mut cases: Vec<Vec<Step>> = Vec::new();
    let files = indexed_files(dir);
    let symbol = symbol_and_near_miss(dir);
    let first_file = files.first().cloned().unwrap_or_else(|| "README.md".into());
    let anchored = anchored_file(dir).unwrap_or_else(|| first_file.clone());
    let named = guides(dir);
    let limit = if corpus.big || light { 1 } else { named.len() };
    for (g, (name, guide)) in named.iter().enumerate().take(limit) {
        let n = name.as_str();
        let at = |file: &str| format!("{n}-{g}-{file}");
        let ids = patchable(guide);
        let all_ids = guide_ids(guide);
        // past the first guide, the guides of `ts-jobrunner` run the light cases too
        let light = light || (!every && g > 0);
        let first = !light && (every || g == 0);

        // ── apply: valid patches ──
        let mut valid: Vec<Value> = Vec::new();
        if let Some(patch) = ids
            .first()
            .and_then(|id| text_patch(guide, id, "Changed by the differential test."))
        {
            valid.push(patch);
        }
        valid.push(json!({
            "title": "A guide the differential test renamed",
            "concepts": [{
                "id": "concept:diff-added",
                "label": "Added",
                "summary": "Added by the differential test.",
                "anchors": [{ "file": anchored, "role": "definition" }],
            }],
        }));
        let some_files: Vec<String> = files
            .iter()
            .take(3)
            .map(|file| format!("file:{file}"))
            .collect();
        valid.push(json!({
            "views": [{ "id": "view:diff-new", "type": "graph", "title": "Added view", "include": some_files }],
        }));
        if let Some((file, name, _)) = &symbol {
            valid.push(json!({
                "concepts": [{
                    "id": "concept:diff-symbol",
                    "label": "Symbol",
                    "anchors": [{ "file": file, "symbol": name, "role": "definition" }],
                }],
            }));
        }
        if let Some(view) = guide["views"].as_array().and_then(|views| {
            views
                .iter()
                .find(|view| view["steps"].as_array().is_some_and(|s| !s.is_empty()))
        }) {
            valid.push(json!({
                "views": [{ "id": view["id"], "type": view["type"], "stepsUpdate": [{ "id": view["steps"][0]["id"], "summary": "A step the differential test rewrote." }] }],
            }));
        }
        if let Some(id) = ids.last() {
            valid.push(json!({ "remove": [id] }));
        }
        valid.push(json!({}));

        // ── apply: patches apply rejects ──
        let mut invalid: Vec<Value> = vec![
            json!({ "views": [{ "id": "view:diff-bad", "type": "graph", "title": "Bad", "include": ["file:no/such/file.ts"] }] }),
            json!({ "concepts": [{ "id": "concept:diff-nolabel" }] }),
            json!({ "nodes": {} }),
            json!([]),
            json!({ "bogus": 1 }),
            json!({ "remove": ["concept:no-such-thing"] }),
            json!({ "views": [{ "id": "view:diff-odd", "type": "pie" }] }),
            json!({ "edges": [{ "id": "edge:x" }] }),
            json!({ "concepts": [{ "id": "concept:diff-span", "label": "Span", "anchors": [{ "file": anchored, "span": { "from": 0, "to": 99999 }, "role": "usage" }] }] }),
        ];
        if let Some((file, _, near)) = &symbol {
            invalid.push(json!({
                "concepts": [{ "id": "concept:diff-near", "label": "Near", "anchors": [{ "file": file, "symbol": near, "role": "definition" }] }],
            }));
        }
        if let Some(id) = all_ids.iter().find(|id| id.contains('/')) {
            invalid.push(json!({ "tours": [{ "id": id, "title": "A step is no tour" }] }));
        }

        let mut patch_files: Vec<String> = Vec::new();
        for (i, patch) in valid.iter().enumerate() {
            patch_files.push(input(inputs, &at(&format!("valid-{i}.json")), patch));
        }
        let mut bad_files: Vec<String> = Vec::new();
        for (i, patch) in invalid.iter().enumerate() {
            bad_files.push(input(inputs, &at(&format!("invalid-{i}.json")), patch));
        }
        let not_json = write_file(inputs, &at("not-json.json"), "{ \"nodes\": [");
        let empty = write_file(inputs, &at("empty.json"), "");
        bad_files.push(not_json.clone());
        bad_files.push(empty);

        for (i, file) in patch_files
            .iter()
            .enumerate()
            .take(if light { 3 } else { usize::MAX })
        {
            cases.push(vec![step(&["apply", n, file])]);
            if first || i == 0 {
                cases.push(vec![step(&["apply", n, file, "--json"])]);
                cases.push(vec![step(&["apply", n, file, "--dry-run"])]);
            }
            if every && i < 2 {
                cases.push(vec![step(&["apply", n, file, "--dry-run", "--json"])]);
                cases.push(vec![step(&["apply", n, file, "--actor", "user"])]);
                let text = std::fs::read_to_string(file).expect("a patch");
                cases.push(vec![piped(&["apply", n, "-"], &text)]);
                // the same patch twice: the second changes nothing
                cases.push(vec![step(&["apply", n, file]), step(&["apply", n, file])]);
            }
        }
        for (i, file) in bad_files
            .iter()
            .enumerate()
            .take(if light { 2 } else { usize::MAX })
        {
            cases.push(vec![step(&["apply", n, file])]);
            if first || i == 0 {
                cases.push(vec![step(&["apply", n, file, "--json"])]);
            }
        }

        // ── apply: what the user owns ──
        let owned: Vec<String> = ["nodes", "concepts"]
            .iter()
            .flat_map(|list| list_ids(guide, list))
            .take(2)
            .collect();
        if !owned.is_empty() {
            let mine: Vec<Value> = owned
                .iter()
                .filter_map(|id| text_patch(guide, id, "The user's own words."))
                .collect();
            let theirs: Vec<Value> = owned
                .iter()
                .filter_map(|id| text_patch(guide, id, "Claude's rewrite."))
                .collect();
            let merge = |patches: &[Value]| {
                let mut out = serde_json::Map::new();
                for patch in patches {
                    for (key, value) in patch.as_object().expect("a patch") {
                        let list = out.entry(key.clone()).or_insert_with(|| json!([]));
                        list.as_array_mut()
                            .expect("a list")
                            .extend(value.as_array().cloned().unwrap_or_default());
                    }
                }
                Value::Object(out)
            };
            let user = input(inputs, &at("user.json"), &merge(&mine));
            let llm = input(inputs, &at("llm.json"), &merge(&theirs));
            let mut mixed = merge(&theirs);
            mixed["concepts"]
                .as_array_mut()
                .map(|list| list.push(json!({ "id": "concept:diff-mixed", "label": "Mixed" })))
                .unwrap_or_else(|| {
                    mixed["concepts"] = json!([{ "id": "concept:diff-mixed", "label": "Mixed" }]);
                });
            let mixed = input(inputs, &at("mixed.json"), &mixed);
            let remove = input(
                inputs,
                &at("remove-owned.json"),
                &json!({ "remove": owned }),
            );
            let mut owned_case = vec![
                step(&["apply", n, &user, "--actor", "user"]),
                step(&["apply", n, &llm]),
                step(&["apply", n, &llm, "--json"]),
                step(&["apply", n, &llm, "--dry-run"]),
                step(&["apply", n, &mixed]),
                step(&["apply", n, &remove, "--json"]),
                step(&["apply", n, &remove]),
            ];
            if first {
                owned_case.push(step(&["apply", n, &llm, "--actor", "user"]));
                owned_case.push(step(&["lint", n, "--patch", &llm]));
                owned_case.push(step(&["status", n]));
            }
            cases.push(owned_case);
        }
        if let Some(view) = guide["views"]
            .as_array()
            .and_then(|views| views.iter().find(|view| view["type"] == "graph"))
            .filter(|_| !light)
        {
            let id = view["id"].as_str().unwrap_or_default();
            let include = view["include"].clone();
            let user = input(
                inputs,
                &at("user-view.json"),
                &json!({ "views": [{ "id": id, "type": "graph", "include": include }] }),
            );
            let grow = input(
                inputs,
                &at("grow.json"),
                &json!({ "views": [{ "id": id, "type": "graph", "includeAdd": [format!("file:{first_file}")] }] }),
            );
            let shrink = input(
                inputs,
                &at("shrink.json"),
                &json!({ "views": [{ "id": id, "type": "graph", "includeRemove": [format!("file:{first_file}")], "include": [] }] }),
            );
            cases.push(vec![
                step(&["apply", n, &user, "--actor", "user"]),
                step(&["apply", n, &grow]),
                step(&["apply", n, &shrink]),
                step(&["apply", n, &shrink, "--json"]),
            ]);
        }

        // ── lint ──
        cases.push(vec![step(&["lint", n])]);
        cases.push(vec![step(&["lint", n, "--json"])]);
        if first {
            cases.push(vec![step(&["lint", n, "--warn-only"])]);
            cases.push(vec![step(&["lint", n, "--strict", "--json"])]);
            cases.push(vec![step(&["lint", n, "--warn-only", "--json"])]);
        }
        for (i, file) in patch_files.iter().chain(&bad_files).enumerate() {
            if first || i < 2 {
                cases.push(vec![step(&["lint", n, "--patch", file])]);
            }
            if every {
                cases.push(vec![step(&[
                    "lint",
                    n,
                    "--patch",
                    file,
                    "--json",
                    "--warn-only",
                ])]);
            }
        }
        if first {
            if let Some(file) = patch_files.first() {
                let text = std::fs::read_to_string(file).expect("a patch");
                cases.push(vec![piped(&["lint", n, "--patch", "-"], &text)]);
                cases.push(vec![piped(&["lint", n, "--patch", "-", "--json"], &text)]);
            }
            cases.push(vec![step(&["lint", n, "--patch", "nope.json"])]);
        }

        // ── status ──
        cases.push(vec![step(&["status", n])]);
        cases.push(vec![step(&["status", n, "--json"])]);
        let views = list_ids(guide, "views");
        let shown = if every { views.len() } else { 2 };
        for view in views.iter().take(shown) {
            cases.push(vec![step(&["status", n, "--view", view])]);
            if !light {
                cases.push(vec![step(&["status", n, "--view", view, "--json"])]);
            }
        }
        if first {
            cases.push(vec![step(&["status", n, "--view", "view:nope"])]);
            cases.push(vec![step(&["status", n, "--view", "view:nope", "--json"])]);
        }

        // ── feedback ──
        let context = identity(dir, guide);
        let element = |i: usize| {
            all_ids
                .get(i)
                .or(all_ids.first())
                .cloned()
                .unwrap_or_default()
        };
        let request = |id: &str, element: &str, kind: &str, note: Option<&str>, context: &Value| {
            let mut request = json!({ "id": id, "elementId": element, "kind": kind });
            if let Some(note) = note {
                request["note"] = json!(note);
            }
            request["at"] = json!(AT);
            request["explainer"] = json!(n);
            request["context"] = context.clone();
            request["outcome"] = pending();
            request
        };
        let mut ranged = request(
            "r1",
            &element(0),
            "correct",
            Some("It retries twice."),
            &context,
        );
        ranged["range"] = json!({ "file": anchored, "fromLine": 1, "toLine": 3, "side": "head" });
        let requests = vec![
            ranged,
            request(
                "r2",
                &element(1),
                "explain",
                Some("What does this do?"),
                &context,
            ),
            request("r3", &element(2), "expand", None, &Value::Null),
            // the same question as r2, saved twice by the reader
            request(
                "r4",
                &element(1),
                "explain",
                Some("What does this do?"),
                &context,
            ),
            request(
                "r5",
                &element(0),
                "correct",
                Some("An old snapshot."),
                &json!({ "explainerHash": "stale", "sourceHash": "stale" }),
            ),
        ];
        let feedback = input(
            inputs,
            &at("feedback.json"),
            &json!({ "schema": FEEDBACK_SCHEMA, "requests": requests }),
        );
        let outcomes = input(
            inputs,
            &at("outcomes.json"),
            &json!([
                { "id": "r1", "context": context, "status": "addressed", "reason": "Done." },
                { "id": "r2", "context": context, "status": "rejected", "reason": "Out of scope." },
            ]),
        );
        // the same id as r1 with another note: a conflict
        let mut conflicting = requests[0].clone();
        conflicting["note"] = json!("Another note.");
        let bad_feedback: Vec<String> = [
            json!({}),
            json!([]),
            json!({ "schema": "other", "requests": [] }),
            json!({ "schema": FEEDBACK_SCHEMA, "requests": [{ "id": "broken" }] }),
            json!({ "schema": FEEDBACK_SCHEMA, "requests": [{ "id": "r9", "elementId": element(0), "kind": "explain", "at": AT, "context": null }] }),
            json!({ "schema": FEEDBACK_SCHEMA, "requests": [requests[0].clone(), conflicting] }),
        ]
        .iter()
        .enumerate()
        .map(|(i, value)| input(inputs, &at(&format!("bad-feedback-{i}.json")), value))
        .chain([write_file(inputs, &at("feedback-not-json.json"), "{ nope")])
        .collect();
        let bad_outcomes: Vec<String> = [
            json!([{ "id": "r-unknown", "context": context, "status": "addressed", "reason": "Done." }]),
            json!([[1]]),
            json!([1]),
            json!({}),
            json!([{ "id": "r1", "context": context, "status": "maybe", "reason": "Done." }]),
            json!([{ "id": "r1", "context": context, "status": "addressed" }]),
            json!([{ "id": "r1", "context": { "explainerHash": "x", "sourceHash": "y" }, "status": "addressed", "reason": "Done." }]),
            json!([
                { "id": "r1", "context": context, "status": "addressed", "reason": "Done." },
                { "id": "r1", "context": context, "status": "addressed", "reason": "Twice." },
            ]),
        ]
        .iter()
        .enumerate()
        .map(|(i, value)| input(inputs, &at(&format!("bad-outcomes-{i}.json")), value))
        .collect();
        let mut sequence = vec![
            step(&["feedback", n, "--import", &feedback]),
            step(&["feedback", n, "--import", &feedback, "--json"]),
            step(&["feedback", n]),
            step(&["feedback", n, "--json"]),
            step(&["feedback", n, "--export", "out/export.json"]),
            step(&["feedback", n, "--outcomes", &outcomes]),
            step(&["feedback", n]),
            step(&["feedback", n, "--outcomes", &outcomes, "--json"]),
            step(&["feedback", n, "--export", "out/after.json", "--json"]),
            step(&["status", n]),
            step(&["status", n, "--json"]),
        ];
        if light {
            // import, list, outcomes, list as JSON, status
            sequence = [0, 2, 5, 3, 9].map(|i| sequence[i].clone()).to_vec();
        } else {
            cases.push(vec![step(&["feedback", n])]);
        }
        cases.push(sequence);
        for file in bad_feedback.iter().take(if light { 1 } else { usize::MAX }) {
            cases.push(vec![step(&["feedback", n, "--import", file])]);
            if first {
                cases.push(vec![step(&["feedback", n, "--import", file, "--json"])]);
            }
        }
        for file in bad_outcomes.iter().take(if light { 1 } else { usize::MAX }) {
            cases.push(vec![
                step(&["feedback", n, "--import", &feedback]),
                step(&["feedback", n, "--outcomes", file]),
            ]);
        }
        if first {
            cases.push(vec![step(&["feedback", n, "--outcomes", &outcomes])]);
            cases.push(vec![step(&[
                "feedback",
                n,
                "--import",
                &feedback,
                "--export",
                "out/both.json",
            ])]);
            cases.push(vec![step(&[
                "feedback",
                n,
                "--export",
                "no/such/dir/x.json",
            ])]);
        }

        // ── revise ──
        let (Some(one), Some(two)) = (ids.first(), ids.iter().find(|id| Some(*id) != ids.first()))
        else {
            continue;
        };
        let review_feedback = input(
            inputs,
            &at("review-feedback.json"),
            &json!({ "schema": FEEDBACK_SCHEMA, "requests": [
                request("q1", one, "correct", Some("Say it better."), &context),
                request("q2", two, "explain", Some("Why?"), &context),
                request("q3", two, "expand", Some("More, please."), &context),
            ] }),
        );
        let Some(patch_one) = text_patch(guide, one, "A revised explanation.") else {
            continue;
        };
        let patch_two = text_patch(guide, two, "Another revised explanation.").unwrap_or(json!({}));
        let proposal = input(
            inputs,
            &at("proposal.json"),
            &json!([{ "id": "q1", "patch": patch_one }, { "id": "q2", "patch": patch_two }]),
        );
        let outside = input(
            inputs,
            &at("proposal-outside.json"),
            &json!([{ "id": "q1", "patch": patch_two }]),
        );
        let empty_proposal = input(
            inputs,
            &at("proposal-empty.json"),
            &json!([{ "id": "q1", "patch": {} }]),
        );
        let decisions = input(
            inputs,
            &at("decisions.json"),
            &json!([
                { "id": "q1", "status": "addressed", "reason": "Rewrote it." },
                { "id": "q2", "status": "rejected", "reason": "Keep it short." },
            ]),
        );
        let reconciled = input(
            inputs,
            &at("decisions-reconciled.json"),
            &json!([
                { "id": "q1", "status": "addressed", "reason": "Rewrote it.", "reconciliation": "The code moved; the text still holds." },
                { "id": "q2", "status": "unresolved", "reason": "Needs a trace.", "reconciliation": "The code moved; the text still holds." },
            ]),
        );
        let bad_decisions: Vec<String> = [
            json!({}),
            json!([{ "id": "q9", "status": "addressed", "reason": "No such request." }]),
            json!([{ "id": "q1", "status": "pending", "reason": "Not a decision." }]),
            json!([{ "id": "q1", "status": "addressed" }]),
            json!([{ "id": "q1", "status": "addressed", "reason": "Done.", "missing": [{ "id": one, "action": "keep" }] }]),
        ]
        .iter()
        .enumerate()
        .map(|(i, value)| input(inputs, &at(&format!("bad-decisions-{i}.json")), value))
        .collect();
        let bad_proposals: Vec<String> = [
            json!({}),
            json!([{ "id": "q9", "patch": {} }]),
            json!([{ "id": "q1" }]),
            json!([{ "id": "q1", "patch": { "nodes": [{ "id": "sym:no/such.ts#Nope", "summary": "x" }] } }]),
        ]
        .iter()
        .enumerate()
        .map(|(i, value)| input(inputs, &at(&format!("bad-proposal-{i}.json")), value))
        .collect();
        let import = step(&["feedback", n, "--import", &review_feedback]);
        let select = step(&["revise", n, "--select", "q1,q2", "--json"]);
        let mut review = vec![
            import,
            select,
            step(&["revise", n, "--run", "{run}"]),
            step(&["revise", n, "--run", "{run}", "--accept"]),
            step(&["revise", n, "--run", "{run}", "--decisions", &decisions]),
            step(&[
                "revise",
                n,
                "--run",
                "{run}",
                "--proposal",
                &outside,
                "--json",
            ]),
            step(&["revise", n, "--run", "{run}", "--proposal", &proposal]),
            step(&[
                "revise",
                n,
                "--run",
                "{run}",
                "--proposal",
                &proposal,
                "--json",
            ]),
            step(&["revise", n, "--run", "{run}", "--decisions", &decisions]),
            step(&[
                "revise",
                n,
                "--run",
                "{run}",
                "--decisions",
                &decisions,
                "--json",
            ]),
            step(&["revise", n, "--run", "{run}", "-o", "out/review.json"]),
            step(&["revise", n, "--run", "{run}", "--accept"]),
            step(&["revise", n, "--run", "{run}", "--accept", "--json"]),
            step(&["revise", n, "--run", "{run}"]),
            step(&["revise", n, "--run", "{run}", "--proposal", &proposal]),
            step(&["feedback", n]),
            step(&["status", n]),
        ];
        if light {
            // import, select, accept too early, proposal, decisions, accept, the requests after
            review = [0, 1, 3, 6, 8, 11, 15].map(|i| review[i].clone()).to_vec();
        } else if !first {
            review.truncate(12);
        }
        cases.push(review);
        if light {
            continue;
        }
        cases.push(vec![
            step(&["feedback", n, "--import", &review_feedback]),
            step(&["revise", n, "--select", "q1", "--include", two, "--json"]),
            step(&["revise", n, "--run", "{run}", "--proposal", &empty_proposal]),
            step(&["revise", n, "--run", "{run}", "--decisions", &reconciled]),
            step(&["revise", n, "--run", "{run}", "--accept"]),
        ]);
        if first {
            let mut errors = vec![
                step(&["feedback", n, "--import", &review_feedback]),
                step(&["revise", n, "--select", "q1,q2,q3", "--json"]),
            ];
            for file in &bad_proposals {
                errors.push(step(&["revise", n, "--run", "{run}", "--proposal", file]));
            }
            errors.push(step(&[
                "revise",
                n,
                "--run",
                "{run}",
                "--proposal",
                &proposal,
            ]));
            for file in &bad_decisions {
                errors.push(step(&["revise", n, "--run", "{run}", "--decisions", file]));
                errors.push(step(&[
                    "revise",
                    n,
                    "--run",
                    "{run}",
                    "--decisions",
                    file,
                    "--json",
                ]));
            }
            errors.push(step(&[
                "revise",
                n,
                "--run",
                "{run}",
                "--proposal",
                "nope.json",
            ]));
            errors.push(step(&[
                "revise",
                n,
                "--run",
                "{run}",
                "--proposal",
                &proposal,
                "--accept",
            ]));
            cases.push(errors);
            cases.push(vec![
                step(&["feedback", n, "--import", &review_feedback]),
                step(&["revise", n, "--select", "q1,nope"]),
                step(&["revise", n, "--select", "q1,q1"]),
                step(&["revise", n, "--select", ""]),
                step(&["revise", n, "--select", "q1", "--include", "nope:x"]),
                step(&["revise", n, "--select", "q1", "--run", "x"]),
                step(&["revise", n, "--proposal", &proposal]),
                step(&["revise", n, "--run", "bad id!"]),
                step(&["revise", n, "--run", "0123"]),
                step(&["revise", n, "--run", "0123", "--json"]),
                step(&["revise", n]),
                step(&["revise", n, "--json"]),
            ]);
        }
    }
    cases
}

/// The cases that do not depend on a guide: no arguments, names that do not exist, `new`.
fn general_cases(dir: &str, inputs: &str) -> Vec<Vec<Step>> {
    let named = guides(dir);
    let first = named.first().map(|(name, _)| name.clone());
    let any_patch = input(inputs, "general-patch.json", &json!({ "title": "General" }));
    let mut cases: Vec<Vec<Step>> = vec![
        vec![step(&["apply"])],
        vec![step(&["apply", "nope", &any_patch])],
        vec![step(&["apply", "nope", &any_patch, "--json"])],
        vec![step(&["lint"])],
        vec![step(&["lint", "--json"])],
        vec![step(&["lint", "nope"])],
        vec![step(&["status"])],
        vec![step(&["status", "--json"])],
        vec![step(&["status", "--all"])],
        vec![step(&["status", "--all", "--json"])],
        vec![step(&["status", "nope"])],
        vec![step(&["feedback"])],
        vec![step(&["feedback", "nope"])],
        vec![step(&["revise"])],
        vec![step(&["revise", "nope", "--select", "x"])],
        vec![step(&["new"])],
        vec![step(&["new", "fresh"])],
        vec![step(&["new", "fresh", "--json"])],
        vec![step(&[
            "new",
            "fresh",
            "--title",
            "How a job runs",
            "--repo",
            "acme/widgets",
            "--url",
            "https://example.com/acme/widgets",
        ])],
        vec![step(&["new", "fresh", "--title", "", "--json"])],
        vec![step(&["new", "fresh", "--repo", ""])],
        vec![step(&["new", "fresh", "--repo", "  "])],
        vec![step(&["new", "fresh", "--url", ""])],
        vec![step(&["new", "fresh", "--title", "-x"])],
        vec![step(&["new", "../evil"])],
        vec![step(&["new", "a/b"])],
        vec![step(&["new", ".hidden"])],
        vec![step(&["new", "sp ace"])],
        vec![step(&["new", "fresh.explainer.json"])],
        vec![step(&["new", "a", "b"])],
        vec![
            step(&["new", "fresh"]),
            step(&["new", "fresh"]),
            step(&["status", "fresh"]),
        ],
        vec![
            step(&["new", "fresh"]),
            step(&["lint", "fresh"]),
            step(&["status", "fresh", "--json"]),
        ],
    ];
    if let Some(first) = first {
        cases.push(vec![step(&["new", &first])]);
        cases.push(vec![step(&["new", &format!("{first}.explainer.json")])]);
        cases.push(vec![step(&["apply", &first])]);
        cases.push(vec![step(&["apply", &first, &any_patch, "extra"])]);
        cases.push(vec![step(&["apply", &first, &any_patch, "--actor", "bot"])]);
        cases.push(vec![step(&["apply", &first, "nope.json"])]);
        cases.push(vec![step(&["apply", &first, "-"])]);
        cases.push(vec![step(&["apply", &first, "src"])]);
        cases.push(vec![step(&["lint", &first, "--loud"])]);
        cases.push(vec![step(&["status", &first, "extra"])]);
        cases.push(vec![step(&["status", &first, "--all"])]);
        cases.push(vec![step(&["status", &first, "--view"])]);
        cases.push(vec![step(&["feedback", &first, "--import", "nope.json"])]);
        cases.push(vec![step(&["revise", &first, "--run"])]);
        cases.push(vec![step(&[
            "apply",
            &format!(".explainer/{first}.explainer.json"),
            &any_patch,
        ])]);
    }
    cases
}

// ─── Running a case ─────────────────────────────────────────────────────────────────────────────

/// A file or folder under a copy: its kind, mode and content (a digest when it is long).
type Tree = BTreeMap<String, String>;

/// The files under `.explainer/` (but its `cache/`) and `out/` of a copy, normalized.
fn tree(root: &str, normalize: &dyn Fn(&str) -> String) -> Tree {
    fn walk(root: &Path, path: &Path, out: &mut Tree, normalize: &dyn Fn(&str) -> String) {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let full = entry.path();
            let rel = normalize(
                &full
                    .strip_prefix(root)
                    .expect("under the root")
                    .to_string_lossy(),
            );
            // the cache of file texts is the runtime's own
            if rel == ".explainer/cache" {
                continue;
            }
            let meta = std::fs::symlink_metadata(&full).expect("metadata");
            let mode = meta.permissions().mode() & 0o7777;
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(&full).expect("a link");
                out.insert(rel, format!("link {}", target.display()));
            } else if meta.is_dir() {
                out.insert(rel, format!("dir {mode:o}"));
                walk(root, &full, out, normalize);
            } else {
                let bytes = std::fs::read(&full).expect("a file");
                let text = normalize(&String::from_utf8_lossy(&bytes));
                let content = if text.len() <= 4096 {
                    text
                } else {
                    Sha256::digest(text.as_bytes())
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect()
                };
                out.insert(rel, format!("file {mode:o} {content}"));
            }
        }
    }
    let mut out = Tree::new();
    let root = Path::new(root);
    for part in [".explainer", "out"] {
        walk(root, &root.join(part), &mut out, normalize);
    }
    out
}

/// A copy of `template` at `at`: the sources hard-linked (no command here writes them), `.explainer/` copied.
fn copy_to(template: &str, at: &str) {
    let _ = std::fs::remove_dir_all(at);
    let linked = Command::new("cp")
        .args(["-al", template, at])
        .status()
        .expect("cp runs");
    assert!(linked.success(), "cp -al {template} {at}");
    let explainer = format!("{at}/.explainer");
    if Path::new(&explainer).exists() {
        std::fs::remove_dir_all(&explainer).expect("the links go");
        let copied = Command::new("cp")
            .args(["-a", &format!("{template}/.explainer"), &explainer])
            .status()
            .expect("cp runs");
        assert!(copied.success(), "cp -a {template}/.explainer");
    }
}

struct Answer {
    code: Option<i32>,
    out: String,
    err: String,
    tree: Tree,
}

/// Runs the steps of a case in a fresh copy at `at`, each with `binary` (a function that makes the command).
fn run_case(
    binary: &dyn Fn() -> Command,
    case: &Case,
    at: &str,
    normalize: &dyn Fn(&str) -> String,
) -> Vec<Answer> {
    copy_to(&case.template, at);
    let mut run: Option<String> = None;
    let mut answers = Vec::new();
    for step in &case.steps {
        let argv: Vec<String> = step
            .argv
            .iter()
            .map(|arg| match &run {
                Some(run) => arg.replace("{run}", run),
                None => arg.clone(),
            })
            .collect();
        let mut command = binary();
        command
            .args(&argv)
            .current_dir(at)
            .env_remove("XPL_DEBUG")
            .env_remove("XPL_SKIP_STALE_CHECK")
            .env_remove("XPL_CLI")
            .stdin(if step.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("the command runs");
        if let Some(text) = &step.stdin {
            let mut pipe = child.stdin.take().expect("a pipe");
            let _ = pipe.write_all(text.as_bytes());
        }
        let output = child.wait_with_output().expect("the command ends");
        let out = String::from_utf8_lossy(&output.stdout).into_owned();
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&out) {
            if let Some(Value::String(id)) = map.get("runId") {
                run = Some(id.clone());
            }
        }
        answers.push(Answer {
            code: output.status.code(),
            out: normalize(&out),
            err: normalize(&String::from_utf8_lossy(&output.stderr)),
            tree: tree(at, normalize),
        });
    }
    let _ = std::fs::remove_dir_all(at);
    answers
}

/// Where two outputs part: the first line that differs, from each.
fn first_difference(name: &str, rust: &str, node: &str) -> String {
    let line = rust
        .split('\n')
        .zip(node.split('\n'))
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| rust.split('\n').count().min(node.split('\n').count()));
    let at = |text: &str| {
        let line = text.split('\n').nth(line).unwrap_or("(nothing)");
        line.chars().take(300).collect::<String>()
    };
    format!(
        "  {name}, line {}:\n    rust: {}\n    node: {}",
        line + 1,
        at(rust),
        at(node)
    )
}

fn tree_difference(rust: &Tree, node: &Tree) -> String {
    let paths: BTreeSet<&String> = rust.keys().chain(node.keys()).collect();
    let path = paths
        .into_iter()
        .find(|path| rust.get(*path) != node.get(*path))
        .expect("a difference");
    let show = |entry: Option<&String>| {
        entry.map_or("(nothing)".to_string(), |entry| {
            entry.chars().take(300).collect()
        })
    };
    format!(
        "  files, {path}:\n    rust: {}\n    node: {}",
        show(rust.get(path)),
        show(node.get(path))
    )
}

type Counts = BTreeMap<(String, &'static str), (usize, usize)>;

#[test]
fn apply_new_lint_feedback_revise_and_status_answer_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!("differential test of the commands skipped: {why}"));
            return;
        }
    };
    let only = std::env::var("XPL_DIFF_ONLY").ok();
    let wanted = |name: &str| {
        only.as_deref()
            .is_none_or(|only| only.split(',').any(|part| part == name))
    };
    let mut corpora: Vec<Corpus> = fixtures()
        .iter()
        .filter(|name| wanted(name))
        .map(|name| fixture_corpus(name))
        .collect();
    if let Ok(list) = std::env::var("XPL_DIFF_REPOS") {
        for entry in list.split(',').filter(|entry| !entry.is_empty()) {
            if wanted(repository_name(entry)) {
                corpora.push(repository_corpus(entry));
            }
        }
    }
    let inputs = make_temp_dir_named("xpl-diff-inputs-");
    let mut cases: Vec<Case> = Vec::new();
    let mut untouched: Vec<(String, Tree)> = Vec::new();
    let keep = |text: &str| text.to_string();
    for corpus in &corpora {
        // by default: every guide of `ts-jobrunner`, and its broken copies with fewer cases; the first guide of
        // the other fixtures; the cases that need no guide in `ts-jobrunner` and the real repositories
        let main = corpus.name == "ts-jobrunner";
        let every = full();
        let broken = every || main || corpus.big;
        let inputs = format!("{inputs}/{}", corpus.name);
        std::fs::create_dir_all(&inputs).expect("a folder");
        let general = if every || main || corpus.big {
            general_cases(&corpus.dir, &inputs)
        } else {
            Vec::new()
        };
        let thorough = guide_cases(corpus, &corpus.dir, &inputs, every, !(every || main));
        let light = guide_cases(corpus, &corpus.dir, &inputs, false, !every);
        // the cases come from the data of the unbroken directory; each broken copy runs them as they are
        for (variant, dir) in variants(corpus, broken) {
            untouched.push((dir.clone(), tree(&dir, &keep)));
            let mut lists = Vec::new();
            if variant == "base" {
                lists.extend(general.iter().cloned());
                lists.extend(thorough.iter().cloned());
            } else {
                lists.extend(light.iter().cloned());
            }
            for steps in lists {
                cases.push(Case {
                    corpus: corpus.name.clone(),
                    variant,
                    template: dir.clone(),
                    steps,
                });
            }
        }
    }

    let today = xpl_cli::requests::iso_now()[..10].to_string();
    let uuid =
        regex::Regex::new("[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")
            .expect("a pattern");
    let time = regex::Regex::new(&format!(
        r"{}T\d\d:\d\d:\d\d\.\d\d\dZ",
        regex::escape(&today)
    ))
    .expect("a pattern");
    let normalize = |text: &str| -> String {
        let text = uuid.replace_all(text, "<uuid>");
        time.replace_all(&text, "<time>").into_owned()
    };

    let node_path = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("node"))
                .find(|file| file.is_file())
        })
        .expect("node on the PATH");
    let rust = || Command::new(env!("CARGO_BIN_EXE_xpl"));
    let node = || {
        let mut command = Command::new(&node_path);
        command.arg(&script);
        command
    };
    let next = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    let counts: Mutex<Counts> = Mutex::new(BTreeMap::new());
    let accepted: Mutex<Vec<String>> = Mutex::new(Vec::new());
    // three at a time: starting Node is most of the time this takes
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    // the same path for both, so that paths in messages are equal
                    let at = format!("{}/w", make_temp_dir_named("xpl-diff-place-"));
                    let rust = run_case(&rust, case, &at, &normalize);
                    let node = run_case(&node, case, &at, &normalize);
                    let mut counts = counts.lock().expect("the counts");
                    for (i, (rust, node)) in rust.iter().zip(&node).enumerate() {
                        let mut parts = Vec::new();
                        if rust.code != node.code {
                            parts.push(format!(
                                "  exit code: rust {:?}, node {:?}",
                                rust.code, node.code
                            ));
                        }
                        if rust.out != node.out {
                            parts.push(first_difference("stdout", &rust.out, &node.out));
                        }
                        if rust.err != node.err {
                            parts.push(first_difference("stderr", &rust.err, &node.err));
                        }
                        if rust.tree != node.tree {
                            parts.push(tree_difference(&rust.tree, &node.tree));
                        }
                        let command = COLUMNS
                            .iter()
                            .find(|column| **column == case.steps[i].argv[0])
                            .copied()
                            .expect("a command of the test");
                        let count = counts.entry((case.corpus.clone(), command)).or_default();
                        count.0 += 1;
                        if parts.is_empty() {
                            count.1 += 1;
                            if rust.code == Some(0)
                                && case.steps[i].argv.iter().any(|a| a == "--accept")
                            {
                                let at = format!(
                                    "{} {} {}",
                                    case.corpus, case.variant, case.steps[i].argv[1]
                                );
                                accepted.lock().expect("the list").push(at);
                            }
                        } else {
                            let lines: Vec<String> = case.steps[..=i]
                                .iter()
                                .map(|step| format!("xpl {}", step.argv.join(" ")))
                                .collect();
                            differences.lock().expect("the list").push(format!(
                                "[{} {}] {}\n{}",
                                case.corpus,
                                case.variant,
                                lines.join(" ; "),
                                parts.join("\n")
                            ));
                            // the steps after a difference start from different files
                            break;
                        }
                    }
                }
            });
        }
    });

    let mut differences = differences.into_inner().expect("the list");
    for (dir, before) in &untouched {
        let now = tree(dir, &keep);
        if now != *before {
            differences.push(format!(
                "a command changed {dir}:\n{}",
                tree_difference(&now, before)
            ));
        }
    }
    let counts = counts.into_inner().expect("the counts");
    differences.sort();
    say(&format!(
        "differential test of apply, new, lint, feedback, revise and status, with {script}: command lines compared (equal)"
    ));
    let mut total = (0, 0);
    for corpus in &corpora {
        let mut row = format!("  {:<22}", corpus.name);
        for column in COLUMNS {
            let (compared, equal) = counts
                .get(&(corpus.name.clone(), column))
                .copied()
                .unwrap_or_default();
            total = (total.0 + compared, total.1 + equal);
            if compared > 0 {
                row.push_str(&format!("  {column} {compared} ({equal})"));
            }
        }
        say(&row);
    }
    say(&format!(
        "  all: {} compared, {} equal, {} differ",
        total.0,
        total.1,
        differences.len()
    ));
    let mut accepted = accepted.into_inner().expect("the list");
    accepted.sort();
    say(&format!("  reviews accepted: {}", accepted.join(", ")));
    // the `ready` guide of `ts-jobrunner` is there so that the path that writes a revision runs too
    assert!(
        !accepted.is_empty() || corpora.iter().all(|corpus| corpus.name != "ts-jobrunner"),
        "no review was accepted"
    );
    let shown: Vec<&str> = differences.iter().take(60).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{} differences; the first {}:\n{}",
        differences.len(),
        shown.len(),
        shown.join("\n")
    );
}
