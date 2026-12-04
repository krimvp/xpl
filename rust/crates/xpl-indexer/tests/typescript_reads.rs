//! Port of `packages/indexer/test/typescript-reads.test.ts`: `read` sites of the TypeScript / JavaScript pack:
//! what is a read, which bare names are local, which member accesses can be resolved.

mod common;

use common::{covered, index_files};
use xpl_indexer::languages::types::SiteKind;

fn src(lines: &[&str]) -> String {
    lines.join("\n") + "\n"
}

/// `line: read qualifier.name «covered text»` for every read site of `source`.
fn reads_in(source: &str, path: &str) -> Vec<String> {
    let facts = common::extract(path, source);
    facts
        .sites
        .iter()
        .filter(|s| s.kind == SiteKind::Read)
        .map(|s| {
            let mut name = s.qualifier.clone();
            name.push(s.name.clone());
            format!(
                "{}: read {} «{}»",
                s.site.start_line,
                name.join("."),
                covered(source, &s.site)
            )
        })
        .collect()
}

fn reads(source: &str) -> Vec<String> {
    reads_in(source, "a.ts")
}

// ─── read sites: names, members, and what is left out ───────────────────────────────────────────

#[test]
fn bare_module_variables_imports_this_f_typed_receivers_statics_and_chains_not_calls_writes_declarations_or_locals(
) {
    let source = src(&[
        "import { CONFIG, helper } from \"./config\";",
        "import * as ns from \"./ns\";",
        "const LIMIT = 10;",
        "let counter = 0;",
        "const table = { a: 1 };",
        "class Box {",
        "  size = 0;",
        "  #secret = 1;",
        "  static kind = \"box\";",
        "  inc(other: Box): number {",
        "    this.size += 1;",
        "    this.size++;",
        "    this.size = this.size + LIMIT;",
        "    counter++;",
        "    const local = this.size + other.size;",
        "    const { size } = this;",
        "    helper(this.#secret, Box.kind, ns.VALUE, CONFIG.retries);",
        "    return local + size + counter + table.a;",
        "  }",
        "}",
        "function f(LIMIT: number, cb = counter) {",
        "  return LIMIT + cb;",
        "}",
        "function g() {",
        "  const counter = 1;",
        "  { let table = 2; use(table); }",
        "  for (const LIMIT of [1]) use(LIMIT);",
        "  try { boom(); } catch (CONFIG) { use(CONFIG); }",
        "  return counter + LIMIT;",
        "}",
        "const h = (LIMIT) => LIMIT + counter;",
        "const o = { LIMIT, counter, [table.a]: 1, key: LIMIT };",
        "export default LIMIT;",
        "type T = typeof LIMIT;",
        "label: for (;;) { break label; }",
        "use(`${LIMIT}`, ...[counter], <div a={LIMIT}>{counter}</div>);",
    ]);
    assert_eq!(
        reads_in(&source, "a.tsx"),
        [
            "13: read this.size «this.size»",
            "13: read LIMIT «LIMIT»",
            "15: read this.size «this.size»",
            "15: read other.size «other.size»",
            "17: read this.#secret «this.#secret»",
            "17: read Box «Box»", // the class used as a namespace: a type reference once resolved
            "17: read Box.kind «Box.kind»",
            "17: read ns «ns»",
            "17: read ns.VALUE «ns.VALUE»",
            "17: read CONFIG «CONFIG»",
            "17: read CONFIG.retries «CONFIG.retries»",
            "18: read counter «counter»",
            "18: read table «table»",
            "18: read table.a «table.a»",
            "21: read counter «counter»",
            "29: read LIMIT «LIMIT»",
            "31: read counter «counter»",
            "32: read LIMIT «LIMIT»",
            "32: read counter «counter»",
            "32: read table «table»",
            "32: read table.a «table.a»",
            "32: read LIMIT «LIMIT»",
            "33: read LIMIT «LIMIT»",
            "36: read LIMIT «LIMIT»",
            "36: read counter «counter»",
            "36: read LIMIT «LIMIT»",
            "36: read counter «counter»",
        ]
    );
}

