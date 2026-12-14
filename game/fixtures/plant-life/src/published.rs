//! What a page's HUD reads: publications, each the canonical bytes of a record
//! stated from saved state in the world's scope, and never saved or hashed.
//!
//! - `status`: the wallet, the seeds held, the can and the pouch, the garden's
//!   size and what expanding costs, the market's progress and the backpack's totals.
//! - `plot`: the prompt, the way to an empty plot, the care panel and the market's
//!   next step, for the plot underfoot.
//! - `timers` and `clock`: the weather and the shop's restock as garden ticks, and
//!   garden time in whole seconds (so it changes once a second).
//! - `shop`: one row a seed. `catalogue`: the crops' names and numbers, the market's
//!   requests and the mutations, stated once.
//! - `backpack`: a window of at most [`WINDOW`] fruit in harvest order, from the
//!   first row the player chose, with the total. Its scope walks the backpack when
//!   it changes, and tells the host only the window.
//! - `shown`: how the player chose to see the garden.
//! - `style`: the visual look and whether the camera is close up.

use crate::balance::{self, crop, CROPS, KINDS, MUTATIONS, ORDERS};
use crate::drawn::{shown, view_style, Shown, ViewStyle};
use crate::farm::{Farm, Plots, Shop};
use crate::garden::{Bagged, Census, Weather};
use crate::gardener::Gardener;
use crate::hud::{self, Bearing, Hint, Planting, Prompt, Tended};
use crate::present::{ShopRow, Timers};
use exact_game_core::*;

/// The most backpack rows a host is told at once.
pub const WINDOW: u32 = 200;

/// The status line and its panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Wallet {
    pub coins: u64,
    pub earned: u64,
    pub held: Option<u8>,
    pub seeds: [u32; KINDS],
    pub water: u8,
    pub water_max: u8,
    pub food: u8,
    pub food_max: u8,
    pub size: u16,
    pub expand_cost: Option<u64>,
    /// The market's next request, by its index in the catalogue's.
    pub orders: u32,
    /// How many of that request's crop the backpack holds.
    pub carried: u32,
    pub bag: u32,
    pub bag_value: u64,
    pub harvested: u64,
    pub census: Census,
}

/// The plot a gardener stands on, and its state as its outline shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Plot {
    pub tile: [u16; 2],
    pub tended: Tended,
    /// Its crop, if one grows there, and whether plant food is on it.
    pub crop: Option<u8>,
    pub fed: bool,
}

/// The HUD of the plot underfoot: what E does there, where a held seed can go,
/// the care panel, and the market's next step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Underfoot {
    pub prompt: Prompt,
    pub planting: Planting,
    pub hint: Hint,
    pub water_ready: bool,
    pub refill_ready: bool,
    pub feed_ready: bool,
    pub at_barrel: bool,
    pub barrel: Bearing,
    pub plot: Option<Plot>,
}

/// Garden time in whole seconds, and the time of day in thousandths from sunrise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Time {
    pub seconds: u64,
    pub day: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Data)]
pub struct CropRow {
    #[data(owned)]
    pub name: String,
    pub rarity: u8,
    pub price: u64,
    pub grow_s: u32,
    pub fruit_s: u32,
    pub slots: u8,
    pub value: u64,
    pub grams: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Request {
    pub kind: u8,
    pub count: u32,
    pub bonus: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Data)]
pub struct Mutation {
    #[data(owned)]
    pub name: String,
    pub times: u64,
}

/// What never changes: the seeds, the market's requests and the mutations.
#[derive(Clone, Debug, PartialEq, Eq, Data)]
pub struct Catalogue {
    #[data(owned)]
    pub crops: Vec<CropRow>,
    #[data(owned)]
    pub orders: Vec<Request>,
    #[data(owned)]
    pub mutations: Vec<Mutation>,
    pub tick_rate: u32,
}

/// One backpack fruit, which a sale or a compost names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Item {
    pub fruit: Entity,
    pub serial: u32,
    pub kind: u8,
    pub grams: u32,
    pub muts: u8,
    pub fed: bool,
    pub value: u64,
}

