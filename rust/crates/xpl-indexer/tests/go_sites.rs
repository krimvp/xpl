//! Port of `packages/indexer/test/go-sites.test.ts`.

mod common;

use common::extract;
use common::go_java::{covered, fact, facts_of, sites_of, src};
use xpl_indexer::languages::types::{ExportFact, Span, TypeFactKind};

/// `src(...head, ...middle, ...tail)` where the middle lines are made by a loop.
fn src_around(head: &[&str], middle: impl Iterator<Item = String>, tail: &[&str]) -> String {
    let middle: Vec<String> = middle.collect();
    let lines: Vec<&str> = head
        .iter()
        .copied()
        .chain(middle.iter().map(String::as_str))
        .chain(tail.iter().copied())
        .collect();
    src(&lines)
}

const NONE: [&str; 0] = [];

// ─── Go call sites ──────────────────────────────────────────────────────────────────────────────

#[test]
fn functions_package_functions_methods_field_chains_and_method_expressions_the_whole_call_is_the_site(
) {
    let source = src(&[
        "package p",
        "func f() {",
        "\thelper(job)",         // 3
        "\tpkg.F(1)",            // 4
        "\tx.M()",               // 5
        "\tr.field.M()",         // 6
        "\ta.b.c.M()",           // 7
        "\tNewQueue().Pop()",    // 8
        "\tpkg.New().Run()",     // 9
        "\t(*Queue).Pop(q)",     // 10
        "\tdefer x.mu.Unlock()", // 11
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["call"]),
        [
            "call helper «helper(job)»",
            "call pkg.F «pkg.F(1)»",
            "call x.M «x.M()»",
            "call r.field.M «r.field.M()»",
            "call a.b.c.M «a.b.c.M()»",
            "call NewQueue().Pop «NewQueue().Pop()»",
            "call NewQueue «NewQueue()»",
            "call pkg.New().Run «pkg.New().Run()»",
            "call pkg.New «pkg.New()»",
            "call Queue.Pop «(*Queue).Pop(q)»",
            "call x.mu.Unlock «x.mu.Unlock()»",
        ]
    );
}

#[test]
fn gives_exact_line_and_column_ranges_1_based_inclusive() {
    let facts = extract("a.go", &src(&["package p", "func f() {", "\tfoo(1)", "}"]));
    assert_eq!(
        facts.sites[0].site,
        Span {
            start_line: 3,
            start_col: 2,
            end_line: 3,
            end_col: 7
        }
    );
}

#[test]
fn generic_instantiation_is_a_call_of_the_function_with_one_argument_or_several() {
    let source = src(&[
        "package p",
        "func f() {",
        "\tf1[int](x)",
        "\tbus.Subscribe[Event](b, \"x\", fn)",
        "\tMap[int, string](xs, g)",
        "\tpkg.G[T](x)",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["call"]),
        [
            "call f1 «f1[int](x)»",
            "call bus.Subscribe «bus.Subscribe[Event](b, \"x\", fn)»",
            "call Map «Map[int, string](xs, g)»",
            "call pkg.G «pkg.G[T](x)»",
        ]
    );
}

#[test]
fn spells_receivers_that_are_calls_conversions_assertions_dereferences_and_composite_literals() {
    let source = src(&[
        "package p",
        "func f() {",
        "\ta.b().c()",       // 3
        "\tFoo(1).Bar()",    // 4
        "\tFoo{}.Bar()",     // 5
        "\tpkg.Foo{}.Bar()", // 6
        "\tx.(Foo).Bar()",   // 7
        "\t(&x).Baz()",      // 8
        "\t(*p).Baz()",      // 9
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["call"]),
        [
            "call a.b().c «a.b().c()»",
            "call a.b «a.b()»",
            "call Foo().Bar «Foo(1).Bar()»",
            "call Foo «Foo(1)»",
            "call Foo().Bar «Foo{}.Bar()»",
            "call Foo «Foo{}»",
            "call pkg.Foo().Bar «pkg.Foo{}.Bar()»",
            "call pkg.Foo «pkg.Foo{}»",
            "call :Foo.Bar «x.(Foo).Bar()»",
            "call x.Baz «(&x).Baz()»",
            "call p.Baz «(*p).Baz()»",
        ]
    );
}

