import { Widget, makeWidget } from "./widget";
import * as lib from "./lib";
const direct = new Widget();
const qualified = new lib.inner.Gadget<string>();
const called = makeWidget();
const memberCalled = lib.factory.make();
const awaited = await makeWidget();
const chained = direct.child.sibling;
const optional = direct?.child?.sibling;
const elem = direct.items[0];
const nonNull = direct.child!;
const paren = (direct);
const casted = direct as unknown as lib.Other;
const castedAny = direct as any;
const castedFn = direct as () => void;
const asserted = <Widget>direct;
const assertedAny = <any>direct;
const satisfied = direct satisfies Widget;
const str = "s", tpl = `t`, num = 1, big = 1n, yes = true, no = false, rx = /r/, arr = [1], obj = {}, nul = null, undef = undefined;
const neg = -1, sum = 1 + 2, tern = yes ? direct : called, fn = () => 1, klass = class {};
const typed: Widget = makeWidget();
const typedUnion: Widget | null = null;
const typedArray: Widget[] = [];
const typedTuple: [Widget, number] = [direct, 1];
const typedGeneric: Map<string, Widget> = new Map();
const typedPromise: Promise<Widget> = Promise.resolve(direct);
const typedQualified: lib.inner.Gadget = qualified;
const typedPrimitive: string = "x";
const typedAny: any = makeWidget();
const typedUnknown: unknown = new Widget();
const typedNever: never = makeWidget();
const typedObject: object = {};
const typedLiteral: "a" = "a";
const typedFn: () => Widget = makeWidget;
const typedThis: ThisType<Widget> = {};
const typedReadonly: readonly Widget[] = [];
const typedParen: (Widget) = direct;
const typedOptional: Widget | undefined = undefined;
const typedThree: Widget | Gadget | null = null;
const typedTypeof: typeof direct = direct;
const typedKeyof: keyof Widget = "child";
const typedIndexed: Widget["child"] = direct.child;
const typedUpper: String = "x";
const typedSymbol: symbol = Symbol();
const typedVoid: void = undefined;
let uninit: Widget;
let uninitNone;
var varTyped: Widget = direct;
const long = direct.a.b.c.d.e;
const tooLong = direct.a.b.c.d.e.f;
const thisAlias = this;
const superLong = a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q.r.s.t.u.v.w.x.y.z();
const deepCall = a().b().c().d().e().f().g().h().i().j().k().l().m().n().o().p().q().r().s();
const mixedChain = (await direct.load()).child!.make<Widget>().done;
const newChain = new Widget().child;
const newCall = new (makeWidget())();
const newMember = new lib.Widget().build();
const awaitedMember = (await lib.load()).value;
const template = tag`x`;
const spreadCall = makeWidget(...arr);
const index = arr[0].field;
const generic = makeWidget<string>();
const parenCall = (makeWidget)();
const nonNullCall = makeWidget!();
const superDeep = ((((((((((direct))))))))));
const castChain = (direct as Widget).child;
const castCall = (direct as Widget).make();
const satChain = (direct satisfies Widget).child;
function scope(param: Widget, opt?: Gadget, def = new Widget(), init = makeWidget(), alias = param, { a }: Obj = {}, [b]: Arr = [], ...rest: Widget[]) {
  const inner = new Gadget();
  let reassigned = param;
  {
    const block = new Widget();
    var hoisted = new Gadget();
    for (const item of rest) {
      const inLoop: Widget = item;
    }
    for (let i = 0, w = new Widget(); i < 1; i++) {}
    for (const key in param) {}
    switch (1) {
      case 1:
        const inSwitch = new Widget();
    }
    try {
      const inTry = new Widget();
    } catch (error) {
      const inCatch = error as Error;
    } finally {
      const inFinally = 1;
    }
  }
  const arrowLocal = (p: Widget, q = p) => {
    const deep = p.child;
    return deep;
  };
  return function (fp: Widget) {
    const fnLocal = fp;
  };
}
class Holder<T> {
  field: T;
  typed: Widget;
  generic: Array<T>;
  inferred = new Widget();
  static shared: Holder<Widget> = new Holder();
  constructor(public item: T, private widget: Widget, protected gadget = new Gadget(), other: Widget, readonly fromCall = makeWidget()) {
    this.assignedParam = other;
    this.assignedNew = new Gadget();
    this.assignedT = item;
    this.assignedCall = makeWidget();
    this.assignedChain = widget.child;
    this.assignedUnknownParam = missing;
    this.typed = other;
    this.assignedTwice = new Widget();
    this.assignedTwice = new Gadget();
    const nested = () => {
      this.assignedInArrow = new Widget();
    };
    function inner() {
      this.assignedInFunction = new Widget();
    }
  }
  method(param: T, typed: Widget): T {
    this.notInConstructor = new Widget();
    const local: T = param;
    const inferred = param;
    return local;
  }
  generic2<U>(u: U, t: T, a: U[], m: Map<U, T>) {
    const x: U = u;
  }
}
const arrowParams = (a: Widget, b?: lib.Gadget, c = 1) => a;
const fnExpr = function (a: Widget) {};
const objMethods = {
  method(a: Widget) {
    const m = a;
  },
  arrow: (a: Gadget) => a,
  nested: { deep(a: Widget) {} },
};
type FnType = (notParam: Widget) => void;
interface WithMethod {
  method(sigParam: Widget): void;
  prop: (propParam: Widget) => void;
}
declare function ambient(ambientParam: Widget): void;
function over(a: string): void;
function over(a: Widget): void;
function over(a: any): void {}
abstract class Abstract {
  abstract method(absParam: Widget): void;
  overloaded(a: string): void;
  overloaded(a: Widget): void {}
}
