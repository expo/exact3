# Exact Security Philosophy

Exact (`exact3`) compiles declarative UI (Contract) and typed application logic into a shared Rust engine, a retained scene applied by native platform hosts, and minimal compiled DOM output on the web.

This document states the principles behind Exact's security design, defines its adversary model and trust boundaries, distinguishes controls active today from crates not yet wired into hosts and roadmap designs, and describes how Exact combines formal verification with automated testing. For vulnerability disclosure instructions, see [Expo's security policy](https://expo.dev/.well-known/security.txt).

## Principles

1. **Shrink the attack surface.**
   The strongest control is code that is never linked ([`rules/RULES.md`](rules/RULES.md) P9). Every optional subsystem is its own link unit: native apps ship a `#![forbid(unsafe_code)]` Rust core over real platform views—no embedded browser engine, no JavaScript JIT, no server-side scripting runtime, no JS VM or delivery store when unused, and fail-closed production defaults (`BuildAuthority::PRODUCTION`) with development hooks isolated in separate link units.

2. **Enforce capability security everywhere.**
   Authority is carried, never ambient. Views are pure, typed declarations with no I/O and no author-accessible raw HTML sinks, crossing schema-generated boundaries (`P3`). External I/O is default-deny in `grants/`, enforced below JavaScript, scoped per session with zero process-wide mutable state (`P12`), and gated on runner-minted async capabilities (`P14`). In Exact's Rust JavaScript engine (`ibex3`, developed in [`expo/ibex3`](https://github.com/expo/ibex3)), we are moving capability binding and revocation directly inside the VM itself ([LLP 1208](llp/1208-ibex3-and-the-three-language-data-layer.rfc.md), [LLP 1209.001](llp/1209.001-js-sdk-compatibility-and-confinement.rfc.md)).

3. **Prove everything we can.**
   Where a core semantic or verifier property can be stated mathematically, we prove it in Lean 4 rather than relying only on tests. Contract has a machine-checked Lean 4 formal semantics proving type soundness, transaction laws, lowering, and component expansion ([`semantics/README.md`](semantics/README.md)), and the copied expression VM (`runner/src/machine.rs`) has a Charon/Aeneas extraction proof with zero `sorry` ([`semantics/vm-extract/README.md`](semantics/vm-extract/README.md)). In [`expo/ibex3`](https://github.com/expo/ibex3/tree/main/formal/aristotle), we also use Harmonic's **Aristotle** to run code-level release-binary verification audits alongside Lean 4 models.

4. **Use AI and automation aggressively on everything we can't prove.**
   Everything outside formal proofs is exercised continuously by deterministic automation and AI review: differential testing against the Lean 4 oracle (`engine/core-difftest/`, `semantics/`), an executable contract model and hostless schedule explorer ([`model/`](model/README.md), [`explore/`](explore/README.md)), 80 mutating seeded-defect patches in `delivery/` ([`delivery/tests/seeds/`](delivery/tests/seeds/README.md)), AI-authored and multi-family AI-reviewed code changes, and automated merge-queue verification gates.

---

## How Exact thinks about security

Application frameworks typically accumulate security debt through layering: an embedded browser engine plus a JIT compiler plus an OS scripting runtime on desktop, a DOM-wide scripting model plus manually maintained headers on the web, or scattered native manifests and third-party modules on mobile. Each layer widens the vulnerability surface and shifts security onto per-app checklists that drift over time.

Exact approaches security along two axes: **architecture** (shrink the surface and eliminate ambient authority) and **assurance** (prove core invariants mathematically and test everything else continuously).

- **Pay-for-what-you-use link units (`P9`).** A static web page compiles to HTML with zero script. A native app without JavaScript logic links no JS VM. An app without over-the-air delivery links no updater. Unused features add zero bytes and zero attack surface.
- **Typed boundaries (`P3`, `P14`) and session isolation (`P12`).** Cross-boundary records are generated from one schema, asynchronous completions enter through runner-minted capabilities identifying session, generation, owner, and class, and mutable state (filesystem roots, file locks, secret leases) is session-owned with zero process-wide globals.
- **One trust model across delivery and tooling (`trust/`, `delivery/`).** Release bundles and toolchain downloads share a `#![forbid(unsafe_code)]` TUF-derived root-chained verifier ([LLP 1193](llp/1193-unified-delivery-and-toolchain-trust.rfc.md)).
- **Explicit status honesty.** `exact3` is an active rewrite in early milestones (M0–M1; [README.md](README.md), [LLP 1207](llp/1207-refocusing-exact3-around-shipped-apps.rfc.md)). Security evaluation requires knowing what is actually enforced by running hosts today versus what is built and unit-tested in-tree versus what remains on the roadmap.

---

## Adversary model and trust boundaries

### Adversaries in scope

1. **Accidental application bugs.** Unescaped view data, unsafe URL schemes, open redirects, path traversal, over-broad manifests, or forgotten production flags.
2. **Compromised pure-JS dependencies.** A malicious or hijacked package imported by application TypeScript attempting to read ungranted files, exfiltrate data to unlisted origins, evaluate dynamic code, or abuse ambient OS APIs.
3. **Malicious network peers and untrusted content.** Remote APIs issuing cross-origin `3xx` redirects to internal endpoints, malformed payloads crossing the data-to-UI seam, or untrusted Markdown and links (including model-generated text) rendered in the UI.
4. **Compromised update origin or online release signing key (once `delivery/` is wired).** An attacker serving tampered, replayed, downgraded, or privilege-escalating bundles, or stealing an online targets signing key.
5. **Localhost / cross-origin attacks against development tooling.** Malicious web pages attempting DNS rebinding, CSRF, or symlink traversal against the local studio server.

### Out of scope (enforced by the OS or external review, not Exact)

1. **In-process C/C++ or `unsafe` FFI memory corruption.** Native hosts run in a **single OS process** linking platform SDKs, C/C++ libraries (such as SQLite and any linked JS engine), and narrow `unsafe` Rust FFI boundaries (`fs/`, `secrets/`, native host shims). A memory-corruption exploit inside the process bypasses Rust grant checks; the OS sandbox is the fallback boundary.
2. **Hostile first-party native code.** Custom Rust crates, Swift/Kotlin modules, or native view escape hatches linked into an app run with full process privileges.
3. **Compromised host OS or privileged local attacker.** Exact cannot protect data or keys from a compromised kernel or root user.

### Trust boundaries

| Boundary | Intended protection | Enforcing mechanism |
|---|---|---|
| **View layer (Contract)** | View-layer XSS, raw HTML injection, untyped data reaching UI | Pure static Contract views, schema-generated boundaries (`P3`), closed type conformance, pure Rust Markdown parser (`markdown/`) |
| **Application I/O (`grants/`, `fs/`)** | Ungranted network egress, redirect-laundered SSRF, path traversal, symlink/TOCTOU escapes | Default-deny `grants/` enforced in Rust; dir-fd `O_DIRECTORY \| O_NOFOLLOW \| O_CLOEXEC \| O_NONBLOCK` file walks in `fs/` |
| **JavaScript execution** | Dynamic code evaluation, ambient OS/runtime access, cross-package capability leakage | Interim static check (`js/admit/`, being retired); per-package object-capability confinement in `ibex3` (roadmap, [LLP 1209.001](llp/1209.001-js-sdk-compatibility-and-confinement.rfc.md)) |
| **Web document boundary** | Script injection, inline script execution, unauthorized workers | Minimal compiled DOM + per-document SHA-256 `script-src` and `worker-src` CSP (`web/src/chunk_api.rs`); grant-derived `connect-src` planned |
| **Native OS process** | Compromised app code reaching user files, hardware, or other apps | Platform OS sandbox (iOS/Android app sandboxes, macOS App Sandbox when enabled); **no OS process sandbox on desktop Linux or Windows** |
| **Signed delivery & toolchain (`trust/`, `delivery/`)** | Tampered artifacts, rollbacks, freeze/replay, grant expansion | `#![forbid(unsafe_code)]` TUF-derived root-chained verification + `BinaryEnvelope` (active for `toolchain/`; not yet wired into app hosts) |

---

## Status of security controls at this commit

Because `exact3` is in active bring-up, security controls fall into three distinct tiers:

| Tier | Subsystems | Exact status |
|---|---|---|
| **1. Active in hosts or tools today** | `grants/`, `fs/`, `session/`, `markdown/`, `runner/` (`BuildAuthority::PRODUCTION`), `web/src/chunk_api.rs`, `trust/` + `toolchain/`, `studio/server/`, `js/admit/` | Enforced in code that runs today. Note specific scope limits below (for example, `web/src/chunk_api.rs` emits `script-src` and `worker-src` only; `js/admit/` is an interim static check). |
| **2. Implemented and tested in-tree, not yet wired into app hosts** | `delivery/` (`exact-delivery`), `secrets/` (`exact-secrets`), `semantics/vm-extract/` | Built and tested inside their own crates (including 80 seeded-defect mutation patches in `delivery/tests/seeds/`), but `delivery/` and `secrets/` currently have **zero callers** in `apple/`, `android/`, `engine/`, or `session/`. `semantics/vm-extract/` covers the copied `runner/src/machine.rs`, not `engine/core-eval/`. |
| **3. Planned / in bring-up (RFC or sibling repo)** | `ibex3` integration ([LLP 1208](llp/1208-ibex3-and-the-three-language-data-layer.rfc.md), [LLP 1209.001](llp/1209.001-js-sdk-compatibility-and-confinement.rfc.md)), grant-derived web `connect-src` / `default-src` / `Permissions-Policy`, host wiring for `delivery/` and `secrets/`, coverage-guided fuzzing | `ibex3` is developed in [`expo/ibex3`](https://github.com/expo/ibex3) and is not yet integrated into `exact3` hosts or verified against full Test262 and unmodified JS SDK suites. In-tree `js/ibex/` wraps the stopped `js/vm` prototype ([LLP 1208](llp/1208-ibex3-and-the-three-language-data-layer.rfc.md)). |

---

## Core architecture and active controls

### Memory safety and minimal link units

- **Safe Rust core.** Core crates—including `plan/`, `kernel/`, `motion/`, `route/`, `markdown/`, `session/`, `trust/`, `delivery/`, and the compiler crates—compile with `#![forbid(unsafe_code)]`. `unsafe` Rust is restricted to thin platform FFI boundaries (`fs/`, `secrets/`, native host adapters, GPU shims).
- **Single-process reality.** Native hosts execute in one OS process alongside platform frameworks and C/C++ libraries. Rust prevents memory corruption inside `#![forbid(unsafe_code)]` crates, not inside linked C/C++ dependencies or FFI shims.
- **Zero-HTML view layer and safe Markdown.** Contract views are pure, non-recursive declarations with no author-accessible raw HTML sinks. Untrusted Markdown (including model-generated responses) is parsed in pure `#![forbid(unsafe_code)]` Rust (`markdown/src/lib.rs`), where raw HTML is treated as inert text rather than parsed into DOM elements.

### Capability enforcement today (`grants/`, `fs/`, `session/`)

- **Default-deny grants ([`grants/`](grants/Cargo.toml)).** Wired into `data/`, `data/host/`, `fs/`, `runner/`, `secrets/`, and package doors (`modules/door/`, `auth-session`, `oauth`, `background`). External I/O requires explicit grants; development-only network grants are refused in production builds.
- **Syntactic URL matching scope.** Network grants match parsed origin tuples (`scheme`, normalized `host`, `port`), explicit subdomain wildcards, or explicit schemes, and `local-network` excludes literal cloud metadata endpoints. Hostname matching is syntactic rather than resolved-IP pinning: it blocks redirect-laundered cross-origin SSRF when transports validate hops, but does not by itself eliminate DNS-rebinding TOCTOU windows without transport-level IP checks.
- **Confined filesystem ([`fs/`](fs/Cargo.toml)).** Wired into `data/` and `data/host/`. Paths are scoped to virtual namespaces, validated component-by-component, and opened from owned directory file descriptors with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK` (`fs/src/fs.rs`, `fs/src/app_fs_unix.rs`) to block symlink and TOCTOU escapes. `FsRoots` and `LockTable` are session-owned with zero process-wide mutable globals (`P12`).
- **Fail-closed production defaults (`runner/src/delivery.rs`).** Entry points default to `BuildAuthority::PRODUCTION`; admitting live development authority requires an explicit link-time token (`BuildAuthority::development_linked()`). Apple development listeners live in a separate directory (`apple/development/`).
- **Hardened local studio server ([`studio/server/src/main.rs`](studio/server/src/main.rs)).** Enforces loopback `Origin` and `Sec-Fetch-Site` checks (rejecting duplicate headers and cross-site requests), requires a per-session random bearer token (`Authorization: Bearer <token>`) on every mutating `POST`, and walks static files component-by-component with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`.

### Web CSP today vs. planned (`web/src/chunk_api.rs`)

- **What `web/src/chunk_api.rs` emits today:** Per-document `Content-Security-Policy` containing **`script-src`** (`'self'` plus exact SHA-256 hashes of emitted inline boot/import-map scripts, zero `'unsafe-inline'`, zero `'unsafe-eval'`, and `'wasm-unsafe-eval'` added **only** when WebAssembly chunks are linked) and **`worker-src`** (`blob:` only when self-contained workers are linked, otherwise `'none'`).
- **What is not emitted yet:** `web/src/chunk_api.rs` does **not** yet emit `default-src`, grant-derived `connect-src`, `object-src 'none'`, `frame-ancestors`, or `Permissions-Policy`. Deriving `connect-src` and companion headers from `grants` is part of the confinement work in [LLP 1209.001](llp/1209.001-js-sdk-compatibility-and-confinement.rfc.md).

---

## Implemented crates awaiting host wiring

### Unified trust and signed delivery (`trust/`, `delivery/`)

- **Active in `toolchain/`, awaiting app-host wiring in `delivery/`.** [`trust/`](trust/src/lib.rs) (`#![forbid(unsafe_code)]`) is wired into `toolchain/` today to verify signed toolchain metadata. [`delivery/`](delivery/src/lib.rs) (`#![forbid(unsafe_code)]`) builds on `trust/` for app updates, but currently has **no callers** in `apple/`, `android/`, `engine/`, or `session/`.
- **Design guarantees once wired:**
  - TUF-derived root-chained verification (`verify_root_chain`, `verify_release`) with bounded metadata sizes (`ROOT_LIMIT`, `TARGETS_LIMIT`, `TIMESTAMP_LIMIT`), bounded freshness windows, monotonic sequence floors, and offline threshold root rotation ([LLP 1193](llp/1193-unified-delivery-and-toolchain-trust.rfc.md)).
  - Atomic dir-fd generation staging, crash-loop detection and rollback (`BootId`, `CrashMarker`), and an immutable binary grant envelope refusing updates that widen grants beyond what the signed native binary permits.
- **Signing-key compromise model:** Compromise of an online targets signing key grants an attacker full execution within the binary's existing grant envelope (access to granted origins, secrets, and local user data). Offline threshold root keys isolate recovery: operators can rotate and revoke compromised targets keys without shipping a new binary once `delivery/` is wired into hosts. High-assurance apps that do not need over-the-air updates can omit the delivery link unit entirely (`P9`).

### Platform credential storage (`secrets/`) and data at rest

- **[`secrets/`](secrets/src/lib.rs) (unwired):** Implements `SessionSecretBroker` (bounded leases per session, zero global static broker) and platform credential vaults—Apple Keychain (`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`), Windows Credential Manager, Android Keystore hook with backup-exclusion checks, and Linux Secret Service with an explicitly logged `0600` file fallback—preserving typed `UnavailableBeforeFirstUnlock` vs. `NotFound` errors. Not yet wired into app hosts.
- **Local data at rest:** Application data stored in SQLite or `app:/data` is **not** application-layer encrypted; confidentiality at rest relies on OS full-disk encryption and platform file protection. Credentials and tokens should live in OS credential vaults (`secrets/`), not ordinary app files or logs.

---

## JavaScript confinement and `ibex3` (roadmap)

- **Interim static check (`js/admit/`):** `js/ts-build/` currently runs `js/admit/` at build time. As documented in [LLP 1209.001](llp/1209.001-js-sdk-compatibility-and-confinement.rfc.md), `js/admit/` relies on brittle static token bans that are slated for replacement by runtime confinement rather than treated as a stand-alone security boundary.
- **Object-capability model in `ibex3`:** Exact's target JavaScript/TypeScript engine lives in the public sibling repository [`expo/ibex3`](https://github.com/expo/ibex3) ([LLP 1208](llp/1208-ibex3-and-the-three-language-data-layer.rfc.md)). Its accepted capability-security RFC ([`llp/0006.005-capability-security-model.rfc.md`](https://github.com/expo/ibex3/blob/main/llp/0006.005-capability-security-model.rfc.md)) defines:
  - **Compile-time lexical capability binding per lockfile-pinned `PackageId`:** Packages receive capabilities only through explicit `exact:*` virtual imports (or opt-in `inject_globals`), with package-to-package import edge allow-lists and path confinement.
  - **Unforgeable, attenuated, revocable `HostCap` handles:** Every host effect crosses an explicit host-minted handle backed by a host-owned generational `CapTable` with synchronous `RevocationEpoch` checks before host commit.
  - **Hardened intrinsics and no runtime compiler:** `lockdown_intrinsics` freezes primordials, `Function.prototype.constructor` throws `ForbiddenGlobal`, legacy global `RegExp.$1–$9` channels are absent, and no JS parser/compiler links into production runtime binaries.
- **Honest tradeoff — bespoke VM risk:** Replacing a battle-tested third-party JS engine with a custom VM (`ibex3` has its own garbage collector, `mmap` memory cage, `.ibc` bytecode verifier, and C dispatch loop) trades an existing engine's CVE stream for **new custom-VM memory-safety risk**. Before `ibex3` runs untrusted or third-party JS dependencies in production `exact3` hosts, retiring that risk requires full Test262 and SDK conformance, continuous coverage-guided fuzzing of the bytecode verifier/GC/builtins, sanitizer and GC-stress runs (`ASan`/`UBSan`), formal verification of critical verifier and value invariants, and external third-party security review.

---

## Formal verification (Lean 4, Charon/Aeneas, and Aristotle)

Exact distinguishes clearly between **language/VM correctness proofs** and **security-control proofs**:

### What is machine-checked in Lean 4 in this repository

- **Contract language semantics ([`semantics/README.md`](semantics/README.md)):** Machine-checked Lean 4 definitions and proofs of operational, big-step, and axiomatic semantics, type soundness (`StepSound.lean`, `BootSound.lean`), transaction laws, IEEE-754 binary64 rounding, compiler lowering, and component expansion. These prove **language and compiler correctness**—they do **not** currently prove `grants/`, `fs/`, `trust/`, `delivery/`, or web CSP.
- **Extracted expression VM (`semantics/vm-extract/`):** Extracts the copied `exact2` Rust expression VM (`runner/src/machine.rs`) to Lean 4 via Charon and Aeneas and proves refinement against `Contract/Vm.lean` with zero `sorry` and standard Lean axioms only. Two boundaries matter:
  1. The extraction instantiates `machine.rs` with modeled `Val`/`Host` types and does **not** prove absence of panics; in [`copied/semantics.toml`](copied/semantics.toml), `vm-extract` requires a pinned `CHARON` binary and reports unavailable (`exit 77`) when absent.
  2. `exact3`'s own evaluator (`engine/core-eval/`) is separate from the copied `runner/src/machine.rs` and is currently verified by differential testing (`engine/core-difftest/`), not yet by Charon/Aeneas extraction.

### Harmonic Aristotle audits in `expo/ibex3`

In the sibling [`expo/ibex3`](https://github.com/expo/ibex3) repository, Harmonic's **Aristotle** is used alongside `expo/ibex3`'s Lean 4 oracle (`formal/IbexFormal/`) to run x86-64 release-binary code-level verification audits archived under [`formal/aristotle/`](https://github.com/expo/ibex3/tree/main/formal/aristotle) (pinned to `expo/ibex3` commit `4aad5cc`):

- **`ibex3-value-encoding` (`crates/ibex-value`):** 6/7 properties proved; refuted 1 non-canonical immediate (`SmallValue(47)`) and surfaced 1 pointer-alignment issue (`HeapPtr32(1)`), both fixed and regression-tested on `main`.
- **`ibex3-aot-loop-fuel-v3` (`crates/ibex-aot`):** 3/3 concrete partial-correctness and zero-UB proofs plus 2M randomized differential cases; 2 findings fixed on `main`.
- **`ibex3-bc-verifier-v3` (`crates/ibex-bc`):** 6/6 core safety properties proved; refuted 3 concrete verifier boundary bugs (`code_within_code_section`, `exception_handler_try_end_boundary`, `name_str_in_bounds`), all 3 fixed and regression-tested on `main`.

These Aristotle runs are **archived point-in-time release-binary audits in `expo/ibex3`**, not continuous CI gates in `exact3`.

---

## AI and automation for everything we can't prove

### Deterministic verification and adversarial suites

- **Lean differential testing (`semantics/`, `engine/core-difftest/`):** Compares shipped Rust execution against the Lean 4 semantics oracle across scripted and randomized programs.
- **Executable model and hostless explorer ([`model/`](model/README.md), [`explore/`](explore/README.md)):** Explores schedules, cancellations, and asynchronous interactions deterministically without real clocks or UI sleeps.
- **80 mutating seeded-defect patches ([`delivery/tests/seeds/`](delivery/tests/seeds/README.md)):** Deliberately injects 80 concrete security regressions into `delivery/`—bypassing signature checks, opening symlinks or FIFOs, dropping monotonic or freshness floors, weakening grant envelopes—and verifies that the test suite catches every defect.
- **Standing gap — coverage-guided fuzzing:** Continuous `cargo-fuzz` / libFuzzer harnesses across binary decoders, Markdown/CSS parsers, filesystem path handling, and `ibex3`'s `.ibc` verifier/GC are a priority gap to close before production beta.

### Engineering workflow and supply-chain governance

Exact is developed with an **AI-authored, multi-family AI-reviewed** engineering model: AI agents write code changes and independent blind panels across multiple model families review architectural, security, and implementation changes. Exact intentionally does **not** use `CODEOWNERS` or require human approval on every commit. Instead, merge safety relies on automated local and merge-queue gates (`exact-loop gate`), deterministic verification suites, formal models, and seeded-defect checks.

Organizations evaluating or adopting Exact should account for this model directly:

- **Pin exact commits.** `exact3` has no versioned releases or LTS tags yet; pin a specific git revision and review diffs or re-run your own verification gates before advancing the pin.
- **Verify builds locally and enforce OS sandboxes.** Treat the framework checkout as a pinned source dependency, avoid sharing mutable build caches across trust boundaries, and enable platform OS sandboxes on every shipping target that provides one.

---

## Architectural comparison

| Dimension | Embedded browser desktop shell | DOM-first JS web stack | Bridged cross-platform runtime | Hand-built native platform app | **Exact (`exact3`)** |
|---|---|---|---|---|---|
| **Rendering / JIT surface** | Bundled browser engine + JS JIT + OS scripting runtime | User's browser | Native views + JS engine/bridge | Native platform toolkit | **Retained Rust scene + native platform views (`#![forbid(unsafe_code)]` core)** + optional JIT-less `ibex3` (roadmap); minimal DOM on web |
| **Process isolation** | Multi-process site isolation + OS sandbox | Browser site isolation | Single process (OS sandbox) | Single process (OS sandbox) | **Single native process** (OS sandbox on mobile & sandboxed macOS; no OS sandbox on Linux/Windows) |
| **Capability / ambient authority** | Modern defaults isolate renderer; preload/IPC bugs expose full OS runtime | Browser origin sandbox | Exposed via linked native modules | Full OS access (bounded by OS sandbox) | **Default-deny `grants/` enforced in Rust**; per-package OCap in `ibex3` (roadmap) |
| **View injection / XSS** | DOM + raw HTML escapes | DOM (escaped by default, raw HTML escape hatches) | Native views driven by JS | Native views | **Pure static Contract views**, schema-generated boundaries (`P3`), no raw HTML sinks, safe Rust Markdown |
| **Web CSP hygiene** | Manual CSP | Manual CSP and feature headers | N/A | N/A | **Auto-generated per-document `script-src` + `worker-src` today**; grant-derived `connect-src` & `Permissions-Policy` planned |
| **Verification & adversarial testing** | Large-scale fuzzing + bug bounty + rapid security cadence | Unit / integration tests | Unit / integration tests | Compiler type safety + tests | **Lean 4 semantics** + `vm-extract` (copied VM) + `ibex3` **Aristotle** audits + Lean difftest + hostless explorer + **80 seeded-defect mutations** |
| **Dev tooling in production** | Must strip devtools / inspect flags | Must strip dev bundles | Must strip dev server / menus | Build-config conditionals | **`BuildAuthority::PRODUCTION` fail-closed default**; dev listeners in separate link units |
| **Updates & trust** | Full binary / archive updaters | Redeploy web origin | JS bundle updaters | Platform store or external updater | **`trust/` active in `toolchain/`; `delivery/` (TUF root rotation + grant envelope) implemented & seed-tested, awaiting host wiring** |
| **Maturity & audits** | Mature, high browser CVE volume, fast patching | Mature | Mature | Platform gold standard | **Early rewrite (M0–M1), pre-1.0, no external third-party audit yet, bespoke VM risk in `ibex3`** |

---

## Known boundaries and pre-1.0 caveats

1. **Unwired security crates.** `delivery/` and `secrets/` are implemented and tested in-tree but are not yet called by `apple/`, `android/`, `engine/`, or `session/`. Do not evaluate `exact3` hosts as already shipping TUF OTA delivery or OS keychain brokering until host wiring lands.
2. **Incomplete web CSP.** `web/src/chunk_api.rs` currently emits only `script-src` and `worker-src`. Deploying `exact3` web apps behind a reverse proxy or CDN should still configure `default-src`, `connect-src`, `frame-ancestors`, and `Permissions-Policy` until [LLP 1209.001](llp/1209.001-js-sdk-compatibility-and-confinement.rfc.md) ships.
3. **Single-process native TCB and custom VM risk.** Native apps share one address space with linked C/C++ libraries and platform frameworks, and `ibex3` is a new bespoke VM not yet integrated or audited. Desktop Linux and Windows hosts have no OS process sandbox.
4. **Native escape hatches.** Custom Rust, Swift, or Kotlin code runs with process privileges outside Exact's grant checker; review it at the same bar as a hand-built native app.
5. **Formal proof scope.** Lean 4 proofs cover Contract language/compiler correctness and the copied `runner/src/machine.rs` (with modeled `Val`/`Host`, no panic-freedom proof); `engine/core-eval/` and the security-enforcing crates (`grants/`, `fs/`, `trust/`, `delivery/`, `secrets/`) are tested rather than formally proved. `expo/ibex3`'s Aristotle runs are archived point-in-time release-binary audits, not continuous CI gates.
6. **Pre-1.0 maturity and governance.** `exact3` is MIT-licensed and open source, moves rapidly on `main` via AI-authored/AI-reviewed changes without versioned releases or LTS security backports, and has **not yet undergone an external third-party security audit**.

---

## Reporting vulnerabilities

Do not open a public issue for a security vulnerability. Follow the disclosure instructions at [https://expo.dev/.well-known/security.txt](https://expo.dev/.well-known/security.txt) and note that the report concerns Exact.
