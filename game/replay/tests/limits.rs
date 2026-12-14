//! What a replay keeps, and what it walks, however long its capsule runs.
use super::acceptance::Quiet;
use super::*;
use exact_game_core::data::{self, Data, Shape};
use exact_game_core::{
    Identity, Inbound, InputEvent, InputKind, Player, Pointer, PointerPhase, Sim, Tick,
};

/// A quiet capsule of `ticks` ticks, hashed every `every` ticks, with a saved checkpoint
/// every `saves` ticks (none at zero).
fn long(ticks: u64, every: u64, saves: u64) -> Capsule {
    let mut sim = Sim::new::<Quiet>(1, 9, Identity::default()).unwrap();
    let mut recorder = Recorder::start(&sim, every).unwrap();
    recorder.checkpoints_every(saves);
    for _ in 0..ticks {
        sim.step(1);
        recorder.observe(&sim).unwrap();
    }
    recorder.finish().unwrap()
}

/// Stated before the run: a backward seek plays fewer ticks than the larger of the first
/// spacing (the first multiple of the hash interval at or above 64 ticks) and a
/// thirty-second of the ticks played, and no two kept checkpoints are further apart.
fn seek_bound(every: u64, ticks: u64) -> u64 {
    (64u64.div_ceil(every) * every).max(ticks / 32)
}

/// Plays a capsule to its end, seeks back to eight points across it, latest first (a tick
/// past a saved checkpoint where the capsule holds some, so a seek loads it), and plays to
/// its end again: the checkpoints then kept, and the ticks a backward seek to one tick
/// before the last of them plays.
fn played(capsule: &Capsule, faults: [Fault; 2]) -> (Vec<Tick>, u64) {
    let options = crate::replay::OpenOptions {
        fault: faults[0],
        ..Default::default()
    };
    let mut replay = Replay::open_options::<Quiet>(capsule, Identity::default(), options).unwrap();
    replay.fault = faults[0];
    let end = capsule.end_tick();
    replay.seek(end).unwrap();
    replay.fault = faults[1];
    let saved = &capsule.checkpoints;
    let targets: Vec<u64> = match saved.len() {
        0 => (1..8).rev().map(|k| end.0 * k / 8 + 5).collect(),
        n => saved
            .iter()
            .rev()
            .step_by(n.div_ceil(8))
            .map(|(t, _)| t.0 + 1)
            .collect(),
    };
    for target in targets.into_iter().filter(|t| *t < end.0) {
        replay.seek(Tick(target)).unwrap();
    }
    replay.seek(end).unwrap();
    let kept = replay.kept_checkpoints();
    let before = replay.ticks_stepped;
    let last = *kept.iter().rev().find(|t| **t < end).unwrap();
    replay.seek(Tick(last.0 - 1)).unwrap();
    (kept, replay.ticks_stepped - before)
}

/// Stated before the run: playback keeps at most `CHECKPOINT_CAP` checkpoints, the start's
/// first and the rest on one spacing, none further apart than the seek bound, and a
/// backward seek plays fewer ticks than it.
fn bounded(ticks: u64, every: u64, saves: u64, faults: [Fault; 2]) -> Result<(), String> {
    let (kept, stepped) = played(&long(ticks, every, saves), faults);
    let spacing = kept.get(1).map_or(1, |t| t.0);
    let gap = kept.windows(2).map(|p| p[1].0 - p[0].0).max().unwrap_or(0);
    let bound = seek_bound(every, ticks);
    let on = kept.iter().all(|t| t.0.is_multiple_of(spacing));
    match kept.len() <= CHECKPOINT_CAP && kept[0] == Tick(0) && on && gap <= bound && stepped < bound {
        true => Ok(()),
        false => Err(format!(
            "{} kept, on one spacing {on}, largest gap {gap}, a seek played {stepped}, bound {bound}",
            kept.len()
        )),
    }
}

/// The hash intervals and saved checkpoints the seek bound is read at: each interval with
/// none, and with a save every 37 intervals, which no spacing divides.
const CADENCES: [(u64, u64); 6] = [
    (1, 0),
    (63, 0),
    (64, 0),
    (1, 37),
    (63, 37 * 63),
    (64, 37 * 64),
];

