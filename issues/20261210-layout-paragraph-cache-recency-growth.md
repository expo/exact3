# One cold paragraph lets layout-cache bookkeeping grow on every hot hit

**Open · P2 · layout/block**

Reviewed at `c8fd61b7eb`. LLP 1184 covers unbounded growth and cache eviction.

**Verification** Ran a two-entry probe against the prepared-paragraph cache.

Insert plain paragraphs A and B in that order. Keep A in the cache and hit B 10,000 times, as happens when another paragraph stays idle while B is laid out at changing widths. The probe retained two prepared values and 10,002 recency records. Each record occupied 64 bytes on this host. Further hits continue to grow the queue without changing the cache payload.

Each hit appends a stamp. Trimming stops at the first stamp that is still live, so A shields every superseded B stamp behind it. The payload byte cap and entry cap never trigger eviction in this sequence. Bound recency storage by resident entries and test a cold oldest entry alongside a hot one. [Cache lookup](../layout/block/src/inline_cache.rs#L91) · [Trimming](../layout/block/src/inline_cache.rs#L74) · [Layout caller](../layout/block/src/inline.rs#L762)
