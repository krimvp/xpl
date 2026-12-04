/**
 * Writes what `TypeScriptResolutionExperiment.resolve` was given and what it answered, build after build, for
 * tests/typescript_experiment.rs to run the port on.
 *
 *   npx tsx seam-experiment.mts <out.json>
 *
 * Run through `regenerate.sh --seam`. The builds are those of scripts/semantic-invalidation-scenarios.ts (the
 * mutation sequences TypeScript's own test runs), and two sequences of this file for the fallbacks those do
 * not reach. The file is `{ "<sequence>": [<call>, ...], ... }`, a line per call, in order: the calls of one
 * sequence are made on one experiment, which keeps what it learned from the call before.
 *
 * A call is a recording of seam-wrap.mts whose one `resolver` note is the `resolveHeuristic` call the
 * experiment made (its files and entries are the experiment's own), plus:
 *
 *   root        the repository root, as `/root-<n>` (the n-th directory of the sequence)
 *   repoFiles   `repo.files`, in order
 *   sources     the `ProviderSource`s
 *   identities  the extraction identities, by path: the first 16 hex characters of the SHA-256 of each (an
 *               identity is a long text that the experiment only compares with the one of the build before)
 *   reads       what was read through `repo.readText` during the call, as [path, text or null], in order
 *   packReads   the paths of those that a language pack read (the others the experiment read itself)
 *   out         the references `resolve` returned
 *   report      `experiment.report` after the call, without the two durations
 */
import "./seam-hooks.mts";
import { deepStrictEqual } from "node:assert";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { askEveryModuleWith, finishRecording, startRecording } from "./seam-wrap.mts";

const repo = process.env.XPL_REPO ?? process.cwd();
const { buildIndex, languagePacks } = await import(join(repo, "packages/indexer/src/index.ts"));
const real = await import(join(repo, "packages/indexer/src/resolve/typescript-experiment.ts"));
const { mutationScenarios, mutate } = await import(
  join(repo, "scripts/semantic-invalidation-scenarios.ts")
);

// Count the calls a pack is in, to tell what a pack reads from what the experiment reads. The pack stays the
// object it is: the experiment asks whether a file's pack is the TypeScript pack itself.
let inPack = 0;
for (const pack of languagePacks) {
  const resolveModule = pack.resolveModule;
  pack.resolveModule = (...args: unknown[]) => {
    inPack++;
    try {
      return resolveModule.apply(pack, args);
    } finally {
      inPack--;
    }
  };
}

const short = (text: string): string =>
  createHash("sha256").update(text).digest("hex").slice(0, 16);

class Recorded extends real.TypeScriptResolutionExperiment {
  calls: string[] = [];
  roots: string[] = [];

  resolve(input: any, sources: unknown, identities: Map<string, string>): unknown {
    const reads: [string, string | null][] = [];
    const packReads = new Set<string>();
    const view = {
      root: input.repo.root,
      files: input.repo.files,
      filesInDir: (dir: string) => input.repo.filesInDir(dir),
      readText: (path: string) => {
        const text = input.repo.readText(path);
        reads.push([path, text ?? null]);
        if (inPack > 0) packReads.add(path);
        return text;
      },
    };
    if (!this.roots.includes(view.root)) this.roots.push(view.root);
    startRecording();
    askEveryModuleWith(input.repo);
    let out: unknown;
    try {
      out = super.resolve({ ...input, repo: view }, sources, identities);
    } finally {
      askEveryModuleWith(undefined);
    }
    const { resolvedFiles, reusedFiles, fallback, dependencyEdges } = this.report;
    this.calls.push(
      finishRecording({
        root: `/root-${this.roots.indexOf(view.root) + 1}`,
        repoFiles: [...input.repo.files],
        sources,
        identities: Object.fromEntries([...identities].map(([path, id]) => [path, short(id)])),
        reads,
        packReads: [...packReads],
        out,
        report: { resolvedFiles, reusedFiles, fallback, dependencyEdges },
      }),
    );
    return out;
  }
}

const dirs: string[] = [];
const makeDir = (): string => {
  const dir = mkdtempSync(join(tmpdir(), "xpl-seam-experiment-"));
  dirs.push(dir);
  return dir;
};
const sequences = new Map<string, string[]>();

// `runMutationSequence` of the scenarios file, with the recording experiment (and without the clean build it
// compares with: vitest runs that).
for (const scenario of mutationScenarios) {
  const root = makeDir();
  mutate(root, scenario.files);
  if (scenario.git) execFileSync("git", ["init", "-q"], { cwd: root });
  const experiment = new Recorded();
  for (const mutation of scenario.mutations) {
    mutate(root, mutation.files ?? {});
    await buildIndex({ root, precise: "off", experimentalResolution: experiment });
    if (mutation.fallback !== undefined)
      deepStrictEqual(
        experiment.report.fallback,
        mutation.fallback,
        `${scenario.name}/${mutation.name}: the recorder changed the fallback`,
      );
  }
  sequences.set(scenario.name, experiment.calls);
}

// The same files in another directory: "repository changed".
{
  const files = {
    "lib/a.ts": "export function run() {}",
    "app/caller.ts": 'import { run } from "../lib/a"; export function caller() { run(); }',
  };
  const experiment = new Recorded();
  const [first, second] = [makeDir(), makeDir()];
  mutate(first, files);
  mutate(second, files);
  for (const root of [first, first, second, second])
    await buildIndex({ root, precise: "off", experimentalResolution: experiment });
  sequences.set("another-repository", experiment.calls);
}

// A configuration file that nothing names any more is still read again in every later build (what a build
// read, the next reads too): its change stays "configuration changed".
{
  const root = makeDir();
  mutate(root, {
    ".gitignore": "ignored/\n",
    "ignored/paths.json": '{"compilerOptions":{"paths":{"@entry":["../lib/a.ts"]}}}',
    "tsconfig.json": '{"extends":"./ignored/paths.json"}',
    "lib/a.ts": "export function run() {}",
    "app/caller.ts": 'import { run } from "@entry"; export function caller() { run(); }',
  });
  execFileSync("git", ["init", "-q"], { cwd: root });
  const experiment = new Recorded();
  const steps: Record<string, string>[] = [
    {},
    { "tsconfig.json": "{}" },
    { "ignored/paths.json": "{}" },
    { "ignored/paths.json": '{"compilerOptions":{}}' },
    {},
  ];
  for (const files of steps) {
    mutate(root, files);
    await buildIndex({ root, precise: "off", experimentalResolution: experiment });
  }
  sequences.set("configuration-no-longer-named", experiment.calls);
}

// A build without the extraction cache gives no identities: "extraction identity unavailable", and the build
// after it starts anew.
{
  const root = makeDir();
  mutate(root, {
    "a.ts": "export function run() { run(); }",
    "shared/source.ts": "export const source = 1;",
  });
  const experiment = new Recorded();
  for (const cache of [true, true, false, true, true])
    await buildIndex({ root, precise: "off", cache, experimentalResolution: experiment });
  sequences.set("no-extraction-identity", experiment.calls);
}

for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
const [outFile] = process.argv.slice(2) as [string];
writeFileSync(
  outFile,
  `{\n${[...sequences]
    .map(([name, calls]) => `${JSON.stringify(name)}:[\n${calls.join(",\n")}\n]`)
    .join(",\n")}\n}\n`,
);
console.error(
  `${sequences.size} sequences, ${[...sequences.values()].reduce((n, calls) => n + calls.length, 0)} calls`,
);