#[test]
fn skips_calls_whose_receiver_cannot_be_spelled_and_calls_of_function_literals() {
    let source = src(&[
        "package p",
        "func f() {",
        "\thandlers[k].Run()",            // 3
        "\t(a || b).c()",                 // 4
        "\tgo func() {}()",               // 5
        "\tdefer func() { recover() }()", // 6
        "\tok()",                         // 7
        "}",
    ]);
    assert_eq!(sites_of(&source, &["call"]), ["call ok «ok()»"]);
}

#[test]
fn names_of_the_language_are_not_sites_builtin_functions_conversions_to_predeclared_types_predeclared_types(
) {
    let source = src(&[
        "package p",
        "func f(a []byte, s string) (int, error) {",
        "\tn := len(a) + cap(a)",
        "\tb := append(a, 1)",
        "\tm := make(map[string]int)",
        "\tp := new(int)",
        "\tx := float64(n) + float64(len(s))",
        "\tt := string(b)",
        "\tpanic(t)",
        "\treturn int(x), nil",
        "}",
    ]);
    assert_eq!(sites_of(&source, &[]), NONE);
}

#[test]
fn but_not_the_ones_code_commonly_redefines_min_max_clear_nor_names_the_file_declares_itself() {
    let source = src(&[
        "package p",
        "type any = interface{}",
        "func len(x []int) int { return 0 }",
        "func f(v any) int {",
        "\treturn max(min(1, 2), len(nil))",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &[]),
        [
            "type-ref any «any»", // `type any` is declared in this file
            "call max «max(min(1, 2), len(nil))»",
            "call min «min(1, 2)»",
            "call len «len(nil)»", // and so is `len`
        ]
    );
}

#[test]
fn reports_only_the_callee_when_a_call_spans_more_than_10_lines() {
    let source = src_around(
        &["package p", "func f() {", "\tr.queue.Requeue("],
        (0..12).map(|i| format!("\t\t{i},")),
        &["\t)", "}"],
    );
    assert_eq!(
        sites_of(&source, &["call"]),
        ["call r.queue.Requeue «r.queue.Requeue»"]
    );
}

#[test]
fn keeps_the_whole_call_at_exactly_10_lines_drops_to_the_callee_at_11() {
    let ten = src_around(
        &["package p", "func f() {", "\trun("],
        (0..8).map(|i| format!("\t\t{i},")),
        &["\t)", "}"],
    );
    assert_eq!(
        sites_of(&ten, &["call"]),
        ["call run «run(⏎\t\t0,⏎\t\t1,⏎\t\t2,⏎\t\t3,⏎\t\t4,⏎\t\t5,⏎\t\t6,⏎\t\t7,⏎\t)»"]
    );
    let eleven = src_around(
        &["package p", "func f() {", "\trun("],
        (0..9).map(|i| format!("\t\t{i},")),
        &["\t)", "}"],
    );
    assert_eq!(sites_of(&eleven, &["call"]), ["call run «run»"]);
}

// ─── Go receiver normalisation ──────────────────────────────────────────────────────────────────

#[test]
fn the_receiver_variable_of_each_method_is_the_qualifier_root_this_whatever_it_is_called() {
    let source = src(&[
        "package p",
        "func (q *Queue) Pop() {",     // 2
        "\tq.mu.Lock()",               // 3
        "\tq.helper()",                // 4
        "\tq.count++",                 // 5
        "\tgo func() { q.async() }()", // 6
        "}",
        "func (worker Worker) Run() {", // 8
        "\tworker.pool.Lease()",        // 9
        "}",
        "func (Worker) Anon() {", // 11
        "\tq.notReceiver()",      // 12
        "}",
        "func (_ Worker) Blank() {", // 14
        "\t_.x()",                   // 15
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["call", "write"]),
        [
            "call this.mu.Lock «q.mu.Lock()»",
            "call this.helper «q.helper()»",
            "write this.count «q.count++»",
            "call this.async «q.async()»",
            "call this.pool.Lease «worker.pool.Lease()»",
            "call q.notReceiver «q.notReceiver()»",
            "call _.x «_.x()»",
        ]
    );
}

