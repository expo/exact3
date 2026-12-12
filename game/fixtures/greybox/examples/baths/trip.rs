//! The same deck edges, slide centre and flume profile serve play and presentation.
use super::*;
use math::sin_cos;

pub const BRIDGES: [f32; 3] = [-5.58, 5.58, 16.74];
pub const DECKS: [f32; 2] = [-4., 8.1];
pub const PLATFORM: V = V::new(0., 5.64, -3.18);
pub const RUNOUT: V = V::new(0., 0.07, 2.55);
pub const SLOPE: f32 = 0.897;
const CLIMB: u32 = 150;
const DROP: u32 = 78;
const LAND: u32 = CLIMB + DROP;
const REST: u32 = LAND + 100;

pub fn curve(angle: f32) -> V {
    let (s, c) = sin_cos(angle);
    RUNOUT + V::new(0., 1. - c, -s) * 1.92
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Mode {
    #[default]
    Gallery,
    Walk,
    Ride,
    Swim,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Trip {
    pub mode: Mode,
    pub at: V,
    yaw: f32,
    pitch: f32,
    age: u32,
    distance: f32,
}

fn deck(p: V, slide: f32) -> bool {
    // Clearance for the player's shoulders on the boards and around the pillars.
    let across = (-16.75..=22.75).contains(&p.x) && DECKS.iter().any(|z| (p.z - z).abs() <= 0.80);
    let along =
        (DECKS[0]..=DECKS[1]).contains(&p.z) && BRIDGES.iter().any(|x| (p.x - x).abs() <= 0.47);
    if !(across || along) {
        return false;
    }
    let clear = |x: f32, z: f32, r: f32| (p.x - x) * (p.x - x) + (p.z - z) * (p.z - z) >= r * r;
    if (-1..=1).any(|i| !clear(BRIDGES[1] + i as f32 * 11.16, DECKS[0], 0.50)) {
        return false;
    }
    for side in [-1., 1.] {
        for z in [PLATFORM.z, PLATFORM.z - 1.54] {
            if !clear(slide + side * 0.81, z, 0.31) {
                return false;
            }
        }
    }
    true
}

fn pool(p: V, slide: f32) -> bool {
    p.x.abs() < 4.48
        && (-2.32..6.65).contains(&p.z)
        && ((p.x - slide).abs() > 1.1 || p.z > 2.91)
        && ((p.x - 3.34).abs() > 0.62 || p.z > -2.25)
}

fn ease(t: f32) -> f32 {
    let u = t.clamp(0., 1.);
    u * u * (3. - 2. * u)
}

impl Trip {
    pub fn cue(self, previous: Self) -> Option<&'static str> {
        match self.mode {
            Mode::Walk if (self.distance / 0.84) as u32 > (previous.distance / 0.84) as u32 => {
                Some("greybox.footstep")
            }
            Mode::Ride if self.age < 108 && self.age.is_multiple_of(18) => Some("greybox.footstep"),
            Mode::Ride if self.age == CLIMB => Some("baths.rush"),
            Mode::Ride if self.age == LAND => Some("baths.splash"),
            Mode::Swim if (self.distance / 1.36) as u32 > (previous.distance / 1.36) as u32 => {
                Some("baths.stroke")
            }
            _ => None,
        }
    }

    pub fn relocate(self, slide: f32) -> Result<(), &'static str> {
        match self.mode {
            Mode::Ride => Err("slide_x is locked during the ride. Save again after landing"),
            Mode::Walk if !deck(self.at, slide) => Err("slide_x would place a post on the player"),
            Mode::Swim if !pool(self.at, slide) => {
                Err("slide_x would place the slide on the swimmer")
            }
            _ => Ok(()),
        }
    }

    pub fn can_ride(self, slide: f32) -> bool {
        self.mode == Mode::Walk
            && (self.at.x - slide).abs() <= 1.25
            && (self.at.z - DECKS[0]).abs() <= 0.81
    }

    pub fn step(&mut self, slide: f32, [x, z]: [f32; 2], look: [f32; 2], act: bool, reset: bool) {
        if reset {
            *self = Self::default();
            return;
        }
        if self.mode == Mode::Gallery || (self.mode == Mode::Swim && act) {
            if act || x != 0. || z != 0. || look != [0.; 2] {
                *self = Self {
                    mode: Mode::Walk,
                    at: V::new(BRIDGES[1] - 0.25, 2.12, DECKS[1]),
                    ..Self::default()
                };
            } else {
                return;
            }
        } else if self.mode == Mode::Ride {
            self.age += 1;
            if self.age == REST {
                *self = Self {
                    mode: Mode::Swim,
                    at: V::new(slide, 0.54, 5.),
                    pitch: 0.16,
                    ..Self::default()
                };
            }
            return;
        } else if act && self.can_ride(slide) {
            self.mode = Mode::Ride;
            return;
        }
        self.yaw += look[0];
        if self.yaw.abs() > std::f32::consts::PI {
            self.yaw -= std::f32::consts::TAU.copysign(self.yaw);
        }
        self.pitch = (self.pitch + look[1]).clamp(-1.15, 1.15);
        let (s, c) = sin_cos(self.yaw);
        let speed = if self.mode == Mode::Swim {
            0.029
        } else {
            0.048
        };
        let delta = V::new(c * x + s * z, 0., s * x - c * z)
            * (speed / math::sqrt((x * x + z * z).max(1.)));
        let start = self.at;
        for d in [V::X * delta.x, V::Z * delta.z] {
            let p = self.at + d;
            let allowed = if self.mode == Mode::Swim {
                pool(p, slide)
            } else {
                deck(p, slide)
            };
            if allowed {
                self.at = p;
            }
        }
        self.distance += (self.at - start).length();
    }

    pub fn phase(self) -> &'static str {
        match self.mode {
            Mode::Gallery => "gallery",
            Mode::Walk => "walk",
            Mode::Ride if self.age < CLIMB => "climb",
            Mode::Ride if self.age < LAND => "slide",
            Mode::Ride => "splash",
            Mode::Swim => "swim",
        }
    }

    pub fn splash(self) -> f32 {
        if self.mode == Mode::Ride && self.age >= LAND {
            (self.age - LAND) as f32 / 60.
        } else {
            -1.
        }
    }

    pub fn camera(self, shot: Shot, tick: u64) -> (V, V, f32) {
        if self.mode == Mode::Gallery {
            let u = 0.5 - 0.5 * sin_cos((tick % 960) as f32 * std::f32::consts::TAU / 960.).1;
            return (shot.eye + shot.travel * u, shot.focus, shot.lens);
        }
        if self.mode == Mode::Swim {
            let (s, c) = sin_cos(self.yaw);
            let (y, h) = sin_cos(self.pitch);
            let eye = self.at + V::Y * (0.045 * sin_cos(tick as f32 * 0.058 + self.distance).0);
            return (eye, eye + V::new(h * s, y, -h * c), 1.04);
        }
        // Turn towards the ladder as the walker reaches the crosswalk.
        let turn = -1.18
            * ease((1.2 - self.at.z) / 4.)
            * ((self.at.x - shot.slide_x) / 1.45).clamp(-1., 1.);
        let heading = self.yaw + turn;
        let (s, c) = sin_cos(heading);
        let (y, h) = sin_cos(self.pitch);
        let dir = V::new(h * s, y, -h * c);
        let eye = self.at + V::Y * (0.026 * sin_cos(self.distance * 8.).0);
        if self.mode == Mode::Walk {
            return (eye, eye + dir, 1.04);
        }
        let age = self.age as f32;
        let shift = V::X * shot.slide_x;
        let top = PLATFORM + shift + V::new(0., 1.08, -0.58);
        let slope = V::new(0., -0.82, 1.);
        if self.age < CLIMB {
            let u = ease(age / CLIMB as f32);
            let rung = shift + V::new(0., eye.y, -5.08);
            let feet = eye + (rung - eye) * ease(age / 42.);
            let at = feet
                + V::Y * ((top.y - eye.y) * ease((age - 22.) / 94.))
                + V::Z * ((top.z - rung.z) * ease((age - 115.) / 35.));
            let end = std::f32::consts::PI.copysign(heading);
            let yaw = heading + (end - heading) * ease((age - 48.) / 102.);
            let (sx, sz) = sin_cos(yaw);
            let aim = V::new(sx, y * (1. - u) - 0.82 * ease((age - 88.) / 62.), -sz);
            return (at, at + aim, 1.04);
        }
        if self.age < LAND {
            let u = (age - CLIMB as f32) / DROP as f32;
            let t = u * u;
            let bend = ((t - 0.78) / 0.22).max(0.);
            let joint = curve(SLOPE) + shift + V::Y * 0.78;
            let at = if t < 0.78 {
                top + (joint - top) * (t / 0.78)
            } else {
                shift + curve(SLOPE * (1. - bend)) + V::Y * (0.78 - 0.31 * bend)
            };
            return (at, at + slope + V::Y * (0.76 * ease(bend)), 1.04 + 0.19 * t);
        }
        let t = self.splash();
        let remaining = 1. - (t * 0.9).min(1.);
        let at = shift
            + RUNOUT
            + V::Z * (2.45 * (1. - remaining * remaining * remaining))
            + V::Y * (0.47 - 0.32 * sin_cos(9. * t).0 * (1. - ease(t)));
        let yaw = std::f32::consts::PI * (1. - ease((t - 0.27) / 1.38));
        let (sx, sz) = sin_cos(yaw);
        (
            at,
            at + V::new(sx, 0.22 * ease(t) - 0.06, -sz),
            1.23 - 0.19 * ease(t),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeded_rail_and_boarding() {
        let mut p = Trip::default();
        let step = |p: &mut Trip, axis, act| p.step(0.65, axis, [0.; 2], act, false);
        step(&mut p, [0.; 2], true);
        step(&mut p, [0.; 2], true);
        assert_eq!(p.mode, Mode::Walk);
        for _ in 0..90 {
            step(&mut p, [0., 1.], false);
        }
        for _ in 0..120 {
            step(&mut p, [-1., 0.], false);
        }
        assert!(!deck(V::new(4.8, 2.12, 3.), 0.65));
        assert!(p.at.x >= 5.1);
        for _ in 0..180 {
            step(&mut p, [0., 1.], false);
        }
        for _ in 0..84 {
            step(&mut p, [-1., 0.], false);
        }
        assert!(p.can_ride(0.65), "{p:?}");
        assert!(!p.can_ride(-2.));
        step(&mut p, [0.; 2], true);
        for age in 0..=REST {
            let (eye, focus, _) = p.camera(Shot::default(), 0);
            assert!(eye.y > 0. && (focus - eye).length() > 0.9, "{age}");
            step(&mut p, [0.; 2], false);
        }
        assert_eq!(p.phase(), "swim");
        for _ in 0..500 {
            step(&mut p, [0., 1.], false);
        }
        assert!((2.91..2.95).contains(&p.at.z));
        step(&mut p, [0.; 2], true);
        assert_eq!(p.mode, Mode::Walk);
    }
}

#[cfg(feature = "screen-hud")]
impl Trip {
    pub fn guide(self, view: &mut ViewTick, slide: f32) {
        use exact_game_2d::{Alignment, HudAnchor, HudRect, HudText};
        use math::Vec2;
        let (key, label) = match self.mode {
            Mode::Gallery => ("W", "WALK TO THE SLIDE"),
            Mode::Swim => ("E", "RETURN TO THE DECK"),
            Mode::Ride => return,
            Mode::Walk if self.can_ride(slide) => ("E", "RIDE THE SLIDE"),
            Mode::Walk if self.at.z <= -3.2 && self.at.x > slide => ("A", "LEFT TO THE LADDER"),
            Mode::Walk if self.at.z <= -3.2 => ("D", "RIGHT TO THE LADDER"),
            Mode::Walk if self.at.z > 7.1 && self.at.x < BRIDGES[1] - 0.47 => {
                ("D", "RIGHT TO THE BRIDGE")
            }
            Mode::Walk if self.at.z > 7.1 && self.at.x > BRIDGES[1] + 0.47 => {
                ("A", "LEFT TO THE BRIDGE")
            }
            Mode::Walk => ("W", "CROSS THE BRIDGE"),
        };
        let size = view.size_points();
        let unit = (size.width / 370.).clamp(0.5, 1.);
        let panel = Vec2::new(292., 44.) * unit;
        let at = HudAnchor::BottomCenter.place(
            size,
            view.safe_area(),
            panel,
            Vec2::new(0., -24. * unit),
        );
        let gold = [246, 203, 131, 255];
        let dark = [12, 30, 32, 235];
        view.instance("guide").look(HudRect::new(at, panel, dark));
        view.instance("key.bg").look(
            HudRect::new(
                at + Vec2::new(8., 8.) * unit,
                Vec2::new(28., 28.) * unit,
                gold,
            )
            .layer(1),
        );
        for (name, text, x, colour) in [
            ("key", key, 22., dark),
            ("action", label, 164., [255, 247, 222, 255]),
        ] {
            view.instance(name).look(
                HudText::new(text, at + Vec2::new(x, 15.) * unit, 16. * unit, colour)
                    .alignment(Alignment::Center)
                    .layer(2),
            );
        }
    }
}
