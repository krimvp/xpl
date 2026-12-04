//! Port of `packages/indexer/test/rust-tags.test.ts`, one test per `it`, through `common::index_tags`: the
//! tags providers, `normalize_provider` and `merge_provider`, without `build_index`.
//!
//! Left for the port of `build.ts`, and marked where they belong: `index.languages.rust` (its `refs` and
//! `tool` come from `summarizeLanguages`; the counts are checked here on the files and symbols), the
//! "rust (files)" line of `describeAnalysis` (the report of `TreeSitterProvider`), and the rejection of
//! `precise: "require"`.

mod common;

use common::{index_tags, index_tags_files, repo_root, rows};
use serde_json::{json, Value};
use xpl_core::{describe_analysis, hash_text, FileLanguage, Reference, ReferenceKind, SymbolIndex};

fn details(index: &SymbolIndex) -> Vec<String> {
    describe_analysis(index).details
}

fn fields(refs: &[Reference]) -> Value {
    rows(
        refs,
        |r| json!({ "from": r.from, "to": r.to, "kind": r.kind, "site": r.site, "resolution": r.resolution }),
    )
}

#[test]
fn indexes_rust_tags_with_precise_off_and_keeps_lexical_trait_impl_and_module_parents() {
    let source = [
        "pub trait Work {",
        "    fn run(&self);",
        "    fn defaulted(&self) {}",
        "}",
        "pub struct Runner<T>(T);",
        "impl<T> Runner<T> {",
        "    pub fn run(&self) {}",
        "}",
        "impl<T> Work for Runner<T> {",
        "    fn run(&self) {}",
        "}",
        "mod demo {",
        "    pub fn run() { unknown(); }",
        "}",
        "mod demo { pub fn run() {} }",
        "type Alias = Runner<u8>;",
        "enum State { Ready }",
        "union Bits { value: u32 }",
        "const LIMIT: u32 = 3;",
        "static COUNT: u32 = 0;",
        "macro_rules! make { () => { struct Generated; } }",
        "make!();",
        "",
    ]
    .join("\n");
    let (indexed, _dir) = index_tags_files(&[("a.rs", &source)]);
    let index = &indexed.index;
    assert_eq!(indexed.warnings, Vec::<String>::new());
    // index.languages.rust is { files: 1, symbols: 20, refs: "heuristic", tool:
    // "tree-sitter-rust@0.24.0/query-v6" }: `refs` and `tool` are the build's
    assert_eq!(index.files.len(), 1);
    assert_eq!(index.symbols.len(), 20);
    assert_eq!(
        rows(&index.symbols, |s| json!([
            s.path,
            s.kind,
            s.range.start_line,
            s.range.end_line,
            s.parent
        ])),
        json!([
            ["Work", "interface", 1, 4, null],
            ["Work.run", "method", 2, 2, "a.rs#Work"],
            ["Work.defaulted", "method", 3, 3, "a.rs#Work"],
            ["Runner", "class", 5, 5, null],
            ["impl Runner<T>", "other", 6, 8, null],
            ["impl Runner<T>.run", "method", 7, 7, "a.rs#impl Runner<T>"],
            ["impl Work for Runner<T>", "other", 9, 11, null],
            [
                "impl Work for Runner<T>.run",
                "method",
                10,
                10,
                "a.rs#impl Work for Runner<T>"
            ],
            ["demo", "other", 12, 14, null],
            ["demo.run", "function", 13, 13, "a.rs#demo"],
            ["demo~2", "other", 15, 15, null],
            ["demo.run~2", "function", 15, 15, "a.rs#demo~2"],
            ["Alias", "type", 16, 16, null],
            ["State", "enum", 17, 17, null],
            ["State.Ready", "variable", 17, 17, "a.rs#State"],
            ["Bits", "class", 18, 18, null],
            ["Bits.value", "variable", 18, 18, "a.rs#Bits"],
            ["LIMIT", "variable", 19, 19, null],
            ["COUNT", "variable", 20, 20, null],
            ["make", "other", 21, 21, null],
        ])
    );
    assert_eq!(
        index
            .symbols
            .iter()
            .find(|s| s.path == "Work.run")
            .map(|s| s.hash.clone()),
        Some(hash_text("    fn run(&self);"))
    );
    assert_eq!(fields(&index.refs), json!([]));
}

