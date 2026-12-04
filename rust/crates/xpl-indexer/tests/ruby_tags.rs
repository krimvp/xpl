//! Port of `packages/indexer/test/ruby-tags.test.ts`, one test per `it`, through `common::index_tags`: the
//! tags providers, `normalize_provider` and `merge_provider`, without `build_index`.
//!
//! Left for the port of `build.ts`, and marked where they belong: `index.languages.ruby` (its `refs` comes
//! from `summarizeLanguages`; the counts are checked here on the files and symbols) and the rejection of
//! `precise: "require"`.

mod common;

use common::{index_tags, index_tags_files, repo_root, rows};
use serde_json::json;
use xpl_core::{describe_analysis, FileLanguage};

#[test]
fn indexes_ruby_constants_under_source_backed_owners_and_omits_unknown_scoped_owners() {
    let (indexed, dir) = index_tags_files(&[(
        "jobs.rb",
        &[
            "module Jobs",
            "  DEFAULT = \"é😀\"",
            "  Jobs::VERSION = \"1\"",
            "  class Runner",
            "    def run(job)",
            "      job",
            "    end",
            "    def self.build; new; end",
            "  end",
            "end",
            "",
        ]
        .join("\n"),
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.files, |f| json!([f.path, f.language])),
        json!([["jobs.rb", "ruby"]])
    );
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.kind, s.range, s.parent])),
        json!([
            ["jobs.rb#Jobs", "other", { "startLine": 1, "endLine": 10 }, null],
            ["jobs.rb#Jobs.DEFAULT", "variable", { "startLine": 2, "endLine": 2 }, "jobs.rb#Jobs"],
            ["jobs.rb#Jobs.VERSION", "variable", { "startLine": 3, "endLine": 3 }, "jobs.rb#Jobs"],
            ["jobs.rb#Jobs.Runner", "class", { "startLine": 4, "endLine": 9 }, "jobs.rb#Jobs"],
            ["jobs.rb#Jobs.Runner.run", "method", { "startLine": 5, "endLine": 7 }, "jobs.rb#Jobs.Runner"],
            [
                "jobs.rb#Jobs.Runner.self.build",
                "method",
                { "startLine": 8, "endLine": 8 },
                "jobs.rb#Jobs.Runner",
            ],
        ])
    );
    assert_eq!(json!(index.refs), json!([]));
    let warm = index_tags(dir.path(), true);
    assert_eq!(warm.extraction.hits, 1);
    assert_eq!(warm.index.symbols, index.symbols);
}

#[test]
fn resolves_rooted_and_nested_ruby_constant_owners_within_the_same_file() {
    let (indexed, dir) = index_tags_files(&[
        (
            "scopes.rb",
            &[
                "module Top; end",
                "module Jobs",
                "  module Other; end",
                "  Other::CONST = 1",
                "  ::Top::CONST = 2",
                "end",
                "Jobs::VERSION = 3",
                "Other::UNKNOWN = 4",
                "",
            ]
            .join("\n"),
        ),
        ("elsewhere.rb", "module Other; end\n"),
    ]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.range, s.parent])),
        json!([
            ["elsewhere.rb#Other", { "startLine": 1, "endLine": 1 }, null],
            ["scopes.rb#Top", { "startLine": 1, "endLine": 1 }, null],
            ["scopes.rb#Jobs", { "startLine": 2, "endLine": 6 }, null],
            ["scopes.rb#Jobs.Other", { "startLine": 3, "endLine": 3 }, "scopes.rb#Jobs"],
            ["scopes.rb#Jobs.Other.CONST", { "startLine": 4, "endLine": 4 }, "scopes.rb#Jobs.Other"],
            ["scopes.rb#Top.CONST", { "startLine": 5, "endLine": 5 }, "scopes.rb#Top"],
            ["scopes.rb#Jobs.VERSION", { "startLine": 7, "endLine": 7 }, "scopes.rb#Jobs"],
        ])
    );
    assert_eq!(json!(index.refs), json!([]));
    let warm = index_tags(dir.path(), true);
    assert_eq!(warm.extraction.hits, 2);
    assert_eq!(warm.index.symbols, index.symbols);
}

#[test]
fn keeps_a_scoped_constant_under_the_active_reopened_module() {
    let (indexed, _dir) = index_tags_files(&[(
        "reopened.rb",
        "module Jobs; end\nmodule Jobs\n  Jobs::VERSION = 1\nend\n",
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.range, s.parent])),
        json!([
            ["reopened.rb#Jobs", { "startLine": 1, "endLine": 1 }, null],
            ["reopened.rb#Jobs~2", { "startLine": 2, "endLine": 4 }, null],
            ["reopened.rb#Jobs.VERSION", { "startLine": 3, "endLine": 3 }, "reopened.rb#Jobs~2"],
        ])
    );
    assert_eq!(json!(index.refs), json!([]));
}

