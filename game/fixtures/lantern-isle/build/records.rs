//! Rebuild the two records carried by the page from its glTF and scene.
use super::{Authored, Level};
use exact_game_core::{authoring::describe, data, Game};
use exact_game_scene::{resolve_current, Scenes};
use exact_game_scene_text::{bake, check, Desc};

pub fn records<G: Game>() -> (Vec<u8>, Vec<u8>) {
    let model =
        exact_game_asset_bake::gltf::bake(include_bytes!("../art/crate.gltf"), "crate.gltf")
            .expect("crate geometry")
            .record;
    let description = describe::<G, Authored>().expect("island description");
    let desc = Desc::read(&description.export()).expect("read description");
    let text = include_str!("../content/island.scene");
    let verdict = check(&desc, &[("island.scene".into(), text.into())]);
    assert_eq!(verdict.report(), "");
    let bundle = bake(&desc, &verdict).expect("bake island table");
    let scenes = resolve_current::<Authored>(Scenes::new(bundle), &G::registration())
        .expect("resolve island table");
    (
        model,
        data::encode(&scenes.tables().require::<Level>("island")),
    )
}
