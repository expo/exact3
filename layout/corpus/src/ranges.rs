use crate::generate::Family;
use std::{fmt, ops::Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    Development,
    HeldOut,
}

impl Set {
    pub const BOTH: [Self; 2] = [Self::Development, Self::HeldOut];

    pub fn name(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::HeldOut => "held-out",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Corpus {
    pub family: Option<Family>,
    development: u64,
    held_out: u64,
}

pub const PER_FAMILY: u64 = 500;
pub const LEGACY: Corpus = Corpus {
    family: None,
    development: 0,
    held_out: 3000,
};

pub const CORPORA: &[Corpus] = &[
    LEGACY,
    Corpus::new(Family::Wrapping, 6000, 6500),
    Corpus::new(Family::Inline, 7000, 7500),
    Corpus::new(Family::Floats, 8000, 8500),
    Corpus::new(Family::Scroll, 9000, 9500),
    Corpus::new(Family::Margins, 10000, 10500),
    Corpus::new(Family::Sizing, 11000, 11500),
    Corpus::new(Family::Replaced, 12000, 12500),
    Corpus::new(Family::Deep, 13000, 13500),
    Corpus::new(Family::Columns, 14000, 14500),
    Corpus::new(Family::LineClamp, 15000, 15500),
    Corpus::new(Family::ButtonContent, 16000, 16500),
    Corpus::new(Family::GridStyle, 17000, 17500),
    Corpus::new(Family::LengthMath, 18000, 18500),
];

impl Corpus {
    const fn new(family: Family, development: u64, held_out: u64) -> Self {
        Self {
            family: Some(family),
            development,
            held_out,
        }
    }

    /// The added families use the current harness: classic gutters, decoded
    /// images, every scroll container's port, text lines and inline pieces.
    /// The original six keep the harness they were captured with.
    pub fn current(self) -> bool {
        self.family.is_some()
    }

    pub fn captures_column_fragments(self) -> bool {
        self.family == Some(Family::Columns)
    }

    pub fn len(self) -> u64 {
        PER_FAMILY * self.families().len() as u64
    }

    pub fn seeds(self, set: Set) -> Range<u64> {
        let start = match set {
            Set::Development => self.development,
            Set::HeldOut => self.held_out,
        };
        start..start + self.len()
    }

    pub fn families(&self) -> &[Family] {
        self.family
            .as_ref()
            .map_or(&Family::LEGACY, std::slice::from_ref)
    }

    pub fn containing(seed: u64, set: Set) -> Option<Self> {
        CORPORA
            .iter()
            .copied()
            .find(|c| c.seeds(set).contains(&seed))
    }

    pub fn for_seed(seed: u64) -> Self {
        Self::containing(seed, Set::Development)
            .or_else(|| Self::containing(seed, Set::HeldOut))
            .expect("seed belongs to a declared range")
    }

    pub fn file(self, name: &str) -> String {
        match self.family {
            None => name.into(),
            Some(family) => format!("{family}/{name}"),
        }
    }
}

impl fmt::Display for Corpus {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.family {
            None => output.write_str("legacy"),
            Some(family) => family.fmt(output),
        }
    }
}

#[cfg(test)]
pub fn seeds(set: Set) -> impl Iterator<Item = u64> {
    CORPORA.iter().flat_map(move |c| c.seeds(set))
}

pub fn selected(name: &str) -> Result<Corpus, String> {
    CORPORA
        .iter()
        .copied()
        .find(|c| c.to_string() == name)
        .ok_or_else(|| {
            format!(
                "Unknown corpus {name}; choose {}",
                CORPORA
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}
