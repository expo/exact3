//! A held run: a script drives the world with no window and no clock, so two runs
//! of one script draw the same frames, and the picture is drawn offscreen.
use crate::world::{Display, Event, Held, Shown, Time, World, VIEW};
use crate::{Command, Options, Run, Seed};
use exact_game_core::Tick;
use exact_game_core::{data, Game, InputEvent, InputKind, Player, Pointer, PointerPhase as Phase};
use exact_game_input::PointerButton;
use exact_game_render_core::LookReport;
use exact_game_session::{GamepadAxis as Axis, GamepadButton as PadButton, Pad};
use exact_gpu_device::Frame;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// One step of a script: a device event, the game's arguments in the core's
/// encoding (which is how a paused game is resumed), or a draw at a phase.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Event(Event),
    Args(Vec<u8>),
    Draw(f32),
}

const GRAMMAR: &str = "write `<tick> key <Code> down|up`, `button <Name> down|up`, `pointer <x> <y> down|move|up|cancel`, `pad <index> joined <player>|left`, `pad <index> button <Name> down|up`, `pad <index> axis <Name> <value>`, `focus lost|gained`, `size <W>x<H> <scale>`, `args <hex>` or `draw <phase>`";

fn line(words: &[&str]) -> Option<Line> {
    let signed = |w: &str| w.parse::<f64>().ok().filter(|v| v.is_finite());
    let number = |w: &str| signed(w).filter(|v| *v >= 0.0);
    let down = |w: &str| ["up", "down"].iter().position(|d| *d == w).map(|i| i == 1);
    let names = ["down", "move", "up", "cancel"];
    let phase = |w| names.iter().position(|n| *n == w);
    let event = match *words {
        ["key", code, d] => Event::Key(code.into(), down(d)?),
        ["button", b, d] => Event::Button(PointerButton::parse(b)?, down(d)?),
        ["pointer", x, y, p] => {
            let phase = [Phase::Down, Phase::Move, Phase::Up, Phase::Cancel][phase(p)?];
            Event::Pointer([signed(x)?, signed(y)?], phase)
        }
        ["pad", index, ref pad @ ..] => Event::Pad(index.parse().ok()?, pad_event(pad)?),
        ["focus", "lost"] => Event::Focus(false),
        ["focus", "gained"] => Event::Focus(true),
        ["size", size, scale] => {
            let ((w, h), scale) = (size.split_once('x')?, number(scale)?);
            let pixels = |v: &str| number(v).map(|v| (v * scale).round() as u32);
            Event::Size([pixels(w)?, pixels(h)?], scale)
        }
        ["draw", phase] => return Some(Line::Draw(number(phase)? as f32)),
        ["args", hex] if hex.len() % 2 == 0 => {
            let byte = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
            let bytes: Option<Vec<u8>> = (0..hex.len()).step_by(2).map(byte).collect();
            return bytes.map(Line::Args);
        }
        _ => return None,
    };
    Some(Line::Event(event))
}

fn pad_event(words: &[&str]) -> Option<Pad> {
    let down = |w: &str| ["up", "down"].iter().position(|d| *d == w).map(|i| i == 1);
    Some(match *words {
        ["joined", player] => Pad::Joined(Player(player.parse().ok()?)),
        ["left"] => Pad::Left,
        ["button", name, d] => Pad::Button(PadButton::parse(name)?, down(d)?),
        ["axis", name, value] => Pad::Axis(Axis::parse(name)?, axis(value)?),
        _ => return None,
    })
}

