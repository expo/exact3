//! Shared helpers for hostless and headless GPU acceptance checks of `exact-game-2d`.
#![allow(dead_code)]

use exact_game_2d::{Fault2d, Sprites};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_render_core::{Producer, Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, Recorder, ReplyBody, SampleCount,
    Size as Extent, SubmissionId, SurfaceId, TextureDesc, TextureUsage,
};

pub type Check = Result<(), String>;

#[macro_export]
macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        let holds: bool = $cond;
        if !holds {
            return Err(format!($($why)+));
        }
    };
}

#[track_caller]
pub fn refused(check: Check, why: &str) {
    let found = check.expect_err("the check passed a seeded failure");
    assert!(
        found.contains(why),
        "refused, but not because {why:?}: {found}"
    );
}

pub fn inject(_sprites: &mut Sprites, _fault: Option<Fault2d>) {
    #[cfg(debug_assertions)]
    if let Some(fault) = _fault {
        _sprites.inject(fault);
    }
}

pub fn at(x: f32, y: f32, z: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    }
}

pub fn view(width: u32, height: u32, scale: f32) -> View {
    let size = Size {
        width: width as f32,
        height: height as f32,
    };
    View::new(ViewId(0), size, scale)
}

pub fn target(n: u32, generation: u32) -> PresentTarget {
    PresentTarget::Surface {
        surface: SurfaceId(n),
        texture: Handle::new(n, generation),
    }
}

pub fn make_target(n: u32, generation: u32, [width, height]: [u32; 2]) -> Frame {
    let desc = TextureDesc {
        size: Extent { width, height },
        format: TARGET_FORMAT,
        usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
        samples: SampleCount::One,
        layers: 0,
    };
    Frame {
        commands: vec![Command::CreateTexture(Handle::new(n, generation), desc)],
        bytes: Vec::new(),
    }
}

pub struct Host(pub Recorder);

impl Host {
    pub fn new(sizes: &[[u32; 2]]) -> Host {
        let mut host = Host(Recorder::new(1, Capabilities::default()));
        for (n, size) in sizes.iter().enumerate() {
            host.0.attach(SurfaceId(n as u32));
            host.submit(&make_target(n as u32, 1, *size)).unwrap();
        }
        host
    }

    pub fn submit(&mut self, frame: &Frame) -> Check {
        self.0.submit(SubmissionId(1), frame);
        for reply in self.0.poll() {
            if let ReplyBody::Refused(refusal) = reply.body {
                return Err(format!(
                    "the device refuses command {}: {}",
                    refusal.command_index, refusal.reason
                ));
            }
        }
        Ok(())
    }
}

pub fn written(frame: &Frame) -> u64 {
    frame
        .commands
        .iter()
        .map(|command| match command {
            Command::WriteBuffer { bytes, .. } => bytes.length as u64,
            _ => 0,
        })
        .sum()
}

pub fn new_renderer(sprites: impl Producer, identity: u64) -> Renderer {
    let mut renderer = Renderer::new(Capabilities::default(), 1, identity);
    renderer.add(sprites);
    renderer
}

pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ *byte as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub mod gpu {
    use super::*;
    use exact_gpu_wgpu::WgpuDevice;

    pub fn open(test: &str) -> Option<WgpuDevice> {
        match pollster::block_on(WgpuDevice::new(Capabilities::default())) {
            Ok(device) => Some(device),
            Err(error) => {
                eprintln!("NOT RUN: {test}: this machine has no usable adapter: {error}");
                None
            }
        }
    }

    pub fn submit(device: &mut WgpuDevice, frame: &Frame) -> Result<Option<Vec<u8>>, String> {
        let reads = frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::ReadTexture { .. }));
        device.submit(SubmissionId(1), frame);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut committed = false;
        loop {
            for reply in device.poll() {
                match reply.body {
                    ReplyBody::Readback { bytes, .. } => return Ok(Some(bytes)),
                    ReplyBody::Refused(refusal) => {
                        return Err(format!(
                            "the device refuses command {}: {}",
                            refusal.command_index, refusal.reason
                        ));
                    }
                    ReplyBody::Fault { reason, .. } => {
                        return Err(format!("the device faults: {reason}"));
                    }
                    ReplyBody::Committed => committed = true,
                    _ => {}
                }
            }
            if committed && !reads && !device.pending() {
                return Ok(None);
            }
            if std::time::Instant::now() > deadline {
                return Err("the device did not answer in sixty seconds".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    pub fn attach(device: &mut WgpuDevice, n: u32, [width, height]: [u32; 2]) -> Check {
        let generation = device.generation();
        let size = Extent { width, height };
        if let Err(error) = device.attach(SurfaceId(n), Handle::new(n, generation), size) {
            ensure!(error.contains("already attached"), "{error}");
        }
        submit(device, &make_target(n, generation, [width, height])).map(drop)
    }

    pub fn draw(device: &mut WgpuDevice, mut frame: Frame, n: u32) -> Result<Vec<[u8; 4]>, String> {
        let generation = device.generation();
        let present = frame.commands.len() - 1;
        let texture = Handle::new(n, generation);
        frame
            .commands
            .insert(present, Command::ReadTexture { texture, into: 1 });
        let bytes = submit(device, &frame)?.ok_or("the frame read nothing back")?;
        Ok(bytes
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect())
    }
}
