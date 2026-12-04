//! The differential test of `validate`, `health`, `resolve`, `anchors`, `doctor` and `skill`: the Rust binary
//! and the TypeScript CLI run the same command lines, and stdout, stderr, the exit code and the files a command
//! leaves must be equal, byte for byte.
//!
//! The directories are copies of the fixtures, indexed by the TypeScript CLI (`index --precise off`), with
//! the guides they commit, a guide `draft repo` writes for each, and in `ts-jobrunner` the guide of the unit
//! tests (`demo`) with a tour of derived steps and anchors the user owns. One more copy of `ts-jobrunner` is
//! a git repository with a guide that records a change. `XPL_DIFF_REPOS` adds real repositories (see
//! `differential_commands.rs`); `XPL_DIFF_ONLY` keeps the directories it names, `setup` for doctor and skill.
//!
//! What to run comes from the data: the guides of each directory, every id they hold (and its loose form, and
//! a near miss), the index files there are. Each directory has broken copies: no index, a stale index, code
//! that moved, drifted or is gone (indexed again), a cut index file, no guide, one guide, a guide that is no
//! JSON. `resolve --write` and `skill install` write: each run starts from the same copy at the same path, and
//! the files under it are compared after the run. Every other directory must be left as it was.
//!
//! Known differences, normalized here (PORTING.md, what a user can tell apart in a Rust build): `doctor`'s
//! `node`, `artifact` and `grammars` rows, and the launcher `skill install` writes as `bin/xpl`, with its
//! hash and the `cli` it names in `xpl-install.json`. `doctor` runs with `XPL_NO_UPDATE_CHECK=1`: the
//! registry's answer is not part of the comparison. `doctor` with an installed skill and an empty `PATH` is
//! left out: the Node launcher it would run needs `node` on the `PATH` when Rust runs it as it is.
//!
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
    clone_dir, copy_fixture, fixtures_dir, git, index_dir, index_files, indexed_copy_with_guides,
    make_temp_dir_named, patch_path, read_file, typescript_cli, write_file, xpl_ts, xpl_ts_with,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_cli::setup::SKILL_AGENTS;

/// A line on the real stderr: the test harness shows it also when the test passes.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn ts(dir: &str, argv: &[&str]) {
    let result = xpl_ts(dir, argv);
    assert_eq!(result.code, 0, "xpl {argv:?} in {dir}: {}", result.err);
}

// ─── The directories ────────────────────────────────────────────────────────────────────────────

