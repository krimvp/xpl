# Rust port benchmark, December 2026

This compares the TypeScript CLI (`packages/cli/dist/xpl.mjs`, run by Node) with the Rust port under `rust/`.
xpl has no Go implementation, so a request to "measure Go against Rust" means these two.

Both were built from commit `11b9691` and timed on 2026-12-04 by `rust/parity/bench.mjs`, the same commands on
the same repositories, taking turns run by run. That the two print and write the same things is checked
elsewhere: see [rust/parity/results/parity-2026-12-04.md](../rust/parity/results/parity-2026-12-04.md).

## Summary

- Start-up: `xpl --version` takes 3.9 ms in Rust and 141 ms in TypeScript (median of 30): 36 times
  faster. On a 12-file repository every other command is 5.5 to 20 times faster, because start-up is most
  of its time.
- Index on the four real repositories (326 to 775 files): 1.7 to 2.1 times faster cold, 1.4 to 2.2 times
  faster with a warm cache. The xpl repository gains least: 11.6 s to 6.6 s cold, 3.2 s to 2.3 s warm.
- Reading commands (`outline`, `search`, `refs`, `show`, `health`, `validate`, `lint`, `status`): 2.8 to 6.2
  times faster on the real repositories.
- `draft repo` is slower in Rust on two repositories: 1,489 ms against 2,145 ms on xpl (0.69×) and 766 ms
  against 856 ms on ken (0.89×). It is faster on the other three.
- Peak memory on the real repositories is 2.3 to 4.7 times lower in Rust for every command but one: `bundle`
  on xpl peaks at 515 MB in Rust and 348 MB in TypeScript.
- The Rust binary is one 29.4 MB file. The TypeScript CLI is 12.7 MB of files plus a 123.6 MB `node`.

## Machine and versions

| What            | Value                                                                       |
| --------------- | --------------------------------------------------------------------------- |
| CPU             | Intel Xeon Processor @ 2.10GHz, 4 cores (`nproc` 4)                         |
| Memory          | 15.7 GB, no swap                                                            |
| OS              | Ubuntu 24.04.5 LTS, Linux 6.18.44                                           |
| Node            | v22.23.5                                                                    |
| Rust            | rustc 1.97.0 (2d8144b78 2026-07-07), release profile of `rust/Cargo.toml`   |
| Commit          | `11b9691` for both builds (`claude/xpl-rust-migration-3h7bey`)              |
| TypeScript side | `node packages/cli/dist/xpl.mjs`, after `npm run build`                     |
| Rust side       | `rust/target/release/xpl` (`cargo build --release -p xpl-cli`), run as a copy |
| Load average    | 0.87 at the start, 1.39 at the end; the 1-minute value stayed 0.88 to 1.87  |

The machine ran nothing else while the benchmark ran: no build, no test, no other benchmark. The load of about
1.5 is the benchmark itself, because the TypeScript CLI keeps more than one core busy (see CPU time below).
The Rust binary was copied out of the shared target folder before the run, so no other build could replace
it halfway.

## Method

- `node rust/parity/bench.mjs --impl ts="node …/xpl.mjs" --impl rust="…/xpl" --runs 7`, over every corpus
  the harness knows. The whole run took 23 minutes.
- Each implementation works in its own copy of each corpus, with its own `HOME` and `TMPDIR`, a `PATH` of
  `node`, `git` and `sh`, and output thrown away.
- Each command runs once to warm up, then 7 times. The two implementations take turns, run by run, so a
  busy moment on the machine hits both. Every run must end with exit code 0; none failed.
- Wall time is `process.hrtime.bigint()` around `spawnSync`. The tables give the median of the 7 runs.
- CPU time (user plus system) and peak resident memory come from a second run of the same command under a
  python3 wrapper that reads them with `wait4`, because `/usr/bin/time` is not installed. The wrapper never
  adds to the wall time. The tables give the median of those 7 runs. The wrapper itself accounts for 12.5
  MB, so a peak of 12 or 13 MB means "at most that".
- The index runs use `--precise off`, so no SCIP tool runs. Three states: cold (no cache, no index), warm
  (the extraction cache from an earlier run, no index) and unchanged (cache and index both there).
- `refs` and `show` ask for the function with the most callers, `search` for its name. `validate`, `lint`,
  `status` and `bundle` need a complete guide, which only the fixture (`demo`) and xpl (its own guide) have.
  `draft repo` on ken, aigents and comitia reads an empty guide made with `xpl new bench`.
