//! Admission unit tests for compiled-once components (`contract/lower/src/components.rs`).

use super::*;
use std::time::Instant;

fn admission_work(components: usize, calls: usize, repetitions: usize) -> AdmissionWork {
    let mut source = String::from("component App\n  view\n    column\n");
    for i in 0..components {
        for gap in 1..=calls {
            source += &format!("      Badge{i}(gap={gap})\n");
        }
    }
    for i in 0..components {
        source += &format!(
            "component Badge{i}\n  props\n    gap: number\n  view\n    text \"Badge\" margin-top=gap\n"
        );
    }
    let file = contract_syntax::parse(&source).unwrap();
    let checked = contract_types::check(&file, crate::is_module_tag).unwrap();
    assert_eq!(checked.expanded.instances.len(), 1 + components * calls);
    let mut work = AdmissionWork::default();
    let start = Instant::now();
    for _ in 0..repetitions {
        let prepared = prepare(&checked, false, &mut work);
        assert_eq!(
            prepared.as_ref().map(|p| p.defs.len()),
            (calls >= 2).then_some(components)
        );
    }
    println!(
        "{components} components with {calls} calls each: {work:?} in {:?}",
        start.elapsed()
    );
    work
}

fn bounded(work: &AdmissionWork, expanded_nodes: usize, has_candidates: bool) -> bool {
    work.walks == usize::from(has_candidates)
        && work.nodes == if has_candidates { expanded_nodes } else { 0 }
}

#[test]
fn expanded_style_admission_walks_at_most_once() {
    for components in [8, 64] {
        for calls in [1, 2] {
            let expanded_nodes = 1 + components * calls;
            assert!(bounded(
                &admission_work(components, calls, 1),
                expanded_nodes,
                calls == 2
            ));
        }
    }
}

fn designed(source: &str, design: Option<&str>) -> contract_syntax::File {
    let mut file = contract_syntax::parse(source).unwrap();
    file.design = design.map(|text| contract_syntax::DesignSource {
        path: "app.forma".into(),
        home: "app.forma".into(),
        text: text.into(),
        source_id: 1,
        bindable: false,
        package: None,
        root: None,
    });
    file
}

/// The components admission keeps compiled once, and its work.
fn kept(file: &contract_syntax::File) -> (Vec<String>, AdmissionWork) {
    let checked = contract_types::check(file, crate::is_module_tag).unwrap();
    let mut work = AdmissionWork::default();
    let prepared = prepare(&checked, false, &mut work);
    let kept = prepared.map_or_else(Vec::new, |p| {
        p.defs
            .into_keys()
            .map(|(name, ctx)| ctx.def_name(&name))
            .collect()
    });
    (kept, work)
}

const CHOOSING: &str = "component App\n  view\n    column\n      Badge(on=true)\n      Badge(on=false)\ncomponent Badge\n  props\n    on: bool\n  view\n    text \"Badge\" color=(on ? \"ink\" : \"accent\") margin-top=(on ? \"pad\" : \"4px\") -exact-mode=(on ? \"density=compact\" : \"density=roomy\")\n";
const CHOOSING_DESIGN: &str = "forma app\n\naxes\n  density = compact | roomy\n\ntheme\n  ink = #112233\n  accent = #445566\n  pad = 8px\n";
const OTHER_DESIGN: &str =
    "forma other\n\naxes\n  size = small | large\n\ntheme\n  gap.big = 24px\n";

#[test]
fn a_component_choosing_its_designs_tokens_and_modes_stays_compiled_once() {
    let file = designed(CHOOSING, Some(CHOOSING_DESIGN));
    assert_eq!(kept(&file).0, ["Badge"]);
    // Another design bound in its own context changes nothing for `file`.
    let other = designed(
        "component App\n  view\n    text \"x\"\n",
        Some(OTHER_DESIGN),
    );
    let mut other_cx = crate::cx::LowerCx::default();
    crate::theme::bind_axes(&mut other_cx, &other);
    let _scope = crate::theme::lint_scope(&mut other_cx, &other);
    assert_eq!(kept(&file).0, ["Badge"]);
}

#[test]
fn admission_reads_no_measures_an_earlier_design_left() {
    let source = "component App\n  view\n    column\n      Badge(on=true)\n      Badge(on=false)\ncomponent Badge\n  props\n    on: bool\n  view\n    text \"Badge\" margin-top=(on ? \"gap.big\" : \"4px\")\n";
    let file = designed(source, None);
    assert!(kept(&file).0.is_empty());
    let other = designed(
        "component App\n  view\n    text \"x\"\n",
        Some(OTHER_DESIGN),
    );
    let mut other_cx = crate::cx::LowerCx::default();
    let _scope = crate::theme::lint_scope(&mut other_cx, &other);
    assert!(crate::theme::measure_named(&other_cx, "gap.big").is_some());
    assert!(kept(&file).0.is_empty());
    let mut file_cx = crate::cx::LowerCx::default();
    let _none = crate::theme::lint_scope(&mut file_cx, &file);
    assert!(crate::theme::measure_named(&file_cx, "gap.big").is_none());
}

#[test]
fn admission_folds_the_design_only_for_a_shared_component() {
    let fonts = "font \"Bundled\"\n  400 = \"assets/fixture.ttf\"\n";
    let once = format!("{fonts}component App\n  view\n    column\n      Badge(weight=400)\n      Other()\ncomponent Badge\n  props\n    weight: number\n  view\n    text \"Badge\" font-weight=weight\ncomponent Other\n  view\n    text \"Other\"\n");
    let (kept_once, work) = kept(&designed(&once, Some(CHOOSING_DESIGN)));
    assert!(kept_once.is_empty());
    assert_eq!(work.foldings, 0);
    let shared = once.replace("      Other()\n", "      Badge(weight=700)\n");
    let (_, work) = kept(&designed(&shared, Some(CHOOSING_DESIGN)));
    assert_eq!(work.foldings, 1);
}

#[test]
fn a_repeated_expanded_style_admission_walk_exceeds_its_bound() {
    for components in [8, 64] {
        let work = admission_work(components, 2, 2);
        assert_eq!(work.walks, 2);
        assert!(!bounded(&work, 1 + components * 2, true));
    }
}
