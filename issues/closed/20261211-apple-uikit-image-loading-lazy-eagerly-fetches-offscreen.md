# iOS UIKit host ignores `loading="lazy"` and eagerly fetches/decodes off-screen images (`P9`/`P11`)

**Status:** Closed
**Resolution:** Added SceneFlag.imageLazy (1 << 20) in scene/tables/scene.json, projected PropId::Loading="lazy" in engine/core-engine/src/{publication,image_sizes}.rs and apple/images/src/scene_bridge.rs, deferred off-screen (.behind) lazy network fetches in apple/swift/{ImageView,ImageHost}.swift, and wired scroll rebalance in apple/swift/Style.swift and apple/tool/src/build/swift_hooks.rs. Verified by exact-scene, exact-core-engine --test layout_env_1245 image_loading_lazy, and exact-apple-tool --lib swift_hooks.
**Systems:** scene (`tables/scene.json`), engine/core-engine (`publication.rs`), apple/swift (`ImageHost.swift`, `ImageView.swift`, `Style.swift`, `Reports.swift`), apple/tool (`build/swift_hooks.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1172 (P9, P11), LLP 1240.005, LLP 1240.006

Verification: verified by running at `7736324c1`.

`kernel/tables/schema.json` already admits `loading="lazy" | "eager"` (`PropId::Loading`, id 310), and `exact-static-web` honors it on Web (`web/src/props.rs`), deferring network fetches for off-screen images until they approach the viewport. On iOS, however, `PropId::Loading` is carried in the engine properties table (`engine/core-plan` `CARRIED`), never projected into the scene, and `apple/swift/ImageHost.swift::imageFace` unconditionally calls `SceneImageView.configure(...)` -> `ImageLoader.load(...)` for every mounted image — even images thousands of points below the fold (`ImagePriority.behind`).

In a multi-page product catalog grid with `loading="lazy"` on product thumbnails, launching the iOS app immediately fires **137–594 HTTP image requests** and decodes off-screen bitmaps at boot, wasting network bandwidth, CPU, and RSS, and violating `P11` (Web vs. iOS semantic parity) and `P9` (pay for what you use).

### Expected
1. Project `loading="lazy"` onto one bit of the existing `SceneFlag` word (`imageLazy`, `1 << 20`, zero `SCHEMA_DIGEST` rotation and zero new `scene.json` side table — matching `fieldMultiline` in `LLP 1245.000` S2).
2. In `apple/swift/ImageView.swift` / `ImageHost.swift`: when `n.flags & SceneFlag.imageLazy != 0`, defer starting the network fetch (`ImageLoader.load`) while `classifyImagePriority(...) == .behind` (outside the `contentRect.insetBy(dx: -300, dy: -600)` lookahead band).
3. When any `SceneScroll` scrolls (even when `REPORTS` is not linked!) or during `scheduleImagePriorityRebalance()`, re-evaluate deferred `SceneImageView`s and start loading any image that enters `.visible` or `.lookahead`.
4. Add hostless engine tests (`exact_scene::flag::IMAGELAZY` set iff `loading="lazy"`, clear for `loading="eager"` or absent) and Darwin Swift runtime tests proving a `.behind` lazy image issues 0 network requests until scrolled into the lookahead band.
