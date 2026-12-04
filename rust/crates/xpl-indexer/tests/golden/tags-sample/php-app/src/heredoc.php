<?php
$a = <<<EOT
class NotAClass {}
function not_a_function() {}
EOT;
$b = <<<'NOW'
namespace Fake;
NOW;
class Real {}
// class Commented {}
# function hashed() {}
/* interface Blocked {} */