- Start-up was measured on its own afterwards: `xpl --version` 30 times each, taking turns, after 3 warm-ups.

## Corpora

| Corpus  | Source                                 | Files | Symbols |   Refs |
| ------- | -------------------------------------- | ----: | ------: | -----: |
| ts      | `fixtures/ts-jobrunner`                |    12 |     160 |    297 |
| xpl     | this repository at `569f0b9` (pinned)  |   775 |  15,291 | 64,492 |
| ken     | ken at `41d6a10`, TypeScript           |   536 |   6,273 | 20,292 |
| aigents | aigents at `c926b92`, TypeScript       |   326 |  10,125 |  8,770 |
| comitia | comitia at `6c6119b`, Go               |   538 |   6,912 | 34,106 |

The symbols that `refs` and `show` ask for, with their callers: `src/config.ts#loadConfig.num` (7) on ts,
`packages/cli/test/helpers.ts#xpl` (677) on xpl, `src/page/views/format.js#esc` (396) on ken,
`test/fixtures/faux.ts#reply` (169) on aigents, `internal/sqlstore/store.go#SQLiteStore.Close` (315) on
comitia.

The xpl index file is 21.6 MB. Every reading command on xpl loads it first.

## Results

Times are medians in milliseconds. TS ÷ Rust above 1 means Rust is faster; below 1 means it is slower. CPU is
user plus system time. MB is peak resident memory.

### ts (the 12-file fixture)

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `--version`          |   151 |    3.59 |     42.0× |       146 |        2.55 |    62 |      12 |
| `--help`             |   142 |    3.73 |     38.0× |       151 |        2.58 |    62 |      12 |
| `index, cold`        |   309 |    55.9 |     5.53× |       506 |        38.2 |   106 |      17 |
| `index, warm`        |   267 |    30.7 |     8.69× |       276 |        21.9 |    74 |      15 |
| `index, unchanged`   |   233 |    30.4 |     7.65× |       242 |        21.8 |    74 |      15 |
| `outline`            |   198 |    10.2 |     19.5× |       188 |        8.82 |    68 |      13 |
| `search <term>`      |   178 |    9.08 |     19.6× |       183 |        8.09 |    67 |      12 |
| `refs <symbol>`      |   154 |    9.42 |     16.4× |       205 |        7.89 |    64 |      12 |
| `show <symbol>`      |   177 |    9.47 |     18.7× |       192 |        7.97 |    64 |      12 |
| `health`             |   192 |    11.6 |     16.6× |       178 |        11.0 |    68 |      13 |
| `draft repo <guide>` |   208 |    17.6 |     11.8× |       220 |        17.1 |    74 |      15 |
| `validate <guide>`   |   165 |    9.56 |     17.3× |       195 |        8.17 |    69 |      13 |
| `lint <guide>`       |   293 |    49.1 |     5.96× |       309 |        55.2 |    66 |      18 |
| `status <guide>`     |   185 |    11.0 |     16.8× |       248 |        10.2 |    70 |      13 |
| `bundle <guide>`     |   389 |    65.0 |     5.98× |       406 |        73.1 |    82 |      25 |

### xpl

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        | 11584 |    6639 |     1.74× |     15011 |        6523 |   591 |     241 |
| `index, warm`        |  3192 |    2323 |     1.37× |      4917 |        2351 |   518 |     223 |
| `index, unchanged`   |  3403 |    2358 |     1.44× |      4942 |        2407 |   521 |     223 |
| `outline`            |   704 |     256 |     2.75× |       931 |         246 |   212 |      64 |
| `search <term>`      |   641 |     187 |     3.42× |       912 |         173 |   218 |      64 |
| `refs <symbol>`      |   573 |     148 |     3.87× |       727 |         143 |   202 |      64 |
| `show <symbol>`      |   560 |     143 |     3.93× |       733 |         141 |   202 |      64 |
| `health`             |  1162 |     301 |     3.86× |      1451 |         289 |   214 |      64 |
| `draft repo <guide>` |  1489 |    2145 |     0.69× |      1769 |        2051 |   190 |      67 |
| `validate <guide>`   |   588 |     161 |     3.65× |       876 |         148 |   190 |      66 |
| `lint <guide>`       |   730 |     233 |     3.13× |       974 |         220 |   195 |      68 |
| `status <guide>`     |   913 |     282 |     3.24× |      1280 |         275 |   201 |      66 |
| `bundle <guide>`     |  2139 |    1358 |     1.58× |      2814 |        1333 |   348 |     515 |

