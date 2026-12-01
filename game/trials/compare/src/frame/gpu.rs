//! The drawn scene on this machine's adapter, through the native executor, with
//! no window: each frame is `Renderer::advance` by one tick, `Renderer::frame`
//! and the executor's submission, then a wait for the GPU that no timing
//! includes. The wait is a one-pixel texture read back after the frame: the
//! queue runs in order, so its reply means the frame is done.

mod paired_draw;
mod submitted;
pub use paired_draw::paired_cell;

use super::{cube, Drawn, DrawnArgs};
use crate::drive::{line, MEASURED, SEED, WARM};
use exact_game_core::{Identity, Settings, Sim, Size, View, ViewId};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, SampleCount,
    Size as Extent, SubmissionId, SurfaceId, TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;
use std::time::{Duration, Instant};

/// The target's pixels.
pub const SIZE: [u32; 2] = [1280, 720];
/// The edge of a cube in the scene, as exact2's `Mesh::cube(1.0)`.
pub const SIDE: f32 = 1.0;
const TARGET: u32 = 0;
/// The surface a scene presents to.
pub const SURFACE: SurfaceId = SurfaceId(TARGET);
const FENCE: u32 = 1;

/// What one frame cost and carried.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    /// Nanoseconds of `Renderer::advance`, `Renderer::frame`, and the
    /// executor's submission with the poll that collects its replies.
    pub advance: u64,
    pub frame: u64,
    pub submit: u64,
    /// Bytes the frame writes into buffers and textures, and its draws.
    pub bytes: u64,
    pub draws: u64,
    /// Pose slots the renderer wrote from the world in the frame.
    pub poses: u64,
    pub changed: u64,
    pub ranges: u64,
    /// This thread's CPU time over the three, which time blocked does not
    /// advance; zero where it is not read.
    pub cpu: u64,
}

pub use super::clocks::cpu;

/// A drawn scene, its renderer and a device: the reference executor's, or
/// another's that a caller made.
pub struct Scene<D: Device = WgpuDevice> {
    pub sim: Sim,
    pub view: View,
    pub renderer: Renderer,
    device: D,
    submitted: u64,
    changing: Option<u64>,
    target_desc: TextureDesc,
}

fn texture(width: u32, height: u32) -> TextureDesc {
    TextureDesc {
        size: Extent { width, height },
        format: TARGET_FORMAT,
        usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
        samples: SampleCount::One,
        layers: 0,
    }
}

/// The bytes a frame writes into buffers and textures.
pub fn written(frame: &Frame) -> u64 {
    let each = frame.commands.iter().map(|command| match command {
        Command::WriteBuffer { bytes, .. } | Command::WriteTexture(_, _, bytes, _, _) => {
            bytes.length as u64
        }
        _ => 0,
    });
    each.sum()
}

/// The draws a frame issues.
pub fn draws(frame: &Frame) -> u64 {
    let each = frame.commands.iter().filter(|command| {
        matches!(
            command,
            Command::Draw(..)
                | Command::DrawIndexed(..)
                | Command::DrawIndirect(..)
                | Command::DrawIndexedIndirect(..)
        )
    });
    each.count() as u64
}

/// A poll's replies, or the refusal or fault among them.
fn replies(replies: Vec<exact_gpu_device::Reply>) -> Result<Vec<ReplyBody>, String> {
    let mut out = Vec::new();
    for reply in replies {
        match reply.body {
            ReplyBody::Refused(refusal) => {
                return Err(format!(
                    "the device refuses command {}: {}",
                    refusal.command_index, refusal.reason
                ))
            }
            ReplyBody::Fault { reason, .. } => return Err(format!("the device faults: {reason}")),
            body => out.push(body),
        }
    }
    Ok(out)
}

/// The scene's world of `args`.
pub fn sim(args: DrawnArgs) -> Result<Sim, String> {
    if args.turning == super::Turning::SpinReads {
        Sim::new::<super::SpinReads>(args, SEED, Identity::default())
    } else {
        Sim::new::<Drawn>(args, SEED, Identity::default())
    }
    .map_err(|e| format!("the scene does not register: {e:?}"))
}

fn changing(args: DrawnArgs) -> Option<u64> {
    (args.turning == super::Turning::SpinReads).then_some(u64::from(args.cubes.n))
}

impl Scene {
    /// The scene of `args` with cubes `side` units across, on a view of `size`.
    pub fn new(args: DrawnArgs, side: f32, size: [u32; 2]) -> Result<Scene, String> {
        Self::with_sim(sim(args)?, side, size, false, changing(args))
    }

