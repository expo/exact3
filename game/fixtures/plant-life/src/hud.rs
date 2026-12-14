//! What a HUD reads, as values and never sentences: the note an action leaves, the
//! prompt for the gardener's plot, the way back to the plots and to an empty one,
//! the barrel, the care panel, the market's next step and the shop's rows. Each is a
//! function of saved state through a `Read`; `present` declares them as looks.

use crate::balance::{self, crop, MAX_SIZE};
use crate::farm::{Farm, Plots, Shop};
use crate::garden::{self, tile_center, Bagged, Fruit, Plant, MATURE, TILE};
use crate::gardener::tile_at;
use exact_game_core::data::refusal::clamp_f32;
use exact_game_core::math::{round, sqrt, Vec3};
use exact_game_core::{Data, Entity, Read};

/// The blue barrel, just west of the first plot, and how near it the can refills.
pub const BARREL: Vec3 = Vec3::new(-2.0, 0.0, 0.0);
pub const BARREL_REACH: f32 = 2.5;

/// A compass direction across the grid: north is −z, the `W` key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Dir {
    North,
    South,
    East,
    West,
}

/// A way across the garden: the larger axis's direction, and about how many metres.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Bearing {
    pub dir: Dir,
    pub metres: u32,
}

/// The way along `delta` (its height ignored).
pub fn bearing(delta: Vec3) -> Bearing {
    let dir = if delta.x.abs() >= delta.z.abs() {
        if delta.x > 0.0 {
            Dir::East
        } else {
            Dir::West
        }
    } else if delta.z > 0.0 {
        Dir::South
    } else {
        Dir::North
    };
    let metres = round(sqrt(delta.x * delta.x + delta.z * delta.z)).max(1.0) as u32;
    Bearing { dir, metres }
}

/// Whether a point is near enough the barrel to refill there.
pub fn at_barrel(p: Vec3) -> bool {
    let (dx, dz) = (p.x - BARREL.x, p.z - BARREL.z);
    dx * dx + dz * dz <= BARREL_REACH * BARREL_REACH
}

/// What an action did, or why it did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum What {
    Planted,
    NoSeedInHand,
    NoSeeds,
    NoSuchSeed,
    OffThePlots,
    /// A plant's ripe fruit was picked: `count` of them, and `fruit` and `coins`
    /// name the last and what it is worth.
    Harvested,
    HarvestedAll,
    NothingRipe,
    Bought,
    OutOfStock,
    Costs,
    Holding,
    Sold,
    FruitGone,
    Composted,
    PouchFull,
    Delivered,
    Bring,
    OrdersDone,
    Expanded,
    MaxSize,
    ExpandCosts,
    Watered,
    CanEmpty,
    StandToWater,
    AlreadyWatered,
    Refilled,
    Barrel,
    CanFull,
    Fed,
    NoFood,
    StandToFeed,
    AlreadyFed,
    /// The garden was brought forward: `count` ticks, `coins` events, `bonus` ripened.
    Away,
    /// A span away past the longest a garden is brought forward by, `count` ticks,
    /// or past garden time's end: nothing changed.
    AwayTooLong,
    Filled,
    /// A command whose bytes are not a command: nothing changed.
    Unreadable,
}

/// A weight in kilograms as a HUD shows it: whole grams, halves up.
pub fn grams(weight: f32) -> u32 {
    round(weight * 1000.0) as u32
}

/// A fruit as a note names it, its weight in whole grams.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Named {
    pub kind: u8,
    pub grams: u32,
    pub muts: u8,
    pub fed: bool,
}

/// What an action did, as the values a HUD words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Note {
    pub what: What,
    pub crop: Option<u8>,
    pub count: u64,
    pub coins: u64,
    pub bonus: u64,
    pub fruit: Option<Named>,
    pub way: Option<Bearing>,
}

impl Note {
    pub fn new(what: What) -> Self {
        Note {
            what,
            crop: None,
            count: 0,
            coins: 0,
            bonus: 0,
            fruit: None,
            way: None,
        }
    }
    pub fn crop(self, kind: u8) -> Self {
        Note {
            crop: Some(kind),
            ..self
        }
    }
    pub fn count(self, count: u64) -> Self {
        Note { count, ..self }
    }
    pub fn coins(self, coins: u64) -> Self {
        Note { coins, ..self }
    }
    pub fn bonus(self, bonus: u64) -> Self {
        Note { bonus, ..self }
    }
    pub fn way(self, way: Bearing) -> Self {
        Note {
            way: Some(way),
            ..self
        }
    }
    pub fn fruit(self, item: &Bagged) -> Self {
        Note {
            fruit: Some(Named {
                kind: item.kind,
                grams: grams(item.weight),
                muts: item.muts,
                fed: item.fed,
            }),
            ..self
        }
    }
}