fn axis(value: &str) -> Option<f32> {
    value.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// Reads a script: one step a line, `<tick> <step>`, in tick order; `#` starts a
/// comment. A position is in pixels of the view; a size is in points at a scale.
pub fn script(text: &str) -> Result<Vec<(u64, Line)>, String> {
    let mut out: Vec<(u64, Line)> = vec![];
    for (n, text) in text.lines().enumerate() {
        let code = text.split('#').next().unwrap_or("");
        let words: Vec<&str> = code.split_whitespace().collect();
        let Some((tick, words)) = words.split_first() else {
            continue;
        };
        let Some((tick, line)) = tick.parse().ok().zip(line(words)) else {
            let (n, text) = (n + 1, text.trim());
            return Err(format!("script line {n}: `{text}` refused; fix: {GRAMMAR}"));
        };
        if out.last().is_some_and(|(last, _)| *last > tick) {
            return Err(format!("script line {}: fix: order lines by tick", n + 1));
        }
        out.push((tick, line));
    }
    Ok(out)
}

/// Where an older bare save's resume data is: beside it, with `.devices` added
/// to its name. New path saves keep the save and resume data in one envelope.
/// Its first line, `resume <digest> <tick> <count>`, names the save it was written
/// with and how many lines follow; then one line each, `bindings <digest>` (of the
/// bindings it was held under, first), `key <Code>`,
/// `button <Name>`, `contact <x> <y> <width> <height>` (in sixty-fourths of a
/// point), and for each pad in the order it joined `pad <index> joined <player>`,
/// then `pad <index> button <Name>` and `pad <index> axis <Name> <value>` (its last
/// raw value), and `hosted <action>` for an action a control of the host's own
/// holds, so that a run that loads the save releases them as the run that
/// wrote it would have. An action's name is one word there: whitespace, control
/// characters and `%` are written `%XX` for each byte of their UTF-8, and the
/// empty name as no word. Resume data with no `pad` line holds no pad; `action`
/// and `axis` lines, which older data has, are read and ignored.
pub fn devices(save: &Path) -> PathBuf {
    let mut path = save.as_os_str().to_owned();
    path.push(".devices");
    path.into()
}

fn hosted_word(name: &str) -> String {
    let mut word = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_whitespace() || c.is_control() || c == '%' {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                word += &format!("%{byte:02X}");
            }
        } else {
            word.push(c);
        }
    }
    word
}

/// The name [`hosted_word`] wrote, or none where the word is not one it writes.
fn hosted_name(word: &str) -> Option<String> {
    let (mut name, mut rest) = (Vec::with_capacity(word.len()), word.as_bytes());
    while let [byte, after @ ..] = rest {
        if *byte == b'%' {
            let (digits, after) = after.split_at_checked(2)?;
            let value = |d: u8| char::from(d).to_digit(16);
            name.push((value(digits[0])? * 16 + value(digits[1])?) as u8);
            rest = after;
        } else {
            name.push(*byte);
            rest = after;
        }
    }
    String::from_utf8(name).ok()
}

fn resume_text(save: &[u8], tick: u64, held: &[Held], pads: bool) -> String {
    let held: Vec<&Held> = held.iter().filter(|h| pads || !is_pad(h)).collect();
    let mut text = format!("resume {:016x} {tick} {}\n", hash(save), held.len());
    for held in held {
        text += &match held {
            Held::Key(code) => format!("key {code}\n"),
            Held::Button(button) => format!("button {}\n", button.as_str()),
            Held::Contact(Pointer {
                position: [x, y],
                view_size: [w, h],
                ..
            }) => format!("contact {x} {y} {w} {h}\n"),
            Held::Pad(i, Player(p)) => format!("pad {i} joined {p}\n"),
            Held::PadButton(i, b) => format!("pad {i} button {}\n", b.as_str()),
            Held::PadAxis(i, a, v) => format!("pad {i} axis {} {v}\n", a.as_str()),
            Held::Bindings(digest) => format!("bindings {digest:016x}\n"),
            Held::Action(name) => format!("hosted {}\n", hosted_word(name)),
        };
    }
    text
}

const KEPT: &[u8; 9] = b"EXACT3KP\x02";

/// Encodes a kept world and committed settings in one envelope.
pub(crate) fn kept(save: &[u8], settings: &[u8], tick: u64, held: &[Held], pads: bool) -> Vec<u8> {
    let resume = resume_text(save, tick, held, pads);
    envelope(save, settings, &resume)
}

