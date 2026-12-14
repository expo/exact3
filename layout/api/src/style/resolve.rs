//! Length resolution from computed style values into layout units.
use super::*;

/// Resolve CSS Sizing 4 `stretch` keyword to a border-box size on logical `axis`.
/// Returns `Ok(Some(border_box_size))` when `value` is `Stretch` and `basis` is definite,
/// subtracting non-auto margins along `axis` (CSS Sizing 4 §4.1: auto margins count as 0).
#[inline]
pub fn resolve_stretch(
    style: &BoxStyle,
    axis: usize,
    basis: Option<LayoutUnit>,
    inline_basis: Option<LayoutUnit>,
    edges: LayoutUnit,
    calc: &CalcTable,
) -> Result<Option<LayoutUnit>, UnitDiagnostic> {
    let Some(avail) = basis else {
        return Ok(None);
    };
    let m = resolve_margins(style, inline_basis, calc)?;
    let [a, b] = match style.writing.mode {
        WritingMode::HorizontalTb => {
            if axis == 0 {
                [3, 1]
            } else {
                [0, 2]
            }
        }
        WritingMode::VerticalRl | WritingMode::SidewaysRl => {
            if axis == 0 {
                [0, 2]
            } else {
                [1, 3]
            }
        }
        WritingMode::VerticalLr | WritingMode::SidewaysLr => {
            if axis == 0 {
                [0, 2]
            } else {
                [3, 1]
            }
        }
    };
    Ok(Some((avail - m[a] - m[b]).max(edges)))
}

