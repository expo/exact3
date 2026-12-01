//! A baked pair of triangles, one with mirrored UVs, under an orthographic camera.
#![cfg(not(target_arch = "wasm32"))]
use crate::device;
use crate::integral;
#[path = "material_maps/scene.rs"]
mod scene;
#[path = "material_maps/triangle.rs"]
mod triangle;
use exact_game_asset::Kind;
use exact_game_asset_bake::{bake, Inputs, Memo, Named, Seeds};
use exact_gpu_device::{Command, Frame};
use triangle::Triangle;
#[derive(Clone, Copy)]
enum Surface {
    Front,
    Tilted,
    Back,
    ConstantUv,
    Overridden,
}

fn frames(surface: Surface) -> (Frame, Frame, [Triangle; 2]) {
    frames_recording(surface, None)
}

fn frames_recording(
    surface: Surface,
    record: Option<&std::path::Path>,
) -> (Frame, Frame, [Triangle; 2]) {
    let pictures = [
        "base.png",
        "normal.png",
        "metal-rough.png",
        "emission.png",
        "occlusion.png",
    ]
    .map(|name| {
        (
            name.to_string(),
            std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/material_maps")
                    .join(name),
            )
            .unwrap(),
        )
    });
    let mut files = Vec::from(pictures);
    let source = match surface {
        Surface::Tilted => include_str!("material_maps/tilted.glb.hex"),
        _ => include_str!("material_maps/plane.glb.hex"),
    };
    let mut glb: Vec<u8> = source
        .lines()
        .flat_map(|line| line.as_bytes().chunks_exact(2))
        .map(|byte| u8::from_str_radix(std::str::from_utf8(byte).unwrap(), 16).unwrap())
        .collect();
    // The generator orders the GLB buffer views as positions, normals, UVs and indices.
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let bin = &mut glb[28 + json_len..];
    match surface {
        Surface::Front | Surface::Tilted | Surface::Overridden => {}
        Surface::Back => {
            for normal in bin[72..144].chunks_exact_mut(12) {
                normal[8..12].copy_from_slice(&(-1.0f32).to_le_bytes());
            }
            for triangle in bin[192..204].chunks_exact_mut(6) {
                triangle.swap(2, 4);
            }
        }
        Surface::ConstantUv => {
            for component in bin[144..192].chunks_exact_mut(4) {
                component.copy_from_slice(&0.25f32.to_le_bytes());
            }
        }
    }
    let triangles = std::array::from_fn(|i| Triangle::read(bin, i));
    files.push(("plane.glb".into(), glb));
    let inputs = Inputs {
        root: "art".into(),
        files,
        declared: vec![],
        named: vec![Named {
            path: "plane.glb".into(),
            kind: Kind::Model,
            file: "scene".into(),
            line: 1,
        }],
        hz: 60,
    };
    let baked = bake(&inputs, &Memo::default(), Seeds::default()).unwrap();
    if let Some(dir) = record {
        let mut bundle = (baked.catalogue.len() as u32).to_le_bytes().to_vec();
        bundle.extend(&baked.catalogue);
        for (digest, bytes) in &baked.records {
            bundle.extend(digest.to_le_bytes());
            bundle.extend((bytes.len() as u32).to_le_bytes());
            bundle.extend(bytes.iter());
        }
        std::fs::write(dir.join("material-maps.bin"), bundle).unwrap();
    }
    let (frame, steady) = scene::render(
        matches!(surface, Surface::Overridden),
        &baked.catalogue,
        |digest| {
            baked
                .records
                .iter()
                .find(|r| r.0 == digest)
                .unwrap()
                .1
                .to_vec()
        },
    );
    (frame, steady, triangles)
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let length = integral::dot(v, v).sqrt();
    v.map(|c| c / length)
}

