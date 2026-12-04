//! Port of `packages/indexer/test/java-pack.test.ts`. What the pack extracts is also compared with
//! TypeScript file by file in tests/go_java_facts.rs.

mod common;

use std::fs;
use std::path::Path;

use common::go_java::src;
use common::{index_files, with_tree, Indexed};
use xpl_indexer::languages::types::SiteKind;

/// Calls made on one line of a file, as `from -> to`.
fn calls_at(index: &Indexed, file: &str, line: i64) -> Vec<String> {
    let mut out: Vec<String> = index
        .refs
        .iter()
        .filter(|r| {
            r.kind.as_str() == "call"
                && r.from.starts_with(&format!("{file}#"))
                && r.site.start_line == line
        })
        .map(|r| format!("{} -> {}", r.from, r.to))
        .collect();
    out.sort();
    out
}

/// Every Java file of a fixture, by repository path.
fn fixture_files(name: &str) -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &path, out);
            } else if path.extension().is_some_and(|e| e == "java") {
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.push((relative, fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let root = common::repo_root().join("fixtures").join(name);
    let mut out = Vec::new();
    walk(&root, &root.join("src"), &mut out);
    out
}

fn contains(refs: &[String], want: &str) {
    assert!(refs.iter().any(|r| r == want), "{want} not in {refs:#?}");
}

// ─── Java language pack ───

#[test]
fn indexes_declarations_and_links_same_package_calls_and_construction_across_files() {
    let index = index_files(&[
        (
            "src/demo/Job.java",
            src(&["package demo;", "public record Job(String id) {}"]),
        ),
        (
            "src/demo/Queue.java",
            src(&[
                "package demo;",
                "interface Ready { void run(); }",
                "class Queue implements Ready {",
                "  private Job job;",
                "  Queue(Job job) { this.job = job; }",
                "  public void run() { this.take(); }",
                "  Job take() { return new Job(\"x\"); }",
                "}",
            ]),
        ),
        (
            "src/demo/App.java",
            src(&[
                "package demo;",
                "class App {",
                "  void start() { Queue q = new Queue(new Job(\"a\")); q.run(); }",
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        index.symbol_lines("src/demo/Queue.java"),
        [
            "interface Ready 2-2",
            "method Ready.run 2-2",
            "class Queue 3-8",
            "variable Queue.job 4-4",
            "method Queue.Queue 5-5",
            "method Queue.run 6-6",
            "method Queue.take 7-7",
        ]
    );
    let refs = index.ref_triples(None);
    contains(
        &refs,
        "src/demo/App.java#App.start -> src/demo/Queue.java#Queue (call)",
    );
    contains(
        &refs,
        "src/demo/App.java#App.start -> src/demo/Queue.java#Queue.run (call)",
    );
    contains(
        &refs,
        "src/demo/Queue.java#Queue.take -> src/demo/Job.java#Job (call)",
    );
    contains(
        &refs,
        "src/demo/Queue.java#Queue.Queue -> src/demo/Queue.java#Queue.job (write)",
    );
    assert!(index
        .refs
        .iter()
        .all(|r| r.resolution.as_str() == "heuristic"));
}

#[test]
fn resolves_a_bare_receiver_through_the_classs_fields_and_a_bare_call_through_the_enclosing_class()
{
    let index = index_files(&[
        (
            "src/p/Pool.java",
            src(&["package p;", "class Pool { void lease() {} }"]),
        ),
        (
            "src/p/User.java",
            src(&[
                "package p;",
                "class User {",
                "  private final Pool other;",
                "  User(Pool other) { this.other = other; }",
                "  void go() { other.lease(); helper(); stat(); }",
                "  void shadow(Helper other) { other.lease(); }",
                "  void helper() {}",
                "  static void stat() {}",
                "  class Inner { void up() { helper(); other.lease(); } }",
                "}",
                "class Helper { void lease() {} }",
            ]),
        ),
    ]);
    assert_eq!(
        calls_at(&index, "src/p/User.java", 5),
        [
            "src/p/User.java#User.go -> src/p/Pool.java#Pool.lease",
            "src/p/User.java#User.go -> src/p/User.java#User.helper",
            "src/p/User.java#User.go -> src/p/User.java#User.stat",
        ]
    );
    // a parameter of the same name hides the field
    assert_eq!(
        calls_at(&index, "src/p/User.java", 6),
        ["src/p/User.java#User.shadow -> src/p/User.java#Helper.lease"]
    );
    // an inner class reaches the outer class's methods and fields
    assert_eq!(
        calls_at(&index, "src/p/User.java", 9),
        [
            "src/p/User.java#User.Inner.up -> src/p/Pool.java#Pool.lease",
            "src/p/User.java#User.Inner.up -> src/p/User.java#User.helper",
        ]
    );
}

#[test]
fn resolves_a_bare_name_to_the_innermost_scope_that_declares_it() {
    let index = index_files(&[
        ("src/p/Pool.java", src(&["package p;", "class Pool { void lease() {} }"])),
        ("src/p/Other.java", src(&["package p;", "class Other { void lease() {} }"])),
        (
            "src/p/Outer.java",
            src(&[
                "package p;",
                "import java.util.List;",
                "class Outer {",
                "  private Pool worker;",
                "  private Pool FAST;",
                "  void helper() {}",
                "  class Inner {",
                "    void helper() {}",
                "    void up() { helper(); }",
                "  }",
                "  void each(List<Other> list) {",
                "    list.forEach(worker -> worker.lease());",
                "    for (Other worker : list) worker.lease();",
                "    worker.lease();",
                "  }",
                "  enum Mode { FAST; void go() { FAST.lease(); helper(); } void helper() {} }",
                "}",
                "record Lease(Pool held) { void go() { held.lease(); } }",
                "interface Shared { Pool SHARED = new Pool(); default void go() { SHARED.lease(); } }",
            ]),
        ),
    ]);
    let outer = "src/p/Outer.java";
    let at = |line: i64| calls_at(&index, outer, line);
    // the innermost class that declares `helper` wins
    assert_eq!(
        at(9),
        [format!(
            "{outer}#Outer.Inner.up -> {outer}#Outer.Inner.helper"
        )]
    );
    // a lambda parameter hides the field: its type is unknown, so no arrow
    assert!(at(12).is_empty());
    // a for-each variable hides the field and has its own type
    assert_eq!(
        at(13),
        [format!(
            "{outer}#Outer.each -> src/p/Other.java#Other.lease"
        )]
    );
    // outside the lambda and the loop, the field is back
    assert_eq!(
        at(14),
        [format!("{outer}#Outer.each -> src/p/Pool.java#Pool.lease")]
    );
    // an enum constant hides the outer field `FAST`, and the enum's own `helper` wins
    assert_eq!(
        at(16),
        [format!(
            "{outer}#Outer.Mode.go -> {outer}#Outer.Mode.helper"
        )]
    );
    // a record component and an interface constant are fields with a type
    assert_eq!(
        at(18),
        [format!("{outer}#Lease.go -> src/p/Pool.java#Pool.lease")]
    );
    assert_eq!(
        at(19),
        [
            format!("{outer}#Shared -> src/p/Pool.java#Pool"),
            format!("{outer}#Shared.go -> src/p/Pool.java#Pool.lease"),
        ]
    );
}

#[test]
fn links_the_java_jobrunner_calls_through_fields_and_inside_the_same_class() {
    let files = fixture_files("java-jobrunner");
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let index = index_files(&files);
    let runner = "src/main/java/jobrunner/Runner.java";
    let worker = "src/main/java/jobrunner/Worker.java";
    assert_eq!(
        calls_at(&index, runner, 33),
        [format!("{runner}#Runner.start -> {runner}#Runner.dispatch")]
    );
    assert_eq!(
        calls_at(&index, runner, 46),
        [format!(
            "{runner}#Runner.dispatch -> src/main/java/jobrunner/WorkerPool.java#WorkerPool.lease"
        )]
    );
    assert_eq!(
        calls_at(&index, runner, 52),
        [format!(
            "{runner}#Runner.dispatch -> src/main/java/jobrunner/WorkerPool.java#WorkerPool.release"
        )]
    );
    assert_eq!(
        calls_at(&index, runner, 57),
        [
            format!(
                "{runner}#Runner.dispatch -> src/main/java/jobrunner/Config.java#Config.number"
            ),
            format!(
                "{runner}#Runner.dispatch -> src/main/java/jobrunner/Config.java#Config.number"
            ),
            format!("{runner}#Runner.dispatch -> src/main/java/jobrunner/Queue.java#Queue.requeue"),
            format!("{runner}#Runner.dispatch -> {runner}#Runner.backoffDelay"),
        ]
    );
    assert_eq!(
        calls_at(&index, worker, 40),
        [
            format!("{worker}#Worker.run -> src/main/java/jobrunner/EventBus.java#EventBus.JobCompleted"),
            format!("{worker}#Worker.run -> src/main/java/jobrunner/EventBus.java#EventBus.emit"),
        ]
    );
}

#[test]
fn resolves_explicit_package_imports_and_class_heritage_without_linking_external_imports() {
    let index = index_files(&[
        (
            "src/main/java/demo/Base.java",
            src(&["package demo;", "public class Base { void work() {} }"]),
        ),
        (
            "src/main/java/demo/Ready.java",
            src(&["package demo;", "public interface Ready {}"]),
        ),
        (
            "src/main/java/app/Runner.java",
            src(&[
                "package app;",
                "import demo.Base;",
                "import demo.Ready;",
                "import java.util.List;",
                "class Runner extends Base implements Ready {",
                "  void run() { this.work(); }",
                "}",
            ]),
        ),
    ]);
    let refs = index.ref_triples(None);
    for want in [
        "src/main/java/app/Runner.java# -> src/main/java/demo/Base.java#Base (import)",
        "src/main/java/app/Runner.java# -> src/main/java/demo/Ready.java#Ready (import)",
        "src/main/java/app/Runner.java#Runner -> src/main/java/demo/Base.java#Base (extends)",
        "src/main/java/app/Runner.java#Runner -> src/main/java/demo/Ready.java#Ready (implements)",
        "src/main/java/app/Runner.java#Runner.run -> src/main/java/demo/Base.java#Base.work (call)",
    ] {
        contains(&refs, want);
    }
    assert!(!refs.iter().any(|r| r.contains("java.util")));
}

#[test]
fn uses_declared_packages_for_implicit_names_across_source_roots() {
    let index = index_files(&[
        (
            "src/main/java/demo/Worker.java",
            src(&["package demo;", "class Worker { void work() {} }"]),
        ),
        (
            "src/test/java/demo/Runner.java",
            src(&[
                "package demo;",
                "class Runner { void run() { new Worker().work(); } }",
            ]),
        ),
        (
            "src/test/java/demo/Other.java",
            src(&[
                "package other;",
                "class Other { void run() { new Worker(); } }",
            ]),
        ),
    ]);
    let refs = index.ref_triples(None);
    contains(
        &refs,
        "src/test/java/demo/Runner.java#Runner.run -> src/main/java/demo/Worker.java#Worker (call)",
    );
    assert!(!refs
        .iter()
        .any(|r| r.starts_with("src/test/java/demo/Other.java#")));
}

#[test]
fn ignores_commented_package_text_when_sharing_names() {
    let index = index_files(&[
        (
            "src/A.java",
            src(&[
                "/*",
                "package wrong;",
                "*/",
                "package right;",
                "class A { void run() {} }",
            ]),
        ),
        (
            "src/B.java",
            src(&["package right;", "class B { void go() { new A().run(); } }"]),
        ),
        (
            "src/C.java",
            src(&["package wrong;", "class C { void go() { new A(); } }"]),
        ),
    ]);
    let refs = index.ref_triples(None);
    contains(&refs, "src/B.java#B.go -> src/A.java#A (call)");
    assert!(!refs.iter().any(|r| r.starts_with("src/C.java#")));
}

#[test]
fn does_not_guess_a_member_of_a_class_in_another_declared_package() {
    let index = index_files(&[
        (
            "src/A.java",
            src(&["package right;", "class A { void run() {} }"]),
        ),
        (
            "src/B.java",
            src(&[
                "package wrong;",
                "class B { void run() {} void go() { var a = new B(); a.run(); } }",
            ]),
        ),
    ]);
    assert_eq!(
        index.ref_triples(None),
        ["src/B.java#B.go -> src/B.java#B (call)"]
    );
}

#[test]
fn resolves_an_explicitly_imported_nested_class() {
    let index = index_files(&[
        (
            "src/main/java/demo/Outer.java",
            src(&[
                "package demo;",
                "public class Outer { public static class Inner {} }",
            ]),
        ),
        (
            "src/main/java/app/Use.java",
            src(&[
                "package app;",
                "import demo.Outer.Inner;",
                "class Use { Inner make() { return new Inner(); } }",
            ]),
        ),
    ]);
    let refs = index.ref_triples(None);
    contains(
        &refs,
        "src/main/java/app/Use.java# -> src/main/java/demo/Outer.java#Outer.Inner (import)",
    );
    contains(
        &refs,
        "src/main/java/app/Use.java#Use.make -> src/main/java/demo/Outer.java#Outer.Inner (call)",
    );
}

#[test]
fn resolves_fully_qualified_types_without_an_import_statement() {
    let index = index_files(&[
        (
            "src/main/java/a/b/Queue.java",
            src(&[
                "package a.b;",
                "public class Queue { public void run() {} }",
            ]),
        ),
        (
            "src/main/java/app/Use.java",
            src(&[
                "package app;",
                "class Use { void go() { a.b.Queue q = new a.b.Queue(); q.run(); } }",
            ]),
        ),
    ]);
    let refs = index.ref_triples(None);
    contains(
        &refs,
        "src/main/java/app/Use.java#Use.go -> src/main/java/a/b/Queue.java#Queue (call)",
    );
    contains(
        &refs,
        "src/main/java/app/Use.java#Use.go -> src/main/java/a/b/Queue.java#Queue.run (call)",
    );
    assert!(!refs.iter().any(|r| r.contains("Queue.java# (type-ref)")));
}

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
