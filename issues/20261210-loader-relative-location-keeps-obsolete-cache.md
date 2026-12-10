# A mutation with a relative Location leaves the target’s cached data fresh

**Open · P2 · loader**

Reviewed at `c8fd61b7eb`. LLP 1184 covers asymmetric paths and dropped plumbing.

**Verification** Ran a mutation and read back its related URL through the loader.

Cache `GET https://api.example/items/1` for 60 seconds. Complete `POST https://api.example/items` with status 201 and `Location: /items/1`. Reading the item again returns its pre-mutation body. Two wire requests have started. Giving the same response the absolute URL starts a third request as expected. The same-origin invalidation promised by LLP 1240.001 D2 should be independent of how the response spells the URI reference.

`invalidate_related` compares the raw header origin and passes the raw value to `invalidate_url`. Resolve the reference against the request URL before comparing and invalidating. Cover absolute-path and path-relative values for both supported headers. [Invalidation](../loader/src/cache.rs#L143) · [Origin extraction](../loader/src/cache.rs#L451)
