# The Apple Core session fails to compile in standard-library product builds

**Status:** Open  
**Systems:** Apple Core product compilation and window bridge  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1184  
**Lenses:** Feature-flag and link-unit seams · Copy-paste drift · Cross-boundary lifetime and FFI handles  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by type-checking the routed Core product for the iOS simulator target.

The development Apple Core recipe selects `exact_core_product` with the standard library. A check for `aarch64-apple-ios-sim` using the generated route fixture's links produced five errors before the archive could be linked. The minimal no-standard-library Hello configuration omits the failing module. [Product selection](../apple/tool/src/build/core_product.rs) · [Route fixture generation](../engine/core-engine/build.rs)

Two `E0428` errors are duplicate definitions of `engine_in_app` and `engine_styled_in_app` at lines 69/121 and 86/138. The intent bridge at line 130 calls a missing `pop_window_intent` method (`E0599`). Both C constructors use `?` inside functions returning raw pointers at lines 311 and 369 (`E0277`). [Selected constructors](../apple/src/core_product.rs) · [C window bridge](../apple/src/window.rs)

From the repository root, this checks the affected configuration without launching a simulator.

```sh
cargo test --locked -p exact-core-engine --lib --no-run
links=$(ls -t "$PWD"/target/debug/build/exact-core-engine-*/out/route.links.rs | head -n 1)
EXACT_CORE_LINKS="$links" cargo check --locked --offline --lib -p exact-apple-session \
  --target aarch64-apple-ios-sim \
  --config 'target.aarch64-apple-ios-sim.rustflags=["--cfg","exact_core_product"]'
```

Keep one definition per constructor, propagate setup errors through the session's fallible construction path, and give the C bridge a one-at-a-time intent operation that preserves the remaining queue. Check a routed, standard-library product alongside the minimal Hello configuration.
