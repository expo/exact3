//! One contact through the Android host plays Drift and Grey box (LLP 1183.014
//! N6): the shell's samples, in pixels at a density that is not one, pass the
//! crossing, the adapter and the pump into each game's world over many ticks.
//! A drag steers Drift's first body by the points it moved; in Grey box it is a
//! stick, a tap acts and an upward flick jumps. A further finger never moves
//! the world's contact, a cancel or a focus loss ends it without acting, keys
//! steer over it, a contact that strays and returns, in one tick or across ticks, is no tap,
//! and a world with no contact held saves, checkpoints and hashes nothing for
//! it. Each `seeded_` test is a fault in the carrier, applied to the shell's
//! batch before the pump, that changes a batch and that a check here refuses on
//! what the world shows. A wait ends on the world's state, on fresh ticks or on
//! the world at rest; a stalled mount fails the test. Where no Vulkan device
//! opens, each check says it was not run.
#![cfg(target_os = "linux")]

mod hosted;

use exact_android_shell::{Input, KeySample, Lifecycle, Phase, PointerSample, RawViewFacts};
use exact_game_android::{Hosted, Registered, VulkanSurface};
use exact_game_core::data::Writer;
use exact_game_core::{Capability, Cost, Game as Rules, Sim, Transform};
use exact_game_drift::{interactive, Body};
use exact_game_greybox::touch::TAP_TICKS;
use exact_game_greybox::{touch, Greybox, Lit, Walker};
use exact_game_host::{Next, Refusal};
use exact_game_hosted::HostedWorld;
use exact_game_mount::Turn;
use hosted::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A common Android density. Grey box's view is 272 pixels (103.6 points);
/// Drift's is 714 (272 points), wide enough to show the body it steers, since a
/// world that shows nothing changing rests.
const DENSITY: f32 = 2.625;
/// `AKEYCODE_A` and `AKEYCODE_D`: left and right in both games.
const KEY_A: i32 = 29;
const KEY_D: i32 = 32;

/// What a world's record says after a frame: Drift's first body or Grey box's
/// player, its speed, Drift's last pointer in sixty-fourths of a point, the
/// held contact and, in Grey box, whether it strayed, the bytes its capability
/// saves, whether its checkpoint costs no bytes, the beacons lit, and the
/// highest the player has been since `Touch::low` (a hop's height).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen {
    tick: u64,
    at: [f32; 3],
    speed: f32,
    pointer: [i32; 2],
    held: bool,
    strayed: bool,
    saved: u64,
    zero: bool,
    lit: u64,
    peak: f32,
}

/// The held contact of a copy of the world loaded from its save: 0 for none,
/// else 1, or 2 for a contact that strayed.
fn contact<G: Rules, C: Capability>(sim: &Sim, holds: fn(&C) -> u64) -> [u64; 3] {
    let mut copy = Sim::load::<G>(&sim.save()).expect("the world's save loads");
    copy.edit(|w| {
        let held = w.capability::<C>();
        let mut out = Writer::new();
        held.save(&mut out);
        let zero = held.checkpoint_cost() == Cost::Bytes(0);
        [holds(held), out.into_bytes().len() as u64, u64::from(zero)]
    })
}

fn record(sim: &Sim, at: [f32; 3], speed: f32, pointer: [i32; 2], rest: [u64; 4]) -> String {
    let bits = |v: f32| u64::from(v.to_bits());
    let [x, y, z] = at.map(bits);
    let [px, py] = pointer.map(|v| u64::from(v as u32));
    format!(
        "{:?}",
        [sim.tick().0, x, y, z, bits(speed), px, py]
            .iter()
            .chain(&rest)
            .collect::<Vec<_>>()
    )
}

fn drift_record(sim: &Sim) -> Option<String> {
    let read = sim.world();
    let body = read
        .query::<&Body>()
        .iter()
        .next()
        .map(|(_, b)| b.position)?;
    let pointer = read.resource::<interactive::Receipt>().pointer;
    let [held, saved, zero] =
        contact::<interactive::Drift, interactive::Held>(sim, |h| u64::from(h.drag.is_some()));
    Some(record(
        sim,
        [body.x, body.y, 0.0],
        0.0,
        pointer,
        [held, saved, zero, 0],
    ))
}

fn greybox_record(sim: &Sim) -> Option<String> {
    let read = sim.world();
    let mut player = None;
    read.query::<&Walker>()
        .for_each_entity(|e, walker| player = Some((e, walker.velocity.length())));
    let (player, speed) = player?;
    let at = read.get::<Transform>(player)?.0.translation;
    let lit = u64::from(read.resource::<Lit>().beacons);
    let [held, saved, zero] =
        contact::<Greybox, touch::Held>(sim, |h| h.touch.map_or(0, |t| 1 + u64::from(t.strayed)));
    Some(record(
        sim,
        [at.x, at.y, at.z],
        speed,
        [0; 2],
        [held, saved, zero, lit],
    ))
}

fn drift_seen(args: &str, bundle: Option<&[u8]>) -> Result<HostedWorld, Refusal> {
    Ok(exact_game_drift::hosted_from_args(args, bundle)?.with_record(drift_record))
}

