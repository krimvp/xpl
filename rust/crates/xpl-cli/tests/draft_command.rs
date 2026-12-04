//! The cases of `packages/cli/test/draft.test.ts`, `draft-path.test.ts` and `draft-architecture.test.ts` that run
//! `xpl draft` (and `xpl apply`, `xpl lint` on its patch). The direct calls are in `tests/draft.rs` and
//! `tests/outside.rs`.

mod common;
mod draft_common;

use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};

use common::{
    clone_dir, copy_fixture, git, index_dir, is_match, make_temp_dir_named, read_json, write_file,
    xpl, xpl_json,
};
use draft_common::*;
use serde_json::{json, Value};
use xpl_cli::commands::draft::patch_anchors;
use xpl_cli::draft::DRAFT_LIMITS;

struct Checked {
    patch: Value,
    notes: Vec<String>,
}

/// Runs a draft into a file, applies it, validates, and lints; returns the patch and the lint result.
fn draft_apply_check(dir: &str, name: &str, args: &[&str]) -> Checked {
    let out = out_file("xpl-draft-out-");
    let argv = [&["draft"], args, &["-o", &out]].concat();
    let drafted = xpl(dir, &argv);
    assert_eq!(drafted.code, 0, "{}{}", drafted.err, drafted.out);
    assert!(drafted.out.starts_with("wrote "), "{}", drafted.out);
    let json = xpl_json(dir, &[&["draft"], args].concat());
    assert_eq!(json.code, 0);
    let patch: Value =
        serde_json::from_str(&std::fs::read_to_string(&out).expect("the patch")).expect("JSON");
    assert_eq!(json.json["patch"], patch);

    let before = xpl_json(dir, &["lint", name, "--patch", &out]);
    // a draft is full of TODOs: errors, so lint exits 1 (also with --warn-only)
    assert_eq!(before.code, 1);
    let applied = xpl(dir, &["apply", name, &out]);
    assert_eq!(applied.code, 0, "{}", applied.out);
    assert!(applied.out.starts_with("applied to "), "{}", applied.out);
    assert!(
        !applied.out.contains("warning"),
        "no warnings from apply: {}",
        applied.out
    );
    let validated = xpl(dir, &["validate", name]);
    assert_eq!(validated.code, 0, "{}", validated.out);
    assert!(
        validated.out.ends_with("no errors, no warnings"),
        "{}",
        validated.out
    );
    let anchors = xpl(dir, &["anchors", name]);
    assert!(
        anchors.out.ends_with("drifted 0, missing 0"),
        "{}",
        anchors.out
    );
    let lint = xpl_json(dir, &["lint", name]);
    assert_eq!(lint.code, 1);
    let rules: Vec<&String> = lint.json["counts"]
        .as_object()
        .expect("counts")
        .keys()
        .collect();
    assert_eq!(rules, ["todo-left"]);
    assert!(list(&lint.json["findings"])
        .iter()
        .all(|f| f["severity"] == "error"));
    assert_eq!(lint.json["total"], before.json["total"]);
    Checked {
        patch,
        notes: notes_of(&json.json),
    }
}

/// The skill's shape rules every draft keeps.
fn check_shape(patch: &Value) {
    let tour = &patch["tours"][0];
    assert!(text(&tour["title"]).starts_with("TODO: "));
    assert!(text(&tour["summary"]).starts_with("TODO: "));
    // a closing "Where to go next" step (repo and path drafts) points away from the code shown so far: no code of
    // its own. A change tour ends on its risks instead.
    let steps = list(&tour["steps"]);
    let closing =
        text(&steps.last().expect("a step")["note"]).starts_with("### Where to go next\n\nTODO: ");
    let shown = if closing {
        &steps[..steps.len() - 1]
    } else {
        &steps[..]
    };
    for step in shown {
        assert!(
            is_match(text(&step["note"]), r"^### TODO: .+\n\n.*TODO: "),
            "{}",
            step["note"]
        );
        let code = list(&step["code"]).len();
        assert!(code <= DRAFT_LIMITS.code_ranges);
        assert!(code > 0);
        // (the closing step may focus nothing: it names what the tour skipped, not a box it showed)
        assert!(!list(&step["focus"]).is_empty());
    }
    for view in list(&patch["views"]) {
        if view["type"] == "graph" {
            assert_eq!(view["stubs"], json!({ "mode": "none" }));
            assert!(list(&view["include"]).len() <= DRAFT_LIMITS.map_boxes);
        } else {
            assert!(list(&view["participants"]).len() <= DRAFT_LIMITS.participants);
        }
    }
    for node in list(&patch["nodes"]) {
        assert!(text(&node["summary"]).contains("TODO"), "{node}");
    }
}

/// `packages/cli/test/draft.test.ts`
mod draft {
    use super::*;

    const ENTRIES: [(&str, &str); 4] = [
        ("ts-jobrunner", "sym:src/runner.ts#Runner.dispatch"),
        ("py-jobrunner", "sym:jobrunner/runner.py#Runner.dispatch"),
        (
            "go-jobrunner",
            "sym:internal/runner/runner.go#Runner.Dispatch",
        ),
        (
            "java-jobrunner",
            "sym:src/main/java/jobrunner/Runner.java#Runner.dispatch",
        ),
    ];

    /// `beforeAll` of `describe.each`: an indexed copy of the fixture with a guide `d`, made once.
    fn fixture_dir(fixture: &str) -> String {
        static DIRS: LazyLock<Mutex<HashMap<String, String>>> =
            LazyLock::new(|| Mutex::new(HashMap::new()));
        let mut dirs = DIRS.lock().unwrap_or_else(|e| e.into_inner());
        dirs.entry(fixture.to_string())
            .or_insert_with(|| {
                let dir = copy_fixture(fixture);
                index_dir(&dir);
                xpl_ok(&dir, &["new", "d"]);
                dir
            })
            .clone()
    }

    /// records the reader and question in the patch without writing the explainer
    #[test]
    fn records_the_reader_and_question_in_the_patch_without_writing_the_explainer() {
        let dir = copy_fixture("ts-jobrunner");
        index_dir(&dir);
        xpl_ok(&dir, &["new", "focused"]);
        let before = read_json(&dir, ".explainer/focused.explainer.json");
        let result = xpl_json(
            &dir,
            &[
                "draft",
                "repo",
                "focused",
                "--audience",
                "New maintainers",
                "--question",
                "How are jobs retried?",
            ],
        );
        assert_eq!(result.code, 0);
        assert_eq!(
            result.json["patch"]["scope"],
            json!({ "audience": "New maintainers" })
        );
        assert!(list(&result.json["patch"]["views"])
            .iter()
            .all(|v| v["scope"]["question"] == "How are jobs retried?"));
        assert!(
            text(&result.json["patch"]["tours"][0]["summary"]).contains("How are jobs retried?")
        );
        assert_eq!(read_json(&dir, ".explainer/focused.explainer.json"), before);
    }

    /// draft repo: a system map, then the inside of the service: 4-8 boxes, every box visited by the tour
    #[test]
    fn draft_repo_a_system_map_then_the_inside_of_the_service_4_8_boxes_every_box_visited_by_the_tour(
    ) {
        for (fixture, _) in ENTRIES {
            let copy = clone_dir(&fixture_dir(fixture));
            let Checked { patch, .. } = draft_apply_check(&copy, "d", &["repo", "d"]);
            check_shape(&patch);
            // level 1: the project as one service box, which opens the map of its parts
            let system = &patch["views"][0];
            assert_eq!(system["id"], "view:system");
            assert_eq!(system["type"], "graph", "the system map is a graph");
            let service = by(&patch["nodes"], "role", "service");
            let service_id = text(&service["id"]);
            assert!(is_match(service_id, "^grp:[a-z0-9-]+$"), "{service_id}");
            assert!(texts(&system["include"]).iter().any(|i| i == service_id));
            assert_eq!(service["opens"], "view:overview");
            let steps = tour_steps(&patch);
            assert_eq!(steps[0]["view"], "view:system");
            // the first step focuses the service and who starts it (every fixture has a main function)
            assert_eq!(
                steps[0]["focus"],
                json!([service_id, "grp:operator"]),
                "{fixture}"
            );
            // level 2: the parts
            let inside = view(&patch, "view:overview");
            assert_eq!(inside["type"], "graph");
            let include = texts(&inside["include"]);
            let members: Vec<&String> = include
                .iter()
                .filter(|id| !id.starts_with("grp:"))
                .collect();
            assert_eq!(
                texts(&service["members"]).iter().collect::<Vec<_>>(),
                members
            );
            assert!(include.len() >= 4);
            assert!(texts(&inside["excludeFiles"])
                .iter()
                .any(|e| e == "**/tests/**"));
            // no test, doc or config box
            assert!(include
                .iter()
                .all(|id| !is_match(id, r"test|README|\.ya?ml")));
            let focused: Vec<String> = steps.iter().flat_map(|s| texts(&s["focus"])).collect();
            for b in &include {
                assert!(focused.contains(b), "{b} is focused");
            }
            // inside the skill's budget, with 2 steps left for the main path and its risks: parts past it share one step
            assert!(steps.len() <= DRAFT_LIMITS.repo_steps - 2);
            // the first step shows what the project is: the README
            assert_eq!(steps[0]["code"][0]["file"], "README.md");
            // the last step says where to go next, back on the system map
            let last = steps.last().expect("a step");
            assert_eq!(last["view"], "view:system");
            assert!(text(&last["note"]).contains("Where to go next"));
        }
    }

    /// draft path: the calls of the entry in source order, one tour step each after the big picture
    #[test]
    fn draft_path_the_calls_of_the_entry_in_source_order_one_tour_step_each_after_the_big_picture()
    {
        for (fixture, entry) in ENTRIES {
            let copy = clone_dir(&fixture_dir(fixture));
            let Checked { patch, .. } = draft_apply_check(&copy, "d", &["path", "d", entry]);
            check_shape(&patch);
            let seq = &patch["views"][0];
            assert_eq!(seq["type"], "sequence");
            assert_eq!(seq["participants"][0], entry);
            let steps = list(&seq["steps"]);
            assert!(steps.len() >= 5, "{fixture}");
            assert!(steps.len() <= DRAFT_LIMITS.path_calls);
            // source order: the call sites go down the entry
            let offsets: Vec<i64> = steps
                .iter()
                .map(|s| s["anchors"][0]["span"]["from"].as_i64().expect("a span"))
                .collect();
            let mut sorted = offsets.clone();
            sorted.sort();
            assert_eq!(sorted, offsets);
            for step in steps {
                assert_eq!(step["from"], entry);
                assert_eq!(step["anchors"][0]["role"], "call-site");
                assert_eq!(step["anchors"][1]["role"], "definition");
                assert!(is_match(text(&step["label"]), r"\(|\{"));
            }
            // the queue's requeue is on the path of every fixture
            assert!(steps
                .iter()
                .any(|s| text(&s["label"]).to_lowercase().starts_with("requeue(")));
            let tour = tour_steps(&patch);
            // first where the path sits: a small map of the files its participants live in, every box focused
            let mut files: Vec<String> = Vec::new();
            for p in texts(&seq["participants"]) {
                let file = format!(
                    "file:{}",
                    p["sym:".len()..].split('#').next().unwrap_or_default()
                );
                if !files.contains(&file) {
                    files.push(file);
                }
            }
            let place = view(&patch, text(&tour[0]["view"]));
            assert_eq!(place["type"], "graph");
            assert_eq!(texts(&place["include"]), files);
            assert_eq!(place["stubs"], json!({ "mode": "none" }));
            let mut focus = texts(&tour[0]["focus"]);
            focus.sort();
            let mut sorted_files = files.clone();
            sorted_files.sort();
            assert_eq!(focus, sorted_files);
            // then the path, call by call
            assert_eq!(tour[1]["focus"], json!([entry]));
            assert!(tour.len() <= DRAFT_LIMITS.path_steps);
            let step_ids: Vec<String> = steps.iter().map(|s| text(&s["id"]).to_string()).collect();
            for step in &tour[2..tour.len() - 1] {
                assert!(step_ids.contains(&text(&step["focus"][0]).to_string()));
            }
            // and last, where to go next: on the map, with no box focused
            let last = tour.last().expect("a step");
            assert!(text(&last["note"]).contains("Where to go next"));
            assert_eq!(last["focus"], json!([]));
        }
    }

    /// `beforeAll` of "refusals and reuse".
    fn refusals_dir() -> String {
        static DIR: LazyLock<String> = LazyLock::new(|| {
            let dir = copy_fixture("ts-jobrunner");
            index_dir(&dir);
            xpl_ok(&dir, &["new", "d"]);
            dir
        });
        DIR.clone()
    }

    /// draft change without a change record names xpl change
    #[test]
    fn draft_change_without_a_change_record_names_xpl_change() {
        let r = xpl(&refusals_dir(), &["draft", "change", "d"]);
        assert_eq!(r.code, 1);
        assert!(r.err.contains("no change recorded"));
        assert!(r.err.contains("xpl change d <base>..<head>"));
    }

    /// usage errors: an unknown kind, a missing or extra entry, an entry that is not a symbol
    #[test]
    fn usage_errors_an_unknown_kind_a_missing_or_extra_entry_an_entry_that_is_not_a_symbol() {
        let dir = refusals_dir();
        assert_eq!(xpl(&dir, &["draft", "tour", "d"]).code, 2);
        assert_eq!(xpl(&dir, &["draft", "path", "d"]).code, 2);
        assert_eq!(
            xpl(&dir, &["draft", "repo", "d", "sym:src/runner.ts#Runner"]).code,
            2
        );
        let not_symbol = xpl(&dir, &["draft", "path", "d", "file:src/runner.ts"]);
        assert_eq!(not_symbol.code, 1);
        assert!(not_symbol.err.contains("the entry must be a symbol"));
        let unknown = xpl(
            &dir,
            &["draft", "path", "d", "sym:src/runner.ts#Runner.dispatchh"],
        );
        assert_eq!(unknown.code, 1);
        assert!(unknown.err.contains("Runner.dispatch"));
    }

    /// prints the patch on stdout and the summary on stderr
    #[test]
    fn prints_the_patch_on_stdout_and_the_summary_on_stderr() {
        let r = xpl(
            &refusals_dir(),
            &["draft", "path", "d", "src/runner.ts#Runner.dispatch"],
        );
        assert_eq!(r.code, 0);
        let out: Value = serde_json::from_str(&r.out).expect("JSON");
        assert_eq!(out["views"][0]["id"], "view:runner-dispatch");
        assert!(is_match(
            &r.err,
            r"^draft path for d: a sequence of \d+ calls between \d+ participants"
        ));
        assert!(r
            .err
            .contains("next: save the patch to a file outside the repo (or use -o)"));
        assert!(r.err.contains(
            "called more than once, drawn at the first call (and at the first on the main path): Runner.log (3 calls)"
        ));
    }

