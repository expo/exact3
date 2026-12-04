//! The machine at the number a display is given (`frames::LIMITS`): the walk
//! holds its rules at a smaller one, and these hold where the rule turns.
use super::super::*;
use crate::frames::LIMITS;

const FRAME: [u32; 2] = [32, 32];
const WIDE: Extent = Extent::Is([33, 32]);

/// A machine following one source and asking.
fn following() -> (Machine, u32) {
    let mut machine = Machine::new(LIMITS);
    let source = machine.follow(0, 7, None).unwrap();
    machine.updates(0, true).unwrap();
    (machine, source)
}

/// Takes the next update and asks whether it fits a frame it does not.
fn misfit(machine: &mut Machine, source: u32, at: u64) -> Result<(), Refusal> {
    let due = at + 1000;
    machine.update(source, at, Some((100 * at, due)), Token(at));
    machine.update(source, at + 1, Some((100 * at + 100, due)), Token(at + 1));
    let Ok((Step::Update { token, .. }, _)) = machine.enter(at + 1, false, None, 1000) else {
        panic!("no update was handed at {at}");
    };
    assert!(!machine.fits(WIDE, FRAME) && !machine.fits(WIDE, FRAME));
    machine.dropped(token);
    machine.updates(at + 1, true).map(drop)
}

/// The fifth update in a row of another extent than the frame's is refused,
/// and the run is its source's: a layer attached anew starts it again.
/// `renewed` says whether the fifth is a new source's.
fn the_run_of_misfits_is_its_sources(renewed: bool) -> Result<(), String> {
    let (mut machine, mut source) = following();
    for turn in 0..4 {
        misfit(&mut machine, source, 10 * turn + 1)
            .map_err(|refusal| format!("update {turn} of another extent: {refusal}"))?;
    }
    if renewed {
        machine.stop(source, None);
        source = machine.follow(50, 7, None).unwrap();
    }
    match (misfit(&mut machine, source, 51), renewed) {
        (Ok(()), true) | (Err(Refusal::Unfit { .. }), false) => Ok(()),
        (other, _) => Err(format!(
            "the fifth update of another extent, on a new source ({renewed}): {other:?}"
        )),
    }
}

#[test]
fn the_fifth_update_of_another_extent_is_refused_and_a_new_source_starts_the_run_again() {
    the_run_of_misfits_is_its_sources(false).unwrap();
    the_run_of_misfits_is_its_sources(true).unwrap();
}

/// The wrong machine: one whose run of misfits outlives its source, which the
/// fifth misfit of one source stands for.
#[test]
fn seeded_a_run_of_misfits_that_outlives_its_source_is_refused() {
    let (mut machine, source) = following();
    for turn in 0..4 {
        misfit(&mut machine, source, 10 * turn + 1).unwrap();
    }
    // The source is followed anew, and the seed leaves the run as it was.
    let run = machine.source.as_ref().unwrap().unfit;
    machine.stop(source, None);
    let source = machine.follow(50, 7, None).unwrap();
    machine.source.as_mut().unwrap().unfit = run;
    let refusal = misfit(&mut machine, source, 51).unwrap_err();
    assert!(matches!(refusal, Refusal::Unfit { .. }), "{refusal}");
}

/// A look of a wait that has not begun is refused by name: it answers nothing.
/// Every refusal carries its fix, and the one of a generation names both.
#[test]
fn a_look_of_no_wait_is_refused_and_every_refusal_carries_its_fix() {
    let mut machine = Machine::new(LIMITS);
    assert_eq!(machine.pass(0, true), Err(Refusal::Unwaited));
    for refusal in [
        Refusal::Unwaited,
        Refusal::Bound,
        Refusal::Unfollowed,
        Refusal::Following,
        Refusal::Outstanding,
        Refusal::Older(Older::Paced),
        Refusal::Older(Older::Holding),
        Refusal::Older(Older::Followed),
        Refusal::Followed,
        Refusal::Unwired,
        Refusal::Untextured,
        Refusal::Source("the link broke".into()),
        Refusal::Unread("the read raised".into()),
        Refusal::Torn("the link stayed".into()),
        Refusal::Generation { ended: 6, asked: 9 },
        Refusal::Unfit {
            extent: [33, 32],
            frame: FRAME,
        },
    ] {
        assert!(refusal.to_string().contains("fix: "), "{refusal}");
    }
    let named = Refusal::Generation { ended: 6, asked: 9 }.to_string();
    assert!(
        named.contains("generation 6") && named.contains("generation 9"),
        "{named}"
    );
}