pub(crate) fn envelope(save: &[u8], settings: &[u8], resume: &str) -> Vec<u8> {
    let mut bytes =
        Vec::with_capacity(KEPT.len() + 16 + save.len() + settings.len() + resume.len());
    bytes.extend_from_slice(KEPT);
    bytes.extend_from_slice(&(save.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&(settings.len() as u64).to_le_bytes());
    bytes.extend_from_slice(save);
    bytes.extend_from_slice(settings);
    bytes.extend_from_slice(resume.as_bytes());
    bytes
}

pub(crate) fn kept_parts(bytes: &[u8]) -> Result<(&[u8], &[u8], &str), String> {
    let refused = || "the durable save is cut short; fix: keep the blob the host wrote".to_string();
    if !bytes.starts_with(KEPT) {
        return Err(
            "the durable save has another format; fix: keep the blob the host wrote".into(),
        );
    }
    let at = KEPT.len();
    let save_len = u64::from_le_bytes(
        bytes
            .get(at..at + 8)
            .ok_or_else(refused)?
            .try_into()
            .unwrap(),
    );
    let settings_len = u64::from_le_bytes(
        bytes
            .get(at + 8..at + 16)
            .ok_or_else(refused)?
            .try_into()
            .unwrap(),
    );
    let body = at.checked_add(16).ok_or_else(refused)?;
    let save_end = body
        .checked_add(usize::try_from(save_len).map_err(|_| refused())?)
        .ok_or_else(refused)?;
    let settings_end = save_end
        .checked_add(usize::try_from(settings_len).map_err(|_| refused())?)
        .ok_or_else(refused)?;
    let save = bytes.get(body..save_end).ok_or_else(refused)?;
    let settings = bytes.get(save_end..settings_end).ok_or_else(refused)?;
    let resume =
        std::str::from_utf8(bytes.get(settings_end..).ok_or_else(refused)?).map_err(|_| {
            "the durable save's resume data is not text; fix: keep the blob the host wrote"
                .to_string()
        })?;
    Ok((save, settings, resume))
}

/// What the save at `path`, of `bytes` at `tick`, says was held; refuses resume
/// data that is missing, empty, cut short, or another save's.
fn resume_data(path: &Path, bytes: &[u8], tick: u64, unchecked: bool) -> Result<Vec<Held>, String> {
    let at = devices(path);
    let label = format!("the resume data `{}`", at.display());
    let text =
        String::from_utf8_lossy(&read(&at).map_err(|why| format!("{label} {why}"))?).into_owned();
    parse_resume(&text, bytes, tick, unchecked, &label)
}

pub(crate) fn resume_kept(text: &str, bytes: &[u8], tick: u64) -> Result<Vec<Held>, String> {
    parse_resume(text, bytes, tick, false, "the durable save's resume data")
}

fn parse_resume(
    text: &str,
    bytes: &[u8],
    tick: u64,
    unchecked: bool,
    label: &str,
) -> Result<Vec<Held>, String> {
    let refuse =
        |why: String| format!("{label} {why}; fix: keep the resume data written with the save");
    let (mut lines, n) = (text.lines(), |w: &str| w.parse::<i64>().ok());
    let head: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
    let held = |words: &[&str]| match *words {
        ["key", code] => Some(Held::Key(code.into())),
        ["button", name] => PointerButton::parse(name).map(Held::Button),
        ["contact", x, y, w, h] => Some(Held::Contact(Pointer {
            position: [n(x)? as i32, n(y)? as i32],
            view_size: [n(w)? as u32, n(h)? as u32],
            view: VIEW.0,
            phase: Phase::Down,
            ray: None,
        })),
        ["pad", i, "joined", p] => Some(Held::Pad(i.parse().ok()?, Player(p.parse().ok()?))),
        ["pad", i, "button", b] => Some(Held::PadButton(i.parse().ok()?, PadButton::parse(b)?)),
        ["pad", i, "axis", a, v] => Some(Held::PadAxis(i.parse().ok()?, Axis::parse(a)?, axis(v)?)),
        ["bindings", digest] => Some(Held::Bindings(u64::from_str_radix(digest, 16).ok()?)),
        ["hosted"] => Some(Held::Action(String::new())),
        ["hosted", word] => hosted_name(word).map(Held::Action),
        _ => None,
    };
    let lines: Vec<&str> = lines.collect();
    let older = |text: &&&str| matches!(text.split_whitespace().next(), Some("action" | "axis"));
    let held: Vec<Held> = (lines.iter().filter(|text| !older(text)))
        .map(|text| held(&text.split_whitespace().collect::<Vec<_>>()).ok_or(text))
        .collect::<Result<_, _>>()
        .map_err(|text| refuse(format!("has `{text}`, which is not a control held")))?;
    let ours = format!("{:016x}", hash(bytes));
    let why = match head[..] {
        _ if unchecked => return Ok(held),
        [] => "is empty".into(),
        ["resume", _, at, _] if n(at) != Some(tick as i64) => {
            format!("is stale: it was written with a save at tick {at}, and this save is at tick {tick}")
        }
        ["resume", digest, _, _] if digest != ours => format!("is another save's: it was written with a save of digest {digest}, and this one's is {ours}"),
        ["resume", _, _, count] if n(count) == Some(lines.len() as i64) => return Ok(held),
        ["resume", _, _, count] => format!("lists {} controls held where its first line says {count}", lines.len()),
        _ => "does not begin `resume <digest> <tick> <count>`".into(),
    };
    Err(refuse(why))
}

fn is_pad(held: &Held) -> bool {
    matches!(
        held,
        Held::Pad(..) | Held::PadButton(..) | Held::PadAxis(..)
    )
}

fn hash(bytes: &[u8]) -> u64 {
    let mut hasher = data::Hasher::new();
    hasher.bytes(bytes);
    hasher.finish()
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}; fix: name a readable file", path.display()))
}