#[test]
fn a_local_that_hides_the_receiver_name_closure_parameter_short_declaration_is_not_the_receiver() {
    let source = src(&[
        "package p",
        "func (a *App) Run(other *Other) {",        // 2
        "\ta.own()",                                // 3
        "\tf := func(a *Other) { a.x(); a.y = 1 }", // 4
        "\ta.again()",                              // 5
        "\tif a := other.next(); a != nil {",       // 6
        "\t\ta.inner()",                            // 7
        "\t}",                                      // 8
        "\ta.last()",                               // 9
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["call", "write"]),
        [
            "call this.own «a.own()»",
            "call a.x «a.x()»",
            "write a.y «a.y = 1»",
            "call this.again «a.again()»",
            "call other.next «other.next()»",
            "call a.inner «a.inner()»",
            "call this.last «a.last()»",
        ]
    );
}

// ─── Go composite literals ──────────────────────────────────────────────────────────────────────

#[test]
fn literals_of_a_type_a_pointer_a_package_type_and_generic_literals_are_calls_of_the_type_nested_literals_with_a_type_too(
) {
    let source = src(&[
        "package p",
        "func f() {",
        "\ta := Job{ID: \"x\"}",            // 3
        "\tb := &pkg.Job{}",                // 4
        "\tg := Box[int]{v: 1}",            // 5
        "\th := Outer{Inner: Inner{N: 1}}", // 6
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["call"]),
        [
            "call Job «Job{ID: \"x\"}»",
            "call pkg.Job «pkg.Job{}»",
            "call Box «Box[int]{v: 1}»",
            "call Outer «Outer{Inner: Inner{N: 1}}»",
            "call Inner «Inner{N: 1}»",
        ]
    );
}

#[test]
fn literals_of_slice_map_array_and_anonymous_struct_types_only_reference_their_element_types() {
    let source = src(&[
        "package p",
        "func f() {",
        "\ta := []Job{{ID: \"y\"}}",    // 3
        "\tb := map[string]*pkg.Job{}", // 4
        "\tc := [2]Job{}",              // 5
        "\td := struct{ x Job }{}",     // 6
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &[]),
        [
            "type-ref Job «Job»",
            "type-ref pkg.Job «pkg.Job»",
            "type-ref Job «Job»",
            "type-ref Job «Job»",
        ]
    );
}

#[test]
fn a_literal_spanning_more_than_10_lines_is_reported_by_its_type_only() {
    let source = src_around(
        &["package p", "func f() {", "\th := &Big{"],
        (0..10).map(|i| format!("\t\tF{i}: {i},")),
        &["\t}", "}"],
    );
    assert_eq!(sites_of(&source, &["call"]), ["call Big «Big»"]);
}

// ─── Go type-ref sites ──────────────────────────────────────────────────────────────────────────

#[test]
fn parameters_results_fields_var_types_receivers_type_assertions_conversions_and_generics() {
    let source = src(&[
        "package p",
        "type Runner struct {",      // 2
        "\tqueue JobQueue",          // 3
        "\tpool  *worker.Pool",      // 4
        "\titems []Item",            // 5
        "\tby    map[string]*Other", // 6
        "\tfn    func(Arg) Res",     // 7
        "}",
        "func (r *Runner) Do(ctx context.Context, j *queue.Job) (out Result, err error) {", // 9
        "\tvar local Local",                                                                // 10
        "\tv := x.(Asserted)",                                                              // 11
        "\tp := (*Conv)(nil)",                                                              // 12
        "\tn := new(Made)",                                                                 // 13
        "\t_ = Generic[Arg2]{}",                                                            // 14
        "\treturn",                                                                         // 15
        "}",
        "var pkgVar pkg.Type",     // 17
        "type Alias = pkg.Other2", // 18
    ]);
    assert_eq!(
        sites_of(&source, &["type-ref"]),
        [
            "type-ref JobQueue «JobQueue»",
            "type-ref worker.Pool «worker.Pool»",
            "type-ref Item «Item»",
            "type-ref Other «Other»",
            "type-ref Arg «Arg»",
            "type-ref Res «Res»",
            "type-ref Runner «Runner»",
            "type-ref context.Context «context.Context»",
            "type-ref queue.Job «queue.Job»",
            "type-ref Result «Result»",
            "type-ref Local «Local»",
            "type-ref Asserted «Asserted»",
            "type-ref Conv «Conv»",
            "type-ref Made «Made»",
            "type-ref Arg2 «Arg2»",
            "type-ref pkg.Type «pkg.Type»",
            "type-ref pkg.Other2 «pkg.Other2»",
        ]
    );
}

