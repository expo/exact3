//! Canvas 2D draw seam types shared between data sources, carriers, and engines (LLP 1056).

use exact_canvas::{Frame, Rgba};
use exact_plan::Value;
use std::fmt::Write as _;

/// A canvas's content box in coordinate units and its device scale, as the
/// host that lays it out reports it; `bitmap` is an explicit bitmap size
/// (`bitmap-width`/`bitmap-height`, LLP 1056 D6 r3), stretched to the box.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Geometry {
    /// Content-box width, CSS px.
    pub width: f64,
    /// Content-box height, CSS px.
    pub height: f64,
    /// Device pixels per CSS px.
    pub scale: f64,
    /// An explicit bitmap size, when the author set one.
    pub bitmap: Option<(u32, u32)>,
    /// Its getContext settings.
    pub settings: Settings,
}

/// A canvas's `color-space` and `color-type`, HTML's getContext settings
/// (LLP 1100 D12a). A change is a new generation, as a new context would be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Settings {
    /// `display-p3`: colours and pixels are Display P3.
    pub p3: bool,
    /// `float16`: the bitmap is half floats (8 bytes a pixel).
    pub float16: bool,
}

/// The size limits (LLP 1056 D4, r3): what browsers enforce, and a total
/// budget of a quarter of physical memory, counting two bitmaps a canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Pixels per side.
    pub max_side: u32,
    /// Pixels per canvas.
    pub max_area: u64,
    /// Bytes charged across every canvas; `u64::MAX` where the browser owns
    /// the budget.
    pub budget: u64,
}

impl Limits {
    /// The web: the browser enforces its own.
    pub const WEB: Limits = Limits {
        max_side: 65_535,
        max_area: 268_435_456,
        budget: u64::MAX,
    };

    /// A native host with `physical` bytes of memory; `ios` takes WebKit's
    /// iOS area (8,192²).
    pub fn native(physical: u64, ios: bool) -> Limits {
        Limits {
            max_side: 65_535,
            max_area: if ios { 67_108_864 } else { 268_435_456 },
            budget: physical / 4,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Limits::WEB
    }
}

/// One draw, as the source is asked it.
#[derive(Debug)]
pub struct DrawRequest<'a> {
    /// The canvas's lifetime id: unique in the process.
    pub canvas: u64,
    /// Its size generation; a new one starts a fresh recorder.
    pub generation: u32,
    /// The request's sequence number within the canvas.
    pub seq: u64,
    /// The surface's name.
    pub surface: &'a str,
    /// Its arguments, positional or in the authored names' order.
    pub args: &'a [Value],
    /// The authored argument names, empty for positional calls.
    pub names: &'a [String],
    /// What the draw is told.
    pub frame: Frame,
    /// The canvas node's `color`, for `currentColor`.
    pub current_color: Option<Rgba>,
    /// The canvas node's `direction` is `rtl`.
    pub rtl: bool,
    /// The canvas is `display-p3` (LLP 1100 D12a).
    pub p3: bool,
}

impl DrawRequest<'_> {
    /// The request as the TypeScript seam reads it (`canvas/recorder.js`):
    /// `{canvas, generation, seq, surface, args, frame}`, the arguments as
    /// a GPU surface's `bind` receives them.
    pub fn json(&self) -> String {
        let mut s = format!(
            "{{\"canvas\":{},\"generation\":{},\"seq\":{},\"surface\":",
            self.canvas, self.generation, self.seq
        );
        crate::encoding::quote(self.surface, &mut s);
        s.push_str(",\"args\":");
        let named = !self.names.is_empty();
        s.push(if named { '{' } else { '[' });
        for (i, v) in self.args.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            if named {
                crate::encoding::quote(&self.names[i], &mut s);
                s.push(':');
            }
            crate::encoding::value_json(v, &mut s);
        }
        s.push(if named { '}' } else { ']' });
        let f = &self.frame;
        let _ = write!(
            s,
            ",\"frame\":{{\"time\":{},\"mounted\":{},\"cause\":\"{}\",\"causes\":[",
            crate::encoding::num(f.time),
            crate::encoding::num(f.mounted),
            f.cause.primary()
        );
        for (i, c) in f.cause.names().iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = write!(s, "\"{c}\"");
        }
        let _ = write!(
            s,
            "],\"width\":{},\"height\":{},\"pixelWidth\":{},\"pixelHeight\":{},\"scale\":{}}}}}",
            crate::encoding::num(f.width),
            crate::encoding::num(f.height),
            f.pixel_width,
            f.pixel_height,
            crate::encoding::num(f.scale)
        );
        s.pop();
        if let Some(c) = self.current_color {
            let _ = write!(
                s,
                ",\"currentColor\":[{},{},{},{}]",
                c.r,
                c.g,
                c.b,
                crate::encoding::num(c.a)
            );
        }
        if self.p3 {
            s.push_str(",\"colorSpace\":\"display-p3\"");
        }
        let _ = write!(s, ",\"rtl\":{}}}", self.rtl);
        s
    }
}

/// What a source did with a draw request.
#[derive(Debug)]
pub enum Drawn {
    /// It drew: here is the result.
    Now(DrawReply),
    /// It will reply asynchronously.
    Later,
}

/// A draw's result.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DrawReply {
    /// The recorded lists, in order.
    pub lists: Vec<Vec<u8>>,
    /// Whether it asked for another frame.
    pub wants_frame: bool,
    /// What it threw, if it threw; the lists hold what it did before.
    pub error: Option<String>,
    /// Development notes (ignored stage-2 values).
    pub notes: Vec<String>,
}

impl DrawReply {
    /// A TypeScript seam's reply ([`exact_canvas::seam`]), or its fault as
    /// the draw's error.
    pub fn from_seam(json: &str) -> DrawReply {
        match exact_canvas::seam::reply(json) {
            Ok(r) => DrawReply {
                lists: r.lists,
                wants_frame: r.frame,
                error: r.error,
                notes: r.notes,
            },
            Err(e) => DrawReply {
                error: Some(e),
                ..Default::default()
            },
        }
    }
}
