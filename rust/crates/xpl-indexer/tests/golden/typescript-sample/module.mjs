import { createRequire } from "node:module";
import runner, * as all from "./commonjs.cjs";
const require = createRequire(import.meta.url);
const legacy = require("./legacy.js");
export const start = () => new runner(legacy).start();
export default async function main(argv = process.argv) {
  const { default: lazy } = await import("./component.tsx");
  for await (const chunk of process.stdin) all.Pool(chunk);
  return lazy ?? argv;
}
export { start as begin, runner };
