//! Port of `packages/indexer/test/config-formats.test.ts`: one test per `it(...)`, same literals.
//!
//! TypeScript builds an index for every case. Here a case runs the pack on the file and assembles its
//! symbols, which is what the index holds for one file. What only `build_index` can show is left to the
//! port of `build.ts`, and each such place says so: the `languages` summary, `index.refs`, `index.tool`, and
//! the file name `build_index` puts before a pack's warning.

mod common;

use common::{extract, symbol_lines, symbols_of};
use xpl_core::{FileLanguage, IndexedSymbol};
use xpl_indexer::files::language_for_path;
use xpl_indexer::languages::keys::MAX_KEYS_PER_FILE;
use xpl_indexer::languages::types::{LanguagePack, PackRefs};
use xpl_indexer::languages::{pack_for, pack_for_file, TOML_PACK};

fn src(lines: &[&str]) -> String {
    lines.join("\n") + "\n"
}

fn symbols(file: &str, source: &str) -> Vec<IndexedSymbol> {
    symbols_of(file, source, &extract(file, source))
}

fn keys(file: &str, source: &str) -> Vec<String> {
    symbol_lines(&symbols(file, source))
}

/// The second word of each line: the path.
fn paths(lines: &[String]) -> Vec<&str> {
    lines
        .iter()
        .map(|l| l.split(' ').nth(1).unwrap_or_default())
        .collect()
}

fn symbol<'a>(symbols: &'a [IndexedSymbol], path: &str) -> Option<&'a IndexedSymbol> {
    symbols.iter().find(|s| s.path == path)
}

/// `{ startLine, endLine }` of a range.
fn lines(symbol: Option<&IndexedSymbol>) -> (i64, i64) {
    let range = &symbol.expect("the symbol").range;
    (range.start_line, range.end_line)
}

// ─── YAML symbols ───────────────────────────────────────────────────────────────────────────────

#[test]
fn yaml_mapping_keys_are_key_symbols_with_dotted_paths_a_key_spans_its_whole_pair() {
    let source = src(&[
        "# jobrunner config",                   // 1
        "",                                     // 2
        "queue:",                               // 3
        "  name: default   # trailing comment", // 4
        "  maxPending: 1000",                   // 5
        "",                                     // 6
        "# retry policy",                       // 7
        "retry:",                               // 8
        "  maxRetries: 3",                      // 9
        "  backoff:",                           // 10
        "    baseMs: 500",                      // 11
        "    maxMs: 30000",                     // 12
        "",                                     // 13
        "flag: true",                           // 14
    ]);
    assert_eq!(
        keys("config.yaml", &source),
        [
            "key queue 3-5",
            "key queue.name 4-4",
            "key queue.maxPending 5-5",
            "key retry 8-12",
            "key retry.maxRetries 9-9",
            "key retry.backoff 10-12",
            "key retry.backoff.baseMs 11-11",
            "key retry.backoff.maxMs 12-12",
            "key flag 14-14",
        ]
    );
}

#[test]
fn yaml_sets_parents_to_the_enclosing_key_and_excludes_leading_comments_from_ranges() {
    let all = symbols(
        "c.yaml",
        &src(&["# about a", "a:", "  # about b", "  b: 1"]),
    );
    assert_eq!(lines(symbol(&all, "a")), (2, 4));
    assert_eq!(lines(symbol(&all, "a.b")), (4, 4));
    assert_eq!(
        symbol(&all, "a.b").unwrap().parent.as_deref(),
        Some("c.yaml#a")
    );
    assert_eq!(symbol(&all, "a").unwrap().parent, None);
    assert_eq!(symbol(&all, "a").unwrap().kind.as_str(), "key");
}

#[test]
fn yaml_comment_lines_between_blocks_belong_to_the_next_key_not_to_the_previous_one() {
    let source = src(&[
        "queue:",                    // 1
        "  a: 1",                    // 2
        "  # trailing inside queue", // 3
        "",                          // 4
        "# leading of retry",        // 5
        "retry:",                    // 6
        "  b: 2",                    // 7
        "  # last comment",          // 8
        "",                          // 9
        "flag: true",                // 10
    ]);
    assert_eq!(
        keys("c.yaml", &source),
        [
            "key queue 1-2",
            "key queue.a 2-2",
            "key retry 6-7",
            "key retry.b 7-7",
            "key flag 10-10",
        ]
    );
}

