//! Driving a garden in a test: inputs as a player gives them, notes as a HUD hears them.
#![allow(dead_code)]

pub mod art;
pub mod played;

use exact_game_core::{
    Delivery, Entity, InputEvent, InputKind, Outbound, Player, Policy, Read, Sim,
};
use exact_game_plant_life::play::{self, Play};
use exact_game_plant_life::*;

pub struct Garden {
    pub sim: Sim,
    delivery: Delivery,
    pub notes: Vec<Note>,
}

impl Garden {
    pub fn new(seed: u64) -> Garden {
        Garden::with(Args::default(), seed)
    }

    pub fn with(args: Args, seed: u64) -> Garden {
        Garden::of(Sim::new::<PlantLife>(args, seed, IDENTITY).expect("a garden"))
    }

    pub fn of(sim: Sim) -> Garden {
        let delivery = Delivery::new(sim.lifetime());
        Garden {
            sim,
            delivery,
            notes: Vec::new(),
        }
    }

    pub fn r(&self) -> Read<'_> {
        self.sim.world()
    }

    fn input(&mut self, kind: InputKind) {
        let event = InputEvent {
            at: self.sim.tick(),
            player: Player(0),
            kind,
        };
        self.sim.input(event).expect("an input for the next tick");
    }

    pub fn press(&mut self, action: &str) {
        self.input(InputKind::Pressed(action.into()));
    }

    pub fn release(&mut self, action: &str) {
        self.input(InputKind::Released(action.into()));
    }

    /// Presses and releases an action, and runs the tick that reads it.
    pub fn tap(&mut self, action: &str) {
        self.press(action);
        self.step(1);
        self.release(action);
    }

    /// Walks by the `move` axis for `ticks`, and lets the gardener stop.
    pub fn walk(&mut self, axis: [f32; 2], ticks: u64) {
        self.input(InputKind::Axis("move".into(), axis));
        self.step(ticks);
        self.input(InputKind::Axis("move".into(), [0.0, 0.0]));
        self.step(play::STOP_TICKS);
    }

    /// Sends a command and runs the tick that applies it.
    pub fn send(&mut self, command: Command) {
        self.sim.send(COMMAND, command);
        self.step(1);
    }

    pub fn step(&mut self, ticks: u64) {
        self.sim.step(ticks);
        self.collect();
    }

    fn collect(&mut self) {
        let out = self
            .sim
            .deliver(&mut self.delivery, Policy::Live)
            .expect("this history's delivery");
        for entry in out {
            if let Outbound::Cue(cue) = entry {
                if cue.key.kind == NOTE.id {
                    self.notes.push(cue.value::<Note>().expect("a note"));
                }
            }
        }
    }

    /// The last note heard.
    pub fn last(&self) -> What {
        self.notes.last().expect("a note").what
    }

    pub fn play(&mut self, play: &[Play]) {
        for step in play {
            match *step {
                Play::Tap(action) => {
                    self.press(action);
                    self.release(action);
                    self.step(1);
                }
                Play::Hold(action, ticks) => {
                    self.press(action);
                    self.step(ticks);
                    self.release(action);
                }
                Play::Send(command) => self.send(command),
                Play::Wait(ticks) => self.step(ticks),
            }
        }
    }

    pub fn farm(&self) -> Farm {
        *self.r().resource::<Farm>()
    }

    pub fn census(&self) -> Census {
        *self.r().resource::<Census>()
    }

    pub fn edit<T>(&mut self, edit: impl FnOnce(&mut exact_game_core::World) -> T) -> T {
        self.sim.edit(edit)
    }

    pub fn plant_at(&self, tile: [u16; 2]) -> Option<Entity> {
        self.r().resource::<Plots>().at(tile)
    }

    pub fn plant(&self, e: Entity) -> Plant {
        *self.r().require::<Plant>(e)
    }

    pub fn now(&self) -> u64 {
        self.sim.tick().0 + self.r().resource::<GardenClock>().away
    }

    pub fn bag(&self) -> Vec<(Entity, Bagged)> {
        let mut bag = Vec::new();
        self.r()
            .query::<&Bagged>()
            .for_each_entity(|e, b| bag.push((e, *b)));
        bag.sort_by_key(|(_, b)| b.serial);
        bag
    }

    pub fn fruits(&self) -> Vec<(Entity, Fruit)> {
        let mut out = Vec::new();
        self.r()
            .query::<&Fruit>()
            .for_each_entity(|e, f| out.push((e, *f)));
        out
    }

    pub fn position(&self) -> exact_game_core::math::Vec3 {
        let mut at = None;
        self.r()
            .query::<(&Gardener, &exact_game_core::Transform)>()
            .for_each(|(_, t)| at = Some(t.0.translation));
        at.expect("the gardener")
    }

    pub fn set_position(&mut self, p: exact_game_core::math::Vec3) {
        self.edit(|w| {
            let e = exact_game_plant_life::farm::gardener_entity(w);
            w.require_mut::<exact_game_core::Transform>(e).0.translation = p;
        });
    }

    pub fn hash(&mut self) -> u64 {
        self.sim.hash()
    }

    /// A save loaded into a new garden, as a fresh process would.
    pub fn reloaded(&mut self) -> Garden {
        Garden::of(Sim::load::<PlantLife>(&self.sim.save()).expect("the save loads"))
    }
}

