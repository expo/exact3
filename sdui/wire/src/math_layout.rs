//! Structural `MathBox` AST codec and pure-Rust `P9` box-layout pass (`LLP 1210.000` D6.1, S3b).
//!
//! Clients never ship a TeX parser: the server lowers bounded TeX into a binary `MathBox` AST.
//! Native hosts lay out `MathBox` over their live `MathTextMeasurer` (CoreText / HWUI) and
//! draw fraction rules / radical paths through `VectorScene`, keeping crisp Dynamic Type up to 106 pt.

use crate::codec::WireError;
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

pub const MAX_MATH_DEPTH: usize = 12;
pub const MAX_MATH_NODES: usize = 256;
pub const MAX_MATH_BYTES: usize = 16_384;

/// Structural math box AST (closed MathML Core / native box-layout subset).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MathBox {
    Row(Vec<MathBox>),
    Ident(String),
    Number(String),
    Op(String),
    Text(String),
    Frac {
        num: Box<MathBox>,
        den: Box<MathBox>,
    },
    Sqrt {
        body: Box<MathBox>,
        index: Option<Box<MathBox>>,
    },
    Sup {
        base: Box<MathBox>,
        sup: Box<MathBox>,
    },
    Sub {
        base: Box<MathBox>,
        sub: Box<MathBox>,
    },
    SubSup {
        base: Box<MathBox>,
        sub: Box<MathBox>,
        sup: Box<MathBox>,
    },
    Delimited {
        open: String,
        body: Box<MathBox>,
        close: String,
    },
    Matrix {
        rows: Vec<Vec<MathBox>>,
    },
}

/// Live glyph metrics returned by the host `TextMeasurer` (CoreText / HWUI / test double).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

/// Host text measurement seam for pure-Rust `P9` native math box layout.
pub trait MathTextMeasurer {
    fn measure(&self, text: &str, font_size_pt: f32, bold: bool) -> GlyphMetrics;
}

/// One positioned native text run emitted by `layout_math`.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionedTextRun {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub baseline_y: f32,
    pub font_size_pt: f32,
    pub bold: bool,
    pub text: String,
}

/// One vector rule/stroke segment (fraction bar or radical polyline) for `VectorScene`.
#[derive(Clone, Debug, PartialEq)]
pub struct MathRule {
    pub points: Vec<(f32, f32)>,
    pub thickness: f32,
}

/// Complete native math layout result ready for host text runs + `VectorScene` rules.
#[derive(Clone, Debug, PartialEq)]
pub struct MathLayout {
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
    pub runs: Vec<PositionedTextRun>,
    pub rules: Vec<MathRule>,
}

/// Validate AST node count and nesting depth ceilings before encoding or layout.
pub fn validate_math_ast(node: &MathBox) -> Result<usize, WireError> {
    fn walk(n: &MathBox, depth: usize, count: &mut usize) -> Result<(), WireError> {
        if depth > MAX_MATH_DEPTH {
            return Err(WireError::DepthExceeded);
        }
        *count += 1;
        if *count > MAX_MATH_NODES {
            return Err(WireError::BudgetExceeded);
        }
        match n {
            MathBox::Ident(_) | MathBox::Number(_) | MathBox::Op(_) | MathBox::Text(_) => Ok(()),
            MathBox::Row(items) => {
                for item in items {
                    walk(item, depth + 1, count)?;
                }
                Ok(())
            }
            MathBox::Frac { num, den } => {
                walk(num, depth + 1, count)?;
                walk(den, depth + 1, count)
            }
            MathBox::Sqrt { body, index } => {
                walk(body, depth + 1, count)?;
                if let Some(idx) = index {
                    walk(idx, depth + 1, count)?;
                }
                Ok(())
            }
            MathBox::Sup { base, sup } => {
                walk(base, depth + 1, count)?;
                walk(sup, depth + 1, count)
            }
            MathBox::Sub { base, sub } => {
                walk(base, depth + 1, count)?;
                walk(sub, depth + 1, count)
            }
            MathBox::SubSup { base, sub, sup } => {
                walk(base, depth + 1, count)?;
                walk(sub, depth + 1, count)?;
                walk(sup, depth + 1, count)
            }
            MathBox::Delimited { body, .. } => walk(body, depth + 1, count),
            MathBox::Matrix { rows } => {
                for row in rows {
                    for cell in row {
                        walk(cell, depth + 1, count)?;
                    }
                }
                Ok(())
            }
        }
    }
    let mut count = 0usize;
    walk(node, 0, &mut count)?;
    Ok(count)
}

