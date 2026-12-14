//! The post producer's family (effect lists in every order, built-in and authored,
//! two authored effects of one type name, lit, and each seed), the tile and mesh
//! producers', and a game's own producer: its own text, with and without the
//! displayed time, with and without a selection it records.
use super::drive::{Groups, case, generate};
use super::sprites::{DEPTHS, shelf};
use exact_game_2d::Atlas;
use exact_game_asset::Texture;
use exact_game_mesh::{MeshFault, Meshes};
use exact_game_post::{Bloom, Grade, Outline, Post, PostSeed, ToneMap, Vignette, post};
use exact_game_render_core::{
    Blend as CoreBlend, Changes, Pass, Pipeline, Producer, Records, Registrar, Reported, Role,
    ViewMath,
};
use exact_game_tiles::Tiles;

/// Authored effects with one name and independently varied source and pass declarations.
macro_rules! authored {
    ($module:ident, $name:literal, $gain:literal $(, $item:item)*) => {
        pub mod $module {
            use exact_game_core::*;
            use exact_game_post::{Effect, Parameters};
            use exact_game_render_core::{FieldBlend, SnippetField};

            #[derive(Clone, Copy, Debug, PartialEq, Data)]
            pub struct Glow {
                pub gain: f32,
            }
            components! { looks: [Glow] }
            impl Effect for Glow {
                $($item)*
                const NAME: &'static str = $name;
                const WGSL: &'static str = concat!(
                    "fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: \
                     array<vec4f, 8>) -> vec4f {\n    return colour * p[0].x * ",
                    $gain,
                    ";\n}\n@fragment fn glow_fragment() -> @location(0) vec4f { return vec4f(1.0); }\n"
                );
                const FIELDS: &'static [SnippetField] = &[SnippetField {
                    name: "gain",
                    blend: FieldBlend::Blend,
                }];
                fn parameters(&self, out: &mut Parameters) {
                    out.f32(self.gain);
                }
            }
        }
    };
}
authored!(one, "glow", "0.5");
authored!(two, "glow", "2.0");

// Identical source used as a single pass, a depth-reading pass, and a step module.
authored!(depth, "glow", "0.5", const DEPTH: bool = true;);
authored!(
    steps,
    "glow",
    "0.5",
    const STEPS: Option<&'static exact_game_post::EffectSteps> = Some(&super::GLOW_STEPS);
);
authored!(
    filtered,
    "glow",
    "0.5",
    const STEPS: Option<&'static exact_game_post::EffectSteps> = Some(&super::FILTERED_STEPS);
);
const GLOW_STEPS: exact_game_post::EffectSteps = exact_game_post::EffectSteps {
    single: "glow_fragment",
    vertex: "post_vertex",
    steps: &[exact_game_post::EffectStep {
        fragment: "glow_fragment",
        reads: [&["post.scene"], &["post.a"], &["post.b"]],
        target: None,
        level: 0,
        filtered: false,
        blend: CoreBlend::Opaque,
    }],
};
const FILTERED_STEPS: exact_game_post::EffectSteps = exact_game_post::EffectSteps {
    steps: &[
        exact_game_post::EffectStep {
            target: Some(("glow.half", 1)),
            level: 1,
            filtered: true,
            blend: CoreBlend::Alpha,
            ..GLOW_STEPS.steps[0]
        },
        exact_game_post::EffectStep {
            ..GLOW_STEPS.steps[0]
        },
    ],
    ..GLOW_STEPS
};

fn observed(post: impl Producer) -> (exact_game_render_core::Selection, String) {
    let mut r = exact_game_render_core::Renderer::for_post(Default::default(), 1, 1);
    r.record_selections().unwrap();
    r.add(post);
    (
        r.selections().pop().unwrap().unwrap(),
        r.shaders().pop().unwrap().text,
    )
}

#[test]
fn the_builder_and_declaration_record_the_same_text_and_selection() {
    let single = || Post::new().effect::<Vignette>().effect::<Grade>();
    let multi = || {
        Post::new()
            .effect::<Vignette>()
            .effect::<Bloom>()
            .effect::<Grade>()
    };
    assert_eq!(observed(single()), observed(post!(Vignette, Grade)));
    assert_eq!(
        observed(single().lit()),
        observed(post!(lit; Vignette, Grade))
    );
    assert_eq!(observed(multi()), observed(post!(Vignette, Bloom, Grade)));
    assert_eq!(
        observed(multi().lit()),
        observed(post!(lit; Vignette, Bloom, Grade))
    );
}

