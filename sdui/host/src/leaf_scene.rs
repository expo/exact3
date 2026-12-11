//! Unified `SDV1` native leaf lowering for `<math>` and `<diagram>` nodes (`LLP 1210.000` D6.1).
//!
//! Lowers pre-compiled `NodeAttr::MathAst` or `NodeAttr::VectorScene` (+ `NodeAttr::DiagramSpec`)
//! into one validated binary payload combining `exact_vector::record::Record` wire bytes with
//! positioned native text runs (`UILabel` on iOS, `TextView` on Android).

use exact_sdui_wire::math_layout::{
    decode_diagram_labels, decode_math_ast, layout_math, ProportionalMathMeasurer,
};
use exact_sdui_wire::{NodeAttr, NodeKind, WireError, WireNode};
use exact_vector::record::{
    try_encode, validate_runtime_wire, Align, Cap, Geometry, Join, Node, Paint, Record, Seg, Shape,
};

/// Binary magic header for lowered SDUI vector + native text overlay scenes.
pub const SDV1_MAGIC: [u8; 4] = *b"SDV1";
pub const SDV1_FLAG_BOLD: u8 = 1 << 0;
pub const SDV1_FLAG_CENTERED: u8 = 1 << 1;
pub const MAX_SDV1_BYTES: usize = 65_536;
pub const MAX_SDV1_RUNS: usize = 512;

/// One positioned native text run inside an `SDV1` leaf scene (in viewBox coordinates).
#[derive(Clone, Debug, PartialEq)]
pub struct LeafTextRun {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub font_size_pt: f32,
    pub flags: u8,
    pub text: String,
}

/// Complete decoded `SDV1` vector + positioned-label scene.
#[derive(Clone, Debug, PartialEq)]
pub struct LeafVectorScene {
    pub width: f32,
    pub height: f32,
    pub vector_wire: Vec<u8>,
    pub runs: Vec<LeafTextRun>,
}

/// Encode validated `(width, height, vector_wire, runs)` into compact binary `SDV1` bytes.
pub fn encode_sdv1(scene: &LeafVectorScene) -> Result<Vec<u8>, WireError> {
    if !scene.width.is_finite()
        || !scene.height.is_finite()
        || scene.width <= 0.0
        || scene.height <= 0.0
    {
        return Err(WireError::InvalidTag);
    }
    if scene.runs.len() > MAX_SDV1_RUNS {
        return Err(WireError::BudgetExceeded);
    }
    validate_runtime_wire(&scene.vector_wire).map_err(|_| WireError::InvalidTag)?;
    let vec_len = u32::try_from(scene.vector_wire.len()).map_err(|_| WireError::BudgetExceeded)?;
    let run_count = u16::try_from(scene.runs.len()).map_err(|_| WireError::BudgetExceeded)?;
    let mut out = Vec::with_capacity(18 + scene.vector_wire.len() + scene.runs.len() * 28);
    out.extend_from_slice(&SDV1_MAGIC);
    out.extend_from_slice(&scene.width.to_le_bytes());
    out.extend_from_slice(&scene.height.to_le_bytes());
    out.extend_from_slice(&vec_len.to_le_bytes());
    out.extend_from_slice(&scene.vector_wire);
    out.extend_from_slice(&run_count.to_le_bytes());
    for r in &scene.runs {
        if !r.x.is_finite()
            || !r.y.is_finite()
            || !r.width.is_finite()
            || !r.height.is_finite()
            || !r.font_size_pt.is_finite()
            || r.width < 0.0
            || r.height < 0.0
            || r.font_size_pt <= 0.0
        {
            return Err(WireError::InvalidTag);
        }
        let tlen = u16::try_from(r.text.len()).map_err(|_| WireError::BudgetExceeded)?;
        out.extend_from_slice(&r.x.to_le_bytes());
        out.extend_from_slice(&r.y.to_le_bytes());
        out.extend_from_slice(&r.width.to_le_bytes());
        out.extend_from_slice(&r.height.to_le_bytes());
        out.extend_from_slice(&r.font_size_pt.to_le_bytes());
        out.push(r.flags);
        out.extend_from_slice(&tlen.to_le_bytes());
        out.extend_from_slice(r.text.as_bytes());
        if out.len() > MAX_SDV1_BYTES {
            return Err(WireError::BudgetExceeded);
        }
    }
    if out.len() > MAX_SDV1_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    Ok(out)
}

