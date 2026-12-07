//! Android HWUI `RenderNode` runtime `VectorScene` adapter & 120 Hz chart scrubber (`LLP 1210.000` S3a).

use exact_vector::record::{decode_runtime, Geometry, Paint, Record};

#[derive(Clone, Debug, PartialEq)]
pub enum HwuiDrawOp {
    Group(f32),
    Shape {
        geometry: Geometry,
        fill: Option<u32>,
        stroke: Option<u32>,
        width: f32,
    },
    VerticalGradient {
        top_rgba: u32,
        bottom_rgba: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct HwuiHitTarget {
    pub x: f32,
    pub y: f32,
    pub series_idx: u32,
    pub point_idx: u32,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HwuiVectorScene {
    pub record: Record,
    pub ops: Vec<HwuiDrawOp>,
    pub hit_targets: Vec<HwuiHitTarget>,
}

fn resolve_paint(paint: Paint, dark: bool) -> Option<u32> {
    match paint {
        Paint::None => None,
        Paint::Current => Some(if dark { 0xFFFF_FFFF } else { 0x1118_27FF }),
        Paint::Color { light, dark: d } => Some(if dark { d } else { light }),
        Paint::Row(_) => Some(if dark { 0x60A5_FAFF } else { 0x2563_EBFF }),
    }
}

impl HwuiVectorScene {
    /// Decode and lower a runtime `VectorRecord` fail-closed under D6.2 ceilings.
    pub fn decode(
        wire: &[u8],
        grad_top: u32,
        grad_bottom: u32,
        targets_wire: &str,
        dark: bool,
    ) -> Result<Self, &'static str> {
        let record = decode_runtime(wire)?;
        let mut ops = Vec::with_capacity(record.nodes.len() + 1);
        if grad_top != 0 || grad_bottom != 0 {
            ops.push(HwuiDrawOp::VerticalGradient {
                top_rgba: grad_top,
                bottom_rgba: grad_bottom,
            });
        }
        for node in &record.nodes {
            match &node.shape {
                None => ops.push(HwuiDrawOp::Group(node.opacity)),
                Some(s) => ops.push(HwuiDrawOp::Shape {
                    geometry: s.geometry.clone(),
                    fill: resolve_paint(s.fill, dark),
                    stroke: resolve_paint(s.stroke, dark),
                    width: s.width,
                }),
            }
        }
        let mut hit_targets: Vec<HwuiHitTarget> = targets_wire
            .lines()
            .filter_map(|line| {
                let mut p = line.splitn(5, '|');
                let x = p.next()?.parse::<f32>().ok()?;
                let y = p.next()?.parse::<f32>().ok()?;
                let series_idx = p.next()?.parse().ok()?;
                let point_idx = p.next()?.parse().ok()?;
                let label = p.next()?.to_string();
                (x.is_finite() && y.is_finite()).then_some(HwuiHitTarget {
                    x,
                    y,
                    series_idx,
                    point_idx,
                    label,
                })
            })
            .collect();
        hit_targets.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.point_idx.cmp(&b.point_idx)));
        Ok(Self {
            record,
            ops,
            hit_targets,
        })
    }

    /// `O(log P)` main-thread scrub lookup with zero engine wakes (`LLP 1172.012` E5).
    pub fn scrub_target(&self, pointer_x: f32) -> Option<&HwuiHitTarget> {
        if self.hit_targets.is_empty() || !pointer_x.is_finite() {
            return None;
        }
        let idx = self.hit_targets.partition_point(|t| t.x < pointer_x);
        if idx == 0 {
            return Some(&self.hit_targets[0]);
        }
        if idx >= self.hit_targets.len() {
            return Some(&self.hit_targets[self.hit_targets.len() - 1]);
        }
        let (l, r) = (&self.hit_targets[idx - 1], &self.hit_targets[idx]);
        Some(if (pointer_x - l.x).abs() <= (r.x - pointer_x).abs() {
            l
        } else {
            r
        })
    }
}
