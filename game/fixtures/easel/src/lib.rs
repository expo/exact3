//! Easel: pictures from files, drawn by handle (LLP 1183.006 §6 steps 2 and 3). A
//! keeper sheet of four frames is in `assets/art/keeper.png`, declared once below
//! with the fact a tick reads; the bake writes its record, the catalogue and the
//! facts; the page and the window fetch them, and the keeper turns through the
//! frames the bake counted, one every `every` ticks. Beside it: a sign sampled
//! linearly, cut into two named rectangles each drawn about its pivot; a row of
//! ground from a baked tile atlas; and a word from a baked glyph set.

#![forbid(unsafe_code)]

use exact_game_2d::{Atlas, Blend, Glyph, GlyphSet, GlyphSetId, Order, Sprite, Sprites, Text};
use exact_game_asset::{assets, Facts, Picture, Rectangle, Shelf, Texture};
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::{
    components, Camera, Data, Game, Identity, Input, Lens, Present, Read, Registration, Settings,
    Transform, ViewTick, World,
};
use exact_game_render_core::Renderer;
use exact_game_tiles::{Cell, Layer, TileLayer, Tiles};
use exact_game_web::WebGame;
use exact_game_web_pictures::Pictured;

assets! {
    pub KEEPER: Picture = "art/keeper.png", facts(frames);
    pub SIGN_BOARD: Rectangle = "art/sign.png#board";
    pub SIGN_POST: Rectangle = "art/sign.png#post";
    pub GROUND: Texture = "art/tiles.png";
    pub LETTERS: Texture = "art/glyphs.png";
}

/// The glyph set drawn from `LETTERS`: five glyphs in cells of its grid.
pub const LETTERING: GlyphSetId = GlyphSetId::new(1);

/// The glyphs of `LETTERS`, each five by seven in a six by eight cell.
pub fn lettering() -> GlyphSet {
    let glyphs = "EASL?".chars().enumerate();
    let glyphs = glyphs.map(|(i, c)| Glyph::new(c, [i as u32 * 6, 0, 5, 7], 6.0, Vec2::ZERO));
    GlyphSet::new(LETTERING, [0, 0], vec![], 8.0, 7.0, '?', glyphs.collect())
}

/// The ground: a row of each of the atlas's four tiles, twice.
pub fn ground() -> Layer {
    let mut layer = Layer::default();
    for x in 0..8 {
        let tile = (x % 4 + 1) as u16;
        layer.set([x - 4, 0], Cell { tile, flags: 0 });
    }
    layer
}

/// The keeper's frame of its sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Keeper {
    pub frame: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Args {
    /// Ticks a frame is shown.
    pub every: u32,
}

impl Default for Args {
    fn default() -> Args {
        Args { every: 8 }
    }
}

/// What else the easel shows, each at its place: the sign, the ground and the word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Prop {
    Board,
    Post,
    Ground,
    Word,
}

components! {
    saved: [Keeper, Prop],
}

pub struct Easel;

impl Game for Easel {
    type Args = Args;

    fn registration() -> Registration {
        let registration = Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_tiles::list())
            .list(exact_game_render_core::list());
        exact_game_asset::register(registration)
    }

    fn setup(w: &mut World, _: &Args) {
        let at = |x, y| {
            let translation = Vec3::new(x, y, 0.0);
            Transform(Pose {
                translation,
                ..Pose::IDENTITY
            })
        };
        w.spawn((Keeper::default(), at(0.0, 0.5)));
        w.spawn((Prop::Post, at(4.5, -3.0)));
        w.spawn((Prop::Board, at(4.5, -1.0)));
        w.spawn((Prop::Ground, at(0.0, -6.0)));
        w.spawn((Prop::Word, at(-6.5, 4.5)));
    }

    fn tick(w: &mut World, _: &Input, args: &Args) {
        if !(w.tick().0 + 1).is_multiple_of(u64::from(args.every.max(1))) {
            return;
        }
        let frames = w.resource::<Facts>().frames(KEEPER);
        let keepers: Vec<_> = w.query::<&Keeper>().iter().map(|(e, _)| e).collect();
        for e in keepers {
            let mut k = w.require_mut::<Keeper>(e);
            k.frame = (k.frame + 1) % frames.max(1);
        }
    }

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Keeper>(w, |_, keeper, out| {
            let sprite = Sprite::of(KEEPER).frame(keeper.frame);
            out.look(sprite.size(Vec2::splat(4.0)).blend(Blend::Alpha));
        });
        p.each::<Prop>(w, |_, prop, out| match prop {
            // The board is in front of the post's top: each is drawn about its
            // own pivot, the middle of its foot, a sixth of a unit a pixel.
            Prop::Board => {
                let board = Sprite::of(SIGN_BOARD).size(Vec2::new(4.0, 2.0)).layer(1);
                out.look(board.blend(Blend::Alpha).order(Order::Key(1)));
            }
            Prop::Post => {
                let post = Sprite::of(SIGN_POST).size(Vec2::new(8.0 / 6.0, 16.0 / 6.0));
                out.look(post.blend(Blend::Alpha));
            }
            Prop::Ground => {
                out.look(TileLayer::new(&ground()));
            }
            Prop::Word => {
                let word = Text::new("EASEL", 1.5, [250, 230, 160, 255]).set(LETTERING);
                out.look(word.blend(Blend::Alpha));
            }
        });
    }

    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(14.0)));
    }
}

