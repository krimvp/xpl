//! Port of `packages/indexer/test/typescript-sites.test.ts`: the sites, imports, exports and type facts the
//! TypeScript pack extracts, `classify_site`, and `resolve_module` for relative specifiers.

mod common;

use std::collections::{BTreeMap, HashSet};

use common::{covered, MemoryRepo};
use regex::Regex;
use serde_json::{json, Value};
use xpl_indexer::languages::types::{
    ClassifiedSite, FileFacts, SiteDraft, SiteKind, Span, TypeFact, TypeFactKind,
};
use xpl_indexer::languages::{LanguagePack, TYPESCRIPT_PACK};

fn src(lines: &[&str]) -> String {
    lines.join("\n") + "\n"
}

/// `kind qualifier.name «covered text»`
fn show(source: &str, s: &SiteDraft) -> String {
    let mut name = s.qualifier.clone();
    name.push(s.name.clone());
    format!(
        "{} {} «{}»",
        s.kind,
        name.join("."),
        covered(source, &s.site)
    )
}

fn sites_of(source: &str, path: &str, kinds: &[&str]) -> Vec<String> {
    let facts = common::extract(path, source);
    facts
        .sites
        .iter()
        .filter(|s| kinds.is_empty() || kinds.contains(&s.kind.to_string().as_str()))
        .map(|s| show(source, s))
        .collect()
}

/// `pack.classifySite(ctx, line, col)` on the parsed `source`.
fn classify(path: &str, source: &str, line: i64, col: i64) -> Option<ClassifiedSite> {
    common::with_tree(path, source, None, |ctx, pack| {
        pack.classify_site(ctx, line, col)
    })
}

fn as_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

fn span_json(span: &Span) -> Value {
    as_json(span)
}

/// The first `count` numbers as argument lines: `Array.from({ length }, (_, i) => `${indent}${i},`)`.
fn numbered(count: usize, indent: &str) -> Vec<String> {
    (0..count).map(|i| format!("{indent}{i},")).collect()
}

fn src_with(head: &[&str], middle: &[String], tail: &[&str]) -> String {
    let mut lines: Vec<&str> = head.to_vec();
    lines.extend(middle.iter().map(String::as_str));
    lines.extend(tail);
    src(&lines)
}

// ─── call sites ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn plain_member_chained_static_and_constructor_calls_the_whole_call_expression_is_the_site() {
    let source = src(&[
        "function f() {",
        "  foo();",
        "  a.b.c(1);",
        "  new Queue(10);",
        "  ns.Klass.create();",
        "  new ns.Thing();",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["call"]),
        [
            "call foo «foo()»",
            "call a.b.c «a.b.c(1)»",
            "call Queue «new Queue(10)»",
            "call ns.Klass.create «ns.Klass.create()»",
            "call ns.Thing «new ns.Thing()»",
        ]
    );
}

#[test]
fn gives_exact_line_and_column_ranges_1_based_inclusive() {
    let facts = common::extract("a.ts", &src(&["function f() {", "  foo(1);", "}"]));
    assert_eq!(facts.sites[0].site, Span::new(2, 3, 2, 8));
}

#[test]
fn normalises_the_receiver_to_this_and_keeps_super() {
    let source = src(&[
        "class A extends B {",
        "  m() {",
        "    this.run();",
        "    this.queue.pop();",
        "    super.m();",
        "    super();",
        "  }",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["call"]),
        [
            "call this.run «this.run()»",
            "call this.queue.pop «this.queue.pop()»",
            "call super.m «super.m()»",
            "call super.constructor «super()»",
        ]
    );
}

#[test]
fn spells_calls_on_call_results_constructors_casts_and_non_null_receivers() {
    let source = src(&[
        "function f() {",
        "  this.pool.lease().run();",
        "  new Foo().bar();",
        "  (x as Foo).baz();",
        "  this.pool!.lease();",
        "  a?.b?.();",
        "  (await this.pool.lease()).run();",
        "  getRunner().start();",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["call"]),
        [
            "call this.pool.lease().run «this.pool.lease().run()»",
            "call this.pool.lease «this.pool.lease()»",
            "call Foo().bar «new Foo().bar()»", // the receiver of bar() is an instance: `Foo()`
            "call Foo «new Foo()»",
            "call :Foo.baz «(x as Foo).baz()»", // ":Foo" = a value of declared type Foo
            "call this.pool.lease «this.pool!.lease()»",
            "call a.b «a?.b?.()»",
            "call this.pool.lease().run «(await this.pool.lease()).run()»",
            "call this.pool.lease «this.pool.lease()»",
            "call getRunner().start «getRunner().start()»",
            "call getRunner «getRunner()»",
        ]
    );
}

#[test]
fn reports_only_the_callee_when_a_call_spans_more_than_10_lines() {
    let args = numbered(12, "    ");
    let source = src_with(
        &["function f() {", "  this.queue.requeue("],
        &args,
        &["  );", "}"],
    );
    assert_eq!(
        sites_of(&source, "a.ts", &["call"]),
        ["call this.queue.requeue «this.queue.requeue»"]
    );
}

