//! Port of `packages/indexer/test/go-symbols.test.ts`.
//!
//! TypeScript builds an index of the file (`indexFiles`) and reads its symbols. Here the symbols are the
//! drafts of the pack, assembled as the build assembles them (`common::symbols_of`): the same ids, ranges,
//! parents and hashes, without the build.

mod common;

use common::go_java::src;
use common::{extract, symbol_lines};
use xpl_core::{hash_text, slice_lines, split_lines, IndexedSymbol, SymbolKind};

/// The symbols an index of the one file `file` holds.
fn index_of(file: &str, source: &str) -> Vec<IndexedSymbol> {
    common::symbols_of(file, source, &extract(file, source))
}

fn symbols_of(source: &str) -> Vec<String> {
    symbol_lines(&index_of("a.go", source))
}

/// The symbol with this path.
fn symbol<'a>(index: &'a [IndexedSymbol], path: &str) -> &'a IndexedSymbol {
    index
        .iter()
        .find(|s| s.path == path)
        .unwrap_or_else(|| panic!("no symbol {path}"))
}

// ─── Go symbols: kinds and paths (ARCHITECTURE.md §3 table) ─────────────────────────────────────

#[test]
fn covers_funcs_methods_types_fields_interface_methods_var_and_const_specs() {
    let source = src(&[
        "package sample",                                  // 1
        "",                                                // 2
        "import \"fmt\"",                                  // 3
        "",                                                // 4
        "// Version is documented.",                       // 5
        "const Version = \"1\"",                           // 6
        "",                                                // 7
        "const (",                                         // 8
        "\t// A is first.",                                // 9
        "\tA Kind = iota",                                 // 10
        "\tB",                                             // 11
        "\tC, D = 3, 4",                                   // 12
        ")",                                               // 13
        "",                                                // 14
        "var (",                                           // 15
        "\t// ErrOne is an error.",                        // 16
        "\tErrOne = fmt.Errorf(\"one\")",                  // 17
        "\tx, y   int",                                    // 18
        ")",                                               // 19
        "",                                                // 20
        "var single = 1",                                  // 21
        "",                                                // 22
        "// Kind is a kind.",                              // 23
        "type Kind int",                                   // 24
        "",                                                // 25
        "// Runner runs.",                                 // 26
        "type Runner struct {",                            // 27
        "\tname  string",                                  // 28
        "\tqueue Queue",                                   // 29
        "\t*Base",                                         // 30
        "\ta, b  int",                                     // 31
        "\topts  struct{ retries int }",                   // 32
        "}",                                               // 33
        "",                                                // 34
        "// Queue is an interface.",                       // 35
        "type Queue interface {",                          // 36
        "\tPop() (*Job, error)",                           // 37
        "\tLen() int",                                     // 38
        "\tfmt.Stringer",                                  // 39
        "}",                                               // 40
        "",                                                // 41
        "type (",                                          // 42
        "\tID    string",                                  // 43
        "\tAlias = Runner",                                // 44
        "\tSet[T comparable] map[T]struct{}",              // 45
        ")",                                               // 46
        "",                                                // 47
        "// New creates a runner.",                        // 48
        "func New(name string) *Runner {",                 // 49
        "\treturn &Runner{name: name}",                    // 50
        "}",                                               // 51
        "",                                                // 52
        "// Run runs.",                                    // 53
        "func (r *Runner) Run() {}",                       // 54
        "",                                                // 55
        "func (r Runner) Name() string { return r.name }", // 56
        "func (Runner) Anon()          {}",                // 57
        "func (_ *Runner) Blank()      {}",                // 58
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "variable Version 6-6",
            "variable A 10-10",
            "variable B 11-11",
            "variable C 12-12",
            "variable D 12-12",
            "variable ErrOne 17-17",
            "variable x 18-18",
            "variable y 18-18",
            "variable single 21-21",
            "type Kind 24-24",
            "class Runner 27-33",
            "variable Runner.name 28-28",
            "variable Runner.queue 29-29",
            "variable Runner.a 31-31",
            "variable Runner.b 31-31",
            "variable Runner.opts 32-32",
            "variable Runner.opts.retries 32-32",
            "interface Queue 36-40",
            "method Queue.Pop 37-37",
            "method Queue.Len 38-38",
            "type ID 43-43",
            "type Alias 44-44",
            "type Set 45-45",
            "function New 49-51",
            "method Runner.Run 54-54",
            "method Runner.Name 56-56",
            "method Runner.Anon 57-57",
            "method Runner.Blank 58-58",
        ]
    );
}

