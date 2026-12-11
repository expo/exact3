# `routeGuardEnforce` mutates `nav.tabs` in place before view validation, breaking atomic rollback on `CommitRefused`

**Status:** Open
**Systems:** web (`web/src/route_codec.rs`, `web/src/mutation.js`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (incomplete rollback, halfway failure), P13

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `web/src/route_codec.rs:482`, `routeGuardEnforce()` mutates inactive tab stacks in place (`t[1] = t[1].slice(0, i)`) before the turn validates the resulting view. Because `snapshot()` in `web/src/mutation.js:10-11` saves only a shallow reference to `nav`, rolling back via `putBack(saved)` after a `CommitRefused` does not restore the mutated tab entry array.

### Reachable trigger
In a tabbed web app with `route_guards`, execute a turn where `routeGuardEnforce()` truncates an inactive tab stack and the turn subsequently fails validation with `CommitRefused`.

### Actual vs. expected
- **Actual:** `putBack(saved)` restores `nav` pointing to the already-mutated tab array, leaving the inactive tab permanently truncated after a refused turn (violating P13).
- **Expected:** Clone `nav.tabs` entries before mutating in `routeGuardEnforce()` (or deep-snapshot `nav` before guard enforcement) so `CommitRefused` leaves all tabs unchanged.
