//! W1 differential parity, seeded refusal, zero-double-shaping, and exact
//! shrink-wrap (`tight_width_exact`) tests for `LLP 1186.004` S2 (D2 & D4).
use exact_layout::*;
use exact_text::{
    items::{ItemKind, Items},
    lines::{BreakFilter, LineOffer, Prepared, Settings, TightWidthNeedsShaper, WalkOutcome},
};

const CAPTURES: &str = include_str!("../../../textflow/tests/corpus/breaks.txt");

fn px(v: f64) -> LayoutUnit {
    LayoutUnit::from_f64(v, Rounding::Trunc).unwrap()
}

fn corpus_paragraphs() -> Vec<(Items, Direction)> {
    let mut out = vec![];
    let mut direction = Direction::Ltr;
    for line in CAPTURES.lines() {
        if let Some(header) = line.strip_prefix("@ ") {
            direction = if header.split(' ').nth(2) == Some("rtl") {
                Direction::Rtl
            } else {
                Direction::Ltr
            };
        } else if !(line.is_empty() || line.starts_with('#') || line.starts_with('=')) {
            out.push((Items::plain(line), direction));
        }
    }
    out
}

struct CountingShaper<S> {
    inner: S,
    caps: ShaperCapabilities,
    shape_calls: usize,
}

impl<S: Shaper> CountingShaper<S> {
    fn new(inner: S) -> Self {
        let caps = inner.capabilities();
        Self {
            inner,
            caps,
            shape_calls: 0,
        }
    }
}

impl<S: Shaper> Shaper for CountingShaper<S> {
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        self.shape_calls += 1;
        self.inner.shape(request)
    }

    fn metrics(&mut self, font: FontId) -> FontMetrics {
        self.inner.metrics(font)
    }

    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(core::ops::Range<usize>, FontInstance)> {
        self.inner.fallback(text, style, lang)
    }

    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.inner.word_boundaries(text, lang)
    }

    fn capabilities(&self) -> ShaperCapabilities {
        self.caps
    }
}

/// Contextual shaper whose isolated slices widen slightly when a line ends in a
/// non-space character, triggering `Attempt::Last` overflow and `Attempt::Probe`
/// binary search inside `LineJob::render`.
struct EdgeWideningShaper {
    em: f32,
    calls: usize,
    probed_targets: Vec<core::ops::Range<usize>>,
}

impl Shaper for EdgeWideningShaper {
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        self.calls += 1;
        self.probed_targets.push(request.target.clone());
        let is_slice = request.target.start > 0 || request.target.end < request.paragraph.len();
        let mut glyphs = Vec::new();
        let chars: Vec<(usize, char)> = request.paragraph[request.target.clone()]
            .char_indices()
            .map(|(i, c)| (request.target.start + i, c))
            .collect();
        for (idx, &(byte, ch)) in chars.iter().enumerate() {
            let mut adv = self.em;
            if is_slice && idx + 1 == chars.len() && ch != ' ' {
                adv += self.em * 1.5;
            }
            glyphs.push(Glyph {
                id: ch as u32,
                advance: adv,
                x_offset: 0.0,
                y_offset: 0.0,
                cluster: byte as u32,
            });
        }
        ShapedRun {
            font: request.font,
            glyphs: glyphs.into_boxed_slice(),
            unsafe_to_break: None,
            unsafe_to_concat: None,
        }
    }

    fn metrics(&mut self, font: FontId) -> FontMetrics {
        DeterministicShaper { em: self.em }.metrics(font)
    }

    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(core::ops::Range<usize>, FontInstance)> {
        DeterministicShaper { em: self.em }.fallback(text, style, lang)
    }

    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        DeterministicShaper { em: self.em }.word_boundaries(text, lang)
    }

    fn capabilities(&self) -> ShaperCapabilities {
        ShaperCapabilities {
            unsafe_to_break: false,
            unsafe_to_concat: false,
            range_in_context: false,
        }
    }
}