#[test]
fn yaml_addresses_sequence_items_by_index_items_themselves_are_not_symbols() {
    let source = src(&[
        "workers:",                      // 1
        "  - name: a",                   // 2
        "    count: 1",                  // 3
        "  - name: b",                   // 4
        "    tags:",                     // 5
        "      - x",                     // 6
        "      - y: 1",                  // 7
        "  - plain",                     // 8
        "matrix: [[1, 2], [3, {k: v}]]", // 9
    ]);
    let all = symbols("c.yaml", &source);
    assert_eq!(
        symbol_lines(&all),
        [
            "key workers 1-8",
            "key workers.0.name 2-2",
            "key workers.0.count 3-3",
            "key workers.1.name 4-4",
            "key workers.1.tags 5-7",
            "key workers.1.tags.1.y 7-7",
            "key matrix 9-9",
            "key matrix.1.1.k 9-9",
        ]
    );
    // the nearest key symbol is the parent (items are only path segments)
    assert_eq!(
        symbol(&all, "workers.1.tags.1.y")
            .unwrap()
            .parent
            .as_deref(),
        Some("c.yaml#workers.1.tags")
    );
    assert_eq!(
        symbol(&all, "workers.0.name").unwrap().parent.as_deref(),
        Some("c.yaml#workers")
    );
}

#[test]
fn yaml_handles_quoted_keys_flow_mappings_anchors_aliases_merge_keys_and_block_scalars() {
    let source = src(&[
        "defaults: &defaults",         // 1
        "  retries: 3",                // 2
        "service:",                    // 3
        "  <<: *defaults",             // 4
        "  \"quoted key\": 1",         // 5
        "  'single': 2",               // 6
        "  inline: {a: 1, b: {c: 2}}", // 7
        "  script: |",                 // 8
        "    echo one",                // 9
        "    echo two",                // 10
        "  ref: *defaults",            // 11
        "  tagged: !!str 5",           // 12
        "empty:",                      // 13
    ]);
    assert_eq!(
        keys("c.yml", &source),
        [
            "key defaults 1-2",
            "key defaults.retries 2-2",
            "key service 3-12",
            "key service.quoted key 5-5",
            "key service.single 6-6",
            "key service.inline 7-7",
            "key service.inline.a 7-7",
            "key service.inline.b 7-7",
            "key service.inline.b.c 7-7",
            "key service.script 8-10",
            "key service.ref 11-11",
            "key service.tagged 12-12",
            "key empty 13-13",
        ]
    );
}

#[test]
fn yaml_limits_keys_to_depth_6() {
    let source = src(&[
        "a:",
        "  b:",
        "    c:",
        "      d:",
        "        e:",
        "          f:",
        "            g:",
        "              h: 1",
    ]);
    let lines = keys("deep.yaml", &source);
    assert_eq!(
        paths(&lines),
        ["a", "a.b", "a.b.c", "a.b.c.d", "a.b.c.d.e", "a.b.c.d.e.f"]
    );
}

#[test]
fn yaml_counts_key_depth_not_sequence_indices() {
    let source = src(&[
        "a:",
        "  - b:",
        "      - c:",
        "          d:",
        "            - e:",
        "                f:",
        "                  g: 1",
    ]);
    let lines = keys("d.yaml", &source);
    // keys: a, b, c, d, e, f => depth 6; g is depth 7 and dropped
    assert_eq!(
        paths(&lines),
        [
            "a",
            "a.0.b",
            "a.0.b.0.c",
            "a.0.b.0.c.d",
            "a.0.b.0.c.d.0.e",
            "a.0.b.0.c.d.0.e.f",
        ]
    );
}

#[test]
fn yaml_numbers_repeated_keys_and_documents_in_a_stream_2_3() {
    let source = src(&["a: 1", "a: 2", "---", "a: 3", "b:", "  a: 4"]);
    assert_eq!(
        keys("multi.yaml", &source),
        [
            "key a 1-1",
            "key a~2 2-2",
            "key a~3 4-4",
            "key b 5-6",
            "key b.a 6-6",
        ]
    );
}

