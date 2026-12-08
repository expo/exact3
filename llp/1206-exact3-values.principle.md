# LLP 1206: What Exact 3 values

**Type:** Principle
**Status:** Active
**Systems:** All Exact 3 systems (Contract, compiler, runtime, scene, hosts, data layer, JavaScript runtime, game engine and GPU layer, verification, CLI, delivery, Exact Studio)
**Related:** LLP 0000 (exact3 map), LLP 1012 (agent API), LLP 1075.003 (native platform control), LLP 1079.000 (frame health), LLP 1115 (write the web, ship the platform, with LLP 1115.000, LLP 1115.001, LLP 1115.002), LLP 1159.000 (unsupported styles), LLP 1160 (shop benchmark), LLP 1162.000 (requests at process start), LLP 1171 (quiet scrolling), LLP 1172 (Exact at full speed, with LLP 1172.000 through LLP 1172.026), LLP 1177 (exact3 plan, with LLP 1177.002, LLP 1177.004, LLP 1177.010, LLP 1177.017, LLP 1177.020), LLP 1181 (shader), LLP 1183 (game engine), LLP 1185 (direction review), LLP 1186 (LayoutNG and unified text), LLP 1187 (native GPU backends), LLP 1188 (deterministic rigid-body physics), LLP 1189 (JS engine and AOT TS), LLP 1190 (incremental core), LLP 1191 (compiled-once components and web unification), LLP 1192 (stateful data actors and JS ecosystem), LLP 1193 (delivery and toolchain trust), LLP 1194 (fail-closed verification), LLP 1196 (verifiable programs by construction), LLP 1197 (Windows host), LLP 1198 (native JS carrier), LLP 1198.001 (TypeScript logic cost), LLP 1199 (interactive dev launcher), LLP 1200 (one store on the device), LLP 1201 (verification spine), LLP 1203 (synced data)

## Summary

This principle is Exact 3's top-level values statement. It defines ten values in two groups — five **Primary values (1–5)** that state what Exact 3 exists to deliver simultaneously, and five **Secondary values (6–10)** that keep those five real in shipped apps and tools — and one conflict-resolution table (§3) that settles recurring trade-offs across the design record.

**Primary values:**

1. **Speed — at runtime (1a) and in the edit loop (1b).**
2. **Verifiability — deep by construction and efficient to run.**
3. **Agent-native ergonomics.**
4. **No compromises — full control, no lowest common denominators.**
5. **No tells by default — native to every platform it targets.**

**Secondary values:**

6. **Pay for what you use — bytes, memory, and energy.**
7. **Shipability, durability, and trust.**
8. **Addressability, embeddability, and beyond-the-window.**
9. **Ecosystem interoperability.**
10. **Human craft and visual tooling alongside agents.**

**Games are a first-class workload.** The game engine (LLP 1183), its GPU layer (LLP 1187) and its physics (LLP 1188) are a core part of Exact 3, not an add-on. The ten values bind a game as they bind an app, and where this document says app it means a game as well. What a game adds is stated under values 1a, 2, 4 and 6.

