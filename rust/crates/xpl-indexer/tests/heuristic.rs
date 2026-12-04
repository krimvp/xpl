//! Port of `packages/indexer/test/heuristic.test.ts`.
//!
//! `seam_case` stands in for `indexFiles`: it runs the port on what TypeScript's resolver, HTTP pass and
//! resource pass were given for the files of the test, fails where an answer differs from TypeScript's, and
//! returns the references of TypeScript's index for the assertions below (`tests/common/mod.rs`). When
//! `build_index` is ported, `seam_case` gives way to it and nothing else here changes.

mod common;

use common::{seam_case, src};
use serde_json::json;

const NONE: [&str; 0] = [];

/// Index `files` (no git, heuristic only) and return every reference as `from -> to (kind)`.
fn refs(files: &[(&str, String)], kind: Option<&str>) -> Vec<String> {
    seam_case(files).ref_triples(kind)
}

fn contains(refs: &[String], wanted: &str) {
    assert!(
        refs.iter().any(|r| r == wanted),
        "{wanted} is not in {refs:#?}"
    );
}

fn lacks(refs: &[String], unwanted: &str) {
    assert!(
        !refs.iter().any(|r| r == unwanted),
        "{unwanted} is in {refs:#?}"
    );
}

fn queue_ts() -> String {
    src(&[
        "export class Queue {",                                  // 1
        "  push(x: number): void {}",                            // 2
        "  pop(): number { return 1; }",                         // 3
        "  requeue(x: number): void {}",                         // 4
        "  static create(): Queue { return undefined as any; }", // 5
        "}",
    ])
}

// ─── imports ───
#[test]
fn named_imports_point_at_the_imported_symbol_type_only_imports_too_as_type_references() {
    let r = refs(
        &[
            (
                "src/a.ts",
                src(&[
                    "import { Foo, type Bar as Baz } from './b';",
                    "import type { T } from './b';",
                ]),
            ),
            (
                "src/b.ts",
                src(&[
                    "export class Foo {}",
                    "export interface Bar {}",
                    "export type T = string;",
                ]),
            ),
        ],
        None,
    );
    assert_eq!(
        r,
        [
            "src/a.ts# -> src/b.ts#Foo (import)",
            "src/a.ts# -> src/b.ts#Bar (type-ref)",
            "src/a.ts# -> src/b.ts#T (type-ref)",
        ]
    );
}

#[test]
fn type_only_default_namespace_and_re_export_forms_are_type_references_too_run_time_ones_stay_imports(
) {
    let r = refs(
        &[
            (
                "a.ts",
                src(&[
                    "import type D from './d';",
                    "import type * as ns from './n';",
                    "import E from './e';",
                    "import * as rt from './n';",
                    "export type { T } from './t';",
                    "export { type U, V } from './t';",
                    "export type * from './star';",
                    "export type * as sns from './star';",
                    "export * from './star2';",
                ]),
            ),
            ("d.ts", "export default class D {}\n".to_string()),
            ("n.ts", "export const x = 1;\n".to_string()),
            ("e.ts", "export default class E {}\n".to_string()),
            (
                "t.ts",
                src(&[
                    "export type T = string;",
                    "export type U = number;",
                    "export const V = 1;",
                ]),
            ),
            ("star.ts", "export const s = 1;\n".to_string()),
            ("star2.ts", "export const s2 = 1;\n".to_string()),
        ],
        None,
    );
    assert_eq!(
        r,
        [
            "a.ts# -> d.ts#D (type-ref)",
            "a.ts# -> n.ts# (type-ref)",
            "a.ts# -> e.ts#E (import)",
            "a.ts# -> n.ts# (import)",
            "a.ts# -> t.ts#T (type-ref)",
            "a.ts# -> t.ts#U (type-ref)",
            "a.ts# -> t.ts#V (import)",
            "a.ts# -> star.ts# (type-ref)",
            "a.ts# -> star.ts# (type-ref)",
            "a.ts# -> star2.ts# (import)",
        ]
    );
}

#[test]
fn namespace_imports_and_side_effect_imports_point_at_the_module_scope() {
    let r = refs(
        &[
            (
                "a.ts",
                src(&[
                    "import * as ns from './b';",
                    "import './c';",
                    "import('./d');",
                    "const e = require('./e');",
                ]),
            ),
            ("b.ts", "export const x = 1;\n".to_string()),
            ("c.ts", "console.log(1);\n".to_string()),
            ("d.ts", "export {};\n".to_string()),
            ("e.ts", "export {};\n".to_string()),
        ],
        Some("import"),
    );
    assert_eq!(
        r,
        [
            "a.ts# -> b.ts# (import)",
            "a.ts# -> c.ts# (import)",
            "a.ts# -> d.ts# (import)",
            "a.ts# -> e.ts# (import)",
        ]
    );
}

#[test]
fn a_destructured_await_import_or_require_inside_a_function_binds_its_names_so_their_calls_resolve()
{
    let r = refs(
        &[
            (
                "cli.ts",
                src(&[
                    "export async function dev() {",
                    "  const { createServer } = await import('./server');",
                    "  createServer();",
                    "}",
                    "export function build() {",
                    "  const { run: go } = require('./build');",
                    "  go();",
                    "}",
                ]),
            ),
            (
                "server/index.ts",
                "export function createServer() {}\n".to_string(),
            ),
            ("build.ts", "export function run() {}\n".to_string()),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "cli.ts#dev -> server/index.ts#createServer (call)",
            "cli.ts#build -> build.ts#run (call)",
        ]
    );
}

#[test]
fn default_imports_resolve_to_the_named_default_export_an_anonymous_default_symbol_or_the_module() {
    let r = refs(
        &[
            (
                "a.ts",
                src(&[
                    "import A from './named';",
                    "import B from './anon';",
                    "import C from './alias';",
                    "import D from './plain';",
                ]),
            ),
            ("named.ts", "export default class Named {}\n".to_string()),
            ("anon.ts", "export default function () {}\n".to_string()),
            (
                "alias.ts",
                src(&["class Inner {}", "export default Inner;"]),
            ),
            ("plain.ts", "export const x = 1;\n".to_string()),
        ],
        Some("import"),
    );
    assert_eq!(
        r,
        [
            "a.ts# -> named.ts#Named (import)",
            "a.ts# -> anon.ts#default (import)",
            "a.ts# -> alias.ts#Inner (import)",
            "a.ts# -> plain.ts# (import)",
        ]
    );
}