/// Encode a validated `MathBox` AST into compact little-endian binary bytes.
pub fn encode_math_ast(node: &MathBox) -> Result<Vec<u8>, WireError> {
    validate_math_ast(node)?;
    let mut out = Vec::new();
    encode_node(node, &mut out)?;
    if out.len() > MAX_MATH_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    Ok(out)
}

fn put_s(out: &mut Vec<u8>, s: &str) -> Result<(), WireError> {
    let len = u16::try_from(s.len()).map_err(|_| WireError::BudgetExceeded)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn encode_node(node: &MathBox, out: &mut Vec<u8>) -> Result<(), WireError> {
    match node {
        MathBox::Row(items) => {
            out.push(0);
            let len = u16::try_from(items.len()).map_err(|_| WireError::BudgetExceeded)?;
            out.extend_from_slice(&len.to_le_bytes());
            for item in items {
                encode_node(item, out)?;
            }
        }
        MathBox::Ident(s) => {
            out.push(1);
            put_s(out, s)?;
        }
        MathBox::Number(s) => {
            out.push(2);
            put_s(out, s)?;
        }
        MathBox::Op(s) => {
            out.push(3);
            put_s(out, s)?;
        }
        MathBox::Text(s) => {
            out.push(4);
            put_s(out, s)?;
        }
        MathBox::Frac { num, den } => {
            out.push(5);
            encode_node(num, out)?;
            encode_node(den, out)?;
        }
        MathBox::Sqrt { body, index } => {
            out.push(6);
            out.push(u8::from(index.is_some()));
            encode_node(body, out)?;
            if let Some(idx) = index {
                encode_node(idx, out)?;
            }
        }
        MathBox::Sup { base, sup } => {
            out.push(7);
            encode_node(base, out)?;
            encode_node(sup, out)?;
        }
        MathBox::Sub { base, sub } => {
            out.push(8);
            encode_node(base, out)?;
            encode_node(sub, out)?;
        }
        MathBox::SubSup { base, sub, sup } => {
            out.push(9);
            encode_node(base, out)?;
            encode_node(sub, out)?;
            encode_node(sup, out)?;
        }
        MathBox::Delimited { open, body, close } => {
            out.push(10);
            put_s(out, open)?;
            put_s(out, close)?;
            encode_node(body, out)?;
        }
        MathBox::Matrix { rows } => {
            out.push(11);
            let rlen = u16::try_from(rows.len()).map_err(|_| WireError::BudgetExceeded)?;
            out.extend_from_slice(&rlen.to_le_bytes());
            for row in rows {
                let clen = u16::try_from(row.len()).map_err(|_| WireError::BudgetExceeded)?;
                out.extend_from_slice(&clen.to_le_bytes());
                for cell in row {
                    encode_node(cell, out)?;
                }
            }
        }
    }
    Ok(())
}

/// Decode a binary `MathBox` AST fail-closed under depth, node, and byte ceilings.
pub fn decode_math_ast(bytes: &[u8]) -> Result<MathBox, WireError> {
    if bytes.len() > MAX_MATH_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    let mut at = 0usize;
    let mut nodes = 0usize;
    let ast = decode_node(bytes, &mut at, 0, &mut nodes)?;
    if at != bytes.len() {
        return Err(WireError::TrailingBytes);
    }
    Ok(ast)
}

fn take_u8(b: &[u8], at: &mut usize) -> Result<u8, WireError> {
    let v = *b.get(*at).ok_or(WireError::Truncated)?;
    *at += 1;
    Ok(v)
}

fn take_u16(b: &[u8], at: &mut usize) -> Result<u16, WireError> {
    let end = at.checked_add(2).ok_or(WireError::Truncated)?;
    let slice = b.get(*at..end).ok_or(WireError::Truncated)?;
    *at = end;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn take_s(b: &[u8], at: &mut usize) -> Result<String, WireError> {
    let n = usize::from(take_u16(b, at)?);
    let end = at.checked_add(n).ok_or(WireError::Truncated)?;
    let slice = b.get(*at..end).ok_or(WireError::Truncated)?;
    *at = end;
    core::str::from_utf8(slice)
        .map(ToString::to_string)
        .map_err(|_| WireError::InvalidUtf8)
}

fn decode_node(
    b: &[u8],
    at: &mut usize,
    depth: usize,
    nodes: &mut usize,
) -> Result<MathBox, WireError> {
    if depth > MAX_MATH_DEPTH {
        return Err(WireError::DepthExceeded);
    }
    *nodes += 1;
    if *nodes > MAX_MATH_NODES {
        return Err(WireError::BudgetExceeded);
    }
    match take_u8(b, at)? {
        0 => {
            let n = usize::from(take_u16(b, at)?);
            if n > MAX_MATH_NODES {
                return Err(WireError::BudgetExceeded);
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(decode_node(b, at, depth + 1, nodes)?);
            }
            Ok(MathBox::Row(items))
        }
        1 => Ok(MathBox::Ident(take_s(b, at)?)),
        2 => Ok(MathBox::Number(take_s(b, at)?)),
        3 => Ok(MathBox::Op(take_s(b, at)?)),
        4 => Ok(MathBox::Text(take_s(b, at)?)),
        5 => Ok(MathBox::Frac {
            num: Box::new(decode_node(b, at, depth + 1, nodes)?),
            den: Box::new(decode_node(b, at, depth + 1, nodes)?),
        }),
        6 => {
            let has_idx = take_u8(b, at)? != 0;
            let body = Box::new(decode_node(b, at, depth + 1, nodes)?);
            let index = if has_idx {
                Some(Box::new(decode_node(b, at, depth + 1, nodes)?))
            } else {
                None
            };
            Ok(MathBox::Sqrt { body, index })
        }
        7 => Ok(MathBox::Sup {
            base: Box::new(decode_node(b, at, depth + 1, nodes)?),
            sup: Box::new(decode_node(b, at, depth + 1, nodes)?),
        }),
        8 => Ok(MathBox::Sub {
            base: Box::new(decode_node(b, at, depth + 1, nodes)?),
            sub: Box::new(decode_node(b, at, depth + 1, nodes)?),
        }),
        9 => Ok(MathBox::SubSup {
            base: Box::new(decode_node(b, at, depth + 1, nodes)?),
            sub: Box::new(decode_node(b, at, depth + 1, nodes)?),
            sup: Box::new(decode_node(b, at, depth + 1, nodes)?),
        }),
        10 => {
            let open = take_s(b, at)?;
            let close = take_s(b, at)?;
            let body = Box::new(decode_node(b, at, depth + 1, nodes)?);
            Ok(MathBox::Delimited { open, body, close })
        }
        11 => {
            let rn = usize::from(take_u16(b, at)?);
            if rn > 32 {
                return Err(WireError::BudgetExceeded);
            }
            let mut rows = Vec::with_capacity(rn);
            for _ in 0..rn {
                let cn = usize::from(take_u16(b, at)?);
                if cn > 32 {
                    return Err(WireError::BudgetExceeded);
                }
                let mut row = Vec::with_capacity(cn);
                for _ in 0..cn {
                    row.push(decode_node(b, at, depth + 1, nodes)?);
                }
                rows.push(row);
            }
            Ok(MathBox::Matrix { rows })
        }
        _ => Err(WireError::InvalidTag),
    }
}

/// Lay out `ast` at `base_font_pt` (e.g., 17 pt through 106 pt AX5 Dynamic Type + Bold Text)
/// with guaranteed non-overlapping text boxes and vector rules.
pub fn layout_math(
    ast: &MathBox,
    base_font_pt: f32,
    bold: bool,
    measurer: &dyn MathTextMeasurer,
) -> MathLayout {
    let font_pt = if base_font_pt.is_finite() && base_font_pt > 1.0 {
        base_font_pt
    } else {
        17.0
    };
    layout_box(ast, font_pt, font_pt, bold, measurer)
}

fn shift_layout(mut lay: MathLayout, dx: f32, dy: f32) -> MathLayout {
    for r in &mut lay.runs {
        r.x += dx;
        r.y += dy;
        r.baseline_y += dy;
    }
    for rule in &mut lay.rules {
        for pt in &mut rule.points {
            pt.0 += dx;
            pt.1 += dy;
        }
    }
    lay
}

fn layout_leaf(text: &str, font_pt: f32, bold: bool, m: &dyn MathTextMeasurer) -> MathLayout {
    let gm = m.measure(text, font_pt, bold);
    let height = gm.ascent + gm.descent;
    MathLayout {
        width: gm.width,
        height,
        baseline: gm.ascent,
        runs: vec![PositionedTextRun {
            x: 0.0,
            y: 0.0,
            width: gm.width,
            height,
            baseline_y: gm.ascent,
            font_size_pt: font_pt,
            bold,
            text: text.to_string(),
        }],
        rules: Vec::new(),
    }
}

fn layout_box(
    node: &MathBox,
    font_pt: f32,
    root_pt: f32,
    bold: bool,
    m: &dyn MathTextMeasurer,
) -> MathLayout {
    let script_pt = (font_pt * 0.72).max(root_pt * 0.5);
    let gap = (font_pt * 0.14).max(1.5);
    let rule_t = (font_pt * 0.06).clamp(1.0, 8.0);

    match node {
        MathBox::Ident(s) | MathBox::Number(s) | MathBox::Text(s) => {
            layout_leaf(s, font_pt, bold, m)
        }
        MathBox::Op(s) => {
            let pad = font_pt * 0.12;
            let mut inner = layout_leaf(s, font_pt, bold, m);
            inner = shift_layout(inner, pad, 0.0);
            inner.width += 2.0 * pad;
            inner
        }
        MathBox::Row(items) => {
            if items.is_empty() {
                return MathLayout {
                    width: 0.0,
                    height: font_pt,
                    baseline: font_pt * 0.8,
                    runs: Vec::new(),
                    rules: Vec::new(),
                };
            }
            let children: Vec<MathLayout> = items
                .iter()
                .map(|c| layout_box(c, font_pt, root_pt, bold, m))
                .collect();
            let max_ascent = children.iter().map(|c| c.baseline).fold(0.0f32, f32::max);
            let max_descent = children
                .iter()
                .map(|c| (c.height - c.baseline).max(0.0))
                .fold(0.0f32, f32::max);
            let mut x = 0.0f32;
            let mut runs = Vec::new();
            let mut rules = Vec::new();
            for (idx, child) in children.into_iter().enumerate() {
                if idx > 0 {
                    x += gap * 0.5;
                }
                let dy = max_ascent - child.baseline;
                let w = child.width;
                let shifted = shift_layout(child, x, dy);
                runs.extend(shifted.runs);
                rules.extend(shifted.rules);
                x += w;
            }
            MathLayout {
                width: x,
                height: max_ascent + max_descent,
                baseline: max_ascent,
                runs,
                rules,
            }
        }
        MathBox::Frac { num, den } => {
            let n = layout_box(num, (font_pt * 0.88).max(root_pt * 0.55), root_pt, bold, m);
            let d = layout_box(den, (font_pt * 0.88).max(root_pt * 0.55), root_pt, bold, m);
            let pad_x = font_pt * 0.14;
            let (nw, dw) = (n.width, d.width);
            let width = nw.max(dw) + 2.0 * pad_x;
            let bar_y = n.height + gap;
            let den_y = bar_y + rule_t + gap;
            let n_shifted = shift_layout(n, (width - nw) * 0.5, 0.0);
            let d_shifted = shift_layout(d, (width - dw) * 0.5, den_y);
            let total_h = den_y + d_shifted.height;
            let mut runs = n_shifted.runs;
            runs.extend(d_shifted.runs);
            let mut rules = n_shifted.rules;
            rules.extend(d_shifted.rules);
            rules.push(MathRule {
                points: vec![(0.0, bar_y + rule_t * 0.5), (width, bar_y + rule_t * 0.5)],
                thickness: rule_t,
            });
            MathLayout {
                width,
                height: total_h,
                baseline: bar_y + font_pt * 0.25,
                runs,
                rules,
            }
        }
        MathBox::Sqrt { body, index } => {
            let b = layout_box(body, font_pt, root_pt, bold, m);
            let idx_lay = index
                .as_ref()
                .map(|ix| layout_box(ix, script_pt, root_pt, bold, m));
            let hook_w = (font_pt * 0.55).max(8.0);
            let idx_w = idx_lay.as_ref().map_or(0.0, |l| l.width + gap * 0.5);
            let top_pad = rule_t + gap;
            let body_x = idx_w + hook_w + gap * 0.5;
            let b_shifted = shift_layout(b, body_x, top_pad);
            let total_w = body_x + b_shifted.width + gap * 0.5;
            let total_h = top_pad + b_shifted.height;
            let mut runs = Vec::new();
            let mut rules = Vec::new();
            if let Some(ix) = idx_lay {
                let ix_s = shift_layout(ix, 0.0, 0.0);
                runs.extend(ix_s.runs);
                rules.extend(ix_s.rules);
            }
            runs.extend(b_shifted.runs);
            rules.extend(b_shifted.rules);
            let rx0 = idx_w;
            let rx1 = idx_w + hook_w * 0.45;
            let rx2 = idx_w + hook_w;
            let ry_top = rule_t * 0.5;
            rules.push(MathRule {
                points: vec![
                    (rx0, total_h * 0.55),
                    (rx1, total_h - rule_t),
                    (rx2, ry_top),
                    (total_w, ry_top),
                ],
                thickness: rule_t,
            });
            MathLayout {
                width: total_w,
                height: total_h,
                baseline: top_pad + b_shifted.baseline,
                runs,
                rules,
            }
        }
        MathBox::Sup { base, sup } => {
            let b = layout_box(base, font_pt, root_pt, bold, m);
            let s = layout_box(sup, script_pt, root_pt, bold, m);
            let sup_h_lift = (s.height * 0.55).max(gap);
            let b_shifted = shift_layout(b, 0.0, sup_h_lift);
            let s_shifted = shift_layout(s, b_shifted.width + gap * 0.35, 0.0);
            let width = b_shifted.width + gap * 0.35 + s_shifted.width;
            let height = (sup_h_lift + b_shifted.height).max(s_shifted.height);
            let baseline = sup_h_lift + b_shifted.baseline;
            let mut runs = b_shifted.runs;
            runs.extend(s_shifted.runs);
            let mut rules = b_shifted.rules;
            rules.extend(s_shifted.rules);
            MathLayout {
                width,
                height,
                baseline,
                runs,
                rules,
            }
        }
        MathBox::Sub { base, sub } => {
            let b = layout_box(base, font_pt, root_pt, bold, m);
            let s = layout_box(sub, script_pt, root_pt, bold, m);
            let sub_y = (b.baseline * 0.65).max(0.0);
            let s_shifted = shift_layout(s, b.width + gap * 0.35, sub_y);
            let width = b.width + gap * 0.35 + s_shifted.width;
            let height = b.height.max(sub_y + s_shifted.height);
            let baseline = b.baseline;
            let mut runs = b.runs;
            runs.extend(s_shifted.runs);
            let mut rules = b.rules;
            rules.extend(s_shifted.rules);
            MathLayout {
                width,
                height,
                baseline,
                runs,
                rules,
            }
        }
        MathBox::SubSup { base, sub, sup } => {
            let b = layout_box(base, font_pt, root_pt, bold, m);
            let su = layout_box(sup, script_pt, root_pt, bold, m);
            let sb = layout_box(sub, script_pt, root_pt, bold, m);
            let sup_y = 0.0f32;
            let sub_y = su.height + gap;
            let scripts_h = sub_y + sb.height;
            let base_y = ((scripts_h - b.height) * 0.5).max(0.0);
            let script_x = b.width + gap * 0.35;
            let b_shifted = shift_layout(b, 0.0, base_y);
            let su_shifted = shift_layout(su, script_x, sup_y);
            let sb_shifted = shift_layout(sb, script_x, sub_y);
            let width = script_x + su_shifted.width.max(sb_shifted.width);
            let height = scripts_h.max(base_y + b_shifted.height);
            let baseline = base_y + b_shifted.baseline;
            let mut runs = b_shifted.runs;
            runs.extend(su_shifted.runs);
            runs.extend(sb_shifted.runs);
            let mut rules = b_shifted.rules;
            rules.extend(su_shifted.rules);
            rules.extend(sb_shifted.rules);
            MathLayout {
                width,
                height,
                baseline,
                runs,
                rules,
            }
        }
        MathBox::Delimited { open, body, close } => {
            let items = vec![
                MathBox::Op(open.clone()),
                (**body).clone(),
                MathBox::Op(close.clone()),
            ];
            layout_box(&MathBox::Row(items), font_pt, root_pt, bold, m)
        }
        MathBox::Matrix { rows } => {
            let laid_rows: Vec<Vec<MathLayout>> = rows
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|c| layout_box(c, font_pt, root_pt, bold, m))
                        .collect()
                })
                .collect();
            let cols = laid_rows.iter().map(Vec::len).max().unwrap_or(0);
            let mut col_w = vec![0.0f32; cols];
            let mut row_h = vec![0.0f32; laid_rows.len()];
            for (ri, r) in laid_rows.iter().enumerate() {
                for (ci, c) in r.iter().enumerate() {
                    col_w[ci] = col_w[ci].max(c.width);
                    row_h[ri] = row_h[ri].max(c.height);
                }
            }
            let col_gap = font_pt * 0.5;
            let row_gap = font_pt * 0.35;
            let mut y = 0.0f32;
            let mut runs = Vec::new();
            let mut rules = Vec::new();
            for (ri, r) in laid_rows.into_iter().enumerate() {
                let mut x = 0.0f32;
                for (ci, c) in r.into_iter().enumerate() {
                    let dx = x + (col_w[ci] - c.width) * 0.5;
                    let dy = y + (row_h[ri] - c.height) * 0.5;
                    let s = shift_layout(c, dx, dy);
                    runs.extend(s.runs);
                    rules.extend(s.rules);
                    x += col_w[ci] + col_gap;
                }
                y += row_h[ri] + row_gap;
            }
            let total_w = if cols == 0 {
                0.0
            } else {
                col_w.iter().sum::<f32>() + col_gap * (cols.saturating_sub(1) as f32)
            };
            let total_h = if row_h.is_empty() {
                0.0
            } else {
                row_h.iter().sum::<f32>() + row_gap * (row_h.len().saturating_sub(1) as f32)
            };
            MathLayout {
                width: total_w,
                height: total_h,
                baseline: total_h * 0.5,
                runs,
                rules,
            }
        }
    }
}

