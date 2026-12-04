# The native host's live window reports no frame times, so how fast a game runs on this machine cannot be read

**Status:** Open
**Systems:** game/native (`Command::parse`, the world thread's frame loop)
**Author:** Beechwood showcase
**Date:** 2026-12-04
**Severity:** P4
**Related:** LLP 1183 D10 (the native host)

Verification: verified by reading and by running (`--report` without `--held` is refused).

### Trigger
1. Run a heavy game live in a window: `cargo run --release -p exact-game-beechwood --example window`.
2. Ask how many frames a second it draws, or how long its frames take on the GPU.

### Actual vs. Expected
- **Actual:** `--report` is a script option and needs a held clock (`a script needs a held clock; fix: add --held`). A held run draws offscreen frame by frame, so its times are not the live window's. The live run prints only the screen it chose. Nothing says whether the window keeps sixty frames a second, or what the frame time is.
- **Expected:** a live run can write a summary at exit, or print one every few seconds: frames shown, frames dropped against the display's period, and the time from encode to present (median and 95th percentile).

### Suggested Fix and Regression Test
- Accept `--report <file>` on a live run; the world thread already knows when it encodes and when the display takes the frame. Write the summary when the window closes.
- Test: a live offscreen run of `--seconds 1` with `--report` writes about one second's frames at the display period; a seeded loop that records no presents is refused.

### Siblings checked
The web host has its own timing in the page; the Apple world host reports through its record, not through the native host.