#[test]
fn resolves_js_specifiers_to_typescript_sources_extensionless_paths_and_directory_indexes() {
    let r = refs(
        &[
            (
                "src/a.ts",
                src(&[
                    "import { one } from './one.js';",
                    "import { two } from './two';",
                    "import { three } from './three';",
                    "import { four } from './four.ts';",
                    "import { ext } from 'external';",
                ]),
            ),
            ("src/one.ts", "export const one = 1;\n".to_string()),
            ("src/two.tsx", "export const two = 2;\n".to_string()),
            (
                "src/three/index.ts",
                "export const three = 3;\n".to_string(),
            ),
            ("src/four.ts", "export const four = 4;\n".to_string()),
        ],
        Some("import"),
    );
    assert_eq!(
        r,
        [
            "src/a.ts# -> src/one.ts#one (import)",
            "src/a.ts# -> src/two.tsx#two (import)",
            "src/a.ts# -> src/three/index.ts#three (import)",
            "src/a.ts# -> src/four.ts#four (import)",
        ]
    );
}

#[test]
fn an_import_of_a_name_the_module_does_not_define_falls_back_to_the_module_scope() {
    let r = refs(
        &[
            ("a.ts", "import { missing } from './b';\n".to_string()),
            ("b.ts", "export const other = 1;\n".to_string()),
        ],
        Some("import"),
    );
    assert_eq!(r, ["a.ts# -> b.ts# (import)"]);
}

#[test]
fn follows_barrel_files_named_and_star_re_exports_renames_namespaces_chains() {
    let files = [
        (
            "app.ts",
            src(&[
                "import { Queue, Renamed, ns, deep } from './lib';",
                "import { Worker } from './lib/index.js';",
            ]),
        ),
        (
            "lib/index.ts",
            src(&[
                "export { Queue } from './queue';",
                "export { Original as Renamed } from './queue';",
                "export * as ns from './queue';",
                "export * from './more';",
            ]),
        ),
        (
            "lib/queue.ts",
            src(&["export class Queue {}", "export class Original {}"]),
        ),
        (
            "lib/more.ts",
            src(&[
                "export { Worker } from './worker';",
                "export const deep = 1;",
            ]),
        ),
        ("lib/worker.ts", "export class Worker {}\n".to_string()),
    ];
    let r = refs(&files, Some("import"));
    contains(&r, "app.ts# -> lib/queue.ts#Queue (import)");
    contains(&r, "app.ts# -> lib/queue.ts#Original (import)");
    contains(&r, "app.ts# -> lib/queue.ts# (import)"); // `ns`: export * as ns
    contains(&r, "app.ts# -> lib/more.ts#deep (import)"); // through `export *`
    contains(&r, "app.ts# -> lib/worker.ts#Worker (import)"); // two hops
                                                              // the barrel itself imports what it re-exports
    contains(&r, "lib/index.ts# -> lib/queue.ts#Queue (import)");
    contains(&r, "lib/index.ts# -> lib/queue.ts#Original (import)");
    contains(&r, "lib/index.ts# -> lib/more.ts# (import)");
    contains(&r, "lib/more.ts# -> lib/worker.ts#Worker (import)");
}

#[test]
fn re_exports_through_import_x_export_x_and_export_x_as_default() {
    let r = refs(
        &[
            ("a.ts", src(&["import { X, D } from './mid';"])),
            (
                "mid.ts",
                src(&[
                    "import { X } from './x';",
                    "import Y from './y';",
                    "export { X };",
                    "export { Y as D };",
                ]),
            ),
            ("x.ts", "export class X {}\n".to_string()),
            ("y.ts", "export default class Why {}\n".to_string()),
        ],
        Some("import"),
    );
    contains(&r, "a.ts# -> x.ts#X (import)");
    contains(&r, "a.ts# -> y.ts#Why (import)");
}

#[test]
fn a_name_a_barrel_imports_for_its_own_use_is_not_what_it_exports_its_export_is() {
    let r = refs(
        &[
            ("core/vmodel.ts", src(&["export function tm() {}"])),
            ("core/index.ts", src(&["export { tm } from './vmodel';"])),
            ("dom/vmodel.ts", src(&["export function tm() {}"])),
            (
                "dom/index.ts",
                src(&[
                    "import { tm } from './vmodel';",
                    "export const opts = { model: tm };",
                    "export * from '../core/index';",
                ]),
            ),
            (
                "use.ts",
                src(&[
                    "import { tm } from './dom/index';",
                    "function go() { tm(); }",
                ]),
            ),
        ],
        Some("call"),
    );
    // The barrel hands its own tm over as a value; only the consumer invokes a function.
    assert_eq!(r, ["use.ts#go -> core/vmodel.ts#tm (call)"]);
}

#[test]
fn uses_the_import_s_own_position_an_import_inside_a_function_comes_from_that_function() {
    let r = refs(
        &[
            (
                "a.ts",
                src(&[
                    "async function load() {",
                    "  const m = await import('./b');",
                    "}",
                ]),
            ),
            ("b.ts", "export {};\n".to_string()),
        ],
        Some("import"),
    );
    assert_eq!(r, ["a.ts#load -> b.ts# (import)"]);
}

// ─── calls: scope chain and same-file symbols ───
#[test]
fn resolves_plain_calls_to_functions_and_classes_of_the_same_file() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "function helper() {}",     // 1
                "class K {}",               // 2
                "export function main() {", // 3
                "  helper();",              // 4
                "  new K();",               // 5
                "  unknown();",             // 6
                "}",                        // 7
            ]),
        )],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#main -> a.ts#helper (call)",
            "a.ts#main -> a.ts#K (call)"
        ]
    );
}

