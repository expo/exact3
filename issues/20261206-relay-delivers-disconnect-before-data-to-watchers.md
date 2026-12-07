# The relay delivers a disconnect ahead of already queued input to watchers

**Status:** Open  
**Systems:** Game multiplayer relay and parity tests  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1183.022 N3–N4  
**Reviewed revision:** `027b6d105` (general review)

Create a simulated relay with base delay 1 and jitter 0. Join two players and one watcher. Stall player 0 for three ticks, broadcast one packet from that player, then disconnect it. At tick 1 the watcher received the disconnect. It received the earlier payload at tick 4. At tick 4 the surviving player received the payload first and the disconnect second. Both endpoints should retire the slot after the same input prefix.

[The relay](../game/net/src/relay.rs) enforces the previous delivery time at lines 170–174 and 201–205 only for endpoints numbered below `MAX_PLAYERS`. Watcher IDs start at 100. Sorting each drain by scheduled time then exposes the inverted order. This can give a watcher a different cutover tick and makes the parity fixture exercise a different transport contract.

Track FIFO order for every sender and recipient, including watchers, across both data and membership packets. Exercise delayed data immediately followed by disconnect and compare the ordered sequences at a player and a watcher.
