//! Opt-in GPU effects for [`crate::Solids`]: GPU growth tracks, procedural wind
//! sway, animated surface FX, dithered opacity & distance range fading,
//! world-space grid, clearcoat, Fresnel rim, linear fog, and dusk horizon glow.

use exact_game_core::data::{find, Replaced};
use exact_game_core::{components, Owner, Tick};
use exact_game_render_core::{Changes, PayloadId, Records, Registrar};

/// World atmosphere parameters evaluated in the GPU shader when
/// [`crate::Solids::effects`] is enabled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atmosphere {
    /// Wind direction `(x, z)`, tip-sway strength in metres, and wave speed (rad/s).
    pub wind: [f32; 4],
    /// Warm sunrise/dusk horizon glow linear luminance (cd/m²).
    pub dusk_colour: [f32; 3],
    /// Horizon glow strength (`0.0` disables).
    pub dusk_strength: f32,
    /// Optional linear fog `(start_m, end_m, max_opacity)`; disabled when `end <= start`.
    pub linear_fog: [f32; 3],
    /// Simulation tick rate in Hz used to turn displayed ticks into seconds (default `60.0`).
    pub tick_hz: f32,
    /// Global Fresnel rim highlight linear luminance (cd/m²).
    pub rim_colour: [f32; 3],
    /// Global Fresnel rim strength (`0.0` disables global rim).
    pub rim_strength: f32,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Self {
            wind: [0.85, 0.52, 0.0, 2.2],
            dusk_colour: [14_000.0, 4_200.0, 1_400.0],
            dusk_strength: 0.0,
            linear_fog: [0.0, 0.0, 0.0],
            tick_hz: 60.0,
            rim_colour: [5_000.0, 4_600.0, 3_800.0],
            rim_strength: 0.0,
        }
    }
}

/// GPU-animated procedural surface effect (zero per-tick CPU cost).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceEffect {
    #[default]
    None = 0,
    /// Continuous iridescent HSV colour cycle + soft emissive sheen.
    Rainbow = 1,
    /// Warm metallic sheen with sweeping golden glint.
    Gold = 2,
    /// Crackling electric cyan-white arcs.
    Shocked = 3,
}

/// GPU-evaluated smooth scale ramp evaluated from the renderer's displayed tick
/// and presentation phase — zero CPU scope wakes during growth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrowTrack {
    pub start_tick: u64,
    pub duration_ticks: u32,
    pub from_scale: f32,
    pub to_scale: f32,
}

impl GrowTrack {
    pub const fn new(start_tick: u64, duration_ticks: u32, from_scale: f32, to_scale: f32) -> Self {
        Self {
            start_tick,
            duration_ticks,
            from_scale,
            to_scale,
        }
    }

    pub const fn end_tick(self) -> Tick {
        Tick(self.start_tick.saturating_add(self.duration_ticks as u64))
    }
}

components! {
    looks: [Atmosphere],
}
pub use self::list as effects_list;

const WGSL: &str = crate::text::shader!("effects.wgsl");

#[derive(Default)]
pub(crate) struct Effects {
    atmo: Option<PayloadId>,
    held: Option<(Owner, Atmosphere)>,
    deadline: Option<Tick>,
    translucency: bool,
    no_dither_discard: bool,
}

const TRANSLUCENCY_WGSL: &str = r#"
fn fx_translucency(
    n: vec3f,
    v: vec3f,
    base: vec3f,
    metallic: f32,
    sun: f32,
    translucency: f32,
) -> vec3f {
    if (translucency <= 0.001 || metallic >= 0.99) {
        return vec3f(0.0);
    }
    let l = lit_payloads[LIT_LIGHTS].v;
    let sun_dir = l[0].xyz;
    let sun_lux = l[1].rgb * l[0].w;
    let tint = base * mix(vec3f(1.0), min(base * 2.4, vec3f(1.35)), 0.45);
    let back_ndotl = clamp(dot(-n, sun_dir) * 0.65 + 0.35, 0.0, 1.0);
    let h_back = normalize(sun_dir + n * 0.35);
    let forward = pow(clamp(dot(v, -h_back), 0.0, 1.0), 4.0);
    let shadow_mix = mix(0.24, 1.0, sun);
    let direct = (back_ndotl * 0.55 + forward * 0.85) * shadow_mix * (sun_lux / LIT_PI);
    let indirect = lit_hemisphere(-n.y) * l[4].w * 0.28;
    return (1.0 - metallic) * translucency * tint * (direct + indirect);
}
"#;

