<?php
namespace Broken;

class Before { function ok() {} }

class Unclosed {
    function bad( {
    }
    function after() {}

function tail() {}

namespace Next;
class Last {}
