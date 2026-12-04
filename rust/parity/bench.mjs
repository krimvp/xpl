#!/usr/bin/env node
/**
 * Benchmark: times the same xpl commands with one or more implementations on real repositories.
 *
 *   node rust/parity/bench.mjs --impl name="<command prefix>" [--impl name2="<prefix>" ...]
 *                              [--runs N] [--out <file.md>] [--json <file.json>]
 *                              [--corpus <name,...>] [--note "<text for the top of the report>"]
 *
 * Wall time is taken around a plain spawn of the command. CPU time and peak memory come from a second
 * run of the same command under a wrapper that asks the kernel (see MEASURE), so the wrapper never
 * adds to the wall time. The implementations take turns, run by run, so a busy minute on the machine
 * hits all of them.
 */
import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { availableParallelism, cpus, loadavg, release, tmpdir, totalmem, type } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { HERE, REPO, prepareCorpus } from "./corpora.mjs";
import { environment, makeBin, words } from "./sandbox.mjs";

const DEFAULT_RUNS = 7;
const WARM_UPS = 1;
const TIMEOUT_MS = 900_000;

/**
 * The corpora, and for each the guide that the commands read: its name, the untimed commands that make
 * it after the index workloads, and whether it is complete enough for validate, lint, status and bundle.
 */
const EMPTY_GUIDE = { guide: "bench", setUp: [["new", "bench"]], complete: false };
const BENCH_CORPORA = {
  ts: {
    guide: "demo",
    setUp: [
      ["new", "demo"],
      ["apply", "demo", "../patches/ts-example.patch.json"],
      ["apply", "demo", "../patches/ts-complete.patch.json"],
    ],
    complete: true,
  },
  // xpl's own committed guide, moved to the index of this copy.
  xpl: { guide: "xpl", setUp: [["resolve", "xpl", "--write"]], complete: true },
  ken: EMPTY_GUIDE,
  aigents: EMPTY_GUIDE,
  comitia: EMPTY_GUIDE,
};

const removeIndex = (repo) => {
  for (const name of readdirSync(join(repo, ".explainer")))
    if (/^index-.*\.json$/.test(name)) rmSync(join(repo, ".explainer", name));
};
const INDEX = ["index", "--precise", "off"];

/** The workloads, in the order they run. `before` puts the repository in the state the name says. */
function workloads(corpus, found) {
  const { guide, complete } = BENCH_CORPORA[corpus];
  const list = [];
  if (corpus === "ts")
    list.push({ name: "--version", argv: ["--version"] }, { name: "--help", argv: ["--help"] });
  list.push(
    {
      name: "index --precise off, cold (no cache, no index)",
      argv: INDEX,
      before(repo) {
        rmSync(join(repo, ".explainer", "cache"), { recursive: true, force: true });
        removeIndex(repo);
      },
    },
    { name: "index --precise off, warm (cache, no index)", argv: INDEX, before: removeIndex },
    { name: "index --precise off, unchanged (cache and index)", argv: INDEX },
    { name: "outline", argv: ["outline"] },
    { name: "search <term>", argv: ["search", found.term] },
    { name: "refs <symbol>", argv: ["refs", found.symbol] },
    { name: "show <symbol>", argv: ["show", found.symbol] },
    { name: "health", argv: ["health"] },
    { name: "draft repo <guide>", argv: ["draft", "repo", guide], needsGuide: true },
  );
  if (complete)
    list.push(
      { name: "validate <guide>", argv: ["validate", guide], needsGuide: true },
      { name: "lint <guide>", argv: ["lint", guide], needsGuide: true },
      { name: "status <guide>", argv: ["status", guide], needsGuide: true },
      {
        name: "bundle <guide> -o <file>",
        argv: ["bundle", guide, "-o", "../out/bench.html"],
        needsGuide: true,
      },
    );
  return list;
}

// ---------------------------------------------------------------------------------------------------
// Measuring CPU time and peak memory
// ---------------------------------------------------------------------------------------------------
/** The same numbers that `time -v` prints, read with wait4. The exit code comes first. */
const WAIT4 = `import os, subprocess, sys
child = subprocess.Popen(sys.argv[2:], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
_, status, usage = os.wait4(child.pid, 0)
with open(sys.argv[1], "w") as out:
    out.write("%d %.6f %.6f %d" % (os.waitstatus_to_exitcode(status), usage.ru_utime, usage.ru_stime, usage.ru_maxrss))
`;

