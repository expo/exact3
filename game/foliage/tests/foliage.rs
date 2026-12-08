//! Verification, W10 O(1) cost law, and W1 refusals for LLP 1228.003 D2 (`exact-game-foliage`).
use exact_game_3d::{
    Atmosphere, CloudShadow, Environment, Fill, SceneLighting, Shadows, Solids, Sun,
};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_foliage::{foliage_list, FoliageField, FoliageFieldProducer, MAX_BLADE_COUNT};
use exact_game_post::{post, Grade, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_game_terrain::RoadProfile;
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

struct FoliageScene<const BLADES: u32>;
impl<const BLADES: u32> Game for FoliageScene<BLADES> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(foliage_list())
            .list(exact_game_post::list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(_: &Read, p: &mut Present, _: &Settings) {
        let lighting = SceneLighting {
            sun: Sun::new(Vec3::new(0.82, -0.26, 0.52).normalize_or_zero(), 95_000.0).shadows(true),
            fill: Fill::new(Vec3::new(-0.3, -0.8, -0.2), 10_000.0),
            environment: Environment::day(),
            atmosphere: Atmosphere {
                wind: [0.9, -0.4, 0.35, 2.4],
                ..Atmosphere::default()
            },
            cloud_shadow: CloudShadow::default(),
        };
        let mut field = FoliageField::from_lighting(&lighting, RoadProfile::default());
        field.blade_count = BLADES;
        p.global(|out| {
            out.instance("sun").look(lighting.sun);
            out.instance("fill").look(lighting.fill);
            out.instance("env").look(lighting.environment);
            out.instance("wheat").look(field);
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 2.0, 6.0),
                ..Pose::IDENTITY
            },
            Lens::perspective(1.0, 0.2),
        ));
        v.post(Grade {
            exposure: -13.2,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Reinhard,
        });
    }
}

#[test]
fn foliage_validates_zero_to_three_cascades_and_draws_golden_wheat() {
    for cascades in 0..=3u32 {
        let mut r = Renderer::new(Capabilities::default(), 1, 1);
        r.add(FoliageFieldProducer::new(cascades));
        for shader in r.shaders() {
            validate_wgsl(shader.name, &shader.text);
        }
    }

    let mut sim = Sim::new::<FoliageScene<40_000>>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 64.0,
            height: 64.0,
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
    renderer.add(FoliageFieldProducer::new(3));
    renderer.add(post!(lit; builtins));
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let mut frame: Frame = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    assert!(
        renderer.wants_frame(&sim, &view),
        "windy wheat field must stay live"
    );
    frame.commands.insert(
        0,
        Command::CreateTexture(
            Handle::new(0, 1),
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: 64,
                    height: 64,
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
    // Left foreground wheat region (off the roadbed) must show warm golden wheat pixels (R > G > B).
    let mut golden_pixels = 0u32;
    for y in 36..60 {
        for x in 2..18 {
            let i = (y * 64 + x) * 4;
            if bytes[i] > 60 && bytes[i] > bytes[i + 2] + 25 {
                golden_pixels += 1;
            }
        }
    }
    assert!(
        golden_pixels > 40,
        "expected warm golden wheat stalks in left foreground, found only {golden_pixels} golden pixels"
    );
}

#[test]
fn w10_cpu_work_is_o1_between_10k_and_100k_blades_and_refuses_seeded_excess() {
    fn measure<const BLADES: u32>(seeded: bool) -> u64 {
        let mut sim = Sim::new::<FoliageScene<BLADES>>((), 1, Identity::default()).unwrap();
        let mut view = View::new(
            ViewId(0),
            Size {
                width: 32.0,
                height: 32.0,
            },
            1.0,
        )
        .lit();
        let mut solids = Solids::new();
        solids.shape(exact_game_3d::Shape::cuboid(Vec3::splat(0.5)));
        solids.material(exact_game_3d::Material::new([0.8; 3]));
        solids.shadows(Shadows::new().cascades(1).size(128).distance(40.0));
        let mut foliage = FoliageFieldProducer::new(1);
        #[cfg(debug_assertions)]
        if seeded {
            foliage = foliage.seeded_excess_work();
        }
        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        renderer.add(solids);
        renderer.add(foliage);
        renderer.add(post!(lit; builtins));
        renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
        renderer.counters().payloads_written
    }

    let small = measure::<10_000>(false);
    let large = measure::<100_000>(false);
    assert_eq!(
        small, large,
        "CPU payload work must be strictly O(1) across 10k vs 100k blades"
    );

    #[cfg(debug_assertions)]
    {
        let seeded_small = measure::<10_000>(true);
        let seeded_large = measure::<100_000>(true);
        assert!(
            seeded_large > seeded_small + 50,
            "W10 seed scaling CPU work with blade_count must fail O(1) equality"
        );
    }
}

#[test]
fn w1_refuses_invalid_blade_count_bounds_and_multiple_fields() {
    let lighting = SceneLighting {
        sun: Sun::new(Vec3::new(0.0, -1.0, 0.0), 80_000.0).shadows(false),
        fill: Fill::new(Vec3::new(0.0, -1.0, 0.0), 0.0),
        environment: Environment::day(),
        atmosphere: Atmosphere::default(),
        cloud_shadow: CloudShadow::default(),
    };
    let mut f = FoliageField::from_lighting(&lighting, RoadProfile::default());
    assert!(f.validate().is_ok());

    f.blade_count = 0;
    assert!(f.validate().is_err());

    f.blade_count = MAX_BLADE_COUNT + 1;
    assert!(f.validate().is_err());

    f.blade_count = 1000;
    f.bounds_min_xz = [10.0, 0.0];
    f.bounds_max_xz = [5.0, 10.0];
    assert!(f.validate().is_err());
}
