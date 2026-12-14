//! Plain-data bindings table by player, with validation and a canonical text form.
use crate::control::RelativeAxis;
use crate::control::{
    channel, control_kind, control_name, key_number, AxisSource, Control, DeviceKind, AXIS_BASE,
};
#[cfg(not(any(
    exact_delivery_refusals,
    exact_input_delivery_refusals,
    all(target_arch = "wasm32", not(debug_assertions))
)))]
use crate::control::{nearest_controls, MAX_CONTROL_NAME};
use exact_game_core::data::shared_sort_by;
use exact_game_core::Player;
use std::fmt::{self, Write as _};
/// Dead zone and scale for an axis binding.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisConfig {
    pub dead_zone: f32,
    /// Nonzero, finite, in [-1024, 1024].
    pub scale: f32,
}
/// Named four-key composite layouts in `[up, down, left, right]` order.
pub struct Composite;
impl Composite {
    /// The conventional W, S, A and D directional keys.
    pub const fn wasd() -> [&'static str; 4] {
        ["KeyW", "KeyS", "KeyA", "KeyD"]
    }
}
impl Default for AxisConfig {
    fn default() -> Self {
        Self {
            dead_zone: 0.0,
            scale: 1.0,
        }
    }
}
impl AxisConfig {
    pub fn new(dead_zone: f32, scale: f32) -> Result<Self, BindingError> {
        let dead_zone = dead_zone + 0.0;
        let c = Self { dead_zone, scale };
        c.validate()?;
        Ok(c)
    }
    pub(crate) fn validate(&self) -> Result<(), BindingError> {
        self.validate_limit(1024.0)
    }
    pub(crate) fn validate_limit(&self, limit: f32) -> Result<(), BindingError> {
        let (dz, sc) = (self.dead_zone, self.scale);
        if !dz.is_finite() || !(0.0..1.0).contains(&dz) {
            return Err(BindingError::InvalidAxis(true, dz.to_bits()));
        }
        if !sc.is_finite() || sc == 0.0 || sc.abs() > limit {
            return Err(BindingError::InvalidAxis(false, sc.to_bits()));
        }
        Ok(())
    }
}
/// Why a bindings table or text form was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingError {
    UnknownControl(String),
    Ambiguous(Player, String, String, String, String),
    InvalidAxis(bool, u32),
    InvalidTarget(String),
    Parse(usize, String),
}
impl fmt::Display for BindingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownControl(c) => format_unknown_control(f, c, false),
            _ => crate::errors::display(self.clone().into_fragment(), f),
        }
    }
}

impl std::error::Error for BindingError {}

#[cfg(all(test, debug_assertions))]
pub(crate) struct SeededUnknownControl(String);

#[cfg(all(test, debug_assertions))]
impl BindingError {
    pub(crate) fn seeded_without_suggestion(self) -> SeededUnknownControl {
        let Self::UnknownControl(name) = self else {
            panic!("seed only applies to an unknown control")
        };
        SeededUnknownControl(name)
    }
}

#[cfg(all(test, debug_assertions))]
impl fmt::Display for SeededUnknownControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_unknown_control(f, &self.0, true)
    }
}

