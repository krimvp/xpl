//! Port of `packages/indexer/test/python-symbols.test.ts`.
//!
//! TypeScript reads the symbols of these tests from an index (`indexFiles`); here they come from
//! `assemble_symbols` on the facts of the one file, which is what `buildIndex` stores for it.
//!
//! Left for whoever ports `build.ts` and the resolver: the last assertion of "attributes `__init__` sets on
//! `self` are fields of the class" (`hasRef(index, "a.py#Queue._ready", "a.py#Job", "type-ref")`).

mod common;
mod python_support;

use std::fs;

use common::{extract, repo_root, symbols_of, with_tree};
use python_support::{src, symbols_of_file, symbols_of_source};
use serde_json::json;
use xpl_core::util::{utf16_len, utf16_slice};
use xpl_indexer::languages::types::{SiteKind, Span};

// ─── Python symbols: kinds and paths (ARCHITECTURE.md §3 table) ─────────────────────────────────

#[test]
fn covers_classes_functions_methods_module_and_class_variables_and_nesting() {
    let source = src(&[
        "import os",                                     // 1
        "",                                              // 2
        "MAX = 10",                                      // 3
        "name: str = \"x\"",                             // 4
        "bare: int",                                     // 5
        "",                                              // 6
        "class Runner:",                                 // 7
        "    \"\"\"Docstring.\"\"\"",                    // 8
        "    count = 0",                                 // 9
        "    queue: Queue",                              // 10
        "    timeout: float = 1.5",                      // 11
        "",                                              // 12
        "    def __init__(self, queue: Queue) -> None:", // 13
        "        self.queue = queue",                    // 14
        "",                                              // 15
        "    async def dispatch(self) -> None:",         // 16
        "        def inner():",                          // 17
        "            pass",                              // 18
        "        class Local:",                          // 19
        "            def run(self): ...",                // 20
        "",                                              // 21
        "    class Config:",                             // 22
        "        debug = False",                         // 23
        "",                                              // 24
        "def helper(a: int) -> int:",                    // 25
        "    x = 1",                                     // 26
        "    def nested():",                             // 27
        "        return a",                              // 28
        "    return nested()",                           // 29
        "",                                              // 30
        "async def fetch(): ...",                        // 31
    ]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "variable MAX 3-3",
            "variable name 4-4",
            "variable bare 5-5",
            "class Runner 7-23",
            "variable Runner.count 9-9",
            "variable Runner.queue 10-10",
            "variable Runner.timeout 11-11",
            "method Runner.__init__ 13-14",
            "method Runner.dispatch 16-20",
            "function Runner.dispatch.inner 17-18",
            "class Runner.dispatch.Local 19-20",
            "method Runner.dispatch.Local.run 20-20",
            "class Runner.Config 22-23",
            "variable Runner.Config.debug 23-23",
            "function helper 25-29",
            "function helper.nested 27-28",
            "function fetch 31-31",
        ]
    );
}

#[test]
fn assigns_parents_to_members_and_nested_definitions_module_level_symbols_have_none() {
    let source = src(&[
        "class A:",
        "    def m(self):",
        "        def inner(): ...",
        "",
        "def top(): ...",
    ]);
    let symbols = symbols_of("a.py", &source, &extract("a.py", &source));
    let symbol = |path: &str| symbols.iter().find(|s| s.path == path).unwrap();
    assert_eq!(symbol("A").parent, None);
    assert_eq!(symbol("A.m").parent.as_deref(), Some("a.py#A"));
    assert_eq!(symbol("A.m.inner").parent.as_deref(), Some("a.py#A.m"));
    assert_eq!(symbol("A.m.inner").id, "a.py#A.m.inner");
    assert_eq!(symbol("top").parent, None);
}

#[test]
fn class_level_and_module_level_variables_are_single_name_assignments_and_the_names_of_tuple_targets(
) {
    let source = src(&[
        "a = 1",              // 1
        "b: int = 2",         // 2
        "c = d = 3",          // 3
        "e, f = 1, 2",        // 4
        "g.h = 5",            // 5
        "i[0] = 6",           // 6
        "j += 7",             // 7
        "k = lambda x: x",    // 8
        "l = (",              // 9
        "    1 +",            // 10
        "    2",              // 11
        ")",                  // 12
        "for m in range(3):", // 13
        "    n = 1",          // 14
        "class C:",           // 15
        "    o = p = 1",      // 16
        "    (q) = 2",        // 17
    ]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "variable a 1-1",
            "variable b 2-2",
            "variable c 3-3", // a chain defines a symbol for its first target
            "variable e 4-4", // each name of a tuple target, with the statement's range
            "variable f 4-4",
            "variable k 8-8",  // a lambda is still a variable
            "variable l 9-12", // multi-line statements keep their whole extent
            "class C 15-17",
            "variable C.o 16-16",
            "variable C.q 17-17",
        ]
    );
}

