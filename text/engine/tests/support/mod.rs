use exact_layout::*;
use std::ops::Range;
#[derive(Default)]
pub struct Contextual {
    pub calls: usize,
    pub invalid_cluster: bool,
}
impl Shaper for Contextual {
    fn shape(&mut self, r: &ShapeRequest<'_>) -> ShapedRun {
        assert_eq!(r.context, r.target);
        self.calls += 1;
        let s = &r.paragraph[r.target.clone()];
        let mut chars = s.char_indices().peekable();
        let mut previous = None;
        let mut glyphs = vec![];
        while let Some((i, c)) = chars.next() {
            let next = chars.peek().map(|p| p.1);
            let mut id = c as u32;
            if c == 'f' && next == Some('i') {
                id = 0xfb01;
                chars.next();
            } else if c == 'ل' && next == Some('ا') {
                id = 0xfefb;
                chars.next();
            } else if c == 'x' && next.is_some() {
                id += 10000
            } else if c == 'ب' {
                let joins = |c: Option<char>| matches!(c, Some('ب' | '\u{200d}'));
                id += 100 * u32::from(joins(previous)) + 200 * u32::from(joins(next));
            }
            let advance = if c == 'z' && s.len() < 512 { 2. } else { 1. };
            glyphs.push(Glyph {
                id,
                advance,
                x_offset: 0.,
                y_offset: 0.,
                cluster: (i + r.target.start) as u32,
            });
            previous = Some(c);
        }
        if r.level.0 & 1 == 1 {
            glyphs.reverse()
        }
        if self.invalid_cluster {
            glyphs[0].cluster = r.target.end as u32;
        }
        ShapedRun {
            glyphs: glyphs.into(),
            font: r.font,
            unsafe_to_break: None,
            unsafe_to_concat: None,
        }
    }
    fn metrics(&mut self, f: FontId) -> FontMetrics {
        DeterministicShaper { em: 1. }.metrics(f)
    }
    fn fallback(&mut self, s: &str, f: &FontStyle, l: Lang) -> Vec<(Range<usize>, FontId)> {
        DeterministicShaper::default().fallback(s, f, l)
    }
    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        None
    }
    fn capabilities(&self) -> ShaperCapabilities {
        ShaperCapabilities::default()
    }
}

pub struct RecordedWords(pub Vec<usize>);
impl Shaper for RecordedWords {
    fn shape(&mut self, r: &ShapeRequest<'_>) -> ShapedRun {
        DeterministicShaper { em: 1. }.shape(r)
    }
    fn metrics(&mut self, f: FontId) -> FontMetrics {
        DeterministicShaper { em: 1. }.metrics(f)
    }
    fn fallback(&mut self, s: &str, f: &FontStyle, l: Lang) -> Vec<(Range<usize>, FontId)> {
        DeterministicShaper::default().fallback(s, f, l)
    }
    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        Some(Segmentation {
            boundaries: self.0.clone(),
            provider: "corpus".into(),
            version: "recorded".into(),
        })
    }
    fn capabilities(&self) -> ShaperCapabilities {
        DeterministicShaper::default().capabilities()
    }
}
