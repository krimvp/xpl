const Foo = require("./foo");
const { fa } = require("./a");

function make() {
  const made = new Foo();
  fa();
  return made.go();
}

module.exports = { make };
