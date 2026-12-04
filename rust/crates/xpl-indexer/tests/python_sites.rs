//! Port of `packages/indexer/test/python-sites.test.ts`.

mod common;
mod python_support;

use common::extract;
use python_support::{
    chain, covered, json, lines_of, matches, numbered, of_kind, show, sites_of, src,
};
use serde_json::json;
use xpl_indexer::languages::types::{SiteKind, Span, TypeFactKind};

use SiteKind::{Call, Extends, Import, TypeRef, Write};

fn chains(sites: &[&xpl_indexer::languages::types::SiteDraft]) -> Vec<Vec<String>> {
    sites.iter().map(|s| chain(s)).collect()
}

// ─── Python call sites ──────────────────────────────────────────────────────────────────────────

#[test]
fn plain_member_chained_static_and_constructor_calls_the_whole_call_expression_is_the_site() {
    let source = src(&[
        "def f():",
        "    foo()",
        "    a.b.c(1)",
        "    Queue(10)",
        "    ns.Klass.create()",
        "    await task()",
        "    print(f'{x.y()!r}')",
    ]);
    assert_eq!(
        sites_of(&source, &[Call]),
        [
            "call foo «foo()»",
            "call a.b.c «a.b.c(1)»",
            "call Queue «Queue(10)»",
            "call ns.Klass.create «ns.Klass.create()»",
            "call task «task()»",
            "call print «print(f'{x.y()!r}')»",
            "call x.y «x.y()»",
        ]
    );
}

#[test]
fn gives_exact_line_and_column_ranges_1_based_inclusive() {
    let facts = extract("a.py", &src(&["def f():", "    foo(1)"]));
    assert_eq!(facts.sites[0].site, Span::new(2, 5, 2, 10));
}

#[test]
fn spells_calls_on_call_results_and_awaited_values_as_a_receiver_chain() {
    let source = src(&[
        "def f(self):",
        "    self.pool.lease().run()",
        "    Foo().bar()",
        "    (await self.pool.lease()).run()",
        "    a.b().c().d()",
        "    get_runner().start()",
    ]);
    let facts = extract("a.py", &source);
    let calls = of_kind(&facts, Call);
    assert_eq!(
        json(&chains(&calls)),
        json!([
            ["self", "pool", "lease()", "run"], // `self` is only special in a method
            ["self", "pool", "lease"],
            ["Foo()", "bar"],
            ["Foo"],
            ["self", "pool", "lease()", "run"],
            ["self", "pool", "lease"],
            ["a", "b()", "c()", "d"],
            ["a", "b()", "c"],
            ["a", "b"],
            ["get_runner()", "start"],
            ["get_runner"],
        ])
    );
}

#[test]
fn emits_no_site_for_a_receiver_it_cannot_spell() {
    let source = src(&[
        "def f(arr, handlers, kind):",
        "    arr[0].run()",
        "    handlers[kind](1)",
        "    'x,y'.split(',')",
        "    {}.get(1)",
        "    (a or b).run()",
        "    f()()",
        "    (lambda: 1)()",
        "    arr[0].q.run()",
    ]);
    // only the call `f()` inside `f()()` has a name we can write down
    assert_eq!(sites_of(&source, &[Call]), ["call f «f()»"]);
}

#[test]
fn reports_only_the_callee_when_a_call_spans_more_than_10_lines() {
    let args = numbered(12, |i| format!("        {i},"));
    let source = src(&lines_of(
        &["def f(self):", "    self.queue.requeue("],
        &args,
        &["    )"],
    ));
    assert_eq!(
        sites_of(&source, &[Call]),
        ["call self.queue.requeue «self.queue.requeue»"]
    );
}

#[test]
fn keeps_the_whole_call_when_it_spans_exactly_10_lines_drops_to_the_callee_at_11() {
    let ten = src(&lines_of(
        &["run("],
        &numbered(8, |i| format!("    {i},")),
        &[")"],
    ));
    assert_eq!(
        sites_of(&ten, &[Call]),
        ["call run «run(⏎    0,⏎    1,⏎    2,⏎    3,⏎    4,⏎    5,⏎    6,⏎    7,⏎)»"]
    );
    let eleven = src(&lines_of(
        &["run("],
        &numbered(9, |i| format!("    {i},")),
        &[")"],
    ));
    assert_eq!(sites_of(&eleven, &[Call]), ["call run «run»"]);
}