#[test]
fn uses_established_owners_for_qualified_ruby_module_declarations() {
    let (indexed, _dir) = index_tags_files(&[(
        "qualified.rb",
        &[
            "module Top; end",
            "module Top::Inner; end",
            "Top::Inner::VALUE = 1",
            "module Outer",
            "  module Top::Nested; end",
            "  module Missing::Ghost; end",
            "end",
            "",
        ]
        .join("\n"),
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.range, s.parent])),
        json!([
            ["qualified.rb#Top", { "startLine": 1, "endLine": 1 }, null],
            ["qualified.rb#Top.Inner", { "startLine": 2, "endLine": 2 }, "qualified.rb#Top"],
            ["qualified.rb#Top.Inner.VALUE", { "startLine": 3, "endLine": 3 }, "qualified.rb#Top.Inner"],
            ["qualified.rb#Outer", { "startLine": 4, "endLine": 7 }, null],
            ["qualified.rb#Top.Nested", { "startLine": 5, "endLine": 5 }, "qualified.rb#Top"],
        ])
    );
    assert_eq!(json!(index.refs), json!([]));
}

#[test]
fn omits_children_of_a_qualified_ruby_namespace_whose_owner_is_unknown() {
    let (indexed, _dir) = index_tags_files(&[(
        "unknown.rb",
        &[
            "module Missing::Ghost",
            "  VALUE = 1",
            "  def run; end",
            "end",
            "module Known",
            "  module Missing::Other",
            "    INNER = 2",
            "  end",
            "  GOOD = 3",
            "end",
            "",
        ]
        .join("\n"),
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.range, s.parent])),
        json!([
            ["unknown.rb#Known", { "startLine": 5, "endLine": 10 }, null],
            ["unknown.rb#Known.GOOD", { "startLine": 9, "endLine": 9 }, "unknown.rb#Known"],
        ])
    );
    assert_eq!(json!(index.refs), json!([]));
}

#[test]
fn does_not_invent_lexical_ancestors_inside_a_qualified_ruby_module() {
    let (indexed, _dir) = index_tags_files(&[(
        "nesting.rb",
        &[
            "module A",
            "  module C; end",
            "  module B",
            "    C::DIRECT = 1",
            "  end",
            "end",
            "module A::B",
            "  ::A::C::ROOTED = 2",
            "  C::WRONG = 3",
            "end",
            "",
        ]
        .join("\n"),
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.range, s.parent])),
        json!([
            ["nesting.rb#A", { "startLine": 1, "endLine": 6 }, null],
            ["nesting.rb#A.C", { "startLine": 2, "endLine": 2 }, "nesting.rb#A"],
            ["nesting.rb#A.B", { "startLine": 3, "endLine": 5 }, "nesting.rb#A"],
            ["nesting.rb#A.C.DIRECT", { "startLine": 4, "endLine": 4 }, "nesting.rb#A.C"],
            ["nesting.rb#A.B~2", { "startLine": 7, "endLine": 10 }, "nesting.rb#A"],
            ["nesting.rb#A.C.ROOTED", { "startLine": 8, "endLine": 8 }, "nesting.rb#A.C"],
        ])
    );
    assert_eq!(json!(index.refs), json!([]));
}

#[test]
fn keeps_repeated_namespaces_separate_and_reports_syntax_recovery_without_relationship_claims() {
    let (indexed, _dir) = index_tags_files(&[(
        "broken.rb",
        "module Jobs; end\nmodule Jobs; end\nclass Broken\n  def run(\n",
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.range])),
        json!([
            ["broken.rb#Jobs", { "startLine": 1, "endLine": 1 }],
            ["broken.rb#Jobs~2", { "startLine": 2, "endLine": 2 }],
        ])
    );
    assert_eq!(
        indexed.warnings,
        ["1 file(s) have syntax errors; symbols near these lines may be incomplete: broken.rb:3"]
    );
    assert!(describe_analysis(index)
        .details
        .join("\n")
        .contains("Syntax errors may leave declarations incomplete."));
    assert_eq!(json!(index.refs), json!([]));
    // buildIndex({ root: dir, precise: "require" }) rejects with "no precise provider is available for:
    // ruby": the build's
}

#[test]
fn indexes_the_runnable_ruby_jobrunner_with_source_backed_methods_and_no_reference_claims() {
    let root = repo_root().join("fixtures/rb-jobrunner");
    let indexed = index_tags(&root.to_string_lossy(), false);
    let index = &indexed.index;
    assert_eq!(indexed.warnings, Vec::<String>::new());
    // index.languages.ruby is { files: 4, symbols: 16, refs: "none" }: `refs` is the build's
    let ruby = |path: &str| {
        index
            .files
            .iter()
            .any(|f| f.path == path && f.language == FileLanguage::Ruby)
    };
    assert_eq!(index.files.iter().filter(|f| ruby(&f.path)).count(), 4);
    assert_eq!(index.symbols.iter().filter(|s| ruby(&s.file)).count(), 16);
    let lines = rows(&index.symbols, |s| {
        json!([s.id, s.range.start_line, s.range.end_line, s.parent])
    });
    assert!(lines.as_array().expect("an array").contains(&json!([
        "lib/jobrunner/runner.rb#Jobrunner.Runner.drain",
        7,
        11,
        "lib/jobrunner/runner.rb#Jobrunner.Runner",
    ])));
    assert_eq!(json!(index.refs), json!([]));
    assert!(describe_analysis(index).details.join("\n").contains(
        "ruby (ruby-tags): named symbols, full declaration ranges, nesting partial (4/4 files analyzed)"
    ));
}
