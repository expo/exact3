# iOS `ImageLoader`/`ImageDiskCache`, `SceneVideoView.clipCorners`, and `Wake.swift` priority, clipping, and overflow defects

**Status:** Closed
**Resolution:** Promoted joined decode job priority in `ImageLoader.load`/`loadAsset`, captured `UITraitCollection.current` on main before off-main asset fallback, dispatched `SceneImageView.deinit` cancellation safely onto main when off-main, deduplicated and freshness-checked `prefetch`, fixed `ImageDiskCache.decodeImage` `fit == 4` pixel crop math and zero-scale guard, preserved `ExactSceneClipRect` masks in `SceneVideoView.clipCorners`, and clamped/rounded-up `Wake.swift` deadline and leeway conversions.
**Systems:** apple/swift (`ImageLoader.swift`, `ImageView.swift`, `Style.swift`, `Wake.swift`), apple/image-pipeline (`ImageDecodeScheduler.swift`, `ImageDiskCache.swift`), apple/video (`VideoView.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (thread affinity; numeric narrowing; clobbered masks), LLP 1240.003, LLP 1240.005, LLP 1042, LLP 1172.005 E1

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Three related defects across iOS image loading, video corner clipping, and wake timers:

1. **`ImageLoader` and `ImageDiskCache` defects (`ImageLoader.swift:120-125, 178-183, 316-339`, `ImageView.swift:45-48`, `ImageDecodeScheduler.swift:412-437`, `ImageDiskCache.swift:504-505, 549-567`):** Joining an existing flight in `ImageLoader.load` never promotes queued decodes via `scheduler.updatePriority(jobId, to: ...)`; `SceneImageView.deinit` calls `loader?.cancel` (which enforces `dispatchPrecondition(.onQueue(.main))`), trapping if the view deallocates off-main; `prefetch` duplicates concurrent fetches and skips expired disk entries; `loadAsset` reads `UITraitCollection.current` off-main; and `ImageDiskCache.decodeImage` for `fit == 4` (`object-fit: none`) divides `pixels` by `scale` (cropping raw pixels with point dimensions and trapping if `scale == 0`).
2. **`SceneVideoView.clipCorners` clobbers `ExactSceneClipRect` masks (`VideoView.swift:131-147`, `Style.swift:178, 271, 376`):** `clipCorners` unconditionally sets `self.layer.mask = nil`, wiping any `ExactSceneClipRect` mask whenever `<video>` combines `overflow: hidden` with `border-radius` or removes `paint`.
3. **Unchecked `Wake.swift` float-to-integer conversions (`Wake.swift:47-48, 112-114`):** Deadlines and leeways convert `Float`/`Double` directly via unchecked `UInt64(...)` / `Int(...)` (fatal Swift trap on extreme or infinite values), and the non-captured branch truncates downward instead of rounding up, causing early-wake spins.

### Reachable trigger
1. Promote a prefetched image to visible priority, release a `SceneImageView` off-main, or decode an `object-fit: none` image at >1x scale; combine `overflow: hidden` with `border-radius` on `<video>`; or arm a timer with a very large/infinite or fractional-millisecond deadline.

### Actual vs. expected
- **Actual:** Decode priority stays low, off-main dealloc traps, `object-fit: none` mis-crops (or traps at `scale == 0`), video `overflow: hidden` masks are erased, and extreme/fractional wake deadlines trap or spin early.
- **Expected:** Promote joined decode priorities, dispatch `cancel` safely if off-main, fix `loadAsset` trait capture and `fit == 4` pixel math, preserve `ExactSceneClipRect` masks alongside video corner clipping, and clamp/round-up `Wake.swift` deadline conversions safely.