fn reference(cell: usize, [x, y, z]: [f64; 3], surface: Surface) -> [f64; 3] {
    let srgb = |v: f64| ((v / 255.0 + 0.055) / 1.055).powf(2.4);
    // Rotate the light and view into the CPU lobe's +Y-normal convention.
    let tangent = unit([z, 0.0, -x]);
    let bitangent = [
        y * tangent[2],
        z * tangent[0] - x * tangent[2],
        -y * tangent[0],
    ];
    let local = |v| {
        [
            integral::dot(v, tangent),
            integral::dot(v, [x, y, z]),
            integral::dot(v, bitangent),
        ]
    };
    let (light, view) = (local(unit([0.4, 0.5, 1.])), local([0., 0., 1.]));
    let (g, b) = [(90., 35.), (180., 220.), (130., 180.), (220., 65.)][cell];
    let (base_factor, emission_factor, rough_factor, metal_factor) =
        if matches!(surface, Surface::Overridden) {
            ([0.2, 0.5, 0.8], [0.6, 0.3, 0.2], 0.5, 0.4)
        } else {
            ([0.7, 0.6, 0.5], [0.2, 0.1, 0.3], 0.9, 0.8)
        };
    let (rough, metal) = (rough_factor * g / 255., metal_factor * b / 255.);
    let ao = 1.0 + 0.7 * ([16., 90., 170., 240.][cell] / 255. - 1.);
    let emissive = [
        [40., 100., 180.],
        [20.; 3],
        [160., 60., 40.],
        [50., 160., 80.],
    ][cell];
    let (a, b) = integral::pair(rough, z);
    std::array::from_fn(|i| {
        let base = base_factor[i] * srgb([180., 140., 100.][i]);
        let ambient =
            (1. - metal) * (1. - (0.04 * a + b)) * base + (0.04 + (base - 0.04) * metal) * a + b;
        srgb(emissive[i]) * emission_factor[i]
            + 2. * integral::direct(light, view, base, metal, rough)
            + ao * 0.35 * ambient
    })
}

// These pixel centres hit mip texel centres at integer LOD. Trilinear sampling
// therefore reads one box average. Average the source bytes before mapping and
// normalizing; the 0.003 linear-RGB band includes UNORM and half-float rounding.
fn average_normal(image: &exact_game_asset_bake::png::Image, u: usize, v: usize) -> [f32; 3] {
    let side = image.width as usize;
    assert_eq!(image.width, image.height);
    assert_eq!(side % 16, 0);
    let span = side / 16;
    let mut sum = [0u32; 3];
    for y in v * span..(v + 1) * span {
        for x in u * span..(u + 1) * span {
            let at = 4 * (side * y + x);
            for (total, byte) in sum.iter_mut().zip(&image.rgba[at..at + 3]) {
                *total += u32::from(*byte);
            }
        }
    }
    sum.map(|s| s as f32 / (span * span) as f32)
}

fn agrees(float: &[u8], surface: Surface, triangles: &[Triangle; 2]) -> bool {
    let normals = exact_game_asset_bake::png::decode(
        include_bytes!("material_maps/normal.png"),
        Seeds::default(),
    )
    .unwrap();
    let mut agrees = true;
    for (x, y, cell, mirror) in [
        (2, 12, 0, false),
        (10, 13, 1, false),
        (1, 4, 2, false),
        (12, 2, 2, true),
        (5, 2, 3, true),
        (4, 12, 0, false),
    ] {
        let at = (16 * y + x) * 8;
        let drawn: [f64; 3] = std::array::from_fn(|c| {
            device::half(u16::from_le_bytes(
                float[at + 2 * c..at + 2 * c + 2].try_into().unwrap(),
            )) as f64
        });
        let cell = if matches!(surface, Surface::ConstantUv) {
            0
        } else {
            cell
        };
        let texel = average_normal(&normals, if mirror { 15 - x } else { x }, 15 - y);
        let normal = triangles[usize::from(mirror)].mapped_normal(texel);
        let computed = reference(cell, normal, surface);
        println!(
            "({x},{y}) cell {cell} mirrored {mirror} drawn {drawn:.5?} computed {computed:.5?}"
        );
        agrees &= drawn
            .iter()
            .zip(computed)
            .all(|(d, c)| (d - c).abs() <= 0.003);
    }
    agrees
}

