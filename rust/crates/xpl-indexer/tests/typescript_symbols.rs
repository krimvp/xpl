//! Port of `packages/indexer/test/typescript-symbols.test.ts`: the symbols of TypeScript and JavaScript files.
//!
//! TypeScript builds an index of one file and reads its symbols; here the pack extracts and
//! `common::symbols_of` assembles the drafts the way the index does.

mod common;

use serde_json::json;
use xpl_core::{hash_text, IndexedSymbol, Range};

fn src(lines: &[&str]) -> String {
    lines.join("\n") + "\n"
}

fn index_symbols(source: &str, file: &str) -> Vec<IndexedSymbol> {
    let facts = common::extract(file, source);
    common::symbols_of(file, source, &facts)
}

fn symbols_in(source: &str, file: &str) -> Vec<String> {
    common::symbol_lines(&index_symbols(source, file))
}

fn symbols_of(source: &str) -> Vec<String> {
    symbols_in(source, "a.ts")
}

/// TypeScript's `symbol(index, file, path)`.
fn symbol<'a>(symbols: &'a [IndexedSymbol], path: &str) -> &'a IndexedSymbol {
    symbols
        .iter()
        .find(|s| s.path == path)
        .unwrap_or_else(|| panic!("no symbol {path}"))
}

// ─── TypeScript symbols: kinds and paths (ARCHITECTURE.md §3 table) ─────────────────────────────

#[test]
fn covers_class_interface_type_enum_functions_variables_and_their_members() {
    let source = src(&[
        "export class Runner {",                       // 1
        "  static count = 0;",                         // 2
        "  private queue: Queue;",                     // 3
        "  #secret = 1;",                              // 4
        "  constructor(queue: Queue) {",               // 5
        "    this.queue = queue;",                     // 6
        "  }",                                         // 7
        "  get size(): number {",                      // 8
        "    return 1;",                               // 9
        "  }",                                         // 10
        "  async dispatch(): Promise<void> {}",        // 11
        "  static create(): Runner {",                 // 12
        "    return new Runner();",                    // 13
        "  }",                                         // 14
        "}",                                           // 15
        "export interface Job {",                      // 16
        "  id: string;",                               // 17
        "  run(): void;",                              // 18
        "  readonly optional?: number;",               // 19
        "}",                                           // 20
        "export type Handler = (job: Job) => void;",   // 21
        "export enum Color { Red, Green = 2 }",        // 22
        "export function helper(a: number): number {", // 23
        "  function inner() {}",                       // 24
        "  return a;",                                 // 25
        "}",                                           // 26
        "export const arrow = (x: number) => x + 1;",  // 27
        "const fnExpr = function () {};",              // 28
        "let counter = 0;",                            // 29
        "var legacy;",                                 // 30
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class Runner 1-15",
            "variable Runner.count 2-2",
            "variable Runner.queue 3-3",
            "variable Runner.#secret 4-4",
            "method Runner.constructor 5-7",
            "method Runner.size 8-10",
            "method Runner.dispatch 11-11",
            "method Runner.create 12-14",
            "interface Job 16-20",
            "variable Job.id 17-17",
            "method Job.run 18-18",
            "variable Job.optional 19-19",
            "type Handler 21-21",
            "enum Color 22-22",
            "function helper 23-26",
            "function helper.inner 24-24",
            "function arrow 27-27",
            "function fnExpr 28-28",
            "variable counter 29-29",
            "variable legacy 30-30",
        ]
    );
}

#[test]
fn assigns_parents_to_members_and_nested_functions() {
    let source = src(&[
        "class A {",
        "  m() {",
        "    function inner() {}",
        "  }",
        "}",
    ]);
    let symbols = index_symbols(&source, "a.ts");
    assert_eq!(symbol(&symbols, "A").parent, None);
    assert_eq!(symbol(&symbols, "A.m").parent.as_deref(), Some("a.ts#A"));
    assert_eq!(
        symbol(&symbols, "A.m.inner").parent.as_deref(),
        Some("a.ts#A.m")
    );
    assert_eq!(symbol(&symbols, "A.m.inner").id, "a.ts#A.m.inner");
    assert_eq!(symbol(&symbols, "A.m.inner").file, "a.ts");
}

