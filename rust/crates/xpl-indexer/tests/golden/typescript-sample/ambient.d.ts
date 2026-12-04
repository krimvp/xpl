export function plain(a: string): void;
export function plain(a: number): void;
export function generic<T>(x: T): T;
export const constant: number;
export let variable: string, second: Widget;
export class Klass<T> extends Base<T> implements Iface {
  constructor(x: T);
  private constructor();
  static create(): Klass<never>;
  method(): void;
  method(x: number): void;
  prop: T;
  readonly ro?: Widget;
  get accessor(): number;
  set accessor(v: number);
  protected abstract abs(): void;
  [index: string]: unknown;
}
export interface Iface {
  (x: number): string;
  method(): Widget;
}
export type Alias = Klass<string>;
export enum E {
  A,
}
export namespace NS {
  function inner(): void;
  const value: Widget;
  export { inner as renamed };
}
declare function unexported(): void;
declare const __DEV__: boolean;
declare module "*.css" {
  const classes: Record<string, string>;
  export default classes;
}
export default Klass;
export as namespace Lib;
export {};
export * from "./other";
declare global {
  var injected: Widget;
}
/// <reference types="node" />
