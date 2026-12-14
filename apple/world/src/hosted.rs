//! Hosted world adapter over `exact-game-host::World` (LLP 1187.000 A4, A5, A6, A7, A14).
//!
//! Bridges any [`exact_game_core::Game`] + [`WorldSurface`] onto `exact-game-host`'s
//! bounded `InputQueue`, timestamp-to-tick `place`, live GPU render pass encoding,
//! coalesced `exactSurface` JSON records, projected anchors, and synchronized haptics.
#![forbid(unsafe_code)]

use crate::{
    AnchorSlot, HapticQueue, Sides, WorldAnchor, WorldSurface, MAX_ANCHORS, MAX_PENDING_HAPTICS,
    MAX_RECORD_BYTES,
};
use exact_game_core::{
    data, Game, Identity, Inbound, InputEvent, InputKind, Player, Pointer, PointerPhase, Sim,
};
use exact_game_host::{
    Event, Failed, Format, Frame, FrameAnswer, FrameClock, Handle, HostTime, Input, InputQueue,
    Level, Made, Message, Next, Origin, RecordAnswer, Refusal, RegisterBundle, Texture, ViewFacts,
    WallTime, World,
};
use exact_gpu_device::{
    ColorAttachment, ColorLoad, Command, Kind, PassDesc, Presentation, Reply, ReplyBody,
    SampleCount, Scalar, Size, Store, TextureDesc, TextureUsage, TextureView,
};
use std::num::NonZeroU32;
use std::sync::Arc;

const DEFAULT_RATE_HZ: u32 = 60;
/// Ticks one frame runs at most; time beyond them is not replayed.
const MAX_TICKS_PER_FRAME: u64 = 4;

/// The envelope's mark and version (A14). A save of another version is set aside.
const ENVELOPE_MAGIC: &[u8; 4] = b"EXAW";
const ENVELOPE_VERSION: u8 = 1;

/// Device-originated events routed through `exact-game-mount::Handle` into [`HostedWorld`].
#[derive(Clone, Debug, PartialEq)]
pub enum AppleDeviceEvent {
    Pointer {
        phase: PointerPhase,
        at: [f64; 2],
    },
    #[cfg(exact_game_two_contacts)]
    Contact {
        slot: exact_game_core::ContactSlot,
        phase: PointerPhase,
        at: [f64; 2],
    },
    Action {
        name: String,
        down: bool,
    },
    PadLeft {
        pad: u32,
    },
    PadButton {
        pad: u32,
        button: u8,
        down: bool,
    },
    PadAxis {
        pad: u32,
        axis: u8,
        value: f32,
    },
    Step(u64),
}

/// Adapts an [`exact_game_core::Game`] and [`WorldSurface`] to [`exact_game_host::World`].
pub struct HostedWorld<S: WorldSurface> {
    sim: Sim,
    surface: S,
    queue: InputQueue<AppleDeviceEvent>,
    format: Format,
    generation: u32,
    pixels: [u32; 2],
    view_points: [f64; 2],
    tex: Option<(Handle<Texture>, Handle<TextureView>)>,
    tex_seq: u32,
    needs_texture: bool,
    /// The surface's last valid record, before the origin is added.
    last_record: Option<String>,
    published_origin: Origin,
    pending_record: Option<String>,
    record_seq: u64,
    last_anchors: Vec<WorldAnchor>,
    anchors_slot: AnchorSlot,
    haptics_queue: HapticQueue,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The game's registered tick rate.
    sim_hz: NonZeroU32,
    /// When the latest tick ran, on the display's clock; none after an absence.
    last_tick: Option<HostTime>,
    max_hz: NonZeroU32,
    active: bool,
    visible: bool,
    focused: bool,
    initial_done: bool,
    dirty: bool,
    pending_steps: u64,
    /// The least privileged origin posted since the world's start (A6).
    origin: Origin,
    /// Where an open absence began (A12), kept in a save.
    absent_since: Option<WallTime>,
    /// Absence that ended and is not yet told to the game, in nanoseconds:
    /// told once, on the next tick, which it makes due. Kept in a save.
    away: u64,
    /// Keys pressed into the simulation and not released, by name.
    held: Vec<String>,
    /// Where a contact the simulation holds last was, in view points.
    contact: Option<[f64; 2]>,
    #[cfg(test)]
    seed: tests::Seed,
}