fn greybox_seen(args: &str, bundle: Option<&[u8]>) -> Result<HostedWorld, Refusal> {
    Ok(exact_game_greybox::hosted_from_args(args, bundle)?.with_record(greybox_record))
}

/// A fault in the carrier, made to each batch the shell's crossing hands over.
type Seed = fn(&mut VecDeque<Input>);

/// How long one wait may take before the mount is taken to have stalled.
const WATCHDOG: Duration = Duration::from_secs(10);
/// The fresh ticks a wait gives the world to show what it waits for.
const TICKS: u64 = 240;

fn honest(_: &mut VecDeque<Input>) {}

/// Each pointer sample of a batch, as `fault` changes it.
fn samples(inputs: &mut VecDeque<Input>, fault: fn(&mut PointerSample)) {
    for input in inputs {
        if let Input::Pointer(sample) = input {
            fault(sample);
        }
    }
}

/// Runs of moves of one contact kept as their last: a carrier that coalesces
/// by replacing the pending move.
fn last_move_only(inputs: &mut VecDeque<Input>) {
    let mut kept = VecDeque::new();
    for input in inputs.drain(..) {
        if let (Input::Pointer(next), Some(Input::Pointer(last))) = (input, kept.back()) {
            if next.phase == Phase::Move && last.phase == Phase::Move && last.id == next.id {
                kept.pop_back();
            }
        }
        kept.push_back(input);
    }
    *inputs = kept;
}

fn cancel_as_up(inputs: &mut VecDeque<Input>) {
    samples(inputs, |s| {
        if s.phase == Phase::Cancel {
            s.phase = Phase::Up;
        }
    });
}

fn no_release(inputs: &mut VecDeque<Input>) {
    inputs.retain(|input| match input {
        Input::Cancel { .. } => false,
        Input::Pointer(sample) => !matches!(sample.phase, Phase::Up | Phase::Cancel),
        _ => true,
    });
}

fn no_cancel(inputs: &mut VecDeque<Input>) {
    inputs.retain(|input| match input {
        Input::Cancel { .. } => false,
        Input::Pointer(sample) => sample.phase != Phase::Cancel,
        _ => true,
    });
}

/// The moves along the row where Grey box's contacts go down beside the
/// beacon dropped.
fn no_moves_across(inputs: &mut VecDeque<Input>) {
    inputs.retain(|input| {
        !matches!(input, Input::Pointer(sample)
            if sample.phase == Phase::Move && sample.y_px == G[1] * DENSITY)
    });
}

fn no_focus_loss(inputs: &mut VecDeque<Input>) {
    inputs.retain(|input| !matches!(input, Input::Focus { focused: false, .. }));
}

/// A further finger's down taken as the start of a gesture.
fn hijack(inputs: &mut VecDeque<Input>) {
    samples(inputs, |s| s.primary |= s.phase == Phase::Down);
}

fn unreached(inputs: &mut VecDeque<Input>) {
    inputs.retain(|input| !matches!(input, Input::Pointer(_)));
}

/// A hosted game on the Vulkan executor, at `density` and focused, whose
/// batches pass `seed` before the pump.
struct Touch {
    run: Run<Host>,
    density: f32,
    seed: Seed,
    /// The batches `seed` changed.
    seeded: usize,
    seen: Option<Seen>,
    /// Whether the world's last frame said it rests until something wakes it.
    resting: bool,
    /// The state hash at `NAMED`, once a play has read it.
    hash: Option<u64>,
    dir: std::path::PathBuf,
}

/// What a play ended with, and how many batches its seed changed.
struct Played {
    result: Result<(), String>,
    seeded: usize,
    hash: Option<u64>,
}

impl Touch {
    fn open(
        base: Game,
        hosted: Hosted,
        args: &str,
        side: u32,
        density: f32,
        seed: Seed,
        named: Vec<u64>,
    ) -> Option<Self> {
        let label = format!("touch-{}", base.registered.name);
        let (executor, device) = vulkan_or_skip(&label)?;
        let registered = Registered {
            hosted,
            ..base.registered
        };
        let game = Game { registered, ..base };
        let bundle = bundle(&game);
        let (dir, saves) = saves(&label);
        let host = host(executor, VulkanSurface::default(), saves, 1);
        let options = Options {
            args,
            read: false,
            observe: !named.is_empty(),
            named,
            ..Options::default()
        };
        let run = open(&game, &bundle, host, device, options).unwrap();
        let facts = RawViewFacts {
            density,
            ..raw(side, side)
        };
        assert!(run.main.update_facts(&run.window, facts));
        let touch = Self {
            run,
            density,
            seed,
            seeded: 0,
            seen: None,
            resting: false,
            hash: None,
            dir,
        };
        touch.edge(Lifecycle::Resume);
        touch.edge(Lifecycle::WindowFocus(true));
        Some(touch)
    }

    /// Runs `play` and ends the mount, whatever `play` returned.
    fn play(mut self, play: fn(&mut Self) -> Result<(), String>) -> Played {
        let result = self
            .until("a first record", |_| true)
            .and_then(idle)
            .and_then(|_| play(&mut self));
        let played = Played {
            result,
            seeded: self.seeded,
            hash: self.hash,
        };
        drop(self.run);
        let _ = std::fs::remove_dir_all(self.dir);
        played
    }