#[test]
fn yaml_skips_empty_keys_and_tolerates_syntax_errors_empty_files_and_comment_only_files() {
    assert_eq!(keys("e.yaml", ""), [] as [&str; 0]);
    assert_eq!(keys("c.yaml", "# just a comment\n"), [] as [&str; 0]);
    assert!(keys("bad.yaml", &src(&["a: 1", "b: [unclosed", "c: 2"]))
        .contains(&"key a 1-1".to_string()));
    assert_eq!(
        keys("empty-key.yaml", &src(&["\"\": 1", "ok: 2"])),
        ["key ok 2-2"]
    );
}

/// `index.refs` and `index.languages.yaml` need `build_index`. Here: the pack gives no sites and says its
/// references are none, which is what the summary is made from.
#[test]
fn yaml_produces_no_reference_sites_and_the_language_summary_says_refs_none() {
    let facts = extract("c.yaml", "a:\n  b: 1\n");
    assert!(facts.sites.is_empty());
    assert_eq!(facts.symbols.len(), 2);
    let pack = pack_for(FileLanguage::Yaml).expect("the yaml pack");
    assert_eq!(pack.refs(), PackRefs::None);
}

/// `build_index` puts `big.yaml: ` before the warning; the pack gives the rest.
#[test]
fn yaml_caps_the_number_of_keys_per_file_and_warns() {
    let lines: Vec<String> = (0..MAX_KEYS_PER_FILE + 50)
        .map(|i| format!("k{i}: {i}"))
        .collect();
    let source = lines.join("\n") + "\n";
    let facts = extract("big.yaml", &source);
    assert_eq!(
        symbols_of("big.yaml", &source, &facts).len(),
        MAX_KEYS_PER_FILE
    );
    assert!(facts
        .warnings
        .iter()
        .any(|w| w.starts_with("50 keys beyond the first")));
}

// ─── JSON symbols ───────────────────────────────────────────────────────────────────────────────

#[test]
fn json_object_keys_are_key_symbols_spanning_their_key_value_pair() {
    let source = src(&[
        "{",                        // 1
        "  \"name\": \"x\",",       // 2
        "  \"scripts\": {",         // 3
        "    \"build\": \"tsc\",",  // 4
        "    \"test\": \"vitest\"", // 5
        "  },",                     // 6
        "  \"private\": true",      // 7
        "}",                        // 8
    ]);
    assert_eq!(
        keys("package.json", &source),
        [
            "key name 2-2",
            "key scripts 3-6",
            "key scripts.build 4-4",
            "key scripts.test 5-5",
            "key private 7-7",
        ]
    );
}

#[test]
fn json_addresses_array_items_by_index() {
    let source = src(&[
        "{",                                                      // 1
        "  \"items\": [",                                         // 2
        "    { \"id\": 1, \"tags\": [\"a\", { \"deep\": 1 }] },", // 3
        "    { \"id\": 2 }",                                      // 4
        "  ],",                                                   // 5
        "  \"matrix\": [[1], [2, {\"k\": 3}]]",                   // 6
        "}",                                                      // 7
    ]);
    assert_eq!(
        keys("data.json", &source),
        [
            "key items 2-5",
            "key items.0.id 3-3",
            "key items.0.tags 3-3",
            "key items.0.tags.1.deep 3-3",
            "key items.1.id 4-4",
            "key matrix 6-6",
            "key matrix.1.1.k 6-6",
        ]
    );
}

#[test]
fn json_limits_keys_to_depth_6() {
    let source = "{\"a\":{\"b\":{\"c\":{\"d\":{\"e\":{\"f\":{\"g\":1}}}}}}}\n";
    let lines = keys("deep.json", source);
    assert_eq!(
        paths(&lines),
        ["a", "a.b", "a.b.c", "a.b.c.d", "a.b.c.d.e", "a.b.c.d.e.f"]
    );
}

#[test]
fn json_unescapes_keys_tolerates_comments_and_trailing_commas_numbers_duplicates_skips_empty_keys()
{
    let source = src(&[
        "{",
        "  // comment",
        "  \"esc\\\"aped\": 1,",
        "  \"dup\": 1,",
        "  \"dup\": 2,",
        "  \"\": 3,",
        "  \"with.dot\": 4,",
        "}",
    ]);
    let lines = keys("c.json", &source);
    assert_eq!(paths(&lines), ["esc\"aped", "dup", "dup~2", "with.dot"]);
}

