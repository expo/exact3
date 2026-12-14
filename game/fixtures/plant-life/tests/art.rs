//! The garden's art: its table is the one the balance and the look read, every
//! crop, stage, fruit and prop the look names is a model the bake holds in its
//! group, and a session arrives every group before its first frame, in steps
//! of its bytes, with no model left a placeholder.

#[path = "../../../session/tests/alloc/counter.rs"]
mod counter;
mod support;

#[exact_game_core::development_only]
use exact_game_core::Owner;
use exact_game_core::{data, ViewId};
use exact_game_plant_life::art::ArtSeed;
use exact_game_plant_life::balance::{crop, KINDS};
use exact_game_plant_life::{art, host, look, Args, Drawn, IDENTITY, SEED};
#[exact_game_core::development_only]
use exact_game_plant_life::{Fruit, Plant, Seeded};
use exact_game_session::{Adding, Arrives, Origin, Refusal, Renderer, Seed, Session};
use support::art::{arrived, arrived_with, baked, Bake, Baked, Bound};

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
    let mut groups = art::groups().into_iter();
    assert_eq!(groups.next().as_deref(), Some("start"));
    for (kind, row) in rows.iter().enumerate() {
        let c = crop(kind as u8);
        assert!(row.contains(&format!("\"id\": \"{}\"", c.id)), "{row}");
        assert_eq!(art::IDS[kind], c.id);
        assert_eq!(groups.next().unwrap(), format!("crop-{}", c.id));
        assert_eq!(number(row, "height"), c.height, "{}'s height", c.id);
        let (fruit, size) = look::FRUIT_ART[kind];
        assert_eq!(colour(row, "fruit"), fruit, "{}'s fruit", c.id);
        assert_eq!(number(row, "fruit_size"), size, "{}'s fruit size", c.id);
    }
    assert_eq!(groups.next(), None);
}

#[test]
fn every_model_the_look_names_is_baked_in_its_group() {
    let cold = Bake::new("model-check");
    let b = std::thread::scope(|scope| {
        let mut calls: Vec<_> = (0..8).map(|_| scope.spawn(|| cold.get())).collect();
        let b = calls.remove(0).join().unwrap();
        for call in calls {
            assert!(std::ptr::eq(call.join().unwrap(), b));
        }
        b
    });
    assert_eq!(cold.generations(), 1, "eight cold calls generate once");

    let k = "const k = s === 4 ? 1 : (full * (0.3 + 0.7 * s / 4)) / size(m);";
    let seeded = Bake::seeded("model-check-seeded", (k, "const k = 1;"));
    assert!(!std::ptr::eq(seeded.get(), b));
    assert_eq!(seeded.generations(), 1, "a source seed makes its own bake");

    let every = Bake::generates_every_call("model-check-every");
    assert!(std::ptr::eq(every.get(), every.get()));
    assert_eq!(
        every.generations(),
        2,
        "the every-call seed is refused by its count"
    );
    let c = exact_game_asset::Catalogue::read(&b.catalogue).unwrap();
    let group = |path: &str| {
        let handle = data::fnv1a(path.as_bytes());
        c.find(handle)
            .unwrap_or_else(|| panic!("{path} is not baked"))
            .group
    };
    let named = |g: &str| data::fnv1a(g.as_bytes());
    let paths = art::paths();
    assert_eq!(paths.len(), 108);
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
    let (mut s, steps) = arrived(b, [640.0, 400.0]);
    let missing = s.arrives(|m: &mut art::Models| m.unarrived()).unwrap();
    assert_eq!(missing, Vec::<&str>::new(), "a model left a placeholder");
    // Each group's records and each picture once, a mebibyte a step, and a
    // step for each record's end: 15 groups of at most 12.
    let most = bytes.div_ceil(1 << 20) as u32 + 15 * 12;
    assert!(
        steps <= most,
        "{steps} steps for {bytes} bytes, over {most}"
    );
    s.frame(ViewId(0), 1.0).expect("a frame once arrived");
}