    /// a second draft takes new ids and leaves what the explainer explains alone
    #[test]
    fn a_second_draft_takes_new_ids_and_leaves_what_the_explainer_explains_alone() {
        let copy = clone_dir(&refusals_dir());
        let first = draft_apply_check(&copy, "d", &["repo", "d"]);
        let second = xpl_json(&copy, &["draft", "repo", "d"]);
        let patch = &second.json["patch"];
        assert_eq!(patch["views"][0]["id"], "view:system-2");
        assert_eq!(patch["views"][1]["id"], "view:overview-2");
        assert_eq!(patch["tours"][0]["id"], "tour:overview-2");
        // the boxes already have summaries: no new overlay for them
        assert_eq!(patch["nodes"], json!([]));
        assert!(!list(&first.patch["nodes"]).is_empty());
    }

    fn empty_repo_with(path: &str, source: &str) -> String {
        repo_with("xpl-draft-unsupported-", &[(path, source)], "d")
    }

    /// builds repository levels from an eligible Java source file
    #[test]
    fn builds_repository_levels_from_an_eligible_java_source_file() {
        let dir = empty_repo_with("src/main/java/App.java", "class App {}\n");
        let result = xpl_json(&dir, &["draft", "repo", "d"]);
        assert_eq!(result.code, 0);
        let ids: Vec<&Value> = list(&result.json["patch"]["views"])
            .iter()
            .map(|v| &v["id"])
            .collect();
        assert_eq!(ids, [&json!("view:system"), &json!("view:overview")]);
        assert_eq!(
            by(&result.json["patch"]["nodes"], "role", "service")["tech"],
            "Java"
        );
    }

    /// keeps the empty-code diagnostic for test-only Java files
    #[test]
    fn keeps_the_empty_code_diagnostic_for_test_only_java_files() {
        let dir = empty_repo_with("src/test/java/AppTest.java", "class AppTest {}\n");
        let result = xpl(&dir, &["draft", "repo", "d"]);
        assert_eq!(result.code, 1);
        assert_eq!(
            result.err,
            "error: nothing to draft: the index has no code files outside tests, docs, examples and benchmarks: \
             there is nothing to put on an overview"
        );
    }

    // ─── draft change on a git repository ────────────────────────────────────────────────────

    const RUNNER_V1: &str = "from helpers import fmt


def backoff(attempt, base):
    return base * 2 ** (attempt - 1)


class Runner:
    def __init__(self, queue):
        self.queue = queue

    def dispatch(self, job):
        delay = backoff(job.attempts, 100)
        self.queue.requeue(job, delay)
        return fmt(job)
";

    const RUNNER_V2: &str = "from helpers import fmt, clamp

LIMIT = 5000


def backoff(attempt, base):
    if attempt < 1:
        raise ValueError(\"attempt starts at 1\")
    return clamp(base * 2 ** (attempt - 1), 0, LIMIT)


def jitter(delay):
    return delay + delay // 10


class Runner:
    def __init__(self, queue):
        self.queue = queue

    def dispatch(self, job):
        delay = jitter(backoff(job.attempts, 100))
        self.queue.requeue(job, delay)
        return fmt(job)
";

    const HELPERS_V1: &str = "def fmt(job):
    return str(job)
";

    const HELPERS_V2: &str = "def fmt(job):
    return str(job)


def clamp(value, low, high):
    return max(low, min(value, high))
";

    const MAIN: &str = "from runner import Runner


def main(queue, job):
    runner = Runner(queue)
    return runner.dispatch(job)
";

    const TEST_V1: &str = "from runner import backoff


def test_backoff():
    assert backoff(1, 100) == 100
";

    const TEST_V2: &str = "from runner import backoff, jitter


def test_backoff():
    assert backoff(1, 100) == 100


def test_jitter():
    assert jitter(100) == 110
";

    /// Base: runner, helpers, main, a test and an old module. Head: edits, a new function, a deleted and a renamed
    /// file. The change is recorded (`beforeAll` of "xpl draft change").
    fn change_repo() -> String {
        static DIR: LazyLock<String> = LazyLock::new(|| {
            let dir = make_temp_dir_named("xpl-draft-change-");
            write_file(&dir, "runner.py", RUNNER_V1);
            write_file(&dir, "helpers.py", HELPERS_V1);
            write_file(&dir, "main.py", MAIN);
            write_file(&dir, "old.py", "def gone():\n    return 1\n");
            write_file(
                &dir,
                "names.py",
                "def first():\n    return 'a'\n\n\ndef second():\n    return 'b'\n",
            );
            write_file(&dir, "tests/test_runner.py", TEST_V1);
            write_file(
                &dir,
                "tests/test_old.py",
                "from old import gone\n\n\ndef test_gone():\n    assert gone() == 1\n",
            );
            git(&dir, &["init", "-q", "-b", "main"]);
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-q", "-m", "base"]);
            write_file(&dir, "runner.py", RUNNER_V2);
            write_file(&dir, "helpers.py", HELPERS_V2);
            write_file(&dir, "tests/test_runner.py", TEST_V2);
            std::fs::remove_file(format!("{dir}/old.py")).expect("removed");
            std::fs::remove_file(format!("{dir}/tests/test_old.py")).expect("removed");
            std::fs::rename(format!("{dir}/names.py"), format!("{dir}/labels.py"))
                .expect("renamed");
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-q", "-m", "head"]);
            index_dir(&dir);
            xpl_ok(&dir, &["new", "pr"]);
            xpl_ok(&dir, &["change", "pr", "HEAD~1..HEAD"]);
            dir
        });
        DIR.clone()
    }

    /// applies as it is, validates, lints only todo-left, and anchors every changed file
    #[test]
    fn applies_as_it_is_validates_lints_only_todo_left_and_anchors_every_changed_file() {
        let dir = clone_dir(&change_repo());
        let Checked { patch, notes, .. } = draft_apply_check(&dir, "pr", &["change", "pr"]);
        check_shape(&patch);
        let explainer = read_json(&dir, ".explainer/pr.explainer.json");
        let mut changed: Vec<String> = list(&explainer["change"]["files"])
            .iter()
            .map(|f| text(&f["path"]).to_string())
            .collect();
        changed.sort();
        assert_eq!(
            changed,
            [
                "helpers.py",
                "labels.py",
                "old.py",
                "runner.py",
                "tests/test_old.py",
                "tests/test_runner.py",
            ]
        );
        let anchors = patch_anchors(&patch);
        let anchored: BTreeSet<&str> = anchors.iter().map(|a| text(&a["file"])).collect();
        for file in &changed {
            assert!(anchored.contains(file.as_str()), "{file}");
        }
        // the deleted files are anchored in the code before the change, and so are the old lines of a changed piece
        let base: BTreeSet<&str> = anchors
            .iter()
            .filter(|a| a["at"] == "base")
            .map(|a| text(&a["file"]))
            .collect();
        assert_eq!(
            base.into_iter().collect::<Vec<_>>(),
            ["old.py", "runner.py", "tests/test_old.py"]
        );
        assert!(notes.iter().all(|n| !n.starts_with("no anchor")));
        // `xpl anchors --json` agrees: every changed file has an anchor in the stored explainer
        let listed = xpl_json(&dir, &["anchors", "pr"]);
        let stored: BTreeSet<String> = list(&listed.json["elements"])
            .iter()
            .flat_map(|e| {
                list(&e["anchors"])
                    .iter()
                    .map(|a| text(&a["file"]).to_string())
            })
            .collect();
        for file in &changed {
            assert!(stored.contains(file), "{file}");
        }
    }

    /// the map: changed symbols, their caller outside tests, one box for the tests
    #[test]
    fn the_map_changed_symbols_their_caller_outside_tests_one_box_for_the_tests() {
        let json = xpl_json(&change_repo(), &["draft", "change", "pr"]).json;
        let patch = &json["patch"];
        let map = &patch["views"][0];
        assert_match_object(
            map,
            &json!({
                "id": "view:change-map",
                "type": "graph",
                "stubs": { "mode": "none" },
                "edgeKinds": ["calls", "reads", "references", "extends", "implements"],
            }),
        );
        assert_contains_all(
            &map["include"],
            &[
                "sym:runner.py#backoff",
                "sym:runner.py#jitter",
                "sym:runner.py#Runner.dispatch",
                "sym:helpers.py#clamp",
                "sym:main.py#main",
                "grp:change-tests",
            ],
        );
        // A mixed replacement hunk cannot prove a declaration was absent at base.
        let summary = |id: &str| text(&node(patch, id)["summary"]).to_string();
        assert!(summary("sym:runner.py#jitter").starts_with("Changed: TODO: "));
        assert!(summary("sym:runner.py#backoff").starts_with("Changed: TODO: "));
        assert!(summary("sym:main.py#main").starts_with("Unchanged: TODO: "));
        assert!(summary("sym:main.py#main").contains("calls `Runner.dispatch`"));
        assert_match_object(
            node(patch, "grp:change-tests"),
            &json!({
                "label": "Tests of this change",
                "members": ["sym:tests/test_runner.py#test_jitter"],
            }),
        );
        // a changed symbol's anchor is its changed lines, not the whole function
        assert_eq!(
            node(patch, "sym:runner.py#backoff")["anchors"][0],
            json!({
                "file": "runner.py",
                "symbol": "backoff",
                "span": { "from": 1, "to": 3 },
                "role": "definition",
            })
        );
    }

    /// the tour in review order: users, entry, pieces in call order, other files, tests, risks
    #[test]
    fn the_tour_in_review_order_users_entry_pieces_in_call_order_other_files_tests_risks() {
        let json = xpl_json(&change_repo(), &["draft", "change", "pr"]).json;
        let steps = tour_steps(&json["patch"]);
        let titles: Vec<&str> = steps
            .iter()
            .map(|s| text(&s["note"]).split('\n').next().unwrap_or_default())
            .collect();
        assert!(titles[0].contains("what changes for users"));
        assert!(titles[1].contains("where the change enters"));
        assert_eq!(steps[1]["focus"], json!(["sym:main.py#main"]));
        // ids leave room for the steps Claude inserts (t15 between t10 and t20)
        let ids: Vec<String> = steps.iter().map(|s| text(&s["id"]).to_string()).collect();
        let expected: Vec<String> = (0..steps.len())
            .map(|i| format!("t{}", (i + 1) * 10))
            .collect();
        assert_eq!(ids, expected);
        assert!(titles[titles.len() - 2].contains("what the tests cover"));
        assert!(titles[titles.len() - 1].contains("the worst realistic failure"));
        assert!(steps.len() <= DRAFT_LIMITS.change_steps);
        // the pieces follow the calls from the entry: dispatch, then what it calls
        let pieces: Vec<&str> = steps
            .iter()
            .filter(|s| {
                is_match(
                    text(&s["note"]),
                    "what this piece does|what the new code does",
                )
            })
            .map(|s| text(&s["focus"][0]))
            .collect();
        let at = |id: &str| {
            pieces
                .iter()
                .position(|p| *p == id)
                .map_or(-1, |i| i as i64)
        };
        assert_eq!(at("sym:runner.py#Runner.dispatch"), 0);
        assert!(at("sym:runner.py#backoff") < at("sym:helpers.py#clamp"));
        // the tests step names changed symbols with no indexed test reference
        let tests = text(&steps[steps.len() - 2]["note"]);
        assert!(tests.contains("No indexed test reference found"));
        // clamp is not named: test_backoff calls backoff, which calls it
        assert!(tests.contains("`Runner.dispatch`"));
        assert!(!tests.contains("`clamp`"));
        // a changed piece shows its old lines first (a base anchor), then the new ones
        let dispatch = steps
            .iter()
            .find(|s| s["focus"][0] == "sym:runner.py#Runner.dispatch")
            .expect("a dispatch step");
        let code = list(&dispatch["code"]);
        assert_eq!(code.len(), 2);
        assert_eq!(
            code[0],
            json!({ "file": "runner.py", "at": "base", "span": { "from": 12, "to": 12 }, "role": "definition" })
        );
        assert_eq!(code[1]["file"], "runner.py");
        assert_eq!(code[1]["symbol"], "Runner.dispatch");
        assert!(text(&dispatch["note"]).contains("the first code link shows it"));
        // who else is affected: always a step, even with no caller beyond the entry
        let others = steps
            .iter()
            .find(|s| text(&s["note"]).contains("who else is affected"))
            .expect("a step");
        assert!(
            text(&others["note"]).contains("Callers outside tests: none beyond the entry, `main`")
        );
        assert!(text(&others["note"]).contains("explain-change.md §5"));
        // the steps cite changed lines: no step shows more than 2 ranges
        for step in steps {
            assert!(list(&step["code"]).len() <= 2);
        }
    }

    /// share one group box and one tour step
    #[test]
    fn share_one_group_box_and_one_tour_step() {
        let dir = make_temp_dir_named("xpl-draft-siblings-");
        let v1 = [
            "class Sender:",
            "    def simple(self, send):",
            "        return send(open('a'))",
            "",
            "    def ranged(self, send):",
            "        return send(open('b'))",
            "",
            "    def multi(self, send):",
            "        return send(open('c'))",
            "",
        ]
        .join("\n");
        write_file(&dir, "sender.py", &v1);
        write_file(
            &dir,
            "app.py",
            "from sender import Sender\n\n\ndef serve(send):\n    return Sender().simple(send)\n",
        );
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "base"]);
        let v2 = regex::Regex::new(r"open\('(\w)'\)")
            .expect("a pattern")
            .replace_all(&v1, "self._open('$1')")
            .into_owned();
        write_file(&dir, "sender.py", &v2);
        git(&dir, &["commit", "-q", "-am", "head"]);
        index_dir(&dir);
        xpl_ok(&dir, &["new", "pr"]);
        xpl_ok(&dir, &["change", "pr", "HEAD~1..HEAD"]);
        let Checked { patch, .. } = draft_apply_check(&dir, "pr", &["change", "pr"]);
        let group = node(&patch, "grp:sender-changes");
        assert_eq!(
            group["members"],
            json!([
                "sym:sender.py#Sender.simple",
                "sym:sender.py#Sender.ranged",
                "sym:sender.py#Sender.multi",
            ])
        );
        assert!(text(&group["label"]).starts_with("TODO: "));
        let map = &patch["views"][0];
        assert_eq!(map["type"], "graph", "a map");
        assert_contains_all(&map["include"], &["grp:sender-changes", "sym:app.py#serve"]);
        // the group is the main box (the first and the last step focus it) and gets one step of its own
        let pieces: Vec<&Value> = tour_steps(&patch)
            .iter()
            .filter(|s| text(&s["note"]).contains("what this piece does differently"))
            .collect();
        let focus: Vec<&Value> = pieces.iter().map(|s| &s["focus"][0]).collect();
        assert_eq!(focus, [&json!("grp:sender-changes")]);
        let piece = pieces[0];
        assert!(text(&piece["note"]).contains(
            "`Sender.simple`, `Sender.ranged` and `Sender.multi` change in a few lines each"
        ));
        assert_eq!(list(&piece["code"]).len(), 2);
    }

    /// the entry step shows the changed public method and asks who calls it
    #[test]
    fn the_entry_step_shows_the_changed_public_method_and_asks_who_calls_it() {
        let dir = make_temp_dir_named("xpl-draft-entry-");
        let v1 = [
            "class Transport:",
            "    @staticmethod",
            "    def make():",
            "        return Transport()",
            "",
            "    def handle_request(self, request):",
            "        return request",
            "",
        ]
        .join("\n");
        let v2 = v1.replacen(
            "        return request\n",
            &[
                "        self._log(request)",
                "        return request",
                "",
                "    def _log(self, request):",
                "        print(request)",
                "",
            ]
            .join("\n"),
            1,
        );
        write_file(&dir, "transport.py", &v1);
        write_file(
            &dir,
            "tests/test_transport.py",
            "from transport import Transport\n\n\ndef test_send():\n    assert Transport().handle_request(1) == 1\n",
        );
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "base"]);
        write_file(&dir, "transport.py", &v2);
        git(&dir, &["commit", "-q", "-am", "head"]);
        index_dir(&dir);
        xpl_ok(&dir, &["new", "pr"]);
        xpl_ok(&dir, &["change", "pr", "HEAD~1..HEAD"]);
        let Checked { patch, .. } = draft_apply_check(&dir, "pr", &["change", "pr"]);
        check_shape(&patch);
        let steps = tour_steps(&patch);
        assert!(text(&steps[0]["note"]).contains("what changes for users"));
        let entry = &steps[1];
        assert_eq!(entry["id"], "t20");
        assert!(text(&entry["note"]).contains("where the change enters"));
        assert!(
            text(&entry["note"]).contains("no caller of `Transport.handle_request` outside tests")
        );
        assert_eq!(
            entry["focus"],
            json!(["sym:transport.py#Transport.handle_request"])
        );
        // its code is the line with the name, not the whole method
        assert_eq!(
            entry["code"],
            json!([{
                "file": "transport.py",
                "symbol": "Transport.handle_request",
                "span": { "from": 0, "to": 0 },
                "role": "definition",
            }])
        );
    }

    /// a type test is a test, and code that only names a type is no caller
    #[test]
    fn a_type_test_is_a_test_and_code_that_only_names_a_type_is_no_caller() {
        let dir = make_temp_dir_named("xpl-draft-typetests-");
        write_file(&dir, "package.json", "{ \"name\": \"client\" }\n");
        write_file(
            &dir,
            "src/options.ts",
            "export interface Options {\n  limit?: number;\n}\n",
        );
        let client = [
            "import type { Options } from \"./options.js\";",
            "",
            "export function send(url: string, options: Options = {}) {",
            "  return url.length + (options.limit ?? 0);",
            "}",
            "",
        ]
        .join("\n");
        write_file(&dir, "src/client.ts", &client);
        write_file(
            &dir,
            "src/index.ts",
            "import { send } from \"./client.js\";\n\nexport function get(url: string) {\n  return send(url);\n}\n",
        );
        write_file(
            &dir,
            "src/defaults.ts",
            "import type { Options } from \"./options.js\";\n\nexport const defaults: Options = {};\n",
        );
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "base"]);
        write_file(
            &dir,
            "src/options.ts",
            "export interface Options {\n  limit?: number;\n  max?: number;\n}\n",
        );
        write_file(
            &dir,
            "src/client.ts",
            &client.replacen(
                "(options.limit ?? 0)",
                "Math.min(options.limit ?? 0, options.max ?? 10)",
                1,
            ),
        );
        write_file(
            &dir,
            "test-d/send.ts",
            "import { send } from \"../src/client.js\";\n\nexport const sent: number = send(\"a\", { max: 1 });\n",
        );
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "head"]);
        index_dir(&dir);
        xpl_ok(&dir, &["new", "pr"]);
        let recorded = xpl(&dir, &["change", "pr", "HEAD~1..HEAD"]);
        assert!(is_match(&recorded.out, r"A {2}test-d/send\.ts .*\(test\)"));
        let Checked { patch, notes, .. } = draft_apply_check(&dir, "pr", &["change", "pr"]);
        check_shape(&patch);
        let map = &patch["views"][0];
        assert_eq!(map["type"], "graph", "a map");
        let include = texts(&map["include"]);
        // the type test sits in the tests box, never on the map as changed code or as the way in
        assert!(!include.iter().any(|id| id.contains("test-d")));
        assert_eq!(
            node(&patch, "grp:change-tests")["members"],
            json!(["sym:test-d/send.ts#sent"])
        );
        let steps = tour_steps(&patch);
        assert!(text(&steps[1]["note"]).contains("where the change enters"));
        assert_eq!(steps[1]["focus"], json!(["sym:src/index.ts#get"]));
        // `defaults` only names the type: no box, no "who else" step
        assert!(!include
            .iter()
            .any(|id| id == "sym:src/defaults.ts#defaults"));
        assert!(!patch.to_string().contains("defaults"));
        assert!(!notes.join("\n").contains("defaults"));
        // every focus is a box of the map
        for step in steps {
            for id in texts(&step["focus"]) {
                assert!(include.contains(&id), "{id}");
            }
        }
    }
}