#[test]
fn prefers_nested_functions_over_top_level_ones_through_the_whole_scope_chain() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "function helper() {}",    // 1
                "function outer() {",      // 2
                "  function helper() {}",  // 3
                "  function inner() {",    // 4
                "    helper();",           // 5  -> outer.helper
                "    sibling();",          // 6  -> outer.sibling
                "  }",                     // 7
                "  function sibling() {}", // 8
                "  helper();",             // 9   -> outer.helper
                "}",                       // 10
                "function other() {",      // 11
                "  helper();",             // 12 -> top-level helper
                "}",                       // 13
            ]),
        )],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#outer.inner -> a.ts#outer.helper (call)",
            "a.ts#outer.inner -> a.ts#outer.sibling (call)",
            "a.ts#outer -> a.ts#outer.helper (call)",
            "a.ts#other -> a.ts#helper (call)",
        ]
    );
}

#[test]
fn does_not_let_a_method_see_sibling_methods_or_class_members_by_bare_name() {
    let r = refs(
        &[(
            "a.ts",
            src(&["class C {", "  helper() {}", "  run() { helper(); }", "}"]),
        )],
        Some("call"),
    );
    assert_eq!(r, NONE);
}

#[test]
fn resolves_calls_to_imported_functions_and_classes_following_the_alias() {
    let r = refs(
        &[
            (
                "a.ts",
                src(&[
                    "import { make as build, Queue } from './b';",
                    "function f() { build(); new Queue(); }",
                ]),
            ),
            (
                "b.ts",
                src(&["export function make() {}", "export class Queue {}"]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        ["a.ts#f -> b.ts#make (call)", "a.ts#f -> b.ts#Queue (call)"]
    );
}

#[test]
fn calls_from_top_level_code_come_from_the_module_scope() {
    let r = refs(
        &[("a.ts", src(&["function main() {}", "main();"]))],
        Some("call"),
    );
    assert_eq!(r, ["a.ts# -> a.ts#main (call)"]);
}

#[test]
fn keeps_recursion_as_a_call_of_the_function_itself_and_calls_between_different_symbols() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "function fact(n: number): number { return n * fact(n - 1); }",
                "function other() { fact(3); }",
            ]),
        )],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#fact -> a.ts#fact (call)",
            "a.ts#other -> a.ts#fact (call)"
        ]
    );
}

#[test]
fn a_call_of_a_local_or_parameter_that_shadows_a_module_function_is_not_a_call_of_that_function() {
    let r = refs(
      &[
        ("a.ts", src(&[
          "export function fact(n: number): number { return n; }",
          "function local(n: number) { const fact = (x: number) => x; return fact(n); }",
          "function param(fact: (x: number) => number) { return fact(1); }",
          "function block(n: number) { if (n) { let fact = (x: number) => x; fact = (x) => x; fact(n); } }",
          "function outer(d: number) {",
          "  function fact(x: number): number { return x ? fact(x - 1) : 0; }",
          "  return fact(d);",
          "}",
          "function plain() { return fact(2); }",
        ])),
      ],
      Some("call"),
    );
    // `local`'s arrow is a nested function of its own (`local.fact`); the parameter and the block's `let` are not
    assert_eq!(
        r,
        [
            "a.ts#local -> a.ts#local.fact (call)",
            "a.ts#outer.fact -> a.ts#outer.fact (call)",
            "a.ts#outer -> a.ts#outer.fact (call)",
            "a.ts#plain -> a.ts#fact (call)",
        ]
    );
}

#[test]
fn an_assignment_to_a_local_is_not_a_write_of_the_module_variable_of_the_same_name() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "export let count = 0;",
                "function local() { let count = 1; count = 2; count++; }",
                "function global() { count = 3; }",
            ]),
        )],
        Some("write"),
    );
    assert_eq!(r, ["a.ts#global -> a.ts#count (write)"]);
}

#[test]
fn a_call_of_a_python_local_parameter_or_lambda_is_not_a_call_of_the_module_function() {
    let r = refs(
        &[(
            "a.py",
            src(&[
                "def fact(n):",
                "    return n",
                "def local(n):",
                "    fact = lambda x: x",
                "    return fact(n)",
                "def param(fact):",
                "    return fact(1)",
                "def outer(d):",
                "    def fact(x):",
                "        return fact(x - 1) if x else 0",
                "    return fact(d)",
                "def plain():",
                "    return fact(2)",
                "def uses_global():",
                "    global fact",
                "    return fact(3)",
            ]),
        )],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.py#outer.fact -> a.py#outer.fact (call)",
            "a.py#outer -> a.py#outer.fact (call)",
            "a.py#plain -> a.py#fact (call)",
            "a.py#uses_global -> a.py#fact (call)",
        ]
    );
}