/** Reads user and system seconds and the peak resident set size from the output of GNU `time -v`. */
export function parseTimeOutput(text) {
  const number = (label) => {
    const match = new RegExp(`${label}: ([0-9.]+)`).exec(text);
    if (!match) throw new Error(`/usr/bin/time -v printed no "${label}"`);
    return Number(match[1]);
  };
  return {
    cpuMs: (number("User time \\(seconds\\)") + number("System time \\(seconds\\)")) * 1000,
    rssKb: number("Maximum resident set size \\(kbytes\\)"),
  };
}

function findMeasure() {
  const python = spawnSync("which", ["python3"], { encoding: "utf8" }).stdout.trim();
  if (existsSync("/usr/bin/time") && spawnSync("/usr/bin/time", ["-v", "true"]).status === 0)
    return {
      how: "/usr/bin/time -v (CPU time in steps of 10 ms)",
      run(file, command, options) {
        const result = spawnSync("/usr/bin/time", ["-v", "-o", file, ...command], options);
        return { status: result.status, ...parseTimeOutput(readFileSync(file, "utf8")) };
      },
    };
  if (python)
    return {
      how: "wait4 from a python3 wrapper (the numbers `time -v` prints; /usr/bin/time is not installed)",
      run(file, command, options) {
        spawnSync(python, ["-I", "-S", "-c", WAIT4, file, ...command], options);
        const [status, user, system, rssKb] = readFileSync(file, "utf8").split(" ").map(Number);
        return { status, cpuMs: (user + system) * 1000, rssKb };
      },
    };
  return undefined;
}

// ---------------------------------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------------------------------
function parseArgs(argv) {
  const opts = { impls: [], runs: DEFAULT_RUNS };
  const value = (i, name) => {
    if (i + 1 >= argv.length) usage(`${name} needs a value`);
    return argv[i + 1];
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--impl") {
      const [, name, command] = /^([\w.-]+)=(.+)$/s.exec(value(i++, arg)) ?? [];
      if (!name || words(command).length === 0) usage('--impl takes name="<command prefix>"');
      if (opts.impls.some((impl) => impl.name === name)) usage(`two implementations named ${name}`);
      opts.impls.push({ name, command, prefix: words(command) });
    } else if (arg === "--runs") {
      opts.runs = Number(value(i++, arg));
      if (!Number.isInteger(opts.runs) || opts.runs < 1)
        usage("--runs takes a whole number, 1 or more");
    } else if (arg === "--out") opts.out = value(i++, arg);
    else if (arg === "--json") opts.json = value(i++, arg);
    else if (arg === "--corpus") opts.corpus = value(i++, arg).split(",");
    else if (arg === "--note") opts.note = value(i++, arg);
    else usage(`unknown option ${arg}`);
  }
  if (opts.impls.length === 0) usage("at least one --impl is required");
  for (const name of opts.corpus ?? [])
    if (!(name in BENCH_CORPORA))
      usage(`unknown corpus ${name} (known: ${Object.keys(BENCH_CORPORA).join(", ")})`);
  return opts;
}

function usage(message) {
  console.error(
    `${message}\nusage: node bench.mjs --impl name="<command prefix>" [--impl ...] [--runs N] [--out <file.md>] [--json <file.json>] [--corpus <name,...>] [--note "<text>"]`,
  );
  process.exit(2);
}

/**
 * A symbol with many callers and the word to search for (its name), read from the index once. Every
 * implementation gets the same two, so the commands do the same work.
 */
