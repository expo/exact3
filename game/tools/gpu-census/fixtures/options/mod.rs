use super::{Census, accepts, bound::accepted_up_to, text};
mod sprites;
use exact_game_2d::Atlas;
use exact_game_3d::{ModelAssets, Shadows, Shape, Solids};
use exact_game_asset::model_picture::CLASSES;
use exact_game_asset::{Cells, Entry, Kind, Place, Sampling, Shelf, catalogue};
use exact_game_post::{Bloom, Grade, Outline, Post, ToneMap, Vignette};

pub fn enumerate(census: &mut Census) {
    sprites::enumerate(census);
    for alpha in [0, 255] {
        census.producer(
            &format!("tile-alpha-{alpha}"),
            exact_game_tiles::Tiles::new(Atlas::flat(1, 1, &[[0, 0, 0, alpha]])),
        );
    }
    let shadowed =
        |n: u32| accepts(move || Solids::new().shadows(Shadows::new().cascades(n).size(16)));
    let cascades = accepted_up_to(1, 64, shadowed).unwrap();
    // A cascade's side is data.
    let side = |size: u32| {
        let mut s = Solids::new();
        s.shape(Shape::plane(1., 1.));
        s.shadows(Shadows::new().cascades(1).size(size));
        text(s)
    };
    assert_eq!(
        side(16),
        side(4096),
        "a cascade's side selects text; sweep it"
    );
    // A picture outside the classes, or a border past one, is refused.
    let (smallest, largest) = (CLASSES[0], CLASSES[CLASSES.len() - 1]);
    for (side, border) in [
        (smallest / 2, 1),
        (largest * 2, 1),
        (largest * 2, 0),
        (smallest, 2),
    ] {
        let refused = !accepts(move || {
            model_assets_of(&[(side, border)]).unwrap();
        });
        assert!(
            refused,
            "a model picture of {side} with border {border} is accepted; sweep it"
        );
    }
    // Solids alone, panes, or an attached model catalogue.
    // Glows and effects each join every other choice. The effects sweep includes
    // animated palettes and sockets.
    for cascades in 0..=cascades {
        for clustered in [false, true] {
            for mode in 0..5 {
                for (glowing, effects) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    if mode >= 3 && !effects {
                        continue;
                    }
                    let mut solids = Solids::new();
                    solids.shape(Shape::plane(1., 1.));
                    if cascades > 0 {
                        solids.shadows(Shadows::new().cascades(cascades).size(16));
                    }
                    if clustered && mode != 4 {
                        solids.lamps();
                    }
                    if glowing {
                        solids.glows();
                    }
                    if mode == 1 {
                        solids.panes();
                    }
                    if mode == 2 {
                        solids.models(model_assets_of(&[]).unwrap());
                    }
                    if effects {
                        solids.effects();
                    }
                    let glow = if glowing { "-1" } else { "" };
                    let motion = match mode {
                        3 => "-animated",
                        4 => "-socketed",
                        _ => "",
                    };
                    let effects = if effects { "-effects" } else { "" };
                    let case = format!(
                        "solids-{cascades}-{}-{}{glow}{motion}{effects}",
                        u8::from(clustered),
                        mode.min(2)
                    );
                    match mode {
                        3 => {
                            let (animated, _) = solids
                                .animated_models(model_assets_of(&[]).unwrap(), 1, 4)
                                .unwrap();
                            census.producer(&case, animated);
                        }
                        4 => {
                            let (mut socketed, _) = solids
                                .socket_models(model_assets_of(&[]).unwrap(), 1, 4)
                                .unwrap();
                            if clustered {
                                socketed.socket_lamps();
                            }
                            census.producer(&case, socketed);
                        }
                        _ => census.producer(&case, solids),
                    }
                }
            }
        }
    }
    census.producer("mesh-linear", exact_game_drift::meshes().linear());
    // The census's effects are the engine's built-ins, in its order.
    let all = (0..4).fold(Post::new(), add_effect);
    assert_eq!(
        text(Post::builtins()),
        text(all),
        "Post::builtins() is not the census's four effects; widen the census's effects"
    );
    post(census, &mut Vec::new());
    let bloom = || {
        Post::new()
            .effect::<Vignette>()
            .effect::<Bloom>()
            .effect::<Grade>()
    };
    census.producer("post-bloom-builder", bloom());
    census.producer(
        "post-bloom-declared",
        exact_game_post::post!(Vignette, Bloom, Grade),
    );
    census.producer("post-bloom-builder-lit", bloom().lit());
    census.producer(
        "post-bloom-declared-lit",
        exact_game_post::post!(lit; Vignette, Bloom, Grade),
    );
}

fn add_effect(p: Post, effect: u8) -> Post {
    match effect {
        0 => p.effect::<Vignette>(),
        1 => p.effect::<Grade>(),
        2 => p.effect::<ToneMap>(),
        _ => p.effect::<Outline>(),
    }
}

fn model_assets_of(pools: &[(u32, u32)]) -> Result<ModelAssets, String> {
    let entries = pools
        .iter()
        .enumerate()
        .map(|(i, &(side, border))| Entry {
            handle: i as u64 + 1,
            digest: i as u64,
            group: 0,
            bytes: 16 + (side * side * 4 - 1) / 3 * 4,
            kind: Kind::ModelPicture,
            place: Place::Unplaced,
            sampling: Sampling::Linear,
            border,
            layer: 0,
            origin: [0; 2],
            size: [side; 2],
            cells: Cells::Grid([side.trailing_zeros() + 1, 1]),
            keepers: 0,
        })
        .collect::<Vec<_>>();
    ModelAssets::new(
        Shelf::default(),
        &catalogue::write(256, [0; 2], &entries, &[]),
    )
    .map_err(|e| format!("{e:?}"))
}

fn post(census: &mut Census, order: &mut Vec<u8>) {
    if !order.is_empty() {
        for lit in [false, true] {
            let mut p = order.iter().copied().fold(Post::new(), add_effect);
            if lit {
                p = p.lit();
            }
            let code: String = order.iter().map(|i| char::from(b'0' + i)).collect();
            census.producer(&format!("post-{code}-{}", u8::from(lit)), p);
        }
    }
    for i in 0..4 {
        if !order.contains(&i) {
            order.push(i);
            post(census, order);
            order.pop();
        }
    }
}
