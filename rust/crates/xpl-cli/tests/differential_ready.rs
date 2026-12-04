//! The differential test of `ready` and `guides`, and of the bundle data (`bundle_data.rs`, `guide_library.rs`):
//! the Rust binary and the TypeScript CLI run the same command lines in the same directories, and stdout, stderr
//! and the exit code must be equal, byte for byte.
//!
//! `bundle` is not ported yet, so the bundle data is compared at its seam: for each guide, TypeScript's
//! `xpl bundle --draft` writes a page, and the test builds the same bundle from `bundle_data.rs` the way
//! bundle.ts does (`workspace_readiness`, `collect_files`, `embed_index`, `collect_base_files`, `make_bundle`,
//! `guide_snapshot` for `--include-guides`). The script text of the page and `serialize_bundle` of the Rust
//! bundle must be equal, byte for byte: the viewer reads it. Each guide is bundled with the referenced files,
//! the boundary, all files, the whole index, and with the other guides of its directory included.
//!
//! The directories are copies of the fixtures, indexed by the TypeScript CLI, with the guides they commit;
//! `ts-jobrunner` once more as a git repository whose guide records a change (base files in the bundle), with
//! the committed guide next to it, so that each is bundled with the other included.
//! `XPL_DIFF_REPOS` adds real repositories as in `differential_commands.rs` (`<path>` or `<path>@<revision>`,
//! comma-separated); each gets the guides it commits and a `demo` guide that `xpl draft repo` fills.
//! `XPL_DIFF_ONLY` keeps the directories it names.
//!
//! The error paths run on copies the test breaks: no index, a stale index, a guide that is not JSON, a guide
//! with bad metadata, a drifted anchor.
//!
//! Without the TypeScript CLI (see `common::typescript_cli`) the test says so and passes.

mod common;

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use common::{
    bundle_script, clone_dir, copy_fixture, fixtures_dir, git, index_dir, index_files,
    indexed_copy_with_guides, make_temp_dir_named, read_file, typescript_cli, write_file, xpl_ts,
};
use serde_json::{json, Value};
use xpl_cli::bundle_data::{
    collect_base_files, collect_files, default_index_choice, embed_index, make_bundle, BundleParts,
    CollectOptions, EmbedOptions, FilesChoice, IndexChoice,
};
use xpl_cli::context::{create_ctx, process_env, Ctx, CtxOptions, Io};
use xpl_cli::errors::{CliError, CliResult};
use xpl_cli::guide_library::{guide_snapshot, SnapshotOptions, LIBRARY_MAX_BYTES};
use xpl_cli::readiness::workspace_readiness;
use xpl_cli::repo::{load_explainer, load_repository_guides};
use xpl_core::util::{json_stringify, JsonMap};
use xpl_core::{serialize_bundle, SerializeOptions};

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

// ─── The directories ────────────────────────────────────────────────────────────────────────────

struct Corpus {
    name: String,
    dir: String,
    /// The names of the guides in `.explainer/`, sorted.
    guides: Vec<String>,
}

