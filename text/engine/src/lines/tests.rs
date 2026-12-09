use super::*;

#[test]
fn closing_edge_checks_each_fitting_soft_candidate_once() {
    use exact_layout::{NodeKey, VerticalAlign};
    use std::time::Instant;
    let zero = LayoutUnit::ZERO;
    for paragraphs in [8, 64] {
        for with_atomic in [false, true] {
            let mut items = Items::default();
            for i in 0..paragraphs {
                let source = 24 * i;
                let node = NodeKey {
                    index: (2 * i) as u32,
                    generation: 0,
                };
                items.push(
                    ItemKind::InlineBoxStart {
                        node,
                        direction: Direction::Rtl,
                        continuation: false,
                        padding_start: zero,
                        border_start: zero,
                        margin_start: zero,
                        vertical_align: VerticalAlign::Baseline,
                        paint_only: false,
                    },
                    source..source,
                    0,
                );
                items.push_text("X XXXX XXX ", source, 0);
                items.push(
                    ItemKind::InlineBoxEnd {
                        node,
                        padding_end: zero,
                        border_end: zero,
                        margin_end: LayoutUnit::from_raw(128),
                    },
                    source + 11..source + 11,
                    0,
                );
                if with_atomic {
                    items.push(
                        ItemKind::AtomicInline {
                            node: NodeKey {
                                index: node.index + 1,
                                generation: 0,
                            },
                            width: zero,
                            height: zero,
                            baseline: zero,
                            vertical_align: VerticalAlign::Baseline,
                            out_of_flow: false,
                        },
                        source + 11..source + 12,
                        0,
                    );
                }
                items.push_text("\n", source + 12, 0);
            }
            let mut shaper = DeterministicShaper { em: 16. };
            let p = Prepared::new(
                &items,
                &[TextStyle {
                    white_space: WhiteSpace::PreLine,
                    ..TextStyle::default()
                }],
                Settings {
                    width: LayoutUnit::from_raw(177 * 64),
                    direction: Direction::Rtl,
                    ..Settings::default()
                },
                &mut shaper,
            )
            .unwrap();
            for seeded in [false, true] {
                let mut job = p.job();
                job.atomic_break_work.repeat_check = seeded;
                let start = Instant::now();
                while !matches!(
                    job.next(&p, &mut shaper, None, &mut Budget::new(1)),
                    Poll::Ready(None)
                ) {}
                let AtomicBreakWork {
                    candidates, checks, ..
                } = job.atomic_break_work;
                println!(
                    "{paragraphs} paragraphs, atomic {with_atomic}, seed {seeded}, {checks}/{candidates} checks in {:?}",
                    start.elapsed()
                );
                assert!(candidates >= paragraphs);
                assert_eq!(checks <= candidates, !seeded);
            }
        }
    }
}

#[test]
fn a_line_reports_its_paragraph_base_direction() {
    let mut shaper = DeterministicShaper { em: 1. };
    let mut directions = |text: &str, bidi: UnicodeBidi, direction: Direction| {
        let style = TextStyle {
            unicode_bidi: bidi,
            white_space: WhiteSpace::PreLine,
            ..TextStyle::default()
        };
        let p = Prepared::new(
            &Items::plain(text),
            &[style],
            Settings {
                width: LayoutUnit::from_raw(64 * 64),
                direction,
                ..Settings::default()
            },
            &mut shaper,
        )
        .unwrap();
        let lines = p.layout(&mut shaper, None);
        lines
            .iter()
            .map(|line| p.line_direction(line))
            .collect::<Vec<_>>()
    };
    use Direction::{Ltr, Rtl};
    let plaintext = UnicodeBidi::Plaintext;
    assert_eq!(directions("\u{200f}xx", plaintext, Ltr), [Rtl]);
    assert_eq!(directions("xx", plaintext, Rtl), [Ltr]);
    assert_eq!(directions("\u{200f}xx", UnicodeBidi::Isolate, Ltr), [Ltr]);
    assert_eq!(directions("xx", UnicodeBidi::Isolate, Rtl), [Rtl]);
    // Each paragraph resolves its own base.
    assert_eq!(directions("xx\n\u{5d0}x", plaintext, Ltr), [Ltr, Rtl]);
}

