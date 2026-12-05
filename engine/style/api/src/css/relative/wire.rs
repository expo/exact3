//! Retained lengths on incoming style patches. Exports still carry computed pixels.

use super::{Relative, Unit};
use crate::css::wire_codec::{Reader, Writer};
use crate::css::{DecodeError, StyleProps, StyleValue};
use crate::StyleId;

pub fn encode(relative: &Relative, w: &mut Writer) {
    w.u16(relative.0.len() as u16);
    let mut bytes = Vec::new();
    relative.encode(&mut bytes);
    w.bytes(&bytes);
}

pub fn decode(style: &mut StyleProps, r: &mut Reader<'_>) -> Result<(), DecodeError> {
    let count = usize::from(r.u16()?);
    if count > style.mask.iter().count() {
        return Err(DecodeError::InvalidRelativeLength);
    }
    let mut previous = None;
    for _ in 0..count {
        let row = r.u32()?;
        let id = StyleId::from_bit(row).ok_or(DecodeError::InvalidRelativeLength)?;
        if !style.mask.has(id) || previous.is_some_and(|p| row <= p) {
            return Err(DecodeError::InvalidRelativeLength);
        }
        previous = Some(row);
        let unit = match r.u8()? {
            0 => Unit::Rem,
            1 => Unit::Em,
            2 => Unit::TextStyle(r.u8()?),
            3 => Unit::Hairline,
            4 => Unit::Ramp(r.u8()?),
            5 => Unit::TextStyleAtMost(r.u8()?),
            6 => Unit::Viewport(
                *crate::css::ViewportUnit::ALL
                    .get(usize::from(r.u8()?))
                    .ok_or(DecodeError::InvalidRelativeLength)?,
            ),
            _ => return Err(DecodeError::InvalidRelativeLength),
        };
        let n = r.f32()?;
        let num = exact_num::Shortest(f64::from(n));
        let text = match unit {
            Unit::Rem => format!("{num}rem"),
            Unit::Em => format!("{num}em"),
            Unit::Viewport(u) => format!("{num}{}", u.name()),
            Unit::Hairline if n == 1.0 => "-exact-hairline".into(),
            Unit::TextStyle(i) | Unit::TextStyleAtMost(i) => {
                let name = crate::TEXT_STYLES
                    .get(usize::from(i))
                    .ok_or(DecodeError::InvalidRelativeLength)?
                    .name;
                if matches!(unit, Unit::TextStyleAtMost(_)) {
                    format!("min(-exact-{name}, {num}px)")
                } else {
                    format!("-exact-{name}")
                }
            }
            Unit::Ramp(i) if n == 1.0 => format!(
                "-exact-{}",
                crate::LENGTH_RAMPS
                    .get(usize::from(i))
                    .ok_or(DecodeError::InvalidRelativeLength)?
                    .0
            ),
            _ => return Err(DecodeError::InvalidRelativeLength),
        };
        if super::of(id, &StyleValue::Text(text.into())).ok().flatten() != Some((unit, n)) {
            return Err(DecodeError::InvalidRelativeLength);
        }
        style.relative.put(id, Some((unit, n)));
    }
    Ok(())
}
