//! The engine's world on the Android host (LLP 1183.014 N1, N6, N9, N14; E3).
//!
//! A registered game names the `HostedWorld` its argument object makes; the
//! mount runs it in `DeviceEvent`s, which [`posted`] makes from the adapter's
//! events. [`Readings`] keeps a bounded ring of what each frame (or, in a
//! development build, each tick) cost.

use crate::input::AndroidEvent;
use exact_android_shell::ViewFacts as ShellFacts;
use exact_game_host::{
    Event, Failed, Format, Frame, FrameAnswer, FrameClock, Input, Level, Made, RecordAnswer,
    Refusal, RegisterBundle, Reply, ViewFacts, WallTime, World,
};
use exact_game_hosted::{DeviceEvent, HostedWorld, VIEW};
use exact_game_mount::Posted;
use exact_game_session::{At, GamepadAxis, GamepadButton, Pad};
use std::{cell::RefCell, rc::Rc, time::Instant};

/// Makes a game's world from its launch's argument object and baked shader bundle.
pub type Hosted = fn(&str, Option<&[u8]>) -> Result<HostedWorld, Refusal>;

/// Makes a game's world from its launch's argument object, baked shader bundle,
/// optional baked multi-family asset bundle (`EXASBND1`), and live negotiated
/// GPU capabilities (LLP 1226.001 D1/D3, Z3).
pub type HostedWithAssets = fn(
    &str,
    Option<&[u8]>,
    Option<&[u8]>,
    exact_gpu_device::Capabilities,
) -> Result<HostedWorld, Refusal>;

/// A game the library can launch, by the name the launching intent's `game` extra gives.
#[derive(Clone, Copy)]
pub struct Registered {
    pub name: &'static str,
    pub hosted: Hosted,
    /// Optional 64-character hex SHA-256 digest pinning the complete `EXGSKEY1` + manifest
    /// shader bundle before `ShaderKeys::decode` (LLP 1225.000 D3, LLP 1225.001 D2).
    pub bundle_sha256: Option<&'static str>,
    /// Optional asset- and capability-aware world constructor for worlds that
    /// package a multi-family `EXASBND1` asset bundle (`assets = true`, LLP 1226.001 D3).
    pub hosted_with_assets: Option<HostedWithAssets>,
}

/// The game the launch names; a launch with no name takes the first registered
/// (LLP 1183.014 N1). An unknown name is refused by name.
pub fn chosen<'a>(games: &'a [Registered], name: Option<&str>) -> Result<&'a Registered, Refusal> {
    let found = match name {
        None => games.first(),
        Some(name) => games.iter().find(|game| game.name == name),
    };
    found.ok_or_else(|| {
        let known: Vec<_> = games.iter().map(|game| game.name).collect();
        Refusal(format!(
            "no game named {:?} in this library; fix: launch one of {known:?}",
            name.unwrap_or("")
        ))
    })
}

