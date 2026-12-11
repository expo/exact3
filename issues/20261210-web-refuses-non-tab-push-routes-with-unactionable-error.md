# `--static-web build` refuses non-tab push routes with an unactionable message

**Status:** Open
**Systems:** Static web emitter (`web/src/routes.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P2

### Summary
Discovered in Round 3 (`r3-02-virtual-directory.md`):
A single-root push/pop route tree (`directory "/":` + pushed `detail`) fails `--static-web build` with `web.static-required` ("Routed state needs visit-owned history and retirement lowering" / "Keep this route awaited until the emitted movement and cancellation comparison passes"), whereas adding the single keyword `tab` (`tab directory "/":`) makes the identical app build cleanly.

### Expected behavior
Either admit single-root push stacks in `--static-web build` or have the refusal explicitly state the supported form (`tab` root).
