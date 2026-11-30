//! What each breaker costs (LLP 1186 §5.7): a first layout and a resize
//! sweep of 1, 100 and 10,000 kept paragraphs, the least of interleaved runs,
//! and the bytes a kept paragraph retains. A measurement, run in release:
//! `cargo test --release -p exact-text-coretext --test cost -- --ignored --nocapture`.
#![cfg(target_os = "macos")]
use exact_layout::*;
use exact_text::{items::Items, lines::Settings};
use exact_text_coretext::{CoreTextShaper, CoreTextTypesetter};
use exact_text_typeset::{rest, EngineTypesetter, ParagraphLines, Typesetter};
use std::{cell::Cell, ops::Range, rc::Rc, time::Instant};

const CAPTURES: &str = include_str!("../../../textflow/tests/corpus/breaks.txt");

/// `malloc_statistics_t` of `<malloc/malloc.h>`.
#[repr(C)]
#[derive(Default)]
struct Statistics {
    blocks_in_use: u32,
    size_in_use: usize,
    max_size_in_use: usize,
    size_allocated: usize,
}
extern "C" {
    fn malloc_zone_statistics(zone: *mut std::ffi::c_void, statistics: *mut Statistics);
}

/// The bytes the process holds in every allocation zone: Rust's and Core
/// Foundation's alike.
fn in_use() -> usize {
    let mut statistics = Statistics::default();
    // SAFETY: a null zone asks for every zone's sum, written to a live
    // structure laid out as the header declares it.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut statistics) };
    statistics.size_in_use
}

/// The browser-capture paragraphs with their directions: thirteen scripts.
fn paragraphs() -> Vec<(Items, Direction)> {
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

fn settings(width: f64, direction: Direction) -> Settings {
    Settings {
        width: LayoutUnit::from_f64(width, Rounding::Trunc).unwrap(),
        direction,
        ..Default::default()
    }
}

/// A shaper that counts the time its shaping takes.
struct Timed(CoreTextShaper, Rc<Cell<u128>>);
impl Shaper for Timed {
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        let start = Instant::now();
        let run = self.0.shape(request);
        self.1.set(self.1.get() + start.elapsed().as_nanos());
        run
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        self.0.metrics(font)
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        self.0.fallback(text, style, lang)
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.0.word_boundaries(text, lang)
    }
    fn capabilities(&self) -> ShaperCapabilities {
        self.0.capabilities()
    }
}

/// One run's readings: nanoseconds for the first layout and for the sweep,
/// bytes kept, and lines laid.
#[derive(Clone, Copy)]
struct Reading {
    first: u128,
    sweep: u128,
    kept: usize,
    lines: usize,
}

const FIRST: f64 = 320.;
/// A window dragged narrower: eight widths, each a re-layout of every
/// paragraph.
const SWEEP: [f64; 8] = [304., 288., 272., 256., 240., 224., 208., 192.];

fn run(
    typesetter: &mut dyn Typesetter,
    paragraphs: &[(Items, Direction)],
    count: usize,
) -> Reading {
    let style = TextStyle {
        font: FontStyle {
            size: 17.,
            ..Default::default()
        },
        ..Default::default()
    };
    let styles = [style];
    let mut lines = 0;
    let before = in_use();
    let start = Instant::now();
    let mut kept: Vec<Box<dyn ParagraphLines>> = Vec::with_capacity(count);
    for i in 0..count {
        let (items, direction) = &paragraphs[i % paragraphs.len()];
        let settings = settings(FIRST, *direction);
        let mut paragraph = typesetter.paragraph(items, &styles, &settings).unwrap();
        lines += rest(paragraph.as_mut(), None).unwrap().len();
        kept.push(paragraph);
    }
    let first = start.elapsed().as_nanos();
    let held = in_use().saturating_sub(before);
    let start = Instant::now();
    for width in SWEEP {
        for (i, paragraph) in kept.iter_mut().enumerate() {
            paragraph.rewind(&settings(width, paragraphs[i % paragraphs.len()].1));
            lines += rest(paragraph.as_mut(), None).unwrap().len();
        }
    }
    Reading {
        first,
        sweep: start.elapsed().as_nanos(),
        kept: held,
        lines,
    }
}

fn least(readings: &[Reading]) -> Reading {
    Reading {
        first: readings.iter().map(|r| r.first).min().unwrap(),
        sweep: readings.iter().map(|r| r.sweep).min().unwrap(),
        kept: 0,
        lines: readings[0].lines,
    }
}

#[test]
#[ignore = "a measurement, not a check: run in release"]
fn cost_of_each_breaker() {
    let paragraphs = paragraphs();
    assert_eq!(paragraphs.len(), 271);
    let shaping = Rc::new(Cell::new(0));
    let engine = |shaping: &Rc<Cell<u128>>| {
        EngineTypesetter::new(Timed(CoreTextShaper::default(), shaping.clone()))
    };
    // Once through both, unmeasured: the system's font caches are the host's.
    run(&mut engine(&shaping), &paragraphs, paragraphs.len());
    run(
        &mut CoreTextTypesetter::default(),
        &paragraphs,
        paragraphs.len(),
    );
    // What a kept paragraph holds, over ten of each paragraph: the least of
    // eight interleaved runs, since what a run leaves behind only adds.
    let (mut engines, mut platforms) = (usize::MAX, usize::MAX);
    for _ in 0..8 {
        engines = engines.min(run(&mut engine(&shaping), &paragraphs, 2710).kept);
        platforms = platforms.min(run(&mut CoreTextTypesetter::default(), &paragraphs, 2710).kept);
    }
    let scalars: usize = paragraphs.iter().map(|p| p.0.text().chars().count()).sum();
    println!(
        "a kept paragraph of {} scalars holds {} bytes in the engine and {} in the platform's",
        scalars / paragraphs.len(),
        engines / 2710,
        platforms / 2710
    );
    println!("paragraphs  breaker   first layout    a resize  lines");
    for (count, runs) in [(1, 200), (100, 21), (10_000, 3)] {
        // One paragraph is the first Latin one; more cycle every script.
        let from = if count == 1 {
            &paragraphs[4..5]
        } else {
            &paragraphs[..]
        };
        let (mut engines, mut platforms, mut shaped) = (vec![], vec![], vec![]);
        for _ in 0..runs {
            shaping.set(0);
            engines.push(run(&mut engine(&shaping), from, count));
            shaped.push(shaping.get());
            platforms.push(run(&mut CoreTextTypesetter::default(), from, count));
        }
        let (engine, platform) = (least(&engines), least(&platforms));
        assert!(engine.lines > 0 && platform.lines > 0);
        for (name, r) in [("engine", engine), ("platform", platform)] {
            let each = |ns: u128| ns as f64 / count as f64 / 1000.;
            println!(
                "{count:10}  {name:8}  {:9.1} us  {:9.1} us  {}",
                each(r.first),
                each(r.sweep) / SWEEP.len() as f64,
                r.lines
            );
        }
        // The engine's time inside its shaper, first layout and sweep both.
        let share = shaped
            .iter()
            .zip(&engines)
            .map(|(s, r)| *s as f64 / (r.first + r.sweep) as f64);
        println!(
            "{count:10}  the engine spends {:.0} % of its time in its shaper",
            100. * share.fold(f64::MAX, f64::min)
        );
    }
}
