use super::*;
use std::collections::BTreeSet;

impl MetalStageSlots {
    /// Pack stage-local effective bound lengths for Naga's _mslBufferSizes.
    pub fn pack_sizes_buffer(&self, mut bound_bytes: impl FnMut(u8) -> u64) -> Vec<u32> {
        self.sizes_buffer_fields
            .iter()
            .map(|field| {
                field.map_or(0, |slot| {
                    u32::try_from(bound_bytes(slot)).unwrap_or(u32::MAX)
                })
            })
            .collect()
    }

    fn verify(&self, limits: [u8; 3]) -> Result<(), String> {
        let mut buffers = BTreeSet::new();
        let mut textures = BTreeSet::new();
        let mut samplers = BTreeSet::new();
        let insert = |slots: &mut BTreeSet<u8>, slot, limit, kind| {
            if slot >= limit || !slots.insert(slot) {
                Err(format!(
                    "{}: overlapping or out-of-range {kind} slot {slot} (limit {limit})",
                    self.entry_wgsl
                ))
            } else {
                Ok(())
            }
        };
        for binding in &self.bindings {
            if binding.stage != self.stage || binding.binding_array_size.is_some() {
                return Err("invalid binding stage or unsupported binding array".into());
            }
            if let Some(s) = binding.buffer {
                insert(&mut buffers, s, limits[0], "buffer")?;
            }
            if let Some(s) = binding.texture {
                insert(&mut textures, s, limits[1], "texture")?;
            }
            if let Some(s) = binding.sampler {
                insert(&mut samplers, s, limits[2], "sampler")?;
            }
        }
        for &s in &self.vertex_buffer_slots {
            insert(&mut buffers, s, limits[0], "vertex buffer")?;
        }
        if self
            .sizes_buffer_fields
            .iter()
            .flatten()
            .any(|s| !buffers.contains(s))
        {
            return Err("size field names an unbound buffer".into());
        }
        if let Some(s) = self.sizes_buffer_slot {
            insert(&mut buffers, s, limits[0], "sizes buffer")?;
        }
        if self.needs_sizes_buffer != self.sizes_buffer_slot.is_some()
            || self.needs_sizes_buffer == self.sizes_buffer_fields.is_empty()
            || self
                .sizes_buffer_slot
                .is_some_and(|s| s != SIZES_BUFFER_SLOT)
            || self.has_vertex_pulling == self.vertex_buffer_slots.is_empty()
            || (self.has_vertex_pulling
                && (self.stage != Stages::Vertex || !self.needs_sizes_buffer))
        {
            return Err("inconsistent Metal vertex or sizes buffer map".into());
        }
        let maxima = [buffers, textures, samplers].map(|slots| slots.last().copied().unwrap_or(0));
        if maxima
            != [
                self.max_buffer_slot,
                self.max_texture_slot,
                self.max_sampler_slot,
            ]
        {
            return Err("recorded Metal slot maxima disagree with bindings".into());
        }
        Ok(())
    }
}

/// Index shared by the reflection and its verified, parallel Metal stage map.
pub fn metal_entry_index(
    reflection: &ShaderReflection,
    name: &[u8],
    stage: Stages,
) -> Option<usize> {
    reflection
        .entries
        .iter()
        .position(|entry| entry.stage == stage && entry.name.as_bytes() == name)
}

impl BakedMetalVariant {
    pub fn verify(
        &self,
        expected_target: MetalTarget,
        max_buffers: u8,
        max_textures: u8,
        max_samplers: u8,
    ) -> Result<(), String> {
        if self.abi.manifest_version != MANIFEST_VERSION {
            return Err("unsupported Metal manifest version".into());
        }
        if self.abi.target != expected_target {
            return Err("Metal library target mismatch".into());
        }
        if !self.metallib.starts_with(b"MTLB") {
            return Err("invalid Metal library magic".into());
        }
        if self.key != self.reflection.key {
            return Err("stale Metal reflection key".into());
        }
        if !self.abi.preserve_invariance
            || self.abi.bounds_check_policy != "restrict"
            || self.abi.compiler_version.is_empty()
        {
            return Err("incomplete or unsupported Metal compiler options".into());
        }
        if self.stages.len() != self.reflection.entries.len() {
            return Err("incomplete Metal entry map".into());
        }
        let mut identities = BTreeSet::new();
        for (stage, entry) in self.stages.iter().zip(&self.reflection.entries) {
            let vertex = match entry.stage {
                Stages::Vertex => true,
                Stages::Fragment => false,
                Stages::VertexFragment => return Err("combined Metal shader entry stage".into()),
            };
            if !identities.insert((vertex, &entry.name)) {
                return Err("duplicate Metal shader entry".into());
            }
            if stage.entry_wgsl != entry.name
                || stage.stage != entry.stage
                || stage.entry_msl.is_empty()
            {
                return Err("Metal entry disagrees with reflection".into());
            }
            stage.verify([max_buffers, max_textures, max_samplers])?;
            if stage.bindings.len() != entry.bindings.len() {
                return Err("incomplete Metal binding map".into());
            }
            for (slot, binding) in stage.bindings.iter().zip(&entry.bindings) {
                use exact_gpu_device::BindingKind::*;
                let namespaces = match binding.kind {
                    Uniform | StorageRead => [true, false, false],
                    Texture | TextureArray | DepthTexture => [false, true, false],
                    Sampler | ComparisonSampler => [false, false, true],
                };
                if (slot.group, slot.binding) != (binding.group, binding.binding)
                    || namespaces
                        != [
                            slot.buffer.is_some(),
                            slot.texture.is_some(),
                            slot.sampler.is_some(),
                        ]
                {
                    return Err("Metal binding slot disagrees with reflection".into());
                }
            }
        }
        if self.manifest_sha256 != self.digest() {
            return Err("Metal manifest SHA-256 mismatch".into());
        }
        Ok(())
    }
}
