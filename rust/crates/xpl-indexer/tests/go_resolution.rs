//! Port of `packages/indexer/test/go-resolution.test.ts`.
//!
//! End-to-end: Go sources -> facts -> heuristic resolver -> references. Every repository here is a small temp
//! directory built through `build_index`, so module resolution (`go.mod`), package scope (directory) and the
//! type facts of the pack are exercised together.

mod common;

use common::{index_files, src, Indexed};
use serde_json::json;

const GO_MOD: &str = "module example.com/app\n\ngo 1.22\n";

/// `from -> to (kind)` of every ref whose `from` starts with `prefix`, sorted.
fn refs_from(index: &Indexed, prefix: &str, kind: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = index
        .refs
        .iter()
        .filter(|r| r.from.starts_with(prefix) && kind.is_none_or(|k| r.kind.as_str() == k))
        .map(|r| {
            let name = &r.from[r.from.find('#').unwrap() + 1..];
            let name = if name.is_empty() { "(file)" } else { name };
            format!("{name} -> {} ({})", r.to, r.kind.as_str())
        })
        .collect();
    out.sort();
    out
}

const NONE: [&str; 0] = [];

// ─── same-directory files share a namespace ───

#[test]
fn functions_types_and_methods_of_the_other_files_of_the_package_resolve_other_directories_do_not()
{
    let index = index_files(&[
        (
            "pkg/a.go",
            src(&[
                "package pkg",
                "func A() {", // 2
                "\tB()",
                "\tvar t T",
                "\tt.M()",
                "\t_ = C{}",
                "\tt.Later()",
                "}",
            ]),
        ),
        (
            "pkg/b.go",
            src(&[
                "package pkg",
                "func B() {}",
                "type T struct{}",
                "func (t *T) M() {}",
                "type C struct{}",
            ]),
        ),
        ("pkg/c.go", src(&["package pkg", "func (t *T) Later() {}"])),
        ("other/d.go", src(&["package other", "func D() { B() }"])),
    ]);
    assert_eq!(
        refs_from(&index, "pkg/a.go#A", None),
        [
            "A -> pkg/b.go#B (call)",
            "A -> pkg/b.go#C (call)",
            "A -> pkg/b.go#T (type-ref)",
            "A -> pkg/b.go#T.M (call)",
            "A -> pkg/c.go#T.Later (call)",
        ]
    );
    assert_eq!(refs_from(&index, "other/d.go", None), NONE);
}