#[test]
fn uses_only_the_attribute_name_for_a_callee_that_itself_spans_many_lines() {
    let args = numbered(12, |i| format!("    {i},"));
    let source = src(&lines_of(&["(build("], &args, &[")", "    .finish())"]));
    let facts = extract("a.py", &source);
    let finish = facts.sites.iter().find(|s| s.name == "finish").unwrap();
    assert_eq!(covered(&source, &finish.site), "finish");
}

#[test]
fn decorators_apply_a_function_bare_ones_are_calls_decorator_calls_are_calls() {
    let source = src(&[
        "@retry",
        "@app.route",
        "@retry(3)",
        "@a.b(1)",
        "def f(): ...",
        "@staticmethod",
        "class C: ...",
    ]);
    assert_eq!(
        sites_of(&source, &[Call]),
        [
            "call retry «retry»",
            "call app.route «app.route»",
            "call retry «retry(3)»",
            "call a.b «a.b(1)»",
            "call staticmethod «staticmethod»",
        ]
    );
}

#[test]
fn calls_at_class_level_and_in_module_scope_are_sites_too() {
    let source = src(&[
        "x = make()",
        "class C:",
        "    y = field(default_factory=list)",
    ]);
    assert_eq!(
        sites_of(&source, &[Call]),
        [
            "call make «make()»",
            "call field «field(default_factory=list)»"
        ]
    );
}

// ─── Python receivers: `self` and `cls` become `this` ───────────────────────────────────────────

#[test]
fn the_receiver_is_the_first_parameter_of_a_method_whatever_it_is_called() {
    let source = src(&[
        "class A(B):",                  // 1
        "    def m(self, x):",          // 2
        "        self.run()",           // 3
        "        self.queue.pop()",     // 4
        "        super().m()",          // 5
        "        x.go()",               // 6
        "    def n(this):",             // 7
        "        this.run()",           // 8
        "    async def o(me, job):",    // 9
        "        await me.q.push(job)", // 10
        "    def p(*args):",            // 11
        "        args.count()",         // 12
    ]);
    let facts = extract("a.py", &source);
    let all: Vec<_> = facts.sites.iter().collect();
    assert_eq!(
        json(&chains(&all)),
        json!([
            ["B"], // the extends site
            ["this", "run"],
            ["this", "queue", "pop"],
            ["super", "m"],
            ["x", "go"],
            ["this", "run"],
            ["this", "q", "push"],
            ["args", "count"], // `*args` is not a receiver
            ["this", "queue"], // the reads come last: the receivers of the calls above
            ["this", "q"],
        ])
    );
}

#[test]
fn the_receiver_is_cls_in_a_classmethod_but_nothing_in_a_staticmethod_or_a_plain_function() {
    let source = src(&[
        "class A:",               // 1
        "    @classmethod",       // 2
        "    def c(klass):",      // 3
        "        klass.create()", // 4
        "    @staticmethod",      // 5
        "    def s(self):",       // 6
        "        self.run()",     // 7
        "    def free():",        // 8
        "        other.run()",    // 9
        "def plain(self):",       // 10
        "    self.run()",         // 11
    ]);
    assert_eq!(
        sites_of(&source, &[Call]),
        [
            "call classmethod «classmethod»",
            "call this.create «klass.create()»",
            "call staticmethod «staticmethod»",
            "call self.run «self.run()»",
            "call other.run «other.run()»",
            "call self.run «self.run()»",
        ]
    );
}

#[test]
fn nested_functions_and_lambdas_see_the_receiver_unless_they_shadow_it_class_bodies_do_not() {
    let source = src(&[
        "class A:",                          // 1
        "    x = compute(self)",             // 2
        "    def m(self):",                  // 3
        "        def helper():",             // 4
        "            self.a()",              // 5
        "        f = lambda: self.b()",      // 6
        "        g = lambda self: self.c()", // 7
        "        def shadow(self):",         // 8
        "            self.d()",              // 9
        "        class Inner:",              // 10
        "            def m2(me):",           // 11
        "                me.e()",            // 12
    ]);
    let facts = extract("a.py", &source);
    let calls: Vec<String> = facts
        .sites
        .iter()
        .filter(|s| s.kind == Call && s.name != "compute")
        .map(|s| chain(s).join("."))
        .collect();
    assert_eq!(calls, ["this.a", "this.b", "self.c", "self.d", "this.e"]);
}

