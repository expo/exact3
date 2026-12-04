//! Malformed capsules, each with the code that refuses it, made from a valid capsule of a
//! still game: read natively by `tests/malformed.rs` and as wasm by
//! `examples/replay_wasm.rs`, which agree.
use exact_game_core::data::{self, Hasher, Reader, Shape, Writer};
use exact_game_core::*;
use exact_game_replay::{Capsule, Recorder, Replay, MAX_CAPSULE_BYTES};

/// A game whose state is its arguments.
pub struct Still;
/// A game whose one resource holds as many bytes as its arguments say.
pub struct Heavy;
#[derive(Clone, Data)]
pub struct Ballast(#[data(owned)] Vec<u8>);
components! { resources: [Ballast] }
impl Game for Heavy {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(world: &mut World, len: &u32) {
        let mut out = vec![0u8; *len as usize];
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        for chunk in out.chunks_mut(8) {
            s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = s;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^= z >> 31;
            let bytes = z.to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
        world.insert_resource(Ballast(out));
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
}
impl Game for Still {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &u32) {}
    fn tick(_: &mut World, _: &Input, _: &u32) {}
}

/// A malformed capsule, in bytes or as text, and the code that refuses it.
pub struct Case {
    #[allow(dead_code)]
    pub name: &'static str,
    pub code: &'static str,
    pub bytes: Vec<u8>,
    pub text: bool,
}

const MAGIC: &[u8; 8] = b"EX3CAP04";

/// A capsule of one tick, which holds a press and a change of arguments.
pub fn valid() -> Capsule {
    let mut sim = Sim::new::<Still>(1, 9, Identity::default()).unwrap();
    let mut recorder = Recorder::start(&sim, 1).unwrap();
    let event = |kind| InputEvent {
        at: Tick(0),
        player: Player(0),
        kind,
    };
    sim.input(event(InputKind::Pressed("ring".into()))).unwrap();
    sim.input(event(InputKind::Arguments(data::encode(&5u32))))
        .unwrap();
    sim.step(1);
    recorder.observe(&sim).unwrap();
    recorder.finish().unwrap()
}

/// A capsule's parts before its end record: each tag, whether it is required, and its bytes.
fn parts(bytes: &[u8]) -> Vec<(u16, bool, Vec<u8>)> {
    let mut r = Reader::new(&bytes[MAGIC.len()..]);
    let mut out = vec![];
    while !r.is_empty() {
        let part = (
            r.u16().unwrap(),
            r.bool().unwrap(),
            r.bytes().unwrap().to_vec(),
        );
        if part.0 != 255 {
            out.push(part);
        }
    }
    out
}

/// Bytes of these parts, ended by the digest a writer gives them.
fn sealed(parts: &[(u16, bool, Vec<u8>)]) -> Vec<u8> {
    let mut w = Writer::new();
    w.raw(MAGIC);
    for (tag, required, bytes) in parts {
        w.u16(*tag);
        w.bool(*required);
        w.bytes(bytes);
    }
    let mut digest = Hasher::new();
    digest.bytes(w.as_bytes());
    w.u16(255);
    w.bool(true);
    w.bytes(&data::encode(&digest.finish()));
    w.into_bytes()
}

/// A frame's payload: its ordinal, a count of events, and these bytes after it.
fn frame(count: u32, events: &[u8]) -> Vec<u8> {
    let mut w = Writer::new();
    w.u64(0);
    w.u32(count);
    w.raw(events);
    w.into_bytes()
}

/// The valid capsule's text, its arguments' list made of values that hold nothing, and a
/// change of arguments that claims `count` of them.
fn nothing_held(capsule: &Capsule, count: &str) -> String {
    let text = capsule.to_text().unwrap_or_default();
    let lines = text.lines().map(|line| {
        if let Some(shapes) = line.strip_prefix("input-shapes ") {
            // The metadata's first byte says its variants carry fingerprints; its shape follows.
            let all = unhex(shapes);
            let (marker, bytes) = all.split_at(1);
            let mut r = Reader::new(bytes);
            let mut shape = Shape::decode(&mut r).unwrap();
            let names = &bytes[r.position()..];
            let Shape::Record(event) = &mut shape else {
                unreachable!("an input event is a record")
            };
            let Shape::Enum(kind) = &mut event.fields[2].shape else {
                unreachable!("an input kind is an enum")
            };
            // A change of arguments is the input kind's variant 4.
            let arguments = kind.variants.iter_mut().find(|v| v.tag == 4);
            let empty = Shape::Array(Box::new(Shape::U8), 0);
            if let Shape::Seq(item, _) = &mut arguments.unwrap().fields[0].shape {
                **item = empty;
            }
            let mut w = Writer::new();
            w.raw(marker);
            shape.encode(&mut w);
            w.raw(names);
            return format!("input-shapes {}", hex(w.as_bytes()));
        }
        match line.split_once(" args 0x") {
            Some((head, _)) => format!("{head} args {count}"),
            None => line.to_owned(),
        }
    });
    lines.collect::<Vec<_>>().join("\n") + "\n"
}

/// The code that refuses a text case: its own, or in a build without names (a delivery),
/// which reads no text, the code that says the text form needs them.
fn text_code(code: &'static str) -> &'static str {
    match data::shown("names") {
        "" => "E0938",
        _ => code,
    }
}

/// Each malformed capsule this check holds, with its code.
pub fn cases() -> Vec<Case> {
    let capsule = valid();
    let bytes = capsule.encode();
    let all = parts(&bytes);
    let head: Vec<_> = all.iter().take_while(|p| p.0 != 20).cloned().collect();
    let with = |extra: &[(u16, bool, Vec<u8>)]| sealed(&[head.clone(), extra.to_vec()].concat());
    let tick = |t: u64| (20, true, data::encode(&Tick(t)));
    let mut unknown_kind = data::encode(&InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Pressed(String::new()),
    });
    unknown_kind[9..13].copy_from_slice(&99u32.to_le_bytes());
    let case = |name, code, bytes| Case {
        name,
        code,
        bytes,
        text: false,
    };
    vec![
        case("truncated", "E0901", bytes[..bytes.len() - 1].to_vec()),
        case(
            "over the byte limit",
            "E0900",
            vec![0; MAX_CAPSULE_BYTES + 1],
        ),
        case(
            "a count larger than the bytes left",
            "E0929",
            with(&[tick(0), (256, true, frame(1 << 20, &[]))]),
        ),
        case(
            "a tick that goes backward",
            "E0917",
            with(&[tick(1), tick(0)]),
        ),
        case("an unknown part", "E0911", with(&[(600, true, vec![])])),
        case(
            "an unknown event kind",
            "E0901",
            with(&[tick(0), (256, true, frame(1, &unknown_kind))]),
        ),
        case(
            "a checkpoint that does not decode",
            "E0909",
            with(&[(30, false, vec![0xff])]),
        ),
        case(
            "a starting save whose allocator its generations do not cover",
            "E0971",
            with_save(&all, &uncovered(&capsule)),
        ),
        Case {
            name: "values that hold nothing, with a huge count",
            code: text_code("E0956"),
            bytes: nothing_held(&capsule, "4294967295").into_bytes(),
            text: true,
        },
        Case {
            name: "values that hold nothing, with a count over 32 bits",
            code: text_code("E0936"),
            bytes: nothing_held(&capsule, "4294967296").into_bytes(),
            text: true,
        },
    ]
}

/// The valid capsule's starting save with its allocator replaced: it declares every index
/// a `u32` can name as made, and gives a generation to the last but one alone.
fn uncovered(capsule: &Capsule) -> Vec<u8> {
    let save = capsule.encode();
    let save = parts(&save).into_iter().find(|p| p.0 == 12).unwrap().2;
    // The tick, the seed, the arguments and the empty allocator, as a save of `Still` at
    // its start writes them.
    let mut w = Writer::new();
    w.u64(0);
    w.u64(9);
    w.section(|w| w.u32(1));
    let head = w.as_bytes().len();
    w.section(|w| [0, 0, 0].into_iter().for_each(|n| w.u32(n)));
    let found = save
        .windows(w.as_bytes().len())
        .position(|s| s == w.as_bytes());
    let at = found.expect("a save of Still at its start") + head;
    let mut allocator = Writer::new();
    allocator.section(|w| {
        w.u32(u32::MAX);
        w.len(1);
        w.u32(u32::MAX - 1);
        w.u32(1);
        w.u32(0);
        w.len(0);
    });
    [&save[..at], allocator.as_bytes(), &save[at + 16..]].concat()
}

/// The capsule's parts with this starting save, sealed.
fn with_save(all: &[(u16, bool, Vec<u8>)], save: &[u8]) -> Vec<u8> {
    let swapped = all.iter().map(|p| match p.0 {
        12 => (12, true, save.to_vec()),
        _ => p.clone(),
    });
    sealed(&swapped.collect::<Vec<_>>())
}

/// The code that refuses a case's capsule, read and then opened; none where it is admitted.
pub fn outcome(case: &Case) -> Option<&'static str> {
    let read = match case.text {
        true => Capsule::from_text(std::str::from_utf8(&case.bytes).unwrap()),
        false => Capsule::decode(&case.bytes),
    };
    match read {
        Ok(capsule) => Replay::open::<Still>(&capsule, Identity::default())
            .err()
            .map(|e| e.code()),
        Err(e) => Some(e.code()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A fixture's bytes, from hexadecimal text.
pub fn unhex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    digits.chunks(2).map(byte).collect()
}

/// What carries a recording across the byte limit: a hash every tick, a frame of presses
/// every tick, or a saved checkpoint every tick.
#[derive(Clone, Copy, Debug)]
pub enum Growth {
    Boundaries,
    Frames,
    Saves,
}

/// A world of `Heavy` whose recording starts `room` bytes under the limit.
fn heavy(room: i64) -> Sim {
    let small = Sim::new::<Heavy>(0, 9, Identity::default()).unwrap();
    let base = Recorder::start(&small, 1)
        .unwrap()
        .finish()
        .unwrap()
        .encode()
        .len();
    let len = (MAX_CAPSULE_BYTES - base) as i64 - room;
    Sim::new::<Heavy>(len as u32, 9, Identity::default()).unwrap()
}

/// A recording of `Heavy` that starts 600 bytes under the limit, carried on by `growth`
/// until the recorder refuses a tick: the code that refused it and the last tick accepted.
/// The capsule finished there must encode under the limit, decode, read back from its text
/// where the build carries names, and replay to the hash recorded at that tick. `seed`
/// keeps every tick unmeasured.
pub fn across_limit(growth: Growth, seed: bool) -> Result<(&'static str, u64), String> {
    let mut sim = heavy(600);
    let every = if matches!(growth, Growth::Frames) {
        64
    } else {
        1
    };
    let mut recorder = Recorder::start(&sim, every).map_err(|e| e.to_string())?;
    if matches!(growth, Growth::Saves) {
        recorder.checkpoints_every(1);
    }
    #[cfg(debug_assertions)]
    if seed {
        recorder.seed_unaccounted();
    }
    let _ = seed;
    let mut accepted = (sim.tick(), sim.hash());
    let mut refused = "none";
    for t in 0..64 {
        if matches!(growth, Growth::Frames) {
            for action in ["up", "down", "left", "right"] {
                let press = InputKind::Pressed(action.into());
                sim.input(InputEvent {
                    at: Tick(t),
                    player: Player(0),
                    kind: press,
                })
                .unwrap();
            }
        }
        sim.step(1);
        match recorder.observe(&sim) {
            Ok(()) => accepted = (sim.tick(), sim.hash()),
            Err(e) => {
                refused = e.code();
                break;
            }
        }
    }
    let capsule = recorder
        .finish()
        .map_err(|e| format!("its finish refused with {:?}", Some(e.code())))?;
    let bytes = capsule.encode();
    if bytes.len() > MAX_CAPSULE_BYTES {
        let text = capsule.to_text().err().map(|e| e.code());
        return Err(format!(
            "{} bytes, its text refused with {text:?}",
            bytes.len()
        ));
    }
    if capsule.end_tick() != accepted.0 {
        return Err(format!(
            "{:?} kept, {:?} accepted",
            capsule.end_tick(),
            accepted.0
        ));
    }
    let read = Capsule::decode(&bytes).map_err(|e| e.to_string())?;
    if !data::shown("names").is_empty() {
        let text = read.to_text().map_err(|e| e.to_string())?;
        let again = Capsule::from_text(&text).map_err(|e| e.to_string())?;
        if again.encode() != bytes {
            return Err("the text form reads back to other bytes".into());
        }
    }
    let mut replay =
        Replay::open::<Heavy>(&read, Identity::default()).map_err(|e| e.to_string())?;
    replay.step_to(read.end_tick()).map_err(|e| e.to_string())?;
    match replay.sim().hash() == accepted.1 {
        true => Ok((refused, accepted.0 .0)),
        false => Err("the replay's hash differs".into()),
    }
}

/// The code that refuses a recording whose starting save alone is over the limit; none
/// where it starts.
pub fn over_limit_start() -> Option<&'static str> {
    Recorder::start(&heavy(-1), 1).err().map(|e| e.code())
}