#[test]
fn anchors_named_rust_fields_and_enum_variants_under_their_source_declarations() {
    let (indexed, dir) = index_tags_files(&[(
        "model.rs",
        &[
            "struct Job { id: String, attempts: u8 }",
            "union Bits { raw: u32 }",
            "enum Result { Ready, Failed { reason: String }, Count(u8) }",
            "struct Pair(u8, u8);",
            "",
        ]
        .join("\n"),
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.kind, s.range, s.parent])),
        json!([
            ["model.rs#Job", "class", { "startLine": 1, "endLine": 1 }, null],
            ["model.rs#Job.id", "variable", { "startLine": 1, "endLine": 1 }, "model.rs#Job"],
            ["model.rs#Job.attempts", "variable", { "startLine": 1, "endLine": 1 }, "model.rs#Job"],
            ["model.rs#Bits", "class", { "startLine": 2, "endLine": 2 }, null],
            ["model.rs#Bits.raw", "variable", { "startLine": 2, "endLine": 2 }, "model.rs#Bits"],
            ["model.rs#Result", "enum", { "startLine": 3, "endLine": 3 }, null],
            ["model.rs#Result.Ready", "variable", { "startLine": 3, "endLine": 3 }, "model.rs#Result"],
            ["model.rs#Result.Failed", "variable", { "startLine": 3, "endLine": 3 }, "model.rs#Result"],
            [
                "model.rs#Result.Failed.reason",
                "variable",
                { "startLine": 3, "endLine": 3 },
                "model.rs#Result.Failed",
            ],
            ["model.rs#Result.Count", "variable", { "startLine": 3, "endLine": 3 }, "model.rs#Result"],
            ["model.rs#Pair", "class", { "startLine": 4, "endLine": 4 }, null],
        ])
    );
    let warm = index_tags(dir.path(), true);
    assert_eq!(warm.extraction.hits, 1);
    assert_eq!(warm.index.symbols, index.symbols);
}

