#!/usr/bin/env node
/**
 * Differential parity harness: runs the same xpl commands with two implementations and compares what a
 * user can observe: exit code, stdout, stderr, the files the commands wrote, and HTTP answers.
 *
 *   node rust/parity/parity.mjs --a "<command A>" --b "<command B>" [--filter <regex>] [--corpus <name>]
 *                               [--keep] [--json <report file>] [--list] [--show] [--raw] [--no-allowances]
 *                               [--with-precise] [--ignore-files <regex>]
 *
 * --show prints what A printed at each step (for writing cases). --raw switches the normalisation rules
 * off (for finding what a rule hides). --no-allowances switches the allowances off (the documented
 * differences of the port, each tied to a decision in rust/PORTING.md). --with-precise also runs the cases that need the SCIP tools.
 * --ignore-files leaves written files whose path matches out of the comparison, and says so.
 *
 * A is the oracle. Both sides run in the same absolute folder, one after the other, because the index
 * records its absolute root. The cases are in cases.mjs, the corpora in corpora.mjs.
 */
import { spawn, spawnSync, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { request as httpRequest } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { CORPORA, HERE, prepareCorpus } from "./corpora.mjs";
import { CASES } from "./cases.mjs";
import { environment, makeBin, words } from "./sandbox.mjs";

// ---------------------------------------------------------------------------------------------------
// Normalisation rules.
//
// Each rule replaces one thing that differs between two runs of the SAME implementation. They were found
// by running the TypeScript CLI against itself. A rule never drops a line or a file: it replaces the
// part that moves and keeps the text around it. Add a rule only for a value that the clock, the process
// table or a random source decides.
// ---------------------------------------------------------------------------------------------------
const RULES = [
  {
    // "at": "2026-12-03T22:14:26.518Z"   (requests.json, service records, stage manifests, /api/live)
    // Only a time inside this harness run is replaced: a date that a fixture or an input file holds stays.
    name: "clock-time",
    apply: (text, ctx) =>
      text.replace(/\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,3})?Z/g, (time) => {
        const ms = Date.parse(time);
        return ms >= ctx.startedAt - 2000 && ms <= ctx.endedAt + 2000 ? "<TIME>" : time;
      }),
  },
  {
    // "id": "0b0e3c6e-6d7c-4c55-9a0e-2f2a4f1c9d11"   (request ids, revision run ids, service instance ids)
    // .explainer/revisions/0b0e3c6e-6d7c-4c55-9a0e-2f2a4f1c9d11/run.json
    // An id that a case supplies starts with 00000000- and stays.
    name: "random-uuid",
    apply: (text) =>
      text.replace(
        /\b(?!00000000-)[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/g,
        "<UUID>",
      ),
  },
  {
    // draft patch: /tmp/…/tmp/xpl-first-guide-Ab3xYz/draft.patch.json   (xpl start)
    // draft: /tmp/…/tmp/xpl-update-Q1w2E3/map.patch.json                (xpl update without -o)
    // staged version-k9XbQ2 in …/out/staged                             (xpl stage)
    // Only the name of a folder that this side really made is replaced (see scanSide).
    name: "mkdtemp-suffix",
    apply: (text, ctx) =>
      ctx.randomNames.reduce(
        (out, name) => out.replaceAll(name, `${name.slice(0, -6)}<RANDOM>`),
        text,
      ),
  },
  {
    // extraction cache: 12 hits, 0 misses, 34 ms; heuristic resolution 5 ms; semantic 0 runs, 0 ms
    // "wallMs": 34.21, "heuristicResolutionMs": 5.3, "semanticMs": 0     (xpl index --verbose / --json)
    name: "elapsed-ms",
    apply: (text) =>
      text
        .replace(/("(?:wallMs|heuristicResolutionMs|semanticMs)":\s*)\d+(?:\.\d+)?/g, "$1<MS>")
        .replace(/\b\d+(?:\.\d+)? ms\b/g, "<MS> ms"),
  },
  {
    // serving .explainer/jobrunner.explainer.json at http://127.0.0.1:34971/  (Ctrl+C to stop)
    // "port": 34971   (.explainer/service/context.json)
    // The port is one that a command of this side printed as its address; only that number is replaced.
    name: "server-port",
    apply: (text, ctx) =>
      ctx.ports.reduce(
        (out, port) => out.replace(new RegExp(`(?<![0-9.])${port}(?![0-9])`, "g"), "<PORT>"),
        text,
      ),
  },
  {
    // "pid": 48213   (xpl service status --json; .explainer/service/instance.json)
    // pid: 48213     (xpl service status, xpl service start)
    // The service may run in the background, so the harness does not know the number: the label decides.
    name: "process-id",
    apply: (text) =>
      text.replace(/("pid":\s*)\d+/g, "$1<PID>").replace(/^(pid: )\d+$/gm, "$1<PID>"),
  },
  {
    // "token": "9f2c…64 hex digits…"   (.explainer/service/instance.json: the owner's secret)
    name: "service-token",
    apply: (text) => text.replace(/("token":\s*")[0-9a-f]{64}"/g, '$1<TOKEN>"'),
  },
  {
    // "etag": "\"3f786850e387550fdab836ed7e6dc881de23001b\""   (the ETag header of GET /api/explainer)
    // The tag hashes the guide with the inode numbers and change times of its files and the id of the
    // running server. Whether a request with If-None-Match gets 304 is still compared.
    name: "explainer-etag",
    apply: (text) => text.replace(/("etag": "\\")[0-9a-f]{40}(\\"")/g, "$1<ETAG>$2"),
  },
  {
    // "sha256": "5d41…64 hex digits…"   (xpl stage: manifest.json and --json name the hash of index.html)
    // Replaced only when it is the real SHA-256 of a file this side wrote whose text holds a time or a
    // random name (see scanSide). The placeholder names that file, so the link between the two stays.
    name: "hash-of-a-file-that-holds-a-time",
    apply: (text, ctx) =>
      ctx.hashes.size === 0
        ? text
        : text.replace(/\b[0-9a-f]{64}\b/g, (hash) =>
            ctx.hashes.has(hash) ? `<SHA256 of ${ctx.hashes.get(hash)}>` : hash,
          ),
  },
];
// ---------------------------------------------------------------------------------------------------
// Allowances.
//
// Each one is a difference the port makes on purpose, recorded as a numbered decision in rust/PORTING.md.
// An allowance covers only the files or the output its pattern names, compares them another way, and
// says what it still checks. The run lists every allowance it used. An allowance is never a way to make
// a bug pass: a difference the decision does not name stays a failure.
// ---------------------------------------------------------------------------------------------------
const ALLOWANCES = [
  {
    // .explainer/cache/extraction-v1/<sha256 of input>.json
    // Both implementations keep the cache there, and neither reads the other's entries: the `input`
    // names the format, the revision and the parser (wasm files or Rust crates), and the payload is
    // each one's own data. So the names and the payloads differ. Still checked: each entry is whole (its
    // checksum is right), and both sides cached the same source files, with the same path, language,
    // provider, configuration and text.
    name: "extraction-cache-entries",
    decision: 18,
    covers: (path) => /^repo\/\.explainer\/cache\/extraction-v1\/[0-9a-f]{64}\.json$/.test(path),
    compare(left, right) {
      const sources = (entries, side) => {
        const out = new Map();
        const problems = [];
        for (const [path, entry] of entries) {
          let key;
          try {
            const { input, payload, checksum } = JSON.parse(readFileSync(entry.abs, "utf8"));
            const sha = (text) => createHash("sha256").update(text).digest("hex");
            if (!path.endsWith(`/${sha(input)}.json`))
              problems.push(`${side}: ${path} is not named after its input`);
            if (checksum !== sha(`${input}\0${payload}`))
              problems.push(`${side}: ${path} has a wrong checksum`);
            const { provider, configuration, path: file, language, source } = JSON.parse(input);
            key = JSON.stringify({ file, language, provider, configuration, sha256: sha(source) });
          } catch (error) {
            problems.push(`${side}: ${path} cannot be read: ${error.message}`);
            continue;
          }
          out.set(key, (out.get(key) ?? 0) + 1);
        }
        return { out, problems };
      };
      const a = sources(left, "A");
      const b = sources(right, "B");
      const differences = [...a.problems, ...b.problems].map((what) => ({
        path: "extraction cache",
        what,
      }));
      for (const [key, count] of a.out)
        if (b.out.get(key) !== count)
          differences.push({
            path: "extraction cache",
            what: `A has ${count} entries for ${key}, B ${b.out.get(key) ?? 0}`,
          });
      for (const [key, count] of b.out)
        if (!a.out.has(key))
          differences.push({
            path: "extraction cache",
            what: `B has ${count} entries for ${key}, A none`,
          });
      return differences;
    },
  },
  {
    // ok required node: 22.23.5                                   (A)
    // ok required node: not needed (native binary)                (B)
    // ok required artifact: 0.3.0, 36 files verified in …/dist    (A)
    // ok required artifact: 0.3.0, 17 files verified in …/xpl     (B)
    // and in --json the same rows, with their `recovery`, and the `recovery` of the grammars row.
    // Only these exact values of these three rows of `xpl doctor` are replaced; every other row, the
    // status of each row, the version and the order are compared.
    name: "doctor-runtime-rows",
    decision: 12,
    commands: ["doctor"],
    rewrite(text, side) {
      const own = {
        a: {
          node: String.raw`\d+\.\d+\.\d+`,
          nodeRecovery: "Install Node 22.12 or newer, then reinstall the local xpl tarball.",
          artifactRecovery:
            "Reinstall the local xpl tarball. For source development, run npm run build.",
          grammarsRecovery:
            "Reinstall the tarball; unset XPL_WASM_DIR if it overrides the bundled grammars.",
        },
        b: {
          node: String.raw`not needed \(native binary\)`,
          nodeRecovery: "",
          artifactRecovery: "Reinstall xpl.",
          grammarsRecovery: "Reinstall xpl.",
        },
      }[side];
      const quote = (value) => JSON.stringify(value).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      const row = (id, rest) =>
        new RegExp(
          String.raw`("id": "${id}",\n\s+"required": true,\n\s+"status": "ok",\n\s+"detail": )${rest}`,
          "g",
        );
      return text
        .replace(new RegExp(String.raw`^(ok required node: )${own.node}$`, "gm"), "$1<RUNTIME>")
        .replace(
          /^(ok required artifact: \d+\.\d+\.\d+, )\d+ files verified in \S.*$/gm,
          "$1<N> files verified in <ARTIFACT>",
        )
        .replace(
          row("node", String.raw`"${own.node}"(,\n\s+"recovery": )${quote(own.nodeRecovery)}`),
          '$1"<RUNTIME>"$2"<RUNTIME>"',
        )
        .replace(
          row(
            "artifact",
            String.raw`"(\d+\.\d+\.\d+), \d+ files verified in [^"]+"(,\n\s+"recovery": )${quote(own.artifactRecovery)}`,
          ),
          '$1"$2, <N> files verified in <ARTIFACT>"$3"<ARTIFACT>"',
        )
        .replace(
          row("grammars", String.raw`("[^"]*",\n\s+"recovery": )${quote(own.grammarsRecovery)}`),
          '$1$2"<ARTIFACT>"',
        );
    },
  },
  {
    // <skill folder>/bin/xpl: a Node script in A, an `sh` launcher of the binary in B. And in
    // xpl-install.json beside it: the `cli` (xpl.mjs or the binary) and the hash of bin/xpl.
    // Still checked: both sides installed the same skill folders, bin/xpl has the same mode, B's
    // launcher runs B's binary, and xpl-install.json is byte for byte the same once those two values
    // are replaced.
    name: "skill-launcher",
    decision: 12,
    covers: (path, entries) => {
      const folder = path.replace(/(?:bin\/xpl|xpl-install\.json)$/, "");
      return folder !== path && entries.has(`${folder}xpl-install.json`);
    },
    compare(left, right, cli) {
      const differences = [];
      const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
      const launcherHead = { a: "#!/usr/bin/env node\n", b: "#!/bin/sh\n" };
      const binding = (entries, path) => {
        const text = readFileSync(entries.get(path).abs, "utf8").replace(
          /("cli": )"[^"]*"/,
          '$1"<CLI>"',
        );
        const launcher = entries.get(path.replace(/xpl-install\.json$/, "bin/xpl"));
        if (!launcher) return text;
        const hash = sha(readFileSync(launcher.abs));
        return text.replace(`"bin/xpl": "${hash}"`, '"bin/xpl": "<SHA256 of bin/xpl>"');
      };
      for (const path of new Set([...left.keys(), ...right.keys()])) {
        const a = left.get(path);
        const b = right.get(path);
        if (!a || !b) {
          differences.push({ path, what: `only ${a ? "A" : "B"} has this file` });
          continue;
        }
        if (a.mode !== b.mode)
          differences.push({ path, what: `mode ${a.mode} in A, ${b.mode} in B` });
        if (path.endsWith("bin/xpl")) {
          for (const [side, entry] of [
            ["a", a],
            ["b", b],
          ])
            if (!readFileSync(entry.abs, "utf8").startsWith(launcherHead[side]))
              differences.push({
                path,
                what: `${side.toUpperCase()}'s launcher does not start with ${JSON.stringify(launcherHead[side])}`,
              });
          if (!readFileSync(b.abs, "utf8").includes(`cli=\${XPL_CLI:-'${cli.b}'}`))
            differences.push({ path, what: `B's launcher does not run ${cli.b}` });
          continue;
        }
        const x = binding(left, path);
        const y = binding(right, path);
        if (x !== y) differences.push({ path, what: "content differs", diff: firstDiff(x, y) });
      }
      return differences;
    },
  },
];

