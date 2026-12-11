# Toolchain, CLI, and MCP hygiene defects: ELF multi-`PT_DYNAMIC` overwrite, unbounded reads, non-atomic writes, panic slicing, and MCP init ordering

**Status:** Closed
**Systems:** Toolchain, CLI, and MCP agent server (`toolchain/src/payload.rs`, `toolchain/src/local.rs`, `toolchain/src/lib.rs`, `toolchain/src/catalog.rs`, `cli/src/ops/fmt.rs`, `cli/src/ops/fix.rs`, `cli/src/ops/check.rs`, `agent/mcp/src/lib.rs`, `agent/mcp/src/dev_preflight.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rejected multiple `PT_DYNAMIC` program headers in `parse_elf64_segments`, enforced `ENROLLMENT_APP_LIMIT` in `read_app_at`, wrote `{hash}.tar.gz` and `exact fmt` outputs atomically via temp file + sync + rename, sliced catalog commit/hash prefixes safely by `chars().take(12)`, bounded `stdin` reads in `exact fix` and `exact check` at 16 MiB, prevented `notifications/initialized` from initializing MCP sessions without `initialize`, and replaced `as usize` with `usize::try_from` in `dev_preflight`; added regression tests across `toolchain`, `cli`, and `agent/mcp`.
**Severity:** P2
**Related:** LLP 1184 (Trust boundaries, Parser differential, Unbounded reads, Non-atomic writes, Unicode slicing, Protocol state machine)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Six confirmed hygiene and edge-case defects across `toolchain/`, `cli/`, and `agent/mcp/`:
1. **`toolchain/src/payload.rs:391-396`:** `parse_elf64_segments` overwrites `dynamic` when multiple `PT_DYNAMIC` program headers are present, so an ELF64 with forbidden `DT_RPATH`/`DT_NEEDED` in header 0 and an empty `DT_NULL` in header 1 passes `verify_android_so` / `verify_linux_elf_host` while `ld.so`/bionic loads header 0.
2. **`toolchain/src/local.rs:278-288` and `toolchain/src/lib.rs:190`:** `read_app_at` lacks the `ENROLLMENT_APP_LIMIT` (1 MiB) cap enforced by `read_enrollment_app`, and `pack_component_inner` writes `{hash}.tar.gz` non-atomically via `fs::write`.
3. **`toolchain/src/catalog.rs:94, 96`:** `VerifiedCatalog::text()` slices `&row.commit[..12]` and `&row.core_sha256[..12]`, panicking if a deserialized catalog has shorter or non-ASCII fields.
4. **`cli/src/ops/fmt.rs:86-93`:** Writes formatted source files non-atomically via `std::fs::write`, risking truncated source files on crash or `ENOSPC` (unlike `cli/src/ops/fix/replace.rs`).
5. **`cli/src/ops/fix.rs:114-119` and `cli/src/ops/check.rs:89-90`:** Read `stdin` via unbounded `read_to_end`/`read_to_string` with no size cap.
6. **`agent/mcp/src/lib.rs:582-588` and `agent/mcp/src/dev_preflight.rs:228-233, 365-376, 612-625`:** `notifications/initialized` sets `self.initialized = true` without requiring a prior `initialize` handshake, and `n.as_u64()? as usize` truncates on 32-bit targets.

### Reachable trigger
1. Verify an ELF64 binary carrying two `PT_DYNAMIC` headers (forbidden entries in header 0, `DT_NULL` in header 1) through `verify_android_so` or `verify_linux_elf_host`.
2. Pass an oversized file to `read_app_at`, interrupt `pack_component_inner` or `exact fmt`, or format a deserialized `VerifiedCatalog` with a short/non-ASCII `commit` or `core_sha256`.
3. Pipe an oversized stream to `exact fix` / `exact check` over `stdin`.
4. Send `notifications/initialized` to the MCP server before sending `initialize`.

### Actual vs. expected
- **Actual:** Multi-`PT_DYNAMIC` ELF64 bypasses verification; `read_app_at` and CLI `stdin` reads are unbounded; `{hash}.tar.gz` and `exact fmt` write non-atomically; `VerifiedCatalog::text()` panics on short/non-ASCII hashes; MCP marks the session initialized without an `initialize` request (and `dev_preflight` truncates `u64` to `usize` on 32-bit).
- **Expected:** Reject multiple `PT_DYNAMIC` headers (or inspect header 0 consistently with `ld.so`/bionic), enforce `ENROLLMENT_APP_LIMIT` and `stdin` read caps, write archives and formatted files atomically via temp-file + rename, slice catalog fields safely by char/length, require `initialize` before `notifications/initialized`, and use `usize::try_from` in `dev_preflight`.
