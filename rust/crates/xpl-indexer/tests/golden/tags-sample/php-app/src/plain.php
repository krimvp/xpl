<?php
class NoNamespace
{
    const X = 1;
    public function method() {}
    public static function stat() {}
}
function plain() {
    function nested() {}
    class Conditional {}
}
if (true) {
    function conditional() {}
    class InIf { function m() {} }
}
const TOP = 1;
define('DEFINED', 2);
$closure = function () {};
interface I extends J, K {}
abstract class Base {}
