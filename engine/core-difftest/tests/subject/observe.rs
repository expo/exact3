//! Drive a case through the session's own entry points and print what the
//! core publishes, in the reference's observation format. Text and order come
//! from the subject's mirror; slots and derives from the session's accessors.
use super::mirror::Mirror;
use contract_difftest::{observe::quote, observe::value, script::Case, script::Event};
use exact_plan::{DerivesId, Plan, SlotsId};

/// A corruption of what the core hands the subject, for the seeds.
#[derive(Clone, Copy, Default)]
pub struct Seed {
    /// Replace these bytes of every published delta by the same number of others.
    pub text: Option<(&'static str, &'static str)>,
    /// Issue one effect at boot.
    pub effect: bool,
    /// Refuse boot with this cause.
    pub boot: Option<&'static str>,
    /// Replace this text in every slot and derive line the core reports.
    pub state: Option<(&'static str, &'static str)>,
}

/// Why the subject could not observe a case fully.
#[derive(Debug, PartialEq)]
pub enum Gap {
    /// The session has no entry point for this event.
    Delivery(String),
    /// The case supplies launch facts the hostless boot does not take.
    Launch,
    /// The published deltas do not apply to the subject's copy.
    Publication(String),
}

pub struct Observation {
    pub lines: Vec<String>,
    /// The step count observed before a gap stopped the subject.
    pub gap: Option<(usize, Gap)>,
}

pub fn observe(plan: &Plan, case: &Case, seed: Seed) -> Observation {
    let mut out = Observation {
        lines: vec!["== boot".into()],
        gap: None,
    };
    let launch = &case.launch;
    if launch.time.is_some() || launch.place.is_some() || !launch.shared.is_empty() {
        out.gap = Some((0, Gap::Launch));
        return out;
    }
    let booted = match seed.boot {
        Some(cause) => Err(cause.to_string()),
        None => exact_core_plan::boot_at(
            plan,
            1,
            Default::default(),
            "/",
            launch.clock.unwrap_or(0.0),
        ),
    };
    let mut session = match booted {
        Ok(session) => session,
        Err(cause) => {
            out.lines.push("outcome refused".into());
            out.lines.push(format!("#! {cause}"));
            return out;
        }
    };
    out.lines.push("outcome ok".into());
    let mut mirror = Mirror::default();
    let mut effects = 0;
    let mut extra = seed.effect.then_some(u64::MAX);
    if let Err(e) = publish(&mut session, &mut mirror, seed).and_then(|()| {
        step(
            plan,
            &session,
            &mirror,
            &mut effects,
            extra.take(),
            &mut out.lines,
        )
    }) {
        out.gap = Some((1, Gap::Publication(e)));
        return out;
    }
    for (i, event) in case.events.iter().enumerate() {
        let result = match event {
            Event::Clock(ms) | Event::TestClock(ms) => session.advance(*ms),
            Event::Tap(_) | Event::Type(..) | Event::Land | Event::InputLand => {
                out.gap = Some((i + 1, Gap::Delivery(event.label())));
                return out;
            }
        };
        out.lines.push(format!("== {}", event.label()));
        match result {
            Ok(()) => out.lines.push("outcome ok".into()),
            Err(cause) => {
                out.lines.push("outcome refused".into());
                out.lines.push(format!("#! {cause:?}"));
            }
        }
        if let Err(e) = publish(&mut session, &mut mirror, seed)
            .and_then(|()| step(plan, &session, &mirror, &mut effects, None, &mut out.lines))
        {
            out.gap = Some((i + 2, Gap::Publication(e)));
            return out;
        }
    }
    if let Some((from, to)) = seed.state {
        for line in &mut out.lines {
            if line.starts_with("slot ") || line.starts_with("derive ") {
                *line = line.replace(from, to);
            }
        }
    }
    out
}

