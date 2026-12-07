# One tick of input delay permanently stalls both rollback peers

**Status:** Open  
**Systems:** Game rollback multiplayer  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1183.008.006 M2–M3  
**Reviewed revision:** `027b6d105` (general review)

Start two Drift peers with `NetConfig::for_players(Some(Player(i)), 2, 4)`, set `input_delay = 1` on both, and exchange every packet after each quiet local step. The peers reached frontier 4 with no confirmed tick. The fifth step returned `WindowFull` and neither peer could send anything that unblocks the other. With delay zero the same probe confirmed tick 4 and reached frontier 5.

[`step_local`](../game/net/src/session.rs) at lines 172–187 sends the first input for tick 1. The constructor starts with empty buffers and no contiguous coverage, and `advance_contiguous_through` at line 349 waits for tick 0. Further packets for ticks 2 and up cannot fill that gap. A loaded simulation starting at a later base tick has the same missing prefix relative to its base.

Account for the initial quiet ticks when negotiating or starting delayed input. Run two peers with a nonzero delay for longer than the rollback window, check their confirmed hashes, and repeat from a saved boundary.