**Relationship to `rules/RULES.md` and LLP 0000.** Exact 3 compiles a small, bounded, statically analysable authoring model to data tables over a shared Rust core, lowered to platform-idiomatic hosts on devices and thin HTML, CSS, and ES modules on the web. `rules/RULES.md` translates these values into binding per-commit rules (`P1`–`P3`, `P9`–`P19`) with automated checks and explicit exception paths (such as `P9`'s recorded exception). Every change obeys `rules/RULES.md`; if a rule in `RULES.md` ever conflicts with a decision governed here, `RULES.md` is amended explicitly rather than bypassed silently. This document replaces LLP 0000's earlier seven-goal conflict ordering so the design record holds one authority.

---

## 1. Primary values

### 1. Speed — at runtime (1a) and in the loop (1b)

#### 1a. Runtime speed

**Goal.** Match or beat hand-built native applications on real multi-screen workloads — startup to meaningful content, interaction latency, scroll smoothness, CPU cost, image loading, network start-to-content, and data throughput — while keeping fixed framework overhead bounded above a bare platform reference app (LLP 1172 §2).

**Mechanisms:**

- **Startup to meaningful content.** Cold launch runs no app JavaScript before first pixel, starts the first route's requests at `main` (LLP 1162.000, LLP 1172.003), precomputes layout and tables at build time (P18), and links only what the app reaches (LLP 1172.006). First-frame measurements hold to a frame that actually shows the app, never an empty root view committed early (LLP 1172 §2).
- **Smoothness and pacing.** 120 Hz on ProMotion and high-refresh phones and full display rate on desktop, with even pacing and hitch ratios held at or below the platform floor (LLP 1079.000, LLP 1172 §2 — noting platform primitives themselves set non-zero floors in places such as `NSTableView`). Eligible compositor motion and gesture timelines run independent of main-thread stalls, while layout and non-compositor motion run on main's display link or engine-sampled per frame (LLP 1172.012 E2). A quiet scroll frame wakes no engine thread and sends no batch (LLP 1171, LLP 1172.002). List rows compile once and rebind in place rather than rebuilding from nothing.
- **Images and network.** Encoded disk caches display immediately and revalidate behind; images decode off main at target layout size within a bounded decoded working set; transport multiplexes asynchronously on every native host (LLP 1172.000).
- **Real-time scenes and games.** A game's simulation runs at a fixed tick inside a stated time budget, and its frames at the display's rate with even pacing. Tick time, frame pacing and input-to-photon latency are bars read on the pinned devices and browsers (LLP 1183, LLP 1188). Drawing goes directly to the platform's GPU interface (Metal, Vulkan, Direct3D 12) and through one command ring on the web (LLP 1187).
- **Typed boundaries and TypeScript at the cost of its own work.** Bulk bytes stay out of the JavaScript heap unless TypeScript reads them (LLP 1198.001 D1). Declared records cross by position (LLP 1198.001 D2) over schema-generated typed boundaries (LLP 1172 P3). Projections and windows copy only requested fields or ranges, while whole-collection work runs as declared Rust operations (LLP 1198.001 D3), with engine startup and per-call costs separately budgeted (D4, D5).

**How it is checked.** Fixed multi-screen workloads on pinned physical devices (such as iPhone 12 in LLP 1160 and LLP 1172 §2; mid-range Android stays an Exact-only baseline until admitted to the head-to-head bar) and real browsers (Safari, Firefox, Chrome), comparing equivalent content and fidelity across meaningful first frame (L1), first content (L2), hitch ratios, journey CPU (C1, C2), and Core Web Vitals (LCP, INP, CLS), with repeated runs and spread recorded. For games, the same devices and browsers read tick time, frame pacing and input-to-photon latency on the in-tree games.

#### 1b. Build speed and iteration speed

**Goal.** Edits reach running pixels on the fastest path their kind permits, and cold setup stays fast enough that authors never route around the loop.

**Mechanisms:**

- **Tiered edit latency with kept state.** Because the app is compiled data rather than host code, the tooling picks the cheapest path per edit while keeping compatible component state across saves (LLP 1172.010 E2, LLP 1229): Contract and style edits within 100 ms p50, TypeScript re-evaluation within 500 ms, whole-instance save-carrying reload for Rust games (LLP 1183.009), incremental Swift/Kotlin or custom-Rust recompile and relaunch with restored state, and asset/font/design pushes without a build.
- **No framework compiler on an author's machine.** Nothing of Exact compiles on an app author's machine (LLP 1172.010 E1, LLP 1172.025 A1). Exact ships as a prebuilt, hash-addressed toolchain; apps without custom native inputs need neither `rustc` nor a full platform SDK rebuild to develop.
- **Fast cold setup and content-addressed builds.** Empty machine to verified hello within 60 s p50 on the web and 3 min p50 on an iOS simulator once Xcode and a simulator runtime are present (LLP 1172 §2, LLP 1172.010 E1). Builds are immutable content-addressed actions, never hand-kept staleness lists (LLP 1172.010 E11).
- **Fast contributor loop.** Exact's own blocking gate stays under 30 s at p95 (LLP 1172.025 B1, `1177/gate-30s`); slower device and cross-platform suites run asynchronously with bisection.

**How it is checked.** Save-to-presented latency and state preservation measured per edit kind (Contract, style, TS, game Rust whole-instance reload per LLP 1183.009/LLP 1229, native, asset) on localhost and devices, empty-machine setup readings, and the gate timing ledger.

---

### 2. Verifiability — deep by construction and efficient to run

**Goal.** Make correctness a property of how Exact 3 programs are constructed, verified deeply enough to catch real device and concurrency faults and cheaply enough to run on every edit.

**Mechanisms:**

- **Automatic checks without writing tests.** Every app receives two distinct layers of built-in checks:
  - *Compiler and hostless checks* (LLP 1172.024 V4): no undeclared runtime errors, bounded termination (reporting open bounds as `Unknown` obligations), URL round-tripping, screen and action reachability, accessible names and roles on controls, handled request failure paths, and single-delivery one-time results.
  - *Rendered host and device checks* (`verify`; LLP 1172.015, LLP 1172.021): safe areas, overlap, contrast, touch targets, overflow, Dynamic Type, and out-of-process platform accessibility trees.
- **One mechanized specification.** Contract's operational semantics live in Lean (LLP 1172.024 V1). Compiler passes, native executors, and the web target are generated from one source or differentially checked against that specification over declared traces and builds (LLP 1172.024 V7).
- **Fast, exact hostless exploration over a harsh device world.** A deterministic hostless explorer exercises apps and the runtime against delayed, reordered, duplicated, and failed network replies, mid-write storage crashes, reloads, concurrent sessions, and interrupted updates (LLP 1172.000 E19, LLP 1172.024 V3). Exact-state canonical merging, opaque `Id<T>` symmetry reduction, static effect footprints, and single-accept-point transactional rollback keep bounded exploration fast without booting a simulator or server (LLP 1196, LLP 1201).
- **Deterministic simulation.** A game's world steps the same on every architecture: its state digests are equal on x86-64, arm64 and wasm32, a saved world continues bit for bit, and a recorded input stream replays a session exactly (LLP 1183, LLP 1188). Checkpoints, rollback and replay are therefore evidence, not approximations.
- **Properties as cheap as assertions.** Authors state invariants (`always`, `after`, `requires`) in the app's own expression grammar (LLP 1196 D3b) without learning a theorem prover. Bounded search and certifying checks answer first; formal proof is an upgrade.
- **Honest, evidence-typed receipts.** Every verification run prints its trust base, assumptions, and claim results using the exact receipt contract (`session/verify/api`, LLP 1172.024 V13, LLP 1194 D2, LLP 1196 §2): an `Outcome` (`Held`, `False` with a replayed counterexample, or `Unknown` with the named obligation) backed by `Evidence` (`Proved`, `Checked`, `Exhaustive` within stated bounds, or `Tested`). Test-domain search is reported as `Tested`, never as a guarantee, and unresolved in-scope obligations fail closed.
- **Real-world truth beside hostless speed.** Physical devices, real browsers, real hit-testing, and out-of-process accessibility trees verify what people actually see and touch (LLP 1172.021, LLP 1185 D4).

**How it is checked.** Compare verification cost (wall time, memory) at **equal obligations, assumptions, bounds, and evidence strength** — a faster check that weakens evidence or hides unknowns is not a win — alongside seeded-fault suites proving every check catches the defects it claims (LLP 1177.010 W1, LLP 1194, LLP 1196).

---

### 3. Agent-native ergonomics

**Goal.** Minimize the turns, tokens, wall-clock time, and escaped defects required for an agent to build, debug, verify, and maintain a real shipping app.

**Mechanisms:**

- **Small, regular surface; zero traps.** One general way to say each thing, with no context-dependent special cases (LLP 1172 P17, LLP 1172.013). A short starter guide is the only required reading (LLP 1115); every guide, example, refusal, and `--help` page is generated from or executed against the compiler (LLP 1172.010 E16).
- **One CLI, one envelope, one resident session.** A single `exact` operation table generates parsing, help, schemas, and tool bindings (LLP 1172.025 A4). Every verb returns one structured result envelope (verdict, findings, next commands, artifacts, receipt) whose exit status agrees with its verdict.
- **Actionable diagnostics.** Every refusal names its source span, its cause, and its fix applicability (`machine-applicable`, `possibly wrong`, or `none`; LLP 1172.025 A5), with machine-applicable fixes tested in CI so `exact fix` compiles.
- **Total development provenance (`why`).** In development builds, every mounted node, resolved style, state write, refusal, and rebuild carries its origin (LLP 1172 P19, LLP 1172.025 A3). An agent queries `why` for a missing node, winning style declaration, pending request, or rebuilt target without reading framework source.
- **Built-in sight and deterministic driving.** One driver across every host operates on a seekable virtual clock, named checkpoints, diffs from checkpoints (state, tree, layout, accessibility, cropped pixels), and real platform input (LLP 1012, LLP 1172.021).

**How it is checked.** Repeated agent sessions on a fixed model, toolchain, and prompt suite (new phone apps, websites, feature changes, ports, debugging, native integration, and deploy), scored on acceptance checks, escaped defects, tokens, and wall-clock time with median and spread against baselines (LLP 1172.010 E10, LLP 1177.004).

---

### 4. No compromises — full control, no lowest common denominators

**Goal.** Let authors build any app and control every detail they care about — never capped at the intersection of platforms, never forced to fork or patch Exact, and never forced over a cliff to reach platform APIs.

**Mechanisms:**

- **Author declarations beat platform defaults.** Within platform accessibility precedence (LLP 1115) and declared host support (LLP 1159.000), any explicit style, layout, chrome override (`appearance="none"`), gesture, or behavior takes effect cleanly.
- **Full visual, motion, and GPU capability.** Complete CSS layout (flexbox, grid, exclusions, multi-column), spring and gesture-driven timelines (LLP 1172.012), Canvas 2D, custom GPU shaders (`@exact/shader`, LLP 1181), and a first-class deterministic game engine with its own GPU layer and physics (LLP 1172.018, LLP 1183, LLP 1187, LLP 1188), linked only into apps that use it.
- **First-class per-platform specialization.** Per-platform UX differences and OS-specific surfaces (folds, menu bars, status items, widgets, intents, web document heads and pre-rendering) are straightforward to author without distorting other hosts.
- **A graduated, typed escape ramp:**
  1. Stateful TypeScript or Rust logic modules and actors (LLP 1192, LLP 1198.001).
  2. Contract-typed native modules and native views for Swift, Kotlin, Rust, or web platform code (LLP 1172.008).
  3. Direct platform access hatches exposing Exact's underlying host objects where defined — specified for UIKit hooks in LLP 1075.003 and intended to extend across hosts that expose native view objects.
- **Localized, pay-as-you-go cost for escaping.** Adding a native module or hatch requires no patch to Exact and links only into apps that use it. Its real costs are explicit and contained: native code triggers platform SDK rebuilds (LLP 1172.010 E1), cannot travel in plan-only over-the-air updates (LLP 1172.014 E2), and narrows verification locally. Package-owned doubles (LLP 1172.008 E12) let hostless tests exercise the app's boundary assumptions; fixture and real-device runs qualify the native implementation itself (in-process native code is not memory-sandboxed, LLP 1172.008 E11).

**How it is checked.** Capabilities outside Exact's built-in surface integrate without patching Exact, with integration work, linked bytes, and verification obligations retained or narrowed all measured.

---

### 5. No tells by default — native to every platform it targets

**Goal.** An Exact 3 app feels as though it were built specifically for each platform it runs on, using that platform's conventions, accessibility semantics, and best-fit controls.

**Mechanisms:**

- **One test settles every default.** *Would someone who knows the platform notice?* (LLP 1115). If so, it is a tell, and the platform's answer wins, judged against the hand-built OS references named in LLP 1115 (iOS, macOS, Android, Windows, Linux, and a well-crafted web application).
- **Platform controls and painted surfaces judged in context.** Where a host chooses between a platform control and Exact's painted implementation (on Android, Windows, and Linux; LLP 1172 §4, LLP 1197 D5), each row is decided by LLP 1115's notice test and LLP 1177 D6's whole-surface composition test (focus, clipping, stacking, accessibility, gesture ownership) and recorded with its measurement.
- **Write structure, receive native craft.** Declaring routes, headers, tabs, grouped lists, menus, alerts, sheets, fields, and scroll containers yields each platform's own navigation bars, back gestures, sheet detents, system materials, typography ramps, focus rings, keyboard dismissal, safe areas, and scroll-bar placement without boilerplate (LLP 1115, LLP 1172.007).
- **Behavioral and accessibility fidelity.** No tells covers accessibility first (VoiceOver, TalkBack, UI Automation, Dynamic Type, Bold Text, Reduced Motion, High Contrast, keyboard navigation, IME composition), alongside scroll physics, text selection, haptics, window restoration, menu bars, and web URLs, history, crawlers, and SEO (LLP 1172.011, LLP 1172.015, LLP 1197).
- **Public platform APIs only.** Shipped hosts rely exclusively on public, documented platform SDK APIs and follow each OS's lifecycle and review rules.

**How it is checked.** Pinned OS references, interaction scenarios, accessibility settings, out-of-process accessibility reads, and whole-surface composition checks on every supported host (LLP 1115, LLP 1177 D6, LLP 1172.015 E4).

---

## 2. Secondary values

### 6. Pay for what you use — bytes, memory, and energy

A feature an app does not use costs it zero bytes, zero launch work, and zero runtime wakeups (LLP 1172 P9, LLP 1172.006). Native binaries hold to explicit size ledgers and reachability gates rather than byte-identity churn (LLP 1185 D1): an iOS hello-class app targets 5.8 MB at M2 (a miss is explained by ledger rather than failing M2, LLP 1177 D5; current committed ceilings in `apple/ratchets.toml` are 3,873,064 executable bytes and 3,874,818 bundle bytes against a 91,880-byte reference). On the web, static routes ship 0 B of script (LLP 1172.011 E1) and stateful routes pay strictly for what they reach (the recorded `apps/notes` list route is 7.25 KB Brotli in 2 requests, detail 7.35 KB in 3 requests, full build 21.79 KB, LLP 1177.017 §2; optional subsystems such as `store/web` link only when used). Physical RAM stays bounded for older devices, clips, and extensions, and static screens stay idle. The game engine follows the same law: an app with no game links none of it, and a game pays only for the capabilities it uses (LLP 1183).

**How it is checked.** Size ledgers, per-route web Brotli ceilings, unused-package zero-cost checks (LLP 1172.006 E12), physical memory ceilings (M1–M3), and idle wakeup counts.

### 7. Shipability, durability, and trust

Exact 3 treats shipping and surviving in production as core architecture: unified signed delivery and atomic over-the-air updates with rollback for changes within a binary's linked update envelope (while native code and new grants require a new binary; LLP 1172.014 E2, E4, E7, LLP 1193), crash-safe local-first storage and single-transaction sync boundaries where acknowledged strict writes survive kills and power cuts (LLP 1172.009, LLP 1172.026, LLP 1200, LLP 1203), least-privilege capability grants, zero development paths in production bakes (LLP 1172.014 E11), and a signed, verifiable toolchain supply chain.

**How it is checked.** Hostless crash-point and interrupted-activation exploration (LLP 1172.009 E13, LLP 1172.014 E13), production trust checks, and pre-upload release validation (LLP 1172.010 E9).

### 8. Addressability, embeddability, and beyond-the-window

Every navigable state is a portable URL that opens the same state on every host and survives relaunch (LLP 1172 P10, LLP 1172.007). Embedding is the primitive: Exact screens mount inside existing native and web apps — and run multiple independent sessions in one process or page — with zero process-wide mutable singletons (LLP 1172 P12, LLP 1172.017). Apps extend beyond windows into widgets, menu bars, extensions, system intents, notifications, and headless wakes (LLP 1172.016).

**How it is checked.** URL round-trip and redirect tests, process-wide mutable-state census held at zero, two-session embedding checks, and brownfield integration measurements (LLP 1172.017 §6).

### 9. Ecosystem interoperability

Exact 3 is not a walled garden. Authors bring existing TypeScript and npm packages, Rust crates, native platform libraries (Swift, Kotlin, C), and external servers or sync engines across typed boundaries without brittle manual glue (LLP 1172.008, LLP 1192, LLP 1198.001, LLP 1200, LLP 1203).

**How it is checked.** Real third-party libraries and external sync drivers integrated through typed package schemas, actors, and store grants without framework forks.

### 10. Human craft and visual tooling alongside agents

Agents are primary authors, and humans design, review, debug, and ship. The same provenance and single-source representation that power agent `why` queries power visual authoring in Exact Studio and Forma (LLP 1172.020), interactive device launchers (LLP 1199), readable code and diffs, and clean editor feedback.

**How it is checked.** Exact Studio brief-to-diff workflows (LLP 1172.020 E1), live preview latency, and lossless source edits carrying provenance.

---

## 3. How conflicts between values are settled

This is the single conflict-resolution table for Exact 3. Every preference below operates within `rules/RULES.md` unless `RULES.md` is explicitly amended.

| Tension | Resolution |
|---|---|
| **Runtime speed (1a) vs. No tells by default (5)** | **Full platform fidelity on a meaningful first frame is the default; authors can choose their own app-level trade-off.** Framework control choices follow LLP 1115's notice test and LLP 1177 D6's composition test. Authors may explicitly opt into custom painting (`appearance="none"`) or custom app layouts, but official benchmarks always compare equivalent content and meaningful first frames — never an empty first commit (LLP 1172 §2). |
| **Runtime speed (1a) vs. Build & iteration speed (1b)** | **Decouple optimization across dev and release; if forced to choose, runtime speed wins for a material measured gain.** Development updates compiled data/plans in milliseconds over prebuilt hosts while keeping the shipped semantic path (LLP 1172.010 E1–E3); release builds apply stripping, LTO, and profiles (LLP 1177.002). Where a structural design forces a permanent trade, runtime speed wins when the gain is material and measured, without breaching explicit setup/edit floors or the ≤ 30 s contributor gate. |
| **No compromises (4) vs. Verifiability (2)** | **No compromises wins for what an app is permitted to build; Exact maximizes verification within budget at every point on the spectrum.** Keep the default declarative layer bounded and maximally verifiable, keep typed escape hatches open (actors, native modules, platform hatches; LLP 1172.008), and report the strongest evidence achieved within stated budgets (`Proved`, `Checked`, `Exhaustive`, `Tested`) with open obligations named (`Unknown`). Escaping never waives binding runtime/security rules (`rules/RULES.md`, grants, admission checks, LLP 1172.024 V10) and never fabricates evidence. |
| **Agent-native ideal design vs. existing agent priors (3)** | **Favor ideal design on semantics, structure, and tooling; reuse standard priors on surface vocabulary.** Build the cleaner, more regular, deterministic model where structure permanently lowers irreducible complexity (via small starter docs today and in future weights with adoption). Reuse established CSS layout/names, ARIA roles, and TypeScript where diverging buys no structural win; departing from a standard spelling must earn a real structural advantage, settled by agent-task measurement when in doubt (LLP 1172.013, LLP 1177.020). |
| **No tells by default (5) vs. Author control (4)** | **Precedence: `accessibility settings > author > platform > CSS default`**, where a hand-built platform app would apply those accessibility settings (LLP 1115). Unsaid presentation belongs to the platform; explicitly written author declarations win cleanly within host-declared support (LLP 1159.000). |
| **Device truth & deep verification (2) vs. 30 s gate & iteration time (1b)** | **Neither waits for the other.** The ≤ 30 s p95 gate decides what lands (LLP 1172.025 B1, `1177/gate-30s`); physical devices, multi-browser suites, and deeper verification run asynchronously with bisection, and bounded fast checks preserve `Unknown` obligations rather than dropping them (LLP 1196). |
| **Runtime speed (1a) vs. Pay for what you use (6)** | **Explicit measured exchange rates and recorded exceptions.** Size is not bought with unmeasured speed regressions (LLP 1172 §2), and runtime speed does not bypass `P9` silently. Any trade between bytes and speed is settled by a recorded `P9` exception or explicit exchange rate (such as LLP 1198 D5's wall-time vs. MiB threshold and LLP 1172 P9's launch-saving threshold). |
| **A first-class game engine (4) vs. Pay for what you use (6)** | **Core to Exact, optional to an app.** The engine, its GPU layer and its physics are finished to the same bars as the app path (LLP 1183, LLP 1187, LLP 1188), and they are link units an app selects: an app with no game carries zero bytes, zero launch work and zero wakeups for them, and a game's page and bundle bytes are held by their own ceilings. |
| **Pay for what you use (6) vs. OTA update reach (7)** | **Author chooses both together as one declaration.** What links by use bounds what an over-the-air update can reach without a new store binary (LLP 1172.014 E7). The default is the plan's reach; the manifest's update envelope (`link`) widens reach explicitly alongside its byte cost. |
| **Runtime latency (1a) vs. Durability & trust (7)** | **Durability and capability boundaries hold.** Acknowledged strict writes never become lossy to shave latency (LLP 1172.009, LLP 1200); speed comes from batching, single-transaction commits, and off-main work, never from weakening durability or grants. |
| **Ecosystem interoperability (9) vs. Speed, bytes, verifiability, and trust (1a, 2, 6, 7)** | **Typed, grant-checked, pay-as-you-go boundaries.** Third-party libraries and external backends link only when used, report their byte and startup cost, declare required grants, and narrow verification receipts locally rather than introducing silent ambient globals (LLP 1172.008, LLP 1192, LLP 1198.001, LLP 1200). |
| **Platform specialization (4, 5) vs. Portable URLs & embedding (8)** | **One URL and one session state across every host.** Platform-specific chrome and system surfaces project the same router-owned URL and session-owned state, with zero process-wide mutable singletons (P10, P12, LLP 1172.007, LLP 1172.017). |

---

## 4. Mapping to the Exact 3 design record

| Value | Governing LLPs |
|---|---|
| **1a. Runtime speed** | LLP 1160, LLP 1162.000, LLP 1171, LLP 1172 (P1–P8, §2), LLP 1172.000, LLP 1172.001, LLP 1172.002, LLP 1172.003, LLP 1172.004, LLP 1172.005, LLP 1172.011, LLP 1172.012, LLP 1172.018, LLP 1177, LLP 1183, LLP 1186, LLP 1187, LLP 1188, LLP 1190, LLP 1198.001 |
| **1b. Build & iteration speed** | LLP 1172.010, LLP 1172.025 (A1, B1), LLP 1177 (`1177/gate-30s`), LLP 1177.002, LLP 1199 |
| **2. Verifiability** | LLP 1172.021, LLP 1172.024, LLP 1177.010, LLP 1183, LLP 1188, LLP 1194, LLP 1196, LLP 1201 |
| **3. Agent-native ergonomics** | LLP 1012, LLP 1172.010 (E10, E16), LLP 1172.013, LLP 1172.025, LLP 1177.004, LLP 1177.020, LLP 1191 |
| **4. No compromises** | LLP 1075.003, LLP 1159.000, LLP 1172.008, LLP 1172.012, LLP 1181, LLP 1183, LLP 1187, LLP 1188, LLP 1192 |
| **5. No tells by default** | LLP 1115, LLP 1115.000, LLP 1115.001, LLP 1115.002, LLP 1172.007, LLP 1172.015, LLP 1177 (D6), LLP 1197 |
| **6. Pay for what you use** | LLP 1172 (P9), LLP 1172.006, LLP 1172.011 (E1), LLP 1177 (D5), LLP 1177.017, LLP 1183, LLP 1185 (D1), LLP 1198 (D5) |
| **7. Shipability, durability & trust** | LLP 1172.009, LLP 1172.014, LLP 1172.026, LLP 1193, LLP 1200, LLP 1203 |
| **8. Addressability, embeddability & beyond-the-window** | LLP 1172 (P10, P12), LLP 1172.007, LLP 1172.016, LLP 1172.017 |
| **9. Ecosystem interoperability** | LLP 1172.008, LLP 1189, LLP 1192, LLP 1198.001, LLP 1200, LLP 1203 |
| **10. Human craft & visual tooling** | LLP 1172.020, LLP 1172.025, LLP 1199 |
