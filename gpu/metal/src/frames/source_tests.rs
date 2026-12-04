//! The frame executor's source on a real display link: one path paces a
//! surface, one source is followed at a time, each ended in the call that
//! detaches it, and what the frame thread does with an update is refused by
//! name (LLP 1187 D7, LLP 1187.001 B4). Each law has a wrong form it refuses.
use super::tests::*;
use super::*;
use pacing_tests::SURFACE;
use std::time::Duration;

const OTHER: SurfaceId = SurfaceId(6);

fn thirty() -> NonZeroU32 {
    NonZeroU32::new(30).unwrap()
}

/// The calls that take the device reach the surface the executor follows: a
/// hidden surface's present is skipped, a bundle is the bake's manifest, and a
/// call that needs a surface is refused by name with none followed.
#[test]
fn the_devices_calls_reach_the_followed_surface() {
    let mut alone = rig();
    let mut unattached = MetalDevice::new(Capabilities::default()).unwrap();
    let refused = alone.e.follow(&mut unattached, SURFACE).unwrap_err();
    assert!(
        refused.contains("not attached") && refused.contains("fix:"),
        "{refused}"
    );
    for refused in [
        alone.e.visible(&mut unattached, true).unwrap_err(),
        alone.e.rate(&mut unattached, thirty()).unwrap_err(),
    ] {
        assert!(
            refused.contains("follows no surface") && refused.contains("fix:"),
            "{refused}"
        );
    }
    // Registering a bundle twice is no error.
    let empty = encode_metal_manifest(&[]).unwrap();
    alone.e.register(&mut unattached, &empty).unwrap();
    alone.e.register(&mut unattached, &empty).unwrap();
    assert!(alone.e.register(&mut unattached, b"no manifest").is_err());
    drop((alone, unattached));
    let Some((mut rig, mut d)) = followed() else {
        return;
    };
    assert_eq!(d.metal_pacing(SURFACE), Some(Pacing::FrameExecutor));
    rig.e.updates(true).unwrap();
    let (.., binding) = update(&mut rig).unwrap();
    rig.e.visible(&mut d, false).unwrap();
    let replies = pacing_tests::submit_and_wait(&mut d, &pacing_tests::frame_presenting());
    drop(binding);
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. })),
        "{replies:?}"
    );
    // A source its device detached is ended, not asked to run: with updates
    // enabled and no source left, a wait is a rest at its bound.
    d.detach_surface(SURFACE);
    let rest = rig.e.wait(&rig.wake.arm(), None, 20 * MILLI);
    assert!(matches!(rest, Ok(Wait::Rest)), "{}", named(&rest));
    assert!(rig.e.rate(&mut d, NonZeroU32::MIN).is_err());
}