#[test]
fn python_super_searches_every_base_in_order_mixins_an_import_inside_a_function_is_not_recursion() {
    let r = refs(
        &[
            ("pkg/__init__.py", "".to_string()),
            (
                "pkg/template.py",
                src(&["def templatize(s):", "    return s"]),
            ),
            (
                "pkg/base.py",
                src(&[
                    "class Mixin:",
                    "    def other(self):",
                    "        return 1",
                    "class Base:",
                    "    def __init__(self):",
                    "        self.x = 1",
                ]),
            ),
            (
                "pkg/child.py",
                src(&[
                    "from .base import Mixin, Base",
                    "class Child(Mixin, Base):",
                    "    def __init__(self):",
                    "        super().__init__()",
                    "def templatize(s):",
                    "    from .template import templatize",
                    "    return templatize(s)",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "pkg/child.py#Child.__init__ -> pkg/base.py#Base.__init__ (call)",
            "pkg/child.py#templatize -> pkg/template.py#templatize (call)",
        ]
    );
}

#[test]
fn the_last_resort_guess_skips_the_language_s_own_types_and_classes_of_other_languages() {
    let r = refs(
        &[
            (
                "a.py",
                src(&[
                    "class Object:",
                    "    def __new__(cls):",
                    "        return object.__new__(cls)",
                    "class Item:",
                    "    def show(self):",
                    "        return 1",
                ]),
            ),
            (
                "b.js",
                src(&["export function f(item) { return item.show(); }"]),
            ),
            ("c.py", src(&["def g(item):", "    return item.show()"])),
        ],
        Some("call"),
    );
    assert_eq!(r, ["c.py#g -> a.py#Item.show (call)"]);
}

#[test]
fn the_last_resort_guess_takes_no_class_from_an_unrelated_place_in_the_repository() {
    let r = refs(
        &[
            (
                "proto/metrics.ts",
                src(&[
                    "export class Metric {",
                    "  render(): string { return ''; }",
                    "}",
                ]),
            ),
            (
                "engine/eval.ts",
                src(&["export function show(metric: any) { return metric.render(); }"]),
            ),
            (
                "engine/near.ts",
                src(&["export class Closer {", "  close(): void {}", "}"]),
            ),
            (
                "engine/use.ts",
                src(&["export function stop(closer: any) { closer.close(); }"]),
            ),
        ],
        Some("call"),
    );
    // the same directory is evidence enough; a class anywhere else is not
    assert_eq!(
        r,
        ["engine/use.ts#stop -> engine/near.ts#Closer.close (call)"]
    );
}

#[test]
fn a_function_or_class_expression_that_uses_its_own_name_means_the_symbol_it_is_declared_as() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "export const fib = function inner(n: number): number {",
                "  return n < 2 ? n : inner(n - 1) + inner(n - 2);",
                "};",
                "export const Anon = class Self {",
                "  make() { return new Self(); }",
                "};",
            ]),
        )],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#fib -> a.ts#fib (call)",
            "a.ts#fib -> a.ts#fib (call)",
            "a.ts#Anon.make -> a.ts#Anon (call)",
        ]
    );
}

#[test]
fn a_class_used_as_a_value_or_as_a_metaclass_is_a_type_reference_as_in_precise_mode() {
    let r = refs(
        &[(
            "a.py",
            src(&[
                "class Meta(type):",
                "    pass",
                "class Error(Exception):",
                "    pass",
                "class Model(metaclass=Meta):",
                "    pass",
                "def check(x):",
                "    if not isinstance(x, Model):",
                "        raise Error",
            ]),
        )],
        None,
    );
    assert_eq!(
        r.iter()
            .filter(|t| t.contains("type-ref"))
            .collect::<Vec<_>>(),
        [
            "a.py#Model -> a.py#Meta (type-ref)",
            "a.py#check -> a.py#Model (type-ref)",
            "a.py#check -> a.py#Error (type-ref)",
        ]
    );
}

#[test]
fn ts_a_function_or_class_of_the_file_used_as_a_value_a_nested_function_handed_over() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "export class Box {}",
                "function cb(x: number) { return x; }",
                "export function use(v: unknown) {",
                "  function inner(x: number) { return x + 1; }",
                "  [1].map(cb).map(inner);",
                "  return v instanceof Box;",
                "}",
            ]),
        )],
        None,
    );
    assert_eq!(
        r,
        [
            "a.ts#use -> a.ts#cb (read)",
            "a.ts#use -> a.ts#use.inner (read)",
            "a.ts#use -> a.ts#Box (type-ref)",
        ]
    );
}

#[test]
fn returning_a_function_and_registering_a_callback_are_reads_actual_self_invocation_is_a_call() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "export function provide() { return provide; }",
                "export function handle() { return 'ok'; }",
                "export function register(router: any) { router.get('/health', handle); }",
                "export function recursive() { recursive(); }",
            ]),
        )],
        None,
    );
    contains(&r, "a.ts#provide -> a.ts#provide (read)");
    contains(&r, "a.ts#register -> a.ts#handle (read)");
    lacks(&r, "a.ts#provide -> a.ts#provide (call)");
    lacks(&r, "a.ts#register -> a.ts#handle (call)");
    contains(&r, "a.ts#recursive -> a.ts#recursive (call)");
}

#[test]
fn resolves_calls_to_overloaded_functions_to_the_implementation() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "export function over(a: string): void;",
                "export function over(a: number): void;",
                "export function over(a: any): void {}",
                "function use() { over(1); }",
            ]),
        )],
        Some("call"),
    );
    assert_eq!(r, ["a.ts#use -> a.ts#over (call)"]);
}

#[test]
fn uses_the_duplicate_that_fits_the_site_kind_interface_function_of_the_same_name() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "interface Thing {}",
                "function Thing() {}",
                "function use(x: Thing) { Thing(); }",
            ]),
        )],
        None,
    );
    // The interface is `Thing`, the function `Thing~2`: a call needs the function, a type reference the interface.
    contains(&r, "a.ts#use -> a.ts#Thing~2 (call)");
    contains(&r, "a.ts#use -> a.ts#Thing (type-ref)");
    lacks(&r, "a.ts#use -> a.ts#Thing (call)");
    lacks(&r, "a.ts#use -> a.ts#Thing~2 (type-ref)");
}

// ─── member calls: this, fields, locals, parameters, statics ───
#[test]
fn this_m_resolves_to_a_method_of_the_enclosing_class_and_to_inherited_methods() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "class Base { shared() {} }",                                   // 1
                "class A extends Base {",                                       // 2
                "  own() {}",                                                   // 3
                "  run() { this.own(); this.shared(); this.missing(); }",       // 4
                "}",                                                            // 5
                "class Deep extends A { go() { this.shared(); this.own(); } }", // 6
            ]),
        )],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#A.run -> a.ts#A.own (call)",
            "a.ts#A.run -> a.ts#Base.shared (call)",
            "a.ts#Deep.go -> a.ts#Base.shared (call)",
            "a.ts#Deep.go -> a.ts#A.own (call)",
        ]
    );
}

