//! Pixel bounds of the kind's own six vertices, without a replacement vertex entry.
use super::*;
use exact_gpu_device::{ByteRange, Handle, PresentTarget};

struct Quad;
impl Game for Quad {
    type Args = ();
    fn registration() -> Registration {
        Scene::registration()
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((Cause, Transform(at(2.0, -1.0, 0.0))));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, s: &Settings) {
        Scene::present(w, p, s);
    }
    fn view(w: &Read, v: &mut ViewTick) {
        Scene::view(w, v);
    }
}
pub(super) fn frames(seed: u8) -> Vec<(Frame, Frame, [u32; 4])> {
    let rows = [Named::new(
        "quad",
        Effect::burst(1)
            .life(12)
            .size(2.0, 1.0)
            .colour([255, 0, 0, 255], [255, 0, 0, 255])
            .definition(),
    )];
    let mut s = Sim::new::<Quad>((), 1, Identity::default()).unwrap();
    let mut r = new_renderer(Sprites::without_atlas().particles(&rows), 1);
    let mut v = view(64, 64, 1.0);
    let mut cases = Vec::new();
    for (ticks, bounds) in [(0, [40, 32, 56, 48]), (6, [42, 34, 54, 46])] {
        r.advance(&mut s, &mut [&mut v], ticks, &Settings::default());
        r.rebuild(1);
        let mut frame = r.frame(&s, &v, 1.0, PresentTarget::SharedTexture(Handle::new(0, 1)));
        if seed != 0 {
            for c in &mut frame.commands {
                if let Command::CreateShaderModule(_, bytes, _) = c {
                    let text = std::str::from_utf8(
                        &frame.bytes[bytes.offset as usize..(bytes.offset + bytes.length) as usize],
                    )
                    .unwrap();
                    let text = text.replace("* particle.size *", "* (particle.size * 2.0) *");
                    *bytes = ByteRange {
                        offset: frame.bytes.len() as u32,
                        length: text.len() as u32,
                    };
                    frame.bytes.extend(text.bytes());
                }
            }
        }
        frame.commands.pop();
        frame.commands.push(Command::ReadTexture {
            texture: Handle::new(0, 1),
            into: 1,
        });
        cases.push((make_target(0, 1, [64, 64]), frame, bounds));
    }
    cases
}
pub(super) fn compare(bytes: &[u8], bounds: [u32; 4]) -> Check {
    let [left, top, right, bottom] = bounds;
    ensure!(bytes.len() == 64 * 64 * 4, "quad readback length");
    for (i, pixel) in bytes.chunks_exact(4).enumerate() {
        let (x, y) = (i as u32 % 64, i as u32 / 64);
        let covered = left <= x && x < right && top <= y && y < bottom;
        ensure!(
            (pixel == [255, 0, 0, 255]) == covered,
            "quad corners at ({x}, {y}): {pixel:?}, bounds={bounds:?}"
        );
    }
    Ok(())
}
