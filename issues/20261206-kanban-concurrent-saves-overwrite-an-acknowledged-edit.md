# Concurrent Kanban saves can discard an acknowledged card

**Status:** Open  
**Systems:** Terminal Kanban persistence  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1184  
**Lenses:** Check, then act · Wrong scope  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running two independent board processes.

Open the same board in two processes, then add a different card in each. In a synchronized run against a board containing one 2 MB description, both `Kanban` instances returned from `board` with `dirty() == false` and an empty `error()`. Reopening the file showed the original card and just one of the two additions. The other edit had been reported as saved.

At lines 526–565 each writer checks the disk stamp, clones and serializes the board, then renames its own temporary file over the destination. Both processes can pass the stamp check against the same version. The separate temporary files make each replacement atomic without protecting the comparison that precedes it. [Kanban persistence](../apps/tui-kanban/src/lib.rs)

Serialize the stamp comparison and replacement across processes sharing a board. Exercise two writers opened at the same revision. Both edits must survive or the losing writer must retain its edit as dirty and report a conflict.
