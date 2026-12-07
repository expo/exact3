//! S0 Apple shaping, TextKit 2 agreement, font-table, and isolated-vs-sliced
//! glyph audit (LLP 1186.003 S0).
//! Run in release:
//! `cargo test --release -p exact-text-coretext --test audit_s0 -- --ignored --nocapture`
#![cfg(target_os = "macos")]
use exact_layout::*;
use exact_text::{items::Items, lines::Settings, whitespace};
use exact_text_coretext::{ffi::Utf16, CoreTextShaper, CoreTextTypesetter};
use exact_text_typeset::{lines, rest, EngineTypesetter, ParagraphLines, Typesetter};
use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc, time::Instant};

#[path = "support/textkit.rs"]
mod textkit;

const CAPTURES: &str = include_str!("../../../textflow/tests/corpus/breaks.txt");
const WRITTEN: &str = include_str!("corpus/paragraphs.tsv");

#[derive(Clone)]
struct Case {
    _id: String,
    script: &'static str,
    lang: &'static str,
    direction: Direction,
    white_space: WhiteSpace,
    face: &'static str,
    text: String,
}

fn corpus_scripts() -> Vec<(Items, Direction, &'static str, &'static str, &'static str)> {
    let mut out = vec![];
    let (mut script, mut lang, mut face) = ("mixed", "", "");
    let mut direction = Direction::Ltr;
    for line in CAPTURES.lines() {
        if let Some(header) = line.strip_prefix("@ ") {
            let mut fields = header.split(' ');
            let _section = fields.next().unwrap();
            let code = fields.next().unwrap();
            direction = if fields.next() == Some("rtl") {
                Direction::Rtl
            } else {
                Direction::Ltr
            };
            (script, lang, face) = match code {
                "en" => ("Latin", "en", "Georgia"),
                "ja" => ("Japanese", "ja", "HiraMinProN-W3"),
                "ko" => ("Hangul", "ko", "AppleSDGothicNeo-Regular"),
                "zh" => ("Chinese", "zh-Hans", "STSongti-SC-Regular"),
                "th" => ("Thai", "th", "Thonburi"),
                "my" => ("Myanmar", "my", "MyanmarMN"),
                "km" => ("Khmer", "km", "KhmerSangamMN"),
                "ar" => ("Arabic", "ar", "GeezaPro"),
                "hi" => ("Devanagari", "hi", "KohinoorDevanagari-Regular"),
                "he" => ("Hebrew", "he", "TimesNewRomanPSMT"),
                "ur" => ("Urdu", "ur", "NotoNastaliqUrdu"),
                _ => ("mixed", "", "HelveticaNeue"),
            };
        } else if !(line.is_empty() || line.starts_with('#') || line.starts_with('=')) {
            out.push((Items::plain(line), direction, script, lang, face));
        }
    }
    out
}

fn judge_cases() -> Vec<Case> {
    let mut out = vec![];
    let (mut section, mut lang, mut script, mut face) = ("", "", "", "");
    let mut direction = Direction::Ltr;
    let mut index = 0;
    for line in CAPTURES.lines() {
        if line.is_empty() || line.starts_with('#') || line.starts_with('=') {
            continue;
        }
        if let Some(header) = line.strip_prefix("@ ") {
            let mut fields = header.split(' ');
            section = fields.next().unwrap();
            let code = fields.next().unwrap();
            direction = if fields.next() == Some("rtl") {
                Direction::Rtl
            } else {
                Direction::Ltr
            };
            (script, lang, face) = match code {
                "en" => ("Latin", "en", "Georgia"),
                "ja" => ("Japanese", "ja", "HiraMinProN-W3"),
                "ko" => ("Hangul", "ko", "AppleSDGothicNeo-Regular"),
                "zh" => ("Chinese", "zh-Hans", "STSongti-SC-Regular"),
                "th" => ("Thai", "th", "Thonburi"),
                "my" => ("Myanmar", "my", "MyanmarMN"),
                "km" => ("Khmer", "km", "KhmerSangamMN"),
                "ar" => ("Arabic", "ar", "GeezaPro"),
                "hi" => ("Devanagari", "hi", "KohinoorDevanagari-Regular"),
                "he" => ("Hebrew", "he", "TimesNewRomanPSMT"),
                "ur" => ("Urdu", "ur", "NotoNastaliqUrdu"),
                _ => ("mixed", "", "HelveticaNeue"),
            };
            index = 0;
            continue;
        }
        index += 1;
        out.push(Case {
            _id: format!("{section}#{index}"),
            script,
            lang,
            direction,
            white_space: WhiteSpace::Normal,
            face: "",
            text: line.to_string(),
        });
        out.push(Case {
            _id: format!("{section}#{index}:named"),
            script,
            lang,
            direction,
            white_space: WhiteSpace::Normal,
            face,
            text: line.to_string(),
        });
    }
    for line in WRITTEN
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
    {
        let fields: Vec<&'static str> = line.split('\t').collect();
        out.push(Case {
            _id: fields[0].to_string(),
            script: fields[1],
            lang: fields[2],
            direction: if fields[3] == "rtl" {
                Direction::Rtl
            } else {
                Direction::Ltr
            },
            white_space: match fields[4] {
                "pre-line" => WhiteSpace::PreLine,
                "pre-wrap" => WhiteSpace::PreWrap,
                _ => WhiteSpace::Normal,
            },
            face: fields[5],
            text: fields[6].replace("\\n", "\n"),
        });
    }
    out
}