/// Seconds as garden ticks.
pub fn s(seconds: u64) -> u64 {
    balance::seconds(seconds)
}

/// Presents, and returns the gardener's plot HUD.
pub fn hud(g: &mut Garden) -> PlotHud {
    g.sim.present(&exact_game_core::Settings::default());
    let e = g
        .sim
        .edit(|w| exact_game_plant_life::farm::gardener_entity(w));
    *g.sim.looks().get::<PlotHud>(e).expect("the gardener's HUD")
}

/// Presents, and returns the one instance of a world look.
pub fn instance<L: exact_game_core::Look + Copy>(g: &mut Garden) -> L {
    g.sim.present(&exact_game_core::Settings::default());
    let mut found = g.sim.looks().instances::<L>().map(|(_, l)| *l);
    found.next().expect("the instance")
}

pub fn status(g: &mut Garden) -> Status {
    instance::<Status>(g)
}

/// Puts fruit straight into the backpack, as harvests would have: kind, weight
/// in kilograms, mutations and whether it was fed.
pub fn stash(g: &mut Garden, items: &[(u8, f32, u8, bool)]) -> Vec<Entity> {
    g.edit(|w| {
        items
            .iter()
            .map(|&(kind, weight, muts, fed)| {
                let mut farm = w.resource_mut::<Farm>();
                let item = Bagged {
                    serial: farm.serial,
                    kind,
                    weight,
                    muts,
                    fed,
                };
                farm.serial += 1;
                farm.bag += 1;
                farm.bag_value += item.value();
                farm.bag_kinds[kind as usize] += 1;
                drop(farm);
                w.spawn((item,))
            })
            .collect()
    })
}

/// Sends bytes that are no command.
pub fn send_raw(g: &mut Garden, payload: Vec<u8>) {
    let event = InputEvent {
        at: g.sim.tick(),
        player: Player(0),
        kind: InputKind::Message(exact_game_core::Inbound {
            topic: COMMAND.into(),
            payload,
        }),
    };
    g.sim.input(event).expect("a message for the next tick");
    g.step(1);
}

/// The `move` axis that walks a way.
pub fn axis(dir: hud::Dir) -> [f32; 2] {
    match dir {
        hud::Dir::North => [0.0, 1.0],
        hud::Dir::South => [0.0, -1.0],
        hud::Dir::East => [1.0, 0.0],
        hud::Dir::West => [-1.0, 0.0],
    }
}

/// Walks a way for `ms` milliseconds of play.
pub fn walk_ms(g: &mut Garden, dir: hud::Dir, ms: u64) {
    g.walk(axis(dir), ms * u64::from(balance::HZ) / 1000);
}

/// A digest of the garden's economy: every saved plant, fruit and backpack row, the
/// farm, the shop, the weather, the census, the plots and the schedule. It leaves
/// out four saved causes, each of which a placement or the world's tick changes by
/// design, and which a test that compares two gardens checks apart:
///
/// - the gardener's row, which runs on the world's tick (a gesture ends on it);
/// - every transform, which a fruit's placement changes (`placed`);
/// - the rules, which name that placement and any seeded failure (`Rules`);
/// - the clock: its split between ticked and brought-forward time, and its seed
///   (`GardenClock`, and `Garden::now` for the time it makes).
pub fn garden_digest(g: &Garden) -> Vec<u8> {
    use exact_game_core::data::encode;
    let r = g.r();
    let mut out = Vec::new();
    r.query::<&Plant>().for_each_entity(|e, p| {
        out.extend(encode(&e));
        out.extend(encode(p));
    });
    r.query::<&Fruit>().for_each_entity(|e, f| {
        out.extend(encode(&e));
        out.extend(encode(f));
    });
    r.query::<&Bagged>().for_each_entity(|e, b| {
        out.extend(encode(&e));
        out.extend(encode(b));
    });
    out.extend(encode(&*r.resource::<Farm>()));
    out.extend(encode(&*r.resource::<Shop>()));
    out.extend(encode(&*r.resource::<Weather>()));
    out.extend(encode(&*r.resource::<Census>()));
    out.extend(encode(&*r.resource::<Plots>()));
    let schedule = r.resource::<Schedule>();
    out.extend(encode(&schedule.queue));
    out.extend(encode(&schedule.seq));
    out.extend(encode(&schedule.processed));
    out
}

/// The causes `garden_digest` leaves out that a placement does not change: the
/// gardener's row and transform, the rules' seeded failure and the clock's seed.
pub fn gardener_and_seed(g: &Garden) -> Vec<u8> {
    use exact_game_core::data::encode;
    let r = g.r();
    let mut out = Vec::new();
    r.query::<(&Gardener, &exact_game_core::Transform)>()
        .for_each(|(gardener, at)| {
            out.extend(encode(gardener));
            out.extend(encode(at));
        });
    out.extend(encode(&r.resource::<Rules>().seeded));
    out.extend(encode(&r.resource::<GardenClock>().seed));
    out
}

/// Every entity's transform, in entity order: where the garden's things stand.
pub fn placed(g: &Garden) -> Vec<u8> {
    use exact_game_core::data::encode;
    let mut out = Vec::new();
    g.r()
        .query::<&exact_game_core::Transform>()
        .for_each_entity(|e, at| {
            out.extend(encode(&e));
            out.extend(encode(at));
        });
    out
}
