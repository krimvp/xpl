# Rust port benchmark, December 2026

This compares the TypeScript CLI (`packages/cli/dist/xpl.mjs`, run by Node) with the Rust port under `rust/`.
xpl has no Go implementation, so a request to "measure Go against Rust" means these two.

Both were built from commit `38b0b98` and timed on 2026-12-04 by `rust/parity/bench.mjs`, the same commands on
the same repositories, taking turns run by run. That the two print and write the same things is checked
elsewhere: see [rust/parity/results/parity-2026-12-04.md](../rust/parity/results/parity-2026-12-04.md).

## Summary

- Start-up: `xpl --version` takes 3.7 ms in Rust and 135 ms in TypeScript (median of 30): 36 times
  faster. On a 12-file repository every other command is 5.0 to 20 times faster, because start-up is most
  of its time.
- Index on the four real repositories (326 to 775 files): 1.7 to 2.1 times faster cold, 1.35 to 2.2 times
  faster with a warm cache. The xpl repository gains least: 10.3 s to 5.9 s cold, 3.0 s to 2.2 s warm.
- Reading commands (`outline`, `search`, `refs`, `show`, `health`, `validate`, `lint`, `status`): 2.8 to 5.7
  times faster on the real repositories. `draft repo` is 4.1 to 5.2 times faster, and `bundle` on xpl 2.7
  times.
- No command was faster in TypeScript.
- Peak memory on the real repositories is 1.7 to 4.8 times lower in Rust for every command. The smallest gap
  is `bundle` on xpl: 197 MB in Rust, 343 MB in TypeScript.
- The Rust binary is one 29.4 MB file. The TypeScript CLI is 12.7 MB of files plus a 123.6 MB `node`.

## What moved since the first run

The first version of this report was measured at `11b9691`, on the same machine and the same corpus commits.
There Rust `draft repo` was slower than TypeScript on xpl and ken, and Rust `bundle` on xpl used more memory.
Three fixes landed since:

- Rust `draft repo` remembers, per path, whether a file is part of the product. Before, it tried some 60 glob
  patterns again for every reference and call-graph step. Rust `draft repo` went from 2,145 to 334 ms on
  xpl, 856 to 147 ms on ken, 227 to 78 ms on aigents and 412 to 132 ms on comitia. On xpl and ken it was
  0.69 and 0.89 times the speed of TypeScript; it is now 4.1 and 4.7 times faster.
- Rust `bundle` holds the index once, packed, instead of also holding an unpacked copy. On xpl its peak
  memory went from 515 to 197 MB and its time from 1,358 to 709 ms.
- Both indexers now hash each line range once and check a UTF-16 column in place, so a JSON file with
  thousands of keys on one long line no longer costs time in proportion to that line for every key. None of
  the five corpora has such a file (the longest JSON line in them is 1,589 characters, in comitia), so the
  index numbers here do not show this fix.

Every other number moved on both sides alike: the median command took 8 percent less time in TypeScript and
9 percent less in Rust than in the first run. That is the machine, not the code. Compare the two
implementations inside one run, not across runs.

## Machine and versions

| What            | Value                                                                         |
| --------------- | ----------------------------------------------------------------------------- |
| CPU             | Intel Xeon Processor @ 2.10GHz, 4 cores (`nproc` 4)                           |
| Memory          | 15.7 GB, no swap                                                              |
| OS              | Ubuntu 24.04.5 LTS, Linux 6.18.44                                             |
| Node            | v22.23.5                                                                      |
| Rust            | rustc 1.97.0 (2d8144b78 2026-07-07), release profile of `rust/Cargo.toml`     |
| Commit          | `38b0b98` for both builds (`claude/xpl-rust-migration-3h7bey`)                |
| TypeScript side | `node packages/cli/dist/xpl.mjs`, after `npm run build`                       |
| Rust side       | `rust/target/release/xpl` (`cargo build --release -p xpl-cli`), run as a copy |
| Load average    | 0.62 at the start, 1.47 at the end; the 1-minute value stayed 0.62 to 2.02    |

The machine ran nothing else while the benchmark ran: no build, no test, no other benchmark. The run started
once the 1-minute load was below 1.0. The load of about 1.5 is the benchmark itself, because the TypeScript
CLI keeps more than one core busy (see CPU time below). The Rust binary was copied out of the shared target
folder before the run, so no other build could replace it halfway.

## Method