#[test]
fn the_receiver_of_a_method_declared_in_another_file_than_its_type_still_reaches_the_types_fields_and_methods(
) {
    let index = index_files(&[
        (
            "q/queue.go",
            src(&[
                "package q",
                "type Queue struct{ n int; peer *Queue }",
                "func (q *Queue) Len() int { return q.n }",
            ]),
        ),
        (
            "q/extra.go",
            src(&[
                "package q",
                "func (q *Queue) Bump() {", // 2
                "\tq.n++",
                "\tq.Len()",
                "\tq.peer.Len()",
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "q/extra.go#Queue.Bump", None),
        [
            "Queue.Bump -> q/queue.go#Queue (type-ref)",
            "Queue.Bump -> q/queue.go#Queue.Len (call)",
            "Queue.Bump -> q/queue.go#Queue.Len (call)",
            "Queue.Bump -> q/queue.go#Queue.n (write)",
            "Queue.Bump -> q/queue.go#Queue.peer (read)",
        ]
    );
}

// ─── package-qualified names through go.mod ───

fn package_files() -> Vec<(&'static str, String)> {
    vec![
        ("go.mod", GO_MOD.to_string()),
        (
            "internal/queue/queue.go",
            src(&[
                "// Package queue holds jobs.",
                "package queue",
                "type Job struct{ ID string }",
                "type Queue struct{ jobs []Job }",
                "func New() *Queue { return &Queue{} }",
                "func (q *Queue) Push(j Job) {}",
                "func Helper() {}",
                "var Default = New()",
            ]),
        ),
        (
            "internal/queue/deadletter.go",
            src(&["package queue", "func (q *Queue) Dead() int { return 0 }"]),
        ),
        (
            "cmd/app/main.go",
            src(&[
                "package main",
                "",
                "import (",
                "\t\"fmt\"",
                "\t\"example.com/app/internal/queue\"",
                ")",
                "",
                "func main() {", // 8
                "\tq := queue.New()",
                "\tq.Push(queue.Job{ID: \"a\"})",
                "\tq.Dead()",
                "\tvar j queue.Job",
                "\tqueue.Helper()",
                "\tfmt.Println(j)",
                "}",
            ]),
        ),
    ]
}

#[test]
fn calls_composite_literals_type_names_and_results_of_package_functions_resolve_through_the_import()
{
    let index = index_files(&package_files());
    assert_eq!(
        refs_from(&index, "cmd/app/main.go#main", None),
        [
            "main -> internal/queue/deadletter.go#Queue.Dead (call)",
            "main -> internal/queue/queue.go#Helper (call)",
            "main -> internal/queue/queue.go#Job (call)",
            "main -> internal/queue/queue.go#Job (type-ref)",
            "main -> internal/queue/queue.go#New (call)",
            "main -> internal/queue/queue.go#Queue.Push (call)",
        ]
    );
}

#[test]
fn an_import_is_a_reference_from_the_files_module_scope_to_the_packages_main_file() {
    let index = index_files(&package_files());
    assert_eq!(
        refs_from(&index, "cmd/app/main.go#", Some("import")),
        ["(file) -> internal/queue/queue.go# (import)"]
    );
    let r = index
        .refs
        .iter()
        .find(|r| r.kind.as_str() == "import")
        .unwrap();
    assert_eq!(
        common::to_json(&r.site),
        json!({ "startLine": 5, "startCol": 2, "endLine": 5, "endCol": 33 })
    );
    assert_eq!(r.resolution.as_str(), "heuristic");
}

#[test]
fn aliased_blank_and_dot_imports_are_bindings_too_a_dot_import_makes_the_names_visible_unqualified()
{
    let mut files = package_files();
    files.push((
        "cmd/alias/main.go",
        src(&[
            "package main",
            "import (",
            "\tq \"example.com/app/internal/queue\"",
            "\t_ \"example.com/app/internal/queue\"",
            "\t. \"example.com/app/internal/queue\"",
            ")",
            "func main() {",
            "\tq.Helper()",
            "\tNew()",
            "\tvar x Queue",
            "\t_ = x",
            "}",
        ]),
    ));
    let index = index_files(&files);
    let refs = refs_from(&index, "cmd/alias/main.go#", None);
    // through the alias
    assert!(refs.contains(&"main -> internal/queue/queue.go#Helper (call)".to_string()));
    // through the dot import
    assert!(refs.contains(&"main -> internal/queue/queue.go#New (call)".to_string()));
    assert!(refs.contains(&"main -> internal/queue/queue.go#Queue (type-ref)".to_string()));
    // three specs, one package: the import refs of the same target at different sites
    assert_eq!(refs.iter().filter(|r| r.ends_with("(import)")).count(), 3);
}

#[test]
fn the_standard_library_and_external_modules_produce_no_references() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "a.go",
            src(&[
                "package main",
                "import (\n\t\"fmt\"\n\t\"strings\"\n\t\"github.com/other/lib\"\n)",
                "func main() {",
                "\tfmt.Println(strings.ToUpper(\"x\"))",
                "\tlib.Do()",
                "\tvar b strings.Builder",
                "\t_ = b",
                "}",
            ]),
        ),
    ]);
    assert!(index.refs.is_empty(), "{:?}", index.ref_triples(None));
}

