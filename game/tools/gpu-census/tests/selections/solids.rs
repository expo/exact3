//! The lit producer's family: its cascades, lamps, panes, an attached
//! model catalogue, animated models with and without sockets, its
//! shadows' side, and every fault and lamp seed a development build plants.
use super::drive::{Groups, case, generate};
#[cfg(debug_assertions)]
use exact_game_3d::ClusterFault;
use exact_game_3d::{ModelAssets, Shadows, Shape, Solids, SolidsFault};
use exact_game_asset::model_picture::CLASSES;
use exact_game_asset::{Cells, Entry, Kind, Place, Sampling, Shelf, catalogue};
use exact_game_render_core::{
    Changes, Pass, Producer, Records, Registrar, Renderer, Reported, Role, Selection, ViewMath,
};

pub const FAULTS: [SolidsFault; 48] = {
    use SolidsFault::*;
    [
        RewriteEachSync,
        ColourAfterEncoding,
        DiffuseWithoutPi,
        MetalAsDielectric,
        OverrideShared,
        CullAlways,
        FogIgnoresHeight,
        SkyLinear,
        LightsUnwritten,
        DiffuseUnattenuated,
        GlossyUnfitted,
        HandednessIgnored,
        FogPerspectiveOnly,
        WordZeroScribbled,
        OwnershipScanned,
        SharedAtPlainUse,
        LightsCheckedLate,
        NormalOverScale,
        FlipInterpolated,
        GrazingFloor,
        PairClampedApart,
        PairToOldEdge,
        FlipWhole,
        CascadeUnsnapped,
        CascadeAtTheView,
        CascadeFixedPadding,
        FinestSkipped,
        CutOutWholeInDepth,
        PaneCasts,
        RefitEachFrame,
        FitsKept,
        CastersUnbiased,
        ShadowUnfiltered,
        ReceiverUnmoved,
        DeclinedCasts,
        DeclinedReceives,
        TurnsUncounted,
        StandInKept,
        PlaceholderUnderStandIn,
        StoodUndrawn,
        StandInUnreported,
        StoodWithoutStandIn,
        MetalUnread,
        StandInOnSpot,
        EmptyBatches,
        GlowPhaseIgnored,
        GlowTickLow,
        EagerPipelines,
    ]
};

/// Fails to build when the engine adds a fault the list above lacks: each
/// variant's index in the list, which `FAULTS` must match.
#[allow(dead_code)]
fn every_fault(f: SolidsFault) -> bool {
    FAULTS.contains(&f)
        || match f {
            SolidsFault::RewriteEachSync
            | SolidsFault::ColourAfterEncoding
            | SolidsFault::DiffuseWithoutPi
            | SolidsFault::MetalAsDielectric
            | SolidsFault::OverrideShared
            | SolidsFault::CullAlways
            | SolidsFault::FogIgnoresHeight
            | SolidsFault::SkyLinear
            | SolidsFault::LightsUnwritten
            | SolidsFault::DiffuseUnattenuated
            | SolidsFault::GlossyUnfitted
            | SolidsFault::HandednessIgnored
            | SolidsFault::FogPerspectiveOnly
            | SolidsFault::WordZeroScribbled
            | SolidsFault::OwnershipScanned
            | SolidsFault::SharedAtPlainUse
            | SolidsFault::LightsCheckedLate
            | SolidsFault::NormalOverScale
            | SolidsFault::FlipInterpolated
            | SolidsFault::GrazingFloor
            | SolidsFault::PairClampedApart
            | SolidsFault::PairToOldEdge
            | SolidsFault::FlipWhole
            | SolidsFault::CascadeUnsnapped
            | SolidsFault::CascadeAtTheView
            | SolidsFault::CascadeFixedPadding
            | SolidsFault::FinestSkipped
            | SolidsFault::CutOutWholeInDepth
            | SolidsFault::PaneCasts
            | SolidsFault::RefitEachFrame
            | SolidsFault::FitsKept
            | SolidsFault::CastersUnbiased
            | SolidsFault::ShadowUnfiltered
            | SolidsFault::ReceiverUnmoved
            | SolidsFault::DeclinedCasts
            | SolidsFault::DeclinedReceives
            | SolidsFault::TurnsUncounted
            | SolidsFault::StandInKept
            | SolidsFault::PlaceholderUnderStandIn
            | SolidsFault::StoodUndrawn
            | SolidsFault::StandInUnreported
            | SolidsFault::StoodWithoutStandIn
            | SolidsFault::MetalUnread
            | SolidsFault::StandInOnSpot
            | SolidsFault::EmptyBatches
            | SolidsFault::GlowPhaseIgnored
            | SolidsFault::GlowTickLow
            | SolidsFault::EagerPipelines => false,
        }
}

