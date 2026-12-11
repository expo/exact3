# LLP 1260: The `Contract ↔ app.ts ↔ Rust` Seam Audit

**Type:** Research  
**Status:** Complete, 2026-12-11  
**Systems:** `contract/cli`, `contract/syntax`, `contract/types`, `web`, `engine/core-data`, `game`  
**Related:** LLP 1027, LLP 1172 (P9, P11, P13, P18), LLP 1196, LLP 1208, LLP 1259.005  
**Scope:** Empirical audit of friction at the `Contract ↔ app.ts` and `Contract ↔ Rust` boundaries across 164 dogfood apps and in-tree Rust/game apps (`duo-lab`, `caltrain`, `panel-monitor`, `vim`, `plant-life`, `chronobounce`, `vector-swarm`).

## 1. Findings

### 1.1 Pure `app.ts` functions and `else empty(...)`
- **Omitted `else empty()` already works:** `contract/syntax/src/parser/decls.rs:222-248`, `contract/types/src/component.rs:500-505`, `contract/lower/src/lib.rs:690-717`, `engine/core-data/src/lib.rs:1023-1029`, and `web/src/sources.rs:903-934` already compute `type_zero(plan, row.ty)` automatically when `else empty()` is omitted. Authors wrote `else empty(...)` on 44/96 dogfood resources primarily because docs and parser hints (`contract/syntax/src/parser/component.rs:360`) still show it.
- **Architectural boundary (`LLP 1208` D1 & E8):** Both native (`ibex3` off-thread `IbexCarrierWorker`) and web (`assets/app.<hash>.mjs` lazy `import()`) keep the `Contract ↔ app.ts` boundary coarse, door-checked, and asynchronous so GC never runs on the UI/engine thread. Synchronous inline `app.ts` calls inside Contract `derive`/expressions would violate `LLP 1208` D1/E8.

### 1.2 Positional `Value::record(vec![...])` in Rust apps vs. unused `contract rust`
- Every in-tree Rust data crate (`apps/duo-lab/rust/src/lib.rs`, `apps/caltrain/data/src/lib.rs`, `apps/panel-monitor/src/lib.rs`, `apps/vim/src/lib.rs`) hand-writes unchecked positional `Value::record(vec![...])` encoders and `fields[i]` decoders. In `apps/vim`, the same 10-field schemas (`ModalState`, `EditorIntent`) are duplicated 3 times in Rust plus once in `app.ts`.
- **An existing generator (`contract/cli/src/rust.rs`) already exists** (`contract rust <file.contract> [-o <shapes.rs>]`), emitting zero-proc-macro `pub trait ContractValue` + `pub struct <Shape>` with `to_value`/`from_value` — yet **zero** apps in `apps/` use it because:
  1. It is not exposed on the `exact` CLI (`cli/src/`).
  2. It hardcodes `::exact_data_seam::Value` instead of `::exact_plan::Value` (blocking crates like `panel-monitor` and `vim` that depend on `exact_plan` rather than `exact_data_seam`).
  3. It emits shape structs only — no typed `trait Sources` dispatch (unlike `contract/cli/src/typescript.rs`'s `TypeScriptSources`) and no string-enum `enum` wrappers.
  4. It has no zero-dependency JSON serializer for `exactSurface("world") as shape Hud` game HUDs.

### 1.3 Game HUD `postMessage` + hand-formatted `hud_json`
- All three Rust games (`plant-life`, `chronobounce`, `vector-swarm`) duplicate the same pattern:
  - Outbound: hand-formatted `write!(out, "{{\"coins\":{}...", ...)` + duplicated `write_json_str` (~200+ lines in `game/fixtures/plant-life/src/contract_hud.rs`) because game WASM binaries avoid `serde`/`serde_json` (`P9`).
  - Inbound: stringly-typed `postMessage("buy 3", "world")` + hand-written `split_whitespace()` command parsers (`contract_hud.rs:61-196`), with `contract/types/src/posts.rs:56-74` checking only that arg 0 is `string`.

## 2. Candidate Directions for Panel Brainstorm

1. **Upgrade & expose `contract rust` (`exact-plan::Value`, `write_json`, typed `Sources` trait, string-enum types):** Make generated Rust shapes usable by `panel-monitor`, `vim`, `caltrain`, `duo-lab`, and all three games with zero external crate deps (`P9`) and zero proc-macros.
2. **Typed `postMessage` for game surfaces** (e.g. allowing tagged `enum` / `record` payloads serialized to JSON on the wire, or keeping string commands with a generated parser).
3. **`app.ts` `else empty()` ergonomics & docs:** Remove redundant `else empty()` from hints/docs and evaluate whether `pure` / `app.ts` source declarations add real value without violating `LLP 1208` D1/E8.
