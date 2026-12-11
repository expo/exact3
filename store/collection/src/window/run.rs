use super::{
    read::{Reader, Side},
    Lease,
};
use crate::storage::PrimaryRecord;
use exact_collection_api::ordered::Map;
use exact_collection_api::Summary;
use exact_collection_api::*;
use exact_store_api::Store;
use std::{ops::Bound, sync::Arc};

const ROW_CAP: usize = 256;
pub(super) const BYTE_CAP: usize = 4 * 1024 * 1024;
const LEAD: usize = 128;
const REFILL_AT: usize = 64;

pub(super) type Rows = Map<Vec<u8>, Arc<Held>>;

pub(super) struct Held {
    pub key: Vec<u8>,
    pub generation: u64,
    pub value: Presented,
    /// A later commit that keeps a summary keeps the field's bytes held here.
    pub apart: Vec<Summary>,
    bytes: usize,
}

impl Held {
    pub fn new(key: Vec<u8>, record: PrimaryRecord, buffer: &mut Vec<u8>) -> Result<Self, Refusal> {
        let value = Presented {
            at: Located {
                identity: record.identity,
                position: record.position,
            },
            row: record.body,
        };
        buffer.clear();
        value.write(buffer).map_err(|_| Refusal::DamagedStore)?;
        Ok(Self {
            key,
            generation: record.generation,
            value,
            apart: record.apart,
            bytes: buffer.len(),
        })
    }
}

/// A settled answer to the last accepted demand.
#[derive(Clone)]
pub struct View {
    pub head: u64,
    pub anchor: Option<Located>,
    pub low: Edge,
    pub high: Edge,
    forward: bool,
    limited: bool,
    pub(super) rows: Arc<Rows>,
    pub(super) keys: Arc<Map<Vec<u8>, Vec<u8>>>,
}

impl View {
    pub fn rows(&self) -> impl ExactSizeIterator<Item = &Presented> {
        self.rows.values().map(|row| &row.value)
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        self.anchor == other.anchor
            && self.low == other.low
            && self.high == other.high
            && self.rows.len() == other.rows.len()
            && self
                .rows
                .values()
                .zip(other.rows.values())
                .all(|(a, b)| Arc::ptr_eq(a, b) || a.value == b.value)
    }

    pub(super) fn reuse(&self, demand: &Demand) -> Option<Self> {
        let Anchor::At(at) = &demand.anchor else {
            return None;
        };
        let (index, held) = self
            .rows
            .values()
            .enumerate()
            .find(|(_, row)| row.value.at.identity == at.identity)?;
        let forward = demand.velocity_rows_per_second >= 0.0;
        if forward != self.forward {
            return None;
        }
        let remaining = [
            index.checked_sub(demand.before as usize)?,
            (self.rows.len() - index - 1).checked_sub(demand.after as usize)?,
        ];
        let lead = if forward { &self.high } else { &self.low };
        if remaining[usize::from(forward)] <= REFILL_AT
            && matches!(lead.state, EdgeState::Filling | EdgeState::Loaded)
        {
            return None;
        }
        Some(Self {
            anchor: Some(held.value.at.clone()),
            limited: true,
            ..self.clone()
        })
    }
}

type Slot = (Vec<u8>, u64);

