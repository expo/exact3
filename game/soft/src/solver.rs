//! Bit-exact deterministic XPBD solver with aerodynamic cloth drag, collisions, and sleep law.

use crate::cuts::{clamp_f32, safe_normalize, SoftKind, TetConstraint};
use crate::world::{
    compute_bounds, SoftBodyEntry, SoftBodyHeader, SoftBodyId, SoftBodySlab, SoftParticle, SoftPin,
    SoftSeed, SoftWorld, StaticBox, StaticSphere, WindState,
};
use exact_game_core::math::Vec3;
use exact_game_core::World;
use exact_game_math::sqrt;

/// Fixed substep count per simulation tick.
pub const SUBSTEPS: usize = 4;

/// Consecutive quiet ticks required before entering the sleeping state.
pub const QUIET_TICKS_TO_SLEEP: u16 = 30;

const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);

#[inline]
fn smooth_wave(x: f32) -> f32 {
    let scaled = clamp_f32(x, -1.0e6, 1.0e6);
    let whole = scaled as i64;
    let mut u = scaled - whole as f32;
    if u < 0.0 {
        u += 1.0;
    }
    let tri = if u < 0.5 { u * 2.0 } else { (1.0 - u) * 2.0 };
    let smooth = tri * tri * (3.0 - 2.0 * tri);
    smooth * 2.0 - 1.0
}

/// Deterministic wind velocity at `pos` on simulation `tick` using pure `f32` waves.
pub fn wind_at(wind: &WindState, pos: Vec3, tick: u64) -> Vec3 {
    let has_gust =
        wind.gust_ticks_left > 0 && wind.gust_total_ticks > 0 && wind.gust_strength > 0.0;
    if wind.base_strength <= 0.0 && !has_gust {
        return Vec3::ZERO;
    }
    let t1 = (tick % 240) as f32 / 240.0;
    let t2 = (tick % 107) as f32 / 107.0;
    let t3 = (tick % 67) as f32 / 67.0;

    let d0_raw = safe_normalize(wind.base_dir);
    let d0 = if d0_raw.dot(d0_raw) > 0.0 {
        d0_raw
    } else {
        Vec3::X
    };
    let up_ref = if d0.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let perp_a = safe_normalize(d0.cross(up_ref));
    let perp_b = d0.cross(perp_a);

    let main_mod = 1.0 + 0.32 * smooth_wave(t1 + pos.x * 0.23 + pos.z * 0.17);
    let flutter_a = 0.36 * smooth_wave(t2 + pos.y * 0.65 + pos.x * 0.45);
    let flutter_b = 0.24 * smooth_wave(t3 + pos.y * 0.90 - pos.z * 0.55);
    let mut vel =
        (d0 * main_mod + perp_a * flutter_a + perp_b * flutter_b) * wind.base_strength.max(0.0);

    if has_gust {
        let gd_raw = safe_normalize(wind.gust_dir);
        let gd = if gd_raw.dot(gd_raw) > 0.0 {
            gd_raw
        } else {
            Vec3::X
        };
        let g_up = if gd.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let g_perp = safe_normalize(gd.cross(g_up));

        let progress = 1.0 - (wind.gust_ticks_left as f32 / wind.gust_total_ticks as f32);
        let ramp =
            clamp_f32(progress * 6.0, 0.0, 1.0) * clamp_f32((1.0 - progress) * 2.5, 0.0, 1.0);
        let g_mod = 1.0 + 0.28 * smooth_wave(t2 * 1.5 + pos.x * 0.4 + pos.y * 0.5);
        vel += gd * (wind.gust_strength * ramp * g_mod);
        vel += g_perp
            * (wind.gust_strength * ramp * 0.32 * smooth_wave(t3 + pos.y * 0.8 + pos.z * 0.5));
    }
    vel
}

/// Conservative upper bound on wind speed derived from saved `WindState` alone.
#[inline]
pub fn wind_peak_speed(wind: &WindState) -> f32 {
    let base = wind.base_strength.max(0.0) * 1.45;
    let gust = if wind.gust_ticks_left > 0 && wind.gust_strength > 0.0 {
        wind.gust_strength * 1.35
    } else {
        0.0
    };
    base + gust
}

