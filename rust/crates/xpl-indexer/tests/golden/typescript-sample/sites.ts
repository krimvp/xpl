import { api, Client, run } from "./api";
run();
run?.();
run!();
(run)();
((run))();
(run as any)();
(<any>run)();
run<string>();
run`tagged`;
api.get("/x");
api.v1.users.list({ page: 1 });
api?.v1?.users?.list?.();
api!.get!();
(api.get)();
(api).get();
api["computed"]();
api[key].method();
api.get("/a").then((r) => r.json()).catch(console.error).finally(() => {});
(await api.get("/b")).json();
new Client();
new Client;
new Client<string>({});
new api.Client();
new api.v1.Client();
new (api.Client)();
new (getClass())();
new new Meta()();
new this.Ctor();
new.target;
this.method();
this.a.b.c();
super.method();
getObj().method().other();
arr[0]();
fns.map((f) => f())[0]();
(() => {})();
(function () {})();
(cond ? a : b)();
a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q();
a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q.r();
a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q.r.s.t();
a().b().c().d().e().f().g().h().i().j().k().l().m().n().o().p();
a().b().c().d().e().f().g().h().i().j().k().l().m().n().o().p().q();
a().b().c().d().e().f().g().h().i().j().k().l().m().n().o().p().q().r().s();
"str".toUpperCase();
`tpl`.trim();
[1, 2].map(String);
({}).toString();
(1).toFixed();
/re/.test("x");
x = 1;
x += 1;
x ||= 2;
x ??= 3;
x **= 2;
x++;
--x;
this.x = 1;
this.x++;
a.b.c = 1;
a.b.c -= 1;
a.b.c++;
a[0] = 1;
a["k"]++;
(x) = 1;
(a.b) = 2;
x! = 3;
(a.b!) = 4;
[x, y] = [1, 2];
({ x, y } = obj);
a().b = 1;
new A().b = 2;
(await p).c = 3;
(x as any) = 5;
longCall(
  1,
  2,
  3,
  4,
  5,
  6,
  7,
  8,
);
longCall(
  1,
  2,
  3,
  4,
  5,
  6,
  7,
  8,
  9,
);
api.v1.users.list(
  1,
  2,
  3,
  4,
  5,
  6,
  7,
  8,
  9,
  10,
);
api
  .v1
  .users
  .a
  .b
  .c
  .d
  .e
  .f
  .g
  .h
  .list(
    1,
  );
longTarget = {
  a: 1,
  b: 2,
  c: 3,
  d: 4,
  e: 5,
  f: 6,
  g: 7,
  h: 8,
  i: 9,
};
a.b.longTarget = {
  a: 1,
  b: 2,
  c: 3,
  d: 4,
  e: 5,
  f: 6,
  g: 7,
  h: 8,
  i: 9,
};
new Client({
  a: 1,
  b: 2,
  c: 3,
  d: 4,
  e: 5,
  f: 6,
  g: 7,
  h: 8,
  i: 9,
});
describe.skip;
f(g(h(i(j(k(l(m(n(o(p(q(r(s(t(u(v(w(1))))))))))))))))));
function local() {
  function innerFn() {}
  const arrowFn = () => {};
  let v = 0;
  innerFn();
  arrowFn();
  v = 1;
  v++;
  run();
  local();
  const run2 = run;
  run2();
  ((cb) => cb())(innerFn);
  try {
    risky();
  } catch (e) {
    e.handle();
    e = null;
  }
  for (const f of fns) f();
  for (let i = 0; i < 1; i++) i = 2;
}
class K extends Client {
  constructor() {
    super();
    super.init();
  }
  m() {
    K.s();
    this.m();
    m();
  }
  static s() {}
}
