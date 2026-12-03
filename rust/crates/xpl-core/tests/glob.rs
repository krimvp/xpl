//! Port of `packages/core/test/glob.test.ts`, then the matcher against TypeScript's answers
//! (`tests/golden/cases.json`).

mod common;

use serde_json::json;
use xpl_core::{
    glob_matcher, glob_to_reg_exp, matches_any_glob, matches_glob, GlobMatcher, TEST_FILE_GLOBS,
};

// ─── matchesGlob ────────────────────────────────────────────────────────────────────────────────

#[test]
fn star_stays_inside_one_path_segment_question_mark_is_one_character() {
    assert!(matches_glob("src/a.ts", "src/*.ts"));
    assert!(!matches_glob("src/deep/a.ts", "src/*.ts"));
    assert!(matches_glob("src/a.ts", "src/?.ts"));
    assert!(!matches_glob("src/ab.ts", "src/?.ts"));
    assert!(!matches_glob("src/.ts", "src/?.ts"));
    assert!(matches_glob("src/a/b.ts", "src/?/b.ts"));
    assert!(!matches_glob("src//b.ts", "src/?/b.ts")); // ? never matches a slash
}

#[test]
fn double_star_crosses_directories_a_leading_one_also_matches_zero_directories() {
    assert!(matches_glob("a.test.ts", "**/*.test.*"));
    assert!(matches_glob("src/a.test.ts", "**/*.test.*"));
    assert!(matches_glob("src/deep/er/a.test.tsx", "**/*.test.*"));
    assert!(!matches_glob("src/a.ts", "**/*.test.*"));
    assert!(matches_glob("src/a/b/c.ts", "src/**"));
    assert!(matches_glob("src/a.ts", "src/**"));
    assert!(!matches_glob("lib/a.ts", "src/**"));
    assert!(matches_glob("src/a/z.ts", "src/**/z.ts"));
    assert!(matches_glob("src/z.ts", "src/**/z.ts"));
    assert!(matches_glob("src/a/b/z.ts", "src/**/z.ts"));
    assert!(!matches_glob("src/z.tsx", "src/**/z.ts"));
    assert!(matches_glob("abc", "a**c")); // ** inside a name is a plain any-run
}

#[test]
fn double_star_dir_double_star_matches_whole_directories_only() {
    assert!(matches_glob("test/a.ts", "**/test/**"));
    assert!(matches_glob("pkg/test/deep/a.ts", "**/test/**"));
    assert!(!matches_glob("contest/a.ts", "**/test/**"));
    assert!(!matches_glob("pkg/latest/a.ts", "**/test/**"));
    assert!(!matches_glob("pkg/test.ts", "**/test/**"));
}

#[test]
fn a_pattern_without_a_slash_also_matches_the_file_name_at_any_depth() {
    assert!(matches_glob("internal/runner/retry_test.go", "*_test.go"));
    assert!(matches_glob("retry_test.go", "*_test.go"));
    assert!(!matches_glob(
        "internal/runner/retry_test.go.bak",
        "*_test.go"
    ));
    // with a slash it is anchored to the whole path
    assert!(!matches_glob(
        "internal/runner/retry_test.go",
        "runner/*_test.go"
    ));
    assert!(matches_glob("runner/retry_test.go", "runner/*_test.go"));
}

#[test]
fn escapes_regular_expression_characters_and_is_case_sensitive() {
    assert!(matches_glob("src/a+b(1).ts", "src/a+b(1).ts"));
    assert!(!matches_glob("src/aab(1).ts", "src/a+b(1).ts"));
    assert!(matches_glob("src/a.ts", "src/a.ts"));
    assert!(!matches_glob("src/aXts", "src/a.ts")); // the dot is literal
    assert!(!matches_glob("src/A.ts", "src/a.ts"));
    assert!(matches_glob("src/[a].ts", "src/[a].ts")); // no character classes
    assert!(!matches_glob("src/a.ts", "src/[a].ts"));
    assert!(matches_glob("src/$x^.ts", "src/$x^.ts"));
}

#[test]
fn an_empty_pattern_matches_nothing() {
    assert!(!matches_glob("a", ""));
    assert!(!matches_any_glob::<&str>("a", &[]));
}

// ─── globMatcher ────────────────────────────────────────────────────────────────────────────────

