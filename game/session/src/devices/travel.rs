//! Callback sums and their rounding errors belong to the current capture.
use super::*;

pub(crate) enum DeviceTurn {
    Inspect,
    Load,
    Replace,
    Withdraw,
    Advance,
    Rewind,
}

impl DeviceTurn {
    pub(crate) fn advancing(ticks: u64) -> Self {
        if ticks == 0 {
            Self::Inspect
        } else {
            Self::Advance
        }
    }
}

/// An expansion in increasing magnitude. Each addition keeps its binary64 roundoff.
#[derive(Default, Clone)]
pub(super) struct Sum {
    high: f64,
    low: Vec<f64>,
}
impl Sum {
    fn pair(mut x: f64, mut y: f64) -> (f64, f64) {
        if x.abs() < y.abs() {
            std::mem::swap(&mut x, &mut y);
        }
        let sum = x + y;
        (sum, y - (sum - x))
    }
    pub(super) fn add(&mut self, mut value: f64) {
        if value == 0. {
            return;
        }
        self.low.retain_mut(|part| {
            (value, *part) = Self::pair(value, *part);
            *part != 0.
        });
        let error;
        (self.high, error) = Self::pair(value, self.high);
        if error != 0. {
            self.low.push(error);
        }
    }
    fn parts(&self) -> impl Iterator<Item = f64> + '_ {
        self.low.iter().copied().chain([self.high])
    }
    fn clear(&mut self) {
        self.high = 0.;
        self.low.clear();
    }
    fn leading(&self) -> (f64, f64) {
        let mut high = self.high;
        for &part in self.low.iter().rev() {
            let (sum, low) = Self::pair(high, part);
            high = sum;
            if low != 0. {
                return (high, low);
            }
        }
        (high, 0.)
    }
    fn grid(&self) -> i32 {
        let (units, low) = self.leading();
        let high = units * 64.;
        let fraction = high - high.floor();
        let up = fraction > 0.5 || (fraction == 0.5 && low >= 0.);
        (high.floor() + f64::from(up)) as i32
    }
    fn product(&mut self, x: f64, y: f64) {
        // Splitting the significands recovers the roundoff in x*y without a fused host operation.
        let split = |v| {
            let c = 134217729. * v;
            let high = c - (c - v);
            (high, v - high)
        };
        let (a, b) = split(x);
        let (c, d) = split(y);
        let product = x * y;
        self.add(((a * c - product) + a * d + b * c) + b * d);
        self.add(product);
    }
    fn step(&mut self, distance: f64) -> i32 {
        let (high, low) = self.leading();
        let sign = high.signum();
        if high.abs() < distance || (high.abs() == distance && low * sign < 0.) {
            return 0;
        }
        // Subtract complete lines. The low terms may put the remainder on either side.
        let mut rest = Self::default();
        for part in self.parts() {
            rest.add(part % distance);
        }
        loop {
            let (whole, tail) = rest.leading();
            if whole.abs() < distance || (whole.abs() == distance && tail * whole.signum() < 0.) {
                break;
            }
            rest.add(-whole.signum() * distance);
        }
        if rest.leading().0 * sign < 0. {
            rest.add(sign * distance);
        }
        *self = rest;
        sign as i32
    }
}

#[derive(Default)]
pub(super) struct WheelTravel {
    sources: Vec<([f64; 2], [Sum; 2])>,
    native_axis: Vec<(f64, [Sum; 2])>,
    lines: [Sum; 2],
    pixels: [Sum; 2],
    distance: f64,
}
pub(super) fn checked(delta: [f64; 2]) -> Result<(), Refusal> {
    if delta.iter().all(|v| v.abs() <= (1u64 << 53) as f64) {
        Ok(())
    } else {
        Err(invalid_travel())
    }
}
fn accumulate<U: PartialEq>(sources: &mut Vec<(U, [Sum; 2])>, unit: U, delta: [f64; 2]) {
    let at = match sources.iter().position(|(f, _)| *f == unit) {
        Some(at) => at,
        None => {
            sources.push((unit, Default::default()));
            sources.len() - 1
        }
    };
    for (sum, value) in sources[at].1.iter_mut().zip(delta) {
        sum.add(value);
    }
}
impl WheelTravel {
    pub(super) fn add(
        &mut self,
        delta: [f64; 2],
        distance: f64,
        axis: bool,
    ) -> Result<(), Refusal> {
        checked(delta)?;
        if !distance.is_finite() || distance <= 0. {
            return Err(invalid_travel());
        }
        // Use a common power of two near the extremes, so the product's
        // significand split can represent both the distance and its roundoff.
        let (delta, distance) = if (f64::EPSILON..=(1u64 << 53) as f64).contains(&distance) {
            (delta, distance)
        } else {
            let exponent = (distance.to_bits() >> 52).clamp(1, 2045);
            let scale = f64::from_bits((2046 - exponent) << 52);
            let scaled = delta.map(|v| v * scale);
            checked(scaled)?;
            (scaled, distance * scale)
        };
        if axis {
            accumulate(&mut self.native_axis, distance, delta);
        }
        if distance == 1. {
            for (sum, v) in self.lines.iter_mut().zip(delta) {
                sum.add(v);
            }
        } else {
            if self.distance != 0. && self.distance != distance {
                for (lines, pixels) in self.lines.iter_mut().zip(&mut self.pixels) {
                    for p in pixels.parts() {
                        let q = p / self.distance;
                        lines.add(q);
                        let mut remainder = Sum::default();
                        remainder.add(p);
                        remainder.product(-q, self.distance);
                        for r in remainder.parts() {
                            lines.add(r / self.distance);
                        }
                    }
                    pixels.clear();
                }
            }
            self.distance = distance;
            for (sum, v) in self.pixels.iter_mut().zip(delta) {
                sum.add(v);
            }
        }
        Ok(())
    }
    /// This tick's displacement excludes the remainder kept for digital wheel steps.
    fn axis(&self) -> [f32; 2] {
        let mut total = [Sum::default(), Sum::default()];
        for (factor, source) in &self.sources {
            for i in 0..2 {
                for part in source[i].parts() {
                    total[i].product(part, factor[i]);
                }
            }
        }
        for (distance, source) in &self.native_axis {
            for i in 0..2 {
                for part in source[i].parts() {
                    total[i].add(part / distance);
                }
            }
        }
        total.map(|sum| sum.leading().0 as f32)
    }
    fn flush(&mut self) -> [i32; 2] {
        self.native_axis.clear();
        for (factor, source) in self.sources.drain(..) {
            for i in 0..2 {
                for part in source[i].parts() {
                    self.lines[i].product(part, factor[i]);
                }
            }
        }
        if self.distance == 0. {
            return std::array::from_fn(|i| self.lines[i].step(1.));
        }
        let distance = self.distance;
        std::array::from_fn(|i| {
            let pixels = &mut self.pixels[i];
            for n in self.lines[i].parts() {
                pixels.product(n, distance);
            }
            self.lines[i].clear();
            pixels.step(distance)
        })
    }
}

