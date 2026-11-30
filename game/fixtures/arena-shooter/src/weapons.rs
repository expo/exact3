use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Weapon {
    #[default]
    Rifle,
    Rocket,
    Knife,
}
impl Weapon {
    pub fn capacity(self) -> u8 {
        match self {
            Self::Rifle => 30,
            Self::Rocket => 2,
            Self::Knife => 0,
        }
    }
    fn interval(self) -> u64 {
        match self {
            Self::Rifle => 12,
            Self::Rocket => 96,
            Self::Knife => 66,
        }
    }
    pub(crate) fn speed(self) -> f32 {
        match self {
            Self::Rifle => 1.,
            Self::Rocket => 0.92,
            Self::Knife => 1.15,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Combat {
    pub hp: f32,
    pub weapon: Weapon,
    pub rifle_ammo: u8,
    pub rocket_ammo: u8,
    pub reload_until: u64,
    pub next_shot: u64,
    pub bloom: f32,
    pub climb: f32,
    pub shots: u32,
    pub hits: u32,
    pub headshots: u32,
}
impl Combat {
    pub fn ammo(&self) -> u8 {
        match self.weapon {
            Weapon::Rifle => self.rifle_ammo,
            Weapon::Rocket => self.rocket_ammo,
            Weapon::Knife => 0,
        }
    }
    pub(crate) fn respawn(self) -> Self {
        Self {
            hp: 100.,
            rifle_ammo: Weapon::Rifle.capacity(),
            rocket_ammo: Weapon::Rocket.capacity(),
            shots: self.shots,
            hits: self.hits,
            headshots: self.headshots,
            ..Default::default()
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Rocket {
    pub owner: u8,
    pub velocity: Vec3,
    pub born: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Damage {
    pub attacker: u8,
    pub victim: u8,
    pub amount: f32,
    pub weapon: Weapon,
    pub head: bool,
    pub killed: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub body: Entity,
    pub point: Vec3,
    pub distance: f32,
    pub head: bool,
}

pub fn hitscan(w: &World, origin: Vec3, direction: Vec3, range: f32, owner: u8) -> Option<Shot> {
    let h = physics::ray_first(w, origin, direction, range, filter(!(1u32 << owner)))
        .expect("arena ray")?;
    let body = h.body.to_entity();
    let head =
        w.has::<Fighter>(body) && h.point.y - w.require::<Transform>(body).0.translation.y >= 0.5;
    Some(Shot {
        body,
        point: h.point,
        distance: h.distance,
        head,
    })
}
pub(crate) fn layer(w: &World, e: Entity, on: u32) {
    let part = physics::body_parts(w, e).next().expect("fighter collider");
    w.require_mut::<physics::Collider>(part).on = on;
}
fn damage(
    w: &World,
    owner: u8,
    target: Entity,
    amount: f32,
    weapon: Weapon,
    head: bool,
    hits: &mut Vec<Damage>,
) {
    let Some(mut c) = w.get_mut::<Combat>(target) else {
        return;
    };
    if c.hp <= 0. || amount <= 0. {
        return;
    }
    let amount = c.hp.min(amount);
    c.hp -= amount;
    let killed = c.hp == 0.;
    drop(c);
    let victim = w.require::<Fighter>(target).slot;
    if killed {
        layer(w, target, 0);
    }
    if owner != victim {
        let shooter = w
            .query::<&Fighter>()
            .iter()
            .find(|(_, f)| f.slot == owner)
            .map(|(e, _)| e);
        if let Some(e) = shooter {
            let mut c = w.require_mut::<Combat>(e);
            c.hits += 1;
            c.headshots += u32::from(head);
        }
    }
    hits.push(Damage {
        attacker: owner,
        victim,
        amount,
        weapon,
        head,
        killed,
    });
}
pub(crate) fn roll(w: &World, e: Entity, purpose: &str) -> f32 {
    (w.roll(e, purpose) >> 40) as f32 / 16_777_216.
}
fn direction(yaw: f32, pitch: f32) -> Vec3 {
    fighter::forward(yaw) * math::cos(pitch) + Vec3::Y * math::sin(pitch)
}

pub(crate) fn act(w: &mut World, e: Entity, i: &Intent, hits: &mut Vec<Damage>) {
    let now = w.tick().0;
    let mut c = w.require_mut::<Combat>(e);
    if c.hp <= 0. {
        return;
    }
    if let Some(next) = i.switch.filter(|next| *next != c.weapon) {
        c.weapon = next;
        c.reload_until = 0;
        c.next_shot = c.next_shot.max(now + 30);
    }
    if c.reload_until != 0 && now >= c.reload_until {
        match c.weapon {
            Weapon::Rifle => c.rifle_ammo = c.weapon.capacity(),
            Weapon::Rocket => c.rocket_ammo = c.weapon.capacity(),
            Weapon::Knife => {}
        }
        c.reload_until = 0;
    }
    if c.reload_until == 0
        && c.weapon != Weapon::Knife
        && ((i.reload && c.ammo() < c.weapon.capacity()) || (i.fire && c.ammo() == 0))
    {
        c.reload_until = now + if c.weapon == Weapon::Rifle { 192 } else { 264 };
    }
    if !i.fire || c.reload_until != 0 || now < c.next_shot {
        return;
    }
    c.next_shot = now + c.weapon.interval();
    c.shots += 1;
    let f = *w.require::<Fighter>(e);
    let origin = w.require::<Transform>(e).0.translation + Vec3::Y * f.eye;
    let dir = direction(f.yaw, f.pitch);
    match c.weapon {
        Weapon::Rifle => {
            let cone = (0.003 + c.bloom + if f.planar.length() > 2. { 0.012 } else { 0. })
                * if f.aiming { 0.35 } else { 1. };
            let angle = roll(w, e, "spread angle") * std::f32::consts::TAU;
            let radius = cone * math::sqrt(roll(w, e, "spread radius"));
            let ray = direction(
                f.yaw + radius * math::cos(angle),
                f.pitch + radius * math::sin(angle),
            );
            c.rifle_ammo -= 1;
            c.bloom = (c.bloom + 0.006).min(0.045);
            let climb = 0.011f32.min(fighter::PITCH_LIMIT - f.pitch).max(0.);
            c.climb = (c.climb + climb).min(0.2);
            drop(c);
            {
                let mut aim = w.require_mut::<Fighter>(e);
                aim.pitch += climb;
                aim.yaw += (roll(w, e, "sway") - 0.5) * 0.008;
            }
            if let Some(hit) = hitscan(w, origin, ray, 150., f.slot) {
                damage(
                    w,
                    f.slot,
                    hit.body,
                    if hit.head { 36. } else { 20. },
                    Weapon::Rifle,
                    hit.head,
                    hits,
                );
            }
        }
        Weapon::Rocket => {
            c.rocket_ammo -= 1;
            drop(c);
            if let Some(hit) = hitscan(w, origin, dir, 0.5, f.slot) {
                explode(w, f.slot, hit.point - dir * 0.05, Some(hit.body), hits);
            } else {
                spawn_rocket(w, f.slot, origin + dir * 0.5, dir * 42.);
            }
        }
        Weapon::Knife => {
            drop(c);
            let target = hitscan(w, origin, dir, 2.4, f.slot)
                .and_then(|h| w.has::<Fighter>(h.body).then_some(h.body))
                .or_else(|| {
                    let cast = physics::Query::Sweep {
                        shape: physics::Shape::Sphere { radius: 0.35 }.into(),
                        pose: at(origin - Vec3::Y * 0.3),
                        delta: dir * 2.4,
                    };
                    physics::query(w, cast, filter(!(arena::SOLID | (1 << f.slot))), 1)
                        .expect("knife sweep")
                        .first()
                        .map(|h| h.body.to_entity())
                });
            if let Some((victim, yaw)) =
                target.and_then(|e| w.get::<Fighter>(e).map(|f| (e, f.yaw)))
            {
                let behind = fighter::forward(yaw).dot(fighter::forward(f.yaw)) > 0.5;
                damage(
                    w,
                    f.slot,
                    victim,
                    if behind { 100. } else { 45. },
                    Weapon::Knife,
                    false,
                    hits,
                );
            }
        }
    }
}
pub fn spawn_rocket(w: &mut World, owner: u8, origin: Vec3, velocity: Vec3) -> Entity {
    w.spawn((
        Transform(at(origin)),
        Rocket {
            owner,
            velocity,
            born: w.tick().0,
        },
    ))
}
pub fn flight(w: &World, origin: Vec3, velocity: Vec3, owner: u8) -> Option<Shot> {
    let delta = velocity * w.dt();
    if delta == Vec3::ZERO {
        return None;
    }
    hitscan(w, origin, delta, delta.length(), owner)
}
pub fn fly(w: &mut World, hits: &mut Vec<Damage>) {
    let mut blasts = Vec::new();
    let mut moves = Vec::new();
    for (e, (r, t)) in w.query::<(&Rocket, &Transform)>().iter() {
        let p = t.0.translation;
        let next = p + r.velocity * w.dt();
        if let Some(h) = flight(w, p, r.velocity, r.owner) {
            blasts.push((
                e,
                r.owner,
                h.point - r.velocity.normalize_or_zero() * 0.05,
                Some(h.body),
            ));
        } else if w.tick().0 - r.born > 480 || next.y < -5. {
            blasts.push((e, r.owner, p, None));
        } else {
            moves.push((e, next));
        }
    }
    for (e, p) in moves {
        w.require_mut::<Transform>(e).0.translation = p;
    }
    for (e, owner, p, target) in blasts {
        w.despawn(e);
        explode(w, owner, p, target, hits);
    }
}
pub fn explode(
    w: &mut World,
    owner: u8,
    centre: Vec3,
    direct: Option<Entity>,
    hits: &mut Vec<Damage>,
) {
    let sphere = physics::Query::OverlapShape {
        shape: physics::Shape::Sphere { radius: 4.5 }.into(),
        pose: at(centre),
    };
    for h in physics::query(w, sphere, filter(!arena::SOLID), usize::MAX).expect("splash overlap") {
        let e = h.body.to_entity();
        let to = w.require::<Transform>(e).0.translation - centre;
        let distance = to.length();
        if distance > 0.5
            && physics::ray_first(w, centre, to, distance, filter(arena::SOLID))
                .expect("splash sight")
                .is_some_and(|h| h.distance < distance - fighter::RADIUS)
        {
            continue;
        }
        let falloff = (1. - (distance - 0.8).max(0.) / 4.5).clamp(0., 1.);
        let push = if distance > 0.01 {
            to / distance
        } else {
            Vec3::Y
        } * (16. * (0.35 + 0.65 * falloff));
        let mut f = w.require_mut::<Fighter>(e);
        let own = f.slot == owner;
        f.knock += Vec3::new(push.x, 0., push.z);
        f.vertical = f.vertical.max(0.6 * push.y.max(0.) + 2.5 * falloff);
        drop(f);
        let amount = (75. * falloff + if direct == Some(e) { 35. } else { 0. })
            * if own { 0.35 } else { 1. };
        damage(w, owner, e, amount, Weapon::Rocket, false, hits);
    }
}
