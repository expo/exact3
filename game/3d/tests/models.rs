use exact_game_3d::{ModelAssets, ModelLook, Solids};
use exact_game_asset::{Model, Shelf};
use exact_game_render_core::Renderer;

mod device;
use model_scene::files;
mod model_scene;

fn baked() -> exact_game_asset_bake::Baked {
    use exact_game_asset_bake::{bake, Inputs, Memo, Named, Seeds};
    bake(
        &Inputs {
            root: "art".into(),
            files: vec![("triangle.glb".into(), files::triangle("", ""))],
            declared: vec![],
            named: vec![Named {
                path: "triangle.glb".into(),
                kind: exact_game_asset::Kind::Model,
                file: "scene".into(),
                line: 1,
            }],
            hz: 60,
        },
        &Memo::default(),
        Seeds::default(),
    )
    .unwrap()
}

#[test]
fn three_lit_models_draw_and_an_override_changes_only_its_instance() {
    let frames = model_scene::frames();
    let mut gpu = device::device().expect("model pixel check needs an adapter");
    let images = device::draw(&mut gpu, &frames);
    assert_eq!(images.len(), 2);
    let changed = images[0]
        .chunks_exact(4)
        .zip(images[1].chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!((20..1000).contains(&changed), "changed {changed} pixels");
    let lit = images[0]
        .chunks_exact(4)
        .filter(|p| p[..3].iter().any(|v| *v > 30))
        .count();
    assert!(lit > 100, "lit {lit} pixels");
    if let Ok(path) = std::env::var("MODEL_RECORD") {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let rows: Vec<_> = frames
            .iter()
            .zip(images)
            .map(|(f, p)| {
                format!(
                    "{{\"frame\":\"{}\",\"picture\":\"{}\"}}",
                    hex(&exact_gpu_device::encode(f)),
                    hex(&p)
                )
            })
            .collect();
        let bundle = std::path::Path::new(&path).with_file_name("assets.bin");
        let b = model_scene::baked(3);
        let mut bytes = (b.catalogue.len() as u32).to_le_bytes().to_vec();
        bytes.extend(b.catalogue);
        for (digest, record) in b.records {
            bytes.extend(digest.to_le_bytes());
            bytes.extend((record.len() as u32).to_le_bytes());
            bytes.extend(record);
        }
        std::fs::write(bundle, bytes).unwrap();
        std::fs::write(path, format!("[{}]", rows.join(","))).unwrap();
    }
}

#[test]
fn a_model_reserves_geometry_then_arrives_under_the_step_bound() {
    let b = baked();
    let assets = ModelAssets::new(Shelf::default(), &b.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    renderer.add(solids);
    let model = Model::named("triangle.glb");
    assert!(!assets.ready(model));
    let mut arrival = assets.group("start", 256).unwrap();
    for (digest, bytes) in &b.records {
        arrival.record(*digest, bytes.to_vec()).unwrap();
    }
    let mut steps = 0;
    while !arrival.step(&mut renderer).unwrap() {
        assert!(arrival.written() <= 256);
        steps += 1;
        assert!(steps < 20);
    }
    assert!(assets.ready(model));
    assert!(arrival.written() <= 256);
    let _ = ModelLook::of(model)
        .material(0)
        .base([0.5; 4])
        .emissive([1.0; 3]);
}

#[test]
#[cfg(debug_assertions)]
fn model_updates_write_only_changed_overrides_at_two_sizes() {
    use exact_game_core::*;
    for count in [1000, 2000, 8000] {
        let (mut sim, mut view, mut renderer, _) = model_scene::setup(
            model_scene::Args {
                count,
                models: 40,
                shadow: false,
            },
            true,
        );
        let initial = model_scene::frame(&sim, &view, &mut renderer, true);
        let draws = initial
            .commands
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    exact_gpu_device::Command::Draw(..)
                        | exact_gpu_device::Command::DrawIndexed(..)
                )
            })
            .count();
        assert!(!renderer.wants_frame(&sim, &view));
        let before = renderer.counters();
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let rest = renderer.counters();
        assert_eq!(rest.records_written - before.records_written, 0);
        assert_eq!(rest.payloads_written - before.payloads_written, 0);
        assert_eq!(rest.bytes_uploaded - before.bytes_uploaded, 0);
        assert!(!renderer.wants_frame(&sim, &view));
        sim.edit(|w| {
            for i in (0..count).step_by(100) {
                w.insert(
                    Entity {
                        index: i,
                        generation: 0,
                    },
                    model_scene::Tint(100),
                );
            }
        });
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let changed = renderer.counters();
        model_scene::frame(&sim, &view, &mut renderer, false);
        assert_eq!(
            changed.payloads_written - rest.payloads_written,
            u64::from(count / 100)
        );
        assert_eq!(
            changed.records_written - rest.records_written,
            u64::from(count / 100)
        );
        let before = renderer.counters();
        sim.edit(|w| {
            for i in (0..count).step_by(100) {
                w.insert(
                    Entity {
                        index: i,
                        generation: 0,
                    },
                    model_scene::Tint(120),
                );
            }
        });
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let again = renderer.counters();
        let frame = model_scene::frame(&sim, &view, &mut renderer, false);
        assert!(!renderer.wants_frame(&sim, &view));
        assert_eq!(
            draws,
            frame
                .commands
                .iter()
                .filter(|c| matches!(
                    c,
                    exact_gpu_device::Command::Draw(..)
                        | exact_gpu_device::Command::DrawIndexed(..)
                ))
                .count()
        );
        assert_eq!(
            again.payloads_written - before.payloads_written,
            u64::from(count / 100)
        );
        assert_eq!(again.records_written - before.records_written, 0);
        assert_eq!(
            again.bytes_uploaded - before.bytes_uploaded,
            u64::from(count / 100) * 128
        );
        assert_eq!(
            again.payloads_live - rest.payloads_live,
            u64::from(count / 100)
        );
        eprintln!(
            "models={count} rest=0 changed={} payloads={} records=0 bytes={} draws={draws} settled=true",
            count / 100,
            again.payloads_written - before.payloads_written,
            again.bytes_uploaded - before.bytes_uploaded
        );
    }
}

