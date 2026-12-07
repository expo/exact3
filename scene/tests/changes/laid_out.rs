//! A screen laid out by the kernel, which the interim engine does not do: a scroller of
//! rows, the first of which grows when pressed, moving every row below it.
use super::{Check, Seed};
use exact_kernel::{Kernel, Offer};
use exact_runner::runner::Event as Raw;
use exact_runner::{DataError, DataSource, Runner};
use exact_scene::*;

const APP: &str = r#"component Rows
  state first = "Short"
  action grow
    first = "A much longer first row, which wraps onto several lines"
  view
    column width="100%" height="100%"
      scroll height=120 width="100%" testId="rows"
        column
          button press=grow appearance="none" testId="row-1"
            text first
          button press=grow appearance="none" testId="row-2"
            text "Second"
          button press=grow appearance="none" testId="row-3"
            text "Third"
          button press=grow appearance="none" testId="row-4"
            text "Fourth"
"#;

pub struct NoData;
impl DataSource for NoData {
    fn query(
        &mut self,
        name: &str,
        _: &[exact_plan::Value],
    ) -> Result<exact_plan::Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }
}

pub struct Screen {
    pub runner: Runner<NoData>,
}

impl Screen {
    pub fn boot() -> Self {
        let plan = contract::compile(APP).expect("the fixture compiles");
        let kernel = Kernel::with_monospace();
        let runner = Runner::boot(plan, NoData, kernel, Default::default(), "/");
        let mut screen = Self { runner: runner.expect("the fixture boots") };
        screen.lay_out();
        screen
    }

    fn lay_out(&mut self) {
        for root in self.runner.roots() {
            let offer = Offer::definite(160., 400.);
            self.runner.kernel_mut().compute_layout(root, offer).expect("layout");
        }
    }

    pub fn node(&self, test_id: &str) -> u32 {
        let kernel = self.runner.kernel();
        let key = kernel.find_first_by_test_id(test_id).expect("the test id is shown");
        kernel.node_by_key(key).expect("live").id
    }

    pub fn press(&mut self, test_id: &str) {
        let node = self.node(test_id);
        self.runner.dispatch(node, Raw::Press).expect("the press commits");
        self.lay_out();
    }

    pub fn walk(&self) -> Tables {
        let site = |node: u32| self.runner.site_of(node).map(|(site, _)| site.0);
        let facts = Facts { site: Some(&site), ..Facts::default() };
        walk(self.runner.kernel(), &facts).expect("the fixture walks")
    }
}

/// Boot, press the first row, and press it again (which changes nothing).
pub fn run(seed: Seed) -> Check {
    let mut screen = Screen::boot();
    let mut check = Check::new(seed);
    check.turn(screen.walk());
    screen.press("row-1");
    check.turn(screen.walk());
    screen.press("row-1");
    check.turn(screen.walk());
    check
}

#[test]
fn a_hit_lands_on_the_applied_revision_and_the_live_scroll_offset() {
    let mut screen = Screen::boot();
    let mut check = Check::new(Seed::Unseeded);
    check.turn(screen.walk());
    let (rows, second) = (screen.node("rows"), screen.node("row-2"));
    let at = |check: &Check, node: u32| {
        let item = check.snapshot().item(node).expect("published");
        (item.node.y, item.node.height)
    };
    let (before, _) = at(&check, second);
    let column = check.snapshot().parent(second).expect("the row is in the column");
    assert_eq!(check.snapshot().parent(column), Some(rows));
    let still = |_| (0., 0.);
    // Row two's top edge, in the screen's space: the scroller and its column start at 0.
    assert_eq!(check.snapshot().hit(4., before + 1., &still), Some(second));
    screen.press("row-1");
    check.turn(screen.walk());
    assert_eq!(check.refused, None);
    let (after, height) = at(&check, second);
    assert!(after > before, "the second row moved down: {before} to {after}");
    assert!(height > 0.);
    assert_ne!(check.snapshot().hit(4., before + 1., &still), Some(second));
    assert_eq!(check.snapshot().hit(4., after + 1., &still), Some(second));
    // Scrolled by the platform, the row is hit where it shows, not where it was laid out.
    let scrolled = |node| if node == rows { (0., after) } else { (0., 0.) };
    assert_eq!(check.snapshot().hit(4., 1., &scrolled), Some(second));
    let hit = check.snapshot().hit(4., after + 1., &scrolled);
    assert_ne!(hit, Some(second), "where the row was laid out is another row now");
    let sites = check.snapshot().tables().sides.sites.len();
    assert!(sites > 0, "development facts reach the records");
}