#[test]
fn returns_undefined_without_a_usable_pattern_else_a_predicate_over_all_patterns() {
    assert!(glob_matcher(None).is_none());
    assert!(glob_matcher(Some(&json!([]))).is_none());
    assert!(glob_matcher(Some(&json!(["", 3]))).is_none());
    let m = glob_matcher(Some(&json!(["**/*_test.go", "docs/**"]))).expect("a matcher");
    assert!(m.matches("a/b_test.go"));
    assert!(m.matches("docs/x/y.md"));
    assert!(!m.matches("a/b.go"));
}

// ─── TEST_FILE_GLOBS ────────────────────────────────────────────────────────────────────────────

fn is_test(path: &str) -> bool {
    matches_any_glob(path, &TEST_FILE_GLOBS)
}

#[test]
fn recognises_the_test_files_of_go_ts_js_and_python() {
    for path in [
        "internal/runner/retry_test.go",
        "test/retry.test.ts",
        "src/queue.test.ts",
        "src/queue.spec.js",
        "packages/core/test/helpers.ts",
        "pkg/tests/unit/x.py",
        "jobrunner/test_retry.py",
        "tests/test_retry.py",
        "src/__tests__/a.tsx",
        "tests/conftest.py",
        "conftest.py",
        "test-d/response-size.ts",
        "packages/ky/test-d/hooks.ts",
        "index.test-d.ts",
        "src/options.spec-d.ts",
    ] {
        assert!(is_test(path), "{path}");
    }
}

#[test]
fn leaves_production_code_alone() {
    for path in [
        "src/runner.ts",
        "internal/runner/runner.go",
        "jobrunner/queue.py",
        "src/latest.ts",
        "src/contest/a.ts",
        "docs/testing.md",
        "internal/testdata_loader.go",
        "src/test-data.ts",
        "src/types/hooks.d.ts",
    ] {
        assert!(!is_test(path), "{path}");
    }
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// One character per path: 1 where the test holds.
fn marks(paths: &[&str], test: impl Fn(&str) -> bool) -> String {
    paths
        .iter()
        .map(|path| if test(path) { '1' } else { '0' })
        .collect()
}

/// The matcher is not a regular expression engine (see `glob.rs`), so it is checked against the engine it
/// stands in for: 56 patterns on 65 paths, with slashes, dots, astral characters and line terminators.
#[test]
fn every_pattern_matches_the_paths_the_javascript_regular_expression_matches() {
    let cases = common::cases("glob");
    let paths = common::strings(&cases["paths"][0]);
    let patterns = cases["patterns"].as_array().expect("patterns");
    assert!(paths.len() > 60 && patterns.len() > 50);
    for case in patterns {
        let pattern = case["pattern"].as_str().expect("pattern");
        let regex = glob_to_reg_exp(pattern);
        // JavaScript's `.source` writes a slash outside a class as `\/` and a line feed as `\n`
        let source = regex
            .source()
            .replace("[^/]", "\u{0}")
            .replace('/', "\\/")
            .replace('\u{0}', "[^/]")
            .replace('\n', "\\n");
        assert_eq!(source, case["source"], "source of {pattern:?}");
        assert_eq!(
            marks(&paths, |path| regex.test(path)),
            case["test"],
            "globToRegExp({pattern:?}).test over {paths:?}"
        );
        assert_eq!(
            marks(&paths, |path| matches_glob(path, pattern)),
            case["matches"],
            "matchesGlob(path, {pattern:?}) over {paths:?}"
        );
    }
}

#[test]
fn glob_matcher_takes_the_usable_patterns_of_any_json_value_like_typescript() {
    let cases = common::cases("glob");
    let paths = common::strings(&cases["paths"][0]);
    for case in cases["matchers"].as_array().expect("matchers") {
        let patterns = &case["patterns"];
        let matcher = glob_matcher((!patterns.is_null()).then_some(patterns));
        match case["matches"].as_str() {
            None => assert!(matcher.is_none(), "{patterns}"),
            Some(wanted) => {
                let matcher = matcher.unwrap_or_else(|| panic!("a matcher for {patterns}"));
                assert_eq!(
                    marks(&paths, |path| matcher.matches(path)),
                    wanted,
                    "{patterns}"
                );
            }
        }
    }
    // the same from strings, for callers that hold a typed list
    assert!(GlobMatcher::new(["", ""]).is_none());
    let typed = GlobMatcher::new(["", "*.ts"]).expect("a matcher");
    assert!(typed.matches("src/a.ts"));
    assert!(!typed.matches("src/a.js"));
}
