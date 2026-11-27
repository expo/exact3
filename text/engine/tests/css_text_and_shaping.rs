use exact_layout::*;
use exact_text::{
    items::Items,
    linebreak::{tailored, CssLineBreakConfig},
    lines::{Prepared, Settings},
    whitespace,
};
use std::collections::BTreeSet;
fn px(n: f64) -> LayoutUnit {
    LayoutUnit::from_f64(n, Rounding::NearestAway).unwrap()
}
fn prepare(text: &str, style: TextStyle, width: f64) -> Prepared {
    Prepared::new(
        &Items::plain(text),
        &[style],
        Settings {
            width: px(width),
            ..Default::default()
        },
        &mut DeterministicShaper { em: 1. },
    )
}
fn simple(text: &str, mode: WhiteSpace, width: f64) -> Vec<exact_text::lines::Line> {
    let p = prepare(
        text,
        TextStyle {
            white_space: mode,
            ..Default::default()
        },
        width,
    );
    p.layout(&mut DeterministicShaper { em: 1. }, None)
}
#[test]
fn space_modes_and_source_map() {
    let input = "a  b\nc";
    assert_eq!(simple(input, WhiteSpace::Pre, 2.).len(), 2);
    let wrap = simple(input, WhiteSpace::PreWrap, 2.);
    assert_eq!(wrap.len(), 3);
    assert_eq!(wrap[0].used, px(1.));
    assert_eq!(wrap[0].glyphs.len(), 3);
    let broken = simple("a   b", WhiteSpace::BreakSpaces, 2.);
    assert_eq!(broken[0].source, 0..2);
    let f = whitespace::phase_one(
        &Items::plain("a  \t\n  b"),
        &[TextStyle {
            white_space: WhiteSpace::PreLine,
            ..Default::default()
        }],
    );
    assert_eq!(f.text, "a\nb");
    assert_eq!(f.cells[1].source, 4..5);
    let f = whitespace::phase_one(&Items::plain("界 \r\n 語  😀"), &[TextStyle::default()]);
    assert_eq!(f.text, "界語 😀");
    assert_eq!(f.cells[2].source.len(), 2);
    let mut items = Items::plain("a😀");
    assert_eq!(items.utf16_offset(5), Some(3));
    assert_eq!(items.utf16_offset(3), None);
    items.push_text("z", 5, 0);
    assert_eq!(items.utf16_offset(6), Some(4));
}
#[test]
fn browser_corpus() {
    let corpus = include_str!("../../../textflow/tests/corpus/breaks.txt");
    let key = corpus
        .lines()
        .find_map(|s| s.strip_prefix("# engine "))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let starts = format!("= {key}");
    let dict = format!("= {key}-words");
    let mut input = "";
    let mut expected = BTreeSet::new();
    let mut errors = vec![];
    let mut checked = 0;
    let mut dir = Direction::Ltr;
    for row in corpus.lines() {
        if let Some(header) = row.strip_prefix("@ ") {
            dir = if header.split_whitespace().nth(2) == Some("rtl") {
                Direction::Rtl
            } else {
                Direction::Ltr
            };
            continue;
        }
        if row.starts_with('#') || row.is_empty() {
            continue;
        }
        if !row.starts_with("= ") {
            input = row;
            continue;
        }
        let mut fields = row[2..].split_whitespace();
        let entry = fields.next().unwrap();
        if entry == &starts[2..] {
            expected = fields.map(|s| s.parse::<usize>().unwrap()).collect();
            continue;
        }
        if entry != &dict[2..] {
            continue;
        }
        let words: Vec<_> = fields.map(|s| s.parse().unwrap()).collect();
        let items = Items::plain(input);
        let styles = [TextStyle::default()];
        let flow = whitespace::phase_one(&items, &styles);
        let mut host = support::RecordedWords(
            words
                .into_iter()
                .map(|b: usize| flow.byte(flow.cells.partition_point(|c| c.source.start < b)))
                .collect(),
        );
        let p = Prepared::new(
            &items,
            &styles,
            Settings {
                width: px(0.),
                direction: dir,
                ..Default::default()
            },
            &mut host,
        );
        let actual: BTreeSet<_> = p
            .layout(&mut host, None)
            .iter()
            .filter_map(|l| {
                input[l.source.clone()]
                    .char_indices()
                    .find(|&(_, c)| !matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'))
                    .map(|(i, _)| l.source.start + i)
            })
            .skip(1)
            .collect();
        for &b in expected.symmetric_difference(&actual) {
            errors.push((checked, b, expected.contains(&b)))
        }
        checked += 1;
    }
    assert_eq!(checked, 271);
    assert_eq!(
        errors,
        [
            (196, 45, false),
            (196, 827, false),
            (210, 33, false),
            (211, 793, false),
            (215, 769, false)
        ],
        "dictionary-provider differences recorded with the corpus"
    );
    println!("{checked} captured paragraphs");
}

mod support;
use exact_text::{
    items::ItemKind,
    shaping::{self, Joining},
};
use support::Contextual;
#[test]
fn contextual_glyphs_and_span_edges() {
    let mut shaper = Contextual::default();
    let style = TextStyle::default();
    for pad in [0, 1] {
        let mut items = Items::plain("f");
        let node = NodeKey::default();
        items.push(
            ItemKind::InlineBoxStart {
                node,
                padding_start: px(f64::from(pad)),
                border_start: LayoutUnit::ZERO,
                margin_start: LayoutUnit::ZERO,
                vertical_align: VerticalAlign::Baseline,
                paint_only: pad == 0,
            },
            1..1,
            0,
        );
        items.push_text("i", 1, 0);
        items.push(
            ItemKind::InlineBoxEnd {
                node,
                padding_end: LayoutUnit::ZERO,
                border_end: LayoutUnit::ZERO,
                margin_end: LayoutUnit::ZERO,
            },
            2..2,
            0,
        );
        let p = Prepared::new(
            &items,
            std::slice::from_ref(&style),
            Settings::default(),
            &mut shaper,
        );
        let lines = p.layout(&mut shaper, None);
        if pad == 0 {
            assert_eq!(lines[0].glyphs.len(), 1);
            assert_eq!(lines[0].glyphs[0].source, 0..2);
            assert_eq!(lines[0].glyphs[0].glyph.id, 0xfb01)
        } else {
            assert_eq!(lines[0].glyphs.len(), 2);
            assert_eq!(lines[0].used, px(3.))
        }
    }
    let p = Prepared::new(
        &Items::plain("xa"),
        &[style],
        Settings::default(),
        &mut shaper,
    );
    let cached = &p.runs[0];
    let a = cached
        .on_line(
            &mut shaper,
            "xa",
            &p.styles[0],
            0..1,
            Joining::WholeRun,
            Default::default(),
        )
        .unwrap();
    let mut b = a.clone();
    b.glyphs[0] = cached.shaped.glyphs[0].clone();
    assert_eq!(a.glyphs[0].advance, b.glyphs[0].advance);
    assert!(!shaping::runs_glyph_equal(&a, &b));
    for change in 0..3 {
        let mut b = a.clone();
        match change {
            0 => b.glyphs[0].x_offset = 0.5,
            1 => b.glyphs[0].y_offset = 1.,
            _ => b.glyphs[0].cluster += 1,
        };
        assert!(!shaping::runs_glyph_equal(&a, &b))
    }
}
#[test]
fn soft_hyphen_is_a_shaped_source_cluster() {
    let mut s = Contextual::default();
    let p = Prepared::new(
        &Items::plain("ab\u{ad}cd"),
        &[TextStyle::default()],
        Settings {
            width: px(3.),
            ..Default::default()
        },
        &mut s,
    );
    let l = p.layout(&mut s, None);
    assert_eq!(l.len(), 2);
    let hyphen = l[0].glyphs.last().unwrap();
    assert_eq!(hyphen.glyph.id, '‐' as u32);
    assert_eq!(hyphen.source, 2..4);
    let p = Prepared::new(
        &Items::plain("ab\u{ad}cd"),
        &[TextStyle::default()],
        Settings::default(),
        &mut s,
    );
    assert_eq!(p.layout(&mut s, None)[0].glyphs.len(), 4);
}
#[test]
fn tabs_indent_and_bands() {
    let style = TextStyle {
        white_space: WhiteSpace::Pre,
        ..Default::default()
    };
    let mut s = DeterministicShaper { em: 1. };
    let p = Prepared::new(
        &Items::plain("a\tb\nc\td"),
        &[style],
        Settings {
            width: px(20.),
            indent: px(2.),
            tab_size: 4.,
            ..Default::default()
        },
        &mut s,
    );
    let l = p.layout(&mut s, None);
    assert_eq!(l[0].glyphs[1].inline, px(4.));
    assert_eq!(l[1].glyphs[1].inline, px(4.));
    let l = p.layout(&mut s, Some(&|_, _| vec![(px(1.), px(20.))]));
    assert_eq!(l[0].glyphs[1].inline, px(8.));
}
#[test]
fn emergency_joining_and_cluster_assignment() {
    let mut s = Contextual::default();
    let style = TextStyle {
        word_break: WordBreak::BreakAll,
        ..Default::default()
    };
    for mode in [Joining::WholeRun, Joining::VirtualJoiner] {
        let p = Prepared::new(
            &Items::plain("بببب"),
            std::slice::from_ref(&style),
            Settings {
                width: px(2.),
                joining: mode,
                ..Default::default()
            },
            &mut s,
        );
        let l = p.layout(&mut s, None);
        assert_eq!(l.len(), 2);
        for glyph in l.iter().flat_map(|l| &l.glyphs) {
            let reference = p.runs[0]
                .shaped
                .glyphs
                .iter()
                .find(|g| g.cluster == glyph.glyph.cluster)
                .unwrap();
            assert_eq!(&glyph.glyph, reference)
        }
    }
    let p = Prepared::new(
        &Items::plain("بلاب"),
        &[style],
        Settings {
            width: px(2.),
            ..Default::default()
        },
        &mut s,
    );
    let l = p.layout(&mut s, None);
    assert!(l.iter().all(|l| l.bytes.end != 4));
}
#[test]
fn logarithmic_refit_and_budgeted_walk() {
    let mut s = Contextual::default();
    let p = Prepared::new(
        &Items::plain(&"z".repeat(512)),
        &[TextStyle {
            word_break: WordBreak::BreakAll,
            ..Default::default()
        }],
        Settings {
            width: px(200.),
            ..Default::default()
        },
        &mut s,
    );
    s.calls = 0;
    let mut job = p.job();
    let std::task::Poll::Ready(Some(l)) = job.next(&p, &mut s, None, &mut Budget::new(999)) else {
        panic!()
    };
    assert_eq!(l.bytes.end, 100);
    assert!(s.calls <= 11, "{}", s.calls);
}
#[test]
fn intrinsic_emergency_and_rounding() {
    for (mode, min) in [(OverflowWrap::Anywhere, 1.), (OverflowWrap::BreakWord, 4.)] {
        let p = prepare(
            "abcd ef",
            TextStyle {
                overflow_wrap: mode,
                ..Default::default()
            },
            2.,
        );
        assert_eq!(
            p.min_content_width(&mut DeterministicShaper { em: 1. }),
            px(min)
        );
        assert_eq!(
            p.max_content_width(&mut DeterministicShaper { em: 1. }),
            px(7.)
        );
        assert_eq!(
            p.layout(&mut DeterministicShaper { em: 1. }, None)[0]
                .bytes
                .end,
            2
        );
    }
    for (width, expected) in [(1.004, 64), (1.006, 65)] {
        let mut s = DeterministicShaper { em: width };
        let p = Prepared::new(
            &Items::plain("a"),
            &[TextStyle::default()],
            Settings {
                width: px(1.),
                ..Default::default()
            },
            &mut s,
        );
        assert_eq!(p.layout(&mut s, None)[0].used.raw(), expected);
    }
}

#[test]
fn every_css_mode_respects_graphemes_and_dictionary_offsets() {
    use exact_text::grapheme;
    let s = "ก้ข 👩‍💻🇦🇧";
    let egc = grapheme::boundaries(s);
    let words: Vec<_> = s.char_indices().map(|p| p.0).collect();
    for line_break in [
        LineBreak::Auto,
        LineBreak::Loose,
        LineBreak::Normal,
        LineBreak::Strict,
        LineBreak::Anywhere,
    ] {
        for word_break in [
            WordBreak::Normal,
            WordBreak::BreakAll,
            WordBreak::KeepAll,
            WordBreak::BreakWord,
        ] {
            let b = tailored(
                s,
                CssLineBreakConfig {
                    line_break,
                    word_break,
                    overflow_wrap: OverflowWrap::Anywhere,
                    ..Default::default()
                },
                &words,
            );
            assert!(b.iter().all(|b| egc.contains(&b.byte)));
        }
    }
    let small = "あぁ";
    let breaks = |mode| {
        tailored(
            small,
            CssLineBreakConfig {
                line_break: mode,
                ..Default::default()
            },
            &[],
        )
        .len()
    };
    assert_eq!(breaks(LineBreak::Loose), 2);
    assert_eq!(breaks(LineBreak::Strict), 1);
    assert_eq!(breaks(LineBreak::Normal), 1);
}
#[test]
fn script_extensions_brackets_and_metric_identity() {
    use exact_text_tables::Script as UcdScript;
    let s = "a(あー)z";
    let p = prepare(s, TextStyle::default(), 100.);
    let script = |c| {
        p.runs
            .iter()
            .find(|r| r.run.bytes.contains(&s.find(c).unwrap()))
            .unwrap()
            .run
            .script
    };
    assert_eq!(script('ー'), UcdScript::Hiragana);
    assert_eq!(script(')'), UcdScript::Latin);
    let p = prepare("a .", TextStyle::default(), 100.);
    assert_eq!(p.itemization.committed_through, 1);
    let mut items = Items::plain("f");
    items.push_text("i", 1, 1);
    let styles = [
        TextStyle::default(),
        TextStyle {
            lang: Lang(2),
            ..Default::default()
        },
    ];
    let mut host = Contextual::default();
    let p = Prepared::new(&items, &styles, Settings::default(), &mut host);
    assert_eq!(p.runs.len(), 2);
}
#[test]
fn atomic_baseline_half_leading_and_tall_exclusion_band() {
    let mut items = Items::plain("a");
    items.push(
        ItemKind::AtomicInline {
            node: NodeKey::default(),
            width: px(2.),
            height: px(5.),
            baseline: px(3.),
            vertical_align: VerticalAlign::Baseline,
        },
        1..4,
        0,
    );
    let mut s = DeterministicShaper { em: 1. };
    let style = TextStyle {
        line_height: Some(px(2.)),
        ..Default::default()
    };
    let p = Prepared::new(
        &items,
        &[style],
        Settings {
            width: px(8.),
            ..Default::default()
        },
        &mut s,
    );
    let l = p.layout(
        &mut s,
        Some(&|top, bottom| {
            if top == LayoutUnit::ZERO && bottom > px(2.) {
                vec![(px(2.), px(8.))]
            } else {
                vec![(LayoutUnit::ZERO, px(8.))]
            }
        }),
    );
    assert_eq!(l[0].height, px(5.));
    assert_eq!(l[0].baseline, px(3.));
    assert_eq!(l[0].origin, px(2.));
    assert_eq!(l[0].atomics[0].inline, px(3.));
    assert_eq!(l[0].atomics[0].source, 1..4);
}
#[test]
fn checkpoints_resume_weak_types_and_lookahead() {
    use exact_text::{bidi, linebreak};
    use exact_text_tables::BidiClass;
    let s = "ا12";
    let p = bidi::resolve(s, Some(0));
    let cp = &p.checkpoints[0];
    assert_eq!(cp.strong, BidiClass::AL);
    let rest = bidi::resume(&s[cp.byte..], cp);
    assert_eq!(rest.classes, p.classes[1..]);
    assert_eq!(rest.levels, p.levels[1..]);
    let p = bidi::resolve("(ا", Some(0));
    assert!(p.checkpoints.is_empty());
    assert!(bidi::resolve("ا", None).checkpoints.is_empty());
    let s = "a (12.3)  🇦🇧🇨🇩 ก";
    let all = linebreak::opportunities(s, Default::default());
    for (i, cp) in all.iter().enumerate().take(all.len() - 1) {
        let resumed = linebreak::opportunities(&s[cp.byte..], cp.state);
        assert_eq!(resumed.len(), all.len() - i);
        for (actual, old) in resumed.iter().zip(&all[i..]) {
            assert_eq!(actual.byte + cp.byte, old.byte);
            assert_eq!(actual.after_lookahead, old.after_lookahead)
        }
    }
    let mut items = Items::default();
    items.push_bidi_edge(UnicodeBidi::BidiOverride, Direction::Rtl, true, 0, 0);
    items.push_text("ab", 0, 0);
    items.push_bidi_edge(UnicodeBidi::BidiOverride, Direction::Rtl, false, 2, 0);
    let mut host = DeterministicShaper { em: 1. };
    let p = Prepared::new(
        &items,
        &[TextStyle::default()],
        Settings::default(),
        &mut host,
    );
    assert_eq!(
        p.layout(&mut host, None)[0]
            .glyphs
            .iter()
            .map(|g| g.source.start)
            .collect::<Vec<_>>(),
        [1, 0]
    );
}

#[test]
fn direct_preparation_refuses_a_cluster_at_paragraph_end() {
    let mut host = support::Contextual {
        invalid_cluster: true,
        ..Default::default()
    };
    let p = Prepared::new(
        &Items::plain("a"),
        &[TextStyle::default()],
        Settings::default(),
        &mut host,
    );
    assert_eq!(host.calls, 1);
    assert_eq!(p.shape_failure, Some(ShapeFailure::InvalidReply));
    assert!(p.runs[0].shaped.glyphs.is_empty());
}
