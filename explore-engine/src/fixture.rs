use contract_syntax::{parse, File, Node};
use exact_core_engine::{CoreEngine, HostInputs, Lifecycle};
use exact_engine_api::{
    Measurement, Metrics, Platform, SessionLifecycle, StyledPlatform, DEFAULT_VIEWPORT,
};
use exact_explore_runner::{HostPolicy, Prepared};
use exact_model::{fixtures::Fixture, PressMode};
use exact_plan::Plan;

use crate::{Boundary, Subject};

type ClockOnly = CoreEngine;
pub type Shipping = Lifecycle<ClockOnly>;

pub fn open(plan: &[u8], session: u64) -> Shipping {
    Lifecycle::select(open_clock(plan, session))
}

fn open_clock(plan: &[u8], session: u64) -> CoreEngine {
    struct TextMetrics;
    impl Platform for TextMetrics {
        fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
            Metrics {
                width: text.chars().count() as f32 * size,
                height: size,
                baseline: size,
            }
        }
    }
    impl StyledPlatform for TextMetrics {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
            Platform::measure(self, &text, r.runs[0].style.font_size, f32::INFINITY)
        }
    }
    let decoded = Plan::decode(plan).expect("decode fixture plan");
    CoreEngine::new(
        &decoded,
        session,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(TextMetrics),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .expect("construct fixture")
}

/// One compiled counterpart and its host input controls.
pub struct Harness {
    pub(crate) app: Fixture,
    pub(crate) host: HostPolicy,
    pub(crate) plan: Vec<u8>,
    pub(crate) foreign: Vec<u8>,
}

impl Harness {
    pub fn new(prepared: &Prepared) -> Result<Self, String> {
        let app = Fixture::from_id(prepared.subject_id())?;
        let file = parse(Prepared::source(app)).map_err(|error| format!("{error:?}"))?;
        Self::from_file(prepared, app, file)
    }

    pub(crate) fn from_file(
        prepared: &Prepared,
        app: Fixture,
        mut file: File,
    ) -> Result<Self, String> {
        let root = file.components.first_mut().ok_or("Fixture needs a root")?;
        let mut controls = String::from("  view\n    column\n");
        for action in &root.actions {
            let name = &action.name;
            if name.starts_with('a') && name[1..].parse::<u16>().is_ok() {
                for refuse in [false, true] {
                    controls.push_str(&format!(
                        "      button \"{name}-{refuse}\" press={name}({refuse}) testId=\"{name}-{refuse}\"\n"
                    ));
                }
            } else if matches!(
                name.as_str(),
                "activate"
                    | "retire"
                    | "cancelPrimary"
                    | "cancelSecondary"
                    | "cancelAgain"
                    | "disarm"
            ) {
                controls.push_str(&format!(
                    "      button \"{name}\" press={name} testId=\"{name}\"\n"
                ));
            }
        }
        let mut timer_actions = String::new();
        if app == Fixture::Timer {
            for failed in [false, true] {
                for refuse in [false, true] {
                    let name = format!("timer-{failed}-{refuse}");
                    let action = format!("inject{failed}{refuse}");
                    controls.push_str(&format!(
                        "      input value=\"\" input={action} testId=\"{name}\" aria-label=\"{name}\"\n"
                    ));
                    timer_actions.push_str(&format!(
                        "  action {action}(v: string)\n    match parseNumber(v)\n      case some(n)\n        configure(n, {failed}, {refuse})\n      case none\n        configure(0, {failed}, true)\n"
                    ));
                }
            }
        }
        let parsed = parse(&format!("component Controls\n{timer_actions}{controls}"))
            .map_err(|error| format!("{error:?}"))?;
        let mut probe = parsed.components.into_iter().next().expect("controls root");
        root.actions.append(&mut probe.actions);
        let [Node::Element { children, .. }] = root.view.as_mut_slice() else {
            return Err("Mount the fixture controls in the counterpart's single root".into());
        };
        children.append(&mut probe.view);

        let checked = contract_types::check(&file, contract_lower::tags::style)
            .map_err(|error| format!("{error:?}"))?;
        let analysis = contract_analyze::check(&checked).map_err(|error| format!("{error:?}"))?;
        let plan = contract_lower::lower(&checked, &analysis, None)
            .map_err(|error| format!("{error:?}"))?;
        Ok(Self {
            app,
            host: prepared.host(),
            plan: plan.encode(),
            foreign: Prepared::compile(Fixture::RetiredReply)?.plan().encode(),
        })
    }

    pub fn subject(&self, mode: PressMode) -> Subject<'_> {
        Subject::open(
            self,
            mode,
            open,
            Some(SessionLifecycle::post_session_activity),
        )
    }

    pub fn clock_subject(&self, mode: PressMode) -> Subject<'_, ClockOnly> {
        Subject::open(self, mode, open_clock, None)
    }

    pub fn subject_with<E: Boundary>(
        &self,
        mode: PressMode,
        build: fn(&[u8], u64) -> E,
    ) -> Subject<'_, E> {
        Subject::open(self, mode, build, None)
    }
}
