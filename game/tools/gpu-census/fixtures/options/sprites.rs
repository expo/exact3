use super::{Census, text};
use exact_game_2d::{
    Atlas, Glyph, GlyphSet, GlyphSetId, ParticleOptions, PixelArt, Sprite, Sprites,
};
use exact_game_asset::{
    Arrival, Cells, Entry, Kind, Place, START, Sampling, Shelf, Texture, catalogue,
};
use exact_game_core::ViewId;
use exact_game_core::math::Vec2;
use exact_game_render_core::{
    Changes, Filter, Pass, Producer, Records, Registrar, Reported, Role, ViewMath,
};

// The same public registration that tiles use can draw a game's own look.
struct Cutout(Sprites);
impl Producer for Cutout {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.0.register_cutout_for::<Sprite>(r, "sprites");
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        self.0.sync(c, out);
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.0.draw(role, pass);
    }
    fn report(&self, v: &ViewMath, out: &mut Reported<'_>) {
        self.0.report(v, out);
    }
    fn layer(&mut self, b: u32, l: u32) -> &mut [u8] {
        self.0.layer(b, l)
    }
}
fn kept_shelf() -> Shelf {
    let entry = Entry {
        handle: 1,
        digest: 1,
        group: START,
        bytes: 36,
        kind: Kind::Picture,
        place: Place::Own,
        sampling: Sampling::Nearest,
        border: 0,
        layer: u32::MAX,
        origin: [0; 2],
        size: [1; 2],
        cells: Cells::Grid([1; 2]),
        keepers: 1,
    };
    let shelf = Shelf::default();
    let _arrival =
        Arrival::begin(&shelf, catalogue::write(4, [0; 2], &[entry], &[]), 4096).unwrap();
    shelf
}
fn kept_atlas() -> Sprites {
    Sprites::kept(&kept_shelf(), Texture(1))
}

pub fn enumerate(census: &mut Census) {
    // A layer array's count and size, and a glyph set's glyphs, are data.
    let layered = |count, size| text(Sprites::without_atlas().layers(Filter::Linear, count, size));
    assert_eq!(
        layered(1, [1; 2]),
        layered(7, [64, 32]),
        "layer sizes select text; sweep them"
    );
    assert_eq!(
        text(Sprites::without_atlas().text()),
        text(Sprites::without_atlas().glyph_set(glyphs()).text()),
        "a glyph set selects text; sweep it"
    );
    // Particles install the particle layer hook and select no text by their options.
    let plain = || Sprites::without_atlas().layers(Filter::Linear, 1, [1; 2]);
    assert_eq!(
        text(plain()),
        text(plain().particle_layers()),
        "the hook alone selects text"
    );
    let none: &[exact_game_fx::Named] = &[];
    let options = ParticleOptions {
        hz: 30,
        slots: 64,
        ring_entries: 0,
    };
    assert_eq!(
        text(Sprites::without_atlas().particles(none)),
        text(Sprites::without_atlas().particles_with(none, options)),
        "particle options select text; sweep them"
    );
    assert_eq!(
        text(Sprites::without_atlas().particles_with(none, options)),
        text(Sprites::without_atlas().particles_reported_with(none, options)),
        "the look report selects text; sweep it"
    );
    let pixel = |p: PixelArt| text(Sprites::without_atlas().pixel_art(p));
    assert_eq!(
        pixel(PixelArt::new([4; 2])),
        pixel(PixelArt::new([16, 8]).snapping().parallax(1, 0.5)),
        "pixel art's rules select text; sweep them"
    );
    // Waiting for a late picture asks a sync when the shelf is ready and selects
    // no text: a producer that waits and one that refuses an early look are equal.
    assert_eq!(
        text(Sprites::without_atlas().pictures(&kept_shelf())),
        text(Sprites::without_atlas().pictures_with::<false>(&kept_shelf())),
        "waiting for pictures selects text; sweep it"
    );
    assert_eq!(
        text(kept_atlas()),
        text(Sprites::kept_with::<false>(&kept_shelf(), Texture(1))),
        "waiting for a kept picture selects text; sweep it"
    );
    assert_eq!(
        text(exact_game_tiles::Tiles::of(&kept_shelf(), Texture(1))),
        text(exact_game_tiles::Tiles::of_with::<false>(
            &kept_shelf(),
            Texture(1)
        )),
        "waiting for a tile picture selects text; sweep it"
    );
    census.producer(
        "tile-kept",
        exact_game_tiles::Tiles::of(&kept_shelf(), Texture(1)),
    );
    let pixel = PixelArt::new([4; 2]).integer_scale([0; 4]);
    // Each kind the engine lists, applied by its builder method.
    let kind = |sprites: Sprites, (name, method): (&str, &str)| match method {
        "shapes" => sprites.shapes(),
        "numbers" => sprites.numbers(),
        "text" => sprites.text(),
        "pixel_art" => sprites.pixel_art(pixel.clone()),
        "particles" => sprites.particles(&[] as &[exact_game_fx::Named]),
        _ => panic!("the sprite kind {name} ({method}) is not swept; fix: apply it here"),
    };
    let placed = Sprites::KINDS.iter().position(|(_, m)| *m == "pixel_art");
    let placed = 1 << placed.expect("pixel placement is a sprite kind");
    for bits in 0..1u32 << Sprites::KINDS.len() {
        for pools in 0..9 {
            for cutout in [false, true] {
                let kept = pools >= 5;
                let pool_mask = if kept { pools - 5 } else { pools };
                let mut sprites = if kept {
                    kept_atlas()
                } else {
                    Sprites::new(Atlas::flat(1, 1, &[[255, 255, 255, 0]]))
                };
                for (i, k) in Sprites::KINDS.into_iter().enumerate() {
                    if bits & 1 << i != 0 {
                        sprites = kind(sprites, k);
                    }
                }
                for (bit, filter) in [(1, Filter::Nearest), (2, Filter::Linear)] {
                    if pool_mask & bit != 0 {
                        sprites = sprites.layers(filter, 1, [1; 2]);
                    }
                }
                if pools == 4 {
                    sprites = sprites.pictures(&Shelf::default());
                }
                census.register(
                    &format!(
                        "sprites-{bits:02x}-{pools}{}",
                        if cutout { "-cutout" } else { "" }
                    ),
                    |r| {
                        if cutout {
                            r.add(Cutout(sprites));
                        } else {
                            r.add(sprites);
                        }
                        if bits & placed != 0 {
                            pixel.attach(r, ViewId(0));
                        }
                    },
                    bits & placed != 0,
                    bits & placed != 0,
                );
            }
        }
    }
}

fn glyphs() -> GlyphSet {
    let glyph = |c, x| Glyph::new(c, [x, 0, 3, 7], 4.0, Vec2::ZERO);
    GlyphSet::new(
        GlyphSetId::new(7),
        [8, 7],
        vec![255; 8 * 7 * 4],
        8.0,
        7.0,
        '?',
        vec![glyph('?', 0), glyph('A', 3)],
    )
}