/// What a held run drew: each frame's tick, phase and digest; the last picture
/// and its report; the world's hash.
pub struct Drawn {
    pub frames: Vec<(u64, f32, u64)>,
    pub picture: Option<Vec<u8>>,
    pub report: LookReport,
    pub hash: u64,
    /// What a consumer wrote at the end: a sounding game's samples' digest.
    pub sound: Option<String>,
}

/// The digest of a frame as every host encodes it.
pub fn digest(frame: &Frame) -> u64 {
    hash(&exact_gpu_device::encode(frame))
}

/// A display that executes nothing: a run that asks for no picture needs no device.
impl Display for () {
    fn compiles_source(&self) -> bool {
        true
    }
    fn show(&mut self, _: Frame, _: bool) -> Result<Shown, String> {
        Ok(Shown::Done(None))
    }
    fn resize(&mut self, _: [u32; 2]) -> Result<(), String> {
        Ok(())
    }
    fn paced(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "no device".into()
    }
}

/// Runs `command.ticks` ticks from the start, or from the loaded save, through
/// the script, drawing at each `draw` and at phase 1 after the last tick. The
/// picture is drawn on the GPU when a screenshot or a report asks for it. A world
/// that stays paused is refused with how to resume it.
#[cfg(feature = "wgpu")]
pub fn run<G: Game>(options: &Options<G>, command: &Command) -> Result<(World, Drawn), String> {
    run_with::<crate::Wgpu, G>(options, command)
}

/// Runs as `run` does, drawing offscreen on executor `E`.
pub fn run_with<E: crate::Executor, G: Game>(
    options: &Options<G>,
    command: &Command,
) -> Result<(World, Drawn), String> {
    run_on_with::<E, G>(options, command, None, &mut Instant::now())
}

/// Runs as `run` does, presenting to a window's display when one is given.
/// The script supplies input. A close ends a pending draw. Otherwise the held
/// ticks wait up to ten seconds by `time` for the window to show the frame,
/// retrying when a replacement surface arrives. Its picture is of a frame shown.
#[cfg(feature = "wgpu")]
pub fn run_on<G: Game>(
    options: &Options<G>,
    command: &Command,
    window: Option<(Box<dyn Display>, &Receiver<Event>)>,
    time: &mut dyn Time,
) -> Result<(World, Drawn), String> {
    run_on_with::<crate::Wgpu, G>(options, command, window, time)
}

/// Runs as `run_on` does, drawing offscreen on executor `E` where no window is given.
pub fn run_on_with<E: crate::Executor, G: Game>(
    options: &Options<G>,
    command: &Command,
    window: Option<(Box<dyn Display>, &Receiver<Event>)>,
    time: &mut dyn Time,
) -> Result<(World, Drawn), String> {
    let offscreen = &mut |pixels| Ok(Box::new(E::offscreen(pixels)?) as Box<dyn Display>);
    run_on_by(options, command, window, time, offscreen)
}

