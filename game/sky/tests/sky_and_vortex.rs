//! Verification and W1 seeded refusals for LLP 1228.002 (`exact-game-sky`).
use exact_game_3d::{
    Atmosphere, CloudShadow, Environment, Fill, Material, MaterialId, SceneLighting, Shape,
    ShapeId, Solid, Solids, Sun,
};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::{
    aerial_list, agx_list, ao_list, bloom_list, post, AerialPerspective, AgX, AmbientOcclusion,
    Bloom, Grade, ToneCurve, ToneMap, ViewPost,
};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_game_sky::{sky_list, vortex_list, StormSky, VolumetricSky, VolumetricVortex};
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

fn render_pixels(frame: &Frame) -> Vec<u8> {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    device.submit(SubmissionId(1), frame);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => return bytes,
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                ReplyBody::Refused(e) => panic!("{e:?}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline, "GPU watchdog");
        std::thread::yield_now();
    }
}

struct SkyVortexScene<const OCCLUDER: bool>;
impl<const OCCLUDER: bool> Game for SkyVortexScene<OCCLUDER> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(sky_list())
            .list(exact_game_post::list())
            .list(ao_list())
            .list(aerial_list())
            .list(vortex_list())
            .list(bloom_list())
            .list(agx_list())
    }
    fn setup(w: &mut World, _: &()) {
        if OCCLUDER {
            // Foreground bright red pillar right in front of the funnel center (z = -18 m vs funnel at -200 m).
            w.spawn(Transform(Pose {
                translation: Vec3::new(0.0, 2.0, -18.0),
                scale: Vec3::new(2.2, 8.0, 1.0),
                ..Pose::IDENTITY
            }));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let lighting = SceneLighting {
            sun: Sun::new(Vec3::new(0.82, -0.24, 0.52).normalize_or_zero(), 95_000.0)
                .shadows(false),
            fill: Fill::new(Vec3::new(-0.4, -0.8, -0.3), 12_000.0),
            environment: Environment {
                zenith: [1_900.0, 2_700.0, 4_600.0],
                horizon: [10_500.0, 8_200.0, 5_600.0],
                ground: [1_800.0, 1_500.0, 1_100.0],
                sun_disc: 0.012,
                ambient: 1.0,
                fog: Default::default(),
            },
            atmosphere: Atmosphere::default(),
            cloud_shadow: CloudShadow {
                origin_xz: [0.0, -120.0],
                storm_axis_xz: [0.92, -0.38],
                coverage: 0.72,
                scale: 0.0025,
                speed: 8.0,
                min_transmittance: 0.18,
                storm_split: 0.9,
                cloud_base_m: 140.0,
                tick_hz: 60.0,
            },
        };
        let sky = StormSky::from_lighting(&lighting);
        p.global(|out| {
            out.instance("sun").look(lighting.sun);
            out.instance("fill").look(lighting.fill);
            out.instance("env").look(lighting.environment);
            out.instance("storm_sky").look(sky);
        });
        p.each::<Transform>(w, |_, _, out| {
            out.look(Solid::new(ShapeId(0), MaterialId(0)));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 4.0, 0.0),
                ..Pose::IDENTITY
            },
            Lens::perspective(0.95, 0.2),
        ));
        v.post(AmbientOcclusion::default());
        v.post(AerialPerspective::default());
        v.post(VolumetricVortex {
            origin_base_r: [0.0, 0.0, -180.0, 22.0],
            funnel_shape: [58.0, 190.0, 4.5, 10.0],
            sun_dir_density: [-0.82, 0.24, -0.52, 0.065],
            ..VolumetricVortex::default()
        });
        v.post(Grade {
            exposure: -13.0,
            ..Grade::default()
        });
        v.post(Bloom::default());
        v.post(AgX::punchy());
        v.post(ToneMap {
            curve: ToneCurve::None,
        });
    }
}

fn render_sky_vortex<const OCCLUDER: bool>() -> Vec<u8> {
    let mut sim = Sim::new::<SkyVortexScene<OCCLUDER>>((), 1, Identity::default()).unwrap();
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
    solids.no_sky();
    solids.shape(Shape::cuboid(Vec3::splat(0.5)));
    // Bright emissive red pillar so foreground occlusion is unmistakable.
    solids.material(Material::new([0.9, 0.08, 0.06]).emissive([45_000.0, 2_000.0, 1_500.0]));

    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(solids);
    renderer.add(VolumetricSky::new());
    renderer.add(post!(
        lit;
        builtins,
        AmbientOcclusion,
        AerialPerspective,
        VolumetricVortex,
        Bloom,
        AgX
    ));
    for shader in renderer.shaders() {
        validate_wgsl(shader.name, &shader.text);
    }

    renderer.advance(&mut sim, &mut [&mut view], 3, &Settings::default());
    let mut frame = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    assert!(renderer.wants_frame(&sim, &view));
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
    render_pixels(&frame)
}

