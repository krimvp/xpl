// Write the npm packages of one release, ready for `npm pack` or `npm publish`:
//
//   node npm/pack.mjs <out dir> <target>=<binary> ...
//   node npm/pack.mjs <out dir>        this machine's target, with the binary of `cargo build --release`
//
//   <out>/xpl-<os>-<cpu>/  one platform package per target: the binary as bin/xpl (bin/xpl.exe on Windows)
//   <out>/xpl/             @krimvp/xpl: the launcher, with the platform packages as optional dependencies
//
// Publish the platform packages first: the main package names them. Only the targets given become optional
// dependencies, so a release without one target still installs on the others.
import {
  chmodSync,
  copyFileSync,
  cpSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { targets, version } from "./packages.mjs";

const here = fileURLToPath(new URL(".", import.meta.url));
const license = join(here, "../LICENSE");
const [out, ...builds] = process.argv.slice(2);
if (!out) {
  console.error("usage: node npm/pack.mjs <out dir> [<target>=<binary> ...]");
  process.exit(2);
}
if (builds.length === 0) {
  const host = Object.keys(targets).find(
    (target) => targets[target].os === process.platform && targets[target].cpu === process.arch,
  );
  if (!host) throw new Error(`xpl has no target for ${process.platform}-${process.arch}`);
  const release = join(process.env.CARGO_TARGET_DIR || join(here, "../rust/target"), "release");
  builds.push(`${host}=${join(release, process.platform === "win32" ? "xpl.exe" : "xpl")}`);
}

const write = (file, data) => writeFileSync(file, JSON.stringify(data, null, 2) + "\n");
const main = JSON.parse(readFileSync(join(here, "xpl/package.json"), "utf8"));
main.version = version;
main.optionalDependencies = {};
for (const build of builds) {
  const [target, binary] = build.split("=");
  const platform = targets[target];
  if (!platform || !binary) throw new Error(`not <target>=<binary> with a known target: ${build}`);
  const name = `xpl-${platform.os}-${platform.cpu}`;
  const dir = resolve(out, name);
  const file = platform.os === "win32" ? "bin/xpl.exe" : "bin/xpl";
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(join(dir, "bin"), { recursive: true });
  copyFileSync(binary, join(dir, file));
  chmodSync(join(dir, file), 0o755);
  copyFileSync(license, join(dir, "LICENSE"));
  writeFileSync(
    join(dir, "README.md"),
    `# @krimvp/${name}\n\nThe xpl binary for ${target}. Install [@krimvp/xpl](https://www.npmjs.com/package/@krimvp/xpl), which runs it.\n`,
  );
  write(join(dir, "package.json"), {
    name: `@krimvp/${name}`,
    version,
    description: `The xpl binary for ${target}`,
    license: main.license,
    repository: main.repository,
    os: [platform.os],
    cpu: [platform.cpu],
    ...(platform.libc && { libc: [platform.libc] }),
    files: [file, "README.md", "LICENSE"],
  });
  main.optionalDependencies[`@krimvp/${name}`] = version;
  console.log(dir);
}

const dir = resolve(out, "xpl");
rmSync(dir, { recursive: true, force: true });
cpSync(join(here, "xpl"), dir, { recursive: true });
copyFileSync(license, join(dir, "LICENSE"));
write(join(dir, "package.json"), main);
console.log(dir);