/// Runs as `run_on` does, drawing where no window is given on the display
/// `offscreen` makes of a size in pixels.
pub(crate) fn run_on_by<G: Game>(
    options: &Options<G>,
    command: &Command,
    window: Option<(Box<dyn Display>, &Receiver<Event>)>,
    time: &mut dyn Time,
    offscreen: &mut dyn FnMut([u32; 2]) -> Result<Box<dyn Display>, String>,
) -> Result<(World, Drawn), String> {
    let (display, events) = window.unzip();
    let text = command.input.as_deref().map(read).transpose()?;
    let lines = script(&String::from_utf8_lossy(&text.unwrap_or_default()))?;
    let mut lines = lines.into_iter().peekable();
    let mut session = options.start.session(command.seed)?;
    let seeded = |seed| cfg!(debug_assertions) && command.seed == Some(seed);
    let restored = options
        .start
        .restore(&mut session, options.bindings.clone())?;
    if let Some(reason) = &restored.refusal {
        eprintln!("{reason}");
    }
    let held = match &command.load {
        Some(path) => {
            let stored = read(path)?;
            let (bytes, kept_resume) = match stored.starts_with(KEPT) {
                true => {
                    let (save, _, resume) = kept_parts(&stored)?;
                    (save, Some(resume))
                }
                false => (stored.as_slice(), None),
            };
            match options.start.supplies() && !seeded(Seed::LoadsBare) {
                true => session.load(&session.with_content(bytes))?,
                false => session.load(bytes)?,
            }
            let unchecked = seeded(Seed::ResumeUnchecked);
            let tick = session.next_tick().map_or(0, |t| t.0);
            match kept_resume {
                Some(resume) => parse_resume(
                    resume,
                    bytes,
                    tick,
                    unchecked,
                    "the path save's resume data",
                )?,
                None => resume_data(path, bytes, tick, unchecked)?,
            }
        }
        None => restored.held,
    };
    let (size, scale) = (
        command.size.unwrap_or(options.size),
        command.scale.unwrap_or(1.0),
    );
    session.attach(VIEW, size, scale)?;
    let display: Box<dyn Display> = match (
        display,
        command.screenshot.is_some() || command.report.is_some(),
    ) {
        (Some(display), _) => display,
        (None, true) => offscreen(session.pixels(size, scale)?)?,
        (None, false) => Box::new(()),
    };
    let mut world = World::new(session, restored.bindings, display)?
        .keeping(restored.store)
        .seeded(command.seed);
    world.shaders(options.start.bundle())?;
    world.frames = command.frames.as_ref().map(|_| vec![]);
    // A held run starts once every picture of `start` has arrived.
    world.arrive()?;
    world.resume(held)?;
    let consumes = options.start.consumes();
    if let Some(make) = consumes {
        let reader = world.reader();
        let consumer = world.session.read(|_| make(Run::Held, reader.clone()))?;
        world.consume(reader, consumer);
        world.serve()?;
    }
    let now = |world: &World| world.sim().tick().0;
    let (start, end) = (now(&world), now(&world) + command.ticks);
    if let Some((at, _)) = lines.next_if(|(at, _)| *at < start) {
        return Err(format!(
            "script tick {at} has run; fix: start the script at tick {start}"
        ));
    }
    let mut frames = vec![];
    let mut draw = |world: &mut World, phase: f32, read: bool| {
        let (mut frame, tick) = (None, now(world));
        let (deadline, skips) = (
            time.now() + Duration::from_secs(10),
            world.is(Seed::HeldSkipsReady),
        );
        while time.now() < deadline {
            if skips || world.display.ready()? {
                let shown = world.draw(phase, read, &mut |f| {
                    frame.get_or_insert(digest(f));
                })?;
                match shown {
                    Shown::Done(picture) => {
                        frames.push((tick, phase, frame.unwrap_or_default()));
                        return Ok(picture);
                    }
                    Shown::Again if events.is_some() => {}
                    // The device was rebuilt: `start` is written to it again first.
                    Shown::Lost(_) => {
                        world.arrive()?;
                        continue;
                    }
                    _ => break,
                }
            }
            let Some(events) = events else { break };
            // A surface made again wakes the wait; at most 5 ms between tries.
            if matches!(
                time.wait(events, Duration::from_millis(5)),
                Ok(Event::Close) | Err(RecvTimeoutError::Disconnected)
            ) {
                return Err("the window closed during a held run".into());
            }
        }
        Err("the frame was not shown in a held run (one cause is a locked screen, which no public interface reports); fix: run it again in the console session, unlocked".to_string())
    };
    loop {
        while let Some((at, line)) = lines.next_if(|(at, _)| *at == now(&world)) {
            match line {
                Line::Draw(phase) => drop(draw(&mut world, phase, false)?),
                Line::Event(event) => world.apply(event).and_then(|()| world.follow())?,
                Line::Args(bytes) => {
                    let (at, kind) = (Tick(at), InputKind::Arguments(bytes));
                    let event = InputEvent {
                        at,
                        player: Player(0),
                        kind,
                    };
                    world.session.input(event)?;
                }
            }
        }
        let at = now(&world);
        let next = lines.peek().map_or(end, |(at, _)| (*at).min(end));
        if at >= end {
            break;
        }
        // A consumer is served each tick, as a live loop serves it each turn.
        let step = if consumes.is_some() { 1 } else { next - at };
        world.session.advance(step)?;
        world.serve()?;
        if now(&world) == at && !world.is(Seed::PausedEndsQuietly) {
            let args = data::encode(options.start.args());
            let args: String = args.iter().map(|b| format!("{b:02x}")).collect();
            return Err(format!("the world is paused at tick {at}, so the {} ticks asked for cannot run; fix: resume it in the script with a line `{at} args <hex>` whose arguments clear the game's pause (the run started with `{args}`)", end - at));
        }
        if now(&world) == at {
            break;
        }
    }
    if let Some((at, _)) = lines.next() {
        return Err(format!(
            "script tick {at} is past the run's end at {end}; fix: raise --ticks"
        ));
    }
    let picture = draw(&mut world, 1.0, true)?;
    let (report, hash) = (world.session.report(VIEW, 1.0)?, world.session.hash()?);
    let sound = world.finish();
    let drawn = Drawn {
        frames,
        picture,
        report,
        hash,
        sound,
    };
    Ok((world, drawn))
}