#[test]
fn json_handles_scalar_roots_empty_objects_and_arrays_and_empty_files() {
    assert_eq!(keys("a.json", "42\n"), [] as [&str; 0]);
    assert_eq!(keys("b.json", "{}\n"), [] as [&str; 0]);
    assert_eq!(keys("c.json", "[]\n"), [] as [&str; 0]);
    assert_eq!(keys("d.json", ""), [] as [&str; 0]);
    assert_eq!(
        keys("e.json", "[{\"a\": 1}, {\"a\": 2}]\n"),
        ["key 0.a 1-1", "key 1.a 1-1"]
    );
}

/// `build_index` puts `big.json: ` before the warning; the pack gives the rest.
#[test]
fn json_caps_the_number_of_keys_per_file_and_warns() {
    let body: Vec<String> = (0..MAX_KEYS_PER_FILE + 10)
        .map(|i| format!("\"k{i}\": {i}"))
        .collect();
    let source = format!("{{\n{}\n}}\n", body.join(",\n"));
    let facts = extract("big.json", &source);
    assert_eq!(
        symbols_of("big.json", &source, &facts).len(),
        MAX_KEYS_PER_FILE
    );
    assert!(facts
        .warnings
        .iter()
        .any(|w| w.starts_with("10 keys beyond the first")));
}

/// `index.refs` and `index.languages.json` need `build_index`. Here: no sites, and references none.
#[test]
fn json_indexes_json_with_references_none() {
    let facts = extract("c.json", "{\"a\": {\"b\": 1}}\n");
    assert!(facts.sites.is_empty());
    assert_eq!(facts.symbols.len(), 2);
    let pack = pack_for(FileLanguage::Json).expect("the json pack");
    assert_eq!(pack.refs(), PackRefs::None);
}

// ─── TOML symbols ───────────────────────────────────────────────────────────────────────────────

#[test]
fn toml_tables_and_pairs_are_key_symbols_pyproject_project_scripts_flask_is_project_scripts_flask()
{
    let source = src(&[
        "[build-system]",                      // 1
        "requires = [\"hatchling\"]",          // 2
        "build-backend = \"hatchling.build\"", // 3
        "",                                    // 4
        "[project]",                           // 5
        "name = \"flask\"",                    // 6
        "version = \"3.1.3\"",                 // 7
        "dependencies = [",                    // 8
        "  \"blinker>=1.9\",   # events",      // 9
        "  \"click>=8.1\",",                   // 10
        "]",                                   // 11
        "",                                    // 12
        "[project.scripts]",                   // 13
        "flask = \"flask.cli:main\"",          // 14
        "",                                    // 15
        "[tool.pytest.ini_options]",           // 16
        "testpaths = [\"tests\"]",             // 17
    ]);
    assert_eq!(
        keys("pyproject.toml", &source),
        [
            "key build-system 1-3",
            "key build-system.requires 2-2",
            "key build-system.build-backend 3-3",
            "key project 5-11",
            "key project.name 6-6",
            "key project.version 7-7",
            "key project.dependencies 8-11",
            "key project.scripts 13-14",
            "key project.scripts.flask 14-14",
            "key tool.pytest.ini_options 16-17",
            "key tool.pytest.ini_options.testpaths 17-17",
        ]
    );
}

/// `index.files`, `index.refs`, `index.languages` and `index.tool` need `build_index`. Here: the language of
/// each path, and the ids of the symbols of the two TOML files.
#[test]
fn toml_indexes_the_file_as_toml_with_its_own_line_in_the_language_summary_and_says_refs_none() {
    assert_eq!(language_for_path("pyproject.toml"), FileLanguage::Toml);
    assert_eq!(language_for_path("Cargo.TOML"), FileLanguage::Toml);
    assert_eq!(language_for_path("README.md"), FileLanguage::Text);
    let pack = pack_for(FileLanguage::Toml).expect("the toml pack");
    assert_eq!(pack.refs(), PackRefs::None);
    let mut ids: Vec<String> = [
        ("pyproject.toml", "[project]\nname = \"x\"\n"),
        ("Cargo.TOML", "[package]\nname = \"y\"\n"),
    ]
    .iter()
    .flat_map(|(file, source)| symbols(file, source))
    .map(|s| s.id)
    .collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "Cargo.TOML#package",
            "Cargo.TOML#package.name",
            "pyproject.toml#project",
            "pyproject.toml#project.name",
        ]
    );
}