#[test]
fn without_a_go_mod_packages_in_other_directories_are_unknown_but_the_same_directory_still_works() {
    let index = index_files(&[
        (
            "a/a.go",
            src(&[
                "package a",
                "import \"example.com/app/b\"",
                "func F() { b.G(); H() }",
                "func H() {}",
            ]),
        ),
        ("b/b.go", src(&["package b", "func G() {}"])),
    ]);
    assert_eq!(
        refs_from(&index, "a/a.go#F", None),
        ["F -> a/a.go#H (call)"]
    );
}

#[test]
fn a_directory_called_v1_is_package_v1_a_major_version_suffix_belongs_to_the_previous_element() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "api/v1/types.go",
            src(&[
                "package v1",
                "type Pod struct{}",
                "func NewPod() *Pod { return nil }",
            ]),
        ),
        (
            "svc/svc.go",
            src(&[
                "package svc",
                "import \"example.com/app/api/v1\"",
                "func F() {",
                "\t_ = v1.Pod{}",
                "\tv1.NewPod()",
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "svc/svc.go#F", None),
        [
            "F -> api/v1/types.go#NewPod (call)",
            "F -> api/v1/types.go#Pod (call)",
        ]
    );
}

// ─── receivers, fields and locals ───

#[test]
fn r_field_m_through_struct_field_types_including_interface_typed_fields_function_typed_fields_are_called_too(
) {
    let index = index_files(&[(
        "runner.go",
        src(&[
            "package runner",
            "type Job struct{}",
            "func (j *Job) Do() {}",
            "type JobQueue interface {",
            "\tPop() (*Job, error)",
            "\tAck(j *Job) error",
            "}",
            "type Runner struct {",
            "\tqueue JobQueue",
            "\tlogf  func(string)",
            "}",
            "func (r *Runner) helper() {}",
            "func (r *Runner) Run() {", // 13
            "\tjob, err := r.queue.Pop()",
            "\tr.queue.Ack(job)",
            "\tr.helper()",
            "\tr.logf(\"x\")",
            "\tjob.Do()",
            "\t_ = err",
            "}",
        ]),
    )]);
    assert_eq!(
        refs_from(&index, "runner.go#Runner.Run", Some("call")),
        [
            "Runner.Run -> runner.go#Job.Do (call)",
            "Runner.Run -> runner.go#JobQueue.Ack (call)",
            "Runner.Run -> runner.go#JobQueue.Pop (call)",
            "Runner.Run -> runner.go#Runner.helper (call)",
            "Runner.Run -> runner.go#Runner.logf (call)",
        ]
    );
}

#[test]
fn locals_typed_by_assignment_results_var_composite_literals_new_conversions_assertions_and_aliases(
) {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "w/w.go",
            src(&[
                "package w",
                "type Worker struct{}",
                "func (w *Worker) Run() {}",
                "func New(id string) (*Worker, error) { return &Worker{}, nil }",
            ]),
        ),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/w\"",
                "type Holder struct{ worker *w.Worker }",
                "func local() *w.Worker { return nil }",
                "func (h *Holder) Use(any interface{}) {", // 5
                "\ta, err := w.New(\"a\")",                // 6
                "\ta.Run()",
                "\t_ = err",
                "\tb := local()",
                "\tb.Run()",
                "\tvar c *w.Worker",
                "\tc.Run()",
                "\td := &w.Worker{}",
                "\td.Run()",
                "\te := w.Worker{}",
                "\te.Run()",
                "\tf := new(w.Worker)",
                "\tf.Run()",
                "\tg := (*w.Worker)(nil)",
                "\tg.Run()",
                "\ti := any.(*w.Worker)",
                "\ti.Run()",
                "\tj := h.worker",
                "\tj.Run()",
                "\tk := j",
                "\tk.Run()",
                "}",
            ]),
        ),
    ]);
    let runs: Vec<i64> = index
        .refs
        .iter()
        .filter(|r| r.to == "w/w.go#Worker.Run" && r.kind.as_str() == "call")
        .map(|r| r.site.start_line)
        .collect();
    // every one of the ten `x.Run()` lines resolves
    assert_eq!(runs, [7, 10, 12, 14, 16, 18, 20, 22, 24, 26]);
}