    /// A sample as the shell's decoder makes it, in pixels at density one; the
    /// crossing gives it the window's density.
    fn finger(&self, id: i32, phase: Phase, points: [f32; 2], primary: bool) {
        self.finger_at(id, phase, points, primary, self.run.now().1);
    }

    /// [`Touch::finger`] stamped `at_ns` on the crossing's monotonic clock.
    fn finger_at(&self, id: i32, phase: Phase, points: [f32; 2], primary: bool, at_ns: u64) {
        let [x_px, y_px] = points.map(|v| v * self.density);
        let sample = PointerSample {
            id,
            phase,
            at_ns,
            x_px,
            y_px,
            density: 1.0,
            primary,
        };
        assert!(self.run.main.input(Input::Pointer(sample)), "{sample:?}");
    }

    fn down(&self, points: [f32; 2]) {
        self.finger(0, Phase::Down, points, true);
    }

    fn to(&self, points: [f32; 2]) {
        self.finger(0, Phase::Move, points, false);
    }

    fn up(&self, points: [f32; 2]) {
        self.finger(0, Phase::Up, points, false);
    }

    fn key(&self, code: i32, phase: Phase) {
        let at_ns = self.run.now().1;
        let sample = KeySample {
            device: 1,
            code,
            scan_code: code,
            phase,
            at_ns,
            repeat_count: 0,
        };
        assert!(self.run.main.input(Input::Key(sample)), "{sample:?}");
    }

    fn edge(&self, edge: Lifecycle) {
        let (wall, now) = self.run.now();
        assert!(self.run.main.lifecycle(edge, wall, now), "{edge:?}");
    }

    /// Forgets the highest the player has been.
    fn low(&mut self) {
        if let Some(seen) = &mut self.seen {
            seen.peak = seen.at[1];
        }
    }

    fn seen(&self) -> Seen {
        self.seen.expect("a record")
    }

    /// The seeded crossing's batch to the pump, a turn, and its record. True
    /// when the turn took no frame and the world's last frame said it rests.
    fn turn(&mut self) -> Result<bool, String> {
        let mut batch = self.run.frame.drain();
        let carried = batch.inputs.clone();
        (self.seed)(&mut batch.inputs);
        self.seeded += usize::from(batch.inputs != carried);
        let run = &mut self.run;
        run.pump
            .apply(batch, &mut run.handle)
            .map_err(|Refusal(why)| why)?;
        let turn = run.turn().map_err(|Refusal(why)| why)?;
        if let Turn::Frame(answer) = &turn {
            self.resting = answer.next == Next::Rest;
        }
        if let Some(snapshot) = run.handle.take_record() {
            let v: Vec<u64> = snapshot
                .text
                .trim_matches(['[', ']'])
                .split(", ")
                .map(|v| v.parse().unwrap())
                .collect();
            let f = |i: usize| f32::from_bits(v[i] as u32);
            let peak = self.seen.map_or(f(2), |seen| seen.peak.max(f(2)));
            self.seen = Some(Seen {
                tick: v[0],
                at: [f(1), f(2), f(3)],
                speed: f(4),
                pointer: [v[5] as u32 as i32, v[6] as u32 as i32],
                held: v[7] != 0,
                strayed: v[7] == 2,
                saved: v[8],
                zero: v[9] == 1,
                lit: v[10],
                peak,
            });
        }
        Ok(matches!(turn, Turn::Wait(Next::Rest)) && self.resting)
    }

    /// One turn, counting the turns in a row that found the world at rest:
    /// two in a row are its rest. A wait that outlives `deadline` is a stall.
    fn step(&mut self, rests: &mut u32, deadline: Instant, what: &str) -> Result<bool, String> {
        *rests = if self.turn()? { *rests + 1 } else { 0 };
        let seen = self.seen;
        assert!(
            Instant::now() < deadline,
            "{what}: the mount stalled for {WATCHDOG:?}; the world shows {seen:?}"
        );
        Ok(*rests >= 2)
    }

    /// Turns until a record newer than the last shows `done`. It is refused
    /// once [`TICKS`] fresh ticks or the world's rest show it is not reached.
    fn until(&mut self, what: &str, done: impl Fn(&Seen) -> bool) -> Result<Seen, String> {
        let (from, deadline, mut rests) = (self.seen.map(|s| s.tick), Instant::now() + WATCHDOG, 0);
        loop {
            let rested = self.step(&mut rests, deadline, what)?;
            let fresh = self.seen.filter(|s| from.is_none_or(|from| s.tick > from));
            if let Some(seen) = fresh.filter(&done) {
                return Ok(seen);
            }
            let seen = self.seen;
            if rested {
                return Err(format!("{what}: not reached; the world rests at {seen:?}"));
            }
            if let (Some(seen), Some(from)) = (fresh, from) {
                if seen.tick >= from + TICKS {
                    return Err(format!(
                        "{what}: not reached in {TICKS} fresh ticks; the world shows {seen:?}"
                    ));
                }
            }
        }
    }