pub(super) fn read(
    reader: &Reader<'_, '_, impl Store>,
    demand: &Demand,
    lease: Option<&Lease>,
    stationary: bool,
    head: u64,
) -> Result<View, Refusal> {
    let forward = demand.velocity_rows_per_second >= 0.0;
    let mut held = lease
        .filter(|lease| !lease.coverage)
        .map_or_else(|| Ok(Rows::new()), |lease| reader.patch(lease))?;
    let cached = lease
        .filter(|lease| stationary && !lease.coverage)
        .map(|lease| &lease.view);
    let local = cached
        .map(|view| local_anchor(reader, demand, view, &held))
        .transpose()?
        .flatten();
    let use_cached = local.is_some();
    let center = if let Some(center) = local {
        Ok(center)
    } else {
        match &demand.anchor {
            Anchor::Start => seek(reader, reader.keys.lo.clone(), true, false)?,
            Anchor::End => seek(reader, reader.keys.hi.clone(), false, false)?,
            Anchor::At(at) => {
                let held_anchor = held
                    .iter()
                    .find(|(_, row)| row.value.at.identity == at.identity)
                    .filter(|_| lease.is_some_and(|lease| !lease.coverage))
                    .map(|(pos, row)| (pos.clone(), row.generation));
                if let Some(anchor) = held_anchor {
                    Ok(anchor)
                } else if let Some((pos, row)) = reader.locate(at)? {
                    let generation = row.generation;
                    held.insert(pos.clone(), row);
                    Ok((pos, generation))
                } else {
                    let cut = near(&reader.position(&at.position)?, false);
                    seek(reader, cut, true, true)?
                }
            }
        }
    };
    let center = match center {
        Ok(center) => center,
        Err(gap) => {
            return Ok(View {
                head,
                anchor: None,
                low: gap.clone().unwrap_or_else(|| end(false)),
                high: gap.unwrap_or_else(|| end(true)),
                forward,
                limited: false,
                rows: Arc::default(),
                keys: Arc::default(),
            })
        }
    };
    let amounts = [demand.before as usize, demand.after as usize];
    let visible_cap = amounts[0]
        .saturating_add(amounts[1])
        .saturating_add(1)
        .min(ROW_CAP);
    let side = |forward_side, amount: usize| {
        let extra = if forward_side == forward {
            LEAD
        } else {
            visible_cap
        };
        let target = amount.saturating_add(extra).min(ROW_CAP);
        if let Some(view) = cached.filter(|_| use_cached) {
            return extend(reader, view, &held, &center.0, forward_side, amount, target);
        }
        reader.scan(near(&center.0, forward_side), forward_side, target + 1)
    };
    let sides = [side(false, amounts[0])?, side(true, amounts[1])?];
    let visible = [0, 1].map(|i| amounts[i].min(sides[i].positions.len()));
    let lengths = [0, 1].map(|side| {
        let extra = if side == usize::from(forward) {
            LEAD
        } else {
            visible.iter().sum::<usize>() + 1
        };
        sides[side]
            .target
            .unwrap_or_else(|| visible[side].saturating_add(extra))
            .max(visible[side])
            .min(sides[side].positions.len())
            .min(ROW_CAP.max(visible[side]))
    });
    let slots = |counts: [usize; 2]| {
        std::iter::once(&center).chain(
            sides
                .iter()
                .zip(counts)
                .flat_map(|(side, count)| side.positions.iter().take(count)),
        )
    };
    let mut bodies = reader.gather(slots(lengths).cloned(), held)?;
    let anchor = bodies.get(&center.0).ok_or(Refusal::DamagedStore)?;
    let origin = (anchor.value.at.clone(), anchor.bytes);
    let sizes = [0, 1].map(|i| {
        sides[i]
            .positions
            .iter()
            .take(lengths[i])
            .map(|(pos, _)| bodies[pos].bytes)
            .collect::<Vec<_>>()
    });
    let count = trim(visible, &sizes, origin.1, forward)?;
    let low = edge(&bodies, &sides[0], &center, count[0], false);
    let high = edge(&bodies, &sides[1], &center, count[1], true);
    let mut rows = Rows::new();
    for pos in slots(count) {
        rows.insert(
            pos.0.clone(),
            bodies.remove(&pos.0).ok_or(Refusal::DamagedStore)?,
        );
    }
    let keys = rows
        .iter()
        .map(|(position, held)| (held.key.clone(), position.clone()))
        .collect();
    Ok(View {
        head,
        anchor: Some(origin.0),
        low,
        high,
        forward,
        limited: count != lengths || cached.is_some_and(|view| use_cached && view.limited),
        rows: Arc::new(rows),
        keys: Arc::new(keys),
    })
}

fn local_anchor(
    reader: &Reader<'_, '_, impl Store>,
    demand: &Demand,
    view: &View,
    rows: &Rows,
) -> Result<Option<Slot>, Refusal> {
    let found = match &demand.anchor {
        Anchor::Start if view.low.state == EdgeState::End => rows.iter().next(),
        Anchor::End if view.high.state == EdgeState::End => rows.iter().next_back(),
        Anchor::At(at) => {
            let cut = reader.position(&at.position)?;
            if reader.cut(&view.low.cut)? >= cut || cut >= reader.cut(&view.high.cut)? {
                return Ok(None);
            }
            rows.iter()
                .find(|(_, row)| row.value.at.identity == at.identity)
                .or_else(|| rows.range((Bound::Included(&cut), Bound::Unbounded)).next())
                .or_else(|| {
                    (view.high.state == EdgeState::End)
                        .then(|| rows.iter().next_back())
                        .flatten()
                })
        }
        _ => None,
    };
    Ok(found.map(|(position, row)| (position.clone(), row.generation)))
}

