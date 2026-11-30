use super::*;
use math::Vec2;
use weapons::roll;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Plan {
    #[default]
    Hunt,
    Fight,
    Cover,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Brain {
    pub dummy: bool,
    pub skill: f32,
    pub plan: Plan,
    pub target: Option<u8>,
    pub visible: bool,
    pub last_seen: Vec3,
    pub react_at: u64,
    pub error: Vec2,
    pub head_bias: bool,
    pub strafe: f32,
    pub strafe_at: u64,
    pub range: f32,
    pub goal: Vec3,
    pub cover_until: u64,
    pub wander_at: u64,
    pub stalled: u32,
    pub detour_until: u64,
}
#[derive(Clone, Copy)]
pub(crate) struct Seen {
    pub e: Entity,
    pub f: Fighter,
    c: Combat,
    at: Vec3,
}
pub(crate) fn snapshot(w: &World, all: &mut Vec<Seen>) {
    all.extend(
        w.query::<(&Fighter, &Combat, &Transform)>()
            .iter()
            .map(|(e, (f, c, t))| Seen {
                e,
                f: *f,
                c: *c,
                at: t.0.translation,
            }),
    );
}
fn eye(s: Seen) -> Vec3 {
    s.at + Vec3::Y * s.f.eye
}
fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0., v.z)
}
fn angle(d: Vec3) -> f32 {
    math::atan2(-d.x, -d.z)
}
fn signed(w: &World, e: Entity, purpose: &str) -> f32 {
    roll(w, e, purpose) * 2. - 1.
}

fn sight(w: &World, me: Seen, b: &mut Brain, all: &[Seen]) {
    let mut best = f32::INFINITY;
    let mut target = None;
    for other in all.iter().filter(|s| s.e != me.e && s.c.hp > 0.) {
        let weight = if Some(other.f.slot) == b.target {
            0.7
        } else {
            1.
        };
        let distance = (other.at - me.at).length() * weight;
        if distance >= best {
            continue;
        }
        let d = other.at + Vec3::Y * 0.35 - eye(me);
        if weapons::hitscan(w, eye(me), d, d.length() + 1., me.f.slot)
            .is_some_and(|h| h.body == other.e)
        {
            target = Some(other.f.slot);
            best = distance;
        }
    }
    if let Some(slot) = target {
        if !b.visible || b.target != Some(slot) {
            b.react_at = w.tick().0 + math::ceil((0.32 - 0.14 * b.skill) * HZ as f32) as u64;
            let wide = 0.22 - 0.12 * b.skill;
            b.error = Vec2::new(
                signed(w, me.e, "acquire yaw") * wide,
                signed(w, me.e, "acquire pitch") * wide * 0.5,
            );
            b.head_bias = roll(w, me.e, "aim height") < 0.15 + 0.35 * b.skill;
        }
        b.target = Some(slot);
        if b.plan != Plan::Cover {
            b.plan = Plan::Fight;
        }
    } else if b.plan == Plan::Fight {
        b.plan = Plan::Hunt;
    }
    b.visible = target.is_some();
}
fn cover(w: &World, me: Seen, b: &mut Brain, target: Seen, spots: &[Vec3]) {
    let hurt = me.c.hp < 40.;
    if !hurt && me.c.reload_until == 0 {
        return;
    }
    let mut nearest = 14.;
    for &point in spots {
        let distance = (point - me.at).length();
        if distance >= nearest {
            continue;
        }
        let d = point + Vec3::Y * fighter::EYE - eye(target);
        if physics::ray_first(w, eye(target), d, d.length(), filter(arena::SOLID))
            .expect("cover sight")
            .is_some_and(|h| h.distance < d.length() - 0.2)
        {
            nearest = distance;
            b.goal = point;
            b.plan = Plan::Cover;
            b.cover_until = w.tick().0 + if hurt { 360 } else { 288 };
        }
    }
}

