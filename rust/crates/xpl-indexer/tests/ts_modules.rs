//! Port of `packages/indexer/test/ts-modules.test.ts`: JSON with comments, extension probing, tsconfig `paths`
//! and `baseUrl`, workspace packages and `package.json` `imports`.

mod common;

use common::{index_files, src, MemoryRepo};
use serde_json::json;
use xpl_indexer::languages::ts_modules::{parse_jsonc, probe_module};
use xpl_indexer::languages::{LanguagePack, TYPESCRIPT_PACK};

const NONE: [&str; 0] = [];

/// `typescriptPack.resolveModule(spec, from, repoOf(files))`.
fn resolve(files: &[(&str, &str)], spec: &str, from: &str) -> Vec<String> {
    TYPESCRIPT_PACK.resolve_module(spec, from, &MemoryRepo::new("/repo", files))
}

/// `{ ...files, ...more }`: a later entry replaces an earlier one of the same path, in its place.
fn with<'a>(files: &[(&'a str, &'a str)], more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut all = files.to_vec();
    for entry in more {
        match all.iter_mut().find(|(path, _)| *path == entry.0) {
            Some(found) => *found = *entry,
            None => all.push(*entry),
        }
    }
    all
}

// ─── parseJsonc ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn accepts_comments_trailing_commas_and_a_bom_keeps_comment_like_text_in_strings() {
    assert_eq!(
        parse_jsonc(
            "\u{feff}{\n  // line\n  \"a\": 1, /* block */\n  \"url\": \"http://x//y\",\n  \"list\": [1, 2,],\n}\n"
        ),
        Some(json!({ "a": 1, "url": "http://x//y", "list": [1, 2] }))
    );
    assert_eq!(
        parse_jsonc("{\"s\": \"quote \\\" // still string\"}"),
        Some(json!({ "s": "quote \" // still string" }))
    );
}

#[test]
fn returns_undefined_for_invalid_input() {
    assert_eq!(parse_jsonc("{ nope"), None);
    assert_eq!(parse_jsonc(""), None);
}

// ─── probeModule ────────────────────────────────────────────────────────────────────────────────

#[test]
fn probes_extensions_then_directory_indexes() {
    let repo = MemoryRepo::new(
        "/repo",
        &[
            ("a/b.ts", ""),
            ("a/c/index.tsx", ""),
            ("a/d.js", ""),
            ("a/d.ts", ""),
        ],
    );
    assert_eq!(probe_module("a/b", &repo, false), ["a/b.ts"]);
    assert_eq!(probe_module("a/c", &repo, false), ["a/c/index.tsx"]);
    assert_eq!(probe_module("a/d.js", &repo, false), ["a/d.js", "a/d.ts"]);
    assert_eq!(probe_module("a/c", &repo, true), ["a/c/index.tsx"]);
    assert_eq!(probe_module("a/b", &repo, true), NONE);
    assert_eq!(probe_module("nothing", &repo, false), NONE);
}

// ─── tsconfig paths and baseUrl ─────────────────────────────────────────────────────────────────

const PATHS_FILES: [(&str, &str); 8] = [
    (
        "tsconfig.json",
        r#"{
      // comments and trailing commas are fine
      "compilerOptions": {
        "baseUrl": ".",
        "paths": {
          "@/*": ["src/*"],
          "@lib/*": ["packages/lib/src/*", "packages/lib-fallback/*"],
          "config": ["src/config/index.ts"],
          "~utils": ["src/utils.ts"],
        },
      },
    }"#,
    ),
    ("src/app.ts", ""),
    ("src/features/thing.ts", ""),
    ("src/utils.ts", ""),
    ("src/config/index.ts", ""),
    ("packages/lib/src/queue.ts", ""),
    ("packages/lib-fallback/other.ts", ""),
    ("tools/helper.ts", ""),
];

#[test]
fn maps_wildcard_patterns_exact_keys_and_several_targets() {
    let files = &PATHS_FILES;
    assert_eq!(
        resolve(files, "@/features/thing", "src/app.ts"),
        ["src/features/thing.ts"]
    );
    assert_eq!(
        resolve(files, "@lib/queue", "src/app.ts"),
        ["packages/lib/src/queue.ts"]
    );
    assert_eq!(
        resolve(files, "@lib/other", "src/app.ts"),
        ["packages/lib-fallback/other.ts"]
    );
    assert_eq!(
        resolve(files, "config", "src/app.ts"),
        ["src/config/index.ts"]
    );
    assert_eq!(resolve(files, "~utils", "src/app.ts"), ["src/utils.ts"]);
    assert_eq!(resolve(files, "@/missing", "src/app.ts"), NONE);
}