/// A rate is a request passed to the link, made on the frame thread and done
/// when the call returns: the link takes it and its updates keep coming, each
/// with the period its own targets tell. A link that refuses the rate is the
/// call's own error, by name, and the source is left as it was. `asks` is the
/// call.
fn a_rate_is_asked_of_the_link(
    asks: fn(&mut Executor, &mut MetalDevice) -> Result<(), String>,
) -> Result<(), String> {
    let Some((mut rig, mut d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    asks(&mut rig.e, &mut d)?;
    for _ in 0..3 {
        let (_, period, binding) = update(&mut rig)?;
        drop(binding);
        if period == 0 {
            return Err("an update after a rate with no period".into());
        }
    }
    let refused = refusing(&["set display link frame rate"], || {
        asks(&mut rig.e, &mut d)
    });
    match refused {
        Err(why) if why.contains("frame rate") && why.contains("fix:") => {}
        other => return Err(format!("a link that refuses its rate: {other:?}")),
    }
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    Ok(())
}

#[test]
fn a_rate_is_a_request_the_link_is_asked_and_a_refusal_is_the_calls_error() {
    a_rate_is_asked_of_the_link(|e, d| e.rate(d, thirty())).unwrap();
}

/// The wrong executor: one that asks its link nothing.
#[test]
fn seeded_a_rate_that_never_reaches_the_link_is_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let refusal = a_rate_is_asked_of_the_link(|_, _| Ok(())).unwrap_err();
    assert!(
        refusal.contains("a link that refuses its rate: Ok"),
        "{refusal}"
    );
}

type Follows = fn(&mut Executor, &mut MetalDevice, SurfaceId) -> Result<(), String>;

/// One source is followed at a time, each ended before the next. A second
/// follow is refused by name while a surface is followed, the same one or
/// another, and while a binding is outstanding, and nothing is touched: the
/// source followed gives its next update. Once the surface followed is
/// detached and the binding dropped, the other is followed at once.
fn one_source_is_followed_at_a_time(follow: Follows) -> Result<(), String> {
    let Some((mut rig, mut d)) = followed() else {
        return Ok(());
    };
    d.attach_metal_layer(OTHER, objc2_quartz_core::CAMetalLayer::new(), CONFIG)?;
    rig.e.updates(true)?;
    let source = rig.e.core.machine.borrow().followed();
    for (surface, what) in [
        (SURFACE, "the surface followed"),
        (OTHER, "a second surface"),
    ] {
        match follow(&mut rig.e, &mut d, surface) {
            Err(why) if why.contains("one at a time") && why.contains("fix:") => {}
            other => return Err(format!("{what}, offered while one is followed: {other:?}")),
        }
        if rig.e.core.machine.borrow().followed() != source
            || d.metal_pacing(OTHER) == Some(Pacing::FrameExecutor)
        {
            return Err(format!("{what} was refused and something changed"));
        }
    }
    let (.., binding) = update(&mut rig)?;
    d.detach_surface(SURFACE);
    match follow(&mut rig.e, &mut d, OTHER) {
        Err(why) if why.contains("binding is outstanding") && why.contains("fix:") => {}
        other => {
            return Err(format!(
                "a surface offered while a binding is out: {other:?}"
            ));
        }
    }
    let bound = rig.e.wait(&rig.wake.arm(), Some(0), SECOND);
    if !matches!(&bound, Err(why) if why.contains("still bound")) {
        return Err(format!(
            "a wait while a binding of a source that ended is out: {}",
            named(&bound)
        ));
    }
    drop(binding);
    follow(&mut rig.e, &mut d, OTHER)?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    Ok(())
}

#[test]
fn a_second_follow_is_refused_until_the_source_followed_has_ended() {
    one_source_is_followed_at_a_time(|e, d, surface| e.follow(d, surface)).unwrap();
}

/// The wrong host: one that switches surfaces by detaching the one followed
/// inside the call.
#[test]
fn seeded_a_follow_that_switches_surfaces_is_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let switches: Follows = |e, d, surface| {
        if surface == OTHER {
            d.detach_surface(SURFACE);
        }
        e.follow(d, surface)
    };
    let refusal = one_source_is_followed_at_a_time(switches).unwrap_err();
    assert!(refusal.contains("a second surface, offered"), "{refusal}");
}