fn publish(
    session: &mut exact_core_plan::Session<'_>,
    mirror: &mut Mirror,
    seed: Seed,
) -> Result<(), String> {
    let Some(revision) = session.take_revision() else {
        return Ok(());
    };
    let mut bytes = revision.delta.encode().map_err(|e| format!("{e:?}"))?;
    if let Some((from, to)) = seed.text {
        assert_eq!(from.len(), to.len());
        let at = bytes
            .windows(from.len())
            .position(|w| w == from.as_bytes())
            .expect("the seeded text is published");
        bytes[at..at + to.len()].copy_from_slice(to.as_bytes());
    }
    mirror.apply(&bytes)?;
    session
        .acknowledge(revision.epoch)
        .map_err(|e| format!("{e:?}"))
}

/// The state after a step: slots, derives, the effects the step issued, then
/// each identified node and each text node of the published scene, in preorder.
pub fn step(
    plan: &Plan,
    session: &exact_core_plan::Session<'_>,
    mirror: &Mirror,
    effects: &mut usize,
    extra: Option<u64>,
    out: &mut Vec<String>,
) -> Result<(), String> {
    state(plan, session, mirror, effects, extra, out)?;
    for (id, text) in mirror.preorder()? {
        if session.role(id).is_some_and(|role| role.0) {
            out.push(format!("text {}", quote(text)));
        }
    }
    Ok(())
}

pub fn state(
    plan: &Plan,
    session: &exact_core_plan::Session<'_>,
    mirror: &Mirror,
    effects: &mut usize,
    extra: Option<u64>,
    out: &mut Vec<String>,
) -> Result<(), String> {
    for (i, slot) in plan.slots.iter().enumerate() {
        let v = session
            .slot(SlotsId(i as u32))
            .ok_or("unsettled root slot")?;
        out.push(format!("slot {} {}", plan.str(slot.name), value(v)));
    }
    for (i, derive) in plan.derives.iter().enumerate() {
        let v = session
            .derive(DerivesId(i as u32))
            .ok_or("unsettled derive")?;
        out.push(format!("derive {} {}", plan.str(derive.name), value(v)));
    }
    let issued = session.core().effects();
    for effect in issued[(*effects).min(issued.len())..].iter().chain(&extra) {
        out.push(format!("command #{effect}"));
    }
    *effects = issued.len();
    for (id, text) in mirror.preorder()? {
        let (shows, test_id) = session
            .role(id)
            .ok_or("a published node the session does not know")?;
        if let Some(test_id) = test_id {
            let text = if shows { quote(text) } else { "-".into() };
            out.push(format!("view {} {text}", quote(test_id)));
        }
    }
    Ok(())
}

/// Boot and record one hostless publication, for the direct action tests.
pub fn publish_now(session: &mut exact_core_plan::Session<'_>, mirror: &mut Mirror) {
    publish(session, mirror, Seed::default()).unwrap();
}

/// Boot, then run each named action through the session's action entry point.
pub fn turns(plan: &Plan, actions: &[&str]) -> Observation {
    let mut session = exact_core_plan::boot(plan, 1, Default::default()).unwrap();
    let mut mirror = Mirror::default();
    let mut lines = vec!["== boot".into(), "outcome ok".into()];
    publish_now(&mut session, &mut mirror);
    step(plan, &session, &mirror, &mut 0, None, &mut lines).unwrap();
    for name in actions {
        let id = (plan.actions.iter())
            .position(|a| plan.str(a.name) == *name)
            .expect("a declared action");
        lines.push("== action".into());
        match session.action(exact_plan::ActionsId(id as u32), &[]) {
            Ok(()) => lines.push("outcome ok".into()),
            Err(e) => lines.extend(["outcome refused".into(), format!("#! {e:?}")]),
        }
        publish_now(&mut session, &mut mirror);
        step(plan, &session, &mirror, &mut 0, None, &mut lines).unwrap();
    }
    Observation { lines, gap: None }
}