/** Applies the output allowances of a step's command to what one side printed. */
function allowOutput(text, side, command, allowedHere) {
  if (!allowedHere) return text;
  let out = text;
  for (const allowance of ALLOWANCES) {
    if (!allowance.rewrite || !allowance.commands.includes(command)) continue;
    const next = allowance.rewrite(out, side);
    if (next !== out) allowedHere.add(allowance.name);
    out = next;
  }
  return out;
}

const SERVER_ADDRESS = /http:\/\/(?:127\.0\.0\.1|localhost):(\d+)\//g;
const RANDOM_NAME = /^(?:xpl-first-guide-|xpl-update-|version-)[A-Za-z0-9]{6}$/;

/** HTTP response headers that are recorded and compared. Others (Date, Connection, Keep-Alive) are not. */
const COMPARED_HEADERS = [
  "content-type",
  "content-length",
  "cache-control",
  "x-content-type-options",
  "etag",
  "allow",
  "location",
  "content-security-policy",
  "x-frame-options",
  "referrer-policy",
  "cross-origin-opener-policy",
  "cross-origin-resource-policy",
  "access-control-allow-origin",
];

const STEP_TIMEOUT_MS = 120_000;
const BIG_STEP_TIMEOUT_MS = 600_000;
const DIFF_LINES = 12;
const DIFF_WIDTH = 220;
const REPORT_TEXT_CAP = 1 << 20;

