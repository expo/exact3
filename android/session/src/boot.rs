use crate::App;
use exact_core_engine::{Capability, CoreEngine, HostInputs};
use exact_core_plan::{Links, StyleColumn};
use exact_engine_api::*;
use exact_scene::text::AxisOffer;

// The worker's constructor is infallible at the type boundary. Report a boot refusal
// once through its publication slot, then refuse any calls already queued behind boot.
pub(super) struct Boot(Result<Box<dyn Erased>, Option<String>>);

macro_rules! erased {
    (mut: $(fn $m:ident($($ma:ident: $mt:ty),*) -> $mo:ty;)* ref: $(fn $r:ident($($ra:ident: $rt:ty),*) -> $ro:ty;)*) => {
        trait Erased {
            $(fn $m(&mut self $(, $ma: $mt)*) -> $mo;)*
            $(fn $r(&self $(, $ra: $rt)*) -> $ro;)*
        }
        impl<E: Engine<Capability = Capability>> Erased for E {
            $(fn $m(&mut self $(, $ma: $mt)*) -> $mo { Engine::$m(self $(, $ma)*) })*
            $(fn $r(&self $(, $ra: $rt)*) -> $ro { Engine::$r(self $(, $ra)*) })*
        }
    };
}
erased! {
    mut:
    fn run() -> Verdict;
    fn forget_turns(before: u64) -> ();
    fn post(event: Event) -> Verdict;
    fn sync(q: Question) -> Result<Answered, Verdict>;
    fn resize(viewport: Viewport) -> Verdict;
    fn acknowledge(ack: Acknowledgement) -> Verdict;
    fn refuse(ack: Acknowledgement) -> Verdict;
    fn take_revision() -> Result<Option<Revision>, String>;
    ref:
    fn next_turn_index() -> u64;
    fn url() -> String;
    fn turns(from: u64) -> Vec<Turn>;
}

struct Plain<P>(P);

impl<P: Platform> StyledPlatform for Plain<P> {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r
            .runs
            .first()
            .map_or(r.paragraph.strut.font_size, |run| run.style.font_size);
        let max_width = match r.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        self.0.measure(&text, size, max_width)
    }
}

impl Boot {
    pub fn from_product<const EDITS: bool, const ROUTES: bool, const SELECT: u32>(
        app: &App,
        links: Links,
        id: u64,
        viewport: Viewport,
        measure: impl Platform + 'static,
    ) -> Self {
        let start = || {
            if links.data.is_some() || links.fetches.is_some() {
                return Err("this Android session cannot deliver capability replies".into());
            }
            let host = HostInputs {
                viewport,
                platform: Box::new(Plain(measure)),
                column: StyleColumn::Web,
            };
            let mut engine = CoreEngine::<false, EDITS, ROUTES, SELECT>::product(
                app.plan().clone(),
                id,
                host,
                links,
            )?;
            engine.open("/").map_err(|why| why.to_string())?;
            Ok(Box::new(engine) as Box<dyn Erased>)
        };
        Self(start().map_err(Some))
    }
}

// The stand-in used by the hostless Apple session tests.
pub(super) struct Measured;

impl Platform for Measured {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let unwrapped = text.chars().count() as f32 * size * 0.5;
        Metrics {
            width: unwrapped.min(width),
            height: size * (unwrapped / width).ceil().max(1.),
            baseline: size * 0.8,
        }
    }
}

// Forward only through an admitted engine; a failed boot retains its one diagnostic.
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
        <CoreEngine as Engine>::info(c)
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
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        vec![]
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        vec![]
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
        self.0.as_ref().map_or_else(|_| String::new(), |e| e.url())
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.0.as_ref().map_or_else(|_| vec![], |e| e.turns(from))
    }
}
