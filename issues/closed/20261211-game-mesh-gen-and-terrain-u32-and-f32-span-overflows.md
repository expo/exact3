# `game/mesh-gen` and `game/terrain`: Unchecked `u32` overflows panic in release and `f32` span overflow injects `Inf`/`NaN` vertices

**Status:** Closed
**Systems:** game (`game/mesh-gen/src/lib.rs`, `game/terrain/src/lib.rs`, `game/Cargo.toml`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added checked arithmetic and vertex/index budget validation to `MeshBuilder` (`push_quad`, `push_tri`, `add_arched_roof`, `add_tapered_cylinder`, `add_sagging_wire`, `add_foliage_cluster`, `finish`) and added `ProceduralTerrain::try_new` / `try_build_mesh` with finite span/step checks and checked `u32` indexing, with regression tests in `game/mesh-gen/tests/primitives.rs` and `game/terrain/tests/terrain.rs`.
**Severity:** P2
**Related:** LLP 1184 (boundaries, numeric narrowing)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Under `overflow-checks = true` in release (`game/Cargo.toml:89`):

1. **`MeshBuilder` panics instead of returning `Err` (`game/mesh-gen/src/lib.rs:54,63,353,432,534-564,607,724`, verified by running):** Methods such as `add_sagging_wire`, `add_tapered_cylinder`, and `add_arched_roof` perform unchecked `u32` arithmetic (`let stride = sides + 1;` at `:534`) and panic instead of recording a builder error for `finish() -> Result<Shape, String>` (unlike `add_shape` and `add_height_grid`).
2. **`ProceduralTerrain::build_mesh` overflows `f32` spans and `u32` indices (`game/terrain/src/lib.rs:177-260`, verified by reading):** `ProceduralTerrain::new(0, [-1e38, -1e38], [1e38, 1e38], 16, 16, ...)` or `seg_x = u32::MAX` passes constructor `assert!`s, then in `build_mesh` overflows `max_xz - min_xz` to `+inf` (emitting `NaN`/`Inf` GPU vertices) or overflows `iz * nx as u32 + ix` / truncates `nx as u32` to `0` (unlike sibling `Shape::try_heightfield_bounds` in `game/3d/src/arch/mod.rs:273-294`).

### Reachable trigger
1. `MeshBuilder::new().add_sagging_wire(Vec3::ZERO, Vec3::X, 0.1, 0.01, 2, u32::MAX, [255; 4])`
2. `ProceduralTerrain::new(0, [-1e38, -1e38], [1e38, 1e38], 16, 16, ...).build_mesh()` or `seg_x = u32::MAX`.

### Actual vs. expected
- **Actual:** `add_sagging_wire` panics at `game/mesh-gen/src/lib.rs:534:22` (`attempt to add with overflow`); `ProceduralTerrain::build_mesh` emits `NaN`/`Inf` vertices or overflows/truncates vertex indices.
- **Expected:** Validate segment counts and spans with checked arithmetic and finite-span bounds, surfacing errors through `Result` rather than panicking or emitting non-finite GPU vertices.
