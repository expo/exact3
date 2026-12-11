# `game/android` and `game/player`: Same-rate audio reconnect and full-ring drops permanently silence audio (`E0453`/`E0456`), and RT callback allocates on heap

**Status:** Closed
**Systems:** game (`game/android/src/audio.rs`, `game/player/src/output.rs`, `game/fixtures/plant-life/src/contract_hud.rs`), apple (`apple/world/swift/WorldAudio.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Packed a monotonic stream generation alongside sample rate in `AudioRenderNode`/`AudioBatchSender::stream_state()` (`try_push_for_generation`), updated sound sinks (including `game/fixtures/plant-life/src/contract_hud.rs`) to reopen `Sound` on generation changes and `HandoffError::Full` drops, and reserved `MAX_REALTIME_COMMANDS` (1024) in `Player::reserve` while bounding `PreallocatedRing::drain_into_no_alloc` and `push` to that capacity so RT callbacks never allocate.
**Severity:** P1
**Related:** LLP 1184 (two sources of truth, swallowed errors, thread affinity and RT-safety)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Three mobile/player audio defects cause permanent silence or real-time audio thread allocations:

1. **Same-rate mobile reconnect silence (`game/android/src/audio.rs:79,105-127`, `game/player/src/output.rs:120-136`, `apple/world/swift/WorldAudio.swift:196`, verified by running):** On `AAUDIO_ERROR_DISCONNECTED` (headphone/Bluetooth route change) or `set_foreground` `request_start()` error, `MobileAudioController` reopens at the same rate (`48_000 -> 48_000`) and calls `pull.configure(48_000)`. `AudioRenderNode::configure` installs a brand-new `Player` (`Mixer::clock.history = None`), while `AudioBatchSender` exposes only `active_sample_rate() -> u32` (still `48_000`, with no generation/epoch). Because `open_rate == hw_rate`, the frame thread never re-calls `sound.open(...)`; the next batch arrives with `first > 0` and no `AudioKind::History`, triggering `Mixer::admit` (`E0453`) and permanently latching `Player::refused`.
2. **Full-ring drop silence (`contract_hud.rs:1187-1205`, verified by reading):** Ignoring `Err(HandoffError::Full)` without reopening `Sound` leaves a batch sequence gap; the next batch triggers `E0456` (`batch_missing`) and permanently silences audio (unlike `game/native/sound/src/lib.rs:321-324`).
3. **RT-thread heap allocation (`game/player/src/output.rs:265-267,286-324`, verified by reading):** `configure` calls `player.reserve(64, MAX_REALTIME_CHUNK)` while `PreallocatedRing` holds up to 32 batches x 64 KiB and `drain_into_no_alloc` drains all slots in a single RT callback without a command cap, causing `Vec` reallocation (`malloc`/`free`) inside `render_interleaved_realtime`/`render_planar_realtime` in violation of `game/host/src/audio.rs:26`.

### Reachable trigger
1. Stream audio at `48_000 Hz`, invoke `configure(48_000)` to simulate a same-rate route reconnect, and push the next audio batch.
2. Fill the audio handoff ring so `HandoffError::Full` occurs, then push the next batch without reopening `Sound`.
3. Drain multiple queued batches exceeding 64 total commands in one RT callback.

### Actual vs. expected
- **Actual:** After same-rate `configure(48_000)`, `refusals` increments from `0` to `1` (`E0453`) and audio stays permanently silent; ring-full drop causes permanent `E0456` silence; RT callbacks allocate on the heap.
- **Expected:** Expose a monotonic stream epoch/generation alongside sample rate so reconnects always reopen `Sound` with fresh history; reopen `Sound` after `HandoffError::Full`; bound per-callback drained commands to the pre-reserved capacity so the RT callback never allocates.
