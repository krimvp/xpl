//! Port of `packages/indexer/test/python-reads.test.ts`.
//!
//! `read` sites of the Python pack: names and attributes in value positions, minus targets, callees,
//! annotations, imports, bases and everything a function, lambda, comprehension or class binds locally.

mod common;
mod python_support;

use common::{extract, index_files, with_tree};
use python_support::{chain, covered, src};
use xpl_indexer::languages::types::{ClassifiedSite, SiteKind, Span};

/// `line: read qualifier.name «covered text»` for every read site of `source`.
fn reads(source: &str, path: &str) -> Vec<String> {
    let facts = extract(path, source);
    facts
        .sites
        .iter()
        .filter(|s| s.kind == SiteKind::Read)
        .map(|s| {
            format!(
                "{}: read {} «{}»",
                s.site.start_line,
                chain(s).join("."),
                covered(source, &s.site)
            )
        })
        .collect()
}

const NONE: [&str; 0] = [];

// ─── Python read sites ──────────────────────────────────────────────────────────────────────────

#[test]
fn module_variables_imports_self_x_and_module_attributes_not_calls_writes_annotations_bases_or_locals(
) {
    let source = src(&[
        "import os",
        "import mod.sub as ms",
        "from lib import CONST, helper",
        "LIMIT = 10",
        "counter = 0",
        "TABLE = {\"a\": 1}",
        "",
        "",
        "def plain(a, b: int = LIMIT, *args, c=CONST, **kw):",
        "    x = LIMIT + a",
        "    (p, q), r = TABLE, counter",
        "    for i, j in TABLE:",
        "        pass",
        "    with open(LIMIT) as fh, ctx() as (u, v):",
        "        pass",
        "    try:",
        "        pass",
        "    except OSError as e:",
        "        print(e)",
        "    y: int = 1",
        "    z: LIMIT",
        "    w = [k for k in TABLE if k > LIMIT]",
        "    if (n := helper(LIMIT)) > 1:",
        "        pass",
        "    global counter",
        "    counter += LIMIT",
        "    return lambda m, n=CONST: m + n + LIMIT + x + y",
        "",
        "",
        "class C(Base, ms.Other, metaclass=Meta):",
        "    attr = LIMIT",
        "    other = attr + 1",
        "",
        "    def m(self, cls_arg):",
        "        self.q = self.r + CONST",
        "        print(f\"{LIMIT!r} {self.q:>{CONST}}\")",
        "        call(kw=LIMIT, other=self.x.y)",
        "        os.path.join(ms.VALUE, mod.sub.X)",
        "        return self.attr, C.attr, os.sep",
        "",
        "    @property",
        "    def prop(self):",
        "        return LIMIT if self.attr else TABLE[\"a\"]",
        "",
        "",
        "def shadow(LIMIT):",
        "    return LIMIT",
        "",
        "",
        "def local_assign():",
        "    counter = 1",
        "    return counter + LIMIT",
        "",
        "",
        "def default_uses_outer(LIMIT=LIMIT):",
        "    return LIMIT",
        "",
        "",
        "match TABLE:",
        "    case {\"a\": LIMIT}:",
        "        pass",
        "if __name__ == \"__main__\":",
        "    print(LIMIT, counter)",
    ]);
    assert_eq!(
        reads(&source, "a.py"),
        [
            "9: read LIMIT «LIMIT»",
            "9: read CONST «CONST»",
            "10: read LIMIT «LIMIT»",
            "11: read TABLE «TABLE»",
            "11: read counter «counter»",
            "12: read TABLE «TABLE»",
            "14: read LIMIT «LIMIT»",
            "22: read TABLE «TABLE»",
            "22: read LIMIT «LIMIT»",
            "23: read LIMIT «LIMIT»",
            "26: read LIMIT «LIMIT»",
            "27: read CONST «CONST»",
            "27: read LIMIT «LIMIT»",
            "31: read LIMIT «LIMIT»",
            "35: read this.r «self.r»",
            "35: read CONST «CONST»",
            "36: read LIMIT «LIMIT»",
            "36: read this.q «self.q»",
            "36: read CONST «CONST»",
            "37: read LIMIT «LIMIT»",
            "37: read this.x «self.x»",
            "37: read this.x.y «self.x.y»",
            "38: read os «os»",
            "38: read os.path «os.path»",
            "38: read ms «ms»",
            "38: read ms.VALUE «ms.VALUE»",
            "39: read this.attr «self.attr»",
            "39: read C «C»", // the class itself, used as a namespace: a type reference once resolved
            "39: read C.attr «C.attr»",
            "39: read os «os»",
            "39: read os.sep «os.sep»",
            "43: read LIMIT «LIMIT»",
            "43: read this.attr «self.attr»",
            "43: read TABLE «TABLE»",
            "52: read LIMIT «LIMIT»",
            "55: read LIMIT «LIMIT»",
            "59: read TABLE «TABLE»",
            "63: read LIMIT «LIMIT»",
            "63: read counter «counter»",
        ]
    );
}