#[test]
fn treats_abstract_classes_class_expressions_and_generators() {
    let source = src(&[
        "export abstract class Base {",               // 1
        "  abstract run(): void;",                    // 2
        "  protected helper() {}",                    // 3
        "}",                                          // 4
        "const Anon = class {",                       // 5
        "  m() {}",                                   // 6
        "};",                                         // 7
        "export function* gen() {}",                  // 8
        "export async function af() {}",              // 9
        "export const agen = async function* () {};", // 10
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class Base 1-4",
            "method Base.run 2-2",
            "method Base.helper 3-3",
            "class Anon 5-7",
            "method Anon.m 6-6",
            "function gen 8-8",
            "function af 9-9",
            "function agen 10-10",
        ]
    );
}

#[test]
fn class_fields_initialised_with_a_function_are_methods_other_fields_are_variables() {
    let source = src(&[
        "class C {",                 // 1
        "  handler = () => 1;",      // 2
        "  other = function () {};", // 3
        "  data = 5;",               // 4
        "  ref = someCall();",       // 5
        "}",                         // 6
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class C 1-6",
            "method C.handler 2-2",
            "method C.other 3-3",
            "variable C.data 4-4",
            "variable C.ref 5-5",
        ]
    );
}

#[test]
fn interface_members_method_and_property_signatures_other_signatures_are_skipped() {
    let source = src(&[
        "interface I<T> extends J {", // 1
        "  m(a: T): void;",           // 2
        "  p: string;",               // 3
        "  q?: number;",              // 4
        "  (x: number): string;",     // 5
        "  new (x: number): I<T>;",   // 6
        "  [k: string]: any;",        // 7
        "  get g(): number;",         // 8
        "  set g(v: number);",        // 9
        "}",                          // 10
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "interface I 1-10",
            "method I.m 2-2",
            "variable I.p 3-3",
            "variable I.q 4-4",
            "method I.g 8-8",
            "method I.g~2 9-9",
        ]
    );
}

#[test]
fn object_type_aliases_hold_fields_like_interfaces_also_the_literal_of_an_intersection() {
    // Shapes from ky's source/types (options.ts, retry.ts): xo prefers `type X = {...}` to interfaces.
    let source = src(&[
        "export type RetryOptions = {",                            // 1
        "  limit?: number;",                                       // 2
        "  shouldRetry?: (state: State) => boolean;",              // 3
        "  delay?(attempt: number): number;",                      // 4
        "};",                                                      // 5
        "export type InitOptions = Omit<Options, 'retry'> & {",    // 6
        "  retry: RetryOptions;",                                  // 7
        "};",                                                      // 8
        "type Pair = (A & { left: string }) & { right: string };", // 9
        "type Fn = (x: number) => void;",                          // 10
        "type Mapped = { [K in keyof A]-?: true };",               // 11
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "type RetryOptions 1-5",
            "variable RetryOptions.limit 2-2",
            "variable RetryOptions.shouldRetry 3-3",
            "method RetryOptions.delay 4-4",
            "type InitOptions 6-8",
            "variable InitOptions.retry 7-7",
            "type Pair 9-9",
            "variable Pair.left 9-9",
            "variable Pair.right 9-9",
            "type Fn 10-10",
            "type Mapped 11-11",
        ]
    );
}

#[test]
fn enum_members_are_not_symbols_const_enum_and_export_enum_work() {
    let source = src(&[
        "const enum CE { A, B }",
        "export enum E2 {",
        "  X = 1,",
        "}",
    ]);
    assert_eq!(symbols_of(&source), ["enum CE 1-1", "enum E2 2-4"]);
}

#[test]
fn namespaces_and_modules_are_other_with_prefixed_members() {
    let source = src(&[
        "export namespace NS {",                     // 1
        "  export function inner() {}",              // 2
        "  export class K {",                        // 3
        "    m() {}",                                // 4
        "  }",                                       // 5
        "  const hidden = 1;",                       // 6
        "}",                                         // 7
        "module Legacy { export const v = 1; }",     // 8
        "namespace A.B { export type T = string; }", // 9
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "other NS 1-7",
            "function NS.inner 2-2",
            "class NS.K 3-5",
            "method NS.K.m 4-4",
            "variable NS.hidden 6-6",
            "other Legacy 8-8",
            "variable Legacy.v 8-8",
            "other A.B 9-9",
            "type A.B.T 9-9",
        ]
    );
}

