import type { Base, Mixin } from "./base";
import * as ns from "./ns";
export interface Shape<T = unknown> extends Base, ns.Other<T>, Omit<Mixin, "x"> {
  readonly side: number;
  optional?: ns.Deep.Type;
  method<U>(arg: U): Shape<U>;
  overloaded(a: string): void;
  overloaded(a: number): void;
  "quoted-prop": string;
  "quoted method"(): void;
  [Symbol.iterator](): Iterator<T>;
  [key: string]: unknown;
  (call: number): string;
  new (construct: number): Shape;
  get accessor(): number;
  set accessor(v: number);
  fn: (cb: (inner: T) => void) => void;
  42: string;
}
export type Alias = Base & { extra: Mixin; method(): void } & ns.Other<string> & (Mixin & { nested: number });
export type Union = Base | (Mixin & { notHeritage: 1 });
export type Fn = (a: Base, b?: Mixin) => Promise<Shape>;
export type Ctor = new (a: Base) => Shape;
export type Generic<T extends Base = Base, K extends keyof T = keyof T> = { [P in K]: T[P] } & Record<K, Mixin>;
export type Conditional<T> = T extends (infer U)[] ? U : T extends Promise<infer V extends Base> ? V : never;
export type Template = `prefix-${Uppercase<keyof Base & string>}`;
export type Tuple = [first: Base, second?: Mixin, ...rest: Shape[]];
export type Labelled = [symbol: string, string: number, any: Base];
export type Query = typeof ns.value | typeof import("./lazy") | import("./lazy").Lazy<Base> | keyof typeof ns;
export type Lookup = Shape["side"] | Shape<Base>["method"];
export type Literal = { a: Base } | "str" | 1 | true | null | undefined | void | never | unknown | any | object | symbol | bigint;
export type Obj = {
  field: Base;
  method(): Mixin;
  readonly [index: number]: Shape;
  nested: { inner: Base; deep(): void };
  "quoted": number;
};
type Paren = ({ a: Base });
type Rec<T> = T extends object ? { [K in keyof T]: Rec<T[K]> } : T;
type ThisT = (this: Base, x: this) => asserts x is Mixin;
function guard(x: unknown): x is Base {
  return true;
}
function assertIt(x: unknown): asserts x is Base {}
class Impl<T> implements Shape<T>, ns.Other<T> {
  field!: T;
  other: Impl<T> | undefined;
  typed: Base = null!;
  arr: Base[] = [];
  qualified: ns.Deep.Type<T>;
  prom: Promise<Base>;
  fnType: () => Base;
  method<U extends T>(arg: U): Shape<U> {
    const local: U = arg;
    const cast = arg as unknown as Mixin;
    const sat = arg satisfies T;
    let x: Base | null = null;
    let y: ns.Other<T>;
    return local as never;
  }
}
abstract class Abs<in out T> extends Impl<T> implements Shape<T> {}
class Ext extends (ns.Mixin(Base) as typeof Impl)<string> {}
class Ext2 extends mixin(Base, Mixin) {}
class Ext3 extends ns.deep.Klass<Base> {}
class Ext4 extends Impl<Base>.Nested {}
interface Multi extends Base, Mixin {}
interface Multi extends ns.Other<Multi> {}
let v: Base, w: ns.Other<Base>, z = <Base>v, zz = v as Mixin, fnv: typeof guard;
const assertion = <const>["a"];
const sat = { a: 1 } satisfies Record<string, number>;
function generic<const T extends readonly Base[]>(...args: T): T[number] {
  return args[0];
}
generic<[Base, Mixin]>(v, v);
new Impl<Base>();
const inst = ns.make<Base>;
enum E {
  A = "a",
}
let e: E.A = E.A;
let u: unique symbol;
let accessor: Shape["accessor"];
export declare function overload(a: Base): void;
export declare function overload(a: Mixin): void;
