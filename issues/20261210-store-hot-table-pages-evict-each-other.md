# Two frequently read table pages can miss a 256-slot store cache on every access

**Open · P2 · store**

Reviewed at `c8fd61b7eb`. LLP 1184 covers cache eviction and repeated work.

**Verification** Ran the decoded-page cache with a full slot table and two alternating addresses.

Fill the cache with 256 distinct high-address pages, then alternate 200 lookups of two lower-address pages, inserting on each miss as the store reader does. The cache stayed at 256 entries and recorded zero hits. After the first misses, 255 untouched pages remained resident while the two pages in active use continually displaced each other.

The vector is sorted by file and offset. Eviction removes index zero and a hit records no recency. A reader revisiting early pages of a run after scanning later ones can repeatedly incur file reads, checksums and decoding. Choose victims using access history within the existing byte and slot ceilings. Test the alternating hot pair after a cold scan. [Address-ordered cache](../store/web/src/native/runs/read.rs#L38) · [Eviction](../store/web/src/native/runs/read.rs#L75) · [File read on miss](../store/web/src/native/runs/read.rs#L343)
