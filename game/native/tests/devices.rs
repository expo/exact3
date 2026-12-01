//! The window host's event path gives the session the device events a page would:
//! one script, driven through the session directly and through `World::apply`,
//! admits the same inputs in the same order at the same ticks, a pointer at two
//! pixels a point included; and a game that states no bindings takes none. Each
//! `seeded_` test is a mutation it must refuse.
#[path = "../../session/tests/script/mod.rs"]
mod script;

use exact_game_core::{data, Identity, InputEvent, PointerPhase};
use exact_game_drift::{Args, Drift, SEED};
use exact_game_native::{Event, Seed, World};
use exact_game_session::{Bindings, DeviceEvent as D, Origin, Session};
use script::{Step, POINTS, SCALE, VIEW};

type Check = Result<(), String>;

/// The fixture in a session with a view, and no device rules yet.
fn session() -> Result<Session, String> {
    let mut session = Session::new(1, 0);
    let args = data::encode(&Args::default());
    session.make(|| Ok(Origin::of::<Drift>(Identity::default(), args, SEED, |_| {})))?;
    session.attach(VIEW, POINTS, SCALE)?;
    Ok(session)
}

/// Runs the script through `step`, which is given `None` after each listed tick
/// to run it.
fn run(mut step: impl FnMut(Option<Step>) -> Check) -> Check {
    let mut steps = script::script().into_iter().peekable();
    for tick in 0..16 {
        while let Some((_, next)) = steps.next_if(|(at, _)| *at == tick) {
            step(Some(next))?;
        }
        step(None)?;
    }
    Ok(())
}

fn admitted(session: &mut Session) -> Result<Vec<InputEvent>, String> {
    let queued = session.read(|sim| sim.inputs_queued(0))?;
    Ok(queued?.into_iter().map(|(_, event)| event).collect())
}

/// What the script admits given to the session as a page gives it.
fn direct() -> Result<Vec<InputEvent>, String> {
    let mut session = session()?;
    session.devices(script::bindings())?;
    let _recording = session.read(|sim| sim.record_inputs())?;
    run(|step| match step {
        None => Ok(session.advance(1)?),
        Some(Step::Device(event)) => Ok(session.device(event)?),
        Some(Step::Rebind(bindings)) => Ok(session.rebind(bindings)?),
    })?;
    admitted(&mut session)
}

/// The window's event for a step: a pointer in pixels of the view at its scale.
fn window_event(step: Step) -> Event {
    match step {
        Step::Rebind(bindings) => Event::Rebind(bindings),
        Step::Device(D::Key(code, down)) => Event::Key(code, down),
        Step::Device(D::Button(button, down)) => Event::Button(button, down),
        Step::Device(D::Focus(focused)) => Event::Focus(focused),
        Step::Device(D::Pad(index, pad)) => Event::Pad(index, pad),
        // A window has no control of its own, so the script holds none of their events.
        Step::Device(D::Action(..)) => unreachable!("a window has no control of its own"),
        Step::Device(D::Pointer(at)) => {
            let pixels = |i: usize| (at.at[i] - at.origin[i]) / at.ratio * f64::from(SCALE);
            Event::Pointer([pixels(0), pixels(1)], at.phase)
        }
    }
}

/// What the script admits through the window host's event path.
fn window(seed: Option<Seed>) -> Result<Vec<InputEvent>, String> {
    let world = World::new(session()?, Some(script::bindings()), Box::new(()))?;
    let mut world = world.seeded(seed);
    let _recording = world.sim().record_inputs();
    run(|step| match step {
        None => Ok(world.session.advance(1)?),
        Some(step) => world.apply(window_event(step)),
    })?;
    admitted(&mut world.session)
}

fn same(seed: Option<Seed>) -> Check {
    let (direct, window) = (direct()?, window(seed)?);
    if direct != script::expected() {
        return Err(format!("the session admitted {direct:?}"));
    }
    for (at, want) in direct.iter().enumerate() {
        let got = window.get(at);
        if got != Some(want) {
            return Err(format!(
                "input {at} through the window was {got:?}, and directly {want:?}"
            ));
        }
    }
    match window.len() == direct.len() {
        true => Ok(()),
        false => Err(format!("the window admitted {window:?}")),
    }
}

#[test]
fn one_script_admits_the_same_inputs_through_the_session_and_the_window() {
    same(None).unwrap();
}

#[cfg(debug_assertions)]
fn refused(check: Check, why: &str) {
    let error = check.expect_err("the seeded mutation was not refused");
    assert!(error.contains(why), "refused for another reason: {error}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_window_that_drops_device_events_is_refused() {
    refused(same(Some(Seed::InputDropped)), "input 0 through the window");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_window_pointer_in_pixels_is_refused() {
    refused(
        same(Some(Seed::PointerInPixels)),
        "input 4 through the window",
    );
}

/// A game that states no bindings takes no device input, a rebinding included; one
/// that states empty bindings takes a pointer's contact, which a loss of focus
/// cancels, and no key.
fn stated(seed: Option<Seed>) -> Check {
    for (bindings, want) in [(None, 0), (Some(Bindings::new()), 2)] {
        let world = World::new(session()?, bindings.clone(), Box::new(()))?;
        let mut world = world.seeded(seed);
        let _recording = world.sim().record_inputs();
        world.apply(Event::Pointer([20.0, 20.0], PointerPhase::Down))?;
        world.apply(Event::Key("KeyD".into(), true))?;
        world.apply(Event::Focus(false))?;
        world.apply(Event::Rebind(Bindings::new()))?;
        world.session.advance(1)?;
        let got = admitted(&mut world.session)?;
        if got.len() != want {
            return Err(format!("a game stating {bindings:?} admitted {got:?}"));
        }
    }
    Ok(())
}

#[test]
fn a_game_that_states_no_bindings_takes_no_device_input() {
    stated(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_game_stating_none_given_empty_bindings_is_refused() {
    refused(
        stated(Some(Seed::UnstatedTakesInput)),
        "a game stating None admitted [",
    );
}