/// The game's identity (LLP 1183.000 F7): the number of its logic. Its facts
/// are content its saves name by digest.
pub const IDENTITY: Identity = Identity {
    logic: 0x6561_7365_6c01,
    content: 0,
};

/// What draws the easel: the ground's tiles from their baked atlas, then
/// sprites and text from the pictures `shelf` places.
pub fn pictures(renderer: &mut Renderer, shelf: &Shelf) {
    renderer.add(Tiles::of(shelf, GROUND));
    let sprites = Sprites::new(Atlas::flat(4, 1, &[[255; 4]])).pictures(shelf);
    renderer.add(sprites.text().glyph_picture(shelf, LETTERS, lettering()));
}

impl WebGame for Easel {
    fn producers(_: &mut Renderer) {}
    fn identity() -> Identity {
        IDENTITY
    }
}

impl Pictured for Easel {
    fn pictures(renderer: &mut Renderer, shelf: &Shelf) {
        pictures(renderer, shelf);
    }
}

exact_game_web::export!(Easel, supplied);
exact_game_web_pictures::export!(Easel);

/// The window: the keeper drawn from what the bake wrote into `baked`.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub fn window(baked: std::path::PathBuf) -> exact_game_native::Options<Easel> {
    let start = exact_game_native::Start::new(IDENTITY, Args::default()).pictures(baked, pictures);
    exact_game_native::Options {
        title: "Easel",
        start,
        bindings: None,
        size: [320.0, 320.0],
    }
}

/// What the bake wrote, broken as a host must refuse it (LLP 1183.006 §3 law 9,
/// on both hosts): each case a copy of a baked directory with its one record
/// broken, and the code the refusal carries.
#[cfg(not(target_arch = "wasm32"))]
pub mod hostile {
    use exact_game_core::data::Hasher;
    use std::path::Path;

    /// The cases, each by name with the code it is refused with: three a
    /// catalogue row that names the record and disagrees with it; then a
    /// catalogue whose named rectangle is outside its picture, and one whose
    /// keeper is placed outside its layer (law 9).
    pub const CASES: [(&str, &str); 9] = [
        ("digest", "E0835"),
        ("truncated", "E0835"),
        ("absent", "E0837"),
        ("version", "E0823"),
        ("bytes", "E0836"),
        ("border", "E0836"),
        ("grid", "E0836"),
        ("rect", "E0829"),
        ("place", "E0832"),
    ];

    /// Replaces the `u32` at `at` of a catalogue row.
    fn put(catalogue: &mut [u8], row: usize, at: usize, value: u32) {
        catalogue[row + at..row + at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Writes each case into `out/<name>`, from `baked`: the keeper's record is
    /// the one broken, every other is served as baked.
    pub fn write(baked: &Path, out: &Path) -> std::io::Result<()> {
        let catalogue = std::fs::read(baked.join("catalogue"))?;
        let keeper = catalogue
            .windows(8)
            .position(|w| w == super::KEEPER.0.to_le_bytes());
        let at = keeper.expect("the catalogue names the keeper") + 8;
        let digest = u64::from_le_bytes(catalogue[at..at + 8].try_into().expect("a digest"));
        let records = baked.join("records");
        let bytes = std::fs::read(records.join(format!("{digest:016x}")))?;
        for (case, _) in CASES {
            let dir = out.join(case);
            std::fs::create_dir_all(dir.join("records"))?;
            for file in ["facts", "catalogue.paths"] {
                std::fs::copy(baked.join(file), dir.join(file))?;
            }
            for record in std::fs::read_dir(&records)? {
                let name = record?.file_name();
                std::fs::copy(records.join(&name), dir.join("records").join(&name))?;
            }
            std::fs::remove_file(dir.join(format!("records/{digest:016x}")))?;
            let (mut catalogue, mut bytes) = (catalogue.clone(), bytes.clone());
            let mut named = digest;
            let row = catalogue.windows(8).position(|w| w == digest.to_le_bytes());
            let row = row.expect("the catalogue names the record") - 8;
            match case {
                "bytes" => put(&mut catalogue, row, 24, bytes.len() as u32 + 1),
                "border" => catalogue[row + 32] = 1,
                "grid" => put(&mut catalogue, row, 56, 2),
                "rect" => {
                    let rows = u32::from_le_bytes(catalogue[8..12].try_into().expect("rows"));
                    put(&mut catalogue, 28 + rows as usize * 64, 8, 1 << 20);
                }
                "place" => put(&mut catalogue, row, 40, 1 << 20),
                "digest" => bytes[40] ^= 1,
                "truncated" => bytes.truncate(bytes.len() - 9),
                "version" => {
                    bytes[5] = 1;
                    let mut h = Hasher::new();
                    h.bytes(&bytes);
                    named = h.finish();
                    let at = catalogue.windows(8).position(|w| w == digest.to_le_bytes());
                    let at = at.expect("the catalogue names the record");
                    catalogue[at..at + 8].copy_from_slice(&named.to_le_bytes());
                }
                _ => {}
            }
            std::fs::write(dir.join("catalogue"), &catalogue)?;
            if case != "absent" {
                std::fs::write(dir.join(format!("records/{named:016x}")), &bytes)?;
            }
        }
        Ok(())
    }
}
