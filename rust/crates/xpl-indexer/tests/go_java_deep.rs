//! Rust only: the Go and Java packs end in an answer or an error on input that nests thousands deep, where
//! TypeScript overflows its stack (PORTING.md, Decisions 7 and 19). Nothing here has a TypeScript original.

mod common;

use xpl_core::{split_lines, FileLanguage, Range, Reference, ReferenceKind, Resolution};
use xpl_indexer::languages::go::build::off_by_default;
use xpl_indexer::languages::types::{InferRefsInput, LanguagePack, SiteKind};
use xpl_indexer::languages::GO_PACK;
use xpl_indexer::parse::{parse_file, ParserPool};
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::resolve::heuristic::ResolverFile;
use xpl_indexer::symbols::{assemble_symbols, SymbolLookup};

/// `open` n times, `middle`, `close` n times.
fn nested(open: &str, middle: &str, close: &str, n: usize) -> String {
    format!("{}{middle}{}", open.repeat(n), close.repeat(n))
}

/// Extract `source` on the stack the CLI gives a pack; `true` when the pack answered, `false` when the file
/// was refused as too deep. Either way the process is still there.
fn answers(path: &'static str, source: String) -> bool {
    common::on_big_stack(move || {
        let pool = ParserPool::new();
        let language = xpl_indexer::files::language_for_path(path);
        match parse_file(&pool, path, language, &source) {
            Ok(parsed) => {
                let parsed = parsed.expect("a pack");
                let ctx = parsed.ctx();
                let facts = parsed.pack.extract(&ctx).expect("extracts");
                for site in facts.sites.iter().take(50) {
                    parsed
                        .pack
                        .classify_site(&ctx, site.site.start_line, site.site.start_col);
                }
                true
            }
            Err(_) => false,
        }
    })
}

#[test]
fn go_code_nested_thousands_deep_is_extracted_or_refused() {
    let shapes: [fn(usize) -> String; 10] = [
        |n| format!("package p\nvar x = {}\n", nested("(", "y.z", ")", n)),
        |n| format!("package p\nfunc f() {}\n", nested("{ ", "g()", " }", n)),
        |n| format!("package p\nfunc f() {{ a{}() }}\n", ".b".repeat(n)),
        |n| format!("package p\nfunc f() {{ a{}.c = 1 }}\n", ".b()".repeat(n)),
        |n| format!("package p\nvar x = y{}\n", " + y.z".repeat(n)),
        |n| {
            format!(
                "package p\nfunc f() {{ {} }}\n",
                nested("func() { ", "g()", " }()", n)
            )
        },
        |n| format!("package p\nvar x = {}\n", nested("T{", "", "}", n)),
        |n| {
            format!(
                "package p\ntype T {}\n",
                nested("struct{ a ", "int", " }", n)
            )
        },
        |n| {
            format!(
                "package p\nvar x {}T\nvar y = {}b\n",
                "*".repeat(n),
                "!".repeat(n)
            )
        },
        |n| format!("package p\nvar x = {}\n", nested("f(", "", ")", n)),
    ];
    let (mut answered, mut near_the_limit) = (0, 0);
    for (i, shape) in shapes.iter().enumerate() {
        // well inside the limit, deep, as deep as the limit lets a file be, and far past it
        assert!(answers("a.go", shape(300)), "shape {i} at 300");
        answered += usize::from(answers("a.go", shape(1300)));
        near_the_limit += usize::from(answers("a.go", shape(3900)));
        assert!(!answers("a.go", shape(20_000)), "shape {i} at 20000");
    }
    assert!(
        answered >= 5 && near_the_limit >= 2,
        "{answered} shapes are extracted at 1300 levels, {near_the_limit} at 3900"
    );
}

