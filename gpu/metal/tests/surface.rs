#![cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../../wgpu/tests/fixtures/render_modes.rs"]
mod modes;
#[allow(dead_code)]
mod support;
use exact_gpu_device::*;
use exact_gpu_metal::{MetalDevice, MetalSurfaceConfig};
use objc2_quartz_core::CAMetalLayer;
use std::time::{Duration, Instant};
use support::{bake, replay};

const SURFACE: SurfaceId = SurfaceId(3);
const TEX: Handle<Texture> = Handle::new(0, 1);

fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}
fn present() -> Command {
    Command::Present {
        target: PresentTarget::Surface {
            surface: SURFACE,
            texture: TEX,
        },
    }
}
fn clear() -> Command {
    Command::BeginRenderPass(PassDesc {
        pass: 4,
        reads: vec![],
        depth: None,
        colors: vec![ColorAttachment {
            view: Handle::new(0, 1),
            resolve: None,
            store: Store::Store,
            load: ColorLoad::Clear([Scalar::new(1.0); 4]),
        }],
    })
}
fn setup() -> (MetalDevice, objc2::rc::Retained<CAMetalLayer>) {
    setup_at(256)
}

fn setup_at(side: u32) -> (MetalDevice, objc2::rc::Retained<CAMetalLayer>) {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    let layer = CAMetalLayer::new();
    let config = MetalSurfaceConfig {
        width: side,
        height: side,
        format: Format::Bgra8UnormSrgb,
        allows_next_drawable_timeout: true,
    };
    d.attach_metal_layer(SURFACE, layer.clone(), config)
        .unwrap();
    assert_eq!(
        layer.pixelFormat(),
        objc2_metal::MTLPixelFormat::BGRA8Unorm_sRGB
    );
    assert!(layer.device().is_some() && layer.colorspace().is_some());
    assert!(layer.allowsNextDrawableTimeout() && !layer.framebufferOnly());
    assert_eq!(
        (layer.drawableSize().width, layer.drawableSize().height),
        (f64::from(side), f64::from(side))
    );
    replay(
        &mut d,
        &[frame(vec![
            Command::CreateTexture(
                TEX,
                TextureDesc {
                    size: Size {
                        width: side,
                        height: side,
                    },
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    format: config.format,
                    layers: 0,
                },
            ),
            Command::CreateTextureView(Handle::new(0, 1), TEX),
        ])],
    );
    (d, layer)
}

