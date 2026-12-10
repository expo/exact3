# TypeScript build staging copies unrelated assets and can refuse an unimported file

**Open · P2 · TypeScript build**

Reviewed at `c8fd61b7eb`. LLP 1184 covers wrong scope and allocation.

**Verification** Ran the snapshot stage used by the build entry point.

Build an app with a self-contained `app.ts` and an unreferenced `archive/recording.bin` of 16 MiB. The build snapshot contained a second 16,777,216-byte copy. Add an unimported `archive/unfinished.ts` containing `export const unfinished =` and a `//# sourceMappingURL=unused.map` line. The development snapshot then refused with `contract-ts-bundle` and `cannot identify source map comments in invalid module syntax`, even with type checking skipped.

Staging recursively reads the app and dependency directories before resolving the entry’s module graph. Recognized source files go through source-map handling and other files are copied verbatim. Stage the inputs needed for resolution and the reachable modules. Cover an unimported asset and an unfinished source beside a valid entry, while retaining checks on imported sources. [Build order](../js/ts-build/src/lib.rs#L227) · [Recursive copy](../js/ts-build/src/snapshot.rs#L59) · [Source-map handling](../js/ts-build/src/snapshot.rs#L106)
