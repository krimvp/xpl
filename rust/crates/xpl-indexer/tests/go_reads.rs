//! Port of `packages/indexer/test/go-reads.test.ts`: `read` sites of the Go pack: names and selector fields
//! in value positions, minus callees, assignment targets, declarations, literal keys, packages and the
//! locals of every function and block.

mod common;

use common::go_java::{covered, dotted, src};
use common::{extract, index_files, with_tree};
use xpl_indexer::languages::types::{ClassifiedSite, SiteKind, Span};

/// `line: read qualifier.name «covered text»` for every read site of `source`.
fn reads(source: &str, path: &str) -> Vec<String> {
    extract(path, source)
        .sites
        .iter()
        .filter(|s| s.kind == SiteKind::Read)
        .map(|s| {
            format!(
                "{}: read {} «{}»",
                s.site.start_line,
                dotted(&s.qualifier, &s.name),
                covered(source, &s.site)
            )
        })
        .collect()
}

const NONE: [&str; 0] = [];

// ─── Go read sites ──────────────────────────────────────────────────────────────────────────────

#[test]
fn package_variables_receiver_and_typed_fields_chains_not_calls_writes_keys_packages_the_receiver_or_locals(
) {
    let source = src(&[
        "package p",
        "",
        "import (",
        "\t\"fmt\"",
        "\tstr \"strings\"",
        ")",
        "",
        "const Limit = 10",
        "",
        "var Counter = 0",
        "var Table = map[string]int{\"a\": 1}",
        "",
        "type Opts struct {",
        "\tRetries int",
        "\tName    string",
        "}",
        "",
        "type Box struct {",
        "\tSize int",
        "\topts Opts",
        "\tData []int",
        "}",
        "",
        "func (b *Box) Inc(o *Box, n int) int {",
        "\tb.Size += 1",
        "\tb.Size = b.Size + Limit",
        "\tCounter++",
        "\tCounter = Counter + n",
        "\tlocal := b.Size + o.Size",
        "\tfmt.Println(local, Table[\"a\"], b.opts.Retries, len(b.Data), str.ToUpper(\"x\"))",
        "\tfor i, e := range b.Data {",
        "\t\t_ = i + e + Limit",
        "\t}",
        "\tt := Opts{Retries: Limit, Name: \"x\"}",
        "\tm := map[string]int{\"k\": Limit, \"j\": Counter}",
        "\tsl := []int{Limit, n}",
        "\tvar w int = Limit",
        "\tif ok := check(Limit); ok {",
        "\t\treturn Counter",
        "\t}",
        "\tf := func(Limit int) int { return Limit }",
        "\t_, _, _, _, _ = t, m, sl, w, f",
        "\tb.Data[0] = Counter",
        "\tx := b",
        "\tx.Size = 3",
        "\treturn b.Size + o.Size + Box{}.Size",
        "}",
        "",
        "func Shadow(Limit int) int {",
        "\tCounter := 1",
        "\treturn Limit + Counter",
        "}",
        "",
        "func check(int) bool { return Limit > 1 }",
    ]);
    assert_eq!(
        reads(&source, "a.go"),
        [
            "26: read this.Size «b.Size»",
            "26: read Limit «Limit»",
            "28: read Counter «Counter»",
            "29: read this.Size «b.Size»",
            "29: read o.Size «o.Size»",
            "30: read Table «Table»",
            "30: read this.opts «b.opts»",
            "30: read this.opts.Retries «b.opts.Retries»",
            "30: read this.Data «b.Data»",
            "31: read this.Data «b.Data»",
            "32: read Limit «Limit»",
            "34: read Limit «Limit»",
            "35: read Limit «Limit»",
            "35: read Counter «Counter»",
            "36: read Limit «Limit»",
            "37: read Limit «Limit»",
            "38: read Limit «Limit»",
            "39: read Counter «Counter»",
            "43: read Counter «Counter»",
            "46: read this.Size «b.Size»",
            "46: read o.Size «o.Size»",
            "46: read Box().Size «Box{}.Size»",
            "54: read Limit «Limit»",
        ]
    );
}