#[test]
fn native_startup_uses_one_store_of_selected_records() {
    use exact_game_asset::{AssetBundle, Shelf};
    use exact_game_asset_bake::model_picture::build_dual_family_bundle;
    use exact_game_plant_life::contract_hud::{
        contract_producers_with_assets, select_asset_family,
    };
    use exact_gpu_device::{encode, Capabilities};

    let dir = std::env::temp_dir().join(format!("plant-life-startup-{}", std::process::id()));
    let bake = support::art::generate(None, dir);
    let wire = build_dual_family_bundle(&bake).unwrap().encode().unwrap();
    let bundle = AssetBundle::decode(&wire).unwrap();
    // Allow startup but refuse a second copy of the selected records (LLP 1226.001 D3).
    for (caps, limit) in [
        (Capabilities::TEXTURE_COMPRESSION_ASTC, 19 << 20),
        (Capabilities::default(), 26 << 20),
    ] {
        let family = bundle.select(caps).unwrap();
        let (records, (_, extra_copy)) =
            counter::measure_with_bytes(|| bundle.records_for(family).unwrap());
        let (catalogue, selected, encoding) = select_asset_family(&wire, caps).unwrap();
        assert_eq!(encoding, family.encoding);
        assert!(catalogue == family.catalogue && selected == records);
        let payload: usize = records.iter().map(|r| r.1.len()).sum();
        let mut expected = Renderer::for_post(caps, 1, 1);
        let mut actual = Renderer::for_post(caps, 1, 1);
        // The session path receives owned records. Give it the same first-frame budget.
        host::producers(&mut expected);
        expected.layer_bound(u32::MAX);
        let mut models = art::add(&mut expected, &Shelf::default(), &family.catalogue).unwrap();
        for (digest, bytes) in records {
            models.record(digest, bytes).unwrap();
        }
        assert!(models.step(&mut expected, u32::MAX).unwrap());
        let (_, (calls, bytes)) = counter::measure_with_bytes(|| {
            contract_producers_with_assets(Some(&wire), caps, &mut actual).unwrap();
        });
        println!(
            "{encoding:?} requested {bytes} B in {calls} allocations for {payload} B of records"
        );
        assert!(bytes < limit, "{bytes} B allocated, limit {limit} B");
        assert!(
            bytes + extra_copy >= limit,
            "a full family copy must exceed the limit"
        );
        let compare = |actual: &mut Renderer, expected: &mut Renderer| {
            let upload = actual.upload();
            assert!(!upload.bytes.is_empty());
            assert!(encode(&upload) == encode(&expected.upload()));
        };
        compare(&mut actual, &mut expected);
        actual.rebuild(2);
        expected.rebuild(2);
        compare(&mut actual, &mut expected);
    }
}

#[test]
fn shared_picture_handles_cost_the_same_when_the_record_follows_the_first_model() {
    use exact_game_asset::{catalogue, Catalogue, Kind};
    let b = baked();
    let c = Catalogue::read(&b.catalogue).unwrap();
    let mut rows: Vec<_> = (0..c.len()).map(|i| c.entry(i).unwrap()).collect();
    // Give all seven texture handles one digest. The mound reveals only some
    // of them, so admitting its picture immediately would repeat the check.
    let mut pictures = rows.iter_mut().filter(|e| e.kind == Kind::ModelPicture);
    let shared = pictures.next().unwrap().digest;
    for picture in pictures {
        picture.digest = shared;
    }
    let catalogue = catalogue::write(c.layer, c.pools, &rows, &[]);
    let mound = c.find(art::MOUND.0).unwrap().digest;
    let mut records = b.records.clone();
    records.sort_by_key(|r| (r.0 != shared, r.0 != mound));
    let cost = |records: &[(u64, Vec<u8>)]| {
        let mut renderer = Renderer::for_post(Default::default(), 1, 1);
        host::producers(&mut renderer);
        counter::measure(|| art::arrive_all(&mut renderer, &catalogue, records).unwrap()).1
    };
    let before = cost(&records);
    records.swap(0, 1);
    assert_eq!(cost(&records), before);
}

