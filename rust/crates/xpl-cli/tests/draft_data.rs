//! Port of `packages/cli/test/draft-data.test.ts`. `xpl draft data <guide> [scope]`: what data the code keeps and
//! how its types relate, from the index. One data map (`boxText: "members"`): a table per type, a row per field,
//! arrows from a field to the type it holds. It starts at the most used type that links to another (or at a type
//! entry) and grows along the links.
//!
//! `index`, `new`, `apply` and `lint` are not ported yet: they run in the TypeScript CLI.

mod common;
mod draft_common;

use common::{copy_fixture, index_dir, is_match, xpl, Invocation};
use draft_common::*;
use serde_json::{json, Value};

struct Drafted {
    dir: String,
    out: String,
    r: Invocation,
    patch: Value,
}

impl Drafted {
    fn view(&self) -> &Value {
        &self.patch["views"][0]
    }
}

fn draft(fixture: &str, args: &[&str]) -> Drafted {
    let dir = copy_fixture(fixture);
    index_dir(&dir);
    ts_ok(&dir, &["new", "jobrunner"]);
    let out = out_file("xpl-data-out-");
    let r = xpl(
        &dir,
        &[&["draft", "data", "jobrunner"], args, &["-o", &out]].concat(),
    );
    assert_eq!(r.code, 0, "{}{}", r.err, r.out);
    let patch = read_patch(&out);
    Drafted { dir, out, r, patch }
}

/// A repository of `files` with a guide `guide`, drafted with `args`; the patch and the output.
fn draft_files(
    prefix: &str,
    files: &[(&str, &str)],
    guide: &str,
    args: &[&str],
) -> (Value, Invocation) {
    let dir = repo_with(prefix, files, guide);
    let out = out_file("xpl-data-out-");
    let r = xpl(
        &dir,
        &[&["draft", "data", guide], args, &["-o", &out]].concat(),
    );
    assert_eq!(r.code, 0, "{}{}", r.err, r.out);
    (read_patch(&out), r)
}

fn slice(list: &[String], from: usize, count: usize) -> Vec<String> {
    list.iter().skip(from).take(count).cloned().collect()
}

fn position(list: &[String], id: &str) -> usize {
    list.iter().position(|i| i == id).expect("an included id")
}

