#![cfg(any(target_os = "macos", all(target_os = "ios", target_env = "sim")))]
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../../wgpu/tests/fixtures/render_modes.rs"]
mod modes;
#[allow(dead_code)]
mod support;
use exact_gpu_device::*;
use exact_gpu_metal::MetalDevice;
#[cfg(target_os = "macos")]
use support::bake;
#[cfg(any(target_os = "macos", debug_assertions))]
use support::replay;

fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}

fn attachment(samples: SampleCount, transient: bool) -> TextureDesc {
    TextureDesc {
        size: Size {
            width: 1170,
            height: 2532,
        },
        format: Format::Bgra8Unorm,
        usage: if transient {
            TextureUsage::RENDER_ATTACHMENT | TextureUsage::TRANSIENT
        } else {
            TextureUsage::RENDER_ATTACHMENT
        },
        samples,
        layers: 0,
    }
}

fn refused(d: &mut MetalDevice, f: Frame, reason: &str) {
    #[cfg(debug_assertions)]
    d.reset_counters();
    d.submit(SubmissionId(5), &f);
    let replies = d.poll();
    assert!(
        matches!(&replies[..], [Reply {body: ReplyBody::Refused(r), ..}] if r.reason.contains(reason)),
        "{replies:?}"
    );
    #[cfg(debug_assertions)]
    assert_eq!(d.counters(), Default::default());
}

#[test]
fn unaligned_bindings_keep_the_wire_contract_but_metal_refuses_before_creation() {
    for (kind, usage) in [
        (BindingKind::Uniform, BufferUsage::UNIFORM),
        (BindingKind::StorageRead, BufferUsage::STORAGE),
    ] {
        let buffer = Handle::new(0, 1);
        let layout = Handle::new(0, 1);
        let frame = frame(vec![
            Command::CreateBuffer(buffer, BufferDesc { size: 512, usage }),
            Command::CreateBindGroupLayout(
                layout,
                vec![BindingLayout {
                    binding: 0,
                    visibility: Stages::Vertex,
                    kind,
                }],
            ),
            Command::CreateBindGroup(
                Handle::new(0, 1),
                layout,
                vec![Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(buffer, 508, 4),
                }],
            ),
        ]);
        assert!(validate(&frame, &ResourceTable::new(1, Capabilities::default())).is_ok());
        let mut device = MetalDevice::new(Capabilities::default()).unwrap();
        refused(&mut device, frame, "Metal buffer binding offset alignment");
    }
}