impl Effects {
    pub(crate) fn enable_translucency(&mut self) {
        self.translucency = true;
    }

    pub(crate) fn set_dither_discard(&mut self, enabled: bool) {
        self.no_dither_discard = !enabled;
    }

    pub(crate) fn register(
        &mut self,
        r: &mut Registrar<'_>,
        light: &mut Option<PayloadId>,
        initial_light: &[u8; 128],
    ) {
        r.look::<Atmosphere>();
        r.displayed_tick();
        r.deadline();
        if light.is_none() {
            *light = Some(r.payload_record(initial_light));
        }
        let atmo = r.payload_record(&encode(&Atmosphere::default()));
        r.shader_part(12, &[1, atmo.index()]);
        if self.translucency {
            r.shader_part(15, &[1]);
        }
        if self.no_dither_discard {
            r.shader_part(16, &[1]);
        }
        self.atmo = Some(atmo);
    }

    pub(crate) fn text(&self, has_models: bool, text: &mut String) {
        let index = self.atmo.expect("effects registered").index();
        let header = format!("\nconst LIT_ATMO: u32 = {index}u;\n");
        text.push_str(&header);
        text.push_str(WGSL);

        // Hook lit_vertex (Solid): GPU wind sway.
        let lit_v = "out.world = exact_world(pose, at);\nout.position = exact_clip(out.world);";
        let solid_v = "out.world = fx_solid_world(pose, at, record.payload);\nout.position = exact_clip(out.world);";
        let at = find(text, lit_v).expect("lit_vertex world line");
        text.replace_range(at..at + lit_v.len(), solid_v);

        // Hook model_vertex (ModelLook): GPU grow track, wind sway, distance culling.
        if has_models {
            if let Some(m_at) = find(text, lit_v) {
                let model_v = "let fx_over = select(0u, record.payload, (record.word1 & 0x80000000u) != 0u);\nout.world = fx_model_world(pose, at, fx_over);\nout.position = select(exact_clip(out.world), vec4f(0.0, 0.0, 0.0, 1.0), fx_model_culled(pose, fx_over));";
                text.replace_range(m_at..m_at + lit_v.len(), model_v);
            }
        }

        // Hook lit_shade: dithered opacity, grid, animated surface FX, clearcoat, rim, linear fog.
        let over_expr = if has_models { "in.over" } else { "0u" };
        let base_anchor = if has_models {
            "let base = m[0].rgb * in.colour.rgb * model_picture(in).rgb;"
        } else {
            "let base = m[0].rgb * in.colour.rgb;"
        };
        let base_var = if has_models {
            "var base = m[0].rgb * in.colour.rgb * model_picture(in).rgb;"
        } else {
            "var base = m[0].rgb * in.colour.rgb;"
        };
        *text = text
            .replaced(base_anchor, base_var)
            .replaced("let metallic = m[1].w;", "var metallic = m[1].w;");
        let rough_line = "let rough = clamp(m[2].x, 0.045, 1.0);";
        let rough_idx = find(text, rough_line).expect("lit_shade rough line");
        let dither_line = if self.no_dither_discard {
            String::new()
        } else {
            format!(
                "if (fx_dither_discard(in.position.xy, in.world, m, {over_expr})) {{ discard; }}\n"
            )
        };
        let after_base = format!(
            "{dither_line}let fx_s = fx_eval_surface(in.world, m, base, m[1].rgb, metallic, clamp(m[2].x, 0.045, 1.0), {over_expr});\nbase = fx_s.base;\nmetallic = fx_s.metallic;\nlet rough = clamp(fx_s.roughness, 0.045, 1.0);"
        );
        text.replace_range(rough_idx..rough_idx + rough_line.len(), &after_base);

        *text = text
            .replaced(
                "c = mix(c, l[5].rgb, 1.0 - exp(-optical));",
                if self.translucency {
                    "c += (fx_s.emissive - m[1].rgb) + fx_clearcoat_and_rim(n, v, nv, sun, fx_s.clearcoat, fx_s.rim) + fx_translucency(n, v, base, metallic, sun, fx_s.translucency);\nc = mix(c, l[5].rgb, fx_fog_factor(optical, far));"
                } else {
                    "c += (fx_s.emissive - m[1].rgb) + fx_clearcoat_and_rim(n, v, nv, sun, fx_s.clearcoat, fx_s.rim);\nc = mix(c, l[5].rgb, fx_fog_factor(optical, far));"
                },
            )
            .replaced(
                "var c = lit_sky(d);",
                "var c = lit_sky(d) + fx_sky_dusk(d);",
            );
        if self.translucency {
            text.push_str(TRANSLUCENCY_WGSL);
            *text = text
                .replaced("rim: f32,\n}", "rim: f32,\ntranslucency: f32,\n}")
                .replaced("s.rim = m[7].w;", "s.rim = m[7].w;\ns.translucency = 0.0;")
                .replaced(
                    "if ((flags & 512u) != 0u) {\ns.rim = o[3].z;\n}",
                    "if ((flags & 512u) != 0u) {\ns.rim = o[3].z;\n}\nif ((flags & 1024u) != 0u && (o[2].w < 0.0 || m[2].w == o[2].w)) {\ns.translucency = o[6].w;\n}",
                );
        }
    }

