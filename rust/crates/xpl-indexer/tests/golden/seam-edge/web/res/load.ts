import { readFileSync, promises } from "node:fs";
import { join, resolve } from "node:path";
import { glob, globSync } from "glob";
import settings from "./data.json";
import type schema from "./schema.json";
import other from "../res/conf.yaml";

declare const __dirname: string;
declare function loadConfig(path: string): unknown;
declare function readTemplate(path: string): unknown;

export function direct() {
  return readFileSync("web/res/data.json", "utf8");
}
export function joined() {
  return readFileSync(join(__dirname, "data.json"));
}
export function resolved() {
  return promises.readFile(resolve("web/res", "extra.toml"));
}
export function viaUrl() {
  return readFileSync(new URL("./data.json", import.meta.url));
}
export function fallback() {
  return readFileSync(process.env.DATA ?? "web/res/data.json");
}
export function custom() {
  return [loadConfig("web/res/conf.yaml"), readTemplate('web/res/it\'s.txt')];
}
export function discovered() {
  return [
    globSync("web/res/*.json"),
    glob("*.yaml", { cwd: __dirname }),
    glob("**/*.toml", { "cwd": "web" }),
    import.meta.glob("./*.json"),
  ];
}
export function outside() {
  return [readFileSync("/etc/hosts"), readFileSync("../up.json"), readFileSync("https://example.com/x.json")];
}
export function concat() {
  return readFileSync("web/res/" + "data" + `.json`);
}