#[test]
fn ambient_modules_and_declare_global_have_no_addressable_name_their_declarations_are_listed_as_top_level(
) {
    let source = src(&[
        "declare module \"ambient\" {",                  // 1
        "  export function f(): void;",                  // 2
        "  export interface Options { debug: boolean }", // 3
        "}",                                             // 4
        "declare global {",                              // 5
        "  interface Window { x: number }",              // 6
        "  var globalThing: string;",                    // 7
        "}",                                             // 8
        "declare module \"*.svg\" { const url: string; export default url; }", // 9
    ]);
    assert_eq!(
        symbols_in(&source, "globals.d.ts"),
        [
            "function f 2-2",
            "interface Options 3-3",
            "variable Options.debug 3-3",
            "interface Window 6-6",
            "variable Window.x 6-6",
            "variable globalThing 7-7",
            "variable url 9-9",
        ]
    );
}

#[test]
fn nested_function_declarations_and_function_valued_consts_get_outer_inner_paths_at_any_depth() {
    let source = src(&[
        "function outer() {",                                            // 1
        "  function inner() {",                                          // 2
        "    function innermost() {}",                                   // 3
        "  }",                                                           // 4
        "  const viaConst = () => {",                                    // 5
        "    let deeper = function () {};",                              // 6
        "  };",                                                          // 7
        "  const notAFunction = 1, alsoArrow = async (x: number) => x;", // 8
        "  class AlsoNot {}",                                            // 9
        "  if (inner) { const inBlock = () => {}; }",                    // 10
        "}",                                                             // 11
        "const arrow = () => {",                                         // 12
        "  function viaArrow() {}",                                      // 13
        "};",                                                            // 14
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "function outer 1-11",
            "function outer.inner 2-4",
            "function outer.inner.innermost 3-3",
            "function outer.viaConst 5-7",
            "function outer.viaConst.deeper 6-6",
            "function outer.alsoArrow 8-8",
            "function arrow 12-14",
            "function arrow.viaArrow 13-13",
        ]
    );
}

#[test]
fn top_level_object_literals_methods_and_function_valued_properties_are_members() {
    let source = src(&[
        "export const handlers = {",    // 1
        "  onStart() {},",              // 2
        "  onStop: () => {},",          // 3
        "  onFn: function () {},",      // 4
        "  async onAsync() {},",        // 5
        "  get value() { return 1; },", // 6
        "  plain: 1,",                  // 7
        "  nested: { deep() {} },",     // 8
        "  ...spread,",                 // 9
        "  [computed]() {},",           // 10
        "  'quoted-key'() {},",         // 11
        "  [Symbol.iterator]() {},",    // 12
        "};",                           // 13
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "variable handlers 1-13",
            "method handlers.onStart 2-2",
            "method handlers.onStop 3-3",
            "method handlers.onFn 4-4",
            "method handlers.onAsync 5-5",
            "method handlers.value 6-6",
            "method handlers.quoted-key 11-11",
            "method handlers.@@iterator 12-12",
        ]
    );
}

#[test]
fn destructured_and_multiple_declarators_become_one_variable_per_name() {
    let source = src(&[
        "export const { a, b: renamed, ...rest } = obj;", // 1
        "const [first, , third] = arr;",                  // 2
        "const x = 1,",                                   // 3
        "  y = () => 2,",                                 // 4
        "  z = 3;",                                       // 5
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "variable a 1-1",
            "variable renamed 1-1",
            "variable rest 1-1",
            "variable first 2-2",
            "variable third 2-2",
            "variable x 3-3",
            "function y 4-4",
            "variable z 5-5",
        ]
    );
}

// ─── TypeScript symbols: immediately-invoked function expressions (legacy JS, UMD) ──────────────

#[test]
fn definitions_inside_a_top_level_iife_are_module_level_symbols() {
    let source = src(&[
        "(function ($) {",                                  // 1
        "  function helper() {}",                           // 2
        "  var counter = 0;",                               // 3
        "  $.fn.plugin = function () { helper(); };",       // 4
        "})(jQuery);",                                      // 5
        "!function () { function bang() {} }();",           // 6
        "(async () => { async function inArrow() {} })();", // 7
        "(function () { var x = 1; }());",                  // 8
        "(function () {})",                                 // 9  (not invoked)
    ]);
    assert_eq!(
        symbols_in(&source, "legacy.js"),
        [
            "function helper 2-2",
            "variable counter 3-3",
            "function bang 6-6",
            "function inArrow 7-7",
            "variable x 8-8",
        ]
    );
}