#[test]
fn keeps_fixture_macro_definitions_and_physical_impls_without_inventing_expanded_declarations() {
    let root = repo_root().join("fixtures/rs-jobrunner");
    let indexed = index_tags(&root.to_string_lossy(), false);
    let index = &indexed.index;
    assert_eq!(indexed.warnings, Vec::<String>::new());
    // index.languages.rust is { files: 9, symbols: 140, refs: "heuristic", tool:
    // "tree-sitter-rust@0.24.0/query-v6" }: `refs` and `tool` are the build's
    let rust = |path: &str| {
        index
            .files
            .iter()
            .any(|f| f.path == path && f.language == FileLanguage::Rust)
    };
    assert_eq!(index.files.iter().filter(|f| rust(&f.path)).count(), 9);
    assert_eq!(index.symbols.iter().filter(|s| rust(&s.file)).count(), 140);
    let expected = json!([
        ["src/queue.rs#JobQueue", 21, 27, null],
        ["src/queue.rs#Job.id", 6, 6, "src/queue.rs#Job"],
        ["src/queue.rs#Queue.ready", 30, 30, "src/queue.rs#Queue"],
        ["src/queue.rs#JobQueue.pop", 22, 22, "src/queue.rs#JobQueue"],
        ["src/queue.rs#impl Queue", 38, 68, null],
        ["src/queue.rs#impl JobQueue for Queue", 70, 114, null],
        [
            "src/queue.rs#impl JobQueue for Queue.pop",
            71,
            87,
            "src/queue.rs#impl JobQueue for Queue"
        ],
        ["src/runner.rs#counters", 12, 21, null],
        [
            "src/runner.rs#impl RunnerStats.record",
            25,
            28,
            "src/runner.rs#impl RunnerStats"
        ],
        [
            "src/runner.rs#impl Runner<Q>.dispatch",
            65,
            101,
            "src/runner.rs#impl Runner<Q>"
        ],
        [
            "src/worker.rs#RunResult.Success",
            12,
            12,
            "src/worker.rs#RunResult"
        ],
        [
            "src/worker.rs#RunResult.Success.value",
            12,
            12,
            "src/worker.rs#RunResult.Success"
        ],
        ["src/main.rs#demo.echo", 13, 15, "src/main.rs#demo"],
        [
            "src/worker.rs#demo.handlers.echo",
            106,
            108,
            "src/worker.rs#demo.handlers"
        ],
    ]);
    let found = rows(expected.as_array().expect("an array"), |row| {
        match index.symbols.iter().find(|s| row[0] == s.id.as_str()) {
            Some(s) => json!([s.id, s.range.start_line, s.range.end_line, s.parent]),
            None => Value::Null,
        }
    });
    assert_eq!(found, expected);
    assert_eq!(
        index
            .symbols
            .iter()
            .filter(|s| s.path == "RunnerStats" || s.path == "$name")
            .count(),
        0
    );
    let calls: Vec<Reference> = index
        .refs
        .iter()
        .filter(|r| r.kind == ReferenceKind::Call)
        .cloned()
        .collect();
    assert_eq!(
        rows(&calls[..2], |r| json!({
            "from": r.from, "to": r.to, "site": r.site, "resolution": r.resolution
        })),
        json!([
            {
                "from": "src/config.rs#load_config",
                "to": "src/config.rs#config_from_text",
                "site": { "startLine": 64, "startCol": 5, "endLine": 64, "endCol": 83 },
                "resolution": "heuristic",
            },
            {
                "from": "src/config.rs#config_from_text",
                "to": "src/config.rs#parse_yaml",
                "site": { "startLine": 68, "startCol": 20, "endLine": 68, "endCol": 35 },
                "resolution": "heuristic",
            },
        ])
    );
    assert_eq!(calls.len(), 14);
    let dispatch: Vec<Reference> = calls
        .iter()
        .filter(|r| r.from.ends_with(".dispatch"))
        .cloned()
        .collect();
    assert_eq!(
        rows(&dispatch, |r| json!([
            r.to,
            r.site.start_line,
            r.resolution
        ])),
        json!([
            ["src/queue.rs#JobQueue.size", 66, "heuristic"],
            ["src/queue.rs#JobQueue.pop", 67, "heuristic"],
            ["src/worker.rs#impl WorkerPool.lease", 71, "heuristic"],
            ["src/worker.rs#impl Worker.run", 78, "heuristic"],
            ["src/worker.rs#impl WorkerPool.release", 79, "heuristic"],
            ["src/runner.rs#impl RunnerStats.record", 80, "heuristic"],
            ["src/queue.rs#JobQueue.ack", 82, "heuristic"],
            ["src/queue.rs#JobQueue.requeue", 87, "heuristic"],
            ["src/queue.rs#JobQueue.dead_letter", 93, "heuristic"],
            ["src/runner.rs#impl Runner<Q>.stop", 99, "heuristic"],
        ])
    );
    let rust_details: Vec<String> = details(index)
        .into_iter()
        .filter(|s| s.starts_with("rust ("))
        .collect();
    assert!(!rust_details.is_empty());
    assert!(!rust_details
        .iter()
        .any(|s| s.contains("Only file anchors are available")));
}

#[test]
fn reports_syntax_recovery_and_does_not_promise_precise_rust_relationships() {
    let (indexed, _dir) = index_tags_files(&[(
        "a.rs",
        "const EMOJI: &str = \"é😀\"; fn valid() {}\nfn broken(\n",
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.path, s.range])),
        json!([
            ["EMOJI", { "startLine": 1, "endLine": 1 }],
            ["valid", { "startLine": 1, "endLine": 1 }],
        ])
    );
    assert_eq!(
        indexed.warnings,
        ["1 file(s) have syntax errors; symbols near these lines may be incomplete: a.rs:2"]
    );
    // the build puts "rust (files): file anchors supported (1/1 files analyzed)." first: the report of
    // TreeSitterProvider
    let rust_details: Vec<String> = details(index)
        .into_iter()
        .filter(|s| s.starts_with("rust ("))
        .collect();
    let expected = [
        "rust (rust-tags): named symbols, full declaration ranges, nesting partial (1/1 files analyzed)",
        "rust (rust-tags): calls, imports failed (0/1 files analyzed)",
        "rust (rust-tags): inheritance, implementations, type references, reads, writes unsupported (0/1 files analyzed)",
    ];
    assert_eq!(rust_details.len(), expected.len(), "{rust_details:?}");
    for (detail, part) in rust_details.iter().zip(expected) {
        assert!(detail.contains(part), "{detail}");
    }
    assert!(details(index)
        .join("\n")
        .contains("Syntax errors may leave declarations incomplete."));
    // buildIndex({ root: dir, precise: "require" }) rejects with "no precise provider is available for:
    // rust": the build's
}

