//! The shader text a producer's glyph pictures write (LLP 1183.006 B4), through
//! `Renderer::add`, for one to four pictures of unequal sizes at the edges of
//! each width of number they are written with, is the text in `glyph_text/`:
//! bytes the `format!` writer that came before wrote, recorded at b08b68b61 by
//! this test's first case with `EXACT_GLYPH_TEXT_RECORD=1`. Pixels would not show
//! a change of whitespace, which moves a shader's key. A change to the shared
//! shader text moves these files: record them where the text's writer is one
//! already held to them.

use exact_game_2d::{Atlas, Glyph, GlyphSet, GlyphSetId, Sprites};
use exact_game_asset::{
    catalogue, Arrival, Cells, Entry, Kind, Place, Sampling, Shelf, Texture, START,
};
use exact_game_core::math::Vec2;
use exact_game_render_core::Renderer;
use exact_gpu_device::Capabilities;
use std::path::PathBuf;

/// Each registration's pictures, by size: one, two, three and four of them,
/// across one, two, three and four digits, and the largest a picture may be.
const CASES: [&[[u32; 2]]; 5] = [
    &[[6, 8]],
    &[[9, 10], [10, 9]],
    &[[99, 100], [100, 99], [1, 1]],
    &[[999, 1000], [1000, 999], [8192, 1], [1, 8192]],
    &[[8192, 8192], [12, 8], [6, 8], [8191, 7]],
];

/// The sprites producer's text with a glyph set over each picture of `sizes`.
fn registered(sizes: &[[u32; 2]]) -> String {
    let entry = |i: usize, size: [u32; 2]| Entry {
        handle: 100 + i as u64,
        digest: 1 + i as u64,
        group: START,
        bytes: 4 * size[0] * size[1],
        kind: Kind::Picture,
        place: Place::Own,
        sampling: Sampling::Nearest,
        border: 0,
        layer: u32::MAX,
        origin: [0, 0],
        size,
        cells: Cells::Grid([1, 1]),
        keepers: 1,
    };
    let entries: Vec<_> = sizes
        .iter()
        .enumerate()
        .map(|(i, s)| entry(i, *s))
        .collect();
    let shelf = Shelf::default();
    let catalogue = catalogue::write(16, [0, 0], &entries, &[]);
    Arrival::begin(&shelf, catalogue, 1 << 20).expect("the catalogue is read");
    let mut sprites = Sprites::new(Atlas::flat(1, 1, &[[255; 4]]))
        .pictures(&shelf)
        .text();
    for (i, _) in sizes.iter().enumerate() {
        let glyphs = vec![Glyph::new('?', [0, 0, 1, 1], 1.0, Vec2::ZERO)];
        let id = GlyphSetId::new(30 + i as u16);
        let set = GlyphSet::new(id, [0, 0], vec![], 8.0, 7.0, '?', glyphs);
        sprites = sprites.glyph_picture(&shelf, Texture(100 + i as u64), set);
    }
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(sprites);
    let shaders = renderer.shaders();
    let glyphs = shaders.iter().filter(|s| s.text.contains("glyph_kept_1"));
    let [shader] = glyphs.collect::<Vec<_>>()[..] else {
        panic!("one shader samples the glyph pictures");
    };
    shader.text.clone()
}

fn recorded(case: usize) -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/glyph_text");
    directory.join(format!("{}-pictures-{case}.wgsl", CASES[case].len()))
}

/// The first case whose text, as `written` leaves it, is not the recorded text.
fn first_difference(written: fn(usize, String) -> String) -> Option<usize> {
    (0..CASES.len()).find(|&case| {
        let fix = "fix: record the fixture where its writer is the reference";
        let text = written(case, registered(CASES[case]));
        text != std::fs::read_to_string(recorded(case)).expect(fix)
    })
}

fn recording() -> bool {
    std::env::var_os("EXACT_GLYPH_TEXT_RECORD").is_some()
}

#[test]
fn glyph_pictures_write_the_recorded_text() {
    // Only the text as written is ever recorded: a seeded case writes no fixture.
    if recording() {
        for (case, sizes) in CASES.iter().enumerate() {
            std::fs::write(recorded(case), registered(sizes)).expect("the fixture is written");
        }
    }
    assert_eq!(first_difference(|_, text| text), None);
}

#[test]
fn seeded_whitespace_in_the_fourth_pictures_declaration_is_refused() {
    // The other test is rewriting the files this one reads.
    if recording() {
        return;
    }
    let spaced =
        |_, text: String| text.replacen("glyph_kept_4: texture", "glyph_kept_4:  texture", 1);
    assert_eq!(first_difference(spaced), Some(3));
}