/// Resolve an authored length once. Indefiniteness is separate from an invalid value.
#[inline]
pub fn resolve_length(
    value: LengthValue,
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<Option<LayoutUnit>, UnitDiagnostic> {
    match value {
        LengthValue::Auto => Ok(None),
        LengthValue::Keyword(k) if k.is_intrinsic() || k == SizeKeyword::Stretch => Ok(None),
        LengthValue::Px(px) if (px.to_bits() & 0x7fff_ffff) == 0 => Ok(Some(LayoutUnit::ZERO)),
        LengthValue::Px(px) => {
            LayoutUnit::saturating_from_f64(f64::from(px), Rounding::Trunc).map(Some)
        }
        other => resolve_length_slow(other, basis, calc),
    }
}

#[inline(never)]
fn resolve_length_slow(
    value: LengthValue,
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<Option<LayoutUnit>, UnitDiagnostic> {
    let px = match value {
        LengthValue::Auto => return Ok(None),
        LengthValue::Keyword(k) if k.is_intrinsic() || k == SizeKeyword::Stretch => {
            return Ok(None)
        }
        LengthValue::Keyword(_) => return Err(UnitDiagnostic::NeedsIntrinsicSize),
        LengthValue::Px(px) => f64::from(px),
        // A programmatic fraction that is not finite is refused whether or
        // not the basis is definite, in either representation.
        LengthValue::Percent(p) => {
            if !p.is_finite() {
                return Err(UnitDiagnostic::NanInput);
            }
            let Some(basis) = basis else { return Ok(None) };
            percent_px(basis, p)
        }
        LengthValue::AuthoredPercent(p) => return Ok(basis.map(|basis| p.against(basis))),
        LengthValue::Calc(id) => {
            let expr = calc.get(id);
            if expr.has_nan() || expr.fraction.is_infinite() {
                // A comparison's entry is marked by an infinite fraction;
                // every comparison the table holds reads its basis.
                let Some(compare) = calc.compare else {
                    return Err(UnitDiagnostic::NanInput);
                };
                let Some(basis) = basis else { return Ok(None) };
                compare(calc, id, basis)
            } else {
                let basis = if !expr.reads_basis() {
                    LayoutUnit::ZERO
                } else {
                    let Some(basis) = basis else { return Ok(None) };
                    basis
                };
                expr.at(basis)
            }
        }
    };
    LayoutUnit::saturating_from_f64(px, Rounding::Trunc).map(Some)
}

/// Resolve each length against its own axis basis.
#[inline]
pub fn resolve_lengths<const N: usize>(
    values: [LengthValue; N],
    bases: [Option<LayoutUnit>; N],
    calc: &CalcTable,
) -> Result<[Option<LayoutUnit>; N], UnitDiagnostic> {
    let mut resolved = [None; N];
    for i in 0..N {
        if values[i] != LengthValue::Auto {
            resolved[i] = resolve_length(values[i], bases[i], calc)?;
        }
    }
    Ok(resolved)
}

#[inline]
fn resolve_nonneg_one(
    value: LengthValue,
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<LayoutUnit, UnitDiagnostic> {
    match value {
        LengthValue::Auto => Ok(LayoutUnit::ZERO),
        LengthValue::Px(px) if (px.to_bits() & 0x7fff_ffff) == 0 => Ok(LayoutUnit::ZERO),
        LengthValue::Px(px) => Ok(
            LayoutUnit::saturating_from_f64(f64::from(px), Rounding::Trunc)?.max(LayoutUnit::ZERO),
        ),
        // CSS Box Sizing 3 §5.2.1: a cyclic percentage in an edge resolves against 0
        // during intrinsic sizing, so `calc()` keeps its fixed length terms.
        LengthValue::Calc(_) if basis.is_none() => {
            Ok(resolve_length_slow(value, Some(LayoutUnit::ZERO), calc)?
                .unwrap_or(LayoutUnit::ZERO)
                .max(LayoutUnit::ZERO))
        }
        other => Ok(resolve_length_slow(other, basis, calc)?
            .unwrap_or(LayoutUnit::ZERO)
            .max(LayoutUnit::ZERO)),
    }
}

/// Resolve four non-negative edge lengths (such as padding) against a shared basis.
#[inline]
pub fn resolve_nonneg_edges(
    values: &[LengthValue; 4],
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<[LayoutUnit; 4], UnitDiagnostic> {
    if let [LengthValue::Px(t), LengthValue::Px(r), LengthValue::Px(b), LengthValue::Px(l)] =
        *values
    {
        let tb = t.to_bits();
        let rb = r.to_bits();
        let bb = b.to_bits();
        let lb = l.to_bits();
        if ((tb | rb | bb | lb) & 0x7fff_ffff) == 0 {
            return Ok([LayoutUnit::ZERO; 4]);
        }
        let top =
            LayoutUnit::saturating_from_f64(f64::from(t), Rounding::Trunc)?.max(LayoutUnit::ZERO);
        if tb == bb {
            if tb == rb && tb == lb {
                return Ok([top, top, top, top]);
            }
            if rb == lb {
                let side = LayoutUnit::saturating_from_f64(f64::from(r), Rounding::Trunc)?
                    .max(LayoutUnit::ZERO);
                return Ok([top, side, top, side]);
            }
        }
        return Ok([
            top,
            LayoutUnit::saturating_from_f64(f64::from(r), Rounding::Trunc)?.max(LayoutUnit::ZERO),
            LayoutUnit::saturating_from_f64(f64::from(b), Rounding::Trunc)?.max(LayoutUnit::ZERO),
            LayoutUnit::saturating_from_f64(f64::from(l), Rounding::Trunc)?.max(LayoutUnit::ZERO),
        ]);
    }
    resolve_nonneg_edges_slow(values, basis, calc)
}

#[cold]
#[inline(never)]
fn resolve_nonneg_edges_slow(
    values: &[LengthValue; 4],
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<[LayoutUnit; 4], UnitDiagnostic> {
    Ok([
        resolve_nonneg_one(values[0], basis, calc)?,
        resolve_nonneg_one(values[1], basis, calc)?,
        resolve_nonneg_one(values[2], basis, calc)?,
        resolve_nonneg_one(values[3], basis, calc)?,
    ])
}

#[inline]
fn resolve_signed_one(
    value: LengthValue,
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<LayoutUnit, UnitDiagnostic> {
    match value {
        LengthValue::Auto => Ok(LayoutUnit::ZERO),
        LengthValue::Px(px) if (px.to_bits() & 0x7fff_ffff) == 0 => Ok(LayoutUnit::ZERO),
        LengthValue::Px(px) => LayoutUnit::saturating_from_f64(f64::from(px), Rounding::Trunc),
        // CSS Box Sizing 3 §5.2.1: a cyclic percentage in an edge resolves against 0
        // during intrinsic sizing, so `calc()` keeps its fixed length terms.
        LengthValue::Calc(_) if basis.is_none() => {
            Ok(resolve_length_slow(value, Some(LayoutUnit::ZERO), calc)?
                .unwrap_or(LayoutUnit::ZERO))
        }
        other => Ok(resolve_length_slow(other, basis, calc)?.unwrap_or(LayoutUnit::ZERO)),
    }
}

/// Used physical margins. CSS Box 4 §3.3 truncates adjoining margins before
/// sizing and placement, while leaving their computed values intact.
#[inline]
pub fn resolve_margins(
    style: &BoxStyle,
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<[LayoutUnit; 4], UnitDiagnostic> {
    let mut margins = resolve_signed_edges(&style.margin, basis, calc)?;
    if style.trimmed_margins != [false; 4] {
        for (value, trim) in margins.iter_mut().zip(style.trimmed_margins) {
            if trim {
                *value = LayoutUnit::ZERO;
            }
        }
    }
    Ok(margins)
}

/// Resolve four signed edge lengths (such as margin, with `auto` mapped to zero) against a shared basis.
#[inline]
pub fn resolve_signed_edges(
    values: &[LengthValue; 4],
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<[LayoutUnit; 4], UnitDiagnostic> {
    if let [LengthValue::Px(t), LengthValue::Px(r), LengthValue::Px(b), LengthValue::Px(l)] =
        *values
    {
        let tb = t.to_bits();
        let rb = r.to_bits();
        let bb = b.to_bits();
        let lb = l.to_bits();
        if ((tb | rb | bb | lb) & 0x7fff_ffff) == 0 {
            return Ok([LayoutUnit::ZERO; 4]);
        }
        let top = LayoutUnit::saturating_from_f64(f64::from(t), Rounding::Trunc)?;
        if tb == bb {
            if tb == rb && tb == lb {
                return Ok([top, top, top, top]);
            }
            if rb == lb {
                let side = LayoutUnit::saturating_from_f64(f64::from(r), Rounding::Trunc)?;
                return Ok([top, side, top, side]);
            }
        }
        return Ok([
            top,
            LayoutUnit::saturating_from_f64(f64::from(r), Rounding::Trunc)?,
            LayoutUnit::saturating_from_f64(f64::from(b), Rounding::Trunc)?,
            LayoutUnit::saturating_from_f64(f64::from(l), Rounding::Trunc)?,
        ]);
    }
    resolve_signed_edges_slow(values, basis, calc)
}

#[cold]
#[inline(never)]
fn resolve_signed_edges_slow(
    values: &[LengthValue; 4],
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<[LayoutUnit; 4], UnitDiagnostic> {
    Ok([
        resolve_signed_one(values[0], basis, calc)?,
        resolve_signed_one(values[1], basis, calc)?,
        resolve_signed_one(values[2], basis, calc)?,
        resolve_signed_one(values[3], basis, calc)?,
    ])
}