// ---------------------------------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------------------------------
function parseArgs(argv) {
  const opts = {
    keep: false,
    list: false,
    show: false,
    raw: false,
    withPrecise: false,
    allowances: true,
  };
  const value = (i, name) => {
    if (i + 1 >= argv.length) usage(`${name} needs a value`);
    return argv[i + 1];
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--a") opts.a = value(i++, arg);
    else if (arg === "--b") opts.b = value(i++, arg);
    else if (arg === "--filter") opts.filter = new RegExp(value(i++, arg));
    else if (arg === "--corpus") opts.corpus = value(i++, arg).split(",");
    else if (arg === "--json") opts.json = value(i++, arg);
    else if (arg === "--keep") opts.keep = true;
    else if (arg === "--list") opts.list = true;
    else if (arg === "--show") opts.show = true;
    else if (arg === "--raw") opts.raw = true;
    else if (arg === "--no-allowances") opts.allowances = false;
    else if (arg === "--with-precise") opts.withPrecise = true;
    else if (arg === "--ignore-files") opts.ignoreFiles = new RegExp(value(i++, arg));
    else usage(`unknown option ${arg}`);
  }
  if (!opts.list && (!opts.a || !opts.b)) usage("--a and --b are required");
  // An allowance tells A's form of a difference from B's: with one implementation on both sides there is none.
  if (opts.a === opts.b) opts.allowances = false;
  return opts;
}

function usage(message) {
  console.error(
    `${message}\nusage: node parity.mjs --a "<command A>" --b "<command B>" [--filter <regex>] [--corpus <name,...>] [--keep] [--json <file>] [--list] [--show] [--raw] [--no-allowances] [--with-precise] [--ignore-files <regex>]`,
  );
  process.exit(2);
}

// ---------------------------------------------------------------------------------------------------
// Sandbox: <run>/w holds repo/ (the corpus, the working directory), home/, tmp/, out/ and patches/.
// Both sides get the same path; after a side has run, the folder is moved away and made again.
// ---------------------------------------------------------------------------------------------------
function forceRemove(path) {
  if (!existsSync(path)) return;
  // `xpl stage` makes its version folders read-only.
  spawnSync("chmod", ["-R", "u+rwx", path]);
  rmSync(path, { recursive: true, force: true });
}

function makeSandbox(run, corpusName) {
  const root = join(run.dir, "w");
  forceRemove(root);
  for (const dir of ["home", "tmp", "out"]) mkdirSync(join(root, dir), { recursive: true });
  execFileSync("cp", ["-a", join(HERE, "patches"), join(root, "patches")]);
  execFileSync("cp", ["-a", run.corpora.get(corpusName).dir, join(root, "repo")]);
  // The copy has new inodes: let git see that the tree is clean, as it is after a real checkout.
  spawnSync("git", ["update-index", "-q", "--refresh"], { cwd: join(root, "repo") });
  return { root, repo: join(root, "repo"), bin: run.bin };
}

function resolvePlaceholders(text, vars) {
  return text.replace(/\$\{(\w+)\}/g, (_, name) =>
    name in vars ? String(vars[name]) : `<no ${name}>`,
  );
}

// ---------------------------------------------------------------------------------------------------
// Running one side of a case
// ---------------------------------------------------------------------------------------------------
function describeStep(step) {
  if (typeof step === "function") return step.label ?? "action";
  if (Array.isArray(step)) return step.join(" ");
  if (step.argv) return step.argv.join(" ") + (step.stdin !== undefined ? " < stdin" : "");
  if (step.http) return `${step.http.method ?? "GET"} ${step.http.path}`;
  if (step.serve) return `serve: ${step.serve.join(" ")}`;
  return "action";
}

function commandOf(step) {
  const argv = Array.isArray(step) ? step : (step.argv ?? step.serve);
  // The first word that is not an option, nor the value of a global option before the command.
  return (
    argv.find((word, i) => !word.startsWith("-") && !["--root", "--index"].includes(argv[i - 1])) ??
    "(none)"
  );
}

function capture(step, record, state) {
  for (const [name, pick] of Object.entries(step.capture ?? {})) {
    try {
      state.vars[name] = pick(record);
    } catch {
      // The placeholder then reads "<no name>", and the step that uses it fails on its own.
    }
  }
}