#[test]
fn super_m_and_super_resolve_against_the_base_class_including_imported_ones() {
    let r = refs(
        &[
            (
                "a.ts",
                src(&[
                    "import { Queue } from './queue';",
                    "class Recording extends Queue {",
                    "  push(x: number) { super.push(x); }",
                    "  constructor() { super(); }",
                    "}",
                ]),
            ),
            (
                "queue.ts",
                src(&[
                    "export class Queue {",
                    "  constructor() {}",
                    "  push(x: number) {}",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#Recording.push -> queue.ts#Queue.push (call)",
            "a.ts#Recording.constructor -> queue.ts#Queue.constructor (call)",
        ]
    );
}

#[test]
fn this_f_m_resolves_through_the_declared_field_type_across_files() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "runner.ts",
                src(&[
                    "import type { Queue } from './queue';",
                    "export class Runner {",
                    "  private queue: Queue;",
                    "  run() { this.queue.pop(); this.queue.nope(); }",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(r, ["runner.ts#Runner.run -> queue.ts#Queue.pop (call)"]);
}

#[test]
fn this_f_m_through_constructor_parameter_properties_and_constructor_assignments_untyped_js() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "a.ts",
                src(&[
                    "import { Queue } from './queue';",
                    "class A {",
                    "  constructor(private readonly q: Queue) {}",
                    "  run() { this.q.pop(); }",
                    "}",
                ]),
            ),
            (
                "b.js",
                src(&[
                    "import { Queue } from './queue';",
                    "class B {",
                    "  constructor() { this.jobs = new Queue(); }",
                    "  run() { this.jobs.pop(); }",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    contains(&r, "a.ts#A.run -> queue.ts#Queue.pop (call)");
    contains(&r, "b.js#B.run -> queue.ts#Queue.pop (call)");
}

#[test]
fn a_local_initialised_with_new_resolves_member_calls() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "a.ts",
                src(&[
                    "import { Queue } from './queue';",
                    "function f() {",
                    "  const q = new Queue();",
                    "  q.push(1);",
                    "  q.nothing();",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#f -> queue.ts#Queue (call)",
            "a.ts#f -> queue.ts#Queue.push (call)"
        ]
    );
}

#[test]
fn a_local_initialised_by_an_awaited_method_resolves_through_the_callee_s_declared_return_type() {
    let r = refs(
        &[
            (
                "worker.ts",
                src(&[
                    "export class Worker { run(job: string) {} }",
                    "export class WorkerPool {",
                    "  lease(): Promise<Worker> { throw new Error(); }",
                    "}",
                ]),
            ),
            (
                "runner.ts",
                src(&[
                    "import type { WorkerPool } from './worker';",
                    "export class Runner {",
                    "  private pool: WorkerPool;",
                    "  async dispatch() {",
                    "    const worker = await this.pool.lease();",
                    "    await worker.run('job');",
                    "  }",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "runner.ts#Runner.dispatch -> worker.ts#WorkerPool.lease (call)",
            "runner.ts#Runner.dispatch -> worker.ts#Worker.run (call)",
        ]
    );
}

#[test]
fn a_local_initialised_by_a_function_call_uses_the_function_s_return_type() {
    let r = refs(
        &[
            (
                "a.ts",
                src(&[
                    "import { makeQueue } from './b';",
                    "function f() { const q = makeQueue(); q.pop(); }",
                    "function g() { makeQueue().push(1); }",
                ]),
            ),
            (
                "b.ts",
                src(&[
                    "import { Queue } from './queue';",
                    "export function makeQueue(): Queue { return new Queue(); }",
                ]),
            ),
            ("queue.ts", queue_ts()),
        ],
        Some("call"),
    );
    contains(&r, "a.ts#f -> queue.ts#Queue.pop (call)");
    contains(&r, "a.ts#g -> queue.ts#Queue.push (call)");
    contains(&r, "a.ts#f -> b.ts#makeQueue (call)");
}

#[test]
fn parameters_and_typed_locals_resolve_through_their_annotation_and_t_undefined() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "a.ts",
                src(&[
                    "import { Queue } from './queue';",
                    "function f(q: Queue, maybe: Queue | undefined) {",
                    "  q.push(1);",
                    "  maybe.pop();",
                    "  const typed: Queue = getIt();",
                    "  typed.requeue(1);",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#f -> queue.ts#Queue.push (call)",
            "a.ts#f -> queue.ts#Queue.pop (call)",
            "a.ts#f -> queue.ts#Queue.requeue (call)",
        ]
    );
}

#[test]
fn chains_this_a_b_c_calls_on_call_results_module_level_variables() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "class Leaf { go() {} }",                                          // 1
                "class Mid { leaf: Leaf; getLeaf(): Leaf { return this.leaf; } }", // 2
                "class Top {",                                                     // 3
                "  mid: Mid;",                                                     // 4
                "  run() {",                                                       // 5
                "    this.mid.leaf.go();",                                         // 6
                "    this.mid.getLeaf().go();",                                    // 7
                "  }",                                                             // 8
                "}",                                                               // 9
                "const shared = new Mid();",                                       // 10
                "function use() { shared.leaf.go(); shared.getLeaf().go(); }",     // 11
            ]),
        )],
        Some("call"),
    );
    contains(&r, "a.ts#Top.run -> a.ts#Leaf.go (call)");
    contains(&r, "a.ts#Top.run -> a.ts#Mid.getLeaf (call)");
    contains(&r, "a.ts#use -> a.ts#Leaf.go (call)");
    contains(&r, "a.ts#use -> a.ts#Mid.getLeaf (call)");
    assert_eq!(
        r.iter().filter(|x| x.ends_with("Leaf.go (call)")).count(),
        4
    );
}

