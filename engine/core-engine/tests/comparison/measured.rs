//! A second run whose text measurer answers from the resolved weight, family and leading,
//! as a shipping host's does, given to both engines.
use super::generated::Tally;
use super::*;
use exact_scene::text::{AxisOffer, Measurement};

struct Styled;

impl exact_scene::text::StyledPlatform for Styled {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let text: String = request.runs.iter().map(|r| r.text.as_ref()).collect();
        let style = &request.runs[0].style;
        let width = match request.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => {
                text.split_whitespace()
                    .map(|word| word.chars().count())
                    .max()
                    .unwrap_or(0) as f32
                    * style.font_size
                    * 0.6
                    * weight_factor(style)
            }
            AxisOffer::MaxContent => f32::INFINITY,
        };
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
    let interim = Interim::from_styled_plan(
        &plan.encode(),
        7,
        Box::new(Styled),
        VIEWPORT,
        reference_links(),
    )
    .map_err(|e| format!("interim constructor: {e}"))?;
    Ok((
        Host::new(core, plan),
        Host::new(field_policy(interim, plan), plan),
    ))
}

fn styled(name: &str, plan: &Plan, seed: bool, tally: &mut Tally) {
    use super::generated::Outcome;
    match exact_core_link::admit(plan) {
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
            for (name, _) in super::ledger::census_plans() {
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
                ("shrinking word", "component App\n  view\n    row width=100 height=30\n      text \"longword short\"\n      view width=70\n".into()),
                ("shrinking weighted word", "component App\n  view\n    row width=100 height=30\n      text \"longword short\" font-weight=700\n      view width=70\n".into()),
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

#[test]
fn a_computed_edit_remeasures_the_resolved_run_and_paragraph() {
    struct ParagraphMeasure;
    impl exact_scene::text::StyledPlatform for ParagraphMeasure {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let mut m = Styled.measure(r);
            // Both inputs may change the host's line metrics. A missing invalidation
            // therefore changes the published position of the following sibling.
            m.height += r.paragraph.text_align as u8 as f32 + r.paragraph.direction as u8 as f32;
            m
        }
    }
    for (attr, old, new) in [
        ("font-weight", "400", "700"),
        ("font-size", "16", "24"),
        ("text-align", "\"left\"", "\"center\""),
        ("direction", "\"ltr\"", "\"rtl\""),
    ] {
        let source=format!("component App\n  state v = {old}\n  action edit\n    v = {new}\n  view\n    column width=96\n      view {attr}=v\n        text \"a long paragraph with several words that wrap\"\n        text \"following\"\n      button \"Edit\" press=edit testId=\"edit\"\n");
        let p = contract::compile(&source).unwrap();
        let mut h = measured();
        h.platform = Box::new(ParagraphMeasure);
        let mut a = Host::new(CoreEngine::new(&p, 7, h).unwrap(), &p);
        let mut b = Host::new(
            Interim::from_styled_plan(
                &p.encode(),
                7,
                Box::new(ParagraphMeasure),
                VIEWPORT,
                reference_links(),
            )
            .unwrap(),
            &p,
        );
        let mut run = Run::default();
        open(&mut run, &mut a, &mut b);
        super::super::styles::press(&mut a, "edit");
        super::super::styles::press(&mut b, "edit");
        run.checkpoint("edit", &mut a, &mut b);
        assert!(run.class() < 2, "{attr}: {:?} {:?}", run.other, run.summed);
    }
}
