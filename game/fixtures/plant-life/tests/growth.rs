//! A plant drawn smoothly grows through the whole of each stage, as its models
//! are baked: its drawn size at a quarter, a half and three quarters of a
//! stage rises, from its stage's model to the next stage's, which it meets as
//! the next stage begins, for every crop at every swap; a seedling meets the
//! first stage in its height and its reach both. The soil mound under it is
//! its own size throughout.

mod support;

use exact_game_asset::model::ModelRecord;
use exact_game_asset::Catalogue;
use exact_game_core::data;
use exact_game_core::math::Vec3;
use exact_game_plant_life::art;
use exact_game_plant_life::balance::KINDS;
use exact_game_plant_life::look::{self, Piece};
use support::art::{baked, baked_from, Baked};

/// A model's height above its origin and its reach from the vertical through
/// it, from its parts' bounds as the bake wrote them.
type Extent = [f32; 2];

/// Each crop's plant at each stage, as `extent` of its baked record.
fn extents(b: &Baked) -> Vec<[Extent; 5]> {
    let c = Catalogue::read(&b.catalogue).unwrap();
    let entries: Vec<_> = (0..c.len()).filter_map(|i| c.entry(i)).collect();
    let extent = |model: &str| {
        let handle = data::fnv1a(model.as_bytes());
        let e = entries.iter().find(|e| e.handle == handle).expect(model);
        let bytes = &b.records.iter().find(|r| r.0 == e.digest).expect(model).1;
        let record = ModelRecord::read(bytes).expect(model);
        let parts = (0..record.counts()[2]).filter_map(|i| record.part(i));
        parts.fold([0.0f32; 2], |[up, reach], p| {
            let [lo, hi] = p.bounds;
            let wide = [-lo[0], hi[0], -lo[2], hi[2]]
                .into_iter()
                .fold(reach, f32::max);
            [up.max(hi[1]), wide]
        })
    };
    let ids = art::IDS.iter();
    let stages = |id: &&str| std::array::from_fn(|s| extent(&format!("art/plant-{id}-{s}.glb")));
    ids.map(stages).collect()
}

/// How a plant is drawn: its pieces, given its kind, its stage and how far
/// through it.
type Drawn = fn(u8, u8, f32) -> [Piece; 2];

fn drawn(kind: u8, stage: u8, within: f32) -> [Piece; 2] {
    look::plant(kind, stage, within, false)
}

/// The drawn extent of `kind` `within` of the way through `stage`: its
/// model's, times its scale. Refused: a mound scaled or moved, and a plant
/// not on the mound's top or scaled unevenly.
fn sized(
    drawn: Drawn,
    models: &[[Extent; 5]],
    kind: u8,
    stage: u8,
    within: f32,
) -> Result<Extent, String> {
    let [soil, plant] = drawn(kind, stage, within).map(|p| p.pose());
    if soil.scale != Vec3::ONE || soil.translation != Vec3::ZERO {
        return Err(format!(
            "crop {kind}'s mound is drawn at {soil:?} in stage {stage}"
        ));
    }
    let top = Vec3::new(0.0, look::MOUND_TOP, 0.0);
    if plant.translation != top || plant.scale != Vec3::splat(plant.scale.x) {
        return Err(format!("crop {kind}'s plant is drawn at {plant:?}"));
    }
    let [up, reach] = models[kind as usize][stage as usize];
    Ok([up * plant.scale.x, reach * plant.scale.x])
}

/// What fails, if anything, of growth drawn by `drawn` over `models`.
fn grows(drawn: Drawn, models: &[[Extent; 5]]) -> Result<(), String> {
    let near = |a: f32, b: f32| (a - b).abs() <= 1e-3 * a.max(b);
    for kind in 0..KINDS as u8 {
        for stage in 0..4u8 {
            let id = art::IDS[kind as usize];
            let mut sizes = [[0.0; 2]; 5];
            for (n, w) in [0.0, 0.25, 0.5, 0.75, 1.0].into_iter().enumerate() {
                sizes[n] = sized(drawn, models, kind, stage, w)?;
            }
            let larger = sizes.map(|[up, reach]| up.max(reach));
            if larger.windows(2).any(|w| w[1] <= w[0]) {
                return Err(format!(
                    "{id}'s stage {stage} is drawn {larger:?} through it"
                ));
            }
            let [up, reach] = sized(drawn, models, kind, stage + 1, 0.0)?;
            let [end_up, end_reach] = sizes[4];
            let met = match stage {
                0 => near(end_up, up) && near(end_reach, reach),
                _ => near(end_up.max(end_reach), up.max(reach)),
            };
            if !met {
                return Err(format!(
                    "{id}'s stage {stage} ends at {:?}, and stage {} begins at {:?}",
                    sizes[4],
                    stage + 1,
                    [up, reach]
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn smooth_growth_rises_through_each_stage_to_the_next_stages_model_for_every_crop() {
    let models = extents(&baked());
    grows(drawn, &models).unwrap();
    for kind in 0..KINDS as u8 {
        let mature = drawn(kind, 4, 0.5)[1].pose().scale;
        assert_eq!(mature, Vec3::ONE, "a mature plant is its model's size");
    }
}

/// The reading this replaced: a seedling never scaled, and the scale held
/// between the stage's size and the next's.
fn old(kind: u8, stage: u8, grown: f32) -> [Piece; 2] {
    let mut pieces = drawn(kind, stage, 0.0);
    if let Piece::Model(pose, _) = &mut pieces[1] {
        let height = |g: f32| 0.3 + 0.7 * g.clamp(0.0, 1.0);
        let drawn = f32::from(stage) / 4.0;
        let most = height(drawn + 0.25) / height(drawn);
        let scale = (height(grown) / height(drawn)).clamp(1.0, most);
        pose.scale = Vec3::splat(if stage == 0 { 1.0 } else { scale });
    }
    pieces
}

#[test]
fn seeded_old_reading_is_refused() {
    let refused = grows(old, &extents(&baked())).unwrap_err();
    assert!(
        refused.starts_with("carrot's stage 0 is drawn"),
        "{refused}"
    );
}

/// The mound drawn as part of its plant, scaled with it.
fn mound_scaled(kind: u8, stage: u8, within: f32) -> [Piece; 2] {
    let mut pieces = drawn(kind, stage, within);
    let scale = pieces[1].pose().scale;
    if let Piece::Model(pose, _) = &mut pieces[0] {
        pose.scale = scale;
    }
    pieces
}

#[test]
fn seeded_mound_scaled_with_its_plant_is_refused() {
    let refused = grows(mound_scaled, &extents(&baked())).unwrap_err();
    assert!(refused.starts_with("crop 0's mound is drawn"), "{refused}");
}

#[test]
fn seeded_stages_as_authored_are_refused() {
    let k = "const k = s === 4 ? 1 : (full * (0.3 + 0.7 * s / 4)) / size(m);";
    let models = extents(&baked_from(Some((k, "const k = 1;"))));
    let refused = grows(drawn, &models).unwrap_err();
    assert!(refused.contains("ends at"), "{refused}");
}
