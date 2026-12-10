# A late GET replaces the result of a newer forced refresh in the cache

**Open · P1 · loader**

Reviewed at `c8fd61b7eb`. LLP 1184 covers out-of-order completion and two sources of truth.

**Verification** Ran through `Loader::pump` and `Loader::complete` with the existing transport double.

Start a cacheable GET, then force a refresh of the same URL while it is in flight. Complete the refresh with body `new` at 2 ms and the first request with body `old` at 3 ms. Give both responses `Cache-Control: max-age=60`. At 4 ms an ordinary GET receives `old` without starting a third exchange. A later reader should retain the refreshed representation. Each original waiter can still receive its own response.

The wire index checks which flight owns the key when removing it. Cache publication lacks an equivalent ordering check. Extend `forced_join_check` to complete the forced request first and read the cache after both completions. [Wire index](../loader/src/core.rs#L129) · [Cache publication](../loader/src/core.rs#L373) · [Existing test](../loader/src/rfc1240_tests.rs#L114)
