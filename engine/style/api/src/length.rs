//! Pure authored lengths, geometry primitives, and gradient/shadow descriptors
//! (LLP 1210.000 D1; zero Taffy/layout code).

use alloc::string::String;

/// Most shadows one `box-shadow` takes: a bound on what crosses to a host.
pub const MAX_SHADOWS: usize = 8;

/// Most stops one gradient takes: a bound on what crosses to a native host.
pub const MAX_STOPS: usize = 64;

/// Most layers one `background-image` takes.
pub const MAX_LAYERS: usize = 4;

/// CSS line-height, preserved through inheritance and resolved per receiving font.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    /// The receiving font's natural metrics.
    Normal,
    /// A unitless multiple of the receiving font size.
    Number(f32),
    /// An absolute length in logical pixels.
    Length(f32),
}

impl LineHeight {
    /// Resolve after inheritance; `None` means normal, including distinct `Some(0)`.
    pub fn resolve(self, font_size: f32) -> Option<f32> {
        match self {
            Self::Normal => None,
            Self::Number(n) => Some(n * font_size),
            Self::Length(n) => Some(n),
        }
    }

    /// All stored numbers must be finite.
    pub fn is_finite(self) -> bool {
        match self {
            Self::Normal => true,
            Self::Number(n) | Self::Length(n) => n.is_finite(),
        }
    }

    /// CSS refuses negative line heights.
    pub fn is_valid(self) -> bool {
        self.is_finite()
            && match self {
                Self::Normal => true,
                Self::Number(n) | Self::Length(n) => n >= 0.0,
            }
    }

    /// The CSS spelling. Percentages and font-relative lengths are unsupported.
    pub fn css(self) -> String {
        match self {
            Self::Normal => "normal".into(),
            Self::Number(n) => exact_num::text!("{}", exact_num::Shortest32(n)),
            Self::Length(n) => exact_num::text!("{}px", exact_num::Shortest32(n)),
        }
    }
}

/// Two floats.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    /// Horizontal.
    pub x: f32,
    /// Vertical.
    pub y: f32,
}

/// An edge of the viewport: which safe-area inset an `env()` length names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Edge {
    Top = 0,
    Right = 1,
    Bottom = 2,
    Left = 3,
}

impl Edge {
    pub const ALL: [Edge; 4] = [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left];

    pub fn name(self) -> &'static str {
        match self {
            Edge::Top => "top",
            Edge::Right => "right",
            Edge::Bottom => "bottom",
            Edge::Left => "left",
        }
    }

    pub fn from_name(name: &str) -> Option<Edge> {
        Edge::ALL.iter().copied().find(|e| e.name() == name)
    }

    pub fn from_index(i: u8) -> Option<Edge> {
        Edge::ALL.get(i as usize).copied()
    }
}

/// A layout region a native host reports beside the safe area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Region {
    SafeAreaCorners = 0,
    LayoutMargins = 1,
    LayoutMarginsCorners = 2,
    ReadableContent = 3,
    ReadableContentCorners = 4,
}

impl Region {
    pub const ALL: [Region; 5] = [
        Region::SafeAreaCorners,
        Region::LayoutMargins,
        Region::LayoutMarginsCorners,
        Region::ReadableContent,
        Region::ReadableContentCorners,
    ];

    pub fn prefix(self) -> &'static str {
        match self {
            Region::SafeAreaCorners => "-exact-safe-area-corners-inset-",
            Region::LayoutMargins => "-exact-layout-margins-inset-",
            Region::LayoutMarginsCorners => "-exact-layout-margins-corners-inset-",
            Region::ReadableContent => "-exact-readable-content-inset-",
            Region::ReadableContentCorners => "-exact-readable-content-corners-inset-",
        }
    }

    pub fn from_index(i: u8) -> Option<Region> {
        Region::ALL.get(i as usize).copied()
    }

    pub fn from_name(name: &str) -> Option<(Region, Edge)> {
        Region::ALL.iter().find_map(|r| {
            name.strip_prefix(r.prefix())
                .and_then(Edge::from_name)
                .map(|e| (*r, e))
        })
    }
}

/// A stop position before the box is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopUnit {
    Percent,
    Px,
    Auto,
}

/// A linear gradient's direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientDirection {
    Angle(f32),
    Corner { right: bool, bottom: bool },
}

/// CSS `<radial-extent>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    ClosestSide,
    ClosestCorner,
    FarthestSide,
    FarthestCorner,
}

/// CSS `<radial-size>`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RadialSize {
    Extent(Extent),
    Radii([GradientLength; 2]),
}

/// A `<length-percentage>` of a gradient position or radius.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientLength {
    Px(f32),
    Percent(f32),
}

impl GradientLength {
    pub fn resolve(self, side: f32) -> f32 {
        match self {
            Self::Px(px) => px,
            Self::Percent(p) => side * p / 100.0,
        }
    }
}

/// Where a gradient sits in a box of a given size, in the box's coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientGeometry {
    Linear {
        start: (f32, f32),
        end: (f32, f32),
    },
    Conic {
        center: (f32, f32),
        from: f32,
    },
    Radial {
        center: (f32, f32),
        radii: (f32, f32),
    },
}
