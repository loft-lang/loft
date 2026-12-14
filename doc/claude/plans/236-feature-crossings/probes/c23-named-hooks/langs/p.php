<?php
$it = new ArrayIterator(["a", "b", "c"]);
$a = $it->current(); $r = $it->next(); $b = $it->current();
$f = fopen("php://memory", "w+"); fwrite($f, "abc"); rewind($f); fgetc($f);
echo "php current ", $a, " | next() returns ", var_export($r, true), " | current ", $b, " | ftell ", ftell($f), "\n";