#[test]
fn not_declaration_names_not_type_parameters_not_the_languages_own_types() {
    let source = src(&[
        "package p",
        "type Box[T any, K comparable] struct {", // 2
        "\tv    T",
        "\tkeys []K",
        "\tn    int",
        "}",
        "func (b *Box[T, K]) Get(k K) (T, error) {", // 6
        "\tvar zero T",
        "\treturn zero, nil",
        "}",
        "func Map[A, B any](xs []A, f func(A) B) []B {", // 10
        "\treturn nil",
        "}",
        "type Number interface{ ~int | ~float64 }",
        "func Sum[N Number](xs []N) N { return 0 }", // 13
    ]);
    assert_eq!(
        sites_of(&source, &["type-ref"]),
        [
            "type-ref Box «Box»",       // the receiver type
            "type-ref Number «Number»", // the constraint of N
        ]
    );
}

#[test]
fn a_type_name_shadowed_by_a_type_parameter_refers_to_the_parameter() {
    let source = src(&[
        "package p",
        "type T struct{}",
        "func Use[T any](x T) T { return x }",
        "func Plain(x T) {}",
    ]);
    assert_eq!(sites_of(&source, &["type-ref"]), ["type-ref T «T»"]);
}

#[test]
fn the_pointer_conversion_is_a_type_ref_the_plain_conversion_is_a_call() {
    let source = src(&[
        "package p",
        "var _ Iface = (*Impl)(nil)", // 2
        "var _ = (*pkg.Impl2)(nil)",  // 3
        "var _ = Conv(x)",            // 4
    ]);
    assert_eq!(
        sites_of(&source, &["type-ref", "call"]),
        [
            "type-ref Iface «Iface»",
            "type-ref Impl «Impl»",
            "type-ref pkg.Impl2 «pkg.Impl2»",
            "call Conv «Conv(x)»",
        ]
    );
}

// ─── Go extends sites (embedding) ───────────────────────────────────────────────────────────────

#[test]
fn embedded_struct_fields_and_embedded_interface_elements_not_fields_methods_unions_or_tilde_types()
{
    let source = src(&[
        "package p",
        "type T struct {",           // 2
        "\tBase",                    // 3
        "\t*Ptr",                    // 4
        "\tpkg.Qualified",           // 5
        "\tGen[int]",                // 6
        "\tsync.Mutex `json:\"m\"`", // 7
        "\tnamed Other",             // 8
        "}",
        "type I interface {", // 10
        "\tReader",           // 11
        "\tio.Writer",        // 12
        "\terror",            // 13
        "\tDo()",             // 14
        "\tNumber",           // 15
        "}",
        "type C interface{ ~int | ~string }", // 17
    ]);
    assert_eq!(
        sites_of(&source, &["extends"]),
        [
            "extends Base «Base»",
            "extends Ptr «Ptr»",
            "extends pkg.Qualified «pkg.Qualified»",
            "extends Gen «Gen»",
            "extends sync.Mutex «sync.Mutex»",
            "extends Reader «Reader»",
            "extends io.Writer «io.Writer»",
            "extends error «error»",
            "extends Number «Number»",
        ]
    );
}

// ─── Go write sites ─────────────────────────────────────────────────────────────────────────────

#[test]
fn assignments_compound_assignments_increments_element_writes_several_targets_give_several_sites() {
    let source = src(&[
        "package p",
        "var counter int",
        "func (r *Runner) M() {", // 3
        "\tr.count = 1",          // 4
        "\tr.total += 2",         // 5
        "\tr.n++",                // 6
        "\tr.m--",                // 7
        "\tcounter = 3",          // 8
        "\tobj.field = 4",        // 9
        "\ta.b.c -= 1",           // 10
        "\tx, r.y = 1, 2",        // 11
        "\tarr[0] = 1",           // 12
        "\tr.items[i] = 1",       // 13
        "\t(r).z = 1",            // 14
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["write"]),
        [
            "write this.count «r.count = 1»",
            "write this.total «r.total += 2»",
            "write this.n «r.n++»",
            "write this.m «r.m--»",
            "write counter «counter = 3»",
            "write obj.field «obj.field = 4»",
            "write a.b.c «a.b.c -= 1»",
            "write x «x, r.y = 1, 2»",
            "write this.y «x, r.y = 1, 2»",
            "write arr «arr[0] = 1»",
            "write this.items «r.items[i] = 1»",
            "write this.z «(r).z = 1»",
        ]
    );
}

