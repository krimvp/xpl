import { describe, it, test, expect, beforeEach } from "vitest";
import { build } from "./build";
function build2() {}
const helper = () => {};
describe("build", () => {
  beforeEach(() => {});
  it("works", () => {
    expect(build()).toBe(1);
  });
  it("works", () => {});
  test("a.b#c  d\te\nf", async () => {});
  it(`template title`, () => {});
  it(`with ${"substitution"}`, () => {});
  it("escaped \"quote\" and \\ backslash \u00e9 \x41", () => {});
  it('single \'quoted\'', function () {});
  it("  padded  ", () => {});
  it("", () => {});
  it("   ", () => {});
  it(".", () => {});
  it("no callback");
  it("todo").todo;
  it.todo("todo title");
  it.only("only", () => {});
  it.skip("skipped", () => {});
  it.concurrent.only("chained modifiers", () => {});
  it.skip.only.concurrent.fails("four modifiers", () => {});
  it.a.b.c.d.e("five members", () => {});
  it.each([1, 2])("each %i", (n) => {});
  it.each`
    a | b
    ${1} | ${2}
  `("tagged each $a", ({ a }) => {});
  it.skipIf(process.env.CI)("skip if", () => {});
  it.runIf(true).each([1])("run if each", () => {});
  it.unknown("unknown modifier", () => {});
  test.for([1])("not a modifier", () => {});
  describe("nested", () => {
    describe("deeper", function () {
      it("deep test", () => {});
      const local = 1;
      function localFn() {}
    });
    if (process.platform === "linux") {
      it("in if", () => {});
    } else if (x) {
      it("in else if", () => {});
    } else {
      it("in else", () => {});
    }
    for (const n of [1]) {
      it("in for", () => {});
    }
    for (let i = 0; i < 1; i++) it("in for no block", () => {});
    while (false) {
      it("in while", () => {});
    }
    do {
      it("in do", () => {});
    } while (false);
    try {
      it("in try", () => {});
    } catch (e) {
      it("in catch", () => {});
    } finally {
      it("in finally", () => {});
    }
    {
      it("in block", () => {});
    }
    switch (1) {
      case 1:
        it("in switch", () => {});
    }
    [1].forEach((n) => {
      it("in forEach", () => {});
    });
    label: it("labelled", () => {});
  });
  describe(Class.name, () => {
    it("under computed describe", () => {});
  });
  describe(`computed ${x}`, () => it("arrow body test", () => {}));
  describe("arrow body", () => it("inner arrow", () => {}));
  describe("arrow body call", () => helper());
  describe("no callback describe");
  describe("callback first", () => {}, 1000);
  describe("options", { timeout: 1 }, () => {
    it("with options", { retry: 2 }, () => {});
  });
  describe("two callbacks", () => { it("first cb", () => {}); }, () => { it("second cb", () => {}); });
});
describe("helper", () => {
  it("collides with const helper", () => {});
  describe("inside dropped", () => {
    it("also dropped", () => {});
  });
});
describe("build2", () => {
  it("collides with function", () => {});
});
describe("Suite", () => {
  it("Case", () => {});
});
suite("mocha suite", function () {
  test("mocha test", function () {});
  context("ctx", () => {
    specify("not a test function", () => {});
  });
});
context("top context", () => {});
it("top level it", () => {});
test("top level test", () => {});
test(computed, () => {});
test(computed);
test();
it;
describe.each([[1, 2]])("each describe %i", (a, b) => {
  it("in each describe", () => {});
});
xdescribe("jasmine x", () => {});
fdescribe("jasmine f", () => {});
export function exported() {}
describe("exported", () => {
  it("collides with later export", () => {});
});
describe("Suite.Case", () => {});
describe("after", () => {
  function declaredInTest() {}
  class ClassInTest {}
  const arrowInTest = () => {};
  it("x", () => {
    function deepInTest() {}
  });
});
if (cond) {
  describe("top-level if", () => {
    it("inside", () => {});
  });
}
for (const x of xs) describe("top-level for", () => {});
namespace NS {
  describe("in namespace", () => {});
  export function real() {}
}
await describe("awaited", () => {});
void it("voided", () => {});
describe("depth 1", () => { describe("depth 2", () => { describe("depth 3", () => { describe("depth 4", () => { describe("depth 5", () => { describe("depth 6", () => { describe("depth 7", () => { describe("depth 8", () => { describe("depth 9", () => { describe("depth 10", () => { describe("depth 11", () => { describe("depth 12", () => { describe("depth 13", () => { it("leaf 13", () => {}); }); }); }); }); }); }); }); }); }); }); }); }); });
