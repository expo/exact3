# `exact-apple-tool prebuild simulator` always publishes a private catalogue because `kernel/tables/scale-measured.md` is an unkeyed Cargo input

**Status:** Closed
**Systems:** Apple simulator/device catalogue prebuild (`apple/tool/src/build/catalogue_inputs.rs`, `kernel/schema/build/scale.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Keyed `kernel/tables/schema.json` and `kernel/tables/scale-measured.md` for `exact-schema` in `apple/tool/src/build/catalogue_inputs.rs::declared_sources`, with regression test `exact_schema_declares_scale_measured_markdown_as_keyed_input`.
**Severity:** P1

### Summary
Running `exact-apple-tool prebuild simulator` completes cleanly with exit 0 after compiling all 50 archives, yet every subsequent `exact-apple-tool build simulator --app ...` immediately fails with exit 3 (`apple.environment`):
```
simulator catalogue for inputs <hash> was not published or has a stale stamp; run exact-apple-tool prebuild simulator
```

### Root cause
1. `kernel/schema/build/scale.rs:251-252` reads `kernel/tables/scale-measured.md` and emits `cargo:rerun-if-changed=../tables/scale-measured.md`.
2. `apple/tool/src/build/catalogue_inputs.rs:11-39` lists cross-package declared sources (`declared_sources(package)`), which includes `kernel/tables/schema.json` for `contract-lower`/`exact-scene`/`exact-scene-images`/`contract`, but omits `kernel/tables/scale-measured.md` (and has no entry for `exact-schema`).
3. As a result, `catalogue_inputs` marks every archive depending on `exact-schema` as having an unkeyed input (`Cargo read unkeyed input .../kernel/tables/scale-measured.md`), sets `private = true`, and publishes the catalogue under `<hash>.private-<timestamp>-<pid>/` with stamp `private` instead of `<hash>/` with stamp `<hash>`.
4. `catalogue::verify` then refuses to find `<hash>/stamp == <hash>`, making local `prebuild simulator` completely unusable for `build simulator`.

### Suggested fix
Add `"exact-schema" => &["kernel/tables/schema.json", "kernel/tables/scale-measured.md"]` (and include `"kernel/tables/scale-measured.md"` where `kernel/tables/schema.json` is listed if needed) in `apple/tool/src/build/catalogue_inputs.rs::declared_sources`, and add a unit test verifying `exact-schema`'s build-script inputs are all keyed.