#[test]
fn attributes_init_sets_on_self_are_fields_of_the_class_once_each_after_what_the_class_body_declares(
) {
    let source = src(&[
        "class Queue:",                                    // 1
        "    limit: int",                                  // 2
        "",                                                // 3
        "    def __init__(self, config: Config) -> None:", // 4
        "        self._ready: list[Job] = []",             // 5
        "        self.limit = config.limit",               // 6  declared in the class body already
        "        self.dead = []",                          // 7
        "        if config.trace:",                        // 8
        "            self.tracer = Tracer()",              // 9
        "        self.dead = [1]",                         // 10 set twice: one field
        "        other.x = 1",                             // 11 not the receiver
        "        def later():",                            // 12
        "            self.inner = 1", // 13 a nested function's assignment is not the constructor's
        "",                           // 14
        "    def push(self, job: Job) -> None:", // 15
        "        self.pushed = job",  // 16 set outside __init__: not a field
    ]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "class Queue 1-16",
            "variable Queue.limit 2-2",
            "method Queue.__init__ 4-13",
            "variable Queue._ready 5-5",
            "variable Queue.dead 7-7",
            "variable Queue.tracer 9-9",
            "function Queue.__init__.later 12-13",
            "method Queue.push 15-16",
        ]
    );
    let longer = source + &src(&["class Job: ...", "class Config: ...", "class Tracer: ..."]);
    let symbols = symbols_of("a.py", &longer, &extract("a.py", &longer));
    let ready = symbols.iter().find(|s| s.path == "Queue._ready").unwrap();
    assert_eq!(ready.parent.as_deref(), Some("a.py#Queue"));
}

#[test]
fn pep_695_type_aliases_are_type_symbols() {
    let source = src(&[
        "type Pair = tuple[int, int]",
        "type Box[T] = list[T]",
        "X = 1",
    ]);
    assert_eq!(
        symbols_of_source(&source),
        ["type Pair 1-1", "type Box 2-2", "variable X 3-3"]
    );
}

#[test]
fn does_not_throw_on_syntax_errors_and_keeps_what_it_can_read() {
    let source = src(&[
        "class Ok:",            // 1
        "    def m(self): ...", // 2
        "",                     // 3
        "def broken(:",         // 4
        "    pass",             // 5
        "",                     // 6
        "class Also(:",         // 7
        "",                     // 8
        "def after(): ...",     // 9
    ]);
    let facts = extract("a.py", &source);
    let paths: Vec<&str> = facts.symbols.iter().map(|s| s.path.as_str()).collect();
    assert!(paths.contains(&"Ok"));
    assert!(paths.contains(&"Ok.m"));
    assert!(paths.contains(&"after"));
}

// ─── Python symbols: ranges ─────────────────────────────────────────────────────────────────────

#[test]
fn ranges_start_at_the_first_decorator_and_exclude_leading_comments() {
    let source = src(&[
        "# leading comment",                                // 1
        "@decorator",                                       // 2
        "@other(arg=1)  # trailing comment on a decorator", // 3
        "class A:",                                         // 4
        "    # comment about m",                            // 5
        "    @staticmethod",                                // 6
        "    def m(): ...",                                 // 7
        "",                                                 // 8
        "# comment before f",                               // 9
        "@a.b.c",                                           // 10
        "# comment between decorator and def",              // 11
        "def f():",                                         // 12
        "    pass",                                         // 13
        "",                                                 // 14
        "# comment before g",                               // 15
        "",
        "def g(): ...", // 17
    ]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "class A 2-7",
            "method A.m 6-7",
            "function f 10-13",
            "function g 17-17"
        ]
    );
}

#[test]
fn columns_are_kept_internally_two_statements_on_one_line_are_told_apart() {
    let facts = extract("a.py", "a = 1; b = 2\n");
    let rows: Vec<_> = facts
        .symbols
        .iter()
        .map(|s| json!([s.path, s.range.start_col, s.range.end_col]))
        .collect();
    assert_eq!(json!(rows), json!([["a", 1, 5], ["b", 8, 12]]));
}

#[test]
fn multi_line_definitions_end_with_their_last_statement() {
    let source = src(&[
        "def f(",       // 1
        "    a,",       // 2
        "    b,",       // 3
        ") -> int:",    // 4
        "    return (", // 5
        "        a",    // 6
        "    )",        // 7
        "x = 1",        // 8
    ]);
    assert_eq!(
        symbols_of_source(&source),
        ["function f 1-7", "variable x 8-8"]
    );
}

// ─── Python symbols: duplicate paths ────────────────────────────────────────────────────────────

