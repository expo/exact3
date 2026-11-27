//! The host's text receipt in points. Grid geometry remains the solver input.
use super::*;
use alloc::rc::Rc;

/// What a point-space host measures: the text, its resolved style and the offered width,
/// infinite for an unwrapped measurement.
pub struct TextRequest<'a> {
    pub text: &'a str,
    pub size: f32,
    pub weight: u16,
    pub leading: Option<f32>,
    pub width: f32,
}
pub type MeasurePoints = Rc<dyn Fn(&TextRequest<'_>) -> [f32; 3]>;

pub(super) struct PlatformText(pub MeasurePoints);
impl TextMeasurer for PlatformText {
    fn point_geometry(&self) -> bool {
        true
    }
    fn receipt(
        &self,
        text: &str,
        size: FontSize,
        width: i32,
    ) -> Result<(Measurement, Option<[f32; 3]>), CoreFault> {
        self.read(text, size, points(width))
    }
    fn unwrapped(
        &self,
        text: &str,
        size: FontSize,
        _: i32,
    ) -> Result<(Measurement, Option<[f32; 3]>), CoreFault> {
        self.read(text, size, f32::INFINITY)
    }
    fn field_receipt(
        &self,
        multiline: bool,
        size: FontSize,
        width: i32,
    ) -> Result<(Measurement, Option<[f32; 3]>), CoreFault> {
        self.unwrapped(FIELD_SAMPLES[usize::from(multiline)], size, width)
    }
}
impl PlatformText {
    fn read(
        &self,
        text: &str,
        size: FontSize,
        offer: f32,
    ) -> Result<(Measurement, Option<[f32; 3]>), CoreFault> {
        let p = (self.0)(&TextRequest {
            text,
            size: size.points,
            weight: size.weight,
            leading: size.leading,
            width: offer,
        });
        if p[2] > p[1] {
            return Err(CoreFault::OutOfBounds);
        }
        Ok((
            Measurement {
                width: point_units(p[0])?,
                height: point_units(p[1])?,
                baseline: point_units(p[2])?,
            },
            Some(p),
        ))
    }
}

pub(super) fn points(n: i32) -> f32 {
    n as f32 / 64.
}

/// Point-space frame and first baseline. Only a fractional host receipt needs storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointFrame(pub(crate) [u32; 5]);
impl PointFrame {
    fn fixed(rect: Rect, baseline: i32) -> [f32; 5] {
        [rect.x, rect.y, rect.width, rect.height, baseline].map(points)
    }
    pub(super) fn unpack(precise: Option<Self>, rect: Rect, baseline: i32) -> [f32; 5] {
        precise.map_or_else(|| Self::fixed(rect, baseline), |v| v.0.map(f32::from_bits))
    }
    pub(super) fn pack(values: [f32; 5], rect: Rect, baseline: i32) -> Option<Self> {
        (values != Self::fixed(rect, baseline)).then(|| Self(values.map(f32::to_bits)))
    }
}
impl LayoutOutput {
    pub fn points(&self) -> [f32; 5] {
        PointFrame::unpack(self.precise, self.rect, self.baseline)
    }
}
impl LayoutRow {
    pub(super) fn points(&self) -> [f32; 5] {
        PointFrame::unpack(self.precise, self.rect, self.baseline)
    }
}

#[derive(Default)]
pub(super) struct PointFlow {
    cursor: f32,
    cross: f32,
    baseline: f32,
    active: bool,
}
impl PointFlow {
    pub(super) fn place(
        &mut self,
        frame: [f32; 5],
        flow: &Flow,
        occupied: bool,
        extent: f32,
    ) -> [f32; 2] {
        let [_, _, w, h, baseline] = frame;
        let (main, cross) = if flow.row { (w, h) } else { (h, w) };
        if occupied {
            self.cursor += points(flow.gap);
        }
        let free = extent - cross;
        let offset = match flow.align {
            Align::Center => free / 2.,
            Align::End => free,
            _ => 0.,
        };
        let (mut x, y) = if flow.row {
            (self.cursor, offset)
        } else {
            (offset, self.cursor)
        };
        if flow.rtl {
            x = points(flow.content.width) - (x + w);
        }
        if !occupied {
            self.baseline = y + baseline;
        }
        self.cursor += main;
        self.cross = self.cross.max(cross);
        [x + points(flow.edge), y + points(flow.edge)]
    }
    pub(super) fn observe(&mut self, precise: bool) {
        self.active |= precise;
    }
    pub(super) fn result(self, row: bool) -> Option<[f32; 3]> {
        let (w, h) = if row {
            (self.cursor, self.cross)
        } else {
            (self.cross, self.cursor)
        };
        self.active.then_some([w, h, self.baseline])
    }
}

/// Hosts read local frames obtained from absolute point-space origins. Floating
/// addition along the parent path is observable when the parent origin is large.
impl crate::CoreSession {
    pub fn host_frame(&self, row: &crate::scene_delta::TextNode) -> [f32; 4] {
        let [x, y, w, h] = row.frame();
        let mut parent = row.layout.and_then(|l| l.parent);
        let mut path = Vec::new();
        while let Some(p) = parent.and_then(|id| self.layout.rows.get(id)) {
            let [px, py, ..] = p.points();
            path.push((px, py));
            parent = p.parent;
        }
        let (px, py) = path
            .into_iter()
            .rev()
            .fold((0., 0.), |(x, y), (dx, dy)| (x + dx, y + dy));
        [(px + x) - px, (py + y) - py, w, h]
    }
}
