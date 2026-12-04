//! Port of `packages/indexer/test/python-classify.test.ts`.
//!
//! `classify_site` must classify an identifier exactly like `extract` emits sites: same kind, same span. The
//! SCIP importer relies on that to turn occurrences into references.

mod common;
mod python_support;

use std::fs;
use std::path::Path;

use common::{repo_root, with_tree};
use indexmap::IndexSet;
use python_support::{lines_of, numbered, src};
use xpl_core::util::{utf16_len, utf16_slice};
use xpl_indexer::languages::types::{ClassifiedSite, SiteKind, Span};

fn span_key(kind: &str, s: &Span) -> String {
    format!(
        "{kind} {}:{}-{}:{}",
        s.start_line, s.start_col, s.end_line, s.end_col
    )
}

struct Compared {
    missing: Vec<String>,
    extra: Vec<String>,
    extra_text: Vec<String>,
    emitted: usize,
}

/// Compare the classification of every identifier of `source` with the sites and import bindings `extract`
/// emits. Returns what `extract` emitted but no identifier classifies to (`missing`), and what an identifier
/// classifies to that `extract` did not emit (`extra`). Reads are the exception: `classify_site` calls every
/// identifier in a value position a read (SCIP has resolved it, the mapper keeps those of variables), while
/// `extract` only emits the candidates (not locals, only names the file declares or imports), so a read is
/// never `extra`, and `emitted` counts the other kinds.
fn compare(source: &str, path: &str) -> Compared {
    with_tree(path, source, None, |ctx, pack| {
        let facts = pack.extract(ctx).unwrap();
        let mut emitted: IndexSet<String> = IndexSet::new();
        for s in &facts.sites {
            emitted.insert(span_key(s.kind.as_str(), &s.site));
        }
        for b in &facts.imports {
            let kind = if b.type_only { "type-ref" } else { "import" };
            emitted.insert(span_key(kind, &b.site));
        }
        let mut classified: IndexSet<String> = IndexSet::new();
        for node in ctx
            .tree
            .root_node()
            .descendants_of_type(&["identifier", "string_content"])
        {
            let position = node.start_position();
            let found =
                pack.classify_site(ctx, position.row as i64 + 1, position.column as i64 + 1);
            if let Some(c) = found {
                classified.insert(span_key(c.kind.as_str(), &c.site));
            }
        }
        let extra: Vec<String> = classified
            .iter()
            .filter(|k| !emitted.contains(*k) && !k.starts_with("read "))
            .cloned()
            .collect();
        Compared {
            missing: emitted
                .iter()
                .filter(|k| !classified.contains(*k))
                .cloned()
                .collect(),
            extra_text: extra.iter().map(|k| text_at(source, k)).collect(),
            extra,
            emitted: emitted.iter().filter(|k| !k.starts_with("read ")).count(),
        }
    })
}

/// The source text of a `span_key` (`kind l:c-l:c`), newlines shown as ⏎.
fn text_at(source: &str, key: &str) -> String {
    let (_, numbers) = key.split_once(' ').unwrap();
    let (start, end) = numbers.split_once('-').unwrap();
    let pair = |text: &str| -> (usize, usize) {
        let (line, col) = text.split_once(':').unwrap();
        (line.parse().unwrap(), col.parse().unwrap())
    };
    let ((sl, sc), (el, ec)) = (pair(start), pair(end));
    let lines: Vec<&str> = source
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut out: Vec<&str> = Vec::new();
    for line in sl..=el {
        let text = lines.get(line - 1).copied().unwrap_or("");
        let from = if line == sl { sc - 1 } else { 0 };
        let to = if line == el { ec } else { utf16_len(text) };
        out.push(utf16_slice(text, from, to));
    }
    out.join("⏎")
}

const NONE: [&str; 0] = [];

fn site(kind: SiteKind, span: (i64, i64, i64, i64)) -> Option<ClassifiedSite> {
    Some(ClassifiedSite {
        kind,
        site: Span::new(span.0, span.1, span.2, span.3),
        bare: false,
    })
}

fn bare_read(span: (i64, i64, i64, i64)) -> Option<ClassifiedSite> {
    Some(ClassifiedSite {
        kind: SiteKind::Read,
        site: Span::new(span.0, span.1, span.2, span.3),
        bare: true,
    })
}

fn kind_of(found: Option<ClassifiedSite>) -> Option<SiteKind> {
    found.map(|c| c.kind)
}

fn kind_and_bare(found: Option<ClassifiedSite>) -> Option<(SiteKind, bool)> {
    found.map(|c| (c.kind, c.bare))
}

