//! The garden's art: its table is the one the balance and the look read, every
//! crop, stage, fruit and prop the look names is a model the bake holds in its
//! group, and a session arrives every group before its first frame, in steps
//! of its bytes, with no model left a placeholder.

mod support;

use exact_game_core::{data, ViewId};
use exact_game_plant_life::art::ArtSeed;
use exact_game_plant_life::balance::{crop, KINDS};
use exact_game_plant_life::{art, host, look, Args, Drawn, IDENTITY, SEED};
use exact_game_session::{Arrives, Origin, Refusal, Renderer, Seed, Session};
use support::art::{arrived, arrived_with, baked, Baked, Bound};

/// A number after `"key": ` in a row of `crops.json`.
fn number(row: &str, key: &str) -> f32 {
    let at = row.find(&format!("\"{key}\": ")).expect(key) + key.len() + 4;
    let end = row[at..].find([',', '}']).expect("a number ends");
    row[at..at + end].parse().expect("a number")
}

fn colour(row: &str, key: &str) -> [f32; 3] {
    let at = row.find(&format!("\"{key}\": [")).expect(key) + key.len() + 5;
    let end = row[at..].find(']').expect("a colour ends");
    let values: Vec<f32> = row[at..at + end]
        .split(", ")
        .map(|v| v.parse().unwrap())
        .collect();
    values.try_into().expect("three channels")
}

#[test]
fn the_art_table_is_the_one_the_balance_and_the_look_read() {
    let rows: Vec<&str> = include_str!("../art/crops.json")
        .lines()
        .filter(|l| l.contains("\"id\""))
        .collect();
    assert_eq!(rows.len(), KINDS);
    for (kind, row) in rows.iter().enumerate() {
        let c = crop(kind as u8);
        assert!(row.contains(&format!("\"id\": \"{}\"", c.id)), "{row}");
        assert_eq!(art::IDS[kind], c.id);
        assert_eq!(number(row, "height"), c.height, "{}'s height", c.id);
        let (fruit, size) = look::FRUIT_ART[kind];
        assert_eq!(colour(row, "fruit"), fruit, "{}'s fruit", c.id);
        assert_eq!(number(row, "fruit_size"), size, "{}'s fruit size", c.id);
    }
}

#[test]
fn every_model_the_look_names_is_baked_in_its_group() {
    let b = baked();
    let c = exact_game_asset::Catalogue::read(&b.catalogue).unwrap();
    let group = |path: &str| {
        let handle = data::fnv1a(path.as_bytes());
        c.find(handle)
            .unwrap_or_else(|| panic!("{path} is not baked"))
            .group
    };
    let named = |g: &str| data::fnv1a(g.as_bytes());
    let paths = art::paths();
    assert_eq!(paths.len(), 122);
    for path in &paths {
        let crop = art::IDS.iter().find(|id| {
            path.starts_with(&format!("art/plant-{id}-"))
                || path.starts_with(&format!("art/fruit-{id}"))
        });
        let orchard = [
            "art/plant-apple-4.glb",
            "art/plant-mango-4.glb",
            "art/plant-coconut-4.glb",
        ];
        let want = match crop {
            Some(id) if !orchard.contains(path) => format!("crop-{id}"),
            _ => "start".into(),
        };
        assert_eq!(group(path), named(&want), "{path} is in {want}");
    }
}

#[test]
fn a_session_arrives_every_group_before_its_first_frame_in_steps_of_its_bytes() {
    let b = baked();
    let bytes: usize = b.records.iter().map(|r| r.1.len()).sum();
    let (mut s, steps) = arrived(&b, [640.0, 400.0]);
    let missing = s.arrives(|m: &mut art::Models| m.unarrived()).unwrap();
    assert_eq!(missing, Vec::<&str>::new(), "a model left a placeholder");
    // Each group's records and the pictures its models name again, a mebibyte
    // a step, and a step for each record's end: 15 groups of at most 12.
    let most = (2 * bytes).div_ceil(1 << 20) as u32 + 15 * 12;
    assert!(
        steps <= most,
        "{steps} steps for {bytes} bytes, over {most}"
    );
    s.frame(ViewId(0), 1.0).expect("a frame once arrived");
}

#[test]
fn a_hosts_bound_of_256_set_before_or_after_shelving_arrives_the_whole_art_with_no_step_over_it() {
    let b = baked();
    let bytes: usize = b.records.iter().map(|r| r.1.len()).sum();
    for bound in [Bound::Before(256), Bound::Shelved(256)] {
        let arrived = arrived_with(&b, &b.catalogue, [640.0, 400.0], bound, None, None);
        let (mut s, steps) = arrived.unwrap_or_else(|why| panic!("{bound:?}: {why}"));
        let missing = s.arrives(|m: &mut art::Models| m.unarrived()).unwrap();
        assert_eq!(missing, Vec::<&str>::new(), "a model left a placeholder");
        assert!(
            steps as usize > bytes / 256,
            "{steps} steps for {bytes} bytes at 256 bytes a step"
        );
        s.frame(ViewId(0), 1.0).expect("a frame once arrived");
    }
}

#[test]
fn seeded_default_bound_taken_at_shelving_is_refused() {
    let b = baked();
    let seed = Some(Seed::ShelfBoundDefault);
    let size = [640.0, 400.0];
    let refused = arrived_with(&b, &b.catalogue, size, Bound::Before(256), None, seed);
    if cfg!(debug_assertions) {
        let why = refused.err().expect("refused");
        assert!(
            why.contains("E0278") || why.contains("over the host's bound"),
            "{why}"
        );
    }
}

