# An already expired HTTP response receives a new stale-while-revalidate window

**Open · P2 · loader**

Reviewed at `c8fd61b7eb`. LLP 1184 covers units, clocks and boundaries.

**Verification** Ran through the loader with a monotonic test clock.

Return a 200 GET at 0 ms with `Cache-Control: max-age=10, stale-while-revalidate=20`, `Age: 120` and an ETag. Issue the same GET at 1 ms. The loader delivers the old body immediately and starts a background request. At 120 seconds of age the full 30-second allowance has elapsed. The second caller should wait for the wire response.

Storage subtracts Age from the fresh interval with saturation at zero. Lookup then adds the full stale interval to that zero, losing time already spent stale. LLP 1240.001 D2 specifies the same saturated fresh interval and separate stale duration. Track both expiry points or the initial age in the implementation and the design. Exercise ages inside and beyond the stale interval, including exactly 30 seconds. [Design equation](../llp/1240.001-coherent-loader-coalescing-rfc9111-cache-and-android-transport.rfc.md#L80) · [Stored freshness](../loader/src/cache.rs#L250) · [Stale lookup](../loader/src/cache.rs#L188) · [Background delivery](../loader/src/core.rs#L641)
