//! Host-side input hub: connections, player assignments, ordered lifecycle
//! changes, raw event translation, axis shaping/quantization and prompt lookup.
use crate::bindings::{AxisConfig, BindingError, Bindings, EntryKind};
use crate::control::{channel, key_number, AXIS_BASE, BUTTON_BASE, POINTER_BASE};
use crate::control::{
    AxisSource, ConnectionId, Control, Device, DeviceKind, GamepadAxis, Prompt, RawEvent,
};
use crate::index::Index;
use exact_game_core::math::{round, sqrt};
use exact_game_core::{InputEvent, InputKind, Player, Pointer, PointerPhase, Tick};
use std::fmt;
/// The quantization step for a held axis component (`1 / 256`).
pub const AXIS_STEP: f32 = 1.0 / 256.0;
/// Quantizes an axis component to [`AXIS_STEP`] using software rounding.
pub fn quantize(v: f32) -> f32 {
    quantize_checked(v, true)
}
pub(crate) fn quantize_checked(v: f32, guard: bool) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    if guard && v.abs() >= 65536.0 {
        return v;
    }
    round(v * 256.0) / 256.0 + 0.0
}
/// Why a hub lifecycle call was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubError {
    DuplicateConnection(ConnectionId),
    UnknownConnection(ConnectionId),
    OutOfOrder(Tick, Tick),
    Bindings(BindingError),
}

impl fmt::Display for HubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bindings(error) => error.fmt(f),
            _ => crate::errors::display(self.clone().into_fragment(), f),
        }
    }
}

impl std::error::Error for HubError {}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubFault {
    LeakToOtherPlayer,
    SwapKeepsHeld,
    LostDropsReleases,
    LostDoubleRelease,
    SkipQuantize,
    SkipDeadZone,
    TagActionWithDevice,
    AcceptPast,
    RefusalMovesClock,
    RebindAll,
    WrongStep,
    ScanAll,
    RebindKeepsKind,
    ShareContact,
    DropLatch,
}

// A false down flag suppresses repeats until the physical up removes the entry.
#[derive(Clone, Debug)]
struct Conn(
    ConnectionId,
    Device,
    Option<Player>,
    Vec<(u16, bool)>,
    [f32; GamepadAxis::ALL.len()],
    Vec<(String, bool)>,
);

impl Conn {
    fn latch(&mut self, changed: impl Fn(u16) -> bool, discard: bool) {
        self.3.retain_mut(|(control, down)| {
            if changed(channel(*control)) {
                *down = false;
                !discard
            } else {
                true
            }
        });
    }
    fn release_all(&mut self, discard: bool) {
        self.latch(|_| true, discard);
        self.4.fill(0.0);
        self.5.retain_mut(|(_, down)| {
            *down = false;
            !discard
        });
    }
}

#[derive(Clone, Debug)]
struct PlayerState(Vec<usize>, Vec<usize>, Option<DeviceKind>);
type Contact = ((ConnectionId, u32), (Player, Pointer, bool));

/// Host-side bridge from raw device connections to player-scoped `InputEvent`s.
/// Each player/view has one logical pointer from down through up or cancel.
/// Competing contacts are suppressed until they end, even after the owner ends.
/// Simultaneous pointers require future logical slots; device ids never enter a world.
#[derive(Clone, Debug, Default)]
pub struct Hub {
    bindings: Bindings,
    conns: Vec<Conn>,
    players: Vec<(Player, PlayerState)>,
    contacts: Vec<Contact>,
    last_tick: Option<Tick>,
    #[cfg(debug_assertions)]
    fault: Option<HubFault>,
    index: Index,
    #[cfg(debug_assertions)]
    visits: std::cell::Cell<usize>,
}