#[test]
fn a_long_seek_forward_keeps_a_bounded_number_of_checkpoints() {
    let mut refused = vec![];
    for ticks in [16_384, 131_072] {
        for (every, saves) in CADENCES {
            if let Err(e) = bounded(ticks, every, saves, [Fault::None; 2]) {
                refused.push(format!("{ticks} ticks, every {every}, saves {saves}: {e}"));
            }
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_playback_that_keeps_every_checkpoint_is_refused() {
    for ticks in [16_384, 131_072] {
        let seed = [Fault::KeepReplayCheckpoints; 2];
        assert!(bounded(ticks, 64, 0, seed).is_err(), "{ticks} ticks");
    }
}

/// The seeds: a spacing that starts at 64 ticks whatever the hash interval, which a
/// 63-tick interval meets only every 4,032 ticks: over the bound of 512 at 16,384 ticks,
/// and under the bound of 4,096 at 131,072, where any interval of at most 64 ticks meets
/// 64 within it; and saved checkpoints kept off the spacing, at both sizes.
#[cfg(debug_assertions)]
#[test]
fn seeded_spacing_off_the_hash_interval_is_refused() {
    let seed = [Fault::UnalignedSpacing; 2];
    assert!(bounded(16_384, 63, 0, seed).is_err());
    assert!(bounded(131_072, 63, 0, seed).is_ok());
    for ticks in [16_384, 131_072] {
        let seed = [Fault::None, Fault::SavedOffSpacing];
        assert!(bounded(ticks, 63, 37 * 63, seed).is_err(), "{ticks} ticks");
    }
}

/// One event of each variant the input declares, by player 3.
fn every_kind() -> Vec<InputEvent> {
    let pointer = Pointer {
        position: [1, 2],
        view_size: [64, 64],
        view: 0,
        phase: PointerPhase::Down,
        ray: None,
    };
    let message = Inbound {
        topic: "bell".into(),
        payload: vec![1],
    };
    [
        InputKind::Pressed("ring".into()),
        InputKind::Released("ring".into()),
        InputKind::Axis("move".into(), [0.5, 0.0]),
        InputKind::Pointer(pointer),
        #[cfg(exact_game_two_contacts)]
        InputKind::Contact(exact_game_core::ContactSlot::Second, pointer),
        InputKind::Arguments(vec![1, 0, 0, 0]),
        InputKind::Message(message),
        InputKind::Content {
            resource: 7,
            digest: 9,
        },
    ]
    .into_iter()
    .map(|kind| InputEvent {
        at: Tick(4),
        player: Player(3),
        kind,
    })
    .collect()
}

/// Stated before the run: `category` puts each event where its variant's declared name
/// does, and the events cover every variant the input declares.
fn classifies(category: fn(&InputEvent) -> u16) -> bool {
    let Shape::Enum(declared) = InputKind::shape() else {
        return false;
    };
    let events = every_kind();
    let tag = |e: &InputEvent| data::Reader::new(&data::encode(&e.kind)).u32().unwrap();
    declared
        .variants
        .iter()
        .all(|v| events.iter().any(|e| tag(e) == v.tag))
        && events
            .iter()
            .all(|e| category(e) == crate::events::declared_category(e))
}

#[test]
fn a_frame_kind_is_a_direct_match_that_agrees_with_the_declared_names() {
    assert!(classifies(crate::events::category));
}

#[test]
fn seeded_category_that_puts_a_message_in_a_players_frame_is_refused() {
    fn seeded(e: &InputEvent) -> u16 {
        match e.kind {
            InputKind::Arguments(_) => 21,
            _ => 256 + u16::from(e.player.0),
        }
    }
    assert!(!classifies(seeded));
}

/// A quiet capsule with a press in each of `ticks` ticks.
fn pressed(ticks: u64) -> Capsule {
    let mut sim = Sim::new::<Quiet>(1, 9, Identity::default()).unwrap();
    let mut recorder = Recorder::start(&sim, 1).unwrap();
    for t in 0..ticks {
        let kind = InputKind::Pressed(if t % 2 == 0 { "up" } else { "down" }.into());
        sim.input(super::acceptance::event(t, 0, kind)).unwrap();
        sim.step(1);
        recorder.observe(&sim).unwrap();
    }
    recorder.finish().unwrap()
}

/// The checkpoints opening a replay of a capsule with a frame in each of `ticks` ticks opens.
fn opens(ticks: u64, fault: Fault) -> u64 {
    let capsule = pressed(ticks);
    let opens = std::rc::Rc::new(std::cell::Cell::new(0));
    let options = crate::replay::OpenOptions {
        fault,
        opens: Some(opens.clone()),
        ..Default::default()
    };
    Replay::open_options::<Quiet>(&capsule, Identity::default(), options).unwrap();
    opens.get()
}

/// Stated before the run: opening a replay of 64 and of 512 records with frames opens one
/// checkpoint to admit their events.
#[test]
fn opening_a_replay_opens_one_checkpoint_however_many_records() {
    for ticks in [64, 512] {
        assert_eq!(opens(ticks, Fault::None), 1, "{ticks} records");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_opening_that_opens_a_checkpoint_a_record_is_refused() {
    for ticks in [64, 512] {
        assert_ne!(opens(ticks, Fault::OpenPerRecord), 1, "{ticks} records");
    }
}

/// The reader's frames are the derived decode's, and the fewest bytes it holds an event to
/// are the fewest any declared kind encodes to.
#[test]
fn frames_read_as_the_derived_decode_and_the_least_event_is_declared() {
    let capsule = pressed(3);
    for part in capsule.parts().into_iter().filter(|p| p.tag >= 256) {
        let derived = data::decode::<crate::capsule::FrameData>(&part.bytes).unwrap();
        let read = crate::codec::frame_data(&part.bytes, &Default::default()).unwrap();
        assert_eq!((read.0, read.1), (derived.0, derived.1));
    }
    let least = every_kind()
        .into_iter()
        .map(|mut e| {
            match &mut e.kind {
                InputKind::Pressed(s) | InputKind::Released(s) | InputKind::Axis(s, _) => s.clear(),
                InputKind::Arguments(bytes) => bytes.clear(),
                InputKind::Message(m) => {
                    m.topic.clear();
                    m.payload.clear()
                }
                _ => {}
            }
            data::encode(&e).len()
        })
        .min();
    assert_eq!(least, Some(crate::codec::LEAST_EVENT));
}

/// The kept capsule decodes to the value its game records and, written again from that value,
/// to the same bytes; its last boundary's hash is the one the wasm example replays to.
#[test]
fn the_kept_capsule_writes_its_own_bytes_again() {
    let text = include_str!("fixtures/legacy-input.capsule.hex");
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    let bytes: Vec<u8> = digits.chunks(2).map(byte).collect();
    let mut capsule = Capsule::decode(&bytes).unwrap();
    capsule.original = None;
    assert_eq!(capsule.encode(), bytes);
    assert_eq!(
        Capsule::decode(&capsule.encode()).unwrap().records,
        capsule.records
    );
    assert_eq!(
        capsule.records.last().unwrap().hash,
        Some(0x14cc_939f_fda6_8c5c)
    );
}