/// A save's parts, read back from its envelope.
struct Envelope {
    sim: Sim,
    queue: InputQueue<AppleDeviceEvent>,
    absent_since: Option<WallTime>,
    away: u64,
    origin: Origin,
}

fn origin_byte(origin: Origin) -> u8 {
    match origin {
        Origin::Device => 0,
        Origin::Wake => 1,
        Origin::Tool => 2,
        Origin::App => 3,
    }
}

fn take_section<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, after) = rest.split_first_chunk::<4>()?;
    let length = u32::from_le_bytes(*length) as usize;
    if after.len() < length {
        return None;
    }
    let (section, after) = after.split_at(length);
    *rest = after;
    Some(section)
}

impl Envelope {
    /// The mark, the version, the simulation's save and the waiting input as
    /// length-prefixed sections, the open absence's wall mark (zero for none),
    /// the absence not yet told, and the kept origin.
    fn write(
        sim: &[u8],
        queue: &[u8],
        absent_since: Option<WallTime>,
        away: u64,
        origin: Origin,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(ENVELOPE_MAGIC.len() + 26 + sim.len() + queue.len());
        out.extend_from_slice(ENVELOPE_MAGIC);
        out.push(ENVELOPE_VERSION);
        for section in [sim, queue] {
            out.extend_from_slice(&(section.len() as u32).to_le_bytes());
            out.extend_from_slice(section);
        }
        out.extend_from_slice(&absent_since.map_or(0, |at| at.0).to_le_bytes());
        out.extend_from_slice(&away.to_le_bytes());
        out.push(origin_byte(origin));
        out
    }

    /// Reads an envelope this build wrote for a game of `identity`, or one the
    /// game's registration lists as continued into it; any other is refused
    /// before its simulation loads.
    fn read<G: Game>(
        bytes: &[u8],
        identity: Identity,
        any_identity: bool,
    ) -> Result<Self, Refusal> {
        let refuse = |what: String| {
            Refusal(format!(
                "world envelope {what}; it is set aside, start fresh"
            ))
        };
        let damaged = || refuse("is damaged".into());
        let rest = bytes
            .strip_prefix(ENVELOPE_MAGIC)
            .ok_or_else(|| refuse("is not this host's".into()))?;
        let (&version, mut rest) = rest.split_first().ok_or_else(damaged)?;
        if version != ENVELOPE_VERSION {
            return Err(refuse(format!(
                "has version {version}; this build reads {ENVELOPE_VERSION}"
            )));
        }
        let sim = take_section(&mut rest).ok_or_else(damaged)?;
        let queue = take_section(&mut rest).ok_or_else(damaged)?;
        let (mark, rest) = rest.split_first_chunk::<8>().ok_or_else(damaged)?;
        let (away, rest) = rest.split_first_chunk::<8>().ok_or_else(damaged)?;
        let origin = match rest {
            [0] => Origin::Device,
            [1] => Origin::Wake,
            [2] => Origin::Tool,
            [3] => Origin::App,
            _ => return Err(damaged()),
        };
        let mark = u64::from_le_bytes(*mark);
        let saved = Sim::identity_of(sim)
            .map_err(|why| refuse(format!("holds a save this game cannot read ({why:?})")))?;
        if !any_identity && !G::registration().accepts_identity(saved, identity) {
            return Err(refuse(format!(
                "holds a save of logic {:#x} and content {:#x}, which this build ({:#x}, {:#x}) does not continue",
                saved.logic, saved.content, identity.logic, identity.content
            )));
        }
        Ok(Self {
            sim: Sim::load::<G>(sim)
                .map_err(|why| refuse(format!("holds a save this game refuses ({why:?})")))?,
            queue: InputQueue::restore(queue)?,
            absent_since: (mark != 0).then_some(WallTime(mark)),
            away: u64::from_le_bytes(*away),
            origin,
        })
    }
}

fn rate_of<G: Game>() -> Result<NonZeroU32, Refusal> {
    NonZeroU32::new(G::registration().tick_rate())
        .ok_or_else(|| Refusal("register a nonzero tick rate for the world".into()))
}

