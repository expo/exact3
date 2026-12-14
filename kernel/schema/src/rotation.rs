//! CSS rotate values shared by the style engine and native presentation (LLP 1077 D8).
use alloc::vec::Vec;

/// An angle in degrees: `deg`, `rad`, `grad`, `turn`, or a bare number.
fn angle(word: &str) -> Option<f32> {
    let lower = word.to_ascii_lowercase();
    let (number, per_degree) = [
        ("deg", 1.0),
        ("grad", 0.9),
        ("rad", 180.0 / core::f32::consts::PI),
        ("turn", 360.0),
    ]
    .into_iter()
    .find_map(|(unit, k)| lower.strip_suffix(unit).map(|n| (n, k)))
    .unwrap_or((&lower, 1.0));
    let n = exact_num::parse_f32(number).ok()? * per_degree;
    n.is_finite().then_some(n)
}

/// Parse an axis and an angle in degrees. A bare angle rotates around z.
pub fn parse(text: &str) -> Option<([f32; 3], f32)> {
    let words: Vec<&str> = text.split_ascii_whitespace().collect();
    match words[..] {
        [none] if none.eq_ignore_ascii_case("none") => Some(([0.0, 0.0, 1.0], 0.0)),
        [a] => Some(([0.0, 0.0, 1.0], angle(a)?)),
        [axis, a] | [a, axis] if angle(a).is_some() && axis.len() == 1 => {
            let axis = match axis.to_ascii_lowercase().as_str() {
                "x" => [1.0, 0.0, 0.0],
                "y" => [0.0, 1.0, 0.0],
                "z" => [0.0, 0.0, 1.0],
                _ => return None,
            };
            Some((axis, angle(a)?))
        }
        [first, second, third, last] => {
            // Four bare numbers use the existing axis-first order.
            let (axis, a) = if exact_num::parse_f32(first).is_ok() {
                ([first, second, third], last)
            } else {
                ([second, third, last], first)
            };
            let v = axis.map(|n| exact_num::parse_f32(n).ok().filter(|n| n.is_finite()));
            let [Some(x), Some(y), Some(z)] = v else {
                return None;
            };
            (x != 0.0 || y != 0.0 || z != 0.0).then_some(([x, y, z], angle(a)?))
        }
        _ => None,
    }
}