fn track(w: &World, me: Seen, b: &mut Brain, t: Seen, i: &mut Intent) {
    let dt = w.dt();
    let distance = (t.at - me.at).length();
    let weapon = me.c.weapon;
    let aim = if weapon == Weapon::Rocket {
        t.at - Vec3::Y * 0.75 + t.f.velocity * (distance / 42.)
    } else {
        t.at + Vec3::Y * if b.head_bias { 0.68 } else { 0.2 }
            + t.f.velocity * (0.08 + 0.1 * (1. - b.skill))
    };
    b.error *= 1. - (2. + 2.5 * b.skill) * dt;
    let wobble = 0.012 + 0.03 * (1. - b.skill);
    let offset = aim - eye(me);
    let dy =
        fighter::wrap(angle(offset) + b.error.x + signed(w, me.e, "track yaw") * wobble - me.f.yaw);
    let dp = math::atan2(offset.y, flat(offset).length())
        + b.error.y
        + signed(w, me.e, "track pitch") * wobble
        - me.f.pitch;
    let rate = (5. + 7. * b.skill) * dt;
    i.yaw = dy.clamp(-rate, rate);
    i.pitch = dp.clamp(-rate, rate);
    i.fire = w.tick().0 >= b.react_at
        && dy.abs() < 0.06
        && dp.abs() < 0.08
        && b.plan != Plan::Cover
        && (weapon == Weapon::Knife || me.c.ammo() > 0);
    i.switch = if distance < 3.2 {
        Some(Weapon::Knife)
    } else if weapon == Weapon::Knife || (weapon == Weapon::Rocket && me.c.ammo() == 0) {
        Some(Weapon::Rifle)
    } else if weapon == Weapon::Rifle
        && (6.0..22.).contains(&distance)
        && roll(w, me.e, "choose rockets") < 0.25 * dt
    {
        Some(Weapon::Rocket)
    } else {
        None
    };
    i.reload = b.plan == Plan::Cover && weapon == Weapon::Rifle && me.c.ammo() < 8;
}
fn strafe(w: &World, me: Seen, b: &mut Brain, t: Seen, i: &mut Intent) -> Vec3 {
    if w.tick().0 >= b.strafe_at {
        b.strafe = if roll(w, me.e, "strafe side") < 0.5 {
            -1.
        } else {
            1.
        };
        b.strafe_at = w.tick().0 + 54 + (roll(w, me.e, "strafe duration") * 102.) as u64;
        b.range = 8. + roll(w, me.e, "preferred range") * 7.;
        i.jump = roll(w, me.e, "strafe hop") < 0.12 + 0.2 * b.skill;
    }
    let flat = flat(t.at - me.at);
    let toward = flat.normalize_or_zero();
    let close = if me.c.weapon == Weapon::Knife {
        i.sprint = true;
        i.slide = flat.length() < 7. && roll(w, me.e, "knife slide") < 1.5 * w.dt();
        1.
    } else {
        ((flat.length() - b.range) / 4.).clamp(-1., 1.)
    };
    (toward * close + Vec3::new(-toward.z, 0., toward.x) * b.strafe).normalize_or_zero()
}
pub(crate) fn think(w: &World, me: Seen, all: &[Seen], spots: &[Vec3]) -> Intent {
    let mut i = Intent::default();
    let mut b = *w.require::<Brain>(me.e);
    if b.dummy || me.c.hp == 0. {
        return i;
    }
    let now = w.tick().0;
    if (now + u64::from(me.f.slot)).is_multiple_of(6) {
        sight(w, me, &mut b, all);
    }
    let target = all
        .iter()
        .find(|s| Some(s.f.slot) == b.target && s.c.hp > 0.)
        .copied();
    if target.is_none() {
        b.target = None;
        b.visible = false;
    }
    let seen = target.filter(|_| b.visible);
    if let Some(t) = seen {
        b.last_seen = t.at;
        if b.plan != Plan::Cover && now >= b.cover_until {
            cover(w, me, &mut b, t, spots);
        }
    }
    if b.plan == Plan::Cover && now >= b.cover_until {
        b.plan = if b.visible { Plan::Fight } else { Plan::Hunt };
        b.cover_until = now + 240;
    }
    if let Some(t) = seen {
        track(w, me, &mut b, t, &mut i);
    } else {
        let d = b.goal - me.at;
        if d.length() > 1. {
            i.yaw = fighter::wrap(angle(d) - me.f.yaw).clamp(-4. * w.dt(), 4. * w.dt());
        }
        i.pitch = (-me.f.pitch).clamp(-2. * w.dt(), 2. * w.dt());
        i.reload = me.c.weapon == Weapon::Rifle && me.c.ammo() < 20;
        i.switch = Some(Weapon::Rifle);
    }
    let wish = match (b.plan, target) {
        (Plan::Cover, _) => {
            let d = flat(b.goal - me.at);
            i.sprint = d.length() > 0.6;
            if i.sprint {
                d.normalize_or_zero()
            } else {
                Vec3::ZERO
            }
        }
        (Plan::Fight, Some(t)) => strafe(w, me, &mut b, t, &mut i),
        _ => {
            let goal = if target.is_some() {
                b.last_seen
            } else {
                b.goal
            };
            if (goal - me.at).length() < 2. || now >= b.wander_at {
                let index = (w.roll(me.e, "wander spot") % spots.len() as u64) as usize;
                b.goal = spots[index];
                b.wander_at = now + 360 + (roll(w, me.e, "wander duration") * 360.) as u64;
            } else {
                b.goal = goal;
            }
            i.sprint = true;
            i.slide = roll(w, me.e, "hunt slide") < 0.4 * w.dt();
            flat(b.goal - me.at).normalize_or_zero()
        }
    };
    // A sideways hop frees a hunter caught under the overhang of the ramp.
    let wish = if b.plan == Plan::Hunt && now < b.detour_until {
        (wish * 0.3 + Vec3::new(-wish.z, 0., wish.x) * b.strafe).normalize_or_zero()
    } else {
        wish
    };
    if wish.length_squared() > 0.25 && flat(me.f.velocity).length_squared() < 2.25 {
        b.stalled += 1;
    } else {
        b.stalled = 0;
    }
    if b.stalled > 30 {
        i.jump = true;
        b.strafe = if b.strafe == 0. { 1. } else { -b.strafe };
        b.detour_until = now + 72;
        b.stalled = 0;
    }
    let fwd = fighter::forward(me.f.yaw + i.yaw);
    i.stick = [wish.dot(Vec3::new(-fwd.z, 0., fwd.x)), wish.dot(fwd)];
    *w.require_mut::<Brain>(me.e) = b;
    i
}
