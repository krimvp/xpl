/**
 * What the test files of packages/indexer/test get for `vitest` under seam-cases.mts (seam-hooks.mts): enough
 * to run the body of every `it`, with assertions that check nothing. The tests are run for what they index,
 * not for their verdict: vitest gives that.
 */
interface Test {
  name: string;
  run: () => unknown;
}
const state: { tests: Test[]; after: (() => unknown)[]; path: string[] } = ((
  globalThis as any
).__xplSeamTests ??= { tests: [], after: [], path: [] });

export function describe(name: string, body: () => void): void {
  state.path.push(name);
  body();
  state.path.pop();
}
export function it(name: string, run: () => unknown): void {
  state.tests.push({ name: [...state.path, name].join(" > "), run });
}
export const test = it;
export function afterAll(run: () => unknown): void {
  state.after.push(run);
}
export function beforeAll(run: () => unknown): void {
  state.tests.push({ name: "(beforeAll)", run });
}

/** Any chain of properties and calls, ending nowhere: `expect(x).not.toEqual(y)`, `expect.objectContaining(z)`. */
const anything: any = new Proxy(function () {}, {
  get: (_target, key) => (key === "then" ? undefined : anything),
  apply: () => anything,
});
export const expect = anything;
export const vi = anything;