#[test]
fn not_the_blank_identifier_dereferences_element_fields_short_declarations_locals() {
    let source = src(&[
        "package p",
        "var shared int",
        "func f(param int) {",            // 3
        "\t_ = shared",                   // 4
        "\t*p = 1",                       // 5
        "\tr.items[i].v = 1",             // 6
        "\tlocal := 0",                   // 7
        "\tlocal = 1",                    // 8
        "\tlocal++",                      // 9
        "\tparam = 2",                    // 10
        "\tshared = 3",                   // 11
        "\tif shared := 4; shared > 0 {", // 12
        "\t\tshared = 5",                 // 13
        "\t}",                            // 14
        "\tshared = 6",                   // 15
        "\tfor i := 0; i < 3; i++ {",     // 16
        "\t}",                            // 17
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["write"]),
        ["write shared «shared = 3»", "write shared «shared = 6»"]
    );
}

#[test]
fn the_swap_idiom_writes_to_the_slice_once() {
    let source = src(&[
        "package p",
        "func (s *Sorter) Swap(i, j int) {",
        "\ts.items[i], s.items[j] = s.items[j], s.items[i]",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, &["write"]),
        ["write this.items «s.items[i], s.items[j] = s.items[j], s.items[i]»"]
    );
}

#[test]
fn reports_only_the_target_when_the_assignment_spans_more_than_10_lines() {
    let source = src_around(
        &["package p", "func f() {", "\tr.config = map[string]int{"],
        (0..12).map(|i| format!("\t\t\"k{i}\": {i},")),
        &["\t}", "}"],
    );
    assert_eq!(sites_of(&source, &["write"]), ["write r.config «r.config»"]);
}

#[test]
fn bare_calls_of_locals_are_not_calls_of_same_named_package_functions() {
    let source = src(&[
        "package p",
        "func run() {}",
        "func f(cb func()) {", // 3
        "\trun()",             // 4
        "\tcb()",              // 5
        "\trun := func() {}",  // 6
        "\trun()",             // 7
        "\tfn := run",         // 8
        "\tfn()",              // 9
        "}",
    ]);
    assert_eq!(sites_of(&source, &["call"]), ["call run «run()»"]);
}

// ─── Go imports ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn one_binding_per_import_spec_plain_aliased_blank_dot_single_and_grouped_raw_strings() {
    let source = src(&[
        "package p",                          // 1
        "import \"errors\"",                  // 2
        "import (",                           // 3
        "\t\"fmt\"",                          // 4
        "\tstr \"strings\"",                  // 5
        "\t_ \"embed\"",                      // 6
        "\t. \"os\"",                         // 7
        "\t\"example.com/m/internal/queue\"", // 8
        "\t`example.com/m/raw`",              // 9
        ")",                                  // 10
    ]);
    let facts = extract("a.go", &source);
    assert_eq!(
        facts
            .imports
            .iter()
            .map(|i| format!(
                "{} <- {} «{}»",
                i.local_name,
                i.module,
                covered(&source, &i.site)
            ))
            .collect::<Vec<_>>(),
        [
            "errors <- errors «\"errors\"»",
            "fmt <- fmt «\"fmt\"»",
            "str <- strings «str \"strings\"»",
            "_ <- embed «_ \"embed\"»",
            ". <- os «. \"os\"»",
            "queue <- example.com/m/internal/queue «\"example.com/m/internal/queue\"»",
            "raw <- example.com/m/raw «`example.com/m/raw`»",
        ]
    );
    // a package is a namespace: no importedName
    assert!(facts.imports.iter().all(|i| i.imported_name.is_none()));
    // a dot import makes the package's names visible: a star export, like `from x import *`
    assert_eq!(
        facts.exports,
        [ExportFact {
            name: "*".to_string(),
            local_name: None,
            module: Some("os".to_string()),
            imported_name: None,
            site: Some(Span {
                start_line: 7,
                start_col: 2,
                end_line: 7,
                end_col: 7
            }),
            type_only: false,
        }]
    );
}

