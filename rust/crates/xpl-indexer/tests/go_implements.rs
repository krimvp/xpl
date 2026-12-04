//! Port of `packages/indexer/test/go-implements.test.ts`.
//!
//! Implicit interface satisfaction: `LanguagePack::infer_refs` of the Go pack. A named type T implements an
//! interface I when T's method set (methods on T or *T in any file of its package, plus promoted ones) has every
//! method name of I.

mod common;

use std::cmp::Ordering;

use common::{index_files, make_dir, provider_facts, src, try_index_dir, TestProvider};
use serde_json::json;
use xpl_core::{FileLanguage, Reference, SymbolIndex};
use xpl_indexer::build::BuildIndexOptions;

const GO_MOD: &str = "module example.com/app\n\ngo 1.22\n";

/// `T -> I` of every `implements` ref, sorted.
fn implements_of(index: &SymbolIndex) -> Vec<String> {
    let mut out: Vec<String> = index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "implements")
        .map(|r| format!("{} -> {}", r.from, r.to))
        .collect();
    out.sort();
    out
}

fn implements(files: &[(&str, String)]) -> Vec<String> {
    implements_of(&index_files(files))
}

// ─── implicit interfaces: the basic rule ───

#[test]
fn a_type_implements_an_interface_when_its_method_set_has_every_method_name_on_t_or_pointer_t() {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type Reader interface{ Read() string }",
            "type ReadWriter interface {",
            "\tRead() string",
            "\tWrite(s string)",
            "}",
            "type File struct{}",
            "func (f *File) Read() string { return \"\" }", // pointer receiver
            "func (f File) Write(s string) {}",             // value receiver
            "type Half struct{}",
            "func (Half) Read() string { return \"\" }",
            "type None struct{}",
        ]),
    )]);
    assert_eq!(
        found,
        [
            "a.go#File -> a.go#ReadWriter",
            "a.go#File -> a.go#Reader",
            "a.go#Half -> a.go#Reader",
        ]
    );
}

#[test]
fn methods_in_other_files_of_the_package_count_so_do_types_and_interfaces_of_other_packages() {
    let found = implements(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "runner/runner.go",
            src(&[
                "package runner",
                "import \"example.com/app/queue\"",
                "type JobQueue interface {",
                "\tPop() (*queue.Job, error)",
                "\tAck(job *queue.Job) error",
                "}",
            ]),
        ),
        (
            "queue/queue.go",
            src(&[
                "package queue",
                "type Job struct{}",
                "type Queue struct{}",
                "func (q *Queue) Pop() (*Job, error) { return nil, nil }",
            ]),
        ),
        (
            "queue/ack.go",
            src(&[
                "package queue",
                "func (q *Queue) Ack(job *Job) error { return nil }",
            ]),
        ),
        (
            "queue/other.go",
            src(&[
                "package queue",
                "type Partial struct{}",
                "func (p *Partial) Pop() (*Job, error) { return nil, nil }",
            ]),
        ),
    ]);
    assert_eq!(found, ["queue/queue.go#Queue -> runner/runner.go#JobQueue"]);
}

#[test]
fn the_ref_runs_from_the_types_symbol_to_the_interfaces_symbol_its_site_is_the_types_declaration_name(
) {
    let source = src(&[
        "package p",
        "",
        "// Stringer is implemented by Named.",
        "type Stringer interface{ String() string }",
        "",
        "// Named is documented.",
        "type Named struct{ name string }",
        "",
        "func (n Named) String() string { return n.name }",
        "",
        "type (",
        "\tGrouped int",
        ")",
        "func (g Grouped) String() string { return \"\" }",
    ]);
    let index = index_files(&[("a.go", source.clone())]);
    let refs: Vec<&Reference> = index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "implements")
        .collect();
    // in source order (the index sorts references by file and site)
    assert_eq!(
        refs.iter()
            .map(|r| format!("{} -> {}", r.from, r.to))
            .collect::<Vec<_>>(),
        [
            "a.go#Named -> a.go#Stringer",
            "a.go#Grouped -> a.go#Stringer"
        ]
    );
    let lines: Vec<&str> = source.split('\n').collect();
    for r in &refs {
        assert_eq!(r.resolution.as_str(), "heuristic");
        assert_eq!(r.site.start_line, r.site.end_line);
        let line: Vec<u16> = lines[(r.site.start_line - 1) as usize]
            .encode_utf16()
            .collect();
        let name = String::from_utf16(
            &line[(r.site.start_col.unwrap() - 1) as usize..r.site.end_col.unwrap() as usize],
        )
        .unwrap();
        assert_eq!(name, r.from.split('#').nth(1).unwrap());
        // the site lies inside the implementing type's symbol
        let from = index.symbols.iter().find(|s| s.id == r.from).unwrap();
        assert!(r.site.start_line >= from.range.start_line);
        assert!(r.site.end_line <= from.range.end_line);
    }
    assert_eq!(
        common::to_json(&refs[0].site),
        json!({ "startLine": 7, "startCol": 6, "endLine": 7, "endCol": 10 })
    );
    assert_eq!(
        common::to_json(&refs[1].site),
        json!({ "startLine": 12, "startCol": 2, "endLine": 12, "endCol": 8 })
    );
}

