//! Real GPU-rendered Apple world adapter over `exact-game-hosted::HostedWorld`
//! (LLP 1221.000 D4.2, LLP 1187.000).
//!
//! Bridges `exact-game-hosted::HostedWorld` (`exact-game-session` +
//! `exact-game-render-core` + baked Metal shader bundles) onto `apple/world`'s
//! `AppleDeviceEvent`, `Sides` (anchors, haptics, wake), and optional
//! `WorldSurface` record projection without duplicating rendering or session
//! logic.
#![forbid(unsafe_code)]

use crate::{
    AppleDeviceEvent, Sides, WorldAnchor, WorldSurface, MAX_ANCHORS, MAX_PENDING_HAPTICS,
    MAX_RECORD_BYTES,
};
use exact_game_core::Player;
use exact_game_host::{
    Event, Failed, Format, Frame, FrameAnswer, FrameClock, Input, Level, Made, RecordAnswer,
    Refusal, RegisterBundle, Reply, ViewFacts, WallTime, World,
};
use exact_game_hosted::{DeviceEvent, HostedWorld as GameHostedWorld, VIEW};
use exact_game_session::{At, GamepadAxis, GamepadButton, Pad};
use std::sync::atomic::Ordering;

/// An [`exact_game_hosted::HostedWorld`] adapted to [`AppleDeviceEvent`] and
/// Apple [`Sides`] side channels (anchors, haptics, and optional custom JSON
/// surface records).
pub struct RenderedWorld {
    inner: GameHostedWorld,
    sides: Sides,
    surface: Option<Box<dyn WorldSurface>>,
    view_points: [f64; 2],
    last_anchors: Vec<WorldAnchor>,
    pending_record: Option<String>,
    pending_record_error: Option<Refusal>,
    record_seq: u64,
}

impl RenderedWorld {
    /// Wrap a real rendered [`exact_game_hosted::HostedWorld`] and return a
    /// [`Made<AppleDeviceEvent>`] ready for `apple/world`'s frame thread.
    pub fn from_hosted(
        hosted: GameHostedWorld,
        sides: Sides,
        kept: Option<&[u8]>,
        at: WallTime,
    ) -> Result<Made<AppleDeviceEvent>, Refusal> {
        Self::build(hosted, None, sides, kept, at)
    }

    /// Wrap a real rendered [`exact_game_hosted::HostedWorld`] together with a
    /// [`WorldSurface`] supplying Contract HUD JSON records, projected
    /// [`WorldAnchor`]s, and synchronized haptics.
    pub fn from_hosted_with_surface<S: WorldSurface>(
        hosted: GameHostedWorld,
        surface: S,
        sides: Sides,
        kept: Option<&[u8]>,
        at: WallTime,
    ) -> Result<Made<AppleDeviceEvent>, Refusal> {
        Self::build(hosted, Some(Box::new(surface)), sides, kept, at)
    }

    /// Read-only access to the wrapped [`exact_game_hosted::HostedWorld`].
    pub fn inner(&self) -> &GameHostedWorld {
        &self.inner
    }

    fn build(
        hosted: GameHostedWorld,
        surface: Option<Box<dyn WorldSurface>>,
        sides: Sides,
        kept: Option<&[u8]>,
        at: WallTime,
    ) -> Result<Made<AppleDeviceEvent>, Refusal> {
        hosted.into_made_with(kept, at, move |inner| {
            if inner
                .session()
                .device_bindings()
                .is_some_and(|bindings| bindings.wants_gamepad(Player(0)))
            {
                sides.status.wants_gamepad.store(true, Ordering::SeqCst);
            }
            if let Some(audio) = inner.audio_output() {
                *sides.audio.lock().unwrap_or_else(|e| e.into_inner()) = Some(audio);
                (sides.wake)();
            }
            let mut rendered = Self {
                inner,
                sides,
                surface,
                view_points: [0.0, 0.0],
                last_anchors: Vec::new(),
                pending_record: None,
                pending_record_error: None,
                record_seq: 0,
            };
            rendered.refresh_surface();
            rendered
        })
    }

    fn refresh_surface(&mut self) {
        let mut woke = false;
        let hosted_haptics = self.inner.take_haptics();
        if !hosted_haptics.is_empty() {
            let mut q = self.sides.haptics.lock().unwrap_or_else(|e| e.into_inner());
            for cue in hosted_haptics {
                if q.len() < MAX_PENDING_HAPTICS {
                    q.push(cue);
                }
            }
            woke = true;
        }
        let Some(surface) = self.surface.as_mut() else {
            if woke {
                (self.sides.wake)();
            }
            return;
        };
        let Some(sim) = self.inner.session().sim() else {
            if woke {
                (self.sides.wake)();
            }
            return;
        };

        if let Some(json) = surface.record(sim) {
            if json.len() <= MAX_RECORD_BYTES {
                self.pending_record = Some(json);
                self.pending_record_error = None;
                woke = true;
            } else {
                self.pending_record = None;
                self.pending_record_error = Some(Refusal(format!(
                    "surface record exceeds {MAX_RECORD_BYTES} bytes ({})",
                    json.len()
                )));
                woke = true;
            }
        }

        let mut anchors = surface.anchors(sim, self.view_points);
        if anchors.len() > MAX_ANCHORS {
            anchors.truncate(MAX_ANCHORS);
        }
        if anchors != self.last_anchors {
            self.last_anchors = anchors.clone();
            *self.sides.anchors.lock().unwrap_or_else(|e| e.into_inner()) = Some(anchors);
        }

        let haptics = surface.take_haptics(sim);
        if !haptics.is_empty() {
            let mut q = self.sides.haptics.lock().unwrap_or_else(|e| e.into_inner());
            for cue in haptics {
                if q.len() < MAX_PENDING_HAPTICS {
                    q.push(cue);
                }
            }
            woke = true;
        }

        if woke {
            (self.sides.wake)();
        }
    }
}