/// The report as JSON: the tick, the hash, each frame's digest, the pixels of
/// each colour drawn, and each record's rectangle, colour and depth.
pub fn json(drawn: &Drawn) -> String {
    let mut counts = BTreeMap::new();
    for p in drawn.picture.iter().flat_map(|p| p.chunks_exact(4)) {
        *counts.entry([p[0], p[1], p[2], p[3]]).or_insert(0u64) += 1;
    }
    let join = |items: Vec<String>| items.join(",");
    let frames = drawn.frames.iter().map(|(tick, phase, digest)| {
        format!("{{\"tick\":{tick},\"phase\":{phase},\"digest\":\"{digest:016x}\"}}")
    });
    let colour = |(rgba, n)| format!("{{\"rgba\":{rgba:?},\"drawn\":{n}}}");
    let colours = counts.iter().map(colour);
    let records = drawn.report.seen.iter().map(|s| {
        let (rect, rgba, depth) = (s.placed.rect, s.placed.tint, s.placed.depth);
        format!("{{\"rect\":{rect:?},\"rgba\":{rgba:?},\"depth\":{depth}}}")
    });
    let (tick, hash, pixels) = (drawn.report.tick.0, drawn.hash, drawn.report.pixels);
    let head = format!("\"tick\":{tick},\"hash\":\"{hash:016x}\",\"pixels\":{pixels:?}");
    let (frames, colours) = (join(frames.collect()), join(colours.collect()));
    let records = join(records.collect());
    format!("{{{head},\"frames\":[{frames}],\"colours\":[{colours}],\"records\":[{records}]}}")
}

/// An RGBA picture as a PNG of stored (uncompressed) blocks, rows top first.
pub fn png(pixels: &[u8], [width, height]: [u32; 2], flipped: bool) -> Vec<u8> {
    let (row, rows) = (width as usize * 4, height as usize);
    let mut raw = Vec::with_capacity((row + 1) * rows);
    for y in 0..rows {
        let y = [y, rows - 1 - y][usize::from(flipped)];
        raw.push(0);
        raw.extend_from_slice(&pixels[y * row..(y + 1) * row]);
    }
    let (mut z, blocks) = (vec![0x78, 0x01], raw.chunks(65_535).collect::<Vec<_>>());
    for (i, block) in blocks.iter().enumerate() {
        let len = block.len() as u16;
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend([len.to_le_bytes(), (!len).to_le_bytes()].concat());
        z.extend_from_slice(block);
    }
    let adler = raw.iter().fold((1u32, 0u32), |(a, b), v| {
        let a = (a + *v as u32) % 65_521;
        (a, (b + a) % 65_521)
    });
    z.extend(((adler.1 << 16) | adler.0).to_be_bytes());
    let header = [
        &width.to_be_bytes()[..],
        &height.to_be_bytes(),
        &[8, 6, 0, 0, 0],
    ]
    .concat();
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", header), (b"IDAT", z), (b"IEND", vec![])] {
        let body = [kind.as_slice(), &data].concat();
        let bit = |c: u32, _| (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg());
        let crc = body
            .iter()
            .fold(!0u32, |c, v| (0..8).fold(c ^ *v as u32, bit));
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(body);
        out.extend((!crc).to_be_bytes());
    }
    out
}

