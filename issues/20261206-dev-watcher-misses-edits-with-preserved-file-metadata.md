# The development watcher misses source edits when file size and modification time are preserved

**Status:** Open  
**Systems:** CLI live reload  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Under-keyed caches and unstable identity · OS-version, platform and environment cliffs  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the built CLI against a copy of Hello.

Start `exact dev --no-interactive`, change `Hello world` to `Hello there` in `app.contract`, and preserve the original modification time. Across multiple polling intervals the version endpoint stayed at generation 1 and the HTTP response still contained `Hello world`. Touching the same file without changing its contents advanced the version to generation 2 and served `Hello there`.

The snapshot stores only relative path, byte length and modification timestamp at lines 15–17 and 49–57. A same-length source replacement from an editor or copy tool that preserves timestamps compares equal. The poller only rebuilds when those snapshots differ. [Input fingerprint](../cli/src/ops/dev/watch.rs) · [Rebuild loop](../cli/src/ops/dev.rs)

Use an input fingerprint or equivalent change signal that can distinguish these edits. Test a metadata-preserving replacement through the live server and check both its revision endpoint and rendered content.
