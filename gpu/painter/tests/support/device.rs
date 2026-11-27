use exact_gpu_bake::bake_metal;
use exact_gpu_device::*;
use exact_gpu_manifest::{BakedMetalVariant, MetalMathMode, MetalTarget};
use exact_gpu_metal::MetalDevice;
use exact_gpu_painter::{PAINTER_WGSL, vertex_layout};
use exact_gpu_wgpu::{WgpuDevice, WgpuShaderSource};
use std::sync::OnceLock;
pub fn shader() -> &'static BakedMetalVariant {
    static VARIANT: OnceLock<BakedMetalVariant> = OnceLock::new();
    VARIANT.get_or_init(|| {
        bake_metal(
            PAINTER_WGSL,
            &[vertex_layout()],
            MetalTarget::MacOs,
            MetalMathMode::Safe,
        )
        .unwrap()
    })
}
pub fn native() -> MetalDevice {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    d.register_shaders(vec![shader().clone()]).unwrap();
    d
}
pub fn oracle() -> WgpuDevice {
    let mut d =
        pollster::block_on(WgpuDevice::new_native_comparison(Capabilities::default())).unwrap();
    d.register_shaders(vec![WgpuShaderSource {
        wgsl: PAINTER_WGSL.into(),
        reflection: shader().reflection.clone(),
    }])
    .unwrap();
    d
}
#[path = "../../../measurements/readback.rs"]
mod readback;
pub use readback::run;
#[path = "../../../measurements/canvas.rs"]
mod target;
pub use target::{canvas, read};
pub struct Recording<D> {
    pub device: D,
    pub frames: Vec<(SubmissionId, Frame)>,
}
impl<D: Device> Device for Recording<D> {
    fn generation(&self) -> u32 {
        self.device.generation()
    }
    fn capabilities(&self) -> Capabilities {
        self.device.capabilities()
    }
    fn poll(&mut self) -> Vec<Reply> {
        self.device.poll()
    }
    fn submit(&mut self, id: SubmissionId, f: &Frame) {
        self.frames.push((id, f.clone()));
        self.device.submit(id, f)
    }
}
pub fn baseline(f: &Frame) -> Result<(), &'static str> {
    for c in &f.commands {
        match c {
            Command::DrawIndirect(..)
            | Command::DrawIndexedIndirect(..)
            | Command::Present { .. } => return Err("non-baseline command"),
            Command::Draw(_, i) | Command::DrawIndexed(_, _, i) if i.start != 0 => {
                return Err("first instance must be zero");
            }
            Command::Draw(v, _) if (v.start, v.end) != (0, 6) => {
                return Err("a span draw must use six vertices");
            }
            Command::CreateRenderPipeline(_, d) if d.samples != SampleCount::One => {
                return Err("pipeline must be single sampled");
            }
            Command::CreateTexture(_, d) | Command::CreateMipTexture(_, d, _)
                if d.samples != SampleCount::One || d.usage.contains(TextureUsage::TRANSIENT) =>
            {
                return Err("texture must be ordinary and single sampled");
            }
            _ => {}
        }
    }
    Ok(())
}