/// Deterministic proportional font measurer for host-side pure-Rust `MathBox` box layout.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProportionalMathMeasurer;

impl MathTextMeasurer for ProportionalMathMeasurer {
    fn measure(&self, text: &str, font_size_pt: f32, bold: bool) -> GlyphMetrics {
        let bold_scale = if bold { 1.08 } else { 1.0 };
        let mut units = 0.0f32;
        for ch in text.chars() {
            units += match ch {
                ' ' => 0.30,
                'i' | 'l' | '1' | '|' | '.' | ',' | ':' | ';' | '(' | ')' | '[' | ']' => 0.36,
                'm' | 'w' | 'M' | 'W' | '∑' | '∫' | '±' | '×' => 0.82,
                '+' | '-' | '−' | '=' | '<' | '>' | '≤' | '≥' | '≠' | '/' => 0.62,
                _ if ch.is_ascii_uppercase() => 0.68,
                _ => 0.56,
            };
        }
        GlyphMetrics {
            width: (units * font_size_pt * bold_scale).max(font_size_pt * 0.30),
            ascent: font_size_pt * 0.82,
            descent: font_size_pt * 0.24,
        }
    }
}

/// Compact binary header for pre-laid-out diagram text labels stored in `NodeAttr::DiagramSpec`.
pub const DGL1_MAGIC: [u8; 4] = *b"DGL1";
pub const MAX_DIAGRAM_LABEL_RUNS: usize = 256;