#[test]
fn the_assumed_package_name_skips_versions_go_prefixes_and_dots_like_goimports() {
    let source = src(&[
        "package p",
        "import (",
        "\t\"gopkg.in/yaml.v3\"",
        "\t\"github.com/go-redis/redis/v9\"",
        "\t\"github.com/foo/go-bar\"",
        "\t\"example.com/x/mypkg-go\"",
        "\t\"example.com/x/api/v1\"",
        "\t\"example.com/x/v1alpha1\"",
        ")",
    ]);
    let facts = extract("a.go", &source);
    assert_eq!(
        facts
            .imports
            .iter()
            .map(|i| format!("{} <- {}", i.local_name, i.module))
            .collect::<Vec<_>>(),
        [
            "yaml <- gopkg.in/yaml.v3",
            "redis <- github.com/go-redis/redis/v9",
            // a last element `vN` is ambiguous (a major version, or a directory called v9): both names
            "v9 <- github.com/go-redis/redis/v9",
            "bar <- github.com/foo/go-bar",
            "mypkg <- example.com/x/mypkg-go",
            "api <- example.com/x/api/v1",
            "v1 <- example.com/x/api/v1",
            "v1alpha1 <- example.com/x/v1alpha1",
        ]
    );
}

// ─── Go type facts ──────────────────────────────────────────────────────────────────────────────

#[test]
fn struct_fields_embedded_ones_under_their_types_name_pointers_and_generics_stripped() {
    let source = src(&[
        "package p",
        "type Runner struct {",
        "\tq    JobQueue",
        "\tpool *worker.Pool",
        "\t*Base",
        "\tqueue.Other",
        "\tsync.Mutex",
        "\tn      int",
        "\titems  []Job",
        "\tlogf   func(string)",
        "\tby     map[string]Job",
        "\tgen    Box[int]",
        "\ta, b   Pair",
        "\tinner  struct{ z int }",
        "}",
    ]);
    assert_eq!(
        facts_of(&source, &["field"]),
        [
            "field Runner::q type=JobQueue",
            "field Runner::pool type=worker.Pool",
            "field Runner::Base type=Base",
            "field Runner::Other type=queue.Other",
            "field Runner::Mutex type=sync.Mutex",
            "field Runner::n type=int",
            "field Runner::gen type=Box",
            "field Runner::a type=Pair",
            "field Runner::b type=Pair",
        ]
    );
}

#[test]
fn result_types_the_first_result_unless_it_is_error_slices_funcs_and_type_parameters_say_nothing() {
    let source = src(&[
        "package p",
        "func New() (*Runner, error) { return nil, nil }",
        "func Load() (Config, error) { return Config{}, nil }",
        "func Err() error { return nil }",
        "func Names() ([]string, error) { return nil, nil }",
        "func Generic[T any]() T { var z T; return z }",
        "func Both() (int, string) { return 0, \"\" }",
        "func Ptr() *pkg.Thing { return nil }",
        "func Fn() func() int { return nil }",
        "func Multi() (a, b Thing) { return }",
        "func None() {}",
        "func (r *Runner) Run() (res Result, err error) { return }",
        "type Iface interface {",
        "\tGet() (*Item, error)",
        "\tName() string",
        "\tNothing()",
        "}",
    ]);
    assert_eq!(
        facts_of(&source, &["return"]),
        [
            "return New::New type=Runner",
            "return Load::Load type=Config",
            "return Both::Both type=int",
            "return Ptr::Ptr type=pkg.Thing",
            "return Multi::Multi type=Thing",
            "return Runner.Run::Run type=Result",
            "return Iface.Get::Get type=Item",
            "return Iface.Name::Name type=string",
        ]
    );
}