    pub(crate) fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        if out.view().is_some() {
            return;
        }
        let mut changed = false;
        for (owner, value) in changes.of::<Atmosphere>() {
            match value {
                Some(atmo) => {
                    self.held = Some((owner.clone(), *atmo));
                    changed = true;
                }
                None if self.held.as_ref().is_some_and(|(o, _)| o == owner) => {
                    self.held = None;
                    changed = true;
                }
                None => {}
            }
        }
        if changed {
            if let Some(id) = self.atmo {
                let atmo = self
                    .held
                    .as_ref()
                    .map_or_else(Atmosphere::default, |(_, a)| *a);
                out.update_payload(id, &encode(&atmo));
            }
        }
        for (_, look) in changes.of::<crate::ModelLook>() {
            if let Some(end) = look.and_then(|l| l.grow_end()) {
                self.note_grow_deadline(end);
            }
        }
    }

    pub(crate) fn note_grow_deadline(&mut self, end: Tick) {
        self.deadline = Some(match self.deadline {
            Some(cur) if cur.0 >= end.0 => cur,
            _ => end,
        });
    }

    pub(crate) fn until(&self) -> Option<Tick> {
        let wind_active = self.held.as_ref().is_some_and(|(_, a)| a.wind[2] > 0.0);
        if wind_active {
            Some(Tick(u64::MAX))
        } else {
            self.deadline
        }
    }
}

fn encode(a: &Atmosphere) -> [u8; 128] {
    let mut slots = [0.0f32; 32];
    slots[0..4].copy_from_slice(&a.wind);
    slots[4..7].copy_from_slice(&a.dusk_colour);
    slots[7] = a.dusk_strength;
    slots[8..11].copy_from_slice(&a.linear_fog);
    slots[11] = a.tick_hz.max(1.0);
    slots[12..15].copy_from_slice(&a.rim_colour);
    slots[15] = a.rim_strength;
    let mut out = [0u8; 128];
    for (at, float) in slots.iter().enumerate() {
        out[at * 4..at * 4 + 4].copy_from_slice(&float.to_le_bytes());
    }
    out
}
