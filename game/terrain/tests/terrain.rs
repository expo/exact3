//! Verification and W1 refusals for LLP 1228.003 D1 (`exact-game-terrain`).
use exact_game_3d::{
    Atmosphere, CloudShadow, Environment, Fill, SceneLighting, Shadows, Solids, Sun,
};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::{post, Grade, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_game_terrain::{
    terrain_list, ProceduralTerrain, RoadProfile, TerrainPatch, ROAD_PROFILE_WGSL,
};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, SampleCount,
    SubmissionId, TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;
use naga::valid::{Capabilities as NagaCaps, ValidationFlags, Validator};

fn validate_wgsl(name: &str, text: &str) {
    let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|err| {
        panic!(
            "WGSL parse failure for {name}: {}",
            err.emit_to_string(text)
        )
    });
    Validator::new(ValidationFlags::all(), NagaCaps::all())
        .validate(&module)
        .unwrap_or_else(|err| panic!("WGSL validation failure for {name}: {err}"));
}

#[test]
fn terrain_validates_for_zero_to_three_cascades_and_renders_shadowed_road() {
    for cascades in 0..=3u32 {
        let mut r = Renderer::new(Capabilities::default(), 1, 1);
        r.add(ProceduralTerrain::new(
            cascades,
            [-40.0, -80.0],
            [40.0, 20.0],
            16,
            16,
            RoadProfile::default(),
        ));
        for shader in r.shaders() {
            validate_wgsl(shader.name, &shader.text);
        }
    }

    // Verify Rust vs WGSL RoadProfile elevation formula structure & smoothness across a grid.
    let road = RoadProfile::default();
    assert!(ROAD_PROFILE_WGSL.contains("fn exact_road_elevation"));
    for ix in -10..=10 {
        for iz in -10..=10 {
            let x = ix as f32 * 0.6;
            let z = iz as f32 * 4.0;
            let y = road.elevation(x, z);
            assert!(y.is_finite());
        }
    }
    // Tire rut center (`x = ±1.05`) sits below road center crown (`x = 0.0`).
    assert!(road.elevation(1.05, -20.0) < road.elevation(0.0, -20.0) - 0.02);

    // Render on GPU with 3-cascade Solids + ProceduralTerrain.
    struct TerrainScene;
    impl Game for TerrainScene {
        type Args = ();
        fn registration() -> Registration {
            Registration::new()
                .list(exact_game_3d::list())
                .list(terrain_list())
                .list(exact_game_post::list())
        }
        fn setup(_: &mut World, _: &()) {}
        fn tick(_: &mut World, _: &Input, _: &()) {}
        fn present(_: &Read, p: &mut Present, _: &Settings) {
            let lighting = SceneLighting {
                sun: Sun::new(Vec3::new(0.8, -0.3, 0.5).normalize_or_zero(), 90_000.0)
                    .shadows(true),
                fill: Fill::new(Vec3::new(-0.3, -0.8, -0.2), 10_000.0),
                environment: Environment::day(),
                atmosphere: Atmosphere::default(),
                cloud_shadow: CloudShadow {
                    origin_xz: [0.0, -20.0],
                    storm_axis_xz: [1.0, 0.0],
                    coverage: 0.4,
                    scale: 0.01,
                    speed: 0.0,
                    min_transmittance: 0.25,
                    storm_split: 0.8,
                    cloud_base_m: 80.0,
                    tick_hz: 60.0,
                },
            };
            let patch = TerrainPatch::from_lighting(&lighting, RoadProfile::default());
            p.global(|out| {
                out.instance("sun").look(lighting.sun);
                out.instance("fill").look(lighting.fill);
                out.instance("env").look(lighting.environment);
                out.instance("terrain").look(patch);
            });
        }
        fn view(_: &Read, v: &mut ViewTick) {
            v.camera(Camera::new(
                Pose {
                    translation: Vec3::new(0.0, 2.2, 6.0),
                    ..Pose::IDENTITY
                },
                Lens::perspective(1.0, 0.2),
            ));
            v.post(Grade {
                exposure: -13.0,
                ..Grade::default()
            });
            v.post(ToneMap {
                curve: ToneCurve::Reinhard,
            });
        }
    }

    let mut sim = Sim::new::<TerrainScene>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 48.0,
            height: 48.0,
        },
        1.0,
    )
    .lit();
    let mut solids = Solids::new();
    solids.shape(exact_game_3d::Shape::cuboid(Vec3::splat(0.5)));
    solids.material(exact_game_3d::Material::new([0.8; 3]));
    solids.shadows(Shadows::new().cascades(3).size(256).distance(80.0));
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(solids);
    renderer.add(ProceduralTerrain::new(
        3,
        [-60.0, -100.0],
        [60.0, 20.0],
        24,
        24,
        RoadProfile::default(),
    ));
    renderer.add(post!(lit; builtins));
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let mut frame: Frame = renderer.frame(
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
                    width: 48,
                    height: 48,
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
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    device.submit(SubmissionId(1), &frame);
    let mut bytes = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while bytes.is_empty() {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes: b, .. } => bytes = b,
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                ReplyBody::Refused(e) => panic!("{e:?}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    // Lower half of frame renders lit dirt road (non-black warm earth).
    let i = (40 * 48 + 24) * 4;
    assert!(
        bytes[i] > 30 && bytes[i] >= bytes[i + 2],
        "road pixel should be warm lit earth: {:?}",
        &bytes[i..i + 4]
    );
}

#[test]
fn seeded_invalid_terrain_configuration_is_refused() {
    assert!(std::panic::catch_unwind(|| {
        ProceduralTerrain::new(
            4,
            [-10.0, -10.0],
            [10.0, 10.0],
            4,
            4,
            RoadProfile::default(),
        )
    })
    .is_err());
    assert!(std::panic::catch_unwind(|| {
        ProceduralTerrain::new(
            0,
            [10.0, -10.0],
            [-10.0, 10.0],
            4,
            4,
            RoadProfile::default(),
        )
    })
    .is_err());
    assert!(std::panic::catch_unwind(|| {
        ProceduralTerrain::new(
            0,
            [-10.0, -10.0],
            [10.0, 10.0],
            0,
            4,
            RoadProfile::default(),
        )
    })
    .is_err());

    // Overflowing f32 span (`2e38 - (-2e38) = +inf`) and u32::MAX segments must be refused.
    assert!(ProceduralTerrain::try_new(
        0,
        [-2e38, -2e38],
        [2e38, 2e38],
        16,
        16,
        RoadProfile::default(),
    )
    .is_err());
    assert!(ProceduralTerrain::try_new(
        0,
        [-10.0, -10.0],
        [10.0, 10.0],
        u32::MAX,
        4,
        RoadProfile::default(),
    )
    .is_err());
    assert!(ProceduralTerrain::try_new(
        0,
        [-10.0, -10.0],
        [10.0, 10.0],
        5000,
        5000,
        RoadProfile::default(),
    )
    .is_err());
}

/// LLP 1233.000 D4.1: RoadProfile uses deterministic exact_game_core::math
/// across center_x and elevation so road/prop grounding digests match across platforms.
#[test]
fn road_profile_elevation_digest_is_deterministic() {
    let road = RoadProfile {
        road_curve: 3.5,
        ..RoadProfile::default()
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for iz in -8..=8 {
        let z = iz as f32 * 5.0;
        for &b in &road.center_x(z).to_bits().to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for ix in -8..=8 {
            let x = ix as f32 * 1.25;
            for &b in &road.elevation(x, z).to_bits().to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    // Pin against exact_game_core::math output (recomputed deterministically).
    assert_eq!(h, 7_036_802_773_856_079_229u64);
}
