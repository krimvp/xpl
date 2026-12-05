//! The resolver, the HTTP pass and the resource pass against TypeScript's, on whole repositories.
//!
//! The TypeScript recorder indexed each repository with the TypeScript indexer and wrote what
//! `resolveHeuristic`, `collectHttpSites`, `collectResourceSites`, `resolveRequests` and `resolveResources`
//! were given and what they answered. A test here runs the port on the same input and expects the same
//! answer: every reference, in order, with every field.
//!
//! `seam-sample.json` is in git: the seven fixtures and `tests/golden/seam-edge.tree.json` (the cases the
//! fixtures lack).

mod common;

use common::{check_seam_recording, expected, on_big_stack, SeamCounts};
use serde_json::Value;

fn check_all(recordings: &Value) -> (usize, SeamCounts) {
    let mut total = SeamCounts::default();
    let recordings = recordings.as_object().expect("recordings by name");
    for (name, recording) in recordings {
        let counts = check_seam_recording(name, recording);
        println!("{name}: equal to TypeScript on {counts:?}");
        total += counts;
    }
    (recordings.len(), total)
}

#[test]
fn the_fixtures_and_the_edge_repository_give_what_typescript_gives() {
    let (repositories, total) = on_big_stack(|| check_all(&expected("seam-sample.json")));
    println!("{repositories} repositories: {total:?}");
    assert_eq!(repositories, 8);
    // the edge repository alone has more: a recording that lost its content must not pass
    assert!(total.resolver_refs > 1000 && total.http_sites > 50 && total.resource_sites > 20);
}
