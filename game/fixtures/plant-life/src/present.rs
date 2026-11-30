//! What a picture and a HUD are told: looks, declared from saved causes, each scope
//! rerun only when what it read changed. None of it is saved or hashed.
//!
//! - Each plant, fruit and backpack fruit has its own look, so a harvest declares
//!   the rows it changed, however large the garden or the backpack.
//! - The gardener's look is their facing, stride, gesture and whether they stand on
//!   the ground; beside it, the HUD of their plot (the prompt, the way to an empty
//!   plot, the care panel, the market's next step), which reruns when they move or
//!   their plot changes.
//! - The status (wallet, hand, can, pouch, garden, market, census), the timers
//!   (weather, restock) and one row a seed for the shop are instances of the world.
//! - The clock (garden time and the time of day) is the one look that changes each
//!   tick; every timer above is a garden tick to read against it.

use crate::balance::{self, crop, KINDS};
use crate::farm::{Farm, Plots, Shop};
use crate::garden::{Bagged, Census, Fruit, Plant, Sky, Weather};
use crate::gardener::{Gardener, Gesture, GROUND};
use crate::hud::{self, Care, Hint, Planting, Prompt};
use crate::schedule::GardenClock;
use crate::{Rules, Seeded};
use exact_game_core::math::sqrt;
use exact_game_core::{Data, Present, Read, Settings, Tick, Transform};

/// A plant as a picture draws it. `since` and `until` are the garden ticks its
/// growth spans, so a picture can grow it smoothly against the clock's look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlantLook {
    pub kind: u8,
    pub tile: [u16; 2],
    pub stage: u8,
    pub watered: bool,
    pub fed: bool,
    pub since: u64,
    pub until: u64,
}

/// A fruit as a picture draws it: unripe or ripe, its mutations, its size as a
/// ratio to the crop's base (the square root of its weight's ratio), and the
/// garden ticks it ripens over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FruitLook {
    pub kind: u8,
    pub slot: u8,
    pub ripe: bool,
    pub muts: u8,
    pub fed: bool,
    pub size: f32,
    pub since: u64,
    pub until: u64,
}

/// A row of the backpack, its weight in whole grams.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BagRow {
    pub serial: u32,
    pub kind: u8,
    pub grams: u32,
    pub muts: u8,
    pub fed: bool,
    pub value: u64,
}

/// The gardener as a picture draws them; `grounded` is false while they are in
/// the air from a jump, where a stride swings less.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GardenerLook {
    pub heading: f32,
    pub stride: f32,
    pub pace: f32,
    pub gesture: Gesture,
    pub began: Tick,
    pub grounded: bool,
}

/// The HUD of the gardener's plot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotHud {
    pub prompt: Prompt,
    pub planting: Planting,
    pub care: Care,
    pub hint: Hint,
}

/// The status line and its panels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub coins: u64,
    pub earned: u64,
    pub held: Option<u8>,
    pub seeds: [u32; KINDS],
    pub water: u8,
    pub water_max: u8,
    pub food: u8,
    pub food_max: u8,
    pub size: u16,
    /// What expanding costs, or `None` once the garden is as large as it grows.
    pub expand_cost: Option<u64>,
    /// The market's request index, and the request itself while one is open.
    pub orders: u32,
    pub order: Option<(u8, u32, u64)>,
    pub carried: u32,
    pub bag: u32,
    pub bag_value: u64,
    pub harvested: u64,
    pub census: Census,
}

/// The weather and the shop's restock, as garden ticks.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Timers {
    pub sky: Sky,
    pub sky_until: u64,
    pub restock_at: u64,
    pub restocks: u32,
}

/// One seed's row in the shop.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct ShopRow {
    pub kind: u8,
    pub price: u64,
    pub stock: u32,
    pub owned: u32,
    pub affordable: bool,
    pub held: bool,
}

/// Garden time, in ticks, and the time of day as a fraction of a day: 0 is sunrise,
/// a quarter noon and a half sunset. It is `(now + day/12) mod day`, so a garden
/// opens a twelfth of the way through its day, in the morning.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    pub now: u64,
    pub day: f32,
}

/// Every look, in presentation order.
pub fn present(read: &Read, present: &mut Present, _: &Settings) {
    backpack(read, present);
    garden(read, present);
}