/// What E does on the gardener's plot, or the way back to the plots. Times are
/// garden ticks, to be read against the clock's look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Prompt {
    /// Plant the held seed; `count` left.
    Plant { kind: u8, count: u32 },
    /// No seed in hand: buy one.
    Buy,
    /// Growing until a garden tick.
    Growing { kind: u8, until: u64 },
    /// Mature, its next fruit ripe at a garden tick.
    Fruiting { kind: u8, until: u64 },
    /// `count` fruit ripe to harvest.
    Harvest { kind: u8, count: u32 },
    /// Off the plots: the way back to the nearest.
    Return { way: Bearing },
}

/// Where a held seed can go when the gardener's plot is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Planting {
    /// Nothing to say: no seed in hand, or this plot is free, or off the plots.
    Quiet,
    /// The nearest empty plot and the way there.
    Empty { tile: [u16; 2], way: Bearing },
    /// Every plot is taken; the garden can expand.
    Full,
    /// Every plot is taken and the garden is as large as it grows.
    Maxed,
}

/// A plot's state as its outline shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Tended {
    Empty,
    Growing,
    Watered,
    Fed,
    Ripe,
}

/// The care panel: the can and the pouch against the gardener's plot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Care {
    pub water_ready: bool,
    pub refill_ready: bool,
    pub feed_ready: bool,
    pub at_barrel: bool,
    pub barrel: Bearing,
    /// The plot's state, if the gardener stands on one.
    pub plot: Option<([u16; 2], Tended)>,
    /// The plot's crop, if one grows there.
    pub crop: Option<u8>,
    pub fed: bool,
}

/// The market's next step toward its current request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Hint {
    /// Every request is filled.
    Explore,
    Deliver {
        kind: u8,
    },
    HarvestHere {
        kind: u8,
    },
    WaitHere {
        kind: u8,
    },
    HoldSeed {
        kind: u8,
    },
    WalkOn {
        kind: u8,
    },
    /// This plot grows another crop: move to an empty one.
    Move {
        kind: u8,
        other: u8,
    },
    PlantHere {
        kind: u8,
    },
    SoldOut {
        kind: u8,
        until: u64,
    },
    Costs {
        kind: u8,
        price: u64,
    },
    Buy {
        kind: u8,
    },
}

fn fruits<'w>(r: &Read<'w>, p: &Plant) -> impl Iterator<Item = Fruit> + 'w {
    let r = *r;
    p.fruits
        .into_iter()
        .flatten()
        .filter_map(move |e| r.get::<Fruit>(e).map(|f| *f))
}

fn plant_at(r: &Read, plots: &Plots, tile: [u16; 2]) -> Option<(Entity, Plant)> {
    let e = plots.at(tile)?;
    r.get::<Plant>(e).map(|p| (e, *p))
}

/// The prompt at a position.
pub fn prompt(r: &Read, at: Vec3) -> Prompt {
    let plots = r.resource::<Plots>();
    let Some(tile) = tile_at(&plots, at) else {
        // The nearest plot's centre: the larger axis always leads inward, and once
        // it is crossed the way can turn the corner.
        let last = f32::from(plots.size.saturating_sub(1));
        let x = clamp_f32(round(at.x / TILE), 0.0, last) * TILE;
        let z = -clamp_f32(round(-at.z / TILE), 0.0, last) * TILE;
        return Prompt::Return {
            way: bearing(Vec3::new(x - at.x, 0.0, z - at.z)),
        };
    };
    let farm = r.resource::<Farm>();
    let Some((_, p)) = plant_at(r, &plots, tile) else {
        return match farm.held {
            Some(kind) => Prompt::Plant {
                kind,
                count: farm.seeds[kind as usize],
            },
            None => Prompt::Buy,
        };
    };
    if p.stage < MATURE {
        return Prompt::Growing {
            kind: p.kind,
            until: p.planted + p.grow,
        };
    }
    let ripe = fruits(r, &p).filter(|f| f.ripe).count() as u32;
    if ripe > 0 {
        return Prompt::Harvest {
            kind: p.kind,
            count: ripe,
        };
    }
    let until = fruits(r, &p)
        .map(|f| f.ripe_at)
        .min()
        .unwrap_or(p.planted + p.grow);
    Prompt::Fruiting {
        kind: p.kind,
        until,
    }
}

