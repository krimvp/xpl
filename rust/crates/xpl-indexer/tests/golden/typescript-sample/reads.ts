import { config, Widget, helper as h } from "./lib";
import * as ns from "./ns";
import type { OnlyType } from "./types";
import def from "./def";
export const limit = 10;
let counter = 0;
var legacy = { field: 1, nested: { deep: 2 } };
const table = { key: limit, [limit]: counter, limit, method() { return limit; } };
enum Mode { On, Off }
class Store { static shared = new Store(); value = limit; get() { return this.value + Store.shared.value; } }
function top(param: Widget, limit: number) {
  const local = param.size + limit + counter;
  const shadow = (counter: number) => counter + local;
  const { size, child: { size: inner = limit } = param } = param;
  const [first = counter, ...others] = [limit];
  return config.depth + ns.value + h(local) + def + size + inner + first + others.length;
}
function scopes() {
  counter;
  { let counter = 1; counter; }
  counter;
  for (let counter = 0; counter < limit; counter++) { counter; }
  for (const legacy of [limit]) { legacy; }
  for (const legacy in table) legacy;
  try { limit; } catch (limit) { limit; }
  try { counter; } catch { counter; }
  try { config; } catch ({ config }) { config; }
  switch (limit) { case counter: { const table = 1; table; } default: table; }
  if (limit) { const config = 1; config; } else config;
  while (counter) { var hoistedLoop = counter; }
  do { class limit {} limit; } while (counter);
  hoistedLoop;
  label: for (;;) { continue label; }
  function nestedDecl() { return counter; }
  const nestedArrow = () => counter;
  nestedDecl; nestedArrow; nestedDecl(); nestedArrow();
  return (config) => config + limit;
}
function params(config = limit, { limit: renamed, counter } = table, [legacy] = [counter], ...ns: number[]) {
  return config + renamed + counter + legacy + ns.length + limit;
}
const arrows = (limit: number) => limit, single = counter => counter, body = () => { counter; };
const typeofs: typeof limit = limit, keys: keyof typeof table = "key";
type T = typeof config.depth | typeof ns.value | typeof Store.shared.value;
const members = legacy.field + legacy.nested.deep + table.key + Mode.On + Store.shared.value + ns.deep.value + config.a.b.c;
const calls = legacy.nested.deep.toString() + table.method() + ns.fn() + h(limit) + config.get(counter)(limit);
const optional = legacy?.field ?? legacy?.nested?.deep ?? config?.["x"] ?? table[limit];
const nonNull = legacy!.field + (legacy).field + (legacy as any).field + (<any>legacy).field + (legacy satisfies object).field;
const template = `${limit} ${legacy.field} ${h`x${counter}`}`;
const spread = [...others0, ...table.list, limit], objSpread = { ...table, ...legacy.nested, counter, k: limit };
const unary = !limit + -counter + +limit + ~counter + typeof limit + void counter;
const awaited = await config.load, yielded = function* () { yield limit; yield* table.list; };
const instance = counter instanceof Store, has = "key" in table, del = delete table.key;
const cond = limit ? counter : legacy, seq = (limit, counter), assignRead = (counter = limit);
counter = limit; counter += limit; counter++; --counter; legacy.field = limit; legacy.nested.deep += counter; table[limit] = counter;
[counter, legacy.field] = [limit, limit]; ({ a: counter, b: legacy.field, ...legacy.nested } = table);
for (counter of [limit]) {} for (legacy.field in table) {}
new Store(); new Store.shared.Ctor(limit); new ns.Thing(counter); Store.shared.get(); this.x; this.y.z; super.w;
export { limit as renamed, counter };
export default counter;
const jsxless = <T,>(x: T) => x;
const unknownRoot = missing.field + missing.fn().field + window.location.href;
const selfRef = selfRef2.x, selfRef2 = { x: 1 };
function typedLocals(a: Widget, b: any, c) {
  const w = new Widget(), u = makeUnknown(), s = "str", alias = a, n = a.child;
  a.size; b.size; c.size; w.size; u.size; s.length; alias.size; n.size; w.child.size; a.fn().size; w.fn();
  const inner = () => { a.size; w.size; const a2 = a; a2.size; };
  { const w = 1; w.size; }
  (function (a) { a.size; })(1);
}
const outside = () => { a.size; w.size; };
class Reads extends Store {
  field = limit; other = this.field + super.value; static s = Reads.s2; static s2 = 1;
  [limit] = 1; [`${counter}`]() {}
  m(p = this.field, q = limit) { const self = this; return self.field + this.other + super.get() + p + q + Reads.s; }
  #priv = 1; get p() { return this.#priv + #priv in this; }
}
const obj2 = { limit: 1, counter: counter, [counter]: limit, "limit": legacy, m: limit, fn() { return this.limit; }, get g() { return counter; } };
const { limit: destructuredKey, [counter]: computedKey, missing = limit, ...restKey } = table;
import("./lazy").then(({ default: lazy }) => lazy(limit));
if (import.meta.env) process.env.NODE_ENV;
debugger;
export type Uses = OnlyType & typeof def;
function shadowImport(def: number, Widget: unknown) { return def + Widget; }
function useBeforeVar() { early = 1; early; var early; { var late2 = early; } return late2; }
var topVar = 1; function readsTopVar() { return topVar; } function writesVar() { var topVar = 2; return topVar; }
const longMember = legacy
  .nested
  .deep;
const veryLong = legacy.nested[
  0
  +
  1
  +
  2
  +
  3
  +
  4
  +
  5
  +
  6
].field;
