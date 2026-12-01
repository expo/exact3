//! Three generated models, a shared mip pool, a sun and one material override.
#![allow(dead_code)]

#[cfg(not(target_arch = "wasm32"))]
#[path = "../../../asset-bake/tests/common/encode.rs"]
pub(crate) mod encode;
#[cfg(not(target_arch = "wasm32"))]
#[path = "../../../asset-bake/tests/models/mod.rs"]
pub(crate) mod files;
use exact_game_3d::{ModelAssets, ModelLook, Shadows, Solids, Sun};
#[cfg(not(target_arch = "wasm32"))]
use exact_game_asset::Kind;
use exact_game_asset::{Model, Shelf};
#[cfg(not(target_arch = "wasm32"))]
use exact_game_asset_bake::{bake, Inputs, Memo, Named, Seeds};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, Post, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Command, Frame, Handle, PresentTarget, SampleCount, TextureDesc, TextureUsage,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Args {
    pub count: u32,
    pub models: u32,
    pub shadow: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Tint(pub u8);
components! { saved: [Tint], resources: [Args] }
pub struct Scene;

fn name(i: u32) -> String {
    format!("model-{i}.glb")
}
pub fn model(i: u32) -> Model {
    Model::named(&name(i))
}

impl Game for Scene {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(*args);
        for i in 0..args.count {
            w.spawn(Transform(Pose {
                translation: Vec3::new((i % 3) as f32 * 1.3 - 1.8, -0.5, 0.0),
                ..Pose::IDENTITY
            }));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &Args) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let args = w.resource::<Args>();
        p.global(|out| {
            out.instance("sun")
                .look(Sun::new(-Vec3::Z, 1000.0).shadows(args.shadow));
        });
        p.each::<Transform>(w, |e, _, out| {
            let mut look = ModelLook::of(model(e.index % args.models));
            if let Some(tint) = w.get::<Tint>(e) {
                look = look
                    .base([f32::from(tint.0) / 255.0, 0.3, 0.1, 1.0])
                    .emissive([0.1; 3]);
            }
            out.look(look);
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 0.0, 5.0),
                ..Pose::IDENTITY
            },
            Lens::perspective(0.7, 0.1),
        ));
        v.post(Grade {
            exposure: -8.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

mod bundle;
pub use bundle::Baked;

#[cfg(not(target_arch = "wasm32"))]
pub fn baked(models: u32) -> Baked {
    let mut input = Inputs {
        root: "models".into(),
        files: Vec::new(),
        declared: Vec::new(),
        named: Vec::new(),
        hz: 60,
    };
    for i in 0..models {
        let (json, bin) = files::split(&files::textured("paint.png", true));
        let colour = match i % 3 {
            0 => "[1,0.1,0.1,1]",
            1 => "[0.1,1,0.1,1]",
            _ => "[0.1,0.1,1,0.7]",
        };
        let json = json.replace(
            "\"baseColorTexture\"",
            &format!("\"metallicFactor\":0,\"baseColorFactor\":{colour},\"baseColorTexture\""),
        );
        let alpha = match i % 3 {
            1 => ",\"alphaMode\":\"MASK\",\"alphaCutoff\":0.5",
            2 => ",\"alphaMode\":\"BLEND\"",
            _ => "",
        };
        let json = json.replace(
            "\"materials\":[{",
            &format!("\"materials\":[{{\"doubleSided\":true{alpha},"),
        );
        let json = if i == 1 {
            json.replace(
                "\"mesh\":0",
                "\"mesh\":0,\"scale\":[-1,1,1],\"translation\":[1,0,0]",
            )
        } else {
            json
        };
        input.files.push((name(i), files::glb(&json, bin)));
        input.named.push(Named {
            path: name(i),
            kind: Kind::Model,
            file: "scene".into(),
            line: i + 1,
        });
    }
    input.files.push((
        "paint.png".into(),
        encode::rgba_png(2, 2, &[255, 255, 255, 255].repeat(4)),
    ));
    let b = bake(&input, &Memo::default(), Seeds::default()).unwrap_or_else(|e| panic!("{e:?}"));
    Baked {
        catalogue: b.catalogue,
        records: b
            .records
            .into_iter()
            .map(|(h, b)| (h, b.to_vec()))
            .collect(),
    }
}

pub fn setup(args: Args, arrive: bool) -> (Sim, View, Renderer, ModelAssets) {
    setup_with(args, arrive, |solids| solids)
}

pub fn setup_with<P: exact_game_render_core::Producer>(
    args: Args,
    arrive: bool,
    wrap: impl FnOnce(Solids) -> P,
) -> (Sim, View, Renderer, ModelAssets) {
    let b = baked(args.models);
    let assets = ModelAssets::new(Shelf::default(), &b.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    if args.shadow {
        solids.shadows(Shadows::new().size(32).cascades(1).distance(10.0));
    }
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(wrap(solids));
    r.add(Post::builtins().lit());
    if arrive {
        let mut arrival = assets.group("start", 65536).unwrap();
        loop {
            let waiting: Vec<_> = arrival.wanted().collect();
            if waiting.is_empty() {
                break;
            }
            for digest in waiting {
                arrival
                    .record(
                        digest,
                        b.records.iter().find(|r| r.0 == digest).unwrap().1.to_vec(),
                    )
                    .unwrap();
            }
        }
        while !arrival.step(&mut r).unwrap() {
            assert!(arrival.written() <= 65536);
        }
    }
    let mut sim = Sim::new::<Scene>(args, 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 96.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    (sim, view, r, assets)
}

pub fn frame(sim: &Sim, view: &View, r: &mut Renderer, create: bool) -> Frame {
    let target = Handle::new(0, 1);
    let mut f = r.frame(sim, view, 1.0, PresentTarget::SharedTexture(target));
    if create {
        f.commands.insert(
            0,
            Command::CreateTexture(
                target,
                TextureDesc {
                    size: exact_gpu_device::Size {
                        width: 96,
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
    }
    f.commands.push(Command::ReadTexture {
        texture: target,
        into: 1,
    });
    f
}

pub fn frames() -> Vec<Frame> {
    let (mut sim, mut view, mut r, _) = setup(
        Args {
            count: 3,
            models: 3,
            shadow: true,
        },
        true,
    );
    let first = frame(&sim, &view, &mut r, true);
    sim.edit(|w| {
        w.insert(
            Entity {
                index: 0,
                generation: 0,
            },
            Tint(40),
        );
    });
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    vec![first, frame(&sim, &view, &mut r, false)]
}

#[cfg(target_arch = "wasm32")]
pub fn baked(models: u32) -> Baked {
    assert_eq!(models, 3);
    bundle::read(include_bytes!(env!("MODEL_ASSETS")))
}