/// The `lint todo-left` cases of `packages/cli/test/draft.test.ts`.
mod lint_todo_left {
    use super::*;

    /// an error-level finding per field with a TODO, code spans and names left out
    #[test]
    fn an_error_level_finding_per_field_with_a_todo_code_spans_and_names_left_out() {
        use xpl_core::lint::{lint_explainer, LintRule, LintSeverity};
        let explainer = xpl_core::Explainer::from_value(json!({
            "schema": "code-explainer@0",
            "title": "Job runner",
            "repo": { "name": "demo", "commit": "c" },
            "index": { "path": ".explainer/index-c.json", "commit": "c" },
            "edges": [],
            "concepts": [],
            "nodes": [
                { "id": "sym:a#x", "summary": "TODO: one line: what this does." },
                { "id": "sym:a#y", "summary": "Reads `TODO` markers from the file and the `TODO_LIST` key." },
                { "id": "sym:a#z", "summary": "Collects TODOs and todo items." },
            ],
            "views": [{
                "id": "view:m",
                "type": "graph",
                "title": "TODO: what the map shows",
                "scope": { "root": "repo", "depth": 1, "question": "TODO: the question" },
                "include": [],
            }],
            "tours": [{
                "id": "tour:t",
                "title": "How a job runs",
                "summary": "A job goes from the queue to a worker. TODO: the risk.",
                "steps": [{
                    "id": "t1",
                    "view": "view:m",
                    "focus": [],
                    "note": "### TODO: a title\n\nTODO: the body. TODO: more.",
                }],
            }],
        }))
        .expect("an explainer");
        let findings = lint_explainer(&explainer, None).expect("lint").findings;
        let todo: Vec<_> = findings
            .iter()
            .filter(|f| f.rule == LintRule::TodoLeft)
            .collect();
        assert_eq!(
            todo.iter()
                .map(|f| (f.element_id.as_str(), f.field.as_str()))
                .collect::<Vec<_>>(),
            [
                ("sym:a#x", "summary"),
                ("view:m", "title"),
                ("view:m", "scope.question"),
                ("tour:t", "summary"),
                ("tour:t/t1", "note"),
            ]
        );
        for finding in &todo {
            assert_eq!(finding.severity, Some(LintSeverity::Error));
        }
        assert_eq!(
            todo[4].message,
            "3 TODO placeholders left: text nobody has written yet"
        );
        assert!(
            todo[3].quote.contains("TODO: the risk."),
            "{}",
            todo[3].quote
        );
        // the other rules stay warnings (no severity)
        for finding in findings.iter().filter(|f| f.rule != LintRule::TodoLeft) {
            assert_eq!(finding.severity, None, "{finding:?}");
        }
    }

    /// xpl lint: todo-left is an error in the output, exit 1 even with --warn-only
    #[test]
    fn xpl_lint_todo_left_is_an_error_in_the_output_exit_1_even_with_warn_only() {
        let dir = copy_fixture("ts-jobrunner");
        index_dir(&dir);
        xpl_ok(&dir, &["new", "d"]);
        let out = out_file("xpl-draft-out-");
        assert_eq!(xpl(&dir, &["draft", "repo", "d", "-o", &out]).code, 0);
        let r = xpl(&dir, &["lint", "d", "--patch", &out]);
        assert_eq!(r.code, 1);
        assert!(r
            .out
            .contains("  summary  error todo-left: 1 TODO placeholder left"));
        assert!(is_match(
            r.out.split('\n').next_back().unwrap_or_default(),
            r"^\d+ findings in \d+ elements \(todo-left \d+\); \d+ errors \(todo-left\)$"
        ));
        let warn_only = xpl(&dir, &["lint", "d", "--patch", &out, "--warn-only"]);
        assert_eq!(warn_only.code, 1);
        assert!(is_match(
            warn_only.out.split('\n').next_back().unwrap_or_default(),
            r"errors \(todo-left\): exit 1 even with --warn-only$"
        ));
    }
}

/// `packages/cli/test/draft-path.test.ts`
mod draft_path {
    use super::*;
    use xpl_core::graph::{derive_graph, DeriveOptions};
    use xpl_core::{Explainer, ExplainerModel, IndexModel};

    fn repo(files: &[(&str, &str)]) -> String {
        repo_with("xpl-draft-path-", files, "d")
    }

    /// Drafts, applies and validates; returns the patch and the notes.
    fn drafted(dir: &str, entries: &[&str]) -> (Value, Vec<String>) {
        let out = out_file("xpl-draft-path-out-");
        let argv = [&["draft", "path", "d"], entries, &["-o", &out]].concat();
        let r = xpl(dir, &argv);
        assert_eq!(r.code, 0, "{}{}", r.err, r.out);
        let json = xpl_json(dir, &[&["draft", "path", "d"], entries].concat());
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("the patch")).expect("JSON");
        assert_eq!(written, json.json["patch"]);
        let applied = xpl(dir, &["apply", "d", &out]);
        assert_eq!(applied.code, 0, "{}", applied.out);
        let validated = xpl(dir, &["validate", "d"]);
        assert!(
            validated.out.ends_with("no errors, no warnings"),
            "{}",
            validated.out
        );
        let notes = notes_of(&json.json);
        (json.json["patch"].clone(), notes)
    }

    fn sequence(patch: &Value, i: usize) -> &Value {
        &patch["views"][i]
    }

    fn labels(view: &Value) -> Vec<String> {
        list(&view["steps"])
            .iter()
            .map(|s| text(&s["label"]).to_string())
            .collect()
    }

    fn step_label<'a>(view: &'a Value, id: &str) -> &'a str {
        text(&by(&view["steps"], "id", id)["label"])
    }

    /// draws the recursion as a call to itself, and leaves out a type conversion and a one-line helper
    #[test]
    fn draws_the_recursion_as_a_call_to_itself_and_leaves_out_a_type_conversion_and_a_one_line_helper(
    ) {
        let tree = [
            "package tree",
            "",
            "type kind uint8",
            "",
            "type node struct {",
            "\tkids []*node",
            "\tend  bool",
            "}",
            "",
            "func (n *node) leaf() bool {",
            "\treturn n.end",
            "}",
            "",
            "func (n *node) find(path string) *node {",
            "\tk := kind(len(path))",
            "\tif k == 0 || n.leaf() {",
            "\t\treturn n",
            "\t}",
            "\tif r := n.find(path[1:]); r != nil {",
            "\t\treturn r",
            "\t}",
            "\treturn edge(n.kids, path)",
            "}",
            "",
            "func edge(kids []*node, path string) *node {",
            "\tfor _, k := range kids {",
            "\t\tif k.end {",
            "\t\t\treturn k",
            "\t\t}",
            "\t}",
            "\treturn nil",
            "}",
            "",
        ]
        .join("\n");
        let dir = repo(&[
            ("go.mod", "module example.com/tree\n\ngo 1.22\n"),
            ("tree.go", &tree),
        ]);
        // the index has the recursion: xpl refs lists it
        let refs = xpl(
            &dir,
            &["refs", "sym:tree.go#node.find", "--out", "--kind", "call"],
        );
        assert!(
            refs.out.contains("sym:tree.go#node.find  (tree.go:19"),
            "{}",
            refs.out
        );
        let (patch, notes) = drafted(&dir, &["sym:tree.go#node.find"]);
        let view = sequence(&patch, 0);
        assert_eq!(
            view["participants"],
            json!(["sym:tree.go#node.find", "sym:tree.go#edge"])
        );
        let calls: Vec<String> = list(&view["steps"])
            .iter()
            .map(|s| format!("{} {}", text(&s["to"]), text(&s["label"])))
            .collect();
        assert_eq!(
            calls,
            [
                "sym:tree.go#node.find find(path[1:])",
                "sym:tree.go#edge edge(n.kids, path)",
            ]
        );
        // the recursion is the only self-call; its anchor is the call site
        assert_eq!(view["steps"][0]["from"], view["steps"][0]["to"]);
        assert!(text(&view["steps"][0]["summary"]).contains("call into itself"));
        // (the tree-sitter index has no reference for the conversion `kind(len(path))`; scip-go has one, a `type`)
        assert!(notes
            .join("\n")
            .contains("one-line helpers that call nothing or only other one-liners: node.leaf"));
    }

    /// leaves out data built from a class with no constructor
    #[test]
    fn leaves_out_data_built_from_a_class_with_no_constructor() {
        let shapes = [
            "class Point:",
            "    x = 0",
            "",
            "",
            "def measure(p):",
            "    total = p.x * 2",
            "    return total + 1",
            "",
            "",
            "def area():",
            "    p = Point()",
            "    return measure(p)",
            "",
        ]
        .join("\n");
        let dir = repo(&[("shapes.py", &shapes)]);
        let (patch, notes) = drafted(&dir, &["sym:shapes.py#area"]);
        assert_eq!(
            sequence(&patch, 0)["participants"],
            json!(["sym:shapes.py#area", "sym:shapes.py#measure"])
        );
        assert!(notes
            .join("\n")
            .contains("data built from it (no code of it runs): Point"));
    }

    const SERIALIZER: &str = "class Signer:
    def sign(self, value):
        return value + '.sig'


class Serializer:
    def dumps(self, obj):
        payload = self.dump_payload(obj)
        signer = self.make_signer()
        return signer.sign(payload)

    def loads(self, s):
        value = self.make_signer().unsign(s)
        return self.load_payload(value)

    def dump_payload(self, obj):
        text = str(obj)
        return text.encode()

    def load_payload(self, value):
        text = value.decode()
        return text

    def make_signer(self):
        signer = Signer()
        return signer


class SafeMixin:
    def dump_payload(self, obj):
        raw = super().dump_payload(obj)
        return raw.replace(b'+', b'-')


class SafeSerializer(SafeMixin, Serializer):
    pass