fn guide_names(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(format!("{dir}/.explainer"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter_map(|name| name.strip_suffix(".explainer.json").map(str::to_string))
        .collect();
    names.sort();
    names
}

fn corpus(name: &str, dir: String) -> Corpus {
    Corpus {
        name: name.to_string(),
        guides: guide_names(&dir),
        dir,
    }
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

const CHANGE: &str = "ts-jobrunner+change";

/// `ts-jobrunner` as a git repository with a base and a head commit, and a guide that records the change.
fn change_corpus() -> Corpus {
    let dir = copy_fixture("ts-jobrunner");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    let queue = read_file(&dir, "src/queue.ts");
    let mut lines: Vec<String> = queue.split('\n').map(str::to_string).collect();
    lines.insert(10, "// a line the head adds".to_string());
    lines.remove(40);
    lines[60].push_str(" // a line the head rewrites");
    write_file(&dir, "src/queue.ts", &lines.join("\n"));
    std::fs::rename(format!("{dir}/src/bus.ts"), format!("{dir}/src/events.ts")).expect("a rename");
    std::fs::remove_file(format!("{dir}/src/metrics.ts")).expect("the file goes");
    write_file(&dir, "src/extra.ts", "export const extra = 1;\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    index_dir(&dir);
    for argv in [&["new", "demo"][..], &["change", "demo", "HEAD~1..HEAD"]] {
        let result = xpl_ts(&dir, argv);
        assert_eq!(result.code, 0, "xpl {argv:?}: {}", result.err);
    }
    // a second guide, so that each one is bundled with the other included (`guide_snapshot`)
    let committed = format!(
        "{}/ts-jobrunner/.explainer/jobrunner.explainer.json",
        fixtures_dir()
    );
    let text = std::fs::read_to_string(committed).expect("the committed guide");
    write_file(&dir, ".explainer/jobrunner.explainer.json", &text);
    corpus(CHANGE, dir)
}

fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// A real repository: `git archive <revision>` of a checkout, unpacked, indexed, and a `demo` guide drafted.
fn repository_corpus(entry: &str) -> Corpus {
    let (path, revision) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let name = repository_name(entry);
    let dir = make_temp_dir_named(&format!("xpl-ready-{name}-"));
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
    index_dir(&dir);
    if !guide_names(&dir).iter().any(|guide| guide == "demo") {
        let patch = format!(
            "{}/demo.patch.json",
            make_temp_dir_named("xpl-ready-patch-")
        );
        for argv in [
            &["new", "demo"][..],
            &["draft", "repo", "demo", "-o", &patch],
            &["apply", "demo", &patch],
        ] {
            let result = xpl_ts(&dir, argv);
            assert_eq!(result.code, 0, "xpl {argv:?} in {name}: {}", result.err);
        }
    }
    corpus(name, dir)
}

// ─── The command lines ──────────────────────────────────────────────────────────────────────────

struct Case {
    corpus: String,
    cwd: String,
    argv: Vec<String>,
}

fn add(list: &mut Vec<Case>, corpus: &str, cwd: &str, argv: &[&str]) {
    list.push(Case {
        corpus: corpus.to_string(),
        cwd: cwd.to_string(),
        argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
    });
}

/// A copy of the corpus that the caller breaks.
fn broken(corpus: &Corpus, edit: impl FnOnce(&str)) -> String {
    let copy = clone_dir(&corpus.dir);
    edit(&copy);
    copy
}

fn cases_of(corpus: &Corpus) -> Vec<Case> {
    let mut list = Vec::new();
    let (name, dir) = (corpus.name.as_str(), corpus.dir.as_str());
    for argv in [
        &["guides"][..],
        &["guides", "--json"],
        &["ready"],
        &["ready", "--json"],
    ] {
        add(&mut list, name, dir, argv);
    }
    add(&mut list, name, dir, &["ready", "nope"]);
    for guide in &corpus.guides {
        let g = guide.as_str();
        for argv in [
            &["ready", g][..],
            &["ready", g, "--json"],
            &["ready", g, "--require-review"],
            &["ready", g, "--require-review", "--json"],
            &["ready", g, "--note", "kept on purpose: the tour is short"],
            &["ready", g, "--note", "", "--json"],
            &["ready", &format!(".explainer/{g}.explainer.json"), "--json"],
        ] {
            add(&mut list, name, dir, argv);
        }
    }
    let Some(first) = corpus.guides.first() else {
        return list;
    };
    let g = first.as_str();
    // no index
    let bare = broken(corpus, |copy| {
        for file in index_files(copy) {
            std::fs::remove_file(format!("{copy}/.explainer/{file}")).expect("the file goes");
        }
    });
    add(&mut list, name, &bare, &["ready", g]);
    add(&mut list, name, &bare, &["ready", g, "--json"]);
    add(&mut list, name, &bare, &["guides", "--json"]);
    // a stale index: a source file changed since indexing
    let guide: Value =
        serde_json::from_str(&read_file(dir, &format!(".explainer/{g}.explainer.json")))
            .unwrap_or(Value::Null);
    let anchored = first_anchored_file(&guide);
    if let Some(file) = &anchored {
        let stale = broken(corpus, |copy| {
            let text = read_file(copy, file);
            write_file(copy, file, &format!("{text}\n// changed after indexing\n"));
        });
        add(&mut list, name, &stale, &["ready", g]);
        add(&mut list, name, &stale, &["ready", g, "--json"]);
        // drift: the anchored code changed, and the index was built again
        let drifted = broken(corpus, |copy| {
            let text = read_file(copy, file);
            let changed: String = text
                .split('\n')
                .map(|line| format!("{line} "))
                .collect::<Vec<_>>()
                .join("\n");
            write_file(copy, file, &changed);
            for old in index_files(copy) {
                std::fs::remove_file(format!("{copy}/.explainer/{old}")).expect("the file goes");
            }
            index_dir(copy);
        });
        add(&mut list, name, &drifted, &["ready", g]);
        add(&mut list, name, &drifted, &["ready", g, "--json"]);
    }
    // guides that are not JSON, or whose metadata is wrong
    let bad = broken(corpus, |copy| {
        write_file(copy, ".explainer/broken.explainer.json", "not json");
        write_file(
            copy,
            ".explainer/wrong.explainer.json",
            r#"{"schema":"other","title":42}"#,
        );
        write_file(
            copy,
            ".explainer/views.explainer.json",
            &json!({
                "schema": guide.get("schema"),
                "title": "Views",
                "repo": guide.get("repo"),
                "index": guide.get("index"),
                "views": [null],
            })
            .to_string(),
        );
    });
    for argv in [
        &["guides"][..],
        &["guides", "--json"],
        &["ready", "broken"],
        &["ready", "wrong", "--json"],
        &["ready", "views"],
    ] {
        add(&mut list, name, &bad, argv);
    }
    list
}

fn first_anchored_file(guide: &Value) -> Option<String> {
    xpl_core::collect_anchors(&xpl_core::Explainer(guide.as_object()?.clone()))
        .into_iter()
        .find_map(|site| xpl_core::util::str_field(site.anchor, "file").map(str::to_string))
}

// ─── The comparison of command lines ────────────────────────────────────────────────────────────

struct Answer {
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
}

fn answer(mut command: Command, case: &Case) -> Answer {
    let output = command
        .args(&case.argv)
        .current_dir(&case.cwd)
        .env_remove("XPL_DEBUG")
        .env_remove("XPL_SKIP_STALE_CHECK")
        .stdin(Stdio::null())
        .output()
        .expect("the command runs");
    Answer {
        code: output.status.code(),
        out: output.stdout,
        err: output.stderr,
    }
}

fn first_difference(name: &str, rust: &[u8], node: &[u8]) -> String {
    let (rust, node) = (String::from_utf8_lossy(rust), String::from_utf8_lossy(node));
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
        at(&rust),
        at(&node)
    )
}

fn compare_case(script: &str, case: &Case) -> Option<String> {
    let rust = answer(Command::new(env!("CARGO_BIN_EXE_xpl")), case);
    let mut node = Command::new("node");
    node.arg(script);
    let node = answer(node, case);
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
    (!parts.is_empty()).then(|| {
        format!(
            "[{}] xpl {}   (in {})\n{}",
            case.corpus,
            case.argv.join(" "),
            case.cwd,
            parts.join("\n")
        )
    })
}

// ─── The comparison of bundle data ──────────────────────────────────────────────────────────────

/// One bundle to compare: a guide, `--files`, `--embed-index`, and the guides to include.
struct BundleCase {
    corpus: String,
    dir: String,
    guide: String,
    files: Option<FilesChoice>,
    index: Option<IndexChoice>,
    include: Vec<String>,
}

fn bundle_cases(corpus: &Corpus) -> Vec<BundleCase> {
    let mut list = Vec::new();
    for guide in &corpus.guides {
        let others: Vec<String> = corpus
            .guides
            .iter()
            .filter(|other| *other != guide)
            .take(8)
            .cloned()
            .collect();
        let variants = [
            (None, None, Vec::new()),
            (Some(FilesChoice::Boundary), None, Vec::new()),
            (Some(FilesChoice::All), None, Vec::new()),
            (None, Some(IndexChoice::Full), Vec::new()),
            (
                Some(FilesChoice::Boundary),
                Some(IndexChoice::Pruned),
                others,
            ),
        ];
        for (files, index, include) in variants {
            list.push(BundleCase {
                corpus: corpus.name.clone(),
                dir: corpus.dir.clone(),
                guide: guide.clone(),
                files,
                index,
                include,
            });
        }
    }
    list
}

fn describe(case: &BundleCase) -> String {
    let mut argv = vec![
        "bundle".to_string(),
        case.guide.clone(),
        "--draft".to_string(),
    ];
    if let Some(files) = case.files {
        argv.extend(["--files".to_string(), files.to_string()]);
    }
    if let Some(index) = case.index {
        argv.extend(["--embed-index".to_string(), index.to_string()]);
    }
    if !case.include.is_empty() {
        argv.extend(["--include-guides".to_string(), case.include.join(",")]);
    }
    argv.join(" ")
}

fn quiet_ctx(dir: &str) -> Ctx {
    let io = Io::new(|_: &str| {}, |_: &str| {});
    let mut env = process_env();
    env.shift_remove("XPL_SKIP_STALE_CHECK");
    create_ctx(
        &io,
        CtxOptions {
            root: dir.to_string(),
            cwd: dir.to_string(),
            env,
            json: false,
            index_option: None,
        },
    )
}

/// The bundle of `xpl bundle <guide> --draft ...`, built as bundle.ts builds it (mode `explore`, no tour).
fn rust_bundle(case: &BundleCase) -> CliResult<JsonMap> {
    let ctx = quiet_ctx(&case.dir);
    let loaded = load_explainer(&ctx, &case.guide)?;
    let checked = workspace_readiness(&ctx, &loaded, None, false)?;
    let ws = &checked.ws;
    let collected = collect_files(&CollectOptions {
        choice: case.files,
        ..CollectOptions::new(&ctx.root, &ws.model, ws.texts(), &checked.explainer)
    })?;
    let embedded = embed_index(&EmbedOptions {
        index: ws.index(),
        model: Some(&ws.model),
        explainer: &checked.explainer,
        files: &collected.paths,
        choice: Some(
            case.index
                .unwrap_or_else(|| default_index_choice(collected.choice)),
        ),
    })?;
    let base = collect_base_files(&loaded.explainer, &ws.model, ws.texts());
    let mut bundle = make_bundle(BundleParts {
        explainer: checked.explainer.clone(),
        index: serde_json::to_value(&*embedded.index).expect("JSON"),
        files: collected.files,
        base_files: base.map(|base| base.files),
        mode: Some("explore".to_string()),
        tour: None,
        server: None,
    });
    if let Some(stale) = &ws.stale {
        bundle.insert("sourceWarning".to_string(), json!(stale.message));
    }
    bundle.insert(
        "exportInfo".to_string(),
        json!({ "status": "draft", "report": checked.report }),
    );
    bundle.insert("guideId".to_string(), json!(loaded.name));
    if !case.include.is_empty() {
        let entries = load_repository_guides(&ctx)?;
        let mut guides = Vec::new();
        let mut bytes = 0;
        for id in &case.include {
            let entry = entries
                .iter()
                .find(|entry| &entry.name == id)
                .expect("the guide is there");
            let Ok(other) = &entry.loaded else {
                continue;
            };
            let snapshot = guide_snapshot(
                &ctx,
                other,
                &SnapshotOptions {
                    draft: true,
                    choice: case.files,
                    index_choice: case.index,
                    ..SnapshotOptions::default()
                },
            )?;
            let snapshot = Value::Object(snapshot);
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
    Ok(bundle)
}

/// `None` when Rust writes the script TypeScript wrote; else what differs.
fn compare_bundle(script: &str, case: &BundleCase, out_dir: &str, n: usize) -> Option<String> {
    let page = format!("{out_dir}/page-{n}.html");
    let mut argv = vec![
        "bundle".to_string(),
        case.guide.clone(),
        "--draft".to_string(),
        "-o".to_string(),
        page.clone(),
    ];
    if let Some(files) = case.files {
        argv.extend(["--files".to_string(), files.to_string()]);
    }
    if let Some(index) = case.index {
        argv.extend(["--embed-index".to_string(), index.to_string()]);
    }
    if !case.include.is_empty() {
        argv.extend(["--include-guides".to_string(), case.include.join(",")]);
    }
    let node = Command::new("node")
        .arg(script)
        .args(&argv)
        .current_dir(&case.dir)
        .env_remove("XPL_DEBUG")
        .env_remove("XPL_SKIP_STALE_CHECK")
        .stdin(Stdio::null())
        .output()
        .expect("node runs");
    let rust = rust_bundle(case);
    let title = format!("[{}] {}", case.corpus, describe(case));
    let html = std::fs::read_to_string(&page).ok();
    let _ = std::fs::remove_file(&page);
    match (html, rust) {
        (None, Err(error)) => {
            let node_err = String::from_utf8_lossy(&node.stderr);
            (!node_err.contains(&error.message)).then(|| {
                format!(
                    "{title}\n  both fail, with other messages:\n    rust: {}\n    node: {node_err}",
                    error.message
                )
            })
        }
        (None, Ok(_)) => Some(format!(
            "{title}\n  node wrote no page ({}), rust made a bundle",
            String::from_utf8_lossy(&node.stderr).trim()
        )),
        (Some(_), Err(error)) => Some(format!(
            "{title}\n  node wrote a page, rust failed: {}",
            error.message
        )),
        (Some(html), Ok(bundle)) => {
            let node_text = bundle_script(&html).expect("the page has the script");
            let rust_text = serialize_bundle(&bundle, &SerializeOptions { pack_index: true })
                .expect("the bundle serializes");
            (rust_text != node_text).then(|| {
                let at = rust_text
                    .bytes()
                    .zip(node_text.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(rust_text.len().min(node_text.len()));
                let around = |text: &str| {
                    let bytes = &text.as_bytes()[at.saturating_sub(120)..(at + 120).min(text.len())];
                    String::from_utf8_lossy(bytes).into_owned()
                };
                format!(
                    "{title}\n  the scripts part at byte {at} of {} (rust) and {} (node):\n    rust: {}\n    node: {}",
                    rust_text.len(),
                    node_text.len(),
                    around(&rust_text),
                    around(node_text)
                )
            })
        }
    }
}

// ─── The test ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn ready_guides_and_the_bundle_data_answer_like_the_typescript_cli() {
    let script = match typescript_cli() {
        Ok(script) => script,
        Err(why) => {
            say(&format!(
                "differential test of ready and guides skipped: {why}"
            ));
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
        .map(|name| corpus(name, indexed_copy_with_guides(name)))
        .collect();
    if wanted(CHANGE) {
        corpora.push(change_corpus());
    }
    if let Ok(list) = std::env::var("XPL_DIFF_REPOS") {
        for entry in list.split(',').filter(|entry| !entry.is_empty()) {
            if wanted(repository_name(entry)) {
                corpora.push(repository_corpus(entry));
            }
        }
    }
    let cases: Vec<Case> = corpora.iter().flat_map(cases_of).collect();
    let bundles: Vec<BundleCase> = corpora.iter().flat_map(bundle_cases).collect();
    let out_dir = make_temp_dir_named("xpl-ready-pages-");

    let next = AtomicUsize::new(0);
    let next_bundle = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    // corpus -> (command lines, equal, bundles, equal)
    let counts: Mutex<BTreeMap<String, [usize; 4]>> = Mutex::new(BTreeMap::new());
    let count = |corpus: &str, slot: usize, equal: bool| {
        let mut counts = counts.lock().expect("the counts");
        let row = counts.entry(corpus.to_string()).or_default();
        row[slot] += 1;
        if equal {
            row[slot + 1] += 1;
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let found = compare_case(&script, case);
                    count(&case.corpus, 0, found.is_none());
                    differences.lock().expect("the list").extend(found);
                }
                loop {
                    let n = next_bundle.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = bundles.get(n) else { break };
                    let found = compare_bundle(&script, case, &out_dir, n);
                    count(&case.corpus, 2, found.is_none());
                    differences.lock().expect("the list").extend(found);
                }
            });
        }
    });

    let counts = counts.into_inner().expect("the counts");
    let mut differences = differences.into_inner().expect("the list");
    differences.sort();
    say(&format!(
        "differential test of ready, guides and the bundle data, with {script}: compared (equal)"
    ));
    let mut total = [0; 4];
    for corpus in &corpora {
        let row = counts.get(&corpus.name).copied().unwrap_or_default();
        for (sum, value) in total.iter_mut().zip(row) {
            *sum += value;
        }
        say(&format!(
            "  {:<22}  command lines {} ({})  bundles {} ({})",
            corpus.name, row[0], row[1], row[2], row[3]
        ));
    }
    say(&format!(
        "  all: {} command lines ({} equal), {} bundles ({} equal)",
        total[0], total[1], total[2], total[3]
    ));
    let shown: Vec<&str> = differences.iter().take(40).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{} comparisons differ; the first {}:\n{}",
        differences.len(),
        shown.len(),
        shown.join("\n")
    );
}