#[test]
fn a_property_getter_and_its_setter_share_a_path_the_framework_numbers_the_second() {
    let source = src(&[
        "class Queue:",                            // 1
        "    @property",                           // 2
        "    def size(self) -> int:",              // 3
        "        return 1",                        // 4
        "",                                        // 5
        "    @size.setter",                        // 6
        "    def size(self, value: int) -> None:", // 7
        "        pass",                            // 8
    ]);
    let facts = extract("a.py", &source);
    assert_eq!(
        facts
            .symbols
            .iter()
            .filter(|s| s.path == "Queue.size")
            .count(),
        2
    );
    assert_eq!(
        symbols_of_source(&source),
        [
            "class Queue 1-8",
            "method Queue.size 2-4",
            "method Queue.size~2 6-8"
        ]
    );
}

#[test]
fn redefinitions_are_numbered_in_source_order() {
    let source = src(&["def f(): ...", "def f(): ...", "x = 1", "x = 2"]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "function f 1-1",
            "function f~2 2-2",
            "variable x 3-3",
            "variable x~2 4-4"
        ]
    );
}

#[test]
fn overload_stubs_are_not_symbols_when_the_implementation_follows() {
    let source = src(&[
        "@overload",                           // 1
        "def f(x: int) -> int: ...",           // 2
        "@typing.overload",                    // 3
        "def f(x: str) -> str: ...",           // 4
        "def f(x): ...",                       // 5
        "class A:",                            // 6
        "    @overload",                       // 7
        "    def m(self, x: int) -> int: ...", // 8
        "    def m(self, x): ...",             // 9
    ]);
    assert_eq!(
        symbols_of_source(&source),
        ["function f 5-5", "class A 6-9", "method A.m 9-9"]
    );
}

#[test]
fn stub_files_keep_overloads_that_have_no_implementation() {
    let source = src(&[
        "@overload",
        "def f(x: int) -> int: ...",
        "@overload",
        "def f(x: str) -> str: ...",
    ]);
    assert_eq!(
        symbols_of_file(&source, "a.pyi"),
        ["function f 1-2", "function f~2 3-4"]
    );
}

// ─── Python symbols: blocks and the main guard ──────────────────────────────────────────────────

#[test]
fn skips_the_main_guard_as_a_symbol_scope_but_its_calls_count_from_module_scope() {
    let source = src(&[
        "def main(): ...",              // 1
        "",                             // 2
        "if __name__ == \"__main__\":", // 3
        "    parser = make_parser()",   // 4
        "    def helper(): ...",        // 5
        "    main()",                   // 6
        "",                             // 7
        "if '__main__' == __name__:",   // 8
        "    x = 1",                    // 9
    ]);
    assert_eq!(symbols_of_source(&source), ["function main 1-1"]);
    let facts = extract("a.py", &source);
    let calls: Vec<&str> = facts
        .sites
        .iter()
        .filter(|s| s.kind == SiteKind::Call)
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(calls, ["make_parser", "main"]);
}

#[test]
fn assignments_in_if_try_with_blocks_define_a_name_once_unless_the_file_imports_it_or_the_scope_defines_it_directly(
) {
    let source = src(&[
        "try:",                         // 1
        "    from fast import speedup", // 2
        "except ImportError:",          // 3
        "    speedup = None",           // 4  stands in for the import: not a symbol
        "if USE_CACHE:",                // 5
        "    cacheit = with_cache",     // 6
        "elif OTHER:",                  // 7
        "    cacheit = other",          // 8  defined already
        "else:",                        // 9
        "    cacheit = no_cache",       // 10
        "    LIMIT = 1",                // 11 defined directly below
        "LIMIT = 2",                    // 12
        "for i in range(3):",           // 13
        "    temp = i",                 // 14 a loop's temporary
        "    if i:",                    // 15
        "        deeper = i",           // 16 still in the loop
        "with lock:",                   // 17
        "    a, b = 1, 2",              // 18
        "class K:",                     // 19
        "    if FLAG:",                 // 20
        "        mode = 1",             // 21
    ]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "variable cacheit 6-6",
            "variable LIMIT 12-12",
            "variable a 18-18",
            "variable b 18-18",
            "class K 19-21",
            "variable K.mode 21-21",
        ]
    );
}