#[test]
fn keeps_multiline_generic_and_scoped_impl_headers_as_declaration_anchors() {
    let (indexed, _dir) = index_tags_files(&[(
        "a.rs",
        &[
            "impl<T> api::Work for api::Runner<",
            "    T,",
            "> {",
            "    fn run(&self) {}",
            "}",
            "extern \"C\" { fn external(); }",
            "",
        ]
        .join("\n"),
    )]);
    assert_eq!(indexed.warnings, Vec::<String>::new());
    assert_eq!(
        rows(&indexed.index.symbols, |s| json!([
            s.path, s.kind, s.range, s.parent
        ])),
        json!([
            ["impl api::Work for api::Runner< T, >", "other", { "startLine": 1, "endLine": 5 }, null],
            [
                "impl api::Work for api::Runner< T, >.run",
                "method",
                { "startLine": 4, "endLine": 4 },
                "a.rs#impl api::Work for api::Runner< T, >",
            ],
            ["external", "function", { "startLine": 6, "endLine": 6 }, null],
        ])
    );
}

#[test]
fn groups_matching_tags_coverage_while_keeping_syntax_error_file_scopes_separate() {
    let (indexed, _dir) = index_tags_files(&[
        ("a.rs", "fn a() {}\n"),
        ("b.rs", "fn broken(\n"),
        ("c.rs", "fn c() {}\n"),
        ("d.rs", "fn broken(\n"),
    ]);
    assert_eq!(
        indexed.warnings,
        [
            "1 file(s) have syntax errors; symbols near these lines may be incomplete: b.rs:1",
            "1 file(s) have syntax errors; symbols near these lines may be incomplete: d.rs:1",
        ]
    );
    let analysis = json!(indexed.index.analysis);
    let reports: Vec<Value> = analysis
        .as_array()
        .expect("analysis")
        .iter()
        .filter(|r| r["provider"] == "rust-tags")
        .cloned()
        .collect();
    assert_eq!(
        rows(&reports, |r| r["files"].clone()),
        json!([["a.rs", "c.rs"], ["b.rs", "d.rs"]])
    );
    assert_eq!(
        rows(&reports, |r| rows(
            r["results"].as_array().expect("results"),
            |result| json!({ "status": result["status"], "analyzedFiles": result["analyzedFiles"] })
        )),
        json!([
            [
                { "status": "partial", "analyzedFiles": ["a.rs", "c.rs"] },
                { "status": "partial", "analyzedFiles": ["a.rs", "c.rs"] },
                { "status": "unsupported", "analyzedFiles": [] },
            ],
            [
                { "status": "partial", "analyzedFiles": ["b.rs", "d.rs"] },
                { "status": "failed", "analyzedFiles": [] },
                { "status": "unsupported", "analyzedFiles": [] },
            ],
        ])
    );
    let limitations = |report: usize| -> Vec<Value> {
        reports[report]["results"][0]["limitations"]
            .as_array()
            .expect("limitations")
            .clone()
    };
    assert!(!limitations(0).contains(&json!("Syntax errors may leave declarations incomplete.")));
    assert!(limitations(1).contains(&json!("Syntax errors may leave declarations incomplete.")));
}

