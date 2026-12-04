#!/usr/bin/env node
/** Leading doc comment. */
// line comment
export /* inline */ const /* a */ value /* b */ = /* c */ 1; // trailing
/** Doc for fn. */
@decorator /* between */
export /* x */ default /* y */ class /* z */ Named /* w */ {
  /* before member */ method /* after name */ () /* before body */ {}
  // comment before decorator
  @dec // after decorator
  // between decorator and member
  decorated() {}
  @first
  /* between decorators */
  @second
  twice = 1;
  @onStatic static s() {}
  @onAccessor accessor acc = 1;
  @trailing
}
function /* c */ f(/* p */ a /* q */ : /* r */ Widget /* s */, /* t */) /* u */ : /* v */ Widget /* w */ {
  return /* x */ a /* y */ . /* z */ child /* 1 */ . /* 2 */ method /* 3 */ ( /* 4 */ );
}
const c /* 1 */ : /* 2 */ Widget /* 3 */ | /* 4 */ null = /* 5 */ ( /* 6 */ f /* 7 */ ) /* 8 */ ( /* 9 */ value /* 10 */ );
type U = /* lead */ | /* a */ Widget | /* b */ undefined;
type I = /* lead */ & /* a */ Widget & /* b */ { x: 1 };
import /* a */ { /* b */ x /* c */ as /* d */ y /* e */ } /* f */ from /* g */ "./x" /* h */;
import /* a */ def /* b */ from "./def";
export /* a */ { /* b */ y /* c */ as /* d */ z } /* e */;
new /* a */ Named /* b */ ( /* c */ );
c /* a */ . /* b */ child /* c */ = /* d */ null;
const r = require(/* a */ "./r" /* b */);
const i = import(/* a */ "./i");
class Impl extends /* a */ Named /* b */ implements /* c */ A, /* d */ B /* e */ {}
interface J extends /* a */ A, /* b */ B {}
describe(/* a */ "commented title" /* b */, /* c */ () => {
  // inside
  it(/* only comment */);
});