/// An indexed directory and the names of its guides.
struct Corpus {
    name: String,
    dir: String,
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

/// `ts-jobrunner`'s guide of the unit tests: views with steps, overlays, concepts, a tour whose steps derive
/// their code from their focus, and anchors the user owns.
fn add_demo(dir: &str) {
    ts(dir, &["new", "demo", "--title", "Job runner"]);
    ts(dir, &["apply", "demo", &patch_path()]);
    let talk = json!({
        "concepts": [{ "id": "concept:bare", "label": "Bare" }],
        "tours": [{ "id": "tour:talk", "title": "Talk", "steps": [
            { "id": "t1", "view": "view:dispatch", "focus": ["dispatch:3"] },
            { "id": "t2", "view": "view:overview", "focus": ["grp:scheduling"] },
            { "id": "t3", "view": "view:dispatch", "focus": ["concept:retry-policy", "concept:bare"] },
            { "id": "t4", "view": "view:overview", "focus": [] },
            { "id": "t5", "view": "view:dispatch", "focus": ["dispatch:1"], "code": [
                { "file": "src/runner.ts", "symbol": "Runner.dispatch", "find": "await this.queue.pop()", "role": "call-site" },
            ] },
        ] }],
    });
    let user = json!({
        "concepts": [
            { "id": "concept:retry-policy", "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }] },
            { "id": "concept:mine", "label": "Mine", "anchors": [{ "file": "src/bus.ts", "role": "usage" }] },
        ],
    });
    for (patch, flags) in [(talk, &[][..]), (user, &["--actor", "user"][..])] {
        let argv = [&["apply", "demo", "-"][..], flags].concat();
        let result = xpl_ts_with(dir, &argv, Some(&patch.to_string()));
        assert_eq!(result.code, 0, "{}", result.out);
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

fn fixture_corpus(name: &str) -> Corpus {
    let dir = indexed_copy_with_guides(name);
    add_draft(&dir);
    if name == "ts-jobrunner" {
        add_demo(&dir);
    }
    Corpus {
        name: name.to_string(),
        dir,
    }
}

const CHANGE: &str = "ts-jobrunner+change";

/// `ts-jobrunner` as a git repository with two commits, and a guide that records the change between them:
/// its anchors on removed code point at the base.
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
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    index_dir(&dir);
    ts(&dir, &["new", "demo"]);
    ts(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    Corpus {
        name: CHANGE.to_string(),
        dir,
    }
}

fn repository_name(entry: &str) -> &str {
    let (path, _) = entry.rsplit_once('@').unwrap_or((entry, "HEAD"));
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// A real repository: `git archive <revision>` of a checkout, unpacked, indexed, with a drafted guide.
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
    index_dir(&dir);
    add_draft(&dir);
    Corpus {
        name: name.to_string(),
        dir,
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

/// The broken copies of a directory, by name. The base directory itself is `base`.
fn variants(corpus: &Corpus) -> Vec<(&'static str, String)> {
    let dir = &corpus.dir;
    let mut list = vec![("base", dir.clone())];
    let names: Vec<String> = guides(dir).into_iter().map(|(name, _)| name).collect();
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
    let cut = clone_dir(dir);
    for file in index_files(&cut) {
        let path = format!(".explainer/{file}");
        let text = read_file(&cut, &path);
        write_file(&cut, &path, &text[..text.len() / 2]);
    }
    list.push(("cut-index", cut));
    let without = |keep: &dyn Fn(&str) -> bool| {
        let copy = clone_dir(dir);
        for name in &names {
            if !keep(name) {
                std::fs::remove_file(format!("{copy}/.explainer/{name}.explainer.json"))
                    .expect("the guide goes");
            }
        }
        copy
    };
    list.push(("no-guide", without(&|_| false)));
    if let Some(first) = names.first() {
        if names.len() > 1 {
            list.push(("one-guide", without(&|name| name == first)));
        }
        let bad = without(&|name| name == first);
        write_file(
            &bad,
            &format!(".explainer/{first}.explainer.json"),
            "{ nope",
        );
        list.push(("not-json", bad));
        let empty = without(&|name| name == first);
        write_file(&empty, &format!(".explainer/{first}.explainer.json"), "{}");
        list.push(("empty-guide", empty));
    }
    list
}

// ─── The command lines ──────────────────────────────────────────────────────────────────────────

struct Case {
    corpus: String,
    /// The column of the report: the command.
    command: &'static str,
    cwd: String,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    /// A command that writes: `place` is made a copy of `template` (or removed) before each run, and the
    /// files under it are compared after the run.
    writes: Option<(Option<String>, String)>,
}

struct Cases {
    corpus: String,
    list: Vec<Case>,
}

impl Cases {
    fn add(&mut self, cwd: &str, argv: &[&str]) {
        self.full(cwd, argv, &[], None);
    }

    fn full(
        &mut self,
        cwd: &str,
        argv: &[&str],
        env: &[(&str, &str)],
        writes: Option<(Option<String>, String)>,
    ) {
        let command = COLUMNS
            .iter()
            .find(|column| Some(*column) == argv.first())
            .copied()
            .expect("a command of the test");
        self.list.push(Case {
            corpus: self.corpus.clone(),
            command,
            cwd: cwd.to_string(),
            argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
            env: env
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
            writes,
        });
    }
}

/// `count` items of a list, evenly spaced from the first one on.
fn spread<T: Clone>(list: &[T], count: usize) -> Vec<T> {
    if list.len() <= count {
        return list.to_vec();
    }
    (0..count)
        .map(|i| list[i * list.len() / count].clone())
        .collect()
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

/// A unique folder that does not exist yet, for a command that writes.
fn place() -> String {
    format!("{}/p", make_temp_dir_named("xpl-diff-place-"))
}

fn guide_cases(cases: &mut Cases, label: &str, dir: &str, big: bool) {
    let names: Vec<(String, Value)> = guides(dir);
    let index = index_files(dir);
    let base = label == "base";
    // without a guide argument: the only guide, or a list, or a pointer to `xpl new`
    for command in ["validate", "resolve", "anchors"] {
        cases.add(dir, &[command]);
        cases.add(dir, &[command, "--json"]);
    }
    cases.add(dir, &["health"]);
    cases.add(dir, &["health", "--json"]);
    for (name, guide) in &names {
        let name = name.as_str();
        for more in [
            &[][..],
            &["--json"],
            &["--lenient"],
            &["--lenient", "--json"],
        ] {
            cases.add(dir, &[&["validate", name][..], more].concat());
        }
        cases.add(dir, &["resolve", name]);
        cases.add(dir, &["resolve", name, "--json"]);
        cases.add(dir, &["anchors", name]);
        cases.add(dir, &["anchors", name, "--json"]);
        // `--index`: each index file there is
        for file in &index {
            let path = format!(".explainer/{file}");
            cases.add(dir, &["validate", name, "--index", &path, "--json"]);
            cases.add(dir, &["resolve", name, "--index", &path]);
            cases.add(dir, &["anchors", name, "--index", &path]);
        }
        let ids = guide_ids(guide);
        let picked = spread(
            &ids,
            if !base {
                6
            } else if big {
                25
            } else {
                30
            },
        );
        for id in &picked {
            cases.add(dir, &["anchors", name, id]);
        }
        if !base {
            continue;
        }
        for id in spread(&ids, if big { 8 } else { 10 }) {
            cases.add(dir, &["anchors", name, &id, "--json"]);
            cases.add(dir, &["anchors", name, &id, "--full"]);
            for n in ["0", "1", "2", "3", "13"] {
                cases.add(dir, &["anchors", name, &id, "--max-lines", n]);
            }
            // the loose form of an id, and a near miss
            if let Some((_, rest)) = id.split_once(':') {
                cases.add(dir, &["anchors", name, rest]);
            }
            cases.add(dir, &["anchors", name, &format!("{id}x")]);
            cases.add(dir, &["anchors", name, &format!("{id}x"), "--json"]);
        }
        let three: Vec<&str> = picked.iter().take(3).map(String::as_str).collect();
        cases.add(dir, &[&["anchors", name][..], &three].concat());
        cases.add(dir, &[&["anchors", name][..], &three, &["--json"]].concat());
        cases.add(dir, &["anchors", name, "--full"]);
        cases.add(dir, &["anchors", name, "--max-lines", "2", "--json"]);
        for bad in ["many", "-1", "1.5", ""] {
            cases.add(dir, &["anchors", name, "--max-lines", bad]);
        }
        cases.add(dir, &["anchors", name, "--max-lines"]);
        cases.add(dir, &["anchors", name, "zzz"]);
        cases.add(dir, &["anchors", name, "zzz", "--json"]);
        cases.add(dir, &["validate", name, "--bogus"]);
        cases.add(dir, &["validate", name, "extra"]);
        cases.add(dir, &["resolve", name, "--allow-stale"]);
        cases.add(dir, &["health", name]);
        cases.add(dir, &["validate", name, "--index", "nope.json"]);
        cases.add(dir, &["anchors", name, "--index", "nope.json", "--json"]);
        // from another working directory
        for argv in [
            &["validate", name, "--root", dir][..],
            &["resolve", name, "--root", dir, "--json"],
            &["anchors", name, "--root", dir, "--max-lines", "4"],
            &["health", "--root", dir],
        ] {
            cases.add("/", argv);
        }
        cases.add(dir, &["validate", name, "--root", "no-such-folder"]);
    }
    for command in ["validate", "resolve", "anchors"] {
        cases.add(dir, &[command, "nope"]);
        cases.add(dir, &[command, "nope", "--json"]);
    }

    // `resolve --write`: on a copy at the same path for each run
    for (name, _) in names.iter().take(if big { 1 } else { 3 }) {
        let template = Some(dir.to_string());
        let mut write = |argv: &[&str], env: &[(&str, &str)]| {
            let at = place();
            let argv = [&argv[..1], &[name.as_str()], &argv[1..]].concat();
            cases.full(&at, &argv, env, Some((template.clone(), at.clone())));
        };
        write(&["resolve", "--write"], &[]);
        write(&["resolve", "--write", "--json"], &[]);
        if label == "stale" {
            write(&["resolve", "--write", "--allow-stale"], &[]);
            write(&["resolve", "--write", "--allow-stale", "--json"], &[]);
            write(&["resolve", "--write"], &[("XPL_SKIP_STALE_CHECK", "1")]);
        }
    }
}

fn cases_of(corpus: &Corpus, variants: &[(&'static str, String)], big: bool) -> Vec<Case> {
    let mut cases = Cases {
        corpus: corpus.name.clone(),
        list: Vec::new(),
    };
    for (label, dir) in variants {
        if big && matches!(*label, "drifted" | "empty-guide") {
            continue;
        }
        guide_cases(&mut cases, label, dir, big);
    }
    cases.list
}

// ─── doctor and skill ───────────────────────────────────────────────────────────────────────────

const SETUP: &str = "setup";

/// A skill as the TypeScript CLI installs it, and copies of it that are no longer as installed.
fn skill_templates() -> Vec<Option<String>> {
    let installed = format!("{}/skill", make_temp_dir_named("xpl-diff-skill-"));
    ts("/", &["skill", "install", "--dir", &installed]);
    let mut list = vec![Some(installed.clone())];
    let changed = |change: &dyn Fn(&str)| {
        let copy = clone_dir(&installed);
        change(&copy);
        Some(copy)
    };
    for version in ["0.1.0", "0.4.0", "0.3"] {
        list.push(changed(&|dir| {
            let path = format!("{dir}/xpl-install.json");
            let text = std::fs::read_to_string(&path).expect("the install file");
            std::fs::write(
                path,
                text.replacen("\"0.3.0\"", &format!("\"{version}\""), 1),
            )
            .expect("a write");
        }));
    }
    list.push(changed(&|dir| {
        write_file(dir, "SKILL.md", "# changed\n");
    }));
    list.push(changed(&|dir| {
        std::fs::remove_file(format!("{dir}/SKILL.md")).expect("the file goes");
    }));
    list.push(changed(&|dir| {
        write_file(dir, "xpl-install.json", "{ nope");
    }));
    list.push(changed(&|dir| {
        std::fs::remove_file(format!("{dir}/xpl-install.json")).expect("the file goes");
    }));
    list.push(changed(&|dir| {
        std::os::unix::fs::symlink("/etc/hostname", format!("{dir}/linked")).expect("a link");
    }));
    let unmanaged = make_temp_dir_named("xpl-diff-skill-");
    write_file(&unmanaged, "notes.md", "mine\n");
    list.push(Some(unmanaged));
    let file = make_temp_dir_named("xpl-diff-skill-");
    list.push(Some(write_file(&file, "skill", "not a folder\n")));
    list.push(Some(make_temp_dir_named("xpl-diff-skill-")));
    list.push(None);
    list
}

fn setup_cases() -> Vec<Case> {
    let mut cases = Cases {
        corpus: SETUP.to_string(),
        list: Vec::new(),
    };
    let home = make_temp_dir_named("xpl-diff-home-");
    let project = make_temp_dir_named("xpl-diff-project-");
    let quiet = [("HOME", home.as_str()), ("XPL_NO_UPDATE_CHECK", "1")];
    let doctor = |cases: &mut Cases, argv: &[&str], env: &[(&str, &str)]| {
        let env = [&quiet[..], env].concat();
        cases.full(&project, &[&["doctor"][..], argv].concat(), &env, None);
    };
    for agent in ["none"].into_iter().chain(SKILL_AGENTS) {
        doctor(&mut cases, &["--agent", agent], &[]);
        doctor(&mut cases, &["--agent", agent, "--json"], &[]);
        doctor(&mut cases, &["--agent", agent, "--json"], &[("PATH", "")]);
    }
    for argv in [
        &[][..],
        &["--json"],
        &["--agent", "unknown"],
        &["--agent", "unknown", "--json"],
        &["--agent"],
        &["extra"],
        &["--help"],
        &["--skill-dir"],
    ] {
        doctor(&mut cases, argv, &[]);
    }
    let templates = skill_templates();
    for template in &templates {
        let dir = template
            .clone()
            .unwrap_or_else(|| format!("{home}/missing"));
        doctor(&mut cases, &["--skill-dir", &dir], &[]);
        doctor(&mut cases, &["--skill-dir", &dir, "--json"], &[]);
        doctor(&mut cases, &["--agent", "codex", "--skill-dir", &dir], &[]);
    }
    // a skill at an agent's own folder: in a home, and in the project for devin
    let installed = templates[0].clone().expect("an installed skill");
    let agent_home = make_temp_dir_named("xpl-diff-home-");
    let agent_project = make_temp_dir_named("xpl-diff-project-");
    for folder in [
        format!("{agent_home}/.claude/skills"),
        format!("{agent_home}/.agents/skills"),
        format!("{agent_project}/.agents/skills"),
    ] {
        std::fs::create_dir_all(&folder).expect("a folder");
        let copy = clone_dir(&installed);
        std::fs::rename(copy, format!("{folder}/code-explainer")).expect("a move");
    }
    for agent in SKILL_AGENTS {
        for json in [&[][..], &["--json"]] {
            let argv = [&["doctor", "--agent", agent][..], json].concat();
            let env = [("HOME", agent_home.as_str()), ("XPL_NO_UPDATE_CHECK", "1")];
            cases.full(&agent_project, &argv, &env, None);
            let argv = [&argv[..], &["--root", &agent_project]].concat();
            cases.full("/", &argv, &env, None);
        }
    }

    // skill install: into each starting state, at the same path for each run
    let mut install = |argv: &[&str], template: &Option<String>, home_is_place: bool| {
        let at = place();
        let target = format!("{at}/skill");
        let argv: Vec<&str> = argv
            .iter()
            .map(|arg| {
                if *arg == "<dir>" {
                    target.as_str()
                } else {
                    *arg
                }
            })
            .collect();
        // the place holds the skill folder, or is the home or project its agent installs into
        let template = template.as_ref().map(|template| {
            let parent = make_temp_dir_named("xpl-diff-template-");
            let inner = if home_is_place {
                format!("{parent}/.claude/skills/code-explainer")
            } else {
                format!("{parent}/skill")
            };
            std::fs::create_dir_all(Path::new(&inner).parent().expect("a parent"))
                .expect("a folder");
            copy_to(template, &inner);
            parent
        });
        let env = [("HOME", at.as_str()), ("XPL_NO_UPDATE_CHECK", "1")];
        cases.full(&at, &argv, &env, Some((template, at.clone())));
    };
    for template in &templates {
        install(&["skill", "install", "--dir", "<dir>"], template, false);
        install(
            &["skill", "install", "--dir", "<dir>", "--json"],
            template,
            false,
        );
        install(&["skill", "install"], template, true);
    }
    let empty = Some(make_temp_dir_named("xpl-diff-template-"));
    for agent in SKILL_AGENTS {
        install(&["skill", "install", "--agent", agent], &empty, false);
        install(
            &["skill", "install", "--agent", agent, "--json"],
            &empty,
            false,
        );
    }
    for argv in [
        &["skill", "install", "--dir", "nested/folder/skill"][..],
        &["skill", "install", "--dir", "."],
        &["skill"],
        &["skill", "--json"],
        &["skill", "remove"],
        &["skill", "install", "extra"],
        &["skill", "install", "--agent", "none"],
        &["skill", "install", "--agent", "bogus", "--json"],
        &["skill", "install", "--dir"],
        &["skill", "--help"],
    ] {
        install(argv, &empty, false);
    }
    cases.list
}

// ─── The comparison ─────────────────────────────────────────────────────────────────────────────

/// A file or folder under a place: its kind, mode and content (a digest).
type Tree = BTreeMap<String, String>;

fn tree(root: &str) -> Tree {
    fn walk(root: &Path, path: &Path, out: &mut Tree) {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let full = entry.path();
            let rel = full
                .strip_prefix(root)
                .expect("under the root")
                .to_string_lossy()
                .into_owned();
            let meta = std::fs::symlink_metadata(&full).expect("metadata");
            let mode = meta.permissions().mode() & 0o7777;
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(&full).expect("a link");
                out.insert(rel, format!("link {}", target.display()));
            } else if meta.is_dir() {
                out.insert(rel, format!("dir {mode:o}"));
                walk(root, &full, out);
            } else {
                let bytes = std::fs::read(&full).expect("a file");
                let text = String::from_utf8_lossy(&bytes);
                let content = if bytes.len() <= 4096 {
                    text.into_owned()
                } else {
                    Sha256::digest(&bytes)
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
    if let Ok(meta) = std::fs::symlink_metadata(root) {
        out.insert(String::new(), format!("root {}", meta.is_dir()));
    }
    walk(root, root, &mut out);
    out
}

/// The launcher and the CLI it names differ by design: the Node script against an `sh` script that runs the
/// binary (PORTING.md).
fn normalize_tree(mut tree: Tree) -> Tree {
    let cli = regex::Regex::new(r#""cli": "[^"]*""#).expect("a pattern");
    let hash = regex::Regex::new(r#""bin/xpl": "[0-9a-f]{64}""#).expect("a pattern");
    for (path, entry) in tree.iter_mut() {
        if path.ends_with("bin/xpl") && entry.starts_with("file ") {
            *entry = format!("{} <launcher>", &entry[..9]);
        } else if path.ends_with("xpl-install.json") {
            let text = cli.replace_all(entry, "\"cli\": \"<cli>\"");
            *entry = hash
                .replace_all(&text, "\"bin/xpl\": \"<hash>\"")
                .into_owned();
        }
    }
    tree
}

/// `doctor`'s rows about the build itself: `node`, `artifact` and `grammars` (PORTING.md).
fn normalize_doctor(text: &str) -> String {
    let row = regex::Regex::new(r"^(\S+ \S+ (node|artifact|grammars)): .*$").expect("a pattern");
    let mut inside = false;
    text.split('\n')
        .map(|line| {
            if let Some(found) = row.captures(line) {
                return format!("{}: <build>", &found[1]);
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with("\"id\": ") {
                inside = ["\"node\"", "\"artifact\"", "\"grammars\""]
                    .iter()
                    .any(|id| trimmed.contains(id));
            }
            if inside
                && (trimmed.starts_with("\"detail\": ") || trimmed.starts_with("\"recovery\": "))
            {
                let key = trimmed.split(':').next().unwrap_or_default();
                let indent = &line[..line.len() - trimmed.len()];
                let comma = if line.ends_with(',') { "," } else { "" };
                return format!("{indent}{key}: \"<build>\"{comma}");
            }
            line.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct Answer {
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
    tree: Tree,
}

fn copy_to(from: &str, to: &str) {
    let source = Path::new(from);
    if source.is_file() {
        std::fs::copy(source, to).expect("a copy");
        return;
    }
    let copy = clone_dir(from);
    std::fs::rename(copy, to).expect("a move");
}

fn answer(mut command: Command, case: &Case) -> Answer {
    if let Some((template, at)) = &case.writes {
        let _ = std::fs::remove_dir_all(at);
        let _ = std::fs::remove_file(at);
        match template {
            Some(template) => copy_to(template, at),
            None => std::fs::create_dir_all(at).expect("a folder"),
        }
    }
    let output = command
        .args(&case.argv)
        .current_dir(&case.cwd)
        .env_remove("XPL_DEBUG")
        .env_remove("XPL_SKIP_STALE_CHECK")
        .env_remove("XPL_CLI")
        .envs(case.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .output()
        .expect("the command runs");
    let tree = match &case.writes {
        Some((_, at)) => normalize_tree(tree(at)),
        None => Tree::new(),
    };
    let (mut out, mut err) = (output.stdout, output.stderr);
    if case.command == "doctor" {
        out = normalize_doctor(&String::from_utf8_lossy(&out)).into_bytes();
        err = normalize_doctor(&String::from_utf8_lossy(&err)).into_bytes();
    }
    Answer {
        code: output.status.code(),
        out,
        err,
        tree,
    }
}

/// Where two outputs part: the first line that differs, from each.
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

const COLUMNS: [&str; 6] = [
    "validate", "health", "resolve", "anchors", "doctor", "skill",
];

#[test]
fn validate_health_resolve_anchors_doctor_and_skill_answer_like_the_typescript_cli() {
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
    let mut corpora: Vec<(Corpus, bool)> = fixtures()
        .iter()
        .filter(|name| wanted(name))
        .map(|name| (fixture_corpus(name), false))
        .collect();
    if wanted(CHANGE) {
        corpora.push((change_corpus(), false));
    }
    if let Ok(list) = std::env::var("XPL_DIFF_REPOS") {
        for entry in list.split(',').filter(|entry| !entry.is_empty()) {
            if wanted(repository_name(entry)) {
                corpora.push((repository_corpus(entry), true));
            }
        }
    }
    let mut cases: Vec<Case> = Vec::new();
    let mut untouched: Vec<(String, Tree)> = Vec::new();
    for (corpus, big) in &corpora {
        let variants = variants(corpus);
        for (_, dir) in &variants {
            untouched.push((dir.clone(), tree(dir)));
        }
        cases.extend(cases_of(corpus, &variants, *big));
    }
    if wanted(SETUP) {
        cases.extend(setup_cases());
    }

    // by its path: some cases run with an empty `PATH`
    let node_path = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("node"))
                .find(|file| file.is_file())
        })
        .expect("node on the PATH");
    let next = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    let counts: Mutex<Counts> = Mutex::new(BTreeMap::new());
    // three at a time: starting Node is most of the time this takes
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let rust = answer(Command::new(env!("CARGO_BIN_EXE_xpl")), case);
                    let mut node = Command::new(&node_path);
                    node.arg(&script);
                    let node = answer(node, case);
                    // a copy of a real repository is large: the place goes once both runs are compared
                    if let Some((_, at)) = &case.writes {
                        let _ = std::fs::remove_dir_all(at);
                    }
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
                    let mut counts = counts.lock().expect("the counts");
                    let count = counts
                        .entry((case.corpus.clone(), case.command))
                        .or_default();
                    count.0 += 1;
                    if parts.is_empty() {
                        count.1 += 1;
                    } else {
                        let env: Vec<String> = case
                            .env
                            .iter()
                            .map(|(name, value)| format!("{name}={value}"))
                            .collect();
                        let found = format!(
                            "[{}] {} xpl {}   (in {})\n{}",
                            case.corpus,
                            env.join(" "),
                            case.argv.join(" "),
                            case.cwd,
                            parts.join("\n")
                        );
                        differences.lock().expect("the list").push(found);
                    }
                }
            });
        }
    });

    let mut differences = differences.into_inner().expect("the list");
    for (dir, before) in &untouched {
        if tree(dir) != *before {
            differences.push(format!(
                "a command changed {dir}:\n{}",
                tree_difference(&tree(dir), before)
            ));
        }
    }
    let counts = counts.into_inner().expect("the counts");
    differences.sort();
    say(&format!(
        "differential test of validate, health, resolve, anchors, doctor and skill, with {script}: command lines compared (equal)"
    ));
    let mut total = (0, 0);
    let names = corpora
        .iter()
        .map(|(corpus, _)| corpus.name.clone())
        .chain(wanted(SETUP).then(|| SETUP.to_string()));
    for name in names {
        let mut row = format!("  {name:<22}");
        for column in COLUMNS {
            let (compared, equal) = counts
                .get(&(name.clone(), column))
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
    let shown: Vec<&str> = differences.iter().take(60).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{} differences; the first {}:\n{}",
        differences.len(),
        shown.len(),
        shown.join("\n")
    );
}