    /// Turns through `ticks` fresh ticks, or until the world rests, refusing
    /// a record that breaks `keeps`.
    fn over(
        &mut self,
        ticks: u64,
        what: &str,
        keeps: impl Fn(&Seen) -> bool,
    ) -> Result<Seen, String> {
        let (from, deadline, mut rests) = (self.seen().tick, Instant::now() + WATCHDOG, 0);
        loop {
            let rested = self.step(&mut rests, deadline, what)?;
            let seen = self.seen();
            if !keeps(&seen) {
                return Err(format!("{what}: broken; the world shows {seen:?}"));
            }
            if seen.tick >= from + ticks || rested {
                return Ok(seen);
            }
        }
    }
}

/// A world with no contact held saves and checkpoints no bytes for one, as it
/// did before touch played it.
fn idle(seen: Seen) -> Result<Seen, String> {
    if seen.held || seen.saved != 0 || !seen.zero {
        return Err(format!("a world with no contact held keeps one: {seen:?}"));
    }
    Ok(seen)
}

fn check(holds: bool, why: impl FnOnce() -> String) -> Result<(), String> {
    if holds {
        Ok(())
    } else {
        Err(why())
    }
}

/// Points, and the sixty-fourths of a point a world reads them in.
fn units(points: [f32; 2]) -> [i32; 2] {
    points.map(|v| (v * 64.0) as i32)
}

fn across(points: [f32; 2], by: f32) -> [f32; 2] {
    [points[0] + by, points[1]]
}

/// Where Drift's contacts go down, in points: 40 points across is 105 pixels.
const A: [f32; 2] = [40.0, 52.0];

type Play = fn(&mut Touch) -> Result<(), String>;

fn on_drift(seed: Seed, play: Play) -> Option<Played> {
    on_drift_at(DENSITY, seed, play)
}

/// Drift at `density`, in a view of 714 pixels, resting while nothing changes.
fn on_drift_at(density: f32, seed: Seed, play: Play) -> Option<Played> {
    let _one = one_at_a_time();
    let args = r#"{"rest": true}"#;
    let touch = Touch::open(drift(), drift_seen, args, 714, density, seed, vec![])?;
    Some(touch.play(play))
}

/// Within Drift's dead zone (12 points) a drag steers nothing; 20 points right
/// it steers right, 20 points left it steers left, and its lift ends it.
fn drift_drag(t: &mut Touch) -> Result<(), String> {
    t.down(A);
    let start = t.until("the contact goes down", |s| s.held)?;
    check(start.pointer == units(A), || {
        let want = units(A);
        format!(
            "the world's pointer is at {:?}, not {want:?}: {A:?} points at density {}",
            start.pointer, t.density
        )
    })?;
    t.to(across(A, 10.0));
    t.until("a move in the dead zone", |s| {
        s.pointer == units(across(A, 10.0))
    })?;
    t.over(8, "a drag in the dead zone steers nothing", |s| {
        s.at[0] == start.at[0]
    })?;
    // Moves faster than the world's turns reach it as their last.
    for by in [12.5, 15.0, 17.5, 20.0] {
        t.to(across(A, by));
    }
    let right = t.until("a drag right steers right", |s| {
        s.at[0] >= start.at[0] + 1.0
    })?;
    check(right.pointer == units(across(A, 20.0)), || {
        format!("the drag is not at its last move: {right:?}")
    })?;
    t.to(across(A, -20.0));
    t.until("a drag left steers left", |s| s.at[0] <= right.at[0] - 1.0)?;
    t.up(across(A, -20.0));
    let up = idle(t.until("the lift ends the contact", |s| !s.held)?)?;
    t.over(8, "a lifted contact steers nothing", |s| {
        s.at == up.at && !s.held
    })?;
    Ok(())
}

/// A further finger's down, move and lift leave the drag as it was; a lift of
/// the first finger while the further one stays down ends the contact, and the
/// further finger then moves nothing.
fn drift_further_finger(t: &mut Touch) -> Result<(), String> {
    let (far, other) = (across(A, 20.0), [4.0, 20.0]);
    t.down(A);
    let start = t.until("the contact goes down", |s| s.held)?;
    t.to(far);
    let steering = t.until("a drag right steers right", |s| {
        s.at[0] >= start.at[0] + 0.5
    })?;
    t.finger(1, Phase::Down, other, false);
    t.finger(1, Phase::Move, across(other, 30.0), false);
    t.over(8, "a further finger leaves the drag", |s| {
        s.held && s.pointer == units(far)
    })?;
    t.finger(1, Phase::Up, across(other, 30.0), false);
    let kept = t.over(8, "a further lift leaves the drag", |s| {
        s.held && s.pointer == units(far)
    })?;
    check(kept.at[0] > steering.at[0], || {
        format!("the drag stopped steering: {kept:?}")
    })?;
    t.finger(1, Phase::Down, other, false);
    t.up(far);
    let up = idle(t.until("the first finger's lift ends the contact", |s| !s.held)?)?;
    t.finger(1, Phase::Move, across(other, 60.0), false);
    t.over(8, "the remaining finger moves nothing", |s| {
        !s.held && s.at == up.at && s.pointer == units(far)
    })?;
    t.finger(1, Phase::Up, across(other, 60.0), false);
    Ok(())
}