// ─── TypeScript symbols: duplicates and overloads ───────────────────────────────────────────────

#[test]
fn numbers_duplicate_paths_2_3_in_source_order_getter_setter_pairs_merged_declarations() {
    let source = src(&[
        "class A {",                          // 1
        "  get size(): number { return 1; }", // 2
        "  set size(v: number) {}",           // 3
        "}",                                  // 4
        "interface Merge { a: string }",      // 5
        "interface Merge { b: string }",      // 6
        "interface Merge { c: string }",      // 7
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class A 1-4",
            "method A.size 2-2",
            "method A.size~2 3-3",
            "interface Merge 5-5",
            "variable Merge.a 5-5",
            "interface Merge~2 6-6",
            "variable Merge.b 6-6",
            "interface Merge~3 7-7",
            "variable Merge.c 7-7",
        ]
    );
}

#[test]
fn parents_of_members_of_a_numbered_duplicate_point_at_that_duplicate() {
    let source = src(&[
        "interface Merge { a: string }",
        "interface Merge { b: string }",
    ]);
    let symbols = index_symbols(&source, "a.ts");
    assert_eq!(
        symbol(&symbols, "Merge.a").parent.as_deref(),
        Some("a.ts#Merge")
    );
    assert_eq!(
        symbol(&symbols, "Merge.b").parent.as_deref(),
        Some("a.ts#Merge~2")
    );
}

#[test]
fn skips_overload_signatures_when_an_implementation_follows_functions_and_methods_alike() {
    let source = src(&[
        "export function over(a: string): void;", // 1
        "export function over(a: number): void;", // 2
        "export function over(a: any): void {}",  // 3
        "class C {",                              // 4
        "  m(a: string): void;",                  // 5
        "  m(a: number): void;",                  // 6
        "  m(a: any): void {}",                   // 7
        "  static s(): void;",                    // 8
        "  static s(x?: number): void {}",        // 9
        "}",                                      // 10
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "function over 3-3",
            "class C 4-10",
            "method C.m 7-7",
            "method C.s 9-9"
        ]
    );
}

#[test]
fn keeps_ambient_declarations_without_an_implementation_d_ts_files() {
    let source = src(&[
        "declare function amb(x: number): void;",        // 1
        "declare const amb2: number;",                   // 2
        "export declare class DC {",                     // 3
        "  m(): void;",                                  // 4
        "  p: string;",                                  // 5
        "}",                                             // 6
        "export declare function two(a: string): void;", // 7
        "export declare function two(a: number): void;", // 8
    ]);
    assert_eq!(
        symbols_in(&source, "types.d.ts"),
        [
            "function amb 1-1",
            "variable amb2 2-2",
            "class DC 3-6",
            "method DC.m 4-4",
            "variable DC.p 5-5",
            "function two 7-7",
            "function two~2 8-8",
        ]
    );
}

// ─── TypeScript symbols: default exports ────────────────────────────────────────────────────────

#[test]
fn each_default_export_gives_its_symbol() {
    for (source, expected) in [
        ("export default class {}", "class default 1-1"),
        ("export default function () {}", "function default 1-1"),
        (
            "export default async function () {}",
            "function default 1-1",
        ),
        ("export default () => {};", "function default 1-1"),
        (
            "export default async (x: number) => x;",
            "function default 1-1",
        ),
        ("export default { a: 1 };", "variable default 1-1"),
        ("export default 42;", "variable default 1-1"),
        (
            "export default defineConfig({ a: 1 });",
            "variable default 1-1",
        ),
        ("export default class Named {}", "class Named 1-1"),
        ("export default function named() {}", "function named 1-1"),
        ("export default interface Shape {}", "interface Shape 1-1"),
    ] {
        assert_eq!(symbols_of(&format!("{source}\n")), [expected], "{source}");
    }
}

#[test]
fn gives_an_anonymous_default_class_its_members_and_an_object_literal_its_methods() {
    let source = src(&["export default class {", "  run() {}", "}"]);
    assert_eq!(
        symbols_of(&source),
        ["class default 1-3", "method default.run 2-2"]
    );
    let obj = src(&[
        "export default {",
        "  render() {},",
        "  data: () => 1,",
        "};",
    ]);
    assert_eq!(
        symbols_of(&obj),
        [
            "variable default 1-4",
            "method default.render 2-2",
            "method default.data 3-3"
        ]
    );
}

