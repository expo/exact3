#![allow(dead_code)]
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Measurement, Metrics, StyledPlatform, Viewport};
use exact_plan::{Plan, Stdlib, Value};
use exact_route::Router;
use exact_runner::runner::router::{routing, RouterChange, Routing};
use exact_runner::runner::RunnerError;
use exact_runner::share_in::Claims;
use exact_runner::{DataError, DataSource};
use std::cell::RefMut;
use std::path::Path;

pub struct Declared;
impl DataSource for Declared {
    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }
}

pub struct Mono;
impl StyledPlatform for Mono {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        use exact_kernel::{
            AxisOffer, FromStyleRows as _, TextMeasureRequest, TextMeasurer, TextRun, TextStyle,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        let runs = [TextRun::new(
            &text,
            TextStyle {
                font_size: size,
                ..TextStyle::from_style(&Default::default())
            },
        )];
        let m = exact_kernel::MonospaceMeasurer::default().measure(&TextMeasureRequest {
            runs: &runs,
            paragraph: exact_kernel::text::Paragraph::from_style(&Default::default()),
            width: r.width,
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        Metrics::new(m.width, m.height, m.first_baseline.unwrap_or(0.))
    }
}

pub const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

pub fn from_plan(plan: Plan, session: u64) -> Result<CoreEngine, String> {
    let column = exact_kernel::style::metrics::column();
    let mut links = exact_core_link::dynamic(column);
    links.property_mask = (links.property_mask & !exact_core_plan::TABS)
        | exact_core_plan::tabs(&plan)
        | exact_core_plan::IMAGES;
    CoreEngine::selected(
        plan,
        session,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Mono),
            column,
        },
        links,
    )
}

pub fn from_bytes(bytes: &[u8], session: u64) -> Result<CoreEngine, String> {
    let plan = Plan::decode(bytes).map_err(|e| format!("{e:?}"))?;
    from_plan(plan, session)
}

pub fn from_source(source: &str, session: u64) -> Result<CoreEngine, String> {
    let plan = contract::compile(source).map_err(|e| e.to_string())?;
    from_plan(plan, session)
}

pub fn from_path(path: &Path, session: u64) -> Result<CoreEngine, String> {
    let plan = contract::compile_path(path).map_err(|e| e.to_string())?;
    from_plan(plan, session)
}

pub fn checked_router(plan: &Plan) -> Result<Option<Box<dyn Routing>>, RunnerError> {
    struct Checked {
        inner: Box<dyn Routing>,
        plan: Plan,
    }
    impl Routing for Checked {
        fn change(&self, value: &Value) -> Result<Option<RouterChange>, RunnerError> {
            let Some(mut change) = self.inner.change(value)? else {
                return Ok(None);
            };
            let url = change.location();
            match exact_engine_host::canonical_url(&self.plan, Some(&url)) {
                Ok(canonical) => change.url = canonical,
                Err(e) => {
                    let route = self
                        .plan
                        .routes
                        .iter()
                        .find(|r| self.plan.str(r.pattern) == change.pattern)
                        .map_or("no declared route", |r| self.plan.str(r.name));
                    return Err(RunnerError::Router(format!(
                        "the location table refuses `{url}` (route `{route}`): {e}"
                    )));
                }
            }
            Ok(Some(change))
        }
        fn slot(&self) -> exact_plan::SlotsId {
            self.inner.slot()
        }
        fn call(&self, plan: &Plan, f: Stdlib, args: &[Value]) -> Option<Value> {
            self.inner.call(plan, f, args)
        }
        fn refuse(&self, intent: &str, message: &str) {
            self.inner.refuse(intent, message)
        }
        fn initial(&self, carried: Option<&Router>, launch: &str) -> Result<Value, RunnerError> {
            self.inner.initial(carried, launch)
        }
        fn read(&self, value: &Value) -> Option<Router> {
            self.inner.read(value)
        }
        fn back_to(&self, value: &Value, source: u64, destination: u64) -> Option<Value> {
            self.inner.back_to(value, source, destination)
        }
        fn root(&self, value: &Value, location: &str) -> Option<Value> {
            self.inner.root(value, location)
        }
        fn commit(&mut self, value: Value, change: Option<RouterChange>) {
            self.inner.commit(value, change)
        }
        fn take_refusals(&self) -> Vec<String> {
            self.inner.take_refusals()
        }
        fn take_change(&mut self) -> Option<RouterChange> {
            self.inner.take_change()
        }
        fn ahead(&self) -> Option<&str> {
            self.inner.ahead()
        }
        fn set_forward(&mut self, forward: bool) {
            self.inner.set_forward(forward)
        }
        fn matches_pattern(&self, location: &str) -> bool {
            self.inner.matches_pattern(location)
        }
        fn one_location(&self) -> bool {
            self.inner.one_location()
        }
        fn share(&self, token: &str, files: Value) -> bool {
            self.inner.share(token, files)
        }
        fn claims(&self, seed: f64) -> RefMut<'_, Claims> {
            self.inner.claims(seed)
        }
        fn fragment_due(&self) -> bool {
            self.inner.fragment_due()
        }
        fn take_fragment(&mut self) -> Option<(u64, String, u64)> {
            self.inner.take_fragment()
        }
        fn activated(&self) -> bool {
            self.inner.activated()
        }
        fn forget_activation(&self) {
            self.inner.forget_activation()
        }
    }
    let Some(inner) = routing(plan)? else {
        return Ok(None);
    };
    Ok(Some(Box::new(Checked {
        inner,
        plan: plan.clone(),
    })))
}
