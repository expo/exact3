# An unguarded web reset navigates other tabs away from their work

**Status:** Open  
**Systems:** Static web routing  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1212.000 D4  
**Reviewed revision:** `027b6d105` (general review)

A wizard or shop that uses `reset(nav, "/")` can send every open tab of the same app back to its home screen. LLP 1212.000 D4 reserves that cross-window behavior for apps with route guards.

In a published two-route app with no guards, open `/notes/1` in two tabs and push `/notes/2` in the first. Press a button bound to `reset(nav, "/")` there. In Chrome, both tabs moved to `/` and both router stacks shrank to one visit. The first tab also wrote an `exact:af:` key to local storage. The other tab should keep its URL, visit and history.

[The router generator](../web/src/routes.rs) selects `auth-fence` at line 1155 whenever either a guard or a reset is present. [The emitted reset](../web/src/route-session.js) then calls `routeFenceBump` at line 28. The guardless receiver has no admission check to keep its current visit and opens the broadcast URL. The shipping shop also declares an ordinary reset in [its Contract source](../apps/shop/app.contract).

Select the cross-tab fence from the guard declaration. Keep the reset operation available without it. Exercise two tabs of both a guarded and an unguarded publication, and assert the sibling tab's URL and visit after the reset.
