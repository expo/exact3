# `game/{physics,sky,2d,3d,id-pass}`: 2D/3D physics validation & sleep-counter drift and `NaN`/`Inf` admission into GPU payloads and rasterizer

**Status:** Closed
**Systems:** game (`game/physics/2d/src/body.rs`, `game/physics/2d/src/solver.rs`, `game/physics/2d/src/geometry.rs`, `game/sky/src/sky.rs`, `game/3d/src/particles.rs`, `game/2d/src/hud.rs`, `game/id-pass/src/geometry.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added 3D parity checks for `RigidBody2D::reserved` and `Velocity2D::flags`, capped 2D `quiet_ticks` at `c.quiet_ticks as u16`, enforced finiteness and overflow checks on 2D `Shape::Box` and polygons, validated finiteness across `StormSky`, `Emitter3D`, and `ScreenHud` look fields, and guarded `id-pass` rasterization against non-finite screen coordinates and `NaN` triangle area, with regression tests in each crate.
**Severity:** P2
**Related:** LLP 1184 (cross-crate parity, NaN/Inf boundaries, trust boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Five related validation and 2D/3D parity gaps admit invalid saved flags, drift deterministic state, or inject `NaN`/`Inf` into GPU payloads and rasterization:

1. **2D `Body::read` skips reserved/flag checks (`game/physics/2d/src/body.rs:61-66` vs `3d/src/body.rs:68-71`):** Omits `rigid.reserved == [0; 2] && saved.flags & !FLAG_ASLEEP == 0` validation enforced in 3D.
2. **2D solver uncapped `quiet_ticks` (`game/physics/2d/src/solver.rs:982` vs `3d/src/solver.rs:982-987`):** Omits `.min(c.quiet_ticks as u16)`, causing needless `Velocity2D` row writes every tick and saved-state hash drift on quiet bodies in awake islands.
3. **2D `Shape::Box` / polygon finiteness & overflow (`game/physics/2d/src/geometry.rs:153-155,175-187`):** `Shape::Box` omits `check_finite` (unlike 3D `check_vec3(half)?`), and large finite coordinates (`half = (2e38, 2e38)` or extreme `Shapes2D` vertices) overflow `edge`/`mean` to `Inf`/`NaN` so `f32::INFINITY.min(NaN)` leaves `inner_radius = f32::INFINITY`.
4. **GPU payload `NaN`/`Inf` admission (`game/sky/src/sky.rs:95-111` vs `vortex.rs:55-81`, `game/3d/src/particles.rs:318-324`, `game/2d/src/hud.rs:480-581` vs `text.rs:538`/`numbers.rs:84`):** Fail to validate finiteness (and positive text size) of `StormSky` color/wind/sun vectors, `Emitter3D` kinematics/colors/sizes, and `ScreenHud` look fields, passing `NaN`/`Inf` straight into HDR GPU payloads and `LookReport` bounds.
5. **`id-pass` `NaN` area fallthrough (`game/id-pass/src/geometry.rs:640-676`, specifically `:648`):** `if area.abs() < 1e-12 { continue; }` allows `area = NaN` (from finite vertices with tiny clip `w` such as `1e-38` overflowing `inv_w` to `Inf`) to fall through and execute an `O(width * height)` full-screen pixel scan per overflowed triangle.

### Reachable trigger
Load a 2D physics body with non-zero reserved/flag bits or extreme box extents; run a quiet 2D body inside an awake island; pass `NaN`/`Inf` fields to `StormSky`, `Emitter3D`, or `ScreenHud`; rasterize a triangle with clip `w = 1e-38` in `game/id-pass`.

### Actual vs. expected
- **Actual:** Invalid 2D saved flags load without error, 2D `quiet_ticks` drifts relative to 3D, `NaN`/`Inf` enters HDR GPU buffers and `LookReport`, and `NaN` triangle area triggers full-screen raster scans.
- **Expected:** Enforce 3D validation and `quiet_ticks` parity in 2D physics, check finiteness and overflow in `Shape::Box`/polygons/`StormSky`/`Emitter3D`/`ScreenHud`, and guard `!(area.is_finite() && area.abs() >= 1e-12)` in `id-pass`.