#[test]
fn export_default_foo_and_re_exports_add_no_symbol() {
    let source = src(&[
        "const foo = 1;",
        "export default foo;",
        "export { foo as bar };",
        "export * from \"./x\";",
    ]);
    assert_eq!(symbols_of(&source), ["variable foo 1-1"]);
}

// ─── TypeScript symbols: ranges exclude leading comments and include decorators/export ──────────

#[test]
fn excludes_jsdoc_and_line_comments_includes_export_and_decorators() {
    let source = src(&[
        "/** doc of A */",                 // 1
        "// another comment",              // 2
        "@Component({ a: 1 })",            // 3
        "export class A {",                // 4
        "  /** doc of m */",               // 5
        "  @Input()",                      // 6
        "  m() {}",                        // 7
        "",                                // 8
        "  // about field",                // 9
        "  @Prop() name: string;",         // 10
        "  @HostListener('click')",        // 11
        "  @Other()",                      // 12
        "  onClick() {}",                  // 13
        "}",                               // 14
        "",                                // 15
        "/**",                             // 16
        " * doc of f",                     // 17
        " */",                             // 18
        "export function f() {}",          // 19
        "",                                // 20
        "// leading",                      // 21
        "export const g = 1; // trailing", // 22
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class A 3-14",
            "method A.m 6-7",
            "variable A.name 10-10",
            "method A.onClick 11-13",
            "function f 19-19",
            "variable g 22-22",
        ]
    );
}

#[test]
fn includes_decorators_that_precede_the_export_keyword_and_declare_abstract_modifiers() {
    let source = src(&[
        "@Injectable()",                    // 1
        "export class S {}",                // 2
        "",                                 // 3
        "/** x */",                         // 4
        "export declare const d: number;",  // 5
        "class M {",                        // 6
        "  // c",                           // 7
        "  private static readonly x = 1;", // 8
        "  public async *gen() {}",         // 9
        "}",                                // 10
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class S 1-2",
            "variable d 5-5",
            "class M 6-10",
            "variable M.x 8-8",
            "method M.gen 9-9"
        ]
    );
}

#[test]
fn splits_a_multi_declarator_statement_between_its_symbols() {
    let source = src(&["export const first = 1,", "  second = 2;"]);
    assert_eq!(
        symbols_of(&source),
        ["variable first 1-1", "variable second 2-2"]
    );
    let symbols = index_symbols(&source, "a.ts");
    // Each declarator covers its own lines: the first keeps `export const`, the last the trailing `;`.
    assert_eq!(
        symbol(&symbols, "first").hash,
        hash_text("export const first = 1,")
    );
    assert_eq!(symbol(&symbols, "second").hash, hash_text("  second = 2;"));
}

#[test]
fn multi_line_symbols_cover_their_braces_hashes_are_hash_text_of_the_full_lines() {
    let source = src(&["class A {", "  m() {", "    return 1;", "  }", "}"]);
    let symbols = index_symbols(&source, "a.ts");
    let m = symbol(&symbols, "A.m");
    assert_eq!(m.range, Range::lines(2, 4));
    assert_eq!(m.hash, hash_text("  m() {\n    return 1;\n  }"));
    assert_eq!(
        symbol(&symbols, "A").hash,
        hash_text("class A {\n  m() {\n    return 1;\n  }\n}")
    );
}

#[test]
fn symbol_ranges_are_whole_lines_no_columns_file_hash_covers_the_file() {
    let source = src(&["export const a = 1;"]);
    let index = common::index_files(&[("a.ts", &source)]);
    assert_eq!(index.symbol("a.ts", "a").unwrap().range, Range::lines(1, 1));
    let file = index.files.iter().find(|f| f.path == "a.ts").unwrap();
    common::assert_match(
        &common::to_json(file),
        json!({
            "language": "typescript",
            "hash": hash_text(&source),
            "lines": 2, // a trailing newline yields a final empty line (splitLines)
        }),
    );
}

// ─── JavaScript and TSX files ───────────────────────────────────────────────────────────────────