#[test]
fn five_pictures_match_the_processor() {
    let record = std::env::var_os("MODEL_MAPS_RECORD").map(std::path::PathBuf::from);
    let (mut frame, _, triangles) = frames_recording(Surface::Front, record.as_deref());
    let images = device::draw(&mut device::device().unwrap(), std::slice::from_ref(&frame));
    assert!(
        agrees(&images[1], Surface::Front, &triangles),
        "material cells differ from the CPU reference"
    );
    if let Some(dir) = record {
        frame.commands.pop().expect("float readback");
        std::fs::write(
            dir.join("material-maps.frame"),
            exact_gpu_device::encode(&frame),
        )
        .unwrap();
        std::fs::write(dir.join("material-maps.rgba"), &images[0]).unwrap();
    }
    let pin: Vec<_> = include_str!("material_maps/frame.hex")
        .lines()
        .flat_map(|line| line.as_bytes().chunks_exact(2))
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect();
    assert_eq!(images[0].len(), pin.len());
    assert!(images[0].iter().zip(pin).all(|(&a, b)| a.abs_diff(b) <= 2));
}

#[cfg(debug_assertions)]
#[test]
fn the_five_picture_frame_samples_only_catalogued_layers() {
    let (mut frame, _, _) = frames(Surface::Front);
    let expected = device::draw(&mut device::device().unwrap(), std::slice::from_ref(&frame));
    device::recolour_placeholders(&mut frame, 4);
    assert_eq!(
        device::draw(&mut device::device().unwrap(), &[frame]),
        expected
    );
}

#[test]
fn the_tilted_triangle_matches_the_processor() {
    let (frame, _, triangles) = frames(Surface::Tilted);
    let read = device::draw(&mut device::device().unwrap(), &[frame]);
    assert!(agrees(&read[1], Surface::Tilted, &triangles));
}

#[test]
fn back_faces_constant_uvs_and_instance_overrides_match_the_processor() {
    for surface in [Surface::Back, Surface::ConstantUv, Surface::Overridden] {
        let (frame, _, triangles) = frames(surface);
        let read = device::draw(&mut device::device().unwrap(), &[frame]);
        assert!(agrees(&read[1], surface, &triangles));
    }
}

// Change the registered module after assembly so the same pipelines, records,
// textures, draw and readback exercise each mutation.
fn change_shader(frame: &mut Frame, change: impl FnOnce(&str) -> String) {
    for command in &mut frame.commands {
        if let Command::CreateShaderModule(_, source, _) = command {
            let text = std::str::from_utf8(
                &frame.bytes[source.offset as usize..(source.offset + source.length) as usize],
            )
            .unwrap();
            if text.contains("fn model_normal(") {
                let changed = change(text);
                assert_ne!(changed, text);
                source.offset = frame.bytes.len() as u32;
                source.length = changed.len() as u32;
                frame.bytes.extend(changed.bytes());
                return;
            }
        }
    }
    panic!("model shader missing from the frame");
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "the complete set of material picture mutations runs hourly"]
fn each_material_fault_is_refused_by_the_processor() {
    let (frame, _, triangles) = frames(Surface::Front);
    let cases = [
        (
            "normal gradients zero",
            "model_texel(in.uv, slot, dx, dy)",
            "model_texel(in.uv, slot, vec2f(0.0), vec2f(0.0))",
        ),
        ("base ignored", " * model_picture(in).rgb", ""),
        ("normal ignored", "if (slot == 0.0 ||", "if (slot >= 0.0 ||"),
        (
            "metal-rough ignored",
            "let mr = model_texel(in.uv, m[5].y, dx, dy);",
            "let mr = vec4f(1.0);",
        ),
        (
            "emission ignored",
            "m[1].rgb * model_texel(in.uv, m[5].z, dx, dy).rgb",
            "m[1].rgb",
        ),
        (
            "occlusion ignored",
            "ambient * l[4].w * m[5].w",
            "ambient * l[4].w",
        ),
        (
            "metal and roughness swapped",
            "let mr = model_texel(in.uv, m[5].y, dx, dy);",
            "let mr = model_texel(in.uv, m[5].y, dx, dy).rbga;",
        ),
        ("occluded sun", "alpha) * sun;", "alpha) * sun * m[5].w;"),
        (
            "normal green flipped",
            "scale * sample.y",
            "-scale * sample.y",
        ),
        ("mirror lost", "sign(handed) * scale", "scale"),
        ("normal scale ignored", "m[5].x, m[6].x", "m[5].x, 1.0"),
        (
            "occlusion strength ignored",
            "dx, dy).r, m[6].y",
            "dx, dy).r, 1.0",
        ),
    ];
    for (label, from, to) in cases {
        let mut broken = frame.clone();
        change_shader(&mut broken, |s| s.replace(from, to));
        let read = device::draw(&mut device::device().unwrap(), &[broken]);
        assert!(
            !agrees(&read[1], Surface::Front, &triangles),
            "{label} escaped"
        );
        println!("refused {label}");
    }
    let mut broken = frame;
    for cmd in &mut broken.commands {
        if let Command::CreateMipTexture(_, desc, _) = cmd {
            if desc.format == exact_gpu_device::Format::Rgba8Unorm {
                desc.format = exact_gpu_device::Format::Rgba8UnormSrgb;
            }
        }
    }
    let read = device::draw(&mut device::device().unwrap(), &[broken]);
    assert!(
        !agrees(&read[1], Surface::Front, &triangles),
        "sRGB data escaped"
    );
    println!("refused sRGB data");

    let (tilted, _, triangles) = frames(Surface::Tilted);
    for (label, projection) in [
        ("projection dropped", "let t = du;"),
        ("projection sign flipped", "let t = du + n * dot(n, du);"),
    ] {
        let mut broken = tilted.clone();
        change_shader(&mut broken, |s| {
            s.replace("let t = du - n * dot(n, du);", projection)
        });
        let read = device::draw(&mut device::device().unwrap(), &[broken]);
        assert!(
            !agrees(&read[1], Surface::Tilted, &triangles),
            "{label} escaped"
        );
        println!("refused {label}");
    }
}

