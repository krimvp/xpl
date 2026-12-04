export namespace Outer {
  export const value = 1;
  export function fn(): Inner.Deep {
    return new Inner.Deep();
  }
  export namespace Inner {
    export class Deep {
      method() {}
    }
    export interface Shape {
      side: number;
      area(): number;
    }
    export type Alias = { field: Deep; method(): void };
    export enum Level {
      Low,
      High = "high",
    }
  }
  namespace Hidden {
    const secret = () => 1;
  }
  function overload(a: string): void;
  function overload(a: number): void;
  function overload(a: unknown): void {}
  declare function ambientOnly(): void;
}
namespace Outer {
  export const merged = Outer.value + 1;
}
namespace a.b.c {
  export const deep = 1;
  export function f() {}
}
namespace a . b {
  export const spaced = 2;
}
module Legacy {
  export var x = 1;
}
declare module "external-lib" {
  export function external(): void;
  export const flag: boolean;
  interface Options {
    verbose: boolean;
  }
  namespace nested {
    const inside: number;
  }
}
declare module "*.svg" {
  const content: string;
  export default content;
}
declare module "shorthand";
declare global {
  interface Window {
    xpl: Outer.Inner.Deep;
  }
  var globalThing: number;
  function globalFn(): void;
  namespace NodeJS {
    interface ProcessEnv {
      NODE_ENV: string;
    }
  }
}
declare namespace Ambient {
  const constant: number;
  function fn(): void;
  class Klass {
    field: string;
    method(): void;
  }
}
declare const declared: Outer.Inner.Shape;
declare let declaredLet: number, declaredSecond: string;
declare class DeclaredClass {
  method(): void;
  method(x: number): void;
  prop: number;
}
declare enum DeclaredEnum {
  A,
}
declare type DeclaredType = string;
declare interface DeclaredInterface {}
export declare function exportedAmbient(): void;
export declare const exportedConst: number;
export enum Color {
  Red,
  Green = "green",
  Blue = 1 << 2,
}
export const enum Flags {
  None = 0,
}
enum Color {
  Extra = 10,
}
import alias = Outer.Inner.Deep;
import nsAlias = a.b.c;
export import exported = Outer.Inner;
type Q = typeof Outer.Inner.Deep;
type Q2 = typeof a.b.c.deep;
type Q3 = typeof Outer.fn<string>;
let q: typeof Outer.value = Outer.value;
const used = Outer.Inner.Level.High;
const viaAlias = new alias();
