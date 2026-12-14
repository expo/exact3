//! @ref LLP 1043.000 §3 D1 — the restricted CSS Shapes value vocabulary.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// A CSS `<length-percentage>` in a `shape-outside` value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeLength {
    /// Length in CSS pixels.
    Px(f32),
    /// Percentage of the reference extent.
    Percent(f32),
}

impl ShapeLength {
    fn parse(s: &str) -> Option<Self> {
        let (s, percent) = s.strip_suffix('%').map_or((s, false), |n| (n, true));
        let s = if percent {
            s
        } else {
            s.strip_suffix("px").unwrap_or(s)
        };
        // Rust's float parser also accepts inf/NaN; CSS numbers do not.
        if s.is_empty()
            || !s
                .bytes()
                .all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c))
        {
            return None;
        }
        let n = exact_num::parse_f32(s).ok()?;
        n.is_finite().then_some(if percent {
            Self::Percent(n)
        } else {
            Self::Px(n)
        })
    }

    fn value(self) -> f32 {
        match self {
            Self::Px(n) | Self::Percent(n) => n,
        }
    }

    fn css(self) -> String {
        match self {
            Self::Px(n) => format!("{}px", exact_num::Shortest32(n)),
            Self::Percent(n) => format!("{}%", exact_num::Shortest32(n)),
        }
    }
}

/// A CSS `<shape-radius>` in `circle()` or `ellipse()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeRadius {
    /// Non-negative `<length-percentage>`.
    Length(ShapeLength),
    /// `closest-side`.
    Closest,
    /// `farthest-side`.
    Farthest,
}

impl ShapeRadius {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "closest-side" => Some(Self::Closest),
            "farthest-side" => Some(Self::Farthest),
            _ => ShapeLength::parse(s)
                .filter(|n| n.value() >= 0.0)
                .map(Self::Length),
        }
    }

    fn css(self) -> String {
        match self {
            Self::Length(n) => n.css(),
            Self::Closest => "closest-side".into(),
            Self::Farthest => "farthest-side".into(),
        }
    }
}

/// The parsed basic shape stored inside [`ShapeOutside`].
#[derive(Clone, Debug, PartialEq, Default)]
pub enum BasicShape {
    /// `none` — uses the exclusion's entire reference box.
    #[default]
    None,
    /// `circle(<radius> at <x> <y>)`.
    Circle {
        /// Circle radius.
        radius: ShapeRadius,
        /// Center `[x, y]`.
        position: [ShapeLength; 2],
    },
    /// `ellipse(<rx> <ry> at <x> <y>)`.
    Ellipse {
        /// Radii `[rx, ry]`.
        radii: [ShapeRadius; 2],
        /// Center `[x, y]`.
        position: [ShapeLength; 2],
    },
    /// `inset(<top> <right> <bottom> <left> round <radius>)`.
    Inset {
        /// `[top, right, bottom, left]`.
        edges: [ShapeLength; 4],
        /// Uniform corner radius.
        radius: ShapeLength,
    },
    /// `polygon([nonzero | evenodd,] <x> <y>, ...)`.
    Polygon {
        /// Up to 64 `(x, y)` vertices.
        points: Arc<[(ShapeLength, ShapeLength)]>,
        /// `true` for `evenodd`, `false` for `nonzero`.
        evenodd: bool,
    },
}

/// A validated `shape-outside` value; default is `none` (the exclusion's box).
///
/// Accepts circle, ellipse, inset with one round radius, and up to 64 polygon
/// vertices. Polygon fill rules and disjoint band intervals are preserved.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ShapeOutside(BasicShape);

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CssShape {
    pub(crate) geometry: BasicShape,
    position_written: bool,
}

