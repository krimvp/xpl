# xpl benchmark

**Provisional baseline: the machine has 4 cores and was shared with other builds while this ran. Measure again on a quiet machine before you quote a number.**

- Date: 2026-12-03T23:40:48.117Z
- Machine: Intel(R) Xeon(R) Processor @ 2.10GHz, 4 cores, 15.7 GB memory; load average at the start 3.4, 3.41, 2.83
- OS: Ubuntu 24.04.5 LTS, Linux 6.18.44-fc-v1157
- Node v22.23.5; rustc: rustc 1.97.0 (2d8144b78 2026-07-07); xpl commit 9302b32 with uncommitted changes
- Implementation `ts`: `node /home/user/xpl/packages/cli/dist/xpl.mjs`
- 5 timed runs after 1 warm-up. Wall time: `process.hrtime.bigint()` around `spawnSync`, output discarded.
- CPU (user + system) and peak memory: wait4 from a python3 wrapper (the numbers `time -v` prints; /usr/bin/time is not installed), in a second run of the same command. The wrapper itself accounts for 12.2 MB: read a peak near that as "at most".
- Times are in milliseconds, memory in MB. sd is the sample standard deviation.

## Corpora

| corpus  | source                                      | files | symbols |  refs | symbol for `refs` and `show`                                 | term for `search` |
| ------- | ------------------------------------------- | ----: | ------: | ----: | ------------------------------------------------------------ | ----------------- |
| ts      | fixtures/ts-jobrunner, HEAD f4b1fae         |    12 |     160 |   297 | `src/config.ts#loadConfig.num` (7 callers)                   | `num`             |
| xpl     | /home/user/xpl at 11f073d, HEAD 7847a69     |   994 |   35340 | 65181 | `packages/cli/test/helpers.ts#xpl` (677 callers)             | `xpl`             |
| ken     | /home/user/ken at 41d6a10, HEAD ab5f564     |   536 |    6273 | 20292 | `src/page/views/format.js#esc` (396 callers)                 | `esc`             |
| aigents | /home/user/aigents at c926b92, HEAD 7a95d99 |   326 |   10125 |  8770 | `test/fixtures/faux.ts#reply` (169 callers)                  | `reply`           |
| comitia | /home/user/comitia at 6c6119b, HEAD a1a9c5d |   538 |    6912 | 34106 | `internal/sqlstore/store.go#SQLiteStore.Close` (315 callers) | `Close`           |

## --version

| corpus | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------ | --------: | -----: | -----------: | -----: | ---------: |
| ts     |       139 |    132 |   142 ± 11.2 |    142 |         62 |

## --help

| corpus | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------ | --------: | -----: | -----------: | -----: | ---------: |
| ts     |       136 |    128 |   158 ± 35.8 |    149 |         63 |

## index --precise off, cold (no cache, no index)

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       356 |    324 |   360 ± 29.8 |    477 |        106 |
| xpl     |     19718 |  19470 |  19917 ± 432 |  22139 |        669 |
| ken     |      3345 |   3194 |   3368 ± 129 |   4661 |        240 |
| aigents |      1946 |   1877 |  1937 ± 39.7 |   2946 |        211 |
| comitia |      4902 |   4707 |   4988 ± 264 |   7107 |        317 |

## index --precise off, warm (cache, no index)

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       228 |    197 |   240 ± 55.6 |    244 |         75 |
| xpl     |     11040 |  10880 |  11093 ± 182 |  12942 |        624 |
| ken     |      1014 |    922 |  1013 ± 65.7 |   1437 |        191 |
| aigents |       861 |    777 |   855 ± 45.9 |   1249 |        179 |
| comitia |      1392 |   1270 |  1357 ± 74.9 |   2153 |        264 |

## index --precise off, unchanged (cache and index)

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       200 |    187 |   213 ± 30.7 |    229 |         75 |
| xpl     |     11066 |  10904 |  11112 ± 192 |  12746 |        618 |
| ken     |      1004 |    983 |  1010 ± 23.3 |   1445 |        191 |
| aigents |       820 |    808 |   829 ± 29.6 |   1185 |        179 |
| comitia |      1401 |   1270 |  1385 ± 67.8 |   2159 |        264 |

