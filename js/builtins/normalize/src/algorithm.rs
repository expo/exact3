//! UAX #15 over UTF-16, and its price in work units, each paid before the
//! work it pays for. From `CHECKED_SCHEDULE` a string is checked first, for
//! one unit a code unit examined, and a string in its form costs no more
//! and holds nothing. A string the check does not pass, and every string
//! under an earlier schedule, pays a lookup for each code point decomposed
//! and each it becomes, one for each code point ordered, four for each in a
//! run that is out of order and 512 for the run, `COMPOSE_WORK + 1` for each
//! code point composed, one for each code point written, and one for each a
//! buffer holds when it grows. A lookup is `LOOKUP_WORK` from
//! `CHECKED_SCHEDULE` and `BISECTED_WORK` before it, so a program of an
//! earlier schedule spends what it spent when a lookup bisected a table.
use super::{
    composition, decomposition, word, Meter, CANONICAL, COMPATIBILITY, NFC_UNSURE, NFKC_UNSURE,
    TRAILING,
};
use exact_js_vm::{BuiltinResult as Run, NormalizeForm};
use exact_js_vm_api::{Failure, LimitKind};

fn oom() -> Failure {
    Failure::Limit(LimitKind::Heap)
}

/// The first fuel schedule that checks a string before normalizing it and
/// pays a lookup what the trie's costs.
pub(super) const CHECKED_SCHEDULE: u32 = 11;
/// A trie lookup is two loads.
const LOOKUP_WORK: usize = 2;
/// What a lookup cost when it bisected a table, which earlier schedules pay.
const BISECTED_WORK: usize = 16;
/// A composition lookup bisects the pairs.
const COMPOSE_WORK: usize = 16;
/// The code units the quick check examines between payments.
const BATCH: usize = 4096;
const CODE_POINT: u32 = 0x1f_ffff;
/// Set beside a decomposed code point that is the second of a pair.
const PAIRS: u32 = 1 << 21;
const HANGUL: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const SYLLABLES: u32 = L_COUNT * V_COUNT * T_COUNT;

/// The form of `units`, or `None` when `units` is in the form already.
pub(super) fn normalize(
    units: &[u16],
    form: NormalizeForm,
    meter: &mut impl Meter,
) -> Run<Option<Vec<u16>>> {
    if meter.schedule() < CHECKED_SCHEDULE {
        return full(units, form, meter, BISECTED_WORK).map(Some);
    }
    if in_form(units, form, meter)? {
        return Ok(None);
    }
    full(units, form, meter, LOOKUP_WORK).map(Some)
}

/// The quick check of UAX #15 section 9, with "maybe" taken as no: every
/// code point answers yes for the form and no combining class falls below
/// the one before it. It holds no memory.
pub(super) fn in_form(units: &[u16], form: NormalizeForm, meter: &mut impl Meter) -> Run<bool> {
    let refused = match (form.compose, form.compatibility) {
        (false, false) => CANONICAL,
        (false, true) => COMPATIBILITY,
        (true, false) => NFC_UNSURE,
        (true, true) => NFKC_UNSURE,
    };
    let (mut at, mut paid, mut last) = (0, 0, 0);
    // Pays for the unit at `at`, with the batch it begins, before it is read.
    let mut pay = |at: usize, meter: &mut _| -> Run<()> {
        if at >= paid {
            let batch = BATCH.min(units.len() - paid);
            Meter::pay(meter, batch)?;
            paid += batch;
        }
        Ok(())
    };
    while at < units.len() {
        pay(at, meter)?;
        let unit = units[at];
        at += 1;
        if unit < 0xa0 {
            last = 0;
            continue;
        }
        let mut point = u32::from(unit);
        if (0xd800..0xdc00).contains(&unit) && at < units.len() {
            // The unit after the first half of a pair may begin a batch.
            pay(at, meter)?;
            if let low @ 0xdc00..0xe000 = units[at] {
                point = 0x10000 + ((point - 0xd800) << 10) + (u32::from(low) - 0xdc00);
                at += 1;
            }
        }
        let word = word(point);
        let class = word & 255;
        if word & refused != 0 || class != 0 && class < last {
            return Ok(false);
        }
        last = class;
    }
    Ok(true)
}

/// The form of `units` by decomposition, canonical ordering and composition.
pub(super) fn full(
    units: &[u16],
    form: NormalizeForm,
    meter: &mut impl Meter,
    lookup: usize,
) -> Run<Vec<u16>> {
    let mut decomposed = normalize_decompose(meter, units, form.compatibility, lookup)?;
    normalize_order(meter, &mut decomposed)?;
    if form.compose {
        normalize_compose(meter, &mut decomposed)?;
    }
    let room = decomposed.len().checked_mul(2).ok_or_else(oom)?;
    let mut held = 0;
    meter.reserve(&mut held, room.checked_mul(2).ok_or_else(oom)?)?;
    meter.pay(decomposed.len())?;
    let mut output = Vec::with_capacity(room);
    for point in decomposed.into_iter().map(|packed| packed & CODE_POINT) {
        if point <= u16::MAX as u32 {
            output.push(point as u16);
        } else {
            let offset = point - 0x10000;
            output.extend([
                0xd800 | (offset >> 10) as u16,
                0xdc00 | (offset & 1023) as u16,
            ]);
        }
    }
    Ok(output)
}