### ken

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        |  3717 |    1805 |     2.06× |      5050 |        1826 |   238 |      88 |
| `index, warm`        |  1127 |     570 |     1.98× |      1666 |         550 |   191 |      82 |
| `index, unchanged`   |  1136 |     595 |     1.91× |      1668 |         560 |   189 |      82 |
| `outline`            |   348 |     103 |     3.39× |       443 |        82.4 |   131 |      28 |
| `search <term>`      |   390 |    80.6 |     4.84× |       435 |        89.4 |   129 |      29 |
| `refs <symbol>`      |   320 |    56.6 |     5.66× |       375 |        54.4 |   116 |      27 |
| `show <symbol>`      |   336 |    54.5 |     6.17× |       360 |        53.5 |   117 |      27 |
| `health`             |   586 |     128 |     4.56× |       783 |         137 |   141 |      30 |
| `draft repo <guide>` |   766 |     856 |     0.89× |       894 |         801 |   136 |      29 |

### aigents

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        |  2126 |    1051 |     2.02× |      3269 |         953 |   210 |      73 |
| `index, warm`        |   909 |     418 |     2.17× |      1355 |         449 |   183 |      65 |
| `index, unchanged`   |   951 |     446 |     2.13× |      1311 |         434 |   182 |      65 |
| `outline`            |   340 |    73.4 |     4.63× |       399 |        78.5 |   120 |      28 |
| `search <term>`      |   337 |    70.8 |     4.75× |       376 |        66.2 |   117 |      29 |
| `refs <symbol>`      |   295 |    55.7 |     5.30× |       341 |        57.6 |   109 |      27 |
| `show <symbol>`      |   295 |    57.5 |     5.13× |       352 |        56.8 |   109 |      28 |
| `health`             |   552 |     136 |     4.06× |       669 |         123 |   137 |      30 |
| `draft repo <guide>` |   426 |     227 |     1.87× |       532 |         205 |   132 |      30 |

### comitia

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        |  5442 |    2739 |     1.99× |      7589 |        2657 |   318 |     134 |
| `index, warm`        |  1512 |     980 |     1.54× |      2396 |         878 |   263 |     116 |
| `index, unchanged`   |  1511 |     901 |     1.68× |      2403 |         859 |   264 |     116 |
| `outline`            |   415 |     118 |     3.51× |       522 |         118 |   137 |      35 |
| `search <term>`      |   393 |    81.2 |     4.84× |       455 |        80.8 |   136 |      35 |
| `refs <symbol>`      |   385 |    75.0 |     5.13× |       436 |        69.5 |   127 |      34 |
| `show <symbol>`      |   364 |    73.2 |     4.98× |       409 |        64.7 |   126 |      34 |
| `health`             |   615 |     169 |     3.64× |       773 |         161 |   148 |      35 |
| `draft repo <guide>` |   614 |     412 |     1.49× |       789 |         406 |   143 |      35 |

## Start-up and size

`xpl --version`, 30 runs each after 3 warm-ups, taking turns:

| Implementation | Median | Min    | Max    |
| -------------- | -----: | -----: | -----: |
| TypeScript     | 141 ms | 110 ms | 186 ms |
| Rust           | 3.9 ms | 3.1 ms | 5.3 ms |

Rust starts 36 times faster. The harness's own 7-run `--version` gave 151 ms and 3.6 ms (42×).

| What                                            |       Bytes | Note                                  |
| ----------------------------------------------- | ----------: | ------------------------------------- |
| Rust `target/release/xpl`                       |  29,390,064 | grammars and the viewer page built in |
| the same after `strip`                          |  29,390,056 | the release profile already strips    |
| the same, `gzip -9`                             |   9,147,709 |                                       |
| TypeScript `packages/cli/dist`                  |  12,724,067 | the three rows below, and `skill/`    |
| of which `wasm/` (12 tree-sitter grammars)      |   8,647,223 |                                       |
| of which `xpl.mjs`                              |   1,892,214 |                                       |
| of which `viewer.html`                          |   1,723,774 |                                       |
| the same folder, `tar` and `gzip -9`            |   2,101,531 |                                       |
| `node` v22.23.5, which the TypeScript CLI needs | 123,557,432 |                                       |