#[test]
fn switch_v_x_type_in_a_single_type_clause_v_has_that_type_in_others_it_is_unknown() {
    let index = index_files(&[(
        "a.go",
        src(&[
            "package p",
            "type A struct{}",
            "func (A) Go() {}",
            "type B struct{}",
            "func (B) Go() {}",
            "func f(x any) {", // 6
            "\tswitch v := x.(type) {",
            "\tcase *A:",
            "\t\tv.Go()", // 9
            "\tcase B:",
            "\t\tv.Go()", // 11
            "\tcase A, B:",
            "\t\tv.Go()", // 13 (no single type)
            "\t}",
            "\tif b, ok := x.(B); ok {",
            "\t\tb.Go()", // 16
            "\t}",
            "}",
        ]),
    )]);
    let calls: Vec<String> = index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "call")
        .map(|r| {
            format!(
                "{} -> {}",
                r.site.start_line,
                r.to.split('#').nth(1).unwrap()
            )
        })
        .collect();
    assert_eq!(calls, ["9 -> A.Go", "11 -> B.Go", "16 -> B.Go"]);
}

#[test]
fn method_expressions_and_calls_through_results() {
    let index = index_files(&[(
        "a.go",
        src(&[
            "package p",
            "type T struct{}",
            "func (t *T) M() {}",
            "func New() *T { return nil }",
            "func f(t *T) {", // 5
            "\t(*T).M(t)",
            "\tNew().M()",
            "\tT{}.M()",
            "}",
        ]),
    )]);
    assert_eq!(
        refs_from(&index, "a.go#f", Some("call")),
        [
            "f -> a.go#New (call)",
            "f -> a.go#T (call)",
            "f -> a.go#T.M (call)",
            "f -> a.go#T.M (call)",
            "f -> a.go#T.M (call)",
        ]
    );
}

// ─── embedding ───

#[test]
fn an_embedded_field_is_an_extends_ref_and_its_methods_are_promoted() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "q/q.go",
            src(&[
                "package q",
                "type Queue struct{ n int }",
                "func (q *Queue) Push() {}",
                "func (q *Queue) Pop() {}",
            ]),
        ),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/q\"",
                "type Recording struct {", // 3
                "\t*q.Queue",
                "\tcalls []string",
                "}",
                "func NewRecording() *Recording { return &Recording{Queue: &q.Queue{}} }",
                "func (r *Recording) Pop() {", // 7
                "\tr.Queue.Pop()",             // 8: the embedded field by name
                "\tr.Push()",                  // 9: promoted
                "}",
                "func use() {", // 11
                "\tr := NewRecording()",
                "\tr.Push()", // 13: promoted through the embedded pointer
                "\tr.Pop()",  // 14: the override
                "}",
            ]),
        ),
    ]);
    assert!(index.has_ref("app/app.go#Recording", "q/q.go#Queue", Some("extends")));
    assert_eq!(
        refs_from(&index, "app/app.go#Recording.Pop", Some("call")),
        [
            "Recording.Pop -> q/q.go#Queue.Pop (call)", // r.Queue.Pop()
            "Recording.Pop -> q/q.go#Queue.Push (call)", // r.Push(), promoted
        ]
    );
    assert_eq!(
        refs_from(&index, "app/app.go#use", Some("call")),
        [
            "use -> app/app.go#NewRecording (call)",
            "use -> app/app.go#Recording.Pop (call)",
            "use -> q/q.go#Queue.Push (call)",
        ]
    );
}

