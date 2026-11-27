//! The Metal library registration record (LLP 1187 D2 and D3).
#![forbid(unsafe_code)]
use exact_gpu_device::{ShaderKey, ShaderReflection, Stages};

pub const MANIFEST_VERSION: u32 = 3;
pub const SIZES_BUFFER_SLOT: u8 = 30;
pub const BUFFER_LIMIT: u8 = 31;
pub const TEXTURE_LIMIT: u8 = 31;
pub const SAMPLER_LIMIT: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetalTarget {
    MacOs,
    Ios,
    IosSimulator,
    Tvos,
    TvosSimulator,
    VisionOs,
    VisionOsSimulator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetalMathMode {
    DefaultFast,
    Safe,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetalAbi {
    pub manifest_version: u32,
    pub target: MetalTarget,
    pub min_os: String,
    pub msl_version: (u8, u8),
    pub math_mode: MetalMathMode,
    pub preserve_invariance: bool,
    pub bounds_check_policy: String,
    pub translator_version: String,
    pub compiler_version: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetalBindingSlot {
    pub group: u32,
    pub binding: u32,
    pub stage: Stages,
    pub buffer: Option<u8>,
    pub texture: Option<u8>,
    pub sampler: Option<u8>,
    pub binding_array_size: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetalStageSlots {
    pub entry_wgsl: String,
    pub entry_msl: String,
    pub stage: Stages,
    pub bindings: Vec<MetalBindingSlot>,
    pub vertex_buffer_slots: Vec<u8>,
    pub sizes_buffer_slot: Option<u8>,
    /// Naga 30.0.2 emits one packed uint for every module global with a runtime
    /// array, in declaration order, then one per vertex mapping in layout order.
    /// Each word is the effective bound byte length. An unused field is zero.
    /// Each item names the Metal buffer slot supplying that word for this entry.
    pub sizes_buffer_fields: Vec<Option<u8>>,
    pub needs_sizes_buffer: bool,
    pub has_vertex_pulling: bool,
    /// Largest occupied index in each namespace, or zero for an empty namespace.
    pub max_buffer_slot: u8,
    pub max_texture_slot: u8,
    pub max_sampler_slot: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BakedMetalVariant {
    pub key: ShaderKey,
    pub vertex_layouts_hash: [u8; 32],
    pub abi: MetalAbi,
    pub reflection: ShaderReflection,
    pub stages: Vec<MetalStageSlots>,
    pub manifest_sha256: [u8; 32],
    pub metallib: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceShaderEntry {
    pub key: ShaderKey,
    pub wgsl: String,
    pub reflection: ShaderReflection,
}

mod file;
mod hash;
pub use file::{decode_metal_manifest, encode_metal_manifest};
mod verify;
pub use hash::{sha256, vertex_layouts_digest};
pub use verify::metal_entry_index;

#[cfg(test)]
mod tests;
