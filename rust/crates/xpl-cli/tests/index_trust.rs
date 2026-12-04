//! Port of `packages/cli/test/index-trust.test.ts`.
//!
//! The per-language line of `xpl index` is the trust level of every reference the skill will use, so it says
//! exactly how much of a language the precise tool described. index.test.ts checks the line itself.
//!
//! `describeRefs` lives in `commands/build-index.ts`, whose port holds only the command's spec so far. Both
//! tests wait for it. When it exists, delete the function below and import the real one.

use serde_json::{json, Value};

/// Stands where `xpl_cli::commands::build_index::describe_refs` will be: it takes a language summary.
fn describe_refs(summary: Value) -> String {
    unimplemented!("describe_refs is not ported: {summary}")
}

#[test]
#[ignore = "needs xpl index (describe_refs of commands/build_index.rs)"]
fn is_the_refs_kind_plus_the_tool_when_precise() {
    assert_eq!(
        describe_refs(json!({ "files": 3, "symbols": 1, "refs": "none" })),
        "none"
    );
    assert_eq!(
        describe_refs(json!({ "files": 3, "symbols": 1, "refs": "heuristic" })),
        "heuristic"
    );
    assert_eq!(
        describe_refs(
            json!({ "files": 8, "symbols": 1, "refs": "precise", "tool": "scip-go@v0.2.7" })
        ),
        "precise (scip-go@v0.2.7)"
    );
    assert_eq!(
        describe_refs(json!({ "files": 8, "symbols": 1, "refs": "precise" })),
        "precise"
    );
}

#[test]
#[ignore = "needs xpl index (describe_refs of commands/build_index.rs)"]
fn says_how_many_files_the_precise_tool_described_when_it_left_some_to_the_heuristic_resolver() {
    assert_eq!(
        describe_refs(json!({
            "files": 82,
            "symbols": 1,
            "refs": "precise",
            "tool": "scip-python@0.6.6",
            "heuristicFiles": 18,
        })),
        "precise 64/82 (scip-python@0.6.6), 18 heuristic"
    );
    // none left over: the plain line
    assert_eq!(
        describe_refs(
            json!({ "files": 8, "symbols": 1, "refs": "precise", "tool": "t@1", "heuristicFiles": 0 })
        ),
        "precise (t@1)"
    );
    // the tool described nothing of it (build constraints excluded every file)
    assert_eq!(
        describe_refs(
            json!({ "files": 5, "symbols": 1, "refs": "precise", "tool": "t@1", "heuristicFiles": 5 })
        ),
        "precise 0/5 (t@1), 5 heuristic"
    );
    assert_eq!(
        describe_refs(
            json!({ "files": 5, "symbols": 1, "refs": "precise", "tool": "t@1", "heuristicFiles": 9 })
        ),
        "precise 0/5 (t@1), 9 heuristic"
    );
}
