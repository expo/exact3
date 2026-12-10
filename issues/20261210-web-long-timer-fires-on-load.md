# A 30-day Contract timer fires during page load on the web

**Open · P1 · web**

Reviewed at `c8fd61b7eb`. LLP 1184 covers units, clocks and boundaries.

**Verification** Ran a compiled Contract page in headless Chromium.

Compile a component with `state n = 0`, an action that increments `n`, and `task later when n == 0` containing `after(2592000000, inc)`. Render `counter-${n}`. The generated HTML contains `counter-0`. After a 200 ms virtual-time budget Chromium returned `counter-1`. The first increment is due after 30 days.

The compiler accepts delays through `u32::MAX`. The web scheduler passes the entire remaining delay to the browser’s signed 32-bit timer and runs the action on wake without rechecking the deadline. Sleep in representable chunks and verify the deadline before dispatch. Include delays immediately below and above 2,147,483,647 ms in the browser regression. [Accepted delays](../contract/lower/src/timers.rs#L45) · [Browser scheduler](../web/src/clock.js#L3)
