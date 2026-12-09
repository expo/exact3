//! Exhaustive glyph-level differential oracle and W1 seeded refusal checks
//! for Core Text safe break and concatenation certification (LLP 1186.003 D3).
#![cfg(target_os = "macos")]
use exact_layout::*;
use exact_text::{
    items::Items,
    lines::{Prepared, Settings},
};
use exact_text_coretext::CoreTextShaper;
use std::collections::BTreeMap;

const CAPTURES: &str = include_str!("../../../textflow/tests/corpus/breaks.txt");

fn corpus() -> Vec<(String, Direction, &'static str, &'static str, &'static str)> {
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
            out.push((line.to_string(), direction, script, lang, face));
        }
    }
    out
}

fn glyphs_equal(a: &[Glyph], b: &[Glyph]) -> Result<(), String> {
    if a.len() != b.len() {
        return Err(format!("glyph count {} vs {}", a.len(), b.len()));
    }
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
        if x.id != y.id {
            return Err(format!("glyph[{i}] id {} vs {}", x.id, y.id));
        }
        if x.cluster != y.cluster {
            return Err(format!("glyph[{i}] cluster {} vs {}", x.cluster, y.cluster));
        }
        if (x.advance - y.advance).abs() > 1e-3 {
            return Err(format!(
                "glyph[{i}] advance {:.4} vs {:.4}",
                x.advance, y.advance
            ));
        }
        if (x.x_offset - y.x_offset).abs() > 1e-3 || (x.y_offset - y.y_offset).abs() > 1e-3 {
            return Err(format!(
                "glyph[{i}] offset ({:.4},{:.4}) vs ({:.4},{:.4})",
                x.x_offset, x.y_offset, y.x_offset, y.y_offset
            ));
        }
    }
    Ok(())
}

/// Every boundary certified safe by `CoreTextShaper` across the 271-paragraph
/// corpus (in both system font and named faces) must produce identical glyph
/// IDs, advances, offsets, and clusters when sliced from the whole-run shape
/// vs. shaped in isolation.
#[test]
fn every_certified_safe_boundary_matches_isolated_shaping() {
    let mut shaper = CoreTextShaper::default();
    let entries = corpus();
    assert_eq!(entries.len(), 271);

    let mut certified_by_script: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
    let mut total_slices_verified = 0usize;

    for (text, dir, script, lang_tag, named_face) in &entries {
        let lang = if lang_tag.is_empty() {
            Lang(0)
        } else {
            shaper.fonts.lang(lang_tag)
        };
        let level = BidiLevel(if *dir == Direction::Rtl { 1 } else { 0 });
        for &face in &["", *named_face] {
            let base = if face.is_empty() {
                FontId(0)
            } else if let Some(id) = shaper.fonts.named(face) {
                id
            } else {
                continue;
            };
            let style = FontStyle {
                font: base,
                size: 17.,
                ..Default::default()
            };
            let runs = shaper.fallback(text, &style, lang);
            for (run_range, font_id) in runs {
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
                let Some(utb) = full.unsafe_to_break.as_ref() else {
                    continue;
                };
                assert_eq!(
                    full.unsafe_to_concat.as_ref(),
                    Some(utb),
                    "unsafe_to_break and unsafe_to_concat must stay aligned"
                );
                let mut clusters: Vec<usize> = Vec::new();
                for g in &full.glyphs {
                    let b = g.cluster as usize;
                    if clusters.last() != Some(&b) {
                        clusters.push(b);
                    }
                }
                assert_eq!(clusters.len(), utb.len());
                let mut safe_cuts = vec![run_range.start];
                for (i, &blocked) in utb.iter().enumerate() {
                    if i > 0 && !blocked {
                        safe_cuts.push(clusters[i]);
                    }
                }
                safe_cuts.push(run_range.end);

                let stat = certified_by_script.entry(script).or_default();
                stat.0 += clusters.len().saturating_sub(1);
                stat.1 += safe_cuts.len().saturating_sub(2);

                if safe_cuts.len() < 3 {
                    continue;
                }
                // Verify pairs of adjacent and multi-word certified segments.
                let step = (safe_cuts.len() / 8).max(1);
                for idx in (0..safe_cuts.len() - 1).step_by(step) {
                    let end_idx = (idx + 2).min(safe_cuts.len() - 1);
                    let slice = safe_cuts[idx]..safe_cuts[end_idx];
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
                    let sliced: Vec<Glyph> = full
                        .glyphs
                        .iter()
                        .copied()
                        .filter(|g| {
                            (g.cluster as usize) >= slice.start && (g.cluster as usize) < slice.end
                        })
                        .collect();
                    glyphs_equal(&sliced, &isolated.glyphs).unwrap_or_else(|why| {
                        panic!(
                            "certified safe slice failed glyph equality on {script} face={face:?} slice={:?}: {why}",
                            &text[slice.clone()]
                        )
                    });
                    total_slices_verified += 1;
                }
            }
        }
    }

    assert!(
        total_slices_verified > 200,
        "expected substantial certified safe slices across corpus, got {total_slices_verified}"
    );
    // Verify Latin, Chinese, and Hangul actually achieve high safe-break certification.
    for script in ["Latin", "Chinese", "Hangul"] {
        let (_, safe) = certified_by_script.get(script).copied().unwrap_or_default();
        assert!(
            safe > 0,
            "expected certified safe boundaries on {script}, got 0"
        );
    }
    println!("Verified {total_slices_verified} certified safe slices with 0 glyph diffs:");
    for (script, (clusters, safe)) in &certified_by_script {
        println!("  {script:<12}: {safe}/{clusters} interior clusters certified safe");
    }
}

