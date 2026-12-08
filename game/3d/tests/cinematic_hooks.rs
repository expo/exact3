//! Verification for LLP 1228.001 D2: `Solids::no_sky()`, `Solids::cloud_shadow()`,
//! `SHADOW_PASSES`, and `shadow_receiver_wgsl`.
#![cfg(not(target_arch = "wasm32"))]

use crate::device;
use exact_game_3d::{
    cloud_shadow_list, shadow_receiver_wgsl, CloudShadow, Environment, Fill, Material, MaterialId,
    SceneLighting, Shape, ShapeId, Solid, Solids, Sun, SHADOW_PASSES,
};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::{post, Grade, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Handle, PresentTarget, SampleCount, TextureDesc, TextureUsage,
};

struct HookScene<const MODE: u8>;
impl<const MODE: u8> Game for HookScene<MODE> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(cloud_shadow_list())
            .list(exact_game_post::list())
    }
    fn setup(w: &mut World, _: &()) {
        // Small centered quad (leaves corners showing clear/sky background) in mode 0,
        // or two wide ground panels (left sunlit, right storm-shadowed) in mode 1.
        if MODE == 0 {
            w.spawn(Transform(Pose {
                translation: Vec3::new(0.0, 0.0, -4.0),
                scale: Vec3::splat(0.6),
                ..Pose::IDENTITY
            }));
        } else {
            w.spawn(Transform(Pose {
                translation: Vec3::new(-95.0, 0.0, -180.0),
                scale: Vec3::new(75.0, 75.0, 1.0),
                ..Pose::IDENTITY
            }));
            w.spawn(Transform(Pose {
                translation: Vec3::new(95.0, 0.0, -180.0),
                scale: Vec3::new(75.0, 75.0, 1.0),
                ..Pose::IDENTITY
            }));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let lighting = SceneLighting {
            sun: Sun {
                direction: Vec3::new(0.0, -0.7, -0.7).normalize_or_zero(),
                colour: [1.0, 0.96, 0.9],
                illuminance: 90_000.0,
                shadows: false,
            },
            fill: Fill::new(Vec3::new(0.0, -1.0, 0.0), 0.0),
            environment: Environment {
                zenith: [3000.0, 6000.0, 14000.0],
                horizon: [8000.0, 9000.0, 12000.0],
                ground: [2000.0, 1800.0, 1500.0],
                sun_disc: 0.0,
                ambient: if MODE == 0 { 1.0 } else { 0.08 },
                fog: Default::default(),
            },
            atmosphere: Default::default(),
            cloud_shadow: CloudShadow {
                origin_xz: [0.0, -50.0],
                storm_axis_xz: [1.0, 0.0],
                coverage: 0.0,
                scale: 0.005,
                speed: if MODE == 2 { 10.0 } else { 0.0 },
                min_transmittance: 0.1,
                storm_split: 1.0,
                cloud_base_m: 10.0,
                tick_hz: 60.0,
            },
        };
        p.global(|out| {
            out.instance("sun").look(lighting.sun);
            out.instance("fill").look(lighting.fill);
            out.instance("sky").look(lighting.environment);
            if MODE >= 1 {
                out.instance("cloud_shadow").look(lighting.cloud_shadow);
            }
        });
        p.each::<Transform>(w, |_, _, out| {
            out.look(Solid::new(ShapeId(0), MaterialId(0)));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(1.1, 0.1)));
        v.post(Grade {
            exposure: -14.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Reinhard,
        });
    }
}

fn render_hook<const MODE: u8>(no_sky: bool, cloud_shadow: bool) -> (Vec<u8>, String, bool) {
    let mut sim = Sim::new::<HookScene<MODE>>((), 1, Identity::default()).unwrap();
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
    solids.shape(Shape::cuboid(Vec3::splat(1.0)));
    solids.material(Material::new([0.75, 0.75, 0.75]));
    if no_sky {
        solids.no_sky();
    }
    if cloud_shadow {
        solids.cloud_shadow();
    }
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(solids);
    renderer.add(post!(lit; builtins));
    let shader = renderer.shaders().remove(0).text;
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let mut frame = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    let wants = renderer.wants_frame(&sim, &view);
    frame.commands.insert(
        0,
        Command::CreateTexture(
            Handle::new(0, 1),
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: 32,
                    height: 32,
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
    let mut gpu = device::device().expect("GPU adapter");
    let pixels = device::draw(&mut gpu, &[frame]).remove(0);
    (pixels, shader, wants)
}

#[test]
fn no_sky_suppresses_backdrop_preserves_environment_and_shader_digest() {
    let (with_sky, shader_default, _) = render_hook::<0>(false, false);
    let (without_sky, shader_no_sky, _) = render_hook::<0>(true, false);
    // P9: shader text is 100% byte-identical.
    assert_eq!(shader_default, shader_no_sky);
    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
        let i = (y * 32 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    // Corner pixel: bright blue sky when sky is enabled, black clear when no_sky() is set.
    assert!(
        px(&with_sky, 1, 1)[2] > 120,
        "default sky should be visible"
    );
    assert_eq!(
        px(&without_sky, 1, 1),
        [0, 0, 0, 255],
        "no_sky() must skip sky backdrop"
    );
    // Center solid retains identical lit + Environment-ambient shading.
    assert_eq!(px(&with_sky, 16, 16), px(&without_sky, 16, 16));
}

#[test]
fn cloud_shadow_splits_sunlit_left_from_storm_right_and_wakes_when_moving() {
    let (pixels, shader_cs, wants_static) = render_hook::<1>(true, true);
    let (_, shader_default, _) = render_hook::<0>(false, false);
    assert_ne!(shader_cs, shader_default);
    assert!(
        !wants_static,
        "static cloud shadow must not wake idle views"
    );

    let px = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 32 + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    };
    let sunlit_left = px(6, 16);
    let storm_right = px(25, 16);
    assert!(
        sunlit_left[0] > storm_right[0] + 40,
        "sunlit side must be much brighter than storm-shadowed side: left={sunlit_left:?} right={storm_right:?}"
    );

    let (_, _, wants_moving) = render_hook::<2>(true, true);
    assert!(
        wants_moving,
        "drifting cloud shadow (`speed > 0`) must keep view awake"
    );
}

#[test]
fn shadow_receiver_wgsl_covers_zero_to_three_cascades() {
    assert_eq!(SHADOW_PASSES, ["sun.0", "sun.1", "sun.2"]);
    for n in 0..=3 {
        let wgsl = shadow_receiver_wgsl(n);
        assert!(wgsl.contains("fn exact_shadow_sunlit"));
        if n == 0 {
            assert!(!wgsl.contains("exact_shadow0"));
        } else {
            assert!(wgsl.contains(&format!("exact_shadow{}", n - 1)));
        }
    }
}
