#![cfg(target_os = "macos")]
#[path = "support/atlas_overflow.rs"]
mod atlas_overflow;
#[path = "support/cpu.rs"]
mod cpu;
#[path = "support/device.rs"]
mod device;
#[path = "support/scenes.rs"]
mod scenes;
use device::*;
use exact_gpu_device::*;
use exact_gpu_manifest::*;
use exact_gpu_painter::*;
#[test]
fn simulator_bake_verifies() {
    let v = exact_gpu_bake::bake_metal(
        PAINTER_WGSL,
        &[vertex_layout()],
        MetalTarget::IosSimulator,
        MetalMathMode::Safe,
    )
    .unwrap();
    assert!(!v.metallib.is_empty());
    v.verify(
        MetalTarget::IosSimulator,
        BUFFER_LIMIT,
        TEXTURE_LIMIT,
        SAMPLER_LIMIT,
    )
    .unwrap();
    assert_eq!(v.key, shader().key);
}
struct Scene {
    name: &'static str,
    list: PaintList,
    edges: Vec<bool>,
    pixels: Vec<u8>,
    frames: Vec<(SubmissionId, Frame)>,
}
fn gallery() -> &'static [Scene] {
    static GALLERY: std::sync::OnceLock<Vec<Scene>> = std::sync::OnceLock::new();
    GALLERY.get_or_init(|| {
        let mut device = Recording {
            device: native(),
            frames: vec![],
        };
        let mut painter = Painter::new(shader().key, 100, SubmissionId(100));
        scenes::scenes()
            .into_iter()
            .enumerate()
            .map(|(i, (name, list))| {
                let i = i as u32;
                run(&mut device, SubmissionId(1), &canvas(i, 64, 64));
                painter
                    .replay(
                        &mut device,
                        Handle::new(i, 1),
                        Handle::new(i, 1),
                        64,
                        64,
                        &list,
                    )
                    .unwrap();
                let pixels = run(&mut device, SubmissionId(2), &read(i));
                Scene {
                    name,
                    edges: cpu::edge_pixels(&list, 64, 64),
                    list,
                    pixels,
                    frames: std::mem::take(&mut device.frames),
                }
            })
            .collect()
    })
}

#[test]
fn recorded_painter_frames_agree() {
    let mut wgpu = oracle();
    eprintln!("adapter {}", wgpu.adapter().name);
    let mut bytes = 0;
    for scene in gallery() {
        let mut expected = vec![];
        for (id, frame) in &scene.frames {
            baseline(frame).unwrap();
            expected = run(&mut wgpu, *id, frame)
        }
        assert_eq!(expected.len(), 64 * 64 * 4);
        assert_eq!(scene.pixels.len(), expected.len());
        assert_eq!(
            scene
                .pixels
                .iter()
                .zip(&expected)
                .filter(|(a, b)| a != b)
                .count(),
            0,
            "{}",
            scene.name
        );
        bytes += expected.len();
    }
    eprintln!("{bytes} GPU bytes compared");
}

#[test]
fn seeded_nonzero_first_instance_is_refused() {
    let mut device = native();
    for (id, frame) in &gallery()[0].frames {
        baseline(frame).unwrap();
        let mut changed = frame.clone();
        if let Some(Command::Draw(_, i)) = changed
            .commands
            .iter_mut()
            .find(|c| matches!(c, Command::Draw(..)))
        {
            i.start += 1;
            i.end += 1;
            assert_eq!(baseline(&changed), Err("first instance must be zero"));
            device.submit(*id, &changed);
            let replies = device.poll();
            assert!(
                matches!(
                    &replies[..],
                    [Reply { body: ReplyBody::Refused(r), .. }] if r.reason.contains("BaseInstance")
                ),
                "{replies:?}"
            );
            run(&mut device, *id, frame);
            return;
        }
        run(&mut device, *id, frame);
    }
    panic!("painter fixture has no draw to mutate");
}

