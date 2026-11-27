use exact_gpu_device::*;
pub fn canvas(i: u32, w: u32, h: u32) -> Frame {
    Frame {
        bytes: vec![],
        commands: vec![
            Command::CreateTexture(
                Handle::new(i, 1),
                TextureDesc {
                    size: Size {
                        width: w,
                        height: h,
                    },
                    layers: 0,
                    format: Format::Bgra8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                },
            ),
            Command::CreateTextureView(Handle::new(i, 1), Handle::new(i, 1)),
        ],
    }
}
pub fn read(i: u32) -> Frame {
    Frame {
        bytes: vec![],
        commands: vec![Command::ReadTexture {
            texture: Handle::new(i, 1),
            into: 1,
        }],
    }
}
