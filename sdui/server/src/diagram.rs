//! Deterministic Rust auto-layout for declarative `<diagram>` leaves (`flowchart`, `sequence`,
//! `state`) emitting validated runtime `VectorScene` binary wire + native Exact text labels
//! (`LLP 1210.000` D6.1, S3b).

use exact_vector::record::{
    try_encode, validate_runtime_wire, Align, Cap, Geometry, Join, Node, Paint, Record, Seg, Shape,
};
use std::collections::{BTreeMap, VecDeque};

pub const MAX_DIAGRAM_NODES: usize = 64;
pub const MAX_DIAGRAM_EDGES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DiagramKind {
    Flowchart = 0,
    Sequence = 1,
    State = 2,
}

impl DiagramKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "flowchart" | "flow" => Some(Self::Flowchart),
            "sequence" | "seq" => Some(Self::Sequence),
            "state" => Some(Self::State),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagramSpec {
    pub kind: DiagramKind,
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiagramTextLabel {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiagramLowering {
    pub kind: DiagramKind,
    pub width: f32,
    pub height: f32,
    pub wire: Vec<u8>,
    pub labels: Vec<DiagramTextLabel>,
}

impl DiagramLowering {
    /// Encode layout dimensions and native labels into compact `DGL1` bytes for `NodeAttr::DiagramSpec`.
    pub fn encode_labels_wire(&self) -> Result<Vec<u8>, exact_sdui_wire::WireError> {
        let runs: Vec<exact_sdui_wire::math_layout::DiagramLabelRun> = self
            .labels
            .iter()
            .map(|l| exact_sdui_wire::math_layout::DiagramLabelRun {
                x: l.x,
                y: l.y,
                width: l.width,
                height: l.height,
                text: l.text.clone(),
            })
            .collect();
        exact_sdui_wire::math_layout::encode_diagram_labels(self.width, self.height, &runs)
    }
}

/// Deterministically lay out a declarative diagram into validated `VectorScene` + native labels.
pub fn layout_diagram(spec: &DiagramSpec) -> Result<DiagramLowering, String> {
    if spec.nodes.is_empty() {
        return Err("diagram has no nodes".into());
    }
    if spec.nodes.len() > MAX_DIAGRAM_NODES {
        return Err("diagram exceeds 64-node ceiling".into());
    }
    if spec.edges.len() > MAX_DIAGRAM_EDGES {
        return Err("diagram exceeds 128-edge ceiling".into());
    }
    let mut id_to_idx = BTreeMap::new();
    for (i, n) in spec.nodes.iter().enumerate() {
        if n.id.is_empty() || id_to_idx.insert(n.id.as_str(), i).is_some() {
            return Err(format!("invalid or duplicate diagram node id `{}`", n.id));
        }
    }
    for e in &spec.edges {
        if !id_to_idx.contains_key(e.from.as_str()) || !id_to_idx.contains_key(e.to.as_str()) {
            return Err(format!(
                "diagram edge references unknown node `{} -> {}`",
                e.from, e.to
            ));
        }
    }

    match spec.kind {
        DiagramKind::Flowchart => layout_flowchart(spec, &id_to_idx),
        DiagramKind::Sequence => layout_sequence(spec, &id_to_idx),
        DiagramKind::State => layout_state(spec, &id_to_idx),
    }
}

fn layout_flowchart(
    spec: &DiagramSpec,
    idx: &BTreeMap<&str, usize>,
) -> Result<DiagramLowering, String> {
    let n = spec.nodes.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indeg = vec![0usize; n];
    for e in &spec.edges {
        let u = idx[e.from.as_str()];
        let v = idx[e.to.as_str()];
        if u != v {
            adj[u].push(v);
            indeg[v] += 1;
        }
    }
    // Kahn/BFS topological rank assignment (back-edges fall back deterministically by index).
    let mut rank = vec![0usize; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    let mut visited = vec![false; n];
    while let Some(u) = q.pop_front() {
        visited[u] = true;
        for &v in &adj[u] {
            rank[v] = rank[v].max(rank[u] + 1);
            indeg[v] = indeg[v].saturating_sub(1);
            if indeg[v] == 0 {
                q.push_back(v);
            }
        }
    }
    for i in 0..n {
        if !visited[i] {
            for &v in &adj[i] {
                if v > i {
                    rank[v] = rank[v].max(rank[i] + 1);
                }
            }
        }
    }
    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_rank + 1];
    for (i, &r) in rank.iter().enumerate() {
        layers[r].push(i);
    }

    let (box_w, box_h, gap_x, gap_y, pad) = (128.0f32, 42.0f32, 32.0f32, 48.0f32, 20.0f32);
    let max_cols = layers.iter().map(Vec::len).max().unwrap_or(1);
    let width = pad * 2.0 + (max_cols as f32) * box_w + ((max_cols - 1) as f32) * gap_x;
    let height = pad * 2.0 + (layers.len() as f32) * box_h + ((layers.len() - 1) as f32) * gap_y;

    let mut pos = vec![(0.0f32, 0.0f32); n];
    let mut vnodes = Vec::new();
    let mut labels = Vec::new();
    let fill = Paint::Color {
        light: 0xEFF6_FFFF,
        dark: 0x1E3A_8AFF,
    };
    let stroke = Paint::Color {
        light: 0x2563_EBFF,
        dark: 0x60A5_FAFF,
    };

    for (r, layer) in layers.iter().enumerate() {
        let row_w = (layer.len() as f32) * box_w + (layer.len().saturating_sub(1) as f32) * gap_x;
        let x0 = (width - row_w) * 0.5;
        let y = pad + (r as f32) * (box_h + gap_y);
        for (c, &node_i) in layer.iter().enumerate() {
            let x = x0 + (c as f32) * (box_w + gap_x);
            pos[node_i] = (x, y);
            vnodes.push(rect_node(x, y, box_w, box_h, 8.0, fill, stroke, 1.5));
            labels.push(DiagramTextLabel {
                x,
                y,
                width: box_w,
                height: box_h,
                text: spec.nodes[node_i].label.clone(),
            });
        }
    }

    for e in &spec.edges {
        let (x1, y1) = pos[idx[e.from.as_str()]];
        let (x2, y2) = pos[idx[e.to.as_str()]];
        let (sx, sy) = (x1 + box_w * 0.5, y1 + box_h);
        let (ex, ey) = (x2 + box_w * 0.5, y2);
        let mid_y = (sy + ey) * 0.5;
        vnodes.push(path_node(
            vec![
                Seg::Move(sx, sy),
                Seg::Cubic(sx, mid_y, ex, mid_y, ex, ey),
                Seg::Move(ex - 4.0, ey - 6.0),
                Seg::Line(ex, ey),
                Seg::Line(ex + 4.0, ey - 6.0),
            ],
            stroke,
            1.5,
            Vec::new(),
        ));
        if let Some(lbl) = &e.label {
            labels.push(DiagramTextLabel {
                x: (sx + ex) * 0.5 - 30.0,
                y: mid_y - 10.0,
                width: 60.0,
                height: 18.0,
                text: lbl.clone(),
            });
        }
    }

    finish_diagram(DiagramKind::Flowchart, width, height, vnodes, labels)
}

fn layout_sequence(
    spec: &DiagramSpec,
    idx: &BTreeMap<&str, usize>,
) -> Result<DiagramLowering, String> {
    let n = spec.nodes.len();
    let (actor_w, actor_h, col_gap, row_h, pad) = (112.0f32, 34.0f32, 36.0f32, 42.0f32, 20.0f32);
    let width = pad * 2.0 + (n as f32) * actor_w + (n.saturating_sub(1) as f32) * col_gap;
    let height = pad * 2.0 + actor_h + ((spec.edges.len().max(1) + 1) as f32) * row_h;
    let fill = Paint::Color {
        light: 0xF0FD_FAFF,
        dark: 0x134E_4AFF,
    };
    let stroke = Paint::Color {
        light: 0x0D94_88FF,
        dark: 0x2DD4_BFFF,
    };
    let mut vnodes = Vec::new();
    let mut labels = Vec::new();
    let mut cx = vec![0.0f32; n];

    for (i, actor) in spec.nodes.iter().enumerate() {
        let x = pad + (i as f32) * (actor_w + col_gap);
        cx[i] = x + actor_w * 0.5;
        vnodes.push(rect_node(x, pad, actor_w, actor_h, 6.0, fill, stroke, 1.5));
        vnodes.push(path_node(
            vec![
                Seg::Move(cx[i], pad + actor_h),
                Seg::Line(cx[i], height - pad),
            ],
            stroke,
            1.0,
            vec![6.0, 4.0],
        ));
        labels.push(DiagramTextLabel {
            x,
            y: pad,
            width: actor_w,
            height: actor_h,
            text: actor.label.clone(),
        });
    }

    for (ei, e) in spec.edges.iter().enumerate() {
        let sx = cx[idx[e.from.as_str()]];
        let ex = cx[idx[e.to.as_str()]];
        let y = pad + actor_h + ((ei + 1) as f32) * row_h;
        let dir = if ex >= sx { 1.0 } else { -1.0 };
        let segs = if (ex - sx).abs() < 1.0 {
            vec![
                Seg::Move(sx, y - 8.0),
                Seg::Line(sx + 28.0, y - 8.0),
                Seg::Line(sx + 28.0, y + 8.0),
                Seg::Line(sx, y + 8.0),
            ]
        } else {
            vec![
                Seg::Move(sx, y),
                Seg::Line(ex, y),
                Seg::Move(ex - dir * 6.0, y - 4.0),
                Seg::Line(ex, y),
                Seg::Line(ex - dir * 6.0, y + 4.0),
            ]
        };
        vnodes.push(path_node(segs, stroke, 1.5, Vec::new()));
        if let Some(lbl) = &e.label {
            labels.push(DiagramTextLabel {
                x: sx.min(ex),
                y: y - 18.0,
                width: (ex - sx).abs().max(64.0),
                height: 16.0,
                text: lbl.clone(),
            });
        }
    }

    finish_diagram(DiagramKind::Sequence, width, height, vnodes, labels)
}

fn layout_state(
    spec: &DiagramSpec,
    idx: &BTreeMap<&str, usize>,
) -> Result<DiagramLowering, String> {
    let n = spec.nodes.len();
    let (pill_w, pill_h, radius, pad) = (
        110.0f32,
        36.0f32,
        (n as f32 * 24.0).clamp(80.0, 220.0),
        40.0f32,
    );
    let width = radius * 2.0 + pill_w + pad * 2.0;
    let height = radius * 2.0 + pill_h + pad * 2.0;
    let cx = width * 0.5;
    let cy = height * 0.5;
    let fill = Paint::Color {
        light: 0xFEF3_C7FF,
        dark: 0x7835_0FFF,
    };
    let stroke = Paint::Color {
        light: 0xD977_06FF,
        dark: 0xFBBF_24FF,
    };
    let mut vnodes = Vec::new();
    let mut labels = Vec::new();
    let mut centers = vec![(0.0f32, 0.0f32); n];

    for (i, st) in spec.nodes.iter().enumerate() {
        let ang = -std::f64::consts::FRAC_PI_2 + (i as f64 / n as f64) * std::f64::consts::TAU;
        let x = cx + radius * (ang.cos() as f32);
        let y = cy + radius * (ang.sin() as f32);
        centers[i] = (x, y);
        vnodes.push(rect_node(
            x - pill_w * 0.5,
            y - pill_h * 0.5,
            pill_w,
            pill_h,
            18.0,
            fill,
            stroke,
            1.5,
        ));
        labels.push(DiagramTextLabel {
            x: x - pill_w * 0.5,
            y: y - pill_h * 0.5,
            width: pill_w,
            height: pill_h,
            text: st.label.clone(),
        });
    }

    for e in &spec.edges {
        let (x1, y1) = centers[idx[e.from.as_str()]];
        let (x2, y2) = centers[idx[e.to.as_str()]];
        vnodes.push(path_node(
            vec![Seg::Move(x1, y1), Seg::Line(x2, y2)],
            stroke,
            1.5,
            Vec::new(),
        ));
        if let Some(lbl) = &e.label {
            labels.push(DiagramTextLabel {
                x: (x1 + x2) * 0.5 - 30.0,
                y: (y1 + y2) * 0.5 - 10.0,
                width: 60.0,
                height: 18.0,
                text: lbl.clone(),
            });
        }
    }

    finish_diagram(DiagramKind::State, width, height, vnodes, labels)
}

fn finish_diagram(
    kind: DiagramKind,
    width: f32,
    height: f32,
    nodes: Vec<Node>,
    labels: Vec<DiagramTextLabel>,
) -> Result<DiagramLowering, String> {
    let rec = Record {
        view_box: Some([0.0, 0.0, width, height]),
        align: Align::Fit(1, 1),
        slice: false,
        label: Some(format!("{kind:?} diagram")),
        nodes,
        rows: Vec::new(),
    };
    let wire = try_encode(&rec)?;
    validate_runtime_wire(&wire).map_err(|e| format!("diagram vector rejected: {e}"))?;
    Ok(DiagramLowering {
        kind,
        width,
        height,
        wire,
        labels,
    })
}

fn rect_node(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    fill: Paint,
    stroke: Paint,
    width: f32,
) -> Node {
    Node {
        parent: None,
        transform: None,
        opacity: 1.0,
        shape: Some(Shape {
            geometry: Geometry::Rect {
                x,
                y,
                w,
                h,
                rx: r,
                ry: r,
            },
            fill,
            fill_opacity: 1.0,
            even_odd: false,
            stroke,
            stroke_opacity: 1.0,
            width,
            cap: Cap::Round,
            join: Join::Round,
            miter: 4.0,
            dashes: Vec::new(),
            dash_offset: 0.0,
        }),
    }
}

fn path_node(segs: Vec<Seg>, stroke: Paint, width: f32, dashes: Vec<f32>) -> Node {
    Node {
        parent: None,
        transform: None,
        opacity: 1.0,
        shape: Some(Shape {
            geometry: Geometry::Path(segs),
            fill: Paint::None,
            fill_opacity: 1.0,
            even_odd: false,
            stroke,
            stroke_opacity: 1.0,
            width,
            cap: Cap::Round,
            join: Join::Round,
            miter: 4.0,
            dashes,
            dash_offset: 0.0,
        }),
    }
}