/** Runs one CLI step to its end. */
function runCommand(prefix, step, sandbox, state, timeout) {
  const argv = (Array.isArray(step) ? step : step.argv).map((word) =>
    resolvePlaceholders(word, state.vars),
  );
  const stdin = Array.isArray(step) ? undefined : step.stdin;
  const result = spawnSync(prefix[0], [...prefix.slice(1), ...argv], {
    cwd: join(sandbox.root, step.cwd ?? "repo"),
    env: { ...environment(sandbox.root, sandbox.bin), ...(step.env ?? {}) },
    input: stdin === undefined ? undefined : resolvePlaceholders(stdin, state.vars),
    stdio: [stdin === undefined ? "ignore" : "pipe", "pipe", "pipe"],
    timeout,
    killSignal: "SIGKILL",
    maxBuffer: 1 << 30,
  });
  const record = {
    kind: "command",
    expect: step.exit,
    timing: step.timing,
    exit: result.error
      ? `could not run: ${result.error.code ?? result.error.message}`
      : result.signal
        ? `signal ${result.signal}`
        : result.status,
    stdout: result.stdout?.toString("utf8") ?? "",
    stderr: result.stderr?.toString("utf8") ?? "",
  };
  // A service started in the background prints its address like a server in the foreground does.
  for (const [, port] of record.stdout.matchAll(SERVER_ADDRESS)) state.ports.push(Number(port));
  capture(step, record, state);
  return record;
}

/** One HTTP request with node:http, so a case decides every header, Host and Origin included. */
function runHttp(step, state) {
  const { method = "GET", path, headers = {}, body } = step.http;
  if (state.url === undefined)
    return Promise.resolve({ kind: "http", error: "no server is running" });
  const sent = Object.fromEntries(
    Object.entries(headers).map(([key, value]) => [key, resolvePlaceholders(value, state.vars)]),
  );
  const text = body === undefined ? undefined : resolvePlaceholders(body, state.vars);
  if (text !== undefined) sent["content-length"] = String(Buffer.byteLength(text));
  const { hostname, port } = new URL(state.url);
  return new Promise((resolve) => {
    const fail = (error) =>
      resolve({ kind: "http", error: `request failed: ${error.code ?? error.message}` });
    const request = httpRequest(
      {
        hostname,
        port,
        method,
        path: resolvePlaceholders(path, state.vars),
        headers: sent,
        agent: false,
        timeout: 60_000,
      },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("error", fail);
        response.on("end", () => {
          const record = {
            kind: "http",
            status: response.statusCode,
            headers: Object.fromEntries(
              COMPARED_HEADERS.filter((name) => response.headers[name] !== undefined).map(
                (name) => [name, response.headers[name]],
              ),
            ),
            body: Buffer.concat(chunks).toString("utf8"),
          };
          capture(step, record, state);
          resolve(record);
        });
      },
    );
    request.on("timeout", () => request.destroy(new Error("no answer in 60 s")));
    request.on("error", fail);
    request.end(text);
  });
}