#[test]
fn scopes_parameters_block_and_loop_variables_catch_bindings_hoisted_vars_and_destructuring_hide_a_module_variable_namespaces_and_iifes_do_not(
) {
    let source = src(&[
        "const A = 1, B = 2, C = 3, D = 4, E = 5, F = 6;",
        "namespace NS {",
        "  export const inner = A;",
        "  function useIt() { return inner + A; }",
        "}",
        "(function () {",
        "  var iife = B;",
        "  function inside() { return iife + B; }",
        "})();",
        "function hoist() {",
        "  if (true) { var A = 1; }",
        "  return A + B;",
        "}",
        "function destruct({ C, x: [D], ...rest }, [E = F]) {",
        "  return C + D + E + F + rest;",
        "}",
        "function blockFn() {",
        "  { function B() {} }",
        "  return B;",
        "}",
        "class K {",
        "  field = A;",
        "  other = this.field + B;",
        "  m() {",
        "    delete this.field;",
        "    const t = typeof C, u = this.other as number, v = this.other!;",
        "    const w = this?.field ?? D;",
        "    return [t, u, v, w, this.other?.x.y];",
        "  }",
        "  static s = K.s2;",
        "  static s2 = E;",
        "}",
        "function param(a = A, { b = B } = {}) { return [a, b]; }",
        "const arrow = async (A) => A + B;",
        "switch (C) { case D: { const E = 1; break; } default: E; }",
        "for (const [i, j] of [[1, 2]]) { i + j + F; }",
        "for (var A2 = 0; A2 < B; A2++) {}",
        "x = C;",
    ]);
    assert_eq!(
        reads(&source),
        [
            "3: read A «A»",
            "4: read inner «inner»",
            "4: read A «A»",
            "7: read B «B»",
            "8: read iife «iife»",
            "8: read B «B»",
            "12: read B «B»",
            "14: read F «F»",
            "15: read F «F»",
            "19: read B «B»",
            "22: read A «A»",
            "23: read this.field «this.field»",
            "23: read B «B»",
            "25: read this.field «this.field»",
            "26: read C «C»",
            "26: read this.other «this.other»",
            "26: read this.other «this.other»",
            "27: read this.field «this?.field»",
            "27: read D «D»",
            "28: read this.other «this.other»",
            "28: read this.other.x «this.other?.x»",
            "28: read this.other.x.y «this.other?.x.y»",
            "30: read K «K»",
            "30: read K.s2 «K.s2»",
            "31: read E «E»",
            "33: read A «A»",
            "33: read B «B»",
            "34: read B «B»",
            "35: read C «C»",
            "35: read D «D»",
            "35: read E «E»",
            "36: read F «F»",
            "37: read B «B»",
            "38: read C «C»",
        ]
    );
}

#[test]
fn a_member_access_is_a_candidate_when_its_receiver_is_this_super_a_call_a_cast_a_name_of_the_file_or_a_typed_local(
) {
    let source = src(&[
        "import { cfg } from './cfg';",
        "const own = { a: 1 };",
        "class Base { x = 1; }",
        "function getOwn(): Own { return new Own(); }",
        "class K extends Base {",
        "  m(typed: Own, untyped, inferred = new Own()) {",
        "    super.x;",                // super
        "    typed.p;",                // typed parameter
        "    untyped.q;",              // parameter without a type: nothing to resolve
        "    inferred.r;",             // default value `new Own()` gives it a type
        "    const made = new Own();", //
        "    made.s;",                 // local of an evident type
        "    const bare = one + two;", //
        "    bare.t;",                 // local without a type fact
        "    (this.x as Own).u;",      // cast
        "    getOwn().v;",             // call result
        "    cfg.w;",                  // import
        "    own.a;",                  // name of the file
        "    unknown.z;",              // not declared, imported or local: a global
        "  }",
        "}",
    ]);
    assert_eq!(
        reads(&source),
        [
            "7: read super.x «super.x»",
            "8: read typed.p «typed.p»",
            "10: read inferred.r «inferred.r»",
            "12: read made.s «made.s»",
            "15: read this.x «this.x»",
            "15: read :Own.u «(this.x as Own).u»",
            "16: read getOwn().v «getOwn().v»",
            "17: read cfg «cfg»",
            "17: read cfg.w «cfg.w»",
            "18: read own «own»",
            "18: read own.a «own.a»",
        ]
    );
}