#[test]
fn aliases_of_properties_fields_and_this_keep_the_type_const_q_this_queue_const_self_this() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "a.ts",
                src(&[
                    "import { Queue } from './queue';",    // 1
                    "class Model { index: Queue; }",       // 2
                    "class Runner {",                      // 3
                    "  private queue: Queue;",             // 4
                    "  model: Model;",                     // 5
                    "  run() {",                           // 6
                    "    const q = this.queue;",           // 7
                    "    q.pop();",                        // 8
                    "    const index = this.model.index;", // 9
                    "    index.push(1);",                  // 10
                    "    const self = this;",              // 11
                    "    self.helper();",                  // 12
                    "    const again = q;",                // 13
                    "    again.requeue(1);",               // 14
                    "  }",                                 // 15
                    "  helper() {}",                       // 16
                    "}",                                   // 17
                ]),
            ),
        ],
        Some("call"),
    );
    contains(&r, "a.ts#Runner.run -> queue.ts#Queue.pop (call)");
    contains(&r, "a.ts#Runner.run -> queue.ts#Queue.push (call)");
    contains(&r, "a.ts#Runner.run -> a.ts#Runner.helper (call)");
    contains(&r, "a.ts#Runner.run -> queue.ts#Queue.requeue (call)");
}

#[test]
fn functions_without_a_return_annotation_return_what_their_return_statements_show() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "a.ts",
                src(&[
                    "import { Queue } from './queue';",             // 1
                    "function makeQueue() { return new Queue(); }", // 2
                    "const viaArrow = () => new Queue();",          // 3
                    "class Holder {",                               // 4
                    "  private queue: Queue;",                      // 5
                    "  getQueue() { return this.queue; }",          // 6
                    "  get current() { return this.getQueue(); }",  // 7
                    "  build() { const inner = () => new Object(); return new Queue(); }", // 8
                    "}",                                            // 9
                    "function use(h: Holder) {",                    // 10
                    "  makeQueue().pop();",                         // 11
                    "  viaArrow().push(1);",                        // 12
                    "  h.getQueue().requeue(1);",                   // 13
                    "  h.current.pop();",                           // 14
                    "  h.build().push(2);",                         // 15
                    "}",                                            // 16
                ]),
            ),
        ],
        Some("call"),
    );
    let lines = |target: &str| {
        r.iter()
            .filter(|x| x.starts_with("a.ts#use") && x.contains(target))
            .count()
    };
    assert_eq!(lines("Queue.pop"), 2); // makeQueue().pop() and h.current.pop()
    assert_eq!(lines("Queue.push"), 2); // viaArrow().push() and h.build().push()
    assert_eq!(lines("Queue.requeue"), 1);
}

#[test]
fn static_members_namespace_imports_and_nested_namespaces() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "util.ts",
                src(&[
                    "export function helper() {}",
                    "export class Tools { static run() {} }",
                    "export namespace Deep { export function f() {} }",
                ]),
            ),
            (
                "a.ts",
                src(&[
                    "import { Queue } from './queue';",
                    "import * as util from './util';",
                    "function f() {",
                    "  Queue.create();",
                    "  util.helper();",
                    "  util.Tools.run();",
                    "  util.Deep.f();",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#f -> queue.ts#Queue.create (call)",
            "a.ts#f -> util.ts#helper (call)",
            "a.ts#f -> util.ts#Tools.run (call)",
            "a.ts#f -> util.ts#Deep.f (call)",
        ]
    );
}

#[test]
fn methods_of_object_literals_and_calls_on_them() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "export const api = {",                // 1
                "  fetch() { return this.parse(); },", // 2
                "  parse() {},",                       // 3
                "};",                                  // 4
                "function use() { api.fetch(); }",     // 5
            ]),
        )],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "a.ts#api.fetch -> a.ts#api.parse (call)",
            "a.ts#use -> a.ts#api.fetch (call)",
        ]
    );
}

#[test]
fn interface_typed_fields_resolve_to_interface_members() {
    let r = refs(
      &[
        ("a.ts", src(&[
          "interface Logger { log(msg: string): void }",
          "class S { constructor(private logger: Logger) {} run() { this.logger.log('x'); } }",
        ])),
      ],
      Some("call"),
    );
    assert_eq!(r, ["a.ts#S.run -> a.ts#Logger.log (call)"]);
}

#[test]
fn callbacks_and_blocks_that_declare_the_same_name_do_not_mix_their_types() {
    let index = seam_case(&[
        ("queue.ts", queue_ts()),
        (
            "worker.ts",
            "export class Worker { run() {} }\n".to_string(),
        ),
        (
            "a.ts",
            src(&[
                "import { Queue } from './queue';",                       // 1
                "import { Worker } from './worker';",                     // 2
                "it('one', () => { const x = new Queue(); x.pop(); });",  // 3
                "it('two', () => { const x = new Worker(); x.run(); });", // 4
                "each((x: Queue) => x.push(1));",                         // 5
                "each((x: Worker) => x.run());",                          // 6
                "function f() {",                                         // 7
                "  { const q = new Queue(); q.pop(); }",                  // 8
                "  { const q = new Worker(); q.run(); }",                 // 9
                "  const outer = new Queue();",                           // 10
                "  each((outer: Worker) => outer.run());", // 11 (the parameter shadows the local)
                "  outer.requeue(1);",                     // 12
                "}",                                       // 13
            ]),
        ),
    ]);
    let calls: Vec<String> = index
        .refs
        .iter()
        .filter(|x| x.kind.as_str() == "call" && x.from.starts_with("a.ts"))
        .map(|x| format!("{} {}", x.site.start_line, x.to))
        .collect();
    for expected in [
        "3 queue.ts#Queue.pop",
        "4 worker.ts#Worker.run",
        "5 queue.ts#Queue.push",
        "6 worker.ts#Worker.run",
        "8 queue.ts#Queue.pop",
        "9 worker.ts#Worker.run",
        "11 worker.ts#Worker.run",
        "12 queue.ts#Queue.requeue",
    ] {
        contains(&calls, expected);
    }
    // nothing crossed over: Queue has no `run`, Worker has no `pop`/`push`/`requeue`
    assert_eq!(
        calls
            .iter()
            .filter(|x| x.contains("Queue.run")
                || x.contains("Worker.pop")
                || x.contains("Worker.push"))
            .collect::<Vec<_>>(),
        NONE
    );
}