impl Registered {
    /// The mount's `Launch::make`. `prepare` runs on the fresh world before a
    /// kept envelope is loaded (an observer is installed there); with `readings`
    /// each frame's cost is kept in that ring.
    pub fn make<'a>(
        &self,
        bundle: Option<&'a [u8]>,
        readings: Option<Readings>,
        prepare: impl FnOnce(&mut HostedWorld) + 'a,
    ) -> impl FnOnce(&str, Option<&[u8]>, WallTime) -> Result<Made<DeviceEvent>, Refusal> + 'a {
        self.make_with(bundle, prepare, move |world| match readings {
            Some(readings) => readings.observe(world),
            None => world,
        })
    }

    /// `make`, forwarding an optional baked asset bundle and negotiated device
    /// capabilities into [`Self::hosted_with_assets`] when configured (LLP 1226.001 D3).
    pub fn make_with_assets<'a>(
        &self,
        bundle: Option<&'a [u8]>,
        assets: Option<&'a [u8]>,
        capabilities: exact_gpu_device::Capabilities,
        readings: Option<Readings>,
        prepare: impl FnOnce(&mut HostedWorld) + 'a,
    ) -> impl FnOnce(&str, Option<&[u8]>, WallTime) -> Result<Made<DeviceEvent>, Refusal> + 'a {
        self.make_with_all(
            bundle,
            assets,
            capabilities,
            prepare,
            move |world| match readings {
                Some(readings) => readings.observe(world),
                None => world,
            },
        )
    }

    /// `make`, with the world the mount runs given by `wrap` of the made one.
    pub fn make_with<'a>(
        &self,
        bundle: Option<&'a [u8]>,
        prepare: impl FnOnce(&mut HostedWorld) + 'a,
        wrap: impl FnOnce(Box<dyn World<DeviceEvent>>) -> Box<dyn World<DeviceEvent>> + 'a,
    ) -> impl FnOnce(&str, Option<&[u8]>, WallTime) -> Result<Made<DeviceEvent>, Refusal> + 'a {
        self.make_with_all(
            bundle,
            None,
            exact_gpu_device::Capabilities::default(),
            prepare,
            wrap,
        )
    }

    fn make_with_all<'a>(
        &self,
        bundle: Option<&'a [u8]>,
        assets: Option<&'a [u8]>,
        capabilities: exact_gpu_device::Capabilities,
        prepare: impl FnOnce(&mut HostedWorld) + 'a,
        wrap: impl FnOnce(Box<dyn World<DeviceEvent>>) -> Box<dyn World<DeviceEvent>> + 'a,
    ) -> impl FnOnce(&str, Option<&[u8]>, WallTime) -> Result<Made<DeviceEvent>, Refusal> + 'a {
        let hosted = self.hosted;
        let hosted_with_assets = self.hosted_with_assets;
        let bundle_sha256 = self.bundle_sha256;
        move |args, kept, now| {
            let mut world = match hosted_with_assets {
                Some(f) => f(args, bundle, assets, capabilities)?,
                None => hosted(args, bundle)?,
            };
            if let Some(hex) = bundle_sha256 {
                world = world.with_bundle_sha256_hex(hex)?;
            }
            prepare(&mut world);
            Ok(match world.into_made(kept, now)? {
                Made::Ready { world, occupancy } => Made::Ready {
                    world: wrap(world),
                    occupancy,
                },
                Made::SetAside {
                    fresh,
                    occupancy,
                    why,
                } => Made::SetAside {
                    fresh: wrap(fresh),
                    occupancy,
                    why,
                },
            })
        }
    }
}

/// The host's event as the engine's world reads it. A pointer is given in the
/// view's points at a ratio of one, so the adapter's division by the density is
/// the only conversion (LLP 1183.014 N6).
pub fn posted(event: AndroidEvent) -> Posted<DeviceEvent> {
    match event {
        AndroidEvent::Focus { at, wall, focused } => Posted::Focus { at, wall, focused },
        AndroidEvent::Pointer { at, phase, points } => Posted::Device {
            at,
            event: DeviceEvent::Pointer(At {
                view: VIEW,
                at: points.map(f64::from),
                origin: [0.0; 2],
                ratio: 1.0,
                phase,
            }),
        },
        AndroidEvent::PadRemoved { at, device } => Posted::Device {
            at,
            event: DeviceEvent::Pad(device as u32, Pad::Left),
        },
        AndroidEvent::Key { at, code, down } => Posted::Device {
            at,
            event: DeviceEvent::Key(code.into(), down),
        },
        AndroidEvent::PadButton {
            at,
            device,
            button,
            down,
        } => {
            let btn = gamepad_button_from_index(button);
            Posted::Device {
                at,
                event: DeviceEvent::Pad(device.max(0) as u32, Pad::Button(btn, down)),
            }
        }
        AndroidEvent::PadAxis {
            at,
            device,
            axis,
            value,
        } => {
            let ax = gamepad_axis_from_index(axis);
            Posted::Device {
                at,
                event: DeviceEvent::Pad(device.max(0) as u32, Pad::Axis(ax, value)),
            }
        }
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

/// The shell's derived facts as the interface states them: safe area from
/// left, top, right, bottom to top, right, bottom, left.
pub fn host_facts(facts: ShellFacts) -> ViewFacts {
    let [left, top, right, bottom] = facts.safe_area;
    ViewFacts {
        points: facts.points,
        scale: facts.density,
        safe: [top, right, bottom, left],
    }
}

/// What one frame cost (LLP 1183.014 N14): its `frame` call, and from that
/// call's start through the submission and poll the mount makes before it asks
/// for the record. `picture` is false for a frame that only uploads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameReading {
    pub index: u64,
    pub frame_ns: u64,
    pub through_submit_ns: u64,
    pub picture: bool,
}

/// A ring of the last `capacity` readings, allocated once: a warm frame or
/// tick writes one slot and allocates nothing. Older readings are overwritten
/// and counted.
pub struct Readings<T = FrameReading>(Rc<RefCell<Ring<T>>>);

impl<T> Clone for Readings<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

struct Ring<T> {
    slots: Vec<T>,
    capacity: usize,
    written: u64,
    /// Slots written, counted for the cost law (one per reading).
    #[cfg(debug_assertions)]
    writes: u64,
}

impl<T: Copy> Readings<T> {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self(Rc::new(RefCell::new(Ring {
            slots: Vec::with_capacity(capacity),
            capacity,
            written: 0,
            #[cfg(debug_assertions)]
            writes: 0,
        })))
    }

    pub(crate) fn push(&self, reading: T) {
        let mut ring = self.0.borrow_mut();
        let at = (ring.written % ring.capacity as u64) as usize;
        if at < ring.slots.len() {
            ring.slots[at] = reading;
        } else {
            ring.slots.push(reading);
        }
        ring.written += 1;
        #[cfg(debug_assertions)]
        {
            ring.writes += 1;
        }
    }

    /// The kept readings, oldest first.
    pub fn kept(&self) -> Vec<T> {
        let ring = self.0.borrow();
        let oldest = (ring.written % ring.capacity as u64) as usize;
        let (newer, older) = ring.slots.split_at(oldest.min(ring.slots.len()));
        [older, newer].concat()
    }

    /// Readings taken in all, and how many of them the ring no longer holds.
    pub fn counts(&self) -> (u64, u64) {
        let ring = self.0.borrow();
        (ring.written, ring.written - ring.slots.len() as u64)
    }

    /// Slots written since the ring was made.
    #[cfg(debug_assertions)]
    pub fn writes(&self) -> u64 {
        self.0.borrow().writes
    }
}

