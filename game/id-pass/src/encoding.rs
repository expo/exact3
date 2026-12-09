use exact_gpu_device::Format;

/// Maximum valid object ID (`0` is background `[0,0,0,0]`, `0x00FF_FFFF` is the
/// rejected white-clear sentinel `[255,255,255,255]`).
pub const MAX_OBJECT_ID: u32 = 0x00FF_FFFE;

/// Refusals returned by ID encoding, table registration, readback parsing, and audits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdError {
    ZeroId,
    IdOverflow(u32),
    CorruptBackgroundAlpha,
    CorruptAlpha {
        id: u32,
        alpha: u8,
    },
    WhiteSentinel,
    OverlappingBase {
        producer: String,
        base: u32,
    },
    RangeExhausted {
        producer: String,
    },
    TranslucentAttributed {
        id: u32,
    },
    UnregisteredId(u32),
    WrongFormat(Format),
    InvalidDimensions {
        width: u32,
        height: u32,
    },
    ByteLengthMismatch {
        expected: usize,
        actual: usize,
    },
    StrideTooSmall {
        bytes_per_row: usize,
        min_row: usize,
    },
    ViewportMismatch {
        buffer: [u32; 2],
        report: [u32; 2],
    },
    InvalidGeometry(&'static str),
    /// `--cfg exact_baked_shaders` build attempted to build a geometry ID frame
    /// without supplying a baked [`exact_gpu_device::ShaderKey`] (`LLP 1233.000` D1.5).
    BakedShaderRequired,
}

/// Encodes an object ID (`1..=MAX_OBJECT_ID`) into opaque RGBA8 `[r, g, b, 255]`.
pub fn encode_id(id: u32) -> Result<[u8; 4], IdError> {
    if id == 0 {
        return Err(IdError::ZeroId);
    }
    if id > MAX_OBJECT_ID {
        return Err(IdError::IdOverflow(id));
    }
    Ok([
        (id & 0xFF) as u8,
        ((id >> 8) & 0xFF) as u8,
        ((id >> 16) & 0xFF) as u8,
        255,
    ])
}

/// Decodes one RGBA8 ID pixel: `[0,0,0,0]` -> `Ok(None)`, `[r,g,b,255]` -> `Ok(Some(id))`.
/// Refuses `[0,0,0,255]`, any non-zero RGB with `a != 255`, and `[255,255,255,255]`.
pub fn decode_id(rgba: [u8; 4]) -> Result<Option<u32>, IdError> {
    let [r, g, b, a] = rgba;
    let raw = u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);
    if raw == 0 {
        return if a == 0 {
            Ok(None)
        } else {
            Err(IdError::CorruptBackgroundAlpha)
        };
    }
    if a != 255 {
        return Err(IdError::CorruptAlpha { id: raw, alpha: a });
    }
    if raw > MAX_OBJECT_ID {
        return Err(IdError::WhiteSentinel);
    }
    Ok(Some(raw))
}