#[test]
fn pipeline_options_that_leave_the_text_alone_keep_its_selection() {
    assert_eq!(
        observed(post!(steps::Glow)),
        observed(post!(filtered::Glow))
    );
    assert_eq!(observed(post!(one::Glow)), observed(post!(depth::Glow)));
}

#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub const POST_SEEDS: [PostSeed; 9] = {
    use PostSeed::*;
    [
        TransfersDropped,
        NarrowTargets,
        Unscoped,
        DepthRequirementIgnored,
        ProducerChoosesDepth,
        PayloadFreeSkipped,
        PayloadCopied,
        TimeDeadlineDropped,
        SingleFallbackDropsDepth,
    ]
};

#[allow(dead_code)]
fn every_post_seed(s: PostSeed) {
    use PostSeed::*;
    match s {
        TransfersDropped
        | NarrowTargets
        | Unscoped
        | DepthRequirementIgnored
        | ProducerChoosesDepth
        | PayloadFreeSkipped
        | PayloadCopied
        | TimeDeadlineDropped
        | SingleFallbackDropsDepth => (),
    }
}

#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub const MESH_FAULTS: [MeshFault; 6] = {
    use MeshFault::*;
    [
        EveryPart,
        MaterialEach,
        LastPartWrap,
        TintBeforeRelease,
        ModelLimitIgnored,
        TintWithoutPreflight,
    ]
};

#[allow(dead_code)]
fn every_mesh_fault(f: MeshFault) {
    use MeshFault::*;
    match f {
        EveryPart | MaterialEach | LastPartWrap | TintBeforeRelease | ModelLimitIgnored
        | TintWithoutPreflight => (),
    }
}

fn effect(p: Post, n: usize) -> Post {
    match n {
        1 => p.effect::<Vignette>(),
        2 => p.effect::<Grade>(),
        3 => p.effect::<ToneMap>(),
        4 => p.effect::<Outline>(),
        5 => p.effect::<one::Glow>(),
        6 => p.effect::<two::Glow>(),
        _ => p.effect::<Bloom>(),
    }
}

/// A game's own producer: its name, its text, and the selection it records, if
/// any; `time` asks for the displayed tick.
pub struct Own {
    name: &'static str,
    text: String,
    part: Option<&'static [u32]>,
    time: bool,
}

impl Own {
    pub fn new(name: &'static str, text: &str, part: Option<&'static [u32]>) -> Own {
        let text = format!(
            "@vertex fn own_vertex() -> @builtin(position) vec4f {{ return vec4f({}); }}\n\
             @fragment fn own_fragment() -> @location(0) vec4f {{ return vec4f(1.0); }}\n\
             // {text}\n",
            "0.0, 0.0, 0.0, 1.0"
        );
        Own {
            name,
            text,
            part,
            time: false,
        }
    }
}