#[test]
fn annotations_the_bases_and_the_metaclass_of_a_class_are_not_reads_its_other_keyword_arguments_and_default_values_are(
) {
    let source = src(&[
        "from lib import Alias, Base, Meta",
        "X = 1",
        "",
        "",
        "class C(Base, metaclass=Meta, flag=X):",
        "    field: Alias = X",
        "",
        "    def m(self, a: Alias, b: X = X) -> Alias:",
        "        c: list[Alias] = [X]",
        "        return c",
        "",
        "",
        "class D(C[X]):",
        "    pass",
    ]);
    // (`metaclass=Meta` is a type reference)
    assert_eq!(
        reads(&source, "a.py"),
        [
            "5: read X «X»",
            "6: read X «X»",
            "8: read X «X»",
            "9: read X «X»"
        ]
    );
}

#[test]
fn a_name_assigned_anywhere_in_a_function_is_local_in_all_of_it_global_undoes_that_default_values_run_outside(
) {
    let source = src(&[
        "LIMIT = 1",
        "def before():",
        "    print(LIMIT)",
        "    LIMIT = 2",
        "def declared():",
        "    global LIMIT",
        "    print(LIMIT)",
        "    LIMIT = 3",
        "def loop():",
        "    for LIMIT in range(3):",
        "        pass",
        "    return LIMIT",
        "def nested():",
        "    LIMIT = 1",
        "    def inner():",
        "        return LIMIT",
        "    return inner",
        "def walrus():",
        "    if (LIMIT := 5):",
        "        return LIMIT",
        "def plain():",
        "    return LIMIT",
    ]);
    // only `declared` (global) and `plain` see the module variable
    assert_eq!(
        reads(&source, "a.py"),
        ["7: read LIMIT «LIMIT»", "22: read LIMIT «LIMIT»"]
    );
}

#[test]
fn class_bodies_a_name_bound_in_the_body_is_local_to_it_but_not_inside_its_methods_the_receivers_members_are_reads(
) {
    let source = src(&[
        "SHARED = 1",
        "class A:",
        "    SHARED = 2",
        "    own = SHARED",
        "    def m(self):",
        "        return SHARED, self.own",
        "class B:",
        "    other = SHARED",
    ]);
    assert_eq!(
        reads(&source, "a.py"),
        [
            "6: read SHARED «SHARED»",
            "6: read this.own «self.own»",
            "8: read SHARED «SHARED»",
        ]
    );
}

#[test]
fn a_star_import_may_bring_any_name_in_bare_names_are_candidates_then() {
    assert_eq!(
        reads(
            &src(&["from x import *", "def f():", "    return WHATEVER"]),
            "a.py"
        ),
        ["3: read WHATEVER «WHATEVER»"]
    );
    assert_eq!(
        reads(&src(&["def f():", "    return WHATEVER"]), "a.py"),
        NONE
    );
}

#[test]
fn a_member_of_a_local_is_a_candidate_only_when_the_local_has_a_type_fact() {
    let source = src(&[
        "class Own:",
        "    p = 1",
        "def f(typed: Own, untyped, made=Own()):",
        "    a = Own()",
        "    b = untyped.x",
        "    c = one + two",
        "    return typed.p, untyped.q, made.r, a.s, b.t, c.u",
    ]);
    // `untyped` and `c` have nothing to resolve members with; `b` is an alias of `untyped.x`, which is a fact
    assert_eq!(
        reads(&source, "a.py"),
        [
            "7: read typed.p «typed.p»",
            "7: read made.r «made.r»",
            "7: read a.s «a.s»",
            "7: read b.t «b.t»",
        ]
    );
}