    fn with_sim(
        sim: Sim,
        side: f32,
        [width, height]: [u32; 2],
        lit: bool,
        changing: Option<u64>,
    ) -> Result<Scene, String> {
        let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default()))?;
        eprintln!("adapter: {:?}", device.adapter());
        let generation = device.generation();
        let extent = Extent { width, height };
        device.attach(SurfaceId(TARGET), Handle::new(TARGET, generation), extent)?;
        let mut renderer = Renderer::new(Capabilities::default(), generation, 1);
        if lit {
            super::lit::producers(&mut renderer, side);
        } else {
            renderer.add(cube(side));
        }
        Scene::from_parts(device, renderer, sim, [width, height], lit, changing)
    }
}

impl<D: Device> Scene<D> {
    /// The scene of `args` drawn by `renderer` on `device`, whose surface
    /// [`SURFACE`] is attached, on a view of `size`.
    pub fn on(
        device: D,
        renderer: Renderer,
        args: DrawnArgs,
        size: [u32; 2],
    ) -> Result<Scene<D>, String> {
        Self::from_parts(device, renderer, sim(args)?, size, false, changing(args))
    }

    fn from_parts(
        device: D,
        renderer: Renderer,
        sim: Sim,
        [width, height]: [u32; 2],
        lit: bool,
        changing: Option<u64>,
    ) -> Result<Scene<D>, String> {
        let generation = device.generation();
        let size = Size {
            width: width as f32,
            height: height as f32,
        };
        let view = View::new(ViewId(0), size, 1.0);
        let mut scene = Scene {
            sim,
            view: if lit { view.lit() } else { view },
            renderer,
            device,
            submitted: 0,
            changing,
            target_desc: texture(width, height),
        };
        let targets = Frame {
            commands: vec![
                Command::CreateTexture(Handle::new(TARGET, generation), scene.target_desc.clone()),
                Command::CreateTexture(Handle::new(FENCE, generation), texture(1, 1)),
            ],
            bytes: Vec::new(),
        };
        scene.submit(&targets)?;
        Ok(scene)
    }

    fn target(&self) -> PresentTarget {
        PresentTarget::Surface {
            surface: SurfaceId(TARGET),
            texture: Handle::new(TARGET, self.device.generation()),
        }
    }

    /// Submits a frame and polls once; a refusal or a fault is an error.
    fn submit(&mut self, frame: &Frame) -> Result<Vec<ReplyBody>, String> {
        self.submitted += 1;
        self.device.submit(SubmissionId(self.submitted), frame);
        replies(self.device.poll())
    }

