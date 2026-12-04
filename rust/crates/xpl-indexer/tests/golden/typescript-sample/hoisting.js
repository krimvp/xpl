// The first question about a bound name builds the table of `var`s from the statements seen so far.
function first() {
  early = 1;
  var early;
}
function second() {
  lateVar = 2;
  return lateVar;
  var lateVar;
}
var top1 = 1;
function third() {
  top1 = 3;
  if (x) {
    var top1;
  }
}
