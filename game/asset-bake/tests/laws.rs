//! The bake's laws (LLP 1183.006 §3): no hash moves for a picture (law 1, the
//! hostless half); the bake is a function, of the same bytes from two
//! directories and as wasm (law 3); a bake after one file changed decodes one
//! file and makes one record (law 4). Each with the seed it refuses.

mod common;

use common::game::{declared, game, outputs, picture};
use exact_game_asset::{Facts, Picture};
use exact_game_asset_bake::{
    bake, bake_dir, prepare_dir, write_dir, write_dir_between, Inputs, Memo, Seeds,
};
use exact_game_core::*;
use exact_game_replay::Recorder;
use std::path::{Path, PathBuf};

const KEEPER: Picture = Picture::named("art/keeper.png");

/// A saved component naming a picture, and the frame a tick turns.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Shown {
    picture: Picture,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Frame(u32);

components! { saved: [Shown], resources: [Frame] }

struct Keeper;

impl Game for Keeper {
    type Args = ();
    fn registration() -> Registration {
        exact_game_asset::register(Registration::new().list(list()))
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn(Shown { picture: KEEPER });
        w.insert_resource(Frame(0));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let frames = w.resource::<Facts>().frames(KEEPER);
        let at = w.resource::<Frame>().0;
        w.resource_mut::<Frame>().0 = (at + 1) % frames;
    }
}

/// The keeper's assets: a sheet of `grid` frames whose pixels are `seed`'s.
fn keeper(seed: u32, grid: &str) -> Inputs {
    let files = vec![
        ("art/keeper.png".to_string(), picture(32, 16, seed)),
        (
            "art/keeper.png.import".to_string(),
            grid.as_bytes().to_vec(),
        ),
    ];
    let declared = vec![declared("art/keeper.png", 1, &["frames"], 3)];
    Inputs {
        root: "assets".into(),
        files,
        declared,
        named: Vec::new(),
        hz: 60,
    }
}

/// A world's hash, save and capsule after 30 ticks on the facts `seeds` bake.
fn run(seed: u32, grid: &str, seeds: Seeds) -> (u64, Vec<u8>, Vec<u8>) {
    let baked = bake(&keeper(seed, grid), &Memo::default(), seeds).expect("baked");
    let content = Content::default();
    let digest = content.add(baked.facts.clone());
    let mut sim =
        Sim::new_with::<Keeper>((), 7, Identity::default(), &content, &[(Facts::ID, digest)])
            .expect("made");
    let mut recorder = Recorder::start(&sim, 1).unwrap();
    for _ in 0..30 {
        sim.step(1);
        recorder.observe(&sim).expect("observed");
    }
    (sim.hash(), sim.save(), recorder.finish().unwrap().encode())
}

