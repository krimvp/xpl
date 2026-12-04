<?php
namespace First {
    const A = 1;
    class One { function go() {} }
    function first() {}
}

namespace Second\Deep {
    interface Two {}
    trait Three {}
}

namespace {
    class Global_ {}
    function global_fn() {}
    const G = 1;
}
