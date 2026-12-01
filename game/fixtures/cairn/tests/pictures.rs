//! What Cairn's page draws at three ticks of its scripted run, read from the
//! renderer's report with no device: each shape's kind, rectangle in pixels and
//! colour. Tick 40: the first ball flies at the gate's post. Tick 240: the
//! second ball scatters the cairn. Tick 900: the run is won and all is at rest.
mod hashes;
use exact_game_2d::{describe, DrawnKind};
use exact_game_cairn::{producers, Args, Cairn, Phase, PICTURE};
use exact_game_core::{Settings, View, ViewId};
use exact_game_render_core::Renderer;
use hashes::*;

/// The three pictures include the poses reached under the resting support impulses.
const PINS: [(u64, u64); 3] = [
    (40, 0xac06_54a9_cd54_7f1a), // The resting orientation changes the projected rectangles.
    (240, 0xb26e_4dac_6bfc_f5f6), // The projected poses include the changed impacts.
    (900, 0x7e25_ef4f_2a35_67b3), // The final arrangement changes the picture.
];

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Each drawn shape as one line: kind, layer, rectangle to a hundredth of a pixel, colour.
fn drawn(renderer: &Renderer, sim: &exact_game_core::Sim, view: &View) -> Vec<String> {
    let report = renderer.report(sim, view, 1.0);
    assert!(report.rejected.is_empty(), "{:?}", report.rejected);
    report
        .seen
        .iter()
        .map(|seen| {
            let d = describe(seen).expect("a shape");
            let r = d.rect.map(|v| (v * 100.).round() / 100.);
            format!("{:?} {} {:?} {:?}", d.kind, d.layer, r, d.colour)
        })
        .collect()
}

/// The digest of what is drawn at each pinned tick, and the run's phase at the end.
fn pictures(args: Args) -> (Vec<(u64, u64)>, Phase) {
    let mut sim = start(args);
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    producers(&mut renderer);
    let mut view = View::new(ViewId(0), PICTURE, 1.0);
    let settings = Settings::default();
    let mut found = Vec::new();
    for (at, _) in PINS {
        while sim.tick().0 < at {
            for e in inputs(sim.tick().0) {
                sim.input(e).unwrap();
            }
            renderer.advance(&mut sim, &mut [&mut view], 1, &settings);
        }
        let lines = drawn(&renderer, &sim, &view);
        let boxes = lines
            .iter()
            .filter(|l| l.starts_with(&format!("{:?}", DrawnKind::Box)))
            .count();
        println!(
            "tick {at}: {} shapes, {boxes} boxes\n  {}",
            lines.len(),
            lines.join("\n  ")
        );
        found.push((at, fnv(&lines.join("\n"))));
    }
    let phase = sim.world().resource::<Cairn>().phase;
    (found, phase)
}

#[test]
fn the_page_draws_its_pinned_pictures() {
    let (found, phase) = pictures(Args::default());
    assert_eq!(phase, Phase::Won);
    println!("{found:#018x?}");
    assert_eq!(found, PINS);
}

/// Seed: a run won at once because the plinth goes unwatched is drawn differently.
#[test]
fn seeded_unwatched_plinth_moves_every_picture() {
    let args = Args {
        seeded: exact_game_cairn::Seeded::PlinthUnwatched,
        ..Args::default()
    };
    let (found, _) = pictures(args);
    for (seeded, pinned) in found.iter().zip(PINS) {
        assert_ne!(*seeded, pinned);
    }
}
