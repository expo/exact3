use super::*;
use exact_gpu_device::{ShaderBindingReflection, ShaderEntryReflection};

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
        let Self {
            key,
            vertex_layouts_hash,
            abi,
            reflection,
            stages,
            metallib,
            manifest_sha256: _,
        } = self;
        let mut out = Record(b"exact-metal-manifest-v2\0".to_vec());
        out.0.extend(sha256(metallib));
        out.0.extend(key.0);
        out.0.extend(vertex_layouts_hash);
        out.abi(abi);
        out.reflection(reflection);
        out.list(stages, Record::stage);
        sha256(&out.0)
    }
}

// Fixed-width little-endian integers, length-prefixed lists and strings, and tagged options.
struct Record(Vec<u8>);

impl Record {
    fn u32(&mut self, n: u32) {
        self.0.extend(n.to_le_bytes());
    }
    fn u64(&mut self, n: u64) {
        self.0.extend(n.to_le_bytes());
    }
    fn string(&mut self, s: &str) {
        self.u64(s.len() as u64);
        self.0.extend(s.as_bytes());
    }
    fn list<T>(&mut self, values: &[T], write: impl Fn(&mut Self, &T)) {
        self.u64(values.len() as u64);
        for value in values {
            write(self, value);
        }
    }
    fn option<T>(&mut self, value: &Option<T>, write: impl FnOnce(&mut Self, &T)) {
        self.0.push(u8::from(value.is_some()));
        if let Some(value) = value {
            write(self, value);
        }
    }
    fn slot(&mut self, value: &Option<u8>) {
        self.option(value, |out, slot| out.0.push(*slot));
    }
    fn abi(&mut self, abi: &MetalAbi) {
        let MetalAbi {
            manifest_version,
            target,
            min_os,
            msl_version,
            math_mode,
            preserve_invariance,
            bounds_check_policy,
            translator_version,
            compiler_version,
        } = abi;
        self.u32(*manifest_version);
        self.0.extend([
            *target as u8,
            msl_version.0,
            msl_version.1,
            *math_mode as u8,
            u8::from(*preserve_invariance),
        ]);
        for text in [
            min_os,
            bounds_check_policy,
            translator_version,
            compiler_version,
        ] {
            self.string(text);
        }
    }
    fn reflection(&mut self, reflection: &ShaderReflection) {
        let ShaderReflection { key, entries } = reflection;
        self.0.extend(key.0);
        self.list(entries, |out, entry| {
            let ShaderEntryReflection {
                name,
                stage,
                bindings,
                vertex_inputs,
            } = entry;
            out.string(name);
            out.0.push(*stage as u8);
            out.list(bindings, |out, binding| {
                let ShaderBindingReflection {
                    group,
                    binding,
                    visibility,
                    kind,
                    min_binding_size,
                } = binding;
                out.u32(*group);
                out.u32(*binding);
                out.0.extend([*visibility as u8, *kind as u8]);
                out.u64(*min_binding_size);
            });
            out.list(vertex_inputs, |out, location| out.u32(*location));
        });
    }
    fn stage(&mut self, slots: &MetalStageSlots) {
        let MetalStageSlots {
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
            max_sampler_slot,
        } = slots;
        self.string(entry_wgsl);
        self.string(entry_msl);
        self.0.extend([
            *stage as u8,
            u8::from(*needs_sizes_buffer),
            u8::from(*has_vertex_pulling),
            *max_buffer_slot,
            *max_texture_slot,
            *max_sampler_slot,
        ]);
        self.list(bindings, |out, binding| {
            let MetalBindingSlot {
                group,
                binding,
                stage,
                buffer,
                texture,
                sampler,
                binding_array_size,
            } = binding;
            out.u32(*group);
            out.u32(*binding);
            out.0.push(*stage as u8);
            for slot in [buffer, texture, sampler] {
                out.slot(slot);
            }
            out.option(binding_array_size, |out, size| out.u32(*size));
        });
        self.list(vertex_buffer_slots, |out, slot| out.0.push(*slot));
        self.slot(sizes_buffer_slot);
        self.list(sizes_buffer_fields, Record::slot);
    }
}