fn normalize_decompose(
    meter: &mut impl Meter,
    units: &[u16],
    compatibility: bool,
    lookup: usize,
) -> Run<Vec<u32>> {
    let (mut values, mut held) = (Vec::new(), 0);
    for point in char::decode_utf16(units.iter().copied()) {
        let point = point
            .map(u32::from)
            .unwrap_or_else(|e| u32::from(e.unpaired_surrogate()));
        meter.pay(lookup)?;
        // The longest decomposition is eighteen code points.
        let mut mapping = [point; 18];
        let mut length = 1;
        if (HANGUL..HANGUL + SYLLABLES).contains(&point) {
            let i = point - HANGUL;
            mapping[..3].copy_from_slice(&[
                L_BASE + i / (V_COUNT * T_COUNT),
                V_BASE + (i / T_COUNT) % V_COUNT,
                T_BASE + i % T_COUNT,
            ]);
            length = if i % T_COUNT == 0 { 2 } else { 3 };
        } else {
            let pooled = decomposition(point, compatibility);
            for (slot, member) in char::decode_utf16(pooled.iter().copied()).enumerate() {
                mapping[slot] = member.map_or(0, u32::from);
                length = slot + 1;
            }
        }
        let mapping = &mapping[..length];
        meter.pay(lookup * mapping.len())?;
        normalize_room(meter, &mut values, &mut held, mapping.len())?;
        values.extend(mapping.iter().map(|&p| {
            let word = word(p);
            let pairs = if word & TRAILING != 0 { PAIRS } else { 0 };
            p | pairs | (u32::from(word & 255) << 24)
        }));
    }
    Ok(values)
}

fn normalize_room(
    meter: &mut impl Meter,
    buffer: &mut Vec<u32>,
    held: &mut usize,
    extra: usize,
) -> Run<()> {
    let room = buffer
        .len()
        .checked_add(extra)
        .and_then(usize::checked_next_power_of_two)
        .ok_or_else(oom)?;
    let bytes = room.checked_mul(4).ok_or_else(oom)?;
    if bytes > *held {
        meter.reserve(held, bytes)?;
        meter.pay(buffer.len())?;
        buffer.reserve_exact(room - buffer.len());
    }
    Ok(())
}

fn normalize_order(meter: &mut impl Meter, values: &mut [u32]) -> Run<()> {
    meter.pay(values.len())?;
    let mut table = 0;
    let (mut ordered, mut held) = (Vec::new(), 0);
    for run in values.split_mut(|point| point >> 24 == 0) {
        if run.windows(2).all(|w| w[0] >> 24 <= w[1] >> 24) {
            continue;
        }
        meter.reserve(&mut table, 256 * std::mem::size_of::<usize>())?;
        meter.pay(4 * run.len() + 512)?;
        ordered.clear();
        normalize_room(meter, &mut ordered, &mut held, run.len())?;
        ordered.resize(run.len(), 0);
        let mut counts = [0usize; 256];
        for &point in run.iter() {
            counts[(point >> 24) as usize] += 1;
        }
        let mut offset = 0;
        for count in &mut counts {
            offset += std::mem::replace(count, offset);
        }
        for &point in run.iter() {
            let at = &mut counts[(point >> 24) as usize];
            ordered[*at] = point;
            *at += 1;
        }
        run.copy_from_slice(&ordered);
    }
    Ok(())
}

fn normalize_compose(meter: &mut impl Meter, points: &mut Vec<u32>) -> Run<()> {
    meter.pay(points.len().checked_mul(COMPOSE_WORK + 1).ok_or_else(oom)?)?;
    let mut starter = None;
    let mut written = 0;
    let mut last_class = 0;
    for i in 0..points.len() {
        let point = points[i] & CODE_POINT;
        let class = points[i] >> 24;
        if let Some(slot) = starter {
            if last_class == 0 || last_class < class {
                let begin = points[slot];
                let pairs = points[i] & PAIRS != 0;
                if let Some(joined) = hangul_compose(begin, point)
                    .or_else(|| pairs.then(|| composition(begin, point)).flatten())
                {
                    points[slot] = joined;
                    continue;
                }
            }
        }
        if class == 0 {
            starter = Some(written);
        }
        points[written] = point;
        written += 1;
        last_class = class;
    }
    points.truncate(written);
    Ok(())
}
fn hangul_compose(first: u32, second: u32) -> Option<u32> {
    if (L_BASE..L_BASE + L_COUNT).contains(&first) && (V_BASE..V_BASE + V_COUNT).contains(&second) {
        Some(HANGUL + ((first - L_BASE) * V_COUNT + second - V_BASE) * T_COUNT)
    } else if (HANGUL..HANGUL + SYLLABLES).contains(&first)
        && (first - HANGUL) % T_COUNT == 0
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&second)
    {
        Some(first + second - T_BASE)
    } else {
        None
    }
}