impl Devices {
    pub(super) fn replace(&mut self, at: Tick) {
        self.withdraw();
        self.epoch = self.epoch.wrapping_add(1);
        self.restart(at);
        self.due = true;
    }
    pub(super) fn withdraw(&mut self) {
        self.locked = false;
        self.pending = false;
        self.motion.iter_mut().for_each(Sum::clear);
        self.scroll = None;
    }
    pub(super) fn flush_travel<const WHEEL: bool>(&mut self, at: Tick) {
        self.pending = false;
        let motion = std::array::from_fn(|i| {
            let v = self.motion[i].grid();
            self.motion[i].clear();
            v
        });
        if motion != [0; 2] {
            self.raw(MOUSE, RawEvent::Motion(motion), at);
        }
        if let Some(scroll) = self.scroll.as_mut().filter(|_| WHEEL) {
            let travel = self.wants_wheel_travel.then(|| scroll.axis());
            let steps = scroll.flush();
            if let Some(delta) = travel.filter(|d| *d != [0.; 2]) {
                self.raw(MOUSE, RawEvent::WheelTravel(delta), at);
            }
            if steps != [0; 2] {
                self.raw(MOUSE, RawEvent::Wheel(steps), at);
            }
        }
    }
}

impl<V: crate::ViewStorage> Session<V> {
    /// Admits wheel travel in source units, with the number of lines per unit on each axis.
    pub fn wheel_scaled(&mut self, delta: [f64; 2], factors: [f64; 2]) -> Result<(), Refusal> {
        self.admit_scaled_wheel(delta, factors, |rules| rules.locked)
    }

    /// A canvas accepts local wheel travel while its player has a wheel binding.
    pub fn canvas_wheel(&mut self, delta: [f64; 2], factors: [f64; 2]) -> Result<(), Refusal> {
        self.admit_scaled_wheel(delta, factors, |rules| rules.wants_wheel)
    }

    fn admit_scaled_wheel(
        &mut self,
        delta: [f64; 2],
        factors: [f64; 2],
        owned: impl FnOnce(&Devices) -> bool,
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.run_resume_before_input()?;
            if !s.supplied && !s.sim_mut().is_paused() && owned(s.rules()?) {
                checked(delta)?;
                if !factors
                    .iter()
                    .all(|v| v.is_finite() && *v >= 0. && *v <= (1u64 << 53) as f64)
                {
                    return Err(invalid_travel());
                }
                let rules = s.rules()?;
                if !rules.wheel {
                    return Err(wheel_unavailable());
                }
                let sources = &mut rules.scroll.get_or_insert_default().sources;
                accumulate(sources, factors, delta);
                rules.pending |= delta != [0.; 2];
                s.nudged |= rules.pending;
            }
            Ok(())
        })
    }
    /// Identifies the current device lifetime to a host delivering queued gestures.
    pub fn device_epoch(&self) -> u32 {
        self.devices
            .as_ref()
            .and_then(|d| d.downcast_ref::<Devices>())
            .map_or(0, |d| d.epoch)
    }
    pub(crate) fn withdraw_if_paused(&mut self) -> Result<(), Refusal> {
        if let Some(rules) = self.restored {
            if self.sim_mut().is_paused() {
                rules(self, DeviceTurn::Withdraw)?;
            }
        }
        Ok(())
    }

    /// Whether player zero's current bindings request a captured pointer.
    pub fn wants_pointer(&self) -> bool {
        self.playing_devices()
            .is_some_and(|rules| rules.wants_pointer)
    }

    /// Whether a playing page has a wheel binding for its canvas.
    pub fn wants_canvas_wheel(&self) -> bool {
        self.playing_devices()
            .is_some_and(|rules| rules.wants_wheel)
    }

    fn playing_devices(&self) -> Option<&Devices> {
        if self.supplied || !self.sim().is_some_and(|sim| !sim.is_paused()) {
            return None;
        }
        self.devices.as_ref()?.downcast_ref()
    }
}
