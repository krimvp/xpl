var seen = 1;
function reader() {
  return seen + unseen;
}
function writer() {
  seen = 2;
  unseen = 3;
  var seen, unseen;
}
var unseen = 4;
function again() {
  seen;
  unseen;
  var unseen;
}
