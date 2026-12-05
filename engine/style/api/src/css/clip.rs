//! CSS `clip-path`: `none`, `path([<fill-rule>,]? <string>)` in CSS pixels
//! from the border box, or (on an SVG element) a `clipPath` by reference,
//! `url(#id)` (LLP 1055.000 D10). The string is SVG path data in full, read
//! by the SVG path parser (LLP 1055.000 addendum A); the parsed commands
//! (absolute `M L C Z`) cross the Apple batch, so presenters parse no CSS.

use crate::css::svg::{parse_d_whole, Paint, PaintFallback, Seg};
use crate::schema::FillRule;

/// A validated clipping path. The initial value has no clipping.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClipPath {
    commands: Vec<(char, Vec<f32>)>,
    rule: FillRule,
    url: Option<Box<str>>,
}

impl ClipPath {
    /// `none`, `url(#id)`, or CSS's `path()`: an optional fill rule, then
    /// SVG path data in a quoted string. Data with any error is refused
    /// whole, as CSS refuses the declaration; so is data that draws nothing.
    /// On the web, once linked ([`crate::css::link_effects`]).
    pub fn parse(css: &str) -> Option<Self> {
        crate::css::effects::parse(css, |e| e.clip_path)
    }

    /// [`Self::parse`]'s grammar.
    pub fn grammar(css: &str) -> Option<Self> {
        let css = css.trim();
        if css == "none" {
            return Some(Self::default());
        }
        if let Some(Paint::Url(id, PaintFallback::Default)) = Paint::parse(css) {
            return Some(Self {
                url: Some(id),
                ..Self::default()
            });
        }
        let inner = css.strip_prefix("path(")?.strip_suffix(')')?.trim();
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
        Some(Self {
            commands,
            rule,
            url: None,
        })
    }

    /// Which points are inside: CSS's `nonzero` unless the value said
    /// `evenodd`.
    pub fn rule(&self) -> FillRule {
        self.rule
    }

    /// The `clipPath` a `url(#id)` names, if this is one.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }

    /// Empty for `none`; otherwise drawing commands in border-box coordinates.
    pub fn commands(&self) -> &[(char, Vec<f32>)] {
        &self.commands
    }

    /// Canonical, validated CSS (also the wire representation).
    pub fn css(&self) -> String {
        if let Some(id) = &self.url {
            return format!("url(#{id})");
        }
        if self.commands.is_empty() {
            return "none".into();
        }
        use std::fmt::Write as _;
        let mut text = String::from("path(");
        if self.rule == FillRule::Evenodd {
            text.push_str("evenodd, ");
        }
        text.push('"');
        for (i, (command, values)) in self.commands.iter().enumerate() {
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