#[test]
fn falls_back_to_base_url_for_bare_specifiers_but_never_for_node_or_unknown_packages() {
    let files = &PATHS_FILES;
    assert_eq!(
        resolve(files, "tools/helper", "src/app.ts"),
        ["tools/helper.ts"]
    );
    assert_eq!(resolve(files, "src/utils", "src/app.ts"), ["src/utils.ts"]);
    assert_eq!(resolve(files, "react", "src/app.ts"), NONE);
    assert_eq!(resolve(files, "node:fs", "src/app.ts"), NONE);
}

#[test]
fn the_longest_matching_prefix_wins() {
    let more = with(
        &PATHS_FILES,
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"@/*": ["a/*"], "@/deep/*": ["b/*"]}}}"#,
            ),
            ("a/x.ts", ""),
            ("a/deep/x.ts", ""),
            ("b/x.ts", ""),
        ],
    );
    assert_eq!(resolve(&more, "@/deep/x", "src/app.ts"), ["b/x.ts"]);
    assert_eq!(resolve(&more, "@/x", "src/app.ts"), ["a/x.ts"]);
}

#[test]
fn without_base_url_targets_are_relative_to_the_config_file() {
    let nested = [
        (
            "pkg/tsconfig.json",
            r#"{"compilerOptions": {"paths": {"@/*": ["./src/*"]}}}"#,
        ),
        ("pkg/src/a.ts", ""),
        ("pkg/src/b.ts", ""),
    ];
    assert_eq!(resolve(&nested, "@/b", "pkg/src/a.ts"), ["pkg/src/b.ts"]);
}

#[test]
fn uses_the_nearest_tsconfig_and_follows_relative_extends() {
    let monorepo = [
        (
            "tsconfig.base.json",
            r#"{"compilerOptions": {"baseUrl": ".", "paths": {"@shared/*": ["shared/src/*"]}}}"#,
        ),
        (
            "apps/web/tsconfig.json",
            r#"{"extends": "../../tsconfig.base", "compilerOptions": {"strict": true}}"#,
        ),
        (
            "apps/api/tsconfig.json",
            r#"{"extends": ["../../tsconfig.base.json"], "compilerOptions": {"baseUrl": ".", "paths": {"@api/*": ["./src/*"]}}}"#,
        ),
        (
            "apps/cli/tsconfig.json",
            r#"{"extends": "../../tsconfig.base.json", "compilerOptions": {"paths": {"@cli/*": ["./src/*"]}}}"#,
        ),
        ("apps/cli/src/main.ts", ""),
        ("src/run.ts", ""),
        ("shared/src/util.ts", ""),
        ("apps/web/src/main.ts", ""),
        ("apps/api/src/main.ts", ""),
        ("apps/api/src/routes.ts", ""),
    ];
    assert_eq!(
        resolve(&monorepo, "@shared/util", "apps/web/src/main.ts"),
        ["shared/src/util.ts"]
    );
    // the child's `paths` replaces the parent's (as in TypeScript); its own baseUrl is what targets resolve
    // against
    assert_eq!(
        resolve(&monorepo, "@api/routes", "apps/api/src/main.ts"),
        ["apps/api/src/routes.ts"]
    );
    assert_eq!(
        resolve(&monorepo, "@shared/util", "apps/api/src/main.ts"),
        NONE
    );
    // an inherited baseUrl (the root) is what `paths` targets resolve against when the child sets none
    assert_eq!(
        resolve(&monorepo, "@cli/run", "apps/cli/src/main.ts"),
        ["src/run.ts"]
    );
}

#[test]
fn reads_jsconfig_json_and_ignores_broken_or_missing_configs() {
    assert_eq!(
        resolve(
            &[
                (
                    "jsconfig.json",
                    r#"{"compilerOptions": {"baseUrl": "src"}}"#
                ),
                ("src/lib/x.js", ""),
                ("src/a.js", ""),
            ],
            "lib/x",
            "src/a.js",
        ),
        ["src/lib/x.js"]
    );
    assert_eq!(
        resolve(
            &[("tsconfig.json", "{ broken"), ("a.ts", "")],
            "anything",
            "a.ts"
        ),
        NONE
    );
    assert_eq!(resolve(&[("a.ts", "")], "anything", "a.ts"), NONE);
}