impl Producer for Own {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name(self.name);
        r.shader(self.text.clone());
        if let Some(part) = self.part {
            r.shader_part(1, part);
        }
        if self.time {
            r.displayed_tick();
        }
        r.pipeline(
            Pipeline::new(Role::Color, "own_vertex", &[])
                .procedural()
                .fragment("own_fragment")
                .blend(CoreBlend::Alpha),
        );
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn register_chain(groups: &mut Groups, name: &str, make: fn(Post) -> Post) {
    groups.register(&format!("post-{name}-unlit"), |r| r.add(make(Post::new())));
    groups.register(&format!("post-{name}-lit-first"), |r| {
        r.add(make(Post::new().lit()))
    });
    groups.register(&format!("post-{name}-lit-last"), |r| {
        r.add(make(Post::new()).lit())
    });
}

fn post_chains(groups: &mut Groups) {
    macro_rules! chain {
        ($name:literal; $effect:ty $(, $bloom:ty)?) => {{
            let builder = |post: Post| post.effect::<$effect>()$(.effect::<$bloom>())?;
            let direct = |mut post: Post| {
                post.declare::<$effect>();
                $(post.declare::<$bloom>();)?
                post
            };
            register_chain(groups, concat!($name, "-builder"), builder);
            register_chain(groups, concat!($name, "-direct"), direct);
            $(
                register_chain(groups, concat!($name, "-direct-with-built-bloom"), |mut post| {
                    post.declare::<$effect>();
                    post.effect::<$bloom>()
                });
            )?
            groups.register(concat!("post-", $name, "-macro-unlit"), |r| {
                r.add(post!($effect $(, $bloom)?));
            });
            groups.register(concat!("post-", $name, "-macro-lit-first"), |r| {
                r.add(post!(lit; ToneMap, $effect $(, $bloom)?));
            });
            groups.register(concat!("post-", $name, "-macro-lit-last"), |r| {
                r.add(post!(lit; $effect $(, $bloom)?));
            });
        }};
    }
    chain!("single"; one::Glow);
    chain!("steps"; steps::Glow);
    chain!("depth"; depth::Glow);
    chain!("single-bloom"; one::Glow, Bloom);
    chain!("steps-bloom"; steps::Glow, Bloom);
    chain!("depth-bloom"; depth::Glow, Bloom);
}

pub fn family(groups: &mut Groups) {
    post_chains(groups);
    // Effect lists of up to three, built-in and authored, lit, and the seed.
    generate(&[8, 8, 8, 2, 1 + 6], 120, |p| {
        let name = case("post", p);
        let p = p.clone();
        groups.register(&name, move |r| {
            let mut post = p[..3]
                .iter()
                .filter(|n| **n > 0)
                .fold(Post::new(), |post, n| effect(post, *n));
            if p[3] == 1 {
                post = post.lit();
            }
            #[cfg(debug_assertions)]
            if p[4] > 0 {
                post = post.seeded(POST_SEEDS[p[4] - 1]);
            }
            r.add(post);
        });
    });
    groups.register("post-builtins", |r| r.add(Post::builtins()));
    groups.register("scaled-scene", |r| {
        r.add(exact_game_post::ScaledScene::default());
    });
    for lit in [false, true] {
        groups.register(&format!("post-declared-bloom-{lit}"), |r| {
            if lit {
                r.add(post!(lit; Vignette, Bloom, Grade));
            } else {
                r.add(post!(Vignette, Bloom, Grade));
            }
        });
    }
    // Tiles from an atlas with and without alpha, and kept (waiting or not), with each seed.
    generate(&[4, 1 + 6 + DEPTHS.len()], 4, |p| {
        let name = case("tiles", p);
        let p = p.clone();
        groups.register(&name, move |r| {
            match p[0] {
                2 => return r.add(Tiles::of(&shelf(0), Texture(1))),
                3 => return r.add(Tiles::of_with::<false>(&shelf(0), Texture(1))),
                _ => (),
            }
            let alpha = [255, 0][p[0]];
            #[allow(unused_mut)]
            let mut t = Tiles::new(Atlas::flat(1, 1, &[[0, 0, 0, alpha]]));
            #[cfg(debug_assertions)]
            match p[1] {
                0 => (),
                1 => t.seed_forget_removed(),
                2 => t.seed_ignore_alpha(),
                3 => t.seed_ignore_blend(),
                4 => t.seed_unscoped(),
                5 => t.seed_retain_slots(),
                6 => t.seed_rebuild_all(),
                n => t.seed_layer_depth(DEPTHS[n - 7]),
            }
            r.add(t);
        });
    });
    // Meshes, linear or not, with each fault.
    generate(&[2, 1 + 6], 2, |p| {
        let name = case("meshes", p);
        let p = p.clone();
        groups.register(&name, move |r| {
            let mut m = Meshes::new();
            let vertex = |x: f32| exact_game_mesh::Vertex {
                position: exact_game_core::math::Vec3::new(x, 0.0, 0.0),
                colour: [255; 4],
            };
            m.model(exact_game_mesh::Model {
                vertices: vec![vertex(0.0), vertex(1.0), vertex(2.0)],
                indices: vec![0, 1, 2],
                parts: vec![exact_game_mesh::Part {
                    indices: 0..3,
                    pose: exact_game_core::math::Pose::IDENTITY,
                    tint: [255; 4],
                }],
            });
            #[cfg(debug_assertions)]
            if p[1] > 0 {
                m.inject(MESH_FAULTS[p[1] - 1]);
            }
            r.add(if p[0] == 1 { m.linear() } else { m });
        });
    });
    // A game's own producer, two texts under one name: with a recorded part each,
    // with the displayed time alone, and with both.
    for (n, text) in ["first", "second"].into_iter().enumerate() {
        let parts: [&'static [u32]; 2] = [&[1], &[2]];
        for (time, part) in [
            (false, Some(parts[n])),
            (true, None),
            (true, Some(parts[n])),
        ] {
            let name = format!("own-{text}-{}-{}", u8::from(time), u8::from(part.is_some()));
            let add = |r: &mut exact_game_render_core::Renderer| {
                let mut own = Own::new("own", text, part);
                own.time = time;
                r.add(own);
            };
            match part {
                Some(_) => groups.register(&name, add),
                None => groups.register_undeclared(&name, add),
            }
        }
    }
}
