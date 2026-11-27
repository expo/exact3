use exact_gpu_painter::*;
use tiny_skia as sk;
fn path(p: &Path) -> Option<sk::Path> {
    let mut b = sk::PathBuilder::new();
    for v in p.verbs() {
        match *v {
            PathVerb::Move([x, y]) => b.move_to(x, y),
            PathVerb::Line([x, y]) => b.line_to(x, y),
            PathVerb::Quad([x, y], [u, v]) => b.quad_to(x, y, u, v),
            PathVerb::Cubic([x, y], [u, v], [a, c]) => b.cubic_to(x, y, u, v, a, c),
            PathVerb::QuarterArc([x, y], [ax, ay], [bx, by]) => {
                let k = 0.552_284_8;
                b.cubic_to(
                    x + ax + k * bx,
                    y + ay + k * by,
                    x + bx + k * ax,
                    y + by + k * ay,
                    x + bx,
                    y + by,
                )
            }
            PathVerb::Close => b.close(),
        }
    }
    b.finish()
}
fn transform(Transform([a, b, c, d, e, f]): Transform) -> sk::Transform {
    sk::Transform::from_row(a, b, c, d, e, f)
}
fn rule(r: FillRule) -> sk::FillRule {
    match r {
        FillRule::NonZero => sk::FillRule::Winding,
        FillRule::EvenOdd => sk::FillRule::EvenOdd,
    }
}
fn stroke(s: StrokeStyle) -> sk::Stroke {
    sk::Stroke {
        width: s.width,
        miter_limit: s.miter_limit,
        line_cap: match s.cap {
            LineCap::Butt => sk::LineCap::Butt,
            LineCap::Square => sk::LineCap::Square,
            LineCap::Round => sk::LineCap::Round,
        },
        line_join: match s.join {
            LineJoin::Miter => sk::LineJoin::Miter,
            LineJoin::Round => sk::LineJoin::Round,
            LineJoin::Bevel => sk::LineJoin::Bevel,
        },
        dash: None,
    }
}
// Resolve coverage before compositing so coincident shape and clip edges multiply at
// backing-store resolution. A scale of one reads the native CPU rasterizer directly.
fn coverage(
    shape: &Path,
    t: Transform,
    r: FillRule,
    style: Option<&sk::Stroke>,
    size: sk::IntSize,
    scale: u32,
) -> sk::Mask {
    let (w, h) = (size.width(), size.height());
    let mut pix = sk::Pixmap::new(w * scale, h * scale).unwrap();
    let mut white = sk::Paint::default();
    white.set_color_rgba8(255, 255, 255, 255);
    white.anti_alias = true;
    let tx = transform(t).post_scale(scale as f32, scale as f32);
    if let Some(p) = path(shape) {
        if let Some(style) = style {
            pix.stroke_path(&p, &white, style, tx, None)
        } else {
            pix.fill_path(&p, &white, rule(r), tx, None)
        }
    }
    let mut mask = sk::Mask::new(w, h).unwrap();
    let stride = pix.width() as usize;
    for (i, byte) in mask.data_mut().iter_mut().enumerate() {
        let base = (i / w as usize * stride + i % w as usize) * scale as usize;
        let mut sum = 0u32;
        for y in 0..scale as usize {
            let row = base + y * stride;
            sum += pix.pixels()[row..row + scale as usize]
                .iter()
                .map(|p| u32::from(p.alpha()))
                .sum::<u32>();
        }
        *byte = ((sum + scale * scale / 2) / (scale * scale)) as u8;
    }
    mask
}
pub fn reference(list: &PaintList, w: u32, h: u32, scale: u32) -> Vec<u8> {
    let mut dest = sk::Pixmap::new(w, h).unwrap();
    let mut mask = sk::Mask::new(w, h).unwrap();
    mask.data_mut().fill(255);
    let mut stack = vec![];

    for cmd in &list.0 {
        let (shape, t, color, alpha, op, r, style) = match cmd {
            PainterCommand::Save => {
                stack.push(mask.clone());
                continue;
            }
            PainterCommand::Restore => {
                if let Some(m) = stack.pop() {
                    mask = m
                }
                continue;
            }
            PainterCommand::Clip {
                path: p,
                rule: r,
                transform: t,
            } => {
                let c = coverage(p, *t, *r, None, sk::IntSize::from_wh(w, h).unwrap(), scale);
                for (a, b) in mask.data_mut().iter_mut().zip(c.data()) {
                    *a = ((u16::from(*a) * u16::from(*b) + 127) / 255) as u8
                }
                continue;
            }
            PainterCommand::Fill {
                path,
                transform,
                color,
                alpha,
                op,
                rule,
                ..
            } => (path, transform, color, alpha, op, *rule, None),
            PainterCommand::Stroke {
                path,
                transform,
                color,
                alpha,
                op,
                style,
            } => (
                path,
                transform,
                color,
                alpha,
                op,
                FillRule::NonZero,
                Some(stroke(*style)),
            ),
        };
        if shape.verbs().is_empty() {
            continue;
        }
        let mut covered = coverage(
            shape,
            *t,
            r,
            style.as_ref(),
            sk::IntSize::from_wh(w, h).unwrap(),
            scale,
        );
        let mut paint = sk::Paint::default();
        let full = sk::Rect::from_xywh(0., 0., w as f32, h as f32).unwrap();
        if *op == CompositeOp::Copy {
            paint.blend_mode = sk::BlendMode::DestinationOut;
            paint.set_color_rgba8(0, 0, 0, 255);
            dest.fill_rect(full, &paint, sk::Transform::identity(), Some(&mask))
        }

        for (i, c) in covered.data_mut().iter_mut().enumerate() {
            let m = mask.data()[i];
            *c = ((u16::from(*c) * u16::from(m) + 127) / 255) as u8
        }
        paint.set_color(
            sk::Color::from_rgba(
                color.r as f32 / 255.,
                color.g as f32 / 255.,
                color.b as f32 / 255.,
                color.a as f32 / 255. * alpha,
            )
            .unwrap(),
        );
        paint.blend_mode = match op {
            CompositeOp::Copy => sk::BlendMode::Plus,
            CompositeOp::SourceOver => sk::BlendMode::SourceOver,
            CompositeOp::DestinationOut => sk::BlendMode::DestinationOut,
        };
        dest.fill_rect(full, &paint, sk::Transform::identity(), Some(&covered));
    }
    let mut bytes = dest.take();
    for p in bytes.chunks_exact_mut(4) {
        p.swap(0, 2)
    }
    bytes
}

