# `CoreDrawing::take_cancelled` never settles cancelled tickets in `self.resources`, permanently wedging Canvas 2D draws

**Status:** Closed
**Systems:** Core engine Canvas drawing (`engine/core-engine/src/drawing.rs`, `engine/core-engine/src/draw_resources.rs`, `engine/core-engine/src/draw_records.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `CoreDrawing::take_cancelled` under `exact_app_calls` to call `self.resources.settled(ticket)` for each cancelled ticket and wake waiting Canvas draw records via `self.draws.wake(...)`, preventing cancelled tickets from leaving `pending > 0` indefinitely.
**Severity:** P1
**Related:** LLP 1184 (Mid-flight cancellation, Lost wakeups, Stalled pumps)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`CoreDrawing::take_cancelled` (`engine/core-engine/src/drawing.rs:574-576`) delegates straight to `self.core.take_cancelled()` without calling `self.resources.settled(ticket)` (`engine/core-engine/src/draw_resources.rs:56-78`) or waking waiting draw records (`engine/core-engine/src/draw_records.rs:284-298`). Per `Engine::take_cancelled` (`engine/api/src/lib.rs:750`), cancelled tickets require no reply.

### Reachable trigger
1. Under `--cfg exact_canvas_draw --cfg exact_app_calls`, mount a Canvas surface that reads resource `R` (without reading `pending(R)` or `current(R)`).
2. Issue work (`take_work` / `take_calls`), incrementing `R.pending` to `1`.
3. Cancel the in-flight work via route leave or argument change, and drain `Engine::take_cancelled()`.
4. Issue replacement work for `R` and deliver its reply.

### Actual vs. expected
- **Actual:** `R.pending` stays `>= 1` indefinitely (even after replacement requests succeed, transitioning `1 -> 2 -> 1`), permanently stalling `take_draws()` for that Canvas surface.
- **Expected:** Call `self.resources.settled(ticket)` for every ticket returned by `take_cancelled()` and wake waiting Canvas records when `pending == 0`, matching `CoreDrawing::deliver` (`engine/core-engine/src/drawing.rs:541-543`).