#[derive(Default, Clone, Copy)]
struct SplitTimings {
    fallback_ns: u128,
    fallback_calls: usize,
    prepare_shape_ns: u128,
    prepare_shape_calls: usize,
    line_shape_ns: u128,
    line_shape_calls: usize,
    word_ns: u128,
    word_calls: usize,
    metrics_ns: u128,
    metrics_calls: usize,
    in_prepare: bool,
}

struct SplitShaper {
    inner: CoreTextShaper,
    timings: Rc<RefCell<SplitTimings>>,
}

impl Shaper for SplitShaper {
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        let t0 = Instant::now();
        let run = self.inner.shape(request);
        let dt = t0.elapsed().as_nanos();
        let mut t = self.timings.borrow_mut();
        if t.in_prepare {
            t.prepare_shape_ns += dt;
            t.prepare_shape_calls += 1;
        } else {
            t.line_shape_ns += dt;
            t.line_shape_calls += 1;
        }
        run
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        let t0 = Instant::now();
        let m = self.inner.metrics(font);
        let mut t = self.timings.borrow_mut();
        t.metrics_ns += t0.elapsed().as_nanos();
        t.metrics_calls += 1;
        m
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        let t0 = Instant::now();
        let f = self.inner.fallback(text, style, lang);
        let mut t = self.timings.borrow_mut();
        t.fallback_ns += t0.elapsed().as_nanos();
        t.fallback_calls += 1;
        f
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        let t0 = Instant::now();
        let w = self.inner.word_boundaries(text, lang);
        let mut t = self.timings.borrow_mut();
        t.word_ns += t0.elapsed().as_nanos();
        t.word_calls += 1;
        w
    }
    fn capabilities(&self) -> ShaperCapabilities {
        self.inner.capabilities()
    }
}

fn make_settings(width: f64, direction: Direction) -> Settings {
    Settings {
        width: LayoutUnit::from_f64(width, Rounding::Trunc).unwrap(),
        direction,
        ..Default::default()
    }
}

