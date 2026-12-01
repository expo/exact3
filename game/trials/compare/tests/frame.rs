//! The frame comparison's instruments. Its coverage check is what says both
//! engines draw the same thing: exact3's picture of 216 cubes after 600 ticks, at
//! 320×180, covers what exact2's covers (the fixture, from exact2 at e6aba39dd
//! through `exact2/frame.rs`, as `frame-mask` writes it), and a port drawn wrong
//! on purpose is refused. Those cases draw on this machine's adapter and report
//! themselves not run where there is none. The hostless cases check the
//! comparison's own rules and the margin's verdict.

use exact_game_compare::cubes::{CubesArgs, Seeded};
use exact_game_compare::frame::gpu::{coverage, SIDE};
use exact_game_compare::frame::table::{compare, verdicts, Mask, MARGIN};
use exact_game_compare::frame::{DrawnArgs, Turning};

const EXACT2: &str = include_str!("../fixtures/exact2-cubes-216-320x180.mask");
const SIZE: [u32; 2] = [320, 180];

/// exact3's picture of the fixture's scene, or `None` with no adapter.
fn exact3(test: &str, seeded: Seeded, side: f32) -> Option<Mask> {
    let args = DrawnArgs {
        cubes: CubesArgs { n: 216, seeded },
        turning: Turning::All,
    };
    match coverage(args, side, SIZE) {
        Ok(bytes) => Some(Mask::of(&bytes, SIZE).expect("the background is known")),
        Err(error) if error.contains("no adapter") => {
            eprintln!("NOT RUN: {test}: this machine has no usable adapter: {error}");
            None
        }
        Err(error) => panic!("{test}: {error}"),
    }
}

fn exact2() -> Mask {
    Mask::parse(EXACT2).expect("the fixture is a mask")
}

#[test]
fn the_cubes_cover_what_exact2_covers() {
    let Some(mask) = exact3("the_cubes_cover_what_exact2_covers", Seeded::None, SIDE) else {
        return;
    };
    let found = compare(&exact2(), &mask).unwrap();
    eprintln!("coverage: {found:?}");
}

#[test]
fn seeded_cubes_at_one_rate_are_refused() {
    let test = "seeded_cubes_at_one_rate_are_refused";
    let Some(mask) = exact3(test, Seeded::OneRate, SIDE) else {
        return;
    };
    let refusal = compare(&exact2(), &mask).unwrap_err();
    eprintln!("refused: {refusal}");
    assert!(refusal.contains("by one engine alone"), "{refusal}");
}

#[test]
fn seeded_cubes_of_half_the_size_are_refused() {
    let test = "seeded_cubes_of_half_the_size_are_refused";
    let Some(mask) = exact3(test, Seeded::None, SIDE * 0.5) else {
        return;
    };
    let refusal = compare(&exact2(), &mask).unwrap_err();
    eprintln!("refused: {refusal}");
    assert!(refusal.contains("pixels and exact3"), "{refusal}");
}