fn cpu_parity(scale: u32, max_edge: u8) {
    let mut differences = vec![];
    let mut max = [0u8; 2];
    let mut worst_mean = 0.0f64;
    for scene in gallery() {
        let reference = cpu::reference(&scene.list, 64, 64, scale);
        let edges = &scene.edges;
        let mut worst = [0u8; 2];
        let mut sum = 0u64;
        for (j, (&a, b)) in scene.pixels.iter().zip(reference).enumerate() {
            let d = a.abs_diff(b);
            sum += u64::from(d);
            let bin = usize::from(edges[j / 4]);
            worst[bin] = worst[bin].max(d);
        }
        let mean = sum as f64 / scene.pixels.len() as f64;
        worst_mean = worst_mean.max(mean);
        if worst[0] > 1 || worst[1] > max_edge || mean > 4.0 {
            differences.push((scene.name, worst, mean))
        }
        for i in 0..2 {
            max[i] = max[i].max(worst[i])
        }
    }
    eprintln!("{scale}x tiny-skia maxima interior/edge={max:?} worst_mean={worst_mean:.3}");
    assert!(
        differences.is_empty(),
        "CPU interior/edge differences: {differences:?}"
    );
}
#[test]
fn native_resolution_cpu_parity() {
    // 1x tiny-skia 0.12.0 quantizes vertical AA to 4 subpixels (up to 64/255 step on
    // fractional edges, proven by native_reference_sampling_of_one_eighth_pixel);
    // interior pixels still agree within 1/255 and mean |delta| within 4/255.
    cpu_parity(1, 64)
}
#[test]
fn area_reduced_cpu_parity() {
    // 32x area-reduced tiny-skia eliminates 1x vertical quantization and matches
    // within 1 interior / 3 edge (measured: 1 interior / 2 edge).
    cpu_parity(32, 3)
}

#[test]
fn native_reference_sampling_of_one_eighth_pixel() {
    let mut list = PaintList::default();
    list.fill_rect(
        0.125,
        0.,
        1.,
        1.,
        Color {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        },
    );
    let p = Path::rect(0.125, 0., 1., 1.);
    let analytic = rasterize(&p, FillRule::NonZero, Transform::identity(), 2, 1).coverage(0, 0);
    let native = cpu::reference(&list, 2, 1, 1)[3];
    let resolved = cpu::reference(&list, 2, 1, 32)[3];
    eprintln!(
        "7/8 pixel: analytic={analytic}, native tiny-skia={native}, 32x tiny-skia={resolved}"
    );
    assert_eq!(analytic, (7. * 255_f32 / 8.).round() as u8);
    assert_eq!(native, 192);
    assert_eq!(resolved, analytic);
}

#[test]
fn pinned_browser_canvas_pixels() {
    let rgba: Vec<_> = include_str!("fixtures/chrome-158.0.8127.36.hex")
        .lines()
        .flat_map(|row| {
            assert_eq!(row.len(), 64 * 4 * 2);
            row.as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        })
        .collect();
    assert_eq!(rgba.len(), gallery().len() * 64 * 64 * 4);
    // LLP 1187 D6.4 Canvas 2D parity band in premultiplied RGBA (what reaches the display):
    // mean |delta| <= 4/255, <= 6% of pixels off by more than 32, and interior max <= 2/255.
    let mut failures = vec![];
    let mut worst_mean = 0.0f64;
    let mut worst_pct = 0.0f64;
    let mut worst_interior = 0u8;
    for (scene, reference) in gallery().iter().zip(rgba.chunks_exact(64 * 64 * 4)) {
        let mut sum = 0u64;
        let mut off32 = 0usize;
        let mut interior = 0u8;
        let mut edge = 0u8;
        let pixels = scene.pixels.len() / 4;
        for (i, (bgra, exp)) in scene
            .pixels
            .chunks_exact(4)
            .zip(reference.chunks_exact(4))
            .enumerate()
        {
            let actual = [bgra[2], bgra[1], bgra[0], bgra[3]];
            let ea = u32::from(exp[3]);
            let expected = [
                ((u32::from(exp[0]) * ea + 127) / 255) as u8,
                ((u32::from(exp[1]) * ea + 127) / 255) as u8,
                ((u32::from(exp[2]) * ea + 127) / 255) as u8,
                exp[3],
            ];
            let mut px_max = 0u8;
            for (a, b) in actual.into_iter().zip(expected) {
                let d = a.abs_diff(b);
                sum += u64::from(d);
                px_max = px_max.max(d);
            }
            if px_max > 32 {
                off32 += 1;
            }
            if scene.edges[i] {
                edge = edge.max(px_max);
            } else {
                interior = interior.max(px_max);
            }
        }
        let mean = sum as f64 / (pixels * 4) as f64;
        let pct = 100.0 * off32 as f64 / pixels as f64;
        eprintln!(
            "Chrome 158 {:20} mean={mean:.3}/255 off>32={pct:.2}% interior_max={interior} edge_max={edge}",
            scene.name
        );
        worst_mean = worst_mean.max(mean);
        worst_pct = worst_pct.max(pct);
        worst_interior = worst_interior.max(interior);
        if mean > 4.0 || pct > 6.0 || interior > 2 {
            failures.push((scene.name, mean, pct, interior, edge));
        }
    }
    eprintln!(
        "Chrome 158.0.8127.36 summary: worst_mean={worst_mean:.3}/255 worst_off>32={worst_pct:.2}% worst_interior={worst_interior}"
    );
    assert!(
        failures.is_empty(),
        "browser parity failures (LLP 1187 D6.4 band mean<=4, off>32<=6%, interior<=2): {failures:?}"
    );
}