#[test]
fn definitions_in_if_try_with_for_while_match_blocks_belong_to_the_scope_around_them() {
    let source = src(&[
        "try:",                            // 1
        "    import fast",                 // 2
        "except ImportError:",             // 3
        "    def slow(): ...",             // 4
        "    fallback = None",             // 5
        "else:",                           // 6
        "    def fine(): ...",             // 7
        "finally:",                        // 8
        "    def last(): ...",             // 9
        "if TYPE_CHECKING:",               // 10
        "    class Only: ...",             // 11
        "elif other:",                     // 12
        "    def in_elif(): ...",          // 13
        "else:",                           // 14
        "    def in_else(): ...",          // 15
        "with ctx():",                     // 16
        "    def in_with(): ...",          // 17
        "for i in x:",                     // 18
        "    def in_for(): ...",           // 19
        "while y:",                        // 20
        "    def in_while(): ...",         // 21
        "match z:",                        // 22
        "    case 1:",                     // 23
        "        def in_case(): ...",      // 24
        "class K:",                        // 25
        "    if sys.platform == 'win32':", // 26
        "        def win(self): ...",      // 27
        "    else:",                       // 28
        "        def other(self): ...",    // 29
    ]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "function slow 4-4",
            "variable fallback 5-5",
            "function fine 7-7",
            "function last 9-9",
            "class Only 11-11",
            "function in_elif 13-13",
            "function in_else 15-15",
            "function in_with 17-17",
            "function in_for 19-19",
            "function in_while 21-21",
            "function in_case 24-24",
            "class K 25-29",
            "method K.win 27-27",
            "method K.other 29-29",
        ]
    );
}

#[test]
fn nested_definitions_inside_blocks_of_a_function_are_outer_inner() {
    let source = src(&[
        "def outer(flag):",
        "    if flag:",
        "        def a(): ...",
        "    else:",
        "        def b(): ...",
        "    try:",
        "        class C: ...",
        "    finally:",
        "        pass",
    ]);
    assert_eq!(
        symbols_of_source(&source),
        [
            "function outer 1-9",
            "function outer.a 3-3",
            "function outer.b 5-5",
            "class outer.C 7-7",
        ]
    );
}

// ─── Python symbols: columns and encodings ──────────────────────────────────────────────────────

#[test]
fn counts_columns_in_utf_16_code_units_an_astral_character_is_two() {
    let facts = extract("a.py", "x = \"😀\"; foo()\n");
    let call = facts.sites.iter().find(|s| s.name == "foo").unwrap();
    // x = "😀"; foo()   ->  `foo` starts at code unit 11 (0-based 10 + 1... the emoji takes two units)
    assert_eq!(call.site, Span::new(1, 11, 1, 15));
}

#[test]
fn handles_crlf_line_endings_and_a_leading_bom() {
    let crlf = "class A:\r\n    def m(self):\r\n        return f(1)\r\n\r\nx = 1\r\n";
    assert_eq!(
        symbols_of_source(crlf),
        ["class A 1-3", "method A.m 2-3", "variable x 5-5"]
    );
    let bom = "\u{FEFF}class A:\n    def m(self): ...\n";
    assert_eq!(symbols_of_source(bom), ["class A 1-2", "method A.m 2-2"]);
}

// ─── Python robustness: incomplete code, as an editor leaves it ─────────────────────────────────

fn valid(s: &Span) -> bool {
    s.start_line >= 1
        && s.start_col >= 1
        && s.end_line >= s.start_line
        && (s.end_line > s.start_line || s.end_col >= s.start_col)
}

#[test]
fn never_throws_and_only_emits_well_formed_facts_for_any_truncation_of_real_files() {
    let fixture = repo_root().join("fixtures/py-jobrunner/jobrunner");
    let mut checked = 0;
    for name in ["runner.py", "worker.py", "config.py"] {
        let source = fs::read_to_string(fixture.join(name)).unwrap();
        // `source.slice(0, end)` counts UTF-16 code units
        let length = utf16_len(&source);
        let mut end = 5;
        while end < length {
            let text = utf16_slice(&source, 0, end);
            let path = format!("x/{name}");
            with_tree(&path, text, None, |ctx, pack| {
                let facts = pack.extract(ctx).unwrap();
                for site in &facts.sites {
                    assert_ne!(site.name, "", "{name}:{end}");
                    assert!(valid(&site.site), "{name}:{end} {}", site.name);
                }
                for symbol in &facts.symbols {
                    assert!(
                        symbol.path.split('.').all(|part| !part.is_empty()),
                        "{name}:{end}"
                    );
                    assert!(valid(&symbol.range), "{name}:{end} {}", symbol.path);
                }
                for binding in &facts.imports {
                    assert!(valid(&binding.site));
                }
                for line in (1..=ctx.lines.len() as i64).step_by(3) {
                    for col in (1..40).step_by(7) {
                        pack.classify_site(ctx, line, col);
                    }
                }
            });
            checked += 1;
            end += 61;
        }
    }
    assert!(checked > 50);
}

#[test]
fn tolerates_code_that_is_not_python_at_all() {
    for source in [
        "",
        "\n\n",
        "{{{{",
        "def",
        "class",
        "@",
        "x = ",
        "import",
        "from . import",
        "a.",
        "(((",
        "'unterminated",
        "\t\tdef f(): pass",
    ] {
        let facts = extract("a.py", source);
        assert!(facts.sites.iter().all(|s| !s.name.is_empty()));
    }
}
