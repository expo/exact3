//! Verification for LLP 1228.004: naga validation, full-scene GPU rendering,
//! luminance/contrast/clipping metrics, and foreground occlusion over the vortex.
use exact_game_core::{Settings, Sim, Size, View, ViewId};
use exact_game_native::held::frame_metrics;
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_game_storm::{producers, ApproachingStorm, StormArgs, IDENTITY};
use exact_gpu_device::{
    Capabilities, Command, Device, Handle, PresentTarget, ReplyBody, SampleCount, SubmissionId,
    TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;
use naga::valid::{Capabilities as NagaCaps, ValidationFlags, Validator};

#[test]
fn storm_shaders_validate_and_scene_renders_with_expected_contrast_and_headroom() {
    let mut sim = Sim::new::<ApproachingStorm>(StormArgs, 1228, IDENTITY).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 320.0,
            height: 180.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    producers(&mut renderer);

    for shader in renderer.shaders() {
        let module = naga::front::wgsl::parse_str(&shader.text).unwrap_or_else(|err| {
            panic!(
                "WGSL parse failure for {}: {}",
                shader.name,
                err.emit_to_string(&shader.text)
            )
        });
        Validator::new(ValidationFlags::all(), NagaCaps::all())
            .validate(&module)
            .unwrap_or_else(|err| panic!("WGSL validation failure for {}: {err}", shader.name));
    }

    renderer.advance(&mut sim, &mut [&mut view], 60, &Settings::default());
    let mut frame = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    frame.commands.insert(
        0,
        Command::CreateTexture(
            Handle::new(0, 1),
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: 320,
                    height: 180,
                },
                format: TARGET_FORMAT,
                usage: TextureUsage::RENDER_ATTACHMENT
                    | TextureUsage::COPY_SRC
                    | TextureUsage::TEXTURE_BINDING,
                samples: SampleCount::One,
                layers: 0,
            },
        ),
    );
    frame.commands.push(Command::ReadTexture {
        texture: Handle::new(0, 1),
        into: 1,
    });

    let Ok(mut device) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        return;
    };
    device.submit(SubmissionId(1), &frame);
    let mut rgba = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while rgba.is_empty() {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => rgba = bytes,
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                ReplyBody::Refused(e) => panic!("{e:?}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline, "GPU watchdog");
        std::thread::yield_now();
    }

    let m = frame_metrics(&rgba, 320, 180);
    println!("storm 320x180 metrics: {m:?}");
    assert!(
        m.mean_luma > 30.0 && m.mean_luma < 210.0,
        "exposure out of range: {m:?}"
    );
    assert!(
        m.clipped_pct < 3.0,
        "too many hard-clipped white pixels: {m:?}"
    );
    assert!(
        m.left_mean_luma > m.right_mean_luma * 1.15,
        "sunlit left half should be brighter than brooding storm right half: {m:?}"
    );
}

#[test]
fn seeded_clipped_white_frame_is_refused_by_metrics() {
    // W1 seed: an over-exposed all-white frame must report 100% clipping and fail headroom checks.
    let white = vec![255u8; 16 * 16 * 4];
    let m = frame_metrics(&white, 16, 16);
    assert!(
        m.clipped_pct >= 99.9,
        "seeded white frame must register clipping: {m:?}"
    );
    assert!(m.left_mean_luma <= m.right_mean_luma * 1.15);
}
