use exact_game_core::{Entity, Owner};
use exact_game_id_pass::{
    audit_geometry_visibility, build_geometry_id_frame, rasterize_geometry_id, ExactVisibility,
    IdAlphaMask, IdBuffer, IdDrawItem, IdError, IdScene, IdVertex, OwnerRef, ProducerIdTable,
};
use exact_gpu_device::{validate, Capabilities, Device, ReplyBody, ResourceTable, SubmissionId};
use exact_gpu_wgpu::WgpuDevice;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn entity(index: u32) -> Entity {
    Entity {
        index,
        generation: 1,
    }
}

fn quad(x0: f32, y0: f32, x1: f32, y1: f32, z: f32) -> (Vec<IdVertex>, Vec<u32>) {
    (
        vec![
            IdVertex {
                position: [x0, y0, z],
                uv: [0.0, 1.0],
            },
            IdVertex {
                position: [x1, y0, z],
                uv: [1.0, 1.0],
            },
            IdVertex {
                position: [x1, y1, z],
                uv: [1.0, 0.0],
            },
            IdVertex {
                position: [x0, y1, z],
                uv: [0.0, 0.0],
            },
        ],
        vec![0, 1, 2, 0, 2, 3],
    )
}

fn hollow_frame(z: f32) -> (Vec<IdVertex>, Vec<u32>) {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (x0, y0, x1, y1) in [
        (-0.8, 0.3, 0.8, 0.8),
        (-0.8, -0.8, 0.8, -0.3),
        (-0.8, -0.3, -0.3, 0.3),
        (0.3, -0.3, 0.8, 0.3),
    ] {
        let base = vertices.len() as u32;
        let (qv, qi) = quad(x0, y0, x1, y1, z);
        vertices.extend(qv);
        indices.extend(qi.into_iter().map(|i| base + i));
    }
    (vertices, indices)
}

#[test]
fn seeded_concave_hole_pick_hits_rear_object_and_exact_occlusion_ignores_bounding_box() {
    let mut table = ProducerIdTable::new();
    table.reserve_producer("mesh", 1, 16).unwrap();
    let frame_ent = entity(1);
    let rear_ent = entity(2);
    let frame_id = table
        .register("mesh", Owner::Entity(frame_ent), true)
        .unwrap();
    let rear_id = table
        .register("mesh", Owner::Entity(rear_ent), true)
        .unwrap();

    let (fv, fi) = hollow_frame(0.8);
    let (rv, ri) = quad(-0.2, -0.2, 0.2, 0.2, 0.4);
    let scene = IdScene {
        width: 64,
        height: 64,
        items: vec![
            IdDrawItem {
                id: frame_id,
                mvp: IDENTITY,
                vertices: fv,
                indices: fi,
                alpha_mask: None,
            },
            IdDrawItem {
                id: rear_id,
                mvp: IDENTITY,
                vertices: rv,
                indices: ri,
                alpha_mask: None,
            },
        ],
    };

    let buf = rasterize_geometry_id(&scene).unwrap();
    assert_eq!(
        buf.pick(32, 32, &table).unwrap().unwrap().owner,
        Owner::Entity(rear_ent)
    );
    assert_eq!(
        buf.pick(12, 32, &table).unwrap().unwrap().owner,
        Owner::Entity(frame_ent)
    );
    match audit_geometry_visibility(&scene, &buf, &table, OwnerRef::Entity(rear_ent)).unwrap() {
        ExactVisibility::Visible {
            visible_pixels,
            total_pixels,
            ..
        } => {
            assert!(visible_pixels > 0);
            assert_eq!(visible_pixels, total_pixels);
        }
        other => panic!("expected visible rear square through concave hole, got {other:?}"),
    }

    let (sv, si) = quad(-0.5, -0.5, 0.5, 0.5, 0.9);
    let occluded_scene = IdScene {
        width: 64,
        height: 64,
        items: vec![
            IdDrawItem {
                id: frame_id,
                mvp: IDENTITY,
                vertices: sv,
                indices: si,
                alpha_mask: None,
            },
            scene.items[1].clone(),
        ],
    };
    let occ_buf = rasterize_geometry_id(&occluded_scene).unwrap();
    match audit_geometry_visibility(
        &occluded_scene,
        &occ_buf,
        &table,
        OwnerRef::Entity(rear_ent),
    )
    .unwrap()
    {
        ExactVisibility::OccludedBy { occluders } => {
            assert_eq!(occluders.len(), 1);
            assert_eq!(occluders[0].0, Owner::Entity(frame_ent));
            assert!(occluders[0].1 > 0);
        }
        other => panic!("expected OccludedBy(frame_ent), got {other:?}"),
    }
}

#[test]
fn seeded_alpha_cutout_exposes_rear_owner() {
    let mut table = ProducerIdTable::new();
    table.reserve_producer("cutout", 1, 16).unwrap();
    let front = entity(10);
    let back = entity(11);
    let front_id = table
        .register("cutout", Owner::Entity(front), true)
        .unwrap();
    let back_id = table.register("cutout", Owner::Entity(back), true).unwrap();

    let mask = IdAlphaMask {
        width: 2,
        height: 2,
        alpha: vec![0, 255, 255, 255],
        cutoff: 128,
    };
    let (fv, fi) = quad(-1.0, -1.0, 1.0, 1.0, 0.9);
    let (bv, bi) = quad(-1.0, -1.0, 1.0, 1.0, 0.3);
    let scene = IdScene {
        width: 16,
        height: 16,
        items: vec![
            IdDrawItem {
                id: front_id,
                mvp: IDENTITY,
                vertices: fv,
                indices: fi,
                alpha_mask: Some(mask),
            },
            IdDrawItem {
                id: back_id,
                mvp: IDENTITY,
                vertices: bv,
                indices: bi,
                alpha_mask: None,
            },
        ],
    };
    let buf = rasterize_geometry_id(&scene).unwrap();
    assert_eq!(
        buf.pick(2, 2, &table).unwrap().unwrap().owner,
        Owner::Entity(back)
    );
    assert_eq!(
        buf.pick(12, 12, &table).unwrap().unwrap().owner,
        Owner::Entity(front)
    );
}