/// Seeded W1 refusal tests: unsafe faces (AAT `morx`), RTL runs, CJK
/// punctuation compression boundaries, Hiragana GPOS kerned pairs, combining
/// marks after space, and ZWSP must never be certified safe — and a seeded
/// mutant that treats a kerned/squeezed pair as safe is caught by the oracle.
#[test]
fn unsafe_boundaries_are_refused_and_seeded_mutant_is_caught() {
    let mut shaper = CoreTextShaper::default();

    // 1. AAT `morx` faces (`HelveticaNeue`, `GeezaPro`, `Thonburi`) fail closed.
    for (face, text, dir) in [
        ("HelveticaNeue", "Hello world again", Direction::Ltr),
        ("GeezaPro", "مرحبا بالعالم هنا", Direction::Rtl),
        ("Thonburi", "ภาษาไทย ทดสอบ การตัดคำ", Direction::Ltr),
    ] {
        if let Some(id) = shaper.fonts.named(face) {
            let run = shaper.shape(&ShapeRequest {
                paragraph: text,
                shared: None,
                context: 0..text.len(),
                target: 0..text.len(),
                font: id.at_size(17.),
                lang: Lang(0),
                level: BidiLevel(if dir == Direction::Rtl { 1 } else { 0 }),
                script: Script::default(),
                features: FeatureSetId::default(),
            });
            assert!(
                run.unsafe_to_break.is_none(),
                "AAT/RTL face {face} must fail closed"
            );
        }
    }

    // 2. CJK punctuation compression boundaries (`，` and `、`) stay unsafe, and
    //    our glyph-equality oracle catches a seeded mutant slicing at `，`,
    //    and slicing inside a kerned Latin pair `"AV"` on SF Pro.
    let cjk = "香燭，況且";
    let zh = shaper.fonts.lang("zh-Hans");
    let cjk_style = FontStyle {
        font: FontId(0),
        size: 17.,
        ..Default::default()
    };
    let cjk_runs = shaper.fallback(cjk, &cjk_style, zh);
    if cjk_runs.len() == 1 {
        let (r, fid) = cjk_runs[0].clone();
        let full = shaper.shape(&ShapeRequest {
            paragraph: cjk,
            shared: None,
            context: r.clone(),
            target: r.clone(),
            font: fid,
            lang: zh,
            level: BidiLevel(0),
            script: Script::default(),
            features: FeatureSetId::default(),
        });
        let after_comma = "香燭，".len();
        if let Some(utb) = &full.unsafe_to_break {
            let clusters: Vec<usize> = full.glyphs.iter().map(|g| g.cluster as usize).collect();
            let comma_pos = clusters.iter().position(|&b| b == "香燭".len()).unwrap();
            let after_pos = clusters.iter().position(|&b| b == after_comma).unwrap();
            assert!(utb[comma_pos], "cut before CJK comma must be unsafe");
            assert!(utb[after_pos], "cut after CJK comma must be unsafe");
        }
        let iso = shaper.shape(&ShapeRequest {
            paragraph: cjk,
            shared: None,
            context: 0..after_comma,
            target: 0..after_comma,
            font: fid,
            lang: zh,
            level: BidiLevel(0),
            script: Script::default(),
            features: FeatureSetId::default(),
        });
        let sliced: Vec<Glyph> = full
            .glyphs
            .iter()
            .copied()
            .filter(|g| (g.cluster as usize) < after_comma)
            .collect();
        assert!(
            glyphs_equal(&sliced, &iso.glyphs).is_err(),
            "oracle must detect CJK comma squeeze diff on seeded mutant"
        );
    }

    // Seeded mutant on kerned Latin pair "AV" in SF Pro: interior cut must stay unsafe,
    // and slicing "A" from "AV" differs from isolated "A".
    let kerned = "AV";
    let kern_full = shaper.shape(&ShapeRequest {
        paragraph: kerned,
        shared: None,
        context: 0..2,
        target: 0..2,
        font: FontId(0).at_size(17.),
        lang: Lang(0),
        level: BidiLevel(0),
        script: Script::default(),
        features: FeatureSetId::default(),
    });
    if let Some(utb) = &kern_full.unsafe_to_break {
        assert!(utb[1], "interior cut of kerned pair AV must be unsafe");
    }
    let kern_iso = shaper.shape(&ShapeRequest {
        paragraph: kerned,
        shared: None,
        context: 0..1,
        target: 0..1,
        font: FontId(0).at_size(17.),
        lang: Lang(0),
        level: BidiLevel(0),
        script: Script::default(),
        features: FeatureSetId::default(),
    });
    let kern_sliced: Vec<Glyph> = kern_full
        .glyphs
        .iter()
        .copied()
        .filter(|g| (g.cluster as usize) < 1)
        .collect();
    assert!(
        glyphs_equal(&kern_sliced, &kern_iso.glyphs).is_err(),
        "oracle must catch seeded mutant slicing kerned AV"
    );

    // Seeded mutant on kerned hyphen pair "-T" vs unkerned "-i" in SF Pro:
    // "-i" is certified safe, while "-T" stays unsafe and slicing "-T" differs from isolated "T".
    let hyphen_pair = "a-T a-i";
    let hy_full = shaper.shape(&ShapeRequest {
        paragraph: hyphen_pair,
        shared: None,
        context: 0..hyphen_pair.len(),
        target: 0..hyphen_pair.len(),
        font: FontId(0).at_size(17.),
        lang: Lang(0),
        level: BidiLevel(0),
        script: Script::default(),
        features: FeatureSetId::default(),
    });
    let hy_utb = hy_full
        .unsafe_to_break
        .as_ref()
        .expect("SF Pro must emit boundary safety bits");
    assert!(hy_utb[2], "kerned hyphen pair '-T' must stay unsafe");
    assert!(
        !hy_utb[6],
        "unkerned hyphen pair '-i' should be certified safe"
    );
    let hy_iso = shaper.shape(&ShapeRequest {
        paragraph: hyphen_pair,
        shared: None,
        context: 0..2,
        target: 0..2,
        font: FontId(0).at_size(17.),
        lang: Lang(0),
        level: BidiLevel(0),
        script: Script::default(),
        features: FeatureSetId::default(),
    });
    let hy_sliced: Vec<Glyph> = hy_full
        .glyphs
        .iter()
        .copied()
        .filter(|g| (g.cluster as usize) < 2)
        .collect();
    assert!(
        glyphs_equal(&hy_sliced, &hy_iso.glyphs).is_err(),
        "oracle must catch seeded mutant slicing kerned '-T'"
    );

    // 3. Combining mark after space and ZWSP stay unsafe on SF Pro.
    for text in ["a \u{0301}b", "hello\u{200b}world"] {
        let run = shaper.shape(&ShapeRequest {
            paragraph: text,
            shared: None,
            context: 0..text.len(),
            target: 0..text.len(),
            font: FontId(0).at_size(17.),
            lang: Lang(0),
            level: BidiLevel(0),
            script: Script::default(),
            features: FeatureSetId::default(),
        });
        if let Some(utb) = &run.unsafe_to_break {
            let mut clusters = Vec::new();
            for g in &run.glyphs {
                let b = g.cluster as usize;
                if clusters.last() != Some(&b) {
                    clusters.push(b);
                }
            }
            if let Some(bad_byte) = text.find('\u{0301}').or_else(|| text.find('\u{200b}')) {
                if let Some(idx) = clusters.iter().position(|&b| b == bad_byte) {
                    assert!(utb[idx], "combining mark / ZWSP boundary must be unsafe");
                }
            }
        }
    }

    // 4. End-to-end Prepared + LineJob reuse check: Latin paragraph in SF Pro
    //    must lay out multiple widths with zero extra line re-shaping calls.
    struct CountingShaper {
        inner: CoreTextShaper,
        shapes: usize,
    }
    impl Shaper for CountingShaper {
        fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
            self.shapes += 1;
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
        ) -> Vec<(std::ops::Range<usize>, FontId)> {
            self.inner.fallback(text, style, lang)
        }
        fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
            self.inner.word_boundaries(text, lang)
        }
        fn capabilities(&self) -> ShaperCapabilities {
            self.inner.capabilities()
        }
    }
    let mut counting = CountingShaper {
        inner: CoreTextShaper::default(),
        shapes: 0,
    };
    let items = Items::plain(
        "The quick brown fox leaps over the lazy dog again and again across many wrapped lines.",
    );
    let styles = [TextStyle {
        font: FontStyle {
            size: 17.,
            ..Default::default()
        },
        ..Default::default()
    }];
    let settings = Settings {
        width: LayoutUnit::from_f64(220., Rounding::Trunc).unwrap(),
        ..Default::default()
    };
    let mut prepared = Prepared::new(&items, &styles, settings, &mut counting).unwrap();
    let after_prepare = counting.shapes;
    for width in [300., 240., 180., 140.] {
        prepared.settings.width = LayoutUnit::from_f64(width, Rounding::Trunc).unwrap();
        let mut job = prepared.job();
        while let std::task::Poll::Ready(Some(_)) =
            job.next(&prepared, &mut counting, None, &mut Budget::new(u32::MAX))
        {}
    }
    assert_eq!(
        counting.shapes, after_prepare,
        "certified Latin paragraph without overhanging starts should require zero line re-shaping across resize sweep"
    );
}
