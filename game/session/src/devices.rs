//! The rules between a device event and the inputs a world admits (LLP 1183.000 F3,
//! F5): player zero's keyboard and pointer and each gamepad as connections of one
//! hub under the game's bindings, the tick an event is stamped with, a pointer in
//! view units, what is held, the release when focus is lost, and the world restored
//! (a load, a rewind) reconciled with the hub. A host that takes device events
//! installs them ([`Session::devices`]); a page links none of it.
#[cfg(not(target_arch = "wasm32"))]
use crate::panicked;
#[cfg(any(test, all(target_arch = "wasm32", not(debug_assertions))))]
use crate::refusal::make_data;
use crate::{Refusal, Seed, Session};
pub use data::{At, DeviceEvent, Held, Pad};
use exact_game_core::{InputEvent, InputKind as K, Lens, Lifetime, Player, Pointer, Ray, ViewId};
use exact_game_core::{PointerPhase as Phase, Sim, Tick};
pub use exact_game_input::{AxisConfig, Bindings, GamepadAxis, GamepadButton, PointerButton};
use exact_game_input::{ConnectionId, Device, Hub, HubError, HubFault, RawEvent};
use std::any::Any;
#[cfg(not(target_arch = "wasm32"))]
use std::panic::{catch_unwind, AssertUnwindSafe};

mod data;
mod travel;
pub(crate) use travel::DeviceTurn;
use travel::{Sum, WheelTravel};

const KEYS: ConnectionId = ConnectionId(1);
const MOUSE: ConnectionId = ConnectionId(2);

/// Gamepad `index`'s connection, after the keyboard's and the pointer's.
fn pad(index: u32) -> ConnectionId {
    ConnectionId(3 + u64::from(index))
}

/// What a session that takes device events keeps: the hub, its bindings' digest,
/// what is held (the pads joined and the host's controls' actions among it), the
/// world's lifetime, and the seed.
struct Devices {
    hub: Hub,
    digest: u64,
    held: Vec<Held>,
    /// What the hub made of one event, reused so a pointer's move allocates nothing.
    out: Vec<InputEvent>,
    epoch: u32,
    locked: bool,
    wheel: bool,
    pending: bool,
    motion: [Sum; 2],
    scroll: Option<Box<WheelTravel>>,
    focused: bool,
    wants_pointer: bool,
    wants_wheel: bool,
    wants_wheel_travel: bool,

    world: Lifetime,
    /// Where a contact the hub no longer holds is cancelled: the pointer last read
    /// in each view, in this world's lifetime.
    pointers: Vec<Pointer>,
    /// The world was restored or the rules installed, and the two are not yet
    /// reconciled.
    due: bool,
    seed: Option<Seed>,
}

impl Devices {
    fn refresh_pointer_bindings(&mut self) {
        let bindings = self.hub.bindings();
        self.wants_pointer = bindings.wants_pointer(Player(0));
        self.wants_wheel = self.wheel && bindings.wants_wheel(Player(0));
        self.wants_wheel_travel = self.wheel && bindings.wants_wheel_travel(Player(0));
    }

    fn seeded(&self, seed: Seed) -> bool {
        cfg!(debug_assertions) && self.seed == Some(seed)
    }

    fn reset_hub(&mut self, at: Tick) {
        self.hub = Hub::new(self.hub.bindings().clone());
        self.held = vec![Held::Bindings(self.digest)];
        self.connect(KEYS, Device::keyboard("keys"), Player(0), at);
        self.connect(MOUSE, Device::pointer("mouse"), Player(0), at);
    }

    /// Starts empty with the same physical connections.
    fn restart(&mut self, at: Tick) {
        let previous = std::mem::take(&mut self.held);
        self.reset_hub(at);
        for joined in previous {
            if let Held::Pad(i, player) = joined {
                self.connect(pad(i), Device::gamepad("pad"), player, at);
                self.held.push(joined);
            }
        }
    }
    fn resume_controls(&mut self, at: Tick, mut held: Vec<Held>) {
        if self.seeded(Seed::ResumeKeepsActions) {
            held.extend(self.held.iter().filter(|h| h.action().is_some()).cloned());
        }
        self.reset_hub(at);
        let from = self.out.len();
        let as_read = self.seeded(Seed::ContactResumedAsRead);
        let one = self.seeded(Seed::PadsResumedOnePlayer);
        for held in held {
            let told = held.told(as_read);
            match held {
                Held::Bindings(_) => continue,
                Held::Pad(i, player) => {
                    let player = [player, Player(0)][usize::from(one)];
                    self.connect(pad(i), Device::gamepad("pad"), player, at);
                }
                Held::Contact(pointer) => self.read(pointer),
                _ => {}
            }
            self.held.push(held);
            if let Some((id, raw)) = told {
                self.hub.raw_into(id, raw, at, &mut self.out);
                // Only reconciliation may turn the restored levels into edges.
                if !self.seeded(Seed::ResumeAdmits) {
                    self.out.truncate(from);
                }
            }
        }
    }