/// A steering drag, ended by `end`; the world holds no contact after it, the
/// body stays put, and it stays so once focus returns.
fn drift_ended(t: &mut Touch, what: &str, end: fn(&Touch)) -> Result<(), String> {
    t.down(A);
    let start = t.until("the contact goes down", |s| s.held)?;
    t.to(across(A, 20.0));
    t.until("a drag right steers right", |s| {
        s.at[0] >= start.at[0] + 0.5
    })?;
    end(t);
    let ended = idle(t.until(what, |s| !s.held)?)?;
    t.edge(Lifecycle::Resume);
    t.edge(Lifecycle::WindowFocus(true));
    t.over(8, "an ended contact steers nothing", |s| {
        !s.held && s.at == ended.at
    })?;
    Ok(())
}

/// `ACTION_CANCEL`, as the shell posts it for each held pointer, and then a
/// focus loss (`onPause`) each end a steering drag.
fn drift_cancel_and_pause(t: &mut Touch) -> Result<(), String> {
    drift_ended(t, "a cancel ends the contact", |t| {
        t.finger(0, Phase::Cancel, across(A, 20.0), false)
    })?;
    drift_ended(t, "a focus loss ends the contact", |t| {
        t.edge(Lifecycle::Pause)
    })
}

/// Keys steer over a drag: right over a drag left, both keys held cancel, and
/// the drag steers again once they lift.
fn drift_keys_over_touch(t: &mut Touch) -> Result<(), String> {
    t.down(A);
    let start = t.until("the contact goes down", |s| s.held)?;
    t.to(across(A, -20.0));
    let left = t.until("a drag left steers left", |s| s.at[0] <= start.at[0] - 0.5)?;
    t.key(KEY_D, Phase::Down);
    let right = t.until("the right key steers over the drag", |s| {
        s.at[0] >= left.at[0] + 1.0
    })?;
    t.key(KEY_A, Phase::Down);
    let both = t.until("both keys reach the world", |s| s.tick > right.tick)?;
    t.over(8, "both keys held cancel over the drag", |s| {
        s.at[0] == both.at[0] && s.held
    })?;
    t.key(KEY_A, Phase::Up);
    t.key(KEY_D, Phase::Up);
    t.until("the drag steers once the keys lift", |s| {
        s.at[0] <= both.at[0] - 1.0
    })?;
    t.up(across(A, -20.0));
    idle(t.until("the lift ends the contact", |s| !s.held)?)?;
    Ok(())
}

/// Where Grey box's contacts go down, in points, and 60 points above it (a
/// stick at 0.625 of its radius, and past a flick's 48 points).
const G: [f32; 2] = [52.0, 96.0];
const AHEAD: [f32; 2] = [52.0, 36.0];

fn on_greybox(seed: Seed, play: Play) -> Option<Played> {
    let _one = one_at_a_time();
    let touch = Touch::open(greybox(), greybox_seen, "{}", HEIGHT, DENSITY, seed, vec![])?;
    Some(touch.play(play))
}

/// Dragged up, the stick walks the player ahead to the beacon, where its lift
/// leaves the player at rest and the beacon unlit.
fn greybox_to_the_beacon(t: &mut Touch) -> Result<Seen, String> {
    t.down(G);
    t.to(AHEAD);
    t.until("a drag up walks the player to the beacon", |s| {
        s.held && s.at[2] <= -5.0
    })?;
    t.up(AHEAD);
    let up = idle(
        t.until("the lift ends the stick and the player stops", |s| {
            !s.held && s.speed == 0.0
        })?,
    )?;
    check(up.lit == 0, || format!("a drag acted: {up:?}"))?;
    Ok(up)
}

/// A tap beside the beacon lights it: the beacon a check left unlit could be lit.
fn greybox_tap_lights(t: &mut Touch) -> Result<(), String> {
    t.down(G);
    t.up(G);
    t.until("a tap beside the beacon lights it", |s| s.lit == 1)?;
    Ok(())
}

/// Walks the player to the beacon with the stick and lifts it, going on at
/// once, so the world is still braking and ticks through what follows.
fn greybox_beside_the_beacon(t: &mut Touch) -> Result<(), String> {
    t.down(G);
    t.to(AHEAD);
    t.until("a drag up walks the player to the beacon", |s| {
        s.held && s.at[2] <= -5.0
    })?;
    t.up(AHEAD);
    Ok(())
}

/// What a contact that strayed 14 points across and came back leaves: the
/// beacon unlit and the player at rest; then a tap lights it.
fn greybox_strayed_lights_nothing(t: &mut Touch) -> Result<(), String> {
    let rest = t.over(TICKS, "a drag out and back lights nothing", |s| s.lit == 0)?;
    check(rest.speed == 0.0, || {
        format!("the player did not stop: {rest:?}")
    })?;
    idle(rest)?;
    greybox_tap_lights(t)
}

/// Beside the beacon, a contact goes down, strays 14 points across, returns to
/// where it went down and lifts, every sample at one stamp and before one
/// drain, so the world takes all of them in one tick. It strayed, so it is no
/// tap and the beacon stays unlit.
fn greybox_out_and_back_in_one_tick(t: &mut Touch) -> Result<(), String> {
    greybox_beside_the_beacon(t)?;
    let at = t.run.now().1;
    t.finger_at(0, Phase::Down, G, true, at);
    for by in [7.0, 14.0, 6.0, 0.0] {
        t.finger_at(0, Phase::Move, across(G, by), false, at);
    }
    t.finger_at(0, Phase::Up, G, false, at);
    greybox_strayed_lights_nothing(t)
}

