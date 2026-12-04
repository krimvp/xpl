//! Port of `packages/cli/test/draft-states.test.ts`. `xpl draft states <guide> <type>`: the states of one status
//! type (a TypeScript enum or union of string literals, a Python `Enum`, a Go type with a `const` block), the places
//! that set and test each state, and a transition wherever one function tests a state and then sets another. One
//! flow view, a tour, TODOs to write.
//!
//! `index`, `new`, `apply`, `validate` and `lint` are not ported yet: they run in the TypeScript CLI.

mod common;
mod draft_common;

use common::{index_dir, make_temp_dir_named, write_file, xpl, xpl_json, xpl_ts};
use draft_common::*;
use regex::Regex;
use serde_json::{json, Value};

/// Draft, apply, validate and lint: a draft applies as it is and only its TODOs are left to write.
fn draft_states(dir: &str, entry: &str) -> (Value, Vec<String>) {
    index_dir(dir);
    ts_ok(dir, &["new", "s"]);
    let out = out_file("xpl-states-out-");
    let r = xpl_json(dir, &["draft", "states", "s", entry, "-o", &out]);
    assert_eq!(r.code, 0, "{}{}", r.err, r.out);
    let patch = read_patch(&out);
    let applied = xpl_ts(dir, &["apply", "s", &out]);
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    let valid = xpl_ts(dir, &["validate", "s"]);
    assert_eq!(valid.code, 0, "{}{}", valid.out, valid.err);
    let lint = xpl_ts_json(dir, &["lint", "s"]);
    let rules: Vec<&String> = lint.json["counts"]
        .as_object()
        .expect("counts")
        .keys()
        .collect();
    assert_eq!(rules, ["todo-left"]);
    (patch, notes_of(&r.json))
}

fn flow(patch: &Value) -> &Value {
    &patch["views"][0]
}

/// Each step as `id name -> next ids`: the name of its state (`Queued`) or transition (`Queued>Running`).
fn graph(patch: &Value) -> Vec<String> {
    let moved = Regex::new(r"\(now: (\S+) to (\S+)\)$").expect("a pattern");
    let state = Regex::new(r"\(now: (\S+)\)$").expect("a pattern");
    list(&flow(patch)["steps"])
        .iter()
        .map(|s| {
            let label = text(&s["label"]);
            let name = match moved.captures(label) {
                Some(m) => format!("{}>{}", &m[1], &m[2]),
                None => state
                    .captures(label)
                    .map_or("undefined".to_string(), |m| m[1].to_string()),
            };
            let next: Vec<&str> = list(&s["next"]).iter().map(|l| text(&l["step"])).collect();
            format!("{} {name} -> {}", text(&s["id"]), next.join(", "))
        })
        .collect()
}

fn step<'a>(patch: &'a Value, id: &str) -> &'a Value {
    by(&flow(patch)["steps"], "id", id)
}

const TS_JOB: &str = "import { Status } from \"./status\";

export class Job {
  status: Status = Status.Queued;

