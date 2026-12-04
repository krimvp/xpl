/**
 * The source trees the tests feed to the indexer are kept packed, one JSON file per tree (`<name>.tree.json`),
 * not as loose files: many are odd on purpose (syntax errors, invalid UTF-8, 12,000 levels of nesting), and
 * loose they would go into xpl's own index of this repository. The Rust tests and the scripts that write the
 * goldens unpack a tree into a temporary directory before they read it.
 *
 *   npx tsx tree.mts unpack <name>.tree.json <directory>   writes every file of the tree below <directory>
 *   npx tsx tree.mts pack <directory> <name>.tree.json     packs every file below <directory>
 *
 * The file maps each path (relative, with `/`) to `{ "text": ... }` when its bytes are UTF-8, else to
 * `{ "base64": ... }`. Either way the exact bytes come back: a BOM, CR and CRLF stay as they are.
 */
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

type Entry = { text: string } | { base64: string };

const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function entry(bytes: Buffer): Entry {
  try {
    return { text: utf8.decode(bytes) };
  } catch {
    return { base64: bytes.toString("base64") };
  }
}

function walk(root: string, rel: string, out: string[]): void {
  for (const item of readdirSync(join(root, rel), { withFileTypes: true })) {
    const path = rel ? `${rel}/${item.name}` : item.name;
    if (item.isDirectory()) walk(root, path, out);
    else if (item.isFile()) out.push(path);
    else throw new Error(`${path}: only files and directories can be packed`);
  }
}

const [command, from, to] = process.argv.slice(2);
if (command === "pack" && from && to) {
  const paths: string[] = [];
  walk(from, "", paths);
  paths.sort();
  const tree: Record<string, Entry> = {};
  for (const path of paths) tree[path] = entry(readFileSync(join(from, path)));
  writeFileSync(to, `${JSON.stringify(tree, null, 1)}\n`);
} else if (command === "unpack" && from && to) {
  const tree = JSON.parse(readFileSync(from, "utf8")) as Record<string, Entry>;
  for (const [path, file] of Object.entries(tree)) {
    const abs = join(to, path);
    mkdirSync(dirname(abs), { recursive: true });
    writeFileSync(
      abs,
      "text" in file ? Buffer.from(file.text, "utf8") : Buffer.from(file.base64, "base64"),
    );
  }
} else {
  console.error(
    "usage: tree.mts pack <directory> <name>.tree.json | unpack <name>.tree.json <directory>",
  );
  process.exit(1);
}