/// The same out and back with each move in a tick of its own: a move is made
/// only once a turn has run a fresh tick after the one before. The world shows
/// the contact strayed once it is 14 points across, and the beacon stays unlit.
fn greybox_out_and_back_across_ticks(t: &mut Touch) -> Result<(), String> {
    greybox_beside_the_beacon(t)?;
    t.down(G);
    t.until("the contact goes down", |s| s.held)?;
    for by in [7.0, 14.0, 6.0, 0.0] {
        t.to(across(G, by));
        let strays = by >= 14.0;
        t.until("the move reaches the world", |s| s.strayed || !strays)?;
    }
    t.up(G);
    greybox_strayed_lights_nothing(t)
}

/// Beside the beacon, a held contact that has not moved is cancelled: a
/// cancel acts in no way, so the beacon stays unlit.
fn greybox_cancel_beside_the_beacon(t: &mut Touch) -> Result<(), String> {
    greybox_to_the_beacon(t)?;
    t.down(G);
    t.until("the contact goes down", |s| s.held)?;
    t.finger(0, Phase::Cancel, G, false);
    let ended = t.over(
        TAP_TICKS + 6,
        "a cancel beside the beacon lights nothing",
        |s| s.lit == 0,
    )?;
    idle(ended)?;
    greybox_tap_lights(t)
}

/// An upward drag cancelled in a flick's time, before one drain, does not
/// hop, where the same drag lifted does.
fn greybox_cancelled_flick(t: &mut Touch) -> Result<(), String> {
    t.low();
    let ground = t.seen().at[1];
    t.down(G);
    t.to(AHEAD);
    t.finger(0, Phase::Cancel, AHEAD, false);
    t.over(30, "a cancelled flick hops not", |s| s.peak < ground + 0.01)?;
    t.down(G);
    t.to(AHEAD);
    t.up(AHEAD);
    t.until("an upward flick hops", |s| s.peak >= ground + 1.0)?;
    Ok(())
}

/// Dragged up, the stick walks the player ahead to the beacon; tapped there,
/// the contact lights it; flicked up, it hops.
fn greybox_walk_tap_flick(t: &mut Touch) -> Result<(), String> {
    let up = greybox_to_the_beacon(t)?;
    check(up.at[0] == 0.0, || {
        format!("a drag straight up walked across: {up:?}")
    })?;
    greybox_tap_lights(t)?;
    t.low();
    let ground = t.seen().at[1];
    t.down(G);
    t.to(AHEAD);
    t.up(AHEAD);
    t.until("an upward flick hops", |s| s.peak >= ground + 1.0)?;
    idle(t.until("the hop lands", |s| s.at[1] == ground)?)?;
    Ok(())
}

/// A further finger dragged across leaves the stick ahead; a key steers over
/// it; the stick at rest and then dragged right walks a player at rest right; a
/// cancel (`ACTION_CANCEL`) and a focus loss each end it, after which the
/// player brakes to rest and neither acts nor hops.
fn greybox_further_keys_and_ends(t: &mut Touch) -> Result<(), String> {
    let ground = t.seen().at[1];
    t.down(G);
    t.to(AHEAD);
    t.until("a drag up walks ahead", |s| s.at[2] <= -0.5)?;
    t.finger(1, Phase::Down, [10.0, 60.0], false);
    t.finger(1, Phase::Move, [90.0, 60.0], false);
    t.over(10, "a further finger leaves the stick ahead", |s| {
        s.held && s.at[0] == 0.0
    })?;
    t.finger(1, Phase::Up, [90.0, 60.0], false);
    t.key(KEY_D, Phase::Down);
    t.until("the right key steers over the stick", |s| {
        s.held && s.at[0] >= 0.5
    })?;
    t.key(KEY_D, Phase::Up);
    t.to(G);
    let rest = t.until("the stick at rest stops the player", |s| {
        s.held && s.speed == 0.0
    })?;
    // The stick pushed 48 points right of its anchor walks the player right.
    t.to([100.0, 96.0]);
    t.until("a drag right walks right", |s| s.at[0] >= rest.at[0] + 0.5)?;
    t.to(AHEAD);
    for (what, edge) in [("a cancel", None), ("a focus loss", Some(Lifecycle::Pause))] {
        let walking = t.until("the stick walks", |s| s.held && s.speed > 0.5)?;
        match edge {
            Some(edge) => t.edge(edge),
            None => assert!(t.run.main.input(Input::Cancel {
                at_ns: t.run.now().1
            })),
        }
        let ended = idle(t.until(&format!("{what} ends the stick"), |s| !s.held)?)?;
        t.edge(Lifecycle::Resume);
        t.edge(Lifecycle::WindowFocus(true));
        let rest = t.until("the player brakes to rest", |s| s.speed == 0.0)?;
        t.over(8, "an ended stick walks nothing", |s| {
            s.at == rest.at && !s.held
        })?;
        check(rest.lit == walking.lit && rest.peak < ground + 0.01, || {
            format!("{what} acted or hopped: {ended:?}, {rest:?}")
        })?;
        t.down(G);
        t.to(AHEAD);
    }
    t.up(AHEAD);
    idle(t.until("the lift ends the stick", |s| !s.held)?)?;
    Ok(())
}

