# Rust app data for static publication

The publisher runs `exact-web-bake plan APP PACKAGE` and writes the compiled
plan's bytes to standard input. After acceptance the part writes its Wasm
digest as a JSON string on one line, then the specialised plan's bytes.
A refusal is one JSON line, with `id`, `detail` and optionally `source`, and
an unsuccessful exit. The publisher uses the returned plan after the part exits.

`exact-web-bake build APP` builds the Wasm selected for release and development
publication and exits without evaluating a plan. A publication mode without
selected Rust calls builds nothing. A caller that already knows its selection
can use `build APP PACKAGE SOURCE...`.
Both commands use the same content-keyed generated crate and preserve the
modification times of unchanged inputs so Cargo can reuse the build.

The evaluator checks one plan Value per reply against the selected source's
type. Argument and reply encodings are bounded at 16 MiB. A development
evaluator with `EXACT_WEB_BAKE_TRACE=1` records work counts, timings and tuple
sizes on standard error. The publisher treats standard output as the
operation's result.

A release installs the `web-bake` and `managed-rust` parts when the app
selects a Rust source for publication. The evaluator calls their compiler
and links their prebuilt `wasm32-unknown-unknown` plan libraries. The app’s
Cargo manifests must resolve its own package metadata. The generated crate
has no registry dependencies. Cargo reuses it under `.exact/web-bake` in
the app or the caller’s `CARGO_TARGET_DIR`.
