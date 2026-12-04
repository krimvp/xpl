//! Port of `packages/core/test/members.test.ts`: `GraphView.boxText: "members"`, a data-model view. A type
//! box draws its included fields as rows, each row names the type its declaration line gives, and arrows
//! start at the rows, not at the code inside the type's methods.

mod common;

use common::{
    explainer_with, file, graph_of, make_world, reference, sym, world_texts, World, WorldDecl,
};
use serde_json::{json, Value};
use xpl_core::{
    symbol_kind_word, DeriveOptions, ExplainerModel, FileLanguage, ReferenceKind, SymbolKind,
};

fn variable(id: &str, line: i64) -> common::SymbolDecl {
    sym(id, line, line).kind(SymbolKind::Variable)
}

fn type_ref(from: &str, to: &str, line: i64) -> common::RefDecl {
    reference(from, to, line).kind(ReferenceKind::TypeRef)
}

fn models() -> World {
    make_world(WorldDecl {
        files: vec![
            file("src/models.ts").text(
                &[
                    "export interface Job {",
                    "  id: string;",
                    "  attempts: number; // failed so far",
                    "}",
                    "export interface DeadJob {",
                    "  job: Job;",
                    "  error: string;",
                    "}",
                    "export class Queue {",
                    "  private readonly dead: DeadJob[] = [];",
                    "  push(job: Job): void {",
                    "    this.dead.length;",
                    "  }",
                    "}",
                ]
                .join("\n"),
            ),
            file("app/models.py").language(FileLanguage::Python).text(
                &[
                    "@dataclass",
                    "class Job:",
                    "    payload: dict[str, Any] = field(default_factory=dict)",
                    "    priority: int = 0  # higher first",
                    "    name = \"x\"",
                ]
                .join("\n"),
            ),
            file("queue/models.go").language(FileLanguage::Go).text(
                &[
                    "type Job struct {",
                    "\tReady    []*Job // waiting",
                    "\tTag      string `json:\"tag\"`",
                    "}",
                ]
                .join("\n"),
            ),
        ],
        symbols: vec![
            sym("src/models.ts#Job", 1, 4).kind(SymbolKind::Interface),
            variable("src/models.ts#Job.id", 2),
            variable("src/models.ts#Job.attempts", 3),
            sym("src/models.ts#DeadJob", 5, 8).kind(SymbolKind::Interface),
            variable("src/models.ts#DeadJob.job", 6),
            variable("src/models.ts#DeadJob.error", 7),
            sym("src/models.ts#Queue", 9, 14).kind(SymbolKind::Class),
            variable("src/models.ts#Queue.dead", 10),
            sym("src/models.ts#Queue.push", 11, 13).kind(SymbolKind::Method),
            sym("app/models.py#Job", 1, 5).kind(SymbolKind::Class),
            variable("app/models.py#Job.payload", 3),
            variable("app/models.py#Job.priority", 4),
            variable("app/models.py#Job.name", 5),
            sym("queue/models.go#Job", 1, 4).kind(SymbolKind::Class),
            variable("queue/models.go#Job.Ready", 2),
            variable("queue/models.go#Job.Tag", 3),
        ],
        refs: vec![
            type_ref("src/models.ts#DeadJob.job", "src/models.ts#Job", 6),
            type_ref("src/models.ts#Queue.dead", "src/models.ts#DeadJob", 10),
            // a use inside a method: behaviour, not data the type holds
            type_ref("src/models.ts#Queue.push", "src/models.ts#Job", 11),
        ],
        ..Default::default()
    })
}

const TS_INCLUDE: [&str; 8] = [
    "src/models.ts#Job",
    "src/models.ts#Job.id",
    "src/models.ts#Job.attempts",
    "src/models.ts#DeadJob",
    "src/models.ts#DeadJob.job",
    "src/models.ts#DeadJob.error",
    "src/models.ts#Queue",
    "src/models.ts#Queue.dead",
];

fn symbol_id(id: &str) -> String {
    format!("sym:{id}")
}

/// The graph of a view over a world, with the world's texts at hand.
fn graph_with_text(world: &World, view: &Value) -> Value {
    let explainer = explainer_with(json!({}));
    let texts = world_texts(world);
    graph_of(
        view,
        &ExplainerModel::new(&explainer, &world.model),
        &DeriveOptions {
            edge_kinds: None,
            text: Some(&texts),
        },
    )
}