    fn let_go(&mut self, player: Player, name: &str) {
        self.hub.let_go(player, name);
        self.held
            .retain(|held| player != Player(0) || held.action().map(String::as_str) != Some(name));
    }

    /// Admits at `at`, once, what takes the world (`Sim::holding`) to what the hub
    /// and the host's controls hold: a release, an axis's value, a contact's cancel
    /// where the pointer was last read in its view. Only a current physical
    /// sample can press an action missing from the save.
    fn reconcile(&mut self, world: Vec<InputEvent>, at: Tick, physical: bool) {
        let hub = self.hub.holding(at);
        let mut all = Vec::with_capacity(world.len() + hub.len());
        for event in world {
            if event.at <= at {
                all.push((false, event));
            }
        }
        for event in hub {
            all.push((true, event));
        }
        for name in self.held.iter().filter_map(Held::action) {
            all.push((true, pressed(at, name)));
        }
        exact_game_core::data::shared_sort_by(&mut all, |a, b| stream(&a.1).0.cmp(&stream(&b.1).0));
        use Seed::{ReconcilePresses as Presses, ReconcileSkipsAxes as Axes};
        let [presses, axes] = [Presses, Axes].map(|seed| self.seeded(seed));
        let contacts = self.seeded(Seed::ReconcileSkipsContacts);
        for events in all.chunk_by(|a, b| stream(&a.1).0 == stream(&b.1).0) {
            let last = |of_hub| events.iter().rev().find(|e| e.0 == of_hub);
            let value = |of_hub| last(of_hub).map_or([0.0; 2], |e| stream(&e.1).1);
            let (to, player) = (value(true), events[0].1.player);
            let kind = match &events[0].1.kind {
                _ if to.map(f32::to_bits) == value(false).map(f32::to_bits) => continue,
                K::Pressed(n) | K::Released(n) if to[0] == 0.0 => K::Released(n.clone()),
                K::Pressed(n) | K::Released(n) if physical || presses => K::Pressed(n.clone()),
                K::Pressed(n) | K::Released(n) => {
                    self.let_go(player, n);
                    continue;
                }
                K::Axis(n, _) if !axes => K::Axis(n.clone(), to),
                K::Pointer(p) if to[0] == 0.0 && !contacts => {
                    let read = self.pointers.iter().find(|read| read.view == p.view);
                    let mut cancel = *read.unwrap_or(p);
                    cancel.phase = Phase::Cancel;
                    K::Pointer(cancel)
                }
                K::Pointer(p) if to[0] != 0.0 => {
                    self.hub.let_go_contact(player, p.view);
                    continue;
                }
                _ => continue,
            };
            self.out.push(InputEvent { at, player, kind });
        }
        let (hub, as_read) = (&self.hub, self.seeded(Seed::ContactResumedAsRead));
        self.held
            .retain(|held| held.kept(hub) || (as_read && matches!(held, Held::Contact(_))));
    }

    fn connect(&mut self, id: ConnectionId, device: Device, player: Player, at: Tick) {
        let joined = self.hub.join(id, device, Some(player), at);
        joined.unwrap_or_else(|error| panic!("join each connection once in tick order: {error}"));
    }

    /// Keeps what a raw event of connection `id` leaves held, and gives the hub it.
    fn raw(&mut self, id: ConnectionId, raw: RawEvent, at: Tick) {
        if let RawEvent::Pointer(pointer) = &raw {
            let foreign = self
                .held
                .iter()
                .any(|held| matches!(held, Held::Contact(owner) if owner.view != pointer.view));
            if foreign && !self.seeded(Seed::ForeignContact) {
                self.read(*pointer);
                return;
            }
        }
        self.keep(id, &raw);
        let on_keys = id.0 > MOUSE.0 && self.seeded(Seed::PadOnKeys);
        let id = [id, KEYS][usize::from(on_keys)];
        let from = self.out.len();
        match self.seeded(Seed::RawAllocates) {
            true => self.out.extend(self.hub.raw(id, raw, at)),
            false => self.hub.raw_into(id, raw, at, &mut self.out),
        }
        self.arbitrate(from);
    }