#[test]
fn maps_the_types_of_a_typescript_repo_from_the_one_that_holds_the_most_a_row_per_field_and_applies_as_it_is(
) {
    let d = draft("ts-jobrunner", &[]);
    let view = d.view();
    assert_eq!(
        json!([
            view["id"],
            view["boxText"],
            view["edgeKinds"],
            view["stubs"]
        ]),
        json!([
            "view:data",
            "members",
            ["references", "extends", "implements"],
            { "mode": "none" },
        ])
    );
    // Runner reaches the most types through its fields; then what a box holds, the most used first (Job before
    // WorkerPool), at most 6 boxes. Handler (a function type) holds no fields: no table, a note.
    assert_eq!(
        types(view),
        [
            "sym:src/runner.ts#Runner",
            "sym:src/queue.ts#Queue",
            "sym:src/queue.ts#Job",
            "sym:src/worker.ts#WorkerPool",
            "sym:src/worker.ts#Worker",
            "sym:src/bus.ts#EventBus",
        ]
    );
    // a table's rows follow it, in the order the code declares them
    let include = texts(&view["include"]);
    let pool = position(&include, "sym:src/worker.ts#WorkerPool");
    assert_eq!(
        slice(&include, pool, 3),
        [
            "sym:src/worker.ts#WorkerPool",
            "sym:src/worker.ts#WorkerPool.idle",
            "sym:src/worker.ts#WorkerPool.waiting",
        ]
    );
    assert_eq!(
        node(&d.patch, "sym:src/queue.ts#Queue")["summary"],
        "TODO: one plain sentence: what it holds and what for (class, 6 fields; holds `Job`; held by `Runner`)."
    );
    // field rows get no text to write: only the types have nodes
    assert_eq!(node_ids(&d.patch), types(view));
    // the tour: the first type, the next three as they joined (with the field that links them), the rest, then
    // where to go next with the types left off
    let steps = tour_steps(&d.patch);
    let focus: Vec<&Value> = steps.iter().map(|s| &s["focus"]).collect();
    assert_eq!(
        json!(focus),
        json!([
            ["sym:src/runner.ts#Runner"],
            ["sym:src/queue.ts#Queue"],
            ["sym:src/queue.ts#Job"],
            ["sym:src/worker.ts#WorkerPool"],
            ["sym:src/worker.ts#Worker", "sym:src/bus.ts#EventBus"],
            [],
        ])
    );
    assert_eq!(
        steps[2]["code"],
        json!([
            // the type down to its last row (its closing brace is left out), and the field of Queue that holds it
            { "file": "src/queue.ts", "symbol": "Job", "span": { "from": 0, "to": 10 }, "role": "definition" },
            { "file": "src/queue.ts", "symbol": "Queue.ready", "role": "usage" },
        ])
    );
    let last = text(&steps.last().expect("a step")["note"]);
    assert!(is_match(
        last,
        r"^### Where to go next\n\nTODO: the types left off the map .* Left off: Config, "
    ));
    // a cut list ends in "…", with no stop after it
    assert!(last.ends_with(", …"), "{last}");
    assert!(d.r.out.contains(
        "draft data for jobrunner: a data map of 6 types (a table each) with 27 field rows (a row needs no text),"
    ));
    assert!(d
        .r
        .out
        .contains("note: 5 more linked types left off the map (at most 6 boxes): "));
    assert!(d.r.out.contains(
        "note: Listener, Logger, Handler: no fields, so they are not on the map (a type alias holds fields only when it is an object type `{ ... }`)"
    ));
    assert!(!d.r.out.contains("Python"));

    let applied = common::xpl_ts(&d.dir, &["apply", "jobrunner", &d.out]);
    assert_eq!(applied.code, 0, "{}", applied.out);
    let lint = xpl_ts_json(&d.dir, &["lint", "jobrunner"]);
    let counts = lint.json["counts"].as_object().expect("counts");
    assert_eq!(counts.len(), 1);
    assert!(counts["todo-left"].is_number());
}

// the attributes `__init__` sets are fields, so the classes that keep the state are tables
#[test]
fn maps_a_python_repo_with_the_classes_whose_init_sets_their_fields_queue_holds_job_runner_holds_queue(
) {
    let d = draft("py-jobrunner", &[]);
    let view = d.view();
    assert_eq!(
        types(view),
        [
            "sym:jobrunner/runner.py#Runner",
            "sym:jobrunner/config.py#RunnerConfig",
            "sym:jobrunner/queue.py#Queue",
            "sym:jobrunner/queue.py#Job",
            "sym:jobrunner/worker.py#WorkerPool",
            "sym:jobrunner/worker.py#Worker",
        ]
    );
    // a table's rows follow it, in the order `__init__` sets them
    let include = texts(&view["include"]);
    let table = |ty: &str, rows: usize| slice(&include, position(&include, ty), rows + 1);
    assert_eq!(
        table("sym:jobrunner/queue.py#Queue", 6),
        [
            "sym:jobrunner/queue.py#Queue",
            "sym:jobrunner/queue.py#Queue.dead",
            "sym:jobrunner/queue.py#Queue.acked",
            "sym:jobrunner/queue.py#Queue._ready",
            "sym:jobrunner/queue.py#Queue._inflight",
            "sym:jobrunner/queue.py#Queue._max_pending",
            "sym:jobrunner/queue.py#Queue._next_id",
        ]
    );
    assert_eq!(
        table("sym:jobrunner/runner.py#Runner", 7),
        [
            "sym:jobrunner/runner.py#Runner",
            "sym:jobrunner/runner.py#Runner.stats",
            "sym:jobrunner/runner.py#Runner._queue",
            "sym:jobrunner/runner.py#Runner._pool",
            "sym:jobrunner/runner.py#Runner._config",
            "sym:jobrunner/runner.py#Runner._logger",
            "sym:jobrunner/runner.py#Runner._running",
            "sym:jobrunner/runner.py#Runner._task",
        ]
    );
    let notes: Vec<&str> = tour_steps(&d.patch)
        .iter()
        .map(|s| text(&s["note"]))
        .collect();
    assert!(notes.join("\n").contains("(Runner holds it in `_queue`)"));
    assert!(!d.r.out.contains("no fields the index knows"));
}