impl Readings {
    /// `world`, with each of its frames read into this ring.
    pub fn observe(self, world: Box<dyn World<DeviceEvent>>) -> Box<dyn World<DeviceEvent>> {
        Box::new(Observed {
            world,
            readings: self,
            began: None,
        })
    }
}

/// A world whose frames are read. It passes every call through unchanged.
struct Observed {
    world: Box<dyn World<DeviceEvent>>,
    readings: Readings,
    began: Option<(Instant, u64, bool)>,
}

impl World<DeviceEvent> for Observed {
    fn shaders(
        &mut self,
        format: Format,
        generation: u32,
        register: &mut RegisterBundle<'_>,
    ) -> Result<(), Refusal> {
        self.world.shaders(format, generation, register)
    }

    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        self.world.view(facts)
    }

    fn admit(&mut self, input: Input<'_, DeviceEvent>) -> Result<(), Refusal> {
        self.world.admit(input)
    }

    fn frame(&mut self, c: FrameClock, out: &mut Frame) -> Result<FrameAnswer, Failed> {
        let began = Instant::now();
        let answer = self.world.frame(c, out)?;
        let frame_ns = began.elapsed().as_nanos() as u64;
        // A frame that sends nothing is not submitted and is not read.
        if !out.commands.is_empty() || answer.picture.is_some() {
            self.began = Some((began, frame_ns, answer.picture.is_some()));
        }
        Ok(answer)
    }

    fn record(&mut self, out: &mut String) -> Result<RecordAnswer, Refusal> {
        // The mount asks for the record after it submits and polls a drawn frame.
        if let Some((began, frame_ns, picture)) = self.began.take() {
            let index = self.readings.0.borrow().written;
            self.readings.push(FrameReading {
                index,
                frame_ns,
                through_submit_ns: began.elapsed().as_nanos() as u64,
                picture,
            });
        }
        self.world.record(out)
    }

    fn state(&mut self, event: Event, at: WallTime) -> Result<(), Refusal> {
        self.world.state(event, at)
    }

    fn pressure(&mut self, memory: Level, thermal: Level) {
        self.world.pressure(memory, thermal)
    }

    fn replies(&mut self, replies: &[Reply]) {
        self.world.replies(replies)
    }

    fn save(&mut self, at: WallTime) -> Result<Vec<u8>, Refusal> {
        self.world.save(at)
    }
}