#[test]
fn keeps_the_whole_call_when_it_spans_exactly_10_lines_drops_to_the_callee_at_11() {
    let ten = src_with(
        &["function f() {", "  run("],
        &numbered(8, "    "),
        &["  );", "}"],
    );
    assert_eq!(
        sites_of(&ten, "a.ts", &["call"]),
        ["call run «run(⏎    0,⏎    1,⏎    2,⏎    3,⏎    4,⏎    5,⏎    6,⏎    7,⏎  )»"]
    );
    let eleven = src_with(
        &["function f() {", "  run("],
        &numbered(9, "    "),
        &["  );", "}"],
    );
    assert_eq!(sites_of(&eleven, "a.ts", &["call"]), ["call run «run»"]);
}

#[test]
fn uses_only_the_last_member_for_a_callee_that_itself_spans_many_lines_fluent_chains() {
    let args = numbered(12, "      ");
    let source = src_with(
        &["function f() {", "  build("],
        &args,
        &["  )", "    .finish();", "}"],
    );
    let facts = common::extract("a.ts", &source);
    let finish = facts.sites.iter().find(|s| s.name == "finish").unwrap();
    assert_eq!(covered(&source, &finish.site), "finish");
    let build = facts.sites.iter().find(|s| s.name == "build").unwrap();
    assert!(build.site.end_line < finish.site.start_line);
}

#[test]
fn emits_jsx_components_capitalised_names_and_member_tags_as_calls_not_intrinsic_elements() {
    let source = src(&[
        "const x = (",
        "  <div>",
        "    <Header title='a' />",
        "    <ns.Sub>text</ns.Sub>",
        "    <span />",
        "  </div>",
        ");",
    ]);
    assert_eq!(
        sites_of(&source, "x.tsx", &["call"]),
        [
            "call Header «<Header title='a' />»",
            "call ns.Sub «<ns.Sub>»"
        ]
    );
}

#[test]
fn skips_calls_whose_receiver_cannot_be_spelled() {
    let source = src(&[
        "function f() {",
        "  arr[0].run();",
        "  fns[1]();",
        "  (a || b).c();",
        "  ok();",
        "}",
    ]);
    assert_eq!(sites_of(&source, "a.ts", &["call"]), ["call ok «ok()»"]);
}

#[test]
fn decorator_calls_are_call_sites() {
    let source = src(&["@Injectable()", "class S {", "  @Input() name = '';", "}"]);
    assert_eq!(
        sites_of(&source, "a.ts", &["call"]),
        ["call Injectable «Injectable()»", "call Input «Input()»"]
    );
}

// ─── write sites ────────────────────────────────────────────────────────────────────────────────

#[test]
fn assignments_compound_assignments_and_updates_to_names_and_members() {
    let source = src(&[
        "class A {",
        "  m() {",
        "    this.count = 1;",
        "    this.total += 2;",
        "    this.n++;",
        "    counter = 3;",
        "    obj.field = 4;",
        "    a.b.c -= 1;",
        "    [x, y] = [1, 2];",
        "    arr[0] = 1;",
        "  }",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["write"]),
        [
            "write this.count «this.count = 1»",
            "write this.total «this.total += 2»",
            "write this.n «this.n++»",
            "write counter «counter = 3»",
            "write obj.field «obj.field = 4»",
            "write a.b.c «a.b.c -= 1»",
        ]
    );
}

#[test]
fn reports_only_the_target_when_the_assignment_spans_more_than_10_lines() {
    let body: Vec<String> = (0..12).map(|i| format!("    k{i}: {i},")).collect();
    let source = src_with(
        &["function f() {", "  this.config = {"],
        &body,
        &["  };", "}"],
    );
    assert_eq!(
        sites_of(&source, "a.ts", &["write"]),
        ["write this.config «this.config»"]
    );
}

// ─── heritage and type-ref sites ────────────────────────────────────────────────────────────────

#[test]
fn extends_implements_interface_extends_qualified_and_generic() {
    let source = src(&[
        "class A extends Base {}",
        "class B extends ns.Base<T> implements I, ns.J, K<string> {}",
        "interface C extends D, E.F {}",
        "class D2 extends mixin(Base) {}",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["extends", "implements"]),
        [
            "extends Base «Base»",
            "extends ns.Base «ns.Base»",
            "implements I «I»",
            "implements ns.J «ns.J»",
            "implements K «K»",
            "extends D «D»",
            "extends E.F «E.F»",
        ]
    );
}

#[test]
fn a_named_type_in_an_aliass_intersection_is_extended_as_by_an_interface_elsewhere_it_is_a_type_use(
) {
    let source = src(&[
        "type Options = Base & ns.More<T> & { hooks: Hooks };",
        "type Pair = (Left & { left: string }) & Right;",
        "type Either = A | B;",
        "function f(x: P & Q) {}",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["extends", "implements"]),
        [
            "extends Base «Base»",
            "extends ns.More «ns.More»",
            // the outer intersection first
            "extends Right «Right»",
            "extends Left «Left»",
        ]
    );
    let refs = sites_of(&source, "a.ts", &["type-ref"]);
    assert!(refs.contains(&"type-ref Hooks «Hooks»".to_string()));
    assert!(refs.contains(&"type-ref P «P»".to_string()));
    let named = Regex::new("Base|Left|Right").unwrap();
    assert!(!refs.iter().any(|site| named.is_match(site)));
}

