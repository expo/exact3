#[cfg(not(target_arch = "wasm32"))]
use crate::model_scene;
use exact_game_3d::{
    Material, MaterialId, ModelAssets, ModelLook, Shadows, Shape, ShapeId, Solid, Solids,
    SolidsFault, Sun, Vertex,
};
use exact_game_asset::{catalogue, Model, Shelf};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::Renderer;
use exact_gpu_device::{Command, PresentTarget};

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct DrawCfg {
    solid: bool,
    model: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Piece;

components! { saved: [Piece], resources: [DrawCfg] }

struct Scene;
impl Game for Scene {
    type Args = DrawCfg;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, args: &DrawCfg) {
        w.insert_resource(*args);
        if args.solid || args.model {
            w.spawn((Piece, Transform(Pose::IDENTITY)));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &DrawCfg) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let cfg = *w.resource::<DrawCfg>();
        if cfg.solid || cfg.model {
            p.global(|out| {
                out.instance("sun")
                    .look(Sun::new(-Vec3::Z, 1000.0).shadows(true));
            });
            p.each::<Piece>(w, |_, _, out| {
                if cfg.solid {
                    out.look(Solid::new(ShapeId(0), MaterialId(0)));
                }
                if cfg.model {
                    out.look(ModelLook::of(Model::named("model-0.glb")));
                }
            });
        }
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 0.0, 4.0),
                ..Pose::IDENTITY
            },
            Lens::orthographic(4.0),
        ));
    }
}

fn count_pipelines(frame: &exact_gpu_device::Frame) -> usize {
    frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::CreateRenderPipeline(..)))
        .count()
}

fn empty_pipelines(mode: u8, shadows: bool, panes: bool, eager: bool, materialize: bool) -> usize {
    let assets =
        ModelAssets::new(Shelf::default(), &catalogue::write(256, [0; 2], &[], &[])).unwrap();
    let mut solids = Solids::new();
    if shadows {
        solids.shadows(Shadows::new().size(64).cascades(1).distance(10.0));
    }
    if panes {
        solids.panes();
    }
    if eager {
        solids.inject(SolidsFault::EagerPipelines);
    }
    let mut r = Renderer::new(Default::default(), 1, 1);
    if materialize {
        r.materialize_pipelines();
    }
    if mode != 0 {
        let solids = if mode == 2 {
            solids.socket_models(assets, 1, 1)
        } else {
            solids.animated_models(assets, 1, 1)
        }
        .unwrap()
        .0;
        r.add(solids);
    } else {
        solids.models(assets);
        r.add(solids);
    }
    let mut sim = Sim::new::<Scene>(DrawCfg::default(), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 16.0,
            height: 16.0,
        },
        1.0,
    );
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    count_pipelines(&r.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1)),
    ))
}

fn drawn_solid_pipelines(eager: bool) -> (usize, usize) {
    let assets =
        ModelAssets::new(Shelf::default(), &catalogue::write(256, [0; 2], &[], &[])).unwrap();
    let mut solids = Solids::new();
    solids.shape(Shape {
        vertices: [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)]
            .map(|(x, y, z)| Vertex::new(Vec3::new(x, y, z), Vec3::Z))
            .to_vec(),
        indices: vec![0, 1, 2],
    });
    solids.material(Material::new([0.8; 3]));
    solids.shadows(Shadows::new().size(64).cascades(1).distance(10.0));
    solids.panes();
    if eager {
        solids.inject(SolidsFault::EagerPipelines);
    }
    let (solids, _) = solids.socket_models(assets, 1, 1).unwrap();
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(solids);
    r.add(Post::new().lit());
    let mut sim = Sim::new::<Scene>(
        DrawCfg {
            solid: true,
            model: false,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 16.0,
            height: 16.0,
        },
        1.0,
    )
    .lit();
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let first = count_pipelines(&r.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1)),
    ));
    let second = count_pipelines(&r.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1)),
    ));
    (first, second)
}