/// The record with the kept origin as its first member, when it is below the app's.
fn with_origin(record: &str, origin: Origin) -> String {
    let word = match origin {
        Origin::Device => "device",
        Origin::Wake => "wake",
        Origin::Tool => "tool",
        Origin::App => return record.to_string(),
    };
    // The record was checked to be one object: its first character opens it.
    let members = record.trim_start()[1..].trim_start();
    if members.starts_with('}') {
        format!("{{\"_origin\":\"{word}\"}}")
    } else {
        format!("{{\"_origin\":\"{word}\",{members}")
    }
}

impl<S: WorldSurface> HostedWorld<S> {
    /// A fresh world.
    pub fn new<G>(
        args: G::Args,
        seed: u64,
        identity: Identity,
        surface: S,
        anchors_slot: AnchorSlot,
        haptics_queue: HapticQueue,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, Refusal>
    where
        G: Game,
    {
        let sim = Sim::new::<G>(args, seed, identity)
            .map_err(|err| Refusal(format!("world boot refused: {err:?}")))?;
        let sides = Sides {
            status: Arc::default(),
            anchors: anchors_slot,
            haptics: haptics_queue,
            audio: Arc::default(),
            wake,
            fault_sink: None,
            shaders: None,
            assets: None,
            capabilities: exact_gpu_device::Capabilities::default(),
            #[cfg(test)]
            seed: tests::Seed::None,
        };
        Ok(Self::assemble(
            sim,
            InputQueue::default(),
            Origin::App,
            None,
            rate_of::<G>()?,
            surface,
            sides,
        ))
    }

    /// The world a mount constructs at wall time `at`: restored from `kept`
    /// when it holds one of this host's envelopes for this game, its waiting
    /// posts replayed on the first tick and an absence it left open ended at
    /// `at`; or, for an envelope it refuses, a fresh world with the reason, so
    /// the host keeps the bytes aside (A14).
    pub fn make<G>(
        args: G::Args,
        seed: u64,
        identity: Identity,
        surface: S,
        sides: Sides,
        kept: Option<&[u8]>,
        at: WallTime,
    ) -> Result<Made<crate::AppleDeviceEvent>, Refusal>
    where
        G: Game,
        S: 'static,
    {
        #[cfg(test)]
        let any_identity = sides.seed == tests::Seed::AnyIdentity;
        #[cfg(not(test))]
        let any_identity = false;
        let fresh = |surface, sides: Sides| {
            #[cfg(test)]
            let broken = sides.seed;
            let world = Self::new::<G>(
                args,
                seed,
                identity,
                surface,
                sides.anchors,
                sides.haptics,
                sides.wake,
            )?;
            #[cfg(test)]
            let world = Self {
                seed: broken,
                ..world
            };
            Ok::<_, Refusal>(world)
        };
        match kept.map(|bytes| Envelope::read::<G>(bytes, identity, any_identity)) {
            None => Ok(Made::Ready {
                world: Box::new(fresh(surface, sides)?),
                occupancy: Default::default(),
            }),
            Some(Ok(saved)) => {
                let occupancy = saved.queue.occupancy();
                let mut world = Self::assemble(
                    saved.sim,
                    saved.queue,
                    saved.origin,
                    saved.absent_since,
                    rate_of::<G>()?,
                    surface,
                    sides,
                );
                world.away = saved.away;
                // The world mounts shown and active: an absence the save left
                // open ends now.
                world.mark_absence(at);
                Ok(Made::Ready {
                    world: Box::new(world),
                    occupancy,
                })
            }
            Some(Err(why)) => Ok(Made::SetAside {
                fresh: Box::new(fresh(surface, sides)?),
                occupancy: Default::default(),
                why,
            }),
        }
    }

    fn assemble(
        sim: Sim,
        queue: InputQueue<AppleDeviceEvent>,
        origin: Origin,
        absent_since: Option<WallTime>,
        sim_hz: NonZeroU32,
        surface: S,
        sides: Sides,
    ) -> Self {
        Self {
            sim,
            surface,
            queue,
            format: Format::Bgra8Unorm,
            generation: 1,
            pixels: [64, 64],
            view_points: [390.0, 844.0],
            tex: None,
            tex_seq: 0,
            needs_texture: true,
            last_record: None,
            published_origin: Origin::App,
            pending_record: None,
            record_seq: 0,
            last_anchors: Vec::new(),
            anchors_slot: sides.anchors,
            haptics_queue: sides.haptics,
            wake: sides.wake,
            sim_hz,
            last_tick: None,
            max_hz: NonZeroU32::new(DEFAULT_RATE_HZ).unwrap(),
            active: true,
            visible: true,
            focused: true,
            initial_done: false,
            dirty: true,
            pending_steps: 0,
            origin,
            absent_since,
            away: 0,
            held: Vec::new(),
            contact: None,
            #[cfg(test)]
            seed: sides.seed,
        }
    }

    fn owes_tick(&self) -> bool {
        !self.queue.is_empty()
            || self.sim.input_waits()
            || self.pending_steps > 0
            || self.owes_absence()
    }

    /// The ticks due at `target` and when the last of them falls. A tick runs
    /// only for input, a requested step, absence to tell or the first frame. The first tick after
    /// the start or an absence falls at `target`; later ones keep the rate's
    /// spacing from the previous tick, at most [`MAX_TICKS_PER_FRAME`] a frame.
    fn ticks_due(&mut self, target: HostTime) -> (u8, HostTime) {
        if self.initial_done && !self.owes_tick() {
            return (0, target);
        }
        let last = match self.last_tick {
            Some(last) if self.initial_done => last,
            _ => {
                self.pending_steps = self.pending_steps.saturating_sub(1);
                self.last_tick = Some(target);
                return (1, target);
            }
        };
        let hz = u128::from(self.sim_hz.get());
        let due = u128::from(target.0.saturating_sub(last.0)) * hz / 1_000_000_000;
        let forced = self.pending_steps.min(MAX_TICKS_PER_FRAME);
        let k = (due.min(u128::from(MAX_TICKS_PER_FRAME)) as u64).max(forced);
        #[cfg(test)]
        let k = if self.seed == tests::Seed::OneTick {
            k.min(1)
        } else {
            k
        };
        if k == 0 {
            return (0, target);
        }
        self.pending_steps = self.pending_steps.saturating_sub(k);
        let period = 1_000_000_000 / u64::from(self.sim_hz.get());
        // Time past the cap, or steps asked ahead of the display, is not replayed.
        let began = if due > u128::from(k) || u128::from(forced) > due {
            target
        } else {
            HostTime(last.0.saturating_add(k * period))
        };
        self.last_tick = Some(began);
        (k as u8, began)
    }

    fn pointer(&self, phase: PointerPhase, at: [f64; 2]) -> Pointer {
        Pointer {
            position: [(at[0] * 64.0).round() as i32, (at[1] * 64.0).round() as i32],
            view_size: [
                (self.view_points[0] * 64.0).round().max(1.0) as u32,
                (self.view_points[1] * 64.0).round().max(1.0) as u32,
            ],
            view: 0,
            phase,
            ray: None,
        }
    }

    fn give(&mut self, kind: InputKind) {
        let _ = self.sim.input(InputEvent {
            at: self.sim.tick(),
            player: Player(0),
            kind,
        });
    }

    /// Releases what the simulation holds of physical input, at its next tick:
    /// each key pressed and not released, and a contact, which is cancelled.
    /// Hide, interruption, focus loss and a save release them (A14).
    fn release_held(&mut self) {
        #[cfg(test)]
        if self.seed == tests::Seed::KeepHeld {
            return;
        }
        for name in std::mem::take(&mut self.held) {
            self.give(InputKind::Released(name));
        }
        #[cfg(exact_game_two_contacts)]
        for event in self.sim.contact_cancellations() {
            self.give(event.kind);
        }
        if let Some(at) = self.contact.take() {
            let cancel = self.pointer(PointerPhase::Cancel, at);
            self.give(InputKind::Pointer(cancel));
        }
    }

    /// Tells the game the absence not yet told, in whole milliseconds, on the
    /// topic its surface names (LLP 1183.000 F8).
    fn tell_absence(&mut self) {
        let away = std::mem::take(&mut self.away) / 1_000_000;
        if away == 0 {
            return;
        }
        if let Some(topic) = self.surface.absence_topic() {
            let message = Inbound {
                topic: topic.into(),
                payload: data::encode(&away),
            };
            self.give(InputKind::Message(message));
        }
    }

    fn apply_batch(&mut self, batch: &[(HostTime, Message<AppleDeviceEvent>)]) {
        self.tell_absence();
        let mut extra_steps = 0u64;
        for (_, msg) in batch {
            match msg {
                Message::Device { event, .. }
                    if !self.focused && !matches!(event, AppleDeviceEvent::Step(_)) =>
                {
                    continue
                }
                Message::Device { event, released } => match event {
                    #[cfg(exact_game_two_contacts)]
                    AppleDeviceEvent::Contact { slot, phase, at } => {
                        if !released || matches!(phase, PointerPhase::Up | PointerPhase::Cancel) {
                            self.give(InputKind::Contact(*slot, self.pointer(*phase, *at)));
                        }
                    }
                    AppleDeviceEvent::Pointer { phase, at } => {
                        let pressing = matches!(phase, PointerPhase::Down | PointerPhase::Move);
                        if *released && pressing {
                            continue;
                        }
                        if !pressing {
                            self.contact = None;
                        } else if *phase == PointerPhase::Down || self.contact.is_some() {
                            self.contact = Some(*at);
                        }
                        let pointer = self.pointer(*phase, *at);
                        self.give(InputKind::Pointer(pointer));
                    }
                    AppleDeviceEvent::Action { name, down } => {
                        if *released && *down {
                            continue;
                        }
                        self.held.retain(|held| held != name);
                        let kind = if *down {
                            self.held.push(name.clone());
                            InputKind::Pressed(name.clone())
                        } else {
                            InputKind::Released(name.clone())
                        };
                        self.give(kind);
                    }
                    // This adapter has no device bindings. Only RenderedWorld opts in.
                    AppleDeviceEvent::PadLeft { .. }
                    | AppleDeviceEvent::PadButton { .. }
                    | AppleDeviceEvent::PadAxis { .. } => {}
                    AppleDeviceEvent::Step(n) => {
                        extra_steps = extra_steps.saturating_add(n.saturating_sub(1));
                    }
                },
                Message::Post(text) => {
                    // The queue keeps the marked text; the game reads the words.
                    let (origin, body) = Origin::read(text);
                    self.origin = self.origin.min(origin);
                    let message = Inbound {
                        topic: self.surface.command_topic().into(),
                        payload: data::encode(&body.to_string()),
                    };
                    self.give(InputKind::Message(message));
                }
                Message::Focus(focused) => {
                    self.focused = *focused;
                    if !focused {
                        self.release_held();
                    }
                }
            }
        }
        self.sim.step(1);
        if extra_steps > 0 {
            self.pending_steps = self.pending_steps.saturating_add(extra_steps);
        }
    }

    fn encode_render_pass(&mut self, out: &mut Frame) -> Option<Handle<Texture>> {
        if self.pixels.contains(&0) {
            return None;
        }
        if self.needs_texture || self.tex.is_none() {
            if let Some((old_tex, old_view)) = self.tex.take() {
                if old_tex.generation == self.generation {
                    out.commands.push(Command::Destroy(
                        Kind::TextureView,
                        Handle::new(old_view.index, old_view.generation),
                    ));
                    out.commands.push(Command::Destroy(
                        Kind::Texture,
                        Handle::new(old_tex.index, old_tex.generation),
                    ));
                }
            }
            self.tex_seq = self.tex_seq.wrapping_add(1).max(1);
            let tex = Handle::new(self.tex_seq, self.generation);
            let view = Handle::new(self.tex_seq, self.generation);
            out.commands.push(Command::CreateTexture(
                tex,
                TextureDesc {
                    size: Size {
                        width: self.pixels[0],
                        height: self.pixels[1],
                    },
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    format: self.format,
                    layers: 0,
                },
            ));
            out.commands.push(Command::CreateTextureView(view, tex));
            self.tex = Some((tex, view));
            self.needs_texture = false;
        }
        let (tex, view) = self.tex?;
        // Non-rendering fixture worlds have no shader producers; real games mount via
        // `RenderedWorld` over `exact-game-hosted` + `exact-game-render-core` (LLP 1221.000 D4.2).
        let clear = [
            Scalar::new(0.0_f32),
            Scalar::new(0.0_f32),
            Scalar::new(0.0_f32),
            Scalar::new(1.0_f32),
        ];
        out.commands.push(Command::BeginRenderPass(PassDesc {
            pass: 0,
            colors: vec![ColorAttachment {
                view,
                resolve: None,
                load: ColorLoad::Clear(clear),
                store: Store::Store,
            }],
            depth: None,
            reads: Vec::new(),
        }));
        out.commands.push(Command::EndRenderPass);
        Some(tex)
    }

    fn publish_side_channels(&mut self) {
        let mut woke_side = false;
        let mut changed = false;
        if let Some(json) = self.surface.record(&self.sim) {
            let trimmed = json.trim();
            if json.len() <= MAX_RECORD_BYTES && trimmed.starts_with('{') && trimmed.ends_with('}')
            {
                self.last_record = Some(json);
                changed = true;
            }
        }
        if changed || self.origin != self.published_origin {
            if let Some(raw) = &self.last_record {
                let record = with_origin(raw, self.origin);
                if record.len() <= MAX_RECORD_BYTES {
                    self.pending_record = Some(record);
                    self.published_origin = self.origin;
                }
            }
        }
        let mut next_anchors = self.surface.anchors(&self.sim, self.view_points);
        if next_anchors.len() > MAX_ANCHORS {
            next_anchors.truncate(MAX_ANCHORS);
        }
        if next_anchors != self.last_anchors {
            self.last_anchors = next_anchors.clone();
            *self.anchors_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(next_anchors);
            woke_side = true;
        }
        let cues = self.surface.take_haptics(&self.sim);
        if !cues.is_empty() {
            let mut queue = self.haptics_queue.lock().unwrap_or_else(|e| e.into_inner());
            for mut cue in cues {
                if queue.len() >= MAX_PENDING_HAPTICS {
                    break;
                }
                cue.intensity = if cue.intensity.is_finite() {
                    cue.intensity.clamp(0.0, 1.0)
                } else {
                    0.5
                };
                cue.sharpness = if cue.sharpness.is_finite() {
                    cue.sharpness.clamp(0.0, 1.0)
                } else {
                    0.5
                };
                queue.push(cue);
            }
            woke_side = true;
        }
        if woke_side {
            (self.wake)();
        }
    }

    /// Whether a whole millisecond of absence waits to be told, which makes a
    /// tick due.
    fn owes_absence(&self) -> bool {
        self.away >= 1_000_000
    }

    /// Opens an absence at the first of a hide and an interruption, and ends
    /// it at the last of a show and a restore: for a game told its absences,
    /// its length, a difference of wall times (A12), is added to what the next
    /// tick tells it.
    fn mark_absence(&mut self, at: WallTime) {
        if self.visible && self.active {
            let told = self.surface.absence_topic().is_some();
            if let Some(since) = self.absent_since.take().filter(|_| told) {
                #[cfg(test)]
                let since = if self.seed == tests::Seed::ForgetAbsence {
                    at
                } else {
                    since
                };
                self.away = self.away.saturating_add(at.0.saturating_sub(since.0));
            }
            // The time away is not played: the next tick falls at its frame's target.
            self.last_tick = None;
        } else {
            self.absent_since.get_or_insert(at);
        }
    }
}

impl<S: WorldSurface> World<AppleDeviceEvent> for HostedWorld<S> {
    fn shaders(
        &mut self,
        format: Format,
        generation: u32,
        _register: &mut RegisterBundle<'_>,
    ) -> Result<(), Refusal> {
        self.format = format;
        self.generation = generation;
        self.tex = None;
        self.needs_texture = true;
        Ok(())
    }

    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        let pixels = facts.pixels()?;
        self.view_points = [f64::from(facts.points[0]), f64::from(facts.points[1])];
        if self.pixels != pixels {
            self.pixels = pixels;
            self.needs_texture = true;
            self.dirty = true;
        }
        Ok(pixels)
    }