/// One look a backpack fruit.
pub fn backpack(read: &Read, present: &mut Present) {
    let seeded = read.resource::<Rules>().seeded;
    if seeded == Seeded::PublishEveryRow {
        present.each_always::<Bagged>(read, |_, item, out| {
            out.look(bag_row(item));
        });
    } else {
        present.each::<Bagged>(read, |_, item, out| {
            out.look(bag_row(item));
        });
    }
}

/// Every look but the backpack's: the plants, the fruit, the gardener and the
/// world's instances.
pub fn garden(read: &Read, present: &mut Present) {
    present.each::<Plant>(read, |_, p, out| {
        out.look(PlantLook::from(p));
    });
    present.each::<Fruit>(read, |_, f, out| {
        out.look(FruitLook::from(f));
    });
    gardener_and_status(read, present);
}

pub(crate) fn gardener_and_status(read: &Read, present: &mut Present) {
    present.each::<Gardener>(read, |e, g, out| {
        let at = read.require::<Transform>(e).0.translation;
        out.look(GardenerLook {
            heading: g.heading,
            stride: g.stride,
            pace: g.pace,
            gesture: g.gesture,
            began: g.began,
            grounded: at.y == GROUND && g.velocity.y == 0.0,
        });
        out.look(PlotHud {
            prompt: hud::prompt(read, at),
            planting: hud::planting(read, at),
            care: hud::care(read, at),
            hint: hud::hint(read, at),
        });
    });
    present.global(|out| {
        let farm = *out.resource::<Farm>(read);
        let size = out.resource::<Plots>(read).size;
        let census = *out.resource::<Census>(read);
        let shop = *out.resource::<Shop>(read);
        let weather = *out.resource::<Weather>(read);
        let order = balance::order(farm.orders);
        out.instance("status").look(Status {
            coins: farm.coins,
            earned: farm.earned,
            held: farm.held,
            seeds: farm.seeds,
            water: farm.water,
            water_max: balance::WATER,
            food: farm.food,
            food_max: balance::FOOD,
            size,
            expand_cost: (size < balance::MAX_SIZE).then(|| balance::expand_cost(size)),
            orders: farm.orders,
            order,
            carried: order.map_or(0, |(kind, ..)| farm.bag_kinds[kind as usize]),
            bag: farm.bag,
            bag_value: farm.bag_value,
            harvested: farm.harvested,
            census,
        });
        out.instance("timers").look(Timers {
            sky: weather.sky,
            sky_until: weather.until,
            restock_at: shop.next,
            restocks: shop.restocks,
        });
        for kind in 0..KINDS as u8 {
            let c = crop(kind);
            out.instance(&kind).look(ShopRow {
                kind,
                price: c.price,
                stock: shop.stock[kind as usize],
                owned: farm.seeds[kind as usize],
                affordable: farm.coins >= c.price,
                held: farm.held == Some(kind),
            });
        }
    });
    present.global(|out| {
        let away = out.resource::<GardenClock>(read).away;
        let now = read.tick().0 + away;
        let day = balance::seconds(balance::DAY_S);
        out.instance("clock").look(Clock {
            now,
            day: ((now % day + day / 12) % day) as f32 / day as f32,
        });
    });
}

impl From<&Plant> for PlantLook {
    fn from(p: &Plant) -> Self {
        Self {
            kind: p.kind,
            tile: p.tile,
            stage: p.stage,
            watered: p.watered,
            fed: p.fed,
            since: p.planted,
            until: p.planted + p.grow,
        }
    }
}

impl From<&Fruit> for FruitLook {
    fn from(f: &Fruit) -> Self {
        let ratio = f.weight / crop(f.kind).weight;
        Self {
            kind: f.kind,
            slot: f.slot,
            ripe: f.ripe,
            muts: f.muts,
            fed: f.fed,
            size: sqrt(ratio),
            since: f.set_at,
            until: f.ripe_at,
        }
    }
}

fn bag_row(item: &Bagged) -> BagRow {
    BagRow {
        serial: item.serial,
        kind: item.kind,
        grams: hud::grams(item.weight),
        muts: item.muts,
        fed: item.fed,
        value: item.value(),
    }
}