    /// Drops from what was made since `from` each press and release of an action a
    /// control of the host's own holds: the world holds it until that control lets go.
    fn arbitrate(&mut self, from: usize) {
        let held = &self.held;
        if !held.iter().any(|h| h.action().is_some()) || self.seeded(Seed::ActionOwnedTwice) {
            return;
        }
        let mut at = 0;
        self.out.retain(|event| {
            at += 1;
            let name = match &event.kind {
                K::Pressed(n) | K::Released(n) if event.player == Player(0) => n,
                _ => return true,
            };
            at <= from || !held.iter().any(|h| h.action() == Some(name))
        });
    }

    /// A control of the host's own holds `name` or lets go of it: the world is
    /// pressed or released when no control bound to it holds it.
    fn action(&mut self, name: String, down: bool, at: Tick) {
        let ours = |held: &Held| held.action() == Some(&name);
        match (self.held.iter().any(ours), down) {
            (false, true) => self.held.push(Held::Action(name.clone())),
            (true, false) => self.held.retain(|held| !ours(held)),
            _ => return,
        }
        let holding = self.hub.holding(at);
        let bound = |e: &InputEvent| matches!(&e.kind, K::Pressed(n) if *n == name);
        if holding.iter().any(|e| e.player == Player(0) && bound(e)) {
            return;
        }
        let kind = match down {
            true => K::Pressed(name),
            false => K::Released(name),
        };
        self.out.push(InputEvent {
            at,
            player: Player(0),
            kind,
        });
    }

    /// Keeps what a raw event leaves held, as the hub keeps it: a contact from its
    /// first down, at its latest position, until it ends.
    fn keep(&mut self, id: ConnectionId, raw: &RawEvent) {
        let RawEvent::Pointer(pointer) = raw else {
            let Some((held, down)) = Held::read(id, raw) else {
                return;
            };
            let unheld = match held {
                Held::PadButton(..) => self.seeded(Seed::PadButtonsNotHeld),
                Held::PadAxis(..) => self.seeded(Seed::PadAxesNotHeld),
                _ => false,
            };
            if !unheld {
                self.held.retain(|h| !h.same(&held));
                if down {
                    self.held.push(held);
                }
            }
            return;
        };
        self.read(*pointer);
        // A contact belongs to its view; the seed that lets another view's
        // event through lets it reach the contact too.
        let any = self.seeded(Seed::ForeignContact);
        let at = self
            .held
            .iter()
            .position(|h| matches!(h, Held::Contact(c) if any || c.view == pointer.view));
        let pressed = self.seeded(Seed::ContactKeepsPress);
        match (at, pointer.phase) {
            (None, Phase::Down) => self.held.push(Held::Contact(*pointer)),
            (Some(at), Phase::Up | Phase::Cancel) => drop(self.held.remove(at)),
            (Some(at), _) if !pressed => self.held[at] = Held::Contact(*pointer),
            _ => {}
        }
    }

    /// Keeps `pointer` as the last read in its view.
    fn read(&mut self, pointer: Pointer) {
        let one = self.seeded(Seed::OnePointer);
        self.pointers
            .retain(|read| !one && read.view != pointer.view);
        self.pointers.push(pointer);
    }

    /// A gamepad's event: a refusal for a pad that joins twice or is not joined.
    fn pad(&mut self, index: u32, event: Pad, at: Tick) -> Result<(), Refusal> {
        let joined = self.held.iter().any(|h| h.pad() == Some(index));
        let raw = match event {
            Pad::Joined(_) if joined => return Err(pad_joined(index)),
            Pad::Joined(player) => {
                self.held.push(Held::Pad(index, player));
                self.connect(pad(index), Device::gamepad("pad"), player, at);
                return Ok(());
            }
            _ if !joined => return Err(pad_absent(index)),
            Pad::Left => {
                let kept = self.seeded(Seed::LeftPadHeld);
                self.held.retain(|h| kept || h.pad() != Some(index));
                let released = self.hub.leave(pad(index), at).map_err(hub_refused)?;
                self.release(released, Seed::LeaveForgets);
                return Ok(());
            }
            Pad::Button(button, down) => RawEvent::GamepadButton { button, down },
            Pad::Axis(axis, value) => RawEvent::GamepadAxis { axis, value },
        };
        self.raw(pad(index), raw, at);
        Ok(())
    }