#[test]
#[ignore = "S0 audit measurement: run in release"]
fn s0_split_shaper_timers_by_script() {
    let corpus = corpus_scripts();
    assert_eq!(corpus.len(), 271);
    const FIRST: f64 = 320.;
    const SWEEP: [f64; 8] = [304., 288., 272., 256., 240., 224., 208., 192.];
    let styles = [TextStyle {
        font: FontStyle {
            size: 17.,
            ..Default::default()
        },
        ..Default::default()
    }];

    // Warm system font caches once.
    {
        let timings = Rc::new(RefCell::new(SplitTimings::default()));
        let mut ts = EngineTypesetter::new(SplitShaper {
            inner: CoreTextShaper::default(),
            timings,
        });
        for (items, dir, ..) in &corpus {
            let mut p = ts
                .paragraph(items, &styles, &make_settings(FIRST, *dir))
                .unwrap();
            let _ = rest(p.as_mut(), None).unwrap();
        }
    }

    let timings = Rc::new(RefCell::new(SplitTimings::default()));
    let mut ts = EngineTypesetter::new(SplitShaper {
        inner: CoreTextShaper::default(),
        timings: timings.clone(),
    });
    let mut by_script: BTreeMap<&'static str, (usize, u128, u128, SplitTimings)> = BTreeMap::new();
    let mut kept: Vec<(Box<dyn ParagraphLines>, Direction, &'static str)> =
        Vec::with_capacity(corpus.len());

    // Pass 1: prepare + first layout per paragraph.
    for (items, dir, script, ..) in &corpus {
        *timings.borrow_mut() = SplitTimings {
            in_prepare: true,
            ..Default::default()
        };
        let t0 = Instant::now();
        let mut p = ts
            .paragraph(items, &styles, &make_settings(FIRST, *dir))
            .unwrap();
        timings.borrow_mut().in_prepare = false;
        let _ = rest(p.as_mut(), None).unwrap();
        let first_ns = t0.elapsed().as_nanos();
        let snap = *timings.borrow();
        let entry = by_script.entry(script).or_default();
        entry.0 += 1;
        entry.1 += first_ns;
        entry.3.fallback_ns += snap.fallback_ns;
        entry.3.fallback_calls += snap.fallback_calls;
        entry.3.prepare_shape_ns += snap.prepare_shape_ns;
        entry.3.prepare_shape_calls += snap.prepare_shape_calls;
        entry.3.line_shape_ns += snap.line_shape_ns;
        entry.3.line_shape_calls += snap.line_shape_calls;
        entry.3.word_ns += snap.word_ns;
        entry.3.word_calls += snap.word_calls;
        entry.3.metrics_ns += snap.metrics_ns;
        entry.3.metrics_calls += snap.metrics_calls;
        kept.push((p, *dir, script));
    }

    // Pass 2: 8-width resize sweep.
    for width in SWEEP {
        for (p, dir, script) in &mut kept {
            *timings.borrow_mut() = SplitTimings {
                in_prepare: false,
                ..Default::default()
            };
            let t0 = Instant::now();
            p.rewind(&make_settings(width, *dir));
            let _ = rest(p.as_mut(), None).unwrap();
            let sweep_ns = t0.elapsed().as_nanos();
            let snap = *timings.borrow();
            let entry = by_script.entry(script).or_default();
            entry.2 += sweep_ns;
            entry.3.line_shape_ns += snap.line_shape_ns;
            entry.3.line_shape_calls += snap.line_shape_calls;
            entry.3.metrics_ns += snap.metrics_ns;
            entry.3.metrics_calls += snap.metrics_calls;
        }
    }

    println!("\n=== S0(a) Split shaper timers by script (271 paras, 8-width resize sweep) ===");
    println!(
        "{:<12} {:>4} {:>9} {:>9} {:>9} {:>9} {:>9} {:>8} {:>9}",
        "script", "n", "first_us", "resz_us", "fall_us", "psh_us", "lsh_us", "word_us", "eng_us"
    );
    let (mut tot_n, mut tot_first, mut tot_sweep) = (0usize, 0u128, 0u128);
    let mut tot = SplitTimings::default();
    for (script, (n, first_ns, sweep_ns, s)) in &by_script {
        tot_n += n;
        tot_first += first_ns;
        tot_sweep += sweep_ns;
        tot.fallback_ns += s.fallback_ns;
        tot.fallback_calls += s.fallback_calls;
        tot.prepare_shape_ns += s.prepare_shape_ns;
        tot.prepare_shape_calls += s.prepare_shape_calls;
        tot.line_shape_ns += s.line_shape_ns;
        tot.line_shape_calls += s.line_shape_calls;
        tot.word_ns += s.word_ns;
        tot.word_calls += s.word_calls;
        tot.metrics_ns += s.metrics_ns;
        tot.metrics_calls += s.metrics_calls;
        let shaper_ns =
            s.fallback_ns + s.prepare_shape_ns + s.line_shape_ns + s.word_ns + s.metrics_ns;
        let eng_ns = (first_ns + sweep_ns).saturating_sub(shaper_ns);
        let d = *n as f64 * 1000.;
        println!(
            "{:<12} {:>4} {:>9.1} {:>9.1} {:>9.1} {:>9.1} {:>9.1} {:>8.1} {:>9.1}",
            script,
            n,
            *first_ns as f64 / d,
            *sweep_ns as f64 / (d * SWEEP.len() as f64),
            s.fallback_ns as f64 / d,
            s.prepare_shape_ns as f64 / d,
            s.line_shape_ns as f64 / d,
            s.word_ns as f64 / d,
            eng_ns as f64 / d,
        );
    }
    let shaper_total =
        tot.fallback_ns + tot.prepare_shape_ns + tot.line_shape_ns + tot.word_ns + tot.metrics_ns;
    let total = tot_first + tot_sweep;
    let eng_total = total.saturating_sub(shaper_total);
    let d = tot_n as f64 * 1000.;
    println!(
        "{:<12} {:>4} {:>9.1} {:>9.1} {:>9.1} {:>9.1} {:>9.1} {:>8.1} {:>9.1}",
        "ALL",
        tot_n,
        tot_first as f64 / d,
        tot_sweep as f64 / (d * SWEEP.len() as f64),
        tot.fallback_ns as f64 / d,
        tot.prepare_shape_ns as f64 / d,
        tot.line_shape_ns as f64 / d,
        tot.word_ns as f64 / d,
        eng_total as f64 / d,
    );
    println!(
        "Totals: fallback={} calls ({:.1}%), prepare_shape={} calls ({:.1}%), line_shape={} calls ({:.1}%), word={} calls ({:.1}%), metrics={} calls ({:.1}%), engine_non_shaper={:.1}%",
        tot.fallback_calls,
        100. * tot.fallback_ns as f64 / total as f64,
        tot.prepare_shape_calls,
        100. * tot.prepare_shape_ns as f64 / total as f64,
        tot.line_shape_calls,
        100. * tot.line_shape_ns as f64 / total as f64,
        tot.word_calls,
        100. * tot.word_ns as f64 / total as f64,
        tot.metrics_calls,
        100. * tot.metrics_ns as f64 / total as f64,
        100. * eng_total as f64 / total as f64,
    );
}

#[test]
#[ignore = "S0 audit measurement: run in release"]
fn s0_font_tables_and_isolated_vs_sliced_glyph_diff() {
    let mut shaper = CoreTextShaper::default();
    let faces = [
        ("", "System (SF Pro)"),
        ("HelveticaNeue", "HelveticaNeue"),
        ("Georgia", "Georgia"),
        ("TimesNewRomanPSMT", "TimesNewRomanPSMT"),
        ("PingFangSC-Regular", "PingFangSC-Regular"),
        ("HiraMinProN-W3", "HiraMinProN-W3"),
        ("AppleSDGothicNeo-Regular", "AppleSDGothicNeo-Regular"),
        ("GeezaPro", "GeezaPro"),
        ("KohinoorDevanagari-Regular", "KohinoorDevanagari-Regular"),
        ("Thonburi", "Thonburi"),
    ];
    let inspect_tags: [[u8; 4]; 8] = [
        *b"kern", *b"GPOS", *b"GSUB", *b"kerx", *b"morx", *b"mort", *b"trak", *b"feat",
    ];
    println!("\n=== S0(c) Apple font table inventory ===");
    for (ps, label) in faces {
        let id = if ps.is_empty() {
            FontId(0).at_size(17.)
        } else if let Some(id) = shaper.fonts.named(ps) {
            id.at_size(17.)
        } else {
            println!("  {label:<28}: NOT INSTALLED");
            continue;
        };
        let font = shaper.fonts.font(id);
        let actual_ps = font.postscript_name();
        let all_tags = font.table_tags();
        let mut present = Vec::new();
        for tag in inspect_tags {
            if font.has_table(tag) {
                let sz = font.table(tag).map(|d| d.bytes().len()).unwrap_or(0);
                present.push(format!("{}({} B)", std::str::from_utf8(&tag).unwrap(), sz));
            }
        }
        println!(
            "  {label:<28} [{actual_ps}] ({} tables): {}",
            all_tags.len(),
            present.join(", ")
        );
    }

    println!("\n=== S0(d) Isolated vs. whole-paragraph slice glyph diff audit ===");
    let corpus = corpus_scripts();
    let mut stats: BTreeMap<String, (usize, usize, usize, usize, Vec<String>)> = BTreeMap::new();
    // Test every corpus paragraph in System font AND in its named face.
    for (items, dir, script, lang_tag, named_face) in &corpus {
        let text = items.text();
        let lang = if lang_tag.is_empty() {
            Lang(0)
        } else {
            shaper.fonts.lang(lang_tag)
        };
        for &face_name in &["", *named_face] {
            let base_id = if face_name.is_empty() {
                FontId(0)
            } else if let Some(id) = shaper.fonts.named(face_name) {
                id
            } else {
                continue;
            };
            let style = FontStyle {
                font: base_id,
                size: 17.,
                ..Default::default()
            };
            let runs = shaper.fallback(text, &style, lang);
            let level = BidiLevel(if *dir == Direction::Rtl { 1 } else { 0 });
            for (run_range, font_id) in runs {
                let run_text = &text[run_range.clone()];
                // Whole-run shape (what Prepared caches).
                let full = shaper.shape(&ShapeRequest {
                    paragraph: text,
                    shared: None,
                    context: run_range.clone(),
                    target: run_range.clone(),
                    font: font_id,
                    lang,
                    level,
                    script: Script::default(),
                    features: FeatureSetId::default(),
                });
                let ps_name = shaper.fonts.font(full.font).postscript_name();
                let key = format!("{script}:{ps_name}");
                // Collect soft-break candidates inside this run: spaces (U+0020) and CJK ideographs.
                let mut cuts = vec![run_range.start];
                for (rel, ch) in run_text.char_indices() {
                    let abs = run_range.start + rel;
                    if ch == ' ' {
                        cuts.push(abs);
                        cuts.push(abs + 1);
                    } else if matches!(ch as u32, 0x4E00..=0x9FFF | 0x3040..=0x30FF) {
                        cuts.push(abs);
                    }
                }
                cuts.push(run_range.end);
                cuts.sort_unstable();
                cuts.dedup();
                if cuts.len() < 3 {
                    continue;
                }
                // Check up to 12 interior line-slice windows per run.
                let step = (cuts.len() / 6).max(1);
                for start_idx in (0..cuts.len() - 1).step_by(step) {
                    let end_idx = (start_idx + 2).min(cuts.len() - 1);
                    let slice = cuts[start_idx]..cuts[end_idx];
                    if slice.is_empty() || slice == run_range {
                        continue;
                    }
                    let isolated = shaper.shape(&ShapeRequest {
                        paragraph: text,
                        shared: None,
                        context: slice.clone(),
                        target: slice.clone(),
                        font: font_id,
                        lang,
                        level,
                        script: Script::default(),
                        features: FeatureSetId::default(),
                    });
                    let in_context = shaper.shape(&ShapeRequest {
                        paragraph: text,
                        shared: None,
                        context: run_range.clone(),
                        target: slice.clone(),
                        font: font_id,
                        lang,
                        level,
                        script: Script::default(),
                        features: FeatureSetId::default(),
                    });
                    let sliced: Vec<Glyph> = full
                        .glyphs
                        .iter()
                        .copied()
                        .filter(|g| {
                            (g.cluster as usize) >= slice.start && (g.cluster as usize) < slice.end
                        })
                        .collect();

                    let same = |a: &[Glyph], b: &[Glyph]| -> Option<String> {
                        if a.len() != b.len() {
                            return Some(format!("len {} vs {}", a.len(), b.len()));
                        }
                        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                            if x.id != y.id {
                                return Some(format!("glyph[{i}] id {} vs {}", x.id, y.id));
                            }
                            if x.cluster != y.cluster {
                                return Some(format!(
                                    "glyph[{i}] cluster {} vs {}",
                                    x.cluster, y.cluster
                                ));
                            }
                            if (x.advance - y.advance).abs() > 1e-3 {
                                return Some(format!(
                                    "glyph[{i}] adv {:.4} vs {:.4}",
                                    x.advance, y.advance
                                ));
                            }
                            if (x.x_offset - y.x_offset).abs() > 1e-3
                                || (x.y_offset - y.y_offset).abs() > 1e-3
                            {
                                return Some(format!(
                                    "glyph[{i}] off ({:.3},{:.3}) vs ({:.3},{:.3})",
                                    x.x_offset, x.y_offset, y.x_offset, y.y_offset
                                ));
                            }
                        }
                        None
                    };

                    // Also check left-sidebearing overhang of first glyph in slice.
                    let first_lsb_neg = sliced.first().is_some_and(|g| {
                        let font = shaper.fonts.font(full.font);
                        let rects = font.bounding_rects(&[g.id as u16]);
                        rects.first().is_some_and(|r| r.origin.x < -1e-3)
                    });

                    let entry = stats.entry(key.clone()).or_default();
                    entry.0 += 1;
                    if let Some(reason) = same(&sliced, &isolated.glyphs) {
                        entry.1 += 1;
                        if entry.4.len() < 3 {
                            entry.4.push(format!(
                                "iso({reason}, lsb_neg={first_lsb_neg}) on {:?}",
                                &text[slice.clone()]
                            ));
                        }
                    }
                    if let Some(reason) = same(&sliced, &in_context.glyphs) {
                        entry.2 += 1;
                        if entry.4.len() < 3 {
                            entry.4.push(format!(
                                "ctx({reason}, lsb_neg={first_lsb_neg}) on {:?}",
                                &text[slice.clone()]
                            ));
                        }
                    }
                    if first_lsb_neg {
                        entry.3 += 1;
                    }
                }
            }
        }
    }
    println!(
        "{:<42} {:>6} {:>9} {:>9} {:>8}",
        "script:face", "slices", "iso_diff", "ctx_diff", "neg_lsb"
    );
    for (key, (total, iso_diff, ctx_diff, neg_lsb, samples)) in &stats {
        println!(
            "{:<42} {:>6} {:>9} {:>9} {:>8}",
            key, total, iso_diff, ctx_diff, neg_lsb
        );
        for s in samples {
            println!("    sample: {s}");
        }
    }
}

