//! Films the walk with no window: steps the game, draws each frame on this
//! machine's GPU at a multiple of the output size, averages it down, and writes
//! PPM frames that `ffmpeg` turns into a video.
//!
//! `cargo run --release -p exact-game-beechwood --example film -- --out <dir>
//!  [--size 1920x1080] [--ss 2] [--fps 30] [--seconds 0..15 | --at 2.5,9]`

use exact_game_beechwood::{producers, Beechwood, IDENTITY, SEED};
use exact_game_core::{Settings, Sim, Size, View, ViewId};
use exact_game_render_core::{Renderer, SampleCount, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, Size as GpuSize,
    SubmissionId, TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;

fn run(gpu: &mut WgpuDevice, serial: &mut u64, frame: &Frame) -> Vec<u8> {
    *serial += 1;
    gpu.submit(SubmissionId(*serial), frame);
    let wanted = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::ReadTexture { .. }))
        .count();
    let mut got: Vec<Vec<u8>> = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    loop {
        for reply in gpu.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => got.push(bytes),
                ReplyBody::Fault { reason, .. } => panic!("GPU fault: {reason}"),
                ReplyBody::Refused(r) => panic!("GPU refused: {r:?}"),
                _ => {}
            }
        }
        if got.len() >= wanted {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "GPU readback timeout");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    got.pop().unwrap_or_default()
}

/// Averages `ss` by `ss` blocks into one pixel each, as RGB.
fn shrink(rgba: &[u8], w: u32, h: u32, ss: u32) -> Vec<u8> {
    let (ow, oh) = (w / ss, h / ss);
    let mut out = Vec::with_capacity((ow * oh * 3) as usize);
    // Average in linear light: the readback is sRGB encoded.
    let to_linear: Vec<f32> = (0..256)
        .map(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
        .collect();
    let encode = |l: f32| -> u8 {
        let c = if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };
    for y in 0..oh {
        for x in 0..ow {
            let mut sum = [0.0f32; 3];
            for dy in 0..ss {
                for dx in 0..ss {
                    let i = (((y * ss + dy) * w + x * ss + dx) * 4) as usize;
                    for c in 0..3 {
                        sum[c] += to_linear[rgba[i + c] as usize];
                    }
                }
            }
            let n = (ss * ss) as f32;
            for s in sum {
                out.push(encode(s / n));
            }
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let out = arg("--out").unwrap_or_else(|| "beechwood-frames".into());
    let (width, height) = arg("--size")
        .and_then(|s| {
            let (a, b) = s.split_once('x')?;
            Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
        })
        .unwrap_or((1920, 1080));
    let ss: u32 = arg("--ss").and_then(|s| s.parse().ok()).unwrap_or(2);
    let fps: u32 = arg("--fps").and_then(|s| s.parse().ok()).unwrap_or(30);
    let times: Vec<f32> = if let Some(list) = arg("--at") {
        list.split(',').filter_map(|s| s.parse().ok()).collect()
    } else {
        let (a, b) = arg("--seconds")
            .and_then(|s| {
                let (a, b) = s.split_once("..")?;
                Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?))
            })
            .unwrap_or((0.0, 15.0));
        let n = ((b - a) * fps as f32).round() as u32;
        (0..n).map(|i| a + i as f32 / fps as f32).collect()
    };
    std::fs::create_dir_all(&out).expect("output directory");
    let (w, h) = (width * ss, height * ss);

    let started = std::time::Instant::now();
    let mut gpu = pollster::block_on(WgpuDevice::new(Capabilities::default())).expect("a GPU");
    let mut sim = Sim::new::<Beechwood>((), SEED, IDENTITY).expect("the game");
    let mut view = View::new(
        ViewId(0),
        Size {
            width: w as f32,
            height: h as f32,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, IDENTITY.logic);
    producers(&mut renderer);
    eprintln!("grown in {:.1} s", started.elapsed().as_secs_f32());
    let settings = Settings::default();
    let target = Handle::new(0, 1);
    let init = Frame {
        commands: vec![Command::CreateTexture(
            target,
            TextureDesc {
                size: GpuSize {
                    width: w,
                    height: h,
                },
                format: TARGET_FORMAT,
                usage: TextureUsage::RENDER_ATTACHMENT
                    | TextureUsage::TEXTURE_BINDING
                    | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        )],
        bytes: Vec::new(),
    };
    let mut serial = 0u64;
    run(&mut gpu, &mut serial, &init);
    let hz = exact_game_beechwood::path::HZ as f32;
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings);
    let mut at_tick = 1u64;
    for (n, t) in times.iter().enumerate() {
        let tick = ((t * hz).round() as u64).max(1);
        if tick > at_tick {
            renderer.advance(&mut sim, &mut [&mut view], tick - at_tick, &settings);
            at_tick = tick;
        }
        let begun = std::time::Instant::now();
        let mut frame = renderer.frame(&sim, &view, 1.0, PresentTarget::SharedTexture(target));
        frame.commands.insert(
            frame.commands.len().saturating_sub(1),
            Command::ReadTexture {
                texture: target,
                into: 1,
            },
        );
        let rgba = run(&mut gpu, &mut serial, &frame);
        assert_eq!(rgba.len(), (w * h * 4) as usize, "a whole frame read back");
        let rgb = shrink(&rgba, w, h, ss);
        let mut file = format!("P6\n{width} {height}\n255\n").into_bytes();
        file.extend_from_slice(&rgb);
        let name = if arg("--at").is_some() {
            format!("{out}/at-{t:05.2}.ppm")
        } else {
            format!("{out}/frame-{n:04}.ppm")
        };
        std::fs::write(&name, file).expect("a frame written");
        eprintln!("{name}: t={t:.2} tick={at_tick} in {:.0} ms", begun.elapsed().as_secs_f32() * 1000.0);
    }
}