type Older = (&'static str, fn(&mut MetalDevice) -> Result<(), String>);

/// The calls that pace a layer or acquire for it without a frame executor.
const OLDER: &[Older] = &[
    ("pace_metal_layer", |d| {
        d.pace_metal_layer(SURFACE, None).map(drop)
    }),
    ("set_metal_frame_rate", |d| {
        d.set_metal_frame_rate(SURFACE, Some(30.0))
    }),
    ("next_display_update", |d| {
        d.next_display_update(SURFACE, Duration::from_millis(20))
            .map(drop)
    }),
    ("acquire_drawable", |d| {
        d.acquire_drawable(SURFACE, Duration::from_millis(20))
            .map(drop)
    }),
    ("supply_next_drawable", |d| {
        d.supply_next_drawable(SURFACE, None)
    }),
    ("display_link_updates", |d| {
        d.display_link_updates(SURFACE).map(drop)
    }),
];

/// One path paces a surface. Once the executor follows it each older call is
/// refused by name, before it touches anything: the surface stays the
/// executor's and its link gives the next update. And a surface the older
/// calls pace, or hold a drawable of, is not followed until that is released.
fn one_path_paces_a_surface(older: &[Older]) -> Result<(), String> {
    let Some((mut rig, mut d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    for (name, call) in older {
        match call(&mut d) {
            Err(why) if why.contains("followed by the frame executor") && why.contains("fix:") => {}
            other => return Err(format!("{name} on a followed surface: {other:?}")),
        }
        if d.metal_pacing(SURFACE) != Some(Pacing::FrameExecutor) {
            return Err(format!("{name} was refused and the surface changed"));
        }
        let (.., binding) = update(&mut rig)?;
        drop(binding);
    }
    drop((rig, d));
    let mut rig = super::tests::rig();
    let (mut d, _) = layered();
    d.pace_metal_layer(SURFACE, None)?;
    match rig.e.follow(&mut d, SURFACE) {
        Err(why) if why.contains("paced by pace_metal_layer") && why.contains("fix:") => {}
        other => return Err(format!("a paced surface, offered: {other:?}")),
    }
    if d.metal_pacing(SURFACE) != Some(Pacing::DisplayLink) {
        return Err("a paced surface was refused and its pacing changed".into());
    }
    let (mut d, _) = layered();
    if !d.acquire_drawable(SURFACE, Duration::from_millis(500))? {
        return Err("the layer gave no drawable to acquire".into());
    }
    match rig.e.follow(&mut d, SURFACE) {
        Err(why) if why.contains("holds a drawable") && why.contains("fix:") => {}
        other => return Err(format!("a surface holding a drawable, offered: {other:?}")),
    }
    d.release_drawable(SURFACE)?;
    rig.e.follow(&mut d, SURFACE)?;
    rig.e.updates(true)?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    Ok(())
}

#[test]
fn an_older_call_on_a_followed_surface_and_a_follow_of_a_paced_one_are_refused() {
    one_path_paces_a_surface(OLDER).unwrap();
}

/// The wrong device: one with a call that paces a followed surface unrefused.
#[test]
fn seeded_an_older_call_let_through_is_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let through: &[Older] = &[("a call let through", |d| {
        d.set_surface_visible(SURFACE, true)
    })];
    let refusal = one_path_paces_a_surface(through).unwrap_err();
    assert!(
        refusal.contains("a call let through on a followed surface: Ok"),
        "{refusal}"
    );
}

type Recovers = fn(&mut Executor, Option<MetalDevice>, u32) -> Result<MetalDevice, String>;

/// A replacement answers the generation asked for, a device recovers in place
/// as the one after its own, and any other generation is refused by name.
fn recovery_gives_the_generation_asked_for(recover: Recovers) -> Result<(), String> {
    let mut rig = rig();
    let d = recover(&mut rig.e, None, 5)?;
    if d.generation() != 5 {
        return Err(format!(
            "a replacement asked for at generation 5 answers {}",
            d.generation()
        ));
    }
    let mut d = recover(&mut rig.e, Some(d), 6)?;
    if d.generation() != 6 || d.is_lost() {
        return Err(format!(
            "a device recovered in place answers generation {}, lost {}",
            d.generation(),
            d.is_lost()
        ));
    }
    d.submit(SubmissionId(1), &reads_back(d.generation()));
    let replies = d.poll();
    if !replies
        .iter()
        .any(|r| r.generation == 6 && matches!(r.body, ReplyBody::Committed))
    {
        return Err(format!("the recovered device took no frame: {replies:?}"));
    }
    match recover(&mut rig.e, Some(d), 9) {
        Err(why)
            if why.contains("generation 6")
                && why.contains("generation 9")
                && why.contains("fix:") =>
        {
            Ok(())
        }
        Err(why) => Err(format!(
            "another generation was refused without its name: {why}"
        )),
        Ok(d) => Err(format!(
            "a device of generation 6 asked for 9 answers {}",
            d.generation()
        )),
    }
}

#[test]
fn a_device_recovers_at_the_generation_asked_and_another_is_refused_by_name() {
    recovery_gives_the_generation_asked_for(|e, old, generation| e.recover(old, generation))
        .unwrap();
}

#[test]
fn seeded_a_replacement_opened_at_generation_one_is_refused() {
    let seeded: Recovers = |e, old, _| {
        let next = old.as_ref().map_or(1, |d| d.generation() + 1);
        e.recover(old, next)
    };
    let refusal = recovery_gives_the_generation_asked_for(seeded).unwrap_err();
    assert!(refusal.contains("generation 5 answers 1"), "{refusal}");
}

#[test]
fn seeded_a_recovery_that_takes_any_generation_is_refused() {
    let seeded: Recovers = |e, old, generation| match old {
        Some(d) if d.generation() + 1 != generation => {
            let next = d.generation() + 1;
            e.recover(Some(d), next)
        }
        old => e.recover(old, generation),
    };
    let refusal = recovery_gives_the_generation_asked_for(seeded).unwrap_err();
    assert!(refusal.contains("asked for 9 answers 7"), "{refusal}");
}

/// How the source followed comes to its end.
#[derive(Clone, Copy, Debug)]
enum Ends {
    /// A recovery of the device in place.
    Recovered,
    /// The device dropped, then a recovery with none.
    Replaced,
    /// The surface detached, with no recovery.
    Detached,
}

/// A source has ended when the call that ends it returns: its link is
/// invalidated on the frame thread, in that call, so its layer is attached
/// and followed again at once, with no wait and no retry, and gives updates.
/// A recovery with no device while a surface is still followed is refused by
/// name. `invalidates` says whether the link can be invalidated: one that
/// cannot holds its layer, the recovery returns no device and names why, and
/// neither a follow nor a recovery after it is taken.
fn a_source_has_ended_when_its_end_returns(ends: Ends, invalidates: bool) -> Result<(), String> {
    if !pacing_tests::runs_here() {
        return Ok(());
    }
    let mut rig = rig();
    let (mut d, layer) = layered();
    rig.e.follow(&mut d, SURFACE)?;
    rig.e.updates(true)?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    if matches!(ends, Ends::Replaced) {
        let refused = rig.e.recover(None, 2).map(drop);
        match refused {
            Err(why) if why.contains("one at a time") && why.contains("fix:") => {}
            other => {
                return Err(format!(
                    "a recovery with no device while a surface is followed: {other:?}"
                ));
            }
        }
    }
    let refused: &[&str] = match invalidates {
        true => &[],
        false => &["invalidate display link"],
    };
    let recovered = refusing(refused, || match ends {
        Ends::Recovered => rig.e.recover(Some(d), 2),
        Ends::Replaced => {
            drop(d);
            rig.e.recover(None, 2)
        }
        Ends::Detached => {
            d.detach_surface(SURFACE);
            Ok(d)
        }
    });
    if !invalidates {
        let torn = |what: &str, refused: Result<(), String>| match refused {
            Err(why) if why.contains("could not be ended") && why.contains("fix:") => Ok(()),
            other => Err(format!(
                "{what} after a link that could not be invalidated: {other:?}"
            )),
        };
        let mut d = match (ends, recovered) {
            (Ends::Detached, Ok(d)) => d,
            (_, recovered) => {
                torn("a recovery", recovered.map(drop))?;
                MetalDevice::new(Capabilities::default())?
            }
        };
        let held = d.attach_metal_layer(SURFACE, layer.clone(), CONFIG);
        if held.is_ok() {
            return Err("the layer of a link that could not be invalidated was attached".into());
        }
        d.attach_metal_layer(SURFACE, objc2_quartz_core::CAMetalLayer::new(), CONFIG)?;
        torn("a follow", rig.e.follow(&mut d, SURFACE))?;
        return torn("a later recovery", rig.e.recover(Some(d), 3).map(drop));
    }
    let mut d = recovered?;
    if d.metal_pacing(SURFACE).is_some() || rig.e.core.machine.borrow().followed().is_some() {
        return Err(format!("{ends:?}: the source did not end"));
    }
    d.attach_metal_layer(SURFACE, layer, CONFIG)
        .map_err(|why| format!("{ends:?}: the same layer's attach, at once: {why}"))?;
    rig.e.follow(&mut d, SURFACE)?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    Ok(())
}

#[test]
fn a_recovery_is_followed_at_once_by_the_same_layers_attach() {
    a_source_has_ended_when_its_end_returns(Ends::Recovered, true).unwrap();
    a_source_has_ended_when_its_end_returns(Ends::Replaced, true).unwrap();
}

#[test]
fn a_detach_is_followed_at_once_by_the_same_layers_attach() {
    a_source_has_ended_when_its_end_returns(Ends::Detached, true).unwrap();
}

#[test]
fn a_link_that_could_not_be_invalidated_is_refused_by_name_and_holds_its_layer() {
    for ends in [Ends::Recovered, Ends::Replaced, Ends::Detached] {
        a_source_has_ended_when_its_end_returns(ends, false).unwrap();
    }
}

/// An executor dropped ends its link, so the layer is paced otherwise at once.
#[test]
fn an_executor_dropped_ends_its_link() {
    let Some((rig, mut d)) = followed() else {
        return;
    };
    drop(rig);
    assert_eq!(
        d.pace_metal_layer(SURFACE, None).unwrap(),
        Pacing::DisplayLink
    );
}

type Fits = fn(&mut Executor, [u32; 2]) -> bool;

/// A frame its update's drawable cannot show goes without its picture while
/// the pool catches up, four updates in a row, however often each is asked
/// about; a fit between starts the count again; and the fifth is refused
/// where the frame thread next stops asking, with both extents and the fix,
/// and there alone.
fn the_fifth_update_that_does_not_fit_is_refused(fits: Fits) -> Result<(), String> {
    let Some((mut rig, _d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    let wide = [33, 32];
    for (turn, frame) in [wide, wide, wide, [32, 32], wide, wide, wide, wide]
        .into_iter()
        .enumerate()
    {
        let (.., binding) = update(&mut rig)?;
        // An update asked about twice counts once.
        let fit = [fits(&mut rig.e, frame), fits(&mut rig.e, frame)];
        drop(binding);
        if fit != [frame != wide; 2] {
            return Err(format!("update {turn}, asked of {frame:?}, fits: {fit:?}"));
        }
        rig.e
            .updates(true)
            .map_err(|why| format!("update {turn} of another extent was refused: {why}"))?;
    }
    let (.., binding) = update(&mut rig)?;
    let fit = fits(&mut rig.e, wide);
    drop(binding);
    match (fit, rig.e.updates(false), rig.e.updates(false)) {
        (false, Err(why), Ok(()))
            if why.contains("32×32") && why.contains("33×32") && why.contains("fix:") =>
        {
            Ok(())
        }
        other => Err(format!(
            "the fifth update in a row of another extent (fits, refused, refused again): {other:?}"
        )),
    }
}

#[test]
fn the_fifth_update_in_a_row_of_another_extent_is_refused_where_the_thread_stops_asking() {
    the_fifth_update_that_does_not_fit_is_refused(|e, frame| e.fits(frame)).unwrap();
}

/// The wrong host: one that answers for the executor and never asks it.
#[test]
fn seeded_a_fit_the_executor_is_never_asked_is_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let refusal =
        the_fifth_update_that_does_not_fit_is_refused(|_, frame| frame == [32, 32]).unwrap_err();
    assert!(refusal.contains("(false, Ok(()), Ok(()))"), "{refusal}");
}

/// A present asks what `fits` asks, of the same update: a frame of another
/// extent than the bound drawable's presents nothing, the drawable stays
/// bound, and the misfit is counted once, asked about again or not.
#[test]
fn a_present_takes_no_drawable_of_another_extent() {
    let Some((mut rig, mut d)) = followed() else {
        return;
    };
    rig.e.updates(true).unwrap();
    let (.., binding) = update(&mut rig).unwrap();
    d.resize_metal_layer(SURFACE, 48, 48).unwrap();
    let replies = pacing_tests::submit_and_wait(&mut d, &frame_of(48));
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. })),
        "{replies:?}"
    );
    assert!(rig.e.watch_bound().is_some() && !rig.e.fits([48, 48]));
    drop(binding);
    rig.e.updates(true).unwrap();
}

