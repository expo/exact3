//! Handles and `assets!` (LLP 1183.006 B2): a handle is its path's hash, typed,
//! eight bytes, rolled as its path; a sound's is the audio crate's id of the same
//! text; each declaration reaches the description with its file and line.

use exact_game_asset::{assets, Asset, Kind, Model, Picture, Sound};
use exact_game_audio::SoundId;
use exact_game_core::data::{encode, fnv1a};
use exact_game_core::RollKey;

assets! {
    pub KEEPER: Picture = "art/keeper.png", facts(frames, size);
    THUD: Sound = "sfx/thud.wav", facts(ticks);
    BEEP: Sound = code "beep";
}

#[test]
fn a_handle_is_its_paths_hash_in_eight_bytes() {
    assert_eq!(KEEPER, Picture(fnv1a(b"art/keeper.png")));
    assert_eq!(encode(&KEEPER), fnv1a(b"art/keeper.png").to_le_bytes());
    assert_eq!(THUD.0, SoundId::named("sfx/thud.wav").0);
    assert_eq!(BEEP.0, SoundId::named("beep").0);
    assert_eq!(KEEPER.words(), "art/keeper.png".words());
    assert_eq!(THUD.words(), "sfx/thud.wav".words());
    const TREE: Model = Model::named("tree.glb");
    assert_eq!(TREE.words(), "tree.glb".words());
    assert_eq!(encode(&TREE), fnv1a(b"tree.glb").to_le_bytes());
    assert_eq!(
        (Picture::KIND, Sound::KIND, Model::KIND),
        (Kind::Picture, Kind::Sound, Kind::Model)
    );
}

#[test]
fn each_declaration_is_listed_with_its_file_and_line() {
    let source = include_str!("handles.rs");
    let line = |name: &str| {
        let at = source
            .lines()
            .position(|l| l.trim_start().contains(&format!("{name}: ")));
        at.expect("declared") as u32 + 1
    };
    let listed: Vec<_> = ASSETS
        .iter()
        .map(|d| (d.name, d.kind, d.code, d.path, d.facts, d.line))
        .collect();
    assert_eq!(
        listed,
        [
            (
                "KEEPER",
                1,
                false,
                "art/keeper.png",
                &["frames", "size"][..],
                line("KEEPER")
            ),
            (
                "THUD",
                2,
                false,
                "sfx/thud.wav",
                &["ticks"][..],
                line("THUD")
            ),
            ("BEEP", 2, true, "beep", &[][..], line("BEEP")),
        ]
    );
    assert!(ASSETS
        .iter()
        .all(|d| d.file.ends_with("asset/tests/handles.rs")));
}
