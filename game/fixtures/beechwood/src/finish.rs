//! The wood's two effects of its own. `Lens` works in scene light before tone
//! mapping: a colour fringe toward the corners, and a vignette. `Film` works
//! after it: a split-tone grade and a grain that moves from frame to frame.

use exact_game_core::components;
use exact_game_derive::Data;
use exact_game_post::{Effect, ParameterKind, Parameters, SnippetField};

/// A colour fringe and a vignette.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Lens {
    /// How far the red and blue part at the corners, in pixels.
    pub fringe: f32,
    /// How dark the corners go.
    pub vignette: f32,
}

impl Default for Lens {
    fn default() -> Self {
        Lens {
            fringe: 1.6,
            vignette: 0.42,
        }
    }
}

/// A split-tone grade and a moving grain.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Film {
    pub grain: f32,
    /// Changes the grain each frame.
    pub frame: f32,
    /// How far the shadows lean cool and the highlights warm.
    pub split: f32,
    /// Light added to the blacks.
    pub lift: f32,
}

impl Default for Film {
    fn default() -> Self {
        Film {
            grain: 0.035,
            frame: 0.0,
            split: 0.5,
            lift: 0.012,
        }
    }
}

components! { looks: [Lens, Film], }

const fn field(name: &'static str) -> SnippetField {
    SnippetField {
        name,
        blend: ParameterKind::Blend,
    }
}

impl Effect for Lens {
    const NAME: &'static str = "beech-lens";
    const GLOBALS: bool = true;
    const WGSL: &'static str = include_str!("shaders/lens.wgsl");
    const FIELDS: &'static [SnippetField] = &[field("fringe"), field("vignette")];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.fringe);
        out.f32(self.vignette);
    }
}

impl Effect for Film {
    const NAME: &'static str = "beech-film";
    const FIELDS: &'static [SnippetField] = &[
        field("grain"),
        field("frame"),
        field("split"),
        field("lift"),
    ];
    const WGSL: &'static str = include_str!("shaders/film.wgsl");
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.grain);
        out.f32(self.frame);
        out.f32(self.split);
        out.f32(self.lift);
    }
}
