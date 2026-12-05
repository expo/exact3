//! The authored distances before and after a list’s scroll port.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
/// One side of a `reach-margin`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Length {
    Px(f64),
    /// Of the port's extent along the list's axis.
    Percent(f64),
}

/// How far past the port, before and after it, an edge row may be when its
/// edge fires. The default is one port each side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Margin([Length; 2]);

impl Default for Margin {
    fn default() -> Self {
        Self([Length::Percent(100.0); 2])
    }
}

impl Margin {
    /// One or two nonnegative px or % lengths (the compiler's
    /// `lower-reach-margin`); one value is both sides.
    pub fn parse(text: &str) -> Option<Self> {
        let length = |part: &str| {
            let part = part.to_ascii_lowercase();
            let (number, unit): (&str, fn(f64) -> Length) = match part.strip_suffix("px") {
                Some(n) => (n, Length::Px),
                None => (part.strip_suffix('%')?, Length::Percent),
            };
            let n = number.parse::<f64>().ok()?;
            (n.is_finite() && n >= 0.0).then(|| unit(n))
        };
        let parts: Vec<_> = text.split_ascii_whitespace().map(length).collect();
        match parts[..] {
            [Some(both)] => Some(Self([both; 2])),
            [Some(before), Some(after)] => Some(Self([before, after])),
            _ => None,
        }
    }
    /// The margin in px for a port of `port` along the list's axis.
    pub fn resolve(self, port: f64) -> [f64; 2] {
        self.0.map(|side| match side {
            Length::Px(n) => n,
            Length::Percent(n) => port * n / 100.0,
        })
    }
}
