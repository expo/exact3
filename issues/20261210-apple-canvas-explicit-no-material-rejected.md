# Apple rejects a Canvas app when its parent explicitly clears the material

**Open · P2 · Apple build**

Reviewed at `c8fd61b7eb`. LLP 1184 covers explicit defaults and feature-link selection.

**Verification** Ran the Apple resident preflight with the repository’s registered rectangle drawer on Linux.

Start with a column containing `canvas surface=rectangle(36, "#d02020") width=100 height=32` and the data crate from the resident Canvas fixture. Preflight admits the app. Add only `backgroundMaterial="none"` to the column and preflight returns `plans combining Canvas and native glass/materials are not yet supported on Apple`. Substituting the active `"glass"` material produces the same refusal. Explicitly clearing the material should preserve the original app’s admission.

The capability check sees the property ID without inspecting its constant value. The scene publisher already treats `"none"` as an absent material. Standalone selection and resident preflight both consult the capability check before accepting Canvas. Recognize statically inactive bindings and retain conservative selection for dynamic bindings that can produce a material. [Capability check](../engine/core-link/src/lib.rs#L405) · [Scene interpretation](../engine/core-engine/src/carried.rs#L155) · [Resident preflight](../apple/tool/src/build/resident.rs#L257) · [Standalone selection](../apple/tool/src/build.rs#L544)
