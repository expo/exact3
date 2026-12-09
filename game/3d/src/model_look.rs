//! Per-instance model look ([`ModelLook`]) and inline GPU effect parameters.

use crate::producer::encode_mod::bytes;
use crate::Solid;
use exact_game_asset::Model;

/// A rigid asset at its owner's pose. An override names one material index;
/// it allocates one payload shared by all of this instance's parts. Until the
/// model's group has arrived its stand-in is drawn, a solid of the producer's
/// (under 256 shapes and 65,536 models), or with none the placeholder.
/// Compact inline GPU effect parameters for [`ModelLook`] (24 bytes total).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ModelFx {
    /// Bitmask: 1=grow, 2=sway, 4=fx, 8=opacity, 16=clearcoat, 32=rim, 64=distance, 128=all_materials, 256=no_cast_shadows, 512=translucency.
    flags: u16,
    /// `SurfaceEffect` discriminant (`0..=3`).
    fx_mode: u8,
    /// Fixed-point 0..=255 opacity (255 = 1.0).
    opacity_u8: u8,
    clearcoat_u8: u8,
    rim_u8: u8,
    fx_strength_u8: u8,
    /// Fixed-point 0..=255 foliage translucency (255 = 1.0).
    translucency_u8: u8,
    /// Wind sway amplitude in 1/1000ths.
    sway_u16: u16,
    /// Distance range in 0.1 m steps (`0` disables).
    dist_min_u16: u16,
    dist_max_u16: u16,
    /// Grow scale ramp endpoints in 1/1000ths (`0..=65.535`).
    grow_from_u16: u16,
    grow_to_u16: u16,
    grow_dur: u32,
    grow_start: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelLook {
    pub model: Model,
    pub material: u32,
    pub base: Option<[f32; 4]>,
    pub emissive: Option<[f32; 3]>,
    pub metallic: Option<f32>,
    pub roughness: Option<f32>,
    pub stand_in: Option<Solid>,
    pub(crate) fx: ModelFx,
}