- `node rust/parity/bench.mjs --impl ts="node …/xpl.mjs" --impl rust="…/xpl" --runs 7`, over every corpus
  the harness knows. The whole run took 20 minutes.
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
| `--version`          |   137 |    3.18 |     43.0× |       140 |        2.39 |    62 |      13 |
| `--help`             |   143 |    3.34 |     42.8× |       141 |        2.52 |    62 |      12 |
| `index, cold`        |   275 |    55.5 |     4.95× |       438 |        31.1 |   105 |      18 |
| `index, warm`        |   189 |    30.2 |     6.28× |       216 |        17.8 |    74 |      15 |
| `index, unchanged`   |   198 |    29.9 |     6.64× |       204 |        17.9 |    74 |      15 |
| `outline`            |   157 |    9.04 |     17.3× |       170 |        7.75 |    68 |      13 |
| `search <term>`      |   162 |    8.56 |     18.9× |       167 |        7.74 |    64 |      12 |
| `refs <symbol>`      |   142 |    7.95 |     17.9× |       165 |        7.20 |    64 |      13 |
| `show <symbol>`      |   158 |    7.73 |     20.4× |       161 |        6.96 |    64 |      12 |
| `health`             |   164 |    11.3 |     14.6× |       173 |        9.86 |    68 |      13 |
| `draft repo <guide>` |   189 |    13.8 |     13.7× |       216 |        12.8 |    74 |      15 |
| `validate <guide>`   |   160 |    8.39 |     19.0× |       178 |        7.21 |    70 |      13 |
| `lint <guide>`       |   264 |    47.5 |     5.56× |       276 |        44.4 |    66 |      19 |
| `status <guide>`     |   168 |    9.44 |     17.8× |       184 |        8.50 |    70 |      13 |
| `bundle <guide>`     |   325 |    57.3 |     5.68× |       336 |        56.4 |    82 |      24 |

### xpl

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        | 10284 |    5937 |     1.73× |     13222 |        5918 |   581 |     241 |
| `index, warm`        |  2994 |    2217 |     1.35× |      4554 |        2186 |   509 |     223 |
| `index, unchanged`   |  2975 |    2267 |     1.31× |      4463 |        2235 |   512 |     223 |
| `outline`            |   634 |     225 |     2.82× |       828 |         224 |   211 |      64 |
| `search <term>`      |   598 |     178 |     3.37× |       836 |         157 |   218 |      64 |
| `refs <symbol>`      |   543 |     135 |     4.02× |       698 |         136 |   203 |      64 |
| `show <symbol>`      |   539 |     138 |     3.90× |       691 |         135 |   202 |      64 |
| `health`             |  1078 |     261 |     4.13× |      1356 |         257 |   213 |      64 |
| `draft repo <guide>` |  1372 |     334 |     4.11× |      1599 |         329 |   190 |      66 |
| `validate <guide>`   |   571 |     145 |     3.94× |       719 |         144 |   190 |      65 |
| `lint <guide>`       |   703 |     208 |     3.38× |       901 |         205 |   195 |      67 |
| `status <guide>`     |   845 |     259 |     3.27× |      1167 |         252 |   191 |      65 |
| `bundle <guide>`     |  1924 |     709 |     2.71× |      2458 |         706 |   343 |     197 |

### ken

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        |  3392 |    1752 |     1.94× |      4874 |        1746 |   232 |      88 |
| `index, warm`        |  1045 |     565 |     1.85× |      1493 |         516 |   190 |      79 |
| `index, unchanged`   |  1055 |     542 |     1.95× |      1476 |         520 |   190 |      79 |
| `outline`            |   351 |    96.0 |     3.65× |       417 |        80.2 |   131 |      27 |
| `search <term>`      |   334 |    73.9 |     4.52× |       406 |        70.3 |   129 |      29 |
| `refs <symbol>`      |   318 |    55.5 |     5.73× |       349 |        52.7 |   117 |      27 |
| `show <symbol>`      |   322 |    57.6 |     5.58× |       351 |        51.1 |   117 |      27 |
| `health`             |   541 |     121 |     4.48× |       680 |         117 |   141 |      30 |
| `draft repo <guide>` |   698 |     147 |     4.73× |       850 |         142 |   137 |      29 |

### aigents

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        |  1910 |     896 |     2.13× |      2908 |         882 |   215 |      70 |
| `index, warm`        |   810 |     365 |     2.22× |      1222 |         363 |   181 |      66 |
| `index, unchanged`   |   810 |     393 |     2.06× |      1209 |         371 |   182 |      66 |
| `outline`            |   311 |    67.0 |     4.65× |       353 |        65.2 |   121 |      29 |
| `search <term>`      |   310 |    64.6 |     4.80× |       344 |        61.5 |   117 |      29 |
| `refs <symbol>`      |   278 |    51.2 |     5.43× |       304 |        50.8 |   109 |      27 |
| `show <symbol>`      |   279 |    54.8 |     5.09× |       280 |        52.4 |   109 |      28 |
| `health`             |   488 |     118 |     4.13× |       600 |         115 |   137 |      30 |
| `draft repo <guide>` |   407 |    77.9 |     5.22× |       505 |        76.6 |   133 |      30 |

### comitia