#[test]
fn type_references_in_every_position_but_not_declaration_names_type_parameters_or_heritage() {
    let source = src(&[
        "class Box<T extends Base> implements Item {",
        "  private items: Item[] = [];",
        "  add(x: T, y: Other): Promise<Result> {",
        "    const z: Local = null as any;",
        "    return call<Generic>(x) as Cast;",
        "  }",
        "}",
        "type Alias<U> = Foo<U> | ns.Bar;",
        "function guard(x: unknown): x is Guarded {}",
        "let m: { [K in keyof Src]: Val };",
        "type Cond<V> = V extends Array<infer W> ? string : Never;",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["type-ref"]),
        [
            "type-ref Base «Base»",
            "type-ref Item «Item»",
            "type-ref Other «Other»",
            "type-ref Promise «Promise»",
            "type-ref Result «Result»",
            "type-ref Local «Local»",
            "type-ref Generic «Generic»",
            "type-ref Cast «Cast»",
            "type-ref Foo «Foo»",
            "type-ref ns.Bar «ns.Bar»",
            "type-ref Guarded «Guarded»",
            "type-ref Src «Src»",
            "type-ref Val «Val»",
            "type-ref Array «Array»",
            "type-ref Never «Never»",
        ]
    );
}

// ─── imports ────────────────────────────────────────────────────────────────────────────────────

#[test]
fn bindings_for_default_named_aliased_namespace_type_only_require_and_await_import_forms() {
    let source = src(&[
        "import def, { a, b as c, type D, type E as F } from './mod';",
        "import * as ns from '../ns.js';",
        "import type { T } from './types';",
        "import type X from './x';",
        "import fs = require('fs');",
        "const req = require('./req');",
        "const { r1, r2: r3 } = require('./destructured');",
        "const dyn = await import('./dyn');",
        "const { d1, d2: d3 } = await import('./dyn-destructured');",
    ]);
    let facts = common::extract("a.ts", &source);
    let bindings: Vec<String> = facts
        .imports
        .iter()
        .map(|i| {
            format!(
                "{} <- {} {} «{}»",
                i.local_name,
                i.module,
                i.imported_name.as_deref().unwrap_or("(module)"),
                covered(&source, &i.site)
            )
        })
        .collect();
    assert_eq!(
        bindings,
        [
            "def <- ./mod default «def»",
            "a <- ./mod a «a»",
            "c <- ./mod b «b as c»",
            "D <- ./mod D «type D»",
            "F <- ./mod E «type E as F»",
            "ns <- ../ns.js (module) «* as ns»",
            "T <- ./types T «T»",
            "X <- ./x default «X»",
            "fs <- fs (module) «fs = require('fs')»",
            "req <- ./req (module) «req = require('./req')»",
            "r1 <- ./destructured r1 «r1»",
            "r3 <- ./destructured r2 «r2: r3»",
            "dyn <- ./dyn (module) «dyn = await import('./dyn')»",
            "d1 <- ./dyn-destructured d1 «d1»",
            "d3 <- ./dyn-destructured d2 «d2: d3»",
        ]
    );
}

#[test]
fn imports_without_bindings_are_import_sites_named_by_the_specifier() {
    let source = src(&[
        "import './side-effect';",
        "async function f() {",
        "  await import('./dyn');",
        "  require('./bare');",
        "  const n = require(dynamicName);",
        "}",
    ]);
    assert_eq!(
        sites_of(&source, "a.ts", &["import"]),
        [
            "import ./side-effect «import './side-effect';»",
            "import ./dyn «import('./dyn')»",
            "import ./bare «require('./bare')»",
        ]
    );
}