#[test]
fn a_package_level_name_of_another_file_of_the_package_is_a_candidate_too() {
    // extraction cannot know which names the package declares: every bare non-local name is offered
    assert_eq!(
        reads(
            &src(&[
                "package p",
                "func f() int {",
                "\treturn Elsewhere + len(x)",
                "}"
            ]),
            "a.go"
        ),
        ["3: read Elsewhere «Elsewhere»", "3: read x «x»"]
    );
}

#[test]
fn a_name_that_is_a_local_in_many_functions_is_still_a_package_variable_where_no_local_is_in_scope_yet(
) {
    let funcs: Vec<String> = (0..12)
        .map(|i| format!("func f{i}() {{ count := {i}; _ = count }}"))
        .collect();
    let mut lines = vec![
        "package p",
        "",
        "var count = 1",
        "",
        "func use() int { return count }",
        "func late() int {",
        "\tx := count",
        "\tcount := 2",
        "\treturn x + count",
        "}",
        "func inner() int {",
        "\tif true {",
        "\t\tcount := 3",
        "\t\t_ = count",
        "\t}",
        "\treturn count",
        "}",
    ];
    lines.extend(funcs.iter().map(String::as_str));
    let source = src(&lines);
    assert_eq!(
        reads(&source, "a.go"),
        [
            "5: read count «count»",
            "7: read count «count»",
            "16: read count «count»",
        ]
    );
}

#[test]
fn the_names_of_the_language_are_not_variables_to_read() {
    assert_eq!(
        reads(
            &src(&[
                "package p",
                "func f() (int, error) {",
                "\tvar e error",
                "\t_ = true",
                "\treturn iota, nil",
                "}",
            ]),
            "a.go",
        ),
        NONE
    );
}

// ─── Go read sites: classifySite agrees with extract ────────────────────────────────────────────

fn source() -> String {
    src(&[
        "package p",
        "const Limit = 1",
        "type Box struct{ N int }",
        "func (b *Box) M(o *Box) int {",
        "\tb.N = 2",
        "\tb.M(o)",
        "\treturn b.N + o.N + Limit",
        "}",
    ])
}

#[test]
fn classifies_selector_fields_and_bare_names_as_reads_flags_bare_names_and_leaves_writes_calls_and_declarations(
) {
    let source = source();
    with_tree("a.go", &source, None, |ctx, pack| {
        let at = |line: usize, needle: &str, offset: usize| -> Option<ClassifiedSite> {
            let col = source
                .split('\n')
                .nth(line - 1)
                .unwrap()
                .find(needle)
                .unwrap()
                + offset;
            pack.classify_site(ctx, line as i64, col as i64 + 1)
        };
        let kind = |c: Option<ClassifiedSite>| c.map(|c| c.kind);
        assert_eq!(
            at(7, "b.N", 2),
            Some(ClassifiedSite {
                kind: SiteKind::Read,
                site: Span {
                    start_line: 7,
                    start_col: 9,
                    end_line: 7,
                    end_col: 11
                },
                bare: false,
            })
        );
        assert_eq!(kind(at(7, "o.N", 2)), Some(SiteKind::Read));
        let limit = at(7, "Limit", 0).unwrap();
        assert!(limit.kind == SiteKind::Read && limit.bare);
        assert_eq!(kind(at(5, "b.N", 2)), Some(SiteKind::Write));
        assert_eq!(kind(at(6, "b.M", 2)), Some(SiteKind::Call));
        assert_eq!(at(2, "Limit", 0), None); // the declaration
        assert_eq!(at(3, "N", 0), None); // the field declaration
    });
}