    fn admit(&mut self, input: Input<'_, AppleDeviceEvent>) -> Result<(), Refusal> {
        if !self.visible || !self.active {
            if let Input::Device { at, event } = input {
                return self.queue.admit_released(at, event);
            }
        }
        self.queue.admit(input)
    }

    /// Runs the ticks due at the target; an input's stamp places it among
    /// them against the time the frame thread took the update (A5).
    fn frame(&mut self, clock: FrameClock, out: &mut Frame) -> Result<FrameAnswer, Failed> {
        let (k, _last) = self.ticks_due(clock.target);
        #[cfg(test)]
        let began = if self.seed == tests::Seed::PlaceFromLastTick {
            _last
        } else {
            clock.began
        };
        #[cfg(not(test))]
        let began = clock.began;
        let mut inputs = exact_game_host::Counts::default();
        if k > 0 {
            let mut batches: Vec<Vec<(HostTime, Message<AppleDeviceEvent>)>> = Vec::new();
            inputs = self.queue.run(began, self.sim_hz, k, |_offset, batch| {
                batches.push(batch.to_vec());
                Ok(())
            })?;
            for batch in batches {
                self.apply_batch(&batch);
            }
        }
        let drew = !self.initial_done || k > 0 || self.dirty;
        let picture = if drew && self.visible && self.active {
            self.encode_render_pass(out)
        } else {
            None
        };
        if drew {
            self.initial_done = true;
            self.dirty = false;
            self.publish_side_channels();
        }
        let next = if self.owes_tick() || self.dirty {
            Next::Frame
        } else {
            Next::Rest
        };
        Ok(FrameAnswer {
            next,
            inputs,
            occupancy: self.queue.occupancy(),
            picture,
            max_hz: self.max_hz,
        })
    }

