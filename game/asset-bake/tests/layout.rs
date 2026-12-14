//! Layout, placement, the catalogue and the ledger (LLP 1183.006 B4, B6, B8):
//! a linear picture's rectangles set apart by a replicated border, colour in
//! transparent texels beside opaque ones, groups sharing no layer, a picture
//! larger than a layer refused, tiles kept whole, the facts asked for, and each
//! budget refused over. Each with the seed it refuses.

mod common;

use common::encode::{rgba_png, wav};
use common::game::{declared, picture};
use exact_game_asset::catalogue::{Catalogue, Cells, Place};
use exact_game_asset::record::{self, Sampling};
use exact_game_asset::{Facts, Picture, Sound};
use exact_game_asset_bake::{bake, Baked, Inputs, Memo, Refusal, Seeds};
use exact_game_core::authoring::Asset;
use exact_game_core::data::decode;

fn inputs(files: &[(&str, Vec<u8>)], declared: Vec<Asset>) -> Inputs {
    let files = files
        .iter()
        .map(|(p, b)| (p.to_string(), b.clone()))
        .collect();
    Inputs {
        root: "assets".into(),
        files,
        declared,
        named: Vec::new(),
        hz: 60,
    }
}

fn baked(i: &Inputs, seeds: Seeds) -> Result<Baked, Vec<Refusal>> {
    bake(i, &Memo::default(), seeds)
}

/// A sheet of four cells 4 pixels square, each one flat colour, with a clear
/// black texel at each cell's far corner, as a painting program exports one.
fn sheet() -> Vec<u8> {
    let mut rgba = Vec::new();
    for y in 0..4u32 {
        for x in 0..16u32 {
            let cell = (x / 4) as u8;
            let clear = x % 4 == 3 && y == 3;
            let colour = [60 * cell + 10, 200 - 40 * cell, 7, 255];
            rgba.extend(if clear { [0; 4] } else { colour });
        }
    }
    rgba_png(16, 4, &rgba)
}

fn record_of(b: &Baked, path: &str) -> Vec<u8> {
    let c = Catalogue::read(&b.catalogue).expect("a catalogue");
    let e = c.find(Picture::named(path).0).expect("an entry");
    b.records
        .iter()
        .find(|r| r.0 == e.digest)
        .expect("its record")
        .1
        .to_vec()
}

/// Whether every texel in the ring around each rectangle is the rectangle's
/// nearest edge texel: neither the next cell nor the clear corner leaks in.
fn bordered(b: &Baked) -> bool {
    let bytes = record_of(b, "art/sheet.png");
    let r = record::picture(&bytes).expect("a record");
    let mut px = vec![0; r.pixel_bytes()];
    r.pixels_into(&mut px).expect("sized");
    let at = |x: u32, y: u32| px[(y * r.width + x) as usize * 4..][..4].to_vec();
    r.border == 1
        && (0..r.frames()).all(|i| {
            let c = r.rect(i).expect("a cell");
            let ring = (c.x - 1..c.x + c.w + 1).flat_map(|x| [(x, c.y - 1), (x, c.y + c.h)]);
            let ring = ring.chain((c.y..c.y + c.h).flat_map(|y| [(c.x - 1, y), (c.x + c.w, y)]));
            ring.collect::<Vec<_>>().into_iter().all(|(x, y)| {
                let near = (x.clamp(c.x, c.x + c.w - 1), y.clamp(c.y, c.y + c.h - 1));
                at(x, y) == at(near.0, near.1)
            })
        })
}

fn sheet_game() -> Inputs {
    let files = [
        ("art/sheet.png", sheet()),
        (
            "art/sheet.png.import",
            b"grid 4 1\nfilter linear\n".to_vec(),
        ),
    ];
    inputs(
        &files,
        vec![declared("art/sheet.png", 1, &["frames", "size"], 3)],
    )
}

#[test]
fn a_linear_pictures_cells_are_set_apart_by_a_replicated_border() {
    let b = baked(&sheet_game(), Seeds::default()).expect("baked");
    assert!(bordered(&b));
    let r = record_of(&b, "art/sheet.png");
    let r = record::picture(&r).expect("a record");
    assert_eq!(
        (r.width, r.height, r.sampling, r.frames()),
        (24, 6, Sampling::Linear, 4)
    );
    let facts: Facts = decode(&b.facts).expect("facts");
    assert_eq!(facts.frames(Picture::named("art/sheet.png")), 4);
    assert_eq!(facts.size(Picture::named("art/sheet.png")), [16, 4]);
}

