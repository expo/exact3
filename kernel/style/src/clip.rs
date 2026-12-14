//! CSS `clip-path`: a basic shape, `none`, `path([<fill-rule>,]? <string>)` in CSS pixels
//! from the border box, or (on an SVG element) a `clipPath` by reference,
//! `url(#id)` (LLP 1055.000 D10). The string is SVG path data in full, read
//! by the SVG path parser (LLP 1055.000 addendum A); the parsed commands
//! (absolute `M L C Z`) cross the Apple batch, so presenters parse no CSS.

use crate::generated::FillRule;
use crate::shape::{BasicShape, CssShape};
use crate::svg::{parse_d_whole, Paint, PaintFallback, Seg};

/// A validated clipping path. The initial value has no clipping.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClipPath(Clip);

#[derive(Debug, Clone, PartialEq, Default)]
enum Clip {
    #[default]
    None,
    Url(Box<str>),
    Path(FillRule, Vec<(char, Vec<f32>)>),
    Shape(Box<CssShape>),
}

impl ClipPath {
    /// Parse a CSS clip with the linked effects grammar.
    pub fn parse(css: &str) -> Option<Self> {
        crate::style::effects::parse(css, |e| e.clip_path)
    }

    /// [`Self::parse`]'s grammar.
    pub(crate) fn grammar(css: &str) -> Option<Self> {
        let css = css.trim();
        if css == "none" {
            return Some(Self::default());
        }
        if let Some(Paint::Url(id, PaintFallback::Default)) = Paint::parse(css) {
            return Some(Self(Clip::Url(id)));
        }
        let Some(inner) = css.strip_prefix("path(") else {
            return CssShape::parse(css).map(|shape| match shape.geometry {
                BasicShape::None => Self::default(),
                _ => Self(Clip::Shape(Box::new(shape))),
            });
        };
        let inner = inner.strip_suffix(')')?.trim();
        let (rule, inner) = match inner.split_once(',') {
            Some((rule, rest)) if !rule.trim_start().starts_with(['"', '\'']) => {
                (FillRule::from_name(rule.trim())?, rest.trim())
            }
            _ => (FillRule::Nonzero, inner),
        };
        let quote = inner.chars().next()?;
        if quote != '\'' && quote != '"' {
            return None;
        }
        let data = inner.strip_prefix(quote)?.strip_suffix(quote)?;
        if data.contains(quote) {
            return None;
        }
        let commands = parse_d_whole(data)?
            .0
            .into_iter()
            .map(|seg| match seg {
                Seg::Move(x, y) => ('M', vec![x, y]),
                Seg::Line(x, y) => ('L', vec![x, y]),
                Seg::Cubic(a, b, c, d, x, y) => ('C', vec![a, b, c, d, x, y]),
                Seg::Close => ('Z', Vec::new()),
            })
            .collect();
        Some(Self(Clip::Path(rule, commands)))
    }

    /// The fill rule of the path or polygon.
    pub fn rule(&self) -> FillRule {
        match &self.0 {
            Clip::Path(rule, _) => *rule,
            Clip::Shape(shape)
                if matches!(shape.geometry, BasicShape::Polygon { evenodd: true, .. }) =>
            {
                FillRule::Evenodd
            }
            _ => FillRule::Nonzero,
        }
    }

    /// The local SVG definition used by a reference clip.
    pub fn url(&self) -> Option<&str> {
        if let Clip::Url(id) = &self.0 {
            Some(id)
        } else {
            None
        }
    }

    /// Absolute drawing commands for a CSS `path()`.
    pub fn commands(&self) -> &[(char, Vec<f32>)] {
        if let Clip::Path(_, commands) = &self.0 {
            commands
        } else {
            &[]
        }
    }

