//! Replay synchronous text requests from the job's delivered batch.
use exact_layout::*;
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
};

#[derive(Default)]
pub(crate) struct BatchShaper {
    pub pending: Vec<ShapeInput>,
    ready: HashMap<ShapeInput, ShapeResult>,
    paragraphs: HashSet<Rc<str>>,
    pub services: Option<Box<dyn Shaper>>,
    em: HashMap<FontId, f32>,
    revision: u64,
}
impl BatchShaper {
    pub fn configure(&mut self, styles: &[TextStyle], env: EnvRevision, epoch: Epoch) {
        self.revision = env.0.rotate_left(29) ^ epoch.0;
        for s in styles {
            self.em.insert(s.font.font, s.font.size);
            self.revision = self.revision.rotate_left(7)
                ^ u64::from(s.font.size.to_bits())
                ^ u64::from(s.font.weight);
        }
    }
    pub fn deliver(&mut self, runs: &[ShapeResult]) {
        assert_eq!(self.pending.len(), runs.len());
        for (input, run) in self.pending.iter().zip(runs) {
            if let Ok(run) = run {
                let size = self.em.get(&input.font).copied().unwrap_or(16.);
                self.em.entry(run.font).or_insert(size);
            }
        }
        self.ready
            .extend(self.pending.drain(..).zip(runs.iter().cloned()));
    }
    pub fn batch(&self, node: NodeKey) -> FrameStep {
        FrameStep::Shape(self.pending.iter().cloned().map(|r| (node, r)).collect())
    }
}
impl Shaper for BatchShaper {
    fn shape(&mut self, r: &ShapeRequest<'_>) -> ShapedRun {
        let paragraph = if let Some(p) = self.paragraphs.get(r.paragraph) {
            p.clone()
        } else {
            let p: Rc<str> = Rc::from(r.paragraph);
            self.paragraphs.insert(p.clone());
            p
        };
        let input = ShapeInput {
            paragraph,
            target: r.target.clone(),
            context: r.context.clone(),
            font: r.font,
            features: r.features,
            level: r.level,
            script: r.script,
            lang: r.lang,
            metric_revision: self.revision,
        };
        match self.ready.get(&input) {
            Some(Ok(run)) => return (**run).clone(),
            Some(Err(_)) => {}
            None => {
                if !self.pending.contains(&input) {
                    self.pending.push(input)
                }
                return ShapedRun {
                    font: r.font,
                    glyphs: Box::default(),
                    unsafe_to_break: None,
                    unsafe_to_concat: None,
                };
            }
        }
        DeterministicShaper {
            em: self.em.get(&r.font).copied().unwrap_or(16.),
        }
        .shape(r)
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        if let Some(host) = &mut self.services {
            return host.metrics(font);
        }
        DeterministicShaper {
            em: self.em.get(&font).copied().unwrap_or(16.),
        }
        .metrics(font)
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        if let Some(host) = &mut self.services {
            return host.fallback(text, style, lang);
        }
        vec![(0..text.len(), style.font)]
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.services
            .as_mut()
            .and_then(|h| h.word_boundaries(text, lang))
    }
    fn capabilities(&self) -> ShaperCapabilities {
        if let Some(host) = &self.services {
            return host.capabilities();
        }
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: true,
            unsafe_to_concat: true,
        }
    }
}
