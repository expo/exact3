# macOS `<video>` fails to compile Swift (`ExactSceneVideo`/`.video` vs `ExactSceneVideoMedia`/`.videomedia`)

**Status:** Closed
**Systems:** host/macos (`src/links.rs`), apple/video (`VideoView.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `emit_video_and_world_links` in `host/macos/src/links.rs` to emit `ExactSceneVideoMedia`, `SceneTable.videomedia`, and default paused flag `1` matching iOS.
**Severity:** P0
**Related:** LLP 1184 (cross-boundary generated schema drift), LLP 1042, LLP 1252 Slice 3

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`host/macos/src/links.rs:1018-1022` emits `ExactSceneVideo? = snapshot.row(id, .video)` into generated `Links.swift`, whereas `Scene.h` and `Scene.swift` define `ExactSceneVideoMedia` and `SceneTable.videomedia`. Additionally, `links.rs` defaults `flags` to `0` (unpaused) instead of matching iOS's default `1` (paused) at `apple/video/VideoView.swift:370`.

### Reachable trigger
1. Compile any Contract app containing `<video>` and run `exact build macos` (or run `exact_macos::links::emit_links` on a `<video>` plan).

### Actual vs. expected
- **Actual:** `Links.swift` references nonexistent `ExactSceneVideo` and `.video`, causing Swift compilation to fail (confirmed by running a probe against `exact_macos::links::emit_links`).
- **Expected:** Emit `ExactSceneVideoMedia` and `.videomedia` in `host/macos/src/links.rs:1018-1022` and default `flags` to `1` (paused) for parity with iOS.
