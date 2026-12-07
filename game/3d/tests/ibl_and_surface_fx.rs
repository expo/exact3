//! Opt-in image-based lighting (`Solids::ibl` / `EnvironmentMap`),
//! model texture mip LOD bias (`Solids::mip_lod_bias`), and backlit foliage
//! translucency (`Solids::translucency` / `ModelLook::translucency`).

use exact_game_3d::{
    Environment, EnvironmentMap, Fog, Material, MaterialId, ModelAssets, ModelLook, Shape, ShapeId,
    Solid, Solids, Sun, Vertex,
};
use exact_game_asset::catalogue::{self, Entry};
use exact_game_asset::model::{self, Material as ModelMaterial, Part, NONE};
use exact_game_asset::{Cells, Kind, Model, Place, Sampling, Shelf};
use exact_game_core::data::{fnv1a, Hasher};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
#[cfg(not(target_arch = "wasm32"))]
use exact_game_post::{Post, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::Renderer;
use exact_gpu_device::Capabilities;

fn eibl_bytes(
    width: u32,
    height: u32,
    max_range: f32,
    yaw: f32,
    sh: [[f32; 3]; 9],
    rgba: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(128 + rgba.len());
    out.extend_from_slice(b"EIBL");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&max_range.to_le_bytes());
    out.extend_from_slice(&yaw.to_le_bytes());
    for band in sh {
        for c in band {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out.extend_from_slice(rgba);
    out
}

fn sample_env_map(rgbm: [u8; 4], sh0: [f32; 3]) -> EnvironmentMap {
    let (w, h) = (32u32, 24u32);
    let mut sh = [[0.0f32; 3]; 9];
    sh[0] = sh0;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        rgba.extend_from_slice(&rgbm);
    }
    let bytes = eibl_bytes(w, h, 16.0, 0.25, sh, &rgba);
    EnvironmentMap::from_bytes(&bytes).expect("valid EIBL")
}

fn unit_quad() -> Shape {
    Shape {
        vertices: [
            (-1.0, -1.0, 0.0),
            (1.0, -1.0, 0.0),
            (1.0, 1.0, 0.0),
            (-1.0, 1.0, 0.0),
        ]
        .map(|(x, y, z)| Vertex::new(Vec3::new(x, y, z), Vec3::Z))
        .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
    }
}

fn minimal_model_assets() -> (ModelAssets, u64, Vec<u8>) {
    let mut vertices = Vec::with_capacity(4 * model::VERTEX);
    for [x, y, z] in [
        [-1.0f32, -1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
    ] {
        for f in [x, y, z, 0.0, 0.0, 1.0] {
            vertices.extend_from_slice(&f.to_le_bytes());
        }
        vertices.extend_from_slice(&u32::MAX.to_le_bytes());
        vertices.extend_from_slice(&0.0f32.to_le_bytes());
        vertices.extend_from_slice(&0.0f32.to_le_bytes());
    }
    let part = Part {
        vertices: [0, 4],
        indices: [0, 6],
        material: 0,
        bounds: [[-1.0, -1.0, 0.0], [1.0, 1.0, 0.0]],
    };
    let material = ModelMaterial {
        base: [1.0; 4],
        emissive: [0.0; 3],
        metallic: 0.0,
        roughness: 0.9,
        cutoff: 0.0,
        flags: 0,
        normal_scale: 1.0,
        occlusion_strength: 1.0,
        pictures: [[NONE, 0]; 5],
    };
    let node = model::Node {
        name: 0,
        parent: NONE,
        mesh: 0,
        matrix: [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
    };
    let mdl = model::write(
        &vertices,
        &[0, 1, 2, 0, 2, 3],
        &[part],
        &[material],
        &[node],
        &[],
    )
    .unwrap();
    let mut h = Hasher::new();
    h.bytes(&mdl);
    let digest = h.finish();
    let handle = Model::named("leaf.glb").0;
    let entry = Entry {
        handle,
        digest,
        group: fnv1a(b"g"),
        bytes: mdl.len() as u32,
        kind: Kind::Model,
        place: Place::Unplaced,
        sampling: Sampling::Nearest,
        border: 0,
        keepers: 0,
        layer: 0,
        origin: [0, 0],
        size: [4, 6],
        cells: Cells::Grid([1, 1]),
    };
    let cat = catalogue::write(0, [0, 0], &[entry], &[]);
    (
        ModelAssets::new(Shelf::default(), &cat).unwrap(),
        digest,
        mdl,
    )
}

#[test]
fn environment_map_round_trips_and_validates() {
    let map = sample_env_map([200, 150, 100, 128], [2.5, 1.5, 0.5]);
    assert_eq!((map.width, map.height), (32, 24));
    assert_eq!(map.max_range, 16.0);
    assert_eq!(map.yaw, 0.25);
    assert_eq!(map.irradiance_sh[0], [2.5, 1.5, 0.5]);
    assert_eq!(map.rgba.len(), 32 * 24 * 4);
}

#[test]
fn seeded_invalid_environment_map_and_mip_bias_are_refused() {
    let valid_rgba = vec![0u8; 32 * 24 * 4];
    let sh = [[0.0f32; 3]; 9];

    assert!(EnvironmentMap::from_bytes(b"NOPE").is_err());
    let mut bad_magic = eibl_bytes(32, 24, 16.0, 0.0, sh, &valid_rgba);
    bad_magic[0] = b'X';
    assert!(EnvironmentMap::from_bytes(&bad_magic).is_err());

    // Width too small (16 would make level-4 height 0) or not a multiple of 32.
    assert!(
        EnvironmentMap::from_bytes(&eibl_bytes(16, 12, 16.0, 0.0, sh, &vec![0; 16 * 12 * 4]))
            .is_err()
    );
    assert!(
        EnvironmentMap::from_bytes(&eibl_bytes(48, 36, 16.0, 0.0, sh, &vec![0; 48 * 36 * 4]))
            .is_err()
    );
    // Overflow width (0x6000_0000 * 3 would overflow u32) and > MAX_WIDTH must return Err, not panic.
    assert!(EnvironmentMap::from_bytes(&eibl_bytes(0x6000_0000, 0, 16.0, 0.0, sh, &[])).is_err());
    assert!(EnvironmentMap::from_bytes(&eibl_bytes(16_416, 12_312, 16.0, 0.0, sh, &[])).is_err());
    assert!(
        EnvironmentMap::from_bytes(&eibl_bytes(32, 16, 16.0, 0.0, sh, &vec![0; 32 * 16 * 4]))
            .is_err()
    );
    assert!(
        EnvironmentMap::from_bytes(&eibl_bytes(32, 24, 16.0, 0.0, sh, &valid_rgba[..16])).is_err()
    );

    assert!(EnvironmentMap::from_bytes(&eibl_bytes(32, 24, 0.0, 0.0, sh, &valid_rgba)).is_err());
    assert!(EnvironmentMap::from_bytes(&eibl_bytes(32, 24, -1.0, 0.0, sh, &valid_rgba)).is_err());
    assert!(
        EnvironmentMap::from_bytes(&eibl_bytes(32, 24, f32::NAN, 0.0, sh, &valid_rgba)).is_err()
    );
    assert!(
        EnvironmentMap::from_bytes(&eibl_bytes(32, 24, 16.0, f32::INFINITY, sh, &valid_rgba))
            .is_err()
    );
    let mut bad_sh = sh;
    bad_sh[4][2] = f32::NAN;
    assert!(
        EnvironmentMap::from_bytes(&eibl_bytes(32, 24, 16.0, 0.0, bad_sh, &valid_rgba)).is_err()
    );

    // Directly constructed invalid EnvironmentMap passed to Solids::ibl must panic.
    assert!(std::panic::catch_unwind(|| {
        let mut s = Solids::new();
        s.ibl(EnvironmentMap {
            irradiance_sh: sh,
            max_range: 0.0,
            width: 32,
            height: 24,
            yaw: 0.0,
            rgba: valid_rgba.clone(),
        });
    })
    .is_err());

    for bad_bias in [0.1f32, -4.1, f32::NAN, f32::NEG_INFINITY] {
        assert!(
            std::panic::catch_unwind(|| {
                let mut s = Solids::new();
                s.mip_lod_bias(bad_bias);
            })
            .is_err(),
            "mip_lod_bias accepted invalid value {bad_bias}"
        );
    }
}

#[test]
fn opt_in_shaders_preserve_baseline_and_select_distinct_text() {
    let shader_of = |configure: &dyn Fn(&mut Solids)| {
        let mut s = Solids::new();
        s.shape(unit_quad());
        s.material(Material::new([1.0; 3]));
        s.models(minimal_model_assets().0);
        configure(&mut s);
        let mut r = Renderer::new(Capabilities::default(), 1, 1);
        r.record_selections().unwrap();
        r.add(s);
        let text = r.shaders().pop().expect("solids shader").text;
        let selection = r.selections().pop().expect("solids selection");
        (text, selection)
    };

    let (base, base_sel) = shader_of(&|_| {});
    let (aniso, aniso_sel) = shader_of(&|s| s.anisotropy(8));
    assert_eq!(
        base, aniso,
        "anisotropy(8) must preserve baseline WGSL byte-for-byte"
    );
    assert_eq!(base_sel, aniso_sel);

    let (zero_bias, zero_sel) = shader_of(&|s| s.mip_lod_bias(0.0));
    assert_eq!(
        base, zero_bias,
        "mip_lod_bias(0.0) must preserve baseline WGSL byte-for-byte"
    );
    assert_eq!(base_sel, zero_sel);

    let (biased, biased_sel) = shader_of(&|s| s.mip_lod_bias(-0.55));
    let (more_biased, more_biased_sel) = shader_of(&|s| s.mip_lod_bias(-1.5));
    assert_ne!(base, biased);
    assert_ne!(base_sel, biased_sel);
    assert_eq!(biased, more_biased);
    assert_eq!(biased_sel, more_biased_sel);
    assert!(biased.contains("lit_payloads[LIT_LIGHTS].v[7].y"));

    let (fx_only, fx_only_sel) = shader_of(&|s| s.effects());
    assert!(!fx_only.contains("fx_translucency"));

    let (fx_trans, fx_trans_sel) = shader_of(&|s| {
        s.effects();
        s.translucency();
    });
    let (trans_only, trans_only_sel) = shader_of(&|s| s.translucency());
    let (trans_then_fx, trans_then_fx_sel) = shader_of(&|s| {
        s.translucency();
        s.effects();
    });
    assert_ne!(fx_only, fx_trans);
    assert_ne!(fx_only_sel, fx_trans_sel);
    assert_eq!(fx_trans, trans_only);
    assert_eq!(fx_trans_sel, trans_only_sel);
    assert_eq!(fx_trans, trans_then_fx);
    assert_eq!(fx_trans_sel, trans_then_fx_sel);
    assert!(fx_trans.contains("fn fx_translucency("));
    assert!(fx_trans.contains("translucency: f32,"));
    assert!(fx_trans.contains("s.translucency = o[6].w;"));

    let env = sample_env_map([255, 255, 255, 255], [1.0, 1.0, 1.0]);
    let (ibl_only, ibl_only_sel) = shader_of(&|s| s.ibl(env.clone()));
    assert_ne!(base, ibl_only);
    assert_ne!(base_sel, ibl_only_sel);
    assert!(ibl_only.contains("lit_ibl_atlas"));

    let (with_ibl, with_ibl_sel) = shader_of(&|s| {
        s.effects();
        s.translucency();
        s.ibl(env.clone());
        s.mip_lod_bias(-0.55);
    });
    assert_ne!(fx_trans_sel, with_ibl_sel);
    assert!(with_ibl.contains("lit_ibl_atlas"));
    assert!(with_ibl.contains("lit_ibl_irradiance(-n)"));
    assert!(with_ibl.contains("lit_ibl_sky(d) + fx_sky_dusk(d)"));

    // Verify ibl and mip_lod_bias survive conversion to animated Solids.
    let mut anim = Solids::new();
    anim.shape(unit_quad());
    anim.material(Material::new([1.0; 3]));
    anim.effects();
    anim.translucency();
    anim.ibl(env);
    anim.mip_lod_bias(-0.55);
    let (anim_solids, _) = anim
        .animated_models(minimal_model_assets().0, 2, 2)
        .unwrap();
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    r.add(anim_solids);
    let anim_wgsl = r.shaders().pop().expect("animated solids shader").text;
    assert!(anim_wgsl.contains("lit_ibl_atlas"));
    assert!(anim_wgsl.contains("lit_payloads[LIT_LIGHTS].v[7].y"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ibl_sky_and_surface_shader_compile_and_render_on_gpu() {
    let side = 32u32;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
    struct SceneMode {
        backlit_translucency: f32,
        draw_model: bool,
    }
    #[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
    struct Marker;
    components! { saved: [Marker], resources: [SceneMode] }

    struct IblScene;
    impl Game for IblScene {
        type Args = SceneMode;
        fn registration() -> Registration {
            Registration::new()
                .list(exact_game_3d::list())
                .list(exact_game_3d::effects_list())
                .list(exact_game_render_core::list())
                .list(list())
        }
        fn setup(w: &mut World, args: &SceneMode) {
            w.insert_resource(*args);
            w.spawn((
                Marker,
                Transform(Pose {
                    translation: Vec3::new(0.0, 0.0, -4.0),
                    ..Pose::IDENTITY
                }),
            ));
        }
        fn tick(_: &mut World, _: &Input, _: &SceneMode) {}
        fn present(w: &Read, p: &mut Present, _: &Settings) {
            let mode = *w.resource::<SceneMode>();
            p.global(|out| {
                // Sun pointing along +Z hits the back of our +Z-facing quad.
                let sun_lux = if mode.draw_model { 8.0 } else { 0.0 };
                out.instance("sun")
                    .look(Sun::new(Vec3::Z, sun_lux))
                    .look(Environment {
                        zenith: [0.0; 3],
                        horizon: [0.0; 3],
                        ground: [0.0; 3],
                        sun_disc: 0.0,
                        ambient: 1.0,
                        fog: Fog::default(),
                    });
            });
            p.each::<Marker>(w, |_, _, out| {
                if mode.draw_model {
                    let look = ModelLook::of(Model::named("leaf.glb"))
                        .translucency(mode.backlit_translucency);
                    out.look(look);
                } else {
                    out.look(Solid::new(ShapeId(0), MaterialId(0)));
                }
            });
        }
        fn view(_: &Read, v: &mut ViewTick) {
            v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(1.0, 0.1)));
            v.post(ToneMap {
                curve: ToneCurve::Filmic,
            });
        }
    }

    let render_pixels = |env: EnvironmentMap, mode: SceneMode| -> Option<([u8; 4], [u8; 4])> {
        let mut gpu = crate::device::device()?;
        let mut sim = Sim::new::<IblScene>(
            mode,
            0,
            Identity {
                logic: 1,
                content: 1,
            },
        )
        .unwrap();
        let mut view = View::new(
            ViewId(0),
            Size {
                width: side as f32,
                height: side as f32,
            },
            1.0,
        )
        .lit();
        let (assets, digest, mdl) = minimal_model_assets();
        let mut solids = Solids::new();
        solids.shape(unit_quad());
        // Roughness 1.0 exercises IBL mip level 4.
        solids.material(Material::new([1.0; 3]).roughness(1.0));
        solids.models(assets.clone());
        solids.effects();
        solids.translucency();
        solids.ibl(env);
        solids.mip_lod_bias(-0.5);

        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        renderer.add(Post::builtins().lit());
        renderer.add(solids);
        let mut arrival = assets.group("g", 1 << 20).unwrap();
        arrival.record(digest, mdl).unwrap();
        while !arrival.step(&mut renderer).unwrap() {}
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());

        let target = exact_gpu_device::Handle::new(0, 1);
        let mut frame = renderer.frame(
            &sim,
            &view,
            1.0,
            exact_gpu_device::PresentTarget::SharedTexture(target),
        );
        frame.commands.insert(
            0,
            exact_gpu_device::Command::CreateTexture(
                target,
                exact_gpu_device::TextureDesc {
                    size: exact_gpu_device::Size {
                        width: side,
                        height: side,
                    },
                    format: exact_game_render_core::TARGET_FORMAT,
                    usage: exact_gpu_device::TextureUsage::RENDER_ATTACHMENT
                        | exact_gpu_device::TextureUsage::COPY_SRC
                        | exact_gpu_device::TextureUsage::TEXTURE_BINDING,
                    samples: exact_gpu_device::SampleCount::One,
                    layers: 0,
                },
            ),
        );
        frame.commands.push(exact_gpu_device::Command::ReadTexture {
            texture: target,
            into: 1,
        });
        let images = crate::device::draw(&mut gpu, &[frame]);
        let pixels = &images[0];
        let at = |x: u32, y: u32| {
            let idx = (y * side + x) as usize * 4;
            [
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            ]
        };
        Some((at(side / 2, side / 2), at(1, 1)))
    };

    let solid_mode = SceneMode {
        backlit_translucency: 0.0,
        draw_model: false,
    };
    let Some((dark_center, dark_sky)) =
        render_pixels(sample_env_map([0, 0, 0, 0], [0.0, 0.0, 0.0]), solid_mode)
    else {
        return;
    };
    let (sh_center, sh_sky) =
        render_pixels(sample_env_map([0, 0, 0, 0], [2.0, 2.0, 2.0]), solid_mode).unwrap();
    assert!(
        sh_center[0] > dark_center[0] && sh_sky[0] == dark_sky[0],
        "SH irradiance should brighten surface without lighting sky: sh=({sh_center:?},{sh_sky:?}), dark=({dark_center:?},{dark_sky:?})"
    );

    let (_rgbm_center, rgbm_sky) = render_pixels(
        sample_env_map([255, 255, 255, 160], [0.0, 0.0, 0.0]),
        solid_mode,
    )
    .unwrap();
    assert!(
        rgbm_sky[0] > dark_sky[0],
        "RGBM atlas should illuminate IBL sky dome: rgbm_sky={rgbm_sky:?}, dark_sky={dark_sky:?}"
    );

    // Backlit model with translucency should brighten compared to opaque backlit model.
    let dark_env = sample_env_map([0, 0, 0, 0], [0.0, 0.0, 0.0]);
    let (opaque_leaf, _) = render_pixels(
        dark_env.clone(),
        SceneMode {
            backlit_translucency: 0.0,
            draw_model: true,
        },
    )
    .unwrap();
    let (lit_leaf, _) = render_pixels(
        dark_env,
        SceneMode {
            backlit_translucency: 0.9,
            draw_model: true,
        },
    )
    .unwrap();
    assert!(
        lit_leaf[0] > opaque_leaf[0]
            && lit_leaf[1] > opaque_leaf[1]
            && lit_leaf[2] > opaque_leaf[2],
        "backlit ModelLook::translucency should brighten leaf: lit={lit_leaf:?}, opaque={opaque_leaf:?}"
    );
}

#[test]
fn solids_anisotropy_emits_anisotropic_model_samplers_and_validates_bounds() {
    struct AnisoScene;
    impl Game for AnisoScene {
        type Args = ();
        fn registration() -> Registration {
            Registration::new()
                .list(exact_game_3d::list())
                .list(exact_game_render_core::list())
        }
        fn setup(_w: &mut World, _args: &()) {}
        fn tick(_w: &mut World, _i: &Input, _args: &()) {}
        fn view(_: &Read, v: &mut ViewTick) {
            v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(1.0, 0.1)));
        }
    }

    let emitted =
        |aniso: Option<u8>, animated: bool| -> Vec<(Option<u8>, exact_gpu_device::AddressMode)> {
            let mut solids = Solids::new();
            solids.shape(unit_quad());
            solids.material(Material::new([1.0; 3]));
            if let Some(a) = aniso {
                solids.anisotropy(a);
            }
            let mut r = Renderer::new(Capabilities::default(), 1, 1);
            if animated {
                let (anim, _) = solids
                    .animated_models(minimal_model_assets().0, 2, 2)
                    .unwrap();
                r.add(anim);
            } else {
                solids.models(minimal_model_assets().0);
                r.add(solids);
            }
            let mut sim = Sim::new::<AnisoScene>(
                (),
                0,
                Identity {
                    logic: 1,
                    content: 1,
                },
            )
            .unwrap();
            let mut view = View::new(
                ViewId(0),
                Size {
                    width: 8.0,
                    height: 8.0,
                },
                1.0,
            );
            r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
            let frame = r.frame(
                &sim,
                &view,
                1.0,
                exact_gpu_device::PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1)),
            );
            frame
                .commands
                .into_iter()
                .filter_map(|c| match c {
                    exact_gpu_device::Command::CreateSampler(_, d) => Some((None, d.address)),
                    exact_gpu_device::Command::CreateAnisotropicSampler(_, d, a) => {
                        Some((Some(a), d.address))
                    }
                    _ => None,
                })
                .collect()
        };

    // Default isotropic Solids and explicit anisotropy(1) both emit exact plain CreateSampler pair.
    let expected_plain = vec![
        (None, exact_gpu_device::AddressMode::Repeat),
        (None, exact_gpu_device::AddressMode::ClampToEdge),
    ];
    assert_eq!(
        emitted(None, false),
        expected_plain,
        "default Solids must emit Repeat + ClampToEdge plain CreateSampler"
    );
    assert_eq!(
        emitted(Some(1), false),
        expected_plain,
        "anisotropy(1) must emit Repeat + ClampToEdge plain CreateSampler"
    );

    // Explicit anisotropy(8) and anisotropy(16) emit anisotropic model samplers (Repeat + ClampToEdge)
    // for both rigid and animated Solids.
    for (level, animated) in [(8, false), (8, true), (16, false)] {
        let aniso_samplers: Vec<_> = emitted(Some(level), animated)
            .into_iter()
            .filter(|(a, _)| a.is_some())
            .collect();
        assert_eq!(
            aniso_samplers,
            vec![
                (Some(level), exact_gpu_device::AddressMode::Repeat),
                (Some(level), exact_gpu_device::AddressMode::ClampToEdge),
            ],
            "level={level} animated={animated} should emit Repeat + ClampToEdge anisotropic samplers"
        );
    }

    // Calling anisotropy() directly on Solids<Animated> (after animated_models) also works.
    {
        let mut solids = Solids::new();
        solids.shape(unit_quad());
        solids.material(Material::new([1.0; 3]));
        let (mut anim, _) = solids
            .animated_models(minimal_model_assets().0, 2, 2)
            .unwrap();
        anim.anisotropy(4);
        let mut r = Renderer::new(Capabilities::default(), 1, 1);
        r.add(anim);
        let mut sim = Sim::new::<AnisoScene>(
            (),
            0,
            Identity {
                logic: 1,
                content: 1,
            },
        )
        .unwrap();
        let mut view = View::new(
            ViewId(0),
            Size {
                width: 8.0,
                height: 8.0,
            },
            1.0,
        );
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let frame = r.frame(
            &sim,
            &view,
            1.0,
            exact_gpu_device::PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1)),
        );
        let aniso_samplers: Vec<_> = frame
            .commands
            .iter()
            .filter_map(|c| match c {
                exact_gpu_device::Command::CreateAnisotropicSampler(_, d, a) => {
                    Some((*a, d.address))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            aniso_samplers,
            vec![
                (4, exact_gpu_device::AddressMode::Repeat),
                (4, exact_gpu_device::AddressMode::ClampToEdge),
            ]
        );
    }

    // Seeded invalid values (0 and 17) must panic.
    for bad in [0u8, 17u8] {
        assert!(
            std::panic::catch_unwind(|| {
                let mut s = Solids::new();
                s.anisotropy(bad);
            })
            .is_err(),
            "Solids::anisotropy({bad}) must panic"
        );
    }

    // Calling anisotropy() after registration must panic via unregistered().
    {
        use exact_game_render_core::{
            Changes, Pass, Producer, Records, Registrar, Reported, Role, ViewMath,
        };
        use std::cell::RefCell;
        use std::rc::Rc;

        struct Shared(Rc<RefCell<Solids>>);
        impl Producer for Shared {
            fn register(&mut self, r: &mut Registrar<'_>) {
                self.0.borrow_mut().register(r);
            }
            fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
                self.0.borrow_mut().sync(c, out);
            }
            fn draw(&self, role: Role, pass: &mut Pass<'_>) {
                self.0.borrow().draw(role, pass);
            }
            fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
                self.0.borrow().report(view, out);
            }
        }
        let mut s = Solids::new();
        s.shape(unit_quad());
        s.material(Material::new([1.0; 3]));
        let shared = Rc::new(RefCell::new(s));
        let mut r = Renderer::new(Capabilities::default(), 1, 1);
        r.add(Shared(Rc::clone(&shared)));
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                shared.borrow_mut().anisotropy(8);
            }))
            .is_err(),
            "Solids::anisotropy after registration must panic"
        );
    }
}
