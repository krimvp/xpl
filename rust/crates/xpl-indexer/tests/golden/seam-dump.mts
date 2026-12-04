/**
 * Writes what TypeScript's resolver, HTTP pass and resource pass were given and what they answered while it
 * indexed directories (seam-wrap.mts says what a recording holds), for tests/seam.rs to run the port on.
 *
 *   npx tsx seam-dump.mts <out.json> <name>=<directory>...
 *
 * Run through `regenerate.sh --seam`. Each directory is indexed as it lies (`precise: "off"`, no cache). The
 * file is `{ "<name>": <recording>, ... }`, a line per directory.
 */
import "./seam-hooks.mts";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { finishRecording, startRecording } from "./seam-wrap.mts";

const repo = process.env.XPL_REPO ?? process.cwd();
const { buildIndex } = await import(join(repo, "packages/indexer/src/index.ts"));

const [outFile, ...corpora] = process.argv.slice(2) as [string, ...string[]];
const lines: string[] = [];
for (const corpus of corpora) {
  const [name, directory] = corpus.split("=") as [string, string];
  startRecording();
  const { index } = await buildIndex({ root: directory, precise: "off", cache: false });
  lines.push(`${JSON.stringify(name)}:${finishRecording()}`);
  console.error(`${name}: ${index.files.length} files, ${index.refs.length} references`);
}
writeFileSync(outFile, `{\n${lines.join(",\n")}\n}\n`);