#[test]
fn resolves_unshadowed_bare_calls_between_same_file_root_functions_as_heuristic() {
    let (indexed, _dir) = index_tags_files(&[
        (
            "main.rs",
            "fn leaf() {}\nfn run() { leaf(); missing(); other::leaf(); }\n",
        ),
        ("other.rs", "fn missing() {}\n"),
        (
            "broken.rs",
            "fn leaf() {}\nfn run() { leaf(); }\nfn broken(\n",
        ),
    ]);
    let index = &indexed.index;
    assert_eq!(
        fields(&index.refs),
        json!([
            {
                "from": "main.rs#run",
                "to": "main.rs#leaf",
                "kind": "call",
                "site": { "startLine": 2, "endLine": 2, "startCol": 12, "endCol": 17 },
                "resolution": "heuristic",
            },
        ])
    );
    // index.languages.rust?.refs is "heuristic": the build's
    assert!(details(index).join("\n").contains("calls, imports partial"));
}

#[test]
fn resolves_source_backed_trait_and_concrete_receiver_calls_across_rust_modules() {
    let (indexed, dir) = index_tags_files(&[
        ("src/lib.rs", "mod queue; mod worker; mod runner;\n"),
        (
            "src/queue.rs",
            "pub trait JobQueue { fn pop(&mut self); fn requeue(&mut self); }\n",
        ),
        (
            "src/worker.rs",
            "pub struct Worker; impl Worker { pub fn run(&mut self) {} }\n",
        ),
        (
            "src/runner.rs",
            &[
                "use crate::queue::JobQueue;",
                "use crate::worker::Worker;",
                "pub struct Runner<Q: JobQueue> { queue: Q, worker: Worker }",
                "impl<Q: JobQueue> Runner<Q> {",
                "  fn dispatch(&mut self) {",
                "    self.queue.pop();",
                "    self.queue.requeue();",
                "    self.worker.run();",
                "  }",
                "}",
                "",
            ]
            .join("\n"),
        ),
    ]);
    let index = &indexed.index;
    let calls: Vec<Reference> = index
        .refs
        .iter()
        .filter(|r| r.from.ends_with(".dispatch"))
        .cloned()
        .collect();
    assert_eq!(
        rows(&calls, |r| json!([r.to, r.site.start_line, r.resolution])),
        json!([
            ["src/queue.rs#JobQueue.pop", 6, "heuristic"],
            ["src/queue.rs#JobQueue.requeue", 7, "heuristic"],
            ["src/worker.rs#impl Worker.run", 8, "heuristic"],
        ])
    );
    let warm = index_tags(dir.path(), true);
    assert_eq!(warm.extraction.hits, 4);
    assert_eq!(warm.index.refs, index.refs);
}

#[test]
fn resolves_crate_imports_from_the_crate_root_not_a_nested_module_directory() {
    let (indexed, _dir) = index_tags_files(&[
        ("src/lib.rs", "mod bar; mod foo;\n"),
        (
            "src/bar.rs",
            "pub struct Thing; impl Thing { pub fn run(&self) {} }\n",
        ),
        (
            "src/foo/mod.rs",
            &[
                "use crate::bar::Thing;",
                "pub struct Runner { thing: Thing }",
                "impl Runner { pub fn dispatch(&self) { self.thing.run(); } }",
                "",
            ]
            .join("\n"),
        ),
        (
            "src/foo/bar.rs",
            "pub struct Thing; impl Thing { pub fn run(&self) {} }\n",
        ),
    ]);
    assert_eq!(
        rows(&indexed.index.refs, |r| json!([
            r.from,
            r.to,
            r.kind,
            r.resolution
        ])),
        json!([
            ["src/foo/mod.rs#", "src/bar.rs#Thing", "import", "heuristic"],
            [
                "src/foo/mod.rs#impl Runner.dispatch",
                "src/bar.rs#impl Thing.run",
                "call",
                "heuristic"
            ],
            ["src/lib.rs#", "src/bar.rs#", "import", "heuristic"],
            ["src/lib.rs#", "src/foo/mod.rs#", "import", "heuristic"],
        ])
    );
}

