#![cfg(target_os = "macos")]
#[path = "support/ffi.rs"]
mod ffi;
#[path = "support/first_frame.rs"]
mod first_frame;
use exact_gpu_device::*;
use exact_gpu_manifest::*;
use exact_gpu_metal::MetalDevice;
use exact_gpu_wgpu::WgpuDevice;
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn wgpu() -> WgpuDevice {
    let d = pollster::block_on(WgpuDevice::new(Default::default())).unwrap();
    eprintln!("wgpu adapter {}", d.adapter().name);
    d
}
fn checked(reply: &Reply) {
    assert!(
        !matches!(
            reply.body,
            ReplyBody::Refused(_) | ReplyBody::Fault { .. } | ReplyBody::DeviceLost { .. }
        ),
        "{reply:?}"
    );
}
fn block(d: &mut dyn Device, f: &Frame, n: u64, serial: &mut u64) -> [f64; 3] {
    let (mut cpu, mut wall) = (0, 0);
    for _ in 0..n {
        *serial += 1;
        let id = SubmissionId(*serial);
        let start = Instant::now();
        let t = ffi::thread_cpu_ns();
        d.submit(id, f);
        let replies = d.poll();
        cpu += ffi::thread_cpu_ns() - t;
        wall += start.elapsed().as_nanos() as u64;
        for r in &replies {
            checked(r);
        }
        assert!(
            replies
                .iter()
                .any(|r| r.submission == id && matches!(r.body, ReplyBody::Committed))
        );
    }
    [cpu, wall, wall.saturating_sub(cpu)].map(|t| t as f64 / (1000 * n) as f64)
}

#[test]
#[ignore = "run in release on an idle Mac, once per process"]
fn interleaved_frame_cpu() {
    const CHILD: &str = "EXACT_BAR_FRAME_CHILD";
    if std::env::var_os(CHILD).is_none() {
        for process in 1..=3 {
            println!("frame process {process}");
            let status = child("interleaved_frame_cpu")
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "frame process {process} failed");
        }
        return;
    }
    use exact_gpu_ring_fixture::case;
    let setup = case(1, 15, 0);
    let rec = exact_gpu_bake::rewrite_frames(
        std::slice::from_ref(&setup),
        MetalTarget::MacOs,
        MetalMathMode::DefaultFast,
    )
    .unwrap();
    let mut native = MetalDevice::new(Default::default()).unwrap();
    native.register_shaders(rec.metal_variants).unwrap();
    let mut oracle = wgpu();
    let mut serial = 0;
    block(&mut native, &rec.frames[0], 1, &mut serial);
    block(&mut oracle, &setup, 1, &mut serial);
    let mut devices: [&mut dyn Device; 2] = [&mut native, &mut oracle];
    for (name, frame) in [("steady", case(1, 17, 4)), ("heavy", case(1, 16, 2000))] {
        for d in &mut devices {
            block(*d, &frame, 100, &mut serial);
        }
        let mut samples = [vec![], vec![]];
        for k in 0..11 {
            for i in [k % 2, 1 - k % 2] {
                samples[i].push(block(devices[i], &frame, 50, &mut serial));
            }
        }
        for (executor, blocks) in ["metal", "wgpu"].into_iter().zip(samples) {
            let medians = [0, 1, 2].map(|col| {
                let mut values: Vec<_> = blocks.iter().map(|b| b[col]).collect();
                values.sort_by(f64::total_cmp);
                values[values.len() / 2]
            });
            println!("{name} {executor} CPU/wall/off-CPU us {medians:.5?}");
        }
    }
}