function discover(repo) {
  const file = readdirSync(join(repo, ".explainer")).find((name) => /^index-.*\.json$/.test(name));
  const index = JSON.parse(readFileSync(join(repo, ".explainer", file), "utf8"));
  const callable = new Set(
    index.symbols
      .filter((symbol) => ["function", "method"].includes(symbol.kind))
      .map((symbol) => symbol.id),
  );
  const callers = new Map();
  for (const ref of index.refs)
    if (ref.kind === "call" && callable.has(ref.to))
      callers.set(ref.to, (callers.get(ref.to) ?? 0) + 1);
  const [symbol, count] = [...callers].sort((x, y) => y[1] - x[1] || (x[0] < y[0] ? -1 : 1))[0] ?? [
    index.symbols[0].id,
    0,
  ];
  const term = symbol.split("#")[1].split(".").at(-1);
  return {
    symbol,
    term,
    callers: count,
    files: index.files.length,
    symbols: index.symbols.length,
    refs: index.refs.length,
  };
}

const firstLine = (text) => (text ?? "").toString().trim().split("\n")[0].slice(0, 200);

function machineFacts() {
  const run = (command, args, cwd) => {
    const result = spawnSync(command, args, { encoding: "utf8", cwd });
    return result.status === 0 ? result.stdout.trim() : undefined;
  };
  let os = `${type()} ${release()}`;
  try {
    const pretty = /^PRETTY_NAME="?([^"\n]+)"?$/m.exec(readFileSync("/etc/os-release", "utf8"));
    if (pretty) os = `${pretty[1]}, ${os}`;
  } catch {
    // not Linux: the kernel name is enough
  }
  const dirty = run("git", ["status", "--porcelain"], REPO);
  return {
    date: new Date().toISOString(),
    cpu: cpus()[0]?.model ?? "unknown",
    cores: availableParallelism(),
    memoryGb: Number((totalmem() / 2 ** 30).toFixed(1)),
    os,
    node: process.version,
    rustc: run("rustc", ["--version"]) ?? "not installed",
    commit: `${run("git", ["rev-parse", "--short", "HEAD"], REPO) ?? "unknown"}${dirty ? " with uncommitted changes" : ""}`,
    loadAverageAtStart: loadavg().map((load) => Number(load.toFixed(2))),
  };
}