// Classify pixel centers from the input geometry, independently of either image.
pub fn edge_pixels(list: &PaintList, width: u32, height: u32) -> Vec<bool> {
    let scaled = |mut p: sk::Point, k: f32| {
        p.scale(k);
        p
    };
    let mut edges = vec![false; (width * height) as usize];
    let mut mark = |a: sk::Point, b: sk::Point| {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let length = dx * dx + dy * dy;
        for y in ((a.y.min(b.y) - 1.5) as u32)..(((a.y.max(b.y) + 1.5) as u32 + 1).min(height)) {
            for x in ((a.x.min(b.x) - 1.5) as u32)..(((a.x.max(b.x) + 1.5) as u32 + 1).min(width)) {
                let (px, py) = (x as f32 + 0.5 - a.x, y as f32 + 0.5 - a.y);
                let t = if length == 0. {
                    0.
                } else {
                    ((px * dx + py * dy) / length).clamp(0., 1.)
                };
                if (px - t * dx).powi(2) + (py - t * dy).powi(2) <= 1. {
                    edges[(y * width + x) as usize] = true
                }
            }
        }
    };
    for cmd in &list.0 {
        let (geometry, t) = match cmd {
            PainterCommand::Fill {
                path: p,
                transform: t,
                ..
            }
            | PainterCommand::Clip {
                path: p,
                transform: t,
                ..
            } => (path(p), t),
            PainterCommand::Stroke {
                path: p,
                transform: t,
                style,
                ..
            } => (path(p).and_then(|p| p.stroke(&stroke(*style), 32.)), t),
            _ => continue,
        };
        let Some(p) = geometry.and_then(|p| p.transform(transform(*t))) else {
            continue;
        };
        let mut start = sk::Point::default();
        let mut current = start;
        for v in p.segments() {
            use sk::PathSegment::*;
            let (b, c, d) = match v {
                MoveTo(p) => {
                    start = p;
                    current = p;
                    continue;
                }
                LineTo(p) => {
                    mark(current, p);
                    current = p;
                    continue;
                }
                Close => {
                    mark(current, start);
                    current = start;
                    continue;
                }
                QuadTo(b, d) => (
                    current + scaled(b - current, 2. / 3.),
                    d + scaled(b - d, 2. / 3.),
                    d,
                ),
                CubicTo(b, c, d) => (b, c, d),
            };
            let a = current;
            for i in 1..=64 {
                let t = i as f32 / 64.;
                let q = 1. - t;
                let next = scaled(a, q * q * q)
                    + scaled(b, 3. * q * q * t)
                    + scaled(c, 3. * q * t * t)
                    + scaled(d, t * t * t);
                mark(current, next);
                current = next
            }
        }
    }
    edges
}