fn assert_walk_matches_layout(
    prepared: &Prepared,
    offer: LineOffer,
    shaper: &mut dyn Shaper,
    label: &str,
) {
    let view = Prepared::from_core(
        prepared.core.clone(),
        Settings {
            width: offer.width,
            indent: offer.indent,
            ..prepared.settings.clone()
        },
        offer.filter,
    );
    let expected = view.layout(shaper, None);
    let mut walked = Vec::new();
    let outcome = prepared
        .core
        .walk_line_ranges(offer, Some(shaper), |range| walked.push(range));
    let WalkOutcome::Exact(metrics) = outcome else {
        panic!("{label}: walk with shaper must return Exact");
    };
    assert_eq!(
        walked.len(),
        expected.len(),
        "{label}: line count mismatch at width {:?}",
        offer.width
    );
    assert_eq!(metrics.line_count, expected.len(), "{label}: metrics count");
    let mut total_h = LayoutUnit::ZERO;
    let mut max_w = LayoutUnit::ZERO;
    for (i, (got, want)) in walked.iter().zip(&expected).enumerate() {
        assert_eq!(
            got.bytes,
            (want.bytes.start, want.bytes.end),
            "{label} line {i}: bytes"
        );
        assert_eq!(
            got.source,
            (want.source.start, want.source.end),
            "{label} line {i}: source"
        );
        assert_eq!(got.used, want.used, "{label} line {i}: used");
        assert_eq!(got.height, want.height, "{label} line {i}: height");
        assert_eq!(got.baseline, want.baseline, "{label} line {i}: baseline");
        assert_eq!(got.forced, want.forced, "{label} line {i}: forced");
        total_h = total_h.add(want.height);
        max_w = max_w.max(want.used);
    }
    assert_eq!(metrics.height, total_h, "{label}: total height");
    assert_eq!(metrics.max_line_width, max_w, "{label}: max line width");
}

#[test]
fn glyphless_walker_matches_line_job_bit_for_bit_across_corpus() {
    let paragraphs = corpus_paragraphs();
    let styles = [TextStyle {
        font: FontStyle {
            size: 16.,
            ..Default::default()
        },
        ..Default::default()
    }];
    let widths = [120., 200., 320., 480., 720.];
    let mut shaper = CountingShaper::new(DeterministicShaper { em: 16. });

    let mut plain_checked = 0usize;
    for (idx, (items, direction)) in paragraphs.iter().enumerate() {
        let prepared = Prepared::new(
            items,
            &styles,
            Settings {
                width: px(320.),
                direction: *direction,
                ..Default::default()
            },
            &mut shaper,
        )
        .unwrap();
        for &w in &widths {
            let offer = LineOffer {
                width: px(w),
                indent: if idx % 7 == 0 {
                    px(18.)
                } else {
                    LayoutUnit::ZERO
                },
                filter: BreakFilter::Layout,
            };
            assert_walk_matches_layout(&prepared, offer, &mut shaper, &format!("corpus[{idx}]"));
            if prepared.core.all_breaks_prefix_exact {
                let before = shaper.shape_calls;
                let mut walked_fast = Vec::new();
                let fast = prepared
                    .core
                    .walk_line_ranges(offer, None, |r| walked_fast.push(r));
                assert!(
                    fast.is_exact(),
                    "corpus[{idx}] w={w}: all_breaks_prefix_exact paragraph must walk Exact without shaper"
                );
                let mut walked_exact = Vec::new();
                let exact = prepared
                    .core
                    .walk_line_ranges(offer, Some(&mut shaper), |r| walked_exact.push(r));
                assert_eq!(
                    shaper.shape_calls, before,
                    "corpus[{idx}] w={w}: simple-LTR cached walk must make zero shaper calls"
                );
                assert_eq!(fast, exact);
                assert_eq!(walked_fast, walked_exact);
                plain_checked += 1;
            }
        }
    }
    assert!(
        plain_checked > 100,
        "expected many plain LTR corpus checks, got {plain_checked}"
    );

    // Extra edge cases: tabs, soft hyphens, inline boxes, and forced breaks.
    let pre_style = [TextStyle {
        white_space: WhiteSpace::Pre,
        ..Default::default()
    }];
    let tabbed = Prepared::new(
        &Items::plain("alpha\tbeta\tgamma\nsecond\tline"),
        &pre_style,
        Settings {
            width: px(240.),
            tab_size: 4.,
            ..Default::default()
        },
        &mut shaper,
    )
    .unwrap();
    for w in [80., 160., 320.] {
        assert_walk_matches_layout(&tabbed, LineOffer::width(px(w)), &mut shaper, "tabs");
    }

    let hyphen = Prepared::new(
        &Items::plain("super\u{ad}cali\u{ad}fragilistic\u{ad}expiali\u{ad}docious words"),
        &styles,
        Settings::default(),
        &mut shaper,
    )
    .unwrap();
    for w in [90., 140., 220., 400.] {
        assert_walk_matches_layout(&hyphen, LineOffer::width(px(w)), &mut shaper, "soft-hyphen");
    }

    let mut boxed_items = Items::default();
    boxed_items.push_text("before ", 0, 0);
    let node = NodeKey {
        index: 1,
        generation: 0,
    };
    boxed_items.push(
        ItemKind::InlineBoxStart {
            node,
            direction: Direction::Ltr,
            continuation: false,
            padding_start: px(8.),
            border_start: px(2.),
            margin_start: px(4.),
            vertical_align: VerticalAlign::Baseline,
            paint_only: false,
        },
        7..7,
        0,
    );
    boxed_items.push_text("inside box text", 7, 0);
    boxed_items.push(
        ItemKind::InlineBoxEnd {
            node,
            padding_end: px(8.),
            border_end: px(2.),
            margin_end: px(4.),
        },
        22..22,
        0,
    );
    boxed_items.push_text(" after", 22, 0);
    let boxed = Prepared::new(&boxed_items, &styles, Settings::default(), &mut shaper).unwrap();
    for w in [120., 200., 360.] {
        assert_walk_matches_layout(&boxed, LineOffer::width(px(w)), &mut shaper, "inline-box");
    }
}