/** Starts a server command, runs the steps in `during`, stops it, and records what it printed. */
async function runServer(prefix, step, sandbox, state, records, timeout) {
  const argv = step.serve.map((word) => resolvePlaceholders(word, state.vars));
  const child = spawn(prefix[0], [...prefix.slice(1), ...argv], {
    cwd: sandbox.repo,
    env: { ...environment(sandbox.root, sandbox.bin), ...(step.env ?? {}) },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  let exit;
  child.stdout.on("data", (chunk) => (stdout += chunk));
  child.stderr.on("data", (chunk) => (stderr += chunk));
  const closed = new Promise((resolve) => {
    child.on("error", (error) => {
      exit = `could not run: ${error.code ?? error.message}`;
      resolve();
    });
    child.on("close", (code, signal) => {
      exit ??= signal ? `signal ${signal}` : code;
      resolve();
    });
  });

  // The server is up when it has printed its address.
  const deadline = Date.now() + 60_000;
  let url;
  while (exit === undefined && Date.now() < deadline) {
    url = new RegExp(SERVER_ADDRESS.source).exec(stdout);
    if (url) break;
    await Promise.race([closed, new Promise((resolve) => setTimeout(resolve, 25))]);
  }
  const outerUrl = state.url;
  if (url) {
    state.url = url[0];
    state.ports.push(Number(url[1]));
    state.vars.port = url[1];
    for (const inner of step.during ?? [])
      await runStep(prefix, inner, sandbox, state, records, timeout);
  } else state.url = undefined;

  if (exit === undefined) {
    if (url && step.stop) await runStep(prefix, step.stop, sandbox, state, records, timeout);
    else child.kill("SIGINT");
    const killer = setTimeout(() => child.kill("SIGKILL"), 15_000);
    await closed;
    clearTimeout(killer);
  }
  state.url = outerUrl;
  records.push({
    step: describeStep(step),
    command: commandOf(step),
    kind: "server",
    started: url !== undefined,
    exit,
    stdout,
    stderr,
  });
}

async function runStep(prefix, step, sandbox, state, records, timeout) {
  if (typeof step === "function") {
    // An action of the harness itself (edit a file, commit): the same on both sides, nothing to compare.
    try {
      await step({
        root: sandbox.root,
        repo: sandbox.repo,
        vars: state.vars,
        last: records.at(-1),
        records,
      });
    } catch (error) {
      state.actionErrors.push(
        `${describeStep(step)} after step ${records.length}: ${error.message.split("\n")[0]}`,
      );
    }
    return;
  }
  if (step.serve) return runServer(prefix, step, sandbox, state, records, timeout);
  if (step.http)
    return void records.push({ step: describeStep(step), ...(await runHttp(step, state)) });
  records.push({
    step: describeStep(step),
    command: commandOf(step),
    ...runCommand(prefix, step, sandbox, state, timeout),
  });
}

async function runSide(prefix, testCase, run, keepAs) {
  const sandbox = makeSandbox(run, testCase.corpus);
  const state = { vars: {}, ports: [], url: undefined, actionErrors: [] };
  const records = [];
  const timeout = CORPORA[testCase.corpus].big ? BIG_STEP_TIMEOUT_MS : STEP_TIMEOUT_MS;
  if (testCase.needsBusyPort) state.vars.busyPort = String(run.busyPort);
  try {
    for (const step of testCase.steps)
      await runStep(prefix, step, sandbox, state, records, timeout);
  } finally {
    // A case that starts a background service names the commands that stop it.
    for (const step of testCase.cleanup ?? []) runCommand(prefix, step, sandbox, state, 30_000);
  }
  forceRemove(keepAs);
  mkdirSync(dirname(keepAs), { recursive: true });
  renameSync(sandbox.root, keepAs);
  return { records, dir: keepAs, ports: state.ports, actionErrors: state.actionErrors };
}

/**
 * Looks at what one side left on disk and finds the values that the rules "mkdtemp-suffix" and
 * "hash-of-a-file-that-holds-a-time" may replace: the folders with a random name that exist, and the
 * hashes of the written files whose text another rule changes.
 */
function scanSide(side, ctx) {
  const sideCtx = { ...ctx, ports: side.ports, randomNames: [], hashes: new Map() };
  if (ctx.raw) return sideCtx;
  const files = [];
  const visit = (rel) => {
    for (const entry of readdirSync(join(side.dir, rel), { withFileTypes: true })) {
      const path = rel ? `${rel}/${entry.name}` : entry.name;
      if (path === "repo/.git" || path === "patches") continue;
      if (RANDOM_NAME.test(entry.name)) sideCtx.randomNames.push(entry.name);
      if (entry.isDirectory()) visit(path);
      // The corpus itself is input: only what a command wrote can hold a time of this run.
      else if (entry.isFile() && (!path.startsWith("repo/") || path.startsWith("repo/.explainer/")))
        files.push(path);
    }
  };
  visit("");
  const scratch = { ...sideCtx, used: new Map() };
  for (const path of files) {
    const bytes = readFileSync(join(side.dir, path));
    const text = decodeUtf8(bytes);
    if (text !== undefined && normalise(text, scratch) !== text)
      sideCtx.hashes.set(
        createHash("sha256").update(bytes).digest("hex"),
        normalise(path, scratch),
      );
  }
  return sideCtx;
}

// ---------------------------------------------------------------------------------------------------
// Comparing
// ---------------------------------------------------------------------------------------------------
function normalise(text, ctx) {
  if (ctx.raw) return text;
  let out = text;
  for (const rule of RULES) {
    const next = rule.apply(out, ctx);
    if (next !== out) ctx.used.set(rule.name, (ctx.used.get(rule.name) ?? 0) + 1);
    out = next;
  }
  return out;
}

function decodeUtf8(buffer) {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(buffer);
  } catch {
    return undefined;
  }
}

/** Where two JSON values first differ, ignoring the order of object keys. Undefined when equal. */
function jsonDifference(a, b, path = "$") {
  if (a === b) return undefined;
  if (typeof a !== typeof b || a === null || b === null || typeof a !== "object")
    return `${path}: ${short(JSON.stringify(a))} vs ${short(JSON.stringify(b))}`;
  if (Array.isArray(a) !== Array.isArray(b)) return `${path}: an array vs an object`;
  if (Array.isArray(a)) {
    for (let i = 0; i < Math.min(a.length, b.length); i++) {
      const found = jsonDifference(a[i], b[i], `${path}[${i}]`);
      if (found) return found;
    }
    return a.length === b.length ? undefined : `${path}: ${a.length} vs ${b.length} items`;
  }
  for (const key of Object.keys(a)) {
    if (!(key in b)) return `${path}.${key}: only in A`;
    const found = jsonDifference(a[key], b[key], `${path}.${key}`);
    if (found) return found;
  }
  for (const key of Object.keys(b)) if (!(key in a)) return `${path}.${key}: only in B`;
  return undefined;
}

function short(text, width = 80) {
  if (text === undefined) return "undefined";
  return text.length <= width ? text : `${text.slice(0, width)}… (${text.length} chars)`;
}

/** For two texts that differ: are they the same JSON data? */
function jsonVerdict(a, b) {
  // A placeholder that stands for a number (a port, a pid, a time in ms) is not JSON: quote it.
  const quoted = (text) => text.replace(/(:\s*)(<[A-Z]+>)(?=\s*[,}\n])/g, '$1"$2"');
  let left, right;
  try {
    left = JSON.parse(quoted(a));
    right = JSON.parse(quoted(b));
  } catch {
    return undefined;
  }
  const difference = jsonDifference(left, right);
  return difference === undefined
    ? "as JSON: same data, different key order or spacing"
    : `as JSON: different data, first at ${difference}`;
}

/** One line of a diff, cut to a window around the column where the two sides part. */
function windowed(line, other) {
  if (line.length <= DIFF_WIDTH) return line;
  let column = 0;
  if (other !== undefined)
    while (column < line.length && column < other.length && line[column] === other[column])
      column++;
  const start = Math.max(0, column - 60);
  return `${start > 0 ? `…[column ${start + 1}] ` : ""}${line.slice(start, start + DIFF_WIDTH)}${start + DIFF_WIDTH < line.length ? `… (${line.length} chars)` : ""}`;
}

/** A short unified diff of the first place where two texts differ. */
function firstDiff(a, b) {
  if (a === `${b}\n`) return "A ends with a newline, B does not";
  if (b === `${a}\n`) return "B ends with a newline, A does not";
  const left = a.split("\n");
  const right = b.split("\n");
  let head = 0;
  while (head < left.length && head < right.length && left[head] === right[head]) head++;
  let tail = 0;
  while (
    tail < left.length - head &&
    tail < right.length - head &&
    left[left.length - 1 - tail] === right[right.length - 1 - tail]
  )
    tail++;
  const removed = left.slice(head, left.length - tail);
  const added = right.slice(head, right.length - tail);
  const out = [`@@ line ${head + 1} @@`];
  for (const line of left.slice(Math.max(0, head - 2), head)) out.push(`  ${windowed(line)}`);
  removed.slice(0, DIFF_LINES).forEach((line, i) => out.push(`- ${windowed(line, added[i])}`));
  if (removed.length > DIFF_LINES) out.push(`- … ${removed.length - DIFF_LINES} more lines of A`);
  added.slice(0, DIFF_LINES).forEach((line, i) => out.push(`+ ${windowed(line, removed[i])}`));
  if (added.length > DIFF_LINES) out.push(`+ … ${added.length - DIFF_LINES} more lines of B`);
  return out.join("\n");
}

/**
 * Every file, folder and link below `root`, by its normalised path. The contents of .git are left out.
 * Two names that differ only in a random part (two staged versions) are numbered in the order they were
 * made, so "(2)" names the same file on both sides.
 */
