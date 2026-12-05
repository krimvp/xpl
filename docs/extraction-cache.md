# File-local extraction reuse

`xpl index` caches tree-sitter language-pack facts and Rust tags before provider normalization and merging.
It discovers and reads sources, hashes anchors, rebuilds the whole reference graph, resolves resource paths
and runs semantic providers on every build. `xpl index --no-cache` reads and writes no cached facts.
The [architecture contract](ARCHITECTURE.md#3-indexer-xpl-indexer) documents the key and revision rules. The
code is `rust/crates/xpl-indexer/src/extraction_cache.rs`.

Cache entries live in `.explainer/cache/extraction-v1/`, excluded from discovery and snapshot identity.
Before lookup and persistence, device/inode identities of `.explainer`, `cache` and `extraction-v1` are
checked against repository directories, including empty and ignored directories that could change Git's
clean-tree decision. Symlinks, bind mounts and other aliases into that census bypass reads and writes;
`extraction.enabled` is false and `extraction.bypassReason` explains the match. Inspection failures also
bypass reuse. Source at the target stays discoverable; isolated external targets remain usable. No option
or environment variable redirects the cache directory; an indexed root may itself be a symlink.
Old entries remain until that directory is removed. Each entry stores the full source/key input and plain
JSON facts, with an input/payload checksum. Address collisions cannot reuse a different stored input.
Syntax errors and pack warnings from successful extraction are replayed; extraction failures are retried.
Unwritable, missing, corrupt or interrupted entries cannot change the checked index.

The first build includes cache writes. A hit skips parsing, extraction and resource-site collection;
it still regenerates checked declarations, IDs, hashes, parents and reports. Project configuration is
consumed fresh during heuristic resolution and semantic work. For example, changing a `tsconfig` alias or
re-export can change an unchanged caller's target even when its file-local facts hit the cache.
Watched input capture also uses this cache while it records configuration reads. On a one-file edit, capture
extracts the changed file and the following snapshot build reuses it. Both passes still resolve references;
semantic tools run in the snapshot build according to the selected precise mode.
The default pipeline retains full resolution. The [off-default #17 experiment](assessment-2026-10-04-semantic-invalidation.md)
records the decision on dependency-aware semantic reuse; it does not change `xpl index`.

The key binds exact source (including BOM and line endings), path/language, provider/profile version,
configuration, indexer version, extraction revision, and the names and versions of the `tree-sitter` runtime
crate and the grammar crate. The grammars are compiled into the binary, so a new grammar is a new crate
version and a new key. Increase `EXTRACTION_REVISION` in `extraction_cache.rs` when extraction, resource
collection, tag labels or diagnostics change without a provider version change. Increase `CACHE_FORMAT` and
the directory version for an incompatible serialization change. A new configuration-consuming extractor must
put the consumed content in its profile configuration key. Existing project-wide options do not affect
file-local extraction. The TypeScript indexer, removed after `b1e33af`, wrote entries with the format
`xpl-extraction@1` into the same directory; their input never matches, so they are never read and never
removed.

## Repeat the comparison and benchmark

The equivalence check is a test of the indexer. It builds this repository, and the root named by
`XPL_CACHE_EQUIVALENCE_ROOT` when it is set, three ways: clean (no cache), cold and warm. It asserts that the
whole index and the warnings are equal, including symbols, references, source hashes, capabilities,
diagnostics, provider provenance, resources and snapshot identity. No index field is left out.

```sh
mkdir -p /tmp/xpl-cache-benchmark
curl -L --fail https://codeload.github.com/vitest-dev/vitest/tar.gz/c666d149a4516761bae92ca56ce1336d2fd352c3 \
  -o /tmp/xpl-cache-benchmark/vitest.tar.gz
tar -xzf /tmp/xpl-cache-benchmark/vitest.tar.gz -C /tmp/xpl-cache-benchmark
cd rust
XPL_CACHE_EQUIVALENCE_ROOT=/tmp/xpl-cache-benchmark/vitest-c666d149a4516761bae92ca56ce1336d2fd352c3 \
  cargo test --release -p xpl-indexer --test extraction_cache the_whole_cached_index_and_warnings_match_a_clean_build
```

For timings, run `xpl index --precise off --verbose` in a copy of the repository: with `--no-cache` (clean),
after `rm -rf .explainer/cache` (cold), and once more (warm). The `Extraction` line gives hits, misses and the
extraction wall time; the `Fresh work` line gives heuristic resolution and semantic provider time. For wall
time and peak memory of the whole command, use `/usr/bin/time -v`, or `rust/parity/bench.mjs` to compare
two builds.

## Measurements

These measurements were taken with the TypeScript indexer, before the Rust CLI replaced it, and predate the
directory-identity census. They are a record; rerun the commands above for current timings.

Measured on Linux x64 with Node v22.23.1, with a benchmark script removed with the TypeScript indexer, three
separate-process rounds per repository. The larger input is [Vitest
v3.2.4](https://github.com/vitest-dev/vitest/tree/c666d149a4516761bae92ca56ce1336d2fd352c3), a source archive
pinned to `c666d149a4516761bae92ca56ce1336d2fd352c3`. xpl is the working implementation branch for #16 before
these measurement numbers were recorded (snapshot `wt-07ac45fed7`). Each cold and warm build matched its whole
clean index and warnings.

| Repository | Build | Wall s | User/system CPU s | Peak RSS MiB | Extraction s | Cache MiB logical/allocated |
|---|---|---:|---:|---:|---:|---:|
| xpl #16 working branch | clean | 3.222 | 4.041 / 0.260 | 339.4 | 2.209 | — |
| xpl #16 working branch | cold | 3.770 | 4.425 / 0.377 | 346.5 | 2.798 | 23.73 / 24.58 |
| xpl #16 working branch | warm | 1.244 | 1.547 / 0.253 | 276.9 | 0.269 | 23.73 / 24.58 |
| Vitest v3.2.4 | clean | 3.113 | 3.638 / 0.426 | 294.0 | 1.600 | — |
| Vitest v3.2.4 | cold | 4.411 | 4.288 / 0.995 | 292.0 | 2.899 | 20.63 / 24.36 |
| Vitest v3.2.4 | warm | 1.964 | 1.993 / 0.559 | 272.7 | 0.453 | 20.63 / 24.36 |

The xpl input has 528 files, 11,893 symbols and 41,310 references; 437 files have reusable extraction.
Vitest has 2,241 files, 13,047 symbols and 36,443 references; 1,985 files have reusable extraction.
Warm builds have zero misses and no failed cache writes. Vitest has one aggregate syntax-error warning;
that warning and every capability/diagnostic field are identical to the clean build. Values are medians;
the CPU model is Intel(R) Core(TM) i9-14900K.

These are bounded measurements, not a universal speed claim. Cold writes add overhead, and many small
files cost filesystem operations. Files without a language-pack or tags extractor count as neither hits
nor misses. A fully warm cache still performs repository-wide resolution. Semantic work is verified to
run again by the provider-boundary test; real SCIP tool costs are outside this benchmark.

## Watched one-file edit, 2026-10-08

Measured with the TypeScript indexer on macOS arm64 with Node v22.22.3. The inputs were local `git archive
HEAD` copies of xpl at `3db32ace` and Goaly at `9ac6918`, without `.git` or dependencies. Each copy had a
fully warm extraction cache. One comment was appended to `packages/indexer/src/build.ts` (xpl) or
`src/orchestrator/step.ts` (Goaly), then `captureIndexInputs({root})` and `buildIndex({root, snapshot,
precise: "off"})` ran in a new process. Three paired trials used separate copies of the same pre-edit cache.
Wall time covers those two calls, not startup; the table gives medians. The previous capture pass used `cache:
false`; the new pass uses the default cache.

Before the edit trials, the benchmark script of that time measured one separate-process
round of ordinary `buildIndex` on each archive. The two repositories ran concurrently, so those wall times
include possible CPU contention. Cold removes the extraction entries; clean sets `cache: false`; warm reuses
every eligible entry. Each cold and warm index and warning list matched its clean build byte for byte.

| Repository | Clean / cold / warm wall | Warm extraction | Warm heuristic / semantic |
|---|---:|---:|---:|
| xpl | 6.10 / 7.35 / 2.02 s | 558 hits, 0 misses; 0.42 s | 0.43 / 0 s |
| Goaly | 2.79 / 3.21 / 0.97 s | 419 hits, 0 misses; 0.23 s | 0.21 / 0 s |

| Repository | Files / symbols / refs | Capture before → after | Capture + build before → after | Snapshot-build extraction after |
|---|---:|---:|---:|---:|
| xpl | 661 / 12,706 / 53,331 | 6.05 → 2.21 s | 7.99 → 3.97 s | 558 hits, 0 misses |
| Goaly | 464 / 7,020 / 22,312 | 2.74 → 1.15 s | 3.61 → 1.92 s | 419 hits, 0 misses |

The previous snapshot build had one miss for the edited file (557/1 on xpl, 418/1 on Goaly). Commit IDs and
warning lists matched across each before/after pair. The indexer regression also compares the entire edited
index against a cache-free build, including references, trust labels and commit identity. A normal `xpl index`
does not call watched input capture, so these measurements do not claim a faster manual command. Cold cache
writes, semantic tools, process startup and OS filesystem cache effects are outside this comparison.
