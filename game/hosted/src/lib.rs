//! The engine's world behind [`exact_game_host::World`] (LLP 1187.000 E2,
//! LLP 1183.014 E2/E3).
//!
//! Wraps any `exact_game_core::Game` running inside [`exact_game_session::Session`]
//! as a silent, host-neutral `World<DeviceEvent>` driven on the frame thread by
//! `exact-game-mount`, under Apple (Metal) and Android (Vulkan) alike.
#![forbid(unsafe_code)]

mod envelope;
mod observer;

pub use exact_game_host::{
    BoundedText, Counts, Event, Failed, Format, Frame, FrameAnswer, FrameClock, Handle, HostTime,
    Input, Level, Made, Make, Message, Next, Occupancy, Origin, Record, RecordAnswer, Refusal,
    RegisterBundle, Registered, Texture, ViewFacts, WallTime, World, MAX_INPUTS,
    MAX_INPUTS_WITH_LOSS, MAX_POST_BYTES, MAX_RECORD_BYTES,
};
pub use exact_game_session::{
    At, Bindings, DeviceEvent, GamepadAxis, GamepadButton, Pad, PointerButton, Reader, Session,
    Unread,
};
pub use observer::{ReadingObserver, TickSample};

use exact_game_core::{data, Inbound, InputEvent, InputKind, Player, Sim, ViewId};
#[cfg(not(target_arch = "wasm32"))]
use exact_game_render_core::ShaderKeys;
use exact_game_session::{Origin as GameOrigin, CAP};
use exact_gpu_device::{
    Command, Lifecycle, PresentTarget, Presentation, Reply, ReplyBody, Scalar, Size,
};
use std::fmt::Write as _;
use std::num::NonZeroU32;

/// Single view mounted by a hosted world.
pub const VIEW_ID: ViewId = ViewId(0);

/// Callback assembling a bounded plain-JSON HUD snapshot and optional per-field
/// refusals from the current simulation and unread session outbox entries.
pub type RecordFn = Box<dyn FnMut(&Sim, Unread<'_>) -> Result<(String, Vec<Refusal>), Refusal>>;

/// Callback notified once when a world resumes from an absence (elapsed wall ns).
pub type ResumeFn = Box<dyn FnMut(&mut Session, u64) -> Result<(), Refusal>>;

/// Factory constructing the game's [`GameOrigin`] from mount JSON arguments.
pub type OriginFn = Box<dyn FnOnce(&str) -> Result<GameOrigin, Refusal>>;

/// What a game provides when mounting into a host via [`HostedWorld`].
pub struct HostSpec {
    /// Factory creating the game's `Origin` from the mount's JSON argument string.
    pub origin: OriginFn,
    /// Input bindings installed on the session's device hub.
    pub bindings: Bindings,
    /// Optional baked native shader bundles registered at mount and recovery.
    pub bundles: Vec<Vec<u8>>,
    /// Optional shader key table corresponding to `bundles` (non-wasm only).
    #[cfg(not(target_arch = "wasm32"))]
    pub shader_keys: Option<ShaderKeys>,
    /// Inbound message topic for `postMessage(text, surface)`. When `None`,
    /// `World::admit(Input::Post)` is refused by name (LLP 1183.014 N1).
    pub post_topic: Option<&'static str>,
    /// Whether gamepad events (`DeviceEvent::Pad`) are accepted; `false` refuses
    /// controllers by name (LLP 1183.014 N1).
    pub allow_controllers: bool,
    /// Optional HUD JSON record writer; when `None`, emits `"{}"` on attach/restore
    /// and stays quiet thereafter.
    pub record: Option<RecordFn>,
    /// Optional absence callback invoked on the first tick after resume.
    pub on_resume: Option<ResumeFn>,
    /// Optional development reading observer (LLP 1183.014 N14).
    pub observer: Option<ReadingObserver>,
}

impl HostSpec {
    /// Minimal spec for a silent standalone game (no posts, no controllers, empty record).
    pub fn standalone(
        origin: impl FnOnce(&str) -> Result<GameOrigin, Refusal> + 'static,
        bindings: Bindings,
    ) -> Self {
        Self {
            origin: Box::new(origin),
            bindings,
            bundles: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            shader_keys: None,
            post_topic: None,
            allow_controllers: false,
            record: None,
            on_resume: None,
            observer: None,
        }
    }

    /// Decodes a baked native shader bundle (`ShaderKeys::encode` + platform manifest)
    /// and attaches both the shader key table and platform manifest to this spec.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_shader_bundle(mut self, bundle: &[u8]) -> Result<Self, String> {
        let (keys, manifest) = ShaderKeys::decode(bundle)?;
        self.shader_keys = Some(keys);
        self.bundles.push(manifest.to_vec());
        Ok(self)
    }
}

