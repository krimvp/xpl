# rust/parity: the two tools that judge the port

The rule of the port is that a user cannot tell which implementation ran. `parity.mjs` checks that rule.
`bench.mjs` measures what the port buys. Both are plain Node 22 scripts with no dependencies.

| File          | What it holds                                                                |
| ------------- | ---------------------------------------------------------------------------- |
| `parity.mjs`  | The harness: runs the cases with two implementations and compares            |
| `cases.mjs`   | The cases: sequences of xpl commands and HTTP requests, by section of cli.md |
| `corpora.mjs` | The repositories the commands run on                                         |
| `sandbox.mjs` | The environment every command gets                                           |
| `patches/`    | Patch files and other input the cases pass to xpl                            |
| `corpus/edge` | A small repository of hard input (see its README)                            |
| `bench.mjs`   | The benchmark                                                                |
| `results/`    | Saved benchmark reports                                                      |

## The parity harness

```sh
TS="node packages/cli/dist/xpl.mjs"          # after `npm run build`
RUST="rust/target/release/xpl"               # after `cargo build --release` in rust/
node rust/parity/parity.mjs --a "$TS" --b "$RUST"
```

A is the oracle. The harness exits with 0 when every case passes and with 1 otherwise.

| Option                   | What it does                                                                      |
| ------------------------ | --------------------------------------------------------------------------------- |
| `--filter <regex>`       | Run only the cases whose name matches, for example `'^index/'`                    |
| `--corpus <name,...>`    | Run only the cases of these corpora                                               |
| `--list`                 | Print every case and step, and a table of cases and steps per command             |
| `--json <file>`          | Write everything both sides printed and every difference                          |
| `--keep`                 | Keep the two folders of each case (`a/` and `b/`) to look at                      |
| `--show`                 | Print what A printed at each step. Use it while you write a case                  |
| `--raw`                  | Switch the normalisation rules off, to see what a rule hides                      |
| `--no-allowances`        | Switch the allowances off, to see what the documented differences of the port are |
| `--ignore-files <regex>` | Leave written files whose path matches out of the comparison. It says so          |
| `--with-precise`         | Also run the cases that download SCIP tools (`precise/…`). See below              |

### What it does

For each case it builds a fresh folder with the corpus as `repo/` (a git repository whose commits have a
fixed author and date, so the commit ids never change), an empty `home/` and `tmp/`, an `out/` folder for
output files, and a copy of `patches/`. It runs every step with A, moves the folder away, builds the same
folder at the same path, and runs every step with B. Both sides get the same path because the index
records its absolute root.

A command sees a fixed environment (`sandbox.mjs`): `PATH` holds only `node`, `git` and `sh`, so `gh`,
`go`, `npx` and `claude` are "not installed" on every machine. `HOME`, `TMPDIR` and the XDG folders point
into the sandbox. `NO_COLOR=1`, `TZ=UTC`, `LC_ALL=C`. Standard input is closed and nothing is a terminal.

It compares, for each step, the exit code, stdout and stderr. For a server command (`view`, `live`,
`service start`) it waits for the address, sends the HTTP requests of the case, and compares each status,
body and the headers named in `COMPARED_HEADERS`. After the last step it compares every file below the
sandbox byte for byte: the repository, `.explainer/`, `out/`, `tmp/`, `home/`, with file modes and link
targets, and the git refs and status. For a `.json` file that differs it also says whether the two hold
the same data.

### Reading the result

```
pass  outline/ts  (25 steps, 13 files written, 7.2 s)
FAIL  cli/no-index  (25 steps, 0 files written, 7.5 s)
      step 1 of 25 `outline`: stderr differs; 12 more steps differ
      @@ line 1 @@
      - error: no symbol index found in …
      + error: no symbol index was found in …
```

`-` is A, `+` is B. After the cases come three lists:

- **Oracle crashes.** Steps where A printed a JavaScript stack trace, died from a signal or ended with an
  exit code other than 0, 1 or 2. These are bugs of the TypeScript CLI: decide each one before porting it.
