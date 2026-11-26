/*---
description: A module refuses two formal parameters with the same binding name.
flags: [module]
negative:
  phase: parse
  type: SyntaxError
---*/
function duplicate(x, x) {}
$DONOTEVALUATE();
