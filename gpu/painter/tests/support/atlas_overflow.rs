use super::*;

const SIDE: u32 = 1024;
const BASE: u32 = 32;

fn copy_band(rows: std::ops::Range<u32>) -> PaintList {
    let mut list = PaintList::default();
    let side = SIDE as f32;
    list.clip(
        Path::round_rect(0.25, 0.5, side - 1., side - 1., [5.; 4]),
        FillRule::NonZero,
        Transform::identity(),
    );
    list.clip_rect(0., rows.start as f32, side, rows.len() as f32);
    let mut stripes = Path::new();
    for row in rows {
        let y = row as f32 + 0.25;
        stripes
            .move_to(0., y)
            .line_to(side, y)
            .line_to(side, y + 0.5)
            .line_to(0., y + 0.5)
            .close();
    }
    list.fill(
        stripes,
        FillRule::NonZero,
        Transform::identity(),
        Color {
            r: 15,
            g: 25,
            b: 210,
            a: 255,
        },
        1.,
        CompositeOp::Copy,
    );
    list
}

#[test]
fn one_copy_survives_atlas_overflow() {
    let draw = |bands: &[std::ops::Range<u32>]| {
        let mut d = Recording {
            device: native(),
            frames: vec![],
        };
        run(&mut d, SubmissionId(1), &canvas(1, SIDE, SIDE));
        let mut painter = Painter::new(shader().key, BASE, SubmissionId(10));
        let mut white = PaintList::default();
        white.fill_rect(
            0.,
            0.,
            SIDE as f32,
            SIDE as f32,
            Color {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            },
        );
        let replay = |p: &mut Painter, d: &mut Recording<_>, list: &PaintList| {
            let h = Handle::new(1, 1);
            p.replay(d, h, Handle::new(1, 1), SIDE, SIDE, list).unwrap();
        };
        replay(&mut painter, &mut d, &white);
        let mut chunks = vec![];
        for rows in bands {
            let before = d.frames.len();
            replay(&mut painter, &mut d, &copy_band(rows.clone()));
            chunks.push(
                d.frames[before..]
                    .iter()
                    .filter(|(_, frame)| {
                        frame
                            .commands
                            .iter()
                            .any(|c| matches!(c, Command::SetPipeline(h) if h.index == BASE + 2))
                    })
                    .count(),
            );
        }
        let actual = run(&mut d, SubmissionId(2), &read(1));
        let mut control = oracle();
        let mut expected = vec![];
        for (id, frame) in &d.frames {
            baseline(frame).unwrap();
            expected = run(&mut control, *id, frame);
        }
        assert!(
            actual == expected,
            "Metal and wgpu differ on the atlas workload"
        );
        (actual, chunks)
    };
    let (split, chunks) = draw(std::slice::from_ref(&(0..SIDE)));
    let (reference, band_chunks) = draw(&[0..SIDE / 2, SIDE / 2..SIDE]);
    assert!(
        chunks[0] > 1,
        "the workload must split at the production atlas capacity"
    );
    assert_eq!(band_chunks, [1, 1], "each separate band must fit");
    assert_eq!(&split[..4], &[255; 4]);
    let interior = (64 * SIDE + 64) as usize * 4;
    assert_ne!(&split[interior..interior + 4], &[255; 4]);
    assert_ne!(&split[interior..interior + 4], &[0; 4]);
    assert!(
        split == reference,
        "split replay must equal the independently clipped bands"
    );
    eprintln!(
        "one copy used {} production chunks; separate bands used {band_chunks:?}",
        chunks[0]
    );
}
