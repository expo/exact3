//! Hostile record lists: extreme and inconsistent operands, ids reused and
//! used before they are defined, over a context `setup` prepares.
use exact_canvas::list::{Op, Writer, text_operands};
use exact_canvas_painter::{Context, Image};

pub fn image(width: u32, height: u32, fill: [u8; 4]) -> Image {
    Image {
        width,
        height,
        pixels: vec![fill; (width * height) as usize],
    }
}

/// A context of `size` pixels a side with images "a" and "b" supplied,
/// "late" and "missing" named but not supplied, and patterns 10 and 11.
pub fn setup(size: u32) -> Context {
    let mut cx = Context::new([size; 2])
        .unwrap()
        .with_dashes(exact_canvas_painter_dash::DASHES);
    cx.add_image("a", image(3, 2, [10, 20, 30, 255])).unwrap();
    cx.add_image("b", image(1, 1, [0, 0, 0, 128])).unwrap();
    let mut w = Writer::new();
    for (id, name) in ["a", "b", "late", "missing"].into_iter().enumerate() {
        let mut operands = vec![id as f64];
        text_operands(name, &mut operands);
        w.op(Op::Image, &operands);
    }
    w.op(Op::Pattern, &[10., 0., 0.]);
    w.op(Op::Pattern, &[11., 1., 2.]);
    cx.translate(&[&w.finish()]).expect("the setup callback");
    cx
}

/// Values at and past binary32's limits, and ordinary ones.
const EXTREME: [f64; 22] = [
    0., -0., 1., -1., 0.5, 2.5, 7., 31., 12., 40., 1e-30, 1e7, -1e7, 1e30, -1e30, 3.4e38, -3.4e38,
    1e300, 65536., 4096., 3., 20.,
];

pub struct Random(pub u32);
impl Random {
    pub fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 9) as usize % n
    }
    fn value(&mut self) -> f64 {
        EXTREME[self.next(EXTREME.len())]
    }
}

/// One generated callback: shadows, images, patterns, pixels and paths with
/// extreme operands, ids reused and used before they are defined.
pub fn hostile(r: &mut Random) -> Vec<u8> {
    let mut w = Writer::new();
    let source = |r: &mut Random, id: f64| {
        let mut operands = vec![id];
        text_operands(["a", "b", "late", "missing"][r.next(4)], &mut operands);
        operands
    };
    for _ in 0..5 {
        let v: Vec<f64> = (0..9).map(|_| r.value()).collect();
        // Mostly the ids the setup defined; sometimes one that is not.
        let id = [0., 1., 2., 3., 0., 1., 0., 1., 7.][r.next(9)];
        match r.next(14) {
            0 => w.op(Op::ShadowColor, &[0., 0., 0., 1.]),
            1 => w.op(Op::ShadowBlur, &[v[0].abs()]),
            2 => w.op(Op::ShadowOffset, &v[..2]),
            3 => w.op(Op::FillRect, &v[..4]),
            4 => {
                let fresh = [1., 20., 21.][r.next(3)];
                w.op(Op::Image, &source(r, fresh))
            }
            5 => w.op(Op::DrawImage, &[[id].as_slice(), &v[1..9]].concat()),
            6 => w.op(Op::Pattern, &[[12., 10.][r.next(2)], id, r.next(5) as f64]),
            7 => w.op(
                Op::PatternTransform,
                &[[10. + id % 2.].as_slice(), &v[..6]].concat(),
            ),
            8 => w.op(Op::FillPattern, &[10. + id % 2.]),
            9 => {
                let (pw, ph) = (r.next(3) as f64, r.next(3) as f64);
                let mut put = vec![v[0], v[1], pw, ph];
                put.extend((0..(pw * ph) as usize).map(|i| (i as f64 * 0x0102_0380 as f64) % 4e9));
                w.op(Op::PutImageData, &put)
            }
            10 => w.op(Op::Composite, &[r.next(26) as f64]),
            11 => w.op(Op::SetTransform, &v[..6]),
            12 => {
                w.op(Op::BeginPath, &[]);
                w.op(Op::MoveTo, &v[..2]);
                w.op(Op::LineTo, &v[2..4]);
                w.op(Op::LineTo, &v[4..6]);
                w.op(Op::ClosePath, &[]);
                w.op(Op::Fill, &[0.]);
            }
            _ => w.op(Op::ImageSmoothing, &[r.next(2) as f64, r.next(3) as f64]),
        }
    }
    w.finish()
}
