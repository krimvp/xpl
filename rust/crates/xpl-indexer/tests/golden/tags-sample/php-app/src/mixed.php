<!DOCTYPE html>
<html>
<body>
<?php class Before { function render() {} } ?>
<h1><?= $title ?></h1>
<?php function between() { ?>
  <p>inside a function</p>
<?php } ?>
<?php namespace Late; ?>
<p>text</p>
<?php
class AfterNamespace {}
?>
</body>
</html>