/// One positioned diagram label in diagram viewBox coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramLabelRun {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
}

/// Encode diagram dimensions and positioned native text labels into bounded `DGL1` bytes.
pub fn encode_diagram_labels(
    width: f32,
    height: f32,
    labels: &[DiagramLabelRun],
) -> Result<Vec<u8>, WireError> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(WireError::InvalidTag);
    }
    if labels.len() > MAX_DIAGRAM_LABEL_RUNS {
        return Err(WireError::BudgetExceeded);
    }
    let count = u16::try_from(labels.len()).map_err(|_| WireError::BudgetExceeded)?;
    let mut out = Vec::with_capacity(14 + labels.len() * 24);
    out.extend_from_slice(&DGL1_MAGIC);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for l in labels {
        if !l.x.is_finite()
            || !l.y.is_finite()
            || !l.width.is_finite()
            || !l.height.is_finite()
            || l.width < 0.0
            || l.height < 0.0
        {
            return Err(WireError::InvalidTag);
        }
        let tlen = u16::try_from(l.text.len()).map_err(|_| WireError::BudgetExceeded)?;
        out.extend_from_slice(&l.x.to_le_bytes());
        out.extend_from_slice(&l.y.to_le_bytes());
        out.extend_from_slice(&l.width.to_le_bytes());
        out.extend_from_slice(&l.height.to_le_bytes());
        out.extend_from_slice(&tlen.to_le_bytes());
        out.extend_from_slice(l.text.as_bytes());
        if out.len() > MAX_MATH_BYTES {
            return Err(WireError::BudgetExceeded);
        }
    }
    Ok(out)
}

