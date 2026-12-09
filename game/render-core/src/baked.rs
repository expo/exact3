//! Compile-time baked-shader registration helpers (`LLP 1233.000` D1.1).
//!
//! Two definition-site `#[cfg]`-gated `#[macro_export]` definitions ensure
//! caller crates expand `shader_baked_or!` without emitting `#[cfg(exact_baked_shaders)]`
//! at the expansion site (avoiding `unexpected_cfgs` warnings in callers).

#[cfg(exact_baked_shaders)]
impl crate::Registrar<'_> {
    /// Marks a producer's shader as supplied by a baked shader bundle (`LLP 1233.000` D1.1).
    #[inline]
    pub fn shader_baked(&mut self) {}
}

/// Registers WGSL shader source in non-baked builds and compiles out the source
/// expression completely under `--cfg exact_baked_shaders` (`LLP 1233.000` D1.1).
#[cfg(not(exact_baked_shaders))]
#[macro_export]
macro_rules! shader_baked_or {
    ($registrar:expr, $wgsl:expr $(,)?) => {
        $registrar.shader($wgsl)
    };
}

/// Registers WGSL shader source in non-baked builds and compiles out the source
/// expression completely under `--cfg exact_baked_shaders` (`LLP 1233.000` D1.1).
#[cfg(exact_baked_shaders)]
#[macro_export]
macro_rules! shader_baked_or {
    ($registrar:expr, $_wgsl:expr $(,)?) => {
        $registrar.shader_baked()
    };
}