/// Writes what a held command asks for; returns what goes to standard output.
pub fn write(command: &Command, world: &mut World, drawn: &Drawn) -> Result<String, String> {
    write_with(
        command,
        world,
        drawn,
        &mut crate::durable::Writer::default(),
    )
}

fn write_with(
    command: &Command,
    world: &mut World,
    drawn: &Drawn,
    writer: &mut crate::durable::Writer,
) -> Result<String, String> {
    let write = |path: &Path, bytes: &[u8]| {
        std::fs::write(path, bytes)
            .map_err(|e| format!("{}: {e}; fix: name a writable path", path.display()))
    };
    if let (Some(path), Some(picture)) = (&command.screenshot, &drawn.picture) {
        let flipped = world.is(Seed::ScreenshotFlipped);
        write(path, &png(picture, drawn.report.pixels, flipped))?;
    }
    if let Some(path) = &command.report {
        write(path, json(drawn).as_bytes())?;
    }
    if let (Some(path), Some(frames)) = (&command.frames, &world.frames) {
        write(path, frames)?;
    }
    if let Some(path) = &command.save {
        let (save, tick) = (world.session.save()?, world.sim().tick().0);
        let resume = resume_text(&save, tick, world.held(), !world.is(Seed::PadsNotWritten));
        writer
            .replace(path, &envelope(&save, &[], &resume), |_| {})
            .map_err(|error| format!("{}: {error}; fix: name a writable path", path.display()))?;
    }
    world.persist()?;
    Ok(match (command.hash, &drawn.sound) {
        (true, Some(sound)) => format!("{:016x}\n{sound}\n", drawn.hash),
        (true, None) => format!("{:016x}\n", drawn.hash),
        (false, _) => String::new(),
    })
}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub fn write_seeded(
    command: &Command,
    world: &mut World,
    drawn: &Drawn,
    seed: Option<crate::DirectorySeed>,
    stop: Option<exact_game_durable::Step>,
) -> Result<String, String> {
    write_with(
        command,
        world,
        drawn,
        &mut crate::durable::Writer::seeded(seed, stop),
    )
}

#[cfg(test)]
mod kept_tests {
    use super::{kept_parts, resume_kept, resume_text, Held, KEPT};

    #[test]
    fn a_hosted_actions_name_reads_back_whatever_it_holds() {
        let names = [
            "right",
            "open inventory",
            "",
            "two\nlines",
            "tab\there",
            "50%",
            "%20",
            "caf\u{e9}\u{a0}au lait",
            "line\u{2028}separator",
            " led and trailed ",
        ];
        let held: Vec<Held> = names.iter().map(|n| Held::Action((*n).into())).collect();
        let text = resume_text(b"save", 7, &held, true);
        assert_eq!(text.lines().count(), 1 + names.len());
        assert_eq!(resume_kept(&text, b"save", 7).unwrap(), held);
        assert_eq!(text.lines().nth(1), Some("hosted right"));
        assert_eq!(text.lines().nth(2), Some("hosted open%20inventory"));
    }

    #[test]
    fn a_hosted_word_this_host_does_not_write_is_refused() {
        let head = resume_text(b"save", 7, &[Held::Action("x".into())], true);
        let head = head.lines().next().unwrap();
        for line in [
            "hosted open inventory",
            "hosted %",
            "hosted %4",
            "hosted %zz",
            "hosted %+1",
            "hosted %FF",
        ] {
            let refusal = resume_kept(&format!("{head}\n{line}\n"), b"save", 7).unwrap_err();
            assert!(
                refusal.contains("which is not a control held"),
                "{line}: {refusal}"
            );
        }
    }

    #[test]
    fn an_envelope_length_that_overflows_is_malformed() {
        let mut bytes = KEPT.to_vec();
        bytes.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(kept_parts(&bytes)
            .unwrap_err()
            .contains("durable save is cut short"));
    }
}