    fn record(&mut self, out: &mut String) -> Result<RecordAnswer, Refusal> {
        let Some(json) = self.pending_record.take() else {
            return Ok(RecordAnswer::default());
        };
        self.record_seq = self.record_seq.saturating_add(1);
        out.clear();
        out.push_str(&json);
        Ok(RecordAnswer {
            sequence: Some(self.record_seq),
            refused: Vec::new(),
        })
    }

    fn state(&mut self, event: Event, at: WallTime) -> Result<(), Refusal> {
        match event {
            Event::Hide => {
                self.visible = false;
                self.queue.release_devices(|_| true);
                self.release_held();
                self.mark_absence(at);
            }
            Event::Show => {
                self.visible = true;
                self.dirty = true;
                self.mark_absence(at);
            }
            Event::Interrupt => {
                self.active = false;
                self.queue.release_devices(|_| true);
                self.release_held();
                self.mark_absence(at);
            }
            Event::Restore => {
                self.active = true;
                self.dirty = true;
                self.mark_absence(at);
            }
            Event::Lose => {
                self.tex = None;
                self.needs_texture = true;
            }
            Event::Recover => {
                self.needs_texture = true;
                self.dirty = true;
            }
            Event::Detach => {
                self.visible = false;
                self.active = false;
            }
            Event::Attach(size, _) | Event::Resize(size, _) => {
                let pixels = [size.width.max(1), size.height.max(1)];
                if self.pixels != pixels {
                    self.pixels = pixels;
                    self.needs_texture = true;
                }
                self.visible = true;
                self.dirty = true;
            }
            Event::Rest | Event::Wake | Event::Capture => {}
        }
        Ok(())
    }

