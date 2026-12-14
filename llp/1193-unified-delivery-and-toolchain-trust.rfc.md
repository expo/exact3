# LLP 1193: Unified delivery and toolchain trust, embedded transport, and production security boundaries

**Type:** RFC
**Status:** Draft, 2026-11-25
**Systems:** `trust/`, `toolchain/`, `runner/`, `data/`, `studio/server/`, `session/`, `plan/`, `game/`, `store/`, `apple/`, `web/`
**Governs:** `trust/`, `toolchain/src/fetch.rs`, `toolchain/src/release.rs`, `plan/analysis/src/delivery.rs`, `data/crypto/src/lib.rs`, `studio/server/src/main.rs`, `game/store/src/lib.rs`, `game/store/src/page.rs`
**Related:** LLP 1172 (P9, P11, P12, P13, P16, P18), LLP 1172.008, LLP 1172.009, LLP 1172.010, LLP 1172.014, LLP 1172.017, LLP 1172.024, LLP 1172.025, LLP 1172.025.001, LLP 1177, LLP 1177.010, LLP 1177.023, LLP 1185, LLP 1185.005, LLP 1197 (D6), LLP 1191, LLP 1192, LLP 1194

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1193/unified-trust-crate` | App delivery and toolchain publishing share one `#![forbid(unsafe_code)]`, zero-IO TUF-derived crate (`trust/`) with offline threshold root rotation, distinct-key verification, exact signed line formats, timestamp-to-targets binding, equal-sequence conflict refusal, and persisted monotonic time/sequence floors (D1). | — | unmeasured |
| `1193/bounded-freshness-by-origin` | Root-owned origin freshness policy enforces 24-hour signed timestamps on automated origins and a bounded 30-day default / 90-day hard-capped `SignedHeadWindow` on unmanaged static origins, preserving the running version on expiry refusal (D1). | — | unmeasured |
| `1193/embedded-http-and-confined-reads` | Toolchain fetches use an embedded Rust HTTP/TLS client with zero `curl` subprocesses, literal-loopback-only dev HTTP, and component-by-component `O_DIRECTORY` + `O_NOFOLLOW` confined reads while preserving publisher and cache directory separation (D2). | — | unmeasured |
| `1193/fail-closed-production-builds` | Production is the fail-closed default of every crate: development affordances exist only when a development link unit is registered, `runner/src/delivery.rs` defaults null/missing/malformed trust to production, and `data/src/crypto.rs` (native + wasm32) and `data/host/src/lib.rs` strip `EXACT_AGENT` from production builds (D3). | — | unmeasured |
| `1193/boundary-sanitization-and-budget` | Development HTTP servers enforce `Host`+`Origin`+token checks, component-by-component confined file opening, UTF-8 safe path handling, and bounded headers/bodies, while `DecodeBudget` prevents pre-validation 1 GiB allocations in `game/store/` and external decoders (D3). | — | unmeasured |

## Summary

exact3 currently maintains diverging trust models for toolchains and apps alongside concrete boundary-security gaps visible in the workspace:

