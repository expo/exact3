# A routed web fragment cannot select the advertised memory or hash history

**Status:** Open  
**Systems:** Static web publications and embedded mounts  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1212.000 D5  
**Reviewed revision:** `027b6d105` (general review)

Build a routed app both standalone and with `exact --static-web build APP --out OUT --fragment exact-review`. Both builds succeeded. Both emitted `globalThis.navigation`, and neither output contained the memory history, hash reader or mount teardown. Two widgets intended to have independent memory histories have no supported build path to that behavior.

[The public build options](../web/src/lib.rs) at line 91 expose a mount ID. [The router generator](../web/src/routes.rs) at line 1156 unconditionally disables its embedded branch. [The history and CSS generators](../web/src/route_embed.rs) have no production caller. The test named [`embedded_memory_and_hash_history_adapters_and_shadow_css_isolate_host_page`](../web/tests/multi_window_1212.rs) directly calls the helpers and searches their output for strings. LLP 1212.000 lists isolation as holding.

Wire the history choice through publication and mounting. Build and mount two routed widgets through that entry point, navigate each, and verify independent Back, host URL and teardown. Cover hash history by navigating the host's fragment and reading the mounted route.