/// A frame that presents a texture of `side` pixels a side to the surface.
fn frame_of(side: u32) -> Frame {
    let texture = Handle::new(90, 1);
    Frame {
        commands: vec![
            Command::CreateTexture(
                texture,
                TextureDesc {
                    size: Size {
                        width: side,
                        height: side,
                    },
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT,
                    format: Format::Bgra8Unorm,
                    layers: 0,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture,
                },
            },
            Command::Destroy(Kind::Texture, Handle::new(90, 1)),
        ],
        bytes: vec![],
    }
}

/// A bound drawable whose extent cannot be read, and one with no texture, are
/// each refused at the next wait, by name and with the fix, and are no empty
/// slot: the wait after that takes an update.
#[test]
fn an_extent_that_cannot_be_read_and_a_drawable_with_no_texture_are_refused() {
    let Some((mut rig, _d)) = followed() else {
        return;
    };
    rig.e.updates(true).unwrap();
    let unread = Extent::Unread(
        "Metal read the bound drawable's extent: Objective-C exception; fix: retry".into(),
    );
    for (seeded, named_by) in [
        (unread, "Objective-C exception"),
        (Extent::Untextured, "texture unavailable"),
    ] {
        let (.., binding) = update(&mut rig).unwrap();
        rig.e.core.tap().extent = Some(seeded);
        assert!(!rig.e.fits([32, 32]));
        rig.e.core.tap().extent = None;
        drop(binding);
        let refused = rig
            .e
            .wait(&rig.wake.arm(), None, SECOND)
            .map(drop)
            .unwrap_err();
        assert!(
            refused.contains(named_by) && refused.contains("fix:"),
            "{refused}"
        );
    }
    let (.., binding) = update(&mut rig).unwrap();
    assert!(rig.e.fits([32, 32]) && !rig.e.fits([32, 0]));
    drop(binding);
    rig.e.updates(false).unwrap();
}