    fn pressure(&mut self, memory: Level, thermal: Level) {
        self.max_hz = exact_game_host::pressure_max_hz(
            memory,
            thermal,
            NonZeroU32::new(DEFAULT_RATE_HZ).unwrap(),
        );
    }

    /// A skipped present owes its picture: the next frame draws it again
    /// without ticking or running its input again.
    fn replies(&mut self, replies: &[Reply]) {
        #[cfg(test)]
        if self.seed == tests::Seed::IgnoreSkip {
            return;
        }
        if replies.iter().any(|r| {
            matches!(
                r.body,
                ReplyBody::PresentSkipped { .. }
                    | ReplyBody::Presentation(Presentation::PresentSkipped)
            )
        }) {
            self.dirty = true;
        }
    }

    /// The envelope holds no device hold: they are released first, as at a
    /// hide, and the restored world's first tick lets them go (A14).
    fn save(&mut self, _at: WallTime) -> Result<Vec<u8>, Refusal> {
        let queue = self.queue.snapshot()?;
        self.release_held();
        Ok(Envelope::write(
            &self.sim.save(),
            &queue,
            self.absent_since,
            self.away,
            self.origin,
        ))
    }
}

#[cfg(feature = "fixture")]
pub use fixture::FIXTURE;

/// The counter world the tests mount by name through the world table.
#[cfg(feature = "fixture")]
mod fixture {
    use crate::{
        AppleDeviceEvent, HostedWorld, Sides, WorldAnchor, WorldHaptic, WorldRow, WorldSurface,
        HAPTIC_IMPACT_LIGHT,
    };
    use exact_game_core::{
        components, Data, Game, Identity, Input, Player, PointerPhase, Registration, Sim, World,
    };
    use exact_game_host::{Made, Refusal, WallTime};

