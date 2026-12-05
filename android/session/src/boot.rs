use crate::App;
use exact_core_engine::{Capability, CoreEngine, HostInputs};
use exact_core_plan::StyleColumn;
use exact_engine_api::*;
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform};
use exact_text::{bidi, linebreak};

pub(crate) const ANDROID_BODY_FONT: f32 = 16.0;
type AndroidEngine = CoreEngine<true, true, true, { u16::MAX }>;

/// Build-selected `engine/core` links for an Android product.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Links {
    pub routes: bool,
    pub requests: bool,
}

impl Links {
    pub const CORE: Self = Self {
        routes: false,
        requests: false,
    };
    pub const ROUTED: Self = Self {
        routes: true,
        requests: false,
    };

    pub(crate) fn core_links(self) -> exact_core_plan::Links {
        let mut links = exact_core_link::dynamic(StyleColumn::Material);
        if !self.routes {
            links.routes = None;
        }
        if !self.requests {
            links.data = None;
            links.fetches = None;
        }
        links
    }
}

// The worker's constructor is infallible at the type boundary. Report a boot refusal
// once through its publication slot, then refuse any calls already queued behind boot.
pub(super) struct Boot(Result<AndroidEngine, Option<String>>);

impl Boot {
    pub fn from_app(
        app: &App,
        links: Links,
        id: u64,
        viewport: Viewport,
        measure: impl Platform + 'static,
    ) -> Self {
        let start = || {
            if links.requests {
                return Err("this Android session cannot deliver capability replies".into());
            }
            if !links.routes && app.plan().router.is_some() {
                return Err("plan declares a router that this Android product did not link".into());
            }
            let host = HostInputs {
                viewport,
                platform: Box::new(AndroidStyledPlatform(measure)),
                column: StyleColumn::Material,
            };
            let mut engine = AndroidEngine::selected(app.plan(), id, host, links.core_links())?;
            engine.open("/").map_err(|why| why.to_string())?;
            Ok(engine)
        };
        Self(start().map_err(Some))
    }
}

/// Deterministic Android beta text measurement over `exact-text` UAX #14 line breaking
/// and UAX #9 bidi resolution with platform glyph metrics (LLP 1186 Q6).
pub fn measure_android_text(text: &str, size: f32, width: f32, base_level: u8) -> Metrics {
    let line_h = size.max(1.0);
    if text.is_empty() {
        return Metrics::new(0.0, line_h, line_h * 0.8);
    }
    let _bidi = bidi::resolve(text, Some(base_level));
    let advance = line_h * 0.5;
    let (mut prev, mut line_w, mut max_w, mut lines) = (0usize, 0.0f32, 0.0f32, 1usize);
    let next_line = |line_w: &mut f32, max_w: &mut f32, lines: &mut usize| {
        *max_w = (*max_w).max(*line_w);
        *line_w = 0.0;
        *lines += 1;
    };
    for opp in linebreak::opportunities(text, linebreak::BreakState::default()) {
        let seg_w = text[prev..opp.byte]
            .chars()
            .filter(|c| !matches!(c, '\n' | '\r'))
            .count() as f32
            * advance;
        prev = opp.byte;
        if width == 0.0 {
            max_w = max_w.max(seg_w);
            if opp.byte < text.len() {
                lines += 1;
            }
            continue;
        }
        if width.is_finite() {
            if line_w > 0.0 && line_w + seg_w > width {
                next_line(&mut line_w, &mut max_w, &mut lines);
            }
            if seg_w > width {
                lines += (seg_w / width).ceil() as usize - 1;
                max_w = max_w.max(width);
                line_w = seg_w % width;
            } else {
                line_w += seg_w;
            }
        } else {
            line_w += seg_w;
        }
        if opp.forced && opp.byte < text.len() {
            next_line(&mut line_w, &mut max_w, &mut lines);
        }
    }
    let out_w = max_w.max(line_w);
    let out_w = if width.is_finite() && width > 0.0 {
        out_w.min(width)
    } else {
        out_w
    };
    Metrics::new(out_w, line_h * lines as f32, line_h * 0.8)
}

pub struct Measured;

impl Platform for Measured {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        measure_android_text(text, size, width, 0)
    }
}

/// `StyledPlatform` adapter bridging `exact-core-engine` text measurement to Android's
/// UAX #14/#9 deterministic measurer.
pub struct AndroidStyledPlatform<P = Measured>(P);

impl AndroidStyledPlatform<Measured> {
    pub fn deterministic() -> Self {
        Self(Measured)
    }
}

impl<P: Platform> StyledPlatform for AndroidStyledPlatform<P> {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request
            .runs
            .first()
            .map_or(ANDROID_BODY_FONT, |run| run.style.font_size);
        let width = match request.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.0,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        if let [single] = request.runs {
            self.0.measure(single.text.as_ref(), size, width)
        } else {
            let text: String = request.runs.iter().map(|r| r.text.as_ref()).collect();
            self.0.measure(&text, size, width)
        }
    }
}

macro_rules! forward {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) -> $out:ty => $closed:expr;)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) -> $out {
            self.0.as_mut().map_or_else(|_| $closed, |engine| engine.$name($($arg),*))
        })*
    };
}

impl Engine for Boot {
    type Capability = Capability;

    fn info(c: &Capability) -> CapabilityInfo {
        AndroidEngine::info(c)
    }
    fn run(&mut self) -> Verdict {
        self.0.as_mut().map_or(Verdict::Ended, |e| {
            let verdict = e.run();
            e.forget_turns(e.next_turn_index());
            verdict
        })
    }
    forward! {
        fn post(event: Event) -> Verdict => Verdict::Ended;
        fn sync(q: Question) -> Result<Answered, Verdict> => Err(Verdict::Ended);
        fn resize(viewport: Viewport) -> Verdict => Verdict::Ended;
        fn acknowledge(ack: Acknowledgement) -> Verdict => Verdict::Ended;
        fn refuse(ack: Acknowledgement) -> Verdict => Verdict::Ended;
        fn take_work() -> Vec<Work<Capability>> => vec![];
        fn take_cancelled() -> Vec<Ticket> => vec![];
    }
    fn deliver(&mut self, _: &Capability, _: Reply) -> Verdict {
        Verdict::AppRefused
    }
    fn open(&mut self, _: &str) -> Result<String, Refusal> {
        Err(Refusal {
            reason: exact_location::Reason::Table,
            detail: "open URL is unavailable".into(),
            fix: "create a session on the default route",
        })
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        match &mut self.0 {
            Ok(engine) => engine.take_revision(),
            Err(reason) => reason.take().map_or(Ok(None), Err),
        }
    }
    fn url(&self) -> String {
        self.0.as_ref().map_or_else(|_| String::new(), Engine::url)
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.0.as_ref().map_or_else(|_| vec![], |e| e.turns(from))
    }
}