fn format_unknown_control(
    f: &mut fmt::Formatter<'_>,
    name: &str,
    _suppress_suggestion: bool,
) -> fmt::Result {
    #[cfg(any(
        exact_delivery_refusals,
        exact_input_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    ))]
    {
        let _ = f;
        crate::refusal::unknown_control(name.to_owned());
    }
    #[cfg(not(any(
        exact_delivery_refusals,
        exact_input_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    )))]
    {
        if name.is_empty() {
            return f.write_str("unknown physical control is empty; use a listed control name");
        }
        if name.len() > MAX_CONTROL_NAME {
            return write!(
                f,
                "unknown physical control name is {} bytes; use at most {MAX_CONTROL_NAME} bytes",
                name.len()
            );
        }
        if _suppress_suggestion {
            return write!(
                f,
                "unknown physical control `{name}`; use a listed control name"
            );
        }
        let nearest = nearest_controls(name);
        write!(
            f,
            "unknown physical control `{name}`; use one of `{}`, `{}`, `{}`",
            nearest[0], nearest[1], nearest[2]
        )
    }
}
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingsFault {
    AcceptUnknown,
    AcceptAmbiguous,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EntryKind {
    Action(u16),
    Axis(AxisSource, AxisConfig),
    Relative(RelativeAxis, AxisConfig),
    Composite([u16; 4], AxisConfig),
}
impl EntryKind {
    pub(crate) fn channels(&self) -> impl Iterator<Item = u16> {
        let mut numbers = [u16::MAX; 4];
        match self {
            Self::Relative(source, _) => numbers[0] = crate::control::MOTION + *source as u16,
            Self::Action(c) => numbers[0] = channel(*c),
            Self::Axis(s, _) => {
                for (slot, a) in numbers.iter_mut().zip(s.axes()) {
                    *slot = AXIS_BASE + *a as u16;
                }
            }
            Self::Composite(k, _) => numbers = *k,
        }
        numbers.into_iter().take_while(|&n| n != u16::MAX)
    }
    pub(crate) fn device_kind(&self) -> DeviceKind {
        match self {
            Self::Relative(..) => DeviceKind::Pointer,
            Self::Action(c) => control_kind(*c),
            Self::Axis(..) => DeviceKind::Gamepad,
            Self::Composite(..) => DeviceKind::Keyboard,
        }
    }
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Relative(source, _) => source.as_str().into(),
            Self::Action(c) => control_name(*c).into(),
            Self::Axis(s, _) => s.as_str().into(),
            Self::Composite(k, _) => k.map(control_name).join("/"),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry(pub Player, pub String, pub EntryKind);
/// Plain-data table of physical-control bindings scoped by player.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bindings {
    pub(crate) entries: Vec<Entry>,
}
pub(crate) fn check_target(s: &str) -> Result<(), BindingError> {
    if s.is_empty() || s.bytes().any(|b| !b.is_ascii_graphic() || b == b'#') {
        return Err(BindingError::InvalidTarget(s.into()));
    }
    Ok(())
}
fn parse_keys(keys: [&str; 4], loose: bool) -> Result<[u16; 4], BindingError> {
    let mut numbers = [0; 4];
    for (at, name) in keys.into_iter().enumerate() {
        numbers[at] = key_number(name)
            .or(loose.then_some(0))
            .ok_or_else(|| BindingError::UnknownControl(name.into()))?;
    }
    Ok(numbers)
}
fn parse_opts(tokens: &[&str], line: usize) -> Result<AxisConfig, BindingError> {
    let pe = |m: String| BindingError::Parse(line, m);
    let mut c = AxisConfig::default();
    for tok in tokens {
        let (k, v) = tok.split_once('=').ok_or_else(|| pe((*tok).into()))?;
        let n: f32 = v.parse().map_err(|_| pe(format!("bad `{v}`")))?;
        match k {
            "dead_zone" => c.dead_zone = n + 0.0,
            "scale" => c.scale = n,
            _ => return Err(pe(format!("unknown `{k}`"))),
        }
    }
    c.validate()?;
    Ok(c)
}
impl Bindings {
    pub fn new() -> Self {
        Self::default()
    }
    /// Parses bindings from text; refuses unknown controls and ambiguous pairs.
    pub fn parse(text: &str) -> Result<Self, BindingError> {
        Self::parse_inner(text, None)
    }
    #[doc(hidden)]
    pub fn parse_seeded(text: &str, fault: BindingsFault) -> Result<Self, BindingError> {
        Self::parse_inner(text, Some(fault))
    }
    fn parse_inner(text: &str, _fault: Option<BindingsFault>) -> Result<Self, BindingError> {
        #[cfg(debug_assertions)]
        let loose = _fault == Some(BindingsFault::AcceptUnknown);
        #[cfg(not(debug_assertions))]
        let loose = false;
        let mut out = Self::new();
        for (i, raw) in text.lines().enumerate() {
            let (line, s) = (i + 1, raw.split('#').next().unwrap_or("").trim());
            let pe = |m: String| BindingError::Parse(line, m);
            if s.is_empty() {
                continue;
            }
            let t: Vec<&str> = s.split_whitespace().collect();
            if t.len() < 4 {
                return Err(pe("too few tokens".into()));
            }
            let p = t[0].strip_prefix('p').and_then(|x| x.parse().ok());
            let player = Player(p.ok_or_else(|| pe(format!("bad player `{}`", t[0])))?);
            check_target(t[2])?;
            let kind = match t[1] {
                "action" if t.len() == 4 => EntryKind::Action(
                    Control::parse(t[3])
                        .map(|c| c.number().unwrap())
                        .or_else(|e| loose.then_some(0).ok_or(e))?,
                ),
                "axis" => {
                    if let Some(source) = RelativeAxis::parse(t[3]) {
                        EntryKind::Relative(source, parse_opts(&t[4..], line)?)
                    } else {
                        let src =
                            AxisSource::parse(t[3]).or(loose.then_some(AxisSource::LeftStick));
                        let src = src.ok_or_else(|| BindingError::UnknownControl(t[3].into()))?;
                        EntryKind::Axis(src, parse_opts(&t[4..], line)?)
                    }
                }
                "composite" if t.len() >= 7 => EntryKind::Composite(
                    parse_keys([t[3], t[4], t[5], t[6]], loose)?,
                    parse_opts(&t[7..], line)?,
                ),
                other => return Err(pe(format!("invalid `{other}`"))),
            };
            out.entries.push(Entry(player, t[2].into(), kind));
        }
        shared_sort_by(&mut out.entries, compare);
        #[cfg(debug_assertions)]
        let check = _fault != Some(BindingsFault::AcceptAmbiguous);
        #[cfg(not(debug_assertions))]
        let check = true;
        if check {
            out.validate()?;
        }
        Ok(out)
    }
    fn insert(&mut self, e: Entry) -> Result<&mut Self, BindingError> {
        self.insert_checked(e, true)
    }
    pub(crate) fn insert_checked(
        &mut self,
        e: Entry,
        check: bool,
    ) -> Result<&mut Self, BindingError> {
        if check {
            check_target(&e.1)?;
        }
        let at = self.entries.partition_point(|old| compare(old, &e).is_lt());
        self.entries.insert(at, e);
        if let Err(error) = self.validate() {
            self.entries.remove(at);
            return Err(error);
        }
        Ok(self)
    }
    /// Serializes to the canonical text form accepted by [`Bindings::parse`].
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for Entry(p, n, kind) in &self.entries {
            let (tag, rhs, cfg) = match kind {
                EntryKind::Relative(source, c) => ("axis", source.as_str().into(), Some(*c)),
                EntryKind::Action(c) => ("action", control_name(*c).into(), None),
                EntryKind::Axis(s, c) => ("axis", s.as_str().into(), Some(*c)),
                EntryKind::Composite(k, c) => {
                    ("composite", k.map(control_name).join(" "), Some(*c))
                }
            };
            let _ = write!(out, "p{} {tag} {n} {rhs}", p.0);
            if let Some(c) = cfg {
                if c.dead_zone != 0.0 {
                    let _ = write!(out, " dead_zone={}", c.dead_zone);
                }
                if c.scale != 1.0 {
                    let _ = write!(out, " scale={}", c.scale);
                }
            }
            out.push('\n');
        }
        out
    }
    /// Each binding in canonical order, as plain parts: its player, its target, the
    /// names of the controls it reads (an action's one, an axis's source, a
    /// composite's four keys), and an axis's shaping (none for an action).
    pub fn each(&self, mut f: impl FnMut(Player, &str, &[&str], Option<AxisConfig>)) {
        for Entry(player, target, kind) in &self.entries {
            match kind {
                EntryKind::Relative(source, c) => f(*player, target, &[source.as_str()], Some(*c)),
                EntryKind::Action(c) => f(*player, target, &[control_name(*c)], None),
                EntryKind::Axis(s, c) => f(*player, target, &[s.as_str()], Some(*c)),
                EntryKind::Composite(k, c) => f(*player, target, &k.map(control_name), Some(*c)),
            }
        }
    }
    pub fn bind_action(&mut self, p: Player, a: &str, c: &str) -> Result<&mut Self, BindingError> {
        self.insert(Entry(
            p,
            a.into(),
            EntryKind::Action(Control::parse(c)?.number().unwrap()),
        ))
    }
    pub fn bind_axis(
        &mut self,
        p: Player,
        a: &str,
        s: &str,
        cfg: AxisConfig,
    ) -> Result<&mut Self, BindingError> {
        if let Some(source) = RelativeAxis::parse(s) {
            return self.insert(Entry(p, a.into(), EntryKind::Relative(source, cfg)));
        }
        let src = AxisSource::parse(s).ok_or_else(|| BindingError::UnknownControl(s.into()))?;
        self.insert(Entry(p, a.into(), EntryKind::Axis(src, cfg)))
    }
    /// Binds four digital keys in `[up, down, left, right]` order to a two-dimensional axis.
    pub fn bind_composite(
        &mut self,
        p: Player,
        a: &str,
        k: [&str; 4],
        cfg: AxisConfig,
    ) -> Result<&mut Self, BindingError> {
        let kind = EntryKind::Composite(parse_keys(k, false)?, cfg);
        self.insert(Entry(p, a.into(), kind))
    }
    /// The shaping of an existing axis row with these controls.
    pub fn axis_config(
        &self,
        player: Player,
        target: &str,
        controls: &[&str],
    ) -> Option<AxisConfig> {
        self.entries.iter().find_map(|Entry(p, name, kind)| {
            if *p != player || name != target {
                return None;
            }
            match kind {
                EntryKind::Relative(source, config) if controls == [source.as_str()] => {
                    Some(*config)
                }
                EntryKind::Composite(keys, config) if controls == keys.map(control_name) => {
                    Some(*config)
                }
                _ => None,
            }
        })
    }

    /// Whether this player binds a controller button or axis.
    pub fn wants_gamepad(&self, player: Player) -> bool {
        self.entries
            .iter()
            .any(|e| e.0 == player && e.2.device_kind() == DeviceKind::Gamepad)
    }

    /// Whether this player binds signed wheel displacement.
    pub fn wants_wheel_travel(&self, player: Player) -> bool {
        self.entries
            .iter()
            .any(|e| e.0 == player && matches!(e.2, EntryKind::Relative(RelativeAxis::Wheel, _)))
    }

    /// Whether this player binds wheel displacement or a direction.
    pub fn wants_wheel(&self, player: Player) -> bool {
        self.entries.iter().any(|e| {
            e.0 == player
                && (matches!(e.2, EntryKind::Action(c) if c >= crate::control::WHEEL_BASE)
                    || matches!(e.2, EntryKind::Relative(RelativeAxis::Wheel, _)))
        })
    }

    /// Whether the player binds relative motion or wheel travel and asks for capture.
    pub fn wants_pointer(&self, player: Player) -> bool {
        self.entries.iter().any(|e| {
            e.0 == player
                && match e.2 {
                    EntryKind::Relative(..) => true,
                    EntryKind::Action(c) => c >= crate::control::WHEEL_BASE,
                    _ => false,
                }
        })
    }
    pub fn unbind_player(&mut self, player: Player) {
        self.entries.retain(|e| e.0 != player);
    }
    /// Refuses overlapping physical channels or action/axis name collisions per player.
    pub fn validate(&self) -> Result<(), BindingError> {
        for rows in self.entries.chunk_by(|a, b| a.0 == b.0) {
            let (p, mut seen) = (rows[0].0, Vec::<(u16, &Entry, Option<&str>)>::new());
            let mut claim = |ch, e, key| -> Result<(), BindingError> {
                if let Some((_, a, first)) = seen.iter().find(|(c, _, _)| *c == ch) {
                    return Err(overlap(p, a, *first, e, key));
                }
                seen.push((ch, e, key));
                Ok(())
            };
            for e in rows {
                if let EntryKind::Relative(_, c)
                | EntryKind::Axis(_, c)
                | EntryKind::Composite(_, c) = e.2
                {
                    c.validate()?;
                }
                for ch in e.2.channels() {
                    let key = matches!(e.2, EntryKind::Composite(..)).then(|| control_name(ch));
                    claim(ch, e, key)?;
                }
            }
            let is_act = |e: &Entry| matches!(e.2, EntryKind::Action(_));
            for a in rows {
                if let Some(x) = rows.iter().find(|e| is_act(a) && !is_act(e) && e.1 == a.1) {
                    return Err(overlap(p, a, None, x, None));
                }
            }
        }
        Ok(())
    }
}
impl fmt::Display for Bindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_text())
    }
}

fn overlap(
    p: Player,
    a: &Entry,
    first: Option<&str>,
    b: &Entry,
    second: Option<&str>,
) -> BindingError {
    let label =
        |entry: &Entry, key: Option<&str>| key.map_or_else(|| entry.2.label(), str::to_owned);
    BindingError::Ambiguous(
        p,
        label(a, first),
        a.1.clone(),
        label(b, second),
        b.1.clone(),
    )
}

fn compare(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    let key = |e: &Entry| match &e.2 {
        EntryKind::Relative(source, _) => (1, [source.as_str(), "", "", ""]),
        EntryKind::Action(c) => (0, [control_name(*c), "", "", ""]),
        EntryKind::Axis(s, _) => (1, [s.as_str(), "", "", ""]),
        EntryKind::Composite(keys, _) => (2, keys.map(control_name)),
    };
    (a.0, key(a), &a.1).cmp(&(b.0, key(b), &b.1))
}
