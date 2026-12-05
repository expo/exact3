use super::*;
use exact_scene::text::{AxisOffer, Paragraph, TextRun, TextStyle};
use exact_style_api::{StyleProps, WhiteSpace};

fn sample(words: usize, repetitions: usize, wraps: bool) -> (f32, usize, std::time::Duration) {
    let text = "aa ".repeat(words);
    let style = StyleProps::default();
    let source = [TextRun {
        text: text.as_str().into(),
        style: TextStyle::from_style(&style),
        edges: Default::default(),
        inline: None,
    }];
    let mut paragraph = Paragraph::from_style(&style);
    if !wraps {
        paragraph.white_space = WhiteSpace::Nowrap;
    }
    let request = Measurement {
        runs: &source,
        paragraph,
        width: AxisOffer::MinContent,
        height: AxisOffer::MaxContent,
        exclusions: &[],
        atoms: Default::default(),
    };
    let ranges = [MeasureRun {
        text_count: text.len() as u32,
        ..MeasureRun::default()
    }];
    let mut calls = 0;
    let start = std::time::Instant::now();
    let measured = width(&request, &ranges, text.as_bytes(), |parts, _| {
        let mut advance = 0;
        for _ in 0..repetitions {
            calls += 1;
            advance = parts.iter().map(|r| r.text_count).sum::<u32>();
        }
        advance as f32
    });
    (measured, calls, start.elapsed())
}

#[test]
fn min_content_shapes_each_word_and_separator_once() {
    for words in [8, 64] {
        let passes = |reading: (f32, usize, _)| reading.0 == 2. && reading.1 <= words;
        let measured = sample(words, 1, true);
        let seed = sample(words, 2, true);
        eprintln!("{words} words: {measured:?}; repeated shaping: {seed:?}");
        assert!(passes(measured));
        assert!(!passes(seed));
        assert!(!passes(sample(words, 1, false)));
    }
}
