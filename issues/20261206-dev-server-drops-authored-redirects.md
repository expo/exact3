# The development server returns 404 for Shop's authored redirects

**Status:** Open  
**Systems:** CLI dev server and static web route manifest  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Dropped plumbing · Closed vocabularies, wildcards and match order · Version skew  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the development server on the checked-in Shop app.

Start `exact dev --no-interactive` in a copy of Shop. A GET of `/products/test-item` returned 404 with no `Location` header. Its destination `/product/test-item` returned 200. `/collections/linen` also returned 404. The generated manifest declares both legacy patterns as 302 redirects. An escaped literal alias that includes a document still returned 308. [Shop routes](../apps/shop/app.contract)

The publisher emits authored redirects with a pattern, destination, parameter map and status at lines 498–509. The dev reader requires a `document` at line 261 before it checks `redirect`, so it discards those rows. Even with a retained row, line 434 returns a literal destination template without substituting the matched parameters. [Manifest writer](../web/src/routes.rs) · [Development server](../cli/src/ops/dev/server.rs)

Consume redirect rows as their own manifest variant and resolve the parameter map using the same route rules as the app. Exercise both Shop patterns through the HTTP server and check the status and concrete `Location`.