#[test]
fn struct_is_class_interface_is_interface_everything_else_aliases_func_and_map_types_is_type() {
    let source = src(&[
        "package p",
        "type S struct{}",
        "type I interface{}",
        "type F func(int) string",
        "type M map[string]int",
        "type A = S",
        "type L []S",
        "type Q = struct{ x int }",
    ]);
    let index = index_of("a.go", &source);
    let kinds: Vec<(&str, SymbolKind)> = index
        .iter()
        .filter(|s| !s.path.contains('.'))
        .map(|s| (s.path.as_str(), s.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("S", SymbolKind::Class),
            ("I", SymbolKind::Interface),
            ("F", SymbolKind::Type),
            ("M", SymbolKind::Type),
            ("A", SymbolKind::Type),
            ("L", SymbolKind::Type),
            ("Q", SymbolKind::Class),
        ]
    );
}

#[test]
fn methods_pointer_and_value_receivers_unnamed_and_blank_receivers_type_parameters_stripped() {
    let source = src(&[
        "package p",
        "type Queue[T any] struct{}",
        "func (q *Queue[T]) Pop() T { var zero T; return zero }",
        "func (q Queue[T]) Len() int { return 0 }",
        "func (Queue[_]) Anon() {}",
        "func (_ *Queue[T]) Blank() {}",
        "type Pair[K comparable, V any] struct{}",
        "func (p *Pair[K, V]) Key() K { var k K; return k }",
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class Queue 2-2",
            "method Queue.Pop 3-3",
            "method Queue.Len 4-4",
            "method Queue.Anon 5-5",
            "method Queue.Blank 6-6",
            "class Pair 7-7",
            "method Pair.Key 8-8",
        ]
    );
}

#[test]
fn grouped_const_and_var_blocks_give_one_symbol_per_name_spec_by_spec_the_blank_identifier_declares_nothing(
) {
    let source = src(&[
        "package p",
        "const (",           // 2
        "\tA = iota",        // 3
        "\tB",               // 4
        "\t_",               // 5
        "\tC",               // 6
        ")",                 // 7
        "const X, Y = 1, 2", // 8
        "var _ = check()",   // 9
        "var (",             // 10
        "\tone, two = 1, 2", // 11
        "\t_ int",           // 12
        ")",                 // 13
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "variable A 3-3",
            "variable B 4-4",
            "variable C 6-6",
            "variable X 8-8",
            "variable Y 8-8",
            "variable one 11-11",
            "variable two 11-11",
        ]
    );
}

#[test]
fn a_plain_ungrouped_var_or_const_declaration_spans_its_whole_statement() {
    let source = src(&[
        "package p",
        "var big = map[string]int{", // 2
        "\t\"a\": 1,",               // 3
        "}",                         // 4
        "const c = 1",               // 5
    ]);
    assert_eq!(symbols_of(&source), ["variable big 2-4", "variable c 5-5"]);
}