#[test]
fn normalises_the_receiver_of_writes_type_facts_initialisers_and_return_values_too() {
    let source = src(&[
        "class A:",
        "    def m(this, q: Queue):",
        "        this.count += 1",
        "        this.x = this.make()",
    ]);
    let facts = extract("a.py", &source);
    assert_eq!(
        json(&chains(&of_kind(&facts, Write))),
        json!([["this", "count"], ["this", "x"]])
    );
    let fact = facts
        .type_facts
        .iter()
        .find(|f| f.kind == TypeFactKind::Field && f.name == "x");
    assert!(matches(
        &json(&fact),
        &json!({ "initCall": { "qualifier": ["this"], "name": "make" } })
    ));
}

// ─── Python super() ─────────────────────────────────────────────────────────────────────────────

#[test]
fn super_calls_have_the_qualifier_super_and_super_itself_is_no_site() {
    let source = src(&[
        "class A(B):",
        "    def m(self):",
        "        super().m()",
        "        super(A, self).m(1)",
        "        super().__init__()",
        "        x = super()",
    ]);
    let facts = extract("a.py", &source);
    assert_eq!(
        json(&chains(&of_kind(&facts, Call))),
        json!([["super", "m"], ["super", "m"], ["super", "__init__"]])
    );
}

// ─── Python imports without bindings (dynamic imports) ──────────────────────────────────────────

#[test]
fn importlib_import_module_and_dunder_import_with_a_literal_module_name_are_import_sites() {
    let source = src(&[
        "import importlib",
        "mod = importlib.import_module('pkg.mod')",
        "other = __import__(\"a.b\")",
        "dyn = importlib.import_module(name)",
        "rel = importlib.import_module('.x', package='p')",
    ]);
    assert_eq!(
        sites_of(&source, &[Import, Call]),
        [
            "import pkg.mod «importlib.import_module('pkg.mod')»",
            "import a.b «__import__(\"a.b\")»",
            "call importlib.import_module «importlib.import_module(name)»",
            "call importlib.import_module «importlib.import_module('.x', package='p')»",
        ]
    );
}

// ─── Python class bases: `extends` ──────────────────────────────────────────────────────────────

#[test]
fn every_positional_base_is_an_extends_site_keyword_arguments_are_not_bases() {
    let source = src(&[
        "class A(B, mod.C, D[int], pkg.E[Job], metaclass=Meta, flag=True):",
        "    pass",
        "class Plain: ...",
        "class Empty(): ...",
        "class Fn(namedtuple('Fn', 'x y')): ...",
    ]);
    assert_eq!(
        sites_of(&source, &[Extends]),
        [
            "extends B «B»",
            "extends mod.C «mod.C»",
            "extends D «D»",
            "extends pkg.E «pkg.E»",
        ]
    );
    // the type arguments of generic bases are type references
    assert_eq!(
        sites_of(&source, &[TypeRef]),
        [
            "type-ref int «int»",
            "type-ref Job «Job»",
            "type-ref Meta «Meta»", // the metaclass
        ]
    );
}

// ─── Python type references (annotations) ───────────────────────────────────────────────────────

#[test]
fn parameters_returns_and_variables_inside_optional_list_unions_and_callable() {
    let source = src(&[
        "def f(a: Job, b: Optional[Job], c: list[Job], d: Job | None, e: Callable[[A], B]) -> mod.Result:", // 1
        "    x: Local = 1",      // 2
        "    self.y: Other = 2", // 3
    ]);
    assert_eq!(
        sites_of(&source, &[TypeRef]),
        [
            "type-ref Job «Job»",
            "type-ref Optional «Optional»",
            "type-ref Job «Job»",
            "type-ref list «list»",
            "type-ref Job «Job»",
            "type-ref Job «Job»",
            "type-ref Callable «Callable»",
            "type-ref A «A»",
            "type-ref B «B»",
            "type-ref mod.Result «mod.Result»",
            "type-ref Local «Local»",
            "type-ref Other «Other»",
        ]
    );
}

