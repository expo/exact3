//! LLP 1187 D3. One field order serves the bake seal, the file and its decoder.
use super::*;
use exact_gpu_device::{BindingKind, ShaderBindingReflection, ShaderEntryReflection};

const MAGIC: [u8; 8] = *b"EXMTLMNF";
const FILE_VERSION: u32 = 1;
type Read<T> = Result<T, &'static str>;

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    #[cfg(test)]
    spans: Vec<std::ops::Range<usize>>,
    #[cfg(test)]
    counts: Vec<(usize, usize)>,
}
impl Writer {
    fn raw(&mut self, bytes: &[u8]) {
        #[cfg(test)]
        if !bytes.is_empty() {
            self.spans
                .push(self.bytes.len()..self.bytes.len() + bytes.len());
        }
        self.bytes.extend_from_slice(bytes);
    }
    fn elements<T: Field>(&mut self, values: &[T]) {
        #[cfg(test)]
        self.counts.push((self.bytes.len(), T::MIN));
        (values.len() as u64).put(self);
        for value in values {
            value.put(self);
        }
    }
    fn blob(&mut self, bytes: &[u8]) {
        (bytes.len() as u64).put(self);
        self.raw(bytes);
    }
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Read<&'a [u8]> {
        let (value, rest) = self
            .0
            .split_at_checked(len)
            .ok_or("invalid Metal manifest length")?;
        self.0 = rest;
        Ok(value)
    }
    fn count(&mut self) -> Read<usize> {
        let len = u64::get(self)?;
        usize::try_from(len)
            .ok()
            .filter(|n| *n <= self.0.len())
            .ok_or("invalid Metal manifest length")
    }
    fn blob(&mut self) -> Read<&'a [u8]> {
        let len = self.count()?;
        self.take(len)
    }
    fn list<T: Field>(&mut self) -> Read<Vec<T>> {
        let invalid = "invalid Metal manifest element count";
        let count = usize::try_from(u64::get(self)?).map_err(|_| invalid)?;
        let mut values = Vec::new();
        for left in (1..=count).rev() {
            if left > self.0.len() / T::MIN {
                return Err(invalid);
            }
            let value = T::get(self)?;
            values
                .try_reserve(1)
                .map_err(|_| "Metal manifest allocation failed")?;
            values.push(value);
        }
        Ok(values)
    }
}