#[test]
fn law_1_a_picture_repainted_moves_no_hash_and_a_fact_asked_for_does() {
    let a = run(1, "grid 4 2\n", Seeds::default());
    assert_eq!(run(2, "grid 4 2\n", Seeds::default()), a, "repainted");
    let b = run(1, "grid 2 2\n", Seeds::default());
    assert_ne!(b.0, a.0, "frames changed");
    assert_ne!(b.1, a.1);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_pictures_digest_in_the_world_is_refused() {
    use exact_game_asset_bake::Seed;
    let seeds = Seeds::seeded(Seed::DigestInFacts);
    assert_ne!(run(2, "grid 4 2\n", seeds).0, run(1, "grid 4 2\n", seeds).0);
}

/// A fresh directory under the system's, unique to this test and process.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("asset-bake-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

fn write_files(dir: &Path, i: &Inputs) {
    for (path, bytes) in &i.files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn an_asset_directory_entry_error_refuses_preparation() {
    let at = scratch("walk-entry-error");
    let (assets, out) = (at.join("assets"), at.join("out"));
    let inputs = game(4, None);
    write_files(&assets, &inputs);
    let result = prepare_dir(
        &assets,
        &out,
        inputs.declared,
        Vec::new(),
        60,
        Seeds::seeded(exact_game_asset_bake::Seed::WalkEntryError),
    );
    let errors = result.err().expect("the entry error is refused");
    assert!(errors.iter().any(|e| e.contains("directory entry")));
    let _ = std::fs::remove_dir_all(at);
}

#[cfg(debug_assertions)]
#[test]
fn an_entry_error_while_cleaning_temporary_files_refuses_publication() {
    let at = scratch("cleanup-entry-error");
    let (assets, out) = (at.join("assets"), at.join("out"));
    let inputs = game(4, None);
    write_files(&assets, &inputs);
    let prepared = prepare_dir(
        &assets,
        &out,
        inputs.declared,
        Vec::new(),
        60,
        Seeds::seeded(exact_game_asset_bake::Seed::CleanupEntryError),
    )
    .expect("prepared");
    let errors = write_dir(&out, prepared)
        .err()
        .expect("the entry error is refused");
    assert!(errors.iter().any(|e| e.contains("directory entry")));
    let _ = std::fs::remove_dir_all(at);
}

/// Every file under `dir`, by its path from it.
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        match e.path().is_dir() {
            true => out.extend(
                tree(&e.path())
                    .into_iter()
                    .map(|(p, b)| (format!("{name}/{p}"), b)),
            ),
            false => out.push((name, std::fs::read(e.path()).unwrap())),
        }
    }
    out.sort();
    out
}

/// Bakes `i` from a directory under `at`, and gives what it wrote.
fn baked_from(at: &Path, i: &Inputs, seeds: Seeds) -> Vec<(String, Vec<u8>)> {
    let (assets, out) = (at.join("assets"), at.join("out"));
    write_files(&assets, i);
    bake_dir(&assets, &out, i.declared.clone(), Vec::new(), i.hz, seeds).expect("baked");
    tree(&out)
}

fn two_directories(seeds: Seeds, tag: &str) -> [Vec<(String, Vec<u8>)>; 2] {
    let i = game(40, None);
    let (a, b) = (
        scratch(&format!("{tag}-a")),
        scratch(&format!("{tag}-the-other")),
    );
    let out = [
        baked_from(&a.join("x"), &i, seeds),
        baked_from(&b.join("y/z"), &i, seeds),
    ];
    [a, b].iter().for_each(|d| drop(std::fs::remove_dir_all(d)));
    out
}