/// A window of the backpack.
#[derive(Clone, Debug, PartialEq, Eq, Data)]
pub struct Backpack {
    pub first: u32,
    pub total: u32,
    #[data(owned)]
    pub rows: Vec<Item>,
}

pub const STATUS: Publication<Wallet> = Publication::named("status");
pub const PLOT: Publication<Underfoot> = Publication::named("plot");
pub const TIMERS: Publication<Timers> = Publication::named("timers");
pub const CLOCK: Publication<Time> = Publication::named("clock");
pub const SHOP: Publication<Vec<ShopRow>> = Publication::named("shop");
pub const CATALOGUE: Publication<Catalogue> = Publication::named("catalogue");
pub const BACKPACK: Publication<Backpack> = Publication::named("backpack");
pub const SHOWING: Publication<Shown> = Publication::named("shown");
pub const STYLE: Publication<ViewStyle> = Publication::named("style");

fn wallet(farm: &Farm, size: u16, census: Census) -> Wallet {
    let order = balance::order(farm.orders);
    Wallet {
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
        carried: order.map_or(0, |(kind, ..)| farm.bag_kinds[kind as usize]),
        bag: farm.bag,
        bag_value: farm.bag_value,
        harvested: farm.harvested,
        census,
    }
}

/// The catalogue, as it is published.
pub fn catalogue() -> Catalogue {
    Catalogue {
        crops: CROPS
            .iter()
            .map(|c| CropRow {
                name: c.name.into(),
                rarity: c.rarity as u8,
                price: c.price,
                grow_s: c.grow_s,
                fruit_s: c.fruit_s,
                slots: c.slots,
                value: c.value,
                grams: hud::grams(c.weight),
            })
            .collect(),
        orders: ORDERS
            .iter()
            .map(|&(kind, count, bonus)| Request { kind, count, bonus })
            .collect(),
        mutations: MUTATIONS
            .iter()
            .map(|&(name, times)| Mutation {
                name: name.into(),
                times,
            })
            .collect(),
        tick_rate: balance::HZ,
    }
}

/// The HUD of the plot under a point.
pub fn underfoot(read: &Read, at: exact_game_core::math::Vec3) -> Underfoot {
    let care = hud::care(read, at);
    Underfoot {
        prompt: hud::prompt(read, at),
        planting: hud::planting(read, at),
        hint: hud::hint(read, at),
        water_ready: care.water_ready,
        refill_ready: care.refill_ready,
        feed_ready: care.feed_ready,
        at_barrel: care.at_barrel,
        barrel: care.barrel,
        plot: care.plot.map(|(tile, tended)| Plot {
            tile,
            tended,
            crop: care.crop,
            fed: care.fed,
        }),
    }
}

fn gardener_at(read: &Read) -> exact_game_core::math::Vec3 {
    let mut at = exact_game_core::math::Vec3::ZERO;
    read.query::<(&Gardener, &Transform)>()
        .for_each(|(_, t)| at = t.0.translation);
    at
}

/// What a backpack's window is ordered in: the fruit carried, in harvest order
/// once ordered, the list a pass places them in, and the passes made.
#[derive(Default)]
pub struct Scratch {
    pub carried: Vec<(Entity, Bagged)>,
    pub placed: Vec<(Entity, Bagged)>,
    pub passes: u32,
}

impl Scratch {
    /// The slots of scratch made: both lists' capacity, and each pass's 257 counts.
    pub fn made(&self) -> u64 {
        let lists = self.carried.capacity() + self.placed.capacity();
        lists as u64 + 257 * u64::from(self.passes)
    }
}

/// Orders the fruit carried by serial, stably: a pass a byte of the largest
/// serial (four at most), each counting its byte's 256 values and placing each
/// fruit, so the work is in proportion to the fruit carried, not to the fruit
/// ever harvested.
pub fn harvest_order(s: &mut Scratch) {
    let top = s.carried.iter().map(|(_, b)| b.serial).max().unwrap_or(0);
    s.placed.clone_from(&s.carried);
    for shift in [0, 8, 16, 24] {
        if shift > 0 && top >> shift == 0 {
            break;
        }
        let digit = |b: &Bagged| ((b.serial >> shift) & 255) as usize;
        let mut at = [0usize; 257];
        s.passes += 1;
        for (_, b) in &s.carried {
            at[digit(b) + 1] += 1;
        }
        for d in 0..256 {
            at[d + 1] += at[d];
        }
        for row in &s.carried {
            s.placed[at[digit(&row.1)]] = *row;
            at[digit(&row.1)] += 1;
        }
        std::mem::swap(&mut s.carried, &mut s.placed);
    }
}