fn check_paint_law(
    law: core::ops::RangeInclusive<usize>,
    mut poll: impl FnMut() -> (Poll<Option<Line>>, usize),
) -> Result<(Line, usize, usize), &'static str> {
    let mut count = 0;
    let mut peak = 0;
    loop {
        let (result, steps) = poll();
        count += steps;
        peak = peak.max(steps);
        if steps > 128 {
            return Err("one poll did more than 128 paint steps");
        }
        if let Poll::Ready(Some(line)) = result {
            if !law.contains(&count) {
                return Err("one line exceeded its paint work law");
            }
            return Ok((line, count, peak));
        }
    }
}

#[test]
fn paint_progress_refuses_a_deferred_traversal() {
    for len in [512, 4096] {
        let started = std::time::Instant::now();
        let mut shaper = DeterministicShaper { em: 1. };
        let p = Prepared::new(
            &Items::plain(&"x".repeat(len)),
            &[TextStyle::default()],
            Settings {
                width: LayoutUnit::from_raw(64),
                ..Settings::default()
            },
            &mut shaper,
        )
        .unwrap();
        let mut job = p.job();
        let law = len..=11 * len + 32;
        let (line, work, peak) = check_paint_law(law.clone(), || {
            let before = job.paint_steps;
            let result = job.next(&p, &mut shaper, None, &mut Budget::new(1));
            (result, job.paint_steps - before)
        })
        .unwrap();
        assert_eq!(p.layout(&mut shaper, None), [line]);
        assert_eq!(peak, 128);

        assert_eq!(
            check_paint_law(law.clone(), || (Poll::Pending, 129)),
            Err("one poll did more than 128 paint steps"),
        );
        let mut deferred = p.job();
        let mut fake_polls = len.div_ceil(128);
        assert_eq!(
            check_paint_law(law, || {
                if fake_polls > 0 {
                    fake_polls -= 1;
                    return (Poll::Pending, 0);
                }
                let result = deferred.next(&p, &mut shaper, None, &mut Budget::new(u32::MAX));
                (result, deferred.paint_steps)
            }),
            Err("one poll did more than 128 paint steps"),
        );
        println!(
            "{len} cells: {work} paint steps, peak {peak}, {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn a_whole_joining_run_is_charged_even_when_only_one_glyph_paints() {
    for len in [512, 4096] {
        let started = std::time::Instant::now();
        let mut shaper = DeterministicShaper { em: 1. };
        let mut p = Prepared::new(
            &Items::plain(&format!("{} ب", "ب".repeat(len))),
            &[TextStyle::default()],
            Settings {
                direction: Direction::Rtl,
                ..Default::default()
            },
            &mut shaper,
        )
        .unwrap();
        assert_eq!(p.runs.len(), 1);
        let end = p.flow.byte(len);
        assert!(p.runs[0].run.bytes.contains(&end));
        let core = alloc::rc::Rc::make_mut(&mut p.core);
        core.runs[0].clear_safety();
        let boundary = BreakPoint::new(end, BreakKind::Soft);
        let paint =
            || paint::PaintJob::new(p.as_ref(), len - 1, boundary, LayoutUnit::ZERO, 0., 1.);
        let law = 3 * len..=3 * len + 64;
        let mut job = paint();
        let (line, total, peak) = check_paint_law(law.clone(), || {
            let before = job.steps;
            let result = job.poll(p.as_ref(), &mut shaper, &mut Budget::new(1));
            (result.map(|(line, _)| Some(line)), job.steps - before)
        })
        .unwrap();
        assert_eq!(line.glyphs.len(), 1);
        assert_eq!(line.glyphs[0].glyph.cluster as usize, p.flow.byte(len - 1));
        let mut deferred = paint();
        assert_eq!(
            check_paint_law(law, || {
                let result = deferred.poll(p.as_ref(), &mut shaper, &mut Budget::new(u32::MAX));
                (result.map(|(line, _)| Some(line)), deferred.steps)
            }),
            Err("one poll did more than 128 paint steps"),
        );
        p.settings.joining = Joining::VirtualJoiner;
        let mut virtual_job =
            paint::PaintJob::new(p.as_ref(), len - 1, boundary, LayoutUnit::ZERO, 0., 1.);
        let (virtual_line, virtual_work, _) = check_paint_law(1..=64, || {
            let before = virtual_job.steps;
            let result = virtual_job.poll(p.as_ref(), &mut shaper, &mut Budget::new(1));
            (
                result.map(|(line, _)| Some(line)),
                virtual_job.steps - before,
            )
        })
        .unwrap();
        assert_eq!(line, virtual_line);
        println!("virtual joiner {len}: {virtual_work} paint steps");
        println!(
            "joining run {len}: {total} paint steps, peak {peak}, {:?}",
            started.elapsed()
        );
    }
}