function stats(samples) {
  const sorted = [...samples].sort((x, y) => x - y);
  const middle = sorted.length >> 1;
  const mean = samples.reduce((sum, sample) => sum + sample, 0) / samples.length;
  return {
    min: sorted[0],
    median: sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2,
    mean,
    stddev:
      samples.length < 2
        ? 0
        : Math.sqrt(
            samples.reduce((sum, sample) => sum + (sample - mean) ** 2, 0) / (samples.length - 1),
          ),
  };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const measure = findMeasure();
  const dir = mkdtempSync(join(tmpdir(), "xpl-bench-"));
  const bin = makeBin(join(dir, "bin"));
  const facts = machineFacts();
  const log = (line) => console.error(line);
  log(`work folder: ${dir}`);
  log(`CPU time and peak memory: ${measure?.how ?? "not measured (no /usr/bin/time, no python3)"}`);

  /** One implementation's copy of one corpus: the folder, the environment, and a way to run xpl in it. */
  const sandboxOf = (impl, corpus, template) => {
    const root = join(dir, impl.name, corpus);
    for (const sub of ["home", "tmp", "out"]) mkdirSync(join(root, sub), { recursive: true });
    execFileSync("cp", ["-a", join(HERE, "patches"), join(root, "patches")]);
    execFileSync("cp", ["-a", template, join(root, "repo")]);
    spawnSync("git", ["update-index", "-q", "--refresh"], { cwd: join(root, "repo") });
    const options = {
      cwd: join(root, "repo"),
      env: environment(root, bin),
      timeout: TIMEOUT_MS,
      killSignal: "SIGKILL",
    };
    return {
      repo: join(root, "repo"),
      usage: join(root, "usage.txt"),
      options,
      command: (argv) => [...impl.prefix, ...argv],
      /** An untimed set-up step: it has to work. */
      must(...argv) {
        const result = spawnSync(impl.prefix[0], [...impl.prefix.slice(1), ...argv], {
          ...options,
          stdio: ["ignore", "ignore", "pipe"],
        });
        if (result.status !== 0)
          throw new Error(
            `xpl ${argv.join(" ")}: ${result.error?.code ?? `exit ${result.status}`} ${firstLine(result.stderr)}`,
          );
      },
    };
  };

  // What the wrapper itself leaves in the peak memory number: a child starts as a copy of it.
  let rssFloorKb;
  if (measure) {
    const file = join(dir, "floor.txt");
    rssFloorKb = measure.run(file, ["true"], { env: { PATH: process.env.PATH } }).rssKb;
  }

  const results = [];
  const corpora = {};
  for (const corpus of opts.corpus ?? Object.keys(BENCH_CORPORA)) {
    const template = join(dir, "corpora", corpus);
    const note = prepareCorpus(corpus, template);
    if (note === undefined) {
      log(`corpus ${corpus}: not on this machine, skipped`);
      continue;
    }
    log(`\ncorpus ${corpus}: ${note}`);

    // Set-up per implementation: a first index, which is also where the symbol and the term come from.
    const sides = new Map();
    let found;
    for (const impl of opts.impls) {
      const side = sandboxOf(impl, corpus, template);
      try {
        side.must(...INDEX);
        found ??= discover(side.repo);
      } catch (error) {
        side.failed = `set-up failed: ${error.message}`;
        log(`  ${impl.name}: ${side.failed}`);
      }
      sides.set(impl.name, side);
    }
    if (!found) {
      log(`  no implementation could index ${corpus}: skipped`);
      continue;
    }
    corpora[corpus] = { source: note, ...found };
    log(
      `  ${found.files} files, ${found.symbols} symbols, ${found.refs} refs; symbol ${found.symbol} (${found.callers} callers), term "${found.term}"`,
    );

    let guideMade = false;
    for (const workload of workloads(corpus, found)) {
      const rows = new Map(
        opts.impls.map((impl) => [
          impl.name,
          {
            workload: workload.name,
            corpus,
            impl: impl.name,
            argv: workload.argv,
            wallMs: [],
            cpuMs: [],
            rssKb: [],
          },
        ]),
      );
      // The first workload that reads a guide makes it, the same way for each implementation.
      if (workload.needsGuide && !guideMade) {
        guideMade = true;
        for (const side of sides.values()) {
          if (side.failed) continue;
          try {
            for (const argv of BENCH_CORPORA[corpus].setUp) side.must(...argv);
          } catch (error) {
            side.failed = `set-up failed: ${error.message}`;
            log(`  ${side.failed}`);
          }
        }
      }

      for (let run = -WARM_UPS; run < opts.runs; run++)
        for (const impl of opts.impls) {
          const side = sides.get(impl.name);
          const row = rows.get(impl.name);
          if (side.failed) row.failed ??= side.failed;
          if (row.failed) continue;
          const command = side.command(workload.argv);

          workload.before?.(side.repo);
          const started = process.hrtime.bigint();
          const result = spawnSync(command[0], command.slice(1), {
            ...side.options,
            stdio: ["ignore", "ignore", "pipe"],
          });
          const wallMs = Number(process.hrtime.bigint() - started) / 1e6;
          // Every run is checked: the time of a command that failed says nothing.
          if (result.status !== 0) {
            row.failed = `${result.error?.code ?? `exit ${result.status}`}: ${firstLine(result.stderr)}`;
            continue;
          }
          if (run < 0) continue; // warm-up
          row.wallMs.push(wallMs);

          if (!measure) continue;
          workload.before?.(side.repo);
          const usage = measure.run(side.usage, command, { ...side.options, stdio: "ignore" });
          if (usage.status !== 0) {
            row.failed = `exit ${usage.status} under the measuring wrapper`;
            continue;
          }
          row.cpuMs.push(usage.cpuMs);
          row.rssKb.push(usage.rssKb);
        }

      for (const row of rows.values()) {
        if (!row.failed) {
          row.wall = stats(row.wallMs);
          if (measure) {
            row.cpu = stats(row.cpuMs);
            row.rss = stats(row.rssKb);
          }
        }
        results.push(row);
        log(
          `  ${workload.name.padEnd(50)} ${row.impl.padEnd(8)} ${row.failed ? `FAILED ${row.failed}` : `${format(row.wall.median)} ms median`}`,
        );
      }
    }
  }

  const report = {
    machine: facts,
    note: opts.note,
    implementations: Object.fromEntries(opts.impls.map((impl) => [impl.name, impl.command])),
    runs: opts.runs,
    warmUps: WARM_UPS,
    measure: measure?.how ?? "not measured",
    rssFloorKb,
    corpora,
    results,
  };
  const markdown = render(
    report,
    opts.impls.map((impl) => impl.name),
  );
  if (opts.out) writeFileSync(opts.out, markdown);
  else console.log(markdown);
  if (opts.json) writeFileSync(opts.json, JSON.stringify(report, null, 1) + "\n");
  rmSync(dir, { recursive: true, force: true });
  process.exit(results.some((row) => row.failed) ? 1 : 0);
}