/// TypeScript's `derive(include, boxText)`, the ids without their `sym:`.
fn derive(include: &[&str], box_text: Option<&str>) -> Value {
    let include: Vec<String> = include.iter().map(|id| symbol_id(id)).collect();
    let mut view = json!({
        "id": "view:data",
        "type": "graph",
        "title": "Data",
        "scope": { "root": "repo", "depth": 1 },
        "provenance": { "origin": "llm" },
        "include": include,
        "edgeKinds": ["references"],
        "stubs": { "mode": "none" },
    });
    if let Some(box_text) = box_text {
        view["boxText"] = json!(box_text);
    }
    graph_with_text(&models(), &view)
}

fn field(list: &Value, key: &str) -> Vec<Value> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|entry| entry.get(key).cloned().unwrap_or(Value::Null))
        .collect()
}

/// The part of an id after its `#`.
fn name(id: &Value) -> &str {
    id.as_str().unwrap().split('#').nth(1).unwrap()
}

// ─── boxText: "members" ─────────────────────────────────────────────────────────────────────────

#[test]
fn draws_arrows_from_the_field_rows_and_leaves_out_the_uses_inside_methods() {
    assert_eq!(
        field(&derive(&TS_INCLUDE, Some("members"))["edges"], "id"),
        [
            "edge:references:sym:src/models.ts#DeadJob.job->sym:src/models.ts#Job",
            "edge:references:sym:src/models.ts#Queue.dead->sym:src/models.ts#DeadJob",
        ]
    );
    // the same boxes on an ordinary map: the method's use of Job lifts to Queue
    assert!(
        field(&derive(&TS_INCLUDE, None)["edges"], "id").contains(&json!(
            "edge:references:sym:src/models.ts#Queue->sym:src/models.ts#Job"
        ))
    );
}

// "references ×1" on every arrow of a data map said nothing; the arrow means the row's field
// holds a value of the type it points at.
#[test]
fn names_an_arrow_from_a_row_holds_and_leaves_the_arrows_of_an_ordinary_map_as_they_are() {
    assert_eq!(
        field(&derive(&TS_INCLUDE, Some("members"))["edges"], "label"),
        ["holds", "holds"]
    );
    assert_eq!(
        field(&derive(&TS_INCLUDE, None)["edges"], "label"),
        [Value::Null, Value::Null, Value::Null]
    );
}