#[test]
fn toml_the_pack_is_found_by_the_toml_language_and_by_nothing_else() {
    assert_eq!(pack_for(FileLanguage::Toml).map(|p| p.id()), Some("toml"));
    assert_eq!(
        pack_for_file("a/pyproject.toml", FileLanguage::Toml).map(|p| p.id()),
        Some("toml")
    );
    assert_eq!(TOML_PACK.languages(), [FileLanguage::Toml]);
    assert!(pack_for(FileLanguage::Text).is_none());
    // a text file is not TOML just because of its extension: the language table decides
    assert!(pack_for_file("notes.toml", FileLanguage::Text).is_none());
}

#[test]
fn toml_pairs_at_the_top_of_the_file_dotted_keys_quoted_keys_inline_tables_and_arrays_of_inline_tables(
) {
    let source = src(&[
        "title = \"x\"   # root pair",            // 1
        "a.b.c = 1",                              // 2
        "\"quoted key\".x = 2",                   // 3
        "point = { x = 1, y = { z = 2 } }",       // 4
        "list = [ { k = 1 }, [ { deep = 1 } ] ]", // 5
        "[t]",                                    // 6
        "u.v = 3",                                // 7
    ]);
    assert_eq!(
        keys("c.toml", &source),
        [
            "key title 1-1",
            "key a.b.c 2-2",
            "key quoted key.x 3-3",
            "key point 4-4",
            "key point.x 4-4",
            "key point.y 4-4",
            "key point.y.z 4-4",
            "key list 5-5",
            "key list.0.k 5-5",
            "key list.1.0.deep 5-5",
            "key t 6-7",
            "key t.u.v 7-7",
        ]
    );
}

#[test]
fn toml_arrays_of_tables_address_their_elements_by_index_tables_below_belong_to_the_latest_element()
{
    let source = src(&[
        "[[fruits]]",               // 1
        "name = \"apple\"",         // 2
        "",                         // 3
        "[fruits.physical]",        // 4
        "color = \"red\"",          // 5
        "",                         // 6
        "[[fruits.varieties]]",     // 7
        "name = \"red delicious\"", // 8
        "",                         // 9
        "[[fruits]]",               // 10
        "name = \"banana\"",        // 11
        "",                         // 12
        "[[fruits.varieties]]",     // 13
        "name = \"plantain\"",      // 14
    ]);
    assert_eq!(
        keys("fruits.toml", &source),
        [
            "key fruits.0 1-2",
            "key fruits.0.name 2-2",
            "key fruits.0.physical 4-5",
            "key fruits.0.physical.color 5-5",
            "key fruits.0.varieties.0 7-8",
            "key fruits.0.varieties.0.name 8-8",
            "key fruits.1 10-11",
            "key fruits.1.name 11-11",
            "key fruits.1.varieties.0 13-14",
            "key fruits.1.varieties.0.name 14-14",
        ]
    );
}

#[test]
fn toml_tool_mypy_overrides_elements_are_tool_mypy_overrides_0_1_with_their_pairs() {
    let source = src(&[
        "[[tool.mypy.overrides]]",       // 1
        "module = [\"a\"]",              // 2
        "ignore_missing_imports = true", // 3
        "[[tool.mypy.overrides]]",       // 4
        "module = [\"b\"]",              // 5
    ]);
    assert_eq!(
        keys("pyproject.toml", &source),
        [
            "key tool.mypy.overrides.0 1-3",
            "key tool.mypy.overrides.0.module 2-2",
            "key tool.mypy.overrides.0.ignore_missing_imports 3-3",
            "key tool.mypy.overrides.1 4-5",
            "key tool.mypy.overrides.1.module 5-5",
        ]
    );
}

#[test]
fn toml_a_table_ends_at_its_last_pair_comments_and_blank_lines_after_it_belong_to_what_follows() {
    let source = src(&[
        "[a]",                // 1
        "x = 1",              // 2
        "# trailing of a",    // 3
        "",                   // 4
        "# about b",          // 5
        "[b]",                // 6
        "y = 2   # trailing", // 7
        "",                   // 8
        "# end",              // 9
        "[c]",                // 10
    ]);
    assert_eq!(
        keys("c.toml", &source),
        [
            "key a 1-2",
            "key a.x 2-2",
            "key b 6-7",
            "key b.y 7-7",
            "key c 10-10",
        ]
    );
}