/// Decode bounded `DGL1` diagram dimensions and labels fail-closed.
pub fn decode_diagram_labels(bytes: &[u8]) -> Result<(f32, f32, Vec<DiagramLabelRun>), WireError> {
    if bytes.len() > MAX_MATH_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    if bytes.len() < 14 || bytes[0..4] != DGL1_MAGIC {
        return Err(WireError::InvalidTag);
    }
    let rd_f32 = |at: &mut usize| -> Result<f32, WireError> {
        let end = at.checked_add(4).ok_or(WireError::Truncated)?;
        let slice = bytes.get(*at..end).ok_or(WireError::Truncated)?;
        let v = f32::from_le_bytes(slice.try_into().unwrap());
        *at = end;
        if !v.is_finite() {
            return Err(WireError::InvalidTag);
        }
        Ok(v)
    };
    let rd_u16 = |at: &mut usize| -> Result<u16, WireError> {
        let end = at.checked_add(2).ok_or(WireError::Truncated)?;
        let slice = bytes.get(*at..end).ok_or(WireError::Truncated)?;
        let v = u16::from_le_bytes([slice[0], slice[1]]);
        *at = end;
        Ok(v)
    };
    let mut at = 4usize;
    let width = rd_f32(&mut at)?;
    let height = rd_f32(&mut at)?;
    if width <= 0.0 || height <= 0.0 {
        return Err(WireError::InvalidTag);
    }
    let count = usize::from(rd_u16(&mut at)?);
    if count > MAX_DIAGRAM_LABEL_RUNS {
        return Err(WireError::BudgetExceeded);
    }
    let mut labels = Vec::with_capacity(count);
    for _ in 0..count {
        let x = rd_f32(&mut at)?;
        let y = rd_f32(&mut at)?;
        let w = rd_f32(&mut at)?;
        let h = rd_f32(&mut at)?;
        if w < 0.0 || h < 0.0 {
            return Err(WireError::InvalidTag);
        }
        let tlen = usize::from(rd_u16(&mut at)?);
        let text_end = at.checked_add(tlen).ok_or(WireError::Truncated)?;
        let text_slice = bytes.get(at..text_end).ok_or(WireError::Truncated)?;
        let text = core::str::from_utf8(text_slice)
            .map_err(|_| WireError::InvalidUtf8)?
            .to_string();
        at = text_end;
        labels.push(DiagramLabelRun {
            x,
            y,
            width: w,
            height: h,
            text,
        });
    }
    if at != bytes.len() {
        return Err(WireError::TrailingBytes);
    }
    Ok((width, height, labels))
}