function walkTree(root, ctx) {
  const entries = new Map();
  const visit = (rel, prefix) => {
    const children = readdirSync(join(root, rel)).map((name) => ({
      name,
      shown: normalise(name, ctx),
      stat: lstatSync(join(root, rel, name)),
    }));
    children.sort(
      (x, y) =>
        (x.shown < y.shown ? -1 : x.shown > y.shown ? 1 : 0) ||
        x.stat.birthtimeMs - y.stat.birthtimeMs ||
        x.stat.mtimeMs - y.stat.mtimeMs,
    );
    for (const { name, shown, stat } of children) {
      const path = rel ? `${rel}/${name}` : name;
      if (path === "repo/.git") {
        // A command must not move a branch or stage a file either.
        const git = (...args) =>
          spawnSync("git", args, { cwd: join(root, "repo"), encoding: "utf8" }).stdout;
        entries.set("repo/.git (refs and status)", {
          type: "git",
          text: `${git("show-ref", "--head")}\n${git("status", "--porcelain=v1", "--branch")}`,
        });
        continue;
      }
      let key = prefix + shown;
      for (let n = 2; entries.has(key); n++) key = `${prefix}${shown} (${n})`;
      const entry = {
        abs: join(root, path),
        type: stat.isSymbolicLink()
          ? "link"
          : stat.isDirectory()
            ? "folder"
            : stat.isFile()
              ? "file"
              : "other",
        mode: (stat.mode & 0o777).toString(8),
        size: stat.size,
        mtimeMs: stat.mtimeMs,
      };
      if (entry.type === "link") entry.target = normalise(readlinkSync(entry.abs), ctx);
      entries.set(key, entry);
      if (entry.type === "folder") visit(path, `${key}/`);
    }
  };
  visit("", "");
  return entries;
}

function compareTrees(a, b, template, ctxA, ctxB, ignore, allowedHere, cli, toolFiles) {
  const left = walkTree(a.dir, ctxA);
  const right = walkTree(b.dir, ctxB);
  const differences = [];
  let written = 0;
  // The files an allowance covers leave the byte comparison and go to its own.
  const covered = new Set();
  let toolFilesLeftOut = 0;
  for (const allowance of allowedHere ? ALLOWANCES : []) {
    if (!allowance.covers) continue;
    const take = (entries) =>
      new Map(
        [...entries].filter(
          ([path, entry]) =>
            entry.type === "file" && !covered.has(path) && allowance.covers(path, entries),
        ),
      );
    const mine = [take(left), take(right)];
    if (mine[0].size + mine[1].size === 0) continue;
    allowedHere.add(allowance.name);
    differences.push(...allowance.compare(...mine, cli));
    for (const path of [...mine[0].keys(), ...mine[1].keys()]) covered.add(path);
  }
  const templateStat = (entry, side) => {
    const rel = entry.abs.slice(side.dir.length + 1);
    if (!rel.startsWith("repo/")) return rel.startsWith("patches/") ? "input" : undefined;
    try {
      return lstatSync(join(template, rel.slice(5)));
    } catch {
      return undefined;
    }
  };
  for (const [path, entry] of left) {
    if (entry.type === "file") {
      const before = templateStat(entry, a);
      if (
        before === undefined ||
        (before !== "input" && (before.size !== entry.size || before.mtimeMs !== entry.mtimeMs))
      )
        written++;
    }
    if (toolFiles?.test(path)) {
      if (entry.type === "file") toolFilesLeftOut++;
      continue;
    }
    if (ignore?.test(path) || covered.has(path)) continue;
    const other = right.get(path);
    if (other === undefined) {
      differences.push({ path, what: `only A has this ${entry.type}` });
      continue;
    }
    if (entry.type !== other.type) {
      differences.push({ path, what: `A has a ${entry.type}, B a ${other.type}` });
      continue;
    }
    if (entry.type === "git") {
      if (entry.text !== other.text)
        differences.push({
          path,
          what: "git refs or status differ",
          diff: firstDiff(entry.text, other.text),
        });
      continue;
    }
    if (entry.mode !== other.mode && entry.type !== "link")
      differences.push({ path, what: `mode ${entry.mode} in A, ${other.mode} in B` });
    if (entry.type === "link" && entry.target !== other.target)
      differences.push({ path, what: `link to ${entry.target} in A, to ${other.target} in B` });
    if (entry.type !== "file") continue;
    const x = readFileSync(entry.abs);
    const y = readFileSync(other.abs);
    if (x.equals(y)) continue;
    const xText = decodeUtf8(x);
    const yText = decodeUtf8(y);
    if (xText === undefined || yText === undefined) {
      differences.push({
        path,
        what: `binary content differs (${x.length} and ${y.length} bytes)`,
      });
      continue;
    }
    const xNorm = normalise(xText, ctxA);
    const yNorm = normalise(yText, ctxB);
    if (xNorm === yNorm) continue;
    const verdict = path.endsWith(".json") ? jsonVerdict(xNorm, yNorm) : undefined;
    differences.push({
      path,
      what: `content differs${verdict ? ` (${verdict})` : ""}`,
      diff: firstDiff(xNorm, yNorm),
    });
  }
  for (const [path, entry] of right)
    if (!left.has(path) && !ignore?.test(path) && !covered.has(path) && !toolFiles?.test(path))
      differences.push({ path, what: `only B has this ${entry.type}` });
  return { differences, written, toolFilesLeftOut };
}

/** A JavaScript stack trace, a signal or an exit code outside 0, 1 and 2: the oracle itself broke. */
function crashOf(record) {
  if (record.kind !== "command" && record.kind !== "server") return undefined;
  if (typeof record.exit === "string") return record.exit;
  if (/^\s+at .+(?:\(|\s)(?:file:\/\/|node:)[^\s]*:\d+:\d+\)?$/m.test(record.stderr))
    return "a JavaScript stack trace on stderr";
  if (/\b(?:TypeError|ReferenceError|RangeError|SyntaxError): /.test(record.stderr))
    return "an uncaught JavaScript error on stderr";
  // 130 is Ctrl+C: how a server step is stopped.
  if (![0, 1, 2].includes(record.exit) && !(record.kind === "server" && record.exit === 130))
    return `exit code ${record.exit}`;
  return undefined;
}