#[test]
fn a_member_access_spanning_more_than_10_lines_is_reported_by_its_property_only() {
    let steps: Vec<String> = (0..12).map(|i| format!("      .step{i}")).collect();
    let mut lines = vec!["class A {", "  m() {", "    return this"];
    lines.extend(steps.iter().map(String::as_str));
    lines.extend(["      .last;", "  }", "}"]);
    let source = src(&lines);
    let found: Vec<String> = reads(&source)
        .into_iter()
        .filter(|r| r.contains("«last»"))
        .collect();
    assert_eq!(
        found,
        ["16: read this.step0.step1.step2.step3.step4.step5.step6.step7.step8.step9.step10.step11.last «last»"]
    );
}

#[test]
fn does_not_read_object_keys_member_names_labels_imports_exports_of_names_heritage_or_jsx_tag_names(
) {
    let source = src(&[
        "import { a as b } from './x';",
        "export { c as d };",
        "const c = 1, a = 2, b2 = 3;",
        "const o = { a: 1, [c]: 2, method() {}, get g() { return 1; } };",
        "class X extends a implements b2 { a = 1; }",
        "enum E { c, d = c }",
        "const el = <a.b c={1}><c /></a.b>;",
        "interface I { a: number; c(): void; }",
        "type T = typeof a;",
        "declare const declared: number;",
        "outer: for (;;) { break outer; }",
    ]);
    // `[c]: 2` and `d = c` read c; `<a.b>` reads a (a value, twice: opening and closing tag), `<c />` is an
    // intrinsic element
    assert_eq!(
        reads_in(&source, "a.tsx"),
        [
            "4: read c «c»",
            "6: read c «c»",
            "7: read a «a»",
            "7: read a «a»"
        ]
    );
}

#[test]
fn the_parts_of_a_type_query_or_a_module_path_are_not_member_reads_however_long_the_path() {
    let source = src(&[
        "import * as a from './a';",
        "type T = typeof a.b.c.d.e.f;",
        "type U = typeof a.b<string>;",
        "declare namespace a.b.c.d.e { const q: number; }",
        "import x = a.b.c.d.e;",
        "export const w = a.b.c.d;",
    ]);
    assert_eq!(
        reads(&source),
        [
            "2: read a «a»",
            "3: read a «a»",
            "4: read a «a»",
            "5: read a «a»",
            "6: read a «a»",
            "6: read a.b «a.b»",
            "6: read a.b.c «a.b.c»",
            "6: read a.b.c.d «a.b.c.d»",
        ]
    );
}

#[test]
fn what_a_scope_binds_is_asked_once_per_scope_but_answered_per_use_siblings_nesting_and_later_blocks_differ(
) {
    let source = src(&[
        "const A = 1;",
        "function f(A) { { use(A); } return A; }", // parameter: both uses are bound
        "function g() { { use(A); } return A; }",  // nothing binds it: two reads
        "function h() { const A = 2; { use(A); } return A; }", // bound in the function block
        "function i() { { const A = 3; } use(A); return A; }", // the block's own: two reads after it
        "function j() { for (const A of []) { use(A); } return A; }", // loop variable: one read after the loop
        "function k() { try { use(A); } catch (A) { use(A); } return A; }", // catch parameter: two reads
        "const m = () => { use(A); return (A) => A; };", // the arrow's own parameter hides it only inside
        "use(A);",
    ]);
    assert_eq!(
        reads(&source),
        [
            "3: read A «A»",
            "3: read A «A»",
            "5: read A «A»",
            "5: read A «A»",
            "6: read A «A»",
            "7: read A «A»",
            "7: read A «A»",
            "8: read A «A»",
            "9: read A «A»",
        ]
    );
}

