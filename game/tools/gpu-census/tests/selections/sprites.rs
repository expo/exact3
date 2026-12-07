//! The sprite producer's family: its atlas, how it is registered, each kind and
//! each kind's options, its layers, pictures and kept glyph pictures at two
//! catalogue dimensions, and every development seed that reaches its `register`.
use super::drive::{Groups, case, generate};
use exact_game_2d::{
    Atlas, Fault2d, Glyph, GlyphSet, GlyphSetId, LayerDepthSeed, ParticleOptions, PixelArt, Sprite,
    Sprites,
};
use exact_game_asset::record::ReadSeed;
use exact_game_asset::{
    Arrival, Cells, Entry, Kind, Place, START, Sampling, Shelf, Texture, catalogue,
};
use exact_game_core::ViewId;
use exact_game_core::math::Vec2;
use exact_game_fx::{Effect, Frame, Named, Picture};
use exact_game_render_core::{
    Changes, Filter, Pass, Producer, Records, Registrar, Reported, Role, ViewMath,
};

/// A sprite producer registered through the public shared registration, with or
/// without the atlas's cutout.
struct Shared(Sprites, bool);
impl Producer for Shared {
    fn register(&mut self, r: &mut Registrar<'_>) {
        match self.1 {
            true => self.0.register_cutout_for::<Sprite>(r, "sprites"),
            false => self.0.register_for::<Sprite>(r, "sprites"),
        }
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

pub const FAULTS: [Fault2d; 32] = {
    use Fault2d::*;
    [
        OrderByEntityIndex,
        FullResort,
        OwnerPoseNotifications,
        BlendedEntityOrder,
        IgnoreFlipPivotRegion,
        CircleAsBox,
        RewriteAllGlyphs,
        OneDrawPerRecord,
        AddressInPayload,
        GlyphsFromLeft,
        NarrowEdge,
        RimWritesDepth,
        UnwrappedArc,
        IgnoreFormats,
        AlwaysKinds,
        TruncatedOrder,
        AddAsOpaque,
        AddAlphaChanges,
        SkipRefusals,
        RadialCaps,
        TextStarts,
        RewriteAllText,
        FractionalScale,
        BilinearPlacement,
        NoParallax,
        LeakTextCache,
        FixedDigitStrip,
        ParallaxZ,
        TakeExtras,
        PayloadIndexedText,
        BatchPerBinding,
        ArrivalAsleep,
    ]
};

/// Fails to build when the engine adds a fault the list above lacks.
#[allow(dead_code)]
fn every_fault(f: Fault2d) -> usize {
    FAULTS.iter().position(|g| *g == f).unwrap_or(match f {
        Fault2d::OrderByEntityIndex
        | Fault2d::FullResort
        | Fault2d::OwnerPoseNotifications
        | Fault2d::BlendedEntityOrder
        | Fault2d::IgnoreFlipPivotRegion
        | Fault2d::CircleAsBox
        | Fault2d::RewriteAllGlyphs
        | Fault2d::OneDrawPerRecord
        | Fault2d::AddressInPayload
        | Fault2d::GlyphsFromLeft
        | Fault2d::NarrowEdge
        | Fault2d::RimWritesDepth
        | Fault2d::UnwrappedArc
        | Fault2d::IgnoreFormats
        | Fault2d::AlwaysKinds
        | Fault2d::TruncatedOrder
        | Fault2d::AddAsOpaque
        | Fault2d::AddAlphaChanges
        | Fault2d::SkipRefusals
        | Fault2d::RadialCaps
        | Fault2d::TextStarts
        | Fault2d::RewriteAllText
        | Fault2d::FractionalScale
        | Fault2d::BilinearPlacement
        | Fault2d::NoParallax
        | Fault2d::LeakTextCache
        | Fault2d::FixedDigitStrip
        | Fault2d::ParallaxZ
        | Fault2d::TakeExtras
        | Fault2d::PayloadIndexedText
        | Fault2d::BatchPerBinding
        | Fault2d::ArrivalAsleep => 0,
    })
}

pub const DEPTHS: [LayerDepthSeed; 5] = {
    use LayerDepthSeed::*;
    [Omitted, Reversed, Unclamped, Fine, PastPlane]
};

#[allow(dead_code)]
fn every_depth(s: LayerDepthSeed) {
    match s {
        LayerDepthSeed::Omitted
        | LayerDepthSeed::Reversed
        | LayerDepthSeed::Unclamped
        | LayerDepthSeed::Fine
        | LayerDepthSeed::PastPlane => (),
    }
}

#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub const READS: [ReadSeed; 24] = {
    use ReadSeed::*;
    [
        WrappingSize,
        DecodedSizeUnchecked,
        RectsUnchecked,
        LengthUnchecked,
        ChannelsUnchecked,
        VersionUnchecked,
        OrderUnchecked,
        PlaceUnchecked,
        PaletteUnchecked,
        IndexUnchecked,
        LinearScan,
        DigestUnchecked,
        WrittenWhole,
        CheckedEachStep,
        FrameUnchecked,
        OwnSkipped,
        SecondRegistration,
        FirstOwnerOnly,
        OwnAsArray,
        PivotEveryPicture,
        GlyphIndexEachVertex,
        PlaceholderSampled,
        KeepersUnchecked,
        WarnUnarrived,
    ]
};

#[allow(dead_code)]
fn every_read(s: ReadSeed) {
    use ReadSeed::*;
    match s {
        WrappingSize | DecodedSizeUnchecked | RectsUnchecked | LengthUnchecked
        | ChannelsUnchecked | VersionUnchecked | OrderUnchecked | PlaceUnchecked
        | PaletteUnchecked | IndexUnchecked | LinearScan | DigestUnchecked | WrittenWhole
        | CheckedEachStep | FrameUnchecked | OwnSkipped | SecondRegistration | FirstOwnerOnly
        | OwnAsArray | PivotEveryPicture | GlyphIndexEachVertex | PlaceholderSampled
        | KeepersUnchecked | WarnUnarrived => (),
    }
}

/// A shelf whose catalogue keeps an atlas picture (1) and two glyph pictures (2
/// and 3) as their producers' own, at one of two catalogue dimensions.
pub fn shelf(dimension: usize) -> Shelf {
    let own = |handle: u64, size: [u32; 2]| Entry {
        handle,
        digest: handle,
        group: START,
        bytes: 32 + size[0] * size[1] * 4,
        kind: Kind::Picture,
        place: Place::Own,
        sampling: Sampling::Nearest,
        border: 0,
        layer: u32::MAX,
        origin: [0; 2],
        size,
        cells: Cells::Grid([1; 2]),
        keepers: 1,
    };
    let (side, pools, glyphs) = match dimension {
        0 => (4, [0, 0], [[8, 8], [8, 8]]),
        _ => (64, [1, 2], [[16, 8], [32, 16]]),
    };
    let entries = [own(1, [1; 2]), own(2, glyphs[0]), own(3, glyphs[1])];
    let shelf = Shelf::default();
    let bytes = catalogue::write(side, pools, &entries, &[]);
    let _arrival = Arrival::begin(&shelf, bytes, 1 << 16).unwrap();
    shelf
}

fn glyphs(id: u16) -> GlyphSet {
    let glyph = |c, x| Glyph::new(c, [x, 0, 3, 7], 4.0, Vec2::ZERO);
    GlyphSet::new(
        GlyphSetId::new(id),
        [8, 7],
        vec![255; 8 * 7 * 4],
        8.0,
        7.0,
        '?',
        vec![glyph('?', 0), glyph('A', 3)],
    )
}

const CELLS: &[Frame] = &[Frame::Cell(0)];
const PICTURES: &[Frame] = &[Frame::Picture {
    picture: Picture(9),
    frame: 0,
}];

fn particles(s: Sprites, choice: usize) -> Sprites {
    let plain = [Named::new("plain", Effect::burst(1).life(2).definition())];
    let framed = [Named::new(
        "framed",
        Effect::burst(1).life(2).frames(CELLS).definition(),
    )];
    let pictured = [Named::new(
        "pictured",
        Effect::burst(1).life(2).frames(PICTURES).definition(),
    )];
    let unrung = ParticleOptions {
        ring_entries: 0,
        ..Default::default()
    };
    match choice {
        0 => s,
        1 => s.particles(&plain),
        2 => s.particles(&framed),
        3 => s.particles(&pictured),
        4 => s.particles_with(&plain, unrung),
        5 => s.particles_reported_with(&framed, Default::default()),
        _ => s.particles_reported_with(&plain, Default::default()),
    }
}

/// The axes, in order: atlas (a kept one waiting or not), registration, shapes, numbers, text, pixel
/// placement, particles, layers, pictures (waiting or not), the particle layer hook, the
/// catalogue's dimension, and the seed.
const AXES: [usize; 12] = [5, 3, 2, 2, 5, 2, 7, 4, 3, 2, 2, 1 + 32 + 5 + 24 + 2];

pub fn family(groups: &mut Groups) {
    family_of(groups, 60);
}

pub fn family_of(groups: &mut Groups, bases: usize) {
    generate(&AXES, bases, |p| {
        let name = case("sprites", p);
        let p = p.clone();
        groups.register(&name, move |r| add(r, &p));
    });
}

fn add(r: &mut exact_game_render_core::Renderer, p: &[usize]) {
    let shelf = shelf(p[10]);
    let mut s = match p[0] {
        0 => Sprites::new(Atlas::flat(1, 2, &[[255; 4], [9, 9, 9, 255]])),
        1 => Sprites::new(Atlas::flat(1, 2, &[[255; 4], [9, 9, 9, 0]])),
        2 => Sprites::without_atlas(),
        3 => Sprites::kept(&shelf, Texture(1)),
        _ => Sprites::kept_with::<false>(&shelf, Texture(1)),
    };
    if p[2] == 1 {
        s = s.shapes();
    }
    if p[3] == 1 {
        s = s.numbers();
    }
    s = match p[4] {
        0 => s,
        1 => s.text(),
        2 => s.glyph_set(glyphs(7)).text(),
        3 => s.glyph_picture(&shelf, Texture(2), glyphs(7)),
        _ => s
            .glyph_picture(&shelf, Texture(2), glyphs(7))
            .glyph_picture(&shelf, Texture(3), glyphs(8)),
    };
    let pixel = PixelArt::new([4; 2]).integer_scale([0; 4]);
    if p[5] == 1 {
        s = s.pixel_art(pixel.clone());
    }
    s = particles(s, p[6]);
    for (bit, filter) in [(1, Filter::Nearest), (2, Filter::Linear)] {
        if p[7] & bit != 0 {
            s = s.layers(filter, 1, [1; 2]);
        }
    }
    s = match p[8] {
        0 => s,
        1 => s.pictures(&shelf),
        _ => s.pictures_with::<false>(&shelf),
    };
    if p[9] == 1 {
        s = s.particle_layers();
    }
    // A delivery build plants no seed: each seed's point registers as the origin's.
    #[cfg(debug_assertions)]
    match p[11] {
        0 => (),
        n if n <= 32 => s.inject(FAULTS[n - 1]),
        n if n <= 37 => s.seed_layer_depth(DEPTHS[n - 33]),
        n if n <= 61 => shelf.seed(READS[n - 38]),
        62 => s.seed_number_metrics(),
        _ => s.seed_builtin_advance(2.0, true),
    }
    match p[1] {
        0 => r.add(s),
        n => r.add(Shared(s, n == 1)),
    }
    if p[5] == 1 {
        pixel.attach(r, ViewId(0));
    }
}