impl CssShape {
    /// Parse the supported CSS subset; unsupported syntax and nonfinite numbers fail.
    pub(crate) fn parse(input: &str) -> Option<Self> {
        let input = input.trim().to_ascii_lowercase();
        if input == "none" {
            return Some(Self::default());
        }
        let (name, body) = input.split_once('(')?;
        let body = body.strip_suffix(')')?;
        if body.contains(['(', ')']) {
            return None;
        }
        let tokens: Vec<_> = body.split_ascii_whitespace().collect();
        let shape = match name {
            "circle" | "ellipse" => {
                let at = tokens
                    .iter()
                    .position(|t| *t == "at")
                    .unwrap_or(tokens.len());
                let position = if at == tokens.len() {
                    center()
                } else {
                    match &tokens[at + 1..] {
                        ["center"] => center(),
                        [x, y] => [ShapeLength::parse(x)?, ShapeLength::parse(y)?],
                        _ => return None,
                    }
                };
                let radii = &tokens[..at];
                if name == "circle" {
                    let radius = match radii {
                        [] => ShapeRadius::Closest,
                        [r] => ShapeRadius::parse(r)?,
                        _ => return None,
                    };
                    BasicShape::Circle { radius, position }
                } else {
                    let radii = match radii {
                        [] => [ShapeRadius::Closest; 2],
                        [x, y] => [ShapeRadius::parse(x)?, ShapeRadius::parse(y)?],
                        _ => return None,
                    };
                    BasicShape::Ellipse { radii, position }
                }
            }
            "inset" => {
                let round = tokens
                    .iter()
                    .position(|t| *t == "round")
                    .unwrap_or(tokens.len());
                let radius = if round == tokens.len() {
                    ShapeLength::Px(0.0)
                } else {
                    match &tokens[round + 1..] {
                        [r] => ShapeLength::parse(r).filter(|r| r.value() >= 0.0)?,
                        _ => return None,
                    }
                };
                let values: Option<Vec<_>> = tokens[..round]
                    .iter()
                    .map(|v| ShapeLength::parse(v))
                    .collect();
                let values = values?;
                let edges = match values.as_slice() {
                    [a] => [*a; 4],
                    [a, b] => [*a, *b, *a, *b],
                    [a, b, c] => [*a, *b, *c, *b],
                    [a, b, c, d] => [*a, *b, *c, *d],
                    _ => return None,
                };
                BasicShape::Inset { edges, radius }
            }
            "polygon" => {
                let mut points = Vec::new();
                let mut evenodd = false;
                for (i, part) in body.split(',').enumerate() {
                    let part = part.trim();
                    if i == 0 && matches!(part, "nonzero" | "evenodd") {
                        evenodd = part == "evenodd";
                        continue;
                    }
                    let mut xy = part.split_ascii_whitespace();
                    let x = ShapeLength::parse(xy.next()?)?;
                    let y = ShapeLength::parse(xy.next()?)?;
                    if xy.next().is_some() || points.len() == 64 {
                        return None;
                    }
                    points.push((x, y));
                }
                if points.is_empty() {
                    return None;
                }
                BasicShape::Polygon {
                    points: points.into(),
                    evenodd,
                }
            }
            _ => return None,
        };
        Some(Self {
            geometry: shape,
            position_written: tokens.contains(&"at"),
        })
    }

    pub(crate) fn css(&self) -> String {
        self.geometry.css(self.position_written)
    }
}

impl BasicShape {
    /// Serialize a canonical value that parses back to this exact value.
    fn css(&self, write_position: bool) -> String {
        let position_css = |[x, y]: &[ShapeLength; 2]| {
            if write_position {
                format!(" at {} {}", x.css(), y.css())
            } else {
                String::new()
            }
        };
        match self {
            BasicShape::None => "none".into(),
            BasicShape::Circle { radius, position } => {
                format!("circle({}{})", radius.css(), position_css(position))
            }
            BasicShape::Ellipse { radii, position } => format!(
                "ellipse({} {}{})",
                radii[0].css(),
                radii[1].css(),
                position_css(position)
            ),
            BasicShape::Inset { edges, radius } => format!(
                "inset({} {} {} {} round {})",
                edges[0].css(),
                edges[1].css(),
                edges[2].css(),
                edges[3].css(),
                radius.css()
            ),
            BasicShape::Polygon { points, evenodd } => {
                let mut text = String::from(if *evenodd {
                    "polygon(evenodd, "
                } else {
                    "polygon("
                });
                for (i, (x, y)) in points.iter().enumerate() {
                    if i > 0 {
                        text.push_str(", ");
                    }
                    text.push_str(&x.css());
                    text.push(' ');
                    text.push_str(&y.css());
                }
                text.push(')');
                text
            }
        }
    }
}