/// `classify_site` at each position of `source`.
fn classify_all(source: &str, positions: &[(i64, i64)]) -> Vec<Option<ClassifiedSite>> {
    with_tree("a.py", source, None, |ctx, pack| {
        positions
            .iter()
            .map(|(line, col)| pack.classify_site(ctx, *line, *col))
            .collect()
    })
}

// ─── classifySite agrees with extract ───────────────────────────────────────────────────────────

#[test]
fn agrees_with_extract_on_a_snippet_with_every_kind_of_site() {
    let source = src(&[
        "from __future__ import annotations",                      // 1
        "import os.path",                                          // 2
        "import a.b as ab",                                        // 3
        "from pkg.mod import Thing, other as alias",               // 4
        "from . import sibling",                                   // 5
        "from x import *",                                         // 6
        "import importlib",                                        // 7
        "",                                                        // 8
        "counter = 0",                                             // 9
        "counter += 1",                                            // 10
        "lazy = importlib.import_module('pkg.lazy')",              // 11
        "",                                                        // 12
        "@decorate",                                               // 13
        "@app.route('/x')",                                        // 14
        "class Job(Base, mod.Other, Generic[T], metaclass=Meta):", // 15
        "    id: str",                                             // 16
        "    queue: 'Queue'",                                      // 17
        "    tags: Optional[list[Tag]] = None",                    // 18
        "",                                                        // 19
        "    def __init__(self, q: Queue | None = None, *, cb: Callable[[Job], Result] = noop) -> None:", // 20
        "        super().__init__()",                              // 21
        "        self.q = q or Queue()",                           // 22
        "        self.count += 1",                                 // 23
        "        self.a, (self.b, *rest) = 1, (2, 3)",             // 24
        "        self.q.pop().run(1)",                             // 25
        "",                                                        // 26
        "    async def go(self) -> Awaitable[Job]:",               // 27
        "        w = await self.pool.lease()",                     // 28
        "        [x.go() for x in items if check(x)]",             // 29
        "        f = lambda k: k.now()",                           // 30
        "        print(f'{w.name()} {other()!r}')",                // 31
        "        global counter",                                  // 32
        "        counter = counter + helper(",                     // 33
        "            1,",                                          // 34
        "        )",                                               // 35
        "        return Job.make()",                               // 36
        "",                                                        // 37
        "def free(a: A, b: mod.B[C]) -> Optional[D]:",             // 38
        "    x: E = 1",                                            // 39
        "    y: Literal['s'] = 's'",                               // 40
        "    return Thing(alias(sibling.go()))",                   // 41
        "",                                                        // 42
        "type Alias = dict[str, Job]",                             // 43
    ]);
    let result = compare(&source, "a.py");
    assert!(result.emitted > 50);
    assert_eq!(result.missing, NONE);
    assert_eq!(result.extra, NONE);
}

#[test]
fn imports_under_if_type_checking_are_classified_as_type_references_the_others_as_imports() {
    let source = src(&[
        "import typing",                    // 1
        "from typing import TYPE_CHECKING", // 2
        "import a.b",                       // 3
        "if TYPE_CHECKING:",                // 4
        "    from .queue import Queue",     // 5
        "    import c.d as cd",             // 6
        "    import e",                     // 7
        "elif typing.TYPE_CHECKING:",       // 8
        "    from f import F, G as H",      // 9
        "else:",                            // 10
        "    from runtime import R",        // 11
    ]);
    let result = compare(&source, "a.py");
    assert_eq!(result.emitted, 9);
    assert_eq!(result.missing, NONE);
    assert_eq!(result.extra, NONE);
    with_tree("a.py", &source, None, |ctx, pack| {
        let facts = pack.extract(ctx).unwrap();
        let kind_at = |line: i64, needle: &str| {
            let text = source.split('\n').nth((line - 1) as usize).unwrap();
            let col = text.find(needle).unwrap() as i64 + 1;
            pack.classify_site(ctx, line, col).map(|c| c.kind)
        };
        assert_eq!(kind_at(1, "typing"), Some(SiteKind::Import));
        assert_eq!(kind_at(3, "a.b"), Some(SiteKind::Import));
        assert_eq!(kind_at(5, "Queue"), Some(SiteKind::TypeRef));
        assert_eq!(kind_at(6, "c.d"), Some(SiteKind::TypeRef));
        assert_eq!(kind_at(7, "e"), Some(SiteKind::TypeRef));
        assert_eq!(kind_at(9, "F"), Some(SiteKind::TypeRef));
        assert_eq!(kind_at(9, "G"), Some(SiteKind::TypeRef));
        assert_eq!(kind_at(11, "R"), Some(SiteKind::Import));
        let type_only: Vec<&str> = facts
            .imports
            .iter()
            .filter(|b| b.type_only)
            .map(|b| b.local_name.as_str())
            .collect();
        assert_eq!(type_only, ["Queue", "cd", "e", "F", "H"]);
    });
}