// At fixed geometry and catalogue, clear four descriptors in the real uploaded
// material. The specialized fragment has these four slots compiled out.
#[test]
#[ignore = "paired material pipeline timing on a device"]
fn absent_slots_by_branch_and_by_pipeline() {
    use std::time::Instant;
    let (mut setup, steady, _) = frames(Surface::Front);
    let mut cleared = 0;
    for cmd in &setup.commands {
        if let Command::WriteBuffer { bytes, .. } = cmd {
            let range = bytes.offset as usize..(bytes.offset + bytes.length) as usize;
            for record in setup.bytes[range].chunks_exact_mut(128) {
                if record[96..100] == 0.65f32.to_le_bytes()
                    && record[100..104] == 0.7f32.to_le_bytes()
                {
                    record[80..96].fill(0);
                    cleared += 1;
                }
            }
        }
    }
    assert_eq!(cleared, 1);
    let mut specialized = setup.clone();
    change_shader(&mut specialized, |s| {
        s.replace("model_texel(in.uv, m[5].y, dx, dy)", "vec4f(1.0)")
            .replace("model_texel(in.uv, m[5].z, dx, dy)", "vec4f(1.0)")
            .replace("model_texel(in.uv, m[5].w, dx, dy)", "vec4f(1.0)")
            .replace(
                "model_normal(in, front, m[5].x, m[6].x)",
                "lit_normal(in, front)",
            )
    });
    let mut devices = [device::device().unwrap(), device::device().unwrap()];
    let a = device::draw(&mut devices[0], &[setup]);
    let b = device::draw(&mut devices[1], &[specialized]);
    assert_eq!(a, b);
    for pair in 0..8 {
        let mut us = [0.0; 2];
        for i in [pair % 2, 1 - pair % 2] {
            let start = Instant::now();
            for _ in 0..32 {
                device::draw(&mut devices[i], std::slice::from_ref(&steady));
            }
            us[i] = start.elapsed().as_secs_f64() * 1e6 / 32.;
        }
        println!(
            "absent slots pair {pair}: branch {:.2} us, specialized {:.2} us",
            us[0], us[1]
        );
    }
}
