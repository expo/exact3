//! Canvas 2D draw request/reply seam types (LLP 1210.000 D1).

use exact_canvas::{Frame, Rgba};
use exact_plan::Value;
use std::fmt::Write as _;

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
        super::json_fmt::quote(self.surface, &mut s);
        s.push_str(",\"args\":");
        let named = !self.names.is_empty();
        s.push(if named { '{' } else { '[' });
        for (i, v) in self.args.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            if named {
                super::json_fmt::quote(&self.names[i], &mut s);
                s.push(':');
            }
            super::json_fmt::value_json(v, &mut s);
        }
        s.push(if named { '}' } else { ']' });
        let f = &self.frame;
        let _ = write!(
            s,
            ",\"frame\":{{\"time\":{},\"mounted\":{},\"cause\":\"{}\",\"causes\":[",
            super::json_fmt::num(f.time),
            super::json_fmt::num(f.mounted),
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
            super::json_fmt::num(f.width),
            super::json_fmt::num(f.height),
            f.pixel_width,
            f.pixel_height,
            super::json_fmt::num(f.scale)
        );
        s.pop();
        if let Some(c) = self.current_color {
            let _ = write!(
                s,
                ",\"currentColor\":[{},{},{},{}]",
                c.r,
                c.g,
                c.b,
                super::json_fmt::num(c.a)
            );
        }
        if self.p3 {
            s.push_str(",\"colorSpace\":\"display-p3\"");
        }
        let _ = write!(s, ",\"rtl\":{}}}", self.rtl);
        s
    }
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

/// What a source did with a draw request.
#[derive(Debug)]
pub enum Drawn {
    /// It drew: here is the result.
    Now(DrawReply),
    /// It will reply through [`Runner::canvas_reply`].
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
