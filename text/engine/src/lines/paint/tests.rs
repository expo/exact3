//! The paint walk's charges, read against the work each line does.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

#[test]
fn justified_text_snaps_at_most_two_ranges_per_candidate() {
    for cells in [64usize, 512] {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for justify in [false, true] {
                let text = " ".repeat(cells / 4) + "X" + &" ".repeat(3 * cells / 4 - 1) + "XXX";
                let mut items = Items::default();
                items.push_text(&text, 0, 0);
                let style = TextStyle {
                    white_space: WhiteSpace::BreakSpaces,
                    text_align: if justify {
                        TextAlign::Justify
                    } else {
                        TextAlign::Start
                    },
                    ..TextStyle::default()
                };
                let mut shaper = DeterministicShaper { em: 1. };
                let p = Prepared::new(
                    &items,
                    &[style],
                    Settings {
                        direction,
                        ..Settings::default()
                    },
                    &mut shaper,
                )
                .unwrap();
                let b = *p
                    .breaks
                    .iter()
                    .find(|b| b.byte() == cells && b.kind == BreakKind::Soft)
                    .unwrap();
                for seed in [false, true] {
                    let mut job =
                        PaintJob::new(p.as_ref(), 0, b, LayoutUnit::ZERO, 0., cells as f64 + 0.125);
                    let began = std::time::Instant::now();
                    loop {
                        if seed && matches!(job.phase, Phase::Emit) {
                            if let Some(&cell) = job.order.get(job.visual_cursor) {
                                job.visual_cursor += 1;
                                job.justification_corrections +=
                                    usize::from(job.justification_end(cell).is_some());
                                job.visual_cursor -= 1;
                            }
                        }
                        if job.step(p.as_ref(), &mut shaper) == Poll::Ready(true) {
                            break;
                        }
                    }
                    let corrections = job.justification_corrections;
                    assert_eq!(
                        corrections,
                        if justify {
                            2 * (1 + usize::from(seed))
                        } else {
                            0
                        }
                    );
                    assert_eq!(corrections <= 2, !(justify && seed));
                    println!("{cells} {direction:?} justify {justify}, seed {seed}: {corrections} range edges, {:?}", began.elapsed());
                }
            }
        }
    }
}

#[test]
fn bidi_fragment_work_follows_the_painted_line() {
    for count in [64usize, 526] {
        for depth in [0, 2] {
            let mut items = Items::default();
            let direction = Direction::Rtl;
            for index in 0..depth {
                items.push(
                    ItemKind::InlineBoxStart {
                        node: NodeKey {
                            index,
                            generation: 0,
                        },
                        direction,
                        continuation: false,
                        padding_start: LayoutUnit::ZERO,
                        border_start: LayoutUnit::ZERO,
                        margin_start: LayoutUnit::ZERO,
                        vertical_align: VerticalAlign::Baseline,
                        paint_only: false,
                    },
                    0..0,
                    0,
                );
            }
            items.push_text(&("X".repeat(count) + " "), 0, 0);
            for index in (0..depth).rev() {
                items.push(
                    ItemKind::InlineBoxEnd {
                        node: NodeKey {
                            index,
                            generation: 0,
                        },
                        padding_end: LayoutUnit::ZERO,
                        border_end: LayoutUnit::ZERO,
                        margin_end: LayoutUnit::ZERO,
                    },
                    count + 1..count + 1,
                    0,
                );
            }
            items.push(
                ItemKind::AtomicInline {
                    node: NodeKey {
                        index: depth,
                        generation: 0,
                    },
                    width: LayoutUnit::ZERO,
                    height: LayoutUnit::ZERO,
                    baseline: LayoutUnit::ZERO,
                    vertical_align: VerticalAlign::Baseline,
                    out_of_flow: false,
                },
                count + 1..count + 2,
                0,
            );
            let mut shaper = DeterministicShaper { em: 1. };
            let p = Prepared::new(
                &items,
                &[TextStyle::default()],
                Settings {
                    direction,
                    ..Settings::default()
                },
                &mut shaper,
            )
            .unwrap();
            let cells = count + 2;
            let ancestry = (count + 1) * depth as usize;
            let pieces = if depth == 0 { 0 } else { 3 };
            let bound = cells + 2 * ancestry + depth as usize + pieces + 3;
            for seed in [false, true] {
                let mut job = PaintJob::new(
                    p.as_ref(),
                    0,
                    *p.breaks.last().unwrap(),
                    LayoutUnit::ZERO,
                    0.,
                    1e6,
                );
                let started = std::time::Instant::now();
                loop {
                    if seed {
                        if let Phase::ObserveBox { cell, index } = job.phase {
                            assert_eq!(job.step(p.as_ref(), &mut shaper), Poll::Ready(false));
                            job.phase = Phase::ObserveBox { cell, index };
                        }
                    }
                    if job.step(p.as_ref(), &mut shaper) == Poll::Ready(true) {
                        break;
                    }
                }
                assert_eq!(job.placed_pieces.len(), pieces);
                assert_eq!(job.piece_steps <= bound, !seed || depth == 0);
                println!(
                    "{cells} cells, {depth} boxes, seed {seed}: {} of {bound} steps in {:?}",
                    job.piece_steps,
                    started.elapsed()
                );
            }
        }
    }
}