    /// Canonical CSS, also used on the wire.
    pub fn css(&self) -> String {
        let (rule, commands) = match &self.0 {
            Clip::None => return "none".into(),
            Clip::Url(id) => return format!("url(#{id})"),
            Clip::Shape(shape) => return shape.css(),
            Clip::Path(rule, commands) => (rule, commands),
        };
        use std::fmt::Write as _;
        let mut text = String::from("path(");
        if *rule == FillRule::Evenodd {
            text.push_str("evenodd, ");
        }
        text.push('"');
        for (i, (command, values)) in commands.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            text.push(*command);
            for value in values {
                let _ = write!(text, " {}", exact_num::Shortest32(*value));
            }
        }
        text.push_str("\")");
        text
    }
}

#[cfg(test)]
mod tests {
    use super::ClipPath;
    use crate::{
        wire::codec::{Reader, Writer},
        DecodeError, StyleId, StyleMask, StyleProps, StyleValue,
    };

    #[test]
    fn clip_patch_round_trips_box_shapes_curves_and_local_references() {
        for css in [
            "inset(50%)",
            "inset(2px 5% 10px round 3px)",
            "circle(8px)",
            "ellipse(45% 30% at 50% 50%)",
            "polygon(evenodd, 0 0, 100% 0, 0 100%)",
            "path('M 0 0 C 1 2 3 4 5 6 Z')",
            "url(#crop)",
            "none",
        ] {
            let clip = ClipPath::parse(css).unwrap();
            assert_eq!(ClipPath::parse(&clip.css()), Some(clip));
            let mut style = StyleProps::default();
            style
                .set_dynamic(StyleId::ClipPath, &StyleValue::Text(css.into()))
                .unwrap();
            let mut bytes = Writer::new();
            style.encode_patch(&mut bytes);
            assert_eq!(
                StyleProps::decode_patch(&mut Reader::new(bytes.as_slice())).unwrap(),
                style
            );
        }
        assert!(!StyleId::ClipPath.affects_layout());
        let mut bad = Writer::new();
        bad.style_mask(StyleMask::of(StyleId::ClipPath));
        bad.style_mask(StyleMask::EMPTY);
        bad.string("path('M 0 NaN')");
        assert_eq!(
            StyleProps::decode_patch(&mut Reader::new(bad.as_slice())),
            Err(DecodeError::BadClipPath)
        );
    }

    #[test]
    fn curves_round_trip_and_invalid_paths_are_refused() {
        // Quadratics (and arcs) arrive as cubics: presenters draw four verbs.
        let path = ClipPath::parse("path('M0,0 C0,10 5,18 20,18 Q14,15 14,0 Z')").unwrap();
        assert_eq!(
            path.css(),
            "path(\"M 0 0 C 0 10 5 18 20 18 C 16 16 14 10 14 0 Z\")"
        );
        assert_eq!(ClipPath::parse(&path.css()), Some(path));
        assert_eq!(ClipPath::default().css(), "none");
        // SVG path data in full, relative and implicit commands included, and
        // a fill rule before it.
        let full = ClipPath::parse("path(evenodd, 'm10 10 h20 v20 h-20 z M0 0 l5 5')").unwrap();
        assert_eq!(full.rule(), crate::generated::FillRule::Evenodd);
        assert_eq!(
            full.css(),
            "path(evenodd, \"M 10 10 L 30 10 L 30 30 L 10 30 Z M 0 0 L 5 5\")"
        );
        assert_eq!(ClipPath::parse(&full.css()), Some(full));
        for data in [
            "path('M12 2a10 10 0 1 1 0 20a10 10 0 1 1 0-20Z')",
            "path('m2 2h20v20h-20z')",
        ] {
            let path = ClipPath::parse(data).unwrap();
            assert_eq!(ClipPath::parse(&path.css()), Some(path));
        }
        for bad in [
            "inset(50% round -1px)",
            "inset(10px 20px 30px 40px 50px)",
            "path('')",
            "path('M0 0 Z 1')",
            "path('M0 0 z 1')",
            "path('L 0 0')",
            "path('M 0 NaN')",
            "path('M 0 0 C 1 2')",
            "path('M 0 0 L 1 1,')",
            "path(winding, 'M 0 0 L 1 1')",
            "path('M 0 0');color:red",
        ] {
            assert!(ClipPath::parse(bad).is_none(), "{bad}");
        }
    }
}