#[test]
fn toml_a_multi_line_array_or_string_is_one_pair_trailing_comments_and_comment_lines_inside_do_not_extend_it(
) {
    let source = src(&[
        "multi = [",     // 1
        "  \"a\",",      // 2
        "  \"b\", # c",  // 3
        "]   # after",   // 4
        "text = \"\"\"", // 5
        "one",           // 6
        "two",           // 7
        "\"\"\"",        // 8
        "after = 1",     // 9
    ]);
    assert_eq!(
        keys("c.toml", &source),
        ["key multi 1-4", "key text 5-8", "key after 9-9"]
    );
}

#[test]
fn toml_sets_parents_to_the_enclosing_table_or_inline_table_tables_have_none() {
    let source = src(&[
        "[project.scripts]",
        "flask = \"x\"",
        "point = { y = { z = 2 } }",
        "[other]",
    ]);
    let all = symbols("c.toml", &source);
    assert_eq!(symbol(&all, "project.scripts").unwrap().parent, None);
    assert_eq!(
        symbol(&all, "project.scripts.flask")
            .unwrap()
            .parent
            .as_deref(),
        Some("c.toml#project.scripts")
    );
    assert_eq!(
        symbol(&all, "project.scripts.point.y.z")
            .unwrap()
            .parent
            .as_deref(),
        Some("c.toml#project.scripts.point.y")
    );
    assert_eq!(symbol(&all, "other").unwrap().parent, None);
    assert!(symbol(&all, "project").is_none()); // implied tables are not symbols
    assert_eq!(
        symbol(&all, "project.scripts").unwrap().kind.as_str(),
        "key"
    );
}

#[test]
fn toml_limits_keys_to_depth_6_counting_keys_and_not_the_indices_of_arrays_of_tables() {
    let lines = keys(
        "d.toml",
        &src(&["[a.b.c.d.e.f]", "g = 1", "[a.b.c.d.e.f.g]", "h = 1"]),
    );
    assert_eq!(paths(&lines), ["a.b.c.d.e.f"]);
    let lines = keys(
        "e.toml",
        &src(&[
            "[[a.b]]",
            "[[a.b.c]]",
            "[[a.b.c.d]]",
            "e.f = 1",
            "e.f.g = 2",
        ]),
    );
    assert_eq!(
        paths(&lines),
        ["a.b.0", "a.b.0.c.0", "a.b.0.c.0.d.0", "a.b.0.c.0.d.0.e.f"]
    );
}

#[test]
fn toml_unescapes_quoted_keys_keeps_dots_inside_them_numbers_duplicates_tolerates_errors_and_empty_files(
) {
    assert_eq!(keys("e.toml", ""), [] as [&str; 0]);
    assert_eq!(keys("c.toml", "# only a comment\n"), [] as [&str; 0]);
    let lines = keys(
        "q.toml",
        &src(&[
            "\"esc\\\"aped\" = 1",
            "'lit\\eral' = 2",
            "dup = 1",
            "dup = 2",
        ]),
    );
    assert_eq!(paths(&lines), ["esc\"aped", "lit\\eral", "dup", "dup~2"]);
    assert!(keys("bad.toml", &src(&["a = 1", "b = [unclosed", "c = 2"]))
        .contains(&"key a 1-1".to_string()));
}

/// `build_index` puts `big.toml: ` before the warning; the pack gives the rest.
#[test]
fn toml_caps_the_number_of_keys_per_file_and_warns() {
    let lines: Vec<String> = (0..MAX_KEYS_PER_FILE + 20)
        .map(|i| format!("k{i} = {i}"))
        .collect();
    let source = lines.join("\n") + "\n";
    let facts = extract("big.toml", &source);
    assert_eq!(
        symbols_of("big.toml", &source, &facts).len(),
        MAX_KEYS_PER_FILE
    );
    assert!(facts
        .warnings
        .iter()
        .any(|w| w.starts_with("20 keys beyond the first")));
}

/// TypeScript indexes the three files and finds no symbols in two of them. Here: only the first has a pack.
#[test]
fn toml_only_files_with_the_extension_toml_are_parsed_as_toml() {
    assert_eq!(
        keys("Cargo.TOML", "[package]\nname = 'x'\n"),
        ["key package 1-2", "key package.name 2-2"]
    );
    for file in ["settings.toml.example", "toml"] {
        assert!(pack_for_file(file, language_for_path(file)).is_none());
    }
}
