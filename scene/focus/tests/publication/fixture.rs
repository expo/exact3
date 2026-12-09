use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Engine, Event, Measurement, Metrics, StyledPlatform, Verdict, Viewport};
use exact_kernel::Kernel;

struct Mono;
impl StyledPlatform for Mono {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let size = r.runs.first().map_or(16., |run| run.style.font_size);
        Metrics::new(40., size * 1.25, size * 0.75)
    }
}

pub(super) struct Fixture {
    pub(super) engine: Option<CoreEngine>,
    kernel: Kernel,
}

impl Fixture {
    pub(super) fn kernel(&self) -> &Kernel {
        &self.kernel
    }
    pub(super) fn kernel_mut(&mut self) -> &mut Kernel {
        &mut self.kernel
    }
    #[allow(dead_code)]
    pub(super) fn press(&mut self, test_id: &str) -> Verdict {
        let engine = self.engine.as_mut().expect("live CoreEngine");
        let node = engine.style_snapshot().unwrap().find_by_test_id(test_id).unwrap();
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        engine.run()
    }
}

pub(super) fn boot(source: &str) -> Fixture {
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    let host = HostInputs {
        viewport: Viewport { width: 390., height: 844., font: 16. },
        platform: Box::new(Mono),
        column: exact_kernel::style::metrics::column(),
    };
    if let Ok(mut engine) = CoreEngine::new(plan.clone(), 1, host) {
        engine.open("/").unwrap();
        let kernel = engine.style_snapshot().unwrap().into_kernel();
        return Fixture { engine: Some(engine), kernel };
    }
    let kernel = exact_core_engine::project_static_kernel(&plan).unwrap();
    Fixture { engine: None, kernel }
}

pub(super) fn id(kernel: &Kernel, test: &str) -> u32 {
    kernel
        .node_by_key(kernel.find_first_by_test_id(test).unwrap_or_else(|| panic!("{test}")))
        .unwrap()
        .id
}
