use super::*;
use weapons::Damage;

pub const TO_WIN: u32 = 5;
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Score {
    pub kills: u32,
    pub deaths: u32,
    pub rounds: u32,
    pub respawn_at: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Round {
    pub number: u32,
    pub winner: Option<u8>,
    pub restart_at: u64,
    pub killed_by: Option<u8>,
    next_id: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Landed {
    pub id: u64,
    pub tick: u64,
    pub damage: Damage,
}
#[derive(Clone, Default, PartialEq, Data)]
pub struct HitLog(pub PagedVec<Landed>);
impl PagedResource for HitLog {
    fn paged_hash(&self, cached: bool) -> u64 {
        self.0.digest(cached)
    }
    fn paged_difference(&self, other: &Self) -> Option<PagedDifference> {
        let at = self.0.first_difference(&other.0)?;
        Some(PagedDifference {
            field: vec![0, at],
            a: format!("{:?}", self.0.get(at)),
            b: format!("{:?}", other.0.get(at)),
        })
    }
}
impl Round {
    pub(crate) fn first() -> Self {
        Self {
            number: 1,
            ..Default::default()
        }
    }
}
pub(crate) fn score(w: &World, hits: Vec<Damage>) {
    for damage in hits {
        let mut round = w.resource_mut::<Round>();
        round.next_id += 1;
        let hit = Landed {
            id: round.next_id,
            tick: w.tick().0,
            damage,
        };
        w.resource_mut::<HitLog>().0.push(hit);
        if !damage.killed {
            continue;
        }
        if damage.victim == 1 {
            round.killed_by = Some(damage.attacker);
        }
        for (e, f) in w.query::<&Fighter>().iter() {
            if f.slot == damage.victim {
                let mut s = w.require_mut::<Score>(e);
                s.deaths += 1;
                s.respawn_at = w.tick().0 + 240;
            } else if f.slot == damage.attacker {
                w.require_mut::<Score>(e).kills += 1;
            }
        }
    }
}

fn safest(w: &World) -> [f32; 2] {
    let living: Vec<_> = w
        .query::<(&Combat, &Transform)>()
        .iter()
        .filter(|(_, (c, _))| c.hp > 0.)
        .map(|(_, (_, t))| t.0.translation)
        .collect();
    let nearest = |[x, z]: [f32; 2]| {
        living
            .iter()
            .map(|p| (p.x - x) * (p.x - x) + (p.z - z) * (p.z - z))
            .fold(f32::INFINITY, f32::min)
    };
    arena::SPAWNS
        .iter()
        .copied()
        .max_by(|a, b| nearest(*a).total_cmp(&nearest(*b)))
        .expect("arena spawns")
}
pub(crate) fn finish(w: &mut World) {
    let now = w.tick().0;
    let due: Vec<_> = w
        .query::<(&Combat, &Score)>()
        .iter()
        .filter(|(_, (c, s))| c.hp <= 0. && now >= s.respawn_at)
        .map(|(e, _)| e)
        .collect();
    for e in due {
        place(w, e, safest(w));
        w.require_mut::<Score>(e).respawn_at = 0;
    }
    let winner = w
        .query::<(&Fighter, &Score)>()
        .iter()
        .find(|(_, (_, s))| s.kills >= TO_WIN)
        .map(|(e, (f, _))| (e, f.slot));
    if let Some((e, slot)) = winner {
        w.require_mut::<Score>(e).rounds += 1;
        let mut r = w.resource_mut::<Round>();
        r.winner = Some(slot);
        r.restart_at = now + 480;
    }
}
/// The winning tick is followed by a four-second hold. The next tick plays the new round.
pub(crate) fn frozen(w: &mut World, mode: Mode) -> bool {
    let until = w.resource::<Round>().restart_at;
    if until == 0 {
        return false;
    }
    if w.tick().0 < until {
        return true;
    }
    let rockets: Vec<_> = w.query::<&Rocket>().iter().map(|(e, _)| e).collect();
    for e in rockets {
        w.despawn(e);
    }
    let fighters: Vec<_> = w
        .query::<&Fighter>()
        .iter()
        .map(|(e, f)| (e, f.slot))
        .collect();
    for (e, slot) in fighters {
        let rounds = w.require::<Score>(e).rounds;
        *w.require_mut::<Score>(e) = Score {
            rounds,
            ..Default::default()
        };
        place(w, e, mode.spawn(slot));
        if mode == Mode::Range && slot > 1 {
            w.require_mut::<Fighter>(e).yaw = std::f32::consts::PI;
        }
    }
    w.insert_resource(HitLog::default());
    let mut r = w.resource_mut::<Round>();
    *r = Round {
        number: r.number + 1,
        next_id: r.next_id,
        ..Default::default()
    };
    false
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Hud {
    pub hp: u32,
    pub weapon: Weapon,
    pub ammo: u8,
    pub mag: u8,
    pub reloading: bool,
    pub aiming: bool,
    pub player: Score,
    pub leader: u8,
    pub leader_score: Score,
    pub opponent_rounds: u32,
    pub to_win: u32,
    pub round: u32,
    pub winner: Option<u8>,
    pub alive: bool,
    pub respawn_seconds: u32,
    pub killed_by: Option<u8>,
    pub marker: Option<Damage>,
    pub hurt: bool,
    pub sliding: bool,
    pub sprinting: bool,
    pub accuracy: u32,
    pub feed: data::Seq<Landed, 5>,
    pub marks: data::Seq<Landed, 6>,
}
/// A host reads one record. The damage log owns the entries and their timestamps.
pub fn hud(read: &Read) -> Hud {
    let r = read.resource::<Round>();
    let mut actors = read.query::<(&Fighter, &Combat, &Score)>();
    let (me, c, score) = actors
        .iter()
        .find(|(_, (f, _, _))| f.slot == 1)
        .map(|(_, (f, c, s))| (*f, *c, *s))
        .expect("player");
    let (leader, best) = actors
        .iter()
        .filter(|(_, (f, _, _))| f.slot != 1)
        .max_by_key(|(_, (f, _, s))| (s.kills, std::cmp::Reverse(f.slot)))
        .map(|(_, (f, _, s))| (f.slot, *s))
        .expect("opponent");
    let now = read.tick().0;
    let mut h = Hud {
        hp: c.hp.round() as u32,
        weapon: c.weapon,
        ammo: c.ammo(),
        mag: c.weapon.capacity(),
        reloading: c.reload_until != 0,
        aiming: me.aiming,
        player: score,
        leader,
        leader_score: best,
        opponent_rounds: actors
            .iter()
            .filter(|(_, (f, _, _))| f.slot != 1)
            .map(|(_, (_, _, s))| s.rounds)
            .max()
            .unwrap_or(0),
        to_win: TO_WIN,
        round: r.number,
        winner: r.winner,
        alive: c.hp > 0.,
        respawn_seconds: score.respawn_at.saturating_sub(now).div_ceil(u64::from(HZ)) as u32,
        killed_by: r.killed_by,
        sliding: now < me.slide_end,
        sprinting: me.sprinting,
        accuracy: (100 * u64::from(c.hits))
            .checked_div(u64::from(c.shots))
            .unwrap_or(0) as u32,
        ..Default::default()
    };
    let log = read.resource::<HitLog>();
    let mut feed = Vec::new();
    let mut marks = Vec::new();
    for i in (0..log.0.len()).rev() {
        let entry = *log.0.get(i).expect("recorded hit");
        let age = now - entry.tick;
        let d = entry.damage;
        if age >= 720 {
            break;
        }
        if d.killed && feed.len() < 5 {
            feed.push(entry);
        }
        if d.victim == 1 && age < 36 {
            h.hurt = true;
        }
        if d.attacker == 1 && d.victim != 1 {
            if age < 84 && marks.len() < 6 {
                marks.push(entry);
            }
            if age < 18 && h.marker.is_none() {
                h.marker = Some(d);
            }
        }
    }
    for v in feed.into_iter().rev() {
        h.feed.push(v).expect("five most recent kills");
    }
    for v in marks.into_iter().rev() {
        h.marks.push(v).expect("six most recent hits");
    }
    h
}