- **Oracle surprises.** Steps where A did not end with the exit code the case names. The case then tests
  something else than it claims: fix the case. A surprise makes the run fail.
- **Normalisation rules used**, with the number of texts each one changed.
- **Allowances used**, with their decision in `rust/PORTING.md` and the number of cases each covered.

### Normalisation rules

Two runs of the TypeScript CLI differ in the values below, and in nothing else. Each rule replaces only
the value and keeps the text around it. No rule drops a line or a file. The rules are at the top of
`parity.mjs`, each with an example line.

| Rule                               | Replaces                                                                                                                                              |
| ---------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `clock-time`                       | An ISO time that lies inside the run of the harness. A date in a fixture or an input file stays                                                       |
| `random-uuid`                      | A random UUID: request ids, revision run ids, service instance ids. An id that starts with `00000000-` is one a case supplied and stays               |
| `mkdtemp-suffix`                   | The six random characters of `xpl-first-guide-…`, `xpl-update-…` and `version-…`, only for a folder of that name that the side really made            |
| `elapsed-ms`                       | `wallMs`, `heuristicResolutionMs`, `semanticMs` in `index --json`, and `N ms` in `index --verbose`                                                    |
| `server-port`                      | The port in an address that a command of this side printed                                                                                            |
| `process-id`                       | The number after `"pid":` and after `pid: ` at the start of a line                                                                                    |
| `service-token`                    | The 64 hex digits after `"token":` in `.explainer/service/instance.json`                                                                              |
| `explainer-etag`                   | The 40 hex digits of the `ETag` of `GET /api/explainer`. It hashes inode numbers and change times. Whether `If-None-Match` gets 304 is still compared |
| `hash-of-a-file-that-holds-a-time` | A SHA-256 that is the real hash of a file the side wrote whose text holds one of the values above (`xpl stage` names the hash of its `index.html`)    |

To check that a rule is still needed, run A against A with `--raw` and read what fails.

Output whose order differs between two runs is a finding to report, not something to sort here.

### Allowances

A rule hides what moves between two runs of one implementation. An allowance covers a difference the port
makes on purpose: one that `rust/PORTING.md` records as a numbered decision. Each one names its decision,
covers only the files or the command output its pattern matches, compares them another way, and says what it
still checks. They are at the top of `parity.mjs`, after the rules. A difference no decision names is a bug:
fix it in `rust/crates/*/src`, never with an allowance.

| Allowance                  | Decision | Covers                                                                                                                                                                                                                                          |
| -------------------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `extraction-cache-entries` | 18       | `.explainer/cache/extraction-v1/*.json`: the names and payloads differ. Still checked: every entry is whole (its checksum and name), and both sides cached the same files with the same path, language, provider, configuration and text        |
| `doctor-runtime-rows`      | 12       | The `node` and `artifact` rows of `xpl doctor` and their `recovery`, and the `recovery` of the `grammars` row, in text and `--json`. Every other row is compared                                                                                |
| `skill-launcher`           | 12       | `bin/xpl` of an installed skill (a Node script in A, an `sh` launcher in B) and the `cli` and `bin/xpl` hash in `xpl-install.json`. Still checked: the same folders, the mode, that B's launcher runs B, and the rest of the file byte for byte |

Two steps print a state that the TypeScript service is still changing: `service resume` said "watch
pending" in one run and "watch paused" in the next, and `service stop` sometimes adds a line about a lock.
A case marks such a part with `timing: /regex/` on that step. Only that part of that step's stdout is left
out, after the rules ran, and the last line of the run says how many steps have such a mark.

### Checking the harness itself

After a change to `parity.mjs`, run the TypeScript CLI against itself: every case must pass, twice (the
allowances are off when A and B are the same command). Then run it against a copy of `packages/cli/dist`
with one small change in `xpl.mjs` (drop a symbol in `writeIndex`, swap two refs, change a word of a
message, change the exit code of `UsageError`, drop the last newline of the index file, move a key of the
`--json` output). The harness must fail on each.

