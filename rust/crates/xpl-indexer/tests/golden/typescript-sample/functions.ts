export function overloaded(a: string): string;
export function overloaded(a: number): number;
export function overloaded(a: any): any {
  return a;
}
declare function ambient(x: number): void;
function onlySignature(a: string): void;
export function* gen(): Generator<number> {
  yield 1;
}
export async function load<T>(url: string): Promise<T> {
  const response = await fetch(url);
  return response.json() as T;
}
export async function loadMany(): Promise<Array<Widget>> {
  return [];
}
function outer(a: Widget, b = new Gadget(), { c, d: [e] }: Opts, ...rest: number[]) {
  function inner(x: number) {
    function innermost() {
      return x + a.size;
    }
    return innermost;
  }
  const helper = (y: Gadget) => y.weight + b.weight;
  const typed: Handler = function (z) {
    return z;
  };
  let late = async function* named() {},
    second = () => inner(1),
    notFn = 3;
  var legacy = function () {};
  const { destructured } = a;
  if (c) {
    function inBlock() {}
    const blockFn = () => {};
  }
  return helper(b) + rest.length + e;
}
const fib = function inner(n: number): number {
  return n < 2 ? n : inner(n - 1) + inner(n - 2);
};
const same = function same() {
  return same();
};
const made = (function factory() {
  return new factory();
}) as unknown as Factory;
const Klass = class Own {
  static make() {
    return new Own();
  }
};
export const arrow = <T,>(x: T): T => x;
export const curried = (a: number) => (b: number) => a + b;
export const casted = ((x) => x) as Identity;
export const satisfied = ((x: number) => x) satisfies Identity;
export const asserted = <Identity>function (x) {
  return x;
};
export const nonNull = (() => 1)!;
export let a = 1,
  b = () => a,
  { c, d: renamed, ...others } = source,
  [first, , third = 3, ...tail] = list;
var hoisted;
(function () {
  function insideIife() {}
  var iifeVar = 1;
  const iifeFn = () => insideIife();
})();
(() => {
  class InArrowIife {}
})();
!(function () {
  function bang() {}
})();
(async () => {
  function inAsync() {}
})();
await (async function () {
  const awaited = 1;
})();
void (function () {
  function voided() {}
})();
(function named() {
  function inNamed() {}
}.call(this));
export function withDefault(x = makeWidget(), y: Widget = x, z = y.child, w = "s", v = [1], u = /r/, t = true) {}
function typeParams<T extends Widget, U = Gadget>(a: T, b: U, c: T[], d: Map<T, U>, e: ns.Thing<T>): T {
  const local: T = a;
  const inferred = a;
  return local;
}
function returnsUnion(): Widget | null | undefined {
  return null;
}
function returnsNested(): Promise<Promise<Widget | undefined>> {
  return null as never;
}
function returnsQualified(): ns.inner.Widget<string> {
  return null as never;
}
function returnsReadonly(): readonly Widget[] {
  return [];
}
function returnsParen(): (Widget) {
  return null as never;
}
function returnsString(): string {
  return "";
}
function returnsLiteral() {
  return "literal";
}
function returnsTemplate() {
  return `t`;
}
function returnsNumber() {
  return 1;
}
function returnsBool() {
  return !0 ? true : false;
}
function returnsTrue() {
  return true;
}
function returnsRegex() {
  return /x/;
}
function returnsArray() {
  return [1];
}
function returnsAs() {
  return {} as Widget;
}
function returnsAssertion() {
  return <Widget>{};
}
function returnsAwait() {
  return await (makeWidget()!);
}
function returnsThis() {
  return this;
}
function returnsAlias(w: Widget) {
  return w.child.child;
}
function returnsLong(w: Widget) {
  return w.a.b.c.d.e.f.g;
}
function returnsSixth(w: Widget) {
  if (w) return;
  if (w) return undefined;
  if (w) return { a: 1 };
  if (w) return w + 1;
  if (w) return () => 1;
  if (w) return -1;
  return new Widget();
}
function returnsSeventh(w: Widget) {
  if (w) return;
  if (w) return undefined;
  if (w) return { a: 1 };
  if (w) return w + 1;
  if (w) return () => 1;
  if (w) return -1;
  if (w) return !w;
  return new Widget();
}
