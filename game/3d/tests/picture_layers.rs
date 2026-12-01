//! A catalogue the model producer is made from: a layer of a pool names one
//! picture, and a model has no more parts than its owner's records leave it.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_3d::{ModelAssets, MODEL_PARTS};
use exact_game_asset::record::ReadSeed;
use exact_game_asset::{Cells, Entry, Kind, Place, Refused, Sampling, Shelf};

/// A picture of 256 on a side, of the colour pool, on `layer`.
fn picture(handle: u64, digest: u64, layer: u32) -> Entry {
    Entry {
        handle,
        digest,
        group: 0,
        bytes: 349540,
        kind: Kind::ModelPicture,
        place: Place::Unplaced,
        sampling: Sampling::Linear,
        border: 1,
        layer,
        origin: [0; 2],
        size: [256; 2],
        cells: Cells::Grid([9, 1]),
        keepers: 0,
    }
}

/// Makes the assets of `entries`, the shelf seeded as asked: the refusal's
/// message, if it panics.
fn made(entries: &[Entry], seed: Option<ReadSeed>) -> Result<Result<(), Refused>, String> {
    let catalogue = exact_game_asset::catalogue::write(256, [0; 2], entries, &[]);
    let shelf = Shelf::default();
    // A seed is a development build's; a release build reads the check alone.
    if let Some(_seed) = seed {
        #[cfg(debug_assertions)]
        shelf.seed(_seed);
    }
    let made = || ModelAssets::new(shelf, &catalogue).map(drop);
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(made));
    made.map_err(|e| e.downcast_ref::<String>().cloned().unwrap_or_default())
}

/// Two pictures of other digests placed on one layer are refused, naming both;
/// one picture named by two rows on its layer is not.
fn layers(seed: Option<ReadSeed>) -> Result<(), String> {
    let shared = [picture(1, 10, 0), picture(2, 10, 0), picture(3, 11, 1)];
    made(&shared, seed)?.map_err(|e| format!("{e:?}"))?;
    let two = [picture(1, 10, 0), picture(2, 11, 0)];
    match made(&two, seed) {
        Err(m) if m.contains("pictures 0x1 and 0x2 are both on layer 0 of models.colour.256") => {
            Ok(())
        }
        other => Err(format!("two pictures on one layer: {other:?}")),
    }
}

#[test]
fn two_pictures_on_one_layer_are_refused_naming_both() {
    layers(None).unwrap();
}

#[test]
fn seeded_places_unchecked_are_refused() {
    let refused = layers(Some(ReadSeed::PlaceUnchecked));
    if cfg!(debug_assertions) {
        assert!(refused
            .unwrap_err()
            .starts_with("two pictures on one layer: Ok"));
    }
}

/// A catalogue of a model of `parts` parts, which its reader refuses past
/// the parts an owner leaves a model's records.
#[test]
fn a_model_of_more_parts_than_its_owner_leaves_is_refused() {
    let model = |parts| Entry {
        kind: Kind::Model,
        bytes: 16384,
        sampling: Sampling::Nearest,
        border: 0,
        size: [24, 36],
        cells: Cells::Grid([parts, 1]),
        ..picture(1, 10, 0)
    };
    assert!(made(&[model(MODEL_PARTS)], None).unwrap().is_ok());
    let past = [model(MODEL_PARTS + 1)];
    let write = || exact_game_asset::catalogue::write(256, [0; 2], &past, &[]);
    let refused = std::panic::catch_unwind(write).unwrap_err();
    let refused = refused.downcast_ref::<String>().unwrap();
    assert!(refused.ends_with("E0824"), "{refused}");
}

#[test]
fn different_picture_pools_register_one_model_shader_and_layout() {
    use exact_game_3d::{Shadows, Solids};
    use exact_game_render_core::{text_key, Renderer};
    use exact_gpu_device::{BindingKind, Command, Format, Stages};

    let pictures: Vec<_> = [1, 0]
        .into_iter()
        .flat_map(|border| {
            exact_game_asset::model_picture::CLASSES
                .into_iter()
                .map(move |side| (border, side))
        })
        .enumerate()
        .map(|(i, (border, side))| Entry {
            border,
            size: [side; 2],
            cells: Cells::Grid([side.trailing_zeros() + 1, 1]),
            bytes: 16 + (side * side * 4 - 1) / 3 * 4,
            ..picture(i as u64 + 1, i as u64, 0)
        })
        .collect();

    let register = |entries: &[Entry]| {
        let catalogue = exact_game_asset::catalogue::write(256, [0; 2], entries, &[]);
        let mut r = Renderer::new(Default::default(), 1, 1);
        r.record_selections().unwrap();
        let mut solids = Solids::new();
        solids.models(ModelAssets::new(Shelf::default(), &catalogue).unwrap());
        solids.shadows(Shadows::new().cascades(3).size(16));
        solids.lamps();
        r.add(solids);
        let text = r.shaders().pop().unwrap().text;
        let selection = r.selections().pop().unwrap().unwrap();
        r.write_layer("models.colour.256", 0, [0, 0, 1, 1], &[0; 4]);
        let frame = r.upload();
        let arrays: Vec<_> = frame
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                Command::CreateTexture(_, d) if d.layers != 0 => Some((d, 1)),
                Command::CreateMipTexture(_, d, levels) => Some((d, *levels)),
                _ => None,
            })
            .collect();
        assert_eq!(arrays.len(), pictures.len());
        for ((desc, levels), pool) in arrays.into_iter().zip(&pictures) {
            let side = if entries.contains(pool) {
                pool.size[0]
            } else {
                1
            };
            assert_eq!([desc.size.width, desc.size.height], [side; 2]);
            assert_eq!(desc.layers, 1);
            assert_eq!(levels, side.trailing_zeros() + 1);
            assert_eq!(
                desc.format,
                if pool.border == 1 {
                    Format::Rgba8UnormSrgb
                } else {
                    Format::Rgba8Unorm
                }
            );
        }
        let groups: Vec<_> = frame
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                Command::CreateBindGroupLayout(handle, entries) => Some((*handle, entries.clone())),
                _ => None,
            })
            .collect();
        let mut widest = 0;
        for cmd in &frame.commands {
            if let Command::CreatePipelineLayout(_, layout) = cmd {
                let count = layout
                    .iter()
                    .flat_map(|h| &groups.iter().find(|(g, _)| g == h).unwrap().1)
                    .filter(|b| {
                        b.visibility != Stages::Vertex
                            && matches!(
                                b.kind,
                                BindingKind::Texture
                                    | BindingKind::TextureArray
                                    | BindingKind::DepthTexture
                            )
                    })
                    .count();
                widest = widest.max(count);
            }
        }
        let layouts: Vec<_> = groups.into_iter().map(|(_, entries)| entries).collect();
        (text, selection, layouts, widest)
    };
    let (base, all) = (register(&pictures[..1]), register(&pictures));
    assert_eq!(
        text_key(&base.0),
        text_key(&all.0),
        "catalogues register different keys"
    );
    assert_eq!(base.0, all.0);
    assert_eq!(base.1, all.1);
    assert_eq!(base.2, all.2);
    assert_eq!(base.3, 9);
    assert_eq!(base, register(&[]));
}