/// Steps all soft bodies in `world` by `dt` seconds (`4` deterministic XPBD substeps).
pub fn step(world: &mut World, dt: f32) {
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    let tick = world.tick().0;
    let needs_mut = {
        let Some(soft) = world.try_resource::<SoftWorld>() else {
            return;
        };
        #[cfg(debug_assertions)]
        let force_wake = soft.seed == SoftSeed::WakeAlways;
        #[cfg(not(debug_assertions))]
        let force_wake = false;

        let active = force_wake || soft.state.wind.gust_ticks_left > 0 || soft.any_awake();
        if !active {
            #[cfg(debug_assertions)]
            {
                let skipped = soft.state.bodies.len() as u64;
                let mut w = soft.work.get();
                w.sleeping_bodies_skipped += skipped;
                soft.work.set(w);
            }
        }
        active
    };
    if !needs_mut {
        return;
    }
    let mut soft = world.resource_mut::<SoftWorld>();
    step_world(&mut soft, tick, dt);
}

/// Steps a [`SoftWorld`] directly for `tick` and `dt` (used by `step` and unit tests).
pub fn step_world(soft: &mut SoftWorld, tick: u64, dt: f32) {
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }

    #[cfg(debug_assertions)]
    let seed = soft.seed;
    #[cfg(not(debug_assertions))]
    let seed = SoftSeed::None;

    let force_wake = seed == SoftSeed::WakeAlways;
    let skip_volume = seed == SoftSeed::ZeroVolumeConstraint;
    let skip_sleep_snap = seed == SoftSeed::SkipSleepSnap;

    let wind = soft.state.wind;
    let wind_peak = wind_peak_speed(&wind);
    let floor_y = soft.state.floor_y;

    let boxes: Vec<StaticBox> = soft.state.boxes.iter().copied().collect();
    let spheres: Vec<StaticSphere> = soft.state.spheres.iter().copied().collect();
    let entries: Vec<(SoftBodyId, SoftBodyEntry)> =
        soft.state.bodies.iter().map(|(id, e)| (*id, *e)).collect();

    let h = dt / (SUBSTEPS as f32);
    let inv_h2 = 1.0 / (h * h);

    let mut pins_buf = Vec::new();
    let mut parts_buf = Vec::new();
    let mut x_prev_buf = Vec::new();
    let mut aero_dv_buf = Vec::new();
    let mut lambda_d = Vec::new();
    let mut lambda_v = Vec::new();

    let mut awake_stepped = 0u64;
    let mut sleeping_skipped = 0u64;
    let mut dist_solves = 0u64;
    let mut vol_solves = 0u64;

    for &(_id, entry) in &entries {
        let header = soft.state.read_header(&entry);
        let pin_moved = if header.pin_count > 0 {
            has_moved_pin(soft, &entry, &header)
        } else {
            false
        };
        let wake_wind = header.aero_k > 0.0 && wind_peak > header.wind_wake_threshold;
        let should_step =
            !header.asleep || header.wake_requested || pin_moved || wake_wind || force_wake;

        if !should_step {
            sleeping_skipped += 1;
            continue;
        }

        awake_stepped += 1;
        let mut h_cur = soft.state.read_slab(&entry, &mut pins_buf, &mut parts_buf);
        let topo = soft.state.cuts[entry.cut_idx as usize].clone();
        let n_parts = parts_buf.len();

        for p in &mut parts_buf {
            p.prev_tick_pos = p.pos;
        }

        x_prev_buf.resize(n_parts, Vec3::ZERO);
        aero_dv_buf.resize(n_parts, Vec3::ZERO);
        lambda_d.resize(topo.edges.len(), 0.0);
        lambda_v.resize(topo.tets.len(), 0.0);

        let damp = (1.0 - h_cur.damping * h).max(0.0);
        let max_aero_dv = 35.0 * h;

        for _sub in 0..SUBSTEPS {
            lambda_d.fill(0.0);
            lambda_v.fill(0.0);

            for i in 0..n_parts {
                x_prev_buf[i] = parts_buf[i].pos;
                if parts_buf[i].inv_mass > 0.0 {
                    parts_buf[i].vel =
                        parts_buf[i].vel * damp + GRAVITY * (h_cur.gravity_scale * h);
                }
            }

            if h_cur.aero_k > 0.0 {
                aero_dv_buf.fill(Vec3::ZERO);
                let k_step = clamp_f32(h_cur.aero_k * h, 0.0, 0.9);
                match topo.kind {
                    SoftKind::Cloth => {
                        for tri in &topo.triangles {
                            let [i0, i1, i2] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
                            let w0 = parts_buf[i0].inv_mass;
                            let w1 = parts_buf[i1].inv_mass;
                            let w2 = parts_buf[i2].inv_mass;
                            if w0 + w1 + w2 <= 0.0 {
                                continue;
                            }
                            let p0 = x_prev_buf[i0];
                            let p1 = x_prev_buf[i1];
                            let p2 = x_prev_buf[i2];
                            let n_unnorm = (p1 - p0).cross(p2 - p0);
                            let n_len_sq = n_unnorm.dot(n_unnorm);
                            if n_len_sq < 1.0e-18 {
                                continue;
                            }
                            let n_len = sqrt(n_len_sq);
                            if n_len < 1.0e-9 {
                                continue;
                            }
                            let n = n_unnorm / n_len;
                            let center = (p0 + p1 + p2) * (1.0 / 3.0);
                            let v_tri = (parts_buf[i0].vel + parts_buf[i1].vel + parts_buf[i2].vel)
                                * (1.0 / 3.0);
                            let v_wind = wind_at(&wind, center, tick);
                            let v_rel = v_tri - v_wind;
                            let vn = n.dot(v_rel);
                            let dv_norm = n * (-k_step * vn);
                            let dv_tan = (v_rel - n * vn) * (-0.08 * k_step);
                            let dv = (dv_norm + dv_tan) * (1.0 / 3.0);
                            if w0 > 0.0 {
                                aero_dv_buf[i0] += dv;
                            }
                            if w1 > 0.0 {
                                aero_dv_buf[i1] += dv;
                            }
                            if w2 > 0.0 {
                                aero_dv_buf[i2] += dv;
                            }
                        }
                    }
                    SoftKind::Rope => {
                        for seg in &topo.rope_segments {
                            let [ia, ib] = [seg[0] as usize, seg[1] as usize];
                            let wa = parts_buf[ia].inv_mass;
                            let wb = parts_buf[ib].inv_mass;
                            if wa + wb <= 0.0 {
                                continue;
                            }
                            let diff = x_prev_buf[ib] - x_prev_buf[ia];
                            let len = sqrt(diff.dot(diff));
                            if len < 1.0e-9 {
                                continue;
                            }
                            let dir = diff / len;
                            let mid = (x_prev_buf[ia] + x_prev_buf[ib]) * 0.5;
                            let v_mid = (parts_buf[ia].vel + parts_buf[ib].vel) * 0.5;
                            let v_wind = wind_at(&wind, mid, tick);
                            let v_rel = v_mid - v_wind;
                            let v_perp = v_rel - dir * dir.dot(v_rel);
                            let dv = v_perp * (-0.5 * k_step) + (v_rel - v_perp) * (-0.1 * k_step);
                            if wa > 0.0 {
                                aero_dv_buf[ia] += dv;
                            }
                            if wb > 0.0 {
                                aero_dv_buf[ib] += dv;
                            }
                        }
                    }
                    SoftKind::Jelly => {}
                }

                for i in 0..n_parts {
                    if parts_buf[i].inv_mass <= 0.0 {
                        continue;
                    }
                    let dv = aero_dv_buf[i];
                    let mag_sq = dv.dot(dv);
                    if mag_sq > max_aero_dv * max_aero_dv {
                        let mag = sqrt(mag_sq);
                        if mag > 1.0e-12 {
                            parts_buf[i].vel += dv * (max_aero_dv / mag);
                        }
                    } else {
                        parts_buf[i].vel += dv;
                    }
                }
            }

            for p in &mut parts_buf {
                if p.inv_mass > 0.0 {
                    p.pos += p.vel * h;
                }
            }

            enforce_pins(&pins_buf, &mut parts_buf);

            for (ei, edge) in topo.edges.iter().enumerate() {
                let ia = edge.a as usize;
                let ib = edge.b as usize;
                let w_a = parts_buf[ia].inv_mass;
                let w_b = parts_buf[ib].inv_mass;
                let w_sum = w_a + w_b;
                if w_sum <= 0.0 {
                    continue;
                }
                let diff = parts_buf[ia].pos - parts_buf[ib].pos;
                let len_sq = diff.dot(diff);
                if len_sq < 1.0e-24 {
                    continue;
                }
                let len = sqrt(len_sq);
                if len < 1.0e-12 {
                    continue;
                }
                let c = len - edge.rest_len;
                let alpha = edge.compliance * inv_h2;
                let denom = w_sum + alpha;
                if denom < 1.0e-12 {
                    continue;
                }
                let dlambda = (-c - alpha * lambda_d[ei]) / denom;
                lambda_d[ei] += dlambda;
                let corr = diff * (dlambda / len);
                if w_a > 0.0 {
                    parts_buf[ia].pos += corr * w_a;
                }
                if w_b > 0.0 {
                    parts_buf[ib].pos -= corr * w_b;
                }
                dist_solves += 1;
            }

            if !skip_volume {
                for (ti, tet) in topo.tets.iter().enumerate() {
                    solve_tet(tet, ti, inv_h2, &mut lambda_v, &mut parts_buf);
                    vol_solves += 1;
                }
            }

            enforce_pins(&pins_buf, &mut parts_buf);

            resolve_collisions(
                &mut parts_buf,
                &x_prev_buf,
                floor_y,
                h_cur.particle_radius,
                h_cur.friction,
                &boxes,
                &spheres,
            );

            enforce_pins(&pins_buf, &mut parts_buf);

            for i in 0..n_parts {
                if parts_buf[i].inv_mass > 0.0 {
                    parts_buf[i].vel = (parts_buf[i].pos - x_prev_buf[i]) / h;
                } else {
                    parts_buf[i].vel = Vec3::ZERO;
                }
            }
        }

        let mut max_disp = 0.0f32;
        let mut max_vel_sq = 0.0f32;
        for p in &parts_buf {
            let dp = p.pos - p.prev_tick_pos;
            let d = sqrt(dp.dot(dp));
            if d > max_disp {
                max_disp = d;
            }
            let vsq = p.vel.dot(p.vel);
            if vsq > max_vel_sq {
                max_vel_sq = vsq;
            }
        }
        let max_vel_dt = sqrt(max_vel_sq) * dt;

        for pin in &mut pins_buf {
            pin.prev_anchor = pin.anchor;
        }

        let (bmin, bmax) = compute_bounds(&parts_buf, h_cur.particle_radius);
        h_cur.bounds_min = bmin;
        h_cur.bounds_max = bmax;
        h_cur.wake_requested = false;

        let quiet = !force_wake
            && !pin_moved
            && !wake_wind
            && max_disp <= h_cur.still_threshold
            && max_vel_dt <= h_cur.still_threshold * 5.0;

        if quiet {
            h_cur.quiet_ticks = h_cur.quiet_ticks.saturating_add(1);
            if h_cur.quiet_ticks >= QUIET_TICKS_TO_SLEEP {
                h_cur.asleep = true;
                for p in &mut parts_buf {
                    p.vel = Vec3::ZERO;
                    if !skip_sleep_snap {
                        p.prev_tick_pos = p.pos;
                    }
                }
            }
        } else {
            h_cur.quiet_ticks = 0;
            h_cur.asleep = false;
        }

        soft.state
            .write_slab(&entry, &h_cur, &pins_buf, &parts_buf, false);
    }

    if soft.state.wind.gust_ticks_left > 0 {
        soft.state.wind.gust_ticks_left -= 1;
    }
    soft.state.wind.tick = tick;

    #[cfg(debug_assertions)]
    {
        let mut w = soft.work.get();
        w.awake_bodies_stepped += awake_stepped;
        w.sleeping_bodies_skipped += sleeping_skipped;
        w.distance_solves += dist_solves;
        w.volume_solves += vol_solves;
        soft.work.set(w);
    }
    #[cfg(not(debug_assertions))]
    let _ = (awake_stepped, sleeping_skipped, dist_solves, vol_solves);
}