The Rust binary links only `libc` and `libgcc_s`.

## What this means

**Where Rust wins most.** Short commands. Node takes about 140 ms to start and load `xpl.mjs`, Rust about 4
ms. On the fixture, where a command does little else, that makes every command 5.5 to 42 times faster. On
the real repositories the reading commands are 2.8 to 6.2 times faster: they parse the index (21.6 MB on
xpl) and look things up. The Rust side takes 16 to 36 percent of the time and 21 to 35 percent of the
memory. The largest gains there are `show` on ken (336 to 54.5 ms, 6.17×) and `refs` on ken (320 to 56.6
ms, 5.66×).

**Where the gap is small, and why.** Indexing gains least: 1.37× to 2.17× on the real repositories, and
least of all on xpl warm (3,192 to 2,323 ms). Measured on the xpl corpus with `index --verbose`, one run
each:

| Phase (xpl corpus)                     | TS cold | Rust cold | TS warm | Rust warm |
| -------------------------------------- | ------: | --------: | ------: | --------: |
| extraction (tree-sitter, or the cache) |   8,187 |     4,032 |     662 |       214 |
| heuristic resolution                   |     872 |       613 |     777 |       564 |
| everything else                        |   1,722 |     1,561 |   1,782 |     1,545 |
| total wall time                        |  10,781 |     6,206 |   3,221 |     2,323 |

"Everything else" is the total less the two phases that `--verbose` times. Times are in milliseconds.

- Cold, most of the time is extraction: tree-sitter parsing and tagging. Both sides pin the same tree-sitter
  runtime (0.27.0) and grammar versions, as WebAssembly in Node and as native code in Rust. Extraction is
  2.0 times faster in Rust, and it sets the cold ratio.
- Warm, the extraction cache leaves little to parse, and the part `--verbose` does not time, about 1.5 s on
  xpl, is almost as slow in Rust as in TypeScript. It is not git: the four git commands the Rust index runs
  (found with `strace`) take 15 to 20 ms together. It is not the disk either: the cache is 40 MB in 642
  files, read from the page cache. Where the rest goes was not profiled. It is the next place to look.
- The Rust index runs on one core: its CPU time equals its wall time. The TypeScript CLI's CPU time is 30
  to 60 percent above its wall time, although neither indexes in parallel (no worker threads in
  `packages/*/src`, no threads in the Rust indexer). The extra TypeScript CPU is most likely V8's garbage
  collector and compiler threads; that is inferred, not measured. Parsing files on more than one core is
  open to the Rust side and not done.
- `unchanged` costs about the same as `warm` in both: a present index saves neither any time.

**Where TypeScript was faster.**

- `draft repo` on xpl: 1,489 ms against 2,145 ms (0.69×). The fastest Rust run (2,037 ms) is slower than
  the slowest TypeScript run of the 7. Rust CPU time is 2,051 ms against 1,769 ms, so Rust does more work
  in the process, not more waiting.
- `draft repo` on ken: 766 ms against 856 ms (0.89×). The fastest Rust run (818 ms) is slower than the
  TypeScript median.
- `draft repo` is 1.49× to 1.87× faster in Rust on comitia and aigents, against 3× to 6× for the other
  reading commands there, so it lags everywhere. Rust spends more CPU time on it than TypeScript does, so
  the cause is most likely in the port's code, not in waiting on git or the disk; that is inferred, not
  profiled.
- Memory: `bundle` on xpl peaks at 515 MB in Rust against 348 MB in TypeScript, the one command where Rust
  uses more. It is still 1.58 times faster.

These numbers hold for this machine, these repository commits and `--precise off`. They do not cover the
SCIP tools of `--precise auto`, which are separate programs, the same for both CLIs, nor `view`, `live` and
the other server commands.

## How to run it again

```sh
npm run build
(cd rust && XPL_BUILD_VIEWER_HTML=../packages/viewer/dist/index.html cargo build --release -p xpl-cli)
node rust/parity/bench.mjs --impl ts="node $PWD/packages/cli/dist/xpl.mjs" \
  --impl rust="$PWD/rust/target/release/xpl" --runs 7 --out /tmp/bench.md --json /tmp/bench.json
```

ken, aigents and comitia are read from `/home/user/<name>` and skipped when they are not there. Compare two
implementations inside one run, never against an older report: those repositories move.