/// The simulation tick at which a run that touch played and one it never
/// touched compare state hashes.
const NAMED: u64 = 150;

/// Turns until the world has hashed its state at [`NAMED`], and keeps it.
fn hashed(t: &mut Touch) -> Result<(), String> {
    check(t.seen().tick < NAMED, || {
        format!("the gesture ended after tick {NAMED}: {:?}", t.seen)
    })?;
    let (deadline, mut rests) = (Instant::now() + WATCHDOG, 0);
    while t.run.hash_at(NAMED).is_none() {
        if t.step(&mut rests, deadline, "the named tick")? {
            return Err(format!("the world rests before tick {NAMED}: {:?}", t.seen));
        }
    }
    t.hash = t.run.hash_at(NAMED);
    Ok(())
}

/// Drift's contact at the view's origin, where its receipt already reads,
/// dragged 10 points (within its dead zone) and lifted back at the origin.
fn drift_inert(t: &mut Touch) -> Result<(), String> {
    t.down([0.0; 2]);
    t.until("the contact goes down", |s| s.held)?;
    t.to([10.0, 0.0]);
    t.over(8, "a drag in the dead zone holds", |s| s.held)?;
    t.up([0.0; 2]);
    t.over(4, "the lift", |_| true)?;
    hashed(t)
}

/// Grey box's contact held past a tap's time within its dead zone, then lifted
/// where it went down: it neither steers, acts nor hops.
fn greybox_inert(t: &mut Touch) -> Result<(), String> {
    t.down(G);
    t.until("the contact goes down", |s| s.held)?;
    t.to(across(G, 5.0));
    t.over(TAP_TICKS + 4, "a contact in the dead zone holds", |s| {
        s.held
    })?;
    t.up(G);
    t.over(4, "the lift", |_| true)?;
    hashed(t)
}

/// The state hash at [`NAMED`] of a run that `touched` plays through `seed`
/// against that of a run touch never reached.
fn as_untouched(
    open: fn(Seed, Play) -> Option<Played>,
    seed: Seed,
    touched: Play,
) -> Option<Played> {
    let untouched = open(honest, hashed)?;
    let mut played = open(seed, touched)?;
    played.result =
        played
            .result
            .and(untouched.result)
            .and_then(|_| match (played.hash, untouched.hash) {
                (Some(a), Some(b)) if a == b => Ok(()),
                (a, b) => Err(format!(
                    "the state at tick {NAMED} is not the untouched state: {a:x?} against {b:x?}"
                )),
            });
    Some(played)
}

/// Drift that ticks while nothing changes, so its tick `NAMED` comes.
fn drift_ticking(seed: Seed, play: Play) -> Option<Played> {
    let _one = one_at_a_time();
    let touch = Touch::open(drift(), drift_seen, "{}", 714, DENSITY, seed, vec![NAMED])?;
    Some(touch.play(play))
}

/// Grey box with the right key held from its first batch: a player that walks
/// keeps the world ticking, so its tick `NAMED` comes.
fn greybox_named(seed: Seed, play: Play) -> Option<Played> {
    let _one = one_at_a_time();
    let named = vec![NAMED];
    let touch = Touch::open(greybox(), greybox_seen, "{}", HEIGHT, DENSITY, seed, named)?;
    touch.key(KEY_D, Phase::Down);
    Some(touch.play(play))
}

fn passes(played: Option<Played>) {
    if let Some(played) = played {
        played.result.unwrap();
    }
}

/// The seed changed a batch, and its run is refused for the reason `why`
/// begins, with the world showing `shows`.
fn refused(played: Option<Played>, why: &str, shows: &str) {
    if let Some(played) = played {
        assert!(played.seeded > 0, "the seed changed no batch");
        let refusal = played.result.expect_err("the seed is refused");
        println!("refused: {refusal}");
        assert!(
            refusal.starts_with(why) && refusal.contains(shows),
            "refused for another reason: {refusal}"
        );
    }
}

#[test]
fn a_drag_at_android_density_steers_drift_by_its_points() {
    passes(on_drift(honest, drift_drag));
}

#[test]
fn a_drag_at_density_three_steers_drift_by_its_points() {
    passes(on_drift_at(3.0, honest, drift_drag));
}

#[test]
fn seeded_density_applied_twice_is_refused() {
    let why = "the world's pointer is at [975, 1268], not [2560, 3328]";
    refused(
        on_drift(|i| samples(i, |s| s.density *= s.density), drift_drag),
        why,
        "",
    );
}

#[test]
fn seeded_density_omitted_is_refused() {
    let why = "the world's pointer is at [6720, 8736], not [2560, 3328]";
    refused(
        on_drift(|i| samples(i, |s| s.density = 1.0), drift_drag),
        why,
        "",
    );
}

#[test]
fn seeded_touch_that_never_reaches_drift_is_refused() {
    let why = "the contact goes down: not reached; the world rests";
    refused(on_drift(unreached, drift_drag), why, "held: false");
}

#[test]
fn a_further_finger_never_moves_drifts_contact() {
    passes(on_drift(honest, drift_further_finger));
}