    fn release(&mut self, released: Vec<InputEvent>, skip: Seed) {
        if !self.seeded(skip) {
            let from = self.out.len();
            self.out.extend(released);
            self.arbitrate(from);
        }
    }

    /// A loss of focus releases everything held, the host's controls' actions
    /// among it, each once; the pads stay joined.
    fn focus(&mut self, focused: bool, at: Tick) {
        if focused || self.seeded(Seed::FocusKeepsHeld) {
            return;
        }
        let from = self.out.len();
        let ids = self.held.iter().filter_map(|h| match h {
            Held::Pad(i, _) => Some(pad(*i)),
            _ => None,
        });
        for id in [KEYS, MOUSE].into_iter().chain(ids) {
            self.out.extend(self.hub.lost(id, at));
        }
        for name in self.held.iter().filter_map(Held::action) {
            let released = K::Released(name.clone());
            if !self.out[from..]
                .iter()
                .any(|e| e.player == Player(0) && e.kind == released)
            {
                self.out.push(InputEvent {
                    at,
                    player: Player(0),
                    kind: released,
                });
            }
        }
        self.withdraw();
        self.restart(at);
    }
}

/// Device rules under `bindings` for `sim`, holding nothing, and due to reconcile
/// `sim` with that: a world loaded before them may hold what no control does.
pub(crate) fn installed<const WHEEL: bool>(bindings: Bindings, sim: &Sim) -> Box<dyn Any> {
    let mut rules = Devices {
        digest: data::digest(&bindings),
        hub: Hub::new(bindings),
        held: vec![],
        out: vec![],
        world: sim.lifetime().clone(),
        epoch: 0,
        locked: false,
        wheel: WHEEL,
        pending: false,
        motion: Default::default(),
        scroll: None,
        focused: true,
        wants_pointer: false,
        wants_wheel: false,
        wants_wheel_travel: false,

        pointers: vec![],
        due: true,
        seed: None,
    };
    rules.refresh_pointer_bindings();
    rules.reset_hub(sim.tick());
    Box::new(rules)
}

/// Forgets what is held, as a load does (a seed of a device rebuilt).
#[cfg(debug_assertions)]
pub(crate) fn forget(s: &mut Session<impl crate::ViewStorage>) {
    let at = s.stamp();
    if let Ok(rules) = s.rules() {
        rules.restart(at);
    }
}

/// Replaces withdrawn rules and admits any due releases before the next tick.
pub(crate) fn restored<const WHEEL: bool, V: crate::ViewStorage>(
    s: &mut Session<V>,
    turn: DeviceTurn,
) -> Result<(), Refusal> {
    let (at, rules) = (s.stamp(), s.rules()?);
    if matches!(turn, DeviceTurn::Load) {
        return Ok(());
    }
    if matches!(turn, DeviceTurn::Withdraw) {
        rules.withdraw();
        return Ok(());
    }
    if matches!(turn, DeviceTurn::Replace) {
        rules.replace(at);
        return Ok(());
    }
    if matches!(turn, DeviceTurn::Rewind) {
        rules.replace(at);
    }
    s.admit()?;
    if matches!(turn, DeviceTurn::Advance) && !s.supplied && s.rules()?.pending {
        s.rules()?.flush_travel::<WHEEL>(at);
        s.admit()?;
    }
    Ok(())
}

/// Player zero pressing `name` at `at`.
fn pressed(at: Tick, name: &str) -> InputEvent {
    let kind = K::Pressed(name.into());
    InputEvent {
        at,
        player: Player(0),
        kind,
    }
}

/// The stream an input is of (a player's action, axis, or contact in a view) and
/// what it leaves there: an action or a contact 1 while held, an axis its value.
fn stream(event: &InputEvent) -> ((Player, u8, &str, u32), [f32; 2]) {
    let (p, held) = (event.player, |on: bool| [f32::from(u8::from(on)), 0.0]);
    let on = |c: &Pointer| !matches!(c.phase, Phase::Up | Phase::Cancel);
    match &event.kind {
        K::Pressed(n) => ((p, 0, n, 0), held(true)),
        K::Released(n) => ((p, 0, n, 0), held(false)),
        K::Axis(n, value) => ((p, 1, n, 0), *value),
        K::Pointer(c) => ((p, 2, "", c.view), held(on(c))),
        _ => ((p, 3, "", 0), held(false)),
    }
}

