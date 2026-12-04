/**
 * The corpora that the parity harness and the benchmark run xpl on.
 *
 * Each corpus is a folder made afresh as a git repository. Its commits have a fixed author, committer and
 * date, so the commit ids are the same on every run and on every machine.
 */
import { execFileSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const HERE = dirname(fileURLToPath(import.meta.url));
export const REPO = resolve(HERE, "..", "..");

/** Where the real repositories live on this machine. A corpus whose folder is missing is skipped. */
const REAL = {
  xpl: existsSync("/home/user/xpl/.git") ? "/home/user/xpl" : REPO,
  ken: "/home/user/ken",
  aigents: "/home/user/aigents",
  comitia: "/home/user/comitia",
};

function gitEnv(day) {
  const date = `2024-01-${String(day).padStart(2, "0")}T00:00:00Z`;
  return {
    PATH: process.env.PATH,
    HOME: "/nonexistent",
    TZ: "UTC",
    LC_ALL: "C",
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_CONFIG_SYSTEM: "/dev/null",
    GIT_AUTHOR_NAME: "xpl parity",
    GIT_AUTHOR_EMAIL: "parity@example.invalid",
    GIT_COMMITTER_NAME: "xpl parity",
    GIT_COMMITTER_EMAIL: "parity@example.invalid",
    GIT_AUTHOR_DATE: date,
    GIT_COMMITTER_DATE: date,
  };
}

/** Runs git in `cwd` with the fixed identity; `day` sets the commit date (day of January 2024). */
export function git(cwd, args, day = 1) {
  return execFileSync("git", args, { cwd, env: gitEnv(day), encoding: "utf8" }).trim();
}

/** Commits everything in `dir`. Day 1 is the base commit, later days the commits after it. */
export function commitAll(dir, message, day) {
  if (!existsSync(join(dir, ".git"))) git(dir, ["init", "-q", "-b", "main"], day);
  git(dir, ["add", "-A"], day);
  git(dir, ["commit", "-q", "--allow-empty", "-m", message], day);
}

/**
 * The commit of each real repository that the corpus is cut from. xpl is pinned: this repository is the one
 * under work, so its HEAD grows with the port, and a corpus that moves makes two runs incomparable.
 */
const PIN = { xpl: "569f0b9ad26ed1a332634c5ef751802e7cc7314e" };

/** Unpacks `<ref>:<subdir>` of the repository at `source` into `dest` (tracked files only). */
function archive(source, dest, subdir, ref = "HEAD") {
  mkdirSync(dest, { recursive: true });
  const strip = subdir ? subdir.split("/").length : 0;
  execFileSync(
    "sh",
    [
      "-c",
      'git -C "$1" archive "$5" $3 | tar -x -C "$2" --strip-components=$4',
      "sh",
      source,
      dest,
      subdir ?? "",
      String(strip),
      ref,
    ],
    { env: gitEnv(1), stdio: ["ignore", "ignore", "inherit"] },
  );
}

export function write(dir, path, text) {
  const abs = join(dir, path);
  mkdirSync(dirname(abs), { recursive: true });
  writeFileSync(abs, text);
}

/** Replaces `from`, which must occur exactly once: a fixture that changed makes this fail loudly. */
export function edit(dir, path, from, to) {
  const text = readFileSync(join(dir, path), "utf8");
  if (text.split(from).length !== 2)
    throw new Error(`${path}: expected exactly one ${JSON.stringify(from)}`);
  writeFileSync(
    join(dir, path),
    text.replace(from, () => to),
  );
}

const fixture = (name) => ({
  source: `fixtures/${name}`,
  build(dir) {
    archive(REPO, dir, `fixtures/${name}`);
    commitAll(dir, "base", 1);
  },
});

/**
 * A fixture with two commits. The base is the fixture plus one file to delete. The head edits a function,
 * adds a file, renames a file and deletes one, so `xpl change`, `xpl draft change` and `--at base` have
 * every kind of changed file to read.
 */
const changed = (name, base, head) => ({
  source: `fixtures/${name} plus a second commit`,
  build(dir) {
    archive(REPO, dir, `fixtures/${name}`);
    base(dir);
    commitAll(dir, "base", 1);
    head(dir);
    commitAll(dir, "change: say how many attempts failed, audit dead letters", 2);
  },
});

const real = (name) => ({
  source: REAL[name],
  big: true,
  available: () => existsSync(join(REAL[name], ".git")),
  build(dir) {
    const ref = PIN[name] ?? "HEAD";
    archive(REAL[name], dir, undefined, ref);
    commitAll(dir, "base", 1);
    return `${REAL[name]} at ${git(REAL[name], ["rev-parse", "--short", ref])}`;
  },
});

export const CORPORA = {
  ts: fixture("ts-jobrunner"),
  py: fixture("py-jobrunner"),
  go: fixture("go-jobrunner"),
  java: fixture("java-jobrunner"),
  rs: fixture("rs-jobrunner"),
  rb: fixture("rb-jobrunner"),
  php: fixture("php-jobrunner"),

  "ts-change": changed(
    "ts-jobrunner",
    (dir) => {
      write(
        dir,
        "src/legacy.ts",
        "/** Kept for old callers. */\nexport function legacyDelay(attempt: number): number {\n  return attempt * 1000;\n}\n",
      );
    },
    (dir) => {
      edit(
        dir,
        "src/runner.ts",
        "await this.queue.deadLetter(job, result.error);",
        "await this.queue.deadLetter(job, `${result.error} (after ${attempts} attempts)`);\n        audit(job.id, attempts);",
      );
      edit(
        dir,
        "src/runner.ts",
        'import type { Job, Queue } from "./queue.ts";',
        'import { audit } from "./audit.ts";\nimport type { Job, Queue } from "./queue.ts";',
      );
      write(
        dir,
        "src/audit.ts",
        "const seen: string[] = [];\n\n/** Remembers each job that ran out of retries. */\nexport function audit(jobId: string, attempts: number): void {\n  seen.push(`${jobId}:${attempts}`);\n}\n\nexport function audited(): readonly string[] {\n  return seen;\n}\n",
      );
      renameSync(join(dir, "src/metrics.ts"), join(dir, "src/telemetry.ts"));
      edit(dir, "src/main.ts", '"./metrics.ts"', '"./telemetry.ts"');
      edit(dir, "test/retry.test.ts", '"../src/metrics.ts"', '"../src/telemetry.ts"');
      rmSync(join(dir, "src/legacy.ts"));
    },
  ),

  "py-change": changed(
    "py-jobrunner",
    (dir) => {
      write(
        dir,
        "jobrunner/legacy.py",
        '"""Kept for old callers."""\n\n\ndef legacy_delay(attempt: int) -> int:\n    return attempt * 1000\n',
      );
    },
    (dir) => {
      edit(
        dir,
        "jobrunner/runner.py",
        "await self._queue.dead_letter(job, result.error)",
        'await self._queue.dead_letter(job, f"{result.error} (after {attempts} attempts)")\n                audit(job.id, attempts)',
      );
      edit(
        dir,
        "jobrunner/runner.py",
        "from .config import RetryConfig, RunnerConfig",
        "from .audit import audit\nfrom .config import RetryConfig, RunnerConfig",
      );
      write(
        dir,
        "jobrunner/audit.py",
        '"""Remembers each job that ran out of retries."""\n\nseen: list[str] = []\n\n\ndef audit(job_id: str, attempts: int) -> None:\n    seen.append(f"{job_id}:{attempts}")\n\n\ndef audited() -> list[str]:\n    return list(seen)\n',
      );
      renameSync(join(dir, "jobrunner/metrics.py"), join(dir, "jobrunner/telemetry.py"));
      edit(dir, "jobrunner/__main__.py", "from .metrics import", "from .telemetry import");
      rmSync(join(dir, "jobrunner/legacy.py"));
    },
  ),

  "go-change": changed(
    "go-jobrunner",
    (dir) => {
      write(
        dir,
        "internal/legacy/legacy.go",
        "// Package legacy is kept for old callers.\npackage legacy\n\n// Delay is the old fixed delay.\nfunc Delay(attempt int) int {\n\treturn attempt * 1000\n}\n",
      );
    },
    (dir) => {
      edit(
        dir,
        "internal/runner/runner.go",
        "\t\t\tr.Stats.DeadLettered++\n",
        "\t\t\tr.Stats.DeadLettered++\n\t\t\tr.audit(job, attempts)\n",
      );
      write(
        dir,
        "internal/runner/audit.go",
        'package runner\n\nimport "example.com/jobrunner/internal/queue"\n\n// audit logs each job that ran out of retries.\nfunc (r *Runner) audit(job *queue.Job, attempts int) {\n\tr.logf("audit %s: %d attempts", job.ID, attempts)\n}\n',
      );
      renameSync(join(dir, "internal/queue/deadletter.go"), join(dir, "internal/queue/dead.go"));
      rmSync(join(dir, "internal/legacy"), { recursive: true });
    },
  ),

  edge: {
    source: "rust/parity/corpus/edge",
    build(dir) {
      const from = join(HERE, "corpus", "edge");
      // A checkout that converted line ends or dropped a link would test nothing: stop here instead.
      const bytes = (path) => readFileSync(join(from, path));
      const checks = [
        ["src/crlf.ts ends its lines with CR LF", bytes("src/crlf.ts").includes("\r\n")],
        ["src/bom.ts starts with a byte order mark", bytes("src/bom.ts")[0] === 0xef],
        ["py/latin1.py holds a Latin-1 byte", bytes("py/latin1.py").includes(0xe9)],
        ["link-to-file.ts is a symlink", lstatSync(join(from, "link-to-file.ts")).isSymbolicLink()],
        ["ignored/hidden.ts is there", existsSync(join(from, "ignored/hidden.ts"))],
      ];
      for (const [what, ok] of checks) if (!ok) throw new Error(`edge corpus is damaged: ${what}`);
      execFileSync("cp", ["-a", from, dir]);
      commitAll(dir, "base", 1);
    },
  },

  xpl: real("xpl"),
  ken: real("ken"),
  aigents: real("aigents"),
  comitia: real("comitia"),
};

/** Builds the corpus `name` at `dest` (which must not exist). Returns a note on where it came from. */
export function prepareCorpus(name, dest) {
  const corpus = CORPORA[name];
  if (!corpus)
    throw new Error(`unknown corpus ${name} (known: ${Object.keys(CORPORA).join(", ")})`);
  if (corpus.available && !corpus.available()) return undefined;
  mkdirSync(dirname(dest), { recursive: true });
  const note = corpus.build(dest) ?? corpus.source;
  return `${note}, HEAD ${git(dest, ["rev-parse", "--short", "HEAD"])}`;
}