#[test]
fn seeded_a_further_finger_that_takes_drifts_contact_is_refused() {
    let why = "a further finger leaves the drag: broken";
    refused(
        on_drift(hijack, drift_further_finger),
        why,
        "pointer: [2176, 1280]",
    );
}

#[test]
fn a_cancel_and_a_focus_loss_each_end_drifts_contact() {
    passes(on_drift(honest, drift_cancel_and_pause));
}

#[test]
fn seeded_a_dropped_cancel_leaves_drift_steering() {
    let why = "a cancel ends the contact: not reached in 240 fresh ticks";
    refused(
        on_drift(no_cancel, drift_cancel_and_pause),
        why,
        "held: true",
    );
}

#[test]
fn seeded_a_dropped_focus_loss_leaves_drift_steering() {
    let why = "a focus loss ends the contact: not reached";
    refused(
        on_drift(no_focus_loss, drift_cancel_and_pause),
        why,
        "held: true",
    );
}

#[test]
fn keys_steer_drift_over_a_drag() {
    passes(on_drift(honest, drift_keys_over_touch));
}

#[test]
fn a_drag_walks_grey_box_a_tap_lights_the_beacon_and_a_flick_hops() {
    passes(on_greybox(honest, greybox_walk_tap_flick));
}

#[test]
fn seeded_touch_that_never_reaches_grey_box_is_refused() {
    let why = "a drag up walks the player to the beacon: not reached";
    refused(
        on_greybox(unreached, greybox_walk_tap_flick),
        why,
        "held: false",
    );
}

#[test]
fn a_contact_out_and_back_in_one_tick_never_lights_grey_boxs_beacon() {
    passes(on_greybox(honest, greybox_out_and_back_in_one_tick));
}

#[test]
fn seeded_coalescing_to_the_last_move_lights_grey_boxs_beacon() {
    let why = "a drag out and back lights nothing: broken";
    refused(
        on_greybox(last_move_only, greybox_out_and_back_in_one_tick),
        why,
        "lit: 1",
    );
}

#[test]
fn a_contact_out_and_back_across_ticks_never_lights_grey_boxs_beacon() {
    passes(on_greybox(honest, greybox_out_and_back_across_ticks));
}

#[test]
fn seeded_dropped_moves_never_show_grey_box_a_contact_that_strayed() {
    refused(
        on_greybox(no_moves_across, greybox_out_and_back_across_ticks),
        "the move reaches the world: not reached",
        "strayed: false",
    );
}

#[test]
fn a_cancel_beside_grey_boxs_beacon_lights_nothing() {
    passes(on_greybox(honest, greybox_cancel_beside_the_beacon));
}

#[test]
fn seeded_a_cancel_taken_as_a_lift_lights_grey_boxs_beacon() {
    let why = "a cancel beside the beacon lights nothing: broken";
    refused(
        on_greybox(cancel_as_up, greybox_cancel_beside_the_beacon),
        why,
        "lit: 1",
    );
}

#[test]
fn a_cancelled_flick_never_hops_grey_boxs_player() {
    passes(on_greybox(honest, greybox_cancelled_flick));
}

#[test]
fn seeded_a_cancel_taken_as_a_lift_hops_grey_boxs_player() {
    let why = "a cancelled flick hops not: broken";
    refused(on_greybox(cancel_as_up, greybox_cancelled_flick), why, "");
}

#[test]
fn grey_box_keeps_its_stick_from_a_further_finger_and_ends_it_on_cancel_and_focus_loss() {
    passes(on_greybox(honest, greybox_further_keys_and_ends));
}

#[test]
fn seeded_a_further_finger_that_takes_grey_boxs_stick_is_refused() {
    let why = "a further finger leaves the stick ahead: broken";
    refused(
        on_greybox(hijack, greybox_further_keys_and_ends),
        why,
        "held: true",
    );
}

#[test]
fn seeded_a_dropped_cancel_leaves_grey_box_walking() {
    let why = "a cancel ends the stick: not reached in 240 fresh ticks";
    refused(
        on_greybox(no_cancel, greybox_further_keys_and_ends),
        why,
        "held: true",
    );
}

#[test]
fn seeded_a_dropped_focus_loss_leaves_grey_box_walking() {
    let why = "a focus loss ends the stick: not reached";
    refused(
        on_greybox(no_focus_loss, greybox_further_keys_and_ends),
        why,
        "held: true",
    );
}

#[test]
fn an_inert_drag_leaves_drifts_state_hash_as_untouched() {
    passes(as_untouched(drift_ticking, honest, drift_inert));
}

#[test]
fn an_inert_contact_leaves_grey_boxs_state_hash_as_untouched() {
    passes(as_untouched(greybox_named, honest, greybox_inert));
}

#[test]
fn seeded_a_dropped_lift_leaves_drifts_state_hash_touched() {
    let why = "the state at tick 150 is not the untouched state";
    refused(
        as_untouched(drift_ticking, no_release, drift_inert),
        why,
        "",
    );
}

#[test]
fn seeded_a_dropped_lift_leaves_grey_boxs_state_hash_touched() {
    let why = "the state at tick 150 is not the untouched state";
    refused(
        as_untouched(greybox_named, no_release, greybox_inert),
        why,
        "",
    );
}