#[test]
fn works_for_every_kind_of_named_type_structs_function_types_basic_types() {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type Doer interface{ Do() }",
            "type S struct{}",
            "func (S) Do() {}",
            "type F func()",
            "func (F) Do() {}",
            "type N int",
            "func (N) Do() {}",
            "type Alias = S",
        ]),
    )]);
    assert_eq!(
        found,
        [
            "a.go#F -> a.go#Doer",
            "a.go#N -> a.go#Doer",
            "a.go#S -> a.go#Doer",
        ]
    );
}

#[test]
fn interfaces_do_not_implement_interfaces_empty_interfaces_and_type_set_only_interfaces_are_skipped(
) {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type Empty interface{}",
            "type Any interface{ any }",
            "type Number interface{ ~int | ~float64 }",
            "type Small interface{ M() }",
            "type Big interface {",
            "\tM()",
            "\tN()",
            "}",
            "type T struct{}",
            "func (T) M() {}",
            "func (T) N() {}",
        ]),
    )]);
    // T implements Small and Big; Big has all methods of Small but that is no `implements` between interfaces
    assert_eq!(found, ["a.go#T -> a.go#Big", "a.go#T -> a.go#Small"]);
}

#[test]
fn a_method_matches_by_name_and_by_a_coarse_signature_counts_and_shapes_of_parameters_and_results()
{
    let found = implements(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "a/a.go",
            src(&[
                "package a",
                "import \"context\"",
                "type Getter interface {",
                "	Get(ctx context.Context, key string, opts ...Option) (*Item, error)",
                "}",
                "type Option func()",
                "type Item struct{}",
            ]),
        ),
        (
            "b/b.go",
            src(&[
                "package b",
                "import (\n\t\"context\"\n\t\"example.com/app/a\"\n)",
                // the same signature, spelled with other names and package qualifiers
                "type Cache struct{}",
                "func (Cache) Get(c context.Context, id string, o ...a.Option) (*a.Item, error) { return nil, nil }",
                // different parameter count
                "type Short struct{}",
                "func (Short) Get(key string) (*a.Item, error) { return nil, nil }",
                // different result count
                "type Single struct{}",
                "func (Single) Get(ctx context.Context, key string, opts ...a.Option) error { return nil }",
                // a parameter of another type
                "type Numeric struct{}",
                "func (Numeric) Get(ctx context.Context, key int, opts ...a.Option) (*a.Item, error) { return nil, nil }",
                // a value where the interface has a pointer
                "type ByValue struct{}",
                "func (ByValue) Get(ctx context.Context, key string, opts ...a.Option) (a.Item, error) { return a.Item{}, nil }",
                // a slice where the interface has a variadic
                "type Sliced struct{}",
                "func (Sliced) Get(ctx context.Context, key string, opts []a.Option) (*a.Item, error) { return nil, nil }",
            ]),
        ),
    ]);
    assert_eq!(found, ["b/b.go#Cache -> a/a.go#Getter"]);
}

#[test]
fn type_parameters_and_local_aliases_match_anything_so_does_a_method_whose_signature_is_not_known()
{
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type ID = string",
            "type Repo[T any] interface {",
            "	Find(id string) (T, error)",
            "	Save(v T) error",
            "}",
            "type UserRepo struct{}",
            "func (UserRepo) Find(id string) (*User, error) { return nil, nil }",
            "func (UserRepo) Save(v *User) error { return nil }",
            "type User struct{}",
            "type Lookup interface{ Get(id string) int }",
            "type ByAlias struct{}",
            "func (ByAlias) Get(id ID) int { return 0 }",
            "type Wrong struct{}",
            "func (Wrong) Get(id float64) int { return 0 }",
        ]),
    )]);
    assert_eq!(
        found,
        ["a.go#ByAlias -> a.go#Lookup", "a.go#UserRepo -> a.go#Repo"]
    );
}

#[test]
fn promoted_methods_keep_their_signatures_error_needs_error_string() {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type Namer interface{ Name() string }",
            "type Base struct{}",
            "func (Base) Name() string { return \"\" }",
            "type Good struct{ Base }",
            "type Other struct{}",
            "func (Other) Name() int { return 0 }",
            "type Bad struct{ Other }",
            "type Coded interface {",
            "\terror",
            "\tCode() int",
            "}",
            "type RealErr struct{}",
            "func (RealErr) Error() string { return \"\" }",
            "func (RealErr) Code() int { return 1 }",
            "type FakeErr struct{}",
            "func (FakeErr) Error() int { return 0 }",
            "func (FakeErr) Code() int { return 1 }",
        ]),
    )]);
    assert_eq!(
        found,
        [
            "a.go#Base -> a.go#Namer",
            "a.go#Good -> a.go#Namer",
            "a.go#RealErr -> a.go#Coded",
        ]
    );
}

