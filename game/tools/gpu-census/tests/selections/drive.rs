//! The grouping and the generator the families share.
use exact_game_render_core::{Renderer, Selection, text_digest};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Each selection's texts, by digest, with the first case that assembled each.
#[derive(Default)]
pub struct Groups {
    pub by: BTreeMap<Selection, BTreeMap<u64, (String, String)>>,
    /// Registrations whose text recorded no selection, by case.
    pub undeclared: Vec<String>,
    /// Cases that must record no selection and recorded one.
    pub declared: Vec<String>,
    pub accepted: usize,
    pub refused: usize,
    /// Each family's accepted and refused registrations, and one refusal's text.
    pub families: BTreeMap<String, (usize, usize, String)>,
}

impl Groups {
    /// Registers what `add` gives one renderer. A registration the engine refuses
    /// (a panic naming its fix) is counted and compares nothing.
    pub fn register(&mut self, case: &str, add: impl FnOnce(&mut Renderer)) {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let made = catch_unwind(AssertUnwindSafe(|| {
            let mut r = Renderer::new(Default::default(), 1, 1);
            r.record_selections().unwrap();
            add(&mut r);
            r
        }));
        std::panic::set_hook(hook);
        let family = case.split('-').next().unwrap_or(case).to_string();
        let counts = self.families.entry(family).or_default();
        let r = match made {
            Ok(r) => r,
            Err(e) => {
                self.refused += 1;
                counts.1 += 1;
                let text = e.downcast_ref::<String>().cloned();
                let text = text.or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()));
                let text: String = text.unwrap_or_default().chars().take(70).collect();
                if !counts.2.contains(&text) && counts.2.len() < 600 {
                    counts.2 += &format!("[{case}: {text}] ");
                }
                return;
            }
        };
        self.accepted += 1;
        counts.0 += 1;
        for (selection, shader) in r.selections().into_iter().zip(r.shaders()) {
            let Some(selection) = selection else {
                self.undeclared.push(format!("{case}: {}", shader.name));
                continue;
            };
            let texts = self.by.entry(selection).or_default();
            let digest = text_digest(&shader.text);
            texts
                .entry(digest)
                .or_insert_with(|| (case.to_string(), shader.text));
        }
    }

    /// Registers what must record no selection: a producer's own text that
    /// declares none, which a keyed session refuses by name.
    pub fn register_undeclared(&mut self, case: &str, add: impl FnOnce(&mut Renderer)) {
        let mut r = Renderer::new(Default::default(), 1, 1);
        r.record_selections().unwrap();
        add(&mut r);
        self.accepted += 1;
        if let Some(s) = r.selections().into_iter().flatten().next() {
            self.declared.push(format!(
                "{case}: its own text with no part of its own records {} {:?}",
                s.name, s.words
            ));
        }
    }

    pub fn texts(&self) -> usize {
        self.by.values().map(BTreeMap::len).sum()
    }

    /// Every group that holds two texts, with two cases that made them and the
    /// first line where those texts differ.
    pub fn failures(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (selection, texts) in &self.by {
            if texts.len() < 2 {
                continue;
            }
            let mut two = texts.values();
            let (a, b) = (two.next().unwrap(), two.next().unwrap());
            // `EXACT_SELECTIONS_DUMP=<dir>` keeps the two texts of each group.
            if let Some(dir) = std::env::var_os("EXACT_SELECTIONS_DUMP") {
                let dir = std::path::Path::new(&dir);
                std::fs::write(dir.join(format!("{}.wgsl", a.0)), &a.1).unwrap();
                std::fs::write(dir.join(format!("{}.wgsl", b.0)), &b.1).unwrap();
            }
            let line = a.1.lines().zip(b.1.lines()).position(|(x, y)| x != y);
            out.push(format!(
                "{} {:?} holds {} texts: {} and {} (first differing at line {})",
                selection.name,
                selection.words,
                texts.len(),
                a.0,
                b.0,
                line.map_or("past the shorter's end".into(), |l| (l + 1).to_string())
            ));
        }
        out.extend(self.declared.iter().cloned());
        let mut undeclared = self.undeclared.clone();
        undeclared.dedup_by(|a, b| a.split(':').nth(1) == b.split(':').nth(1));
        out.extend(
            undeclared
                .into_iter()
                .map(|c| format!("{c} registers text with no selection")),
        );
        out
    }
}

/// A point of a product of axes, each axis numbered from zero.
pub type Point = Vec<usize>;

/// The family of points over axes of `sizes`: the origin and `bases` points drawn
/// from the product by a fixed generator, and around each, every other value of
/// every axis with the rest held, so each option is changed alone in many contexts.
pub fn generate(sizes: &[usize], bases: usize, mut each: impl FnMut(&Point)) {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for n in 0..=bases {
        let base: Point = sizes
            .iter()
            .map(|&size| if n == 0 { 0 } else { next() as usize % size })
            .collect();
        each(&base);
        for (axis, &size) in sizes.iter().enumerate() {
            for value in (0..size).filter(|v| *v != base[axis]) {
                let mut point = base.clone();
                point[axis] = value;
                each(&point);
            }
        }
    }
}

/// A case's name: its family and its point.
pub fn case(family: &str, point: &Point) -> String {
    let point = point.iter().map(usize::to_string).collect::<Vec<_>>();
    format!("{family}-{}", point.join("."))
}
