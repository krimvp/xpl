//! The constants of `constants.rs`, `ids.rs`, `analysis.rs` and `index_pack.rs` against TypeScript's
//! values (`tests/golden/cases.json`). TypeScript has no test file for `constants.ts`.

mod common;

use serde_json::{json, Value};
use xpl_core::{
    DEFAULT_EDGE_KINDS, DERIVED_EDGE_KINDS, EDGE_KINDS, EXCLUSION_REASONS, EXPLAINER_SCHEMA,
    HEURISTIC_REFS_LIMIT, INDEX_PACKING, INDEX_SCHEMA, NODE_ROLES, OUTSIDE_ROLES,
    RELATIONSHIP_CAPABILITIES, REPO_ID, RESERVED_PREFIXES, STRUCTURE_CAPABILITIES, TEST_FILE_GLOBS,
};

#[test]
fn every_constant_has_the_value_typescript_has() {
    let ours: Vec<(&str, Value)> = vec![
        ("INDEX_SCHEMA", json!(INDEX_SCHEMA)),
        ("EXCLUSION_REASONS", json!(EXCLUSION_REASONS)),
        ("EXPLAINER_SCHEMA", json!(EXPLAINER_SCHEMA)),
        ("DEFAULT_EDGE_KINDS", json!(DEFAULT_EDGE_KINDS)),
        ("TEST_FILE_GLOBS", json!(TEST_FILE_GLOBS)),
        ("NODE_ROLES", json!(NODE_ROLES)),
        ("OUTSIDE_ROLES", json!(OUTSIDE_ROLES)),
        ("REPO_ID", json!(REPO_ID)),
        ("DERIVED_EDGE_KINDS", json!(DERIVED_EDGE_KINDS)),
        ("EDGE_KINDS", json!(EDGE_KINDS)),
        ("RESERVED_PREFIXES", json!(RESERVED_PREFIXES)),
        (
            "RELATIONSHIP_CAPABILITIES",
            json!(RELATIONSHIP_CAPABILITIES),
        ),
        ("HEURISTIC_REFS_LIMIT", json!(HEURISTIC_REFS_LIMIT)),
        ("STRUCTURE_CAPABILITIES", json!(STRUCTURE_CAPABILITIES)),
        ("INDEX_PACKING", json!(INDEX_PACKING)),
    ];
    let cases = common::cases("constants");
    let theirs = cases["constants"].as_array().expect("constants");
    assert_eq!(ours.len(), theirs.len());
    for ((name, value), case) in ours.iter().zip(theirs) {
        assert_eq!(*name, case[0]);
        assert_eq!(*value, case[1], "{name}");
    }
}
