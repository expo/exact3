use crate::producer::Registrar;
use exact_gpu_device::{AddressMode, Compare, Filter, SamplerDesc};

impl Registrar<'_> {
    /// A sampler at a binding of the producer's group.
    pub fn sampler(&mut self, binding: u32, filter: Filter) {
        self.sampler_address(binding, filter, AddressMode::ClampToEdge, Filter::Nearest);
    }

    /// A sampler whose addressing and mip filter the producer chooses.
    #[inline]
    pub fn sampler_address(
        &mut self,
        binding: u32,
        filter: Filter,
        address: AddressMode,
        mipmap: Filter,
    ) {
        self.sampler_anisotropic(binding, filter, address, mipmap, 1);
    }

    /// A sampler with explicit addressing, mip filter, and anisotropy clamp (`1..=16`).
    ///
    /// # Panics
    /// When `anisotropy` is outside `1..=16`, or `anisotropy > 1` without linear filtering.
    #[inline]
    pub fn sampler_anisotropic(
        &mut self,
        binding: u32,
        filter: Filter,
        address: AddressMode,
        mipmap: Filter,
        anisotropy: u8,
    ) {
        assert!(
            (1..=16).contains(&anisotropy),
            "sampler anisotropy must be in 1..=16, got {anisotropy}"
        );
        assert!(
            anisotropy == 1 || (filter == Filter::Linear && mipmap == Filter::Linear),
            "anisotropic sampler requires linear min/mag and mipmap filters"
        );
        self.registered.samplers.push((
            binding,
            SamplerDesc {
                address,
                mag: filter,
                min: filter,
                mipmap,
                compare: None,
            },
            anisotropy,
        ));
    }

    /// A sampler at a binding of the producer's group that compares depth, as
    /// `sampler_comparison`: a texel passes where the depth given is at least
    /// its own (depth being reversed, as near or nearer).
    pub fn comparison_sampler(&mut self, binding: u32, filter: Filter) {
        self.registered.samplers.push((
            binding,
            SamplerDesc {
                address: AddressMode::ClampToEdge,
                mag: filter,
                min: filter,
                mipmap: Filter::Nearest,
                compare: Some(Compare::GreaterEqual),
            },
            1,
        ));
    }
}