// ─── workspace packages ─────────────────────────────────────────────────────────────────────────

const WORKSPACE_FILES: [(&str, &str); 14] = [
    (
        "package.json",
        r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
    ),
    (
        "packages/core/package.json",
        r#"{"name": "@acme/core", "exports": {".": "./src/index.ts", "./util": "./src/util.ts", "./feature/*": "./src/features/*.ts"}}"#,
    ),
    ("packages/core/src/index.ts", ""),
    ("packages/core/src/util.ts", ""),
    ("packages/core/src/features/a.ts", ""),
    (
        "packages/ui/package.json",
        r#"{"name": "@acme/ui", "main": "./dist/index.js", "types": "./dist/index.d.ts"}"#,
    ),
    ("packages/ui/src/index.ts", ""),
    ("packages/ui/src/button.tsx", ""),
    (
        "packages/cond/package.json",
        r#"{"name": "cond", "exports": {".": {"import": "./esm/index.js", "require": "./cjs/index.js", "types": "./types/index.d.ts"}}}"#,
    ),
    ("packages/cond/src/index.ts", ""),
    ("packages/plain/package.json", r#"{"name": "plain"}"#),
    ("packages/plain/index.ts", ""),
    ("packages/plain/lib/x.ts", ""),
    ("packages/app/src/main.ts", ""),
];

const MAIN: &str = "packages/app/src/main.ts";

#[test]
fn resolves_the_package_root_through_exports_subpaths_and_patterns() {
    let files = &WORKSPACE_FILES;
    assert_eq!(
        resolve(files, "@acme/core", MAIN),
        ["packages/core/src/index.ts"]
    );
    assert_eq!(
        resolve(files, "@acme/core/util", MAIN),
        ["packages/core/src/util.ts"]
    );
    assert_eq!(
        resolve(files, "@acme/core/feature/a", MAIN),
        ["packages/core/src/features/a.ts"]
    );
    assert_eq!(resolve(files, "@acme/core/nope", MAIN), NONE);
}

#[test]
fn maps_build_output_dist_esm_cjs_types_back_to_sources_and_reads_main_types_index() {
    let files = &WORKSPACE_FILES;
    assert_eq!(
        resolve(files, "@acme/ui", MAIN),
        ["packages/ui/src/index.ts"]
    );
    assert_eq!(
        resolve(files, "@acme/ui/button", MAIN),
        ["packages/ui/src/button.tsx"]
    );
    assert_eq!(resolve(files, "cond", MAIN), ["packages/cond/src/index.ts"]);
    assert_eq!(resolve(files, "plain", MAIN), ["packages/plain/index.ts"]);
    assert_eq!(
        resolve(files, "plain/lib/x", MAIN),
        ["packages/plain/lib/x.ts"]
    );
}

#[test]
fn maps_a_tsconfig_out_dir_back_to_its_root_dir_so_a_package_can_import_itself_by_its_own_name() {
    let own = [
        (
            "package.json",
            r#"{"name": "ky", "exports": {"types": "./distribution/index.d.ts", "default": "./distribution/index.js"}}"#,
        ),
        (
            "tsconfig.dist.json",
            r#"{"extends": "./tsconfig", "compilerOptions": {"rootDir": "./source", "outDir": "./distribution"}}"#,
        ),
        ("source/index.ts", ""),
        ("test-d/options.ts", ""),
    ];
    assert_eq!(
        resolve(&own, "ky", "test-d/options.ts"),
        ["source/index.ts"]
    );
}

#[test]
fn leaves_packages_that_are_not_in_the_repository_external() {
    let files = &WORKSPACE_FILES;
    assert_eq!(resolve(files, "react", MAIN), NONE);
    assert_eq!(resolve(files, "@acme/other", MAIN), NONE);
    assert_eq!(resolve(files, "@acme/core-extras", MAIN), NONE);
}

#[test]
fn prefers_tsconfig_paths_over_a_package_of_the_same_name() {
    let both = with(
        &WORKSPACE_FILES,
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"@acme/core": ["./override.ts"]}}}"#,
            ),
            ("override.ts", ""),
        ],
    );
    assert_eq!(resolve(&both, "@acme/core", MAIN), ["override.ts"]);
}