#[test]
fn type_only_bindings_are_flagged_import_type_type_a_default_and_namespace_forms() {
    let source = src(&[
        "import type { A } from './a';",
        "import { type B, C, type D as E } from './b';",
        "import type F from './f';",
        "import type * as ns from './n';",
        "import type G, { H } from './g';",
        "import def, * as all from './all';",
    ]);
    let facts = common::extract("a.ts", &source);
    let names: Vec<String> = facts
        .imports
        .iter()
        .map(|i| {
            format!(
                "{}{}",
                i.local_name,
                if i.type_only { " (type)" } else { "" }
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            "A (type)",
            "B (type)",
            "C",
            "E (type)",
            "F (type)",
            "ns (type)",
            "G (type)",
            "H (type)",
            "def",
            "all",
        ]
    );
}

#[test]
fn type_only_re_exports_are_flagged_too_including_export_type_star_which_the_grammar_reads_as_an_error(
) {
    let source = src(&[
        "export type { A } from './a';",
        "export { type B, C } from './b';",
        "export type * from './star';",
        "export type * as ns from './ns';",
        "export * from './star2';",
        "export type { Local };",
    ]);
    let facts = common::extract("a.ts", &source);
    let exports: Vec<String> = facts
        .exports
        .iter()
        .map(|e| {
            format!(
                "{}{} <- {}",
                e.name,
                if e.type_only { " (type)" } else { "" },
                e.module.as_deref().unwrap_or("-")
            )
        })
        .collect();
    assert_eq!(
        exports,
        [
            "A (type) <- ./a",
            "B (type) <- ./b",
            "C <- ./b",
            "* (type) <- ./star",
            "ns (type) <- ./ns",
            "* <- ./star2",
            "Local (type) <- -",
        ]
    );
}

#[test]
fn does_not_report_a_require_binding_twice() {
    let facts = common::extract("a.js", &src(&["const x = require('./x');"]));
    assert_eq!(facts.imports.len(), 1);
    assert_eq!(
        facts
            .sites
            .iter()
            .filter(|s| s.kind == SiteKind::Import)
            .count(),
        0
    );
}

#[test]
fn export_facts_default_aliases_renames_and_re_exports() {
    let source = src(&[
        "export { a, c as d } from './re';",
        "export * from './star';",
        "export * as nsx from './nsx';",
        "export { local as default };",
        "export type { T };",
        "export { local1, local2 as renamed };",
        "export default class Foo {}",
    ]);
    let facts = common::extract("a.ts", &source);
    let exports: Vec<Value> = facts
        .exports
        .iter()
        .map(|e| {
            let mut value = as_json(e);
            if let Some(site) = &e.site {
                value["site"] = json!(covered(&source, site));
            }
            value
        })
        .collect();
    assert_eq!(
        Value::Array(exports),
        json!([
            { "name": "a", "module": "./re", "importedName": "a", "site": "a" },
            { "name": "d", "module": "./re", "importedName": "c", "site": "c as d" },
            { "name": "*", "module": "./star", "site": "export * from './star';" },
            { "name": "nsx", "module": "./nsx", "site": "export * as nsx from './nsx';" },
            { "name": "default", "localName": "local" },
            { "name": "T", "localName": "T", "typeOnly": true },
            { "name": "local1", "localName": "local1" },
            { "name": "renamed", "localName": "local2" },
            { "name": "default", "localName": "Foo" },
        ])
    );
    let identifier = common::extract("b.ts", &src(&["const foo = 1;", "export default foo;"]));
    assert_eq!(
        as_json(&identifier.exports),
        json!([{ "name": "default", "localName": "foo" }])
    );
}

// ─── type facts ─────────────────────────────────────────────────────────────────────────────────

fn sorted(mut list: Vec<String>) -> Vec<String> {
    list.sort_by(|a, b| xpl_core::util::cmp(a, b));
    list
}

fn fact_lines(source: &str) -> Vec<String> {
    let facts = common::extract("a.ts", source);
    sorted(
        facts
            .type_facts
            .iter()
            .map(|f: &TypeFact| {
                let init = f.init_call.as_ref().map_or_else(String::new, |call| {
                    let mut name = call.qualifier.clone();
                    name.push(call.name.clone());
                    format!("= {}()", name.join("."))
                });
                format!(
                    "{} {}.{} : {}{}",
                    f.kind,
                    if f.scope_path.is_empty() {
                        "<module>"
                    } else {
                        &f.scope_path
                    },
                    f.name,
                    f.type_name.as_deref().unwrap_or(""),
                    init
                )
            })
            .collect(),
    )
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn fields_parameters_returns_and_locals_the_examples_of_the_spec() {
    let source = src(&[
        "class Runner {",
        "  private readonly queue: Queue;",
        "  async dispatch(job: Job): Promise<void> {",
        "    const worker = await this.pool.lease();",
        "    const q = new Queue(1);",
        "    const n: Config = load();",
        "  }",
        "}",
        "class WorkerPool {",
        "  lease(): Promise<Worker> { return p; }",
        "}",
    ]);
    assert_eq!(
        fact_lines(&source),
        sorted(strings(&[
            "field Runner.queue : Queue",             // field `Runner.queue: Queue`
            "return WorkerPool.lease.lease : Worker", // `WorkerPool.lease` returns Worker (Promise unwrapped)
            "param Runner.dispatch.job : Job",
            "local Runner.dispatch.worker : = this.pool.lease()", // initialised by `this.pool.lease()`
            "local Runner.dispatch.q : Queue",                    // `new Queue()`
            "local Runner.dispatch.n : Config", // an annotation beats the initialiser
        ]))
    );
}

#[test]
fn unwraps_promise_for_returns_only_strips_generics_reduces_t_or_undefined() {
    let source = src(&[
        "class A {",
        "  a(): Promise<Worker> { return x; }",
        "  b(): Worker[] { return x; }",
        "  c(): Awaited<Promise<Item>> { return x; }",
        "  d: Promise<Worker>;",
        "  e: Repo<User>;",
        "  f: Worker | undefined;",
        "  g: Worker | null | undefined;",
        "  h: Worker | Other;",
        "  i: ns.Deep.Type;",
        "  j?: string;",
        "  k: (a: number) => void;",
        "  l(): this { return this; }",
        "  m(): void {}",
        "}",
    ]);
    let facts = common::extract("a.ts", &source);
    let by_key: BTreeMap<String, Option<String>> = facts
        .type_facts
        .iter()
        .map(|t| {
            (
                format!("{}:{}.{}", t.kind, t.scope_path, t.name),
                t.type_name.clone(),
            )
        })
        .collect();
    for (key, type_name) in [
        ("return:A.a.a", "Worker"),
        ("return:A.b.b", "Array"),
        ("return:A.c.c", "Item"),
        ("field:A.d", "Promise"),
        ("field:A.e", "Repo"),
        ("field:A.f", "Worker"),
        ("field:A.g", "Worker"),
        ("field:A.i", "ns.Deep.Type"),
        ("field:A.j", "string"),
        ("return:A.l.l", "this"),
    ] {
        assert_eq!(by_key.get(key), Some(&Some(type_name.to_string())), "{key}");
    }
    assert_eq!(by_key.get("field:A.h").cloned().flatten(), None);
    assert_eq!(by_key.get("field:A.k").cloned().flatten(), None);
    assert_eq!(by_key.get("return:A.m.m").cloned().flatten(), None); // void carries no information
}

#[test]
fn parameter_properties_are_fields_of_the_class_constructor_assignments_infer_field_types() {
    let source = src(&[
        "class Svc {",
        "  declared: Declared;",
        "  constructor(private readonly pool: WorkerPool, public config: Config, plain: Plain) {",
        "    this.a = new Alpha();",
        "    this.b = plain;",
        "    this.declared = new Other();",
        "    this.c = makeC();",
        "  }",
        "}",
    ]);
    let facts = common::extract("a.ts", &source);
    let fields: Vec<String> = facts
        .type_facts
        .iter()
        .filter(|t| t.kind == TypeFactKind::Field)
        .map(|t| {
            format!(
                "{}:{}{}",
                t.name,
                t.type_name.as_deref().unwrap_or(""),
                t.init_call
                    .as_ref()
                    .map_or_else(String::new, |call| format!("={}()", call.name))
            )
        })
        .collect();
    assert_eq!(
        sorted(fields),
        [
            "a:Alpha",
            "b:Plain",
            "c:=makeC()",
            "config:Config",
            "declared:Declared",
            "pool:WorkerPool",
        ]
    );
    let params: Vec<String> = facts
        .type_facts
        .iter()
        .filter(|t| t.kind == TypeFactKind::Param)
        .map(|t| format!("{}.{}", t.scope_path, t.name))
        .collect();
    assert_eq!(
        sorted(params),
        [
            "Svc.constructor.config",
            "Svc.constructor.plain",
            "Svc.constructor.pool",
        ]
    );
}

#[test]
fn module_level_variables_are_locals_of_the_module_scope() {
    let source = src(&[
        "const queue: Queue = create();",
        "export const runner = new Runner();",
        "const n = getN();",
    ]);
    assert_eq!(
        fact_lines(&source),
        sorted(strings(&[
            "local <module>.queue : Queue",
            "local <module>.runner : Runner",
            "local <module>.n : = getN()",
        ]))
    );
}

#[test]
fn locals_and_parameters_of_functions_declared_as_consts_are_scoped_to_that_function() {
    let source = src(&[
        "const run = (job: Job) => {",
        "  const w = new Worker();",
        "  w.go();",
        "};",
    ]);
    assert_eq!(
        fact_lines(&source),
        ["local run.w : Worker", "param run.job : Job"]
    );
}

#[test]
fn does_not_attribute_parameters_of_function_types_or_overload_signatures_to_anyone() {
    let source = src(&[
        "type Fn = (message: string) => void;",
        "function over(a: string): void;",
        "function over(a: number): void;",
        "function over(a: any): void {}",
        "interface I { m(x: Foo): void }",
    ]);
    // `a: any` has no usable type; only the interface method's parameter belongs to a symbol.
    assert_eq!(fact_lines(&source), ["param I.m.x : Foo"]);
}

#[test]
fn literals_and_casts_give_evident_local_types_type_parameters_give_none() {
    let source = src(&[
        "function f<T>(x: T, y: string) {",
        "  const s = 'text';",
        "  const n = 5;",
        "  const list = [1];",
        "  const c = thing as Widget;",
        "  const t: T = x;",
        "}",
    ]);
    assert_eq!(
        fact_lines(&source),
        sorted(strings(&[
            "param f.y : string",
            "local f.s : string",
            "local f.n : number",
            "local f.list : Array",
            "local f.c : Widget",
        ]))
    );
}

#[test]
fn aliases_property_reads_identifiers_this_become_receiver_chains() {
    let source = src(&[
        "class A {",
        "  m(p: Param) {",
        "    const q = this.queue;",
        "    const i = this.model.index;",
        "    const s = this;",
        "    const again = q;",
        "    const called = this.pool.lease();",
        "  }",
        "}",
    ]);
    let facts = common::extract("a.ts", &source);
    let local = |name: &str| -> &TypeFact {
        facts
            .type_facts
            .iter()
            .find(|t| t.kind == TypeFactKind::Local && t.name == name)
            .unwrap()
    };
    assert_eq!(local("q").init_chain, Some(strings(&["this", "queue"])));
    assert_eq!(
        local("i").init_chain,
        Some(strings(&["this", "model", "index"]))
    );
    assert_eq!(local("s").init_chain, Some(strings(&["this"])));
    assert_eq!(local("again").init_chain, Some(strings(&["q"])));
    assert_eq!(
        as_json(&local("called").init_call),
        json!({ "qualifier": ["this", "pool"], "name": "lease" })
    );
    assert_eq!(local("called").init_chain, None);
}

#[test]
fn returns_of_arrow_functions_with_an_expression_body_are_inferred_from_new_and_calls() {
    let source = src(&[
        "const make = () => new Widget();",
        "const load = () => fetchThing();",
    ]);
    let facts = common::extract("a.ts", &source);
    assert_eq!(
        as_json(&facts.type_facts),
        json!([
            { "scopePath": "make", "name": "make", "kind": "return", "typeName": "Widget" },
            {
                "scopePath": "load",
                "name": "load",
                "kind": "return",
                "initCall": { "qualifier": [], "name": "fetchThing" },
            },
        ])
    );
}

// ─── classifySite agrees with the sites `extract` emits ─────────────────────────────────────────

fn classify_source() -> String {
    src(&[
        "import { Queue, type Job } from './queue';",      // 1
        "import * as ns from './ns';",                     // 2
        "import def from './def';",                        // 3
        "export { Queue as Q2 } from './queue';",          // 4
        "class Runner extends Base implements Iface {",    // 5
        "  private queue: Queue;",                         // 6
        "  private map: Map<string, Job> = new Map();",    // 7
        "  constructor(queue: Queue) {",                   // 8
        "    super();",                                    // 9
        "    this.queue = queue;",                         // 10
        "  }",                                             // 11
        "  async run(job: Job): Promise<void> {",          // 12
        "    const w = await this.pool.lease();",          // 13
        "    w.run(job);",                                 // 14
        "    this.count++;",                               // 15
        "    counter = 1;",                                // 16
        "    ns.helper(new ns.Thing(), def);",             // 17
        "    const x = <Widget prop={1}>text</Widget>;",   // 18
        "    this.queue.requeue(",                         // 19
        "      job,",                                      // 20
        "    );",                                          // 21
        "  }",                                             // 22
        "}",                                               // 23
        "interface Sub extends Parent {}",                 // 24
        "let v: ns.Type = undefined as unknown as Other;", // 25
    ])
}

#[test]
fn every_emitted_call_extends_implements_type_ref_write_site_is_found_by_classify_site() {
    let source = classify_source();
    let key = |kind: SiteKind, s: &Span| {
        format!(
            "{kind} {}:{}-{}:{}",
            s.start_line, s.start_col, s.end_line, s.end_col
        )
    };
    let (facts, classified): (FileFacts, HashSet<String>) =
        common::with_tree("a.tsx", &source, None, |ctx, pack| {
            let mut found = HashSet::new();
            let identifiers = ctx.tree.root_node().descendants_of_type(&[
                "identifier",
                "property_identifier",
                "type_identifier",
                "private_property_identifier",
                "shorthand_property_identifier",
                "super",
            ]);
            for node in identifiers {
                let start = node.start_position();
                let r = pack.classify_site(ctx, start.row as i64 + 1, start.column as i64 + 1);
                if let Some(r) = r {
                    found.insert(key(r.kind, &r.site));
                }
            }
            (pack.extract(ctx).unwrap(), found)
        });
    let missing: Vec<String> = facts
        .sites
        .iter()
        .filter(|s| s.kind != SiteKind::Import)
        .filter(|s| !classified.contains(&key(s.kind, &s.site)))
        .map(|s| show(&source, s))
        .collect();
    assert_eq!(missing, Vec::<String>::new());
    assert!(facts.sites.len() > 20);
}

#[test]
fn classifies_import_specifiers_including_re_exports_with_the_bindings_span() {
    let source = classify_source();
    let facts = common::extract("a.ts", &source);
    let at = |line: i64, col: i64| classify("a.ts", &source, line, col);
    for b in &facts.imports {
        // Position of the identifier a SCIP occurrence would point at: the imported (else local) name in
        // the site.
        let text = covered(&source, &b.site);
        let name = match b.imported_name.as_deref() {
            Some(imported) if imported != "default" => imported,
            _ => &b.local_name,
        };
        let found = Regex::new(&format!(r"\b{name}\b"))
            .unwrap()
            .find(&text)
            .unwrap();
        let (line, col) = (b.site.start_line, b.site.start_col + found.start() as i64);
        // `import { type Job }` is a type reference, like `import type`: the kind follows the statement's
        // syntax
        assert_eq!(
            as_json(&at(line, col)),
            json!({
                "kind": if b.type_only { "type-ref" } else { "import" },
                "site": span_json(&b.site),
            }),
            "{}",
            b.local_name
        );
    }
    let type_only: Vec<&str> = facts
        .imports
        .iter()
        .filter(|b| b.type_only)
        .map(|b| b.local_name.as_str())
        .collect();
    assert_eq!(type_only, ["Job"]);
    let reexport = facts.exports.iter().find(|e| e.module.is_some()).unwrap();
    let site = reexport.site.unwrap();
    assert_eq!(
        as_json(&at(site.start_line, site.start_col)),
        json!({ "kind": "import", "site": span_json(&site) })
    );
}

#[test]
fn classifies_the_specifiers_of_type_only_imports_and_re_exports_as_type_references_run_time_ones_as_imports(
) {
    let text = src(&[
        "import type { A } from './a';",    // 1
        "import { type B, C } from './b';", // 2
        "import type * as ns from './n';",  // 3
        "export type { D } from './d';",    // 4
        "export { type E, F } from './e';", // 5
        "import { G } from './g';",         // 6
    ]);
    let at = |line: i64, col: i64| classify("a.ts", &text, line, col);
    let lines: Vec<&str> = text.split('\n').collect();
    let col_of = |line: usize, needle: &str| lines[line - 1].find(needle).unwrap() as i64 + 1;
    let kind_at = |line: usize, needle: &str| at(line as i64, col_of(line, needle)).map(|c| c.kind);
    assert_eq!(kind_at(1, "A"), Some(SiteKind::TypeRef));
    assert_eq!(kind_at(2, "B"), Some(SiteKind::TypeRef));
    assert_eq!(kind_at(2, "C"), Some(SiteKind::Import));
    assert_eq!(kind_at(4, "D"), Some(SiteKind::TypeRef));
    assert_eq!(kind_at(5, "E"), Some(SiteKind::TypeRef));
    assert_eq!(kind_at(5, "F"), Some(SiteKind::Import));
    assert_eq!(kind_at(6, "G"), Some(SiteKind::Import));
    // The quoted module of a type-only statement is a type reference (the mapper drops it when names are
    // imported); a run-time statement's is not classified (the mapper makes it an import).
    assert_eq!(kind_at(3, "'./n'"), Some(SiteKind::TypeRef));
    assert_eq!(kind_at(1, "'./a'"), Some(SiteKind::TypeRef));
    assert_eq!(kind_at(6, "'./g'"), None);
    assert_eq!(
        at(3, col_of(3, "'./n'")).map(|c| c.site),
        Some(Span::new(3, 26, 3, 30))
    );
}

#[test]
fn reads_are_classified_bare_names_flagged_declarations_punctuation_and_positions_outside_the_file_are_nothing(
) {
    let source = src(&[
        "class A {",
        "  m(job: Job) {",
        "    const w = job;",
        "    w.run(job, other);",
        "  }",
        "}",
        "const o = { other };",
    ]);
    let at = |line: i64, col: i64| classify("a.ts", &source, line, col);
    let is = |line: i64, col: i64, kind: SiteKind, bare: bool| {
        let site = at(line, col).unwrap_or_else(|| panic!("nothing at {line}:{col}"));
        assert_eq!((site.kind, site.bare), (kind, bare), "{line}:{col}");
    };
    assert_eq!(at(1, 7), None); // class name (declaration)
    assert_eq!(at(2, 3), None); // method name (declaration)
    assert_eq!(at(2, 5), None); // parameter name (declaration)
    assert_eq!(at(3, 11), None); // `w` (declaration)
    assert_eq!(
        as_json(&at(3, 15)),
        json!({
            "kind": "read",
            "site": { "startLine": 3, "startCol": 15, "endLine": 3, "endCol": 17 },
            "bare": true,
        })
    ); // `job`: a name in a value position; SCIP says it is a parameter, and the mapper drops it
    is(4, 5, SiteKind::Read, true); // receiver `w`
    assert_eq!(at(4, 7).map(|c| c.kind), Some(SiteKind::Call)); // `run`
    is(4, 11, SiteKind::Read, true); // argument `job`
    is(4, 16, SiteKind::Read, true); // argument `other`
    is(7, 13, SiteKind::Read, true); // shorthand `{ other }`
    assert_eq!(at(4, 6), None); // the `.` punctuation
    assert_eq!(at(99, 1), None); // outside the file
}

#[test]
fn classifies_the_specific_kinds() {
    let source = classify_source();
    let at = |line: i64, col: i64| classify("a.tsx", &source, line, col);
    let kind = |line: i64, col: i64| at(line, col).map(|c| c.kind);
    assert_eq!(
        as_json(&at(5, 22)),
        json!({
            "kind": "extends",
            "site": { "startLine": 5, "startCol": 22, "endLine": 5, "endCol": 25 },
        })
    );
    assert_eq!(kind(5, 40), Some(SiteKind::Implements));
    assert_eq!(kind(24, 23), Some(SiteKind::Extends));
    assert_eq!(kind(6, 19), Some(SiteKind::TypeRef));
    assert_eq!(kind(10, 10), Some(SiteKind::Write)); // this.queue = queue
    assert_eq!(kind(15, 10), Some(SiteKind::Write)); // this.count++
    assert_eq!(kind(16, 5), Some(SiteKind::Write)); // counter = 1
    assert_eq!(kind(17, 8), Some(SiteKind::Call)); // ns.helper(...)
    assert_eq!(kind(18, 16), Some(SiteKind::Call)); // <Widget ...>
    assert_eq!(kind(9, 5), Some(SiteKind::Call)); // super()
                                                  // A multi-line call is classified with the same site as `extract` (the whole call, 3 lines)
    assert_eq!(
        as_json(&at(19, 17)),
        json!({
            "kind": "call",
            "site": { "startLine": 19, "startCol": 5, "endLine": 21, "endCol": 5 },
        })
    );
}

// ─── resolveModule (TypeScript) ─────────────────────────────────────────────────────────────────

fn resolve(spec: &str, from: &str, paths: &[&str]) -> Vec<String> {
    TYPESCRIPT_PACK.resolve_module(spec, from, &MemoryRepo::of_paths("/x", paths))
}

const NONE: [&str; 0] = [];

#[test]
fn resolves_relative_specifiers_with_extension_probing() {
    let files = [
        "src/a.ts",
        "src/b.ts",
        "src/c.tsx",
        "src/d.d.ts",
        "src/e.js",
        "src/f.json",
        "lib/x.ts",
    ];
    assert_eq!(resolve("./b", "src/a.ts", &files), ["src/b.ts"]);
    assert_eq!(resolve("./c", "src/a.ts", &files), ["src/c.tsx"]);
    assert_eq!(resolve("./d", "src/a.ts", &files), ["src/d.d.ts"]);
    assert_eq!(resolve("./e", "src/a.ts", &files), ["src/e.js"]);
    assert_eq!(resolve("./f.json", "src/a.ts", &files), ["src/f.json"]);
    assert_eq!(resolve("../lib/x", "src/a.ts", &files), ["lib/x.ts"]);
    assert_eq!(resolve("./b.ts", "src/a.ts", &files), ["src/b.ts"]);
    assert_eq!(resolve("./missing", "src/a.ts", &files), NONE);
}

#[test]
fn rewrites_js_jsx_mjs_cjs_specifiers_to_their_typescript_sources() {
    let files = [
        "src/a.ts",
        "src/b.ts",
        "src/c.tsx",
        "src/m.mts",
        "src/k.cts",
        "src/both.js",
        "src/both.ts",
    ];
    assert_eq!(resolve("./b.js", "src/a.ts", &files), ["src/b.ts"]);
    assert_eq!(resolve("./c.js", "src/a.ts", &files), ["src/c.tsx"]);
    assert_eq!(resolve("./c.jsx", "src/a.ts", &files), ["src/c.tsx"]);
    assert_eq!(resolve("./m.mjs", "src/a.ts", &files), ["src/m.mts"]);
    assert_eq!(resolve("./k.cjs", "src/a.ts", &files), ["src/k.cts"]);
    // an existing .js file wins over the TypeScript source with the same stem; both are candidates
    assert_eq!(
        resolve("./both.js", "src/a.ts", &files),
        ["src/both.js", "src/both.ts"]
    );
}

#[test]
fn probes_directory_indexes_dot_and_dot_dot_a_file_beats_a_directory_of_the_same_name() {
    let files = [
        "src/a.ts",
        "src/util/index.ts",
        "src/pkg/index.tsx",
        "index.ts",
        "src/lib.ts",
        "src/lib/index.ts",
    ];
    assert_eq!(resolve("./util", "src/a.ts", &files), ["src/util/index.ts"]);
    assert_eq!(
        resolve("./util/", "src/a.ts", &files),
        ["src/util/index.ts"]
    );
    assert_eq!(resolve("./pkg", "src/a.ts", &files), ["src/pkg/index.tsx"]);
    assert_eq!(resolve("..", "src/a.ts", &files), ["index.ts"]);
    assert_eq!(resolve(".", "src/a.ts", &files), NONE); // src/index.* does not exist
    assert_eq!(resolve("./lib", "src/a.ts", &files), ["src/lib.ts"]);
    assert_eq!(resolve("./lib/", "src/a.ts", &files), ["src/lib/index.ts"]);
}

#[test]
fn treats_bare_specifiers_node_builtins_and_paths_leaving_the_repository_as_external() {
    let files = ["src/a.ts", "react.ts", "node_modules/x/index.ts"];
    assert_eq!(resolve("react", "src/a.ts", &files), NONE);
    assert_eq!(resolve("node:fs", "src/a.ts", &files), NONE);
    assert_eq!(resolve("@scope/pkg", "src/a.ts", &files), NONE);
    assert_eq!(resolve("/abs/path", "src/a.ts", &files), NONE);
    assert_eq!(resolve("../../outside", "src/a.ts", &files), NONE);
    assert_eq!(resolve("~/alias", "src/a.ts", &files), NONE);
}

#[test]
fn finds_assets_and_dotted_names_ignoring_query_strings_and_hashes() {
    let files = ["src/a.ts", "src/style.css", "src/foo.service.ts"];
    assert_eq!(
        resolve("./style.css?inline", "src/a.ts", &files),
        ["src/style.css"]
    );
    assert_eq!(
        resolve("./style.css#x", "src/a.ts", &files),
        ["src/style.css"]
    );
    assert_eq!(
        resolve("./foo.service", "src/a.ts", &files),
        ["src/foo.service.ts"]
    );
}