#[test]
fn fields_are_not_methods() {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type Runner interface{ Run() }",
            "type Fake struct{ Run func() }",
        ]),
    )]);
    assert!(found.is_empty(), "{found:?}");
}

// ─── implicit interfaces: embedding ───

#[test]
fn embedded_interfaces_are_flattened_when_they_can_be_resolved_in_the_same_file_another_file_or_another_package(
) {
    let found = implements(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "base/base.go",
            src(&["package base", "type Reader interface{ Read() }"]),
        ),
        (
            "top/top.go",
            src(&[
                "package top",
                "import \"example.com/app/base\"",
                "type Writer interface{ Write() }",
                "type ReadWriter interface {",
                "\tbase.Reader",
                "\tWriter",
                "}",
                "type Both struct{}",
                "func (Both) Read() {}",
                "func (Both) Write() {}",
                "type OnlyRead struct{}",
                "func (OnlyRead) Read() {}",
            ]),
        ),
    ]);
    assert_eq!(
        found,
        [
            "top/top.go#Both -> base/base.go#Reader",
            "top/top.go#Both -> top/top.go#ReadWriter",
            "top/top.go#Both -> top/top.go#Writer",
            "top/top.go#OnlyRead -> base/base.go#Reader",
        ]
    );
}

#[test]
fn an_interface_with_an_embedded_element_that_cannot_be_resolved_has_an_unknown_method_set_and_is_skipped_error_is_known(
) {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "import \"io\"",
            "type ReadCloser interface {",
            "\tio.Reader",
            "\tClose() error",
            "}",
            "type Coded interface {",
            "\terror",
            "\tCode() int",
            "}",
            "type File struct{}",
            "func (File) Read() {}",
            "func (File) Close() error { return nil }",
            "type Err struct{}",
            "func (Err) Error() string { return \"\" }",
            "func (Err) Code() int { return 1 }",
            "type Plain struct{}",
            "func (Plain) Code() int { return 1 }",
        ]),
    )]);
    assert_eq!(found, ["a.go#Err -> a.go#Coded"]);
}

#[test]
fn constraint_interfaces_type_sets_also_when_embedded_are_not_implemented() {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type Stringish interface {",
            "\t~string",
            "\tString() string",
            "}",
            "type Number interface{ ~int | ~float64 }",
            "type Both interface {",
            "\tNumber",
            "\tString() string",
            "}",
            "type Plain interface{ String() string }",
            "type S string",
            "func (S) String() string { return string(\"\") }",
        ]),
    )]);
    assert_eq!(found, ["a.go#S -> a.go#Plain"]);
}

#[test]
fn a_struct_promotes_the_methods_of_its_embedded_fields_pointers_other_files_other_packages_embedded_interfaces(
) {
    let found = implements(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "q/q.go",
            src(&[
                "package q",
                "type Queue struct{}",
                "func (q *Queue) Pop() {}",
            ]),
        ),
        (
            "app/app.go",
            src(&[
                "package app",
                "import \"example.com/app/q\"",
                "type JobQueue interface {",
                "\tPop()",
                "\tAck()",
                "}",
                "type Recording struct {",
                "\t*q.Queue",
                "}",
                "func (r *Recording) Ack() {}",
                "type Wrapper struct{ JobQueue }",
                "type Deep struct{ Recording }",
                "type Loose struct{ *q.Queue }",
            ]),
        ),
    ]);
    assert_eq!(
        found,
        [
            "app/app.go#Deep -> app/app.go#JobQueue",
            "app/app.go#Recording -> app/app.go#JobQueue",
            "app/app.go#Wrapper -> app/app.go#JobQueue",
        ]
    );
}

#[test]
fn embedding_cycles_do_not_hang_or_produce_edges() {
    let found = implements(&[(
        "a.go",
        src(&[
            "package p",
            "type A struct{ *B }",
            "type B struct{ *A }",
            "type Loop interface{ Loop }",
            "type Self struct{ *Self }",
            "func (Self) M() {}",
            "type I interface{ M() }",
        ]),
    )]);
    assert_eq!(found, ["a.go#Self -> a.go#I"]);
}

// ─── implicit interfaces: scope of method names ───