#[test]
fn java_code_nested_thousands_deep_is_extracted_or_refused() {
    let class = |body: String| format!("package p;\nclass A {{ {body} }}\n");
    let shapes: [Box<dyn Fn(usize) -> String>; 9] = [
        Box::new(|n| class(format!("int x = {};", nested("(", "y.z", ")", n)))),
        Box::new(|n| class(nested("class B { ", "int x;", " }", n))),
        Box::new(|n| class(format!("void f() {{ a{}; }}", ".b()".repeat(n)))),
        Box::new(|n| class(format!("void f() {{ a{}.c = 1; }}", ".b".repeat(n)))),
        Box::new(|n| class(format!("int x = y{};", " + y.z()".repeat(n)))),
        Box::new(|n| class(format!("void f() {}", nested("{ ", "g();", " }", n)))),
        Box::new(|n| class(format!("Object x = {}1;", "() -> ".repeat(n)))),
        Box::new(|n| class(format!("int x = {};", nested("f(", "", ")", n)))),
        Box::new(|n| class(format!("{} x;", nested("List<", "String", ">", n)))),
    ];
    let (mut answered, mut near_the_limit) = (0, 0);
    for (i, shape) in shapes.iter().enumerate() {
        assert!(answers("A.java", shape(300)), "shape {i} at 300");
        answered += usize::from(answers("A.java", shape(1300)));
        near_the_limit += usize::from(answers("A.java", shape(3900)));
        assert!(!answers("A.java", shape(20_000)), "shape {i} at 20000");
    }
    assert!(
        answered >= 5 && near_the_limit >= 2,
        "{answered} shapes are extracted at 1300 levels, {near_the_limit} at 3900"
    );
}

/// TypeScript walks the embedded types of a type by recursion; a chain of embeddings longer than its stack
/// ends the build. Here the walk keeps its own stack, on a thread as small as the test runner's.
#[test]
fn a_chain_of_embedded_types_as_long_as_the_file_is_followed_to_its_end() {
    let n = 30_000;
    let mut source = String::from("package p\n");
    for i in 0..n {
        source += &format!("type T{i} struct{{ T{} }}\n", i + 1);
    }
    source += &format!("type T{n} struct{{}}\nfunc (T{n}) M() {{}}\ntype I interface{{ M() }}\n");
    for i in 0..n {
        source += &format!("type C{i} interface{{ C{} }}\n", i + 1);
    }
    source += &format!("type C{n} interface{{ ~int }}\n");

    let facts = common::extract("a.go", &source);
    let entries = assemble_symbols("a.go", &split_lines(&source), &facts.symbols).entries;
    let lookup = SymbolLookup::new(&entries);
    // the `extends` refs the resolver makes: from the embedding type to the embedded one
    let refs: Vec<Reference> = facts
        .sites
        .iter()
        .filter(|site| site.kind == SiteKind::Extends)
        .map(|site| Reference {
            provider: None,
            from: lookup
                .innermost_entry("a.go", site.site.start_line, Some(site.site.start_col))
                .expect("the embedding type")
                .symbol
                .id
                .clone(),
            to: format!("a.go#{}", site.name),
            kind: ReferenceKind::Extends,
            site: Range {
                start_line: site.site.start_line,
                start_col: Some(site.site.start_col),
                end_line: site.site.end_line,
                end_col: Some(site.site.end_col),
            },
            resolution: Resolution::Heuristic,
        })
        .collect();
    assert_eq!(refs.len(), 2 * n);
    let files = [ResolverFile {
        path: "a.go".to_string(),
        language: FileLanguage::Go,
        pack: &GO_PACK,
        sites: facts.sites,
        imports: facts.imports,
        type_facts: facts.type_facts,
        exports: facts.exports,
        data: facts.data,
    }];
    let repo = SourceRepoView::new("/", &["a.go".to_string()], None);
    let inferred = GO_PACK.infer_refs(&InferRefsInput {
        files: &files,
        entries: &entries,
        lookup: &lookup,
        repo: &repo,
        refs: &refs,
    });
    // every struct of the chain has the promoted method M, so each implements I; no constraint does
    assert_eq!(inferred.len(), n + 1);
    assert!(inferred
        .iter()
        .all(|r| r.kind == ReferenceKind::Implements && r.to == "a.go#I"));
    assert_eq!(inferred[0].from, "a.go#T0");
}

/// A `//go:build` line with more operators than the evaluator follows is "unparsable": the file stays on.
#[test]
fn a_build_constraint_nested_past_the_limit_leaves_the_file_on() {
    for n in [100, 5_000, 200_000] {
        let not = format!("//go:build {}windows\n\npackage p\n", "!".repeat(n + 1));
        let group = format!("//go:build {}\n\npackage p\n", nested("(", "linux", ")", n));
        assert!(!off_by_default("a.go", Some(&not)), "{n} times !");
        assert!(!off_by_default("a.go", Some(&group)), "{n} parentheses");
    }
}