#[test]
fn a_local_of_a_known_type_is_a_candidate_only_where_that_local_is_visible() {
    let source = src(&[
        "import { Foo } from './foo';",
        "const c = { x: 1 };",
        "function f() { const c: Foo = make(); return c.x; }", // typed local
        "function g() { const c = 1 + 2; return c.x; }",       // a local without a type fact
        "function h(c) { return c.x; }",                       // an untyped parameter
        "function k(c: Foo) { { return c.x; } }",              // typed parameter, used in a block
        "function m() { return c.x; }",                        // the module's `c`
    ]);
    assert_eq!(
        reads(&source),
        [
            "3: read c.x «c.x»",
            "6: read c.x «c.x»",
            "7: read c «c»",
            "7: read c.x «c.x»",
        ]
    );
}

// ─── read references: heuristic resolution ───

fn read_refs(files: &[(&str, String)]) -> Vec<String> {
    index_files(files).ref_triples(Some("read"))
}

#[test]
fn module_variables_same_file_imported_through_a_namespace_import_and_a_re_export_from_the_module_scope_at_the_top_level(
) {
    assert_eq!(
        read_refs(&[
            (
                "config.ts",
                src(&[
                    "export const LIMIT = 3;",
                    "export let counter = 0;",
                    "export function fn() {}",
                ]),
            ),
            ("index.ts", "export * from './config';\n".to_string()),
            (
                "a.ts",
                src(&[
                    "import { LIMIT, fn } from './config';",
                    "import * as cfg from './index';",
                    "const local = LIMIT;",
                    "export function f() {",
                    "  fn;",
                    "  return LIMIT + cfg.counter + local;",
                    "}",
                ]),
            ),
        ]),
        [
            "a.ts#local -> config.ts#LIMIT (read)", // the initialiser of a variable is inside its symbol
            "a.ts#f -> config.ts#fn (read)",
            "a.ts#f -> config.ts#LIMIT (read)",
            "a.ts#f -> config.ts#counter (read)",
            "a.ts#f -> a.ts#local (read)",
        ]
    );
}

#[test]
fn fields_and_properties_this_f_this_f_g_through_declared_types_typed_parameters_and_locals_statics_interface_properties(
) {
    assert_eq!(
        read_refs(&[
            (
                "types.ts",
                src(&[
                    "export interface Options { retries: number; nested: { depth: number }; inner: Inner }",
                    "export interface Inner { depth: number }",
                    "export class Pool { size = 0; static shared = 1; }",
                ]),
            ),
            (
                "a.ts",
                src(&[
                    "import { Pool, Options } from './types';",
                    "export class Runner {",
                    "  private pool: Pool = new Pool();",
                    "  opts: Options;",
                    "  run(o: Options) {",
                    "    const p = new Pool();",
                    "    return this.pool.size + this.opts.inner.depth + o.retries + p.size + Pool.shared;",
                    "  }",
                    "}",
                ]),
            ),
        ]),
        [
            "a.ts#Runner.run -> a.ts#Runner.pool (read)",
            "a.ts#Runner.run -> types.ts#Pool.size (read)",
            "a.ts#Runner.run -> a.ts#Runner.opts (read)",
            "a.ts#Runner.run -> types.ts#Options.inner (read)",
            "a.ts#Runner.run -> types.ts#Inner.depth (read)",
            "a.ts#Runner.run -> types.ts#Options.retries (read)",
            "a.ts#Runner.run -> types.ts#Pool.size (read)",
            "a.ts#Runner.run -> types.ts#Pool.shared (read)",
        ]
    );
}

