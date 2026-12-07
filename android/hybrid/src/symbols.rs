//! Portable Android Material and `app.forma` vector symbol encoding (`LLP 1224.000` D2).
//!
//! Resolves `ImageSource.kind == 2` names through `exact_kernel::symbol_path_in(..., SymbolSet::Material)`
//! and lowers SVG path strings through `exact_svg_parse` to a four-verb (`M`/`L`/`C`/`Z`) wire string
//! decoded once per unique symbol on HWUI `ExactCanvasView`.

use exact_kernel::{symbol_path_in, SymbolSet};
use exact_svg_parse::{parse_d_whole, parse_view_box, Seg};
use std::fmt::Write as _;

/// Wire prefix identifying an inline pre-parsed vector symbol payload.
pub const VECTOR_PREFIX: &str = "exact-vec:";

/// Resolve a `symbol:` tail (canonical role, alias, `sf/<role-name>`, or `app.forma` `icon|...`)
/// into a compact `exact-vec:` payload for Android HWUI rendering, or `None` if no path exists.
pub fn encode_symbol(source: &str) -> Option<String> {
    let art = symbol_path_in(source, SymbolSet::Material)?;
    let vb = parse_view_box(art.view_box)?;
    if vb.width <= 0.0 || vb.height <= 0.0 {
        return None;
    }
    let flags: u8 = u8::from(art.filled) | (u8::from(art.even_odd) << 1);
    let mut cmds = String::new();
    let mut has_segments = false;
    for part in art.d.split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = parse_d_whole(trimmed)?;
        for seg in path.0 {
            has_segments = true;
            match seg {
                Seg::Move(x, y) => {
                    cmds.push('M');
                    push_num(&mut cmds, x);
                    cmds.push(',');
                    push_num(&mut cmds, y);
                    cmds.push(';');
                }
                Seg::Line(x, y) => {
                    cmds.push('L');
                    push_num(&mut cmds, x);
                    cmds.push(',');
                    push_num(&mut cmds, y);
                    cmds.push(';');
                }
                Seg::Cubic(x1, y1, x2, y2, x, y) => {
                    cmds.push('C');
                    for (idx, v) in [x1, y1, x2, y2, x, y].into_iter().enumerate() {
                        if idx > 0 {
                            cmds.push(',');
                        }
                        push_num(&mut cmds, v);
                    }
                    cmds.push(';');
                }
                Seg::Close => cmds.push_str("Z;"),
            }
        }
    }
    if !has_segments {
        return None;
    }
    let mut out = String::with_capacity(VECTOR_PREFIX.len() + 32 + cmds.len());
    out.push_str(VECTOR_PREFIX);
    push_num(&mut out, vb.x);
    out.push(',');
    push_num(&mut out, vb.y);
    out.push(',');
    push_num(&mut out, vb.width);
    out.push(',');
    push_num(&mut out, vb.height);
    out.push(',');
    let _ = write!(&mut out, "{flags}:");
    out.push_str(&cmds);
    Some(out)
}

fn push_num(out: &mut String, v: f32) {
    let rounded = (v * 1000.0).round() / 1000.0;
    let clean = if rounded == 0.0 { 0.0 } else { rounded };
    if (clean - clean.round()).abs() < 1e-4 {
        let _ = write!(out, "{}", clean.round() as i32);
    } else {
        let mut buf = format!("{clean:.3}");
        while buf.ends_with('0') {
            buf.pop();
        }
        if buf.ends_with('.') {
            buf.pop();
        }
        out.push_str(&buf);
    }
}
