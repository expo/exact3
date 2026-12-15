# LLP 1237: iOS startup bottlenecks and fast-path anatomy in exact3

**Type:** Research
**Status:** Draft, 2026-12-08
**Systems:** `apple/`, `apple/swift/`, `apple/tool/`, `engine/core-engine/`, `engine/host/`, `scene/`, `kernel/schema/`, `plan/`
**Governs:** `apple/Cargo.toml`, `apple/swift/App.swift`, `apple/swift/OriginStartup.swift`, `apple/swift/Applier.swift`, `apple/swift/TextMeasurement.swift`, `apple/tool/src/build.rs`, `apple/tool/src/build/core_product.rs`
**Related:** LLP 1162.000 (requests at process start), LLP 1164 (launch beside UIKit stub), LLP 1172 (P2, P9, P11, P12, P14, P18), LLP 1172.003 (launch at full speed), LLP 1172.006 (memory and size), LLP 1177.003 (where bytes and launch go), LLP 1177.013 (why linking SafariServices shortens UIKit's start), LLP 1190 (incremental demand-driven core), LLP 1206 (Values 1a, 5, 6), LLP 1207 (D1, D2), LLP 1237.000, LLP 1237.001, LLP 1238

## Summary

On an iPhone Duo running iOS 27.1 (`apple/launch-link.toml`, Reading 9), process-cold `devicectl` tool-activation readings to the first display-grid instant strictly after initial content draw (not physical presentation) put `exact3 hello` (default interim-catalogue launch-linked build) at **54.933 ms median** (**56.183 ms** commit median; **4,268,288 B** signed observation executable, **4,201,072 B** separately recorded unsigned release executable). In paired alternating rounds, `exact3 hello` sits **+2.963 ms median** behind a linked 138,384 B bare UIKit reference app (**52.012 ms**) and **-24.739 ms median** faster than the 17.80 MB `exact2 hello` (**74.700 ms**). Separately, `LLP 1190` C8 records an explicit `no_std` Core `hello` build at **773,304 B** stripped (under the 2,000,000 B bound in `apple/tool/tests/product_paths.rs:631-647`), with its own paired link maps and physical-device launch comparison — distinct from Reading 9 and from the still-unmeasured `std` Core products.

A direct source audit of `exact3` separates what is measured from what remains a hypothesis to verify on hardware, and isolates **six concrete iOS startup surfaces** where real apps (`notes`, `notebook`, `apple-list`, `apple-images`, routed/tabbed apps) pay avoidable work or linked code:

1. **Residual `exact-kernel` and `vendor/taffy` target edges in non-`no_std` Core builds (and separate `exact-runner` edges on Origin).** `apple/ledger.toml` caps the **default interim-catalogue** builds (`BuildAction::Link`, linking `exact_runner` + `exact_kernel` + `taffy`), not explicit `exact_core_product` builds. On `exact_core_product` (`apple/tool/src/build/core_product.rs:394-411`), minimal release `session` builds with generated links (`!development && !images && !worlds && catalogue == "rust" && piece == "session"`) enable `exact_core_no_std` (773,304 B stripped under `LLP 1190` C8). Any non-`no_std` Core build (`images`, `development`, `rust-typography`, `rust-native`, `rust-admission`, `transport`, `shown`, `inputs`, or `worlds`) still pulls `exact-kernel` (and therefore `vendor/taffy`) through **four** target runtime edges (`apple/Cargo.toml:38`, `engine/core-engine/Cargo.toml:35`, `scene/Cargo.toml:15`, `engine/host/Cargo.toml:18`) plus `engine/core-link/Cargo.toml:12` when `exact_apple_world` is set. Separately, Origin products (`apple/origin/Cargo.toml:25`, `Target::Standalone` at `apple/tool/src/build/origin.rs:107-110`) depend directly on `exact-runner` (which pulls `exact-kernel` at `runner/Cargo.toml:28`) and `apple/Cargo.toml:38`, so decoupling Core products does not remove `exact-kernel`/`taffy` from Origin until Origin leaves `exact-runner`. Paired final link maps are required before claiming exact byte savings for non-`no_std` Core products.
2. **Asymmetric pre-layout overlap across the two startup paths.** Ordinary scenes (`apple/swift/App.swift:59-88`) already call `prepareAppTransport(controller)` at `scene(_:willConnectTo:)` — and selected single-session release builds read `hello.plan` on the transport queue to derive launch requests (`apple/transport/TransportHost.swift:35-46`, `Carrier.swift:114-156`) — while `SessionView` construction (`Applier.swift:200-247`) and `session.open(location, launching: true)` wait for `viewDidLayoutSubviews()`. Separately, the non-account Origin startup path (`apple/swift/OriginStartup.swift:50-78, 209-219`, `apple/origin/src/attempt.rs:127-150`, `engine/origin-start/src/lib.rs:424-459`) does zero Origin work at `willConnectTo`, waiting for positive layout before running `originDeliveryPlan(self)`, reading/decoding/admitting the plan on the caller, spawning the store worker, and constructing the engine on the owner in `pump`.
3. **Plain vs. styled text measurement entry points and off-main constraints.** Plain `!text_styles` builds (`hello`) link `Applier.swift:10-22` (`measureText`), which allocates a fresh `UILabel()` on every measurement call. Styled archive constructors selected in `apple/tool/src/build.rs:664-679` (`exact_session_create_styled` / `exact_inputs_create_styled` / `exact_shown_create_styled` / `exact_transport_create_styled`) and Origin startup (`OriginStartup.swift:72-76`, passing `measureStyledText` directly to `exact_origin_begin`) instead route through `measureStyledText` (`apple/swift/TextMeasurement.swift:7`), which already has a 1 MiB `MeasurementCache`, two view-free branches (`TextMeasureTypography.swift:25-41, 66-79`), and lazily retained `UILabel`/`TypographyLabel` fallbacks, but traps off-main in `DEVELOPMENT` (`TextMeasurement.swift:15-24`), holds a mutable `StyledTextMeasurer.shared` singleton (`TextMeasurement.swift:62`), and still touches UIKit on its release off-main fallback.
4. **No linker `-order_file` support in final Apple links.** Final executable linking in `apple/tool/src/build.rs:1382-1399` invokes `swiftc` with `-Xlinker -dead_strip`, with zero `-order_file` plumbing (`LLP 1172.003` step 13). Cold launch page-in counts after reboot remain unmeasured on `exact3` and must be measured before adopting an order file by default.
5. **Eager `UINavigationController` creation for computed stacks (`Navigation.swift:184-218`).** `presentEntries()` creates a `UINavigationController` for every missing outlet in the computed stacks. Historical prior-generation device readings (`LLP 1172.003` §2) attributed 14–15 ms of first apply to tab and navigation bar setup (17–22 ms in an earlier deferral experiment; owned by `LLP 1172.003` step 2).
6. **Data-start latency and fresh-install GPU shader baking (owned elsewhere).** Declared-source kept first frames and early `GET`s are owned by `LLP 1162.000`; pre-baked GPU shader bundles are owned by `LLP 1225.000` / `LLP 1226.001` (historical prior-generation game E10 reading: 5,043.8 ms cold vs 40.5 ms warm).

Finally, Reading 9 helps prioritize where to spend painter engineering effort: on that process-start-to-draw proxy (which compares two complete executables and includes no alternate-painter run, so it cannot isolate painter cost or establish a startup ceiling), `exact3 hello` already sits within +2.963 ms paired median of the linked bare UIKit reference app. That small proxy gap supports prioritizing 120 Hz accelerated list flings (`LLP 1238`, `LLP 1238.000`) ahead of alternate-painter startup experiments.

---

## 1. Baseline measurements in `exact3`

All baseline figures below come directly from `apple/launch-link.toml` (Reading 8 and Reading 9, iPhone Duo `iPhone19,4`, iOS 27.1) and `LLP 1190` C8.

### 1.1 Reading 9 (`devicectl` activation, `apple/launch-link.toml:21-160`)

Endpoint: kernel process start to the first display-grid instant strictly after initial content draw (process-cold tool activation; not physical presentation and not tap-to-process delay). Ten alternating rounds, all fifty measured launches retained.

| Specimen | Launch link | Median draw (ms) | Commit median (ms) | Measured signed exec (bytes) | Separate unsigned release exec (bytes) | Images at `main` / commit |
|---|---|---:|---:|---:|---:|---:|
| `UIKit reference, linked` (`U-link`) | on | 52.012 | 52.695 | 138,384 | — | 1,251 / 1,257 |
| `exact3 hello, default` (`E3`) | on | 54.933 | 56.183 | 4,268,288 | 4,201,072 | 1,251 / 1,257 |
| `exact2 hello` (`E2`) | on | 74.700 | — | 17,796,800 | — | — |
| `exact3 hello, opt-out` (`E3-off`) | off | 90.931 | 93.333 | 4,268,304 | 4,201,072 | 650 / 1,093 |
| `UIKit reference` (`U`) | off | 91.534 | 94.551 | 138,368 | — | 650 / 1,093 |

Paired medians within rounds (`apple/launch-link.toml:113-155`):
- `E3 - U-link`: **+2.963 ms** draw (`+3.351 ms` commit; range `-1.707` to `+11.899 ms`).
- `E3 - E2`: **-24.739 ms** draw (range `-63.663` to `-11.993 ms`).
- `E3-off - E3`: **+37.445 ms** draw (`+38.606 ms` commit); Home Screen paired saving in Reading 8 is **37.130 ms** (`apple/launch-link.toml:12`).

Separately, `LLP 1190` C8 records the explicit `no_std` Core `hello` device build at **773,304 B** stripped (against a `2,000,000 B` test ceiling at `apple/tool/tests/product_paths.rs:631-647`), with its own paired link maps and device launch comparison. Reading 9 does **not** isolate a single scene-connect floor, a fixed overlap budget, executable-size elasticity, or the cost of an alternative painter; those remain hypotheses requiring dedicated instrumentation (`LLP 1162.000` Slice 1a marks and paired device runs).

---

## 2. Audited iOS startup surfaces

### 2.1 Surface 1: Product build matrix and residual `exact-kernel` / `vendor/taffy` edges

`exact3` currently links Apple apps through four distinct product recipes (`apple/tool/src/build/products.rs`, `core_product.rs`, `origin.rs`):

| Build path | Selector / recipe | `exact_core_no_std`? | Target `exact-kernel` + `taffy` edges | Current recorded size evidence |
|---|---|---|---|---|
| Default interim-catalogue (`hello`, `notes`, `list`, `images`) | `BuildAction::Link` (`products.rs:27-37`) | Never | Yes (`exact_runner` + `exact_kernel` + `taffy`) | `apple/ledger.toml` ceilings: `rust:exact_kernel` 929–987 KB, `rust:taffy` 266 KB, `rust:exact_runner` 802–1,118 KB; `release_confirmation`: `hello` 4,201,072 B, `notes` 4,587,800 B |
| Minimal release Core (`!dev && !images && !worlds && catalogue == "rust" && piece == "session"`) | `BuildAction::LinkOwn(Own::Core)` (`core_product.rs:394-411`) | **Yes** | **Zero** | `LLP 1190` C8: **773,304 B** stripped (`2,000,000 B` bound at `product_paths.rs:631-647`) |
| Non-`no_std` Core (`images`, `development`, `rust-typography`, `rust-native`, `rust-admission`, `transport`, `shown`, `inputs`, `worlds`) | `BuildAction::LinkOwn(Own::Core)` (`core_product.rs:394-411`) | **No** | **Yes** (4 target runtime edges below + `exact-core-link` under `worlds`) | No paired `std` Core vs. kernel-free final link map recorded yet |
| Origin products (`apps/notes/fixtures/local`, account Origin) | `Target::Standalone` (`origin.rs:103-128`; standalone Core refuses collection plans) | **No** | **Yes** (`apple/origin/Cargo.toml:25` directly depends on `exact-runner` → `exact-kernel` at `runner/Cargo.toml:28`, plus `apple/Cargo.toml:38` directly) | Separate Origin release recording (`origin_product_tests.rs:666-682`); stays on `exact-kernel` until Origin leaves `exact-runner` |

**Complete audit of target runtime `exact-kernel` edges in non-`no_std` `exact_core_product` builds:**

| Crate / File | Exact `exact-kernel` usage | Kernel / Taffy needed? | Migration requirement |
|---|---|---|---|
| `apple/Cargo.toml:38` | `exact-kernel` under `cfg(not(exact_core_no_std))` | No for non-Canvas Core | `links.rs` and `identifiers.rs` kernel paths are already `#[cfg(not(exact_core_product))]`; `text.rs:83` (`exact_apple_canvas` only) can use `exact_schema::WhiteSpace::Pre`, while `apple/canvas/{session.rs, min_content.rs}` remain outside the Core recipe (`core_product.rs:374-397`) |
| `apple/Cargo.toml:41-42` | `exact-core-link` when `exact_apple_world` is set (`engine/core-link/Cargo.toml:12` depends on `exact-kernel`) | Only for dynamic world links | Separate follow-up once world products emit generated Core links |
| `engine/core-engine/Cargo.toml:35` | `submit.rs` (`NodeType`, `PropId`), `image_sizes.rs` & `publication.rs` (`apple_symbol_name`, `ControlKind`, `PropList`, `WhiteSpace`), `border.rs` (`inset_color`, `Color`, `role_of`), `carried.rs` (`button_policy`), `stacking.rs` (`paint_order::*`, `NodeType`, `PropId`, `StyleId`), `native.rs` (`bars::*`, `NodeFacts`, `StyleProps`, `confirmation::alert_text`), `viewport.rs` (`TextStyle`, `Paragraph`, `TextMeasureRequest`, `TextRun`, `AxisOffer`, text enums) | No (`Kernel::new` is only in `development.rs:1057` under `feature = "development"`) | Drop-in `exact-schema` for `NodeType`, `PropId`, `StyleId`, `WhiteSpace`, `exact_schema::apple_symbol_name` (`symbols` is private); unify `button_policy` & `inset_color` (handling `libm`/`std` `powf`); extract pure kernel-free helpers below both `exact-scene` and `exact-kernel` for `ControlKind`, `role_of` (`COLOR_ROLES`), `paint_order`, `bars`, `confirmation::alert_text`, and full styled text measurement types |
| `scene/Cargo.toml:15` | `scene/src/text.rs:2-5` re-exports `exact_kernel::{AxisOffer, TextMeasureRequest as Measurement, TextStyle as ResolvedStyle, WhiteSpace}`; `walk.rs`, `paint.rs`, `receipts.rs`; `lib.rs:61` (`DialogAction`), `lib.rs:166-178` (`mod image`, `native_paint`, `mod paint` / `paint-images.rs`), `images.rs:49-61`, `snapshot.rs:11` (`IdMap`), `read.rs:541`, `access.rs:5`, `vector.rs:4,7,20`, `canvas_colour.rs:1`, `native_effects.rs:4`, `native_fields.rs:4`, `native_dialogs.rs:4` | No for `CoreEngine` | Move shared full text measurement types and pure enums/adapters (`DialogAction`, `IdMap`, etc.) into a leaf crate **below both `exact-scene` and `exact-kernel`** (avoiding any Cargo dependency cycle); migrate/gate every kernel-dependent `scene` module and add `cfg(exact_core_product)` to `scene/Cargo.toml`'s `unexpected_cfgs` |
| `engine/host/Cargo.toml:18` | `engine/host/src/lib.rs` depends on `exact-kernel` under `not(exact_core_no_std)` | No (`CoreEngine` only uses `valid(Viewport)` and `Platform` helpers) | Gate kernel-specific helpers in `engine/host` off `exact_core_product` (adding `cfg(exact_core_product)` to `engine/host/Cargo.toml`'s `unexpected_cfgs`) or extract `Viewport` validation |

*(Note: `engine/core-engine/Cargo.toml:59-64` and `engine/core/Cargo.toml:10-15` also reference `exact-kernel` in host `[build-dependencies]` for build-time codegen; those run on the build host and link 0 bytes into target archives.)*

### 2.2 Surface 2: Startup path separation (`App.swift` vs. `OriginStartup.swift`)

The two iOS startup paths behave differently today and must be analyzed separately:

- **Ordinary scene (`App.swift:59-88, 189-218`):**
  - At `scene(_:willConnectTo:)`, `ScreenController` already calls `prepareAppTransport(controller)` (`App.swift:76`). On selected single-session release builds (`apple/transport/TransportHost.swift:35-46`, `Carrier.swift:114-156`), that hook already warms `URLSession`, reads `hello.plan` on the transport queue, and derives launch requests.
  - At `viewDidLayoutSubviews()` (`App.swift:189-244`), `ScreenController` calls `ensureSharedExactApp` (in-app ABI) or constructs `SessionView` (which calls `prepareDeliveryHost`, `loadDeliveryPlan ?? loadBundledPlan()`, `createAppSession`, and `session.open(location, launching: true)`). When the transport queue already read `hello.plan`, `SessionView` still performs a separate plan read on main unless handed off safely.
- **Origin scene (`OriginStartup.swift:50-78, 94-133, 209-219`, consumer: `apps/notes/fixtures/local`):**
  - At `scene(_:willConnectTo:)`, `OriginStartup` creates the `UIWindow` and does **zero** Origin work.
  - Only in `viewDidLayoutSubviews()` (once `view.safeAreaLayoutGuide.layoutFrame` is positive) does `OriginStartup` call `begin()`, which runs `originDeliveryPlan(self)` (potentially opening delivery state and atomically staging an envelope on the caller, `apple/delivery/swift/DeliveryHost.swift:234-259`), calls `exact_origin_begin(...)` (which reads the plan file, decodes, and admits it on the caller before spawning the store worker thread, `apple/origin/src/attempt.rs:127-150`, `engine/origin-start/src/lib.rs:424-459`), and then constructs the engine on the owner thread when `exact_origin_pump` returns `ExactOriginReady`.
  - Starting `begin()` earlier at `willConnectTo` can overlap the background store open with UIKit's first layout pass, **provided** `ExactOriginReady` parks its transferred session until the first positive `viewDidLayoutSubviews()` callback occurs (see `LLP 1237.001` D1a). Moving the synchronous delivery/plan-read step off-main requires an explicit viewport-independent preparation seam.

### 2.3 Surface 3: Plain vs. styled text measurement

- **Plain `!text_styles` builds (`Applier.swift:10-22`):** `measureText` allocates a brand-new `UILabel()` per call on main and calls `label.sizeThatFits(...)`.
- **Styled archive builds (`apple/tool/src/build.rs:664-679`) and Origin (`OriginStartup.swift:72-76`):** Styled builds select archive-specific styled constructors (`exact_session_create_styled`, `exact_inputs_create_styled`, `exact_shown_create_styled`, `exact_transport_create_styled`) and Origin passes `measureStyledText` directly to `exact_origin_begin`. That path (`TextMeasurement.swift`, `TextMeasureLabel.swift`, `TextMeasureTypography.swift`) already maintains a 1 MiB `MeasurementCache` (`TextMeasurement.swift:243`), two view-free branches (`NSString.size` and `NSAttributedString.boundingRect` in `TextMeasureTypography.swift:25-41, 66-79`), and lazily reused `UILabel`/`TypographyLabel` instances (`TextMeasureLabel.swift:14`, `TextMeasureTypography.swift:9-10`). However, `measureStyledText` traps on `!Thread.isMainThread` in `DEVELOPMENT` (`TextMeasurement.swift:15-24`), keeps mutable caches behind `static let shared = StyledTextMeasurer(...)` (`TextMeasurement.swift:62`), and can still reach UIKit on its release off-main branch — blocking off-main initial layout beside UIKit (`LLP 1164`).

### 2.4 Surface 4: Linker `-order_file` and cold page-ins (`LLP 1172.003` step 13)

Final executable linking in `apple/tool/src/build.rs:1382-1399` calls `run_swift` (`swiftc`) with `-Xlinker -dead_strip` (the nearby `clang` call compiles `Clock.c` with `-c`). No `-order_file` flag is plumbed anywhere in `apple/tool/`. Because no `__TEXT` segment layout or cold-after-reboot page-in trace has been recorded on `exact3` yet, launch symbol ordering is a measured hypothesis (`LLP 1237.001` D3) to validate against cold-after-reboot readings (`LLP 1172.003` step 13).

### 2.5 Surface 5 & Surface 6: Existing owners (no duplication)

- **Navigation container deferral (`LLP 1172.003` step 2):** `Navigation.swift:184-218` instantiates a `UINavigationController` for each missing outlet in computed stacks. Historical prior-generation device measurements (`LLP 1172.003` §2) recorded 14–15 ms for tab/navigation setup and 17–22 ms in an earlier deferral experiment; current `exact3` consumers must be measured before committing deferral work under step 2.
- **Font first use (`LLP 1172.003` step 10) and early boot (`LLP 1172.003` step 11):** Owned by `LLP 1172.003`; `LLP 1237.001` supplies concrete Apple implementation slices.
- **Kept first frames & early `GET`s (`LLP 1162.000`):** Already owns `keep` commit-0 seeding and `EXLS` early fetches at `AppDelegate.init`.
- **Fresh-install GPU shaders (`LLP 1225.000`, `LLP 1226.001`):** Already own pre-baked Metal/Vulkan shader bundles (historical prior-generation game E10 reading: 5,043.8 ms cold vs 40.5 ms warm).

---

## 3. Prioritizing view-free off-main painting: startup vs. 120 Hz scrolling

Reading 9 (`apple/launch-link.toml`) measures a process-start-to-draw proxy (`devicectl` activation, comparing two complete executables with no alternate-painter specimen): `exact3 hello` sits within **+2.963 ms paired median** of the linked 138 KB bare UIKit reference app (`54.933 ms` vs `52.012 ms`). Because Reading 9 does not isolate painter cost or establish a startup ceiling, it does not rule out alternate-painter startup experiments forever — rather, the narrow proxy gap supports testing view-free off-main rasterization on **120 Hz accelerated list flings** first (`LLP 1172.002`, `LLP 1238`, `LLP 1238.000`), where main-thread view-subtree mutation during high-velocity scrolling is the higher-priority bottleneck hypothesis.

---

## 4. Roadmap and sub-RFC split

| Priority | Track | What settles it | Owner |
|---|---|---|---|
| 1 | Decouple non-`no_std` `exact_core_product` Apple builds, `exact-core-engine`, `exact-scene`, and `exact-engine-host` from `exact-kernel` + `vendor/taffy` | Target-edge audit (using the selected product's archive recipe) + paired Core final link maps showing 0 B `exact_kernel` and `taffy` | **LLP 1237.000** |
| 2 | Guarded pre-layout `OriginStartup` boot (`apps/notes/fixtures/local`), verified view-free plain `measureText` fast path, and fail-closed `-Xlinker -order_file` plumbing in `apple/tool/src/build/order_file.rs` | Lifecycle tests (ready-before-layout, disconnect, refused mount-time resize), 3-field `UILabel` differential parity, and 10-round alternating + cold-after-reboot device measurements | **LLP 1237.001** |
| 3 | Kept first frames (`keep`) and `EXLS` early `GET`s | Paired WAN device runs on iPhone SE 2 and iPhone 12 | `LLP 1162.000` (existing) |
| 4 | Defer unused `UINavigationController` creation on barless single-root screens | Paired device first-apply measurements on current `exact3` routed apps | `LLP 1172.003` step 2 (existing) |
| 5 | Opt-in off-main list-row raster shelf for static rows | Paired 120 Hz ProMotion device runs against `RowRecycle.swift` and equivalent native `UICollectionView` (`LLP 1172.002` E9) | **LLP 1238.000** |