const LAMP_SEED_COUNT: usize = 7;

#[cfg(debug_assertions)]
pub const LAMP_SEEDS: [ClusterFault; LAMP_SEED_COUNT] = {
    use ClusterFault::*;
    [
        EveryFrame,
        Instances,
        TickPose,
        NoFalloff,
        NoCone,
        IntensitySquared,
        AdmitEveryFrame,
    ]
};

#[cfg(debug_assertions)]
#[allow(dead_code)]
fn every_lamp_seed(f: ClusterFault) {
    use ClusterFault::*;
    match f {
        EveryFrame | Instances | TickPose | NoFalloff | NoCone | IntensitySquared
        | AdmitEveryFrame => (),
    }
}

/// The arm model the engine's animation checks draw, as its catalogue row.
fn arm() -> Entry {
    let text = std::fs::read_to_string("../../3d/tests/arm.hex").unwrap();
    let bytes = text
        .split_whitespace()
        .flat_map(|l| (0..l.len()).step_by(2).map(move |i| &l[i..i + 2]))
        .map(|h| u8::from_str_radix(h, 16).unwrap())
        .collect::<Vec<_>>();
    let geometry = match bytes[5] {
        2 => &bytes[40..40 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize],
        _ => &bytes[..],
    };
    let n = exact_game_asset::model::ModelRecord::read(geometry)
        .unwrap()
        .counts();
    let mut h = exact_game_core::data::Hasher::new();
    h.bytes(&bytes);
    Entry {
        handle: 1,
        digest: h.finish(),
        group: exact_game_asset::START,
        bytes: bytes.len() as u32,
        kind: Kind::Model,
        place: Place::Unplaced,
        sampling: Sampling::Nearest,
        border: 0,
        layer: 0,
        origin: [0; 2],
        size: [n[0], n[1]],
        cells: Cells::Grid([n[2], n[3]]),
        keepers: 0,
    }
}

/// A catalogue with the arm model.
fn assets() -> ModelAssets {
    assets_with(0)
}

/// A catalogue with the arm model and the picture pools `mask` chooses: each size
/// class bordered (the colour pools) and then unbordered (the data pools).
fn assets_with(mask: usize) -> ModelAssets {
    let mut entries = vec![arm()];
    let pools = [1, 0]
        .into_iter()
        .flat_map(|border| CLASSES.map(|side| (side, border)));
    for (i, (side, border)) in pools.enumerate() {
        if mask & (1 << i) == 0 {
            continue;
        }
        entries.push(Entry {
            handle: i as u64 + 2,
            digest: i as u64 + 2,
            group: 0,
            bytes: 16 + (side * side * 4 - 1) / 3 * 4,
            kind: Kind::ModelPicture,
            place: Place::Unplaced,
            sampling: Sampling::Linear,
            border,
            layer: 0,
            origin: [0; 2],
            size: [side; 2],
            cells: Cells::Grid([side.trailing_zeros() + 1, 1]),
            keepers: 0,
        });
    }
    let bytes = catalogue::write(256, [0; 2], &entries, &[]);
    ModelAssets::new(Shelf::default(), &bytes).expect("a catalogue")
}

/// The count of the solids producer's selections rests on this: what a catalogue's
/// models record and write does not depend on which picture pools it has. A text
/// that named its pools again would make each of the 64 sets a selection.
#[test]
fn a_catalogue_of_any_pools_records_one_selection_and_text() {
    let observed = |mask: usize| {
        let mut s = Solids::new();
        s.shape(Shape::plane(1., 1.));
        s.models(assets_with(mask));
        register(s)
    };
    let none = observed(0);
    for mask in [0b1, 0b111, 0b111_000, 0b111_111] {
        assert!(observed(mask) == none, "pools {mask:#08b}");
    }
}