#[test]
fn layer_presents_on_the_frame_command_buffer() {
    let (mut d, layer) = setup();
    assert!(!d.metal_surface(SURFACE).unwrap().first_picture_presented());
    let mut pipeline = modes::frame(SampleCount::One, false, false);
    pipeline.commands.retain_mut(|c| match c {
        Command::CreateRenderPipeline(_, p) => {
            p.targets[0].format = Format::Bgra8UnormSrgb;
            true
        }
        Command::CreateShaderModule(..) | Command::CreatePipelineLayout(..) => true,
        _ => false,
    });
    let rec = bake(&[pipeline]);
    d.register_shaders(rec.metal_variants).unwrap();
    replay(&mut d, &rec.frames);
    // Exercise the display-link handoff once, then let the layer provide drawables.
    d.supply_next_drawable(
        SURFACE,
        layer.nextDrawable().expect("headless layer drawable"),
    )
    .unwrap();
    let draw = frame(vec![
        clear(),
        Command::SetPipeline(Handle::new(0, 1)),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
        present(),
    ]);
    let present_only = frame(vec![present()]);
    let mut submit = |f: &Frame| {
        #[cfg(debug_assertions)]
        d.reset_counters();
        let replies = replay(&mut d, std::slice::from_ref(f));
        assert!(
            !replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
        );
        #[cfg(debug_assertions)]
        {
            let c = d.counters();
            assert_eq!(
                c.draws,
                u64::from(matches!(
                    f.commands.first(),
                    Some(Command::BeginRenderPass(_))
                ))
            );
            assert_eq!(
                (
                    c.command_buffers_created,
                    c.command_buffers_committed,
                    c.events_signaled,
                    c.presents,
                    c.presents_skipped
                ),
                (1, 1, 1, 1, 0)
            );
        }
    };
    let start = Instant::now();
    for _ in 0..10 {
        submit(&draw);
    }
    let average = start.elapsed() / 10;
    let n = 600;
    for _ in 10..n {
        submit(&draw);
    }
    for _ in 0..n {
        submit(&present_only);
    }
    println!("CAMetalLayer warmup {average:?}/frame, {n} drawn and {n} present-only frames");
    let deadline = Instant::now() + Duration::from_secs(2);
    while !d.metal_surface(SURFACE).unwrap().first_picture_presented() {
        assert!(
            Instant::now() < deadline,
            "first picture was never presented"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    d.resize_metal_layer(SURFACE, 128, 64).unwrap();
    assert_eq!(
        (layer.drawableSize().width, layer.drawableSize().height),
        (128., 64.)
    );
    assert_refused(&mut d, frame(vec![present()]), "extent and format");
    let resized = Handle::new(1, 1);
    let replies = replay(
        &mut d,
        &[frame(vec![
            Command::CreateTexture(
                resized,
                TextureDesc {
                    size: Size {
                        width: 128,
                        height: 64,
                    },
                    format: Format::Bgra8UnormSrgb,
                    samples: SampleCount::One,
                    layers: 0,
                    usage: TextureUsage::RENDER_ATTACHMENT,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture: resized,
                },
            },
        ])],
    );
    assert!(
        !replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
    );
    d.detach_surface(SURFACE);
    assert!(d.resize_metal_layer(SURFACE, 256, 256).is_err());
}

#[test]
fn missing_drawable_commits_the_offscreen_pass() {
    let (mut d, _) = setup();
    d.supply_next_drawable(SURFACE, None).unwrap();
    #[cfg(debug_assertions)]
    d.reset_counters();
    let replies = replay(
        &mut d,
        &[frame(vec![
            clear(),
            Command::EndRenderPass,
            present(),
            Command::ReadTexture {
                texture: TEX,
                into: 8,
            },
        ])],
    );
    assert_eq!(
        replies
            .iter()
            .filter(|r| matches!(r.body, ReplyBody::PresentSkipped { surface: SURFACE }))
            .count(),
        1
    );
    assert!(replies.iter().any(
        |r| matches!(&r.body, ReplyBody::Readback { bytes, .. } if bytes == &vec![255; 256*256*4])
    ));
    #[cfg(debug_assertions)]
    {
        let c = d.counters();
        assert_eq!(
            (
                c.command_buffers_created,
                c.command_buffers_committed,
                c.events_signaled,
                c.presents,
                c.presents_skipped
            ),
            (1, 1, 1, 0, 1)
        );
    }
}
fn assert_refused(d: &mut MetalDevice, f: Frame, reason: &str) {
    #[cfg(debug_assertions)]
    d.reset_counters();
    d.submit(SubmissionId(9), &f);
    let replies = d.poll();
    let (current, earlier): (Vec<_>, Vec<_>) = replies
        .into_iter()
        .partition(|r| r.submission == SubmissionId(9));
    assert!(
        matches!(&current[..], [Reply { body: ReplyBody::Refused(r), .. }] if r.reason.contains(reason))
    );
    assert!(
        earlier
            .iter()
            .all(|r| matches!(r.body, ReplyBody::Presentation(_)))
    );
    #[cfg(debug_assertions)]
    assert_eq!(d.counters(), Default::default());
}

#[test]
fn double_present_and_detached_surface_are_refused() {
    let (mut d, _) = setup();
    assert_refused(&mut d, frame(vec![present(), present()]), "twice");
    d.detach_surface(SURFACE);
    assert_refused(&mut d, frame(vec![present()]), "not attached");
}

#[cfg(debug_assertions)]
#[test]
fn drawable_acquisition_follows_both_offscreen_passes() {
    let (mut d, layer) = setup();
    d.supply_next_drawable(SURFACE, layer.nextDrawable().unwrap())
        .unwrap();
    replay(
        &mut d,
        &[frame(vec![
            clear(),
            Command::EndRenderPass,
            present(),
            clear(),
            Command::EndRenderPass,
        ])],
    );
    let record = d.frame_record();
    assert_eq!(record.calls.encoders_opened, 4); // two passes, the snapshot, and the present copy
    assert_eq!(record.encoders_before_first_drawable, Some(3));
}

#[test]
fn unrelated_writes_and_known_missing_drawables_take_no_snapshot() {
    for side in [8, 64] {
        for missing in [false, true] {
            let (mut d, layer) = setup_at(side);
            let mut write = clear();
            if missing {
                d.supply_next_drawable(SURFACE, None).unwrap();
            } else {
                let other = Handle::new(1, 1);
                let view = Handle::new(1, 1);
                replay(
                    &mut d,
                    &[frame(vec![
                        Command::CreateTexture(
                            other,
                            TextureDesc {
                                size: Size {
                                    width: side,
                                    height: side,
                                },
                                samples: SampleCount::One,
                                usage: TextureUsage::RENDER_ATTACHMENT,
                                format: Format::Bgra8UnormSrgb,
                                layers: 0,
                            },
                        ),
                        Command::CreateTextureView(view, other),
                    ])],
                );
                let Command::BeginRenderPass(pass) = &mut write else {
                    unreachable!()
                };
                pass.colors[0].view = view;
                d.supply_next_drawable(SURFACE, layer.nextDrawable().unwrap())
                    .unwrap();
            }
            #[cfg(debug_assertions)]
            d.reset_counters();
            let start = Instant::now();
            let mut commands = vec![present()];
            for _ in 0..side {
                commands.extend([write.clone(), Command::EndRenderPass]);
            }
            let replies = replay(&mut d, &[frame(commands)]);
            assert!(
                replies
                    .iter()
                    .any(|r| matches!(r.body, ReplyBody::Committed))
            );
            assert_eq!(
                replies
                    .iter()
                    .filter(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
                    .count(),
                usize::from(missing)
            );
            #[cfg(debug_assertions)]
            {
                let count = d.counters();
                eprintln!(
                    "{side}px missing={missing}: {} snapshot allocations, {} commands scanned in {:?}",
                    count.allocations,
                    count.present_scan_commands,
                    start.elapsed()
                );
                assert_eq!(count.allocations, 0, "unexpected snapshot allocation");
                assert_eq!(count.presents, u64::from(!missing));
                assert_eq!(
                    count.present_scan_commands,
                    if missing { 0 } else { 2 * u64::from(side) }
                );
            }
            #[cfg(not(debug_assertions))]
            let _ = start;
        }
    }
}

#[test]
fn scaled_present_preserves_layer_drawable_size_and_refuses_oversized() {
    let (mut d, layer) = setup_at(64);
    let scaled = Handle::new(10, 1);
    d.supply_next_drawable(SURFACE, layer.nextDrawable().expect("headless drawable"))
        .unwrap();
    let replies = replay(
        &mut d,
        &[frame(vec![
            Command::CreateTexture(
                scaled,
                TextureDesc {
                    size: Size {
                        width: 48,
                        height: 48,
                    },
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    format: Format::Bgra8UnormSrgb,
                    layers: 0,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture: scaled,
                },
            },
        ])],
    );
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
            && !replies.iter().any(|r| matches!(
                r.body,
                ReplyBody::PresentSkipped { .. } | ReplyBody::Refused(_)
            )),
        "scaled present must commit without skipping: {replies:?}"
    );
    assert_eq!(
        (layer.drawableSize().width, layer.drawableSize().height),
        (64.0, 64.0),
        "scaled present must never mutate main-owned CAMetalLayer.drawableSize"
    );
    let too_big = Handle::new(11, 1);
    assert_refused(
        &mut d,
        frame(vec![
            Command::CreateTexture(
                too_big,
                TextureDesc {
                    size: Size {
                        width: 80,
                        height: 64,
                    },
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    format: Format::Bgra8UnormSrgb,
                    layers: 0,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture: too_big,
                },
            },
        ]),
        "extent and format",
    );
}