trait Field: Sized {
    const MIN: usize;
    fn put(&self, w: &mut Writer);
    fn get(r: &mut Reader<'_>) -> Read<Self>;
}
macro_rules! integers {
    ($($t:ty),+) => {$(
        impl Field for $t {
            const MIN: usize = std::mem::size_of::<Self>();
            fn put(&self, w: &mut Writer) { w.raw(&self.to_le_bytes()); }
            fn get(r: &mut Reader<'_>) -> Read<Self> { Ok(Self::from_le_bytes(Field::get(r)?)) }
        }
    )+};
}
integers!(u8, u32, u64);
impl<const N: usize> Field for [u8; N] {
    const MIN: usize = N;
    fn put(&self, w: &mut Writer) {
        w.raw(self);
    }
    fn get(r: &mut Reader<'_>) -> Read<Self> {
        Ok(r.take(N)?.try_into().expect("checked fixed width"))
    }
}
impl Field for (u8, u8) {
    const MIN: usize = 2;
    fn put(&self, w: &mut Writer) {
        [self.0, self.1].put(w);
    }
    fn get(r: &mut Reader<'_>) -> Read<Self> {
        Ok(<[u8; 2]>::get(r)?.into())
    }
}
impl Field for ShaderKey {
    const MIN: usize = 32;
    fn put(&self, w: &mut Writer) {
        self.0.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Read<Self> {
        Ok(Self(Field::get(r)?))
    }
}
impl Field for String {
    const MIN: usize = <u64 as Field>::MIN;
    fn put(&self, w: &mut Writer) {
        w.blob(self.as_bytes());
    }
    fn get(r: &mut Reader<'_>) -> Read<Self> {
        Ok(std::str::from_utf8(r.blob()?)
            .map_err(|_| "invalid UTF-8 in Metal manifest")?
            .into())
    }
}
impl<T: Field> Field for Vec<T> {
    const MIN: usize = <u64 as Field>::MIN;
    fn put(&self, w: &mut Writer) {
        w.elements(self);
    }
    fn get(r: &mut Reader<'_>) -> Read<Self> {
        r.list()
    }
}
impl<T: Field> Field for Option<T> {
    const MIN: usize = 1;
    fn put(&self, w: &mut Writer) {
        self.is_some().put(w);
        if let Some(value) = self {
            value.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Read<Self> {
        if bool::get(r)? {
            Ok(Some(T::get(r)?))
        } else {
            Ok(None)
        }
    }
}

macro_rules! tags {
    ($ty:ty, $($tag:literal => $choice:path),+) => {
        impl Field for $ty {
    const MIN: usize = 1;
            fn put(&self, w: &mut Writer) {
                let tag: u8 = match self { $($choice => $tag,)+ };
                tag.put(w);
            }
            fn get(r: &mut Reader<'_>) -> Read<Self> {
                match u8::get(r)? {
                    $($tag => Ok($choice),)+
                    _ => Err(concat!("invalid Metal manifest ", stringify!($ty), " tag")),
                }
            }
        }
    };
}
impl Field for bool {
    const MIN: usize = 1;
    fn put(&self, w: &mut Writer) {
        u8::from(*self).put(w);
    }
    fn get(r: &mut Reader<'_>) -> Read<Self> {
        match u8::get(r)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err("invalid Metal manifest boolean tag"),
        }
    }
}
tags!(MetalMathMode, 0 => MetalMathMode::DefaultFast, 1 => MetalMathMode::Safe);
tags!(MetalTarget, 0 => MetalTarget::MacOs, 1 => MetalTarget::Ios, 2 => MetalTarget::IosSimulator,
    3 => MetalTarget::Tvos, 4 => MetalTarget::TvosSimulator, 5 => MetalTarget::VisionOs,
    6 => MetalTarget::VisionOsSimulator);
tags!(Stages, 0 => Stages::Vertex, 1 => Stages::Fragment, 2 => Stages::VertexFragment);
tags!(BindingKind, 0 => BindingKind::Uniform, 1 => BindingKind::StorageRead, 2 => BindingKind::Texture,
    3 => BindingKind::Sampler, 4 => BindingKind::DepthTexture, 5 => BindingKind::ComparisonSampler,
    6 => BindingKind::TextureArray);

const fn width<S, T: Field>(_: fn(&S) -> &T) -> usize {
    T::MIN
}

// Exhaustive in both directions. New fields must be encoded and thus traced in the corruption check.
macro_rules! fields {
    ($ty:ident { $($field:ident),+ }) => {
        impl Field for $ty {
            const MIN: usize = 0 $(+ width(|v: &Self| &v.$field))+;
            fn put(&self, w: &mut Writer) {
                let Self { $($field),+ } = self;
                $($field.put(w);)+
            }
            fn get(r: &mut Reader<'_>) -> Read<Self> {
                Ok(Self { $($field: Field::get(r)?,)+ })
            }
        }
    };
}
fields!(MetalAbi {
    manifest_version,
    target,
    min_os,
    msl_version,
    math_mode,
    preserve_invariance,
    bounds_check_policy,
    translator_version,
    compiler_version
});
fields!(ShaderReflection { key, entries });
fields!(ShaderEntryReflection {
    name,
    stage,
    bindings,
    vertex_inputs
});
fields!(ShaderBindingReflection {
    group,
    binding,
    visibility,
    kind,
    min_binding_size
});
fields!(MetalStageSlots {
    entry_wgsl,
    entry_msl,
    stage,
    bindings,
    vertex_buffer_slots,
    sizes_buffer_slot,
    sizes_buffer_fields,
    needs_sizes_buffer,
    has_vertex_pulling,
    max_buffer_slot,
    max_texture_slot,
    max_sampler_slot
});
fields!(MetalBindingSlot {
    group,
    binding,
    stage,
    buffer,
    texture,
    sampler,
    binding_array_size
});

macro_rules! entry_fields {
    ($($field:ident),+) => {
        impl BakedMetalVariant {
            fn put_metadata(&self, w: &mut Writer) {
                let Self { manifest_sha256: _, metallib: _, $($field),+ } = self;
                $($field.put(w);)+
            }
        }
        impl Field for BakedMetalVariant {
    const MIN: usize = 32 + <u64 as Field>::MIN $(+ width(|v: &Self| &v.$field))+;
            fn put(&self, w: &mut Writer) {
                self.manifest_sha256.put(w);
                self.put_metadata(w);
                w.blob(&self.metallib);
            }
            fn get(r: &mut Reader<'_>) -> Read<Self> {
                Ok(Self {
                    manifest_sha256: Field::get(r)?,
                    $($field: Field::get(r)?,)+
                    metallib: r.blob()?.to_vec(),
                })
            }
        }
    };
}
entry_fields!(key, vertex_layouts_hash, abi, reflection, stages);

impl BakedMetalVariant {
    /// Records the compiled artifact and the metadata produced by its bake.
    pub fn new(
        vertex_layouts_hash: [u8; 32],
        abi: MetalAbi,
        reflection: ShaderReflection,
        stages: Vec<MetalStageSlots>,
        metallib: Vec<u8>,
    ) -> Self {
        let mut entry = Self {
            key: reflection.key,
            vertex_layouts_hash,
            abi,
            reflection,
            stages,
            metallib,
            manifest_sha256: [0; 32],
        };
        entry.manifest_sha256 = entry.digest();
        entry
    }

    pub(crate) fn digest(&self) -> [u8; 32] {
        let mut w = Writer::default();
        w.raw(b"exact-metal-manifest-v3\0");
        sha256(&self.metallib).put(&mut w);
        self.put_metadata(&mut w);
        sha256(&w.bytes)
    }
}
fn ordered(entries: &[BakedMetalVariant]) -> Result<(), String> {
    let key = |v: &BakedMetalVariant| (v.key, v.vertex_layouts_hash);
    if entries
        .windows(2)
        .any(|pair| key(&pair[0]) >= key(&pair[1]))
    {
        return Err("duplicate or reordered Metal manifest entries".into());
    }
    for entry in entries {
        entry
            .verify(entry.abi.target, BUFFER_LIMIT, TEXTURE_LIMIT, SAMPLER_LIMIT)
            .map_err(|reason| format!("invalid Metal manifest entry: {reason}"))?;
    }
    Ok(())
}

fn write(entries: &[BakedMetalVariant], w: &mut Writer) -> Result<(), String> {
    ordered(entries)?;
    MAGIC.put(w);
    FILE_VERSION.put(w);
    w.elements(entries);
    Ok(())
}

/// Encodes entries in strictly increasing (shader key, layout digest) order.
pub fn encode_metal_manifest(entries: &[BakedMetalVariant]) -> Result<Vec<u8>, String> {
    let mut w = Writer::default();
    write(entries, &mut w)?;
    Ok(w.bytes)
}

/// Refuses malformed files before returning any entry. Registration checks the host's target.
pub fn decode_metal_manifest(bytes: &[u8]) -> Result<Vec<BakedMetalVariant>, String> {
    let mut r = Reader(bytes);
    if <[u8; 8]>::get(&mut r)? != MAGIC {
        return Err("invalid Metal manifest file magic".into());
    }
    if u32::get(&mut r)? != FILE_VERSION {
        return Err("unsupported Metal manifest file version".into());
    }
    let entries = r.list()?;
    if !r.0.is_empty() {
        return Err("extended Metal manifest file".into());
    }
    ordered(&entries)?;
    Ok(entries)
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
