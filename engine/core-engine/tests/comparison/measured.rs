//! A second run whose text measurer answers from the resolved weight, family and leading,
//! as a shipping host's does, given to both engines.
use super::generated::Tally;
use super::*;
use exact_scene::text::{AxisOffer, Measurement};

struct Styled;

impl exact_scene::text::StyledPlatform for Styled {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let text: String = request.runs.iter().map(|r| r.text.as_ref()).collect();
        let width = match request.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        let style = &request.runs[0].style;
        let size = style.font_size;
        // The size-only answer, widened by weight and by family and given the leading.
        let plain = Measurer.measure(&text, size, width / weight_factor(style));
        let lines = plain.height / (size * 1.2);
        let leading = style.line_height.unwrap_or(size * 1.2);
        let family = if style.font_family == 0 { 1. } else { 1.1 };
        Metrics::new(
            (plain.width * weight_factor(style) * family).min(width),
            leading * lines,
            plain.baseline,
        )
    }
}

fn weight_factor(style: &exact_scene::text::ResolvedStyle) -> f32 {
    f32::from(style.font_weight.max(1)) / 400.
}

/// The seed: a core whose request loses the resolved weight and leading.
struct Unstyled;
impl exact_scene::text::StyledPlatform for Unstyled {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let runs: Vec<_> = request
            .runs
            .iter()
            .map(|run| {
                let mut run = run.clone();
                run.style.font_weight = 400;
                run.style.line_height = None;
                run
            })
            .collect();
        Styled.measure(&Measurement {
            runs: &runs,
            ..request.clone()
        })
    }
}

fn styled_pair(plan: &Plan, seed: bool) -> Result<(Host<CoreEngine<'_>>, Host<Interim>), String> {
    let platform: Box<dyn exact_scene::text::StyledPlatform> = if seed {
        Box::new(Unstyled)
    } else {
        Box::new(Styled)
    };
    let host = exact_core_engine::HostInputs {
        viewport: VIEWPORT,
        platform,
        column: exact_kernel::style::metrics::column(),
    };
    let core = CoreEngine::new(plan, 7, host).map_err(|e| format!("core constructor: {e}"))?;
    let interim =
        Interim::from_styled_plan(&plan.encode(), 7, Box::new(Styled), VIEWPORT, Links::ALL)
            .map_err(|e| format!("interim constructor: {e}"))?;
    Ok((Host::new(core, plan), Host::new(interim, plan)))
}

fn styled(name: &str, plan: &Plan, seed: bool, tally: &mut Tally) {
    use super::generated::Outcome;
    match exact_core_plan::admit(plan) {
        Ok(a) if a.missing.is_empty() => {}
        Ok(a) => {
            let keys: Vec<_> = a.missing.keys().cloned().collect();
            return tally.note(name, Outcome::Refused(keys.join(" ")));
        }
        Err(e) => return tally.note(name, Outcome::Refused(e)),
    }
    let mut run = Run::default();
    match styled_pair(plan, seed) {
        Ok((mut core, mut interim)) => open(&mut run, &mut core, &mut interim),
        Err(e) => run.difference("construct", e),
    }
    tally.note(name, Outcome::Ran(run));
}

#[test]
fn admitted_text_measures_alike_under_a_measurer_that_sees_style() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            let mut plans = Vec::new();
            for (name, _) in census_plans() {
                let (app, entry) = name.rsplit_once('/').unwrap();
                let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../apps")
                    .join(app);
                if entry != "app" && !entry.ends_with(".contract") {
                    continue;
                }
                let file = if entry == "app" { "app.contract" } else { entry };
                let plan = contract::compile_path(&dir.join(file)).unwrap();
                plans.push((name.clone(), plan));
            }
            let long = "words that wrap across the line at this weight and size";
            let sources = [
                ("heading", format!("component App\n  view\n    h1 \"{long}\"\n")),
                ("weight", format!("component App\n  view\n    text \"{long}\" font-weight=700\n")),
                ("inherited weight", format!("component App\n  view\n    view font-weight=600\n      text \"{long}\"\n")),
                ("named size", format!("component App\n  view\n    text \"{long}\" font-size=\"-exact-headline\"\n")),
                ("plain", format!("component App\n  view\n    text \"{long}\" font-size=14\n")),
            ];
            for (name, source) in sources {
                plans.push((name.into(), contract::compile(&source).unwrap()));
            }
            let mut tally = Tally::default();
            let mut seeded = Tally::default();
            for (name, plan) in &plans {
                styled(name, plan, false, &mut tally);
                styled(name, plan, true, &mut seeded);
            }
            let mut failures = tally.check("styled-measurer", 12);
            // A request without the resolved weight and leading wraps the weighted text
            // differently, and the comparison must say so.
            let caught: Vec<_> = seeded.differ.iter().map(|d| d.split('\t').next().unwrap()).collect();
            println!("seed refused on {caught:?}");
            for expected in ["web-fixture/form/items/app", "heading", "weight", "inherited weight"] {
                if !caught.contains(&expected) {
                    failures.push(format!("the unstyled seed passed on {expected}"));
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        })
        .unwrap()
        .join()
        .unwrap();
}
