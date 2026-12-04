//! Port of `packages/cli/test/refs-interfaces.test.ts`.
//!
//! `xpl refs` sees through interfaces: `impl` lines under calls of interface methods.
//!
//! The indexes are built by the TypeScript CLI until `xpl index` is ported (`common::build_index`).

mod common;

use std::sync::LazyLock;

use common::{
    index_dir, indexed_copy, is_match, lines, make_temp_dir_named, write_file, xpl, xpl_json,
};
use serde_json::{json, Value};

const DISPATCH: &str = "sym:internal/runner/runner.go#Runner.Dispatch";
const QUEUE_REQUEUE: &str = "sym:internal/queue/queue.go#Queue.Requeue";

static GO: LazyLock<String> = LazyLock::new(|| indexed_copy("go-jobrunner"));

fn go() -> &'static str {
    GO.as_str()
}

fn position(lines: &[&str], needle: &str) -> usize {
    lines
        .iter()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no line with {needle}"))
}

fn count(text: &str, needle: &str) -> usize {
    lines(text).iter().filter(|l| l.contains(needle)).count()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

// ─── xpl refs --out: interfaces are transparent ─────────────────────────────────────────────────

#[test]
fn lists_the_implementations_under_a_call_of_an_interface_method() {
    let result = xpl(go(), &["refs", DISPATCH, "--kind", "call"]);
    assert_eq!(result.code, 0);
    let out = &result.out;
    let shown = lines(out);
    let at = position(
        &shown,
        "call  sym:internal/runner/runner.go#JobQueue.Requeue",
    );
    assert!(at > 0);
    assert!(shown[at].contains("(internal/runner/runner.go:112, heuristic)  +37"));
    assert_eq!(
        shown[at + 1],
        "    impl  sym:internal/queue/queue.go#Queue.Requeue  (internal/queue/queue.go:112-124, heuristic)"
    );
    // a method of the same type declared in another file of the package is found too
    assert!(out.contains(
        "    impl  sym:internal/queue/deadletter.go#Queue.DeadLetter  (internal/queue/deadletter.go:16-27, heuristic)"
    ));
    // plain calls have no impl lines
    let logf = position(&shown, "call  sym:internal/runner/runner.go#Runner.logf");
    assert!(!shown[logf + 1].contains("impl"));
}

#[test]
fn leaves_out_test_doubles_and_says_how_many_tests_lists_them() {
    let hidden = xpl(go(), &["refs", DISPATCH, "--kind", "call"]);
    assert!(!hidden.out.contains("recordingQueue"));
    assert!(hidden
        .out
        .contains("(3 implementations in test files left out: test doubles; --tests lists them)"));
    let shown = xpl(go(), &["refs", DISPATCH, "--kind", "call", "--tests"]);
    assert!(shown.out.contains(
        "    impl  sym:internal/runner/retry_test.go#recordingQueue.Requeue  (internal/runner/retry_test.go:53-56, heuristic)"
    ));
    assert!(!shown.out.contains("left out"));
    // production implementations come first, in file order
    let all = lines(&shown.out);
    let requeue = position(&all, "call  sym:internal/runner/runner.go#JobQueue.Requeue");
    assert!(all[requeue + 1].contains("queue.go#Queue.Requeue"));
    assert!(all[requeue + 2].contains("retry_test.go#recordingQueue.Requeue"));
}

#[test]
fn depth_expands_the_implementation_in_place_of_the_bodiless_declaration() {
    let result = xpl(go(), &["refs", DISPATCH, "--kind", "call", "--depth", "2"]);
    let shown = lines(&result.out);
    let at = position(&shown, "impl  sym:internal/queue/queue.go#Queue.Requeue");
    assert!(shown[at - 1].contains("call  sym:internal/runner/runner.go#JobQueue.Requeue"));
    // Queue.Requeue's own calls, one level below the impl line
    assert!(is_match(
        shown[at + 1],
        r"^ {6}call {2}sym:internal/queue/queue\.go#Queue\.release "
    ));
    // it costs no depth: a plain callee is expanded exactly as before
    assert!(result
        .out
        .contains("    call  sym:internal/bus/bus.go#Bus.Emit"));
}

#[test]
fn type_uses_of_an_interface_list_its_implementations_too() {
    let result = xpl(
        go(),
        &[
            "refs",
            "sym:internal/runner/runner.go#Runner",
            "--kind",
            "type-ref",
        ],
    );
    let shown = lines(&result.out);
    let at = position(&shown, "type-ref  sym:internal/runner/runner.go#JobQueue ");
    assert_eq!(
        shown[at + 1],
        "    impl  sym:internal/queue/queue.go#Queue  (internal/queue/queue.go:33-41, heuristic)"
    );
}

#[test]
fn json_carries_the_impl_entries_their_children_and_the_number_of_hidden_test_doubles() {
    let result = xpl_json(go(), &["refs", DISPATCH, "--kind", "call", "--depth", "2"]);
    let json = &result.json;
    let requeue = items(&json["out"])
        .iter()
        .find(|r| r["id"] == "sym:internal/runner/runner.go#JobQueue.Requeue")
        .expect("the call");
    assert_eq!(items(&requeue["children"]).len(), 1);
    let hop = &requeue["children"][0];
    assert_eq!(hop["kind"], "impl");
    assert_eq!(hop["id"], QUEUE_REQUEUE);
    assert_eq!(hop["from"], QUEUE_REQUEUE);
    assert_eq!(hop["to"], "sym:internal/runner/runner.go#JobQueue.Requeue");
    assert_eq!(hop["file"], "internal/queue/queue.go");
    assert_eq!(hop["site"], json!({ "startLine": 112, "endLine": 124 }));
    assert_eq!(hop["resolution"], "heuristic");
    assert!(!items(&hop["children"]).is_empty());
    assert_eq!(json["hiddenTestImplementations"], 3);
    assert_eq!(json["totals"]["out"], 15); // the hops are not references of the subject
    let with_tests = xpl_json(go(), &["refs", DISPATCH, "--kind", "call", "--tests"]);
    assert_eq!(with_tests.json["hiddenTestImplementations"], 0);
}

// ─── xpl refs --in: an implementation shows the callers of the interface method ─────────────────

#[test]
fn adds_the_interface_method_as_an_impl_line_with_its_callers_below() {
    let result = xpl(go(), &["refs", QUEUE_REQUEUE, "--in"]);
    assert_eq!(result.code, 0);
    assert!(result.out.contains("in (1, plus 1 via interface):"));
    let shown = lines(&result.out);
    let at = shown
        .iter()
        .position(|l| l.starts_with("  impl  "))
        .expect("an impl line");
    assert_eq!(
        shown[at],
        "  impl  sym:internal/runner/runner.go#JobQueue.Requeue  (internal/runner/runner.go:19, heuristic)  [the interface member it implements; its callers follow]"
    );
    assert_eq!(
        shown[at + 1],
        "    call  sym:internal/runner/runner.go#Runner.Dispatch  (internal/runner/runner.go:112, heuristic)  +37"
    );
    // the direct callers stay where they were
    assert!(shown[..at].join("\n").contains("recordingQueue.Requeue"));
}

#[test]
fn works_for_a_method_that_has_no_direct_callers_at_all() {
    let result = xpl(
        go(),
        &["refs", "sym:internal/queue/queue.go#Queue.Pop", "--in"],
    );
    let out = &result.out;
    assert!(out.contains("in (0, plus 1 via interface):"));
    assert!(out.contains("  impl  sym:internal/runner/runner.go#JobQueue.Pop"));
    assert!(out.contains("    call  sym:internal/runner/runner.go#Runner.Dispatch"));
    assert!(!out.contains("in: none"));
}

#[test]
fn show_refs_names_the_same_callers_not_none() {
    let result = xpl(
        go(),
        &["show", "sym:internal/queue/queue.go#Queue.Pop", "--refs"],
    );
    assert!(result
        .out
        .contains("incoming refs: none, plus 1 via interface\n"));
    assert!(is_match(
        &result.out,
        r"(?m)^ {2}call {2}sym:internal/runner/runner\.go#Runner\.Dispatch .* via sym:internal/runner/runner\.go#JobQueue\.Pop$"
    ));
}

#[test]
fn the_other_implementers_are_siblings_not_callers_they_stay_out_of_the_hops_list() {
    let result = xpl_json(go(), &["refs", QUEUE_REQUEUE, "--in"]);
    let hop = items(&result.json["in"])
        .iter()
        .find(|r| r["kind"] == "impl")
        .expect("the hop");
    let kinds: Vec<&Value> = items(&hop["children"]).iter().map(|c| &c["kind"]).collect();
    assert_eq!(kinds, ["call"]);
    assert_eq!(result.json["totals"]["in"], 1);
}

#[test]
fn leaves_everything_else_as_it_was() {
    // an interface method has no interface above it; a plain function neither
    let iface = xpl(
        go(),
        &[
            "refs",
            "sym:internal/runner/runner.go#JobQueue.Requeue",
            "--in",
        ],
    );
    assert!(!iface.out.contains("impl"));
    let plain = xpl(
        go(),
        &["refs", "sym:internal/runner/runner.go#backoffDelay", "--in"],
    );
    assert!(!plain.out.contains("impl"));
}

// ─── TypeScript: implements clauses ─────────────────────────────────────────────────────────────

/// `beforeAll`: an interface, its implementation, a user of it and a test double.
fn implements_repo() -> String {
    let dir = make_temp_dir_named("xpl-iface-");
    write_file(
        &dir,
        "src/store.ts",
        &[
            "export interface Store {",
            "  get(key: string): number;",
            "  put(key: string, value: number): void;",
            "}",
            "",
            "export class MemStore implements Store {",
            "  private data = new Map<string, number>();",
            "  get(key: string): number {",
            "    return this.data.get(key) ?? 0;",
            "  }",
            "  put(key: string, value: number): void {",
            "    this.data.set(key, value);",
            "  }",
            "}",
            "",
        ]
        .join("\n"),
    );
    write_file(
        &dir,
        "src/use.ts",
        &[
            "import type { Store } from \"./store.js\";",
            "",
            "export function use(store: Store): number {",
            "  store.put(\"a\", 1);",
            "  const a = store.get(\"a\");",
            "  const b = store.get(\"b\");",
            "  return a + b;",
            "}",
            "",
        ]
        .join("\n"),
    );
    write_file(
        &dir,
        "test/fake.test.ts",
        &[
            "import type { Store } from \"../src/store.js\";",
            "",
            "export class FakeStore implements Store {",
            "  get(key: string): number {",
            "    return 1;",
            "  }",
            "  put(key: string, value: number): void {}",
            "}",
            "",
        ]
        .join("\n"),
    );
    index_dir(&dir);
    dir
}

/// The tests of this group run in the order of the file in TypeScript, and the third adds a file and
/// indexes again. Here the first two share a directory and the third takes its own.
static IMPLEMENTS: LazyLock<String> = LazyLock::new(implements_repo);

#[test]
fn lists_implementations_once_later_calls_of_the_same_interface_method_say_expanded_above() {
    let result = xpl(
        IMPLEMENTS.as_str(),
        &["refs", "src/use.ts#use", "--kind", "call"],
    );
    assert_eq!(
        lines(&result.out),
        [
            "sym:src/use.ts#use (function) src/use.ts:3-8",
            "out (3):",
            "  call  sym:src/store.ts#Store.put  (src/use.ts:4, heuristic)  +1",
            "    impl  sym:src/store.ts#MemStore.put  (src/store.ts:11-13, heuristic)",
            "  call  sym:src/store.ts#Store.get  (src/use.ts:5, heuristic)  +2",
            "    impl  sym:src/store.ts#MemStore.get  (src/store.ts:8-10, heuristic)",
            "  call  sym:src/store.ts#Store.get  (src/use.ts:6, heuristic)  +3  (expanded above)",
            "(2 implementations in test files left out: test doubles; --tests lists them)",
        ]
    );
}

#[test]
fn in_from_a_class_member_and_the_json_note_for_the_repeated_call() {
    let dir = IMPLEMENTS.as_str();
    let result = xpl_json(
        dir,
        &["refs", "src/use.ts#use", "--kind", "call", "--tests"],
    );
    let gets: Vec<&Value> = items(&result.json["out"])
        .iter()
        .filter(|r| r["id"] == "sym:src/store.ts#Store.get")
        .collect();
    let ids: Vec<&Value> = items(&gets[0]["children"])
        .iter()
        .map(|c| &c["id"])
        .collect();
    assert_eq!(
        ids,
        [
            "sym:src/store.ts#MemStore.get",
            "sym:test/fake.test.ts#FakeStore.get"
        ]
    );
    assert_eq!(gets[1]["note"], "seen");
    assert!(gets[1].get("children").is_none());
    let inbound = xpl(dir, &["refs", "src/store.ts#MemStore.get", "--in"]);
    assert!(inbound.out.contains("in (0, plus 1 via interface):"));
    assert!(inbound
        .out
        .contains("    call  sym:src/use.ts#use  (src/use.ts:6, heuristic)  +3"));
}

#[test]
fn shows_the_test_doubles_when_the_call_itself_is_in_a_test_file() {
    let dir = implements_repo();
    write_file(
        &dir,
        "test/use.test.ts",
        &[
            "import type { Store } from \"../src/store.js\";",
            "",
            "export function readIt(store: Store): number {",
            "  return store.get(\"a\");",
            "}",
            "",
        ]
        .join("\n"),
    );
    index_dir(&dir);
    let result = xpl(&dir, &["refs", "test/use.test.ts#readIt", "--kind", "call"]);
    // no --tests: the caller is a test, so FakeStore is relevant
    assert!(result
        .out
        .contains("    impl  sym:test/fake.test.ts#FakeStore.get"));
    assert!(result
        .out
        .contains("    impl  sym:src/store.ts#MemStore.get"));
    assert!(!result.out.contains("left out"));
    // production code still does not see it
    let prod = xpl(&dir, &["refs", "src/use.ts#use", "--kind", "call"]);
    assert!(!prod.out.contains("FakeStore"));
}

#[test]
fn cuts_a_long_list_of_implementations_and_limit_0_lists_them_all() {
    let wide = make_temp_dir_named("xpl-iface-wide-");
    let impls: Vec<String> = (0..12).map(|i| format!("Impl{i:02}")).collect();
    write_file(
        &wide,
        "src/shape.ts",
        "export interface Shape {\n  area(): number;\n}\n",
    );
    let mut source = vec!["import type { Shape } from \"./shape.js\";".to_string()];
    for name in &impls {
        source.push(format!("export class {name} implements Shape {{"));
        source.push("  area(): number {".to_string());
        source.push("    return 1;".to_string());
        source.push("  }".to_string());
        source.push("}".to_string());
    }
    source.push(String::new());
    write_file(&wide, "src/impls.ts", &source.join("\n"));
    write_file(
        &wide,
        "src/main.ts",
        "import type { Shape } from \"./shape.js\";\nexport function total(s: Shape): number {\n  return s.area();\n}\n",
    );
    index_dir(&wide);
    let cut = xpl(&wide, &["refs", "src/main.ts#total", "--kind", "call"]);
    assert_eq!(count(&cut.out, "impl  "), 10);
    assert!(cut
        .out
        .contains("    ... 2 more implementations (--limit 0 lists them all)"));
    let all = xpl(
        &wide,
        &[
            "refs",
            "src/main.ts#total",
            "--kind",
            "call",
            "--limit",
            "0",
        ],
    );
    assert_eq!(count(&all.out, "impl  "), 12);
    assert!(!all.out.contains("more implementations"));
    let json = xpl_json(&wide, &["refs", "src/main.ts#total", "--kind", "call"]);
    assert_eq!(json.json["out"][0]["moreImpls"], 2);
}

// ─── languages without implements references are unaffected ─────────────────────────────────────

#[test]
fn python_fixture_no_impl_lines_the_test_subclasses_that_override_a_callee_are_counted_not_listed()
{
    let py = indexed_copy("py-jobrunner");
    let result = xpl(
        &py,
        &[
            "refs",
            "jobrunner/runner.py#Runner.dispatch",
            "--kind",
            "call",
        ],
    );
    assert!(!is_match(&result.out, r"(?m)^\s+(impl|override) "));
    assert!(!result.out.contains("implementations in test files"));
    assert!(is_match(
        &result.out,
        r"(?m)^\(\d+ overrides? in test files left out: test subclasses; --tests lists them\)$"
    ));
}
