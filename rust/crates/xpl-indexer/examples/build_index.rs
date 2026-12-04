//! Builds and writes the index of a directory, as `xpl index --precise off` does, and prints the path of the
//! index file and the time it took. For measuring `build_index` against the TypeScript CLI until the Rust CLI
//! has its `index` command.
//!
//!   cargo run --release --example build_index -- <root> [--no-cache]

use std::time::Instant;

use xpl_indexer::build::{build_index, write_index, BuildIndexOptions};

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().expect("usage: build_index <root> [--no-cache]");
    let cache = !args.any(|arg| arg == "--no-cache");
    let started = Instant::now();
    let built = build_index(BuildIndexOptions {
        precise: Some("off"),
        cache,
        ..BuildIndexOptions::new(&root)
    })
    .unwrap_or_else(|error| panic!("{}", error.message));
    let built_ms = started.elapsed().as_millis();
    let path =
        write_index(&root, &built.index, None).unwrap_or_else(|error| panic!("{}", error.message));
    eprintln!(
        "{path}: {} files, {} symbols, {} refs; built in {built_ms} ms, written in {} ms; cache {} hits, {} misses",
        built.index.files.len(),
        built.index.symbols.len(),
        built.index.refs.len(),
        started.elapsed().as_millis() - built_ms,
        built.extraction.hits,
        built.extraction.misses
    );
}
