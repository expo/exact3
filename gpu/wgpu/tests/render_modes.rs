#![cfg(not(target_arch = "wasm32"))]
use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;
#[path = "fixtures/render_modes.rs"]
mod fixtures;
use fixtures::*;
fn read(frame: &Frame) -> Vec<u8> {
    read_seeded(frame, false)
}
fn read_seeded(frame: &Frame, _seed: bool) -> Vec<u8> {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    #[cfg(debug_assertions)]
    if _seed {
        device.seed_depth_bias();
    }
    read_on(&mut device, frame)
}
fn read_on(device: &mut WgpuDevice, frame: &Frame) -> Vec<u8> {
    device.submit(SubmissionId(11), frame);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        for reply in device.poll() {
            assert_eq!((reply.submission, reply.generation), (SubmissionId(11), 1));
            match reply.body {
                ReplyBody::Readback { bytes, .. } => return bytes,
                ReplyBody::Refused(r) => panic!("{r:?}"),
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline);
    }
}
fn color(bytes: &[u8], expected: [u8; 4]) -> bool {
    bytes.len() == 256 && bytes.chunks_exact(4).all(|p| p == expected)
}
#[test]
fn four_sample_draw_resolves_and_reads_back() {
    assert!(color(
        &read(&frame(SampleCount::Four, false, false)),
        [255, 0, 0, 255]
    ));
}
#[test]
fn two_sample_draw_resolves_where_granted() {
    match pollster::block_on(WgpuDevice::new_native_comparison(
        Capabilities::SAMPLE_COUNT_TWO,
    )) {
        Ok(mut device) => assert!(color(
            &read_on(&mut device, &frame(SampleCount::Two, false, false)),
            [255, 0, 0, 255]
        )),
        Err(reason) => {
            assert!(
                reason.starts_with("unavailable capability SampleCountTwo"),
                "{reason}"
            );
            eprintln!("{reason}");
        }
    }
}
#[test]
fn depth_only_draw_occludes_second_pass() {
    assert!(color(
        &read(&frame(SampleCount::One, true, false)),
        [0, 0, 255, 255]
    ));
}
#[test]
fn indexed_strip_draws_and_reads_back() {
    assert!(color(
        &read(&frame(SampleCount::One, false, true)),
        [255, 0, 0, 255]
    ));
}
#[test]
fn seeded_depth_only_does_not_write() {
    let mut f = frame(SampleCount::One, true, false);
    for c in &mut f.commands {
        if let Command::CreateRenderPipeline(h, d) = c
            && h.index == 1
        {
            d.depth.as_mut().unwrap().write = false;
        }
    }
    assert!(!color(&read(&f), [0, 0, 255, 255]));
}
#[test]
fn seeded_resolve_format_size_and_samples_are_refused() {
    for bad in 0..3 {
        let mut f = frame(SampleCount::Four, false, false);
        for c in &mut f.commands {
            if let Command::CreateTexture(h, d) = c
                && h.index == 1
            {
                match bad {
                    0 => d.format = Format::Bgra8Unorm,
                    1 => d.size.width = 4,
                    _ => d.samples = SampleCount::Four,
                }
            }
        }
        let err = validate(&f, &ResourceTable::new(1, Capabilities::default())).unwrap_err();
        assert!(err.reason.contains("resolve"), "{err:?}");
    }
}
#[test]
fn seeded_strip_missing_or_mismatched_index_is_refused() {
    for index in [None, Some(IndexFormat::Uint32)] {
        let mut f = frame(SampleCount::One, false, true);
        for c in &mut f.commands {
            if let Command::CreateRenderPipeline(_, d) = c {
                d.strip_index = index;
            }
        }
        assert!(
            validate(&f, &ResourceTable::new(1, Capabilities::default()))
                .unwrap_err()
                .reason
                .contains("strip index")
        );
    }
}
#[test]
fn seeded_pass_omits_resolve_write() {
    let mut f = frame(SampleCount::Four, false, false);
    for c in &mut f.commands {
        if let Command::BeginRenderPass(p) = c {
            p.colors[0].resolve = None;
        }
    }
    assert!(!color(&read(&f), [255, 0, 0, 255]));
}
#[test]
fn seeded_list_pipeline_declares_strip_index() {
    let mut f = frame(SampleCount::One, false, true);
    for c in &mut f.commands {
        if let Command::CreateRenderPipeline(_, d) = c {
            d.topology = Topology::TriangleList;
        }
    }
    assert!(
        validate(&f, &ResourceTable::new(1, Capabilities::default()))
            .unwrap_err()
            .reason
            .contains("strip index")
    );
}
#[test]
fn seeded_nonindexed_draw_declares_strip_index() {
    let mut f = frame(SampleCount::One, false, true);
    for c in &mut f.commands {
        if let Command::DrawIndexed(v, _, i) = c {
            *c = Command::Draw(v.clone(), i.clone());
        }
    }
    assert!(
        validate(&f, &ResourceTable::new(1, Capabilities::default()))
            .unwrap_err()
            .reason
            .contains("strip index")
    );
}

#[test]
fn depth_bias_moves_a_sloped_surface_through_the_depth_test() {
    if let Ok(path) = std::env::var("BIAS_RECORD") {
        let frames = [(0, 0.0), (0, 1.0), (16_777_216, 0.0)]
            .map(|(constant, slope)| {
                encode(&biased(constant, slope))
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            })
            .join("\n");
        std::fs::write(path, frames).unwrap();
    }
    assert_eq!(&read(&biased(0, 1.0))[24..28], &[255, 0, 0, 255]);
    assert_eq!(&read(&biased(16_777_216, 0.0))[24..28], &[255, 0, 0, 255]);
    assert_eq!(&read(&biased(0, 0.0))[24..28], &[0, 0, 255, 255]);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_executor_dropping_depth_bias_is_refused() {
    for (constant, slope) in [(0, 1.0), (16_777_216, 0.0)] {
        assert_ne!(
            &read_seeded(&biased(constant, slope), true)[24..28],
            &[255, 0, 0, 255]
        );
    }
}
#[test]
fn hostile_depth_bias_is_refused_before_execution() {
    for slope in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let refusal = validate(
            &biased(0, slope),
            &ResourceTable::new(1, Capabilities::default()),
        )
        .unwrap_err();
        assert!(refusal.reason.contains("nonfinite depth bias"));
    }
}