#[test]
fn qualified_names_keep_their_qualifier_subscripted_qualified_names_too() {
    let source = src(&["def f(a: typing.Optional[mod.Job], b: mod.Box[pkg.mod.Item]): ..."]);
    let facts = extract("a.py", &source);
    let refs: Vec<_> = of_kind(&facts, TypeRef)
        .iter()
        .map(|s| json!([s.qualifier, s.name]))
        .collect();
    assert_eq!(
        json(&refs),
        json!([
            [["typing"], "Optional"],
            [["mod"], "Job"],
            [["mod"], "Box"],
            [["pkg", "mod"], "Item"],
        ])
    );
}

#[test]
fn unions_with_none_in_both_shapes_the_grammar_produces() {
    let source = src(&["def f(a: A | B | None, b: mod.A | None, c: None | A): ..."]);
    assert_eq!(
        sites_of(&source, &[TypeRef]),
        [
            "type-ref A «A»",
            "type-ref B «B»",
            "type-ref mod.A «mod.A»",
            "type-ref A «A»",
        ]
    );
}

#[test]
fn class_level_annotations_dataclass_fields_and_annotations_without_a_value() {
    let source = src(&[
        "@dataclass",
        "class Job:",
        "    id: str",
        "    queue: 'Queue'",
        "    n: int = 0",
    ]);
    assert_eq!(
        sites_of(&source, &[TypeRef]),
        [
            "type-ref str «str»",
            "type-ref Queue «Queue»",
            "type-ref int «int»"
        ]
    );
}

#[test]
fn string_annotations_that_are_plain_names_count_longer_expressions_are_ignored() {
    let source = src(&[
        "def f(a: 'Job', b: \"mod.Job\", c: 'list[Job]', d: Optional['Job'], e: 'A | B') -> 'Result': ...",
    ]);
    let facts = extract("a.py", &source);
    let refs = of_kind(&facts, TypeRef);
    assert_eq!(
        refs.iter().map(|s| show(&source, s)).collect::<Vec<_>>(),
        [
            "type-ref Job «Job»",
            "type-ref mod.Job «mod.Job»",
            "type-ref Optional «Optional»",
            "type-ref Job «Job»",
            "type-ref Result «Result»",
        ]
    );
    // the site is the name inside the quotes
    assert_eq!(refs[0].site, Span::new(1, 11, 1, 13));
}

#[test]
fn literal_arguments_and_annotated_metadata_are_values_not_types() {
    let source = src(&[
        "def f(a: Literal['A', 'B'], b: Annotated[Job, Field(gt=limit), 'meta'], c: typing.Literal['x']): ...",
    ]);
    assert_eq!(
        sites_of(&source, &[TypeRef]),
        [
            "type-ref Literal «Literal»",
            "type-ref Annotated «Annotated»",
            "type-ref Job «Job»",
            "type-ref typing.Literal «typing.Literal»",
        ]
    );
}

#[test]
fn type_parameters_pep_695_are_declarations_their_uses_are_references() {
    let source = src(&[
        "class Box[T](Base[T]):",
        "    items: list[T]",
        "def first[T](xs: list[T]) -> T: ...",
    ]);
    assert_eq!(
        sites_of(&source, &[TypeRef]),
        [
            "type-ref T «T»",
            "type-ref list «list»",
            "type-ref T «T»",
            "type-ref list «list»",
            "type-ref T «T»",
            "type-ref T «T»",
        ]
    );
}

#[test]
fn names_in_default_values_and_bodies_are_not_annotations() {
    let source = src(&["def f(a: A = B, *, c=D):", "    return E(F)"]);
    assert_eq!(sites_of(&source, &[TypeRef]), ["type-ref A «A»"]);
}

// ─── Python writes ──────────────────────────────────────────────────────────────────────────────