### Adding a case

Open `cases.mjs` and find the section of the command. A case is a name, a corpus and a list of steps:

```js
add("outline/kinds", "ts", [
  INDEX, //                                   ok("index", "--precise", "off")
  ok("outline", "--kind", "class"), //        A must end with exit code 0
  json(no("show", "src/nope.ts")), //         adds --json; A must end with 1
  bad("outline", "--depth"), //               A must end with 2
  ({ repo }) => write(repo, "src/x.ts", "export const x = 1;\n"), // an action, the same on both sides
  { ...ok("apply", "g", "-"), stdin: "{}", env: { XPL_SKIP_STALE_CHECK: "1" } },
  serve(
    ["view", "g", "--no-open", "--port", "0"],
    [get("/api/bundle"), send("PUT", "/api/review", {})],
  ),
]);
```

- The working folder is the repository. Patches are at `../patches`. Write output files to `../out`.
- `capture: { run: (record) => JSON.parse(record.stdout).runId }` on a step keeps a value for a later
  one, which names it as `"${run}"` in an argument, a header or a body.
- Run it with `--filter '^outline/kinds$' --a "$TS" --b "$TS" --show` and read what A printed. A case
  that tests an error must show that error, not an earlier one.
- Use `--precise off` in every `index` step. Precise references need tools from the network.

The `precise/…` cases fetch scip-typescript, scip-python and scip-go through npx and go, so they need the
network (a proxy is fine). On 2026-12-04 a case took about 150 s, both sides together. The tools write
caches below the sandbox (Node's compile cache in `tmp/`, Go's build cache and telemetry in `home/`) that
differ between two runs of the TypeScript CLI, so these cases name them as `toolFiles`: they are left out
and counted on the case line. Everything xpl writes is still compared.

To add a corpus, add an entry to `CORPORA` in `corpora.mjs`. Commit through `commitAll` so the dates stay
fixed.

## The benchmark

```sh
node rust/parity/bench.mjs --impl ts="$TS" --impl rust="$RUST" --runs 7 \
  --out rust/parity/results/compare.md --json rust/parity/results/compare.json
```

It runs these commands on xpl itself, ken, aigents and comitia (where they are on the machine) and on the
TypeScript fixture:

- `index --precise off` in three states: cold (no cache, no index), warm (cache, no index), unchanged
  (cache and index);
- `outline`, `search <term>`, `refs <symbol>`, `show <symbol>`, `health`, `draft repo`. The symbol is the
  function with the most callers in the index, the term is its name;
- `validate`, `lint`, `status`, `bundle` on the corpora that have a complete guide (xpl and the fixture);
- `--version` and `--help`.

Each command runs once to warm up and then N times (7 unless `--runs` says otherwise). Every run must end
with exit code 0, or the workload is reported as failed. The implementations take turns run by run. Wall
time is `process.hrtime.bigint()` around `spawnSync`. CPU time and peak memory come from a second run
under `/usr/bin/time -v`, or, where that is not installed, under a python3 wrapper that reads the same
numbers with `wait4`.

The report has one table per command with the median, minimum, mean and standard deviation, CPU time and
peak memory for each implementation, and the speed-up against the first one. The JSON file holds every
sample. `--corpus <name,...>` limits the run, `--note "<text>"` puts a line at the top of the report.

`results/baseline-ts.md` is the TypeScript CLI alone. Three things to know before you compare with it:

- The xpl, ken, aigents and comitia corpora are the `HEAD` of those repositories on the machine, and
  they grow: on 2026-12-03 xpl went from 959 files and 15,557 symbols to 994 files and 35,340 symbols in
  three hours. Compare two implementations inside one run of `bench.mjs`, never against an older report.
- The peak memory of a command that needs less than the wrapper does reads as the wrapper's size. The
  report names that size.
- Run `npx prettier --write rust/parity/results` before you commit a report: `npm run format:check`
  reads it.