  start(): void {
    if (this.status !== Status.Queued) throw new Error(\"not queued\");
    this.status = Status.Running;
  }

  finish(ok: boolean): void {
    if (this.status === Status.Running) {
      this.status = ok ? Status.Done : Status.Failed;
    }
  }

  retry(): void {
    if (this.status === Status.Failed) {
      log(\"again\");
    } else {
      this.status = Status.Queued;
    }
  }
}

export function label(s: Status): string {
  switch (s) {
    case Status.Done:
      return \"ok\";
    default:
      return \"?\";
  }
}

function log(text: string): void {
  console.log(text, Status.Paused);
}
";

#[test]
fn maps_a_typescript_enum_one_stage_per_state_a_transition_where_a_function_tests_one_and_sets_another(
) {
    let dir = make_temp_dir_named("xpl-states-ts-");
    write_file(&dir, "package.json", "{ \"name\": \"jobs\" }\n");
    write_file(
        &dir,
        "src/status.ts",
        "export enum Status {\n  Queued = \"queued\",\n  Running = \"running\",\n  Done = \"done\",\n  Failed = \"failed\",\n  // Paused is for later\n  Paused = \"paused\",\n}\n",
    );
    write_file(&dir, "src/job.ts", TS_JOB);
    let (patch, notes) = draft_states(&dir, "sym:src/status.ts#Status");

    let view = flow(&patch);
    assert_eq!(
        json!([view["id"], view["type"], view["participants"]]),
        json!([
            "view:status-states",
            "flow",
            [
                "sym:src/status.ts#Status",
                "sym:src/job.ts#Job.start",
                "sym:src/job.ts#Job.finish"
            ],
        ])
    );
    // `retry` sets Queued in the else branch of a Failed test: not a transition from Failed
    assert_eq!(
        graph(&patch),
        [
            "status-states:1 Queued -> status-states:2",
            "status-states:2 Queued>Running -> status-states:3",
            "status-states:3 Running -> status-states:4, status-states:5",
            "status-states:4 Running>Done -> status-states:6",
            "status-states:5 Running>Failed -> status-states:7",
            "status-states:6 Done -> ",
            "status-states:7 Failed -> ",
            "status-states:8 Paused -> ",
        ]
    );
    assert_match_object(
        step(&patch, "status-states:2"),
        &json!({
            "from": "sym:src/job.ts#Job.start",
            "to": "sym:src/job.ts#Job.start",
            "anchors": [
                { "file": "src/job.ts", "symbol": "Job.start", "span": { "from": 1, "to": 1 }, "role": "usage" },
                { "file": "src/job.ts", "symbol": "Job.start", "span": { "from": 2, "to": 2 }, "role": "usage" },
            ],
        }),
    );
    assert_eq!(
        step(&patch, "status-states:1")["summary"],
        "TODO: what this state means, in one plain sentence (set in `Job.status` and `Job.retry`; tested in `Job.start`)."
    );
    assert_eq!(
        step(&patch, "status-states:1")["anchors"][0],
        json!({ "file": "src/status.ts", "symbol": "Status", "span": { "from": 1, "to": 1 }, "role": "definition" })
    );
    let focus: Vec<&Value> = tour_steps(&patch).iter().map(|s| &s["focus"]).collect();
    assert_eq!(
        json!(focus),
        json!([
            ["sym:src/status.ts#Status"],
            ["status-states:1"],
            ["status-states:3"],
            ["status-states:6"],
            ["status-states:7"],
            ["status-states:8"],
        ])
    );
    assert_eq!(
        notes,
        [
            "never set: `Paused`",
            "never tested: `Paused`",
            "Failed: no move out of it found; check `Job.retry` and add the moves the draft missed",
            "1 use is neither a set nor a test (an argument, a list): `xpl refs sym:src/status.ts#Status --in` lists them",
            "a transition is drafted only where one function tests a state and then sets another, matched in its text: check each in the code, and add the moves the draft missed",
            "the uses come from heuristic references: check each in the code",
        ]
    );
}

#[test]
fn maps_a_union_of_string_literals_through_the_fields_typed_with_it_not_comments_or_other_fields() {
    let dir = make_temp_dir_named("xpl-states-union-");
    write_file(&dir, "package.json", "{ \"name\": \"posts\" }\n");
    write_file(
        &dir,
        "src/post.ts",
        "export type Phase = \"draft\" | \"live\" | \"archived\";

export class Post {
  phase: Phase = \"draft\";
  title = \"live\";

  publish(): void {
    // later: this.phase = \"archived\";
    if (this.phase === \"draft\") this.phase = \"live\";
  }

  archive(): void {
    switch (this.phase) {
      case \"live\":
        this.phase = \"archived\";
        break;
    }
  }
}
",
    );
    let (patch, notes) = draft_states(&dir, "sym:src/post.ts#Phase");
    assert_eq!(
        graph(&patch),
        [
            "phase-states:1 draft -> phase-states:2",
            "phase-states:2 draft>live -> phase-states:3",
            "phase-states:3 live -> phase-states:4",
            "phase-states:4 live>archived -> phase-states:5",
            "phase-states:5 archived -> ",
        ]
    );
    assert_eq!(
        step(&patch, "phase-states:2")["anchors"],
        json!([{ "file": "src/post.ts", "symbol": "Post.publish", "span": { "from": 2, "to": 2 }, "role": "usage" }])
    );
    assert_eq!(
        step(&patch, "phase-states:3")["summary"],
        "TODO: what this state means, in one plain sentence (set in `Post.publish`; tested in `Post.archive`)."
    );
    // not the comment in `publish`
    assert_eq!(
        step(&patch, "phase-states:5")["summary"],
        "TODO: what this state means, in one plain sentence (set in `Post.archive`; no test found)."
    );
    assert_eq!(
        notes,
        [
            "never tested (no comparison in the code reads it, so it looks like an end state): `archived`",
            "a transition is drafted only where one function tests a state and then sets another, matched in its text: check each in the code, and add the moves the draft missed",
            "the uses come from heuristic references: check each in the code",
        ]
    );
}

#[test]
fn reads_react_state_and_refs_declared_with_the_union_the_setter_sets_the_value_and_current_are_tested(
) {
    let dir = make_temp_dir_named("xpl-states-react-");
    write_file(&dir, "package.json", "{ \"name\": \"ed\" }\n");
    write_file(
        &dir,
        "src/Editor.tsx",
        "import { useRef, useState } from \"react\";

type Mode = \"view\" | \"edit\";

export function Editor() {
  const [mode, setMode] = useState<Mode>(\"view\");
  const last = useRef<Mode>(\"view\");
  function open() {
    if (mode === \"view\") setMode(\"edit\");
  }
  function close() {
    if (last.current === \"edit\") {
      last.current = \"view\";
    }
  }
  return <button onClick={open}>{mode}</button>;
}
",
    );
    let (patch, _) = draft_states(&dir, "sym:src/Editor.tsx#Mode");
    assert_eq!(
        graph(&patch),
        [
            "mode-states:1 view -> mode-states:2",
            "mode-states:2 view>edit -> mode-states:3",
            "mode-states:3 edit -> mode-states:4",
            "mode-states:4 edit>view -> mode-states:1",
        ]
    );
    assert_eq!(
        flow(&patch)["participants"],
        json!([
            "sym:src/Editor.tsx#Mode",
            "sym:src/Editor.tsx#Editor.open",
            "sym:src/Editor.tsx#Editor.close",
        ])
    );
}

#[test]
fn maps_a_python_enum_a_guard_that_raises_reads_as_the_state_it_guards() {
    let dir = make_temp_dir_named("xpl-states-py-");
    write_file(
        &dir,
        "jobs.py",
        "from enum import Enum, auto


class State(Enum):
    \"\"\"Where a job is: State.DONE when it ran.\"\"\"

    QUEUED = \"queued\"
    RUNNING = auto()
    DONE = \"done\"
    FAILED = \"failed\"


class Job:
    def __init__(self):
        self.state = State.QUEUED

    def start(self):
        if self.state is not State.QUEUED:
            raise ValueError(\"not queued\")
        self.state = State.RUNNING

    def finish(self, ok):
        if self.state == State.RUNNING:
            self.state = State.DONE if ok else State.FAILED
        else:
            self.state = State.QUEUED
",
    );
    let (patch, notes) = draft_states(&dir, "sym:jobs.py#State");
    assert_eq!(
        graph(&patch),
        [
            "state-states:1 QUEUED -> state-states:2",
            "state-states:2 QUEUED>RUNNING -> state-states:3",
            "state-states:3 RUNNING -> state-states:4, state-states:5",
            "state-states:4 RUNNING>DONE -> state-states:6",
            "state-states:5 RUNNING>FAILED -> state-states:7",
            "state-states:6 DONE -> ",
            "state-states:7 FAILED -> ",
        ]
    );
    assert_eq!(
        step(&patch, "state-states:2")["anchors"],
        json!([
            { "file": "jobs.py", "symbol": "Job.start", "span": { "from": 1, "to": 1 }, "role": "usage" },
            { "file": "jobs.py", "symbol": "Job.start", "span": { "from": 3, "to": 3 }, "role": "usage" },
        ])
    );
    assert_eq!(
        step(&patch, "state-states:3")["anchors"][0],
        json!({ "file": "jobs.py", "symbol": "State.RUNNING", "role": "definition" })
    );
    assert_eq!(
        notes,
        [
            "never tested (no comparison in the code reads them, so they look like end states): `DONE` and `FAILED`",
            "a transition is drafted only where one function tests a state and then sets another, matched in its text: check each in the code, and add the moves the draft missed",
            "the uses come from heuristic references: check each in the code",
        ]
    );
}

// a negated guard fixes the state for the rest of its function, so the moves inside the if/elif/else
// after it count; a state the code tests but never leaves gets a note
#[test]
fn finds_the_moves_after_a_guard_that_raises_inside_an_if_elif_else_and_names_a_tested_state_with_no_move_out(
) {
    let dir = make_temp_dir_named("xpl-states-guard-");
    write_file(
        &dir,
        "status.py",
        "from enum import Enum


class JobStatus(Enum):
    WAITING = \"waiting\"
    RUNNING = \"running\"
    BACKING_OFF = \"backing_off\"
    DONE = \"done\"
    DEAD = \"dead\"


class Tracker:
    def __init__(self) -> None:
        self.status: JobStatus = JobStatus.WAITING

    def start(self) -> None:
        if self.status is JobStatus.WAITING:
            self.status = JobStatus.RUNNING

    def finish(self, ok: bool, retries_left: int) -> None:
        if self.status != JobStatus.RUNNING:
            raise ValueError(\"not running\")
        if ok:
            self.status = JobStatus.DONE
        elif retries_left > 0:
            self.status = JobStatus.BACKING_OFF
        else:
            self.status = JobStatus.DEAD

    def pause(self) -> None:
        if self.status is JobStatus.BACKING_OFF:
            return
        self.status = JobStatus.WAITING
",
    );
    let (patch, notes) = draft_states(&dir, "sym:status.py#JobStatus");
    let moves: Vec<String> = graph(&patch)
        .iter()
        .map(|line| line.split(' ').nth(1).unwrap_or_default().to_string())
        .filter(|name| name.contains('>'))
        .collect();
    assert_eq!(
        moves,
        [
            "WAITING>RUNNING",
            "RUNNING>BACKING_OFF",
            "RUNNING>DONE",
            "RUNNING>DEAD",
        ]
    );
    assert!(notes.contains(
        &"BACKING_OFF: no move out of it found; check `Tracker.pause` and add the moves the draft missed".to_string()
    ));
    assert!(notes.contains(
        &"never tested (no comparison in the code reads them, so they look like end states): `DONE` and `DEAD`".to_string()
    ));
}

#[test]
fn maps_a_go_type_with_a_const_block_of_its_values() {
    let dir = make_temp_dir_named("xpl-states-go-");
    write_file(&dir, "go.mod", "module jobs\n\ngo 1.22\n");
    write_file(
        &dir,
        "job.go",
        "package jobs

type Status int

const (
\tQueued Status = iota
\tRunning
\tDone
)

const Limit = 3

type Job struct {
\tStatus Status
}

func (j *Job) Start() {
\tswitch j.Status {
\tcase Queued:
\t\tj.Status = Running
\t}
}

func (j *Job) Finish() {
\tif j.Status == Running {
\t\tj.Status = Done
\t}
}
",
    );
    let (patch, _) = draft_states(&dir, "sym:job.go#Status");
    assert_eq!(
        graph(&patch),
        [
            "status-states:1 Queued -> status-states:2",
            "status-states:2 Queued>Running -> status-states:3",
            "status-states:3 Running -> status-states:4",
            "status-states:4 Running>Done -> status-states:5",
            "status-states:5 Done -> ",
        ]
    );
}

#[test]
fn refuses_an_entry_that_does_not_enumerate_states() {
    let dir = repo_with(
        "xpl-states-no-",
        &[
            ("package.json", "{ \"name\": \"jobs\" }\n"),
            (
                "src/status.ts",
                "export enum Status {\n  Queued = \"queued\",\n  Done = \"done\",\n}\n",
            ),
            ("src/job.ts", TS_JOB),
            (
                "src/kinds.ts",
                "export type Kind = \"a\" | Other;\nexport type Other = \"b\";\n",
            ),
            (
                "src/shape.ts",
                "export interface Shape {\n  name: string;\n}\n",
            ),
        ],
        "s",
    );
    let cls = xpl(&dir, &["draft", "states", "s", "sym:src/job.ts#Job"]);
    assert_eq!(
        (cls.code, cls.err.trim()),
        (
            1,
            "error: nothing to draft: sym:src/job.ts#Job (a class) does not enumerate states: the entry must be a TypeScript enum or union of string literals, a Python Enum class, or a Go type with a const block of its values. `xpl outline --kind enum,type` lists candidates. No status type? When the state is where the data sits (which list or table holds it), draft the data map (`xpl draft data`) and write the flow by hand."
        )
    );
    let union = xpl(&dir, &["draft", "states", "s", "sym:src/kinds.ts#Kind"]);
    assert_eq!(union.code, 1);
    assert!(union
        .err
        .contains("sym:src/kinds.ts#Kind (a type) does not enumerate states"));
    let shape = xpl(&dir, &["draft", "states", "s", "sym:src/shape.ts#Shape"]);
    assert!(shape
        .err
        .contains("sym:src/shape.ts#Shape (an interface) does not enumerate states"));
    assert!(shape
        .err
        .contains("`xpl outline --kind enum,type` lists candidates"));
    // a near name is offered only when the command takes its kind (not the interface Shape)
    let typo = xpl(&dir, &["draft", "states", "s", "sym:src/shape.ts#Shapes"]);
    assert_eq!(typo.code, 1);
    assert!(!typo.err.contains("Did you mean"));
    assert!(typo
        .err
        .contains("`xpl outline --kind enum,type` lists candidates."));
}

// a Python Enum is a class in the index, so `outline --kind enum` lists none: the hint says what works
#[test]
fn refuses_a_python_class_that_is_no_enum_with_a_hint_that_works_for_python_and_the_route_for_a_state_with_no_enum(
) {
    let dir = repo_with(
        "xpl-states-pyno-",
        &[(
            "jobs.py",
            "class Job:\n    def __init__(self):\n        self.ready = []\n",
        )],
        "s",
    );
    let r = xpl(&dir, &["draft", "states", "s", "sym:jobs.py#Job"]);
    assert_eq!(r.code, 1);
    assert!(r
        .err
        .contains("`xpl search \"(Enum)\"` finds the Enum classes."));
    assert!(r
        .err
        .contains("draft the data map (`xpl draft data`) and write the flow by hand"));
    assert!(!r.err.contains("outline --kind enum"));
}
