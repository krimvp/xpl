//! The last test of `packages/indexer/test/build.test.ts`, in a test binary of its own: it empties the
//! provider registry for a while, and the other tests of `build.test.ts` (`tests/build.rs`) run on other
//! threads of their binary.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use common::{index_files_with, provider_facts, src, to_json, TestProvider};
use serde_json::{json, Value};
use xpl_core::FileLanguage;
use xpl_indexer::build::BuildIndexOptions;
use xpl_indexer::providers::{
    index_providers, register_provider, unregister_provider, IndexProvider,
};

fn project() -> Vec<(&'static str, String)> {
    vec![
        (
            "src/queue.ts",
            src(&["export class Queue {", "  pop(): number { return 1; }", "}"]),
        ),
        (
            "src/run.ts",
            src(&[
                "import { Queue } from './queue';",
                "export function run(q: Queue) {",
                "  return q.pop();",
                "}",
            ]),
        ),
        ("config/app.yaml", "retry:\n  max: 3\n".to_string()),
        (
            "package.json",
            "{\"name\": \"x\", \"scripts\": {\"test\": \"vitest\"}}\n".to_string(),
        ),
        ("README.md", "# Project\n".to_string()),
        ("app/main.py", "def main():\n    pass\n".to_string()),
        (
            "cmd/main.go",
            "package main\n\nfunc main() {}\n".to_string(),
        ),
    ]
}

/// A resolver of `languages` that reports no references, from `tool`, and counts its runs.
fn resolver(
    id: &str,
    languages: &[FileLanguage],
    tool: &'static str,
    calls: &Arc<AtomicUsize>,
) -> Arc<dyn IndexProvider> {
    let (calls, own) = (calls.clone(), id.to_string());
    Arc::new(TestProvider::new(id, languages, move |input| {
        calls.fetch_add(1, Ordering::SeqCst);
        provider_facts(input, json!({ "refs": [], "tool": tool }), &own, None)
    }))
}

fn typescript_tool(index: &xpl_core::SymbolIndex) -> Value {
    to_json(&index.languages)["typescript"]["tool"].clone()
}

#[test]
fn resolvers_only_run_when_their_languages_occur_and_the_registry_is_honoured_by_default() {
    let calls = Arc::new(AtomicUsize::new(0));
    let tsx = resolver("fake-tsx", &[FileLanguage::Tsx], "x", &calls);
    // the project has no .tsx file
    index_files_with(&project(), |o| BuildIndexOptions {
        precise: Some("auto"),
        providers: Some(vec![tsx]),
        ..o
    });
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // the default registry holds the SCIP resolvers (real tools): set them aside for this test
    let default = index_providers();
    for provider in &default {
        unregister_provider(provider.id());
    }
    let typescript = [
        FileLanguage::Typescript,
        FileLanguage::Tsx,
        FileLanguage::Javascript,
    ];
    let unused = Arc::new(AtomicUsize::new(0));
    register_provider(resolver(
        "registered",
        &typescript,
        "fake-scip@1.2.3",
        &unused,
    ));
    let auto = |o: BuildIndexOptions<'static>| BuildIndexOptions {
        precise: Some("auto"),
        ..o
    };
    let checked = std::panic::catch_unwind(|| {
        assert_eq!(
            index_providers()
                .iter()
                .map(|p| p.id().to_string())
                .collect::<Vec<_>>(),
            ["registered"]
        );
        let index = index_files_with(&project(), auto);
        assert_eq!(typescript_tool(&index), json!("fake-scip@1.2.3"));
        // registering the same id replaces it
        register_provider(resolver("registered", &typescript, "second@2", &unused));
        assert_eq!(index_providers().len(), 1);
        assert_eq!(
            typescript_tool(&index_files_with(&project(), auto)),
            json!("second@2")
        );
    });
    // `finally`
    assert!(unregister_provider("registered"));
    assert!(!unregister_provider("registered"));
    assert!(index_providers().is_empty());
    for provider in default {
        register_provider(provider);
    }
    if let Err(panic) = checked {
        std::panic::resume_unwind(panic);
    }
}
