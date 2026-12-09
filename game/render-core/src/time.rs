//! A displayed-time tail on the pass uniform, installed by the first kind that asks.
use crate::{
    gpu::{Gpu, Writer, GLOBALS_BYTES},
    Registrar,
};
use exact_game_core::Tick;

pub(crate) type Write = fn(&mut Gpu, &mut Writer, Tick, f32, &[u8]);

pub(crate) struct Uniform {
    #[cfg(not(exact_baked_shaders))]
    #[allow(dead_code)]
    pub shader: fn(&mut String),
    pub write: Write,
}

#[cfg(not(exact_baked_shaders))]
#[allow(dead_code)]
pub(crate) fn splice_time(source: &mut String) {
    *source = exact_game_core::data::replacen(source, ">,\n}", ">,\n    time: vec4u,\n}", 1);
}

impl Registrar<'_> {
    /// Exposes `exact_globals.time`: displayed tick low/high, phase byte, and zero.
    /// Repeated requests share one uniform; producers that never ask keep their shader.
    pub fn displayed_tick(&mut self) {
        self.registered.time = Some(&Uniform {
            #[cfg(not(exact_baked_shaders))]
            shader: splice_time,
            write: |gpu, writer, tick, phase, base| {
                let mut globals = [0; GLOBALS_BYTES as usize + 16];
                globals[..GLOBALS_BYTES as usize].copy_from_slice(base);
                let out = &mut globals[GLOBALS_BYTES as usize..];
                let displayed = tick.0.saturating_sub(u64::from(phase != 1.0));
                let phase = if phase == 1.0 || tick.0 == 0 {
                    0
                } else {
                    (phase * 256.0) as u32
                };
                for (bytes, word) in out.chunks_exact_mut(4).zip([
                    displayed as u32,
                    (displayed >> 32) as u32,
                    phase,
                    0,
                ]) {
                    bytes.copy_from_slice(&word.to_le_bytes());
                }
                gpu.globals(writer, &globals);
            },
        });
    }
}