// ─── Python read sites: classifySite agrees with extract ────────────────────────────────────────

fn classify_source() -> String {
    src(&[
        "LIMIT = 1",
        "class A:",
        "    n = 0",
        "    def m(self, o: 'A'):",
        "        return self.n + o.n + LIMIT",
        "    def f(self):",
        "        self.n = 1",
        "        self.m(LIMIT)",
    ])
}

#[test]
fn classifies_the_attribute_and_the_bare_name_of_a_read_flags_bare_names_and_leaves_writes_calls_and_targets(
) {
    let source = classify_source();
    let at = |line: i64, needle: &str, offset: i64| -> Option<ClassifiedSite> {
        let text = source.split('\n').nth((line - 1) as usize).unwrap();
        let col = text.find(needle).unwrap() as i64 + offset;
        with_tree("a.py", &source, None, |ctx, pack| {
            pack.classify_site(ctx, line, col + 1)
        })
    };
    let kind_and_bare = |found: Option<ClassifiedSite>| found.map(|c| (c.kind, c.bare));
    assert_eq!(
        at(5, "self.n", 5),
        Some(ClassifiedSite {
            kind: SiteKind::Read,
            site: Span::new(5, 16, 5, 21),
            bare: false,
        })
    );
    assert_eq!(at(5, "o.n", 2).map(|c| c.kind), Some(SiteKind::Read));
    assert_eq!(
        kind_and_bare(at(5, "LIMIT", 0)),
        Some((SiteKind::Read, true))
    );
    assert_eq!(at(7, "self.n", 5).map(|c| c.kind), Some(SiteKind::Write));
    assert_eq!(at(8, "self.m", 5).map(|c| c.kind), Some(SiteKind::Call));
    assert_eq!(
        kind_and_bare(at(8, "LIMIT", 0)),
        Some((SiteKind::Read, true))
    );
    assert_eq!(at(3, "n", 0), None); // the declaration `n = 0`
                                     // an identifier read; SCIP resolves it to a parameter, dropped by the mapper
    assert_eq!(
        kind_and_bare(at(5, "self", 0)),
        Some((SiteKind::Read, true))
    );
}

#[test]
fn every_read_extract_emits_is_classified_at_the_same_site() {
    let source = classify_source();
    with_tree("a.py", &source, None, |ctx, pack| {
        let facts = pack.extract(ctx).unwrap();
        let emitted: Vec<_> = facts
            .sites
            .iter()
            .filter(|s| s.kind == SiteKind::Read)
            .collect();
        assert!(emitted.len() > 2);
        for s in emitted {
            let text = covered(&source, &s.site);
            let col = s.site.start_col - 1 + text.rfind(&s.name).unwrap() as i64;
            let found = pack.classify_site(ctx, s.site.start_line, col + 1);
            assert_eq!(
                found.map(|c| (c.kind, c.site)),
                Some((SiteKind::Read, s.site)),
                "{text}"
            );
        }
    });
}

// ─── Python read references: heuristic resolution ───

fn read_refs(files: &[(&str, String)]) -> Vec<String> {
    index_files(files).ref_triples(Some("read"))
}

#[test]
fn module_variables_same_file_imported_through_a_module_class_attributes_and_typed_receivers() {
    assert_eq!(
        read_refs(&[
            ("pkg/__init__.py", String::new()),
            (
                "pkg/config.py",
                src(&["LIMIT = 3", "counter = 0", "def fn(): pass"]),
            ),
            (
                "pkg/model.py",
                src(&[
                    "class Opts:",
                    "    retries: int = 3",
                    "    name = 'x'",
                    "class Pool:",
                    "    size = 0",
                    "    shared = 1",
                ]),
            ),
            (
                "pkg/run.py",
                src(&[
                    "from . import config",
                    "from .config import LIMIT, fn",
                    "from .model import Opts, Pool",
                    "LOCAL = LIMIT",
                    "class Runner:",
                    "    pool: Pool",
                    "    def run(self, o: Opts):",
                    "        fn",
                    "        p = Pool()",
                    "        return LIMIT + config.counter + o.retries + self.pool.size + p.size + Pool.shared",
                ]),
            ),
        ]),
        [
            "pkg/run.py#LOCAL -> pkg/config.py#LIMIT (read)",
            "pkg/run.py#Runner.run -> pkg/config.py#fn (read)",
            "pkg/run.py#Runner.run -> pkg/config.py#LIMIT (read)",
            "pkg/run.py#Runner.run -> pkg/config.py#counter (read)",
            "pkg/run.py#Runner.run -> pkg/model.py#Opts.retries (read)",
            "pkg/run.py#Runner.run -> pkg/run.py#Runner.pool (read)",
            "pkg/run.py#Runner.run -> pkg/model.py#Pool.size (read)",
            "pkg/run.py#Runner.run -> pkg/model.py#Pool.size (read)",
            "pkg/run.py#Runner.run -> pkg/model.py#Pool.shared (read)",
        ]
    );
}