1. **Toolchain vs. delivery trust contradiction:** `LLP 1172.025.001` pins a single unrotatable online Ed25519 key (`EXACT_TOOLCHAIN_PUBLIC_KEY_HEX` in `toolchain/src/release.rs:167`), enforces "Age never refuses an update" (`LLP 1172.025.001:604`) and warns without refusing future-dated heads (`:612-615`), and invokes `curl` from `PATH` (`toolchain/src/fetch.rs:279`). Meanwhile, `LLP 1172.014 E5` mandates a 1-day signed timestamp while declining to run a hosted update service — creating an operational contradiction for unmanaged static CDN origins.
2. **Fail-open release trust and entropy leaks:** `runner/src/delivery.rs:46-49` returns `production() == false` whenever `compat.json` is missing, null (true for every updater-free binary), or malformed; `data/src/crypto.rs:70-85,167-193` (native) and `:208-227` (wasm32 `page_seed()`) unconditionally switch `random_bytes` onto a deterministic stream via `EXACT_AGENT=1` and process-wide `static AGENT` in release builds; `data/host/src/lib.rs:77` unconditionally reads `EXACT_AGENT=1` in release builds; and `toolchain/src/{fetch,release,update}.rs` rely on `cfg(debug_assertions)` even though `[profile.host-dev]` (`Cargo.toml:164-171`) inherits `release`.
3. **Confirmed server and decoder holes:** `studio/server/src/main.rs` allocates `vec![0; length]` on unbounded `Content-Length` (`:196`), slices `path[1..]` without checking empty/char-boundary paths (`:230`), and calls `std::fs::read(&file)` *before* rejecting `..` (`:267-276`). `game/store/src/lib.rs:997-1008` and `game/store/src/page.rs:539-545` resize slot tables up to `u32::MAX` indices before validating remaining input bytes (enabling 1 GiB allocations from tiny inputs).

This RFC specifies three buildable decisions (**D1–D3**) establishing one zero-IO verification crate (`trust/`), an embedded HTTP/TLS client with component-by-component confined file reads, and fail-closed production link-unit and decoder invariants.

## 1. Decisions (D1–D3)

### D1. One zero-IO TUF-derived trust crate (`trust/`) for toolchain publishing and M3 app delivery

#### Design

Create one small, `#![forbid(unsafe_code)]`, **strictly zero-IO** verification crate (`trust/`, ≤ 900 lines, linked into `toolchain/` now and into the M3 update client when opted in under P9 — never linked by apps that disable updates). Cryptography sits behind one minimal `Ed25519Verifier` trait tested against a shared strict RFC 8032 / edge-vector suite (`ed25519-dalek` or verify-only pure-Rust verifier for portable apps/wasm; `ring` permitted via the trait in `toolchain/` so `exact-bootstrap` avoids linking two crypto libraries alongside `rustls`, P9/P11).