/// An interval is told anew after a pause: the first update after updates are
/// enabled again carries the distance between two targets given since, not
/// one from before the pause. `plant` is run once they are.
fn an_interval_is_told_anew_after_a_pause(plant: fn(&Core)) -> Result<(), String> {
    let Some((mut rig, _d)) = followed() else {
        return Ok(());
    };
    rig.e.updates(true)?;
    let (.., binding) = update(&mut rig)?;
    drop(binding);
    rig.e.updates(false)?;
    std::thread::sleep(Duration::from_millis(120));
    rig.e.updates(true)?;
    plant(&rig.e.core);
    let (target, period, binding) = update(&mut rig)?;
    drop(binding);
    let calls = rig.e.core.tap().calls.clone();
    let [.., (earlier, _), (newest, _)] = calls[..] else {
        return Err("fewer than two updates".into());
    };
    let own = feedback::nanos(newest).zip(feedback::nanos(earlier));
    match own == Some((target, target - period)) && rig.e.core.machine.borrow().interval() == period
    {
        true => Ok(()),
        false => Err(format!(
            "after a pause: target {target} and period {period}, and the link's own two targets {own:?}"
        )),
    }
}

#[test]
fn the_first_update_after_a_pause_carries_an_interval_told_since() {
    an_interval_is_told_anew_after_a_pause(|_| {}).unwrap();
}

/// The wrong source: one whose link is left paused and taken to run.
#[test]
fn seeded_a_paused_link_taken_to_run_is_refused() {
    if !pacing_tests::runs_here() {
        return;
    }
    let refusal =
        an_interval_is_told_anew_after_a_pause(|core| core.link().pause().unwrap()).unwrap_err();
    assert!(refusal.contains("no display update"), "{refusal}");
}
