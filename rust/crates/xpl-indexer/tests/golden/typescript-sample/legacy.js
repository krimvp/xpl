(function (root, factory) {
  if (typeof define === "function" && define.amd) define(["exports"], factory);
  else factory((root.Lib = {}));
})(this, function (exports) {
  "use strict";
  var VERSION = "1.0";
  function Widget(name) {
    this.name = name;
    this.size = 0;
  }
  Widget.prototype.grow = function (by) {
    this.size += by;
    return this;
  };
  Widget.create = function () {
    return new Widget("x");
  };
  var helper = function () {
    return VERSION;
  };
  exports.Widget = Widget;
  exports.helper = helper;
});
var before = later;
function usesLater() {
  later = 2;
  return later + alsoLater;
}
function shadows() {
  hoistedInside = 1;
  if (true) {
    var hoistedInside = 2;
  }
  for (var i = 0; i < 3; i++) {}
  for (var k in before) {}
  for (var v of [1]) {}
  return hoistedInside + i + k + v;
}
var later = 1;
var alsoLater = 2;
function afterVars() {
  var later = 3;
  return later + alsoLater;
}
module.exports = { before, usesLater };
module.exports.extra = function extra() {};
exports.named = () => {};
Object.defineProperty(exports, "__esModule", { value: true });
function Old() {
  if (!(this instanceof Old)) return new Old();
  var self = this;
  self.items = [];
  this.count = 0;
}
Old.prototype = {
  constructor: Old,
  add: function (item) {
    this.items.push(item);
    this.count++;
  },
  get size() {
    return this.count;
  },
};
/** @type {import("./types").Config} */
const config = {};
/** @param {Widget} w */
function typed(w) {
  return w.name;
}
label: for (;;) {
  break label;
}
with (config) {
  before;
}