#[test]
fn a_local_or_parameter_shadows_an_import_of_the_same_name() {
    let r = refs(
        &[
            ("q.ts", "export const queue = { pop() {} };\n".to_string()),
            ("queue.ts", queue_ts()),
            (
                "a.ts",
                src(&[
                    "import { queue } from './q';",
                    "import { Queue } from './queue';",
                    "function f(queue: Queue) { queue.push(1); }",
                    "function g() { queue.pop(); }",
                ]),
            ),
        ],
        Some("call"),
    );
    contains(&r, "a.ts#f -> queue.ts#Queue.push (call)");
    contains(&r, "a.ts#g -> q.ts#queue.pop (call)");
}

// ─── qualifier-name fallback and unresolved sites ───
#[test]
fn queue_pop_with_an_untyped_receiver_resolves_to_the_class_named_like_it_case_insensitively() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "a.js",
                src(&[
                    "function drain(queue) { return queue.pop(); }",
                    "function other(jobQueue) { jobQueue.pop(); }",
                ]),
            ),
            (
                "b.js",
                "class X { run() { this.queue.pop(); } }\n".to_string(),
            ),
        ],
        Some("call"),
    );
    contains(&r, "a.js#drain -> queue.ts#Queue.pop (call)");
    contains(&r, "b.js#X.run -> queue.ts#Queue.pop (call)");
    // `jobQueue` is not `queue`
    assert!(!r.iter().any(|x| x.starts_with("a.js#other")));
}

#[test]
fn the_fallback_needs_the_member_a_class_without_pop_is_not_a_match() {
    let r = refs(
        &[
            ("q.ts", "export class Queue { push() {} }\n".to_string()),
            ("a.js", "function f(queue) { queue.pop(); }\n".to_string()),
        ],
        Some("call"),
    );
    assert_eq!(r, NONE);
}

#[test]
fn ambiguous_fallback_matches_are_dropped_an_imported_or_same_file_class_wins() {
    let files = [
        (
            "one/queue.ts",
            "export class Queue { pop() {} }\n".to_string(),
        ),
        (
            "two/queue.ts",
            "export class Queue { pop() {} }\n".to_string(),
        ),
        (
            "amb/ambiguous.js",
            "function f(queue) { queue.pop(); }\n".to_string(),
        ),
        (
            "imp/imports.js",
            src(&[
                "import { Queue } from '../one/queue';",
                "function f(queue) { queue.pop(); }",
            ]),
        ),
        (
            "loc/local.js",
            src(&[
                "class Queue { pop() {} }",
                "function f(queue) { queue.pop(); }",
            ]),
        ),
        // same directory as one of the candidates: the closer class wins
        (
            "one/user.js",
            "function f(queue) { queue.pop(); }\n".to_string(),
        ),
    ];
    let r = refs(&files, Some("call"));
    assert_eq!(
        r.iter()
            .filter(|x| x.starts_with("amb/"))
            .collect::<Vec<_>>(),
        NONE
    );
    contains(&r, "imp/imports.js#f -> one/queue.ts#Queue.pop (call)");
    contains(&r, "loc/local.js#f -> loc/local.js#Queue.pop (call)");
    contains(&r, "one/user.js#f -> one/queue.ts#Queue.pop (call)");
}

#[test]
fn never_guesses_when_the_receiver_s_type_is_known_to_be_external() {
    let r = refs(
        &[
            ("queue.ts", queue_ts()),
            (
                "a.ts",
                src(&[
                    "import { Thing } from 'external';",
                    "class A {",
                    "  private queue: Map<string, number>;", // typed, but not a repository type
                    "  private jobs: Array<number>;",
                    "  run(queue: Set<string>, thing: Thing) {",
                    "    this.queue.push(1);", // Map has no push, but must not match Queue.push either
                    "    queue.pop();",
                    "    thing.pop();",
                    "    this.jobs.pop();",
                    "  }",
                    "}",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(r, NONE);
}

#[test]
fn drops_calls_to_unknown_functions_globals_and_external_imports() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "import fs from 'node:fs';",
                "import { debounce } from 'lodash';",
                "function f() {",
                "  fs.readFileSync('x');",
                "  debounce(f);",
                "  console.log(1);",
                "  Math.max(1, 2);",
                "  JSON.parse('{}');",
                "  Promise.resolve(1).then(f);",
                "  setTimeout(f, 1);",
                "  notDefinedAnywhere();",
                "  a.b.c.d();",
                "}",
            ]),
        )],
        Some("call"),
    );
    // Passing f to an external API is not an invocation or proof of recursion.
    assert_eq!(r, NONE);
}

// ─── type-ref, extends, implements ───
#[test]
fn resolves_type_positions_heritage_clauses_and_qualified_type_names_through_imports() {
    let r = refs(
        &[
            (
                "types.ts",
                src(&[
                    "export interface Job {}",
                    "export class Base {}",
                    "export interface Iface {}",
                    "export type Alias = string;",
                ]),
            ),
            (
                "a.ts",
                src(&[
                    "import { Job, Base, Iface } from './types';", // 1
                    "import * as t from './types';",               // 2
                    "class A extends Base implements Iface {",     // 3
                    "  field: Job;",                               // 4
                    "  m(x: t.Alias): t.Job { return x as any; }", // 5
                    "}",                                           // 6
                ]),
            ),
        ],
        None,
    );
    contains(&r, "a.ts#A -> types.ts#Base (extends)");
    contains(&r, "a.ts#A -> types.ts#Iface (implements)");
    contains(&r, "a.ts#A.field -> types.ts#Job (type-ref)");
    contains(&r, "a.ts#A.m -> types.ts#Alias (type-ref)");
    contains(&r, "a.ts#A.m -> types.ts#Job (type-ref)");
}

#[test]
fn interface_extends_and_same_file_types_type_parameters_and_unknown_types_are_dropped() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "interface Base {}",                                         // 1
                "interface Sub extends Base {}",                             // 2
                "function f<T>(x: T, y: Unknown, z: Base): Promise<Sub> {}", // 3
            ]),
        )],
        None,
    );
    contains(&r, "a.ts#Sub -> a.ts#Base (extends)");
    contains(&r, "a.ts#f -> a.ts#Base (type-ref)");
    contains(&r, "a.ts#f -> a.ts#Sub (type-ref)");
    assert_eq!(r.iter().filter(|x| x.contains("(type-ref)")).count(), 2);
}