#[test]
fn function_and_method_values_are_reads_classes_and_enums_remain_type_references_unknown_members_are_not_guessed(
) {
    assert_eq!(
        read_refs(&[(
            "a.ts",
            src(&[
                "function helper() {}",
                "class Klass { method() {} field = 1; handler = () => {}; }",
                "enum Color { Red }",
                "const value = 1;",
                "export function f(k: Klass, unknown) {",
                "  const cb = helper;",
                "  const m = k.method;",
                "  const h = k.handler;",
                "  const c = Klass;",
                "  const r = Color.Red;",
                "  unknown.field;",
                "  return [value, k.field];",
                "}",
            ]),
        )]),
        [
            "a.ts#f -> a.ts#helper (read)",
            "a.ts#f -> a.ts#Klass.method (read)",
            "a.ts#f -> a.ts#Klass.handler (read)",
            "a.ts#f -> a.ts#value (read)",
            "a.ts#f -> a.ts#Klass.field (read)",
        ]
    );
}

#[test]
fn re_exported_function_values_and_variables_are_reads_classes_remain_type_references() {
    assert_eq!(
        read_refs(&[
            (
                "lib/index.ts",
                src(&[
                    "export { LIMIT } from './consts';",
                    "export { Klass } from './klass';",
                    "export { helper as aid } from './fn';",
                ]),
            ),
            ("lib/consts.ts", "export const LIMIT = 1;\n".to_string()),
            (
                "lib/klass.ts",
                "export class Klass { static shared = 1; }\n".to_string(),
            ),
            ("lib/fn.ts", "export function helper() {}\n".to_string()),
            (
                "use.ts",
                src(&[
                    "import * as lib from './lib/index';",
                    "import { Klass, aid, LIMIT } from './lib/index';",
                    "export const all = [lib.LIMIT, lib.Klass, lib.aid, Klass.shared, Klass, aid, LIMIT];",
                ]),
            ),
        ]),
        [
            "use.ts#all -> lib/consts.ts#LIMIT (read)",
            "use.ts#all -> lib/fn.ts#helper (read)",
            "use.ts#all -> lib/klass.ts#Klass.shared (read)",
            "use.ts#all -> lib/fn.ts#helper (read)",
            "use.ts#all -> lib/consts.ts#LIMIT (read)",
        ]
    );
}

#[test]
fn locals_parameters_and_shadowed_names_are_not_reads_of_the_module_variable_of_the_same_name() {
    assert_eq!(
        read_refs(&[(
            "a.ts",
            src(&[
                "const limit = 1;",
                "export function byParam(limit: number) { return limit; }",
                "export function byLocal() { const limit = 2; return limit; }",
                "export function byLoop() { for (const limit of [1]) use(limit); }",
                "export function shared() { return limit; }",
            ]),
        )]),
        ["a.ts#shared -> a.ts#limit (read)"]
    );
}

#[test]
fn a_read_is_not_a_write_a_call_or_the_recursion_of_its_own_symbol_the_initialiser_of_a_variable_reads_from_it(
) {
    assert_eq!(
        read_refs(&[(
            "a.ts",
            src(&[
                "let total = 0;",
                "const base = 10;",
                "const derived = base * 2;",
                "export function f() { total += base; total = 1; total++; return total; }",
            ]),
        )]),
        [
            "a.ts#derived -> a.ts#base (read)",
            "a.ts#f -> a.ts#base (read)",
            "a.ts#f -> a.ts#total (read)",
        ]
    );
}

#[test]
fn test_blocks_read_like_any_function_from_the_test_to_the_variables_of_the_code_under_test() {
    assert_eq!(
        read_refs(&[
            (
                "src.ts",
                "export const LIMIT = 1;\nexport class Q { size = 0; }\n".to_string(),
            ),
            (
                "src.test.ts",
                src(&[
                    "import { LIMIT, Q } from './src';",
                    "describe('Q', () => {",
                    "  it('has a size', () => {",
                    "    const q = new Q();",
                    "    expect(q.size).toBe(LIMIT);",
                    "  });",
                    "});",
                ]),
            ),
        ]),
        [
            "src.test.ts#Q.has a size -> src.ts#Q.size (read)",
            "src.test.ts#Q.has a size -> src.ts#LIMIT (read)",
        ]
    );
}
