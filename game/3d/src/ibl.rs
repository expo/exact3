//! Opt-in image-based lighting for [`crate::Solids`]: an HDRI equirectangular
//! sky dome, GGX-prefiltered glossy reflections in a packed square-root RGBM
//! atlas, and L2 spherical harmonics diffuse irradiance.

#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::Replaced;
use exact_game_render_core::{PayloadId, Registrar};

#[cfg(not(exact_baked_shaders))]
const WGSL: &str = crate::text::shader!("ibl.wgsl");

/// Precomputed image-based lighting from an HDRI panorama.
///
/// The atlas is `width` by `width * 3 / 4` (`width >= 32` and a multiple of 32):
/// the top `width` by `width / 2` region holds level 0 (sky dome and mirror
/// reflection), and the bottom `width` by `width / 4` strip packs prefiltered
/// GGX roughness levels 1 through 4 from left to right. Texels use square-root
/// RGBM encoding (`radiance = rgb * (m * m * max_range)`), in linear cd/m².
#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentMap {
    /// Nine L2 spherical harmonics diffuse irradiance coefficients (linear cd/m²).
    pub irradiance_sh: [[f32; 3]; 9],
    /// Peak radiance represented by `m = 1.0` in square-root RGBM decoding (cd/m²).
    pub max_range: f32,
    /// Width of level 0 (`32..=16_384`, divisible by 32).
    pub width: u32,
    /// Height of the packed atlas (`width * 3 / 4`).
    pub height: u32,
    /// Rotation around the Y axis in radians.
    pub yaw: f32,
    /// Packed `Rgba8Unorm` texels, row-major from the top (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

const MAX_WIDTH: u32 = 16_384;

impl EnvironmentMap {
    /// Reads a binary `EIBL` environment map.
    ///
    /// Layout (little-endian): magic `b"EIBL"`, `u32` width, `u32` height,
    /// `f32` max_range, `f32` yaw, 27 `f32` L2 SH coefficients, then RGBA8 bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, &'static str> {
        const HEADER: usize = 4 + 4 + 4 + 4 + 4 + 27 * 4;
        if bytes.len() < HEADER || &bytes[..4] != b"EIBL" {
            return Err("invalid EIBL header");
        }
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let f32_at = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let width = u32_at(4);
        let height = u32_at(8);
        let max_range = f32_at(12);
        let yaw = f32_at(16);
        let mut irradiance_sh = [[0.0f32; 3]; 9];
        for (i, band) in irradiance_sh.iter_mut().enumerate() {
            for (c, slot) in band.iter_mut().enumerate() {
                *slot = f32_at(20 + (i * 3 + c) * 4);
            }
        }
        Self::validate_fields(
            width,
            height,
            max_range,
            yaw,
            &irradiance_sh,
            bytes.len() - HEADER,
        )?;
        Ok(Self {
            irradiance_sh,
            max_range,
            width,
            height,
            yaw,
            rgba: bytes[HEADER..].to_vec(),
        })
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        Self::validate_fields(
            self.width,
            self.height,
            self.max_range,
            self.yaw,
            &self.irradiance_sh,
            self.rgba.len(),
        )
    }

    fn validate_fields(
        width: u32,
        height: u32,
        max_range: f32,
        yaw: f32,
        irradiance_sh: &[[f32; 3]; 9],
        rgba_len: usize,
    ) -> Result<(), &'static str> {
        if !(32..=MAX_WIDTH).contains(&width)
            || !width.is_multiple_of(32)
            || height != (width / 4) * 3
        {
            return Err("environment map dimensions must be W x (3W/4) with W in 32..=16384 and a multiple of 32");
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or("environment map size overflow")?;
        if rgba_len != expected {
            return Err("environment map pixel byte count does not match width * height * 4");
        }
        if !max_range.is_finite() || max_range <= 0.0 || !yaw.is_finite() {
            return Err("environment map max_range must be finite and positive, yaw finite");
        }
        if irradiance_sh.iter().flatten().any(|v| !v.is_finite()) {
            return Err("environment map SH coefficients must be finite");
        }
        Ok(())
    }
}

pub(crate) struct Ibl {
    map: Option<EnvironmentMap>,
    payload: Option<PayloadId>,
}

pub(crate) struct Hooks {
    pub register: fn(&mut Ibl, &mut Registrar<'_>, &mut Option<PayloadId>, &[u8; 128]),
    #[cfg(not(exact_baked_shaders))]
    pub text: fn(&Ibl, &mut String),
}

pub(crate) static HOOKS: Hooks = Hooks {
    register: Ibl::register,
    #[cfg(not(exact_baked_shaders))]
    text: Ibl::text,
};

impl Ibl {
    pub(crate) fn new(map: EnvironmentMap) -> Self {
        map.validate().expect("valid EnvironmentMap");
        Self {
            map: Some(map),
            payload: None,
        }
    }

    pub(crate) fn register(
        &mut self,
        r: &mut Registrar<'_>,
        light: &mut Option<PayloadId>,
        initial_light: &[u8; 128],
    ) {
        let map = self.map.take().expect("ibl registered once");
        if light.is_none() {
            *light = Some(r.payload_record(initial_light));
        }
        let encoded = encode(&map);
        let id = r.payload_record(&encoded);
        r.texture(15, [map.width, map.height], map.rgba);
        r.shader_part(13, &[1, id.index()]);
        self.payload = Some(id);
    }

    #[cfg(not(exact_baked_shaders))]
    pub(crate) fn text(&self, text: &mut String) {
        let index = self.payload.expect("ibl registered").index();
        text.push_str(&format!("\nconst LIT_IBL_SH: u32 = {index}u;\n"));
        text.push_str(WGSL);
        *text = text
            .replaced(
                "let glossy = mix(lit_sky(r), lit_hemisphere(r.y), rough);",
                "let glossy = lit_ibl_glossy(r, rough);",
            )
            .replaced("lit_hemisphere(n.y)", "lit_ibl_irradiance(n)")
            .replaced("lit_hemisphere(-n.y)", "lit_ibl_irradiance(-n)")
            .replaced("var c = lit_sky(d);", "var c = lit_ibl_sky(d);")
            .replaced("var c = lit_sky(d) +", "var c = lit_ibl_sky(d) +")
            .replaced("lit_sky(r)", "lit_ibl_glossy(r, 0.08)");
    }
}

fn encode(m: &EnvironmentMap) -> [u8; 128] {
    let mut slots = [0.0f32; 32];
    for i in 0..9 {
        slots[i * 3] = m.irradiance_sh[i][0];
        slots[i * 3 + 1] = m.irradiance_sh[i][1];
        slots[i * 3 + 2] = m.irradiance_sh[i][2];
    }
    slots[27] = m.max_range;
    slots[28] = m.width as f32;
    slots[29] = (m.width / 2) as f32;
    slots[30] = m.yaw;
    let mut out = [0u8; 128];
    for (at, float) in slots.iter().enumerate() {
        out[at * 4..at * 4 + 4].copy_from_slice(&float.to_le_bytes());
    }
    out
}