#[test]
fn attribute_targets_augmented_assignments_and_annotated_ones_the_site_is_the_assignment() {
    let source = src(&[
        "class A:",
        "    def m(self, o):",
        "        self.x = 1",
        "        self.count += 1",
        "        self.y: int = 2",
        "        o.stats.total -= 1",
        "        self.a = self.b = 0",
    ]);
    assert_eq!(
        sites_of(&source, &[Write]),
        [
            "write this.x «self.x = 1»",
            "write this.count «self.count += 1»",
            "write this.y «self.y: int = 2»",
            "write o.stats.total «o.stats.total -= 1»",
            "write this.a «self.a = self.b = 0»",
            "write this.b «self.b = 0»",
        ]
    );
}

#[test]
fn tuple_targets_write_every_attribute_subscripts_and_local_names_are_not_writes() {
    let source = src(&[
        "def f(self, d):",
        "    self.a, (self.b, *self.c) = 1, (2, 3)",
        "    d[0] = 1",
        "    d.items[1] = 2",
        "    local = 3",
        "    local += 1",
        "    a, b = 1, 2",
    ]);
    assert_eq!(
        sites_of(&source, &[Write]),
        [
            "write self.a «self.a, (self.b, *self.c) = 1, (2, 3)»",
            "write self.b «self.a, (self.b, *self.c) = 1, (2, 3)»",
            "write self.c «self.a, (self.b, *self.c) = 1, (2, 3)»",
        ]
    );
}

#[test]
fn module_variables_are_written_through_global_and_by_augmented_assignment_at_module_level() {
    let source = src(&[
        "counter = 0",               // 1
        "counter += 1",              // 2
        "for i in range(3):",        // 3
        "    total = i",             // 4
        "    counter += i",          // 5
        "def bump():",               // 6
        "    global counter, other", // 7
        "    counter += 1",          // 8
        "    other = 2",             // 9
        "    mine = 3",              // 10
        "    mine += 1",             // 11
        "def clean():",              // 12
        "    counter = 1",           // 13
        "    def inner():",          // 14
        "        counter += 1",      // 15
        "class C:",                  // 16
        "    n = 1",                 // 17
        "    n += 1",                // 18
    ]);
    assert_eq!(
        sites_of(&source, &[Write]),
        [
            "write counter «counter += 1»",
            "write counter «counter += i»",
            "write counter «counter += 1»",
            "write other «other = 2»",
        ]
    );
}

#[test]
fn a_write_spanning_more_than_10_lines_is_reported_by_its_target_only() {
    let items = numbered(12, |i| format!("    {i},"));
    let source = src(&lines_of(
        &["def f(self):", "    self.items = ["],
        &items,
        &["    ]"],
    ));
    assert_eq!(
        sites_of(&source, &[Write]),
        ["write self.items «self.items»"]
    );
}

// ─── Python qualifiers and `import a.b.c` ───────────────────────────────────────────────────────

#[test]
fn import_a_b_c_binds_the_dotted_name_qualifiers_starting_with_it_use_it_as_one_root_segment() {
    let source = src(&[
        "import pkg.sub",
        "import pkg.sub.deep",
        "import other",
        "def f():",
        "    pkg.sub.helper()",
        "    pkg.sub.deep.go()",
        "    pkg.sub.deep.Klass().run()",
        "    pkg.top()",
        "    other.sub.x()",
        "    local.pkg.sub.y()",
        "    x: pkg.sub.Thing = 1",
    ]);
    let facts = extract("a.py", &source);
    let rows: Vec<_> = facts
        .sites
        .iter()
        .filter(|s| s.kind == Call || s.kind == TypeRef)
        .map(|s| json!([s.kind, s.qualifier, s.name]))
        .collect();
    assert_eq!(
        json(&rows),
        json!([
            ["call", ["pkg.sub"], "helper"],
            ["call", ["pkg.sub.deep"], "go"],
            ["call", ["pkg.sub.deep", "Klass()"], "run"],
            ["call", ["pkg.sub.deep"], "Klass"],
            ["call", ["pkg"], "top"],
            ["call", ["other", "sub"], "x"],
            ["call", ["local", "pkg", "sub"], "y"],
            ["type-ref", ["pkg.sub"], "Thing"],
        ])
    );
}