#[test]
fn parameters_and_named_results_scoped_to_the_function_body_variadic_and_type_parameter_ones_only_shadow(
) {
    let source = src(&[
        "package p",
        "func (r *Runner) Run(ctx context.Context, job *queue.Job, n int, rest ...string) (res Result, err error) {", // 2
        "\treturn",
        "}",
        "func Map[A any](x A, f func(A) A) {}", // 5
    ]);
    let facts = extract("a.go", &source);
    let params: Vec<_> = facts
        .type_facts
        .iter()
        .filter(|f| f.kind == TypeFactKind::Param)
        .collect();
    assert_eq!(
        params.iter().map(|f| fact(f)).collect::<Vec<_>>(),
        [
            "param Runner.Run::ctx type=context.Context",
            "param Runner.Run::job type=queue.Job",
            "param Runner.Run::n type=int",
            "param Runner.Run::rest",
            "param Runner.Run::res type=Result",
            "param Runner.Run::err type=error",
            "param Map::x", // its type is a type parameter: it only shadows
            "param Map::f", // a function type
        ]
    );
    // in scope in the body (line 2 col 108 is the opening brace), not in the signature
    let body = params[0].visible_in.unwrap();
    assert_eq!(body.start_line, 2);
    assert_eq!(body.end_line, 4);
    let line = source.split('\n').nth(1).unwrap();
    assert_eq!(
        &line[body.start_col as usize - 1..body.start_col as usize],
        "{"
    );
    assert_eq!(
        params[..6]
            .iter()
            .map(|p| p.visible_in.map(|span| span.start_col))
            .collect::<Vec<_>>(),
        vec![Some(body.start_col); 6]
    );
    // parameters of function declarations without a body have no scope, and none at all in function types
    let no_body = extract(
        "b.go",
        &src(&[
            "package p",
            "func ext(a int)",
            "type F func(x int) string",
            "type I interface{ M(y int) }",
        ]),
    );
    assert!(no_body
        .type_facts
        .iter()
        .all(|f| f.kind != TypeFactKind::Param));
}

#[test]
fn locals_what_short_declarations_var_new_conversions_and_assertions_evidently_give() {
    let source = src(&[
        "package p",
        "func (r *Runner) Run(job *Job) {", // 2
        "\tq := NewQueue()",                // 3
        "\tw, err := r.pool.Lease(ctx)",    // 4
        "\tx := &Job{}",                    // 5
        "\ty := Job{}",                     // 6
        "\tz := new(Queue)",                // 7
        "\tc := queue.Config(x)",           // 8
        "\td := (*Queue)(nil)",             // 9
        "\tv, ok := any(x).(Foo)",          // 10
        "\talias := r.q",                   // 11
        "\tlocal := job",                   // 12
        "\tself := r",                      // 13
        "\tvar declared *worker.Worker",    // 14
        "\tvar inferred = queue.New()",     // 15
        "\tvar a, b = f(), g()",            // 16
        "\ttuple, second := f2()",          // 17
        "\tunknown := x + 1",               // 18
        "}",
    ]);
    assert_eq!(
        facts_of(&source, &["local"]),
        [
            "local Runner.Run::q init=NewQueue()",
            "local Runner.Run::w init=this.pool.Lease()",
            "local Runner.Run::err",
            "local Runner.Run::x type=Job",
            "local Runner.Run::y type=Job",
            "local Runner.Run::z type=Queue",
            "local Runner.Run::c init=queue.Config()",
            "local Runner.Run::d type=Queue",
            "local Runner.Run::v type=Foo",
            "local Runner.Run::ok",
            "local Runner.Run::alias chain=this.q",
            "local Runner.Run::local chain=job",
            "local Runner.Run::self chain=this",
            "local Runner.Run::declared type=worker.Worker",
            "local Runner.Run::inferred init=queue.New()",
            "local Runner.Run::a init=f()",
            "local Runner.Run::b init=g()",
            "local Runner.Run::tuple init=f2()",
            "local Runner.Run::second",
            "local Runner.Run::unknown",
        ]
    );
}

#[test]
fn package_level_variables_scope_empty_no_visible_in() {
    let source = src(&[
        "package p",
        "var pkgQueue = queue.New()",
        "var typed *queue.Queue",
        "var multi, other = NewA(), NewB()",
        "var _ = ignored()",
        "var (",
        "\tgrouped Thing",
        ")",
    ]);
    let facts = extract("a.go", &source);
    assert_eq!(
        facts.type_facts.iter().map(fact).collect::<Vec<_>>(),
        [
            "local ::pkgQueue init=queue.New()",
            "local ::typed type=queue.Queue",
            "local ::multi init=NewA()",
            "local ::other init=NewB()",
            "local ::grouped type=Thing",
        ]
    );
    assert!(facts.type_facts.iter().all(|f| f.visible_in.is_none()));
}