#[test]
fn seeded_art_arriving_at_its_own_bound_is_refused() {
    let b = baked();
    let seed = Some(ArtSeed::OwnBound);
    let size = [640.0, 400.0];
    let refused = arrived_with(&b, &b.catalogue, size, Bound::Shelved(256), seed, None);
    if cfg!(debug_assertions) {
        let why = refused.err().expect("refused");
        assert!(
            why.contains("layer_bound") || why.contains("over the host's bound"),
            "{why}"
        );
    }
}

#[test]
fn seeded_bound_given_afresh_to_each_group_is_refused() {
    let b = baked();
    let seed = Some(ArtSeed::BoundEachGroup);
    let size = [640.0, 400.0];
    let refused = arrived_with(&b, &b.catalogue, size, Bound::Shelved(256), seed, None);
    if cfg!(debug_assertions) {
        let why = refused.err().expect("refused");
        assert!(why.contains("over the host's bound of 256"), "{why}");
    }
}

/// The baked catalogue without the row of `path`.
fn without(b: &Baked, path: &str) -> Vec<u8> {
    let c = exact_game_asset::Catalogue::read(&b.catalogue).unwrap();
    let handle = data::fnv1a(path.as_bytes());
    let rows = (0..c.len()).filter_map(|i| c.entry(i));
    let rows: Vec<_> = rows.filter(|e| e.handle != handle).collect();
    assert_eq!(rows.len() + 1, c.len(), "{path} is baked");
    exact_game_asset::catalogue::write(c.layer, c.pools, &rows, &[])
}

type Add = fn(&mut Renderer, &exact_game_asset::Shelf, &[u8]) -> Result<art::Models, Refusal>;

/// Shelves, by `add`, a catalogue that lacks the gardener's body, and gives
/// the rest of the art: what fails, if anything, of its refusal.
fn short(add: Add) -> Result<(), String> {
    let b = baked();
    let catalogue = without(&b, "art/farmer-body.glb");
    let mut s = Session::new(1, 1);
    let args = data::encode(&Args::default());
    let origin = || Ok(Origin::of::<Drawn>(IDENTITY, args, SEED, host::producers));
    s.make(origin).unwrap();
    let refused = match s.shelve_with(catalogue, add) {
        Err(refused) => String::from(refused),
        Ok(()) => {
            s.attach(ViewId(0), [640.0, 400.0], 1.0).unwrap();
            let wanted = s.arrives(|m: &mut art::Models| m.wanted()).unwrap();
            for digest in wanted {
                let bytes = b.records.iter().find(|r| r.0 == digest).unwrap().1.clone();
                s.arrives(|m: &mut art::Models| m.record(digest, bytes))
                    .unwrap()
                    .unwrap();
            }
            let mut first = Ok(());
            while first.is_ok() && !s.arrived() {
                first = s.advance(0).and_then(|()| s.upload().map(drop));
            }
            let first = first.and_then(|()| s.frame(ViewId(0), 1.0).map(drop));
            return Err(format!("shelved; then {first:?}"));
        }
    };
    let named = [
        "art/farmer-body.glb",
        "bun game/fixtures/plant-life/build.mjs",
    ];
    match named.iter().all(|n| refused.contains(n)) {
        true => Ok(()),
        false => Err(format!(
            "refused without naming the file and the command: {refused}"
        )),
    }
}

#[test]
fn a_catalogue_that_lacks_a_model_the_garden_draws_is_refused_when_shelved() {
    short(art::add).unwrap();
}

#[test]
fn seeded_catalogue_unchecked_is_refused() {
    let refused = short(art::add_unchecked).unwrap_err();
    assert!(refused.starts_with("shelved; then Err"), "{refused}");
}

/// What each group's records weigh: the models of the group and the pictures
/// they name, raw, as JSON of each group's digests for a compressor to read.
/// `cargo test -p exact-game-plant-life --test art -- --ignored --nocapture`.
#[test]
#[ignore = "a reading, not a check"]
fn the_art_by_group() {
    let b = baked();
    let c = exact_game_asset::Catalogue::read(&b.catalogue).unwrap();
    let mut rows = Vec::new();
    for group in art::groups() {
        let id = data::fnv1a(group.as_bytes());
        let mut digests: Vec<u64> = Vec::new();
        for e in (0..c.len())
            .filter_map(|i| c.entry(i))
            .filter(|e| e.group == id)
        {
            let record = &b.records.iter().find(|r| r.0 == e.digest).unwrap().1;
            let model = exact_game_asset::model::ModelRecord::read(record).unwrap();
            digests.push(e.digest);
            for p in 0..model.counts()[5] {
                let picture = c.find(model.picture(p).unwrap()).unwrap();
                if !digests.contains(&picture.digest) {
                    digests.push(picture.digest);
                }
            }
        }
        let raw: usize = digests
            .iter()
            .map(|d| b.records.iter().find(|r| r.0 == *d).unwrap().1.len())
            .sum();
        let hex: Vec<String> = digests.iter().map(|d| format!("\"{d:016x}\"")).collect();
        rows.push(format!(
            "\"{group}\":{{\"raw\":{raw},\"records\":[{}]}}",
            hex.join(",")
        ));
    }
    println!("{{{}}}", rows.join(","));
}