";

    /// labels the outer call with its own arguments, brackets balanced
    #[test]
    fn labels_the_outer_call_with_its_own_arguments_brackets_balanced() {
        let a = [
            "export class Box {",
            "  constructor(readonly kids: Box[]) {",
            "    for (const k of kids) console.log(k);",
            "    console.log(kids.length);",
            "  }",
            "}",
            "export function wrap(n: number): number {",
            "  if (n <= 0) return 0;",
            "  console.log(n);",
            "  return wrap(wrap(n - 1) - 1);",
            "}",
            "export function build(): Box {",
            "  wrap(2);",
            "  return new Box([new Box([])]);",
            "}",
            "",
        ]
        .join("\n");
        let dir = repo(&[("a.ts", &a)]);
        let (patch, _) = drafted(&dir, &["a.ts#build", "a.ts#wrap"]);
        assert_eq!(
            labels(sequence(&patch, 0)),
            ["wrap(2)", "Box([new Box([])])"]
        );
        let (patch, _) = drafted(&dir, &["a.ts#wrap"]);
        assert_eq!(
            labels(sequence(&patch, 0)),
            ["wrap(wrap(n - 1) - 1)", "wrap(n - 1)"]
        );
    }

    /// cuts long arguments to their names and the names of the calls in them
    #[test]
    fn cuts_long_arguments_to_their_names_and_the_names_of_the_calls_in_them() {
        let a = [
            "export function delay(attempt: number, base: number, max: number): number {",
            "  console.log(attempt);",
            "  return Math.min(base * 2 ** attempt, max);",
            "}",
            "export function requeue(job: string, ms: number): void {",
            "  console.log(job);",
            "  console.log(ms);",
            "}",
            "export function retry(job: string, attempt: number): void {",
            "  requeue(job, delay(attempt, Number(\"100\"), Number(\"60000\")));",
            "  requeue(job, attempt > 3 ? Number(\"1\") : Number(\"2\") + Number(\"3\"));",
            "}",
            "",
        ]
        .join("\n");
        let dir = repo(&[("a.ts", &a)]);
        let (patch, _) = drafted(&dir, &["a.ts#retry"]);
        assert_eq!(
            labels(sequence(&patch, 0)),
            [
                "requeue(job, delay(…))",
                "delay(attempt, Number(…), Number(…))"
            ]
        );
    }

    /// says which calls it left out when none is worth drawing
    #[test]
    fn says_which_calls_it_left_out_when_none_is_worth_drawing() {
        let a = [
            "export abstract class Node {",
            "  abstract visit(): void;",
            "  walk(): void {",
            "    this.visit();",
            "  }",
            "}",
            "",
        ]
        .join("\n");
        let dir = repo(&[("a.ts", &a)]);
        let r = xpl(&dir, &["draft", "path", "d", "a.ts#Node.walk"]);
        assert_eq!(r.code, 1);
        assert!(is_match(
            &r.err,
            r"every call it makes is left out .*one-line helpers that call nothing or only other one-liners: Node\.visit"
        ));
    }

    /// draws a helper again where the main path calls it, and skips a one-line check that calls a one-line check
    #[test]
    fn draws_a_helper_again_where_the_main_path_calls_it_and_skips_a_one_line_check_that_calls_a_one_line_check(
    ) {
        let is = [
            "export const isObject = (value: unknown): value is object => value !== null && typeof value === 'object';",
            "export const isNonArrayObject = (value: unknown): value is object => isObject(value) && !Array.isArray(value);",
            "export async function delay(ms: number): Promise<void> {",
            "  console.log(ms);",
            "  await new Promise((resolve) => setTimeout(resolve, ms));",
            "}",
            "",
        ]
        .join("\n");
        let retry = [
            "import { delay, isNonArrayObject } from \"./is.js\";",
            "export async function retryFromError(error: unknown, wait: number, left: number): Promise<void> {",
            "  if (wait >= left) {",
            "    await delay(left);",
            "    throw new Error(\"timed out\");",
            "  }",
            "  if (isNonArrayObject(error)) {",
            "    console.log(error);",
            "  }",
            "  await delay(wait);",
            "}",
            "",
        ]
        .join("\n");
        let dir = repo(&[("is.ts", &is), ("retry.ts", &retry)]);
        let (patch, notes) = drafted(&dir, &["sym:retry.ts#retryFromError"]);
        assert_eq!(labels(sequence(&patch, 0)), ["delay(left)", "delay(wait)"]);
        assert!(notes.contains(
            &"not drawn, one-line checks that a branch's condition makes: isNonArrayObject"
                .to_string()
        ));
    }

    /// starts at the base that defines it, says so, and sends self calls where the method order finds them
    #[test]
    fn starts_at_the_base_that_defines_it_says_so_and_sends_self_calls_where_the_method_order_finds_them(
    ) {
        let dir = repo(&[("ser.py", SERIALIZER)]);
        let (patch, notes) = drafted(&dir, &["sym:ser.py#SafeSerializer.dumps"]);
        assert!(notes.join("\n").contains(
            "SafeSerializer.dumps is inherited: it resolves to sym:ser.py#Serializer.dumps"
        ));
        let view = sequence(&patch, 0);
        assert_eq!(view["id"], "view:safe-serializer-dumps");
        assert_eq!(view["participants"][0], "sym:ser.py#Serializer.dumps");
        let steps = list(&view["steps"]);
        let dump = steps
            .iter()
            .find(|s| text(&s["label"]).starts_with("dump_payload"))
            .expect("a dump_payload call");
        // the mixin's override runs for a SafeSerializer: its own lifeline, its definition, and a hint saying why
        assert_eq!(dump["to"], "sym:ser.py#SafeMixin.dump_payload");
        assert_match_object(
            &dump["anchors"][1],
            &json!({ "file": "ser.py", "symbol": "SafeMixin.dump_payload" }),
        );
        assert!(text(&dump["summary"]).contains("SafeSerializer runs `SafeMixin.dump_payload`"));
        // a method of the entry's own class is a lifeline of its own, never the entry's or the class's
        let signer = steps
            .iter()
            .find(|s| text(&s["label"]).starts_with("make_signer"))
            .expect("a make_signer call");
        assert_eq!(signer["to"], "sym:ser.py#Serializer.make_signer");
        assert!(!texts(&view["participants"]).contains(&"sym:ser.py#Serializer".to_string()));
        assert!(steps.iter().all(|s| s["from"] != s["to"]));
    }

    /// an unknown method of a class fails and says how to list the symbols of the file
    #[test]
    fn an_unknown_method_of_a_class_fails_and_says_how_to_list_the_symbols_of_the_file() {
        let dir = repo(&[("ser.py", SERIALIZER)]);
        let r = xpl(
            &dir,
            &["draft", "path", "d", "sym:ser.py#SafeSerializer.nothing"],
        );
        assert_eq!(r.code, 1);
        assert_eq!(
            r.err,
            "error: symbol \"SafeSerializer.nothing\" not found in ser.py. List the symbols of the file with `xpl outline --under file:ser.py`."
        );
    }

    /// draws one sequence per entry and walks them in one tour
    #[test]
    fn draws_one_sequence_per_entry_and_walks_them_in_one_tour() {
        let dir = repo(&[("ser.py", SERIALIZER)]);
        let entries = [
            "sym:ser.py#SafeSerializer.dumps",
            "sym:ser.py#Serializer.loads",
        ];
        let r = xpl(&dir, &[&["draft", "path", "d"], &entries[..]].concat());
        assert_eq!(r.code, 0, "{}", r.err);
        assert!(is_match(
            &r.err,
            r"draft path for d: 2 sequences of \d+ calls in all"
        ));
        let (patch, _) = drafted(&dir, &entries);
        let ids: Vec<&Value> = list(&patch["views"]).iter().map(|v| &v["id"]).collect();
        assert_eq!(
            ids,
            [
                &json!("view:safe-serializer-dumps"),
                &json!("view:serializer-loads")
            ]
        );
        assert_eq!(list(&patch["tours"]).len(), 1);
        let steps = tour_steps(&patch);
        // the big picture of each half, then its calls
        assert_match_object(
            &steps[0],
            &json!({ "view": "view:safe-serializer-dumps", "focus": ["sym:ser.py#Serializer.dumps"] }),
        );
        let second = steps
            .iter()
            .find(|s| s["view"] == "view:serializer-loads")
            .expect("a step of the second half");
        assert_eq!(second["focus"], json!(["sym:ser.py#Serializer.loads"]));
        assert!(text(&second["note"]).contains("the next part of the answer"));
        assert!(steps.len() <= 8);
        // a participant of both halves has one summary
        let ids = node_ids(&patch);
        assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
    }

    fn store_py() -> String {
        [
            "def encode(x):",
            "    return str(x)",
            "",
            "",
            "def write(x):",
            "    return encode(x)",
            "",
            "",
            "class Store:",
            "    def save(self, x):",
            "        text = write(x)",
            "        return text",
            "",
        ]
        .join("\n")
    }

    /// keeps the calls that reach the most code, and lists what it left out
    #[test]
    fn keeps_the_calls_that_reach_the_most_code_and_lists_what_it_left_out() {
        let helpers: Vec<String> = (0..13)
            .map(|i| {
                [
                    "    @staticmethod".to_string(),
                    format!("    def step{i}(x):"),
                    format!("        y = x + {i}"),
                    "        z = y * 2".to_string(),
                    "        return z".to_string(),
                    String::new(),
                ]
                .join("\n")
            })
            .collect();
        let mut job: Vec<String> = [
            "from store import Store",
            "",
            "",
            "from steps import Steps",
            "",
            "",
            "class Job:",
            "    def run(self, x):",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        job.extend((0..13).map(|i| format!("        x = Steps.step{i}(x)")));
        job.push("        return Store().save(x)".to_string());
        job.push(String::new());
        let steps = ["class Steps:".to_string()]
            .into_iter()
            .chain(helpers)
            .collect::<Vec<_>>()
            .join("\n");
        let dir = repo(&[
            ("store.py", &store_py()),
            ("job.py", &job.join("\n")),
            ("steps.py", &steps),
        ]);
        let (patch, notes) = drafted(&dir, &["sym:job.py#Job.run"]);
        let view = sequence(&patch, 0);
        let calls = list(&view["steps"]);
        assert_eq!(calls.len(), 12);
        // the call into the store reaches the most code: it stays, though it comes last
        assert_eq!(calls.last().expect("a call")["label"], "save(x)");
        assert!(texts(&view["participants"]).contains(&"sym:store.py#Store".to_string()));
        let left = notes
            .iter()
            .find(|n| n.starts_with("calls left out of the sequence"))
            .expect("a note");
        assert!(left.contains("the ones that reach the least code"));
        // bare names, as a reader writes them (`(?<!#)\bSteps`: no `#` and no word character before)
        let bare = fancy_regex::Regex::new(r"(?<![#A-Za-z0-9_])Steps\.step\d+").expect("a pattern");
        assert_eq!(bare.find_iter(left).count(), 2);
        assert!(!left.contains("sym:"));
    }

    /// gives own methods lifelines while they fit, then folds the rest into one lifeline of the class
    #[test]
    fn gives_own_methods_lifelines_while_they_fit_then_folds_the_rest_into_one_lifeline_of_the_class(
    ) {
        let mut job: Vec<String> = [
            "from store import Store",
            "",
            "",
            "class Job:",
            "    def run(self, x):",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        job.extend((0..13).map(|i| format!("        x = self.step{i}(x)")));
        job.push("        return Store().save(x)".to_string());
        job.push(String::new());
        job.extend((0..13).map(|i| {
            [
                format!("    def step{i}(self, x):"),
                format!("        y = x + {i}"),
                "        z = y * 2".to_string(),
                "        return z".to_string(),
                String::new(),
            ]
            .join("\n")
        }));
        let dir = repo(&[("store.py", &store_py()), ("job.py", &job.join("\n"))]);
        let (patch, notes) = drafted(&dir, &["sym:job.py#Job.run"]);
        let view = sequence(&patch, 0);
        // the budget of 12 calls fills again: the cap of 6 lifelines folds methods, it does not drop their calls
        assert_eq!(list(&view["steps"]).len(), 12);
        assert_eq!(
            view["participants"],
            json!([
                "sym:job.py#Job.run",
                "sym:job.py#Job.step0",
                "sym:job.py#Job.step1",
                "sym:job.py#Job.step2",
                "sym:job.py#Job",
                "sym:store.py#Store",
            ])
        );
        assert_eq!(
            list(&view["steps"]).last().expect("a call")["label"],
            "save(x)"
        );
        let folded = notes
            .iter()
            .find(|n| n.starts_with("methods of Job drawn on one lifeline"))
            .expect("a note");
        assert_eq!(
            folded,
            "methods of Job drawn on one lifeline for the class (at most 6 participants): Job.step3, Job.step4, Job.step5, Job.step6, Job.step7, Job.step8, Job.step9, Job.step10"
        );
    }

    fn frames(view: &Value) -> Vec<String> {
        list(&view["frames"])
            .iter()
            .map(|f| {
                format!(
                    "{} {}..{}",
                    text(&f["kind"]),
                    step_label(view, text(&f["fromStep"])),
                    step_label(view, text(&f["toStep"]))
                )
            })
            .collect()
    }

    /// The code an arm's label quotes (or the label), and the calls of the arm.
    fn arms(view: &Value, f: usize) -> Vec<(String, String)> {
        let quoted = regex::Regex::new("`[^`]+`").expect("a pattern");
        list(&view["frames"][f]["arms"])
            .iter()
            .map(|a| {
                let label = text(&a["label"]);
                (
                    quoted.find(label).map_or(label, |m| m.as_str()).to_string(),
                    format!(
                        "{}..{}",
                        step_label(view, text(&a["fromStep"])),
                        step_label(view, text(&a["toStep"]))
                    ),
                )
            })
            .collect()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    /// frames the calls of a loop and of each branch, an if that leaves early as an alt with the rest as its else, and gives a two-way branch one tour step
    #[test]
    fn frames_the_calls_of_a_loop_and_of_each_branch_an_if_that_leaves_early_as_an_alt_with_the_rest_as_its_else_and_gives_a_two_way_branch_one_tour_step(
    ) {
        let dir = copy_fixture("ts-jobrunner");
        index_dir(&dir);
        xpl_ok(&dir, &["new", "d"]);
        let (patch, notes) = drafted(&dir, &["sym:src/runner.ts#Runner.dispatch"]);
        let view = sequence(&patch, 0);
        // the while loop holds every call. `if (result.ok) { ack; continue }` leaves early: the retry code after it is
        // its else, so ack and the retry branch are two arms of one alt, and requeue and deadLetter are two arms
        // inside the second one, not calls that run after ack
        // `if (!job) { sleep; continue }` draws no call (sleep is a library function), so the rest of the loop body is
        // an opt whose label says the guard skips it
        assert_eq!(
            frames(view),
            [
                "loop pop()..deadLetter(job, result.error)",
                "opt lease()..deadLetter(job, result.error)",
                "alt ack(job)..deadLetter(job, result.error)",
                "alt requeue(job, backoff)..deadLetter(job, result.error)",
            ]
        );
        assert_eq!(
            view["frames"][1]["label"],
            "TODO: when the rest of the loop body runs, in a few words (the code: `if (!job)` skips it with `continue`)"
        );
        assert_eq!(
            arms(view, 2),
            pairs(&[
                ("`if (result.ok)`", "ack(job)..ack(job)"),
                (
                    "`if (result.ok)`",
                    "requeue(job, backoff)..deadLetter(job, result.error)"
                ),
            ])
        );
        assert!(is_match(
            text(&view["frames"][2]["arms"][1]["label"]),
            "^TODO: otherwise, .*leaves early"
        ));
        // the frame names the decision; only its arms quote the code (no text asked for twice)
        assert!(!text(&view["frames"][3]["label"]).contains('`'));
        assert_eq!(
            arms(view, 3),
            pairs(&[
                (
                    "`if (attempts <= this.config.retry.maxRetries)`",
                    "requeue(job, backoff)..requeue(job, backoff)",
                ),
                (
                    "TODO: otherwise, in a few words",
                    "deadLetter(job, result.error)..deadLetter(job, result.error)",
                ),
            ])
        );
        assert!(!notes.join("\n").contains("an alt frame has one label"));
        let tour = tour_steps(&patch);
        assert!(tour.len() <= 8);
        let branch = tour
            .iter()
            .find(|s| {
                let focus = texts(&s["focus"]);
                focus.len() == 2 && focus.iter().all(|f| f.starts_with("runner-dispatch:"))
            })
            .expect("a step on the branch");
        let focus: Vec<&str> = texts(&branch["focus"])
            .iter()
            .map(|id| step_label(view, id))
            .collect();
        assert_eq!(
            focus,
            ["requeue(job, backoff)", "deadLetter(job, result.error)"]
        );
        // the success outcome keeps a step of its own (an opt or alt arm outweighs a plain call)
        let ack = text(&by(&view["steps"], "label", "ack(job)")["id"]);
        let ack_step = tour
            .iter()
            .find(|s| s["focus"] == json!([ack]))
            .expect("a step on ack");
        // nested branches get different headings: the outer one is about the arm it holds
        assert_eq!(
            text(&ack_step["note"]).split('\n').next(),
            Some("### TODO: what happens in this arm (the code: `if (result.ok)`), as a plain statement")
        );
        assert_eq!(
            text(&branch["note"]).split('\n').next(),
            Some("### TODO: what this branch decides, as a plain statement")
        );
        // a log line is drawn, but a call that changes state gets the tour step first
        let step = |name: &str| {
            text(
                &list(&view["steps"])
                    .iter()
                    .find(|s| text(&s["label"]).starts_with(name))
                    .expect("a call")["id"],
            )
            .to_string()
        };
        let focuses = |id: &str| {
            tour.iter()
                .any(|s| texts(&s["focus"]).iter().any(|f| f == id))
        };
        assert!(!focuses(&step("log(")));
        assert!(focuses(&step("lease(")));
    }

    /// `indexedFixture("go-jobrunner")` with a guide `d`.
    fn go_fixture() -> String {
        let dir = copy_fixture("go-jobrunner");
        index_dir(&dir);
        xpl_ok(&dir, &["new", "d"]);
        dir
    }

    /// a Go call that computes its branch's condition runs before the frame, an early exit is an alt, and a branch with no drawn call has none
    #[test]
    fn a_go_call_that_computes_its_branch_s_condition_runs_before_the_frame_an_early_exit_is_an_alt_and_a_branch_with_no_drawn_call_has_none(
    ) {
        let dir = go_fixture();
        let (patch, _) = drafted(&dir, &["sym:internal/runner/runner.go#Runner.Dispatch"]);
        let view = sequence(&patch, 0);
        // `if err := r.queue.Ack(job); err != nil { return ... }` returns from inside: Ack itself runs whenever the job
        // worked, so it is the first arm of `if result.OK() { …; continue }`, and the inner `if err` (whose body draws
        // no call) is no frame. The empty-queue `sleep; continue` is an alt too: the rest of the loop body is its else.
        // A guard that returns with no drawn call (`if err != nil { return … }`) frames nothing.
        assert_eq!(
            frames(view),
            [
                "loop Pop()..DeadLetter(job, result.Err)",
                "alt sleep(ctx, r.cfg.IdleDelay)..DeadLetter(job, result.Err)",
                "alt Ack(job)..DeadLetter(job, result.Err)",
                "alt Requeue(job, backoff)..DeadLetter(job, result.Err)",
            ]
        );
        let first: Vec<&str> = list(&view["frames"][1]["arms"])
            .iter()
            .map(|a| step_label(view, text(&a["fromStep"])))
            .collect();
        assert_eq!(first, ["sleep(ctx, r.cfg.IdleDelay)", "Lease(ctx)"]);
        assert!(text(&view["frames"][2]["arms"][0]["label"]).contains("`if result.OK()`"));
        // `result.OK()` is the alt's own guard and a one-line check: no step, no lifeline
        assert!(!labels(view).contains(&"OK()".to_string()));
        assert!(!texts(&view["participants"])
            .contains(&"sym:internal/worker/worker.go#Result".to_string()));
    }

    /// an if, elif and else with a call in each is one alt frame with three arms
    #[test]
    fn an_if_elif_and_else_with_a_call_in_each_is_one_alt_frame_with_three_arms() {
        let jobs = [
            "def ack(job):",
            "    print('ack', job)",
            "    return job",
            "",
            "",
            "def retry(job):",
            "    print('retry', job)",
            "    return job",
            "",
            "",
            "def park(job):",
            "    print('park', job)",
            "    return job",
            "",
            "",
            "def settle(job, ok, left):",
            "    if ok:",
            "        ack(job)",
            "    elif left > 0:",
            "        retry(job)",
            "    else:",
            "        park(job)",
            "",
        ]
        .join("\n");
        let dir = repo(&[("jobs.py", &jobs)]);
        let (patch, _) = drafted(&dir, &["sym:jobs.py#settle"]);
        let view = sequence(&patch, 0);
        let ids: Vec<&Value> = list(&view["steps"]).iter().map(|s| &s["id"]).collect();
        let frames = list(&view["frames"]);
        assert_eq!(frames.len(), 1);
        assert_match_object(
            &frames[0],
            &json!({ "kind": "alt", "fromStep": ids[0], "toStep": ids[2] }),
        );
        let ends: Vec<(&Value, &Value)> = list(&frames[0]["arms"])
            .iter()
            .map(|arm| (&arm["fromStep"], &arm["toStep"]))
            .collect();
        assert_eq!(ends, [(ids[0], ids[0]), (ids[1], ids[1]), (ids[2], ids[2])]);
        let quoted = regex::Regex::new("`[^`]+`").expect("a pattern");
        let said: Vec<&str> = list(&frames[0]["arms"])
            .iter()
            .map(|arm| {
                let label = text(&arm["label"]);
                quoted.find(label).map_or(label, |m| m.as_str())
            })
            .collect();
        assert_eq!(
            said,
            [
                "`if ok:`",
                "`elif left > 0:`",
                "TODO: otherwise, in a few words"
            ]
        );
    }

    /// the file map draws the call from the runner to the queue, not only the queue implementing the runner's interface
    #[test]
    fn the_file_map_draws_the_call_from_the_runner_to_the_queue_not_only_the_queue_implementing_the_runner_s_interface(
    ) {
        let dir = go_fixture();
        let (patch, _) = drafted(&dir, &["sym:internal/runner/runner.go#Runner.Dispatch"]);
        let files = list(&patch["views"])
            .iter()
            .find(|v| v["type"] == "graph")
            .expect("a file map");
        let explainer: Explainer =
            serde_json::from_value(read_json(&dir, ".explainer/d.explainer.json"))
                .expect("a guide");
        let index = IndexModel::new(common::full_index(&dir));
        let model = ExplainerModel::new(&explainer, &index);
        let stored = explainer
            .views()
            .iter()
            .find(|v| v["id"] == files["id"])
            .expect("the stored view");
        let arrows: Vec<String> = derive_graph(stored, &model, &DeriveOptions::default())
            .expect("a graph")
            .edges
            .iter()
            .map(|e| {
                format!(
                    "{} {} -> {}",
                    e.kind.map_or("", |k| k.as_str()),
                    e.from,
                    e.to
                )
            })
            .collect();
        assert!(arrows.contains(
            &"calls file:internal/runner/runner.go -> file:internal/queue/queue.go".to_string()
        ));
        assert!(arrows.contains(
            &"calls file:internal/runner/runner.go -> file:internal/worker/pool.go".to_string()
        ));
        // what implements what points the other way and answers another question: not on this map
        assert!(arrows.iter().all(|a| a.starts_with("calls ")), "{arrows:?}");
        // each file box gets a summary to write, so "no TODO left" means no box is left without text
        for id in texts(&files["include"]) {
            assert_eq!(
                node(&patch, &id)["summary"],
                "TODO: one sentence: what this file is for on this path."
            );
        }
    }

    /// every sentence of a note that speaks to the author is a TODO, so lint stops it from reaching a reader
    #[test]
    fn every_sentence_of_a_note_that_speaks_to_the_author_is_a_todo_so_lint_stops_it_from_reaching_a_reader(
    ) {
        let dir = go_fixture();
        let (patch, _) = drafted(&dir, &["sym:internal/runner/runner.go#Runner.Dispatch"]);
        let split = fancy_regex::Regex::new(r"(?<=[.:)])\s+(?=[A-Z])").expect("a pattern");
        let author = regex::Regex::new(r"(?i)(?-u:\b)(draft|review|delete this line)(?-u:\b)")
            .expect("a pattern");
        let mut sentences: Vec<String> = Vec::new();
        for step in tour_steps(&patch) {
            let note = text(&step["note"]);
            let mut from = 0;
            for m in split.find_iter(note) {
                let m = m.expect("a match");
                sentences.push(note[from..m.start()].to_string());
                from = m.end();
            }
            sentences.push(note[from..].to_string());
        }
        let sentences: Vec<String> = sentences
            .into_iter()
            .filter(|s| author.is_match(s))
            .collect();
        assert!(!sentences.is_empty());
        let plain: Vec<&String> = sentences
            .iter()
            .filter(|s| !s.starts_with("TODO:"))
            .collect();
        assert!(plain.is_empty(), "{plain:?}");
    }

    /// code changed after `xpl index`: says to index and resolve, not that the draft has a bug
    #[test]
    fn code_changed_after_xpl_index_says_to_index_and_resolve_not_that_the_draft_has_a_bug() {
        let code = |n: i32| {
            [
                "export function a(): number {".to_string(),
                "  return b() + c();".to_string(),
                "}".to_string(),
                String::new(),
                "export function b(): number {".to_string(),
                "  const x = c();".to_string(),
                format!("  return x + {n};"),
                "}".to_string(),
                String::new(),
                "export function c(): number {".to_string(),
                "  const y = 2;".to_string(),
                "  return y;".to_string(),
                "}".to_string(),
                String::new(),
            ]
            .join("\n")
        };
        let dir = repo(&[("src/a.ts", &code(1))]);
        write_file(&dir, "src/a.ts", &code(2));
        let r = xpl(&dir, &["draft", "path", "d", "sym:src/a.ts#a"]);
        assert_eq!(r.code, 1);
        assert!(!r.err.contains("a bug in xpl draft"));
        assert!(r.err.contains(
            "error: the draft cannot be built: the code changed after `xpl index` (src/a.ts). Run `xpl index`, then `xpl resolve d --write`, and draft again."
        ), "{}", r.err);
    }

    const COMMAND: &str = "package cli

type Command struct {
\tname string
\targs []string
}

func (c *Command) ExecuteContext(name string) error {
\tc.name = name
\treturn c.Execute()
}

func (c *Command) Execute() error {
\t_, err := c.ExecuteC()
\treturn err
}

func (c *Command) ExecuteC() (*Command, error) {
\tcmd := c.find(c.args)
\tif err := cmd.run(); err != nil {
\t\treturn cmd, err
\t}
\treport(cmd)
\treturn cmd, nil
}

func (c *Command) find(args []string) *Command {
\tif len(args) == 0 {
\t\treturn c
\t}
\treturn &Command{name: args[0]}
}

func (c *Command) run() error {
\tc.args = nil
\treport(c)
\treturn nil
}
";

    const REPORT: &str = "package cli

func report(c *Command) {
\tif c.name == \"\" {
\t\treturn
\t}
\tprintln(c.name)
}
";

    const FORWARD_FILES: [(&str, &str); 3] = [
        ("go.mod", "module example.com/cli\n\ngo 1.22\n"),
        ("command.go", COMMAND),
        ("report.go", REPORT),
    ];

    fn calls(view: &Value) -> Vec<String> {
        list(&view["steps"])
            .iter()
            .map(|s| {
                format!(
                    "{} -> {} {}",
                    text(&s["from"]),
                    text(&s["to"]),
                    text(&s["label"])
                )
            })
            .collect()
    }

    /// draws the calls of the function it forwards to, after the forwarding call
    #[test]
    fn draws_the_calls_of_the_function_it_forwards_to_after_the_forwarding_call() {
        let dir = repo(&FORWARD_FILES);
        // the function it forwards to, drafted itself: no forward, and the calls the entry's draft must show
        let (target, target_notes) = drafted(&dir, &["sym:command.go#Command.ExecuteC"]);
        assert_eq!(
            calls(sequence(&target, 0)),
            [
                "sym:command.go#Command.ExecuteC -> sym:command.go#Command.find find(c.args)",
                "sym:command.go#Command.ExecuteC -> sym:command.go#Command.run run()",
                "sym:command.go#Command.ExecuteC -> sym:report.go#report report(cmd)",
            ]
        );
        assert!(!target_notes.join("\n").contains("forwards"));

        let (patch, notes) = drafted(&dir, &["sym:command.go#Command.Execute"]);
        let view = sequence(&patch, 0);
        assert_eq!(view["id"], "view:command-execute");
        assert_eq!(
            view["participants"],
            json!([
                "sym:command.go#Command.Execute",
                "sym:command.go#Command.ExecuteC",
                "sym:command.go#Command.find",
                "sym:command.go#Command.run",
                "sym:report.go#report",
            ])
        );
        assert_eq!(
            calls(view),
            [
                "sym:command.go#Command.Execute -> sym:command.go#Command.ExecuteC ExecuteC()",
                "sym:command.go#Command.ExecuteC -> sym:command.go#Command.find find(c.args)",
                "sym:command.go#Command.ExecuteC -> sym:command.go#Command.run run()",
                "sym:command.go#Command.ExecuteC -> sym:report.go#report report(cmd)",
            ]
        );
        // the forwarding call links to its site in the entry and to the definition it goes to
        assert_eq!(
            view["steps"][0]["anchors"],
            json!([
                {
                    "file": "command.go",
                    "symbol": "Command.Execute",
                    "span": { "from": 1, "to": 1 },
                    "role": "call-site",
                },
                { "file": "command.go", "symbol": "Command.ExecuteC", "role": "definition" },
            ])
        );
        assert!(notes.contains(
            &"`Command.Execute` only forwards to `Command.ExecuteC`; the sequence shows the calls of `Command.ExecuteC`".to_string()
        ));
        // the big picture starts where the reader asked
        let first = tour_steps(&patch)
            .iter()
            .find(|s| s["view"] == view["id"])
            .expect("a step on the sequence");
        assert_eq!(
            first["focus"],
            json!(["sym:command.go#Command.Execute", view["steps"][0]["id"]])
        );
        let symbols: Vec<&Value> = list(&first["code"]).iter().map(|a| &a["symbol"]).collect();
        assert_eq!(
            symbols,
            [&json!("Command.Execute"), &json!("Command.ExecuteC")]
        );
    }

    /// follows a chain of forwards
    #[test]
    fn follows_a_chain_of_forwards() {
        let dir = repo(&FORWARD_FILES);
        let (patch, notes) = drafted(&dir, &["sym:command.go#Command.ExecuteContext"]);
        assert_eq!(
            calls(sequence(&patch, 0))[..3],
            [
                "sym:command.go#Command.ExecuteContext -> sym:command.go#Command.Execute Execute()",
                "sym:command.go#Command.Execute -> sym:command.go#Command.ExecuteC ExecuteC()",
                "sym:command.go#Command.ExecuteC -> sym:command.go#Command.find find(c.args)",
            ]
        );
        assert!(notes.contains(
            &"`Command.ExecuteContext` only forwards to `Command.Execute`, which only forwards to `Command.ExecuteC`; the sequence shows the calls of `Command.ExecuteC`".to_string()
        ));
    }

    /// stops after three forwards, and says where to draft from
    #[test]
    fn stops_after_three_forwards_and_says_where_to_draft_from() {
        let f =
            |name: &str, body: &str| format!("package chain\n\nfunc {name}() int {{\n{body}\n}}\n");
        let store = [
            "package chain",
            "",
            "func Load() int {",
            "\tn := 1",
            "\treturn n",
            "}",
            "",
            "func Save(n int) {",
            "\tn++",
            "\tprintln(n)",
            "}",
            "",
        ]
        .join("\n");
        let (a, b, c, d, e) = (
            f("A", "\treturn B()"),
            f("B", "\treturn C()"),
            f("C", "\treturn D()"),
            f("D", "\treturn E()"),
            f("E", "\tn := Load()\n\tSave(n)\n\treturn n"),
        );
        let dir = repo(&[
            ("go.mod", "module example.com/chain\n\ngo 1.22\n"),
            ("a.go", &a),
            ("b.go", &b),
            ("c.go", &c),
            ("d.go", &d),
            ("e.go", &e),
            ("store.go", &store),
        ]);
        let (patch, notes) = drafted(&dir, &["sym:a.go#A"]);
        assert_eq!(
            calls(sequence(&patch, 0)),
            [
                "sym:a.go#A -> sym:b.go#B B()",
                "sym:b.go#B -> sym:c.go#C C()",
                "sym:c.go#C -> sym:d.go#D D()",
                "sym:d.go#D -> sym:e.go#E E()",
            ]
        );
        assert!(notes.contains(
            &"followed 3 forwards at most: `D` only forwards to `E` too; `xpl draft path d sym:e.go#E -o <file>` draws the calls of `E`".to_string()
        ));
    }

    /// stops on a cycle of forwards
    #[test]
    fn stops_on_a_cycle_of_forwards() {
        let dir = repo(&[
            ("go.mod", "module example.com/loop\n\ngo 1.22\n"),
            (
                "ping.go",
                "package loop\n\nfunc Ping(n int) int {\n\treturn Pong(n)\n}\n",
            ),
            (
                "pong.go",
                "package loop\n\nfunc Pong(n int) int {\n\treturn Ping(n)\n}\n",
            ),
        ]);
        let (patch, notes) = drafted(&dir, &["sym:ping.go#Ping"]);
        let view = sequence(&patch, 0);
        assert_eq!(
            view["participants"],
            json!(["sym:ping.go#Ping", "sym:pong.go#Pong"])
        );
        assert_eq!(
            calls(view),
            [
                "sym:ping.go#Ping -> sym:pong.go#Pong Pong(n)",
                "sym:pong.go#Pong -> sym:ping.go#Ping Ping(n)",
            ]
        );
        assert!(notes.contains(
            &"`Pong` forwards back to `Ping`, already on the path: the sequence stops at `Pong`"
                .to_string()
        ));
    }
}

/// `packages/cli/test/draft-architecture.test.ts`
mod draft_architecture {
    use super::*;

    /// Indexes, makes the guide `shop`, drafts the repo, applies, validates, lints and checks `ready`.
    fn drafted(dir: &str) -> (Value, Vec<String>) {
        index_dir(dir);
        xpl_ok(dir, &["new", "shop"]);
        let out = out_file("xpl-arch-out-");
        let r = xpl(dir, &["draft", "repo", "shop", "-o", &out]);
        assert_eq!(r.code, 0, "{}{}", r.err, r.out);
        let json = xpl_json(dir, &["draft", "repo", "shop"]);
        let patch: Value =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("the patch")).expect("JSON");
        let applied = xpl(dir, &["apply", "shop", &out]);
        assert_eq!(applied.code, 0, "{}", applied.out);
        assert!(
            !applied.out.contains("warning"),
            "no warnings from apply: {}",
            applied.out
        );
        let validated = xpl(dir, &["validate", "shop"]);
        assert!(
            validated.out.ends_with("no errors, no warnings"),
            "{}",
            validated.out
        );
        let lint = xpl_json(dir, &["lint", "shop"]);
        let rules: Vec<&String> = lint.json["counts"]
            .as_object()
            .expect("counts")
            .keys()
            .collect();
        assert_eq!(rules, ["todo-left"]);
        // every text `ready` requires has a TODO to write: none is left empty once the TODOs are written
        let ready = xpl_json(dir, &["ready", "shop"]);
        let required: Vec<&Value> = list(&ready.json["findings"])
            .iter()
            .filter(|f| f["code"] == "required-content")
            .collect();
        assert!(required.is_empty(), "{required:?}");
        (patch, notes_of(&json.json))
    }

    fn graph<'a>(patch: &'a Value, id: &str) -> &'a Value {
        view(patch, id)
    }

    fn edges(patch: &Value) -> Vec<String> {
        list(&patch["edges"])
            .iter()
            .map(|e| format!("{} -> {}", text(&e["from"]), text(&e["to"])))
            .collect()
    }

    fn dir_with(prefix: &str, files: &[(&str, &str)]) -> String {
        let dir = make_temp_dir_named(prefix);
        for (path, text) in files {
            write_file(&dir, path, text);
        }
        dir
    }

    /// shows Spring clients and PostgreSQL from Java imports
    #[test]
    fn shows_spring_clients_and_postgresql_from_java_imports() {
        let project = dir_with(
            "xpl-java-shop-",
            &[
                ("README.md", "# shop\n\nA Java web application.\n"),
                (
                    "pom.xml",
                    "<project><parent><groupId>org.springframework.boot</groupId></parent><groupId>dev.shop</groupId></project>\n",
                ),
                (
                    "src/main/java/dev/shop/OrderController.java",
                    "package dev.shop;\nimport org.springframework.boot.web.servlet.ServletRegistrationBean;\nimport org.postgresql.ds.PGSimpleDataSource;\nimport dev.shop.OrderStore;\nclass OrderController { ServletRegistrationBean<?> servlet; PGSimpleDataSource db; OrderStore store; }\n",
                ),
                (
                    "src/main/java/dev/shop/OrderStore.java",
                    "package dev.shop; class OrderStore {}\n",
                ),
            ],
        );
        let (patch, _) = drafted(&project);
        let service = by(&patch["nodes"], "role", "service");
        assert_eq!(
            graph(&patch, "view:system")["include"],
            json!(["grp:clients", service["id"], "grp:postgres"])
        );
        assert_eq!(service["tech"], "Java");
        assert_eq!(
            node(&patch, "grp:postgres")["anchors"],
            json!([{
                "file": "src/main/java/dev/shop/OrderController.java",
                "span": { "from": 2, "to": 2 },
                "role": "usage",
            }])
        );
    }

    /// says in a singular sentence that one outside system is only imported off the map
    #[test]
    fn says_in_a_singular_sentence_that_one_outside_system_is_only_imported_off_the_map() {
        let project = make_temp_dir_named("xpl-off-map-system-");
        for name in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            write_file(
                &project,
                &format!("{name}.py"),
                &format!("def {name}():\n    return 1\n"),
            );
        }
        write_file(
            &project,
            "z.py",
            "import argparse\n\ndef main():\n    return argparse.ArgumentParser().parse_args()\n",
        );
        let (_, notes) = drafted(&project);
        assert!(notes.contains(
            &"1 outside system is only imported from files left off the maps: User at the terminal"
                .to_string()
        ));
        assert!(notes
            .iter()
            .any(|n| is_match(n, r"^1 file or folder of \S+ is left off its map")));
    }

    /// asks whether an imported integration is on the default path in the saved patch
    #[test]
    fn asks_whether_an_imported_integration_is_on_the_default_path_in_the_saved_patch() {
        let project = dir_with(
            "xpl-optional-integration-",
            &[
                ("README.md", "# worker\n\nProcesses jobs.\n"),
                (
                    "src/worker.py",
                    "def process(job, archive=False):\n    if archive:\n        import boto3\n        boto3.client('s3').put_object(Bucket='jobs', Key=job)\n    return job\n",
                ),
            ],
        );
        let (patch, _) = drafted(&project);
        let outside = tour_steps(&patch)
            .iter()
            .find(|step| texts(&step["focus"]).iter().any(|f| f == "grp:aws"))
            .expect("a step on AWS");
        assert!(text(&outside["note"]).contains(
            "for each imported system, whether the default runtime path uses it or it is an optional integration"
        ));
    }

    /// treats a declared framework as the system and does not infer a terminal user from a helper import
    #[test]
    fn treats_a_declared_framework_as_the_system_and_does_not_infer_a_terminal_user_from_a_helper_import(
    ) {
        let framework = dir_with(
            "xpl-framework-",
            &[
                (
                    "README.md",
                    "# Flask\n\nA web application framework.\n\n```python\nfrom flask import Flask\napp = Flask(__name__)\n```\n",
                ),
                (
                    "pyproject.toml",
                    "[project]\nname = \"flask\"\n[project.scripts]\nflask = \"flask.cli:main\"\n",
                ),
                ("src/flask/__init__.py", "from .app import Flask\n"),
                (
                    "src/flask/app.py",
                    "class Flask:\n    def __init__(self, name):\n        self.name = name\n",
                ),
                (
                    "src/flask/cli.py",
                    "import click\ndef helper():\n    return click.style(\"message\")\n",
                ),
            ],
        );
        let (patch, notes) = drafted(&framework);
        assert_eq!(by(&patch["nodes"], "label", "flask")["role"], "system");
        let ids = node_ids(&patch);
        assert!(!ids.contains(&"grp:user".to_string()));
        assert!(ids.contains(&"grp:your-app".to_string()));
        assert!(notes
            .iter()
            .any(|n| n.starts_with("the draft guesses the kind of project")));
        let all: Vec<&str> = tour_steps(&patch)
            .iter()
            .map(|s| text(&s["note"]))
            .collect();
        assert!(!all.join("\n").contains("default runtime path"));
    }

    /// draws the system map, the inside of the service, and an arrow from each part to what it uses
    #[test]
    fn draws_the_system_map_the_inside_of_the_service_and_an_arrow_from_each_part_to_what_it_uses()
    {
        let dir = dir_with(
            "xpl-arch-",
            &[
                ("README.md", "# shop\n\nA small web shop that takes orders and payments.\n"),
                ("package.json", "{ \"name\": \"shop\", \"description\": \"A small web shop\" }\n"),
                (
                    "src/server.ts",
                    "import express from \"express\";\nimport { placeOrder } from \"./orders/place.js\";\n\nexport function start() {\n  const app = express();\n  app.post(\"/orders\", (req, res) => res.json(placeOrder(req.body)));\n  return app;\n}\n",
                ),
                (
                    "src/orders/place.ts",
                    "import { saveOrder } from \"../db/orders.js\";\nimport { charge } from \"../payments/charge.js\";\n\nexport function placeOrder(order: { id: string; total: number }) {\n  charge(order.total);\n  return saveOrder(order);\n}\n",
                ),
                (
                    "src/db/orders.ts",
                    "import { Pool } from \"pg\";\nimport Redis from \"ioredis\";\n\nconst pool = new Pool();\nconst cache = new Redis();\n\nexport function saveOrder(order: { id: string }) {\n  cache.del(order.id);\n  return pool.query(\"insert into orders values ($1)\", [order.id]);\n}\n",
                ),
                (
                    "src/payments/charge.ts",
                    "import Stripe from \"stripe\";\n\nconst stripe = new Stripe(\"key\");\n\nexport function charge(total: number) {\n  return stripe.charges.create({ amount: total });\n}\n",
                ),
                (
                    "src/payments/charge.test.ts",
                    "import { charge } from \"./charge.js\";\ncharge(1);\n",
                ),
            ],
        );
        let (patch, notes) = drafted(&dir);
        assert_eq!(
            graph(&patch, "view:system")["include"],
            json!([
                "grp:clients",
                "grp:shop",
                "grp:postgres",
                "grp:redis",
                "grp:stripe",
            ])
        );
        assert_match_object(
            node(&patch, "grp:shop"),
            &json!({ "role": "service", "tech": "TypeScript", "opens": "view:overview" }),
        );
        assert_match_object(
            node(&patch, "grp:postgres"),
            &json!({ "role": "database", "tech": "PostgreSQL" }),
        );
        // an outside system is not code of the repo: no members, its anchors are its code
        assert!(node(&patch, "grp:postgres").get("members").is_none());
        assert_match_object(
            node(&patch, "grp:redis"),
            &json!({ "role": "cache", "tech": "Redis" }),
        );
        assert_match_object(node(&patch, "grp:stripe"), &json!({ "role": "external" }));
        assert_match_object(
            node(&patch, "grp:clients"),
            &json!({ "role": "person", "tech": "HTTP" }),
        );
        // anchored at the import line, never at a test
        assert_eq!(
            node(&patch, "grp:postgres")["anchors"],
            json!([{ "file": "src/db/orders.ts", "span": { "from": 0, "to": 0 }, "role": "usage" }])
        );

        // the parts are the components of the service
        assert_match_object(node(&patch, "dir:src/db"), &json!({ "role": "component" }));
        let inside = graph(&patch, "view:overview");
        assert_contains_all(
            &inside["include"],
            &[
                "dir:src/db",
                "dir:src/orders",
                "dir:src/payments",
                "file:src/server.ts",
                "grp:postgres",
                "grp:stripe",
                "grp:clients",
            ],
        );
        let edges = edges(&patch);
        for edge in [
            "dir:src/db -> grp:postgres",
            "dir:src/db -> grp:redis",
            "dir:src/payments -> grp:stripe",
            "grp:clients -> file:src/server.ts",
        ] {
            assert!(edges.contains(&edge.to_string()), "{edge}");
        }
        // the tour: the big picture, what it relies on, then down one level
        let steps = tour_steps(&patch);
        let views: Vec<&Value> = steps.iter().take(3).map(|s| &s["view"]).collect();
        assert_eq!(
            views,
            [
                &json!("view:system"),
                &json!("view:system"),
                &json!("view:overview")
            ]
        );
        assert_eq!(
            steps[1]["focus"],
            json!(["grp:postgres", "grp:redis", "grp:stripe"])
        );
        assert!(notes
            .join("\n")
            .contains("PostgreSQL database (PostgreSQL)"));
    }

    /// adds who starts it at its main function and the settings file it loads, each anchored
    #[test]
    fn adds_who_starts_it_at_its_main_function_and_the_settings_file_it_loads_each_anchored() {
        let (patch, notes) = drafted(&copy_fixture("ts-jobrunner"));
        let service = by(&patch["nodes"], "role", "service");
        assert_eq!(
            graph(&patch, "view:system")["include"],
            json!(["grp:operator", service["id"], "grp:settings"])
        );
        assert_match_object(node(&patch, "grp:operator"), &json!({ "role": "person" }));
        assert_eq!(
            node(&patch, "grp:operator")["anchors"],
            json!([{ "file": "src/main.ts", "symbol": "main", "role": "definition" }])
        );
        assert_match_object(
            node(&patch, "grp:settings"),
            &json!({ "role": "storage", "tech": "YAML" }),
        );
        // the file itself, and the line of the code that loads it (never a test)
        assert_eq!(
            node(&patch, "grp:settings")["anchors"],
            json!([
                { "file": "config/default.yaml", "role": "config" },
                { "file": "src/main.ts", "span": { "from": 39, "to": 39 }, "role": "usage" },
            ])
        );
        let edge_list = edges(&patch);
        for edge in [
            "grp:operator -> file:src/main.ts",
            "file:src/main.ts -> grp:settings",
        ] {
            assert!(edge_list.contains(&edge.to_string()), "{edge}");
        }
        // code at both ends: where it is read, and the file read
        assert_eq!(
            by(&patch["edges"], "to", "grp:settings")["anchors"],
            json!([
                { "file": "src/main.ts", "span": { "from": 39, "to": 39 }, "role": "usage" },
                { "file": "config/default.yaml", "role": "config" },
            ])
        );
        assert!(notes.contains(
            &"settings files the code loads (from the index): `config/default.yaml`; check that the code reads each at run time".to_string()
        ));
    }

    /// two parts that each load their own settings file: each arrow ends on a file the box anchors
    #[test]
    fn two_parts_that_each_load_their_own_settings_file_each_arrow_ends_on_a_file_the_box_anchors()
    {
        let dir = make_temp_dir_named("xpl-arch-settings-");
        write_file(
            &dir,
            "package.json",
            "{\"name\":\"root\",\"private\":true,\"workspaces\":[\"api\",\"worker\"]}\n",
        );
        for app in ["api", "worker"] {
            write_file(
                &dir,
                &format!("{app}/package.json"),
                &format!("{{\"name\":\"{app}\"}}\n"),
            );
            write_file(&dir, &format!("{app}/config/{app}.yaml"), "port: 1\n");
            write_file(
                &dir,
                &format!("{app}/src/main.ts"),
                &[
                    "import { readFileSync } from \"node:fs\";".to_string(),
                    String::new(),
                    "export function main(): void {".to_string(),
                    format!(
                        "  const text = readFileSync(new URL(\"../config/{app}.yaml\", import.meta.url), \"utf8\");"
                    ),
                    "  console.log(text);".to_string(),
                    "}".to_string(),
                    String::new(),
                    "main();".to_string(),
                    String::new(),
                ]
                .join("\n"),
            );
        }
        // `drafted` applies and validates the draft: before, the second arrow had code only at its start
        let (patch, _) = drafted(&dir);
        let settings: Vec<Vec<String>> = list(&patch["edges"])
            .iter()
            .filter(|e| e["to"] == "grp:settings")
            .map(|e| {
                list(&e["anchors"])
                    .iter()
                    .map(|a| text(&a["file"]).to_string())
                    .collect()
            })
            .collect();
        assert_eq!(
            settings,
            [
                ["api/src/main.ts", "api/config/api.yaml"],
                ["worker/src/main.ts", "worker/config/worker.yaml"],
            ]
        );
    }

    /// a Go server on net/http gets Clients at its ListenAndServe call, not an Operator
    #[test]
    fn a_go_server_on_net_http_gets_clients_at_its_listenandserve_call_not_an_operator() {
        let main = [
            "package main",
            "",
            "import \"net/http\"",
            "",
            "func main() {",
            "\thttp.HandleFunc(\"/orders\", orders)",
            "\thttp.ListenAndServe(\":8080\", nil)",
            "}",
            "",
        ]
        .join("\n");
        let dir = dir_with(
            "xpl-arch-nethttp-",
            &[
                ("go.mod", "module example.com/api\n\ngo 1.22\n"),
                ("main.go", &main),
                (
                    "orders.go",
                    "package main\n\nimport \"net/http\"\n\nfunc orders(w http.ResponseWriter, r *http.Request) {\n\tw.WriteHeader(200)\n}\n",
                ),
            ],
        );
        let (patch, _) = drafted(&dir);
        assert!(!node_ids(&patch).contains(&"grp:operator".to_string()));
        let clients = node(&patch, "grp:clients");
        assert_match_object(clients, &json!({ "role": "person", "tech": "HTTP" }));
        assert_eq!(
            clients["anchors"],
            json!([{ "file": "main.go", "span": { "from": 6, "to": 6 }, "role": "usage" }])
        );
        assert!(
            texts(&graph(&patch, "view:system")["include"]).contains(&"grp:clients".to_string())
        );
    }

    /// a Node server on node:http and a Python one on http.server count as servers too
    #[test]
    fn a_node_server_on_node_http_and_a_python_one_on_http_server_count_as_servers_too() {
        let node_dir = dir_with(
            "xpl-arch-nodehttp-",
            &[
                ("package.json", "{ \"name\": \"api\", \"private\": true }\n"),
                (
                    "src/server.ts",
                    "import { createServer } from \"node:http\";\nimport { handle } from \"./handle.js\";\n\nexport function main() {\n  createServer(handle).listen(8080);\n}\n",
                ),
                (
                    "src/handle.ts",
                    "export function handle(req: unknown, res: unknown) {\n  return [req, res];\n}\n",
                ),
            ],
        );
        let (ts, _) = drafted(&node_dir);
        assert_eq!(
            node(&ts, "grp:clients")["anchors"],
            json!([{ "file": "src/server.ts", "span": { "from": 4, "to": 4 }, "role": "usage" }])
        );
        let py = dir_with(
            "xpl-arch-pyhttp-",
            &[
                (
                    "app/main.py",
                    "from http.server import HTTPServer\nfrom app.handler import Handler\n\n\ndef main():\n    HTTPServer(('', 8080), Handler).serve_forever()\n",
                ),
                (
                    "app/handler.py",
                    "class Handler:\n    def do_GET(self):\n        return 200\n",
                ),
            ],
        );
        let (python, _) = drafted(&py);
        let ids = node_ids(&python);
        assert!(ids.contains(&"grp:clients".to_string()));
        assert!(!ids.contains(&"grp:operator".to_string()));
    }

    /// a net/http import without a server start is a client: the Operator stays
    #[test]
    fn a_net_http_import_without_a_server_start_is_a_client_the_operator_stays() {
        let dir = dir_with(
            "xpl-arch-httpclient-",
            &[
                ("go.mod", "module example.com/fetch\n\ngo 1.22\n"),
                (
                    "main.go",
                    "package main\n\nimport \"net/http\"\n\nfunc main() {\n\tfetch(\"https://example.com\")\n}\n",
                ),
                (
                    "fetch.go",
                    "package main\n\nimport \"net/http\"\n\nfunc fetch(url string) {\n\thttp.Get(url)\n}\n",
                ),
            ],
        );
        let (patch, _) = drafted(&dir);
        let ids = node_ids(&patch);
        assert!(ids.contains(&"grp:operator".to_string()));
        assert!(!ids.contains(&"grp:clients".to_string()));
    }

    /// Go: a settings file named by a literal path, part steps at the functions other parts call, room for the path
    #[test]
    fn go_a_settings_file_named_by_a_literal_path_part_steps_at_the_functions_other_parts_call_room_for_the_path(
    ) {
        let dir = copy_fixture("go-jobrunner");
        let (patch, notes) = drafted(&dir);
        // `path := "config/default.yaml"` in main: no read call takes the literal, but the file is the settings
        assert_eq!(
            graph(&patch, "view:system")["include"],
            json!(["grp:operator", "grp:jobrunner", "grp:settings"])
        );
        assert_eq!(
            node(&patch, "grp:settings")["anchors"],
            json!([
                { "file": "config/default.yaml", "role": "config" },
                { "file": "cmd/jobrunner/main.go", "span": { "from": 21, "to": 21 }, "role": "usage" },
            ])
        );
        assert!(edges(&patch).contains(&"dir:cmd/jobrunner -> grp:settings".to_string()));
        assert!(notes.contains(
            &"settings files the code names in a string (no call that loads them found): `config/default.yaml`; check that the code reads each at run time".to_string()
        ));
        // a part's step shows what the other parts call (Runner.Dispatch, config.Load), not its first types
        let steps = tour_steps(&patch);
        let code_of = |b: &str| -> Vec<String> {
            steps
                .iter()
                .find(|s| texts(&s["focus"]).iter().any(|f| f == b))
                .map(|s| {
                    list(&s["code"])
                        .iter()
                        .map(|a| text(&a["symbol"]).to_string())
                        .collect()
                })
                .unwrap_or_default()
        };
        assert!(code_of("dir:internal/runner").contains(&"Runner.Dispatch".to_string()));
        assert!(code_of("dir:internal/config").contains(&"Load".to_string()));
        // 2 of the 9 steps are left for the main path and its risks; the notes say how to fill them
        assert!(steps.len() <= 7);
        assert!(notes.contains(
            &"room is left for 2 more steps (9 at most), the main path and its risks: run `xpl draft path shop sym:cmd/jobrunner/main.go#run` and copy the steps you keep".to_string()
        ));
        // a path drafted next numbers its steps after the tour already there, so they can be copied over
        let path = xpl_json(
            &dir,
            &["draft", "path", "shop", "sym:cmd/jobrunner/main.go#run"],
        );
        let taken: BTreeSet<String> = steps.iter().map(|s| text(&s["id"]).to_string()).collect();
        let ids: Vec<String> = tour_steps(&path.json["patch"])
            .iter()
            .map(|s| text(&s["id"]).to_string())
            .collect();
        assert!(ids.iter().all(|id| !taken.contains(id)));
        assert_eq!(ids[0], format!("t{}", steps.len() + 1));
    }

    /// finds Java's main method on its class
    #[test]
    fn finds_java_s_main_method_on_its_class() {
        let (patch, _) = drafted(&copy_fixture("java-jobrunner"));
        assert_eq!(
            node(&patch, "grp:operator")["anchors"],
            json!([{ "file": "src/main/java/jobrunner/Main.java", "symbol": "Main.main", "role": "definition" }])
        );
    }

    /// several programs under cmd/: an arrow from the Operator to each, and the shared code on their maps
    #[test]
    fn several_programs_under_cmd_an_arrow_from_the_operator_to_each_and_the_shared_code_on_their_maps(
    ) {
        let main = |name: &str, call: &str| {
            [
                "package main".to_string(),
                String::new(),
                "import \"example.com/shop/internal/store\"".to_string(),
                String::new(),
                "func main() {".to_string(),
                format!("\ts := store.Open(\"{name}\")"),
                format!("\t{call}(s)"),
                "}".to_string(),
                String::new(),
                format!("func {call}(s *store.Store) {{"),
                "\ts.Put(1)".to_string(),
                "\ts.Put(2)".to_string(),
                "}".to_string(),
                String::new(),
            ]
            .join("\n")
        };
        let (api, worker) = (main("api", "serve"), main("worker", "work"));
        let dir = dir_with(
            "xpl-arch-cmds-",
            &[
                ("go.mod", "module example.com/shop\n\ngo 1.22\n"),
                ("cmd/api/main.go", &api),
                (
                    "cmd/api/routes.go",
                    "package main\n\nfunc routes() []string {\n\treturn nil\n}\n",
                ),
                ("cmd/worker/main.go", &worker),
                (
                    "cmd/worker/jobs.go",
                    "package main\n\nfunc jobs() []int {\n\treturn nil\n}\n",
                ),
                (
                    "internal/store/store.go",
                    "package store\n\ntype Store struct{ n int }\n\nfunc Open(name string) *Store {\n\treturn &Store{}\n}\n\nfunc (s *Store) Put(v int) {\n\ts.n += v\n}\n",
                ),
            ],
        );
        let (patch, _) = drafted(&dir);
        let mut arrows: Vec<String> = list(&patch["edges"])
            .iter()
            .filter(|e| e["from"] == "grp:operator")
            .map(|e| text(&e["to"]).to_string())
            .collect();
        arrows.sort();
        assert_eq!(arrows, ["file:cmd/api/main.go", "file:cmd/worker/main.go"]);
        assert_contains_all(
            &graph(&patch, "view:api-inside")["include"],
            &["dir:internal/store"],
        );
        assert_contains_all(
            &graph(&patch, "view:worker-inside")["include"],
            &["dir:internal/store"],
        );
    }

    /// gives each service a box that opens its own map
    #[test]
    fn gives_each_service_a_box_that_opens_its_own_map() {
        let dir = dir_with(
            "xpl-arch-multi-",
            &[
                ("README.md", "# shop\n\nTwo services: an API and a worker.\n"),
                (
                    "services/api/main.py",
                    "import flask\nfrom api.routes import register\n\n\ndef main():\n    app = flask.Flask('api')\n    register(app)\n    return app\n",
                ),
                (
                    "services/api/routes.py",
                    "import psycopg2\n\n\ndef register(app):\n    conn = psycopg2.connect('')\n    return conn\n",
                ),
                (
                    "services/worker/main.py",
                    "from celery import Celery\n\n\ndef main():\n    return Celery('worker')\n",
                ),
                ("services/worker/jobs.py", "def send_mail(to):\n    return to\n"),
            ],
        );
        let (patch, _) = drafted(&dir);
        assert_contains_all(
            &graph(&patch, "view:system")["include"],
            &[
                "dir:services/api",
                "dir:services/worker",
                "grp:postgres",
                "grp:job-queue",
            ],
        );
        assert_match_object(
            node(&patch, "dir:services/api"),
            &json!({ "role": "service", "tech": "Python", "opens": "view:api-inside" }),
        );
        assert_contains_all(
            &graph(&patch, "view:api-inside")["include"],
            &[
                "file:services/api/main.py",
                "file:services/api/routes.py",
                "grp:postgres",
            ],
        );
        assert_contains_all(
            &graph(&patch, "view:worker-inside")["include"],
            &["grp:job-queue"],
        );
    }

    /// draws Your app calling it, and no outside system from doc comments, type tests or itself
    #[test]
    fn draws_your_app_calling_it_and_no_outside_system_from_doc_comments_type_tests_or_itself() {
        let index = [
            "import { request } from \"./core/request.js\";",
            "",
            "/**",
            "Makes requests.",
            "",
            "@example",
            "```",
            "import fetchy from 'fetchy';",
            "import axios from 'axios';",
            "```",
            "*/",
            "export function create(prefix: string) {",
            "  return { get: (url: string) => request(prefix + url) };",
            "}",
            "export const fetchy = create(\"\");",
            "export default fetchy;",
            "",
        ]
        .join("\n");
        let dir = dir_with(
            "xpl-arch-lib-",
            &[
                (
                    "README.md",
                    "# fetchy\n\nA tiny HTTP client.\n\n## Usage\n\n```js\nimport fetchy from 'fetchy';\n\nconst body = await fetchy.get('https://example.com');\n```\n",
                ),
                ("package.json", "{ \"name\": \"fetchy\", \"description\": \"A tiny HTTP client\" }\n"),
                ("source/index.ts", &index),
                (
                    "source/core/request.ts",
                    "import { retry } from \"../utils/retry.js\";\n\n// import got from \"got\";\nexport function request(url: string) {\n  return parse(retry(() => fetch(url)));\n}\nfunction parse(response: unknown) {\n  return response;\n}\n",
                ),
                (
                    "source/utils/retry.ts",
                    "/* const glob = 'src/**' */\nexport function retry<T>(run: () => T): T {\n  return run();\n}\n",
                ),
                ("source/errors/http.ts", "export class HTTPError extends Error {}\n"),
                (
                    "test-d/get.ts",
                    "import fetchy from 'fetchy';\nimport got from 'got';\nexport const x = fetchy.get('a');\nexport const y = got;\n",
                ),
                (
                    "source/index.test-d.ts",
                    "import fetchy from './index.js';\nfetchy.get('a');\n",
                ),
            ],
        );
        let (patch, notes) = drafted(&dir);
        assert_eq!(
            graph(&patch, "view:system")["include"],
            json!(["grp:your-app", "grp:fetchy"])
        );
        // the library is the system; the app that calls it is outside the repo
        assert_match_object(node(&patch, "grp:fetchy"), &json!({ "role": "system" }));
        let app = node(&patch, "grp:your-app");
        assert_match_object(
            app,
            &json!({ "label": "Your app", "role": "external", "tech": "your app" }),
        );
        // anchored at the README line that imports the library
        assert_eq!(
            app["anchors"],
            json!([{ "file": "README.md", "span": { "from": 7, "to": 7 }, "role": "usage" }])
        );
        let edge = by(&patch["edges"], "from", "grp:your-app");
        assert_match_object(edge, &json!({ "to": "grp:fetchy", "kind": "calls" }));
        // the other end: what the README calls, a top-level symbol of the library
        assert_match_object(
            &edge["anchors"][1],
            &json!({ "file": "source/index.ts", "symbol": "fetchy" }),
        );
        let all = notes.join("\n");
        assert!(all.contains("\"Your app\" stands for the code that calls it"));
        assert!(!all.contains("outside systems found"));
        // the main path starts where the request goes (create only builds the client that hands it on)
        assert!(all.contains("run `xpl draft path shop sym:source/core/request.ts#request`"));
        // the last step shows where that path starts, not every file of the library
        let last = tour_steps(&patch).last().expect("a step");
        assert!(text(&last["note"]).starts_with("### Where to go next"));
        let code = list(&last["code"]);
        assert_eq!(code.len(), 1);
        assert_match_object(
            &code[0],
            &json!({ "file": "source/core/request.ts", "symbol": "request" }),
        );
        // type tests are tests: no box, and the maps leave them out
        let inside = graph(&patch, "view:overview");
        assert!(!texts(&inside["include"])
            .iter()
            .any(|id| id.contains("test-d")));
        assert_contains_all(&inside["excludeFiles"], &["**/test-d/**", "**/*.test-d.*"]);
    }

    /// a bin built to dist/ starts at its source, and its user is at the terminal
    #[test]
    fn a_bin_built_to_dist_starts_at_its_source_and_its_user_is_at_the_terminal() {
        let dir = dir_with(
            "xpl-arch-bin-",
            &[
                ("package.json", "{ \"name\": \"tool-mono\", \"private\": true }\n"),
                ("pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n"),
                (
                    "packages/cli/package.json",
                    "{ \"name\": \"@tool/cli\", \"bin\": { \"tool\": \"dist/tool.mjs\" } }\n",
                ),
                (
                    "packages/cli/src/main.ts",
                    "import { setup } from \"./setup.js\";\nimport { run } from \"./cli.js\";\n\nsetup();\nprocess.exitCode = await run(process.argv.slice(2));\n",
                ),
                ("packages/cli/src/setup.ts", "export function setup(): void {}\n"),
                (
                    "packages/cli/src/cli.ts",
                    "import type { Options } from \"./types.js\";\nimport { parse } from \"./parse.js\";\nimport { build } from \"@tool/core\";\n\nexport async function run(argv: string[]): Promise<number> {\n  const options: Options = parse(argv);\n  return build(options);\n}\n",
                ),
                (
                    "packages/cli/src/parse.ts",
                    "import type { Options } from \"./types.js\";\n\nexport function parse(argv: string[]): Options {\n  return { argv };\n}\n",
                ),
                (
                    "packages/cli/src/types.ts",
                    "export interface Options {\n  argv: string[];\n}\n",
                ),
                (
                    "packages/core/package.json",
                    "{ \"name\": \"@tool/core\", \"exports\": { \".\": \"./src/index.ts\" } }\n",
                ),
                (
                    "packages/core/src/index.ts",
                    "import type { Options } from \"../../cli/src/types.js\";\n\nexport function build(options: Options): number {\n  return options.argv.length;\n}\n",
                ),
            ],
        );
        let (patch, notes) = drafted(&dir);
        assert_eq!(
            graph(&patch, "view:system")["include"],
            json!(["grp:user", "grp:tool-mono"])
        );
        assert_match_object(
            node(&patch, "grp:user"),
            &json!({
                "label": "User at the terminal",
                "anchors": [{ "file": "packages/cli/src/cli.ts", "span": { "from": 4, "to": 4 }, "role": "usage" }],
            }),
        );
        assert!(notes.contains(
            &"room is left for 2 more steps (9 at most), the main path and its risks: run `xpl draft path shop sym:packages/cli/src/cli.ts#run` (where the `bin` of `packages/cli/package.json` starts) and copy the steps you keep".to_string()
        ));
        assert!(notes.contains(
            &"outside systems found from the import lines and a package.json `bin` (hints: check each in the code): User at the terminal (command line)".to_string()
        ));
    }

    /// a package's main file that hands on to another file starts at that file's function, not a helper
    #[test]
    fn a_package_s_main_file_that_hands_on_to_another_file_starts_at_that_file_s_function_not_a_helper(
    ) {
        let dir = dir_with(
            "xpl-arch-main-",
            &[
                ("README.md", "# webby\n\nA minimalist web framework.\n"),
                ("package.json", "{ \"name\": \"webby\" }\n"),
                ("index.js", "'use strict';\n\nmodule.exports = require('./lib/webby');\n"),
                (
                    "lib/webby.js",
                    "var application = require('./application');\n\nexports = module.exports = createApplication;\n\nfunction createApplication() {\n  var app = {};\n  application.init(app);\n  return app;\n}\n",
                ),
                (
                    "lib/application.js",
                    "exports.init = function init(app) {\n  app.settings = {};\n};\n\nfunction tryRender(view) {\n  return view;\n}\nexports.tryRender = tryRender;\n",
                ),
                (
                    "lib/response.js",
                    "var application = require('./application');\n\nexports.render = function render(view) {\n  return application.tryRender(view);\n};\nexports.send = function send(view) {\n  return application.tryRender(view);\n};\n",
                ),
            ],
        );
        let (_, notes) = drafted(&dir);
        assert!(notes.contains(
            &"room is left for 2 more steps (9 at most), the main path and its risks: run `xpl draft path shop sym:lib/webby.js#createApplication` (where the `main` of `package.json` starts) and copy the steps you keep".to_string()
        ));
    }

    /// is one project whose parts include the programs, when they hold less than half of the code
    #[test]
    fn is_one_project_whose_parts_include_the_programs_when_they_hold_less_than_half_of_the_code() {
        let dir = make_temp_dir_named("xpl-arch-lib-");
        write_file(&dir, "go.mod", "module example.com/lib\n\ngo 1.22\n");
        for pkg in ["parse", "eval", "format", "walk"] {
            for file in ["a", "b", "c"] {
                write_file(
                    &dir,
                    &format!("{pkg}/{file}.go"),
                    &format!(
                        "package {pkg}\n\nfunc {}() int {{ return 1 }}\n",
                        file.to_uppercase()
                    ),
                );
            }
        }
        for tool in ["fmt", "check"] {
            write_file(
                &dir,
                &format!("cmd/{tool}/main.go"),
                "package main\n\nimport \"example.com/lib/parse\"\n\nfunc main() { parse.A() }\n",
            );
        }
        let (patch, notes) = drafted(&dir);
        assert!(notes.iter().any(|n| is_match(
            n,
            "^2 programs under `cmd` hold 2 of 14 code files: drafted as one project"
        )));
        assert_contains_all(
            &graph(&patch, "view:overview")["include"],
            &["dir:cmd", "dir:parse", "dir:eval", "dir:format", "dir:walk"],
        );
    }

    /// a pnpm workspace's packages are one box each, and benchmarks and fixtures are no part
    #[test]
    fn a_pnpm_workspace_s_packages_are_one_box_each_and_benchmarks_and_fixtures_are_no_part() {
        let dir = make_temp_dir_named("xpl-arch-mono-");
        write_file(
            &dir,
            "package.json",
            "{ \"name\": \"mono\", \"private\": true }\n",
        );
        write_file(
            &dir,
            "pnpm-workspace.yaml",
            "packages:\n  - 'packages/*'\n  - \"tools/*\" # tools\n",
        );
        for pkg in ["core", "dom", "server", "shared"] {
            write_file(
                &dir,
                &format!("packages/{pkg}/package.json"),
                &format!("{{ \"name\": \"@mono/{pkg}\" }}\n"),
            );
            write_file(
                &dir,
                &format!("packages/{pkg}/src/index.ts"),
                &format!("export function {pkg}(): number {{ return 1; }}\n"),
            );
        }
        write_file(
            &dir,
            "packages/bench/run.ts",
            "export function bench(): void {}\n",
        );
        write_file(
            &dir,
            "packages/core/fixtures/db.ts",
            "import pg from \"pg\";\nexport const db = pg;\n",
        );
        write_file(
            &dir,
            "tools/release/main.ts",
            "export function release(): void {}\n",
        );
        write_file(&dir, "rollup.config.js", "export default {};\n");
        write_file(&dir, "scripts/build.js", "export function build() {}\n");
        let (patch, notes) = drafted(&dir);
        let include = &graph(&patch, "view:overview")["include"];
        assert_contains_all(
            include,
            &[
                "dir:packages/core/src",
                "dir:packages/dom/src",
                "dir:packages/server/src",
                "dir:packages/shared/src",
                "dir:tools/release",
            ],
        );
        assert!(!is_match(
            &texts(include).join(" "),
            "bench|fixtures|grp:postgres"
        ));
        assert!(!notes.join("\n").contains("PostgreSQL"));
    }

    /// playgrounds, project templates, demos and sandboxes take no box, and a note says so
    #[test]
    fn playgrounds_project_templates_demos_and_sandboxes_take_no_box_and_a_note_says_so() {
        let dir = make_temp_dir_named("xpl-arch-playground-");
        write_file(
            &dir,
            "package.json",
            "{ \"name\": \"bundler-monorepo\", \"private\": true }\n",
        );
        write_file(
            &dir,
            "pnpm-workspace.yaml",
            "packages:\n  - 'packages/*'\n  - 'playground/**'\n",
        );
        for pkg in ["bundler", "create-bundler", "plugin-legacy"] {
            write_file(
                &dir,
                &format!("packages/{pkg}/package.json"),
                &format!("{{ \"name\": \"{pkg}\" }}\n"),
            );
            write_file(
                &dir,
                &format!("packages/{pkg}/src/index.ts"),
                &format!("export function {}() {{}}\n", pkg.replace('-', "")),
            );
        }
        write_file(
            &dir,
            "packages/create-bundler/template-react/src/App.tsx",
            "export function App() { return null; }\n",
        );
        for place in [
            "playground/css",
            "playground/hmr",
            "demo/site",
            "sandbox/try",
        ] {
            write_file(
                &dir,
                &format!("{place}/main.ts"),
                "export function main() {}\n",
            );
        }
        let (patch, notes) = drafted(&dir);
        assert_eq!(
            graph(&patch, "view:overview")["include"],
            json!([
                "dir:packages/bundler/src",
                "dir:packages/create-bundler/src",
                "dir:packages/plugin-legacy/src",
            ])
        );
        assert!(notes.contains(
            &"5 code files are left off the maps as not the product (tests, examples, fixtures, docs, benchmarks, playgrounds, templates, demos and sandboxes): `playground` (2), `demo` (1), `packages/create-bundler/template-react` (1) and `sandbox` (1)".to_string()
        ));
    }

    /// a folder with most of the code is opened, whatever is around it
    #[test]
    fn a_folder_with_most_of_the_code_is_opened_whatever_is_around_it() {
        let dir = dir_with(
            "xpl-arch-big-",
            &[
                ("setup.py", "from setuptools import setup\nsetup()\n"),
                ("bin/run.py", "def main():\n    return 1\n"),
                ("release/tag.py", "def tag():\n    return 1\n"),
                ("tools/lint.py", "def lint():\n    return 1\n"),
                ("ci/check.py", "def check():\n    return 1\n"),
                ("isympy.py", "def shell():\n    return 1\n"),
                ("lib/__init__.py", ""),
            ],
        );
        for sub in ["core", "polys", "matrices", "printing", "sets"] {
            write_file(&dir, &format!("lib/{sub}/__init__.py"), "");
            for f in ["a", "b", "c"] {
                write_file(
                    &dir,
                    &format!("lib/{sub}/{f}.py"),
                    &format!("def {f}():\n    return 1\n"),
                );
            }
        }
        let (patch, _) = drafted(&dir);
        assert_contains_all(
            &graph(&patch, "view:overview")["include"],
            &[
                "dir:lib/core",
                "dir:lib/polys",
                "dir:lib/matrices",
                "dir:lib/printing",
                "dir:lib/sets",
            ],
        );
    }

    /// drafts Rust code into a repository map labeled Rust
    #[test]
    fn drafts_rust_code_into_a_repository_map_labeled_rust() {
        let (patch, _) = drafted(&copy_fixture("rs-jobrunner"));
        let services: Vec<Value> = list(&patch["nodes"])
            .iter()
            .filter(|n| n["role"] == "service")
            .map(|n| json!({ "tech": n["tech"], "opens": n["opens"] }))
            .collect();
        assert_eq!(
            services,
            [json!({ "tech": "Rust", "opens": "view:overview" })]
        );
        assert_eq!(
            graph(&patch, "view:overview")["include"],
            json!([
                "file:src/bus.rs",
                "file:src/config.rs",
                "file:src/main.rs",
                "file:src/metrics.rs",
                "file:src/queue.rs",
                "file:src/runner.rs",
                "file:src/worker.rs",
            ])
        );
    }

    /// Ruby has no references: the draft does not send the author to `xpl draft path`, which says why it cannot draw
    #[test]
    fn ruby_has_no_references_the_draft_does_not_send_the_author_to_xpl_draft_path_which_says_why_it_cannot_draw(
    ) {
        let dir = copy_fixture("rb-jobrunner");
        let (_, notes) = drafted(&dir);
        let path_notes: Vec<&String> = notes.iter().filter(|n| n.contains("draft path")).collect();
        assert_eq!(
            path_notes,
            ["room is left for 2 more steps (9 at most), the main path and its risks: the index has no references for ruby, so `xpl draft path` cannot draw it; write those steps from `xpl show`"]
        );
        let path = xpl(
            &dir,
            &[
                "draft",
                "path",
                "shop",
                "sym:lib/jobrunner/runner.rb#Jobrunner.Runner.drain",
            ],
        );
        assert_eq!(path.code, 1);
        assert!(path.err.contains(
            "ruby: the index has no references for this language, so there is no call to draw; write the steps by hand from `xpl show lib/jobrunner/runner.rb`"
        ));
    }
}
