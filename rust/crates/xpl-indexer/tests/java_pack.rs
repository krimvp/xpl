//! Port of `packages/indexer/test/java-pack.test.ts`: the one case that needs the pack alone.
//!
//! Not here: the ten cases that read the references of an index (`indexFiles`), which need `build_index`.
//! What the pack extracts is compared with TypeScript file by file in tests/go_java_facts.rs.

mod common;

use common::go_java::src;
use common::with_tree;
use xpl_indexer::languages::types::SiteKind;

#[test]
fn classifies_imported_names_constructors_calls_and_type_positions_for_precise_occurrences() {
    let source = src(&[
        "package demo;",
        "import demo.Job;",
        "class Runner extends Base {",
        "  Job make(Job job) { return new Job(job.id()); }",
        "}",
    ]);
    with_tree("Runner.java", &source, None, |ctx, pack| {
        // as in TypeScript, where the helper extracts before the test classifies
        pack.extract(ctx).expect("extracts");
        let kind = |line: i64, col: i64| pack.classify_site(ctx, line, col).map(|c| c.kind);
        assert_eq!(kind(2, 13), Some(SiteKind::Import));
        assert_eq!(kind(3, 22), Some(SiteKind::Extends));
        assert_eq!(kind(4, 3), Some(SiteKind::TypeRef));
        assert_eq!(kind(4, 34), Some(SiteKind::Call));
        assert_eq!(kind(4, 42), Some(SiteKind::Call));
    });
}