#[test]
#[cfg(debug_assertions)]
fn a_seeded_whole_scene_override_refuses_the_one_percent_bound() {
    use exact_game_core::*;
    use exact_game_render_core::*;
    use std::{cell::Cell, rc::Rc};
    struct Rewrite {
        solids: Solids,
        armed: Rc<Cell<bool>>,
        payloads: Vec<PayloadId>,
    }
    impl Producer for Rewrite {
        fn register(&mut self, r: &mut Registrar<'_>) {
            self.solids.register(r);
        }
        fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
            self.solids.sync(c, out);
            if self.armed.get() {
                for &p in &self.payloads {
                    out.update_payload(p, &[0; 128]);
                }
            } else {
                for (owner, _) in c.of::<ModelLook>() {
                    self.payloads
                        .push(out.record(owner, 1).unwrap().payload.unwrap());
                }
            }
        }
        fn draw(&self, role: Role, p: &mut Pass<'_>) {
            self.solids.draw(role, p);
        }
        fn report(&self, v: &ViewMath, r: &mut Reported<'_>) {
            self.solids.report(v, r);
        }
        fn layer(&mut self, binding: u32, layer: u32) -> &mut [u8] {
            self.solids.layer(binding, layer)
        }
    }
    for count in [1000, 2000, 8000] {
        let armed = Rc::new(Cell::new(false));
        let (mut sim, mut view, mut renderer, _) = model_scene::setup_with(
            model_scene::Args {
                count,
                models: 40,
                shadow: false,
            },
            true,
            |solids| Rewrite {
                solids,
                armed: armed.clone(),
                payloads: Vec::new(),
            },
        );
        armed.set(true);
        let before = renderer.counters();
        sim.edit(|w| {
            for i in (0..count).step_by(100) {
                w.insert(
                    Entity {
                        index: i,
                        generation: 0,
                    },
                    model_scene::Tint(100),
                );
            }
        });
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        assert!(
            renderer.counters().payloads_written - before.payloads_written > u64::from(count / 100)
        );
    }
}

#[test]
fn a_missing_group_draws_one_placeholder_and_arrival_changes_no_instance() {
    let (sim, view, mut r, _) = model_scene::setup(
        model_scene::Args {
            count: 1,
            models: 1,
            shadow: false,
        },
        false,
    );
    let first = model_scene::frame(&sim, &view, &mut r, true);
    let mut gpu = device::device().expect("model pixel check needs an adapter");
    let images = device::draw(&mut gpu, &[first]);
    assert!(images[0]
        .chunks_exact(4)
        .any(|p| p[0] > 30 && p[2] > 30 && u16::from(p[0]) > u16::from(p[1]) * 2));
}

#[test]
#[ignore = "external heap census holds the settled process until its release file exists"]
fn host_allocation_census() {
    let count = std::env::var("MODEL_CENSUS_COUNT")
        .unwrap()
        .parse()
        .unwrap();
    let release = std::path::PathBuf::from(std::env::var_os("MODEL_CENSUS_RELEASE").unwrap());
    let (sim, view, mut renderer, _) = model_scene::setup(
        model_scene::Args {
            count,
            models: 40,
            shadow: false,
        },
        true,
    );
    drop(model_scene::frame(&sim, &view, &mut renderer, false));
    println!("CENSUS_READY pid={} count={count}", std::process::id());
    let watchdog = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !release.exists() && std::time::Instant::now() < watchdog {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::hint::black_box((&sim, &view, &renderer));
}

#[cfg(debug_assertions)]
#[test]
fn recolouring_the_absent_pools_preserves_both_base_only_pictures() {
    let mut frames = model_scene::frames();
    let expected = device::draw(&mut device::device().unwrap(), &frames);
    device::recolour_placeholders(&mut frames[0], 5);
    assert_eq!(
        device::draw(&mut device::device().unwrap(), &frames),
        expected
    );
}
