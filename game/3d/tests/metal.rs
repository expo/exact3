//! A model look overrides a material's metallic and roughness: a plain model
//! drawn with a metal override is the picture of the same model authored with
//! those values.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_3d::{Environment, ModelAssets, ModelLook, Solids, SolidsFault, Sun};
use exact_game_asset::{Kind, Model, Shelf};
use exact_game_asset_bake::{bake, Inputs, Memo, Named, Seeds};
use exact_game_core::math::Vec3;
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::Renderer;

use crate::device;
use crate::model_scene;
use model_scene::{encode, files};

const GOLD: [f32; 4] = [1.0, 0.7, 0.16, 1.0];

/// What the owner draws: the model authored gold, the plain model with gold's
/// base, metallic and roughness overridden, or with its base alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Drawn(pub u8);
components! { resources: [Drawn] }
struct Shown;
impl Game for Shown {
    type Args = Drawn;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, drawn: &Drawn) {
        w.insert_resource(*drawn);
    }
    fn tick(_: &mut World, _: &Input, _: &Drawn) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let drawn = w.resource::<Drawn>().0;
        p.global(|out| {
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.3, -0.4, -1.0), 1000.0));
            out.instance("sky").look(Environment::day());
            let plain = ModelLook::of(Model::named("plain.glb")).base(GOLD);
            out.instance("fruit").look(match drawn {
                0 => ModelLook::of(Model::named("gold.glb")),
                1 => plain.metallic(1.0).roughness(0.22),
                _ => plain,
            });
        });
    }
    fn view(r: &Read, v: &mut ViewTick) {
        model_scene::Scene::view(r, v);
    }
}

/// The textured triangle as two models: gold, a metal of roughness 0.22, and
/// plain white, a dielectric of roughness 0.9.
fn baked() -> model_scene::Baked {
    let mut input = Inputs {
        root: "models".into(),
        files: Vec::new(),
        declared: Vec::new(),
        named: Vec::new(),
        hz: 60,
    };
    let factors = [
        (
            "gold.glb",
            "\"metallicFactor\":1,\"roughnessFactor\":0.22,\"baseColorFactor\":[1,0.7,0.16,1]",
        ),
        ("plain.glb", "\"metallicFactor\":0,\"roughnessFactor\":0.9"),
    ];
    for (line, (name, factors)) in factors.into_iter().enumerate() {
        let (json, bin) = files::split(&files::textured("paint.png", true));
        let json = json.replace(
            "\"baseColorTexture\"",
            &format!("{factors},\"baseColorTexture\""),
        );
        input.files.push((name.into(), files::glb(&json, bin)));
        input.named.push(Named {
            path: name.into(),
            kind: Kind::Model,
            file: "scene".into(),
            line: line as u32 + 1,
        });
    }
    let white = encode::rgba_png(2, 2, &[255, 255, 255, 255].repeat(4));
    input.files.push(("paint.png".into(), white));
    let b = bake(&input, &Memo::default(), Seeds::default()).unwrap_or_else(|e| panic!("{e:?}"));
    let records = b.records.into_iter().map(|(h, b)| (h, b.to_vec()));
    model_scene::Baked {
        catalogue: b.catalogue,
        records: records.collect(),
    }
}

/// The picture of each of the three, drawn by one producer.
fn pictures(faults: &[SolidsFault]) -> Vec<Vec<u8>> {
    let b = baked();
    let assets = ModelAssets::new(Shelf::default(), &b.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    for fault in faults {
        solids.inject(*fault);
    }
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(solids);
    r.add(Post::builtins().lit());
    let mut group = assets.group("start", 1 << 20).unwrap();
    loop {
        let Some(digest) = group.wanted().next() else {
            break;
        };
        let bytes = b.records.iter().find(|r| r.0 == digest).unwrap().1.clone();
        group.record(digest, bytes).unwrap();
    }
    while !group.step(&mut r).unwrap() {}
    let size = Size {
        width: 96.0,
        height: 64.0,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let mut sim = Sim::new::<Shown>(Drawn(0), 1, Identity::default()).unwrap();
    let mut frames = Vec::new();
    for drawn in 0..3 {
        sim.edit(|w| w.resource_mut::<Drawn>().0 = drawn);
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        frames.push(model_scene::frame(&sim, &view, &mut r, drawn == 0));
    }
    let mut gpu = device::device().expect("the metal check needs an adapter");
    device::draw(&mut gpu, &frames)
}

/// Pixels of two pictures more than one apart in a channel.
fn apart(a: &[u8], b: &[u8]) -> usize {
    let far = |(a, b): (&[u8], &[u8])| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 1);
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|p| far(*p))
        .count()
}

/// The overridden model is the authored one's picture, and the base alone is
/// not: the override is what draws the metal.
fn metal(faults: &[SolidsFault]) -> Result<(), String> {
    let p = pictures(faults);
    let lit = p[0]
        .chunks_exact(4)
        .filter(|c| c[..3].iter().any(|v| *v > 30));
    let lit = lit.count();
    let (overridden, base) = (apart(&p[0], &p[1]), apart(&p[0], &p[2]));
    match (lit > 100, overridden, base > 100) {
        (true, 0, true) => Ok(()),
        _ => Err(format!(
            "{lit} pixels lit; the override {overridden} pixels from the authored metal, the base alone {base}"
        )),
    }
}

#[test]
fn a_metal_override_draws_what_the_model_authored_with_it_draws() {
    metal(&[]).unwrap();
}

#[test]
fn seeded_metal_unread_is_refused() {
    let refused = metal(&[SolidsFault::MetalUnread]);
    if cfg!(debug_assertions) {
        assert!(refused.unwrap_err().contains("the override"));
    }
}
