import { spawnSync } from "node:child_process";
import { version } from "../npm/packages.mjs";

// The main package. The platform packages carry the same version and are published with it.
const name = "@krimvp/xpl";

const tag = process.argv[2];
if (tag !== `v${version}` || !/^v\d+\.\d+\.\d+$/.test(tag)) {
  console.error(
    `Release tag ${tag ?? "(missing)"} does not match version ${version} in rust/Cargo.toml.`,
  );
  process.exit(1);
}

const result = spawnSync(
  "npm",
  ["view", `${name}@${version}`, "version", "--registry=https://registry.npmjs.org/"],
  { encoding: "utf8" },
);
if (result.status === 0) {
  console.error(`${name}@${version} already exists on npm.`);
  process.exit(1);
}
if (!/\bE404\b/.test(result.stderr ?? "")) {
  console.error(`Could not check npm for ${name}@${version}: ${result.stderr || result.error}`);
  process.exit(1);
}
console.log(`${name}@${version} is ready to publish.`);