#[test]
fn seeded_invalid_geometry_refused_and_gpu_frame_validates_cleanly() {
    let bad_id_scene = IdScene {
        width: 8,
        height: 8,
        items: vec![IdDrawItem {
            id: 0,
            mvp: IDENTITY,
            vertices: Vec::new(),
            indices: Vec::new(),
            alpha_mask: None,
        }],
    };
    assert_eq!(
        build_geometry_id_frame(&bad_id_scene, 0, 1, 1),
        Err(IdError::ZeroId)
    );

    let (fv, fi) = hollow_frame(0.8);
    let (rv, ri) = quad(-0.2, -0.2, 0.2, 0.2, 0.4);
    let scene = IdScene {
        width: 32,
        height: 32,
        items: vec![
            IdDrawItem {
                id: 3,
                mvp: IDENTITY,
                vertices: fv,
                indices: fi,
                alpha_mask: None,
            },
            IdDrawItem {
                id: 7,
                mvp: IDENTITY,
                vertices: rv,
                indices: ri,
                alpha_mask: None,
            },
        ],
    };
    let frame = build_geometry_id_frame(&scene, 0, 1, 99).unwrap();
    let table = ResourceTable::new(1, Capabilities::default());
    validate(&frame, &table).expect("frame validates cleanly");

    // LLP 1233.000 D1.5: baked-key path validates cleanly and emits CreateBakedShaderModule.
    let sel = exact_game_id_pass::geometry_id_selection();
    assert_eq!(sel.name, "id-pass-geometry");
    assert_eq!(sel.words, vec![1, 1, 1]);
    assert_eq!(exact_game_id_pass::geometry_id_vertex_layouts().len(), 1);
    let baked_key = exact_gpu_device::ShaderKey([0x42; 32]);
    let baked_frame =
        exact_game_id_pass::build_geometry_id_frame_with_shader(&scene, 0, 1, 99, Some(baked_key))
            .expect("baked-key frame builds cleanly");
    exact_gpu_device::validate_native(&baked_frame, &table, |_, _| Ok(()))
        .expect("baked-key frame validates cleanly on native executor");
    assert!(baked_frame.commands.iter().any(|cmd| matches!(
        cmd,
        exact_gpu_device::Command::CreateBakedShaderModule(_, key, _) if *key == baked_key
    )));

    let Ok(mut dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        return;
    };
    dev.submit(SubmissionId(1), &frame);
    let mut readback = None;
    for _ in 0..10_000 {
        for reply in dev.poll() {
            if matches!(reply.body, ReplyBody::Readback { id: 99, .. }) {
                readback = Some(reply.body);
            }
        }
        if readback.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let body = readback.expect("wgpu ReadTexture reply");
    let gpu_buf = IdBuffer::from_readback(&body).expect("Rgba8Unorm GPU IdBuffer");
    let mut id_table = ProducerIdTable::new();
    id_table.reserve_producer("mesh", 1, 16).unwrap();
    for idx in 1..=7 {
        let id = id_table
            .register("mesh", Owner::Entity(entity(idx)), true)
            .unwrap();
        assert_eq!(id, idx);
    }
    assert_eq!(gpu_buf.pick(16, 16, &id_table).unwrap().unwrap().id, 7);
    assert_eq!(gpu_buf.pick(6, 16, &id_table).unwrap().unwrap().id, 3);
    assert_eq!(gpu_buf.pick(0, 0, &id_table).unwrap(), None);
}

#[test]
fn rasterizer_skips_overflowing_tiny_w_triangles_without_full_screen_scan() {
    // A finite triangle with tiny clip w = 1e-38 overflows inv_w = 1.0 / w to +inf,
    // yielding NaN/Inf screen coordinates and area. Rasterizer must skip it cleanly.
    let mut mvp = IDENTITY;
    mvp[3][3] = 1e-38;
    let scene = IdScene {
        width: 512,
        height: 512,
        items: vec![IdDrawItem {
            id: 1,
            mvp,
            vertices: vec![
                IdVertex {
                    position: [-0.5, -0.5, 0.5],
                    uv: [0.0, 0.0],
                },
                IdVertex {
                    position: [0.5, -0.5, 0.5],
                    uv: [1.0, 0.0],
                },
                IdVertex {
                    position: [0.0, 0.5, 0.5],
                    uv: [0.5, 1.0],
                },
            ],
            indices: vec![0, 1, 2],
            alpha_mask: None,
        }],
    };
    let buf = rasterize_geometry_id(&scene).expect("tiny-w triangle must not error or stall");
    let mut table = ProducerIdTable::new();
    table.reserve_producer("mesh", 1, 4).unwrap();
    table
        .register("mesh", Owner::Entity(entity(1)), true)
        .unwrap();
    assert_eq!(buf.pick(256, 256, &table).unwrap(), None);
}