/// Engine world implementing [`exact_game_host::World<DeviceEvent>`].
pub struct HostedWorld {
    session: Session,
    reader: Reader,
    bundles: Vec<Vec<u8>>,
    #[cfg(not(target_arch = "wasm32"))]
    shader_keys: Option<ShaderKeys>,
    post_topic: Option<&'static str>,
    allow_controllers: bool,
    record_fn: Option<RecordFn>,
    on_resume: Option<ResumeFn>,
    #[cfg(any(debug_assertions, exact_game_development))]
    observer: Option<ReadingObserver>,

    queue: exact_game_host::InputQueue<DeviceEvent>,
    lifecycle: Lifecycle,
    format: Option<Format>,
    installed_generation: Option<u32>,
    facts: Option<ViewFacts>,
    last_target: Option<u64>,
    owed_ns: u64,
    stopped: Option<WallTime>,
    resumed_away_ns: Option<u64>,
    focused: bool,
    origin: Origin,
    max_hz: u32,
    redraw: bool,
    published: Record<String>,
    empty_published: Record<()>,
}

impl HostedWorld {
    /// Opens a hosted world from `spec`, mount `arguments`, optional stored
    /// envelope `kept`, and current `now` wall time (LLP 1187.000 A14).
    pub fn open(
        spec: HostSpec,
        arguments: &str,
        kept: Option<&[u8]>,
        now: WallTime,
    ) -> Result<Made<DeviceEvent>, Refusal> {
        let origin_val = (spec.origin)(arguments)?;
        let mut session = Session::new(1, 1);
        #[cfg(not(target_arch = "wasm32"))]
        if spec.shader_keys.is_some() {
            session.record_shader_selections().map_err(Refusal)?;
        }
        session
            .make(|| Ok(origin_val))
            .map_err(|e| Refusal(e.to_string()))?;
        session
            .devices(spec.bindings)
            .map_err(|e| Refusal(e.to_string()))?;
        let reader = session.reader();

        let mut world = Self {
            session,
            reader,
            bundles: spec.bundles,
            #[cfg(not(target_arch = "wasm32"))]
            shader_keys: spec.shader_keys,
            post_topic: spec.post_topic,
            allow_controllers: spec.allow_controllers,
            record_fn: spec.record,
            on_resume: spec.on_resume,
            #[cfg(any(debug_assertions, exact_game_development))]
            observer: spec.observer,
            queue: exact_game_host::InputQueue::default(),
            lifecycle: Lifecycle::new(0),
            format: None,
            installed_generation: None,
            facts: None,
            last_target: None,
            owed_ns: 0,
            stopped: None,
            resumed_away_ns: None,
            focused: true,
            origin: Origin::App,
            max_hz: 120,
            redraw: true,
            published: Record::default(),
            empty_published: Record::default(),
        };

        if let Some(bytes) = kept {
            match envelope::decode(bytes, now) {
                Ok(decoded) => match world.session.load(&decoded.save_bytes) {
                    Ok(()) => {
                        world
                            .session
                            .resume_live()
                            .map_err(|e| Refusal(e.to_string()))?;
                        world.queue = decoded.queue;
                        world.focused = decoded.focused;
                        world.origin = decoded.origin;
                        if decoded.away_ns > 0 {
                            world.resumed_away_ns = Some(decoded.away_ns);
                        }
                        world.published.whole();
                        world.empty_published.whole();
                        world.redraw = true;
                    }
                    Err(e) => {
                        let occupancy = world.queue.occupancy();
                        return Ok(Made::SetAside {
                            fresh: Box::new(world),
                            occupancy,
                            why: Refusal(format!(
                                "set aside incompatible world save; start fresh ({e})"
                            )),
                        });
                    }
                },
                Err(why) => {
                    let occupancy = world.queue.occupancy();
                    return Ok(Made::SetAside {
                        fresh: Box::new(world),
                        occupancy,
                        why,
                    });
                }
            }
        }

        let occupancy = world.queue.occupancy();
        Ok(Made::Ready {
            world: Box::new(world),
            occupancy,
        })
    }