#[test]
fn an_unexported_method_can_only_be_satisfied_inside_its_own_package() {
    let found = implements(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "a/a.go",
            src(&[
                "package a",
                "type Sealed interface{ seal() }",
                "type Mine struct{}",
                "func (Mine) seal() {}",
            ]),
        ),
        (
            "b/b.go",
            src(&[
                "package b",
                "type Theirs struct{}",
                "func (Theirs) seal() {}",
            ]),
        ),
    ]);
    assert_eq!(found, ["a/a.go#Mine -> a/a.go#Sealed"]);
}

#[test]
fn types_and_interfaces_of_test_files_take_part() {
    let found = implements(&[
        ("go.mod", GO_MOD.to_string()),
        ("p/p.go", src(&["package p", "type Doer interface{ Do() }"])),
        (
            "p/p_test.go",
            src(&["package p", "type fake struct{}", "func (fake) Do() {}"]),
        ),
    ]);
    assert_eq!(found, ["p/p_test.go#fake -> p/p.go#Doer"]);
}

// ─── implicit interfaces: the framework hook ───

fn hook_files() -> Vec<(&'static str, String)> {
    vec![
        (
            "a.go",
            src(&[
                "package p",
                "type Doer interface{ Do() }",
                "type A struct{}",
                "func (A) Do() {}",
                "type B struct{}",
                "func (B) Do() {}",
            ]),
        ),
        (
            "b.go",
            src(&["package p", "type C struct{}", "func (C) Do() {}"]),
        ),
    ]
}

/// `a.localeCompare(b, "en", { numeric: true })` for the keys `<file>:<line>:<col>` of the test.
fn numeric_compare(a: &str, b: &str) -> Ordering {
    let parts = |key: &str| -> (String, i64, i64) {
        let mut parts = key.rsplitn(3, ':');
        let col = parts.next().unwrap().parse().unwrap_or(i64::MAX);
        let line = parts.next().unwrap().parse().unwrap();
        (parts.next().unwrap().to_string(), line, col)
    };
    let (a, b) = (parts(a), parts(b));
    xpl_core::collate::locale_compare(&a.0, &b.0)
        .then(a.1.cmp(&b.1))
        .then(a.2.cmp(&b.2))
}

#[test]
fn is_deterministic_the_same_repository_gives_byte_identical_references_sorted() {
    let dir = make_dir(&hook_files());
    let build = || {
        try_index_dir(dir.path(), |options| BuildIndexOptions {
            commit: Some("x"),
            ..options
        })
        .expect("a build")
        .0
    };
    let (first, second) = (build(), build());
    assert_eq!(
        serde_json::to_string(&second.refs).unwrap(),
        serde_json::to_string(&first.refs).unwrap()
    );
    let implemented: Vec<&str> = first
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "implements")
        .map(|r| r.from.as_str())
        .collect();
    assert_eq!(implemented, ["a.go#A", "a.go#B", "b.go#C"]);
    let keys: Vec<String> = first
        .refs
        .iter()
        .map(|r| {
            format!(
                "{}:{}:{}",
                r.from.split('#').next().unwrap(),
                r.site.start_line,
                r.site
                    .start_col
                    .map_or("undefined".to_string(), |c| c.to_string())
            )
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_by(|a, b| numeric_compare(a, b));
    assert_eq!(keys, sorted);
}

#[test]
fn the_inferred_refs_are_heuristic_refs_a_precise_provider_for_go_replaces_them() {
    let dir = make_dir(&hook_files());
    let precise = json!({
        "provider": 1,
        "from": "a.go#A",
        "to": "a.go#Doer",
        "kind": "implements",
        "site": { "startLine": 3, "endLine": 3, "startCol": 1, "endCol": 15 },
        "resolution": "precise",
    });
    let refs = precise.clone();
    let fake = TestProvider::new("fake-go", &[FileLanguage::Go], move |input| {
        provider_facts(
            input,
            json!({ "refs": [refs], "tool": "fake-go@1" }),
            "fake-go",
            None,
        )
    });
    let built = xpl_indexer::build::build_index(BuildIndexOptions {
        providers: fake.into_list(),
        commit: Some("x"),
        ..BuildIndexOptions::new(dir.path())
    })
    .expect("a build");
    assert_eq!(common::to_json(&built.index.refs), json!([precise]));
    let go = &common::to_json(&built.index.languages)["go"];
    assert_eq!(go["refs"], json!("precise"));
    assert_eq!(go["tool"], json!("fake-go@1"));
}

#[test]
fn does_not_touch_other_languages() {
    let mut files = hook_files();
    files.push((
        "x.ts",
        "export interface Doer { do(): void }\nexport class A { do() {} }\n".to_string(),
    ));
    let index = index_files(&files);
    assert!(index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "implements")
        .all(|r| r.from.ends_with(".go") || r.from.contains(".go#")));
    assert!(!index.refs.iter().any(|r| r.from.starts_with("x.ts")));
}