#[test]
fn locals_are_scoped_like_go_scopes_them_from_the_end_of_the_declaration_to_the_end_of_the_block_statement_or_clause(
) {
    let source = src(&[
        "package p",
        "func f() {",                    // 2
        "\tx := 1",                      // 3
        "\tif y := g(); y > 0 {",        // 4
        "\t\tz := 2",                    // 5
        "\t\t_ = z",                     // 6
        "\t}",                           // 7
        "\tfor i := 0; i < 3; i++ {",    // 8
        "\t}",                           // 9
        "\tfor _, item := range xs {",   // 10
        "\t}",                           // 11
        "\tswitch v := any(x).(type) {", // 12
        "\tcase *A:",                    // 13
        "\t\t_ = v",                     // 14
        "\tcase B, C:",                  // 15
        "\tdefault:",                    // 16
        "\t}",                           // 17
        "}",                             // 18
    ]);
    let facts = extract("a.go", &source);
    // The text each scope of `name` covers.
    let scope = |name: &str| -> Vec<String> {
        facts
            .type_facts
            .iter()
            .filter(|f| f.name == name && f.visible_in.is_some())
            .map(|f| {
                covered(&source, &f.visible_in.unwrap())
                    + &f.type_name
                        .as_ref()
                        .map_or(String::new(), |type_name| format!(" <{type_name}>"))
            })
            .collect()
    };
    // after `x := 1` (the scope starts where the declaration ends), to the end of the function body
    assert_eq!(
        scope("x"),
        [[
            "",
            "\tif y := g(); y > 0 {",
            "\t\tz := 2",
            "\t\t_ = z",
            "\t}",
            "\tfor i := 0; i < 3; i++ {",
            "\t}",
            "\tfor _, item := range xs {",
            "\t}",
            "\tswitch v := any(x).(type) {",
            "\tcase *A:",
            "\t\t_ = v",
            "\tcase B, C:",
            "\tdefault:",
            "\t}",
            "}",
        ]
        .join("⏎")]
    );
    // the whole if statement: condition, block and any else
    assert_eq!(scope("y"), ["; y > 0 {⏎\t\tz := 2⏎\t\t_ = z⏎\t}"]);
    // to the end of the block it is declared in
    assert_eq!(scope("z"), ["⏎\t\t_ = z⏎\t}"]);
    // the for statement
    assert_eq!(scope("i"), ["; i < 3; i++ {⏎\t}"]);
    // the body of a range loop: the range expression itself is outside the scope
    assert_eq!(scope("item"), ["{⏎\t}"]);
    // one fact per clause; a single-type clause types the variable
    assert_eq!(
        scope("v"),
        ["case *A:⏎\t\t_ = v <A>", "case B, C:", "default:"]
    );
}

#[test]
fn a_short_declaration_that_assigns_an_existing_variable_of_the_same_scope_declares_nothing_new() {
    let source = src(&[
        "package p",
        "func f() (err error) {",           // 2
        "\ta, err := g()",                  // 3
        "\tb, err := h()",                  // 4
        "\tif c, err := k(); err != nil {", // 5
        "\t}",                              // 6
        "\t_, _, _ = a, b, err",            // 7
        "\treturn",                         // 8
        "}",
    ]);
    let facts = extract("a.go", &source);
    // the named result, and the `err` of the if statement (a new variable in a new scope)
    assert_eq!(
        facts
            .type_facts
            .iter()
            .filter(|f| f.name == "err")
            .map(|f| format!("{} {}", f.kind, f.visible_in.unwrap().start_line))
            .collect::<Vec<_>>(),
        ["param 2", "local 5"]
    );
}

// ─── Go extraction never throws ─────────────────────────────────────────────────────────────────

#[test]
fn survives_garbage_truncated_files_and_unusual_syntax() {
    for source in [
        "func",
        "package",
        "package p\nfunc f( {",
        "package p\ntype T struct {\n",
        "package p\nvar x = \n",
        "package p\nfunc f() { x := ; y.() }",
        "package p\nimport (\n",
        "}}}}",
        "package p\nfunc f() { for range { } }",
    ] {
        let facts = extract("a.go", source);
        // whatever it makes of the input, the symbols lie inside it
        let lines = source.split('\n').count() as i64;
        for s in &facts.symbols {
            assert!(s.range.start_line >= 1, "{source}");
            assert!(s.range.end_line <= lines, "{source}");
        }
    }
}