    /// The lowest post origin observed across this world's run (LLP 1187.000 A6).
    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// Direct read-only access to the underlying simulation.
    pub fn sim(&self) -> Option<&Sim> {
        self.session.sim()
    }

    fn release_holds(&mut self) {
        self.queue
            .release_devices(|e| !matches!(e, DeviceEvent::Pad(_, Pad::Joined(_) | Pad::Left)));
        let _ = self.session.device(DeviceEvent::Focus(false));
    }

    fn hz(&self) -> NonZeroU32 {
        let raw = self.session.sim().map_or(60, |s| s.world().hz()).max(1);
        NonZeroU32::new(raw).unwrap()
    }

    fn quiet(&self) -> bool {
        let paused = self.session.sim().is_none_or(Sim::is_paused);
        paused
            && self.resumed_away_ns.is_none()
            && self.queue.is_empty()
            && !self.session.wants()
            && !self.redraw
    }

    fn apply_message(&mut self, msg: &Message<DeviceEvent>) -> Result<(), Refusal> {
        match msg {
            Message::Focus(focused) => {
                self.focused = *focused;
                self.session
                    .device(DeviceEvent::Focus(*focused))
                    .map_err(|e| Refusal(e.to_string()))?;
            }
            Message::Post(text) => {
                let (cause, _) = Origin::read(text);
                self.origin = self.origin.min(cause);
                let Some(topic) = self.post_topic else {
                    return Err(Refusal("this world refuses posted commands".into()));
                };
                let at = self.session.next_tick().unwrap_or_default();
                self.session
                    .input(InputEvent {
                        at,
                        player: Player(0),
                        kind: InputKind::Message(Inbound {
                            topic: topic.into(),
                            payload: data::encode(&String::from(text.as_ref())),
                        }),
                    })
                    .map_err(|e| Refusal(e.to_string()))?;
            }
            Message::Device { event, released } => {
                if !released && self.focused {
                    self.session
                        .device(event.clone())
                        .map_err(|e| Refusal(e.to_string()))?;
                }
            }
        }
        Ok(())
    }

    fn step_one_tick(&mut self, batch: &[(HostTime, Message<DeviceEvent>)]) -> Result<(), Refusal> {
        if let Some(away_ns) = self.resumed_away_ns.take() {
            if let Some(cb) = self.on_resume.as_mut() {
                cb(&mut self.session, away_ns)?;
            }
        }
        for (_, msg) in batch {
            self.apply_message(msg)?;
        }

        #[cfg(any(debug_assertions, exact_game_development))]
        let started = self.observer.is_some().then(std::time::Instant::now);

        self.session
            .advance(1)
            .map_err(|e| Refusal(e.to_string()))?;

        #[cfg(any(debug_assertions, exact_game_development))]
        if let (Some(obs), Some(t0)) = (self.observer.as_mut(), started) {
            let duration_ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
            let tick = self.session.sim().map_or(0, |s| s.tick().0);
            let hash = if obs.wants_hash(tick) {
                Some(self.session.hash().map_err(|e| Refusal(e.to_string()))?)
            } else {
                None
            };
            obs.record(TickSample {
                tick,
                duration_ns,
                hash,
            });
        }

        Ok(())
    }
}