1. **Exact signed wire format (fixed domain-separated UTF-8 line records, no canonical JSON):**
   - **Key IDs and key sets:** Every key ID is `lowercase_hex(sha256(ed25519_pubkey_32bytes))`. Key lists are sorted ascending by `key_id` with explicit count prefix and no duplicates.
   - **Multi-signature envelope:** `<signed_payload_utf8>\n---\nsig <key_id_hex> <sig_hex_128>\n...` (distinct `key_id`s verified; duplicate key IDs in one envelope count at most once; signatures from keys outside the role's admitted set are ignored after key-count cap `MAX_ROLE_KEYS = 8`; maximum root-chain length per check `MAX_ROOT_STEPS = 16`).
   - **Byte caps** (replacing `HEAD_LIMIT = 512` B in `toolchain/src/release.rs:16`): `ROOT_LIMIT = 8,192` B, `TARGETS_LIMIT = 16,384` B, `TIMESTAMP_LIMIT = 2,048` B. Unknown keys/fields refuse.
   - **Exact signed line-record grammar per role:**

| Role | Exact signed UTF-8 lines (LF-terminated, strict order) |
|---|---|
| **`root`** | `exact-trust-v1:root` · `domain <id>` · `channel <id>` · `version <u64>` · `issued_at <unix_u64>` · `expires_at <unix_u64>` · `freshness automated:<max_age_u64> \| signed-head:<max_age_u64>` · `max_targets_validity <u64>` · `root_threshold <u8>` · `root_keys <n>` + `n` sorted `<key_id> <pub_hex_64>` lines · `targets_threshold <u8>` · `targets_keys <n>` + sorted lines · `timestamp_threshold <u8>` · `timestamp_keys <n>` + sorted lines |
| **`targets`** | `exact-trust-v1:targets` · `domain <id>` · `channel <id>` · `sequence <u64>` · `issued_at <unix_u64>` · `expires_at <unix_u64>` · `target <triple_or_app>` · `commit <hex40_or_release_id>` · `manifest_sha256 <hex64>` · `manifest_bytes <u64>` · optional `core_sha256 <hex64>` · optional `qualification_sha256 <hex64>` (single manifest digest keeps `targets` well under 16 KiB regardless of app file count) |
| **`timestamp`** | `exact-trust-v1:timestamp` · `domain <id>` · `channel <id>` · `timestamp_seq <u64>` · `issued_at <unix_u64>` · `expires_at <unix_u64>` · `targets_sequence <u64>` · `targets_sha256 <hex64>` (SHA-256 of the entire verified `targets` envelope UTF-8 bytes) |

2. **Freshness classes owned strictly by `root` (`LLP 1172.014 E5`):**
   - **`automated:<max_age_secs>` (default `86_400` = 24 hours):** Mandatory for official Exact toolchain channels and automated-signer origins (such as AppDrop or CI-cron origins).
   - **`signed-head:<max_age_secs>` (default 30 days, warn past 30 days at `deploy`, hard cap 90 days matching `LLP 1172.014 E5`'s 90-day document expiry):** Available for unmanaged static CDN/bucket origins with no online signing cron. `targets.expires_at - targets.issued_at` MUST be ≤ `max_age_secs` (no unconstrained opt-out).
3. **Persisted trust state (`TrustState`) and exact verification/transition table:**
   - **State struct:** `TrustState { domain, channel, root_version: u64, root_bytes: Vec<u8>, timestamp_seq_floor: u64, targets_seq_floor: u64, targets_sha256: [u8; 32], time_floor: u64 }`.
   - **State owner per consumer:** For `toolchain/`, persisted atomically in the toolchain cache state file beside `.exact/toolchain-checked.json`; for M3 app delivery, persisted atomically inside the update store's App Group partition (`LLP 1192 D4.2`).
   - **Time floor formula (never `expires_at`, never raw OS clock alone):** After each verified role (`root`, `timestamp`, or `targets`), advance `time_floor' = max(time_floor, min(verified_issued_at, now))`.

| Check / Transition | Trusted Inputs | Exact Verification Rule | Persistence / Failure Outcome |
|---|---|---|---|
| **Clock & time floor** | Persisted `time_floor`, OS clock `now`, `SKEW = 300s` | Refuse if OS clock unavailable, `now + SKEW < time_floor`, or `issued_at > now + SKEW` (`TrustError::FutureTimestamp`, amending `LLP 1172.025.001:612-615`) | Keep installed version; emit typed refusal with fix (P13) |
| **Root chain** | Persisted `root.v`, fetched `root.(v+1..N)` (`N - v ≤ 16`) | Step-by-step dual threshold (`≥ root.k.threshold` distinct keys from `root.k` AND `≥ root.(k+1).threshold` distinct keys from `root.(k+1)`). Per TUF §5.3, an expired installed `root.v` STILL verifies `root.v → root.(v+1)`; check `now < root.N.expires_at` on the final `root.N`. An expired installed root with no valid successor refuses adopting any `targets` while keeping the installed version running | Atomically persist `(root.N, time_floor')` *before* evaluating `timestamp`/`targets` |
| **Timestamp (if `automated`)** | Final `root.N`, persisted `timestamp_seq_floor`, fetched `timestamp` | Verify `root.N` threshold distinct keys, `domain`/`channel`, `expires_at - issued_at ≤ max_age_secs`, `now < expires_at`, `timestamp_seq ≥ timestamp_seq_floor` | Atomically persist `(timestamp_seq_floor', time_floor')` only after targets binding passes; on expiry/mismatch keep installed version |
| **Targets & timestamp binding** | Final `root.N`, optional verified `timestamp`, persisted `(targets_seq_floor, targets_sha256)`, fetched `targets` | Verify `root.N` threshold distinct keys, `domain`/`channel`, `expires_at - issued_at ≤ policy_cap`, `now < expires_at`, `sequence ≥ targets_seq_floor`. If `automated`, REQUIRE `targets.sequence == timestamp.targets_sequence` AND `sha256(targets_envelope_bytes) == timestamp.targets_sha256`. If `sequence == targets_seq_floor`, REQUIRE identical `targets_sha256` (`LLP 1172.025.001:577`) | Persist `(targets_seq_floor', targets_sha256', timestamp_seq_floor', time_floor')` atomically; distinguish verified metadata from activated content |
| **Activation (toolchain / M3 update)** | Verified `targets` + verified manifest/artifact hashes | Stream-verify exact bytes & SHA-256 against `manifest_sha256` before atomic install/swap | Hash mismatch or interrupted write leaves previous active release untouched |

4. **Migration and cut-over from `LLP 1172.025.001`:**
   - Map `ReleaseHead` (`toolchain/api/src/lib.rs:134-142`) → `targets`, accurately preserving **`sequence`, `signed_at` (`issued_at`), `target`, `commit`, `record_sha256` (`manifest_sha256`), and `core_sha256`** (leaving `tree` on the qualification record at `toolchain/src/publish.rs:348`). Preserve signer ledger, `--withdraw`, `--repair-head`, and `app.json` receipts on `targets`, and withdraw `toolchain/tests/seeds/147-age-refuses.patch` by name.
   - **Cut-over rule:** Dual publication during one bridge release — the publisher emits both legacy `head.json` (signed by the pinned legacy key) and `root.1` + `targets` + `timestamp` so installed legacy clients upgrade cleanly onto the `trust/`-enabled bridge toolchain before legacy `head.json` is retired.
5. **Post-first-pixel demotion (M3 amendment to `LLP 1172.014 Q3`, outside zero-IO `trust/`):**
   - Preserve `LLP 1172.014`'s **two consecutive abnormal exits** rule both before first pixel AND within a 30-second post-first-pixel window (excluding OS jetsam, user swipe-kill, and normal background exits — recorded via a synchronous on-disk panic/signal crash marker first, with MetricKit exception diagnostics supplemental). Allow a **single** explicit `exactDelivery.reportUnhealthy(reason)` to demote. During the post-first-pixel window the host can hold a pre-opened boot-keyed marker and write nine bytes from the fatal signal handler (a one-byte flag and an eight-byte little-endian monotonic timestamp). Launch consumes the marker only for the matching boot. A host can supply `PriorTermination::OsTermination(boot_id)` at launch to exclude a confirmed OS termination of the matching attempt from the pre-first-pixel crash streak. A matching crash marker or an explicit pre-first-pixel crash report still counts as crash evidence, including after backgrounding. All demotions remain gated on `LLP 1172.014 E4` persisted-state compatibility and `LLP 1197 D6`.

6. **Opt-in host wiring (P9, P12):** Native hosts (`apple/` under `--features delivery` + `Links.swift`, `android/session/` under `--features delivery` + JNI) share `delivery/src/host.rs::HostSession`; static web builds (`web/src/delivery.rs`, `web/src/delivery.js`) validate the embedded `exact-trust-v1:root` at build time and verify signed `root`/`targets`/`timestamp`/manifest/blob envelopes via WebCrypto Ed25519 + SHA-256 only when `delivery.json` is present. Non-delivery builds link and emit zero delivery bytes.

---

### D2. Embedded HTTP/TLS transport and component-by-component confined local reads

#### Design

1. **Embedded HTTP/TLS client (`toolchain/src/http.rs`, NOT inside zero-IO `trust/`):**
   - Replace `Command::new("curl")` (`toolchain/src/fetch.rs:279`) with an embedded Rust client (`ureq` + `rustls` + `rustls-platform-verifier`, already in `Cargo.lock`), enforcing:
     - HTTPS-only by default; plaintext `http://` permitted **only** on literal loopback IPs (`127.0.0.1`, `[::1]` — never `localhost`) in development/test mode,
     - Strict redirect refusal (`LLP 1177.023 §5.6`),
     - Streaming hard per-kind byte limits (`ROOT_LIMIT`, `TARGETS_LIMIT`, `TIMESTAMP_LIMIT`, `RECORD_LIMIT`, `LIMIT`) enforced before buffering,
     - Explicit connect and read deadlines and zero `PATH`/subprocess dependency.
2. **Preserve publisher/cache separation; component-by-component confined file reader:**
   - **Keep `toolchain/src/origin.rs` (88 lines, atomic publisher staging) and `toolchain/src/local.rs`'s directory-separation protections (`publish.rs:250` signer/origin/qualification separation, `update.rs:152` HTTPS cache/app separation, `.exact/toolchain-checked.json`, and kept seeds `06, 79, 81, 88, 98`).**
   - Scope `Origin::Directory` *client download reads* strictly to `--dev-origin` / test invocations (refused for production channels unless `--airgapped-origin` is passed explicitly).
   - Required and optional local reads share the same walk and byte limit. Only a missing component may yield an absent record. Check retained handles, missing names, traversal, size limits and directory replacement with `cargo test -p exact-toolchain --lib local::bounded_read_tests`.
   - On Windows, `exact-filesystem` opens each component relative to its parent handle on a local drive. Validate the complete relative name before lookup and reject reparse points at every step. Compare the volume serial number and file index of open directories when checking origin, cache and app separation. Run `cargo test -p exact-filesystem seeded_confined_origin` on Windows with a renamed root, a junction and a locked file.
   - Resolve a Windows command-line directory such as `.` or `..\app` against the working directory before opening it. Reject empty roots, drive-relative names and verbatim file paths whose final component disagrees with the supplied spelling. Once a directory is held, its records must use normal relative components.
   - Implement one shared confined reader helper (in `toolchain/src/local.rs`, reused by `studio/server/`): starting from a pinned root directory descriptor, traverse **component-by-component**, opening EVERY intermediate directory with `openat(..., O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)` and opening the final component relative to the resulting parent descriptor with `O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` + `fstat` regular-file check + exact byte ceiling + deadline (preventing intermediate symlink escapes like `site/assets → /outside`, FIFO hangs, `/dev/zero` OOM, and directory-replacement races). On Windows, open with `FILE_FLAG_OPEN_REPARSE_POINT` / reject reparse points on each component or emit a typed refusal where directory-handle confinement is unavailable (`LLP 1172.014 E6`).

---

### D3. Fail-closed production link-unit boundary (`LLP 1172.014 E11`) and decoder/server sanitization

#### Design

1. **One fail-closed production authority (reconciling P9, P18, and `LLP 1172.014 E7, E11`):**
   - **Production MUST be the fail-closed default of every crate**, independent of Cargo optimization profile (`[profile.host-dev]` inherits `release`, so `cfg(debug_assertions)` is unreliable and optimized distributed developer CLIs retain developer verbs while production app closures carry zero dev hooks).
   - **Single authority rule:** Development affordances exist **only** when a development link unit (`apple/development/`, dev server crates, agent RNG double) is registered in the build's link table (absent from production registries, verified by symbol absence). Invert **`runner/src/delivery.rs:46-49`** so missing, null, or malformed `compat.json` defaults to **production** (`development` is true ONLY when a development link unit is linked AND `embedded.trust == Some("\"development\"")`, kept outside `trust/` so updater-free apps link zero crypto).
   - **Close all live exact3 `EXACT_AGENT` release leaks in S3:**
     - Remove native `EXACT_AGENT=1` + process-wide `static AGENT` from `data/src/crypto.rs:70-85,167-193` AND remove the wasm32 `exact_data::agent_seed` / `page_seed()` production import from `data/src/crypto.rs:208-227` so production `random_bytes` calls OS/Web Crypto CSPRNG unconditionally.
     - Remove the unconditional `EXACT_AGENT=1` release read at `data/host/src/lib.rs:77`, moving test determinism into an explicit per-session development handle.
     - Seed a release build with null `compat.json` trust and `EXACT_AGENT=1` asserting zero effect on randomness or host behavior; sequence host symbol-absence gates per `LLP 1172.014` (web + iOS M1/M2; other hosts M3).
2. **Inbound development server hardening (`studio/server/src/main.rs` and session HTTP listeners):**
   - Bind loopback only (`127.0.0.1` / `[::1]`), and require **both** strict `Host` + `Origin` loopback checks **and** a per-session random bearer token on mutating `POST` routes.
   - Parse request paths into normal UTF-8 components *before* any slice or I/O (eliminating `:230` `path[1..]` panic on empty/non-char-boundary paths and `:267-276` read-before-`..` traversal) and open static files exclusively through D2's component-by-component `O_DIRECTORY | O_NOFOLLOW` confined reader (seeded with both intermediate and final symlinks, FIFO, and `/dev/zero`).
   - Cap headers at **16 KiB** and body `Content-Length` at **4 MiB** before allocating receive buffers (`:196`), returning `400`/`413` cleanly.
3. **Bounded untrusted deserialization (`DecodeBudget`, reusing `LLP 1192 S1`'s `engine/wire/` type):**
   - Close the confirmed 1 GiB save bomb in **`game/store/src/lib.rs:997-1008`** and **`game/store/src/page.rs:539-545`** by enforcing `DecodeBudget` and remaining-input checks on declared entity/page counts and run spans *before* resizing `table.slots` or calling `kind.alloc`. Feed crafted 1 GiB prefixes to `game/store/` and `studio/server/` asserting typed refusal with < 1 MiB peak allocation.

## 2. Implementation order and ceilings (`LLP 1177.010`)

New directories (`trust/`) add `pieces.toml` rows and update `**Governs:**` in the commit that creates them. Every slice begins with failing checks and seeded faults (W1/W6):

| Slice | Deliverable | Primary crates & W2 ceiling | Exit gate & W10 numeric count law |
|---|---|---|---|
| **S1** | `#![forbid(unsafe_code)]`, zero-IO `trust/` crate (`root`, `targets`, `timestamp`, exact signed line records, stepwise dual-threshold rotation, `time_floor`, timestamp-to-targets binding, `Ed25519Verifier` trait) + explorer fault suite | `trust/` (new, ≤ 900 lines) | Explorer passes rotation, revocation, expired-root renewal, expired-installed-root refusal, cross-channel replay, mixed timestamp/targets, rollback, conflicting same-sequence, clock-skew/`FutureTimestamp`, and restart replay; W10 (1 vs. 8 root steps): `sig_verifications ≤ 2 × MAX_SIGS_PER_ROLE × steps` (`MAX_SIGS_PER_ROLE = 2 × MAX_ROLE_KEYS = 16`, `steps ≤ 16`) + seeded excess fails |
| **S2** | Embedded Rust HTTP/TLS client (`toolchain/src/http.rs` ≤ 350 lines) replacing `curl` + component-by-component confined reader + `toolchain/` wired to `trust/` (dual-publish bridge; withdrawing seed 147) + `exact trust init`/`rotate-root` | `toolchain/`, `trust/`, `cli/` (`exact-bootstrap` stripped binary delta ratcheted under P9) | Minimal container test with empty `PATH` (no `curl`) fetches, verifies, and installs toolchain; expired/future/conflicting heads refuse; intermediate symlink seed fails; publisher/cache seeds `06, 79, 81, 88, 98` stay green |
| **S3** | Invert `runner/src/delivery.rs:46` fail-closed + strip native & wasm32 `EXACT_AGENT` / `static AGENT` from `data/src/crypto.rs` and `data/host/src/lib.rs:77` + M1/M2 web/iOS symbol-absence gate | `runner/`, `data/`, `apple/`, `web/` (net negative lines in production crates) | Release symbol audit asserts 0 dev-override/dev-server/seeded-RNG symbols; seeded null-trust release + `EXACT_AGENT=1` has 0 effect; optimized CLI retains dev verbs |
| **S4** | `studio/server/` hardening (`Host`+`Origin`+token, component-by-component confined open, 16 KiB header / 4 MiB body caps, UTF-8 safe path) + `game/store/` save-bomb fix using `LLP 1192 S1`'s `DecodeBudget` | `studio/server/`, `game/store/`, `session/` (≤ 250 lines) | Intermediate symlink, FIFO/`/dev/zero`, empty/`é` path, cross-origin POST, and 1 GiB `game/store` save-prefix tests all refuse with < 1 MiB peak alloc |

## 3. Amendments and cross-RFC couplings

- **Relationship to `LLP 1185.005`:** Turns `LLP 1185.005` D2/D4 security priorities into concrete trust, transport, and boundary contracts.
- **Sibling amendments (landed with each governing slice):**
  - `LLP 1172.025.001`: superseded in trust anchor, head format (`ReleaseHead` → `targets` preserving all 6 signed fields), `HEAD_LIMIT` (512 B → per-role caps), "Age never refuses" (`:604`, seed 147 withdrawn), future-dated-head warning (`:612-615` → `FutureTimestamp` refusal), and `curl` transport; preserves equal-sequence conflict check (`:577`) and publisher/cache separation.
  - `LLP 1172.014 E5`: adds root-owned `signed-head` (30-day default, 90-day hard cap) for unmanaged static origins while keeping 24-hour `automated` timestamps on automated origins.
  - `LLP 1172.014 Q3`: formalizes two consecutive abnormal exits (excluding jetsam, disk crash marker first) within 30 s post-first-pixel, single `reportUnhealthy`, preserving `E4` persisted-state eligibility and `LLP 1197 D6`.
  - `LLP 1172.014 E11`: inverts `runner/src/delivery.rs:46` fail-closed and closes live `data/src/crypto.rs` (native + wasm32) & `data/host/src/lib.rs:77` release leaks via development link units.
- **Cross-RFC couplings:**
  - `LLP 1191 D2`: web chunk SRI manifests bind to `trust/` publication generations; dev control diagnostics sit inside dev link units.
  - `LLP 1192 S1, D4`: reuses `DecodeBudget` from `engine/wire/` (`1192 S1`); M3 update store obeys `1192 D4.2`'s App Group lock-shutdown protocol.
  - `LLP 1194 D1`: multi-platform required-unit qualification receipts (`toolchain/src/qualification.rs`) bind into `targets` `qualification_sha256` before signing.

## 4. Not proposed

- Operating a mandatory Exact-hosted online signing service for user apps (unmanaged static origins stay first-class via bounded `signed-head`).
- Keeping `curl` as a silent fallback transport, or allowing unbounded non-expiring updates.
- Deleting `toolchain/src/origin.rs` publisher staging or `toolchain/src/local.rs` cache/signer separation.
- Sandboxing arbitrary app-supplied native machine code in-process (`LLP 1172.017 §4` stands).
- Pulling HTTP transport, update activation, or link-unit trust checks into the zero-IO `trust/` crate.

## 5. Open questions

1. **Minimal container CA root strategy:** In S2, when `rustls-platform-verifier` finds zero system CA certificates inside a minimal Linux container, should `toolchain/src/http.rs` fall back to compiled-in `webpki-roots` (already in `Cargo.lock`) or emit a typed refusal instructing the container to mount CA roots?
2. **`exact-bootstrap` binary ceiling:** Set the exact stripped binary-size ratchet for `exact-bootstrap` once S2 measures `ureq` + `rustls` (`ring`) against the current `curl`-spawning binary.