impl ShapeOutside {
    /// Parse the supported CSS basic shape.
    pub fn parse(input: &str) -> Option<Self> {
        CssShape::parse(input).map(|parsed| Self(parsed.geometry))
    }

    /// Serialize the shape in CSS pixels and percentages.
    pub fn css(&self) -> String {
        self.0.css(true)
    }

    /// Whether this value uses the entire reference box.
    pub fn is_none(&self) -> bool {
        matches!(self.0, BasicShape::None)
    }

    /// Inspect the parsed basic shape for geometry resolution.
    pub fn shape(&self) -> &BasicShape {
        &self.0
    }
}

fn center() -> [ShapeLength; 2] {
    [ShapeLength::Percent(50.0); 2]
}

#[cfg(test)]
mod tests {
    use super::ShapeOutside;

    #[test]
    fn accepted_forms_round_trip() {
        for css in [
            "none",
            "NONE",
            "circle()",
            "circle(at center)",
            "circle(2)",
            "circle(2px)",
            "circle(20%)",
            "circle(closest-side)",
            "circle(farthest-side at 30% -5px)",
            "circle(.2e2 at center)",
            "ellipse()",
            "ellipse(at center)",
            "ellipse(10px 20%)",
            "ellipse(closest-side farthest-side at 10 30%)",
            "inset(1)",
            "inset(1 2)",
            "inset(1 2 3)",
            "inset(1 2 3 4 round 5%)",
            "inset(-2% round 3px)",
            "polygon(0 0)",
            "polygon(0 0, 1 1)",
            "polygon(0 0, 100% 0, 50% 100%)",
            "polygon(evenodd, 0 0, 100% 0, 50% 100%)",
            "polygon(nonzero, 0 0, 1px 0, 0 1px)",
        ] {
            let value = ShapeOutside::parse(css).unwrap_or_else(|| panic!("{css}"));
            assert_eq!(ShapeOutside::parse(&value.css()), Some(value), "{css}");
        }
        assert!(ShapeOutside::default().is_none());
        assert!(!ShapeOutside::parse("circle()").unwrap().is_none());
        let points = (0..64)
            .map(|i| format!("{i} {i}"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(ShapeOutside::parse(&format!("polygon({points})")).is_some());
        assert!(ShapeOutside::parse(&format!("polygon({points}, 65 65)")).is_none());
    }

    #[test]
    fn polygons_write_their_points_comma_separated() {
        for (text, css) in [
            (
                "polygon(0% 0%, 100% 50%, 0% 100%)",
                "polygon(0% 0%, 100% 50%, 0% 100%)",
            ),
            (
                "polygon(evenodd, 0px 0px, 10px 0px, 5px 8px)",
                "polygon(evenodd, 0px 0px, 10px 0px, 5px 8px)",
            ),
        ] {
            let shape = ShapeOutside::parse(text).unwrap();
            assert_eq!(shape.css(), css);
            assert_eq!(ShapeOutside::parse(&shape.css()), Some(shape));
        }
    }

    #[test]
    fn rejected_vocabulary_and_malformed_values() {
        for css in [
            "",
            "auto",
            "none none",
            "none()",
            "path('M 0 0')",
            "url(x)",
            "border-box",
            "circle() border-box",
            "circle (1)",
            "circle(1em)",
            "circle(-1)",
            "circle(NaN)",
            "circle(inf)",
            "circle(1e40)",
            "circle(at left)",
            "circle(at left top)",
            "circle(at 1)",
            "circle(1 2)",
            "circle(1 at center center)",
            "circle(1 at 1 2 3)",
            "circle(calc(1px))",
            "ellipse(1)",
            "ellipse(1 -2)",
            "ellipse(1 2 3)",
            "inset()",
            "inset(1 2 3 4 5)",
            "inset(1 round)",
            "inset(1 round -2)",
            "inset(1 round 2 3)",
            "inset(1 round 2 / 3)",
            "inset(1 / 2)",
            "polygon()",
            "polygon(evenodd)",
            "polygon(0, 1)",
            "polygon(0 0,)",
            "polygon(0 0 1 1)",
            "polygon(winding, 0 0)",
            "circle(1))",
            "circle(1) junk",
            "circle(1%px)",
        ] {
            assert!(ShapeOutside::parse(css).is_none(), "accepted {css}");
        }
    }
}