#[test]
fn keeps_to_a_python_file_given_as_the_scope() {
    let d = draft("py-jobrunner", &["file:jobrunner/config.py"]);
    let view = d.view();
    assert_eq!(view["id"], "view:config-data");
    assert_eq!(view["scope"]["root"], "file:jobrunner/config.py");
    let include = texts(&view["include"]);
    assert!(include
        .iter()
        .all(|id| id.starts_with("sym:jobrunner/config.py#")));
    // Config holds the four section types in its fields: each field is a row
    assert_eq!(
        types(view),
        [
            "sym:jobrunner/config.py#Config",
            "sym:jobrunner/config.py#RetryConfig",
            "sym:jobrunner/config.py#QueueConfig",
            "sym:jobrunner/config.py#WorkersConfig",
            "sym:jobrunner/config.py#MetricsConfig",
            "sym:jobrunner/config.py#RunnerConfig",
        ]
    );
    assert_eq!(
        slice(&include, 0, 5),
        [
            "sym:jobrunner/config.py#Config",
            "sym:jobrunner/config.py#Config.queue",
            "sym:jobrunner/config.py#Config.workers",
            "sym:jobrunner/config.py#Config.retry",
            "sym:jobrunner/config.py#Config.metrics",
        ]
    );
}

#[test]
fn starts_at_a_go_type_entry_takes_the_types_two_links_from_it_and_says_struct_and_why_an_interface_has_no_rows(
) {
    let d = draft("go-jobrunner", &["sym:internal/queue/queue.go#Queue"]);
    let view = d.view();
    assert_eq!(view["id"], "view:queue-data");
    assert_eq!(
        types(view),
        [
            "sym:internal/queue/queue.go#Queue",
            "sym:internal/queue/queue.go#Job",
            "sym:internal/queue/deadletter.go#DeadJob",
            "sym:internal/runner/runner.go#JobQueue",
            "sym:internal/runner/runner.go#Runner",
        ]
    );
    // an interface has no fields: its box has no rows, and the notes say why, in Go's words
    assert!(d.r.out.contains(
        "note: JobQueue: no fields the index knows, so its box has no rows (an interface has methods, not fields)"
    ));
    assert!(!d.r.out.contains("Python"));
    // a function type a box holds is named (Runner's `Logf`); those only types off the map hold are not
    assert!(d
        .r
        .out
        .contains("note: Logf: no fields, so it is not on the map"));
    assert!(!d.r.out.contains("Handler"));
    let summary = |id: &str| text(&node(&d.patch, id)["summary"]).to_string();
    assert!(is_match(
        &summary("sym:internal/queue/queue.go#Job"),
        r"\(struct, \d+ fields; "
    ));
    assert!(is_match(
        &summary("sym:internal/runner/runner.go#JobQueue"),
        r"^TODO: one plain sentence: what it promises \(its methods\) and what for \(interface; .*implemented by `Queue`"
    ));
}

// two types of one name are told apart by their package
#[test]
fn qualifies_a_go_type_name_that_another_type_the_draft_names_shares_in_its_label_and_the_hints() {
    let d = draft("go-jobrunner", &[]);
    assert_eq!(
        node(&d.patch, "sym:internal/runner/runner.go#Config")["label"],
        "runner.Config"
    );
    let runner = node(&d.patch, "sym:internal/runner/runner.go#Runner");
    assert!(text(&runner["summary"]).contains("`runner.Config`"));
    assert!(runner.get("label").is_none());
}

#[test]
fn gives_a_second_group_of_types_not_linked_to_the_first_its_own_boxes_a_step_and_says_so() {
    let models = [
        "export interface Job {",
        "  id: string;",
        "}",
        "export class Queue {",
        "  ready: Job[] = [];",
        "}",
        "export class Store {",
        "  queue: Queue = new Queue();",
        "}",
        "export interface Retry {",
        "  max: number;",
        "}",
        "export interface Config {",
        "  retry: Retry;",
        "}",
        "",
    ]
    .join("\n");
    let (patch, r) = draft_files(
        "xpl-data-groups-",
        &[("models.ts", &models)],
        "jobrunner",
        &[],
    );
    assert_eq!(
        types(&patch["views"][0]),
        [
            "sym:models.ts#Store",
            "sym:models.ts#Queue",
            "sym:models.ts#Job",
            "sym:models.ts#Config",
            "sym:models.ts#Retry",
        ]
    );
    let config = tour_steps(&patch)
        .iter()
        .find(|s| s["focus"][0] == "sym:models.ts#Config")
        .expect("a step on Config");
    assert!(text(&config["note"])
        .contains("(a separate group: no field or hierarchy links it to the types before it)"));
    assert!(!r.out.contains("left off"));
}