/// Sixty-fourths of a point, a half toward positive infinity as a page's
/// `Math.round` takes it; `away` rounds a half away from zero instead (a seed).
fn units(points: f64, away: bool) -> i32 {
    let (v, up) = (points * 64.0, |v: f64| v - v.floor() >= 0.5);
    [v.floor() + f64::from(u8::from(up(v))), v.round()][usize::from(away)] as i32
}

crate::refusal::refusals! { pub(crate),
    invalid_travel() = "E0194": "invalid pointer travel; fix: supply finite callback deltas within 2^53 units and a positive finite wheel distance";
    no_devices() = "E0180": "the session takes no device input; fix: install the game's bindings with `devices` first";
    pad_joined(index: u32) = "E0181": "gamepad {index} is joined; fix: leave it before it joins again";
    pad_absent(index: u32) = "E0182": "gamepad {index} is not joined; fix: join it first";
    bindings_refused(error: exact_game_core::data::refusal::Fragment) = "E0183": "{error}";
    axis_twice(index: u32, axis: &'static str) = "E0185": "resume data holds gamepad {index}'s axis {axis} at two values; fix: keep its last value alone";
    axis_unheld(index: u32, axis: &'static str) = "E0186": "resume data holds gamepad {index}'s axis {axis} at zero or at no number; fix: list an axis only while it is away from zero";
    contacts_two() = "E0187": "resume data holds two contacts; fix: keep the last, since the rules keep one";
    named_late() = "E0188": "resume data names its bindings after what they held, or twice; fix: name them once, first";
}

// What a page's rows of bindings are refused for (`exact_game_web::devices::rows`).
crate::refusal::refusals! { pub,
    wheel_unavailable() = "E0195": "the page has no wheel input; fix: bind a key or export pointer input with wheel support";
    binding_row(row: u32) = "E0193": "binding row {row} is neither a target and one control nor a target and four keys; fix: write an action and its control (`act KeyF`), or an axis and its keys up, down, left and right (`move KeyW KeyS KeyA KeyD`)";
}

fn hub_refused(error: HubError) -> Refusal {
    bindings_refused(error.into_fragment())
}

/// Bindings refused, carrying the input crate's refusal: its code, what it names
/// and its fix.
pub fn bindings_refusal(error: exact_game_input::BindingError) -> Refusal {
    bindings_refused(error.into_fragment())
}

impl<V: crate::ViewStorage> Session<V> {
    /// The device rules, following the world first: a load starts them over with
    /// the pads joined, and the loaded world is due to be reconciled.
    fn rules(&mut self) -> Result<&mut Devices, Refusal> {
        let (at, seed) = (self.stamp(), self.seed);
        let sim = self.sim.as_ref().expect("checked ready");
        let rules = self.devices.as_mut().ok_or_else(no_devices)?;
        let rules: &mut Devices = rules.downcast_mut().expect("the session's devices");
        rules.seed = seed;
        if rules.world != *sim.lifetime() && !rules.seeded(Seed::LoadKeepsDevices) {
            rules.world = sim.lifetime().clone();
            rules.pointers.clear();
            rules.replace(at);
        }
        Ok(rules)
    }

    /// The device rules, if they are of the world there is now.
    fn rules_ref(&self) -> Option<&Devices> {
        let rules: &Devices = self.devices.as_ref()?.downcast_ref()?;
        let sim = self.sim.as_ref()?;
        (rules.world == *sim.lifetime()).then_some(rules)
    }

    /// The tick a device event is admitted at: the next to run.
    fn stamp(&self) -> Tick {
        let next = self.sim.as_ref().expect("checked ready").tick().0;
        Tick(next + u64::from(self.seeded(Seed::StampLate)))
    }

    /// Admits what the hub made of an event, at the tick it was stamped with, and
    /// then, if the world is due, what reconciling it with the hub makes. While a tape
    /// supplies the world's inputs it admits nothing, and the world stays due.
    fn admit(&mut self) -> Result<(), Refusal> {
        self.admit_controls(false)
    }

    fn admit_controls(&mut self, physical: bool) -> Result<(), Refusal> {
        if self.supplied && !self.seeded(Seed::SupplyReconciles) {
            self.rules()?.out.clear();
            return Ok(());
        }
        let mut refused = None;
        loop {
            let mut out = std::mem::take(&mut self.rules()?.out);
            for event in out.drain(..) {
                // A refused press must not claim the action in the hub or
                // discard subsequent releases, including during a restore.
                if let K::Pressed(name) = &event.kind {
                    if let Err(error) = self.queue(event.clone()) {
                        let rules = self.rules()?;
                        rules.let_go(event.player, name);
                        rules.held.retain(|h| h.kept(&rules.hub));
                        refused.get_or_insert(error);
                        continue;
                    }
                } else {
                    self.queue(event)?;
                }
                self.nudged = true;
            }
            let (at, rules) = (self.stamp(), self.rules()?);
            rules.out = out;
            if !std::mem::take(&mut rules.due) {
                return refused.map_or(Ok(()), Err);
            }
            #[cfg(exact_game_two_contacts)]
            {
                let cancels = self.sim_mut().contact_cancellations();
                self.rules()?.out.extend(cancels);
            }
            let world = self.sim.as_ref().expect("checked ready").holding();
            self.rules()?.reconcile(world, at, physical);
        }
    }

    /// Installs the device rules under `bindings`, the game's statement of them:
    /// from now on the session takes device events, and nothing is held, so what
    /// the world holds is reconciled with that by the next resume, device event or
    /// tick. A session none are installed on refuses every device event.
    pub fn devices(&mut self, bindings: Bindings) -> Result<(), Refusal> {
        self.devices_with_wheel::<true>(bindings)
    }

    /// Installs bindings for a host whose exports determine whether wheel travel can arrive.
    pub fn devices_with_wheel<const WHEEL: bool>(
        &mut self,
        bindings: Bindings,
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            let sim = s.sim.as_ref().expect("checked ready");
            s.devices = Some(installed::<WHEEL>(bindings, sim));
            s.restored = Some(restored::<WHEEL, V>);
            if s.seeded(Seed::HubScansAll) {
                s.rules()?.hub.inject_fault(HubFault::ScanAll);
            }
            s.rules()?.due &= !s.seeded(Seed::InstalledSettled);
            Ok(())
        })
    }

    /// Admits what a device event means under the bindings, stamped with the next
    /// tick. Refuses an event when no device rules are installed, a pad that joins
    /// twice, and an event of a pad not joined.
    // Each page export supplies one variant. Inline the dispatch so its module
    // links only the travel capabilities its exports can send.
    #[inline(always)]
    pub fn device(&mut self, event: DeviceEvent) -> Result<(), Refusal> {
        match event {
            DeviceEvent::Motion(v) => self.travel::<false, false>(v, 1.0),
            DeviceEvent::Wheel(v) => self.travel::<true, false>(v, 1.0),
            event => self.control(event),
        }
    }

    /// Hosts may first see a pad through a sample. A replacement can discard a
    /// queued connection change, so use the session's current connections when
    /// delivering the sample. Explicit device scripts still use strict `device`.
    pub fn host_pad(&mut self, index: u32, event: Pad) -> Result<(), Refusal> {
        self.healthy()?;
        let joined = self.held().iter().any(|h| h.pad() == Some(index));
        match event {
            Pad::Joined(_) if joined => return Ok(()),
            Pad::Left if !joined => return Ok(()),
            Pad::Button(..) | Pad::Axis(..) if !joined => {
                self.device(DeviceEvent::Pad(index, Pad::Joined(Player(0))))?;
            }
            _ => {}
        }
        self.device(DeviceEvent::Pad(index, event))
    }

    /// Admits physical wheel displacement against one line's distance. Refuses
    /// nonfinite travel and a nonpositive or nonfinite distance while captured.
    pub fn wheel_pixels(&mut self, delta: [f64; 2], distance: f64) -> Result<(), Refusal> {
        self.travel::<true, false>(delta, distance)
    }

    /// Adds a host control's rightward and downward displacement to the
    /// PointerMotion binding for this tick. It grants no mouse capture.
    pub fn virtual_motion(&mut self, delta: [f64; 2]) -> Result<(), Refusal> {
        self.travel::<false, true>(delta, 1.0)
    }

    fn travel<const WHEEL: bool, const VIRTUAL: bool>(
        &mut self,
        delta: [f64; 2],
        distance: f64,
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.run_resume_before_input()?;
            if !s.supplied && !s.sim_mut().is_paused() {
                let rules = s.rules()?;
                if !(rules.locked || VIRTUAL && rules.focused && rules.wants_pointer) {
                    return Ok(());
                }
                if WHEEL {
                    if !rules.wheel {
                        return Err(wheel_unavailable());
                    }
                    rules.scroll.get_or_insert_default().add(
                        delta,
                        distance,
                        rules.wants_wheel_travel,
                    )?;
                } else {
                    travel::checked(delta)?;
                    for (sum, value) in rules.motion.iter_mut().zip(delta) {
                        sum.add(value);
                    }
                }
                rules.pending |= delta != [0.; 2];
                s.nudged |= rules.pending;
            }
            Ok(())
        })
    }

    fn control(&mut self, event: DeviceEvent) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.run_resume_before_input()?;
            if s.rules()?.due && !s.supplied {
                s.admit()?;
            }
            let at = s.stamp();
            let (id, raw) = match event {
                DeviceEvent::Key(code, down) => (KEYS, RawEvent::Key { code, down }),
                DeviceEvent::Button(button, down) => {
                    (MOUSE, RawEvent::PointerButton { button, down })
                }
                #[cfg(exact_game_two_contacts)]
                DeviceEvent::Contact(slot, sample) => {
                    if s.rules()?.focused && !s.supplied {
                        let p = s.pointer(sample)?;
                        s.queue(InputEvent {
                            at,
                            player: Player(0),
                            kind: K::Contact(slot, p),
                        })?;
                        s.nudged = true;
                    }
                    return Ok(());
                }
                DeviceEvent::Pointer(pointer) => (MOUSE, RawEvent::Pointer(s.pointer(pointer)?)),
                DeviceEvent::PointerLock(on) => {
                    let playing = !s.sim_mut().is_paused() && !s.supplied;
                    let rules = s.rules()?;
                    rules.locked = on && playing && rules.focused && rules.wants_pointer;
                    if !rules.locked {
                        rules.withdraw();
                    }
                    return Ok(());
                }
                DeviceEvent::Motion(_) | DeviceEvent::Wheel(_) => {
                    unreachable!()
                }
                DeviceEvent::Focus(focused) => {
                    s.rules()?.focused = focused;
                    if !focused {
                        s.rules()?.locked = false;
                    }
                    s.rules()?.focus(focused, at);
                    #[cfg(exact_game_two_contacts)]
                    if !focused && !s.supplied {
                        let cancels = s.sim_mut().contact_cancellations();
                        s.rules()?.out.extend(cancels);
                    }
                    return s.admit();
                }
                DeviceEvent::Pad(index, event) => {
                    s.rules()?.pad(index, event, at)?;
                    return s.admit();
                }
                DeviceEvent::Action(name, down) => {
                    s.rules()?.action(name, down, at);
                    return s.admit();
                }
            };
            s.rules()?.raw(id, raw, at);
            s.admit()
        })
    }

    /// The pointer in sixty-fourths of a point of its view, from the view's size.
    fn pointer(&self, at: At) -> Result<Pointer, Refusal> {
        let seat = self.seat(at.view)?;
        let away = self.seeded(Seed::PointerRoundsAway);
        let points = |i: usize| (at.at[i] - at.origin[i]) / at.ratio;
        let size = [seat.size.width, seat.size.height];
        let ray = self.ray(at.view, [points(0), points(1)], size);
        Ok(Pointer {
            position: [0, 1].map(|i| units(points(i), away)),
            view_size: size.map(|v| units(f64::from(v), away) as u32),
            view: at.view.0,
            phase: at.phase,
            ray,
        })
    }

    /// The world ray through a point of a view, in points, from the camera the
    /// view last stepped to: from the eye (or, through an orthographic lens, the
    /// point on the camera's plane) along its unit direction, each component in
    /// 65,536ths. None before the view has a camera.
    fn ray(&self, view: ViewId, at: [f64; 2], size: [f32; 2]) -> Option<Ray> {
        use exact_game_core::math::{round, tan, Vec3};
        let (camera, _) = self.view(view).ok()?.camera()?;
        let x = (2.0 * at[0] / f64::from(size[0]) - 1.0) as f32;
        let rows = [1.0, -1.0][usize::from(self.seeded(Seed::RayUpsideDown))];
        let y = (rows * (1.0 - 2.0 * at[1] / f64::from(size[1]))) as f32;
        let aspect = size[0] / size[1];
        let (from, toward) = match camera.lens {
            Lens::Perspective { fov_y, shift, .. } => {
                let t = tan(fov_y * 0.5);
                let toward = Vec3::new((x - shift.x) * t * aspect, (y - shift.y) * t, -1.0);
                (Vec3::ZERO, toward)
            }
            Lens::Orthographic { height, shift, .. } => {
                let half = height * 0.5;
                let from = Vec3::new((x - shift.x) * half * aspect, (y - shift.y) * half, 0.0);
                (from, Vec3::new(0.0, 0.0, -1.0))
            }
            _ => return None,
        };
        let pose = camera.pose;
        let from = pose.translation + pose.rotation.rotate(from);
        let toward = pose.rotation.rotate(toward).normalize_or_zero();
        let q = |v: Vec3| [v.x, v.y, v.z].map(|c| round(c * 65_536.0) as i32);
        Some(Ray {
            origin: q(from),
            direction: q(toward),
        })
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn rebind_seeded_refusal(&mut self, bindings: Bindings) -> Result<(), Refusal> {
        self.rebind_with(bindings, true)
    }
    /// Replaces the bindings at the next tick, admitting there the releases of what
    /// they no longer bind as it was. Refuses bindings that overlap.
    pub fn rebind(&mut self, bindings: Bindings) -> Result<(), Refusal> {
        self.rebind_with(bindings, false)
    }
    fn rebind_with(&mut self, bindings: Bindings, _fault: bool) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.run_resume_before_input()?;
            let (at, rules) = (s.stamp(), s.rules()?);
            let released = rules.hub.rebind(bindings, at).map_err(|error| {
                #[cfg(debug_assertions)]
                if _fault {
                    use exact_game_core::data::refusal::Fragment;
                    let error = error.into_fragment();
                    return bindings_refused(Fragment::new(
                        format!("refused: {error}"),
                        error.data.code,
                        error.data.arguments,
                    ));
                }
                hub_refused(error)
            })?;
            rules.refresh_pointer_bindings();
            if !rules.wants_pointer {
                rules.withdraw();
            }
            rules.digest = data::digest(rules.hub.bindings());
            rules.held[0] = Held::Bindings(rules.digest);
            rules.release(released, Seed::RebindDropsReleases);
            let (hub, axes) = (&rules.hub, rules.seeded(Seed::RebindKeepsAxes));
            let axis = |held: &Held| axes && matches!(held, Held::PadAxis(..));
            rules.held.retain(|held| held.kept(hub) || axis(held));
            s.admit()
        })
    }

    /// What the rules hold, each as they last read it; none when no rules are
    /// installed.
    pub fn held(&self) -> &[Held] {
        let held = self.rules_ref().map_or(&[][..], |rules| &rules.held);
        // The seed ends the list at the first action a host's control holds.
        let unheld = |h: &Held| self.seeded(Seed::ActionsUnheld) && h.action().is_some();
        &held[..held.iter().position(unheld).unwrap_or(held.len())]
    }

    /// The current device bindings, when this world has installed device rules.
    pub fn device_bindings(&self) -> Option<&Bindings> {
        self.rules_ref().map(|rules| rules.hub.bindings())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn settings_bindings(&self) -> Option<Bindings> {
        self.device_bindings().cloned()
    }

    /// Starts the rules over with controls supplied by the caller (the
    /// actions the host's controls hold among them, which replace those held before)
    /// and reconciles the world with them: under the same bindings nothing is admitted.
    /// Data made under other bindings tells them nothing, so at the next tick what
    /// the world holds is released, its contact cancelled where the data has it
    /// and its axes zeroed. Refuses contradictory data before changing anything.
    pub fn resume(&mut self, held: Vec<Held>) -> Result<(), Refusal> {
        self.resume_controls(held, false)
    }

    /// Apply a fresh host sample across world replacement. Press only actions
    /// absent from the saved world, even if several controls hold one action.
    pub fn resume_physical(&mut self, held: Vec<Held>) -> Result<(), Refusal> {
        self.resume_controls(held, true)
    }

    fn resume_controls(&mut self, held: Vec<Held>, physical: bool) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            if !s.seeded(Seed::ResumeDataUnchecked) {
                data::check(&held)?;
            }
            let (at, rules) = (s.stamp(), s.rules()?);
            rules.withdraw();
            let other = matches!(held.first(), Some(Held::Bindings(d)) if *d != rules.digest);
            if other && !rules.seeded(Seed::ResumeIgnoresBindings) {
                for held in &held {
                    if let Held::Contact(pointer) = held {
                        rules.read(*pointer);
                    }
                }
                rules.restart(at);
            } else {
                rules.resume_controls(at, held);
            }
            rules.due = true;
            s.withdraw_if_paused()?;
            s.admit_controls(physical)
        })
    }
}

pub use exact_game_input::POINTER_MOTION;