/// The rows `first..first + WINDOW` of the backpack in harvest order, with the
/// total; a `first` past the last row is the last window's.
pub fn window(read: &Read, first: u32) -> Backpack {
    window_in(read, first, &mut Scratch::default())
}

/// [`window`], ordered in `scratch`.
pub fn window_in(read: &Read, first: u32, scratch: &mut Scratch) -> Backpack {
    read.query::<&Bagged>()
        .for_each_entity(|e, b| scratch.carried.push((e, *b)));
    let total = scratch.carried.len() as u32;
    let first = first.min(total.saturating_sub(1) / WINDOW * WINDOW);
    harvest_order(scratch);
    let rows = scratch.carried[first as usize..]
        .iter()
        .take(WINDOW as usize)
        .map(|&(fruit, b)| Item {
            fruit,
            serial: b.serial,
            kind: b.kind,
            grams: hud::grams(b.weight),
            muts: b.muts,
            fed: b.fed,
            value: b.value(),
        })
        .collect();
    Backpack { first, total, rows }
}

/// Every publication, each scope in its order.
pub fn present(read: &Read, present: &mut Present) {
    status(read, present);
    clock(read, present);
    present.global(|out| {
        let at = gardener_at(read);
        out.look(Publish::new(PLOT, &underfoot(read, at)));
    });
    present.global(|out| {
        out.look(Publish::new(CATALOGUE, &catalogue()));
    });
    backpack(read, present);
}

/// The status, the timers and the shop's rows.
pub fn status(read: &Read, present: &mut Present) {
    present.global(|out| {
        let farm = *out.resource::<Farm>(read);
        let size = out.resource::<Plots>(read).size;
        let census = *out.resource::<Census>(read);
        let shop = *out.resource::<Shop>(read);
        let weather = *out.resource::<Weather>(read);
        out.look(Publish::new(STATUS, &wallet(&farm, size, census)));
        out.look(Publish::new(
            TIMERS,
            &Timers {
                sky: weather.sky,
                sky_until: weather.until,
                restock_at: shop.next,
                restocks: shop.restocks,
            },
        ));
        let rows: Vec<ShopRow> = (0..KINDS as u8)
            .map(|kind| ShopRow {
                kind,
                price: crop(kind).price,
                stock: shop.stock[kind as usize],
                owned: farm.seeds[kind as usize],
                affordable: farm.coins >= crop(kind).price,
                held: farm.held == Some(kind),
            })
            .collect();
        out.look(Publish::new(SHOP, &rows));
    });
}

/// Garden time in whole seconds, and the time of day.
pub fn clock(read: &Read, present: &mut Present) {
    present.global(|out| {
        let hz = u64::from(balance::HZ);
        let now = read.tick().0 + out.resource::<crate::GardenClock>(read).away;
        // Whole seconds, so both fields change together, once a second.
        let (seconds, day) = (now / hz, balance::seconds(balance::DAY_S));
        let now = seconds * hz;
        let day = (((now % day + day / 12) % day) * 1000 / day) as u16;
        out.look(Publish::new(CLOCK, &Time { seconds, day }));
    });
}

/// How the garden is shown, and the backpack's window the player chose.
pub fn backpack(read: &Read, present: &mut Present) {
    backpack_in(read, present, &mut Scratch::default());
}

/// [`backpack`], its window ordered in `scratch`.
pub fn backpack_in(read: &Read, present: &mut Present, scratch: &mut Scratch) {
    present.global(|out| {
        let chosen = shown(read);
        let style = view_style(read);
        out.look(Publish::new(SHOWING, &chosen));
        out.look(Publish::new(STYLE, &style));
        out.look(Publish::new(
            BACKPACK,
            &window_in(read, chosen.first, scratch),
        ));
    });
}