#[test]
fn native_arrival_checks_duplicates_and_reports_missing_records() {
    let b = baked();
    let load = |records: &[(u64, Vec<u8>)]| {
        let mut renderer = Renderer::for_post(Default::default(), 1, 1);
        host::producers(&mut renderer);
        art::arrive_all(&mut renderer, &b.catalogue, records)
    };
    let mut records = b.records.clone();
    records.reverse();
    let (digest, mut bytes) = records.pop().unwrap();
    assert_eq!(
        load(&records).unwrap_err(),
        "1 records the catalogue names were not given"
    );
    records.push((digest, bytes.clone()));
    let (_, single) = counter::measure(|| load(&records).unwrap());
    records.push((digest, bytes.clone()));
    let (_, repeated) = counter::measure(|| load(&records).unwrap());
    assert_eq!(repeated, single);
    bytes[0] ^= 1;
    records.push((digest, bytes));
    let catalogue = exact_game_asset::Catalogue::read(&b.catalogue).unwrap();
    let entry = (0..catalogue.len())
        .filter_map(|i| catalogue.entry(i))
        .find(|e| e.digest == digest)
        .unwrap();
    assert_eq!(
        load(&records).unwrap_err(),
        format!(
            "{} for {:#018x}",
            exact_game_asset::Refused::Digest.code(),
            entry.handle
        )
    );
}