#[test]
#[ignore = "S0 audit measurement: run in release"]
fn s0_engine_vs_textkit2_line_agreement() {
    let cases = judge_cases();
    let mut ct = CoreTextTypesetter::default();
    let mut engine = EngineTypesetter::new(CoreTextShaper::default());
    const WIDTHS: [f64; 5] = [140., 220., 300., 400., 520.];
    let mut by_script: BTreeMap<&'static str, (usize, usize, usize)> = BTreeMap::new();
    let (mut total_checks, mut exact_ends, mut exact_count) = (0usize, 0usize, 0usize);

    for case in &cases {
        let ct_font = if case.face.is_empty() {
            FontId(0)
        } else if let Some(id) = ct.fonts().named(case.face) {
            id
        } else {
            continue;
        };
        let eng_font = if case.face.is_empty() {
            FontId(0)
        } else if let Some(id) = engine.0.borrow_mut().fonts.named(case.face) {
            id
        } else {
            continue;
        };
        let ct_lang = if case.lang.is_empty() {
            Lang(0)
        } else {
            ct.fonts().lang(case.lang)
        };
        let eng_lang = if case.lang.is_empty() {
            Lang(0)
        } else {
            engine.0.borrow_mut().fonts.lang(case.lang)
        };
        let items = Items::plain(&case.text);
        let ct_styles = [TextStyle {
            font: FontStyle {
                font: ct_font,
                size: 17.,
                ..Default::default()
            },
            lang: ct_lang,
            white_space: case.white_space,
            ..Default::default()
        }];
        let eng_styles = [TextStyle {
            font: FontStyle {
                font: eng_font,
                size: 17.,
                ..Default::default()
            },
            lang: eng_lang,
            white_space: case.white_space,
            ..Default::default()
        }];
        let base_settings = Settings {
            direction: case.direction,
            ..Default::default()
        };
        let attr = ct
            .attributed_string(&items, &ct_styles, &base_settings)
            .unwrap();
        let flow = whitespace::phase_one(&items, &ct_styles);
        let utf16 = Utf16::new(&flow.text);
        let laid = textkit::Laid::new(&attr);

        for width in WIDTHS {
            let s = make_settings(width, case.direction);
            let eng_lines = lines(&mut engine, &items, &eng_styles, &s, None).unwrap();
            let (tk_lines, _) = laid.lines(width);
            let eng_ends: Vec<usize> = eng_lines
                .iter()
                .map(|l| utf16.unit(l.bytes.end) as usize)
                .collect();
            let tk_ends: Vec<usize> = tk_lines.iter().map(|l| l.range.end).collect();
            total_checks += 1;
            let entry = by_script.entry(case.script).or_default();
            entry.0 += 1;
            if eng_ends == tk_ends {
                exact_ends += 1;
                entry.1 += 1;
            }
            if eng_lines.len() == tk_lines.len() {
                exact_count += 1;
                entry.2 += 1;
            }
        }
    }

    println!(
        "\n=== S0(b) Direct exact-text (CoreTextShaper) vs TextKit 2 ({} cases x {} widths = {} checks) ===",
        cases.len(),
        WIDTHS.len(),
        total_checks
    );
    println!(
        "{:<14} {:>7} {:>10} {:>10}",
        "script", "checks", "ends_eq%", "count_eq%"
    );
    for (script, (n, ends, cnt)) in &by_script {
        println!(
            "{:<14} {:>7} {:>9.2}% {:>9.2}%",
            script,
            n,
            100. * *ends as f64 / (*n).max(1) as f64,
            100. * *cnt as f64 / (*n).max(1) as f64
        );
    }
    println!(
        "{:<14} {:>7} {:>9.2}% {:>9.2}%",
        "ALL",
        total_checks,
        100. * exact_ends as f64 / total_checks.max(1) as f64,
        100. * exact_count as f64 / total_checks.max(1) as f64
    );
}
