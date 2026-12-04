//! The resolver, the HTTP pass and the resource pass against TypeScript's, on whole repositories.
//!
//! `tests/golden/seam-dump.mts` indexed each repository with the TypeScript indexer and wrote what
//! `resolveHeuristic`, `collectHttpSites`, `collectResourceSites`, `resolveRequests` and `resolveResources`
//! were given and what they answered. A test here runs the port on the same input and expects the same
//! answer: every reference, in order, with every field.
//!
//! `seam-sample.json` is in git: the seven fixtures and `tests/golden/seam-edge.tree.json` (the cases the
//! fixtures lack). The recordings of big repositories are in `tests/golden/seam-corpus/`, which git ignores:
//! `tests/golden/regenerate.sh --seam` writes `xpl.json`, `--seam-corpus name=checkout` any other.

mod common;

use std::fs;

use common::{check_seam_recording, expected, golden_dir, on_big_stack, SeamCounts};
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

#[test]
fn every_recorded_corpus_gives_what_typescript_gives() {
    let directory = golden_dir().join("seam-corpus");
    let mut files: Vec<_> = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    if files.is_empty() {
        eprintln!(
            "skipped: {} holds no recording. Run tests/golden/regenerate.sh --seam for the xpl repository, \
             or --seam-corpus name=checkout for another",
            directory.display()
        );
        return;
    }
    for file in files {
        let text = fs::read_to_string(&file).expect("a recording");
        let (_, total) = on_big_stack(move || {
            check_all(&serde_json::from_str(&text).expect("a recording is JSON"))
        });
        println!("{}: {total:?}", file.display());
    }
}