#[test]
fn a_hosts_bound_of_256_set_before_or_after_shelving_arrives_the_whole_art_with_no_step_over_it() {
    let b = baked();
    let bytes: usize = b.records.iter().map(|r| r.1.len()).sum();
    for bound in [Bound::Before(256), Bound::Shelved(256)] {
        let arrived = arrived_with(b, &b.catalogue, [640.0, 400.0], bound, None, None);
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
    let refused = arrived_with(b, &b.catalogue, size, Bound::Before(256), None, seed);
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
    let refused = arrived_with(b, &b.catalogue, size, Bound::Shelved(256), seed, None);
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
    let refused = arrived_with(b, &b.catalogue, size, Bound::Shelved(256), seed, None);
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

type Add = fn(&mut Adding<'_>, &exact_game_asset::Shelf, &[u8]) -> Result<art::Models, Refusal>;

/// Shelves, by `add`, a catalogue that lacks the gardener's body, and gives
/// the rest of the art: what fails, if anything, of its refusal.
fn short(add: Add) -> Result<(), String> {
    let b = baked();
    let catalogue = without(b, "art/farmer-body.glb");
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
    short(art::add_to).unwrap();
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

/// What a frame's report draws for each crop owner: its records, its
/// stand-ins, and whether its model is in a crop's group, not `start`'s.
#[exact_game_core::development_only]
fn crops_drawn(
    report: &exact_game_render_core::LookReport,
    c: &exact_game_asset::Catalogue,
    owners: &[Owner],
) -> Vec<(Owner, [usize; 3])> {
    let start = data::fnv1a(b"start");
    let groups: Vec<u64> = (0..c.len())
        .filter_map(|i| c.entry(i))
        .filter(|e| e.kind == exact_game_asset::Kind::Model)
        .map(|e| e.group)
        .collect();
    let drawn = |owner: &Owner| {
        let seen = report.seen.iter().filter(|s| s.owner == *owner);
        let mut drawn = [0; 3];
        for s in seen {
            let stand = s.record.sort >> 63 == 1;
            let model = match stand {
                true => (s.record.sort >> 40 & 0xffff) as usize,
                false => (s.record.words[1] & 0xff_ffff) as usize,
            };
            drawn[0] += 1;
            drawn[1] += usize::from(stand);
            drawn[2] = drawn[2].max(usize::from(groups[model] != start));
        }
        (owner.clone(), drawn)
    };
    owners.iter().map(drawn).collect()
}

/// A garden of every crop planted while no crop's group has arrived (the
/// carrot's, the first, withheld): each plant's crop and each fruit whose
/// model is in a crop's group draws its stand-in and nothing else, and once
/// the groups have arrived each crop draws its model and no stand-in.
#[exact_game_core::development_only]
fn stand_ins(seeded: Seeded) -> Result<(), String> {
    use exact_game_core::{Settings, Size, View};
    let b = baked();
    let c = exact_game_asset::Catalogue::read(&b.catalogue).unwrap();
    let carrot = data::fnv1a(b"crop-carrot");
    let group = (0..c.len())
        .filter_map(|i| c.entry(i))
        .filter(|e| e.group == carrot);
    let first = group.clone().next().unwrap().handle;
    let late: Vec<u64> = group.map(|e| e.digest).collect();
    let mut r = Renderer::new(Default::default(), 1, 1);
    host::producers(&mut r);
    let shelf = exact_game_asset::Shelf::default();
    let mut models = art::add(&mut r, &shelf, &b.catalogue).unwrap();
    for (digest, bytes) in b.records.iter().filter(|r| !late.contains(&r.0)) {
        models.record(*digest, bytes.clone()).unwrap();
    }
    assert_eq!(models.missing(), Some(first));
    assert!(
        !models.step(&mut r, u32::MAX).unwrap(),
        "the carrot's group waits"
    );
    let args = Args {
        seeded,
        ..Args::default()
    };
    let mut sim = exact_game_core::Sim::new::<Drawn>(args, SEED, IDENTITY).unwrap();
    let mut g = support::Garden::of(sim);
    g.develop(exact_game_plant_life::Development::DevFill(
        2 * KINDS as u32,
    ));
    g.step(support::s(16 * 60));
    sim = g.sim;
    let mut owners = Vec::new();
    let world = sim.world();
    world
        .query::<&Plant>()
        .for_each_entity(|e, _| owners.push(Owner::Entity(e)));
    world
        .query::<&Fruit>()
        .for_each_entity(|e, _| owners.push(Owner::Entity(e)));
    let size = Size {
        width: 640.0,
        height: 400.0,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let settings = Settings::default();
    r.advance(&mut sim, &mut [&mut view], 1, &settings);
    let waiting = crops_drawn(&r.report(&sim, &view, 1.0), &c, &owners);
    for (digest, bytes) in b.records.iter().filter(|r| late.contains(&r.0)) {
        models.record(*digest, bytes.clone()).unwrap();
    }
    assert_eq!(models.missing(), None);
    while !models.step(&mut r, u32::MAX).unwrap() {}
    r.advance(&mut sim, &mut [&mut view], 1, &settings);
    let arrived = crops_drawn(&r.report(&sim, &view, 1.0), &c, &owners);
    let unarrived = models.unarrived();
    let stood = waiting.iter().filter(|w| w.1[2] == 1).count();
    // The garden's 120 crops, of which six have their model in `start`.
    if !unarrived.is_empty() || (stood, owners.len()) != (114, 120) {
        return Err(format!(
            "{stood} of {} crops waiting; {unarrived:?}",
            owners.len()
        ));
    }
    for (owner, [records, stands, crop]) in waiting {
        if crop == 1 && (records, stands) != (1, 1) || crop == 0 && (records == 0 || stands != 0) {
            return Err(format!(
                "{owner:?} waiting draws {records} records, {stands} stand-ins"
            ));
        }
    }
    for (owner, [records, stands, _]) in arrived {
        if stands != 0 || records == 0 {
            return Err(format!(
                "{owner:?} arrived draws {records} records, {stands} stand-ins"
            ));
        }
    }
    Ok(())
}

#[exact_game_core::development_only]
#[test]
fn crops_planted_before_their_groups_arrive_draw_stand_ins_then_their_models() {
    stand_ins(Seeded::None).unwrap();
}

#[exact_game_core::development_only]
#[test]
#[cfg(debug_assertions)]
fn seeded_stand_ins_off_every_look_are_refused() {
    let refused = stand_ins(Seeded::StandInsOff).unwrap_err();
    assert!(
        refused.contains("waiting draws 1 records, 0 stand-ins"),
        "{refused}"
    );
}

#[exact_game_core::development_only]
#[test]
#[cfg(debug_assertions)]
fn seeded_stand_in_off_one_crops_look_is_refused() {
    let refused = stand_ins(Seeded::CropStandInOff).unwrap_err();
    assert!(
        refused.contains("waiting draws 1 records, 0 stand-ins"),
        "{refused}"
    );
}

#[test]
fn plant_life_multi_variant_compressed_bake_projects_and_falls_back_on_host_path() {
    use exact_game_asset::model_picture::{Encoding, Mips};
    use exact_game_asset_bake::{bake, Inputs, Memo, Seeds};
    use exact_gpu_device::{validate, Capabilities, Command, Format, ResourceTable};

    // Generate Plant Life's real art files into a temp dir, then bake with multi-variant manifest.
    let dir = std::env::temp_dir().join(format!("plant-life-compressed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let art_dir = dir.join("art");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let run = std::process::Command::new("bun")
        .arg(fixture.join("art/art.mjs"))
        .arg(&art_dir)
        .output()
        .expect("bun generates plant-life art");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    fn walk_dir(root: &std::path::Path, cur: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(cur)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk_dir(root, &p, out);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut base_files = Vec::new();
    walk_dir(&dir, &art_dir, &mut base_files);
    let _ = std::fs::remove_dir_all(&dir);

    let declared: Vec<_> = art::paths()
        .into_iter()
        .enumerate()
        .map(|(line, path)| exact_game_core::authoring::Asset {
            name: path.into(),
            kind: 5,
            code: false,
            path: path.into(),
            facts: vec![],
            file: "src/art.rs".into(),
            line: line as u32 + 1,
        })
        .collect();

    let mut multi_files = base_files.clone();
    multi_files.push((
        "manifest".into(),
        b"pictures astc4x4 astc8x8 bc7 rgba8\n".to_vec(),
    ));
    let multi = bake(
        &Inputs {
            root: "assets".into(),
            files: multi_files,
            declared: declared.clone(),
            named: vec![],
            hz: exact_game_plant_life::balance::HZ,
        },
        &Memo::default(),
        Seeds::default(),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));

    // Raw EXCV1 catalogue must be refused by unprojected Catalogue::read.
    assert!(exact_game_asset::Catalogue::read(&multi.catalogue).is_err());

    // Verify all 3 capability profiles through the real Plant Life host path (`Session::shelve_with`).
    for (caps, expected_enc, expected_fmt) in [
        (
            Capabilities::TEXTURE_COMPRESSION_ASTC | Capabilities::TEXTURE_COMPRESSION_BC,
            Encoding::Astc4x4,
            Format::Astc4x4UnormSrgb,
        ),
        (
            Capabilities::TEXTURE_COMPRESSION_BC,
            Encoding::Bc7,
            Format::Bc7RgbaUnormSrgb,
        ),
        (
            Capabilities::default(),
            Encoding::Rgba8,
            Format::Rgba8UnormSrgb,
        ),
    ] {
        let mut s = Session::new(1, 1);
        s.set_capabilities(caps);
        s.install_look_rows(support::look_rows()).unwrap();
        let args = data::encode(&Args::default());
        let origin = || Ok(Origin::of::<Drawn>(IDENTITY, args, SEED, host::producers));
        s.make(origin).unwrap();
        s.shelve_with(multi.catalogue.clone(), art::add_to)
            .expect("multi-variant catalogue projects and shelves");
        s.attach(ViewId(0), [640.0, 400.0], 1.0).unwrap();

        let wanted = s.arrives(|m: &mut art::Models| m.wanted()).unwrap();
        let mut pic_records = 0usize;
        for digest in wanted {
            let bytes = multi
                .records
                .iter()
                .find(|r| r.0 == digest)
                .expect("selected variant record exists")
                .1
                .to_vec();
            if let Ok(mips) = Mips::read(&bytes) {
                assert_eq!(
                    mips.encoding, expected_enc,
                    "host must fetch ONLY {expected_enc:?} records under {caps:?}"
                );
                pic_records += 1;
            }
            s.arrives(|m: &mut art::Models| m.record(digest, bytes))
                .unwrap()
                .unwrap();
        }
        assert_eq!(pic_records, 7, "Plant Life has 7 shared model textures");

        let mut table = ResourceTable::new(1, caps);
        let mut saw_expected_pool = false;
        while !s.arrived() {
            s.advance(0).unwrap();
            let frame = s.upload().unwrap();
            if !frame.commands.is_empty() {
                for cmd in &frame.commands {
                    if let Command::CreateMipTexture(_, desc, _) = cmd {
                        if desc.format == expected_fmt && desc.layers == 7 {
                            saw_expected_pool = true;
                        }
                    }
                }
                let changes = validate(&frame, &table).expect("upload frame passes validator");
                table.commit(changes);
            }
        }
        assert!(
            saw_expected_pool,
            "expected 7-layer {expected_fmt:?} mip pool under {caps:?}"
        );
        let missing = s.arrives(|m: &mut art::Models| m.unarrived()).unwrap();
        assert!(missing.is_empty());
        s.frame(ViewId(0), 1.0)
            .expect("first frame renders cleanly");
    }

    // Also test native window `art::arrive_all` with multi-variant catalogue under ASTC caps.
    let records_vec: Vec<(u64, Vec<u8>)> = multi
        .records
        .iter()
        .map(|(d, r)| (*d, r.to_vec()))
        .collect();
    let mut r = Renderer::new(Capabilities::TEXTURE_COMPRESSION_ASTC, 1, 1);
    host::producers(&mut r);
    art::arrive_all(&mut r, &multi.catalogue, &records_vec)
        .expect("native arrive_all projects EXCV1");

    // Compressed-only bake (no RGBA8 fallback) must fail closed with E0839 under default caps.
    let mut astc_only_files = base_files;
    astc_only_files.push(("manifest".into(), b"pictures astc4x4\n".to_vec()));
    let astc_only = bake(
        &Inputs {
            root: "assets".into(),
            files: astc_only_files,
            declared,
            named: vec![],
            hz: exact_game_plant_life::balance::HZ,
        },
        &Memo::default(),
        Seeds::default(),
    )
    .unwrap();
    let mut s = Session::new(1, 1);
    s.install_look_rows(support::look_rows()).unwrap();
    let args = data::encode(&Args::default());
    let origin = || Ok(Origin::of::<Drawn>(IDENTITY, args, SEED, host::producers));
    s.make(origin).unwrap();
    let err = String::from(s.shelve_with(astc_only.catalogue, art::add_to).unwrap_err());
    assert!(err.contains("E0839"), "expected E0839, got: {err}");
}

/// Exact block-rounded mip-chain VRAM bytes and Brotli transfer bytes vs PNG and RGBA8
/// across Plant Life's 7 shared model textures (`LLP 1232.006 D3`).
#[test]
#[ignore = "a reading, not a check"]
fn plant_life_compressed_texture_vram_and_brotli_reading() {
    use exact_game_asset::model_picture::{Encoding, Mips};
    use exact_game_asset_bake::{model_picture, Seeds};
    use std::io::Write;
    use std::process::{Command, Stdio};

    let dir = std::env::temp_dir().join(format!("plant-life-measure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let art_dir = dir.join("art");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let run = Command::new("bun")
        .arg(fixture.join("art/art.mjs"))
        .arg(&art_dir)
        .output()
        .expect("bun generates plant-life art");
    assert!(run.status.success());

    let brotli_len = |data: &[u8]| -> usize {
        let mut child = Command::new("bun")
            .args([
                "-e",
                "import { brotliCompressSync } from 'node:zlib'; const b = Buffer.from(await Bun.stdin.arrayBuffer()); console.log(brotliCompressSync(b).length);",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("bun brotli");
        child.stdin.take().unwrap().write_all(data).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    };

    let tex_dir = art_dir.join("textures");
    let mut names: Vec<_> = std::fs::read_dir(&tex_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();

    let mut png_raw = 0usize;
    let mut png_br = 0usize;
    let mut totals = [(0usize, 0usize, 0usize); 4]; // (vram, raw_exar, brotli_exar)
    let encs = [
        Encoding::Rgba8,
        Encoding::Astc4x4,
        Encoding::Astc8x8,
        Encoding::Bc7,
    ];

    for name in &names {
        let png = std::fs::read(tex_dir.join(name)).unwrap();
        png_raw += png.len();
        png_br += brotli_len(&png);
        for (i, &enc) in encs.iter().enumerate() {
            let rec = model_picture::bake_encoded(&png, true, enc, Seeds::default()).unwrap();
            let mips = Mips::read(&rec).unwrap();
            let vram = enc.chain_bytes(mips.size);
            let br = brotli_len(&rec);
            totals[i].0 += vram;
            totals[i].1 += rec.len();
            totals[i].2 += br;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);

    println!("Plant Life 7 shared textures ({:?}):", names);
    println!("  PNG source : raw = {png_raw} B, brotli = {png_br} B");
    for (i, &enc) in encs.iter().enumerate() {
        let (vram, raw, br) = totals[i];
        let vram_ratio = totals[0].0 as f64 / vram as f64;
        let br_ratio = totals[0].2 as f64 / br as f64;
        println!(
            "  {enc:?}: VRAM = {vram} B ({vram_ratio:.2}x vs RGBA8), raw EXAR = {raw} B, brotli = {br} B ({br_ratio:.2}x vs RGBA8 brotli)"
        );
    }
}