#[test]
fn struct_fields_type_field_several_names_per_declaration_nested_anonymous_structs_embedded_fields_are_no_symbols(
) {
    let source = src(&[
        "package p",
        "type T struct {",             // 2
        "\tsync.Mutex",                // 3
        "\t*Base",                     // 4
        "\tname, alias string",        // 5
        "\tinner struct {",            // 6
        "\t\ta int",                   // 7
        "\t\tdeep struct{ z int }",    // 8
        "\t}",                         // 9
        "\tfn func(x int) (y string)", // 10
        "\ttagged int `json:\"t\"`",   // 11
        "\t_ int",                     // 12
        "}",                           // 13
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "class T 2-13",
            "variable T.name 5-5",
            "variable T.alias 5-5",
            "variable T.inner 6-9",
            "variable T.inner.a 7-7",
            "variable T.inner.deep 8-8",
            "variable T.inner.deep.z 8-8",
            "variable T.fn 10-10",
            "variable T.tagged 11-11",
        ]
    );
}

#[test]
fn interface_methods_are_iface_method_embedded_interfaces_and_type_sets_are_no_symbols() {
    let source = src(&[
        "package p",
        "type I interface {",                                       // 2
        "\tio.Reader",                                              // 3
        "\tError() string",                                         // 4
        "\tDo(ctx context.Context, n int) (out []byte, err error)", // 5
        "}",                                                        // 6
        "type Number interface{ ~int | ~float64 }",                 // 7
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "interface I 2-6",
            "method I.Error 4-4",
            "method I.Do 5-5",
            "interface Number 7-7",
        ]
    );
}

#[test]
fn duplicate_names_get_2_3_in_source_order_init_functions() {
    let source = src(&[
        "package p",
        "func init() {}",
        "func init() {}",
        "func _() {}",
        "func init() {}",
    ]);
    let index = index_of("a.go", &source);
    assert_eq!(
        index.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["a.go#init", "a.go#init~2", "a.go#init~3"]
    );
}

#[test]
fn no_symbols_for_local_types_closures_or_imports() {
    let source = src(&[
        "package p",
        "import \"fmt\"",
        "func f() {",
        "\ttype local struct{ x int }",
        "\tg := func() { fmt.Println() }",
        "\tg()",
        "}",
    ]);
    assert_eq!(symbols_of(&source), ["function f 3-7"]);
}

// ─── Go symbols: parents ────────────────────────────────────────────────────────────────────────

#[test]
fn a_method_is_a_child_of_its_receiver_type_only_when_the_type_is_declared_in_the_same_file() {
    let queue = index_of(
        "q/queue.go",
        &src(&[
            "package q",
            "type Queue struct{ n int }",
            "func (q *Queue) Len() int { return q.n }",
        ]),
    );
    let extra = index_of(
        "q/extra.go",
        &src(&[
            "package q",
            "func (q *Queue) Reset() {}",
            "func (q Queue) Empty() bool { return true }",
        ]),
    );
    assert_eq!(
        symbol(&queue, "Queue.Len").parent.as_deref(),
        Some("q/queue.go#Queue")
    );
    // the receiver type lives in another file: the path is the same, the method is top-level in its file
    let reset = symbol(&extra, "Queue.Reset");
    assert_eq!(
        (reset.id.as_str(), reset.kind),
        ("q/extra.go#Queue.Reset", SymbolKind::Method)
    );
    assert_eq!(reset.parent, None);
    assert_eq!(symbol(&extra, "Queue.Empty").parent, None);
}

#[test]
fn fields_and_interface_methods_are_children_of_their_type_nested_struct_fields_of_the_nested_field(
) {
    let index = index_of(
        "a.go",
        &src(&[
            "package p",
            "type T struct {",
            "\tf int",
            "\tin struct{ g int }",
            "}",
            "type I interface{ M() }",
        ]),
    );
    assert_eq!(symbol(&index, "T").parent, None);
    assert_eq!(symbol(&index, "T.f").parent.as_deref(), Some("a.go#T"));
    assert_eq!(symbol(&index, "T.in").parent.as_deref(), Some("a.go#T"));
    assert_eq!(
        symbol(&index, "T.in.g").parent.as_deref(),
        Some("a.go#T.in")
    );
    assert_eq!(symbol(&index, "I.M").parent.as_deref(), Some("a.go#I"));
}