impl ModelLook {
    pub fn of(model: Model) -> Self {
        Self {
            model,
            material: 0,
            base: None,
            emissive: None,
            metallic: None,
            roughness: None,
            stand_in: None,
            fx: ModelFx::default(),
        }
    }
    pub fn material(mut self, index: u32) -> Self {
        self.material = index;
        self
    }
    pub fn base(mut self, colour: [f32; 4]) -> Self {
        self.base = Some(colour);
        self
    }
    pub fn emissive(mut self, colour: [f32; 3]) -> Self {
        self.emissive = Some(colour);
        self
    }
    pub fn metallic(mut self, metallic: f32) -> Self {
        self.metallic = Some(metallic);
        self
    }
    pub fn roughness(mut self, roughness: f32) -> Self {
        self.roughness = Some(roughness);
        self
    }
    pub fn stand_in(mut self, solid: Solid) -> Self {
        self.stand_in = Some(solid);
        self
    }
    /// GPU-evaluated smooth growth scale track (requires [`crate::Solids::effects`]).
    pub fn grow(mut self, track: crate::GrowTrack) -> Self {
        self.fx.flags |= 1;
        self.fx.grow_start = track.start_tick;
        self.fx.grow_dur = track.duration_ticks;
        self.fx.grow_from_u16 = (track.from_scale.clamp(0.0, 65.0) * 1000.0) as u16;
        self.fx.grow_to_u16 = (track.to_scale.clamp(0.0, 65.0) * 1000.0) as u16;
        self
    }
    /// GPU procedural wind sway amplitude in metres per metre^1.5 (requires [`crate::Solids::effects`]).
    pub fn sway(mut self, amplitude: f32) -> Self {
        self.fx.flags |= 2;
        self.fx.sway_u16 = (amplitude.clamp(0.0, 65.0) * 1000.0) as u16;
        self
    }
    /// GPU-animated surface effect across all materials of this model (requires [`crate::Solids::effects`]).
    pub fn surface_fx(mut self, effect: crate::SurfaceEffect, strength: f32) -> Self {
        self.fx.flags |= 4 | 128;
        self.fx.fx_mode = effect as u8;
        self.fx.fx_strength_u8 = (strength.clamp(0.0, 2.0) * 127.5) as u8;
        self
    }
    /// Dithered screen-door opacity in `0..=1` (requires [`crate::Solids::effects`]).
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.fx.flags |= 8;
        self.fx.opacity_u8 = (opacity.clamp(0.0, 1.0) * 255.0) as u8;
        self
    }
    pub fn clearcoat(mut self, clearcoat: f32) -> Self {
        self.fx.flags |= 16;
        self.fx.clearcoat_u8 = (clearcoat.clamp(0.0, 1.0) * 255.0) as u8;
        self
    }
    pub fn rim(mut self, rim: f32) -> Self {
        self.fx.flags |= 32;
        self.fx.rim_u8 = (rim.clamp(0.0, 2.0) * 127.5) as u8;
        self
    }
    /// GPU distance fade/cull range `(min_m, max_m)`; `0.0` disables either bound (requires [`crate::Solids::effects`]).
    pub fn distance_range(mut self, min: f32, max: f32) -> Self {
        self.fx.flags |= 64;
        self.fx.dist_min_u16 = (min.clamp(0.0, 6553.0) * 10.0) as u16;
        self.fx.dist_max_u16 = (max.clamp(0.0, 6553.0) * 10.0) as u16;
        self
    }
    /// Foliage subsurface translucency in `0..=1` (requires [`crate::Solids::translucency`]).
    pub fn translucency(mut self, amount: f32) -> Self {
        let amount = if amount.is_finite() {
            amount.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.fx.flags |= 512;
        self.fx.translucency_u8 = (amount * 255.0) as u8;
        self
    }
    /// Applies material overrides to every material of this model rather than one index.
    pub fn all_materials(mut self) -> Self {
        self.fx.flags |= 128;
        self
    }
    /// Sets whether this model (and any unready stand-in) casts directional sun
    /// shadows (default `true`, LLP 1183.007 L3).
    pub fn cast_shadows(mut self, cast: bool) -> Self {
        if cast {
            self.fx.flags &= !256;
        } else {
            self.fx.flags |= 256;
        }
        self
    }
    pub(crate) fn casts_shadows(&self) -> bool {
        self.fx.flags & 256 == 0
    }

    pub(crate) fn grow_end(&self) -> Option<exact_game_core::Tick> {
        (self.fx.flags & 1 != 0).then(|| {
            exact_game_core::Tick(
                self.fx
                    .grow_start
                    .saturating_add(u64::from(self.fx.grow_dur)),
            )
        })
    }

    pub(crate) fn animated_surface(&self) -> bool {
        self.fx.flags & 4 != 0 && self.fx.fx_mode != 0 && self.fx.fx_strength_u8 > 0
    }

    pub(crate) fn has_effects(&self) -> bool {
        self.fx.flags & (127 | 512) != 0
    }

    pub(crate) fn pack_override(&self, first_row: Option<u32>) -> [u8; 128] {
        let mut slots = [0.0f32; 32];
        slots[..4].copy_from_slice(&self.base.unwrap_or([0.0; 4]));
        slots[4..7].copy_from_slice(&self.emissive.unwrap_or([0.0; 3]));
        slots[7] = self.metallic.unwrap_or(0.0);
        slots[8] = self.roughness.unwrap_or(0.0);
        slots[11] = if self.fx.flags & 128 != 0 {
            -1.0
        } else {
            self.material as f32
        };
        let mut flags = u32::from(self.base.is_some())
            | (u32::from(self.emissive.is_some()) << 1)
            | (u32::from(self.metallic.is_some()) << 2)
            | (u32::from(self.roughness.is_some()) << 3);
        if self.fx.flags & 1 != 0 {
            flags |= 16;
            slots[20] = f32::from_bits(self.fx.grow_start as u32);
            slots[21] = f32::from_bits((self.fx.grow_start >> 32) as u32);
            slots[22] = self.fx.grow_dur as f32;
            slots[23] = f32::from(self.fx.grow_from_u16) * 0.001;
            slots[24] = f32::from(self.fx.grow_to_u16) * 0.001;
        }
        if self.fx.flags & 2 != 0 {
            flags |= 32;
            slots[17] = f32::from(self.fx.sway_u16) * 0.001;
        }
        if self.fx.flags & 4 != 0 {
            flags |= 64;
            slots[18] = f32::from(self.fx.fx_mode);
            slots[19] = f32::from(self.fx.fx_strength_u8) / 127.5;
        }
        if self.fx.flags & 8 != 0 {
            flags |= 128;
            slots[15] = f32::from(self.fx.opacity_u8) / 255.0;
        }
        if self.fx.flags & 16 != 0 {
            flags |= 256;
            slots[13] = f32::from(self.fx.clearcoat_u8) / 255.0;
        }
        if self.fx.flags & 32 != 0 {
            flags |= 512;
            slots[14] = f32::from(self.fx.rim_u8) / 127.5;
        }
        if self.fx.flags & 64 != 0 {
            flags |= 1024;
            slots[25] = f32::from(self.fx.dist_max_u16) * 0.1;
            slots[26] = f32::from(self.fx.dist_min_u16) * 0.1;
        }
        if self.fx.flags & 512 != 0 {
            flags |= 1024;
            slots[27] = f32::from(self.fx.translucency_u8) / 255.0;
        }
        slots[12] = flags as f32;
        slots[16] = first_row.unwrap_or(0) as f32;
        bytes(&slots)
    }
}