#[test]
fn a_font_size_is_published_only_where_an_author_wrote_one() {
    let app = "component Sizes\n  view\n    column\n      text \"body\"\n      column font-size=30\n        text \"big\"\n";
    let mut runner = Runner::boot(
        contract::compile(app).unwrap(),
        NoData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    runner.set_root_font_size(17.).unwrap();
    let tables = walk(runner.kernel(), &Facts::default()).unwrap();
    let text =
        |t: &str| tables.sides.texts.iter().find(|(_, (_, s))| s == t).map(|(k, _)| *k).unwrap();
    assert_eq!(tables.sides.fonts.get(&text("big")).map(|(f, _)| f.size), Some(30.));
    assert!(
        !tables.sides.fonts.contains_key(&text("body")),
        "the platform's body size is not a fact of the record"
    );
}

fn boot(app: &str) -> Runner<NoData> {
    let plan = contract::compile(app).expect("the fixture compiles");
    Runner::boot(plan, NoData, Kernel::with_monospace(), Default::default(), "/").expect("boots")
}

#[test]
fn a_whole_snapshot_of_the_core_tables_refuses_a_fact_it_leaves_out() {
    let plain = boot("component A\n  view\n    text \"plain\"\n");
    assert!(Revision::after(plain.kernel(), 1, 0).is_ok());
    let labelled = boot("component A\n  view\n    text \"x\" aria-label=\"Named\"\n");
    let refusal = Revision::after(labelled.kernel(), 1, 0).unwrap_err();
    assert!(refusal.contains("Label row, which these tables leave out"), "{refusal}");
}

#[test]
fn hello_keeps_the_core_scene_bytes() {
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_engine_api::{Engine, Metrics, StyledPlatform, Viewport};

    struct Measure;
    impl StyledPlatform for Measure {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let width = match r.width {
                exact_scene::text::AxisOffer::Definite(w) => w,
                exact_scene::text::AxisOffer::MinContent => 0.,
                exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
            };
            let size = r.runs[0].style.font_size;
            Metrics { width: width.min(100.), height: size, baseline: size }
        }
    }
    impl exact_kernel::TextMeasurer for Measure {
        fn measure(
            &mut self,
            r: &exact_kernel::TextMeasureRequest<'_>,
        ) -> exact_kernel::TextMetrics {
            let width = match r.width {
                exact_kernel::AxisOffer::Definite(w) => w,
                exact_kernel::AxisOffer::MinContent => 0.,
                exact_kernel::AxisOffer::MaxContent => f32::INFINITY,
            };
            let size = r.runs[0].style.font_size;
            exact_kernel::TextMetrics {
                width: width.min(100.),
                height: size,
                first_baseline: Some(size),
                pending: false,
            }
        }
    }
    let plan = contract::compile(include_str!("../../../apps/hello/app.contract")).unwrap();
    let mut engine = CoreEngine::new(
        plan.clone(),
        7,
        HostInputs {
            viewport: Viewport { width: 390., height: 844., font: 17. },
            platform: Box::new(Measure),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    engine.open("/").unwrap();
    let published = engine.take_revision().unwrap().unwrap();
    let mut runner =
        Runner::boot(plan, NoData, Kernel::new(Box::new(Measure)), Default::default(), "/")
            .unwrap();
    runner.set_root_font_size(17.).unwrap();
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
    }
    let mut core = Revision::after(runner.kernel(), 7, 0).unwrap();
    core.header.generation = published.header.generation;
    assert_eq!(serde_json::to_vec(&published).unwrap(), serde_json::to_vec(&core).unwrap());
}

/// The kernel gives a replaced item a new node: a tap aimed at the old row before its turn
/// resolves to nothing.
#[test]
fn a_row_rebound_between_a_tap_and_its_turn_is_refused() {
    let app = "component A\n  state n = 0\n  state items = [\"a\", \"b\"]\n  action swap\n    let was = n\n    n = n + 1\n    items = [`x${was}`, \"b\"]\n  view\n    column\n      button press=swap testId=\"go\"\n        text \"go\"\n      for i in items key=i\n        button press=swap testId=`row-${i}`\n          text i\n";
    let mut runner = boot(app);
    let mut check = Check::new(Seed::Unseeded);
    check.turn(walk(runner.kernel(), &Facts::default()).unwrap());
    let kernel = runner.kernel();
    let row = kernel.node_by_key(kernel.find_first_by_test_id("row-a").unwrap()).unwrap();
    let target = Target::new(check.snapshot().header.revision, row.id, row.key.generation);
    assert_eq!(check.snapshot().resolve(&target), Ok(row.id));
    let go = kernel.node_by_key(kernel.find_first_by_test_id("go").unwrap()).unwrap().id;
    runner.dispatch(go, Raw::Press).expect("the swap commits");
    check.turn(walk(runner.kernel(), &Facts::default()).unwrap());
    assert_eq!(check.refused, None);
    let refusal = check.snapshot().resolve(&target).unwrap_err();
    assert!(refusal.contains("is gone"), "{refusal}");
}
