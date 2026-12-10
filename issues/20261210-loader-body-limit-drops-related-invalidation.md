# Refusing a large mutation response body discards related cache invalidations

**Open · P2 · loader**

Reviewed at `c8fd61b7eb`. LLP 1184 covers halfway failure and dropped plumbing.

**Verification** Ran with a 16-byte loader body ceiling.

Cache `GET https://api.example/items/1`. Send a POST to `https://api.example/items` and return 201, an absolute `Location` naming the cached item, and a 32-byte body. The caller receives the expected body-ceiling refusal. The next GET still serves the pre-mutation value. With a one-byte POST response body that GET goes to the wire.

The server mutation succeeded in both cases. `complete` saves the success flag, then replaces the whole response with a failure. When the pump applies invalidation it sees an empty header slice. Retain the related invalidation targets before dropping the oversized body, and assert both the refusal and the ensuing cache miss. [Response conversion](../loader/src/core.rs#L186) · [Invalidation during publication](../loader/src/core.rs#L332)