#[test]
fn sky_and_vortex_validate_coexist_with_bloom_and_occlude_foreground() {
    let open = render_sky_vortex::<false>();
    let occluded = render_sky_vortex::<true>();

    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
        let i = (y * 64 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    let luma = |c: [u8; 4]| 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;

    // Sunward left sky (x=6, y=24) must be warmer and brighter than brooding storm core (x=34, y=24).
    let left_sky = px(&open, 6, 24);
    let storm_core = px(&open, 34, 24);
    assert!(
        luma(left_sky) > luma(storm_core) + 15.0 && left_sky[0] > left_sky[2],
        "sunward sky must be warmer & brighter than storm core: left={left_sky:?} core={storm_core:?}"
    );

    // Foreground red pillar at center (x=32, y=32) must cleanly occlude the tornado behind it.
    let center_open = px(&open, 32, 32);
    let center_occ = px(&occluded, 32, 32);
    assert!(
        center_occ[0] > 200 && center_occ[0] > center_occ[2] + 80 && center_occ != center_open,
        "foreground occluder must mask vortex cleanly: open={center_open:?} occ={center_occ:?}"
    );
}

#[test]
fn seeded_invalid_vortex_parameters_are_refused() {
    assert!(VolumetricVortex::default().validate().is_ok());

    let bad_r = VolumetricVortex {
        origin_base_r: [0.0, 0.0, -100.0, 0.0],
        ..VolumetricVortex::default()
    };
    assert!(bad_r.validate().is_err());

    let bad_h = VolumetricVortex {
        funnel_shape: [40.0, -10.0, 4.0, 5.0],
        ..VolumetricVortex::default()
    };
    assert!(bad_h.validate().is_err());

    let bad_d = VolumetricVortex {
        sun_dir_density: [-0.8, 0.2, -0.5, 0.0],
        ..VolumetricVortex::default()
    };
    assert!(bad_d.validate().is_err());
}

#[test]
fn seeded_invalid_storm_sky_parameters_are_refused() {
    let lighting = SceneLighting {
        sun: Sun::new(Vec3::new(0.82, -0.24, 0.52).normalize_or_zero(), 95_000.0).shadows(false),
        fill: Fill::new(Vec3::new(-0.4, -0.8, -0.3), 12_000.0),
        environment: Environment::day(),
        atmosphere: Atmosphere::default(),
        cloud_shadow: CloudShadow {
            origin_xz: [0.0, -120.0],
            storm_axis_xz: [0.92, -0.38],
            coverage: 0.72,
            scale: 0.0025,
            speed: 8.0,
            min_transmittance: 0.18,
            storm_split: 0.9,
            cloud_base_m: 140.0,
            tick_hz: 60.0,
        },
    };
    let base = StormSky::from_lighting(&lighting);
    base.validate();

    let bad_cases = [
        StormSky {
            sun_colour: [f32::NAN, 1.0, 1.0],
            ..base
        },
        StormSky {
            toward_sun: [0.0, f32::INFINITY, 0.0],
            ..base
        },
        StormSky {
            storm_axis_xz: [f32::NAN, 0.0],
            ..base
        },
        StormSky {
            cloud_speed: f32::INFINITY,
            ..base
        },
        StormSky {
            tick_hz: 0.0,
            ..base
        },
    ];
    for sky in bad_cases {
        assert!(std::panic::catch_unwind(|| sky.validate()).is_err());
    }
}

#[test]
fn vortex_fragment_entries_keep_nothing_in_scratch_memory() {
    let mut renderer = Renderer::for_post(Capabilities::default(), 1, 1);
    renderer.add(post!(
        lit;
        builtins,
        AmbientOcclusion,
        AerialPerspective,
        VolumetricVortex,
        Bloom,
        AgX
    ));
    let shader = renderer
        .shaders()
        .into_iter()
        .find(|s| s.name == "post")
        .expect("assembled post shader");
    let check_wgsl = |text: &str| -> (Vec<String>, Vec<String>) {
        let module = naga::front::wgsl::parse_str(text)
            .unwrap_or_else(|e| panic!("vortex post shader: {}", e.emit_to_string(text)));
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("vortex post shader invalid: {e}"));

        fn aggregate(inner: &naga::TypeInner) -> bool {
            matches!(
                inner,
                naga::TypeInner::Array { .. }
                    | naga::TypeInner::Struct { .. }
                    | naga::TypeInner::Matrix { .. }
            )
        }
        fn check_fn(
            module: &naga::Module,
            f: &naga::Function,
            finfo: &naga::valid::FunctionInfo,
            at: &str,
            found: &mut Vec<String>,
        ) {
            for (_, local) in f.local_variables.iter() {
                if aggregate(&module.types[local.ty].inner) {
                    found.push(format!(
                        "{at}: local `{}` is an aggregate",
                        local.name.as_deref().unwrap_or("?")
                    ));
                }
            }
            for (_, expr) in f.expressions.iter() {
                if let naga::Expression::Access { base, .. } = expr {
                    let inner = finfo[*base].ty.inner_with(&module.types);
                    let is_agg = match inner {
                        naga::TypeInner::Pointer { base, space }
                            if matches!(
                                space,
                                naga::AddressSpace::Function
                                    | naga::AddressSpace::Private
                                    | naga::AddressSpace::WorkGroup
                            ) =>
                        {
                            aggregate(&module.types[*base].inner)
                        }
                        other => aggregate(other),
                    };
                    if is_agg {
                        found.push(format!("{at}: aggregate indexed at run time"));
                    }
                }
            }
        }
        fn collect_calls(block: &naga::Block, out: &mut Vec<naga::Handle<naga::Function>>) {
            for stmt in block.iter() {
                match stmt {
                    naga::Statement::Call { function, .. } => out.push(*function),
                    naga::Statement::Block(b) => collect_calls(b, out),
                    naga::Statement::If { accept, reject, .. } => {
                        collect_calls(accept, out);
                        collect_calls(reject, out);
                    }
                    naga::Statement::Loop {
                        body, continuing, ..
                    } => {
                        collect_calls(body, out);
                        collect_calls(continuing, out);
                    }
                    naga::Statement::Switch { cases, .. } => {
                        for c in cases {
                            collect_calls(&c.body, out);
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut checked = Vec::new();
        let mut found = Vec::new();
        for (idx, entry) in module.entry_points.iter().enumerate() {
            if entry.stage != naga::ShaderStage::Fragment {
                continue;
            }
            checked.push(entry.name.clone());
            check_fn(
                &module,
                &entry.function,
                info.get_entry_point(idx),
                &entry.name,
                &mut found,
            );
            let mut stack = Vec::new();
            let mut seen = std::collections::HashSet::new();
            collect_calls(&entry.function.body, &mut stack);
            while let Some(fh) = stack.pop() {
                if !seen.insert(fh) {
                    continue;
                }
                let f = &module.functions[fh];
                let label = format!("{} > {}", entry.name, f.name.as_deref().unwrap_or("?"));
                check_fn(&module, f, &info[fh], &label, &mut found);
                collect_calls(&f.body, &mut stack);
            }
        }
        (checked, found)
    };
    let (checked, found) = check_wgsl(&shader.text);
    for name in ["vortex_raymarch", "vortex_composite", "vortex_single"] {
        assert!(
            checked.iter().any(|e| e == name),
            "missing fragment entry {name}: {checked:?}"
        );
    }
    assert!(
        found.is_empty(),
        "vortex post entries kept scratch memory: {found:#?}"
    );
    let seeded = shader.text.replacen(
        "fn vortex_raymarch(in: VortexVertex) -> @location(0) vec4f {\n",
        "fn vortex_raymarch(in: VortexVertex) -> @location(0) vec4f {\n    var spilled: array<vec4f, 8>;\n    for (var si = 0u; si < 8u; si++) { spilled[si] = post_payloads[in.payload].before[si]; }\n    if (spilled[in.payload & 7u].x < -1e30) { return vec4f(0.0); }\n",
        1,
    );
    assert_ne!(
        seeded, shader.text,
        "seed anchor must match vortex_raymarch"
    );
    let (_, seeded_found) = check_wgsl(&seeded);
    assert!(
        seeded_found
            .iter()
            .any(|m| m.starts_with("vortex_raymarch:") && m.contains("local `spilled`")),
        "seeded local array in vortex_raymarch was not refused: {seeded_found:#?}"
    );
    assert!(
        seeded_found
            .iter()
            .any(|m| m.starts_with("vortex_raymarch:") && m.contains("indexed at run time")),
        "seeded runtime index in vortex_raymarch was not refused: {seeded_found:#?}"
    );
}
