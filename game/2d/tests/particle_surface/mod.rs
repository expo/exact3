//! The particle's actual fragment output, against its radial edge and atlas cells.
use super::*;
use exact_game_2d::Atlas;
use exact_gpu_device::{ByteRange, Handle, PresentTarget};

pub(super) fn frames(seed: u8) -> Vec<(Frame, Frame, Vec<u8>)> {
    let mut cases = Vec::new();
    for picture in [false, true] {
        for tick in [0, 6, 11] {
            let effect = corpus::surface(picture);
            let colours = [
                [0, 0, 0, 255],
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 255, 255],
            ];
            let atlas = Atlas::flat(4, 2, &colours);
            let mut r = new_renderer(
                Sprites::new(atlas).particles(&[Named::new("surface", effect.definition())]),
                1,
            );
            let mut s = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
            let mut v = view(64, 64, 1.0);
            r.advance(&mut s, &mut [&mut v], tick, &Settings::default());
            let mut frame = r.frame(&s, &v, 1.0, PresentTarget::SharedTexture(Handle::new(0, 1)));
            if seed != 0 {
                for c in &mut frame.commands {
                    if let Command::CreateShaderModule(_, bytes, _) = c {
                        let text = std::str::from_utf8(
                            &frame.bytes
                                [bytes.offset as usize..(bytes.offset + bytes.length) as usize],
                        )
                        .unwrap();
                        let (from, to) = if seed == 1 {
                            ("smoothstep(0.35,1.0", "smoothstep(0.0, 1.0")
                        } else {
                            ("particle.frame%columns", "0u")
                        };
                        assert!(text.contains(from), "surface seed matched nothing");
                        let text = text.replace(from, to);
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
            let mut expected = Vec::new();
            for y in 0..64 {
                for x in 0..64 {
                    let inside = (16..48).contains(&x) && (16..48).contains(&y);
                    let mut pixel = [0, 0, 0, 255];
                    if inside && picture {
                        pixel = colours[1 + (tick / 4) as usize];
                    } else if inside {
                        let radius = (((x as f32 + 0.5 - 32.0) / 16.0).powi(2)
                            + ((y as f32 + 0.5 - 32.0) / 16.0).powi(2))
                        .sqrt();
                        let t = ((radius - 0.35) / 0.65).clamp(0.0, 1.0);
                        let alpha = 1.0 - t * t * (3.0 - 2.0 * t);
                        pixel[..3].fill((alpha * 255.0).round() as u8);
                    }
                    expected.extend(pixel);
                }
            }
            cases.push((make_target(0, 1, [64, 64]), frame, expected));
        }
    }
    cases
}
pub(super) fn compare(actual: &[u8], expected: &[u8]) -> Check {
    ensure!(actual.len() == expected.len(), "surface readback length");
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        ensure!(a.abs_diff(*b) <= 2, "particle surface byte {i}: {a} != {b}");
    }
    Ok(())
}