#[test]
fn embedded_interfaces_their_methods_are_found_through_the_embedding_interface() {
    let index = index_files(&[(
        "a.go",
        src(&[
            "package p",
            "type Reader interface{ Read() }",
            "type ReadCloser interface {",
            "\tReader",
            "\tClose()",
            "}",
            "func f(rc ReadCloser) {", // 7
            "\trc.Read()",
            "\trc.Close()",
            "}",
        ]),
    )]);
    assert!(index.has_ref("a.go#ReadCloser", "a.go#Reader", Some("extends")));
    assert_eq!(
        refs_from(&index, "a.go#f", Some("call")),
        [
            "f -> a.go#ReadCloser.Close (call)",
            "f -> a.go#Reader.Read (call)",
        ]
    );
}

// ─── shadowing ───

#[test]
fn a_parameter_named_like_the_package_it_is_typed_by_the_type_resolves_to_the_package_the_calls_to_the_parameter(
) {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "queue/queue.go",
            src(&[
                "package queue",
                "type Queue struct{}",
                "func (q *Queue) Push() {}",
                "func Reset() {}",
            ]),
        ),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/queue\"",
                "func Use(queue *queue.Queue) {", // 3
                "\tqueue.Push()",
                "}",
                "func Other() {",
                "\tqueue.Reset()",
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "app/app.go#Use", None),
        [
            "Use -> queue/queue.go#Queue (type-ref)",
            "Use -> queue/queue.go#Queue.Push (call)",
        ]
    );
    // elsewhere in the file the name is the package again
    assert_eq!(
        refs_from(&index, "app/app.go#Other", None),
        ["Other -> queue/queue.go#Reset (call)"]
    );
}

#[test]
fn a_local_that_hides_an_import_is_not_the_package_not_even_by_name() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        ("queue/queue.go", src(&["package queue", "func Reset() {}"])),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/queue\"",
                "func f(get func() int) {", // 3
                "\tqueue := get()",
                "\tqueue.Reset()", // the local's method, not queue.Reset
                "}",
            ]),
        ),
    ]);
    assert_eq!(refs_from(&index, "app/app.go#f", Some("call")), NONE);
}

#[test]
fn a_closure_parameter_that_hides_the_receiver_is_not_the_receiver() {
    let index = index_files(&[(
        "a.go",
        src(&[
            "package p",
            "type App struct{}",
            "func (a *App) own() {}",
            "type Other struct{}",
            "func (o *Other) own() {}",
            "func (a *App) Run() {", // 6
            "\ta.own()",
            "\tf := func(a *Other) { a.own() }",
            "\tf(nil)",
            "\ta.own()",
            "}",
        ]),
    )]);
    let owns: Vec<String> = index
        .refs
        .iter()
        .filter(|r| r.from == "a.go#App.Run" && r.kind.as_str() == "call")
        .map(|r| format!("{}: {}", r.site.start_line, r.to.split('#').nth(1).unwrap()))
        .collect();
    assert_eq!(owns, ["7: App.own", "8: Other.own", "10: App.own"]);
}

#[test]
fn assignments_to_and_calls_of_locals_are_not_references_to_same_named_package_level_symbols() {
    let index = index_files(&[(
        "a.go",
        src(&[
            "package p",
            "var counter int",
            "func run() {}",
            "func f() {",     // 4
            "\tcounter = 1",  // a package variable
            "\tcounter := 2", // 6: a new local
            "\tcounter = 3",  // the local
            "\trun := func() {}",
            "\trun()", // the local
            "\t_ = counter",
            "}",
            "func g() {",
            "\tcounter++",
            "\trun()",
            "}",
        ]),
    )]);
    assert_eq!(
        refs_from(&index, "a.go#f", None),
        ["f -> a.go#counter (write)"]
    );
    assert_eq!(
        refs_from(&index, "a.go#g", None),
        ["g -> a.go#counter (write)", "g -> a.go#run (call)"]
    );
}

// ─── writes ───