function compareRecords(a, b, ctxA, ctxB, allowedHere) {
  const steps = [];
  for (let i = 0; i < Math.max(a.records.length, b.records.length); i++) {
    const left = a.records[i];
    const right = b.records[i];
    const step = {
      index: i + 1,
      step: (left ?? right).step,
      command: (left ?? right).command,
      differences: [],
    };
    steps.push(step);
    if (!left || !right) {
      step.differences.push({ what: `only ${left ? "A" : "B"} ran this step` });
      continue;
    }
    const fields =
      left.kind === "http"
        ? ["error", "status", "headers", "body"]
        : ["error", "exit", "stdout", "stderr"];
    if (left.kind === "server") fields.unshift("started");
    step.a = {};
    step.b = {};
    for (const field of fields) {
      const text = (record, ctx, side) => {
        const value = record[field];
        if (value === undefined) return undefined;
        const out = allowOutput(
          normalise(typeof value === "string" ? value : JSON.stringify(value, null, 1), ctx),
          side,
          record.command,
          ["stdout", "stderr"].includes(field) ? allowedHere : undefined,
        );
        // A part of stdout that the case marks as decided by timing in the oracle itself. It is cut after
        // the rules ran, so a rule that reads a whole line (`pid: 123`) still sees it.
        return field === "stdout" && left.timing ? out.replace(left.timing, "<TIMING>") : out;
      };
      const x = text(left, ctxA, "a");
      const y = text(right, ctxB, "b");
      step.a[field] = x;
      step.b[field] = y;
      if (x === y) continue;
      const difference = { what: `${field} differs` };
      if (
        ["stdout", "stderr", "body", "headers"].includes(field) &&
        x !== undefined &&
        y !== undefined
      ) {
        const verdict = jsonVerdict(x, y);
        if (verdict) difference.what += ` (${verdict})`;
        difference.diff = firstDiff(x, y);
      } else difference.what += `: A ${short(String(x))}, B ${short(String(y))}`;
      step.differences.push(difference);
    }
    if (left.timing) step.timing = String(left.timing);
    const crash = crashOf(left);
    if (crash) step.oracleCrash = crash;
    else if (left.expect !== undefined && left.exit !== left.expect)
      step.surprise = `the case expects exit ${left.expect}, A ended with ${left.exit}`;
  }
  return steps;
}

// ---------------------------------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------------------------------
function indent(text, by = "      ") {
  return text
    .split("\n")
    .map((line) => by + line)
    .join("\n");
}

function capped(text) {
  if (typeof text !== "string" || text.length <= REPORT_TEXT_CAP) return text;
  return `${text.slice(0, REPORT_TEXT_CAP)}\n… cut: ${text.length} chars, sha256 ${createHash("sha256").update(text).digest("hex")}`;
}