#[test]
fn parses_js_mjs_cjs_jsx_as_javascript_including_jsx() {
    let index = common::index_files(&[
        ("a.js", src(&["export class A {", "  m() {}", "}"])),
        ("b.mjs", src(&["export function f() {}"])),
        (
            "c.cjs",
            src(&["function g() {}", "module.exports = { g };"]),
        ),
        (
            "d.jsx",
            src(&[
                "export const App = () => <div>hi</div>;",
                "export function Other() { return <App />; }",
            ]),
        ),
    ]);
    let files: Vec<String> = index
        .files
        .iter()
        .map(|f| {
            format!(
                "{}:{}",
                f.path,
                common::to_json(&f.language).as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            "a.js:javascript",
            "b.mjs:javascript",
            "c.cjs:javascript",
            "d.jsx:javascript",
        ]
    );
    assert_eq!(
        index.symbol_lines("a.js"),
        ["class A 1-3", "method A.m 2-2"]
    );
    assert_eq!(index.symbol_lines("b.mjs"), ["function f 1-1"]);
    assert_eq!(index.symbol_lines("c.cjs"), ["function g 1-1"]);
    assert_eq!(
        index.symbol_lines("d.jsx"),
        ["function App 1-1", "function Other 2-2"]
    );
    common::assert_match(
        &common::to_json(&index.languages)["javascript"],
        json!({ "files": 4, "refs": "heuristic" }),
    );
}

#[test]
fn tsx_function_components_class_components_generics_and_jsx_in_one_file() {
    let source = src(&[
        "import React from 'react';",                                    // 1
        "type Props = { title: string };",                               // 2
        "export const Header = ({ title }: Props) => <h1>{title}</h1>;", // 3
        "export function Page(props: Props): JSX.Element {",             // 4
        "  return (",                                                    // 5
        "    <div>",                                                     // 6
        "      <Header title={props.title} />",                          // 7
        "    </div>",                                                    // 8
        "  );",                                                          // 9
        "}",                                                             // 10
        "export default class Legacy extends React.Component<Props> {",  // 11
        "  render() {",                                                  // 12
        "    return <Page title='x' />;",                                // 13
        "  }",                                                           // 14
        "}",                                                             // 15
        "const identity = <T,>(x: T) => x;",                             // 16
    ]);
    assert_eq!(
        symbols_in(&source, "page.tsx"),
        [
            "type Props 2-2",
            "variable Props.title 2-2",
            "function Header 3-3",
            "function Page 4-10",
            "class Legacy 11-15",
            "method Legacy.render 12-14",
            "function identity 16-16",
        ]
    );
}

#[test]
fn a_ts_file_is_read_with_the_typescript_grammar_which_knows_angle_bracket_assertions() {
    let ts = src(&["const x = <number>y;", "export function f() {}"]);
    assert_eq!(
        symbols_in(&ts, "cast.ts"),
        ["variable x 1-1", "function f 2-2"]
    );
}

// ─── TypeScript symbols: test blocks ────────────────────────────────────────────────────────────

#[test]
fn describe_it_test_calls_with_a_literal_title_are_function_symbols_nested_by_describe_with_the_range_of_the_whole_call(
) {
    let source = src(&[
        "import { describe, it, expect } from \"vitest\";", // 1
        "",                                                 // 2
        "describe(\"Queue\", () => {",                      // 3
        "  describe(\"pop()\", () => {",                    // 4
        "    it(\"returns the oldest job\", () => {",       // 5
        "      expect(1).toBe(1);",                         // 6
        "    });",                                          // 7
        "",                                                 // 8
        "    it(\"returns undefined when empty\", async () => {", // 9
        "      expect(2).toBe(2);",                         // 10
        "    });",                                          // 11
        "  });",                                            // 12
        "  it(\"is FIFO\", () => {});",                     // 13
        "});",                                              // 14
        "",                                                 // 15
        "test(\"top-level test\", () => {",                 // 16
        "  expect(1).toBe(1);",                             // 17
        "});",                                              // 18
    ]);
    assert_eq!(
        symbols_in(&source, "queue.test.ts"),
        [
            "function Queue 3-14",
            "function Queue.pop() 4-12",
            "function Queue.pop().returns the oldest job 5-7",
            "function Queue.pop().returns undefined when empty 9-11",
            "function Queue.is FIFO 13-13",
            "function top-level test 16-18",
        ]
    );
    let symbols = index_symbols(&source, "queue.test.ts");
    assert_eq!(
        symbol(&symbols, "Queue.pop()").parent.as_deref(),
        Some("queue.test.ts#Queue")
    );
    assert_eq!(
        symbol(&symbols, "Queue.pop().returns the oldest job")
            .parent
            .as_deref(),
        Some("queue.test.ts#Queue.pop()")
    );
    assert_eq!(symbol(&symbols, "Queue").parent, None);
}

#[test]
fn covers_suite_context_only_skip_todo_concurrent_and_the_each_forms() {
    let source = src(&[
        "suite(\"S\", () => {",                                  // 1
        "  context(\"C\", () => {",                              // 2
        "    it.only(\"only\", () => {});",                      // 3
        "    it.skip(\"skipped\", () => {});",                   // 4
        "    it.todo(\"later\");",                               // 5
        "    test.concurrent(\"parallel\", async () => {});",    // 6
        "    it.each([1, 2])(\"each %i\", (n) => {});",          // 7
        "    test.skip.each([[1]])(\"skip each\", () => {});",   // 8
        "    describe.each`",                                    // 9
        "      a | b",                                           // 10
        "    `(\"tagged\", () => {",                             // 11
        "    });",                                               // 12
        "    it.skipIf(process.env.CI)(\"skip if\", () => {});", // 13
        "  });",                                                 // 14
        "});",                                                   // 15
    ]);
    assert_eq!(
        symbols_in(&source, "a.test.ts"),
        [
            "function S 1-15",
            "function S.C 2-14",
            "function S.C.only 3-3",
            "function S.C.skipped 4-4",
            "function S.C.later 5-5",
            "function S.C.parallel 6-6",
            "function S.C.each %i 7-7",
            "function S.C.skip each 8-8",
            "function S.C.tagged 9-12",
            "function S.C.skip if 13-13",
        ]
    );
}

#[test]
fn replaces_dot_and_hash_in_titles_by_underscore_and_collapses_whitespace_template_titles_without_substitutions_count(
) {
    let source = src(&[
        "describe(\"a.b  c#d\", () => {",                    // 1
        "  it(`two",                                         // 2
        "     lines`, () => {});",                           // 3
        "  it(\"with \\\"quotes\\\" and \\\\\", () => {});", // 4
        "});",                                               // 5
    ]);
    assert_eq!(
        symbols_in(&source, "a.test.js"),
        [
            "function a_b c_d 1-5",
            "function a_b c_d.two lines 2-3",
            "function a_b c_d.with \"quotes\" and \\ 4-4",
        ]
    );
}

#[test]
fn titles_that_are_not_literals_a_computed_describe_is_no_symbol_the_tests_inside_are_without_it_in_their_path(
) {
    let source = src(&[
        "describe(Queue.name, () => {",        // 1
        "  it(\"pushes\", () => {});",         // 2
        "  describe(`${kind} queue`, () => {", // 3
        "    it(\"pops\", () => {});",         // 4
        "  });",                               // 5
        "});",                                 // 6
        "it(`case ${n}`, () => {});",          // 7
        "test(name);",                         // 8
        "test(fn => fn)",                      // 9
    ]);
    assert_eq!(
        symbols_in(&source, "dyn.test.ts"),
        ["function pushes 2-2", "function pops 4-4"]
    );
}

#[test]
fn finds_tests_in_if_for_try_blocks_at_the_top_of_the_file_and_inside_describe_callbacks_and_in_expression_bodied_arrows(
) {
    let source = src(&[
        "if (process.env.SLOW) {",                                  // 1
        "  describe(\"slow\", () => {",                             // 2
        "    it(\"a\", () => {});",                                 // 3
        "  });",                                                    // 4
        "}",                                                        // 5
        "for (const c of cases) {",                                 // 6
        "  it(\"in a loop\", () => {});",                           // 7
        "}",                                                        // 8
        "describe(\"outer\", () => {",                              // 9
        "  try {",                                                  // 10
        "    it(\"in try\", () => {});",                            // 11
        "  } catch {}",                                             // 12
        "  if (x) {",                                               // 13
        "    it(\"if branch\", () => {});",                         // 14
        "  } else {",                                               // 15
        "    it(\"else branch\", () => {});",                       // 16
        "  }",                                                      // 17
        "});",                                                      // 18
        "describe(\"arrow body\", () => it(\"inner\", () => {}));", // 19
    ]);
    assert_eq!(
        symbols_in(&source, "nest.test.ts"),
        [
            "function slow 2-4",
            "function slow.a 3-3",
            "function in a loop 7-7",
            "function outer 9-18",
            "function outer.in try 11-11",
            "function outer.if branch 14-14",
            "function outer.else branch 16-16",
            "function arrow body 19-19",
            "function arrow body.inner 19-19",
        ]
    );
}

#[test]
fn does_not_treat_other_calls_as_tests_no_literal_title_and_no_callback_other_names_calls_used_as_values(
) {
    let source = src(&[
        "foo(\"title\", () => {});",              // 1
        "it.other(\"title\", () => {});",         // 2
        "const t = test(\"value\", () => {});",   // 3
        "expect(it(\"x\", () => {}));",           // 4
        "obj.test(\"member\", () => {});",        // 5
        "export function run() {",                // 6
        "  it(\"inside a function\", () => {});", // 7
        "}",                                      // 8
    ]);
    assert_eq!(
        symbols_in(&source, "x.ts"),
        ["variable t 3-3", "function run 6-8"]
    );
}

#[test]
fn declarations_inside_test_callbacks_are_not_symbols_the_tests_keep_only_the_calls_ranges() {
    let source = src(&[
        "describe(\"A\", () => {",      // 1
        "  const queue = new Queue();", // 2
        "  function helper() {}",       // 3
        "  class Fake {}",              // 4
        "  it(\"x\", () => {",          // 5
        "    const local = 1;",         // 6
        "  });",                        // 7
        "});",                          // 8
    ]);
    assert_eq!(
        symbols_in(&source, "a.test.ts"),
        ["function A 1-8", "function A.x 5-7"]
    );
}

#[test]
fn a_test_block_named_like_a_real_symbol_is_dropped_with_what_is_inside_it_declarations_keep_their_plain_paths(
) {
    let source = src(&[
        "describe(\"build\", () => {",    // 1
        "  it(\"works\", () => {});",     // 2
        "});",                            // 3
        "describe(\"other\", () => {",    // 4
        "  it(\"works\", () => {});",     // 5
        "});",                            // 6
        "export function build() {}",     // 7
        "export class Queue {}",          // 8
        "describe(\"Queue\", () => {});", // 9
    ]);
    assert_eq!(
        symbols_in(&source, "c.test.ts"),
        [
            "function other 4-6",
            "function other.works 5-5",
            "function build 7-7",
            "class Queue 8-8",
        ]
    );
}

#[test]
fn numbers_repeated_titles_2_like_any_duplicate_path() {
    let source = src(&[
        "it(\"works\", () => {});",
        "it(\"works\", () => {});",
        "describe(\"g\", () => {",
        "  it(\"works\", () => {});",
        "  it(\"works\", () => {});",
        "});",
    ]);
    assert_eq!(
        symbols_in(&source, "d.test.ts"),
        [
            "function works 1-1",
            "function works~2 2-2",
            "function g 3-6",
            "function g.works 4-4",
            "function g.works~2 5-5",
        ]
    );
}

#[test]
fn works_in_js_files_and_in_files_that_also_declare_things_around_the_tests() {
    let source = src(&[
        "const { describe, it } = require(\"node:test\");",
        "const util = require('./util');",
        "describe(\"util\", function () {",
        "  it(\"adds\", function () { util.add(1, 2); });",
        "});",
    ]);
    assert_eq!(
        symbols_in(&source, "util.test.js"),
        ["function util 3-5", "function util.adds 4-4"]
    );
}

// ─── TypeScript test blocks in the reference resolver ───

#[test]
fn sites_inside_a_test_are_from_the_test_a_describe_named_like_the_function_under_test_does_not_capture_its_calls(
) {
    let index = common::index_files(&[
        (
            "src/parse.ts",
            "export function parse(text: string): number {\n  return text.length;\n}\n".to_string(),
        ),
        (
            "src/parse.test.ts",
            src(&[
                r#"import { parse } from "./parse.ts";"#,
                r#"describe("parse", () => {"#,
                r#"  it("counts", () => {"#,
                r#"    parse("abc");"#,
                "  });",
                "});",
            ]),
        ),
    ]);
    let calls: Vec<String> = index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "call")
        .map(|r| format!("{} -> {}", r.from, r.to))
        .collect();
    assert_eq!(
        calls,
        ["src/parse.test.ts#parse.counts -> src/parse.ts#parse"]
    );
    // no reference points at a test block
    let tests: Vec<&str> = index
        .symbols
        .iter()
        .filter(|s| s.file == "src/parse.test.ts")
        .map(|s| s.id.as_str())
        .collect();
    assert!(!index.refs.iter().any(|r| tests.contains(&r.to.as_str())));
}