#[test]
fn shaper_free_walker_returns_estimated_on_unsafe_and_refuses_seeded_false_exact() {
    let styles = [TextStyle::default()];

    // 1. Uncertified shaper (unsafe_to_break = false): must return Estimated.
    let mut uncertified = CountingShaper {
        inner: DeterministicShaper { em: 10. },
        caps: ShaperCapabilities {
            unsafe_to_break: false,
            unsafe_to_concat: false,
            range_in_context: false,
        },
        shape_calls: 0,
    };
    let p_uncert = Prepared::new(
        &Items::plain("The quick brown fox jumps over the lazy dog"),
        &styles,
        Settings::default(),
        &mut uncertified,
    )
    .unwrap();
    assert!(!p_uncert.core.all_breaks_prefix_exact);
    let outcome = p_uncert
        .core
        .measure_block(LineOffer::width(px(120.)), None);
    assert!(
        !outcome.is_exact(),
        "uncertified multi-line wrap must be Estimated, not Exact"
    );

    // 2. Soft hyphen: must return Estimated without shaper, Exact with shaper.
    let mut det = DeterministicShaper { em: 10. };
    let p_shy = Prepared::new(
        &Items::plain("extra\u{ad}ordinary example"),
        &styles,
        Settings::default(),
        &mut det,
    )
    .unwrap();
    assert!(!p_shy.core.all_breaks_prefix_exact);
    let est = p_shy.core.measure_block(LineOffer::width(px(75.)), None);
    assert!(
        !est.is_exact(),
        "soft hyphen break must be Estimated without shaper"
    );
    let exact = p_shy
        .core
        .measure_block(LineOffer::width(px(75.)), Some(&mut det));
    assert!(exact.is_exact());
    // Seeded refusal check: a mutant that falsely claims the prefix estimate
    // equals the exact hyphenated line width diverges from authoritative layout.
    let mut est_lines = Vec::new();
    p_shy
        .core
        .walk_line_ranges(LineOffer::width(px(75.)), None, |r| est_lines.push(r));
    let mut exact_lines = Vec::new();
    p_shy
        .core
        .walk_line_ranges(LineOffer::width(px(75.)), Some(&mut det), |r| {
            exact_lines.push(r)
        });
    assert_ne!(
        est_lines[0].used, exact_lines[0].used,
        "seeded check: prefix estimate misses visible hyphen advance so reporting Exact would diverge"
    );

    // 3. Arabic joining run with cleared safety: Estimated without shaper.
    let mut p_rtl = Prepared::new(
        &Items::plain("مرحبا بالعالم هذا نص عربي طويل للالتفاف"),
        &styles,
        Settings {
            direction: Direction::Rtl,
            ..Default::default()
        },
        &mut det,
    )
    .unwrap();
    std::rc::Rc::make_mut(&mut p_rtl.core).runs[0].clear_safety();
    assert!(!p_rtl
        .core
        .measure_block(LineOffer::width(px(120.)), None)
        .is_exact());
}