/// The `.py` files below `dir`, each directory in name order.
fn walk(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "py") {
            files.push(path);
        }
    }
}

#[test]
fn agrees_with_extract_on_every_file_of_the_python_fixture() {
    let root = repo_root().join("fixtures/py-jobrunner");
    let mut files = Vec::new();
    walk(&root, &mut files);
    assert!(files.len() >= 9);
    let mut extras: Vec<String> = Vec::new();
    for file in &files {
        let relative = file.strip_prefix(&root).unwrap().to_str().unwrap();
        let result = compare(&fs::read_to_string(file).unwrap(), relative);
        assert_eq!(result.missing, NONE, "{relative}");
        extras.extend(result.extra_text.iter().map(|t| format!("{relative}: {t}")));
    }
    // classified but not emitted: calls on a receiver `extract` cannot spell (a literal, a subscript)
    assert_eq!(
        extras,
        [
            "jobrunner/__main__.py: \"\\n\".join(format_metrics(metrics))",
            "jobrunner/bus.py: self._listeners[topic].append(listener)",
            "jobrunner/config.py: line[0].isspace()",
        ]
    );
}

#[test]
fn agrees_with_extract_on_the_fixtures_kind_of_code_with_unusual_layout_multi_line_calls_crlf_non_ascii(
) {
    let source = src(&lines_of(
        &[
            "def f(self):",
            "    résumé = naïve(  # 😀",
            "        self.queue.requeue(",
        ],
        &numbered(12, |i| format!("            {i},")),
        &["        ),", "    )", "    return 'é'.join(x) + other()"],
    ))
    .replace('\n', "\r\n");
    let result = compare(&source, "a.py");
    assert_eq!(result.missing, NONE);
    // `'é'.join(x)` has a receiver `extract` cannot spell: classified, not emitted
    assert_eq!(result.extra.len(), 1);
}

// ─── classifySite: single identifiers ───────────────────────────────────────────────────────────

fn at(line: i64, col: i64) -> Option<ClassifiedSite> {
    let source = src(&[
        "import a.b as ab",                        // 1
        "from m.n import c as d",                  // 2
        "class K(Base):",                          // 3
        "    field: Thing = None",                 // 4
        "    def m(self, arg: Other, key=1):",     // 5
        "        value = self.helper(arg, key=2)", // 6
        "        self.attr = value",               // 7
        "        return value.attr",               // 8
        "def plain(): ...",                        // 9
    ]);
    with_tree("a.py", &source, None, |ctx, pack| {
        pack.classify_site(ctx, line, col)
    })
}

#[test]
fn imports_the_imported_name_and_the_alias_not_the_module_path() {
    assert_eq!(at(1, 8), site(SiteKind::Import, (1, 8, 1, 16))); // `a` of a.b
    assert_eq!(kind_of(at(1, 10)), Some(SiteKind::Import)); // `b`
    assert_eq!(kind_of(at(1, 16)), Some(SiteKind::Import)); // `ab`
    assert_eq!(at(2, 6), None); // `m` of the module path
    assert_eq!(at(2, 8), None); // `n`
    assert_eq!(at(2, 17), site(SiteKind::Import, (2, 17, 2, 22))); // `c` of `c as d`
    assert_eq!(kind_of(at(2, 22)), Some(SiteKind::Import)); // `d`
}

#[test]
fn class_bases_are_extends_the_class_name_itself_is_a_declaration() {
    assert_eq!(at(3, 9), site(SiteKind::Extends, (3, 9, 3, 12)));
    assert_eq!(at(3, 7), None);
}

#[test]
fn annotations_are_type_ref_names_and_defaults_are_not() {
    assert_eq!(at(4, 12), site(SiteKind::TypeRef, (4, 12, 4, 16)));
    assert_eq!(at(4, 5), None); // the annotated name is a declaration
    assert_eq!(kind_of(at(5, 24)), Some(SiteKind::TypeRef)); // `Other`
    assert_eq!(at(5, 18), None); // `arg`
    assert_eq!(at(5, 35), None); // `key`
}