// folding a table (its rows left out) took its arrows away with its rows
#[test]
fn draws_a_folded_tables_arrows_from_the_table_still_named_holds_never_a_methods_uses() {
    let folded: Vec<&str> = TS_INCLUDE
        .iter()
        .copied()
        .filter(|id| !id.contains("DeadJob."))
        .collect();
    let seen: Vec<Value> = derive(&folded, Some("members"))["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| json!([e["id"], e["label"]]))
        .collect();
    assert_eq!(
        seen,
        [
            json!([
                "edge:references:sym:src/models.ts#DeadJob->sym:src/models.ts#Job",
                "holds"
            ]),
            json!([
                "edge:references:sym:src/models.ts#Queue.dead->sym:src/models.ts#DeadJob",
                "holds"
            ]),
        ]
    );
    // Queue folded too: its field's arrow stays, the use of Job inside push() does not join it
    let both: Vec<&str> = folded
        .iter()
        .copied()
        .filter(|id| !id.contains("Queue."))
        .collect();
    assert_eq!(
        field(&derive(&both, Some("members"))["edges"], "id"),
        [
            "edge:references:sym:src/models.ts#DeadJob->sym:src/models.ts#Job",
            "edge:references:sym:src/models.ts#Queue->sym:src/models.ts#DeadJob",
        ]
    );
}

#[test]
fn makes_each_type_with_rows_a_table_rows_in_code_order_each_with_the_type_its_line_names() {
    let graph = derive(&TS_INCLUDE, Some("members"));
    let nodes = graph["nodes"].as_array().unwrap();
    let tables: Vec<&Value> = nodes
        .iter()
        .filter(|n| n.get("rows") == Some(&json!(true)))
        .map(|n| &n["id"])
        .collect();
    assert_eq!(
        tables,
        [
            "sym:src/models.ts#DeadJob",
            "sym:src/models.ts#Job",
            "sym:src/models.ts#Queue"
        ]
    );
    let rows: Vec<Value> = nodes
        .iter()
        .filter(|n| n.get("parent").is_some())
        .map(|n| json!([n["id"], n["row"], n["memberType"]]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["sym:src/models.ts#DeadJob.error", 1, "string"]),
            json!(["sym:src/models.ts#DeadJob.job", 0, "Job"]),
            json!(["sym:src/models.ts#Job.attempts", 1, "number"]),
            json!(["sym:src/models.ts#Job.id", 0, "string"]),
            json!(["sym:src/models.ts#Queue.dead", 0, "DeadJob[]"]),
        ]
    );
    // an ordinary map has containers, not tables
    let plain = derive(&TS_INCLUDE, None);
    assert!(plain["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|n| n.get("rows").is_none() && n.get("row").is_none()));
}

#[test]
fn reads_the_type_of_a_python_and_a_go_field_and_none_from_a_plain_assignment() {
    let types = |include: &[&str]| -> Vec<Value> {
        derive(include, Some("members"))["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n.get("parent").is_some())
            .map(|n| json!([name(&n["id"]), n["memberType"]]))
            .collect()
    };
    assert_eq!(
        types(&[
            "app/models.py#Job",
            "app/models.py#Job.payload",
            "app/models.py#Job.priority",
            "app/models.py#Job.name",
        ]),
        [
            json!(["Job.name", null]),
            json!(["Job.payload", "dict[str, Any]"]),
            json!(["Job.priority", "int"]),
        ]
    );
    assert_eq!(
        types(&[
            "queue/models.go#Job",
            "queue/models.go#Job.Ready",
            "queue/models.go#Job.Tag"
        ]),
        [json!(["Job.Ready", "[]*Job"]), json!(["Job.Tag", "string"])]
    );
}

// a Go struct is indexed as "class"; the reader reads the language's own word on every box.
#[test]
fn gives_a_go_struct_the_word_struct_and_a_field_of_any_type_the_word_field() {
    let words = |include: &[&str]| -> Vec<Value> {
        derive(include, Some("members"))["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| json!([name(&n["id"]), n["kindWord"]]))
            .collect()
    };
    assert_eq!(
        words(&["queue/models.go#Job", "queue/models.go#Job.Ready"]),
        [json!(["Job", "struct"]), json!(["Job.Ready", "field"])]
    );
    // a TypeScript class keeps its word; its field and an interface's field are fields
    assert_eq!(
        words(&[
            "src/models.ts#Queue",
            "src/models.ts#Queue.dead",
            "src/models.ts#Job",
            "src/models.ts#Job.id",
        ]),
        [
            json!(["Job", null]),
            json!(["Job.id", "field"]),
            json!(["Queue", null]),
            json!(["Queue.dead", "field"]),
        ]
    );
}

// `type Options = { baseUrl: string }` gives its members as `variable` children of a `type`, as an interface does
#[test]
fn gives_a_field_of_an_object_type_alias_the_word_field_as_an_interface_field() {
    assert_eq!(
        symbol_kind_word(Some("typescript"), "variable", Some("type")),
        Some("field")
    );
    assert_eq!(
        symbol_kind_word(Some("typescript"), "variable", Some("interface")),
        Some("field")
    );
    assert_eq!(
        symbol_kind_word(Some("typescript"), "variable", Some("function")),
        None
    );
}

// ─── a row's long type ──────────────────────────────────────────────────────────────────────────

// the Text view and a row's name cut a long type ("Array<(worker: Worker) => v…"); only the drawing may
#[test]
fn a_rows_long_type_is_given_whole() {
    let world = make_world(WorldDecl {
        files: vec![file("src/pool.ts").text(
            &[
                "export class WorkerPool {",
                "  waiting: Array<(worker: Worker) => void> = [];",
                "}",
            ]
            .join("\n"),
        )],
        symbols: vec![
            sym("src/pool.ts#WorkerPool", 1, 3).kind(SymbolKind::Class),
            variable("src/pool.ts#WorkerPool.waiting", 2),
        ],
        ..Default::default()
    });
    let view = json!({
        "id": "view:pool",
        "type": "graph",
        "title": "Pool",
        "scope": { "root": "repo", "depth": 1 },
        "provenance": { "origin": "llm" },
        "include": ["sym:src/pool.ts#WorkerPool", "sym:src/pool.ts#WorkerPool.waiting"],
        "boxText": "members",
    });
    let graph = graph_with_text(&world, &view);
    let row = graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n.get("row").is_some())
        .unwrap();
    assert_eq!(row["memberType"], "Array<(worker: Worker) => void>");
}

// ─── a field whose type names a type only as a function's parameter or an indexed access ────────

// "WorkerPool.waiting holds Worker" for an array of callbacks that take a Worker: it holds functions
#[test]
fn draws_no_holds_arrow_for_it_a_field_that_holds_the_type_keeps_its_arrow() {
    let fields = [
        ("WorkerPool.idle", 3),
        ("WorkerPool.waiting", 4),
        ("Pool.notify", 7),
        ("PyPool.on_free", 10),
        ("Stats.id", 12),
        ("Stats.next", 13),
        ("Stats.all", 14),
    ];
    let world = make_world(WorldDecl {
        files: vec![file("src/pool.ts").text(
            &[
                "export class Worker {}",
                "export class WorkerPool {",
                "  idle: Worker[] = [];",
                "  waiting: Array<(worker: Worker) => void> = [];",
                "}",
                "type Pool struct {",
                "\tnotify func(w *Worker) error",
                "}",
                "class Pool:",
                "    on_free: Callable[[Worker], None]",
                // ky's NormalizedOptions: `baseUrl: Options['baseUrl']` holds a member's type, not an Options
                "export class Stats {",
                "  id: Worker['id'];",
                "  next: NonNullable<Worker [ \"next\" ]>;",
                "  all: Worker[];",
                "}",
            ]
            .join("\n"),
        )],
        symbols: vec![
            sym("src/pool.ts#Worker", 1, 1).kind(SymbolKind::Class),
            sym("src/pool.ts#WorkerPool", 2, 5).kind(SymbolKind::Class),
            variable("src/pool.ts#WorkerPool.idle", 3),
            variable("src/pool.ts#WorkerPool.waiting", 4),
            sym("src/pool.ts#Pool", 6, 8).kind(SymbolKind::Class),
            variable("src/pool.ts#Pool.notify", 7),
            sym("src/pool.ts#PyPool", 9, 10).kind(SymbolKind::Class),
            variable("src/pool.ts#PyPool.on_free", 10),
            sym("src/pool.ts#Stats", 11, 15).kind(SymbolKind::Class),
            variable("src/pool.ts#Stats.id", 12),
            variable("src/pool.ts#Stats.next", 13),
            variable("src/pool.ts#Stats.all", 14),
        ],
        refs: fields
            .iter()
            .map(|(from, line)| {
                type_ref(&format!("src/pool.ts#{from}"), "src/pool.ts#Worker", *line)
            })
            .collect(),
        ..Default::default()
    });
    let ids = [
        "Worker",
        "WorkerPool",
        "WorkerPool.idle",
        "WorkerPool.waiting",
        "Pool",
        "Pool.notify",
        "PyPool",
        "PyPool.on_free",
        "Stats",
        "Stats.id",
        "Stats.next",
        "Stats.all",
    ];
    let include: Vec<String> = ids
        .iter()
        .map(|id| format!("sym:src/pool.ts#{id}"))
        .collect();
    let view = json!({
        "id": "view:pool",
        "type": "graph",
        "title": "Pool",
        "scope": { "root": "repo", "depth": 1 },
        "provenance": { "origin": "llm" },
        "include": include,
        "edgeKinds": ["references"],
        "boxText": "members",
    });
    let graph = graph_with_text(&world, &view);
    assert_eq!(
        field(&graph["edges"], "id"),
        [
            "edge:references:sym:src/pool.ts#Stats.all->sym:src/pool.ts#Worker",
            "edge:references:sym:src/pool.ts#WorkerPool.idle->sym:src/pool.ts#Worker",
        ]
    );
}

// ─── the word on a top-level value's box ────────────────────────────────────────────────────────

// `export const applyCommand = {…}` was a "variable" on its box; the code says it is a constant
#[test]
fn is_constant_for_a_const_declaration_and_stays_variable_for_a_let() {
    let world = make_world(WorldDecl {
        files: vec![file("src/cmd.ts").text(
            &[
                "export const applyCommand = {",
                "};",
                "let count = 0;",
                "const LIMIT = 3;",
            ]
            .join("\n"),
        )],
        symbols: vec![
            sym("src/cmd.ts#applyCommand", 1, 2).kind(SymbolKind::Variable),
            variable("src/cmd.ts#count", 3),
            variable("src/cmd.ts#LIMIT", 4),
        ],
        ..Default::default()
    });
    let view = json!({
        "id": "view:cmd",
        "type": "graph",
        "title": "Commands",
        "scope": { "root": "repo", "depth": 1 },
        "provenance": { "origin": "llm" },
        "include": ["sym:src/cmd.ts#applyCommand", "sym:src/cmd.ts#count", "sym:src/cmd.ts#LIMIT"],
    });
    let graph = graph_with_text(&world, &view);
    let words: Vec<Value> = graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| json!([n["label"], n["kindWord"]]))
        .collect();
    assert_eq!(
        words,
        [
            json!(["LIMIT", "constant"]),
            json!(["applyCommand", "constant"]),
            json!(["count", null]),
        ]
    );
}