impl World<AppleDeviceEvent> for RenderedWorld {
    fn shaders(
        &mut self,
        format: Format,
        generation: u32,
        register: &mut RegisterBundle<'_>,
    ) -> Result<(), Refusal> {
        self.inner.shaders(format, generation, register)
    }

    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        self.view_points = [f64::from(facts.points[0]), f64::from(facts.points[1])];
        self.inner.view(facts)
    }

    fn admit(&mut self, input: Input<'_, AppleDeviceEvent>) -> Result<(), Refusal> {
        match input {
            Input::Device { at, event } => {
                let mapped = match event {
                    AppleDeviceEvent::Pointer { phase, at: pos } => DeviceEvent::Pointer(At {
                        view: VIEW,
                        at: pos,
                        origin: [0.0; 2],
                        ratio: 1.0,
                        phase,
                    }),
                    AppleDeviceEvent::PadLeft { pad } => DeviceEvent::Pad(pad, Pad::Left),
                    AppleDeviceEvent::Action { name, down } => DeviceEvent::Key(name, down),
                    AppleDeviceEvent::PadButton { pad, button, down } => {
                        DeviceEvent::Pad(pad, Pad::Button(gamepad_button_from_index(button), down))
                    }
                    AppleDeviceEvent::PadAxis { pad, axis, value } => {
                        DeviceEvent::Pad(pad, Pad::Axis(gamepad_axis_from_index(axis), value))
                    }
                    AppleDeviceEvent::Step(_) => return Ok(()),
                };
                self.inner.admit(Input::Device { at, event: mapped })
            }
            Input::Post { at, text } => self.inner.admit(Input::Post { at, text }),
            Input::Focus { at, focused } => self.inner.admit(Input::Focus { at, focused }),
        }
    }

    fn frame(&mut self, clock: FrameClock, out: &mut Frame) -> Result<FrameAnswer, Failed> {
        let answer = self.inner.frame(clock, out)?;
        self.refresh_surface();
        Ok(answer)
    }

    fn record(&mut self, out: &mut String) -> Result<RecordAnswer, Refusal> {
        if self.surface.is_some() {
            if let Some(err) = self.pending_record_error.take() {
                return Err(err);
            }
            let Some(json) = self.pending_record.take() else {
                return Ok(RecordAnswer::default());
            };
            self.record_seq = self.record_seq.saturating_add(1);
            out.clear();
            out.push_str(&json);
            return Ok(RecordAnswer {
                sequence: Some(self.record_seq),
                refused: Vec::new(),
            });
        }
        self.inner.record(out)
    }

    fn state(&mut self, event: Event, at: WallTime) -> Result<(), Refusal> {
        self.inner.state(event, at)
    }

    fn pressure(&mut self, memory: Level, thermal: Level) {
        self.inner.pressure(memory, thermal);
    }

    fn replies(&mut self, replies: &[Reply]) {
        self.inner.replies(replies);
    }

    fn save(&mut self, at: WallTime) -> Result<Vec<u8>, Refusal> {
        self.inner.save(at)
    }
}

fn gamepad_button_from_index(index: u8) -> GamepadButton {
    match index {
        0 => GamepadButton::South,
        1 => GamepadButton::East,
        2 => GamepadButton::West,
        3 => GamepadButton::North,
        4 => GamepadButton::L1,
        5 => GamepadButton::R1,
        6 => GamepadButton::L2,
        7 => GamepadButton::R2,
        8 => GamepadButton::Select,
        9 => GamepadButton::Start,
        10 => GamepadButton::L3,
        11 => GamepadButton::R3,
        12 => GamepadButton::Up,
        13 => GamepadButton::Down,
        14 => GamepadButton::Left,
        15 => GamepadButton::Right,
        _ => GamepadButton::Home,
    }
}

fn gamepad_axis_from_index(index: u8) -> GamepadAxis {
    match index {
        0 => GamepadAxis::LeftX,
        1 => GamepadAxis::LeftY,
        2 => GamepadAxis::RightX,
        3 => GamepadAxis::RightY,
        4 => GamepadAxis::LeftTrigger,
        _ => GamepadAxis::RightTrigger,
    }
}
