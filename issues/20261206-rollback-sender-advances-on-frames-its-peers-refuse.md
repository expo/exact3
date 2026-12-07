# Rollback senders advance on an input packet their peers must reject

**Status:** Open  
**Systems:** Game rollback input protocol  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1183.022 N2  
**Reviewed revision:** `027b6d105` (general review)

Pass 33 ordinary button events for one tick to `RollbackNetSession::step_local`. A Drift sender returned a packet and advanced from tick 0 to tick 1. The peer decoder rejected that exact packet with `input event count 33 exceeds MAX_EVENTS_PER_TICK`. With reliable delivery the receiver still cannot confirm the frame the sender installed.

[`WireMessage::encode_bytes`](../game/net/src/wire.rs) at lines 54–66 enforces the byte limit alone. Its decoder enforces the 32-event limit at line 95. [The local step](../game/net/src/session.rs) at lines 178–210 treats successful encoding as admission and then changes the input buffer and simulation.

Apply the same frame validation before local mutation and outbound encoding. Exercise 32 and 33 ordinary events and assert that a refused step preserves the frontier, hash and input coverage. Every returned packet should be accepted by the peer decoder.