fn extend(
    reader: &Reader<'_, '_, impl Store>,
    view: &View,
    rows: &Rows,
    center: &[u8],
    forward: bool,
    visible: usize,
    mut target: usize,
) -> Result<Side, Refusal> {
    let edge = if forward { &view.high } else { &view.low };
    let open = matches!(edge.state, EdgeState::Loaded | EdgeState::Filling);
    let retained = if open && view.limited {
        let old = view.anchor.as_ref().ok_or(Refusal::DamagedStore)?;
        let position = reader.position(&old.position)?;
        let retained = view.rows.range(side_bounds(&position, forward)).count();
        target = retained.max(visible.min(ROW_CAP));
        Some(target)
    } else {
        None
    };
    let range = rows.range(side_bounds(center, forward));
    let mut range = range;
    let mut positions: Vec<_> = std::iter::from_fn(|| {
        if forward {
            range.next()
        } else {
            range.next_back()
        }
    })
    .take(target + 1)
    .map(|(pos, row)| (pos.clone(), row.generation))
    .collect();
    let mut stop = (!open).then(|| edge.clone());
    if open && positions.len() < target {
        let next = reader.scan(
            reader.cut(&edge.cut)?,
            forward,
            target + 1 - positions.len(),
        )?;
        positions.extend(next.positions);
        stop = next.stop;
    }
    Ok(Side {
        positions,
        stop,
        target: retained,
    })
}

fn side_bounds(at: &[u8], forward: bool) -> (Bound<&[u8]>, Bound<&[u8]>) {
    if forward {
        (Bound::Excluded(at), Bound::Unbounded)
    } else {
        (Bound::Unbounded, Bound::Excluded(at))
    }
}

fn near(position: &[u8], forward: bool) -> Vec<u8> {
    let mut cut = position.to_vec();
    *cut.last_mut()
        .unwrap_or_else(|| crate::invariant("position discriminator")) =
        if forward { 2 } else { 0 };
    cut
}

fn seek(
    reader: &Reader<'_, '_, impl Store>,
    at: Vec<u8>,
    forward: bool,
    fallback: bool,
) -> Result<Result<Slot, Option<Edge>>, Refusal> {
    let side = reader.scan(at.clone(), forward, 1)?;
    if let Some(row) = side.positions.into_iter().next() {
        return Ok(Ok(row));
    }
    let gap = side.stop.filter(|edge| edge.state != EdgeState::End);
    if gap.is_none() && fallback {
        return seek(reader, at, false, false);
    }
    Ok(Err(gap))
}

pub(super) fn end(forward: bool) -> Edge {
    Edge {
        state: EdgeState::End,
        cut: if forward { Cut::High } else { Cut::Low },
    }
}

fn edge(rows: &Rows, side: &Side, center: &Slot, count: usize, forward: bool) -> Edge {
    if count == side.positions.len() {
        if let Some(edge) = &side.stop {
            return edge.clone();
        }
    }
    let outer = if count == 0 {
        center
    } else {
        &side.positions[count - 1]
    };
    let position = rows[&outer.0].value.at.position.clone();
    Edge {
        state: EdgeState::Loaded,
        cut: if forward {
            Cut::After(position)
        } else {
            Cut::Before(position)
        },
    }
}

fn trim(
    visible: [usize; 2],
    sizes: &[Vec<usize>; 2],
    center: usize,
    forward: bool,
) -> Result<[usize; 2], Refusal> {
    let rows = visible.iter().sum::<usize>() + 1;
    let mut bytes = 4
        + center
        + sizes
            .iter()
            .zip(visible)
            .map(|(sizes, n)| sizes[..n].iter().sum::<usize>())
            .sum::<usize>();
    if rows > ROW_CAP || bytes > BYTE_CAP {
        let (actual, limit) = if rows > ROW_CAP {
            (rows, ROW_CAP)
        } else {
            (bytes, BYTE_CAP)
        };
        let [before, after] = largest(visible, sizes, center, forward);
        return Err(Refusal::OversizeDemand(DemandSize {
            size: Size {
                actual: actual as u64,
                limit: limit as u64,
            },
            before: before as u32,
            after: after as u32,
        }));
    }
    let mut kept = visible;
    for side in [usize::from(forward), usize::from(!forward)] {
        for charge in &sizes[side][visible[side]..] {
            if bytes + charge > BYTE_CAP || kept.iter().sum::<usize>() + 1 == ROW_CAP {
                break;
            }
            bytes += charge;
            kept[side] += 1;
        }
    }
    Ok(kept)
}

fn largest(
    visible: [usize; 2],
    sizes: &[Vec<usize>; 2],
    center: usize,
    forward: bool,
) -> [usize; 2] {
    let mut best = [0, 0];
    let mut right = visible[1];
    let mut bytes = 4 + center + sizes[1][..right].iter().sum::<usize>();
    let score =
        |[before, after]: [usize; 2]| (before + after, if forward { after } else { before });
    for left in 0..=visible[0] {
        if left != 0 {
            bytes += sizes[0][left - 1];
        }
        while right > 0 && (left + right >= ROW_CAP || bytes > BYTE_CAP) {
            right -= 1;
            bytes -= sizes[1][right];
        }
        if left >= ROW_CAP || bytes > BYTE_CAP {
            break;
        }
        if score([left, right]) > score(best) {
            best = [left, right];
        }
    }
    best
}