#[test]
fn colour_is_copied_into_a_clear_texel_beside_an_opaque_one() {
    let b = baked(&sheet_game(), Seeds::default()).expect("baked");
    let bytes = record_of(&b, "art/sheet.png");
    let r = record::picture(&bytes).expect("a record");
    let mut px = vec![0; r.pixel_bytes()];
    r.pixels_into(&mut px).expect("sized");
    let c = r.rect(1).expect("the second cell");
    let corner = &px[((c.y + 3) * r.width + c.x + 3) as usize * 4..][..4];
    assert_eq!(corner, [70, 160, 7, 0]);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_no_border_and_no_bleed_are_refused() {
    use exact_game_asset_bake::Seed;
    let b = baked(&sheet_game(), Seeds::seeded(Seed::NoBorder)).expect("baked");
    assert!(!bordered(&b));
    let b = baked(&sheet_game(), Seeds::seeded(Seed::NoBleed)).expect("baked");
    let bytes = record_of(&b, "art/sheet.png");
    let r = record::picture(&bytes).expect("a record");
    let mut px = vec![0; r.pixel_bytes()];
    r.pixels_into(&mut px).expect("sized");
    let c = r.rect(1).expect("the second cell");
    assert_ne!(
        &px[((c.y + 3) * r.width + c.x + 3) as usize * 4..][..4],
        [70, 160, 7, 0]
    );
}

/// Two groups of one small picture each, and a tile atlas.
fn grouped() -> Inputs {
    let files = [
        ("art/a.png", picture(8, 8, 1)),
        ("art/b.png", picture(8, 8, 2)),
        ("art/b.png.import", b"group \"camp\"\n".to_vec()),
        ("art/tiles.png", picture(32, 16, 3)),
        (
            "art/tiles.png.import",
            b"tiles\ngrid 4 2\nfilter nearest\n".to_vec(),
        ),
        ("sfx/thud.wav", wav(1, 2, 8_000, 16, &[0; 4000])),
    ];
    let declared = vec![
        declared("art/a.png", 1, &[], 1),
        declared("art/b.png", 1, &[], 2),
        declared("art/tiles.png", 4, &["frames"], 3),
        declared("sfx/thud.wav", 2, &["ticks"], 4),
    ];
    inputs(&files, declared)
}

fn places(b: &Baked) -> Vec<(u32, [u32; 2])> {
    let c = Catalogue::read(&b.catalogue).expect("a catalogue");
    ["art/a.png", "art/b.png"]
        .map(|p| {
            c.find(Picture::named(p).0)
                .map(|e| (e.layer, e.origin))
                .expect("placed")
        })
        .to_vec()
}

#[test]
fn groups_share_no_layer_and_tiles_are_their_own_texture() {
    let b = baked(&grouped(), Seeds::default()).expect("baked");
    assert_eq!(places(&b), [(0, [0, 0]), (0, [0, 0])]);
    let c = Catalogue::read(&b.catalogue).expect("a catalogue");
    let [a, bb] =
        ["art/a.png", "art/b.png"].map(|p| c.find(Picture::named(p).0).expect("an entry"));
    assert_ne!(a.group, bb.group);
    assert_eq!(c.pools, [0, 2]);
    let tiles = c.find(Picture::named("art/tiles.png").0).expect("tiles");
    assert_eq!(
        (tiles.place, tiles.size, tiles.border, tiles.cells),
        (Place::Own, [32, 16], 0, Cells::Grid([4, 2]))
    );
    let thud = c.find(Sound::named("sfx/thud.wav").0).expect("a sound");
    assert_eq!(
        (thud.place, thud.size, thud.cells),
        (Place::Unplaced, [2000, 2], Cells::Sound { rate: 8_000 })
    );
    let facts: Facts = decode(&b.facts).expect("facts");
    assert_eq!(facts.frames(Picture::named("art/tiles.png")), 8);
    assert_eq!(facts.ticks(Sound::named("sfx/thud.wav")), 8);
    assert!(b.ledger.contains("group start: delivered"), "{}", b.ledger);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_groups_in_one_layer_are_refused() {
    let b = baked(
        &grouped(),
        Seeds::seeded(exact_game_asset_bake::Seed::GroupsShareLayers),
    )
    .expect("baked");
    assert_ne!(places(&b), [(0, [0, 0]), (0, [0, 0])]);
}

/// The refusal a bake of `files` gives under `seeds`, its id and the words it
/// must hold, or none.
fn refused(
    files: &[(&str, Vec<u8>)],
    declared: Vec<Asset>,
    seeds: Seeds,
) -> Option<(&'static str, String, String)> {
    let i = inputs(files, declared);
    let got = std::panic::catch_unwind(|| baked(&i, seeds).err())
        .ok()
        .flatten()?;
    got.first()
        .map(|r| (r.fault.id, r.file.clone(), r.to_string()))
}

#[allow(clippy::type_complexity)]
fn budget_cases() -> Vec<(
    &'static str,
    Vec<(&'static str, Vec<u8>)>,
    Vec<Asset>,
    (&'static str, &'static str),
)> {
    let big = || ("art/big.png", picture(160, 8, 1));
    let two = || {
        vec![
            ("art/a.png", picture(100, 100, 1)),
            ("art/b.png", picture(100, 100, 2)),
        ]
    };
    let declare = |paths: &[&str]| {
        paths
            .iter()
            .zip(1..)
            .map(|(p, l)| declared(p, 1, &[], l))
            .collect::<Vec<_>>()
    };
    let with = |mut files: Vec<(&'static str, Vec<u8>)>, manifest: &str| {
        files.push(("manifest", manifest.as_bytes().to_vec()));
        files
    };
    vec![
        (
            "a picture larger than a layer",
            vec![big(), ("manifest", b"layer 128\n".to_vec())],
            declare(&["art/big.png"]),
            ("A-layout", "`layer 128`"),
        ),
        (
            "over the delivered budget",
            with(two(), "layer 128\ndelivered 1000\n"),
            declare(&["art/a.png", "art/b.png"]),
            ("A-budget", "art/b.png ("),
        ),
        (
            "over a group's budget",
            with(two(), "layer 128\ndelivered \"start\" 1000\n"),
            declare(&["art/a.png", "art/b.png"]),
            ("A-budget", "group `start`"),
        ),
        (
            "a group over its pool",
            with(two(), "layer 128\npool 1\n"),
            declare(&["art/a.png", "art/b.png"]),
            ("A-budget", "`pool 1`"),
        ),
        (
            "a pool over the limit",
            with(two(), "layer 128\npool 8\nlimit 4\n"),
            declare(&["art/a.png", "art/b.png"]),
            ("A-budget", "`limit 4`"),
        ),
    ]
}

#[test]
fn each_budget_is_refused_over_naming_its_fix() {
    for (name, files, declared, (id, words)) in budget_cases() {
        let got = refused(&files, declared, Seeds::default());
        let (got_id, file, text) = got.unwrap_or_else(|| panic!("{name}: not refused"));
        assert_eq!(got_id, id, "{name}: {text}");
        assert!(
            text.contains(words) && file.starts_with("assets/"),
            "{name}: {text}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_each_budget_unchecked_is_refused() {
    use exact_game_asset_bake::Seed;
    let seeds = [
        Seed::LayerUnchecked,
        Seed::BudgetUnchecked,
        Seed::BudgetUnchecked,
        Seed::PoolUnchecked,
        Seed::PoolUnchecked,
    ];
    for ((name, files, declared, (id, _)), seed) in budget_cases().into_iter().zip(seeds) {
        let got = refused(&files, declared, Seeds::seeded(seed));
        assert!(
            got.is_none_or(|g| g.0 != id),
            "{name} still refused under {seed:?}"
        );
    }
}

#[test]
fn pack_pcm_changes_one_record_and_preserves_facts_and_budgets() {
    let path = "sfx/chord.wav";
    let samples = [i16::MIN, i16::MAX, 0, 1, -1, 2, 1024];
    let pcm: Vec<_> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
    let source = wav(1, 1, 12_000, 16, &pcm);
    let mut i = inputs(
        &[(path, source.clone()), ("sfx/other.wav", source)],
        vec![
            declared(path, 2, &["ticks"], 1),
            declared("sfx/other.wav", 2, &[], 2),
        ],
    );
    let raw = baked(&i, Seeds::default()).expect("raw");
    let original = record_of(&raw, path);
    assert_eq!(original[7], 0);
    assert_eq!(original[16..], pcm);
    i.files.push((
        format!("{path}.import"),
        b"group \"start\"\npack-pcm\n".to_vec(),
    ));
    let packed = bake(&i, &raw.memo, Seeds::default()).expect("packed");
    assert_eq!(packed.work.decoded, 1);
    assert_eq!(record_of(&packed, "sfx/other.wav"), original);
    let bytes = record_of(&packed, path);
    assert_eq!(bytes[7], 1);
    assert_eq!(
        bytes[16..],
        [255, 1, 6, 3, 250, 16, 236, 255, 0, 0, 0, 255, 0, 7]
    );
    let mut decoded = [0; 7];
    record::sound(&bytes)
        .unwrap()
        .samples_into(&mut decoded)
        .unwrap();
    assert_eq!(decoded, samples);
    assert_eq!(packed.facts, raw.facts);
    assert_eq!(packed.ledger, raw.ledger);
    // Moving the flag changes the source line of a diagnostic, never the key.
    i.files.last_mut().unwrap().1 = b"pack-pcm\n".to_vec();
    let warm = bake(&i, &packed.memo, Seeds::default()).expect("warm");
    assert_eq!(warm.work.decoded, 0);
    assert_eq!(warm.catalogue, packed.catalogue);

    // A raw record with its correct digest under the packed key still needs
    // replacing, even though both records have the same length.
    let mut wrong = packed.memo;
    for made in wrong.0.values_mut() {
        *made = raw.memo.0.values().next().unwrap().clone();
    }
    let repaired = bake(&i, &wrong, Seeds::default()).expect("repaired");
    assert_eq!(repaired.work.decoded, 1);
    assert_eq!(repaired.catalogue, packed.catalogue);

    i.files.pop();
    let reset = bake(&i, &warm.memo, Seeds::default()).expect("raw again");
    assert_eq!(reset.catalogue, raw.catalogue);
    assert_eq!(reset.records, raw.records);
}

#[test]
fn pack_pcm_requires_a_single_flag_beside_a_sound() {
    for (path, setting) in [
        ("music.wav", "pack-pcm\npack-pcm"),
        ("music.wav", "// music\npack-pcm yes"),
        ("tiles.png", "// tiles\npack-pcm"),
        ("tree.glb", "// model\npack-pcm"),
    ] {
        let import = format!("{path}.import");
        let i = inputs(&[(path, vec![]), (&import, setting.into())], vec![]);
        let errors = baked(&i, Seeds::default()).err().expect("refused");
        let e = &errors[0];
        assert_eq!(e.file, format!("assets/{import}"));
        assert_eq!((e.line, e.fault.id), (2, "A-setting"));
        assert!(e.fault.fix.contains("pack-pcm"), "{e}");
    }
}

#[test]
fn a_sound_outside_start_is_refused_naming_its_setting() {
    let files = [
        ("sfx/thud.wav", wav(1, 1, 8_000, 16, &[0; 8])),
        ("sfx/thud.wav.import", b"group \"camp\"\n".to_vec()),
    ];
    let got = refused(
        &files,
        vec![declared("sfx/thud.wav", 2, &[], 1)],
        Seeds::default(),
    );
    let (id, file, text) = got.expect("refused");
    assert_eq!(
        (id, file.as_str()),
        ("A-setting", "assets/sfx/thud.wav.import")
    );
    assert!(text.contains("`group`"), "{text}");
}

#[test]
fn a_hostile_file_is_refused_naming_it() {
    let files = [
        ("art/a.png", picture(8, 8, 1)[..40].to_vec()),
        ("sfx/b.wav", b"RIFF".to_vec()),
    ];
    let i = inputs(
        &files,
        vec![
            declared("art/a.png", 1, &[], 1),
            declared("sfx/b.wav", 2, &[], 2),
        ],
    );
    let got: Vec<_> = baked(&i, Seeds::default())
        .err()
        .expect("refused")
        .iter()
        .map(|r| (r.fault.id, r.file.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("A-decode", "assets/art/a.png".into()),
            ("A-decode", "assets/sfx/b.wav".into())
        ]
    );
}

/// The sheet declared twice, under one path: one declaration asks `frames`,
/// the other `size`, in the order `frames_first` says.
fn declared_twice(frames_first: bool) -> Inputs {
    let mut i = sheet_game();
    let mut two = vec![
        declared("art/sheet.png", 1, &["frames"], 3),
        declared("art/sheet.png", 1, &["size"], 4),
    ];
    if !frames_first {
        two.reverse();
    }
    i.declared = two;
    i
}

#[test]
fn a_path_declared_twice_has_the_union_of_its_facts_in_either_order() {
    let facts = |first| baked(&declared_twice(first), Seeds::default()).expect("baked");
    let (a, b) = (facts(true).facts, facts(false).facts);
    assert_eq!(a, b, "the facts' bytes differ by the declarations' order");
    let f: Facts = decode(&a).expect("facts");
    let sheet = Picture::named("art/sheet.png");
    assert_eq!((f.frames(sheet), f.size(sheet)), (4, [16, 4]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_the_first_declarations_facts_alone_are_refused() {
    let seeds = Seeds::seeded(exact_game_asset_bake::Seed::FirstFactsRow);
    let facts = |first| baked(&declared_twice(first), seeds).expect("baked").facts;
    assert_ne!(facts(true), facts(false));
}

/// A picture of opaque red, clear, opaque blue, cut by two linear rectangles
/// that share the clear texel.
fn overlapping() -> Inputs {
    let rgba = [[255, 0, 0, 255], [0, 0, 0, 0], [0, 0, 255, 255]].concat();
    let files = [
        ("art/two.png", rgba_png(3, 1, &rgba)),
        (
            "art/two.png.import",
            b"rect \"a\" 0 0 2 1\nrect \"b\" 1 0 2 1\nfilter linear\n".to_vec(),
        ),
    ];
    inputs(&files, vec![declared("art/two.png", 1, &[], 1)])
}

/// The colour of the clear texel in rectangle `a`, and in `b`.
fn shared_texel(b: &Baked) -> [[u8; 4]; 2] {
    let bytes = record_of(b, "art/two.png");
    let r = record::picture(&bytes).expect("a record");
    let mut px = vec![0; r.pixel_bytes()];
    r.pixels_into(&mut px).expect("sized");
    let at = |x: u32, y: u32| {
        px[(y * r.width + x) as usize * 4..][..4]
            .try_into()
            .unwrap()
    };
    let [a, b] = ["a", "b"].map(|n| r.named(exact_game_core::data::fnv1a(n.as_bytes())));
    let (a, b) = (a.expect("a"), b.expect("b"));
    [at(a.x + 1, a.y), at(b.x, b.y)]
}

#[test]
fn overlapping_rectangles_each_bleed_their_own_edge_colour() {
    let b = baked(&overlapping(), Seeds::default()).expect("baked");
    assert_eq!(shared_texel(&b), [[255, 0, 0, 0], [0, 0, 255, 0]]);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_bleeding_in_the_source_is_refused() {
    let seeds = Seeds::seeded(exact_game_asset_bake::Seed::BleedInSource);
    let b = baked(&overlapping(), seeds).expect("baked");
    assert_ne!(shared_texel(&b), [[255, 0, 0, 0], [0, 0, 255, 0]]);
}

/// A linear picture of one row: `first`, then `others` other opaque colours,
/// cut by the `rect` lines `cut`.
fn row(path: &str, first: &[[u8; 4]], others: u32, cut: &str) -> Inputs {
    let others = (0..others).map(|i| [i as u8, 128, 255 - i as u8, 255]);
    let rgba: Vec<u8> = first.iter().copied().chain(others).flatten().collect();
    let import = format!("{path}.import");
    let files = [
        (path, rgba_png(rgba.len() as u32 / 4, 1, &rgba)),
        (&import, format!("{cut}filter linear\n").into()),
    ];
    inputs(&files, vec![declared(path, 1, &[], 1)])
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];

/// The record's coding byte, and its pixels decoded.
fn coded(b: &Baked, path: &str) -> (u8, Vec<u8>) {
    let bytes = record_of(b, path);
    let r = record::picture(&bytes).expect("a record");
    let mut px = vec![0; r.pixel_bytes()];
    r.pixels_into(&mut px).expect("sized");
    (bytes[7], px)
}

/// The clear texel between two reds, then `others` opaque colours: 256
/// colours in 257 texels for 254.
fn between_reds(others: u32) -> Inputs {
    row("art/edge.png", &[RED, CLEAR, RED], others, "")
}

/// The clear texel is bled red whatever the colours: with 254 others it
/// replaces the only clear black, so the finished pixels hold 256 colours and
/// take a palette; with 255 they hold 257 and take rows as differences.
#[test]
fn a_clear_texel_between_reds_is_bled_red_and_the_coding_follows() {
    for (others, coding) in [(254, 1), (255, 0)] {
        let b = baked(&between_reds(others), Seeds::default()).expect("baked");
        let (got, px) = coded(&b, "art/edge.png");
        assert_eq!((got, &px[2 * 4..3 * 4]), (coding, &[255, 0, 0, 0][..]));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_bled_colour_refused_for_the_palette_is_refused() {
    let seeds = Seeds::seeded(exact_game_asset_bake::Seed::PaletteHeld);
    let b = baked(&between_reds(254), seeds).expect("baked");
    assert_ne!(&coded(&b, "art/edge.png").1[2 * 4..3 * 4], &[255, 0, 0, 0]);
}

/// A linear picture of 200 opaque colours and a clear block of 3 by 3 whose
/// centre no opaque texel touches: bled, it stays within 256.
#[test]
fn a_picture_within_256_colours_after_bleeding_keeps_its_palette() {
    let rgba: Vec<u8> = (0..32 * 16u32)
        .flat_map(|i| {
            let block = ((10..13).contains(&(i % 32)), (5..8).contains(&(i / 32)));
            let c = (i % 200) as u8;
            [[c, c ^ 0x55, 255 - c, 255], CLEAR][usize::from(block == (true, true))]
        })
        .collect();
    let files = [
        ("art/full.png", rgba_png(32, 16, &rgba)),
        ("art/full.png.import", b"filter linear\n".to_vec()),
    ];
    let i = inputs(&files, vec![declared("art/full.png", 1, &[], 1)]);
    let b = baked(&i, Seeds::default()).expect("baked");
    let (coding, px) = coded(&b, "art/full.png");
    // The block is at 11 to 13 across and 6 to 8 down in the bordered sheet.
    let at = |x: usize, y: usize| &px[(y * 34 + x) * 4..][..4];
    let bled = |x, y| at(x, y)[..3] != [0; 3] && at(x, y)[3] == 0;
    let ring = [
        (11, 6),
        (12, 6),
        (13, 6),
        (11, 7),
        (13, 7),
        (11, 8),
        (12, 8),
        (13, 8),
    ];
    assert!(
        ring.iter().all(|&(x, y)| bled(x, y)),
        "a clear texel left black"
    );
    assert_eq!((coding, at(12, 7)), (1, &[0; 4][..]));
}

/// Three rectangles of 256 colours, the first two each with a clear texel that
/// bleeds a new colour (257 once both are), declared in two orders.
fn three_rects(first: bool) -> Inputs {
    let [a, b] = ["rect \"a\" 0 0 3 1\n", "rect \"b\" 3 0 3 1\n"];
    let cut = if first { [a, b] } else { [b, a] }.concat() + "rect \"c\" 6 0 253 1\n";
    let first = [RED, CLEAR, RED, BLUE, CLEAR, BLUE];
    row("art/three.png", &first[..], 253, &cut)
}

#[test]
fn the_order_rectangles_are_declared_in_changes_no_byte_of_the_record() {
    let b = |first| baked(&three_rects(first), Seeds::default()).expect("baked");
    let (a, b) = (b(true), b(false));
    let same = record_of(&a, "art/three.png") == record_of(&b, "art/three.png");
    assert!(same, "the records differ by the rectangles' order");
    assert_eq!(coded(&a, "art/three.png").0, 0);
}