#[test]
fn package_json_imports_hash_specifiers_resolve_from_the_nearest_manifest() {
    let with_imports = [
        (
            "packages/app/package.json",
            r##"{"name": "app", "imports": {"#internal/*": "./src/internal/*.ts", "#cfg": {"default": "./src/cfg.ts"}}}"##,
        ),
        ("packages/app/src/internal/a.ts", ""),
        ("packages/app/src/cfg.ts", ""),
        ("packages/app/src/main.ts", ""),
    ];
    assert_eq!(
        resolve(&with_imports, "#internal/a", MAIN),
        ["packages/app/src/internal/a.ts"]
    );
    assert_eq!(
        resolve(&with_imports, "#cfg", MAIN),
        ["packages/app/src/cfg.ts"]
    );
    assert_eq!(resolve(&with_imports, "#missing", MAIN), NONE);
}

// ─── cross-package references ───

#[test]
fn imports_calls_and_types_resolve_through_tsconfig_paths_and_workspace_packages() {
    let index = index_files(&[
        (
            "tsconfig.json",
            r#"{"compilerOptions": {"paths": {"@/*": ["./app/src/*"]}}}"#.to_string(),
        ),
        (
            "package.json",
            r#"{"name": "mono", "private": true}"#.to_string(),
        ),
        (
            "packages/core/package.json",
            r#"{"name": "@acme/core", "exports": {".": "./src/index.ts"}}"#.to_string(),
        ),
        (
            "packages/core/src/index.ts",
            src(&[
                "export { Queue } from './queue';",
                "export function version(): string { return '1'; }",
            ]),
        ),
        (
            "packages/core/src/queue.ts",
            src(&["export class Queue {", "  pop(): number { return 1; }", "}"]),
        ),
        ("app/src/util.ts", src(&["export function helper() {}"])),
        (
            "app/src/main.ts",
            src(&[
                "import { Queue, version } from '@acme/core';",
                "import { helper } from '@/util';",
                "import { readFileSync } from 'node:fs';",
                "export function main(q: Queue) {",
                "  helper();",
                "  version();",
                "  q.pop();",
                "  readFileSync('x');",
                "}",
            ]),
        ),
    ]);
    let refs = index.ref_triples(None);
    for expected in [
        "app/src/main.ts# -> packages/core/src/queue.ts#Queue (import)",
        "app/src/main.ts# -> packages/core/src/index.ts#version (import)",
        "app/src/main.ts# -> app/src/util.ts#helper (import)",
        "app/src/main.ts#main -> app/src/util.ts#helper (call)",
        "app/src/main.ts#main -> packages/core/src/index.ts#version (call)",
        "app/src/main.ts#main -> packages/core/src/queue.ts#Queue.pop (call)",
        "app/src/main.ts#main -> packages/core/src/queue.ts#Queue (type-ref)",
        // the barrel re-exports Queue from queue.ts
        "packages/core/src/index.ts# -> packages/core/src/queue.ts#Queue (import)",
    ] {
        assert!(refs.iter().any(|r| r == expected), "{expected}\n{refs:#?}");
    }
    assert!(!refs.iter().any(|r| r.contains("readFileSync")));
}

#[test]
fn a_type_test_that_imports_the_package_by_its_own_name_references_the_source() {
    let index = index_files(&[
        (
            "package.json",
            r#"{"name": "ky", "exports": {"types": "./distribution/index.d.ts", "default": "./distribution/index.js"}}"#.to_string(),
        ),
        (
            "tsconfig.dist.json",
            r#"{"compilerOptions": {"rootDir": "./source", "outDir": "./distribution"}}"#.to_string(),
        ),
        (
            "source/index.ts",
            src(&["export type { RetryOptions } from './retry.js';"]),
        ),
        (
            "source/retry.ts",
            src(&["export type RetryOptions = { limit?: number };"]),
        ),
        (
            "test-d/options.ts",
            src(&[
                "import type { RetryOptions } from 'ky';",
                "export const check = (o: RetryOptions) => o.limit;",
            ]),
        ),
    ]);
    let refs = index.ref_triples(None);
    for expected in [
        "test-d/options.ts# -> source/retry.ts#RetryOptions (type-ref)",
        "test-d/options.ts#check -> source/retry.ts#RetryOptions (type-ref)",
    ] {
        assert!(refs.iter().any(|r| r == expected), "{expected}\n{refs:#?}");
    }
}