#[test]
fn fields_of_the_receiver_of_locals_and_of_other_packages_values_package_variables_across_files() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "s/s.go",
            src(&["package s", "type Stats struct{ N int }", "var Total int"]),
        ),
        (
            "s/more.go",
            src(&["package s", "func Add() { Total += 1 }"]),
        ),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/s\"",
                "type App struct{ count int; stats s.Stats }",
                "func (a *App) Inc(st *s.Stats) {", // 4
                "\ta.count++",
                "\ta.stats.N = 1",
                "\tst.N = 2",
                "\ts.Total = 3",
                "\tvar local s.Stats",
                "\tlocal.N = 4",
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "app/app.go#App.Inc", Some("write")),
        [
            "App.Inc -> app/app.go#App.count (write)",
            "App.Inc -> s/s.go#Stats.N (write)",
            "App.Inc -> s/s.go#Stats.N (write)",
            "App.Inc -> s/s.go#Stats.N (write)",
            "App.Inc -> s/s.go#Total (write)",
        ]
    );
    assert_eq!(
        refs_from(&index, "s/more.go#Add", Some("write")),
        ["Add -> s/s.go#Total (write)"]
    );
}

// ─── generics ───

#[test]
fn generic_types_receivers_and_instantiated_calls() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "q/q.go",
            src(&[
                "package q",
                "type Queue[T any] struct{ items []T }",
                "func New[T any]() *Queue[T] { return &Queue[T]{} }",
                "func (q *Queue[T]) Push(x T) { q.items = append(q.items, x) }",
                "func Map[A, B any](xs []A, f func(A) B) []B { return nil }",
            ]),
        ),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/q\"",
                "func F() {",
                "\tqueue := q.New[int]()",
                "\tqueue.Push(1)",
                "\tq.Map[int, string](nil, nil)",
                "\tvar typed *q.Queue[string]",
                "\ttyped.Push(\"a\")",
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "app/app.go#F", None),
        [
            "F -> q/q.go#Map (call)",
            "F -> q/q.go#New (call)",
            "F -> q/q.go#Queue (type-ref)",
            "F -> q/q.go#Queue.Push (call)",
            "F -> q/q.go#Queue.Push (call)",
        ]
    );
    // T is a type parameter, not a type of the repository (even if the package had a type T)
    let with_t = index_files(&[(
        "a.go",
        src(&["package p", "type T struct{}", "func Use[T any](x T) {}"]),
    )]);
    assert_eq!(refs_from(&with_t, "a.go#Use", None), NONE);
}

// ─── test files ───

#[test]
fn an_in_package_test_file_sees_the_packages_symbols_importers_do_not_see_test_only_symbols() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        ("p/p.go", src(&["package p", "func Do() int { return 1 }"])),
        (
            "p/p_test.go",
            src(&[
                "package p",
                "func Helper() {}",
                "func TestDo() { Do(); Helper() }",
            ]),
        ),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/p\"",
                "func F() { p.Do(); p.Helper() }",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "p/p_test.go#TestDo", None),
        [
            "TestDo -> p/p.go#Do (call)",
            "TestDo -> p/p_test.go#Helper (call)",
        ]
    );
    assert_eq!(
        refs_from(&index, "app/app.go#F", None),
        ["F -> p/p.go#Do (call)"]
    );
}

#[test]
fn an_external_test_package_sees_the_package_under_test_tests_included() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        ("p/p.go", src(&["package p", "func Do() int { return 1 }"])),
        (
            "p/export_test.go",
            src(&["package p", "func Internal() int { return 2 }"]),
        ),
        (
            "p/p_ext_test.go",
            src(&[
                "package p_test",
                "import \"example.com/app/p\"",
                "func TestExt() { p.Do(); p.Internal() }",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "p/p_ext_test.go#TestExt", None),
        [
            "TestExt -> p/export_test.go#Internal (call)",
            "TestExt -> p/p.go#Do (call)",
        ]
    );
}

// ─── properties of the references ───

