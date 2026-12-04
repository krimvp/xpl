const local = 1;
export default {
  name: "x",
  method() {},
  arrow: () => local,
  fn: function () {},
  "quoted": () => 1,
  [computed]: () => 2,
  nested: { deep() {} },
  get accessor() {
    return 1;
  },
  async *generator() {},
  local,
  ...spread,
} as const;