#[test]
fn records_mod_declarations_and_in_package_use_paths_as_heuristic_imports_of_files_and_items() {
    let (indexed, _dir) = index_tags_files(&[
        ("Cargo.toml", "[package]\nname = \"job-runner\"\n"),
        ("src/lib.rs", "pub mod config;\npub mod jobs;\n"),
        (
            "src/config.rs",
            "pub struct Settings;\nimpl Settings { pub fn load() {} }\npub fn read() {}\n",
        ),
        (
            "src/jobs/mod.rs",
            "mod queue;\nuse super::config::{self as settings, Settings};\n",
        ),
        (
            "src/jobs/queue.rs",
            "use self::inner::Deep;\nuse super::super::config::*;\nuse std::fmt;\n",
        ),
        (
            "src/main.rs",
            "use job_runner::jobs::queue;\nuse other_crate::Thing;\nfn main() {}\n",
        ),
        // a binary under src/bin is a crate of its own: its `crate::` is not the library's
        (
            "src/bin/tool.rs",
            "use crate::config::Settings;\nfn main() {}\n",
        ),
    ]);
    assert_eq!(
        rows(&indexed.index.refs, |r| json!([
            r.from,
            r.to,
            r.kind,
            format!(
                "{}:{}-{}",
                r.site.start_line,
                r.site.start_col.expect("a start column"),
                r.site.end_col.expect("an end column")
            ),
            r.resolution
        ])),
        json!([
            [
                "src/jobs/mod.rs#",
                "src/jobs/queue.rs#",
                "import",
                "1:1-10",
                "heuristic"
            ],
            [
                "src/jobs/mod.rs#",
                "src/config.rs#",
                "import",
                "2:21-36",
                "heuristic"
            ],
            [
                "src/jobs/mod.rs#",
                "src/config.rs#Settings",
                "import",
                "2:39-46",
                "heuristic"
            ],
            [
                "src/jobs/queue.rs#",
                "src/config.rs#",
                "import",
                "2:5-27",
                "heuristic"
            ],
            [
                "src/lib.rs#",
                "src/config.rs#",
                "import",
                "1:1-15",
                "heuristic"
            ],
            [
                "src/lib.rs#",
                "src/jobs/mod.rs#",
                "import",
                "2:1-13",
                "heuristic"
            ],
            [
                "src/main.rs#",
                "src/jobs/queue.rs#",
                "import",
                "1:5-27",
                "heuristic"
            ],
        ])
    );
}

#[test]
fn leaves_crate_imports_unresolved_when_no_crate_root_is_indexed() {
    let (indexed, _dir) = index_tags_files(&[
        (
            "src/bar.rs",
            "pub struct Thing; impl Thing { pub fn run(&self) {} }\n",
        ),
        (
            "src/foo/mod.rs",
            &[
                "use crate::bar::Thing;",
                "pub struct Runner { thing: Thing }",
                "impl Runner { pub fn dispatch(&self) { self.thing.run(); } }",
                "",
            ]
            .join("\n"),
        ),
        (
            "src/foo/bar.rs",
            "pub struct Thing; impl Thing { pub fn run(&self) {} }\n",
        ),
    ]);
    assert_eq!(fields(&indexed.index.refs), json!([]));
}

#[test]
fn omits_ambiguous_impls_receiver_types_and_imports() {
    let (indexed, _dir) = index_tags_files(&[
        (
            "src/a.rs",
            "pub struct Worker; impl Worker { pub fn run(&self) {} }\n",
        ),
        (
            "src/b.rs",
            "pub struct Worker; impl Worker { pub fn run(&self) {} }\n",
        ),
        (
            "src/remote.rs",
            "pub struct Remote; impl Remote { pub fn run(&self) {} }\n",
        ),
        (
            "src/local.rs",
            &[
                "// use crate::remote::Remote;",
                "struct Remote;",
                "struct Worker;",
                "impl Worker { fn run(&self) {} }",
                "impl Worker { fn run(&self) {} }",
                "struct Owner { worker: Worker, remote: Remote }",
                "impl Owner { fn dispatch(&self) { self.worker.run(); self.remote.run(); } }",
                "",
            ]
            .join("\n"),
        ),
        (
            "src/shadow.rs",
            &[
                "struct Worker; impl Worker { fn run(&self) {} }",
                "struct Other; impl Other { fn run(&self) {} }",
                "fn one() -> Worker { Worker }",
                "fn two() -> Option<Other> { None }",
                "struct Owner;",
                "impl Owner { fn dispatch(&self) {",
                "  let worker: Worker = one();",
                "  if let Some(worker) = two() { worker.run(); }",
                "} }",
                "",
            ]
            .join("\n"),
        ),
        (
            "src/qualified.rs",
            &[
                "use crate::remote::Remote;",
                "struct Owner { remote: external::Remote }",
                "impl Owner { fn dispatch(&self) { self.remote.run(); } }",
                "",
            ]
            .join("\n"),
        ),
        (
            "src/duplicate-import.rs",
            &[
                "use crate::a::Worker;",
                "use crate::b::Worker;",
                "struct Owner { worker: Worker }",
                "impl Owner { fn dispatch(&self) { self.worker.run(); } }",
                "",
            ]
            .join("\n"),
        ),
    ]);
    assert_eq!(fields(&indexed.index.refs), json!([]));
}

