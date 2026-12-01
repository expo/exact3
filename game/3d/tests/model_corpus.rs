//! An external baked corpus, rendered on a device into a numbered contact sheet.
#![cfg(not(target_arch = "wasm32"))]
use crate::device;
use crate::model_scene::encode;
use exact_game_3d::{Environment, ModelAssets, ModelLook, Solids, Sun};
use exact_game_asset::{Catalogue, Kind, Model, Shelf};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, Post, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Place, Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Command, Device, Handle, PresentTarget, SampleCount, SubmissionId, TextureDesc, TextureUsage,
};

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Spec {
    model: Model,
    pose: Pose,
}
impl Default for Spec {
    fn default() -> Self {
        Self {
            model: Model(0),
            pose: Pose::IDENTITY,
        }
    }
}
components! { resources: [Spec] }
struct Scene;
impl Game for Scene {
    type Args = Spec;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, args: &Spec) {
        w.insert_resource(*args);
    }
    fn tick(_: &mut World, _: &Input, _: &Spec) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let spec = *out.resource::<Spec>(w);
            out.instance("model")
                .look(Place(spec.pose))
                .look(ModelLook::of(spec.model));
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.4, -1.0, -0.6), 100000.0));
            out.instance("sky").look(Environment::day());
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        let rotation = Quat::from_axis_angle(Vec3::Y, 0.6) * Quat::from_axis_angle(Vec3::X, -0.42);
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(2.1, 1.65, 3.1),
                rotation,
                ..Pose::IDENTITY
            },
            Lens::perspective(0.7, 0.01),
        ));
        v.post(Grade {
            exposure: -14.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

#[test]
#[ignore = "external records and a device; writes the supplied evidence directory"]
fn every_external_model_draws_in_a_contact_sheet() {
    let root = std::path::PathBuf::from(std::env::var("EXACT_MODEL_RECORDS").unwrap());
    let output = std::path::PathBuf::from(std::env::var("EXACT_MODEL_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let catalogue = std::fs::read(root.join("catalogue")).unwrap();
    let c = Catalogue::read(&catalogue).unwrap();
    let names: Vec<_> = std::env::var("EXACT_MODEL_NAMES")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let side = if names.is_empty() { 96usize } else { 768 };
    let columns = if names.is_empty() { 20 } else { 3 };
    let entries: Vec<_> = (0..c.len())
        .filter_map(|i| c.entry(i))
        .filter(|e| e.kind == Kind::Model)
        .filter(|e| names.is_empty() || names.iter().any(|name| Model::named(name).0 == e.handle))
        .collect();
    assert!(
        !entries.is_empty(),
        "name at least one model in the catalogue"
    );
    let assets = ModelAssets::new(Shelf::default(), &catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.layer_bound(4 << 20);
    r.add(solids);
    r.add(Post::builtins().lit());
    let mut gpu = device::device().expect("corpus requires an adapter");
    let mut arrival = assets.group("corpus", 4 << 20).unwrap();
    loop {
        let waiting: Vec<_> = arrival.wanted().collect();
        if waiting.is_empty() {
            break;
        }
        for digest in waiting {
            arrival
                .record(
                    digest,
                    std::fs::read(root.join("records").join(format!("{digest:016x}"))).unwrap(),
                )
                .unwrap();
        }
    }
    let mut submission = 1;
    while !arrival.step(&mut r).unwrap() {
        gpu.submit(SubmissionId(submission), &r.upload());
        submission += 1;
    }
    gpu.submit(SubmissionId(submission), &r.upload());
    let spec = Spec {
        model: Model(entries[0].handle),
        pose: Pose::IDENTITY,
    };
    let mut sim = Sim::new::<Scene>(spec, 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: side as f32,
            height: side as f32,
        },
        1.0,
    )
    .lit();
    let rows = entries.len().div_ceil(columns);
    let mut sheet = vec![0; columns * rows * side * side * 4];
    let mut manifest = String::new();
    for (i, e) in entries.iter().enumerate() {
        let bytes = std::fs::read(root.join("records").join(format!("{:016x}", e.digest))).unwrap();
        let model = exact_game_asset::model::ModelRecord::read(&bytes).unwrap();
        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];
        for j in 0..model.counts()[2] {
            let p = model.part(j).unwrap();
            for k in 0..3 {
                low[k] = low[k].min(p.bounds[0][k]);
                high[k] = high[k].max(p.bounds[1][k]);
            }
        }
        let scale = 2.0 / (0..3).map(|k| high[k] - low[k]).fold(0.0f32, f32::max);
        let centre = Vec3::new(low[0] + high[0], low[1] + high[1], low[2] + high[2]) * 0.5;
        sim.edit(|w| {
            *w.resource_mut::<Spec>() = Spec {
                model: Model(e.handle),
                pose: Pose {
                    translation: -centre * scale,
                    scale: Vec3::splat(scale),
                    rotation: if std::env::var_os("EXACT_MODEL_UNDERSIDE").is_some() {
                        Quat::from_axis_angle(Vec3::X, std::f32::consts::PI)
                    } else {
                        Quat::IDENTITY
                    },
                },
            }
        });
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let target = Handle::new(0, 1);
        let mut frame = r.frame(&sim, &view, 1.0, PresentTarget::SharedTexture(target));
        if i == 0 {
            frame.commands.insert(
                0,
                Command::CreateTexture(
                    target,
                    TextureDesc {
                        size: exact_gpu_device::Size {
                            width: side as u32,
                            height: side as u32,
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
        }
        frame.commands.push(Command::ReadTexture {
            texture: target,
            into: 1,
        });
        let images = device::draw(&mut gpu, &[frame]);
        let bytes = &images[0];
        for y in 0..side {
            let dst = ((i / columns * side + y) * columns * side + i % columns * side) * 4;
            sheet[dst..dst + side * 4].copy_from_slice(&bytes[y * side * 4..(y + 1) * side * 4]);
        }
        if let Some(name) = names.iter().find(|name| Model::named(name).0 == e.handle) {
            std::fs::write(
                output.join(name).with_extension("png"),
                encode::rgba_png(side as u32, side as u32, bytes),
            )
            .unwrap();
        }
        manifest += &format!("{i}: {:016x} {:016x}\n", e.handle, e.digest);
    }
    std::fs::write(
        output.join("contact.png"),
        encode::rgba_png((columns * side) as u32, (rows * side) as u32, &sheet),
    )
    .unwrap();
    std::fs::write(output.join("contact.txt"), manifest).unwrap();
    println!(
        "CONTACT models={} size={}x{} uploads={submission}",
        entries.len(),
        columns * side,
        rows * side
    );
}