#[test]
fn every_read_extract_emits_is_classified_at_the_same_site() {
    let source = source();
    with_tree("a.go", &source, None, |ctx, pack| {
        let facts = pack.extract(ctx).expect("extracts");
        let emitted: Vec<_> = facts
            .sites
            .iter()
            .filter(|s| s.kind == SiteKind::Read)
            .collect();
        assert_eq!(emitted.len(), 3);
        for s in emitted {
            let text = covered(&source, &s.site);
            let col = s.site.start_col - 1 + text.rfind(&s.name).unwrap() as i64;
            let found = pack
                .classify_site(ctx, s.site.start_line, col + 1)
                .unwrap_or_else(|| panic!("{text}"));
            assert_eq!((found.kind, found.site), (SiteKind::Read, s.site), "{text}");
        }
    });
}

// ─── Go read references: heuristic resolution ───

fn read_refs(files: &[(&str, String)]) -> Vec<String> {
    let mut all = vec![("go.mod", "module example.com/m\n\ngo 1.21\n".to_string())];
    all.extend(files.iter().cloned());
    index_files(&all).ref_triples(Some("read"))
}

#[test]
fn package_variables_of_the_packages_other_files_and_of_imported_packages_receiver_typed_and_chained_fields(
) {
    assert_eq!(
        read_refs(&[
            (
                "box/box.go",
                src(&[
                    "package box",
                    "const Limit = 10",
                    "var Counter = 0",
                    "type Opts struct{ Retries int }",
                    "type Box struct {",
                    "	Size int",
                    "	opts Opts",
                    "}",
                    "func New() *Box { return &Box{} }",
                ]),
            ),
            (
                "box/more.go",
                src(&[
                    "package box",
                    "func (b *Box) Grow() int {",
                    "	return b.Size + b.opts.Retries + Limit + Counter",
                    "}",
                ]),
            ),
            (
                "main.go",
                src(&[
                    "package main",
                    "import \"example.com/m/box\"",
                    "func main() {",
                    "	b := box.New()",
                    "	println(box.Limit, box.Counter, b.Size)",
                    "	o := box.Opts{Retries: 1}",
                    "	o.Retries = o.Retries + 1",
                    "}",
                ]),
            ),
        ]),
        [
            "box/more.go#Box.Grow -> box/box.go#Box.Size (read)",
            "box/more.go#Box.Grow -> box/box.go#Box.opts (read)",
            "box/more.go#Box.Grow -> box/box.go#Opts.Retries (read)",
            "box/more.go#Box.Grow -> box/box.go#Limit (read)",
            "box/more.go#Box.Grow -> box/box.go#Counter (read)",
            "main.go#main -> box/box.go#Limit (read)",
            "main.go#main -> box/box.go#Counter (read)",
            "main.go#main -> box/box.go#Box.Size (read)",
            "main.go#main -> box/box.go#Opts.Retries (read)",
        ]
    );
}

#[test]
fn function_and_method_values_are_reads_types_and_packages_are_not_locals_shadow_package_variables()
{
    assert_eq!(
        read_refs(&[(
            "a.go",
            src(&[
                "package p",
                "var Global = 1",
                "type T struct{ Field int }",
                "func (t T) Method() {}",
                "func helper() {}",
                "func f(t T, Global int) int {",
                "	h := helper",
                "	m := t.Method",
                "	return Global + t.Field",
                "}",
                "func g(t T) int {",
                "	Other := 1",
                "	return Global + Other + t.Field",
                "}",
            ]),
        )]),
        [
            "a.go#f -> a.go#helper (read)",
            "a.go#f -> a.go#T.Method (read)",
            "a.go#f -> a.go#T.Field (read)",
            "a.go#g -> a.go#Global (read)",
            "a.go#g -> a.go#T.Field (read)",
        ]
    );
}

#[test]
fn test_functions_read_like_any_other_function() {
    assert_eq!(
        read_refs(&[
            ("a.go", "package p\n\nvar Limit = 1\n".to_string()),
            (
                "a_test.go",
                src(&[
                    "package p",
                    "import \"testing\"",
                    "func TestLimit(t *testing.T) {",
                    "	if Limit != 1 {",
                    "		t.Fatal(\"limit\")",
                    "	}",
                    "}",
                ]),
            ),
        ]),
        ["a_test.go#TestLimit -> a.go#Limit (read)"]
    );
}