// ─── Go symbols: ranges ─────────────────────────────────────────────────────────────────────────

#[test]
fn exclude_doc_comments_line_and_block_directives_and_blank_lines_before_the_declaration() {
    let source = src(&[
        "package p",               // 1
        "",                        // 2
        "// Old is deprecated.",   // 3
        "//",                      // 4
        "// Deprecated: use New.", // 5
        "//go:noinline",           // 6
        "func Old() {}",           // 7
        "",                        // 8
        "/*",                      // 9
        " * Block doc.",           // 10
        " */",                     // 11
        "type T struct{}",         // 12
        "",                        // 13
        "// M does it.",           // 14
        "func (T) M() {",          // 15
        "\t// inner comment",      // 16
        "}",                       // 17
        "",                        // 18
        "// V is a variable.",     // 19
        "var V = 1 // trailing",   // 20
    ]);
    assert_eq!(
        symbols_of(&source),
        [
            "function Old 7-7",
            "class T 12-12",
            "method T.M 15-17",
            "variable V 20-20",
        ]
    );
}

#[test]
fn start_at_the_func_keyword_and_end_at_the_closing_brace_multi_line_signatures_included() {
    let source = src(&[
        "package p",
        "func Long(",      // 2
        "\ta int,",        // 3
        "\tb string,",     // 4
        ") (",             // 5
        "\tint,",          // 6
        "\terror,",        // 7
        ") {",             // 8
        "\treturn 0, nil", // 9
        "}",               // 10
    ]);
    assert_eq!(symbols_of(&source), ["function Long 2-10"]);
}

#[test]
fn every_symbol_hash_is_the_hash_of_its_own_lines() {
    let source = src(&[
        "package p",
        "// doc",
        "type T struct {",
        "\tx int",
        "}",
        "",
        "func (t T) Get() int {",
        "\treturn t.x",
        "}",
    ]);
    let index = index_of("a.go", &source);
    assert_eq!(index.len(), 3);
    for s in &index {
        assert_eq!(s.hash, hash_text(&slice_lines(&source, &s.range)));
    }
    assert!(split_lines(&source).len() > 8);
}

// ─── Go symbols: robustness ─────────────────────────────────────────────────────────────────────

#[test]
fn does_not_throw_on_syntax_errors_and_still_finds_the_declarations_it_can() {
    let source = src(&[
        "package p",
        "func good() {}",
        "func broken( {",
        "\tx := ",
        "}",
        "type T struct {",
        "\tf int",
        "}",
        "func (t T) alsoGood() {}",
    ]);
    let facts = extract("a.go", &source);
    let paths: Vec<&str> = facts.symbols.iter().map(|s| s.path.as_str()).collect();
    assert!(paths.contains(&"good"));
    assert!(paths.contains(&"T"));
    assert!(paths.contains(&"T.alsoGood"));
    assert!(facts
        .symbols
        .iter()
        .all(|s| !s.path.is_empty() && s.path != ","));
}

#[test]
fn an_empty_file_and_a_file_with_only_a_package_clause_have_no_facts() {
    for source in ["", "package p\n", "\u{feff}package p\r\n"] {
        let facts = extract("a.go", source);
        assert!(
            facts.symbols.is_empty()
                && facts.sites.is_empty()
                && facts.imports.is_empty()
                && facts.type_facts.is_empty(),
            "{source:?}"
        );
    }
}

#[test]
fn handles_crlf_line_endings_and_a_bom_without_shifting_ranges() {
    let source =
        "\u{feff}package p\r\n\r\n// doc\r\nfunc F() {\r\n\tG()\r\n}\r\n\r\nfunc G() {}\r\n";
    assert_eq!(symbols_of(source), ["function F 4-6", "function G 8-8"]);
}