#[test]
fn are_heuristic_self_references_only_for_recursion_and_their_sites_lie_inside_the_file() {
    let index = index_files(&[(
        "a.go",
        src(&[
            "package p",
            "type T struct{ n int }",
            "func (t *T) Rec() { t.Rec(); t.n++ }",
            "func F() { F(); G() }",
            "func G() {}",
        ]),
    )]);
    assert!(!index.refs.is_empty());
    for r in &index.refs {
        assert_eq!(r.resolution.as_str(), "heuristic");
        if r.from == r.to {
            assert_eq!(r.kind.as_str(), "call");
        }
        assert!(r.site.start_line >= 1);
        assert!(r.site.end_line <= 5);
    }
    // recursion is a call of the symbol from inside itself (a receiver method too: chi's xn.findRoute)
    assert!(index.has_ref("a.go#F", "a.go#F", Some("call")));
    assert!(index.has_ref("a.go#T.Rec", "a.go#T.Rec", Some("call")));
    assert!(!index.has_ref("a.go#T.Rec", "a.go#T.Rec", Some("read")));
    assert!(index.has_ref("a.go#F", "a.go#G", Some("call")));
}

#[test]
fn index_languages_report_heuristic_references_for_go() {
    let index = index_files(&[("a.go", "package p\nfunc F() {}\n")]);
    let go = &common::to_json(&index.languages)["go"];
    assert_eq!(go["files"], json!(1));
    assert_eq!(go["symbols"], json!(1));
    assert_eq!(go["refs"], json!("heuristic"));
    assert!(index.tool.contains("tree-sitter-go@"), "{}", index.tool);
}

// ─── files of other builds ───

#[test]
fn a_name_declared_in_several_files_of_a_package_resolves_to_the_file_of_a_default_build() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        // sorted first, but only built with a custom tag, for another system or for another architecture
        (
            "lab/a_dedupe.go",
            src(&[
                "//go:build dedupelabels",
                "",
                "package lab",
                "func Get() int { return 1 }",
            ]),
        ),
        (
            "lab/b_js.go",
            src(&["package lab", "func Map() int { return 1 }"]),
        ),
        (
            "lab/c_windows_arm64.go",
            src(&["package lab", "func Arch() int { return 1 }"]),
        ),
        (
            "lab/d_default.go",
            src(&[
                "//go:build !dedupelabels && (linux || darwin) && go1.21",
                "",
                "package lab",
                "func Get() int { return 2 }",
            ]),
        ),
        (
            "lab/e_linux_amd64.go",
            src(&[
                "package lab",
                "func Map() int { return 2 }",
                "func Arch() int { return 2 }",
            ]),
        ),
        (
            "lab/use.go",
            src(&[
                "package lab",
                "func Use() int { return Get() + Map() + Arch() }",
            ]),
        ),
        (
            "app/main.go",
            src(&[
                "package app",
                "import \"example.com/app/lab\"",
                "func Main() int { return lab.Get() }",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "lab/use.go#", Some("call")),
        [
            "Use -> lab/d_default.go#Get (call)",
            "Use -> lab/e_linux_amd64.go#Arch (call)",
            "Use -> lab/e_linux_amd64.go#Map (call)",
        ]
    );
    assert_eq!(
        refs_from(&index, "app/main.go#", Some("call")),
        ["Main -> lab/d_default.go#Get (call)"]
    );
}

// ─── the last-resort guess by receiver name ───

#[test]
fn prefers_a_type_of_the_files_own_package_to_one_of_a_package_it_imports() {
    let index = index_files(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "root/body.go",
            src(&["package root", "type Body interface { Content() int }"]),
        ),
        (
            "syn/body.go",
            src(&[
                "package syn",
                "type Body struct{}",
                "func (b *Body) Content() int { return 1 }",
            ]),
        ),
        (
            "syn/use.go",
            src(&[
                "package syn",
                "import \"example.com/app/root\"",
                "var _ root.Body",
                "func Use(x any) int { body := x.(interface{ Content() int }); return body.Content() }",
            ]),
        ),
    ]);
    assert_eq!(
        refs_from(&index, "syn/use.go#Use", Some("call")),
        ["Use -> syn/body.go#Body.Content (call)"]
    );
}