#[test]
fn ungranted_attachments_are_refused_before_encoding() {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    for (desc, reason) in [
        (
            attachment(SampleCount::Four, true),
            "ungranted TransientAttachments",
        ),
        (
            attachment(SampleCount::Two, false),
            "ungranted SampleCountTwo",
        ),
    ] {
        refused(
            &mut d,
            frame(vec![Command::CreateTexture(Handle::new(0, 1), desc)]),
            reason,
        );
    }
    #[cfg(target_env = "sim")]
    assert!(MetalDevice::new(Capabilities::TRANSIENT_ATTACHMENTS).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn two_sample_resolve_follows_device_support() {
    use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};
    let supported = MTLCreateSystemDefaultDevice()
        .unwrap()
        .supportsTextureSampleCount(2);
    let two = MetalDevice::new(Capabilities::SAMPLE_COUNT_TWO);
    assert_eq!(two.is_ok(), supported);
    println!("Metal supportsTextureSampleCount(2) = {supported}");
    if let Ok(mut two) = two {
        let rec = bake(&[modes::frame(SampleCount::Two, false, false)]);
        two.register_shaders(rec.metal_variants).unwrap();
        assert!(replay(&mut two, &rec.frames).iter().any(|r| matches!(&r.body, ReplyBody::Readback {bytes,..} if *bytes == [255,0,0,255].repeat(64))));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn seeded_transient_texture_stored_is_refused() {
    let mut d = MetalDevice::new(Capabilities::TRANSIENT_ATTACHMENTS).unwrap();
    for (load, store) in [
        (ColorLoad::Clear([Scalar::new(0.); 4]), Store::Store),
        (ColorLoad::Load, Store::Discard),
    ] {
        let texture = Handle::new(0, 1);
        let view = Handle::new(0, 1);
        refused(
            &mut d,
            frame(vec![
                Command::CreateTexture(texture, attachment(SampleCount::Four, true)),
                Command::CreateTextureView(view, texture),
                Command::BeginRenderPass(PassDesc {
                    colors: vec![ColorAttachment {
                        view,
                        load,
                        store,
                        resolve: None,
                    }],
                    depth: None,
                    reads: vec![],
                    pass: 4,
                }),
                Command::EndRenderPass,
            ]),
            "transient color attachment",
        );
    }
}

#[cfg(target_os = "macos")]
fn measure(transient: bool) -> (u64, Vec<u8>) {
    let mut f = modes::frame(SampleCount::Four, false, true);
    let depth = Handle::new(2, 1);
    let depth_view = Handle::new(2, 1);
    let mut textures = vec![
        Command::CreateTexture(
            depth,
            TextureDesc {
                format: Format::Depth32Float,
                ..attachment(SampleCount::Four, transient)
            },
        ),
        Command::CreateTextureView(depth_view, depth),
    ];
    let mut setup = vec![];
    let mut pass = vec![];
    for mut c in f.commands.drain(..) {
        match &mut c {
            Command::CreateTexture(_, d) => {
                *d = attachment(d.samples, transient && d.samples != SampleCount::One);
                if d.samples == SampleCount::One {
                    d.usage = d.usage | TextureUsage::COPY_SRC;
                }
                textures.push(c);
            }
            Command::CreateTextureView(..) => textures.push(c),
            Command::CreateRenderPipeline(_, p) => {
                p.targets[0].format = Format::Bgra8Unorm;
                p.depth = Some(DepthState {
                    format: Format::Depth32Float,
                    write: true,
                    compare: Compare::Greater,
                    stencil: Default::default(),
                    bias_constant: 0,
                    bias_slope: Scalar::new(0.),
                });
                setup.push(c);
            }
            Command::BeginRenderPass(p) => {
                p.colors[0].store = Store::Discard;
                p.depth = Some(DepthAttachment {
                    view: depth_view,
                    load: DepthLoad::Clear(Scalar::new(0.)),
                    store: Store::Discard,
                });
                pass.push(c);
            }
            _ if pass.is_empty() => setup.push(c),
            _ => pass.push(c),
        }
    }
    let rec = bake(&[
        Frame {
            bytes: f.bytes,
            commands: setup,
        },
        frame(textures),
        frame(pass),
    ]);
    let mut d = MetalDevice::new(Capabilities::TRANSIENT_ATTACHMENTS).unwrap();
    d.register_shaders(rec.metal_variants).unwrap();
    replay(&mut d, &rec.frames[..1]);
    let before = d.current_allocated_size().unwrap();
    let replies = replay(&mut d, &rec.frames[1..]);
    let after = d.current_allocated_size().unwrap();
    for (index, expected) in [(0, transient), (2, transient), (1, false)] {
        assert_eq!(
            d.texture_storage_mode_is_memoryless(Handle::new(index, 1))
                .unwrap(),
            Some(expected)
        );
    }
    let bytes = replies
        .into_iter()
        .find_map(|r| match r.body {
            ReplyBody::Readback { bytes, .. } => Some(bytes),
            _ => None,
        })
        .unwrap();
    assert_eq!(bytes.len(), 1170 * 2532 * 4);
    assert!(
        bytes.chunks_exact(4).all(|p| p == [0, 0, 255, 255]),
        "reversed-depth red quad"
    );
    (after.checked_sub(before).unwrap(), bytes)
}

#[cfg(target_os = "macos")]
#[test]
fn transient_contents_stay_in_the_pass() {
    // currentAllocatedSize includes every Metal device user in this process. Isolate
    // the measurement from the harness's parallel upload and retirement fixtures.
    const CHILD: &str = "EXACT_METAL_ALLOCATION_SAMPLE";
    if std::env::var_os(CHILD).is_some() {
        let (ordinary, color) = measure(false);
        let (transient, other) = measure(true);
        assert!(
            color == other,
            "ordinary and memoryless resolve bytes differ"
        );
        let saving = ordinary.checked_sub(transient).unwrap();
        println!(
            "currentAllocatedSize private={ordinary} memoryless={transient} saved={saving} bytes"
        );
        assert!(saving >= 90_000_000);
        return;
    }
    for _ in 0..5 {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "transient_contents_stay_in_the_pass",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        println!(
            "{}",
            stdout
                .lines()
                .find(|line| line.starts_with("currentAllocatedSize "))
                .unwrap()
        );
    }
}

#[cfg(debug_assertions)]
mod calls {
    use super::*;
    use exact_gpu_metal::MetalCounters;

    fn create(i: u32, size: u64) -> Command {
        Command::CreateBuffer(
            Handle::new(i, 1),
            BufferDesc {
                size,
                usage: BufferUsage::COPY_DST,
            },
        )
    }
    fn upload(k: u32) -> Frame {
        Frame {
            commands: vec![Command::WriteBuffer {
                buffer: Handle::new(0, 1),
                offset: 0,
                bytes: ByteRange {
                    offset: 0,
                    length: k,
                },
            }],
            bytes: vec![42; k as usize],
        }
    }
    fn frame_law(c: MetalCounters, n: u64) -> bool {
        (
            c.command_buffers_created,
            c.command_buffers_committed,
            c.events_signaled,
        ) == (n, n, n)
    }
    fn counted(d: &mut MetalDevice, f: &Frame, n: u64) -> MetalCounters {
        d.reset_counters();
        let replies = replay(d, std::slice::from_ref(f));
        let c = d.counters();
        assert!(frame_law(c, n), "{c:?}");
        if n == 0 {
            assert!(matches!(
                &replies[..],
                [Reply {
                    body: ReplyBody::Committed,
                    ..
                }]
            ));
        }
        c
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn one_command_buffer_a_frame() {
        let mut d = MetalDevice::new(Capabilities::default()).unwrap();
        let mut f = modes::frame(SampleCount::One, false, false);
        let read = frame(vec![f.commands.pop().unwrap()]);
        let begin = f
            .commands
            .iter()
            .position(|c| matches!(c, Command::BeginRenderPass(_)))
            .unwrap();
        let draw = frame(f.commands.split_off(begin));
        f.commands.push(create(0, 4));
        let rec = bake(&[f, draw]);
        d.register_shaders(rec.metal_variants).unwrap();
        replay(&mut d, &rec.frames[..1]);
        let write = upload(4);
        for _ in 0..600 {
            assert_eq!(counted(&mut d, &rec.frames[1], 1).draws, 1);
            assert_eq!(counted(&mut d, &write, 1).upload_bytes_logical, 4);
            assert_eq!(counted(&mut d, &read, 1).allocations, 1);
        }
    }
    #[test]
    fn steady_uploads_follow_bytes_at_both_populations() {
        for population in [100, 6400] {
            for k in [64 << 10, 512 << 10] {
                let mut d = MetalDevice::new(Capabilities::default()).unwrap();
                let resources = (0..population)
                    .map(|i| create(i, if i == 0 { k.into() } else { 4 }))
                    .collect();
                assert_eq!(
                    counted(&mut d, &frame(resources), 0).allocations,
                    population.into()
                );
                let write = upload(k);
                d.hold_completion_at(Some(0));
                counted(&mut d, &write, 1);
                let retire = (population / 2..population)
                    .map(|i| Command::Destroy(Kind::Buffer, Handle::new(i, 1)))
                    .collect();
                assert_eq!(counted(&mut d, &frame(retire), 0).objects_retired, 0);
                for _ in 0..2 {
                    counted(&mut d, &write, 1);
                }
                d.hold_completion_at(None);
                d.reset_counters();
                let start = std::time::Instant::now();
                for _ in 0..100 {
                    replay(&mut d, std::slice::from_ref(&write));
                }
                let c = d.counters();
                eprintln!(
                    "{population} handles, {k} bytes per write, 100 writes in {:?}: {c:?}",
                    start.elapsed()
                );
                assert_eq!(
                    (c.allocations, c.staging_allocations, c.upload_bytes_logical),
                    (0, 0, 100 * u64::from(k))
                );
                assert_eq!(c.objects_retired, u64::from(population / 2));
                assert!(frame_law(c, 100));
            }
        }
    }
    #[test]
    fn texture_allocation_is_counted() {
        let mut d = MetalDevice::new(Capabilities::default()).unwrap();
        let h = Handle::new(0, 1);
        assert_eq!(d.texture_storage_mode_is_memoryless(h).unwrap(), None);
        let mut desc = attachment(SampleCount::One, false);
        desc.size = Size {
            width: 1,
            height: 1,
        };
        let actual = counted(&mut d, &frame(vec![Command::CreateTexture(h, desc)]), 1);
        assert_eq!(
            d.texture_storage_mode_is_memoryless(h).unwrap(),
            Some(false)
        );
        assert_eq!(actual.allocations, 1);
    }
}

#[test]
fn texture_capabilities_match_the_device_formats() {
    for caps in [
        Capabilities::TEXTURE_COMPRESSION_ASTC,
        Capabilities::TEXTURE_COMPRESSION_BC,
    ] {
        assert!(MetalDevice::new(caps).is_err());
    }
    use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};
    let four = MTLCreateSystemDefaultDevice()
        .unwrap()
        .supportsTextureSampleCount(4);
    assert_eq!(MetalDevice::new(Capabilities::default()).is_ok(), four);
}