impl Hub {
    pub fn new(bindings: Bindings) -> Self {
        Self {
            index: Index::new(&bindings),
            bindings,
            ..Default::default()
        }
    }
    #[cfg(debug_assertions)]
    pub fn binding_visits(&self) -> usize {
        self.visits.get()
    }
    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }
    pub fn player_of(&self, id: ConnectionId) -> Option<Player> {
        self.conns.iter().find(|c| c.0 == id)?.2
    }
    #[doc(hidden)]
    pub fn inject_fault(&mut self, _fault: HubFault) {
        #[cfg(debug_assertions)]
        {
            self.fault = Some(_fault);
        }
    }
    fn has_fault(&self, _fault: HubFault) -> bool {
        #[cfg(debug_assertions)]
        return self.fault == Some(_fault);
        #[cfg(not(debug_assertions))]
        false
    }
    fn order(&mut self, at: Tick) -> Result<(), HubError> {
        if let Some(last) = self
            .last_tick
            .filter(|l| at < *l && !self.has_fault(HubFault::AcceptPast))
        {
            return Err(HubError::OutOfOrder(at, last));
        }
        if self.has_fault(HubFault::RefusalMovesClock) {
            self.last_tick = Some(at);
        }
        Ok(())
    }
    fn conn_idx(&self, id: ConnectionId) -> Result<usize, HubError> {
        let i = self.conns.iter().position(|c| c.0 == id);
        i.ok_or(HubError::UnknownConnection(id))
    }
    fn state_mut(&mut self, player: Player) -> &mut PlayerState {
        let at = self
            .players
            .binary_search_by_key(&player, |e| e.0)
            .unwrap_or_else(|at| {
                self.players
                    .insert(at, (player, PlayerState(vec![], vec![], None)));
                at
            });
        &mut self.players[at].1
    }
    /// Joins a connection at `at` and assigns it to `player` or to none.
    pub fn join(
        &mut self,
        id: ConnectionId,
        device: Device,
        player: Option<Player>,
        at: Tick,
    ) -> Result<(), HubError> {
        self.order(at)?;
        if self.conns.iter().any(|c| c.0 == id) {
            return Err(HubError::DuplicateConnection(id));
        }
        self.last_tick = Some(at);
        let kind = device.kind;
        self.conns.push(Conn(
            id,
            device,
            player,
            vec![],
            [0.0; GamepadAxis::ALL.len()],
            vec![],
        ));
        if let Some(p) = player {
            self.state_mut(p).2 = Some(kind);
        }
        Ok(())
    }
    /// Reassigns a connection to another player (or none) at `at`, releasing what it held.
    pub fn reassign(
        &mut self,
        id: ConnectionId,
        player: Option<Player>,
        at: Tick,
    ) -> Result<Vec<InputEvent>, HubError> {
        self.order(at)?;
        let idx = self.conn_idx(id)?;
        self.last_tick = Some(at);
        let (old, kind) = (self.conns[idx].2, self.conns[idx].1.kind);
        let skip = self.has_fault(HubFault::SwapKeepsHeld);
        if !skip {
            let discard = self.has_fault(HubFault::DropLatch);
            self.conns[idx].release_all(discard);
        }
        self.conns[idx].2 = player;
        if let Some(p) = player {
            self.state_mut(p).2 = Some(kind);
        }
        if skip {
            return Ok(vec![]);
        }
        let mut out = self.end_contacts(id, at);
        out.extend(old.map_or_else(Vec::new, |p| self.sync(p, at)));
        Ok(out)
    }
    /// Removes a connection at `at` and releases everything it held.
    pub fn leave(&mut self, id: ConnectionId, at: Tick) -> Result<Vec<InputEvent>, HubError> {
        self.order(at)?;
        let idx = self.conn_idx(id)?;
        self.last_tick = Some(at);
        let p = self.conns.remove(idx).2;
        let mut out = self.end_contacts(id, at);
        out.extend(p.map_or_else(Vec::new, |p| self.sync(p, at)));
        Ok(out)
    }
    /// Replaces the bindings table at `at`, releasing actions whose bindings changed.
    pub fn rebind(&mut self, bindings: Bindings, at: Tick) -> Result<Vec<InputEvent>, HubError> {
        self.order(at)?;
        bindings.validate().map_err(HubError::Bindings)?;
        self.last_tick = Some(at);
        let rebind_all = self.has_fault(HubFault::RebindAll);
        if self.bindings == bindings && !rebind_all {
            return Ok(vec![]);
        }
        let discard = self.has_fault(HubFault::DropLatch);
        for c in &mut self.conns {
            let player = c.2;
            let changed = |number| {
                rebind_all
                    || self
                        .bindings
                        .entries
                        .iter()
                        .chain(&bindings.entries)
                        .any(|e| {
                            Some(e.0) == player
                                && e.2.channels().any(|s| s == number)
                                && !(self.bindings.entries.contains(e)
                                    && bindings.entries.contains(e))
                        })
            };
            c.latch(changed, discard);
            for axis in GamepadAxis::ALL {
                if changed(AXIS_BASE + *axis as u16) {
                    c.4[*axis as usize] = 0.0;
                }
            }
        }
        let mut out = Vec::new();
        let keeps_kind = self.has_fault(HubFault::RebindKeepsKind);
        let old = std::mem::replace(&mut self.index, Index::new(&bindings));
        for (player, st) in &mut self.players {
            let player = *player;
            for (ids, action) in [(&mut st.0, true), (&mut st.1, false)] {
                ids.retain_mut(|i| {
                    let target = &old.targets[*i];
                    if let Some(next) = self
                        .index
                        .target(player, &target.name)
                        .filter(|&n| keeps_kind || self.index.targets[n].action == action)
                    {
                        self.index.targets[next].value = target.value;
                        *i = next;
                        return true;
                    }
                    let kind = if action {
                        InputKind::Released(target.name.clone())
                    } else {
                        InputKind::Axis(target.name.clone(), [0.0; 2])
                    };
                    out.push(InputEvent { at, player, kind });
                    false
                });
            }
        }
        self.bindings = bindings;
        let ps: Vec<_> = self.players.iter().map(|e| e.0).collect();
        out.extend(ps.into_iter().flat_map(|p| self.sync(p, at)));
        Ok(out)
    }
    /// Translates a raw event; panics on a stale tick before changing state.
    pub fn raw(&mut self, id: ConnectionId, event: RawEvent, at: Tick) -> Vec<InputEvent> {
        let mut out = vec![];
        self.raw_into(id, event, at, &mut out);
        out
    }
    /// Translates a raw event as [`Hub::raw`] does, appending what it makes to
    /// `out`: a pointer's move allocates nothing once `out` has room.
    pub fn raw_into(
        &mut self,
        id: ConnectionId,
        event: RawEvent,
        at: Tick,
        out: &mut Vec<InputEvent>,
    ) {
        use {DeviceKind as K, RawEvent as R};
        if let Err(HubError::OutOfOrder(at, last)) = self.order(at) {
            crate::refusal::raw_out_of_order(at.0, last.0);
        }
        let Ok(idx) = self.conn_idx(id) else {
            return;
        };
        self.last_tick = Some(at);
        let (kind, player) = (self.conns[idx].1.kind, self.conns[idx].2);
        if let (K::Pointer, R::Pointer(_) | R::Motion(_) | R::Wheel(_) | R::WheelTravel(_)) =
            (kind, &event)
        {
            let Some(player) = player else { return };
            self.state_mut(player).2 = Some(kind);
            match event {
                R::Pointer(ptr) => return self.contact(id, player, ptr, at, out),
                R::Motion(delta) => {
                    return self.relative(
                        player,
                        crate::control::RelativeAxis::Motion,
                        delta.map(|v| v as f32 / 64.),
                        at,
                        out,
                    )
                }
                R::WheelTravel(delta) => {
                    return self.relative(
                        player,
                        crate::control::RelativeAxis::Wheel,
                        delta,
                        at,
                        out,
                    )
                }
                R::Wheel(delta) => return self.wheel(player, delta, at, out),
                _ => unreachable!(),
            }
        }
        let c = &mut self.conns[idx];
        let (number, digital) = match (kind, event) {
            (K::Keyboard, R::Key { code, down }) => {
                let Some(number) = key_number(&code) else {
                    if !down {
                        c.5.retain(|(name, _)| name != &code);
                    } else if !c.5.iter().any(|(name, _)| name == &code) {
                        c.5.push((code, true));
                    }
                    if let Some(p) = player {
                        self.state_mut(p).2 = Some(kind);
                    }
                    return;
                };
                (number, Some(down))
            }
            (K::Gamepad, R::GamepadButton { button, down }) => {
                (BUTTON_BASE + button as u16, Some(down))
            }
            (K::Pointer, R::PointerButton { button, down }) => {
                (POINTER_BASE + button as u16, Some(down))
            }
            (K::Gamepad, R::GamepadAxis { axis, value }) => {
                c.4[axis as usize] = if value.is_finite() {
                    clamp_f32(value, -1.0, 1.0)
                } else {
                    0.0
                };
                (AXIS_BASE + axis as u16, None)
            }
            _ => return,
        };
        if let Some(down) = digital {
            if !down {
                c.3.retain(|&(n, _)| n != number);
            } else if !c.3.iter().any(|&(n, _)| n == number) {
                c.3.push((number, true));
            }
        }
        let binding = player.and_then(|p| self.index.binding(p, channel(number)));
        let Some(player) = player else { return };
        self.state_mut(player).2 = Some(kind);
        let start = out.len();
        if let Some(binding) = binding {
            let target = self.update(binding);
            self.emit(target, at, out);
        }
        #[cfg(debug_assertions)]
        if self.has_fault(HubFault::TagActionWithDevice) {
            for e in &mut out[start..] {
                if let InputKind::Pressed(n) = &mut e.kind {
                    *n = format!("{}:{n}", self.conns[idx].1.name);
                }
            }
        }
        #[cfg(debug_assertions)]
        self.dup_fault(out, HubFault::LeakToOtherPlayer);
        let _ = start;
    }
    /// Whether connection `id` holds `control` down, as the hub last read it.
    pub fn down(&self, id: ConnectionId, control: &Control) -> bool {
        self.conns.iter().any(|c| {
            c.0 == id
                && match control.number() {
                    Some(number) => c.3.contains(&(number, true)),
                    None => {
                        c.5.iter()
                            .any(|(name, down)| *down && name == control.as_str())
                    }
                }
        })
    }
    /// Connection `id`'s `axis`, as the hub last read it: zero when it has none.
    pub fn axis(&self, id: ConnectionId, axis: GamepadAxis) -> f32 {
        let conn = self.conns.iter().find(|c| c.0 == id);
        conn.map_or(0.0, |c| c.4[axis as usize])
    }
    /// Whether connection `id` holds an active contact in `view`.
    pub fn has_contact(&self, id: ConnectionId, view: u32) -> bool {
        self.contacts
            .binary_search_by_key(&(id, view), |e| e.0)
            .is_ok()
    }
    /// What the hub holds, as the events that make it, stamped `at`: each player's
    /// actions down (`Pressed`) and axes away from zero (`Axis`), then each contact
    /// whose events it admits (`Pointer`, as last read).
    pub fn holding(&self, at: Tick) -> Vec<InputEvent> {
        let mut out = vec![];
        let mut push = |player, kind| out.push(InputEvent { at, player, kind });
        for &(player, ref state) in &self.players {
            let PlayerState(actions, axes, _) = state;
            for action in actions {
                push(
                    player,
                    InputKind::Pressed(self.index.targets[*action].name.clone()),
                );
            }
            for &id in axes {
                let target = &self.index.targets[id];
                push(player, InputKind::Axis(target.name.clone(), target.value));
            }
        }
        for &(_, (player, pointer, owned)) in &self.contacts {
            if owned {
                push(player, InputKind::Pointer(pointer));
            }
        }
        out
    }
    /// Lets go of `player`'s action `name` with no event, as a rebinding lets go of
    /// what it changes: each control bound to it reads as up until it is released
    /// and pressed again. For a host whose world does not hold what the hub does.
    pub fn let_go(&mut self, player: Player, name: &str) {
        let entries = &self.bindings.entries;
        let target = |e: &&crate::bindings::Entry| e.0 == player && e.1 == name;
        let channels: Vec<u16> = entries
            .iter()
            .filter(target)
            .flat_map(|e| e.2.channels())
            .collect();
        let discard = self.has_fault(HubFault::DropLatch);
        for conn in self.conns.iter_mut().filter(|c| c.2 == Some(player)) {
            conn.latch(|control| channels.contains(&control), discard);
        }
        drop(self.sync(player, self.last_tick.unwrap_or_default()));
    }
    /// Lets go of `player`'s active contact in `view` with no event. For a host
    /// whose world does not hold what the hub does.
    pub fn let_go_contact(&mut self, player: Player, view: u32) {
        self.contacts
            .retain(|((_, v), (p, _, _))| !(*p == player && *v == view));
    }
    /// Releases a lost connection once; panics on a stale tick before changing state.
    pub fn lost(&mut self, id: ConnectionId, at: Tick) -> Vec<InputEvent> {
        if let Err(HubError::OutOfOrder(at, last)) = self.order(at) {
            crate::refusal::lost_out_of_order(at.0, last.0);
        }
        let Ok(idx) = self.conn_idx(id) else {
            return vec![];
        };
        self.last_tick = Some(at);
        let p = self.conns.remove(idx).2;
        let mut out = self.end_contacts(id, at);
        let Some(p) = p else { return out };
        if self.has_fault(HubFault::LostDropsReleases) {
            return vec![];
        }
        out.extend(self.sync(p, at));
        #[cfg(debug_assertions)]
        self.dup_fault(&mut out, HubFault::LostDoubleRelease);
        out
    }
    fn contact(
        &mut self,
        id: ConnectionId,
        player: Player,
        ptr: Pointer,
        at: Tick,
        out: &mut Vec<InputEvent>,
    ) {
        let key = (id, ptr.view);
        let at_key = self.contacts.binary_search_by_key(&key, |e| e.0);
        let at_key = match at_key {
            Ok(at) => at,
            Err(at) if ptr.phase == PointerPhase::Down => {
                let owned = self.has_fault(HubFault::ShareContact)
                    || !self.contacts.iter().any(|(_, (p, pointer, owned))| {
                        *p == player && pointer.view == ptr.view && *owned
                    });
                self.contacts.insert(at, (key, (player, ptr, owned)));
                at
            }
            _ => return,
        };
        let (player, last, owned) = &mut self.contacts[at_key].1;
        *last = ptr;
        if *owned {
            out.push(InputEvent {
                at,
                player: *player,
                kind: InputKind::Pointer(ptr),
            });
        }
        if matches!(ptr.phase, PointerPhase::Up | PointerPhase::Cancel) {
            self.contacts.remove(at_key);
        }
    }
    fn end_contacts(&mut self, id: ConnectionId, at: Tick) -> Vec<InputEvent> {
        let mut out = Vec::new();
        self.contacts
            .retain_mut(|((connection, _), (player, pointer, owned))| {
                if *connection != id {
                    return true;
                }
                if *owned {
                    pointer.phase = PointerPhase::Cancel;
                    out.push(InputEvent {
                        at,
                        player: *player,
                        kind: InputKind::Pointer(*pointer),
                    });
                }
                false
            });
        out
    }
    #[cfg(debug_assertions)]
    fn dup_fault(&self, out: &mut Vec<InputEvent>, want: HubFault) {
        if self.fault != Some(want) {
            return;
        }
        let leak = want == HubFault::LeakToOtherPlayer;
        for i in 0..out.len() {
            let hit = matches!(out[i].kind, InputKind::Pressed(_) if leak)
                || matches!(out[i].kind, InputKind::Released(_) if !leak);
            if hit {
                let mut e = out[i].clone();
                e.player = Player(e.player.0.wrapping_add(u8::from(leak)));
                out.push(e);
            }
        }
    }
    /// The physical control and device kind bound to `action` (or axis) for `player`.
    pub fn prompt(&self, player: Player, action: &str) -> Option<Prompt> {
        let connected = |kind| {
            self.conns
                .iter()
                .any(|c| c.2 == Some(player) && c.1.kind == kind)
        };
        let last = self
            .players
            .iter()
            .find(|e| e.0 == player)
            .and_then(|e| e.1 .2)
            .filter(|k| connected(*k));
        let e = self
            .bindings
            .entries
            .iter()
            .filter(|e| e.0 == player && e.1 == action)
            .min_by_key(|e| {
                (
                    Some(e.2.device_kind()) != last,
                    !connected(e.2.device_kind()),
                )
            })?;
        Some(Prompt {
            kind: e.2.device_kind(),
            control: e.2.label(),
        })
    }
    fn sync(&mut self, player: Player, at: Tick) -> Vec<InputEvent> {
        for i in 0..self.bindings.entries.len() {
            if self.bindings.entries[i].0 == player {
                self.update(i);
            }
        }
        let mut out = vec![];
        for id in 0..self.index.targets.len() {
            if self.index.targets[id].player == player {
                self.emit(id, at, &mut out);
            }
        }
        out
    }
    fn pulse_binding(
        &self,
        player: Player,
        channel: u16,
    ) -> Option<(&crate::bindings::Entry, &crate::index::Target)> {
        let i = self.index.binding(player, channel)?;
        #[cfg(debug_assertions)]
        self.visit_binding();
        Some((&self.bindings.entries[i], self.index.bound_target(i)))
    }
    fn relative(
        &self,
        player: Player,
        source: crate::control::RelativeAxis,
        [x, down]: [f32; 2],
        at: Tick,
        out: &mut Vec<InputEvent>,
    ) {
        let Some((entry, target)) =
            self.pulse_binding(player, crate::control::MOTION + source as u16)
        else {
            return;
        };
        let EntryKind::Relative(_, cfg) = entry.2 else {
            unreachable!()
        };
        let y = -down;
        if x * x + y * y <= cfg.dead_zone * cfg.dead_zone {
            return;
        }
        let scaled = [x * cfg.scale, y * cfg.scale];
        let base = target.value;
        let value = [base[0] + scaled[0], base[1] + scaled[1]];
        if value != base && value.iter().all(|v| v.is_finite()) {
            for (at, v) in [(at, value), (Tick(at.0 + 1), base)] {
                out.push(InputEvent {
                    at,
                    player,
                    kind: InputKind::Axis(entry.1.clone(), v),
                });
            }
        }
    }
    fn wheel(&self, player: Player, [x, y]: [i32; 2], at: Tick, out: &mut Vec<InputEvent>) {
        use crate::control::{Wheel, WHEEL_BASE};
        for (v, negative, positive) in [(x, Wheel::Left, Wheel::Right), (y, Wheel::Up, Wheel::Down)]
        {
            if v == 0 {
                continue;
            }
            let direction = if v < 0 { negative } else { positive };
            let Some((entry, target)) = self.pulse_binding(player, WHEEL_BASE + direction as u16)
            else {
                continue;
            };
            if target.value[0] == 0.0 {
                for kind in [
                    InputKind::Pressed(entry.1.clone()),
                    InputKind::Released(entry.1.clone()),
                ] {
                    out.push(InputEvent { at, player, kind });
                }
            }
        }
    }
    #[cfg(debug_assertions)]
    fn visit_binding(&self) {
        if self.fault == Some(HubFault::ScanAll) {
            for _ in &self.bindings.entries {
                self.visits.set(self.visits.get() + 1);
            }
        }
        self.visits.set(self.visits.get() + 1);
    }
    fn update(&mut self, binding: usize) -> usize {
        #[cfg(debug_assertions)]
        self.visit_binding();
        let e = &self.bindings.entries[binding];
        let value = self.value(e.0, &e.2);
        self.index.update(binding, value)
    }
    fn emit(&mut self, id: usize, at: Tick, out: &mut Vec<InputEvent>) {
        let val = self.index.value(id);
        let target = &mut self.index.targets[id];
        let (player, action, prev) = (target.player, target.action, target.value);
        target.value = val;
        if prev.map(f32::to_bits) == val.map(f32::to_bits) {
            return;
        }
        let name = target.name.clone();
        let st = self.state_mut(player);
        let kind = if action {
            if val[0] != 0.0 {
                st.0.push(id);
                InputKind::Pressed(name)
            } else {
                st.0.retain(|&n| n != id);
                InputKind::Released(name)
            }
        } else {
            st.1.retain(|&n| n != id);
            if val != [0.0; 2] {
                st.1.push(id);
            }
            InputKind::Axis(name, val)
        };
        out.push(InputEvent { at, player, kind });
    }
    fn value(&self, player: Player, kind: &EntryKind) -> [f32; 2] {
        let (no_dz, p) = (self.has_fault(HubFault::SkipDeadZone), Some(player));
        let (mut best, mut best_sq) = ([0.0f32; 2], 0.0f32);
        let mut pick = |x: f32, y: f32, cfg: AxisConfig| {
            let dz = cfg.dead_zone * f32::from(!no_dz);
            let m = sqrt(x * x + y * y);
            if m <= dz || m == 0.0 {
                return;
            }
            let f = ((m.min(1.0) - dz) / (1.0 - dz) / m) * cfg.scale;
            let (vx, vy) = (x * f, y * f);
            let sq = vx * vx + vy * vy;
            if sq > best_sq {
                (best, best_sq) = ([vx, vy], sq);
            }
        };
        match kind {
            EntryKind::Relative(..) => return [0.0; 2],
            EntryKind::Axis(src, cfg) => {
                for c in &self.conns {
                    if c.2 == p && c.1.kind == DeviceKind::Gamepad {
                        let (x, y) = raw_gamepad(c, *src);
                        pick(x, y, *cfg);
                    }
                }
            }
            EntryKind::Composite(k, cfg) => {
                let dn = |i: usize| {
                    self.conns
                        .iter()
                        .any(|c| c.2 == p && c.3.contains(&(k[i], true))) as i32
                };
                pick((dn(3) - dn(2)) as f32, (dn(0) - dn(1)) as f32, *cfg);
            }
            EntryKind::Action(ctrl) => {
                return [
                    f32::from(
                        self.conns
                            .iter()
                            .any(|c| c.2 == p && c.3.contains(&(*ctrl, true))),
                    ),
                    0.0,
                ]
            }
        }
        #[cfg(debug_assertions)]
        match self.fault {
            Some(HubFault::SkipQuantize) => return best,
            Some(HubFault::WrongStep) => {
                return [
                    round(best[0] * 128.0) / 128.0,
                    round(best[1] * 128.0) / 128.0,
                ]
            }
            _ => {}
        }
        [quantize(best[0]), quantize(best[1])]
    }
}

use exact_game_core::data::refusal::clamp_f32;

fn raw_gamepad(c: &Conn, src: AxisSource) -> (f32, f32) {
    use GamepadAxis as G;
    let c01 = |a| clamp_f32(c.4[a as usize], 0.0, 1.0);
    match src.axes() {
        [G::LeftTrigger, G::RightTrigger] => (c01(G::RightTrigger) - c01(G::LeftTrigger), 0.0),
        [a @ (G::LeftTrigger | G::RightTrigger)] => (c01(*a), 0.0),
        [a, b] => (c.4[*a as usize], c.4[*b as usize]),
        [a] => (c.4[*a as usize], 0.0),
        _ => (0.0, 0.0),
    }
}