#[test]
fn object_type_aliases_are_tables_with_rows_linked_by_their_fields_ky_s_options_types() {
    let options = [
        "export type RetryOptions = {",
        "  limit?: number;",
        "};",
        "export type Hooks = {",
        "  beforeRequest?: BeforeRequestHook[];",
        "};",
        "export type BeforeRequestHook = (request: Request) => void;",
        "export type KyOptions = {",
        "  retry?: RetryOptions | number;",
        "  hooks?: Hooks;",
        "};",
        // ky's NormalizedOptions: a field typed as a member of another type does not hold that type
        "export type NormalizedOptions = {",
        "  limit: RetryOptions['limit'];",
        "  next: NonNullable<RetryOptions [ 'limit' ]>;",
        "};",
        "",
    ]
    .join("\n");
    let (patch, r) = draft_files("xpl-data-alias-", &[("options.ts", &options)], "ky", &[]);
    assert_eq!(
        types(&patch["views"][0]),
        [
            "sym:options.ts#KyOptions",
            "sym:options.ts#RetryOptions",
            "sym:options.ts#Hooks",
        ]
    );
    // NormalizedOptions links to nothing: it is not on the map
    assert!(r
        .out
        .contains("a data map of 3 types (a table each) with 4 field rows"));
    assert!(!r.out.contains("no fields the index knows"));
}

#[test]
fn type_x_base_extends_base_as_an_interface_does_base_gets_a_table_a_short_tour_is_not_padded() {
    let options = [
        "export type Base = {",
        "  timeout: number;",
        "};",
        "export type Options = Base & {",
        "  baseUrl: string;",
        "};",
        "",
    ]
    .join("\n");
    let (patch, r) = draft_files(
        "xpl-data-and-",
        &[("options.ts", &options)],
        "ky",
        &["sym:options.ts#Options"],
    );
    assert_eq!(
        types(&patch["views"][0]),
        ["sym:options.ts#Options", "sym:options.ts#Base"]
    );
    assert!(text(&node(&patch, "sym:options.ts#Options")["summary"])
        .contains("(type, 1 field; extends `Base`)"));
    assert!(is_match(
        &r.out,
        r"a tour of [1-4] steps? \(short is right for a small subject: do not pad it\)"
    ));
}

#[test]
fn a_field_of_a_type_s_own_type_draws_no_arrow_so_the_type_s_summary_todo_names_it() {
    let list_ts = [
        "export interface Item {",
        "  name: string;",
        "}",
        "",
        "export class Node {",
        "  item: Item;",
        "  next: Node | null;",
        "}",
        "",
    ]
    .join("\n");
    let (patch, _) = draft_files("xpl-data-self-", &[("list.ts", &list_ts)], "jobrunner", &[]);
    assert!(
        text(&node(&patch, "sym:list.ts#Node")["summary"]).contains("holds its own type in `next`")
    );
}

#[test]
fn refuses_an_entry_that_is_not_a_type_and_a_scope_with_no_linked_types() {
    let dir = copy_fixture("ts-jobrunner");
    index_dir(&dir);
    ts_ok(&dir, &["new", "jobrunner"]);
    let f = xpl(
        &dir,
        &[
            "draft",
            "data",
            "jobrunner",
            "sym:src/runner.ts#backoffDelay",
        ],
    );
    assert_eq!(f.code, 1);
    assert!(f.err.contains("is a function: a data map starts at a type"));
    let none = xpl(&dir, &["draft", "data", "jobrunner", "file:src/metrics.ts"]);
    assert_eq!(none.code, 1);
    assert!(none
        .err
        .contains("no type in file:src/metrics.ts holds another one in a field"));
}