## outline

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       164 |    155 |   171 ± 20.4 |    173 |         69 |
| xpl     |       775 |    690 |   765 ± 57.3 |   1022 |        225 |
| ken     |       366 |    327 |   364 ± 24.4 |    417 |        132 |
| aigents |       311 |    266 |   304 ± 23.5 |    352 |        122 |
| comitia |       403 |    377 |   405 ± 24.3 |    493 |        139 |

## search <term>

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       201 |    160 |   208 ± 59.7 |    173 |         69 |
| xpl     |       740 |    721 |   741 ± 18.7 |    988 |        225 |
| ken     |       332 |    329 |   338 ± 10.8 |    400 |        129 |
| aigents |       324 |    290 |   320 ± 25.8 |    342 |        119 |
| comitia |       378 |    341 |   372 ± 30.5 |    432 |        136 |

## refs <symbol>

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       212 |    186 |   237 ± 52.6 |    188 |         64 |
| xpl     |       632 |    583 |   625 ± 24.9 |    834 |        225 |
| ken     |       300 |    289 |   306 ± 19.1 |    347 |        117 |
| aigents |       287 |    262 |   287 ± 25.8 |    307 |        110 |
| comitia |       344 |    328 |   352 ± 26.7 |    380 |        127 |

## show <symbol>

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       211 |    180 |   206 ± 20.4 |    170 |         67 |
| xpl     |       630 |    591 |   632 ± 33.8 |    829 |        225 |
| ken     |       303 |    294 |   303 ± 8.67 |    345 |        117 |
| aigents |       290 |    281 |   291 ± 7.03 |    308 |        110 |
| comitia |       324 |    307 |   332 ± 35.3 |    357 |        127 |

## health

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       194 |    177 |   217 ± 44.5 |    181 |         70 |
| xpl     |      1270 |   1252 |  1288 ± 38.4 |   1575 |        225 |
| ken     |       536 |    480 |   521 ± 31.1 |    672 |        142 |
| aigents |       512 |    485 |   512 ± 18.8 |    652 |        139 |
| comitia |       620 |    577 |   615 ± 32.4 |    778 |        148 |

## draft repo <guide>

| corpus  | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------- | --------: | -----: | -----------: | -----: | ---------: |
| ts      |       225 |    204 |   252 ± 66.0 |    213 |         75 |
| xpl     |      1445 |   1426 |  1471 ± 51.2 |   1787 |        216 |
| ken     |       702 |    673 |   706 ± 37.4 |    881 |        137 |
| aigents |       399 |    384 |   404 ± 22.0 |    542 |        133 |
| comitia |       570 |    536 |   571 ± 25.1 |    740 |        143 |

## validate <guide>

| corpus | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------ | --------: | -----: | -----------: | -----: | ---------: |
| ts     |       185 |    176 |   199 ± 35.5 |    166 |         70 |
| xpl    |       680 |    660 |   686 ± 29.3 |    903 |        217 |

## lint <guide>

| corpus | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------ | --------: | -----: | -----------: | -----: | ---------: |
| ts     |       334 |    246 |   318 ± 59.1 |    266 |         66 |
| xpl    |       756 |    721 |   758 ± 29.5 |   1042 |        228 |

## status <guide>

| corpus | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------ | --------: | -----: | -----------: | -----: | ---------: |
| ts     |       192 |    163 |   192 ± 21.1 |    177 |         71 |
| xpl    |       960 |    943 |   974 ± 29.3 |   1349 |        217 |

## bundle <guide> -o <file>

| corpus | ts median | ts min | ts mean ± sd | ts CPU | ts peak MB |
| ------ | --------: | -----: | -----------: | -----: | ---------: |
| ts     |       325 |    306 |   341 ± 41.6 |    372 |         82 |
| xpl    |      2285 |   2162 |  2263 ± 71.9 |   2969 |        383 |
