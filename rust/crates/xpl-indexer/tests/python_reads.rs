//! Port of `packages/indexer/test/python-reads.test.ts`.
//!
//! `read` sites of the Python pack: names and attributes in value positions, minus targets, callees,
//! annotations, imports, bases and everything a function, lambda, comprehension or class binds locally.
//!
//! Left for whoever ports `build.ts` and the resolver: the six tests of "Python read references: heuristic
//! resolution" ("module variables (same file, imported, through a module), class attributes, and typed
//! receivers", "instance attributes `__init__` sets are fields that reads link to; ...", "function and method
//! values are reads; classes remain type references", "the nearest member of a name decides: ...",
//! "re-exported variables and function values are reads; ...", "test functions and classes read like any
//! other symbol"). They read `refTriples(index, "read")`.

mod common;
mod python_support;

use common::{extract, with_tree};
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