#[test]
fn calls_the_callee_name_the_receiver_and_the_arguments_are_reads_keyword_names_and_targets_are_nothing(
) {
    let call = site(SiteKind::Call, (6, 17, 6, 39));
    assert_eq!(at(6, 22), call); // `helper`
                                 // `self`: a name in a value position (SCIP says it is a parameter, which the mapper drops)
    assert_eq!(at(6, 17), bare_read((6, 17, 6, 20)));
    assert_eq!(kind_and_bare(at(6, 29)), Some((SiteKind::Read, true))); // `arg` (argument)
    assert_eq!(at(6, 34), None); // `key=` keyword name
    assert_eq!(at(6, 9), None); // `value` target: a plain local
}

#[test]
fn writes_the_attribute_name_of_an_assignment_target_the_rest_around_it_are_reads() {
    assert_eq!(at(7, 14), site(SiteKind::Write, (7, 9, 7, 25))); // `attr`
    assert_eq!(kind_and_bare(at(7, 9)), Some((SiteKind::Read, true))); // `self`
    assert_eq!(kind_and_bare(at(7, 21)), Some((SiteKind::Read, true))); // `value` on the right
                                                                        // `value.attr`: the attribute is read, at the whole access
    assert_eq!(at(8, 22), site(SiteKind::Read, (8, 16, 8, 25)));
}

#[test]
fn positions_that_are_not_identifiers_or_outside_the_file_are_nothing() {
    assert_eq!(at(9, 1), None); // `def`
    assert_eq!(at(9, 11), None); // `(`
    assert_eq!(at(1, 200), None);
    assert_eq!(at(99, 1), None);
}

// ─── classifySite: a receiver `extract` cannot spell is still a call/write ──────────────────────

#[test]
fn calls_and_writes_on_a_subscript_or_a_literal_classify() {
    let source = src(&[
        "def f(arr, d):",
        "    arr[0].run(1)",
        "    'x'.join(arr)",
        "    d[0].x = 1",
    ]);
    with_tree("a.py", &source, None, |ctx, pack| {
        assert!(pack.extract(ctx).unwrap().sites.is_empty());
    });
    assert_eq!(
        classify_all(&source, &[(2, 12), (3, 9), (4, 10)]),
        [
            site(SiteKind::Call, (2, 5, 2, 17)),
            site(SiteKind::Call, (3, 5, 3, 17)),
            site(SiteKind::Write, (4, 5, 4, 14)),
        ]
    );
}

// ─── classifySite: forward references, decorators, dynamic imports ──────────────────────────────

#[test]
fn a_plain_name_inside_a_string_annotation_is_a_type_ref_site_the_name_inside_the_quotes() {
    let source = src(&["def f(a: 'Job', b: Optional['mod.Job'], c: 'list[Job]'): ..."]);
    let found = classify_all(
        &source,
        &[
            (1, 11), // J of 'Job'
            (1, 35), // inside 'mod.Job'
            (1, 50), // inside 'list[Job]'
        ],
    );
    assert_eq!(found[0], site(SiteKind::TypeRef, (1, 11, 1, 13)));
    assert_eq!(kind_of(found[1]), Some(SiteKind::TypeRef));
    assert_eq!(found[2], None);
}

#[test]
fn bare_decorators_are_calls_dynamic_imports_are_imports() {
    let source = src(&[
        "import importlib",
        "@retry",
        "@app.route",
        "def f(): ...",
        "m = importlib.import_module('a.b')",
    ]);
    assert_eq!(
        classify_all(&source, &[(2, 3), (3, 8), (5, 20)]),
        [
            site(SiteKind::Call, (2, 2, 2, 6)),
            site(SiteKind::Call, (3, 2, 3, 10)),
            site(SiteKind::Import, (5, 5, 5, 34)),
        ]
    );
}

#[test]
fn module_variables_written_under_global_are_writes_plain_locals_are_not() {
    let source = src(&[
        "n = 0",
        "def f():",
        "    global n",
        "    n = 1",
        "def g():",
        "    n = 2",
    ]);
    assert_eq!(
        classify_all(&source, &[(4, 5), (6, 5)]),
        [site(SiteKind::Write, (4, 5, 4, 9)), None]
    );
}

// ─── Rust only ──────────────────────────────────────────────────────────────────────────────────

/// A caller may ask about a position before the first line or column (a SCIP occurrence with a broken
/// range). TypeScript answers `undefined` for each of these; the indexer must not stop on them either.
#[test]
fn a_position_before_the_first_line_or_column_is_nothing() {
    let source = "x = 1\nfoo(x)\ny = x.z\n";
    assert_eq!(
        classify_all(
            source,
            &[
                (0, 0),
                (0, 1),
                (1, 0),
                (-1, 1),
                (1, -1),
                (2, 0),
                (2, -5),
                (0, 5),
                (-3, -3),
                (4, 0)
            ]
        ),
        [None; 10]
    );
}