fn register(solids: impl Producer) -> (Selection, String) {
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.record_selections().unwrap();
    r.add(solids);
    let [selection] = r.selections().try_into().expect("one solids selection");
    let [shader] = r.shaders().try_into().expect("one solids shader");
    assert!(!shader.text.is_empty());
    (
        selection.expect("solids records its selection"),
        shader.text,
    )
}

fn check_shader_pair(feature: &str, enabled: impl FnOnce() -> (Selection, String)) {
    let mut plain = Solids::new();
    plain.shape(Shape::plane(1., 1.));
    let (plain_selection, plain_text) = register(plain);
    let (selection, text) = enabled();
    assert_ne!(
        plain_selection, selection,
        "{feature} must select their shader"
    );
    assert!(plain_text != text, "{feature} must change shader text");
}

#[test]
fn effects_change_both_the_selection_and_shader_text() {
    let mut with_effects = Solids::new();
    with_effects.shape(Shape::plane(1., 1.));
    check_shader_pair("effects", || {
        with_effects.effects();
        register(with_effects)
    });
}

#[test]
fn diffuse_bounce_changes_both_the_selection_and_shader_text() {
    check_shader_pair("diffuse bounce", || {
        let mut solids = Solids::new();
        solids.shape(Shape::plane(1., 1.));
        solids.diffuse_bounce();
        register(solids)
    });
}

#[test]
#[should_panic(
    expected = "effects 0 is given to a producer a renderer has: give every effects first"
)]
fn seeded_refused_effects_registration_fails_the_pair() {
    struct LateEffects(Solids);
    impl Producer for LateEffects {
        fn register(&mut self, r: &mut Registrar<'_>) {
            self.0.register(r);
            self.0.effects();
        }
        fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
            self.0.sync(changes, out);
        }
        fn draw(&self, role: Role, pass: &mut Pass<'_>) {
            self.0.draw(role, pass);
        }
        fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
            self.0.report(view, out);
        }
    }

    check_shader_pair("effects", || {
        let mut solids = Solids::new();
        solids.shape(Shape::plane(1., 1.));
        register(LateEffects(solids))
    });
}

/// The axes: cascades, lamps, panes, models (with or without a catalogue),
/// animation (none, palettes, or palettes with sockets), the shadows' side, the
/// fault, the lamp seed, glows, effects, and diffuse bounce.
fn axes() -> [usize; 11] {
    [
        5,
        2,
        2,
        2,
        3,
        2,
        1 + FAULTS.len(),
        1 + LAMP_SEED_COUNT,
        2,
        2,
        2,
    ]
}

pub fn family(groups: &mut Groups) {
    generate(&axes(), 40, |p| {
        let name = case("solids", p);
        let p = p.clone();
        groups.register(&name, move |r| {
            // Sockets take their lamps after the producer is made (`socket_lamps`).
            let socketed = p[3] > 0 && p[4] == 2;
            let mut s = Solids::new();
            s.shape(Shape::plane(1., 1.));
            if p[0] > 0 {
                let side = [16, 1024][p[5]];
                s.shadows(Shadows::new().cascades(p[0] as u32).size(side));
            }
            if p[1] == 1 && !socketed {
                s.lamps();
            }
            if p[2] == 1 {
                s.panes();
            }
            if p[8] == 1 {
                s.glows();
            }
            if p[9] == 1 {
                s.effects();
            }
            if p[10] == 1 {
                s.diffuse_bounce();
            }
            #[cfg(debug_assertions)]
            if p[6] > 0 {
                s.inject(FAULTS[p[6] - 1]);
            }
            #[cfg(debug_assertions)]
            if p[7] > 0 && !socketed {
                s.cluster_seed(LAMP_SEEDS[p[7] - 1]);
            }
            let models = (p[3] > 0).then(assets);
            match (models, p[4]) {
                (Some(m), 1) => {
                    let (animated, _state) = s.animated_models(m, 1, 4).unwrap();
                    r.add(animated);
                }
                (Some(m), 2) => {
                    let (mut socketed, _state) = s.socket_models(m, 1, 4).unwrap();
                    if p[1] == 1 {
                        socketed.socket_lamps();
                    }
                    #[cfg(debug_assertions)]
                    if p[7] > 0 {
                        socketed.cluster_seed(LAMP_SEEDS[p[7] - 1]);
                    }
                    r.add(socketed);
                }
                (Some(m), _) => {
                    s.models(m);
                    r.add(s);
                }
                (None, _) => r.add(s),
            }
        });
    });
}