#[test]
fn instance_attributes_init_sets_are_fields_that_reads_link_to_ones_set_only_in_other_methods_are_not_symbols_and_link_nothing(
) {
    assert_eq!(
        read_refs(&[(
            "a.py",
            src(&[
                "class A:",
                "    declared: int = 0",
                "    def __init__(self):",
                "        self.dynamic = 1",
                "    def later(self):",
                "        self.late = 2",
                "    def m(self):",
                "        return self.dynamic + self.declared + self.late",
            ]),
        )]),
        [
            "a.py#A.m -> a.py#A.dynamic (read)",
            "a.py#A.m -> a.py#A.declared (read)"
        ]
    );
}

#[test]
fn function_and_method_values_are_reads_classes_remain_type_references() {
    assert_eq!(
        read_refs(&[(
            "a.py",
            src(&[
                "def helper(): pass",
                "class K:",
                "    def method(self): pass",
                "    value = 1",
                "VALUE = 2",
                "def f(k: K):",
                "    return [helper, K, k.method, VALUE, k.value]",
            ]),
        )]),
        [
            "a.py#f -> a.py#helper (read)",
            "a.py#f -> a.py#K.method (read)",
            "a.py#f -> a.py#VALUE (read)",
            "a.py#f -> a.py#K.value (read)",
        ]
    );
}

#[test]
fn the_nearest_member_of_a_name_decides_a_property_overriding_a_base_classs_attribute_is_not_a_variable(
) {
    assert_eq!(
        read_refs(&[(
            "a.py",
            src(&[
                "class Base:",
                "    name: str",
                "    kind: str = 'base'",
                "class Child(Base):",
                "    @property",
                "    def name(self):",
                "        return 'child'",
                "    def show(self):",
                "        return self.name, self.kind",
            ]),
        )]),
        [
            "a.py#Child.show -> a.py#Child.name (read)",
            "a.py#Child.show -> a.py#Base.kind (read)",
        ]
    );
}

#[test]
fn re_exported_variables_and_function_values_are_reads_classes_remain_type_references() {
    assert_eq!(
        read_refs(&[
            (
                "pkg/__init__.py",
                src(&[
                    "from .globals import request as request",
                    "from .app import App as App",
                    "from .helpers import url_for as url_for",
                ]),
            ),
            ("pkg/globals.py", "request = object()\n".to_string()),
            (
                "pkg/app.py",
                "class App:\n    default_config = {}\n".to_string(),
            ),
            ("pkg/helpers.py", "def url_for(): pass\n".to_string()),
            (
                "use.py",
                src(&[
                    "import pkg",
                    "from pkg import App, request",
                    "def f():",
                    "    return [pkg.request, pkg.App, pkg.url_for, App.default_config, request, App]",
                ]),
            ),
        ]),
        [
            "use.py#f -> pkg/globals.py#request (read)",
            "use.py#f -> pkg/helpers.py#url_for (read)",
            "use.py#f -> pkg/app.py#App.default_config (read)",
            "use.py#f -> pkg/globals.py#request (read)",
        ]
    );
}

#[test]
fn test_functions_and_classes_read_like_any_other_symbol() {
    assert_eq!(
        read_refs(&[
            ("src.py", "LIMIT = 1\n".to_string()),
            (
                "test_src.py",
                src(&[
                    "import unittest",
                    "from src import LIMIT",
                    "class T(unittest.TestCase):",
                    "    def test_limit(self):",
                    "        self.assertEqual(LIMIT, 1)",
                ]),
            ),
        ]),
        ["test_src.py#T.test_limit -> src.py#LIMIT (read)"]
    );
}