#[test]
fn leaves_shadowing_macro_bodies_and_non_root_dispatch_outside_the_rust_call_slice() {
    let (indexed, _dir) = index_tags_files(&[(
        "a.rs",
        &[
            "fn target() {}",
            "fn yes() { target(); }",
            "fn parameter(target: fn()) { target(); }",
            "struct Callbacks { target: fn() }",
            "fn shorthand(value: Callbacks) { let Callbacks { target } = value; target(); }",
            "fn matched(value: Callbacks) { match value { Callbacks { target } => target() } }",
            "fn destructured_parameter(Callbacks { target }: Callbacks) { target(); }",
            "fn binding() { let target = || {}; target(); }",
            "fn pattern() { if let Some(target) = None::<fn()> { target(); } }",
            "fn nested() { fn target() {} target(); }",
            "fn constructor() { struct target(); target(); }",
            "fn imported() { use elsewhere::target; target(); }",
            "fn expanded() { build!(); target(); }",
            "fn closure() { let f = || target(); }",
            "fn qualified(value: Thing) { value.target(); Thing::target(); other::target(); unknown(); }",
            "mod child { fn caller() { target(); } fn target() {} }",
            "struct Thing; impl Thing { fn target() { target(); } }",
            "trait Trait { fn target() { target(); } }",
            "fn duplicate() {} fn duplicate() {} fn ambiguous() { duplicate(); }",
        ]
        .join("\n"),
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.refs, |r| json!([r.from, r.to, r.resolution])),
        json!([["a.rs#yes", "a.rs#target", "heuristic"]])
    );
    assert!(details(index)
        .join("\n")
        .contains("Unknown, shadowed and ambiguous receivers"));
}

#[test]
fn keeps_utf_16_multiline_call_ranges_through_the_extraction_cache() {
    let (indexed, dir) =
        index_tags_files(&[("a.rs", "fn leaf() {}\nfn run() { \"é😀\"; leaf(\n); }\n")]);
    let expected = json!([
        {
            "from": "a.rs#run",
            "to": "a.rs#leaf",
            "kind": "call",
            "site": { "startLine": 2, "startCol": 19, "endLine": 3, "endCol": 1 },
            "resolution": "heuristic",
        },
    ]);
    assert_eq!(fields(&indexed.index.refs), expected);
    let warm = index_tags(dir.path(), true);
    assert_eq!(fields(&warm.index.refs), expected);
    assert_eq!(warm.extraction.hits, 1);
}

#[test]
fn uses_one_rust_identifier_spelling_for_raw_declarations_calls_and_shadowing() {
    let (indexed, _dir) = index_tags_files(&[(
        "raw.rs",
        &[
            "fn target() {}",
            "fn r#plain() {}",
            "fn parameter(r#target: fn()) { target(); }",
            "fn binding() { let r#target = || {}; target(); }",
            "fn opposite(target: fn()) { r#target(); }",
            "fn nested() { fn r#target() {} target(); }",
            "struct Callbacks { target: fn() }",
            "fn shorthand(value: Callbacks) { let Callbacks { r#target } = value; target(); }",
            "fn yes() { target(); plain(); r#plain(); }",
        ]
        .join("\n"),
    )]);
    assert_eq!(
        rows(&indexed.index.refs, |r| json!([r.from, r.to, r.resolution])),
        json!([
            ["raw.rs#yes", "raw.rs#target", "heuristic"],
            ["raw.rs#yes", "raw.rs#r#plain", "heuristic"],
            ["raw.rs#yes", "raw.rs#r#plain", "heuristic"],
        ])
    );
}