/// A grey picture of `size` with a white rectangle at `[left, top, right, bottom)`.
fn picture(size: [u32; 2], [left, top, right, bottom]: [u32; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..size[1] {
        for x in 0..size[0] {
            let inside = (left..right).contains(&x) && (top..bottom).contains(&y);
            out.extend(if inside { [255; 4] } else { [40, 40, 40, 255] });
        }
    }
    out
}

fn mask(rect: [u32; 4]) -> Result<Mask, String> {
    Mask::of(&picture(SIZE, rect), SIZE)
}

#[test]
fn a_mask_is_its_text() {
    let m = mask([10, 20, 110, 80]).unwrap();
    assert_eq!(m.count(), 100 * 60);
    assert_eq!(Mask::parse(&m.text()).unwrap(), m);
    assert!(
        Mask::parse("mask 2 2 1 1").is_err(),
        "a mask short of its pixels"
    );
}

#[test]
fn a_picture_with_a_covered_corner_has_no_known_background() {
    let refusal = mask([0, 0, 50, 50]).unwrap_err();
    assert!(refusal.contains("background is not known"), "{refusal}");
}

#[test]
fn the_same_coverage_moved_is_refused_and_unmoved_is_not() {
    let at = mask([100, 60, 200, 120]).unwrap();
    let found = compare(&at, &at).unwrap();
    assert_eq!((found.exact2, found.apart), (6000, 0));
    // The same count, three pixels to the right: 360 pixels apart, 6 %.
    let refusal = compare(&at, &mask([103, 60, 203, 120]).unwrap()).unwrap_err();
    assert!(refusal.contains("by one engine alone"), "{refusal}");
}

#[test]
fn coverage_smaller_than_the_tolerance_allows_is_refused() {
    let at = mask([100, 60, 200, 120]).unwrap();
    // One column fewer of 100 is 1 % apart and within; two are not.
    assert!(compare(&at, &mask([100, 60, 199, 120]).unwrap()).is_ok());
    let refusal = compare(&at, &mask([100, 60, 198, 120]).unwrap()).unwrap_err();
    assert!(refusal.contains("pixels and exact3"), "{refusal}");
}

#[test]
fn the_margin_is_met_at_its_share_and_missed_past_it() {
    let (share, [a, b]) = MARGIN;
    let reading = |three: f64| {
        let medians = [
            (a, Turning::All, 1000.0, three),
            (b, Turning::All, 2000.0, 2.0 * three),
            (a, Turning::Still, 1000.0, 9000.0),
        ];
        verdicts(&medians)[0].met
    };
    assert!(reading(share * 1000.0), "at the share");
    assert!(!reading(share * 1000.0 + 1.0), "past the share");
    let missing = verdicts(&[(a, Turning::All, 1000.0, 1.0)]);
    assert!(!missing[0].met, "a size not read is not met");
}

#[test]
fn a_spin_read_reruns_while_an_unread_transform_does_not() {
    use exact_game_compare::frame::{Drawn, SpinReads};
    use exact_game_core::{Identity, Settings, Sim};
    for n in [8, 64] {
        let args = DrawnArgs {
            cubes: CubesArgs {
                n,
                seeded: Seeded::None,
            },
            turning: Turning::All,
        };
        let settings = Settings::default();
        let mut constant = Sim::new::<Drawn>(args, 1, Identity::default()).unwrap();
        let mut reading = Sim::new::<SpinReads>(args, 1, Identity::default()).unwrap();
        constant.present(&settings);
        reading.present(&settings);
        constant.step(1);
        reading.step(1);
        assert_eq!(constant.present_all(&settings).unwrap().scopes_rerun, 0);
        let report = reading.present_all(&settings).unwrap();
        assert_eq!(report.scopes_rerun, n as u64);
        assert_eq!(report.changed, n as u64, "every look changes");
    }
}

#[test]
fn seeded_quantized_spin_does_not_qualify_every_look_changing() {
    use exact_game_compare::frame::SpinReads;
    use exact_game_core::{Identity, Settings, Sim};
    for n in [8, 64] {
        let args = DrawnArgs {
            cubes: CubesArgs {
                n,
                seeded: Seeded::None,
            },
            turning: Turning::All,
        };
        let mut sim = Sim::new::<SpinReads<true>>(args, 1, Identity::default()).unwrap();
        sim.present(&Settings::default());
        sim.step(1);
        assert_ne!(sim.present(&Settings::default()).changed, n as u64);
    }
}

#[cfg(debug_assertions)]
#[test]
fn paired_frames_refuse_mismatched_work_and_incomplete_samples() {
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("frames_test.py");
    assert!(std::process::Command::new("python3")
        .arg("-B")
        .arg(test)
        .status()
        .expect("run the drawn-frame comparisons")
        .success());
}