#[test]
fn a_class_whose_own_name_appears_in_its_members_is_a_reference_from_the_member_not_from_itself() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "class Node {",
                "  next: Node;",
                "  self(): Node { return this; }",
                "}",
            ]),
        )],
        None,
    );
    assert_eq!(
        r,
        [
            "a.ts#Node.next -> a.ts#Node (type-ref)",
            "a.ts#Node.self -> a.ts#Node (type-ref)",
        ]
    );
}

#[test]
fn enum_members_in_type_positions_point_at_the_enum() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "enum Color { Red, Green }",
                "let x: Color.Red;",
                "function f(c: Color.Green) {}",
            ]),
        )],
        None,
    );
    assert_eq!(
        r,
        [
            "a.ts#x -> a.ts#Color (type-ref)",
            "a.ts#f -> a.ts#Color (type-ref)"
        ]
    );
}

#[test]
fn type_ref_never_falls_back_to_name_matching() {
    let r = refs(
        &[(
            "a.ts",
            "class Queue {}\nlet x: ns.Queue;\nlet y: other.Queue;\n".to_string(),
        )],
        None,
    );
    assert_eq!(r, NONE);
}

// ─── write references ───
#[test]
fn assignments_to_fields_and_module_variables() {
    let r = refs(
        &[(
            "a.ts",
            src(&[
                "let counter = 0;",                                           // 1
                "class A {",                                                  // 2
                "  count = 0;",                                               // 3
                "  bump() { this.count += 1; counter++; this.missing = 1; }", // 4
                "}",                                                          // 5
                "function reset(a: A) { a.count = 0; counter = 0; }",         // 6
            ]),
        )],
        Some("write"),
    );
    assert_eq!(
        r,
        [
            "a.ts#A.bump -> a.ts#A.count (write)",
            "a.ts#A.bump -> a.ts#counter (write)",
            "a.ts#reset -> a.ts#A.count (write)",
            "a.ts#reset -> a.ts#counter (write)",
        ]
    );
}

#[test]
fn does_not_turn_writes_into_references_to_types() {
    let r = refs(
        &[(
            "a.ts",
            src(&["class Foo {}", "function f() { Foo = 1 as any; }"]),
        )],
        Some("write"),
    );
    assert_eq!(r, NONE);
}

// ─── JSX components ───
#[test]
fn component_is_a_call_of_the_component_function_or_class() {
    let r = refs(
        &[
            (
                "ui.tsx",
                src(&[
                    "export function Header() { return <h1 />; }",
                    "export class Legacy { render() { return <p />; } }",
                ]),
            ),
            (
                "app.tsx",
                src(&[
                    "import { Header, Legacy } from './ui';",
                    "import * as ui from './ui';",
                    "export const App = () => (",
                    "  <div>",
                    "    <Header />",
                    "    <Legacy />",
                    "    <ui.Header />",
                    "    <span />",
                    "  </div>",
                    ");",
                ]),
            ),
        ],
        Some("call"),
    );
    assert_eq!(
        r,
        [
            "app.tsx#App -> ui.tsx#Header (call)",
            "app.tsx#App -> ui.tsx#Legacy (call)",
            "app.tsx#App -> ui.tsx#Header (call)",
        ]
    );
}

// ─── references carry positions and provenance ───
#[test]
fn every_reference_is_heuristic_has_a_site_with_columns_and_from_to_are_symbol_ids_or_module_scopes(
) {
    let index = seam_case(&[
        ("queue.ts", queue_ts()),
        (
            "a.ts",
            src(&[
                "import { Queue } from './queue';",
                "export function f(q: Queue) {",
                "  q.pop();",
                "}",
            ]),
        ),
    ]);
    let site = |line: i64, start_col: i64, end_col: i64| json!({ "startLine": line, "endLine": line, "startCol": start_col, "endCol": end_col });
    assert_eq!(
        serde_json::to_value(&index.refs).expect("JSON"),
        json!([
          {
            "provider": 0,
            "from": "a.ts#",
            "to": "queue.ts#Queue",
            "kind": "import",
            "site": site(1, 10, 14),
            "resolution": "heuristic"
          },
          {
            "provider": 0,
            "from": "a.ts#f",
            "to": "queue.ts#Queue",
            "kind": "type-ref",
            "site": site(2, 22, 26),
            "resolution": "heuristic"
          },
          {
            "provider": 0,
            "from": "a.ts#f",
            "to": "queue.ts#Queue.pop",
            "kind": "call",
            "site": site(3, 3, 9),
            "resolution": "heuristic"
          },
          {
            "provider": 0,
            "from": "queue.ts#Queue.create",
            "to": "queue.ts#Queue",
            "kind": "type-ref",
            "site": site(5, 20, 24),
            "resolution": "heuristic"
          }
        ])
    );
}

#[test]
fn refs_are_sorted_by_file_and_position_two_calls_on_one_line_are_two_references() {
    let index = seam_case(&[
        (
            "z.ts",
            "import { a } from './a';\nexport const z = a();\n".to_string(),
        ),
        (
            "a.ts",
            "export function a() {}\nexport function b() { a(); a(); }\n".to_string(),
        ),
    ]);
    assert_eq!(
        index
            .refs
            .iter()
            .map(|r| format!(
                "{} {}:{} {} {}",
                r.from,
                r.site.start_line,
                r.site.start_col.expect("a start column"),
                r.kind.as_str(),
                r.to
            ))
            .collect::<Vec<_>>(),
        [
            "a.ts#b 2:23 call a.ts#a",
            "a.ts#b 2:28 call a.ts#a",
            "z.ts# 1:10 import a.ts#a",
            "z.ts#z 2:18 call a.ts#a",
        ]
    );
}
