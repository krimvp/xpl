/**
 * Writes `tools.json`: what TypeScript does with made-up tools on `PATH`.
 *
 *   commands   `runCommand` on small shell commands: exit codes, output, signals, timeouts, commands that
 *              cannot be started
 *   tools      `runScipTypescript`, `runScipPython` and `runScipGo` with the real `runCommand` and a fake
 *              `npx` or `go` in a directory that is first on `PATH`. The fake writes down how it was called
 *              (directory, arguments, environment, the JSON files it was given, the tree it stands in) and
 *              then plays the tool. The record holds that log and what the run returned.
 *
 *   npx tsx tools.mts <golden directory>/scip
 *
 * Run by `regenerate.sh`, from a checkout with `node_modules` (XPL_REPO). tests/scip_run.rs builds the same
 * directories, runs the port and compares.
 */
import { createHash } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const [outDir] = process.argv.slice(2) as [string];
const run = await import(path.join(repo, "packages/indexer/src/scip/run.ts"));
const { encodeIndex } = await import(path.join(repo, "packages/indexer/test/scip-encode.ts"));

const sha = (text: string) => createHash("sha256").update(text).digest("hex");

/** JSON with the keys of every object sorted. */
function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object")
    return `{${Object.keys(value)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${canonical((value as any)[k])}`)
      .join(",")}}`;
  return JSON.stringify(value);
}

/** A fresh directory with `root/`, `temp/` and `bin/`. */
function workDir(): string {
  const dir = realpathSync(mkdtempSync(path.join(tmpdir(), "xpl-tools-")));
  for (const name of ["root", "temp", "bin"]) mkdirSync(path.join(dir, name));
  return dir;
}

/** The paths of this run are named, so that the record is the same on every machine. */
function named(text: string, work: string): string {
  return text
    .split(work)
    .join("$WORK")
    .replace(/xpl-scip-[A-Za-z0-9]{6}/g, "xpl-scip-$R");
}

const placed = (text: string, work: string) => text.split("$WORK").join(work);

// ─── runCommand ───────────────────────────────────────────────────────────────────────────────────

interface CommandCase {
  name: string;
  command: string;
  args: string[];
  /** Relative to the work directory (default: the work directory itself). */
  cwd?: string;
  env?: Record<string, string>;
  /** A number, or one of "NaN", "Infinity". */
  timeoutMs: number | string;
  /** Files of the work directory: content, and the mode when it is not 0644. */
  files?: Record<string, [string, number?]>;
}

const sh = (script: string) => ["-c", script];
const PATH = "/usr/local/bin:/usr/bin:/bin";

const commandCases: CommandCase[] = [
  {
    name: "exit code and both streams",
    command: "sh",
    args: sh("echo to stdout; echo to stderr >&2; exit 3"),
    timeoutMs: 20000,
  },
  { name: "no output", command: "sh", args: sh("exit 0"), timeoutMs: 20000 },
  { name: "killed by its own signal", command: "sh", args: sh("echo before; kill -9 $$"), timeoutMs: 20000 },
  { name: "exit code 255", command: "sh", args: sh("exit 255"), timeoutMs: 20000 },
  {
    name: "arguments are not split or expanded",
    command: "sh",
    args: ["-c", 'for a in "$@"; do echo "[$a]"; done', "sh", "a b", "$HOME", "*", "", "'q'", "é 🚀"],
    timeoutMs: 20000,
  },
  {
    name: "the environment is the one given, nothing else",
    command: "sh",
    args: sh("env | grep -v -e '^PWD=' -e '^OLDPWD=' -e '^SHLVL=' -e '^_=' | sort"),
    env: { PATH, XPL_PROBE: "yes", EMPTY: "", "SPACED OUT": "a b" },
    timeoutMs: 20000,
  },
  {
    name: "an environment without PATH still finds sh",
    command: "sh",
    args: sh("echo found"),
    env: {},
    timeoutMs: 20000,
  },
  { name: "the working directory", command: "sh", args: sh("pwd -P"), cwd: "root", timeoutMs: 20000 },
  { name: "multibyte output", command: "sh", args: sh("printf 'h\\303\\251llo \\360\\237\\232\\200\\n'"), timeoutMs: 20000 },
  { name: "bytes that are not UTF-8", command: "sh", args: sh("printf 'a\\377b\\300\\200c'"), timeoutMs: 20000 },
  {
    name: "only the tail of chatty output",
    command: "sh",
    args: sh("head -c 2000000 /dev/zero | tr '\\0' x; printf 'THE END'; printf 'err' >&2"),
    timeoutMs: 20000,
  },
  {
    name: "exactly the cap",
    command: "sh",
    args: sh("head -c 262144 /dev/zero | tr '\\0' y"),
    timeoutMs: 20000,
  },
  { name: "stdin is closed", command: "sh", args: sh("cat; echo done"), timeoutMs: 20000 },
  {
    name: "waits for a descendant that holds the output open",
    command: "sh",
    args: sh("(sleep 0.4; echo late) & echo early"),
    timeoutMs: 20000,
  },
  { name: "a timeout", command: "sh", args: sh("echo started; sleep 30"), timeoutMs: 300 },
  {
    name: "a timeout kills what the tool started",
    command: "sh",
    args: sh("sleep 30 & sleep 30 & echo two; wait"),
    timeoutMs: 300,
  },
  {
    name: "a tool that ignores SIGTERM is killed after the grace period",
    command: "sh",
    args: sh("trap '' TERM; echo deaf; sleep 30; echo woke"),
    timeoutMs: 200,
  },
  {
    name: "a deaf descendant that holds the output open is killed after the grace period",
    command: "sh",
    args: sh("(trap '' TERM; sleep 30; echo woke) & echo started; sleep 30"),
    timeoutMs: 200,
  },
  {
    name: "a tool that exits by itself on SIGTERM",
    command: "sh",
    args: sh("trap 'echo bye; exit 7' TERM; echo started; sleep 30 & wait"),
    timeoutMs: 200,
  },
  { name: "a timeout of zero", command: "sh", args: sh("sleep 5; echo late"), timeoutMs: 0 },
  { name: "a negative timeout", command: "sh", args: sh("sleep 5; echo late"), timeoutMs: -5 },
  { name: "a timeout that is not a number", command: "sh", args: sh("sleep 5; echo late"), timeoutMs: "NaN" },
  { name: "an endless timeout", command: "sh", args: sh("sleep 5; echo late"), timeoutMs: "Infinity" },
  { name: "a timeout past 2^31 ms", command: "sh", args: sh("sleep 5; echo late"), timeoutMs: 2147483648 },
  { name: "the longest timeout", command: "sh", args: sh("echo quick"), timeoutMs: 2147483647 },
  { name: "a fraction of a millisecond", command: "sh", args: sh("sleep 5; echo late"), timeoutMs: 0.4 },
  { name: "a command that is not there", command: "xpl-no-such-command-anywhere", args: [], timeoutMs: 20000 },
  { name: "a path that is not there", command: "./bin/nope", args: [], timeoutMs: 20000 },
  {
    name: "a file that may not be executed",
    command: "./bin/plain",
    args: [],
    files: { "bin/plain": ["#!/bin/sh\necho ran\n"] },
    timeoutMs: 20000,
  },
  { name: "a directory", command: "./bin", args: [], timeoutMs: 20000 },
  {
    name: "a script without a first line that names its interpreter",
    command: "./bin/bare",
    args: ["one"],
    files: { "bin/bare": ['echo "bare $1"\n', 0o755] },
    timeoutMs: 20000,
  },
  {
    name: "a script whose interpreter is not there",
    command: "./bin/lost",
    args: [],
    files: { "bin/lost": ["#!/no/such/interpreter\n", 0o755] },
    timeoutMs: 20000,
  },
  { name: "a working directory that is not there", command: "sh", args: sh("echo ran"), cwd: "gone", timeoutMs: 20000 },
  {
    name: "a working directory that is a file",
    command: "sh",
    args: sh("echo ran"),
    cwd: "bin/plain",
    files: { "bin/plain": ["x"] },
    timeoutMs: 20000,
  },
  {
    name: "found on the PATH of the given environment",
    command: "xpl-fake",
    args: ["a"],
    env: { PATH: `$WORK/bin:${PATH}` },
    files: { "bin/xpl-fake": ['#!/bin/sh\necho "fake $1"\n', 0o755] },
    timeoutMs: 20000,
  },
  {
    name: "on the PATH but not executable",
    command: "xpl-fake",
    args: [],
    env: { PATH: `$WORK/bin:${PATH}` },
    files: { "bin/xpl-fake": ["#!/bin/sh\necho ran\n"] },
    timeoutMs: 20000,
  },
  {
    name: "the first executable on the PATH wins over a plain file before it",
    command: "xpl-fake",
    args: [],
    env: { PATH: `$WORK/bin:$WORK/root:${PATH}` },
    files: { "bin/xpl-fake": ["#!/bin/sh\necho first\n"], "root/xpl-fake": ["#!/bin/sh\necho second\n", 0o755] },
    timeoutMs: 20000,
  },
];

function writeFiles(work: string, files: Record<string, [string, number?]> | undefined): void {
  for (const [file, [content, mode]] of Object.entries(files ?? {})) {
    const abs = path.join(work, file);
    mkdirSync(path.dirname(abs), { recursive: true });
    writeFileSync(abs, placed(content, work));
    chmodSync(abs, mode ?? 0o644);
  }
}

const timeoutOf = (value: number | string): number => (typeof value === "number" ? value : Number(value));

/** What `runCommand` gave: long output as its length in UTF-16 units and a hash. */
function shown(text: string, work: string): unknown {
  const value = named(text, work);
  return value.length > 2000 ? { length: value.length, sha: sha(value), end: value.slice(-20) } : value;
}

async function commands() {
  const rows = [];
  for (const one of commandCases) {
    const work = workDir();
    writeFiles(work, one.files);
    const env = one.env
      ? Object.fromEntries(Object.entries(one.env).map(([k, v]) => [k, placed(v, work)]))
      : { PATH };
    let outcome: unknown;
    try {
      const result = await run.runCommand(one.command, one.args, {
        cwd: path.join(work, one.cwd ?? ""),
        env,
        timeoutMs: timeoutOf(one.timeoutMs),
      });
      outcome = {
        code: result.code,
        stdout: shown(result.stdout, work),
        stderr: shown(result.stderr, work),
        timedOut: result.timedOut,
      };
    } catch (error) {
      outcome = { error: named((error as Error).message, work) };
    }
    rows.push({ ...one, result: outcome });
    rmSync(work, { recursive: true, force: true });
  }
  return rows;
}

// ─── The tools ────────────────────────────────────────────────────────────────────────────────────

/**
 * The start of every fake tool: write down the call, and find `--output`. `$bin/log` gets one line per fact;
 * a JSON file among the arguments and the tree under the working directory are written down too.
 */
const HEAD = `#!/bin/sh
bin="$(cd "$(dirname "$0")" && pwd -P)"
n=$(cat "$bin/calls" 2>/dev/null || echo 0)
echo $((n + 1)) > "$bin/calls"
{
  echo "call=$n"
  echo "tool=$(basename "$0")"
  echo "cwd=$(pwd -P)"
  for a in "$@"; do echo "arg=$a"; done
  env | grep -v -e '^PWD=' -e '^OLDPWD=' -e '^SHLVL=' -e '^_=' | sort | sed 's/^/env=/'
  for a in "$@"; do
    case "$a" in *.json) [ -f "$a" ] && sed "s|^|file $a: |" "$a" && echo;; esac
  done
  find . \\( -type f -o -type l \\) | sort | sed 's/^/tree=/'
  for f in go.mod go.work ../go.work; do [ -f "$f" ] && sed "s|^|file $f: |" "$f"; done
} >> "$bin/log"
out=""; prev=""
for a in "$@"; do [ "$prev" = "--output" ] && out="$a"; prev="$a"; done
`;
/** Write the n-th prepared index (`index-<n>.scip`, else `index.scip`) to `--output`. */
const WRITE = `if [ -f "$bin/index-$n.scip" ]; then cp "$bin/index-$n.scip" "$out"; else cp "$bin/index.scip" "$out"; fi
`;

interface ToolCase {
  name: string;
  tool: "typescript" | "python" | "go";
  /** Files of the repository. A value that starts with `-> ` is a symlink to the rest. */
  repository: Record<string, string>;
  /** The indexed files: path and language. */
  files: [string, string][];
  /** Files of `bin/`: content, and the mode when it is not 0755. */
  bin: Record<string, [string, number?]>;
  /** Indexes the fake can write: `bin/<name>` gets the encoded spec. */
  indexes?: Record<string, unknown>;
  env: Record<string, string>;
  timeoutMs: number;
  /** The root handed to the runner, relative to the work directory (default `root`). */
  root?: string;
  /** No `tempRoot`: the temp directory of the system is used (TMPDIR of this process). */
  systemTemp?: boolean;
}

const toolPath = `$WORK/bin:${PATH}`;
const doc = (file: string) => ({ path: file });
const tsIndex = (...paths: string[]) => ({
  tool: { name: "scip-typescript", version: "0.4.0" },
  projectRoot: "file:///somewhere/else",
  documents: paths.map(doc),
});

const toolCases: ToolCase[] = [
  {
    name: "scip-typescript: one tsconfig project",
    tool: "typescript",
    repository: { "tsconfig.json": "{}", "src/a.ts": "export const a = 1;\n" },
    files: [
      ["tsconfig.json", "json"],
      ["src/a.ts", "typescript"],
    ],
    bin: { npx: [HEAD + WRITE + 'echo "Warning: something odd" >&2\necho done\n'] },
    indexes: { "index.scip": tsIndex("src/a.ts") },
    env: { PATH: toolPath, HOME: "$WORK" },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: a monorepo, a jsconfig and files no project covers",
    tool: "typescript",
    repository: {
      "tsconfig.json": "{}",
      "a/tsconfig.json": "{}",
      "a/x.ts": "",
      "web/jsconfig.json": "{}",
      "web/y.js": "",
      "scripts/b.js": "",
      "node_modules/dep/tsconfig.json": "{}",
      "z.ts": "",
    },
    files: [
      ["a/tsconfig.json", "json"],
      ["web/jsconfig.json", "json"],
      ["tsconfig.json", "json"],
      ["node_modules/dep/tsconfig.json", "json"],
      ["a/x.ts", "typescript"],
      ["web/y.js", "javascript"],
      ["z.ts", "typescript"],
      ["scripts/b.js", "javascript"],
      ["notes.md", "text"],
    ],
    bin: { npx: [HEAD + WRITE] },
    indexes: { "index-0.scip": tsIndex("a/x.ts", "web/y.js", "z.ts"), "index-1.scip": tsIndex("scripts/b.js") },
    env: { PATH: toolPath, NODE_OPTIONS: "--no-warnings", NO_COLOR: "0", npm_config_fund: "true" },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: no tsconfig at all",
    tool: "typescript",
    repository: { "a.ts": "", "b.js": "", "c.tsx": "", "x.py": "" },
    files: [
      ["a.ts", "typescript"],
      ["b.js", "javascript"],
      ["c.tsx", "tsx"],
      ["x.py", "python"],
    ],
    bin: { npx: [HEAD + WRITE] },
    indexes: { "index.scip": tsIndex("a.ts", "b.js", "c.tsx") },
    env: { PATH: toolPath, NODE_OPTIONS: "--max-old-space-size=16000" },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the projects fail, the second pass covers everything",
    tool: "typescript",
    repository: { "tsconfig.json": '{"extends":"@sourcegraph/tsconfig"}', "src/a.ts": "", "b.js": "" },
    files: [
      ["tsconfig.json", "json"],
      ["src/a.ts", "typescript"],
      ["b.js", "javascript"],
    ],
    bin: {
      npx: [
        HEAD +
          `if [ "$n" = 0 ]; then echo "error TS6053: File '@sourcegraph/tsconfig' not found." >&2; echo "error: no files got indexed"; exit 1; fi\n` +
          WRITE,
      ],
    },
    indexes: { "index.scip": tsIndex("src/a.ts", "b.js") },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: both passes fail",
    tool: "typescript",
    repository: { "tsconfig.json": "{}", "a.ts": "" },
    files: [
      ["tsconfig.json", "json"],
      ["a.ts", "typescript"],
    ],
    bin: { npx: [HEAD + 'echo "failure $n" >&2\necho "said on stdout"\nexit $((n + 2))\n'] },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the second pass fails, the first is kept",
    tool: "typescript",
    repository: { "tsconfig.json": "{}", "src/a.ts": "", "scripts/b.ts": "" },
    files: [
      ["tsconfig.json", "json"],
      ["src/a.ts", "typescript"],
      ["scripts/b.ts", "typescript"],
    ],
    bin: { npx: [HEAD + 'if [ "$n" = 1 ]; then echo "boom in b" >&2; echo "second line" >&2; exit 1; fi\n' + WRITE] },
    indexes: { "index.scip": tsIndex("src/a.ts") },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: thirty lines of output before a failure",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: {
      npx: [
        HEAD +
          'i=0; while [ $i -lt 30 ]; do echo "  line $i  " >&2; i=$((i + 1)); done\nprintf "one\\r\\n\\r\\ntwo\\rthree\\n"\nexit 1\n',
      ],
    },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: no npx on PATH",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: {},
    env: { PATH: "$WORK/bin" },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: an npx that may not be executed",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + WRITE, 0o644] },
    env: { PATH: "$WORK/bin" },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the tool runs past its timeout",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + "sleep 30\n" + WRITE] },
    indexes: { "index.scip": tsIndex() },
    env: { PATH: toolPath },
    timeoutMs: 1600,
  },
  {
    name: "scip-typescript: the tool is killed by a signal",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + "echo dying >&2\nkill -9 $$\n"] },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: no index is written",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + "echo fine\n"] },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the index is damaged",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + "printf '\\022\\177\\001' > \"$out\"\n"] },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the index is a directory",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + 'mkdir "$out"\n'] },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the tool leaves files it cannot remove easily in the temp directory",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: {
      npx: [HEAD + WRITE + 'd="$(dirname "$out")"\nmkdir -p "$d/deep/er"\necho x > "$d/deep/er/file"\nchmod 500 "$d/deep/er" "$d/deep"\n'],
    },
    indexes: { "index.scip": tsIndex("a.ts") },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: a repository that ships its own npx is not asked",
    tool: "typescript",
    repository: {
      "tsconfig.json": "{}",
      npx: "#!/bin/sh\necho from the repository >&2\nexit 9\n",
      "node_modules/.bin/npx": "#!/bin/sh\necho from node_modules >&2\nexit 9\n",
    },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + WRITE] },
    indexes: { "index.scip": tsIndex("a.ts") },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the root is not there",
    tool: "typescript",
    repository: {},
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + WRITE] },
    indexes: { "index.scip": tsIndex() },
    env: { PATH: toolPath },
    root: "gone",
    timeoutMs: 20000,
  },
  {
    name: "scip-typescript: the temp directory comes from TMPDIR of the process",
    tool: "typescript",
    repository: { "tsconfig.json": "{}" },
    files: [["tsconfig.json", "json"]],
    bin: { npx: [HEAD + WRITE] },
    indexes: { "index.scip": tsIndex("a.ts") },
    env: { PATH: toolPath },
    systemTemp: true,
    timeoutMs: 20000,
  },
  {
    name: "scip-python: project name, environment file and PYTHONPATH",
    tool: "python",
    repository: {
      "pyproject.toml": '[build-system]\nrequires = []\n\n[project]\nname = "py jobrunner"\n',
      "src/flask/__init__.py": "",
      "tests/test_app.py": "",
      "examples/tutorial/flaskr/__init__.py": "",
    },
    files: [
      ["pyproject.toml", "toml"],
      ["src/flask/__init__.py", "python"],
      ["tests/test_app.py", "python"],
      ["examples/tutorial/flaskr/__init__.py", "python"],
    ],
    bin: { npx: [HEAD + WRITE + 'echo "(06:52:12) Warning: late" >&2\n'] },
    indexes: { "index.scip": { tool: { name: "scip-python", version: "0.6.6" }, documents: [doc("src/flask/__init__.py")] } },
    env: { PATH: toolPath, PYTHONPATH: "/opt/extra" },
    timeoutMs: 20000,
  },
  {
    name: "scip-python: named after the directory, nothing for PYTHONPATH",
    tool: "python",
    repository: { "pkg/__init__.py": "" },
    files: [["pkg/__init__.py", "python"]],
    bin: { npx: [HEAD + WRITE] },
    indexes: { "index.scip": { documents: [doc("pkg/__init__.py")] } },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-python: the tool fails",
    tool: "python",
    repository: { "a.py": "" },
    files: [["a.py", "python"]],
    bin: { npx: [HEAD + 'echo "Experienced Fatal Error While Indexing" >&2\nexit 1\n'] },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: two modules, each run in its directory of a private copy",
    tool: "go",
    repository: {
      "go.mod": "module example.com/a\n\ngo 1.22\n\nreplace example.com/dep => ../dep\n",
      "main.go": "package main\n",
      "svc/api/go.mod": "module example.com/api\n\ngo 1.22\n",
      "svc/api/api.go": "package api\n",
      "vendor/x/go.mod": "module x\n",
      "README.md": "not copied?\n",
    },
    files: [
      ["go.mod", "text"],
      ["main.go", "go"],
      ["svc/api/go.mod", "text"],
      ["svc/api/api.go", "go"],
      ["vendor/x/go.mod", "text"],
      ["README.md", "text"],
    ],
    bin: { go: [HEAD + WRITE + 'echo "example.com/dep v1 h1:x" > go.sum\necho "// tool edit" >> go.mod\n'] },
    indexes: {
      "index-0.scip": { tool: { name: "scip-go", version: "0.2.7" }, documents: [doc("main.go")] },
      "index-1.scip": { tool: { name: "scip-go", version: "0.2.7" }, documents: [doc("api.go")] },
    },
    env: { PATH: toolPath, GOFLAGS: "-tags=ci", HOME: "$WORK" },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: a workspace keeps its members inside the copy",
    tool: "go",
    repository: {
      "go.work": 'go 1.25\nuse (\n // comment\n ./svc\n "./lib"\n)\nreplace example.com/x => ./local/x\n',
      "svc/go.mod": "module example.com/svc\n\ngo 1.25\n",
      "svc/main.go": "package main\n",
      "lib/go.mod": "module example.com/lib\n\ngo 1.25\n",
      "lib/lib.go": "package lib\n",
    },
    files: [
      ["go.work", "text"],
      ["svc/go.mod", "text"],
      ["svc/main.go", "go"],
      ["lib/go.mod", "text"],
      ["lib/lib.go", "go"],
    ],
    bin: { go: [HEAD + WRITE + "echo tool sum > ../go.work.sum\n"] },
    indexes: { "index.scip": { documents: [] } },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: GOWORK names a workspace file",
    tool: "go",
    repository: {
      "work/dev.work": "go 1.25\nuse ../svc\n",
      "svc/go.mod": "module example.com/svc\n\ngo 1.25\n",
    },
    files: [
      ["work/dev.work", "text"],
      ["svc/go.mod", "text"],
    ],
    bin: { go: [HEAD + WRITE] },
    indexes: { "index.scip": { documents: [] } },
    env: { PATH: toolPath, GOWORK: "$WORK/root/work/dev.work" },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: a vendored module and one that is not",
    tool: "go",
    repository: {
      "go.mod": "module example.com/a\n\ngo 1.22\n",
      "vendor/modules.txt": "# example.com/dep v1.0.0\n",
      "other/go.mod": "module example.com/other\n\ngo 1.22\n",
    },
    files: [
      ["go.mod", "text"],
      ["vendor/modules.txt", "text"],
      ["other/go.mod", "text"],
    ],
    bin: { go: [HEAD + WRITE] },
    indexes: { "index.scip": { documents: [] } },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: links in the tree",
    tool: "go",
    repository: {
      "actual.mod": "module example.com/a\n",
      "go.mod": "-> actual.mod",
      "pkg/real.go": "package pkg\n",
      "pkg/alias.go": "-> real.go",
      "linked": "-> pkg",
    },
    files: [
      ["go.mod", "text"],
      ["pkg/real.go", "go"],
      ["pkg/alias.go", "go"],
      ["linked/real.go", "go"],
    ],
    bin: { go: [HEAD + WRITE + "echo tool edit > go.mod\n"] },
    indexes: { "index.scip": { documents: [] } },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: a workspace member outside the root",
    tool: "go",
    repository: { "go.mod": "module example.com/a\n", "go.work": "go 1.25\nuse ../other\n" },
    files: [
      ["go.mod", "text"],
      ["go.work", "text"],
    ],
    bin: { go: [HEAD + WRITE] },
    indexes: { "index.scip": { documents: [] } },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: the second module fails",
    tool: "go",
    repository: { "go.mod": "module example.com/a\n", "svc/go.mod": "module example.com/svc\n" },
    files: [
      ["go.mod", "text"],
      ["svc/go.mod", "text"],
    ],
    bin: { go: [HEAD + 'if [ "$n" = 1 ]; then echo "requires go >= 1.25.0" >&2; exit 1; fi\n' + WRITE] },
    indexes: { "index.scip": { documents: [] } },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: no go on PATH",
    tool: "go",
    repository: { "go.mod": "module example.com/a\n" },
    files: [["go.mod", "text"]],
    bin: {},
    env: { PATH: "$WORK/bin" },
    timeoutMs: 20000,
  },
  {
    name: "scip-go: no go.mod",
    tool: "go",
    repository: { "main.go": "package main\n" },
    files: [["main.go", "go"]],
    bin: { go: [HEAD + WRITE] },
    env: { PATH: toolPath },
    timeoutMs: 20000,
  },
];

/** Every entry under `dir`, sorted: `path` for a file, `path/` for a directory, `path -> target` for a link. */
function tree(dir: string, prefix = ""): string[] {
  if (!existsSync(dir)) return [];
  const rows: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const relative = prefix + entry.name;
    if (entry.isDirectory()) rows.push(`${relative}/`, ...tree(path.join(dir, entry.name), `${relative}/`));
    else rows.push(relative);
  }
  return rows;
}

async function tools() {
  const { symlinkSync } = await import("node:fs");
  const rows = [];
  for (const one of toolCases) {
    const work = workDir();
    const root = path.join(work, one.root ?? "root");
    for (const [file, content] of Object.entries(one.repository)) {
      const abs = path.join(work, "root", file);
      mkdirSync(path.dirname(abs), { recursive: true });
      if (content.startsWith("-> ")) symlinkSync(content.slice(3), abs);
      else writeFileSync(abs, content);
      if (path.basename(file) === "npx") chmodSync(abs, 0o755);
    }
    for (const [file, [content, mode]] of Object.entries(one.bin)) {
      writeFileSync(path.join(work, "bin", file), content);
      chmodSync(path.join(work, "bin", file), mode ?? 0o755);
    }
    const indexes: Record<string, string> = {};
    for (const [file, spec] of Object.entries(one.indexes ?? {})) {
      const bytes = Buffer.from(encodeIndex(spec));
      writeFileSync(path.join(work, "bin", file), bytes);
      indexes[file] = bytes.toString("base64");
    }
    const before = tree(path.join(work, "root"));
    const env = Object.fromEntries(Object.entries(one.env).map(([k, v]) => [k, placed(v, work)]));
    const files = one.files.map(([file, language]) => ({ path: file, language, hash: "", lines: 0 }));
    const cfg = {
      timeoutMs: one.timeoutMs,
      run: run.runCommand,
      tempRoot: one.systemTemp ? undefined : path.join(work, "temp"),
      env,
    };
    const readText = (file: string): string | undefined => {
      try {
        return readFileSync(path.join(root, file), "utf8");
      } catch {
        return undefined;
      }
    };
    const savedTemp = process.env.TMPDIR;
    if (one.systemTemp) process.env.TMPDIR = path.join(work, "temp");
    let outcome: unknown;
    try {
      const out =
        one.tool === "typescript"
          ? await run.runScipTypescript(root, files, cfg)
          : one.tool === "python"
            ? await run.runScipPython(root, files, readText, cfg)
            : await run.runScipGo(root, files, cfg);
      outcome = {
        sources: out.sources.map((s: any) => ({
          pathPrefix: s.pathPrefix,
          defaultEncoding: s.defaultEncoding,
          excludesBom: s.excludesBom === true,
          documents: s.index.documents.map((d: any) => d.relativePath),
          index: sha(canonical(s.index)),
        })),
        warnings: out.warnings.map((w: string) => named(w, work)),
      };
    } catch (error) {
      outcome = {
        error: named((error as Error).message, work),
        kind: error instanceof run.ScipRunError ? error.kind : null,
      };
    } finally {
      if (one.systemTemp) {
        if (savedTemp === undefined) delete process.env.TMPDIR;
        else process.env.TMPDIR = savedTemp;
      }
    }
    const logFile = path.join(work, "bin", "log");
    rows.push({
      ...one,
      indexes,
      result: outcome,
      log: existsSync(logFile) ? named(readFileSync(logFile, "utf8"), work).split("\n") : [],
      // what the run left behind: nothing in the temp directory, and the repository as it was
      temp: tree(path.join(work, "temp")),
      repositoryUntouched: canonical(tree(path.join(work, "root"))) === canonical(before),
    });
    // a fake may have taken the write permission from its directories
    try {
      for (const entry of tree(path.join(work, "temp")).filter((e) => e.endsWith("/")))
        chmodSync(path.join(work, "temp", entry), 0o755);
    } catch {
      /* gone already */
    }
    rmSync(work, { recursive: true, force: true });
  }
  return rows;
}

writeFileSync(
  path.join(outDir, "tools.json"),
  JSON.stringify({ commands: await commands(), tools: await tools() }, null, 1) + "\n",
);