    const IDENTITY: Identity = Identity {
        logic: 0x1187_0002,
        content: 1,
    };

    pub const FIXTURE: WorldRow = WorldRow {
        surface: "world",
        make,
    };

    fn make(
        _args: &str,
        kept: Option<&[u8]>,
        at: WallTime,
        sides: Sides,
    ) -> Result<Made<AppleDeviceEvent>, Refusal> {
        HostedWorld::make::<Counter>((), 1, IDENTITY, Taps::default(), sides, kept, at)
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
    struct Count {
        taps: u32,
        messages: u32,
    }

    components! {
        saved: [Count],
    }

    struct Counter;

    impl Game for Counter {
        type Args = ();

        fn registration() -> Registration {
            Registration::new().list(list())
        }

        fn setup(world: &mut World, _: &()) {
            world.spawn(Count::default());
        }

        fn tick(world: &mut World, input: &Input, _: &()) {
            let messages = input
                .messages()
                .iter()
                .filter(|m| m.topic == "world.say")
                .count() as u32;
            let taps = input
                .player(Player(0))
                .pointers()
                .filter(|p| p.phase == PointerPhase::Down)
                .count() as u32;
            world.query::<&mut Count>().for_each(|mut c| {
                c.messages = c.messages.saturating_add(messages);
                c.taps = c.taps.saturating_add(taps);
            });
        }
    }

    #[derive(Default)]
    struct Taps {
        last: Option<Count>,
        haptic_taps: u32,
    }

    fn count(sim: &Sim) -> Count {
        let mut count = Count::default();
        sim.world().query::<&Count>().for_each(|c| count = *c);
        count
    }

    impl WorldSurface for Taps {
        fn command_topic(&self) -> &str {
            "world.say"
        }

        fn record(&mut self, sim: &Sim) -> Option<String> {
            let now = count(sim);
            if self.last == Some(now) {
                return None;
            }
            self.last = Some(now);
            Some(format!(
                "{{\"presented\":true,\"taps\":{},\"messages\":{}}}",
                now.taps, now.messages
            ))
        }

        /// One anchor at the centre of the view the world was given, moved by taps.
        fn anchors(&mut self, sim: &Sim, view_points: [f64; 2]) -> Vec<WorldAnchor> {
            vec![WorldAnchor {
                id: 1,
                screen_x: (view_points[0] as f32) * 0.5 + (count(sim).taps as f32) * 4.0,
                screen_y: (view_points[1] as f32) * 0.5,
                depth: 2.0,
                visible: true,
            }]
        }

        fn take_haptics(&mut self, sim: &Sim) -> Vec<WorldHaptic> {
            let taps = count(sim).taps;
            let fresh = taps.saturating_sub(self.haptic_taps);
            self.haptic_taps = taps;
            (0..fresh)
                .map(|_| WorldHaptic {
                    kind: HAPTIC_IMPACT_LIGHT,
                    intensity: 0.7,
                    sharpness: 0.5,
                })
                .collect()
        }
    }
}

#[cfg(test)]
pub(crate) use tests::Seed;

#[cfg(test)]
#[path = "hosted_tests.rs"]
mod tests;