impl World<DeviceEvent> for HostedWorld {
    fn shaders(
        &mut self,
        format: Format,
        generation: u32,
        register: &mut RegisterBundle<'_>,
    ) -> Result<(), Refusal> {
        if !matches!(format, Format::Rgba8Unorm | Format::Bgra8Unorm) {
            return Err(Refusal(format!(
                "unsupported mount format {format:?}; supply Rgba8Unorm or Bgra8Unorm"
            )));
        }
        if let Some(kept) = self.format {
            if kept != format {
                return Err(Refusal(format!(
                    "mount format changed from {kept:?} to {format:?}; keep initial format"
                )));
            }
        }
        let first = self.installed_generation.is_none();
        if !first && (self.lifecycle.state().lost || self.lifecycle.generation() != generation) {
            return Err(Refusal(
                "recover the device before installing its new generation".into(),
            ));
        }
        for bundle in &self.bundles {
            register(bundle).map_err(Refusal)?;
        }
        if first {
            if generation != 1 {
                self.session
                    .rebuild(generation)
                    .map_err(|e| Refusal(e.to_string()))?;
            }
            self.lifecycle = Lifecycle::new(generation);
        } else {
            self.session
                .rebuild(generation)
                .map_err(|e| Refusal(e.to_string()))?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(keys) = self.shader_keys.clone() {
            self.session.install_shader_keys(keys).map_err(Refusal)?;
        }
        self.format = Some(format);
        self.installed_generation = Some(generation);
        self.redraw = true;
        Ok(())
    }

    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        if self.installed_generation.is_none() {
            return Err(Refusal("install shaders before attaching the view".into()));
        }
        let [width, height] = facts.pixels()?;
        let attaching = self.facts.is_none();
        let event = if attaching {
            Event::Attach(Size { width, height }, Scalar::new(facts.scale))
        } else {
            Event::Resize(Size { width, height }, Scalar::new(facts.scale))
        };
        self.lifecycle.apply(event).map_err(Refusal)?;
        let pixels = if attaching {
            self.session
                .attach(VIEW_ID, facts.points, facts.scale)
                .map_err(|e| Refusal(e.to_string()))?
        } else {
            self.session
                .resize(VIEW_ID, facts.points, facts.scale)
                .map_err(|e| Refusal(e.to_string()))?
        };
        self.facts = Some(facts);
        self.redraw = true;
        Ok(pixels)
    }

    fn admit(&mut self, input: Input<'_, DeviceEvent>) -> Result<(), Refusal> {
        match &input {
            Input::Post { .. } if self.post_topic.is_none() => {
                return Err(Refusal(
                    "this world refuses posted commands; none is registered".into(),
                ));
            }
            Input::Device {
                event: DeviceEvent::Pad(..),
                ..
            } if !self.allow_controllers => {
                return Err(Refusal(
                    "this world refuses controller input in this build".into(),
                ));
            }
            _ => {}
        }
        if let Input::Device { at, event } = input {
            let s = self.lifecycle.state();
            if s.hidden || s.interrupted {
                return self.queue.admit_released(at, event);
            }
            return self.queue.admit(Input::Device { at, event });
        }
        self.queue.admit(input)
    }

    fn frame(&mut self, clock: FrameClock, out: &mut Frame) -> Result<FrameAnswer, Failed> {
        let mut answer = FrameAnswer {
            next: Next::Rest,
            inputs: Counts::default(),
            occupancy: self.queue.occupancy(),
            picture: None,
            max_hz: NonZeroU32::new(self.max_hz).unwrap(),
        };
        if !self.lifecycle.may_submit() || self.quiet() {
            return Ok(answer);
        }
        if self.installed_generation != Some(self.lifecycle.generation()) {
            return Err(
                Refusal("install shaders on the recovered device before drawing".into()).into(),
            );
        }
        if clock.period == 0 {
            return Err(Refusal("supply a positive display period".into()).into());
        }
        if self.facts.is_none() {
            return Err(Refusal("attach the view before drawing".into()).into());
        }

        let hz = self.hz();
        let period_ns = 1_000_000_000u64 / u64::from(hz.get());
        let last = self.last_target.unwrap_or(clock.target.0);
        self.last_target = Some(last.max(clock.target.0));
        let delta = clock
            .target
            .0
            .saturating_sub(last)
            .min(CAP.saturating_mul(period_ns));
        self.owed_ns = self.owed_ns.saturating_add(delta);
        let k = (self.owed_ns / period_ns).min(CAP) as u8;
        self.owed_ns %= period_ns;

        let mut queue = std::mem::take(&mut self.queue);
        let run_result = queue.run(clock.began, hz, k, |_, batch| self.step_one_tick(batch));
        self.queue = queue;
        answer.inputs = run_result?;
        answer.occupancy = self.queue.occupancy();

        let phase = (self.owed_ns as f32 / period_ns as f32).clamp(0.0, 1.0);
        let (mut drawn, _) = self.session.frame(VIEW_ID, phase).map_err(|e| Failed {
            inputs: answer.inputs,
            why: Refusal(e.to_string()),
        })?;
        // `World::frame` hands the drawn picture back via `FrameAnswer::picture`;
        // the host loop (`game/mount`) appends `Command::Present` with its own
        // surface id (LLP 1187.000 §2).
        let mut picture = None;
        if let Some(Command::Present { target }) = drawn.commands.last() {
            if let PresentTarget::Surface { texture, .. } = *target {
                picture = Some(texture);
            }
            drawn.commands.pop();
        }
        out.commands.extend(drawn.commands);
        out.bytes.extend(drawn.bytes);

        if picture.is_none() {
            if let Ok(PresentTarget::Surface { texture, .. }) = self.session.target(VIEW_ID) {
                picture = Some(texture);
            }
        }
        answer.picture = picture;
        self.redraw = false;

        let wait = period_ns.saturating_sub(self.owed_ns);
        answer.next = if self.quiet() {
            self.last_target = None;
            self.owed_ns = 0;
            Next::Rest
        } else if wait > clock.period {
            Next::Sleep(HostTime(clock.target.0.saturating_add(wait)))
        } else {
            Next::Frame
        };
        Ok(answer)
    }