#[test]
fn attempt_probe_reuses_winning_line_without_double_shaping() {
    let mut shaper = EdgeWideningShaper {
        em: 10.0,
        calls: 0,
        probed_targets: Vec::new(),
    };
    // 8 words of 2 chars + 1 space = 30px each. At width = 140px:
    // Prefix scan accepts 5 words ("aa bb cc dd ee" = 140px).
    // EdgeWideningShaper adds +15px on isolated slice -> 155px > 140px!
    // LineJob::render triggers Attempt::Probe over choices [0..5] and finds
    // winning index 3 ("aa bb cc dd" = 110 + 15 = 125 <= 140).
    // With `best_line` caching, Attempt::Best(3) must NOT re-shape index 3.
    let text = "aa bb cc dd ee ff gg hh";
    let p = Prepared::new(
        &Items::plain(text),
        &[TextStyle::default()],
        Settings {
            width: px(140.),
            ..Default::default()
        },
        &mut shaper,
    )
    .unwrap();
    shaper.calls = 0;
    shaper.probed_targets.clear();
    let mut job = p.job();
    let line = loop {
        match job.next(&p, &mut shaper, None, &mut Budget::new(u32::MAX)) {
            core::task::Poll::Ready(Some(line)) => break line,
            core::task::Poll::Ready(None) => panic!("expected first line"),
            core::task::Poll::Pending => continue,
        }
    };
    assert_eq!(line.bytes, 0..12);
    // Every probed target in this single line must be distinct (the winning
    // `Attempt::Probe` target was NOT shaped a second time at `Attempt::Best`).
    let mut sorted = shaper.probed_targets.clone();
    sorted.sort_by_key(|r| (r.start, r.end));
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        shaper.probed_targets.len(),
        "Attempt::Best must reuse winning Attempt::Probe line without re-shaping: {:?}",
        shaper.probed_targets
    );
    assert!(
        shaper.calls >= 3,
        "test must actually exercise Attempt::Probe binary search, got {} calls",
        shaper.calls
    );
}

#[test]
fn tight_width_exact_minimality_and_shaper_requirement() {
    let mut det = DeterministicShaper { em: 10. };
    let styles = [TextStyle::default()];

    // Plain LTR paragraph: shaper-free `tight_width_exact(..., None)` succeeds
    // and achieves exact minimality at both 1px and 1/64px precision.
    let p = Prepared::new(
        &Items::plain("Hello world foo bar baz qux quux"),
        &styles,
        Settings::default(),
        &mut det,
    )
    .unwrap();
    assert!(p.core.all_breaks_prefix_exact);

    for precision in [px(1.), LayoutUnit::from_raw(1)] {
        for max_w in [px(120.), px(160.), px(220.), px(400.)] {
            let base = p
                .core
                .measure_block(LineOffer::width(max_w), Some(&mut det))
                .into_inner();
            let tight = p
                .core
                .tight_width_exact(max_w, precision, None)
                .expect("plain safe LTR paragraph must solve tight width without shaper");
            assert!(tight <= max_w, "tight {tight:?} > max_w {max_w:?}");
            let at_tight = p
                .core
                .measure_block(LineOffer::width(tight), Some(&mut det))
                .into_inner();
            assert_eq!(
                at_tight.line_count, base.line_count,
                "tight width must preserve line count (max_w={max_w:?}, tight={tight:?})"
            );
            assert!(
                at_tight.max_line_width <= tight,
                "tight width must not overflow: {:?} > {:?}",
                at_tight.max_line_width,
                tight
            );
            if tight > precision {
                let narrower = tight - precision;
                let at_narrower = p
                    .core
                    .measure_block(LineOffer::width(narrower), Some(&mut det))
                    .into_inner();
                assert!(
                    at_narrower.line_count > base.line_count
                        || at_narrower.max_line_width > narrower,
                    "tight {tight:?} is not minimal to {precision:?}: narrower {narrower:?} still fits ({at_narrower:?})"
                );
            }
        }
    }

    // Unsafe / soft-hyphen paragraph: shaper-free returns Err(TightWidthNeedsShaper),
    // while passing Some(&mut det) returns exact minimal width.
    let p_shy = Prepared::new(
        &Items::plain("super\u{ad}cali\u{ad}fragilistic words here"),
        &styles,
        Settings::default(),
        &mut det,
    )
    .unwrap();
    assert_eq!(
        p_shy.core.tight_width_exact(px(140.), px(1.), None),
        Err(TightWidthNeedsShaper),
        "unsafe paragraph without shaper must fail closed with TightWidthNeedsShaper"
    );
    let tight_shy = p_shy
        .core
        .tight_width_exact(px(140.), px(1.), Some(&mut det))
        .expect("with shaper, tight_width_exact must succeed");
    let base_shy = p_shy
        .core
        .measure_block(LineOffer::width(px(140.)), Some(&mut det))
        .into_inner();
    let at_tight_shy = p_shy
        .core
        .measure_block(LineOffer::width(tight_shy), Some(&mut det))
        .into_inner();
    assert_eq!(at_tight_shy.line_count, base_shy.line_count);
    assert!(at_tight_shy.max_line_width <= tight_shy);
    let narrower = tight_shy - px(1.);
    let at_narrower = p_shy
        .core
        .measure_block(LineOffer::width(narrower), Some(&mut det))
        .into_inner();
    assert!(at_narrower.line_count > base_shy.line_count || at_narrower.max_line_width > narrower);
}