/// Where the held seed can go when the gardener's plot is taken: the nearest empty
/// plot by distance from the gardener, the first in row order among equals. It
/// searches rings of plots outward and stops once no farther ring can be nearer,
/// so a garden with room nearby costs a few plots, not the garden.
pub fn planting(r: &Read, at: Vec3) -> Planting {
    let plots = r.resource::<Plots>();
    let farm = r.resource::<Farm>();
    let Some(here) = tile_at(&plots, at) else {
        return Planting::Quiet;
    };
    if farm.held.is_none() || plots.at(here).is_none() {
        return Planting::Quiet;
    }
    if plots.full() {
        return if plots.size < MAX_SIZE {
            Planting::Full
        } else {
            Planting::Maxed
        };
    }
    let size = i32::from(plots.size);
    let (cx, cz) = (i32::from(here[0]), i32::from(here[1]));
    let mut best: Option<(f32, u32, [u16; 2])> = None;
    for ring in 1..size {
        let near = (ring - 1) as f32 * TILE;
        if best.is_some_and(|(d, ..)| near * near > d) {
            break;
        }
        for z in (cz - ring).max(0)..=(cz + ring).min(size - 1) {
            for x in (cx - ring).max(0)..=(cx + ring).min(size - 1) {
                if (x - cx).abs() != ring && (z - cz).abs() != ring {
                    continue;
                }
                let tile = [x as u16, z as u16];
                if plots.at(tile).is_some() {
                    continue;
                }
                let delta = tile_center(tile) - at;
                let d = delta.x * delta.x + delta.z * delta.z;
                let order = Plots::key(tile);
                if best.is_none_or(|(bd, bo, _)| d < bd || d == bd && order < bo) {
                    best = Some((d, order, tile));
                }
            }
        }
    }
    let (_, _, tile) = best.expect("a garden that is not full has an empty plot");
    let delta = tile_center(tile) - at;
    Planting::Empty {
        tile,
        way: bearing(Vec3::new(delta.x, 0.0, delta.z)),
    }
}

/// The care panel at a position.
pub fn care(r: &Read, at: Vec3) -> Care {
    let plots = r.resource::<Plots>();
    let farm = r.resource::<Farm>();
    let tile = tile_at(&plots, at);
    let here = tile.and_then(|tile| plant_at(r, &plots, tile));
    let needs_water = here.is_some_and(|(_, p)| garden::needs_water(&p, fruits(r, &p)));
    let needs_feed = here.is_some_and(|(_, p)| garden::needs_feed(&p, fruits(r, &p)));
    let fed = here.is_some_and(|(_, p)| garden::is_fed(&p, fruits(r, &p)));
    let tended = |p: &Plant| {
        if fruits(r, p).any(|f| f.ripe) {
            Tended::Ripe
        } else if garden::is_fed(p, fruits(r, p)) {
            Tended::Fed
        } else if !garden::needs_water(p, fruits(r, p)) {
            Tended::Watered
        } else {
            Tended::Growing
        }
    };
    let at_barrel = at_barrel(at);
    Care {
        water_ready: farm.water > 0 && needs_water,
        refill_ready: farm.water < balance::WATER && at_barrel,
        feed_ready: farm.food > 0 && needs_feed,
        at_barrel,
        barrel: bearing(BARREL - at),
        plot: tile.map(|tile| (tile, here.map_or(Tended::Empty, |(_, p)| tended(&p)))),
        crop: here.map(|(_, p)| p.kind),
        fed,
    }
}

/// The market's next step, for a gardener at a position.
pub fn hint(r: &Read, at: Vec3) -> Hint {
    let farm = r.resource::<Farm>();
    let Some((kind, count, _)) = balance::order(farm.orders) else {
        return Hint::Explore;
    };
    let plots = r.resource::<Plots>();
    let tile = tile_at(&plots, at);
    let planted = tile
        .and_then(|tile| plant_at(r, &plots, tile))
        .map(|(_, p)| p.kind);
    if farm.bag_kinds[kind as usize] >= count {
        return Hint::Deliver { kind };
    }
    if planted == Some(kind) {
        return match prompt(r, at) {
            Prompt::Harvest { .. } => Hint::HarvestHere { kind },
            _ => Hint::WaitHere { kind },
        };
    }
    if farm.seeds[kind as usize] > 0 {
        return if farm.held != Some(kind) {
            Hint::HoldSeed { kind }
        } else if tile.is_none() {
            Hint::WalkOn { kind }
        } else if let Some(other) = planted {
            Hint::Move { kind, other }
        } else {
            Hint::PlantHere { kind }
        };
    }
    let shop = r.resource::<Shop>();
    if shop.stock[kind as usize] == 0 {
        Hint::SoldOut {
            kind,
            until: shop.next,
        }
    } else if farm.coins < crop(kind).price {
        Hint::Costs {
            kind,
            price: crop(kind).price,
        }
    } else {
        Hint::Buy { kind }
    }
}
