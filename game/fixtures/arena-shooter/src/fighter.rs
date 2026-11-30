use super::*;
pub const RADIUS: f32 = 0.35;
pub const CAPSULE: physics::Shape = physics::Shape::Capsule {
    radius: RADIUS,
    half_height: 0.55,
};
const SKIN: f32 = 0.001;
pub const EYE: f32 = 0.7;
pub const PITCH_LIMIT: f32 = 1.45;

#[derive(Clone, Copy, Debug, Default)]
pub struct Intent {
    /// Right and forward in the fighter's local frame.
    pub stick: [f32; 2],
    pub yaw: f32,
    pub pitch: f32,
    pub jump: bool,
    pub slide: bool,
    pub sprint: bool,
    pub aim: bool,
    pub fire: bool,
    pub reload: bool,
    pub switch: Option<Weapon>,
}
impl Intent {
    pub(crate) fn player(input: &Input, dt: f32) -> Self {
        let p = input.player(Player(0));
        let [x, y] = p.axis("look");
        Self {
            stick: p.axis("move"),
            yaw: -x * 2.4 * dt,
            pitch: y * 1.44 * dt,
            jump: p.pressed("jump"),
            slide: p.pressed("slide"),
            sprint: p.held("sprint"),
            aim: p.held("aim"),
            fire: p.held("fire") || p.pressed("fire"),
            reload: p.pressed("reload"),
            switch: [
                ("rifle", Weapon::Rifle),
                ("rocket", Weapon::Rocket),
                ("knife", Weapon::Knife),
            ]
            .into_iter()
            .find_map(|(a, g)| p.pressed(a).then_some(g)),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Fighter {
    pub slot: u8,
    pub yaw: f32,
    pub pitch: f32,
    pub eye: f32,
    pub planar: Vec3,
    pub vertical: f32,
    pub grounded: bool,
    pub velocity: Vec3,
    pub knock: Vec3,
    pub slide_end: u64,
    pub slide_ready: u64,
    pub slide_dir: Vec3,
    pub aiming: bool,
    pub sprinting: bool,
}
pub(crate) fn spawn(w: &mut World, slot: u8) -> Entity {
    let mut shape = physics::BodyShape::new(CAPSULE);
    shape.layers = 1 << slot;
    let e = physics::spawn_body(
        w,
        physics::BodyDef::new(physics::Motion::Kinematic, Pose::IDENTITY),
        &[shape],
    )
    .expect("fighter capsule");
    w.insert(
        e,
        Fighter {
            slot,
            ..Default::default()
        },
    );
    e
}
fn sweep(w: &World, centre: Vec3, delta: Vec3, layers: u32) -> Option<physics::QueryHit> {
    physics::query(
        w,
        physics::Query::Sweep {
            shape: CAPSULE.into(),
            pose: at(centre),
            delta,
        },
        filter(layers),
        1,
    )
    .expect("capsule sweep")
    .pop()
}
pub fn place(w: &mut World, e: Entity, [x, z]: [f32; 2]) {
    let slot = w.require::<Fighter>(e).slot;
    let restored = w
        .get::<Combat>(e)
        .as_deref()
        .copied()
        .unwrap_or_default()
        .respawn();
    w.insert(e, restored);
    weapons::layer(w, e, 1 << slot);
    let from = Vec3::new(x, 7., z);
    let hit = sweep(w, from, -Vec3::Y * 8., !(1 << slot)).expect("spawn above the arena");
    w.require_mut::<Transform>(e).0 = at(from - Vec3::Y * (hit.distance - 0.02));
    w.teleport(e);
    *w.require_mut::<Fighter>(e) = Fighter {
        slot,
        yaw: math::atan2(x, z),
        eye: EYE,
        ..Default::default()
    };
}
pub(crate) fn forward(yaw: f32) -> Vec3 {
    Vec3::new(-math::sin(yaw), 0., -math::cos(yaw))
}
pub(crate) fn wrap(angle: f32) -> f32 {
    if angle.abs() <= std::f32::consts::PI {
        angle
    } else {
        (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
    }
}
/// Resolve one upright capsule against the rigid world's current placements.
fn move_capsule(w: &World, e: Entity, f: &mut Fighter, motion: Vec3) {
    let start = w.require::<Transform>(e).0.translation;
    let layers = !(1 << f.slot);
    let mut pos = start;
    let mut travel = motion;
    let was_grounded = f.grounded;
    f.grounded = false;
    for _ in 0..4 {
        if travel.length_squared() < 1e-12 {
            break;
        }
        let Some(hit) = sweep(w, pos, travel, layers) else {
            pos += travel;
            break;
        };
        pos += travel * hit.fraction + hit.normal * SKIN;
        travel *= 1. - hit.fraction;
        if hit.normal.y >= 0.7 {
            f.grounded = true;
        } else if was_grounded && f.vertical <= 0. && hit.normal.y.abs() < 0.7 {
            // Clear headroom, clear forward travel and a walkable landing are all required.
            let lift = Vec3::Y * (0.35 + SKIN);
            let across = Vec3::new(travel.x, 0., travel.z);
            if across.length_squared() > 1e-10
                && sweep(w, pos, lift, layers).is_none()
                && sweep(w, pos + lift, across, layers).is_none()
            {
                let raised = pos + lift + across;
                if let Some(landing) =
                    sweep(w, raised, -lift - Vec3::Y * SKIN, layers).filter(|h| h.normal.y >= 0.7)
                {
                    pos = raised - Vec3::Y * landing.distance + landing.normal * SKIN;
                    f.grounded = true;
                    break;
                }
            }
        }
        if hit.normal.y < -0.7 {
            f.vertical = f.vertical.min(0.);
        }
        let into = travel.dot(hit.normal).min(0.);
        travel -= hit.normal * into;
    }
    if was_grounded && f.vertical <= 0. && !f.grounded {
        if let Some(ground) = sweep(w, pos, -Vec3::Y * 0.08, layers).filter(|h| h.normal.y >= 0.7) {
            pos.y += SKIN / ground.normal.y - ground.distance;
            f.grounded = true;
        }
    }
    if f.grounded && f.vertical <= 0. {
        f.vertical = 0.;
    }
    if pos != start {
        w.require_mut::<Transform>(e).0.translation = pos;
    }
    f.velocity = (pos - start) / w.dt();
}
pub(crate) fn step(w: &World, e: Entity, i: &Intent) {
    let mut f = *w.require::<Fighter>(e);
    let now = w.tick().0;
    let dt = w.dt();
    let mut c = w.require_mut::<Combat>(e);
    if c.hp <= 0. {
        return;
    }
    c.bloom = (c.bloom - 0.12 * dt).max(0.);
    if now >= c.next_shot + 6 {
        let recover = c.climb.min(0.6 * dt);
        c.climb -= recover;
        f.pitch -= recover;
    }
    let weapon = c.weapon;
    drop(c);
    f.yaw = wrap(f.yaw + i.yaw);
    f.pitch = (f.pitch + i.pitch).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    let front = forward(f.yaw);
    let right = Vec3::new(-front.z, 0., front.x);
    let wish = front * i.stick[1] + right * i.stick[0];
    let wish = wish / wish.length().max(1.);
    f.aiming = i.aim && weapon != Weapon::Knife && now >= f.slide_end;
    f.sprinting = i.sprint && i.stick[1] > 0.3 && !f.aiming;
    let speed =
        weapon.speed() * if f.sprinting { 10. } else { 7. } * if f.aiming { 0.65 } else { 1. };
    if i.slide && f.grounded && now >= f.slide_ready && f.planar.length() > 5. {
        f.slide_dir = f.planar.normalize_or_zero();
        f.slide_end = now + 96;
        f.slide_ready = now + 108;
        f.planar = f.slide_dir * (f.planar.length().max(10.) + 4.);
    }
    if now < f.slide_end {
        let target = f.slide_dir * (7. + 7. * (f.slide_end - now) as f32 / 96.) + wish * 2.;
        f.planar += (target - f.planar) * (8. * dt);
        if i.jump && f.grounded {
            f.slide_end = now;
        }
    } else {
        let change = wish * speed - f.planar;
        let max = if f.grounded { 70. } else { 16. } * dt;
        f.planar += change * (max / change.length().max(max));
    }
    if i.jump && f.grounded {
        f.vertical = 7.6;
    }
    f.vertical -= 22. * dt;
    let eye = if now < f.slide_end { 0.1 } else { EYE };
    f.eye += (eye - f.eye) * 14. * dt;
    let decay = 1. - 3.5 * dt;
    let horizontal = f.planar + f.knock;
    f.knock *= if f.grounded && f.vertical <= 0. {
        decay * decay
    } else {
        decay
    };
    let motion = (horizontal + Vec3::Y * f.vertical) * dt;
    move_capsule(w, e, &mut f, motion);
    if f.velocity.length_squared() < horizontal.length_squared() * 0.25 {
        f.knock = Vec3::ZERO;
    }
    *w.require_mut::<Fighter>(e) = f;
}

#[cfg(test)]
mod tests;