#[cfg(not(target_arch = "wasm32"))]
fn drawn_model_pipelines(eager: bool) -> (usize, usize) {
    let baked = model_scene::baked(1);
    let assets = ModelAssets::new(Shelf::default(), &baked.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.shadows(Shadows::new().size(64).cascades(1).distance(10.0));
    solids.panes();
    if eager {
        solids.inject(SolidsFault::EagerPipelines);
    }
    solids.models(assets.clone());
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(solids);
    r.add(Post::new().lit());
    model_scene::load(&assets, &baked, &mut r);
    let mut sim = Sim::new::<Scene>(
        DrawCfg {
            solid: false,
            model: true,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 16.0,
            height: 16.0,
        },
        1.0,
    )
    .lit();
    r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let first = count_pipelines(&r.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1)),
    ));
    let second = count_pipelines(&r.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(exact_gpu_device::Handle::new(0, 1)),
    ));
    (first, second)
}

fn check_lazy_empty(eager: bool) -> Result<(), String> {
    // Only the default opaque pipelines (one per vertex layout/variant base) are emitted
    // on an empty frame; shadow, depth, cutout, double-sided, and pane variants wait until drawn.
    let counts = [false, true]
        .map(|shadows| [0, 1, 2].map(|mode| empty_pipelines(mode, shadows, false, eager, false)));
    if counts != [[4, 5, 9], [4, 5, 9]] {
        return Err(format!(
            "empty scene emitted unexpected eager pipelines: {counts:?}"
        ));
    }
    let with_panes = empty_pipelines(0, true, true, eager, false);
    if with_panes != 4 {
        return Err(format!(
            "empty scene with panes emitted {with_panes} eager pipelines, expected 4"
        ));
    }
    Ok(())
}

fn check_lazy_drawn(eager: bool) -> Result<(), String> {
    let (first, second) = drawn_solid_pipelines(eager);
    // 9 eager base pipelines (sockets) + 2 lazy drawn (lit_opaque_sun + depth) + 1 drawn Post::new().lit() step = 12.
    if first != 12 {
        return Err(format!(
            "single-solid socket scene expected 12 pipelines on first frame, got {first}"
        ));
    }
    if second != 0 {
        return Err(format!(
            "steady frame emitted {second} pipelines after lazy warm-up"
        ));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (m_first, m_second) = drawn_model_pipelines(eager);
        // 4 eager base pipelines (models) + 2 lazy drawn (model lit_opaque_sun + model depth) + 1 drawn Post::new().lit() step = 7.
        if m_first != 7 {
            return Err(format!(
                "single-model scene expected 7 pipelines on first frame, got {m_first}"
            ));
        }
        if m_second != 0 {
            return Err(format!(
                "steady model frame emitted {m_second} pipelines after lazy warm-up"
            ));
        }
    }
    Ok(())
}

#[test]
fn model_capabilities_register_only_their_pipelines() {
    let counts = [false, true]
        .map(|shadows| [0, 1, 2].map(|mode| empty_pipelines(mode, shadows, false, false, true)));
    println!("pipelines [models, animated, sockets], no shadows / shadows: {counts:?}");
    assert_eq!(counts, [[23, 33, 69], [45, 65, 137]]);
}

#[test]
fn solids_and_model_pipelines_compile_lazily_on_first_draw() {
    check_lazy_empty(false).expect("empty lazy 3D pipeline law");
    check_lazy_drawn(false).expect("drawn lazy 3D pipeline law");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_eager_3d_pipelines_are_refused() {
    let empty_err = check_lazy_empty(true)
        .expect_err("SolidsFault::EagerPipelines must fail the empty lazy pipeline law");
    assert!(empty_err.contains("eager pipelines"), "{empty_err}");
    let drawn_err = check_lazy_drawn(true)
        .expect_err("SolidsFault::EagerPipelines must fail the drawn lazy pipeline law");
    assert!(drawn_err.contains("expected 12 pipelines"), "{drawn_err}");
}