| command              | TS ms | Rust ms | TS ÷ Rust | TS CPU ms | Rust CPU ms | TS MB | Rust MB |
| -------------------- | ----: | ------: | --------: | --------: | ----------: | ----: | ------: |
| `index, cold`        |  4793 |    2670 |     1.79× |      7121 |        2633 |   317 |     133 |
| `index, warm`        |  1391 |     849 |     1.64× |      2271 |         845 |   263 |     119 |
| `index, unchanged`   |  1423 |     849 |     1.68× |      2225 |         818 |   264 |     119 |
| `outline`            |   418 |     106 |     3.94× |       518 |        99.1 |   139 |      34 |
| `search <term>`      |   369 |    84.2 |     4.39× |       438 |        79.9 |   136 |      34 |
| `refs <symbol>`      |   342 |    68.4 |     5.00× |       380 |        63.9 |   127 |      34 |
| `show <symbol>`      |   337 |    68.9 |     4.90× |       378 |        66.2 |   127 |      34 |
| `health`             |   604 |     165 |     3.66× |       754 |         161 |   148 |      34 |
| `draft repo <guide>` |   605 |     132 |     4.58× |       747 |         129 |   143 |      36 |

## Start-up and size

`xpl --version`, 30 runs each after 3 warm-ups, taking turns:

| Implementation | Median | Min    | Max    |
| -------------- | -----: | -----: | -----: |
| TypeScript     | 135 ms | 115 ms | 158 ms |
| Rust           | 3.7 ms | 3.3 ms | 4.6 ms |

Rust starts 36 times faster. The harness's own 7-run `--version` gave 137 ms and 3.2 ms (43×).

| What                                            |       Bytes | Note                                  |
| ----------------------------------------------- | ----------: | ------------------------------------- |
| Rust `target/release/xpl`                       |  29,350,448 | grammars and the viewer page built in |
| the same after `strip`                          |  29,350,440 | the release profile already strips    |
| the same, `gzip -9`                             |   9,114,835 |                                       |
| TypeScript `packages/cli/dist`                  |  12,724,763 | the three rows below, and `skill/`    |
| of which `wasm/` (12 tree-sitter grammars)      |   8,647,223 |                                       |
| of which `xpl.mjs`                              |   1,892,910 |                                       |
| of which `viewer.html`                          |   1,723,774 |                                       |
| the same folder, `tar` and `gzip -9`            |   2,101,753 |                                       |
| `node` v22.23.5, which the TypeScript CLI needs | 123,557,432 |                                       |

The Rust binary links only `libc` and `libgcc_s`.

## What this means

**Where Rust wins most.** Short commands. Node takes about 135 ms to start and load `xpl.mjs`, Rust about 4
ms. On the fixture, where a command does little else, that makes every command 5.0 to 43 times faster. On
the real repositories the reading commands are 2.8 to 5.7 times faster: they parse the index (21.6 MB on
xpl) and look things up. The Rust side takes 17 to 35 percent of the time and 21 to 35 percent of the
memory. The largest gains there are `refs` on ken (318 to 55.5 ms, 5.73×) and `show` on ken (322 to 57.6
ms, 5.58×). `draft repo` now sits in the same band, 4.1 to 5.2 times faster.

**Where the gap is small, and why.** Indexing gains least: 1.31× to 2.22× on the real repositories, and
least of all on xpl with a cache (unchanged 2,975 to 2,267 ms, warm 2,994 to 2,217 ms). Measured on the
xpl corpus with `index --verbose`, one run each:

| Phase (xpl corpus)                     | TS cold | Rust cold | TS warm | Rust warm |
| -------------------------------------- | ------: | --------: | ------: | --------: |
| extraction (tree-sitter, or the cache) |   7,852 |     3,985 |     523 |       223 |
| heuristic resolution                   |     918 |       566 |     821 |       614 |
| everything else                        |   1,650 |     1,494 |   1,661 |     1,447 |
| total wall time                        |  10,420 |     6,045 |   3,005 |     2,284 |

"Everything else" is the total less the two phases that `--verbose` times. Times are in milliseconds.

- Cold, most of the time is extraction: tree-sitter parsing and tagging. Both sides pin the same tree-sitter
  runtime (0.27.0) and grammar versions, as WebAssembly in Node and as native code in Rust. Extraction is
  2.0 times faster in Rust, and it sets the cold ratio.
- Warm, the extraction cache leaves little to parse, and the part `--verbose` does not time, about 1.5 s on
  xpl, is almost as slow in Rust as in TypeScript. It is not git: the four git commands the Rust index runs
  (found with `strace`) take about 12 ms together when timed on their own. It is not the disk either: the
  cache is 40 MB in 642 files, read from the page cache. Where the rest goes was not profiled. It is the
  next place to look.
- The Rust index runs on one core: its CPU time is at most its wall time. The TypeScript CLI's CPU time is
  29 to 63 percent above its wall time, although neither indexes in parallel (no worker threads in
  `packages/*/src`, no threads in the Rust indexer). The extra TypeScript CPU is most likely V8's garbage
  collector and compiler threads; that is inferred, not measured. Parsing files on more than one core is
  open to the Rust side and not done.
- `unchanged` costs about the same as `warm` in both: a present index saves neither any time.

**Where TypeScript is closest.** No command was faster in TypeScript in this run, and none used less memory.
The closest times are the cached index runs on xpl (1.31× and 1.35×). The closest memory is `bundle` on
xpl: 197 MB in Rust against 343 MB in TypeScript (1.74×), where the other commands on the real repositories
use 2.2 to 4.8 times less memory in Rust.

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