#[test]
fn inline_piece_work_counts_each_cell_ancestry_visit_and_piece() {
    for (cells, depth) in [(64, 2), (512, 16)] {
        let mut items = Items::default();
        for index in 0..depth {
            items.push(
                ItemKind::InlineBoxStart {
                    node: NodeKey {
                        index,
                        generation: 0,
                    },
                    direction: Direction::Ltr,
                    continuation: false,
                    padding_start: LayoutUnit::ZERO,
                    border_start: LayoutUnit::ZERO,
                    margin_start: LayoutUnit::ZERO,
                    vertical_align: VerticalAlign::Baseline,
                    paint_only: true,
                },
                0..0,
                0,
            );
        }
        items.push_text(&"x".repeat(cells), 0, 0);
        for index in (0..depth).rev() {
            items.push(
                ItemKind::InlineBoxEnd {
                    node: NodeKey {
                        index,
                        generation: 0,
                    },
                    padding_end: LayoutUnit::ZERO,
                    border_end: LayoutUnit::ZERO,
                    margin_end: LayoutUnit::ZERO,
                },
                cells..cells,
                0,
            );
        }
        let mut shaper = DeterministicShaper { em: 1. };
        let p = Prepared::new(
            &items,
            &[TextStyle::default()],
            Settings::default(),
            &mut shaper,
        )
        .unwrap();
        let limit = cells + 2 * cells * depth as usize + 2 * depth as usize + 3;
        let mut paint = |duplicate_observation| {
            let mut job = PaintJob::new(
                p.as_ref(),
                0,
                *p.breaks.last().unwrap(),
                LayoutUnit::ZERO,
                0.,
                1e6,
            );
            job.lookup_every_cell = duplicate_observation;
            let started = std::time::Instant::now();
            if duplicate_observation {
                // Repeat the real observation at every ancestry link.
                while !matches!(job.phase, Phase::Attach) {
                    if let Phase::ObserveBox { cell, index } = job.phase {
                        assert_eq!(job.step(p.as_ref(), &mut shaper), Poll::Ready(false));
                        job.phase = Phase::ObserveBox { cell, index };
                    }
                    assert_eq!(job.step(p.as_ref(), &mut shaper), Poll::Ready(false));
                }
            }
            loop {
                let before = job.steps;
                if let Poll::Ready((line, _)) =
                    job.poll(p.as_ref(), &mut shaper, &mut Budget::new(1))
                {
                    assert_eq!(line.pieces.len(), depth as usize);
                    // One alignment lookup a piece; the seed looks up at
                    // every cell of every box and is refused.
                    let lookups = if duplicate_observation {
                        cells * depth as usize
                    } else {
                        depth as usize
                    };
                    assert_eq!(job.alignment_lookups, lookups);
                    assert_eq!(
                        job.alignment_lookups <= depth as usize,
                        !duplicate_observation
                    );
                    println!(
                        "{cells} cells at depth {depth}: {} piece steps, {:?}",
                        job.piece_steps,
                        started.elapsed()
                    );
                    return (job.piece_steps, job.piece_steps <= limit);
                }
                assert_eq!(job.steps - before, STEPS_PER_CHARGE);
            }
        };
        assert_eq!(paint(false), (limit, true));
        assert_eq!(paint(true), (limit + cells * depth as usize, false));
    }
}

#[test]
fn sparse_directional_marks_only_reserve_their_own_ranges() {
    for letters in [125_000, 1_000_000] {
        let start = std::time::Instant::now();
        let text = "\u{200e}".repeat(257) + &"a".repeat(letters);
        let mut shaper = DeterministicShaper { em: 1. };
        let p = Prepared::new(
            &Items::plain(&text),
            &[TextStyle {
                white_space: WhiteSpace::Nowrap,
                ..Default::default()
            }],
            Settings::default(),
            &mut shaper,
        )
        .unwrap();
        let lines = p.layout(&mut shaper, None);
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(line.glyphs.len(), letters);
        assert_eq!(line.text_ranges.len(), 257);
        for (i, range) in line.text_ranges.iter().enumerate() {
            assert_eq!(range.range.source, 3 * i..3 * (i + 1));
        }
        println!(
            "{letters} letters, {} ranges of capacity {}, {} ns",
            line.text_ranges.len(),
            line.text_ranges.capacity(),
            start.elapsed().as_nanos()
        );
        assert_eq!(
            line.text_ranges.capacity(),
            257,
            "reserved for ordinary letters"
        );
    }
}