// ---------------------------------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------------------------------
function format(ms) {
  return ms >= 100 ? ms.toFixed(0) : ms >= 10 ? ms.toFixed(1) : ms.toFixed(2);
}

function render(report, impls) {
  const m = report.machine;
  const lines = [
    "# xpl benchmark",
    "",
    ...(report.note ? [`**${report.note}**`, ""] : []),
    `- Date: ${m.date}`,
    `- Machine: ${m.cpu}, ${m.cores} cores, ${m.memoryGb} GB memory; load average at the start ${m.loadAverageAtStart.join(", ")}`,
    `- OS: ${m.os}`,
    `- Node ${m.node}; rustc: ${m.rustc}; xpl commit ${m.commit}`,
    ...impls.map((name) => `- Implementation \`${name}\`: \`${report.implementations[name]}\``),
    `- ${report.runs} timed runs after ${report.warmUps} warm-up. Wall time: \`process.hrtime.bigint()\` around \`spawnSync\`, output discarded.`,
    `- CPU (user + system) and peak memory: ${report.measure}, in a second run of the same command.${report.rssFloorKb ? ` The wrapper itself accounts for ${(report.rssFloorKb / 1024).toFixed(1)} MB: read a peak near that as "at most".` : ""}`,
    "- Times are in milliseconds, memory in MB. sd is the sample standard deviation.",
    "",
    "## Corpora",
    "",
    "| corpus | source | files | symbols | refs | symbol for `refs` and `show` | term for `search` |",
    "| --- | --- | ---: | ---: | ---: | --- | --- |",
    ...Object.entries(report.corpora).map(
      ([name, c]) =>
        `| ${name} | ${c.source} | ${c.files} | ${c.symbols} | ${c.refs} | \`${c.symbol}\` (${c.callers} callers) | \`${c.term}\` |`,
    ),
    "",
  ];
  const names = [...new Set(report.results.map((row) => row.workload))];
  for (const workload of names) {
    const rows = report.results.filter((row) => row.workload === workload);
    lines.push(`## ${workload}`, "");
    const head = ["corpus"];
    for (const [i, name] of impls.entries()) {
      head.push(
        `${name} median`,
        `${name} min`,
        `${name} mean ± sd`,
        `${name} CPU`,
        `${name} peak MB`,
      );
      if (i > 0) head.push(`${name} speed-up vs ${impls[0]}`);
    }
    lines.push(`| ${head.join(" | ")} |`, `| --- |${" ---: |".repeat(head.length - 1)}`);
    for (const corpus of [...new Set(rows.map((row) => row.corpus))]) {
      const cells = [corpus];
      const first = rows.find((row) => row.corpus === corpus && row.impl === impls[0]);
      for (const [i, name] of impls.entries()) {
        const row = rows.find(
          (candidate) => candidate.corpus === corpus && candidate.impl === name,
        );
        if (row.failed) cells.push(`failed: ${row.failed.replaceAll("|", "\\|")}`, "", "", "", "");
        else
          cells.push(
            format(row.wall.median),
            format(row.wall.min),
            `${format(row.wall.mean)} ± ${format(row.wall.stddev)}`,
            row.cpu ? format(row.cpu.median) : "n/a",
            row.rss ? (row.rss.median / 1024).toFixed(0) : "n/a",
          );
        if (i > 0)
          cells.push(
            row.failed || first.failed
              ? ""
              : `${(first.wall.median / row.wall.median).toFixed(1)}×`,
          );
      }
      lines.push(`| ${cells.join(" | ")} |`);
    }
    lines.push("");
  }
  return lines.join("\n");
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