fn pipelines(nonce: u64) -> Frame {
    let layout = Handle::new(0, 1);
    let mut frame = Frame {
        bytes: b"vsfs".to_vec(),
        commands: vec![Command::CreatePipelineLayout(layout, vec![])],
    };
    for i in 0..24 {
        let k = nonce.wrapping_add(i);
        let (a, b) = (k as u32, (k >> 32) as u32);
        let source = format!("fn value(x:u32)->f32 {{ return f32((x ^ {a}u) * 1664525u + {b}u) * 2.3283064e-10; }}
            @vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {{return vec4f(value(i),0,0,1);}}
            @fragment fn fs(@builtin(position) p:vec4f)->@location(0) vec4f {{return vec4f(value(u32(p.x)),0,0,1);}}");
        let range = ByteRange {
            offset: frame.bytes.len() as u32,
            length: source.len() as u32,
        };
        frame.bytes.extend_from_slice(source.as_bytes());
        let shader = Handle::new(i as u32, 1);
        frame.commands.push(Command::CreateShaderModule(
            shader,
            range,
            Default::default(),
        ));
        frame.commands.push(Command::CreateRenderPipeline(
            Handle::new(i as u32, 1),
            PipelineDesc {
                layout,
                shader,
                vertex_entry: ByteRange {
                    offset: 0,
                    length: 2,
                },
                fragment_entry: Some(ByteRange {
                    offset: 2,
                    length: 2,
                }),
                vertices: vec![],
                targets: vec![ColorTarget {
                    format: Format::Rgba8Unorm,
                    blend: None,
                    write_mask: 15,
                }],
                depth: None,
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ));
    }
    frame
}
fn first(d: &mut impl Device, f: &Frame) -> Duration {
    let mut ready = BTreeSet::new();
    let start = Instant::now();
    d.submit(SubmissionId(1), f);
    loop {
        for r in d.poll() {
            checked(&r);
            if let ReplyBody::PipelineReady(h) = r.body {
                assert_eq!((r.submission, h.generation), (SubmissionId(1), 1));
                assert!(h.index < 24 && ready.insert(h.index));
                if ready.len() == 24 {
                    return start.elapsed();
                }
            }
        }
        assert!(start.elapsed() < Duration::from_secs(60));
    }
}
fn load_native(dir: &Path, device: &mut MetalDevice) -> Result<Frame, String> {
    let (frame, variants) = first_frame::load(dir);
    device.register_shaders(variants)?;
    Ok(frame)
}

fn launch(mode: &str, dir: &Path) {
    let elapsed = if mode == "wgpu" {
        let frame = decode(&fs::read(dir.join("source.frame")).unwrap()).unwrap();
        first(&mut wgpu(), &frame)
    } else {
        let archive = dir.join("pipelines.archive");
        let warm = mode == "warm";
        let mut d = MetalDevice::new(Default::default()).unwrap();
        let frame = load_native(dir, &mut d).unwrap();
        d.install_binary_archive(warm.then_some(archive.as_path()))
            .unwrap();
        let elapsed = first(&mut d, &frame);
        if !warm {
            d.save_binary_archive(&archive).unwrap();
            println!("archive {} bytes", fs::metadata(&archive).unwrap().len());
        }
        elapsed
    };
    println!(
        "{mode} 24 PipelineReady {:.6} ms",
        elapsed.as_secs_f64() * 1000.
    );
}

#[test]
#[ignore = "bakes unseen shaders and launches three release processes"]
fn first_frame_24_pipelines() {
    if let Ok(mode) = std::env::var("EXACT_BAR_LAUNCH") {
        let dir = std::env::var_os("EXACT_BAR_DIR").unwrap();
        launch(&mode, Path::new(&dir));
        return;
    }
    for process in 1..=3 {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64;
        let dir = std::env::temp_dir().join(format!("exact-pipelines-{nonce}"));
        fs::create_dir(&dir).unwrap();
        println!("pipeline process {process}");
        first_frame::prepare(&pipelines(nonce), &dir);
        for mode in ["cold", "warm", "wgpu"] {
            let status = child("first_frame_24_pipelines")
                .env("EXACT_BAR_LAUNCH", mode)
                .env("EXACT_BAR_DIR", &dir)
                .status()
                .unwrap();
            assert!(
                status.success(),
                "{mode} failed for pipeline process {process}; artifacts: {}",
                dir.display()
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn seeded_first_frame_loader_refuses_swapped_libraries() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target")
        .join(format!("exact-swap-{nonce}"));
    fs::create_dir(&dir).unwrap();
    first_frame::prepare(&pipelines(nonce), &dir);
    let (_, variants) = first_frame::load(&dir);
    let [a, b] = [&variants[0], &variants[1]].map(|v| first_frame::library(&dir, v.key));
    let (left, right) = (fs::read(&a).unwrap(), fs::read(&b).unwrap());
    assert_ne!(left, right);
    fs::write(a, right).unwrap();
    fs::write(b, left).unwrap();
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let result = load_native(&dir, &mut d);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(result.unwrap_err(), "Metal manifest SHA-256 mismatch");
    eprintln!("first-frame loader refused swapped libraries: Metal manifest SHA-256 mismatch");
}

fn child(test: &str) -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--ignored", "--exact", test, "--nocapture"]);
    command
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "requires MTL_CAPTURE_ENABLED=1 and a fresh EXACT_GPU_TRACE path"]
fn capture_counted_submissions() {
    let path = std::env::var_os("EXACT_GPU_TRACE").unwrap();
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let upload = exact_gpu_web_fixture::case(1, 3, 4096);
    block(&mut d, &exact_gpu_web_fixture::case(1, 2, 0), 1, &mut 0);
    d.reset_counters();
    let capture = ffi::start_capture(Path::new(&path));
    let empty = Frame {
        bytes: vec![],
        commands: vec![],
    };
    let mut serial = 1;
    block(&mut d, &upload, 3, &mut serial);
    block(&mut d, &empty, 3, &mut serial);
    capture.stopCapture();
    let calls = d.counters();
    assert_eq!(
        (
            calls.command_buffers_created,
            calls.command_buffers_committed
        ),
        (3, 3)
    );
    let trace = fs::read(Path::new(&path).join("capture")).unwrap();
    // Each captured SDK call has one return PC in its generated Rust binding.
    let nm = std::process::Command::new("xcrun")
        .args(["nm", "-C", "-n", "--defined-only", "-s", "__TEXT", "__text"])
        .arg(std::env::current_exe().unwrap())
        .output()
        .unwrap();
    assert!(nm.status.success());
    let slide = ffi::executable_slide();
    let symbols = std::str::from_utf8(&nm.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let (address, symbol) = line.split_once(' ').unwrap();
            (u64::from_str_radix(address, 16).unwrap() + slide, symbol)
        })
        .collect::<Vec<_>>();
    for (method, expected) in [
        (
            "MTLCommandQueue>::commandBuffer",
            calls.command_buffers_created,
        ),
        ("MTLCommandBuffer>::commit", calls.command_buffers_committed),
    ] {
        let spans: Vec<_> = symbols
            .windows(2)
            .filter(|w| w[0].1.ends_with(method))
            .map(|w| w[0].0..w[1].0)
            .collect();
        let count = trace
            .windows(8)
            .filter(|bytes| {
                let pc = u64::from_le_bytes((*bytes).try_into().unwrap());
                spans.iter().any(|span| span.contains(&pc))
            })
            .count();
        assert_eq!(count as u64, expected, "{method} stacks in Metal capture");
    }
}
