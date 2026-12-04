"use strict";
const path = require("node:path");
const { readFile, writeFile: write } = require("fs/promises");
const local = require("./legacy.js");
const dir = require("./src");
const up = require("..");
class Runner {
  constructor(queue) {
    this.queue = queue;
    this.started = false;
    this.pool = new Pool();
  }
  start() {
    this.started = true;
    return this.pool.run(this.queue);
  }
  static of = (q) => new Runner(q);
}
function Pool() {}
module.exports = Runner;
module.exports.Pool = Pool;
exports.default = Runner;
