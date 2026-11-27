#![forbid(unsafe_code)]
//! Unicode normalization data selected by the Normalize unit (LLP 1189 E7).
use exact_js_vm::{BuiltinResult, NormalizeForm, NormalizeMeter, NormalizeProvider};

mod algorithm;

include!(concat!(env!("OUT_DIR"), "/normalization.rs"));

pub struct Unicode18;

impl NormalizeProvider for Unicode18 {
    fn normalize(
        &self,
        input: &[u16],
        form: NormalizeForm,
        meter: &mut NormalizeMeter<'_>,
    ) -> BuiltinResult<Vec<u16>> {
        algorithm::normalize(input, form, meter)
    }
}

fn decomposition(scalar: u32, compatibility: bool) -> Option<&'static [u32]> {
    let index = DECOMPOSITION
        .binary_search_by_key(&scalar, |row| row.0)
        .ok()?;
    let (_, canonical, compatible) = DECOMPOSITION[index];
    let word = if compatibility { compatible } else { canonical };
    let length = (word & 255) as usize;
    let at = (word >> 8) as usize;
    (length != 0).then_some(&MAPPING[at..at + length])
}

fn combining_class(scalar: u32) -> u8 {
    CLASSES
        .binary_search_by_key(&scalar, |row| row.0)
        .map_or(0, |i| CLASSES[i].1)
}

fn composition(starter: u32, trailing: u32) -> Option<u32> {
    let pair = (u64::from(starter) << 21) | u64::from(trailing);
    COMPOSITION
        .binary_search_by_key(&pair, |row| row.0)
        .ok()
        .map(|i| COMPOSITION[i].1)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_decomposition_requires_expansion_and_preserves_exclusions() {
        assert_eq!(
            decomposition(0x1f85, false),
            Some(&[0x03b1, 0x0314, 0x0301, 0x0345][..])
        );
        assert_eq!(decomposition(0xfb03, false), None);
        assert_eq!(decomposition(0xfb03, true), Some(&[0x66, 0x66, 0x69][..]));
        assert_eq!(composition(0x0308, 0x0301), None);
        assert_eq!(composition(0x0065, 0x0301), Some(0xe9));
        assert_eq!(combining_class(0x0315), 232);
    }
}