#[test]
fn law_3_two_directories_write_equal_bytes() {
    let [a, b] = two_directories(Seeds::default(), "law3");
    assert!(a.len() > 40, "{} files", a.len());
    assert_eq!(a, b);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_directory_in_a_record_is_refused() {
    let [a, b] = two_directories(
        Seeds::seeded(exact_game_asset_bake::Seed::RootInRecord),
        "law3-seeded",
    );
    assert_ne!(a, b);
}

#[test]
fn law_3_the_outputs_are_pinned_for_another_architecture() {
    let baked = bake(&game(40, None), &Memo::default(), Seeds::default()).expect("baked");
    assert_eq!(outputs(&baked), 0x05d8_5cc3_e4f3_9da5);
}

/// Bakes `n` files, repaints one, and bakes again with the first bake's memo:
/// what the second decoded and made.
fn after_one_changed(n: usize, seeds: Seeds) -> (u64, u64, u64, usize) {
    let first = bake(&game(n, None), &Memo::default(), Seeds::default()).expect("baked");
    let second = bake(&game(n, Some(n / 2)), &first.memo, seeds).expect("baked again");
    let w = second.work;
    (w.hashed, w.decoded, w.made, second.made.len())
}

/// The bound, stated before the run: one file decoded and one record made after
/// one file changed, at 100 files and at 800; every file's bytes hashed.
#[test]
fn law_4_one_file_changed_decodes_one_file() {
    for n in [100, 800] {
        let files = (n + n / 10) as u64;
        assert_eq!(
            after_one_changed(n, Seeds::default()),
            (files, 1, 1, 1),
            "at {n}"
        );
    }
    let i = game(100, None);
    let at = scratch("law4");
    let (assets, out) = (at.join("assets"), at.join("out"));
    write_files(&assets, &i);
    let first = bake_dir(
        &assets,
        &out,
        i.declared.clone(),
        Vec::new(),
        60,
        Seeds::default(),
    )
    .expect("baked");
    write_files(&assets, &game(100, Some(7)));
    let second = bake_dir(
        &assets,
        &out,
        i.declared.clone(),
        Vec::new(),
        60,
        Seeds::default(),
    )
    .expect("baked");
    let listed = std::fs::read_to_string(out.join("runtime-files")).unwrap();
    let mut current = vec!["catalogue".into(), "catalogue.paths".into(), "facts".into()];
    for (digest, _) in &second.baked.records {
        current.push(format!("records/{digest:016x}"));
    }
    assert_eq!(listed.lines().collect::<Vec<_>>(), current);
    assert!(tree(&out.join("records")).len() > second.baked.records.len());
    let _ = std::fs::remove_dir_all(&at);
    assert_eq!(
        (first.written, second.written, second.baked.work.decoded),
        (110, 1, 1)
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_everything_decoded_is_refused() {
    let got = after_one_changed(100, Seeds::seeded(exact_game_asset_bake::Seed::DecodeAll));
    assert_ne!(got, (110, 1, 1, 1));
}

/// Bakes a small game into a scratch directory, cuts its records short as a
/// bake killed while writing leaves them, keeps or removes the memo, and bakes
/// again: each record file then and as the first bake wrote it, and what the
/// second bake decoded.
#[allow(clippy::type_complexity)]
fn after_records_cut_short(
    keep_memo: bool,
    seeds: Seeds,
    tag: &str,
) -> (Vec<(String, Vec<u8>)>, Vec<(String, Vec<u8>)>, u64) {
    let i = game(10, None);
    let at = scratch(tag);
    let (assets, out) = (at.join("assets"), at.join("out"));
    write_files(&assets, &i);
    let bake = |seeds| bake_dir(&assets, &out, i.declared.clone(), Vec::new(), 60, seeds);
    bake(Seeds::default()).expect("baked");
    let whole = tree(&out.join("records"));
    for (name, bytes) in &whole {
        std::fs::write(out.join("records").join(name), &bytes[..bytes.len() / 2]).unwrap();
    }
    if !keep_memo {
        std::fs::remove_file(out.join("memo")).unwrap();
    }
    let decoded = bake(seeds).map(|r| r.baked.work.decoded).unwrap_or(0);
    let after = tree(&out.join("records"));
    let _ = std::fs::remove_dir_all(&at);
    (whole, after, decoded)
}

#[test]
fn a_record_cut_short_under_its_digest_is_made_again() {
    let (whole, after, decoded) = after_records_cut_short(false, Seeds::default(), "cut");
    assert_eq!(after, whole);
    assert_eq!(decoded, 11);
}

#[test]
fn a_memo_naming_a_record_cut_short_decodes_its_file_again() {
    let got =
        std::panic::catch_unwind(|| after_records_cut_short(true, Seeds::default(), "cut-memo"));
    let (whole, after, decoded) = got.expect("the bake panicked");
    assert_eq!(after, whole);
    assert_eq!(decoded, 11);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_record_trusted_because_it_exists_is_refused() {
    let seeds = Seeds::seeded(exact_game_asset_bake::Seed::RecordTrusted);
    let (whole, after, _) = after_records_cut_short(false, seeds, "cut-seeded");
    assert_ne!(after, whole);
    let got = std::panic::catch_unwind(|| after_records_cut_short(true, seeds, "cut-memo-seeded"));
    // A memo trusted panics where it meets the damaged record, or keeps it.
    if let Ok((whole, after, _)) = got {
        assert_ne!(after, whole);
    }
}

/// The files a bake publishes beside its records, in `out`.
fn published(out: &Path) -> Vec<Option<Vec<u8>>> {
    let names = [
        "catalogue",
        "catalogue.paths",
        "facts",
        "memo",
        "runtime-files",
    ];
    names.map(|n| std::fs::read(out.join(n)).ok()).to_vec()
}

/// Two games baked into one directory, the second's publication run from
/// inside the first's, once the first has opened its temporary file for
/// `catalogue.paths` and written nothing to it: what each publishes alone,
/// what the directory then holds, and the second's refusals.
#[allow(clippy::type_complexity)]
fn interleaved(
    seeds: Seeds,
    tag: &str,
) -> ([Vec<Option<Vec<u8>>>; 2], Vec<Option<Vec<u8>>>, Vec<String>) {
    let at = scratch(tag);
    let games = [game(4, None), game(12, None)];
    let prepare = |i: &Inputs, assets: &Path, out: &Path| {
        write_files(assets, i);
        prepare_dir(assets, out, i.declared.clone(), Vec::new(), 60, seeds).expect("baked")
    };
    let alone = [0, 1].map(|g| {
        let out = at.join(format!("alone{g}"));
        let prepared = prepare(&games[g], &at.join(format!("assets{g}")), &out);
        write_dir(&out, prepared).expect("written");
        published(&out)
    });
    let out = at.join("out");
    let [a, b] = [0, 1].map(|g| prepare(&games[g], &at.join(format!("assets{g}")), &out));
    let (mut b, mut refused) = (Some(b), Vec::new());
    let _ = write_dir_between(&out, a, &mut |path| {
        if path.ends_with("catalogue.paths") {
            if let Some(b) = b.take() {
                refused = write_dir(&out, b).err().unwrap_or_default();
            }
        }
    });
    let after = published(&out);
    let _ = std::fs::remove_dir_all(&at);
    (alone, after, refused)
}

#[test]
fn a_bake_publishing_into_a_directory_another_is_publishing_into_is_refused() {
    let ([a, b], after, refused) = interleaved(Seeds::default(), "two-bakes");
    assert!(
        after == a || after == b,
        "the outputs are a mixture of two bakes"
    );
    assert_eq!(after, a, "the first bake's outputs");
    assert!(refused.iter().any(|r| r.contains(".lock")), "{refused:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_one_shared_temporary_name_or_no_lock_is_refused() {
    use exact_game_asset_bake::Seed::{SharedPart, Unlocked};
    for (seed, tag) in [
        (SharedPart, "two-bakes-shared"),
        (Unlocked, "two-bakes-unlocked"),
    ] {
        let ([a, b], after, _) = interleaved(Seeds::seeded(seed), tag);
        assert!(after != a && after != b, "{seed:?} left one bake's outputs");
    }
}

/// Temporary files a killed bake left beside an output and beside a record,
/// and what of them is there after the next bake.
fn leftovers(seeds: Seeds, tag: &str) -> Vec<String> {
    let at = scratch(tag);
    let (assets, out) = (at.join("assets"), at.join("out"));
    let i = game(4, None);
    write_files(&assets, &i);
    let bake = || bake_dir(&assets, &out, i.declared.clone(), Vec::new(), 60, seeds);
    bake().expect("baked");
    let left = ["catalogue.9-2.part", "memo.part", "records/00ff.9-1.part"];
    left.iter()
        .for_each(|l| std::fs::write(out.join(l), b"cut sho").unwrap());
    bake().expect("baked");
    let names = tree(&out).into_iter().map(|(name, _)| name);
    let kept = names.filter(|n| n.ends_with(".part")).collect();
    let _ = std::fs::remove_dir_all(&at);
    kept
}

#[test]
fn a_temporary_file_a_killed_bake_left_is_removed_by_the_next() {
    assert_eq!(
        leftovers(Seeds::default(), "leftovers"),
        Vec::<String>::new()
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_leftover_kept_is_refused() {
    let seeds = Seeds::seeded(exact_game_asset_bake::Seed::LeftoversKept);
    assert_eq!(leftovers(seeds, "leftovers-kept").len(), 3);
}