#[inline]
fn has_moved_pin(soft: &SoftWorld, entry: &SoftBodyEntry, header: &SoftBodyHeader) -> bool {
    let pin_count = usize::from(header.pin_count);
    let pin_rows = pin_count.div_ceil(4);
    let Some(page) = soft.state.slabs.read_page(entry.slab_start) else {
        return false;
    };
    let mut seen = 0usize;
    for r in 0..pin_rows.min(page.len().saturating_sub(1)) {
        if let SoftBodySlab::Pins(arr) = page[1 + r] {
            for p in arr {
                if seen < pin_count {
                    if p.active && p.anchor != p.prev_anchor {
                        return true;
                    }
                    seen += 1;
                }
            }
        }
    }
    false
}

#[inline]
fn enforce_pins(pins: &[SoftPin], particles: &mut [SoftParticle]) {
    for pin in pins {
        if pin.active {
            let idx = pin.particle_idx as usize;
            particles[idx].pos = pin.anchor;
            particles[idx].vel = Vec3::ZERO;
        }
    }
}

#[inline]
fn solve_tet(
    tet: &TetConstraint,
    ti: usize,
    inv_h2: f32,
    lambda_v: &mut [f32],
    particles: &mut [SoftParticle],
) {
    let [i0, i1, i2, i3] = [
        tet.indices[0] as usize,
        tet.indices[1] as usize,
        tet.indices[2] as usize,
        tet.indices[3] as usize,
    ];
    let w0 = particles[i0].inv_mass;
    let w1 = particles[i1].inv_mass;
    let w2 = particles[i2].inv_mass;
    let w3 = particles[i3].inv_mass;
    if w0 + w1 + w2 + w3 <= 0.0 {
        return;
    }

    let p0 = particles[i0].pos;
    let p1 = particles[i1].pos;
    let p2 = particles[i2].pos;
    let p3 = particles[i3].pos;

    let inv6 = 1.0 / 6.0;
    let g0 = (p3 - p1).cross(p2 - p1) * inv6;
    let g1 = (p2 - p0).cross(p3 - p0) * inv6;
    let g2 = (p3 - p0).cross(p1 - p0) * inv6;
    let g3 = (p1 - p0).cross(p2 - p0) * inv6;

    let w_sum = w0 * g0.dot(g0) + w1 * g1.dot(g1) + w2 * g2.dot(g2) + w3 * g3.dot(g3);
    let alpha_v = tet.compliance * inv_h2;
    let denom = w_sum + alpha_v;
    if denom < 1.0e-12 {
        return;
    }

    let vol = (p1 - p0).dot((p2 - p0).cross(p3 - p0)) * inv6;
    let c = vol - tet.rest_vol;
    let dlambda = (-c - alpha_v * lambda_v[ti]) / denom;
    lambda_v[ti] += dlambda;

    if w0 > 0.0 {
        particles[i0].pos += g0 * (w0 * dlambda);
    }
    if w1 > 0.0 {
        particles[i1].pos += g1 * (w1 * dlambda);
    }
    if w2 > 0.0 {
        particles[i2].pos += g2 * (w2 * dlambda);
    }
    if w3 > 0.0 {
        particles[i3].pos += g3 * (w3 * dlambda);
    }
}