/// Decode and validate binary `SDV1` bytes fail-closed.
pub fn decode_sdv1(bytes: &[u8]) -> Result<LeafVectorScene, WireError> {
    if bytes.len() > MAX_SDV1_BYTES {
        return Err(WireError::BudgetExceeded);
    }
    if bytes.len() < 18 || bytes[0..4] != SDV1_MAGIC {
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
    let vec_end_hdr = at.checked_add(4).ok_or(WireError::Truncated)?;
    let vec_len_bytes = bytes.get(at..vec_end_hdr).ok_or(WireError::Truncated)?;
    let vec_len = usize::try_from(u32::from_le_bytes(vec_len_bytes.try_into().unwrap()))
        .map_err(|_| WireError::Truncated)?;
    at = vec_end_hdr;
    let vec_end = at.checked_add(vec_len).ok_or(WireError::Truncated)?;
    let min_end = vec_end.checked_add(2).ok_or(WireError::Truncated)?;
    if min_end > bytes.len() {
        return Err(WireError::Truncated);
    }
    let vector_wire = bytes[at..vec_end].to_vec();
    at = vec_end;
    validate_runtime_wire(&vector_wire).map_err(|_| WireError::InvalidTag)?;
    let run_count = usize::from(rd_u16(&mut at)?);
    if run_count > MAX_SDV1_RUNS {
        return Err(WireError::BudgetExceeded);
    }
    let mut runs = Vec::with_capacity(run_count);
    for _ in 0..run_count {
        let x = rd_f32(&mut at)?;
        let y = rd_f32(&mut at)?;
        let w = rd_f32(&mut at)?;
        let h = rd_f32(&mut at)?;
        let font_size_pt = rd_f32(&mut at)?;
        if w < 0.0 || h < 0.0 || font_size_pt <= 0.0 {
            return Err(WireError::InvalidTag);
        }
        let flags = *bytes.get(at).ok_or(WireError::Truncated)?;
        at += 1;
        let tlen = usize::from(rd_u16(&mut at)?);
        let text_end = at.checked_add(tlen).ok_or(WireError::Truncated)?;
        let text_slice = bytes.get(at..text_end).ok_or(WireError::Truncated)?;
        let text = std::str::from_utf8(text_slice)
            .map_err(|_| WireError::InvalidUtf8)?
            .to_owned();
        at = text_end;
        runs.push(LeafTextRun {
            x,
            y,
            width: w,
            height: h,
            font_size_pt,
            flags,
            text,
        });
    }
    if at != bytes.len() {
        return Err(WireError::TrailingBytes);
    }
    Ok(LeafVectorScene {
        width,
        height,
        vector_wire,
        runs,
    })
}

/// Lower binary `MathBox` AST bytes into an `SDV1` payload (fraction bars/radicals as `VectorRecord`
/// strokes + positioned native text runs).
pub fn lower_math_leaf(
    math_ast_bytes: &[u8],
    font_size_pt: f32,
    bold: bool,
) -> Result<Vec<u8>, WireError> {
    if !font_size_pt.is_finite() || font_size_pt <= 0.0 {
        return Err(WireError::InvalidTag);
    }
    let clamped_pt = font_size_pt.clamp(10.0, 106.0);
    let ast = decode_math_ast(math_ast_bytes)?;
    let layout = layout_math(&ast, clamped_pt, bold, &ProportionalMathMeasurer);
    let pad = 8.0f32;
    let width = (layout.width + pad * 2.0).max(24.0);
    let height = (layout.height + pad * 2.0).max(24.0);
    let fg_paint = Paint::Color {
        light: 0x0F17_2AFF,
        dark: 0xF8FA_FCFF,
    };

    let mut nodes: Vec<Node> = Vec::with_capacity(layout.rules.len());
    for rule in &layout.rules {
        if rule.points.len() < 2 {
            continue;
        }
        let mut segs = Vec::with_capacity(rule.points.len());
        for (i, &(px, py)) in rule.points.iter().enumerate() {
            let x = px + pad;
            let y = py + pad;
            segs.push(if i == 0 {
                Seg::Move(x, y)
            } else {
                Seg::Line(x, y)
            });
        }
        nodes.push(Node {
            parent: None,
            transform: None,
            opacity: 1.0,
            shape: Some(Shape {
                geometry: Geometry::Path(segs),
                fill: Paint::None,
                fill_opacity: 1.0,
                even_odd: false,
                stroke: fg_paint,
                stroke_opacity: 1.0,
                width: rule.thickness.max(1.0),
                cap: Cap::Round,
                join: Join::Round,
                miter: 4.0,
                dashes: Vec::new(),
                dash_offset: 0.0,
            }),
        });
    }
    let record = Record {
        view_box: Some([0.0, 0.0, width, height]),
        align: Align::Fit(1, 1),
        slice: false,
        label: Some("Math expression".into()),
        nodes,
        rows: Vec::new(),
    };
    let vector_wire = try_encode(&record).map_err(|_| WireError::BudgetExceeded)?;
    validate_runtime_wire(&vector_wire).map_err(|_| WireError::InvalidTag)?;

    let runs = layout
        .runs
        .into_iter()
        .map(|r| LeafTextRun {
            x: r.x + pad,
            y: r.y + pad,
            width: r.width,
            height: r.height,
            font_size_pt: r.font_size_pt,
            flags: if r.bold { SDV1_FLAG_BOLD } else { 0 },
            text: r.text,
        })
        .collect();
    encode_sdv1(&LeafVectorScene {
        width,
        height,
        vector_wire,
        runs,
    })
}

/// Lower validated `VectorRecord` diagram wire + optional `DGL1` labels into an `SDV1` payload.
pub fn lower_diagram_leaf(
    vector_wire: &[u8],
    diagram_spec: Option<&[u8]>,
) -> Result<Vec<u8>, WireError> {
    validate_runtime_wire(vector_wire).map_err(|_| WireError::InvalidTag)?;
    let (width, height, runs) = if let Some(spec_bytes) = diagram_spec {
        let (w, h, labels) = decode_diagram_labels(spec_bytes)?;
        let runs = labels
            .into_iter()
            .map(|l| LeafTextRun {
                x: l.x,
                y: l.y,
                width: l.width,
                height: l.height,
                font_size_pt: 12.0,
                flags: SDV1_FLAG_CENTERED,
                text: l.text,
            })
            .collect();
        (w, h, runs)
    } else {
        let (w, h) = extract_vector_viewbox_dims(vector_wire).unwrap_or((360.0, 200.0));
        (w, h, Vec::new())
    };
    encode_sdv1(&LeafVectorScene {
        width,
        height,
        vector_wire: vector_wire.to_vec(),
        runs,
    })
}

fn extract_vector_viewbox_dims(wire: &[u8]) -> Option<(f32, f32)> {
    if wire.len() < 22 || (wire[0] & 1) == 0 {
        return None;
    }
    let w = f32::from_le_bytes(wire[14..18].try_into().ok()?);
    let h = f32::from_le_bytes(wire[18..22].try_into().ok()?);
    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
        Some((w, h))
    } else {
        None
    }
}

/// Lower a `NodeKind::Math` or `NodeKind::Diagram` wire node into a validated `SDV1` payload.
pub fn lower_node_leaf_scene(node: &WireNode, font_size_pt: f32) -> Result<Vec<u8>, WireError> {
    match node.kind {
        NodeKind::Math => {
            let ast = node
                .attrs
                .iter()
                .find_map(|a| match a {
                    NodeAttr::MathAst(b) => Some(b.as_slice()),
                    _ => None,
                })
                .ok_or(WireError::InvalidTag)?;
            lower_math_leaf(ast, font_size_pt, false)
        }
        NodeKind::Diagram => {
            let wire = node
                .attrs
                .iter()
                .find_map(|a| match a {
                    NodeAttr::VectorScene(b) => Some(b.as_slice()),
                    _ => None,
                })
                .ok_or(WireError::InvalidTag)?;
            let spec = node.attrs.iter().find_map(|a| match a {
                NodeAttr::DiagramSpec(b) => Some(b.as_slice()),
                _ => None,
            });
            lower_diagram_leaf(wire, spec)
        }
        _ => Err(WireError::InvalidTag),
    }
}