    /// Submits `frame` and waits for its readback `id`: its bytes.
    fn read(&mut self, frame: &Frame, id: u64) -> Result<Vec<u8>, String> {
        let mut replies = self.submit(frame)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            for body in replies {
                if let ReplyBody::Readback { id: got, bytes, .. } = body {
                    if got == id {
                        return Ok(bytes);
                    }
                }
            }
            if Instant::now() > deadline {
                return Err("the device did not read back in twenty seconds".into());
            }
            std::thread::sleep(Duration::from_micros(50));
            replies = self::replies(self.device.poll())?;
        }
    }

    /// Waits until the GPU has finished every frame submitted.
    pub fn wait(&mut self) -> Result<(), String> {
        self.texture_bytes(FENCE).map(drop)
    }

    fn texture_bytes(&mut self, index: u32) -> Result<Vec<u8>, String> {
        let texture = Handle::new(index, self.device.generation());
        let id = self.submitted + 1;
        let frame = Frame {
            commands: vec![Command::ReadTexture { texture, into: id }],
            bytes: Vec::new(),
        };
        self.read(&frame, id)
    }

    /// One frame as a host draws one, at the last tick's poses, timed in parts,
    /// and the wait after it.
    pub fn frame(&mut self) -> Result<Reading, String> {
        let settings = Settings::default();
        let poses = self.renderer.counters().poses_written;
        let serial = self.sim.looks().serial();
        let cpu_before = cpu();
        let start = Instant::now();
        self.renderer
            .advance(&mut self.sim, &mut [&mut self.view], 1, &settings);
        let advance = start.elapsed().as_nanos() as u64;
        let start = Instant::now();
        let frame = self
            .renderer
            .frame(&self.sim, &self.view, 1.0, self.target());
        let framed = start.elapsed().as_nanos() as u64;
        let (bytes, draws) = (written(&frame), draws(&frame));
        let ranges = frame
            .commands
            .iter()
            .filter(|c| matches!(c, Command::WriteBuffer { .. }))
            .count() as u64;
        let changed = self
            .sim
            .looks()
            .changes(serial)
            .filter(|c| c.change() == exact_game_core::Change::Changed)
            .count() as u64;
        if let Some(n) = self.changing.filter(|_| serial != 0) {
            assert_eq!(changed, n, "every cube changes its look");
        }
        self.submitted += 1;
        let start = Instant::now();
        self.device.submit(SubmissionId(self.submitted), &frame);
        drop(frame);
        let replies = self.device.poll();
        let submit = start.elapsed().as_nanos() as u64;
        let cpu = cpu() - cpu_before;
        self::replies(replies)?;
        self.wait()?;
        Ok(Reading {
            advance,
            frame: framed,
            submit,
            bytes,
            draws,
            changed,
            ranges,
            poses: self.renderer.counters().poses_written - poses,
            cpu,
        })
    }

    /// As [`Scene::frame`], with the advance made by hand as `Renderer::advance`
    /// makes it, so the tick (input, the game's tick, the pose step, `present`)
    /// and the renderer's reading after it (the view's `view` and `sync`) are
    /// timed apart: their nanoseconds.
    pub fn split(&mut self) -> Result<[u64; 2], String> {
        let settings = Settings::default();
        let (renderer, view) = (&mut self.renderer, &mut self.view);
        let serial = self.sim.looks().serial();
        let mut synced = 0;
        let start = Instant::now();
        self.sim.advance_with(1, &settings, &mut |sim: &Sim| {
            let start = Instant::now();
            sim.view(view, &settings);
            renderer.sync(sim, &[&*view]);
            synced += start.elapsed().as_nanos() as u64;
        });
        let whole = start.elapsed().as_nanos() as u64;
        if let Some(n) = self.changing {
            assert_eq!(
                self.sim
                    .looks()
                    .changes(serial)
                    .filter(|c| c.change() == exact_game_core::Change::Changed)
                    .count() as u64,
                n
            );
        }
        let frame = self
            .renderer
            .frame(&self.sim, &self.view, 1.0, self.target());
        self.submit(&frame)?;
        self.wait()?;
        Ok([whole - synced, synced])
    }

    /// The last frame drawn again and read back: its RGBA bytes, rows top down.
    pub fn picture(&mut self) -> Result<Vec<u8>, String> {
        let mut frame = self
            .renderer
            .frame(&self.sim, &self.view, 1.0, self.target());
        let id = self.submitted + 1;
        let texture = Handle::new(TARGET, self.device.generation());
        let present = frame.commands.len() - 1;
        let read = Command::ReadTexture { texture, into: id };
        frame.commands.insert(present, read);
        self.read(&frame, id)
    }
}

/// One cell's readings on the reference executor.
pub fn cell(args: DrawnArgs) -> Result<(), String> {
    readings(Scene::new(args, SIDE, SIZE)?)
}

/// One cell's readings: the measured frames after the warm-up, each through
/// `Renderer::advance`, then as many again with the advance timed in its parts.
pub fn readings<D: Device>(mut scene: Scene<D>) -> Result<(), String> {
    for _ in 0..WARM {
        scene.frame()?;
    }
    let readings = (0..MEASURED)
        .map(|_| scene.frame())
        .collect::<Result<Vec<_>, _>>()?;
    let split = (0..MEASURED)
        .map(|_| scene.split())
        .collect::<Result<Vec<_>, _>>()?;
    let each = |f: fn(&Reading) -> u64| readings.iter().map(f).collect::<Vec<_>>();
    line("advance", each(|r| r.advance));
    line("frame", each(|r| r.frame));
    line("submit", each(|r| r.submit));
    line("whole", each(|r| r.advance + r.frame + r.submit));
    line("bytes", each(|r| r.bytes));
    line("draws", each(|r| r.draws));
    line("poses", each(|r| r.poses));
    line("changed", each(|r| r.changed));
    line("ranges", each(|r| r.ranges));
    line("cpu", each(|r| r.cpu));
    line("tick", split.iter().map(|s| s[0]));
    line("sync", split.iter().map(|s| s[1]));
    line("entities", [scene.sim.world().len()]);
    Ok(())
}

/// The scene after 600 ticks, each drawn, as the picture of its last tick.
pub fn coverage(args: DrawnArgs, side: f32, size: [u32; 2]) -> Result<Vec<u8>, String> {
    let mut scene = Scene::new(args, side, size)?;
    for _ in 0..600 {
        scene.frame()?;
    }
    assert_eq!(scene.sim.tick().0, 600, "600 ticks");
    scene.picture()
}