function listCases(cases) {
  const perCommand = new Map();
  let steps = 0;
  const count = (step, caseName, depth) => {
    if (typeof step === "function") return;
    steps++;
    console.log(`${"  ".repeat(depth)}${describeStep(step)}`);
    if (step.http) return;
    const command = commandOf(step);
    const entry = perCommand.get(command) ?? { steps: 0, requests: 0, cases: new Set() };
    entry.steps++;
    entry.requests += (step.during ?? []).filter((inner) => inner.http).length;
    entry.cases.add(caseName);
    perCommand.set(command, entry);
    for (const inner of step.during ?? []) count(inner, caseName, depth + 1);
    if (step.stop) count(step.stop, caseName, depth + 1);
  };
  for (const testCase of cases) {
    console.log(`${testCase.name}  [${testCase.corpus}]`);
    for (const step of testCase.steps) count(step, testCase.name, 2);
  }
  console.log(`\n${cases.length} cases, ${steps} compared steps`);
  console.log("\ncommand      cases  steps  HTTP requests");
  for (const [command, entry] of [...perCommand].sort((x, y) => (x[0] < y[0] ? -1 : 1)))
    console.log(
      `${command.padEnd(12)} ${String(entry.cases.size).padStart(5)}  ${String(entry.steps).padStart(5)}  ${entry.requests || ""}`,
    );
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const cases = CASES.filter(
    (testCase) =>
      (!opts.filter || opts.filter.test(testCase.name)) &&
      (!opts.corpus || opts.corpus.includes(testCase.corpus)) &&
      (opts.withPrecise || testCase.group !== "precise"),
  );
  if (opts.list) return listCases(cases);
  if (cases.length === 0) usage("no case matches");

  const a = words(opts.a);
  const b = words(opts.b);
  if (a.length === 0 || b.length === 0) usage("empty command");
  const run = {
    dir: mkdtempSync(join(tmpdir(), "xpl-parity-")),
    corpora: new Map(),
    startedAt: Date.now(),
  };
  run.bin = makeBin(join(run.dir, "bin"));
  // A port that stays taken for the whole run, for the cases that ask for a busy one.
  const blocker = createServer();
  await new Promise((resolve) => blocker.listen(0, "127.0.0.1", resolve));
  run.busyPort = blocker.address().port;

  console.log(`A (oracle): ${opts.a}\nB:          ${opts.b}\nwork folder: ${run.dir}`);
  if (opts.raw) console.log("normalisation is OFF (--raw)");
  if (!opts.allowances)
    console.log(
      `allowances are OFF (${opts.a === opts.b ? "A and B are the same command" : "--no-allowances"})`,
    );
  if (opts.ignoreFiles) console.log(`written files NOT compared: ${opts.ignoreFiles}`);
  console.log("");
  const skipped = [];
  for (const name of new Set(cases.map((testCase) => testCase.corpus))) {
    const dir = join(run.dir, "corpora", name);
    const note = prepareCorpus(name, dir);
    if (note === undefined) skipped.push(name);
    else run.corpora.set(name, { dir, note });
  }
  for (const [name, corpus] of run.corpora) console.log(`corpus ${name}: ${corpus.note}`);
  for (const name of skipped)
    console.log(`corpus ${name}: not on this machine, its cases are skipped`);
  console.log("");

  const used = new Map();
  const allowed = opts.allowances ? new Map() : undefined;
  const results = [];
  const crashes = [];
  const surprises = [];
  let comparedSteps = 0;
  let timingSteps = 0;
  for (const testCase of cases) {
    if (!run.corpora.has(testCase.corpus)) {
      results.push({ name: testCase.name, corpus: testCase.corpus, status: "skipped" });
      continue;
    }
    const started = Date.now();
    const keepDir = join(run.dir, "cases", testCase.name.replace(/[^\w.-]+/g, "_"));
    const sideA = await runSide(a, testCase, run, join(keepDir, "a"));
    const sideB = await runSide(b, testCase, run, join(keepDir, "b"));
    const ctx = { startedAt: run.startedAt, endedAt: Date.now(), used, raw: opts.raw };
    const ctxA = scanSide(sideA, ctx);
    const ctxB = scanSide(sideB, ctx);
    const allowedHere = allowed && new Set();
    const steps = compareRecords(sideA, sideB, ctxA, ctxB, allowedHere);
    const tree = compareTrees(
      sideA,
      sideB,
      run.corpora.get(testCase.corpus).dir,
      ctxA,
      ctxB,
      opts.ignoreFiles,
      allowedHere,
      { a: a.at(-1), b: b.at(-1) },
      testCase.toolFiles,
    );
    for (const name of allowedHere ?? []) allowed.set(name, (allowed.get(name) ?? 0) + 1);
    comparedSteps += steps.length;
    timingSteps += steps.filter((step) => step.timing).length;
    const failedSteps = steps.filter((step) => step.differences.length > 0);
    // An action that fails on A is a mistake in the case. One that fails only on B could not use what B
    // wrote (it parses the output of a step before it).
    const actionOnlyB = sideB.actionErrors.filter((error) => !sideA.actionErrors.includes(error));
    const status =
      failedSteps.length === 0 && tree.differences.length === 0 && actionOnlyB.length === 0
        ? "pass"
        : "fail";
    for (const step of steps) {
      if (step.oracleCrash)
        crashes.push({
          case: testCase.name,
          step: step.step,
          crash: step.oracleCrash,
          stderr: short(step.a.stderr ?? "", 600),
        });
      if (step.surprise)
        surprises.push({
          case: testCase.name,
          step: step.step,
          surprise: step.surprise,
          stderr: short(step.a.stderr ?? "", 300),
        });
    }
    for (const error of sideA.actionErrors)
      surprises.push({ case: testCase.name, step: "harness action", surprise: error, stderr: "" });
    results.push({
      name: testCase.name,
      corpus: testCase.corpus,
      status,
      ms: Date.now() - started,
      filesWritten: tree.written,
      toolFilesLeftOut: tree.toolFilesLeftOut,
      steps,
      files: tree.differences,
      actionErrors: { a: sideA.actionErrors, b: sideB.actionErrors },
    });

    const size = `${steps.length} steps, ${tree.written} files written${tree.toolFilesLeftOut ? ` (${tree.toolFilesLeftOut} of third-party tools not compared)` : ""}, ${((Date.now() - started) / 1000).toFixed(1)} s`;
    if (status === "pass") console.log(`pass  ${testCase.name}  (${size})`);
    else {
      const first = failedSteps[0];
      const where = first
        ? `step ${first.index} of ${steps.length} \`${short(first.step, 100)}\`: ${first.differences.map((d) => d.what.split("\n")[0]).join("; ")}${failedSteps.length > 1 ? `; ${failedSteps.length - 1} more steps differ` : ""}`
        : tree.differences.length > 0
          ? `every step agrees, ${tree.differences.length} files differ`
          : `a harness action failed on B only: ${actionOnlyB[0]}`;
      console.log(`FAIL  ${testCase.name}  (${size})\n      ${where}`);
      const diff = first?.differences.find((d) => d.diff)?.diff;
      if (diff) console.log(indent(diff));
      if (tree.differences.length > 0) {
        const file = tree.differences[0];
        console.log(
          `      files: ${tree.differences.length} differ, first ${file.path}: ${file.what}`,
        );
        if (!diff && file.diff) console.log(indent(file.diff));
      }
    }
    if (opts.show)
      for (const record of sideA.records)
        console.log(
          indent(
            `--- ${record.step}\n${record.kind === "http" ? `${record.error ?? record.status} ${JSON.stringify(record.headers)}\n${short(record.body ?? "", 1500)}` : `exit ${record.exit}\n${short(record.stdout, 3000)}${record.stderr ? `\n[stderr]\n${short(record.stderr, 1500)}` : ""}`}`,
            "    | ",
          ),
        );
    if (!opts.keep) forceRemove(keepDir);
  }
  blocker.close();

  const passed = results.filter((result) => result.status === "pass").length;
  const failed = results.filter((result) => result.status === "fail").length;
  const skippedCases = results.filter((result) => result.status === "skipped").length;
  console.log("");
  if (crashes.length > 0) {
    console.log(`oracle crashes (${crashes.length}): A itself broke on these steps`);
    for (const crash of crashes)
      console.log(
        `  ${crash.case}: \`${short(crash.step, 100)}\`: ${crash.crash}\n${indent(crash.stderr)}`,
      );
    console.log("");
  }
  if (surprises.length > 0) {
    console.log(
      `oracle surprises (${surprises.length}): A did not do what the case says, so the case tests something else than it claims. Fix the case.`,
    );
    for (const surprise of surprises)
      console.log(
        `  ${surprise.case}: \`${short(surprise.step, 100)}\`: ${surprise.surprise}${surprise.stderr ? `\n${indent(surprise.stderr)}` : ""}`,
      );
    console.log("");
  }
  console.log(
    `normalisation rules used (and the number of texts each changed): ${[...used].map(([name, count]) => `${name} (${count})`).join(", ") || "none"}`,
  );
  if (allowed)
    console.log(
      `allowances used (PORTING.md decision, and the number of cases each covered): ${
        ALLOWANCES.filter((allowance) => allowed.has(allowance.name))
          .map(
            (allowance) =>
              `${allowance.name} [${allowance.decision}] (${allowed.get(allowance.name)})`,
          )
          .join(", ") || "none"
      }`,
    );
  console.log(
    `${passed} passed, ${failed} failed${skippedCases ? `, ${skippedCases} skipped` : ""} of ${results.length} cases; ${comparedSteps} steps compared${timingSteps ? ` (${timingSteps} with a part marked \`timing\` in cases.mjs and not compared)` : ""}; ${crashes.length} oracle crashes, ${surprises.length} oracle surprises; ${((Date.now() - run.startedAt) / 1000).toFixed(0)} s`,
  );
  if (opts.json) {
    const report = {
      a: opts.a,
      b: opts.b,
      corpora: Object.fromEntries([...run.corpora].map(([name, corpus]) => [name, corpus.note])),
      rules: RULES.map((rule) => rule.name),
      rulesUsed: Object.fromEntries(used),
      allowances: ALLOWANCES.map(({ name, decision }) => ({ name, decision })),
      allowancesUsed: allowed ? Object.fromEntries(allowed) : "off",
      ignoredFiles: opts.ignoreFiles?.source,
      totals: {
        cases: results.length,
        passed,
        failed,
        skipped: skippedCases,
        steps: comparedSteps,
      },
      oracleCrashes: crashes,
      oracleSurprises: surprises,
      cases: results,
    };
    writeFileSync(opts.json, JSON.stringify(report, (key, value) => capped(value), 1) + "\n");
    console.log(`report: ${opts.json}`);
  }
  if (opts.keep) console.log(`kept: ${join(run.dir, "cases")} (a/ and b/ per case)`);
  else forceRemove(run.dir);
  process.exit(failed > 0 || surprises.length > 0 ? 1 : 0);
}

await main();