    fn record(&mut self, out: &mut String) -> Result<RecordAnswer, Refusal> {
        let Some(mut record_fn) = self.record_fn.take() else {
            let sequence = self
                .empty_published
                .write((), "record", out, |b| b.write_str("{}"))?;
            return Ok(RecordAnswer {
                sequence,
                refused: Vec::new(),
            });
        };

        let mut produced: Option<Result<(String, Vec<Refusal>), Refusal>> = None;
        let take_res = self.session.take(&self.reader, &mut |sim, unread| {
            produced = Some(record_fn(sim, unread));
        });
        self.record_fn = Some(record_fn);
        take_res.map_err(|e| Refusal(e.to_string()))?;
        let (json, refused) =
            produced.ok_or_else(|| Refusal("record reader did not run".into()))??;
        let sequence = self
            .published
            .write(json.clone(), "record", out, |b| b.write_str(&json))?;
        Ok(RecordAnswer { sequence, refused })
    }

    fn state(&mut self, event: Event, at: WallTime) -> Result<(), Refusal> {
        if matches!(event, Event::Attach(..) | Event::Resize(..)) {
            return Err(Refusal("supply view facts to attach or resize".into()));
        }
        self.lifecycle.apply(event).map_err(Refusal)?;
        if matches!(event, Event::Hide | Event::Interrupt | Event::Detach) {
            self.stopped.get_or_insert(at);
            self.release_holds();
        }
        let s = self.lifecycle.state();
        if matches!(event, Event::Show | Event::Restore) && !s.hidden && !s.interrupted {
            if let Some(start) = self.stopped.take() {
                let delta = at.0.saturating_sub(start.0);
                self.resumed_away_ns =
                    Some(self.resumed_away_ns.unwrap_or(0).saturating_add(delta));
            }
        }
        if !self.lifecycle.may_submit() {
            self.last_target = None;
            self.owed_ns = 0;
        }
        if event == Event::Restore {
            self.published.whole();
            self.empty_published.whole();
        }
        self.redraw = true;
        Ok(())
    }

    fn pressure(&mut self, memory: Level, thermal: Level) {
        self.max_hz = match memory.max(thermal) {
            Level::Nominal | Level::Fair => 120,
            Level::Serious => 60,
            Level::Critical => 30,
        };
    }

    fn replies(&mut self, replies: &[Reply]) {
        self.redraw |= replies.iter().any(|r| {
            r.body.presentation_outcome() == Some(Presentation::PresentSkipped)
                || matches!(r.body, ReplyBody::Fault { .. })
        });
    }

    fn save(&mut self, at: WallTime) -> Result<Vec<u8>, Refusal> {
        self.release_holds();
        self.redraw = true;
        let save_bytes = self.session.save().map_err(|e| Refusal(e.to_string()))?;
        let queue_snapshot = self.queue.snapshot()?;
        envelope::encode(
            self.stopped.unwrap_or(at),
            self.resumed_away_ns.unwrap_or(0),
            self.focused,
            self.origin,
            &save_bytes,
            &queue_snapshot,
        )
    }
}
