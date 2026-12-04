export * from "./all";
export * as everything from "./all";
export type * from "./types";
export type * as types from "./types";
export { a, b as c, default, default as d, type T, type U as V } from "./named";
export type { W, X as Y } from "./types";
export {} from "./empty";
export { "string name" as strName, plain as "quoted alias" } from "./strings";
const local = 1,
  other = 2;
function fn() {}
class Klass {}
type Alias = string;
export { local, other as renamed, fn as default, Klass, type Alias, type Alias as Alias2 };
export type { Alias as Alias3 };
export {};
export const direct = 1,
  second = () => {};
export function declared() {}
export class DeclaredClass {}
export interface DeclaredInterface {}
export type DeclaredType = number;
export enum DeclaredEnum {}
export namespace DeclaredNs {}
export abstract class DeclaredAbstract {}
export async function declaredAsync() {}
export as namespace UmdGlobal;