#[test]
#[ignore = "release microbenchmark comparing glyphless walking vs full LineJob layout"]
fn bench_walk_vs_layout() {
    let paragraphs = corpus_paragraphs();
    let styles = [TextStyle {
        font: FontStyle {
            size: 17.,
            ..Default::default()
        },
        ..Default::default()
    }];
    let mut shaper = DeterministicShaper::default();
    let prepared: Vec<Prepared> = paragraphs
        .iter()
        .map(|(items, dir)| {
            Prepared::new(
                items,
                &styles,
                Settings {
                    width: px(320.),
                    direction: *dir,
                    ..Default::default()
                },
                &mut shaper,
            )
            .unwrap()
        })
        .collect();
    let plain_count = prepared
        .iter()
        .filter(|p| p.core.all_breaks_prefix_exact)
        .count();
    let widths = [160., 220., 280., 340., 400., 460., 520., 600.];

    let t0 = std::time::Instant::now();
    let mut layout_lines = 0usize;
    for &w in &widths {
        for p in &prepared {
            let mut view = p.clone();
            view.settings.width = px(w);
            layout_lines += view.layout(&mut shaper, None).len();
        }
    }
    let layout_us = t0.elapsed().as_secs_f64() * 1e6 / (prepared.len() * widths.len()) as f64;

    let t1 = std::time::Instant::now();
    let mut walk_lines = 0usize;
    for &w in &widths {
        let offer = LineOffer::width(px(w));
        for p in &prepared {
            let m = p.core.measure_block(offer, Some(&mut shaper)).into_inner();
            walk_lines += m.line_count;
        }
    }
    let walk_us = t1.elapsed().as_secs_f64() * 1e6 / (prepared.len() * widths.len()) as f64;

    let t2 = std::time::Instant::now();
    let mut plain_walk_lines = 0usize;
    let mut tight_sum = 0i64;
    for p in &prepared {
        if p.core.all_breaks_prefix_exact {
            for &w in &widths {
                plain_walk_lines += p
                    .core
                    .measure_block(LineOffer::width(px(w)), None)
                    .into_inner()
                    .line_count;
            }
            tight_sum += p
                .core
                .tight_width_exact(px(320.), px(1.), None)
                .unwrap()
                .raw() as i64;
        }
    }
    let plain_us = t2.elapsed().as_secs_f64() * 1e6 / (plain_count.max(1) * widths.len()) as f64;
    assert_eq!(layout_lines, walk_lines);
    println!(
        "271 paras ({plain_count} all_breaks_prefix_exact) x 8 widths ({walk_lines} lines): \
         layout={layout_us:.2} us/para, walk_exact={walk_us:.2} us/para ({:.2}x), \
         plain_walk+tight={plain_us:.2} us/para (lines={plain_walk_lines}, tight_sum={tight_sum})",
        layout_us / walk_us
    );
}
