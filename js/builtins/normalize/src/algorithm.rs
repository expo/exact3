use super::{combining_class, composition, decomposition};
use exact_js_vm::{BuiltinResult as Run, NormalizeForm, NormalizeMeter};
use exact_js_vm_api::{Failure, LimitKind};

fn oom() -> Failure {
    Failure::Limit(LimitKind::Heap)
}

const LOOKUP_WORK: usize = 16;
const CODE_POINT: u32 = 0x1f_ffff;
const HANGUL: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const SYLLABLES: u32 = L_COUNT * V_COUNT * T_COUNT;

pub(super) fn normalize(
    units: &[u16],
    form: NormalizeForm,
    meter: &mut NormalizeMeter<'_>,
) -> Run<Vec<u16>> {
    let mut decomposed = normalize_decompose(meter, units, form.compatibility)?;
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
    meter: &mut NormalizeMeter<'_>,
    units: &[u16],
    compatibility: bool,
) -> Run<Vec<u32>> {
    let (mut values, mut held) = (Vec::new(), 0);
    for point in char::decode_utf16(units.iter().copied()) {
        let point = point
            .map(u32::from)
            .unwrap_or_else(|e| u32::from(e.unpaired_surrogate()));
        meter.pay(LOOKUP_WORK)?;
        let hangul;
        let mapping = if (HANGUL..HANGUL + SYLLABLES).contains(&point) {
            let i = point - HANGUL;
            hangul = [
                L_BASE + i / (V_COUNT * T_COUNT),
                V_BASE + (i / T_COUNT) % V_COUNT,
                T_BASE + i % T_COUNT,
            ];
            &hangul[..if i % T_COUNT == 0 { 2 } else { 3 }]
        } else {
            decomposition(point, compatibility).unwrap_or(std::slice::from_ref(&point))
        };
        meter.pay(LOOKUP_WORK * mapping.len())?;
        normalize_room(meter, &mut values, &mut held, mapping.len())?;
        values.extend(
            mapping
                .iter()
                .map(|&p| p | (u32::from(combining_class(p)) << 24)),
        );
    }
    Ok(values)
}

fn normalize_room(
    meter: &mut NormalizeMeter<'_>,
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

fn normalize_order(meter: &mut NormalizeMeter<'_>, values: &mut [u32]) -> Run<()> {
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

fn normalize_compose(meter: &mut NormalizeMeter<'_>, points: &mut Vec<u32>) -> Run<()> {
    meter.pay(points.len().checked_mul(LOOKUP_WORK + 1).ok_or_else(oom)?)?;
    let mut starter = None;
    let mut written = 0;
    let mut last_class = 0;
    for i in 0..points.len() {
        let point = points[i] & CODE_POINT;
        let class = points[i] >> 24;
        if let Some(slot) = starter {
            if last_class == 0 || last_class < class {
                let begin = points[slot];
                if let Some(joined) =
                    hangul_compose(begin, point).or_else(|| composition(begin, point))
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
