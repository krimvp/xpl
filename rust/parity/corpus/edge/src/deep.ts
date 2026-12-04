// Deep nesting: functions in functions, blocks in blocks.
export function level0(): number {
  function level1(): number {
    function level2(): number {
      function level3(): number {
        function level4(): number {
          function level5(): number {
            function level6(): number {
              function level7(): number {
                function level8(): number {
                  function level9(): number {
                    function level10(): number {
                      function level11(): number {
                        function level12(): number {
                          function level13(): number {
                            function level14(): number {
                              function level15(): number {
                                function level16(): number {
                                  function level17(): number {
                                    function level18(): number {
                                      function level19(): number {
                                        function level20(): number {
                                          function level21(): number {
                                            function level22(): number {
                                              function level23(): number {
                                                function level24(): number {
                                                  return 24;
                                                }
                                                return level24();
                                              }
                                              return level23();
                                            }
                                            return level22();
                                          }
                                          return level21();
                                        }
                                        return level20();
                                      }
                                      return level19();
                                    }
                                    return level18();
                                  }
                                  return level17();
                                }
                                return level16();
                              }
                              return level15();
                            }
                            return level14();
                          }
                          return level13();
                        }
                        return level12();
                      }
                      return level11();
                    }
                    return level10();
                  }
                  return level9();
                }
                return level8();
              }
              return level7();
            }
            return level6();
          }
          return level5();
        }
        return level4();
      }
      return level3();
    }
    return level2();
  }
  return level1();
}

export const nested = { a: { b: { c: { d: { e: { f: { g: { h: { i: { j: () => level0() } } } } } } } } } };

export class Outer {
  static Inner = class {
    static Innermost = class {
      run(): number {
        if (true) { if (true) { if (true) { if (true) { return level0(); } } } }
        return 0;
      }
    };
  };
}