#[inline]
fn apply_coulomb_friction(pos: &mut Vec3, x_prev: Vec3, normal: Vec3, pen: f32, friction: f32) {
    if friction <= 0.0 {
        return;
    }
    let disp = *pos - x_prev;
    let vn = disp.dot(normal);
    let disp_t = disp - normal * vn;
    let tan_len_sq = disp_t.dot(disp_t);
    if tan_len_sq <= 1.0e-18 {
        return;
    }
    let tan_len = sqrt(tan_len_sq);
    if tan_len <= 1.0e-9 {
        return;
    }
    let load = pen.max((-vn).max(0.0));
    let scale = (friction * load / tan_len).min(1.0);
    *pos -= disp_t * scale;
}

fn resolve_collisions(
    particles: &mut [SoftParticle],
    x_prev: &[Vec3],
    floor_y: f32,
    radius: f32,
    friction: f32,
    boxes: &[StaticBox],
    spheres: &[StaticSphere],
) {
    let r = radius;
    for i in 0..particles.len() {
        if particles[i].inv_mass <= 0.0 {
            continue;
        }
        let mut p = particles[i].pos;
        let xp = x_prev[i];

        if p.y < floor_y + r {
            let pen = floor_y + r - p.y;
            p.y = floor_y + r;
            apply_coulomb_friction(&mut p, xp, Vec3::Y, pen, friction);
        }

        for b in boxes {
            let clamped = Vec3::new(
                clamp_f32(p.x, b.min.x, b.max.x),
                clamp_f32(p.y, b.min.y, b.max.y),
                clamp_f32(p.z, b.min.z, b.max.z),
            );
            let delta = p - clamped;
            let dist_sq = delta.dot(delta);
            if dist_sq > 1.0e-12 {
                if dist_sq < r * r {
                    let dist = sqrt(dist_sq);
                    let n = delta / dist;
                    let pen = r - dist;
                    p = clamped + n * r;
                    apply_coulomb_friction(&mut p, xp, n, pen, friction);
                }
            } else {
                // Inside solid box core: push out via the closest face.
                let dx_lo = (p.x - b.min.x).abs();
                let dx_hi = (b.max.x - p.x).abs();
                let dy_lo = (p.y - b.min.y).abs();
                let dy_hi = (b.max.y - p.y).abs();
                let dz_lo = (p.z - b.min.z).abs();
                let dz_hi = (b.max.z - p.z).abs();

                let mut best = dy_hi;
                let mut normal = Vec3::Y;
                let mut target_coord = b.max.y + r;
                let mut axis = 1u8;

                if dy_lo < best {
                    best = dy_lo;
                    normal = -Vec3::Y;
                    target_coord = b.min.y - r;
                    axis = 1;
                }
                if dx_lo < best {
                    best = dx_lo;
                    normal = -Vec3::X;
                    target_coord = b.min.x - r;
                    axis = 0;
                }
                if dx_hi < best {
                    best = dx_hi;
                    normal = Vec3::X;
                    target_coord = b.max.x + r;
                    axis = 0;
                }
                if dz_lo < best {
                    best = dz_lo;
                    normal = -Vec3::Z;
                    target_coord = b.min.z - r;
                    axis = 2;
                }
                if dz_hi < best {
                    best = dz_hi;
                    normal = Vec3::Z;
                    target_coord = b.max.z + r;
                    axis = 2;
                }
                match axis {
                    0 => p.x = target_coord,
                    1 => p.y = target_coord,
                    _ => p.z = target_coord,
                }
                apply_coulomb_friction(&mut p, xp, normal, best + r, friction);
            }
        }

        for s in spheres {
            let sum_r = s.radius + r;
            let delta = p - s.center;
            let dist_sq = delta.dot(delta);
            if dist_sq < sum_r * sum_r {
                let (n, dist) = if dist_sq > 1.0e-12 {
                    let dist = sqrt(dist_sq);
                    (delta / dist, dist)
                } else {
                    (Vec3::Y, 0.0)
                };
                let pen = sum_r - dist;
                p = s.center + n * sum_r;
                apply_coulomb_friction(&mut p, xp, n, pen, friction);
            }
        }

        if p.y < floor_y + r {
            p.y = floor_y + r;
        }
        particles[i].pos = p;
    }
}
