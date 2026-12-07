//! Compare declarations at their host boundary. A refused app contributes no agreement
//! to any field it uses, even when one of its declarations runs in isolation.
use super::*;
#[path = "app_style_rows.rs"]
mod app_style_rows;
#[path = "box_fields.rs"]
mod box_fields;
#[path = "style_literals.rs"]
mod style_literals;
use exact_kernel::StyleId;
use exact_plan::BindingKind;
use std::collections::BTreeSet;

fn class(outcome: &generated::Outcome) -> usize {
    match outcome {
        generated::Outcome::Ran(r) if !r.refused => r.class(),
        generated::Outcome::Ran(_) | generated::Outcome::Refused(_) => 3,
        generated::Outcome::Uncompiled => unreachable!(),
    }
}

fn show(counts: &[usize]) -> String {
    counts
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join("/")
}

fn plan_keys(census: &str) -> Vec<(&str, &str)> {
    census
        .lines()
        .filter_map(|row| row.strip_prefix("plan\t"))
        .map(|row| {
            let mut cols = row.split('\t');
            (cols.next().unwrap(), cols.next().unwrap())
        })
        .collect()
}

fn check_plan_keys(selected: &[(&str, &str)], common: &[(&str, &str)]) -> Result<(), String> {
    let selected_set: BTreeSet<_> = selected.iter().copied().collect();
    let common_set: BTreeSet<_> = common.iter().copied().collect();
    if selected_set == common_set
        && selected.len() == selected_set.len()
        && common.len() == common_set.len()
    {
        return Ok(());
    }
    Err(format!(
        "catalogue plan keys: {} rows ({} unique), {} expected ({} unique), missing {:?}, extra {:?}",
        selected.len(),
        selected_set.len(),
        common.len(),
        common_set.len(),
        common_set.difference(&selected_set).collect::<Vec<_>>(),
        selected_set.difference(&common_set).collect::<Vec<_>>(),
    ))
}

#[test]
fn catalogue_coverage_refuses_a_missing_or_repeated_plan() {
    let common = plan_keys(ledger::source_plan_census());
    let mut selected = common.clone();
    let missing = selected
        .iter()
        .position(|key| *key == ("chronobounce", "app"))
        .unwrap();
    selected.remove(missing);
    let error = check_plan_keys(&selected, &common).unwrap_err();
    assert!(error.contains(r#"missing [("chronobounce", "app")]"#));
    selected.push(selected[0]);
    assert!(check_plan_keys(&selected, &common).is_err());

    let mut repeated = common.clone();
    repeated.push(repeated[0]);
    let error = check_plan_keys(&repeated, &common).unwrap_err();
    assert!(error.contains(&format!("rows ({} unique)", common.len())));
}

#[test]
fn every_app_style_field_has_a_count_of_whole_plans() {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut fields = BTreeMap::<&str, style_literals::HostCounts>::new();
    let mut totals = [0; 4];
    let mut reads = BTreeMap::new();
    let mut literals = BTreeSet::new();
    let mut gaps = BTreeMap::new();
    let mut differs = BTreeMap::<_, Vec<_>>::new();
    let mut app_differences = Vec::new();
    let common = plan_keys(ledger::source_plan_census());
    check_plan_keys(&plan_keys(ledger::plan_census()), &common).unwrap();
    let plans: Vec<_> = common
        .iter()
        .map(|&(app, entry)| {
            let p = ledger::compile_entry(&apps, app, entry);
            for b in p.bindings.iter().filter(|b| b.kind == BindingKind::Style) {
                if let Some(v) = style_literals::Literal::read(&p, &b) {
                    literals.insert((b.id, b.written, v));
                }
            }
            (format!("{app}/{entry}"), p)
        })
        .collect();
    let mut alternatives = BTreeMap::<_, Vec<_>>::new();
    for (id, _, form) in &literals {
        let group = alternatives.entry(*id).or_default();
        if !group.contains(form) {
            group.push(form.clone());
        }
    }
    for (name, plan) in plans {
        let used: BTreeSet<_> = plan
            .bindings
            .iter()
            .filter(|b| b.kind == BindingKind::Style)
            .map(|b| StyleId::from_bit(u32::from(b.id)).unwrap())
            .collect();
        let outcome = generated::compiled(plan.clone(), 0, &[]);
        let c = class(&outcome);
        totals[c] += 1;
        let paired = if c != 3 {
            app_style_rows::observe(&plan, &mut reads).unwrap_or_else(|e| panic!("{name}: {e}"))
        } else {
            BTreeMap::new()
        };
        let scene = (c != 3).then(|| style_literals::scene(&plan)).flatten();
        let reason = match &outcome {
            generated::Outcome::Refused(keys) => keys.split_whitespace().next().map(str::to_owned),
            generated::Outcome::Ran(run) => run.past_detail(),
            _ => None,
        }
        .map(|r| format!("{name} {}", r.replace('\t', " ")));
        if c == 2 {
            app_differences.push(reason.clone().unwrap());
        }
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        for id in used {
            let field = id.name();
            let witnessed = paired.get(&id).is_some_and(|bindings| {
                style_literals::witnessed(
                    &plan,
                    scene.as_ref(),
                    bindings,
                    alternatives.get(&(id as u16)).map_or(&[], Vec::as_slice),
                )
            });
            fields.entry(field).or_default()[if c == 3 || witnessed { c } else { 4 }] += 1;
            if c == 2 && witnessed {
                differs.entry(field).or_default().push(name.clone());
            }
            if c == 3 {
                let own = [format!("style.{field}"), format!("value.style.{field}")]
                    .into_iter()
                    .find(|k| missing.contains_key(k));
                let candidate = own.map_or_else(
                    || {
                        (
                            1,
                            reason
                                .clone()
                                .unwrap_or_else(|| format!("{name} refused at boot")),
                        )
                    },
                    |k| (0, format!("{name} {k}")),
                );
                let current = gaps.entry(field).or_insert_with(|| candidate.clone());
                if candidate.0 < current.0 {
                    *current = candidate;
                }
            }
        }
    }
    let probes = style_literals::compare(literals, &alternatives);
    let mut table=String::from("field\tapp equal/unit/differ/refuse/unobserved\tliteral equal/unit/differ/refuse/unobserved\tliteral read equal/differ/unobserved\tapp declaration read equal/differ/unobserved\tfirst refusal\tdiffering apps with a host witness\tdiffering literals and scene differences\n");
    for (field, counts) in &fields {
        let empty = style_literals::Probe::default();
        let probe = probes.get(field).unwrap_or(&empty);
        writeln!(
            table,
            "{field}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            show(counts),
            show(&probe.host),
            show(&probe.typed),
            show(reads.get(field).unwrap_or(&[0; 3])),
            gaps.get(field).map_or("-", |(_, g)| g.as_str()),
            differs
                .get(field)
                .map_or_else(|| "-".into(), |v| v.join(", ")),
            if probe.differences.is_empty() {
                "-".into()
            } else {
                probe.differences.join(" / ")
            }
        )
        .unwrap();
    }
    writeln!(
        table,
        "# whole plans equal/unit/differ/refuse\t{}",
        show(&totals)
    )
    .unwrap();
    for detail in app_differences {
        writeln!(table, "# differing plan\t{detail}").unwrap();
    }
    let catalogue = exact_core_plan::CATALOGUE;
    let suffix = if catalogue == "-native" && cfg!(exact_typography) {
        "-typography"
    } else {
        catalogue
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(format!("app-styles{suffix}.tsv"));
    if let Some(out) = std::env::var_os("EXACT_CORE_STYLE_COUNTS") {
        let out = Path::new(&out);
        let fix = "write the candidate to a separate file";
        assert_ne!(out, fixture, "{fix}");
        if let Ok(existing) = fixture.canonicalize() {
            assert_ne!(out.canonicalize().ok(), Some(existing), "{fix}");
        }
        std::fs::write(out, &table).unwrap();
    }
    let recorded = match suffix {
        "" => include_str!("../app-styles.tsv"),
        "-native" => include_str!("../app-styles-native.tsv"),
        "-fields" => include_str!("../app-styles-fields.tsv"),
        "-images" => include_str!("../app-styles-images.tsv"),
        "-typography" => include_str!("../app-styles-typography.tsv"),
        _ => panic!("missing app-style ledger for {suffix}"),
    };
    ledger::check_ledger(&table, recorded).unwrap();
    assert_eq!(fields.len(), 97);
    assert_eq!(totals.iter().sum::<usize>(), common.len());
}

/// Make the change observable even when a parent would otherwise stretch the box.
/// Probe the authored alternatives in both directions, and include a net-equal edit.
fn changing(attribute: &str, first: &str, next: &str) -> String {
    let size = if attribute == "width" {
        ""
    } else {
        " width=80"
    };
    let height = if attribute == "height" {
        ""
    } else {
        " height=50"
    };
    let pad = if attribute.starts_with("padding") {
        ""
    } else {
        " padding=4"
    };
    format!("component App\n  state wide = false\n  action edit(v: string)\n    wide = v != \"1\"\n  view\n    column width=240 align-items=\"start\"\n      view {attribute}=(wide ? {next} : {first}){size}{height}{pad} testId=\"box\"\n        view width=8 height=6\n      text \"edit\" testId=\"label\" input=edit\n")
}

#[test]
fn finite_box_declarations_drive_the_same_frames_through_each_edit() {
    let mut failures = Vec::new();
    for (attr, a, b) in [
        ("width", "64", "91"),
        ("height", "50", "34"),
        ("min-width", "100", "140"),
        ("max-width", "40", "60"),
        ("min-height", "56", "70"),
        ("max-height", "30", "40"),
        ("padding-left", "4", "10"),
        ("padding-right", "0", "7"),
        ("padding-top", "2", "8"),
        ("padding-bottom", "3", "13"),
        ("margin-left", "0", "9"),
        ("margin-right", "0", "3"),
        ("margin-top", "0", "6"),
        ("margin-bottom", "4", "12"),
        ("row-gap", "4", "12"),
        ("column-gap", "2", "8"),
        ("flex-direction", "\"row\"", "\"column\""),
        ("flex-wrap", "\"wrap\"", "\"nowrap\""),
        ("justify-content", "\"center\"", "\"end\""),
        ("align-content", "\"start\"", "\"center\""),
        ("align-items", "\"center\"", "\"start\""),
        ("align-self", "\"start\"", "\"center\""),
        ("border-left-style", "\"none\"", "\"solid\""),
        ("border-right-style", "\"none\"", "\"dashed\""),
        ("border-top-style", "\"none\"", "\"inset\""),
        ("border-bottom-style", "\"none\"", "\"dotted\""),
        ("border-left-width", "1", "3"),
        ("border-right-width", "2", "4"),
        ("border-top-width", "1", "5"),
        ("border-bottom-width", "0", "2"),
        ("flex-grow", "0", "1"),
        ("flex-shrink", "0", "1"),
        ("flex-basis", "20", "42"),
        ("box-sizing", "\"content-box\"", "\"border-box\""),
        ("appearance", "\"none\"", "\"auto\""),
    ] {
        let source = changing(attr, a, b);
        match generated::outcome(&source, 3) {
            generated::Outcome::Ran(r) if r.class() <= 1 => {
                if let Err(e) = box_fields::compare(attr, &source, false) {
                    failures.push(e);
                } else if box_fields::compare(attr, &source, true).is_ok() {
                    failures.push(format!("{attr}: an edit withheld from its row passed"));
                }
            }
            generated::Outcome::Ran(r) => {
                failures.push(format!("{attr}: {:?} {:?}", r.other, r.summed))
            }
            generated::Outcome::Refused(e) => failures.push(format!("{attr}: {e}")),
            generated::Outcome::Uncompiled => {
                failures.push(format!("{attr}: {:?}", contract::compile(&source).err()))
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn fixed_paint_follows_each_corner_and_edge_on_a_resized_box() {
    let mut failures = Vec::new();
    for (name, decl) in [
        ("background", "background-color=\"light-dark(#123456, #abcdef)\""),
        ("transparent", "background-color=\"transparent\""),
        ("corners", "border-top-left-radius=2 border-top-right-radius=\"25%\" border-bottom-right-radius=5 border-bottom-left-radius=\"50%\""),
        ("edges", "border-style=\"solid\" border-width=2 border-top-color=\"#112233\" border-right-color=\"#223344\" border-bottom-color=\"#334455\" border-left-color=\"#445566\""),
    ] {
        let src = changing("width", "64", "92").replace("testId=\"box\"", &format!("{decl} testId=\"box\""));
        match generated::outcome(&src, 3) {
            generated::Outcome::Ran(run) if run.class() <= 1 => {}
            generated::Outcome::Ran(run) => failures.push(format!("{name}: {:?} {:?}", run.other, run.summed)),
            generated::Outcome::Refused(e) => failures.push(format!("{name}: {e}")),
            generated::Outcome::Uncompiled => failures.push(format!("{name}: {:?}", contract::compile(&src).err())),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn paint_observation_refuses_changed_appearance_channels_corner_axes_and_edges() {
    for (decl, edge) in [
        (
            "background-color=\"light-dark(#112233, #445566)\"",
            "background_dark",
        ),
        ("border-top-right-radius=\"25%\"", "top_right_y"),
        ("border-bottom-left-radius=9", "bottom_left_x"),
        (
            "border-style=\"inset\" border-top-color=\"#234567\"",
            "top_light",
        ),
    ] {
        let p = contract::compile(&format!("component App\n  view\n    column color=\"#123456\"\n      view width=64 height=32 {decl}\n")).unwrap();
        let (mut core, mut interim) = hosts(&p, false).unwrap();
        core.engine.open("/").unwrap();
        interim.engine.open("/").unwrap();
        assert_eq!(interim.receive().unwrap(), Some(Verdict::Accepted));
        let mut revision = core.engine.take_revision().unwrap().unwrap();
        let read = |s: &Snapshot| scene::Scene::read(s, &mut Default::default());
        let oracle = read(&interim.scene);
        let mut correct = core.scene.clone();
        correct.apply(&revision).unwrap();
        assert!(read(&correct).first_difference(&oracle).is_none());
        let paint = revision.paints.last_mut().unwrap();
        match edge {
            "background_dark" => paint.background_dark = paint.background_light,
            "top_right_y" => paint.top_right_y = paint.top_right_x,
            "bottom_left_x" => paint.bottom_left_x = paint.bottom_right_x,
            "top_light" => paint.top_light = paint.bottom_light,
            _ => unreachable!(),
        }
        core.apply(&revision).unwrap();
        let diff = read(&core.scene).first_difference(&oracle).unwrap();
        assert!(diff.contains(&format!("Paint.{edge}:")), "{diff}");
    }
}

#[test]
fn a_paint_edit_replaces_or_removes_only_its_own_host_row() {
    for (attr, first, next) in [
        (
            "background-color",
            "\"transparent\"",
            "\"light-dark(#102030, #806040)\"",
        ),
        ("border-top-left-radius", "0", "\"25%\""),
        ("border-bottom-right-radius", "\"25%\"", "12"),
        (
            "border-left-color",
            "\"#102030\"",
            "\"light-dark(#aa7744, #eeeeee)\"",
        ),
    ] {
        let mut src = changing(attr, first, next);
        if attr.ends_with("color") && attr.starts_with("border") {
            src = src.replace(
                "testId=\"box\"",
                "border-left-style=\"inset\" border-left-width=3 testId=\"box\"",
            );
        }
        match generated::outcome(&src, 3) {
            generated::Outcome::Ran(r) if r.class() <= 1 => {}
            generated::Outcome::Ran(r) => panic!("{attr}: {:?} {:?}", r.summed, r.other),
            generated::Outcome::Refused(e) => panic!("{attr}: {e}"),
            generated::Outcome::Uncompiled => panic!("{attr}: {:?}", contract::compile(&src).err()),
        }
    }
}

#[test]
fn a_keyed_row_reads_its_own_closed_style_and_replaces_it_on_an_edit() {
    let src = "component App\n  state first = false\n  action edit(v: string)\n    first = v != \"1\"\n  view\n    column\n      for i in (first ? [2, 1] : [1, 2]) key=i\n        text i.toString() width=(i == 1 ? 54 : 82) color=(i == 1 ? \"#ff1122\" : \"#3388aa\")\n      text \"edit\" testId=\"label\" input=edit\n";
    match generated::outcome(src, 3) {
        generated::Outcome::Ran(r) if r.class() <= 1 => {}
        generated::Outcome::Ran(r) => panic!("{:?} {:?}", r.summed, r.other),
        generated::Outcome::Refused(e) => panic!("{e}"),
        generated::Outcome::Uncompiled => panic!("{:?}", contract::compile(src).err()),
    }
}

#[test]
fn the_app_offset_and_font_shorthand_reach_the_solver_and_measurer() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web-fixture/value-projections/app.contract");
    let plan = contract::compile_path(&app).unwrap();
    match generated::compiled(plan.clone(), 0, &[]) {
        generated::Outcome::Ran(r) if r.class() <= 1 => {}
        generated::Outcome::Ran(r) => panic!("{:?} {:?}", r.summed, r.other),
        generated::Outcome::Refused(e) => panic!("{e}"),
        generated::Outcome::Uncompiled => unreachable!(),
    }
    let session = exact_core_link::boot(
        &plan,
        7,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let offset = session
        .core()
        .computed_style(session.target("offset").unwrap())
        .unwrap();
    assert_eq!(
        offset.insets[3],
        exact_core::style_ir::StyleValue::Calc(exact_core::style_ir::CalcExpr {
            length: 6 * 64,
            basis_points: 5000
        })
    );
}

#[test]
fn a_fixed_custom_colour_obeys_the_class_winner_and_inherited_ink() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.forma"),
        "forma palette\n\ntheme\n  paper = #102030  scheme=fixed\n  ink = #385878  scheme=fixed\n",
    )
    .unwrap();
    // The child reads inherited ink, while its own background names another token.
    let src = "style Card\n  background-color=\"#88aabb\"\nstyle Group\n  color=\"var(--ink)\"\ncomponent App\n  view\n    column class=Group\n      text \"label\" class=Card background-color=\"var(--paper)\"\n";
    let path = dir.path().join("app.contract");
    std::fs::write(&path, src).unwrap();
    let p = contract::compile_path(&path).unwrap();
    match generated::compiled(p.clone(), 0, &[]) {
        generated::Outcome::Ran(r) if r.class() <= 1 => {}
        generated::Outcome::Ran(r) => panic!("{:?} {:?}", r.summed, r.other),
        generated::Outcome::Refused(e) => panic!("{e}"),
        generated::Outcome::Uncompiled => unreachable!(),
    }
    for (doc, background, ink) in [
        (src.to_string(), 0x102030ff, 0x385878ff),
        (
            src.replace(" background-color=\"var(--paper)\"", ""),
            0x88aabbff,
            0x385878ff,
        ),
        (
            src.replace("var(--ink)", "var(--paper)"),
            0x102030ff,
            0x102030ff,
        ),
    ] {
        let p = contract::compile_path_source(&path, &doc).unwrap();
        let (mut core, mut interim) = hosts(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.class() < 2, "{:?}", run.other);
        for scene in [&core.scene, &interim.scene] {
            let sides = scene.tables().sides;
            assert_eq!(
                sides
                    .paints
                    .values()
                    .map(|(p, _)| p.background_light)
                    .collect::<Vec<_>>(),
                [background]
            );
            assert!(sides
                .colours
                .values()
                .any(|(r, _)| r.light == ink && r.dark == ink));
        }
    }
    // Substitute the class paint for the inline winner, or the background token
    // for inherited ink, in the published row of this same document.
    for edge in ["Paint.background_light", "TextColour.light"] {
        let (mut core, mut interim) = hosts(&p, false).unwrap();
        core.engine.open("/").unwrap();
        interim.engine.open("/").unwrap();
        assert_eq!(interim.receive().unwrap(), Some(Verdict::Accepted));
        let mut revision = core.engine.take_revision().unwrap().unwrap();
        if edge == "Paint.background_light" {
            revision.paints[0].background_light = 0x88aabbff;
        } else {
            let row = revision
                .colours
                .iter_mut()
                .find(|r| r.light == 0x385878ff)
                .unwrap();
            row.light = 0x102030ff;
        }
        core.apply(&revision).unwrap();
        let a = scene::Scene::read(&core.scene, &mut Default::default());
        let b = scene::Scene::read(&interim.scene, &mut Default::default());
        assert!(a.first_difference(&b).unwrap().contains(edge), "{edge}");
    }
}

#[test]
fn a_repeated_box_reads_its_baked_calculation_through_a_keyed_move() {
    let src = "component App\n  state swap = false\n  action edit(v: string)\n    swap = v != \"1\"\n  view\n    column width=160 height=180\n      for i in (swap ? [2, 1] : [1, 2]) key=i\n        view width=\"calc(50% + 6px)\" height=10 testId=`r-${i}`\n      text \"edit\" testId=\"label\" input=edit\n";
    match generated::outcome(src, 3) {
        generated::Outcome::Ran(r) if r.class() <= 1 => {}
        generated::Outcome::Ran(r) => panic!("{:?} {:?}", r.summed, r.other),
        generated::Outcome::Refused(e) => panic!("{e}"),
        generated::Outcome::Uncompiled => panic!("{:?}", contract::compile(src).err()),
    }
}

#[test]
fn a_bound_inherited_text_field_above_a_control_has_a_named_refusal() {
    for (attr, first, next) in [
        ("line-height", "1.5", "2"),
        ("font-style", "\"normal\"", "\"italic\""),
        ("font-variant-numeric", "\"normal\"", "\"tabular-nums\""),
        ("font-family", "\"monospace\"", "\"system-ui\""),
    ] {
        let p = contract::compile(&format!("component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column {attr}=(on ? {next} : {first})\n      button \"flip\" press=flip\n")).unwrap();
        assert!(
            exact_core_link::admit(&p)
                .unwrap()
                .missing
                .contains_key("style-binding.control-inheritance"),
            "{attr}"
        );
    }
}

#[test]
fn two_sessions_resolve_an_implied_metric_in_their_own_column() {
    use exact_kernel::style::{
        metrics::{self, Column},
        relative::column_index,
    };
    let mut plan = contract::compile(
        "component App\n  view\n    column width=200\n      view opacity=0.5 testId=\"sample\"\n",
    )
    .unwrap();
    let name = "-exact-grouped-card-inset";
    style_literals::Literal::Text(name.into()).install(
        &mut plan,
        StyleId::MarginLeft as u16,
        false,
    );
    let mut readings = Vec::new();
    assert_eq!(
        exact_core_plan::boot_selected(
            &plan,
            2,
            Default::default(),
            "/",
            0.,
            exact_core_link::DYNAMIC
        )
        .err()
        .as_deref(),
        Some("supply the host metric column before boot")
    );
    for column in [
        Column::Web,
        Column::Mac,
        Column::Ios,
        Column::Neutral,
        Column::Material,
        Column::Terminal,
    ] {
        let exact_kernel::generated::MetricValue::Number(n) =
            metrics::value(metrics::named(name).unwrap(), column)
        else {
            panic!("expected a length")
        };
        let inputs =
            exact_core::layout_seam::SessionInputs::with_column(2, column_index(column)).unwrap();
        let session = exact_core_plan::boot_selected(
            &plan,
            inputs,
            Default::default(),
            "/",
            0.,
            exact_core_link::DYNAMIC.in_column(column),
        )
        .unwrap();
        let measured = session
            .core()
            .computed_style(session.target("sample").unwrap())
            .unwrap()
            .margin[3];
        assert_eq!(
            measured,
            exact_core::style_ir::StyleValue::Length((n * 64.) as i32)
        );
        readings.push(measured);
    }
    assert_ne!(
        readings[0], readings[1],
        "freezing the first column must differ"
    );
}

#[test]
fn an_image_publishes_its_selected_fit_through_an_edit() {
    // Without an image catalogue the same declaration still has a computed row.
    let src = if cfg!(exact_canvas_images) {
        "component App\n  state cropped = false\n  action edit(v: string)\n    cropped = v != \"1\"\n  view\n    column color=\"#2468ac\"\n      image \"/cover.svg\" alt=\"Cover\" width=40 height=30 object-fit=(cropped ? \"cover\" : \"contain\") testId=\"sample\"\n      text \"edit\" testId=\"label\" input=edit\n"
    } else {
        "component App\n  state cropped = false\n  action edit(v: string)\n    cropped = v != \"1\"\n  view\n    column\n      view width=40 height=30 object-fit=(cropped ? \"cover\" : \"contain\") testId=\"sample\"\n      text \"edit\" testId=\"label\" input=edit\n"
    };
    let expected = contract::compile(src).unwrap();
    const FIT: exact_core_plan::StyleUnit = app_style_rows::rule(|p, b, v| {
        if b.id == StyleId::ObjectFit as u16 && v.as_str() == Some("contain") {
            exact_core_link::parse_style(p, b, &exact_plan::Value::str("fill"))
        } else {
            exact_core_link::parse_style(p, b, v)
        }
    });
    for (links, agrees) in [
        (exact_core_link::DYNAMIC, true),
        (app_style_rows::links(&FIT), false),
    ] {
        assert_eq!(
            app_style_rows::edits_agree(&expected, links, &["sample"], StyleId::ObjectFit, true),
            agrees,
            "object fit"
        );
    }
    match generated::outcome(src, 3) {
        generated::Outcome::Ran(r) if r.class() <= 1 => {}
        generated::Outcome::Ran(r) => panic!("{:?} {:?}", r.other, r.summed),
        generated::Outcome::Refused(e) => panic!("{e}"),
        generated::Outcome::Uncompiled => panic!("{:?}", contract::compile(src).err()),
    }
}

#[test]
fn line_height_inherits_its_kind_and_resolves_at_the_measured_leaf() {
    let make = |alternate: &str, size| {
        contract::compile(&format!("component App\n  state fixed = false\n  action edit(v: string)\n    fixed = v != \"1\"\n  view\n    column font-size=20 line-height=(fixed ? {alternate} : 1.5)\n      text \"label\" font-size={size} testId=\"box\"\n      text \"edit\" testId=\"label\" input=edit\n")).unwrap()
    };
    for alt in ["\"24px\"", "0", "\"normal\""] {
        for size in [12, 22] {
            let p = make(alt, size);
            const LEADING: exact_core_plan::StyleUnit = app_style_rows::rule(|p, b, v| {
                if b.id == StyleId::LineHeight as u16 && v != &exact_plan::Value::Number(1.5) {
                    exact_core_link::parse_style(p, b, &exact_plan::Value::Number(1.25))
                } else {
                    exact_core_link::parse_style(p, b, v)
                }
            });
            for (links, seeded) in [
                (exact_core_link::DYNAMIC, false),
                (app_style_rows::links(&LEADING), true),
            ] {
                let mut session = app_style_rows::boot(&p, links);
                let mut runner = exact_runner::Runner::boot(
                    p.clone(),
                    (),
                    exact_kernel::Kernel::with_monospace(),
                    Default::default(),
                    "/",
                )
                .unwrap();
                let action = *runner.handlers().keys().next().unwrap();

                for step in [None, Some("0"), Some("1")] {
                    if let Some(value) = step {
                        session
                            .action(exact_plan::ActionsId(0), &[exact_plan::Value::str(value)])
                            .unwrap();
                        runner
                            .dispatch(action, exact_runner::Event::Input(value.into()))
                            .unwrap();
                    }
                    let style = session
                        .core()
                        .computed_style(session.target("box").unwrap())
                        .unwrap();
                    let core = exact_core::layout_seam::font_size(
                        exact_core::layout_seam::LayoutKind::Text,
                        &style,
                    );
                    let kernel = runner.kernel();
                    let node = kernel
                        .node_by_key(kernel.find_first_by_test_id("box").unwrap())
                        .unwrap();
                    assert_eq!(
                        core.leading() != node.text_style().line_height,
                        seeded && step == Some("0"),
                        "line height size={size} alternate={alt}"
                    );
                }
            }
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_paint_read_counts_one_lookup_and_only_its_own_operands() {
    for n in [2, 128] {
        let source = format!("component App\n  view\n    column\n{}      view background-color=\"#123456\" testId=\"last\"\n",
            "      view background-color=\"#abcdef\"\n".repeat(n));
        let p = contract::compile(&source).unwrap();
        let core =
            exact_core_link::boot(&p, 7, Default::default(), exact_core_plan::StyleColumn::Web)
                .unwrap();
        let id = core.target("last").unwrap();
        let all = core.reader();
        let row = (0..all.len())
            .filter_map(|i| all.node_at(i))
            .find(|r| r.id == id)
            .unwrap();
        let declaration =
            exact_core_plan::mount_order(&p, exact_core_link::DYNAMIC.regions)[id.slot as usize].0;
        let work = core.core().table_work();
        let before = work.read().entries_compared;
        assert_eq!(
            core.style_reader()
                .paint(declaration, &row, [80., 40.])
                .unwrap()
                .background,
            [0x123456ff; 2]
        );
        assert_eq!(work.read().entries_compared - before, 2);
    }
}

#[test]
fn the_real_shadow_button_matches_its_reference_boot_and_press() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/shadow/app.contract");
    let p = contract::compile_path(&path).unwrap();
    assert!(app_style_rows::edits_agree(
        &p,
        exact_core_link::DYNAMIC,
        &["shadow"],
        StyleId::BoxShadow,
        false
    ));
    let mut reference = reference_host(&p).unwrap();
    reference.engine.open("/").unwrap();
    let published = reference.receive().unwrap();
    assert_eq!(published, Some(Verdict::Accepted), "reference shadow boot");
    let mut core = Host::new(CoreEngine::new(&p, 7, measured()).unwrap(), &p);
    let mut reference = reference_host(&p).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    let a = generated::find(&mut core, "shadow").unwrap();
    let b = generated::find(&mut reference, "shadow").unwrap();
    run.compare(
        "shadow",
        "press",
        core.send(Event::Press { node: a }),
        reference.send(Event::Press { node: b }),
    );
    run.checkpoint("shadow", &mut core, &mut reference);
    assert!(run.class() <= 1, "{:?} {:?}", run.other, run.summed);
}

#[test]
fn a_shadow_custom_property_resolves_in_the_reference_and_names_its_core_gap() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(
        dir.path().join("app.forma"),
        "forma sample\n\ntheme\n  shade: box-shadow = 0 2px 4px #112233\n",
    )
    .unwrap();
    let plan = |shadow: &str| {
        let source =
            format!("component App\n  view\n    view box-shadow=\"{shadow}\" testId=\"sample\"\n");
        contract::compile_path_source(&path, &source).unwrap()
    };
    let token = plan("var(--shade)");
    for (shadow, matches) in [
        ("0px 2px 4px #112233", true),
        ("0px 2px 3px #112233", false),
    ] {
        assert_eq!(
            app_style_rows::sample(&plan(shadow), &token, StyleId::BoxShadow),
            Some(matches)
        );
    }
    let missing = exact_core_link::admit(&token).unwrap().missing;
    assert_eq!(
        missing.into_keys().collect::<Vec<_>>(),
        ["theme.contextual"]
    );
}

#[test]
fn ordered_shadows_follow_the_class_winner_without_inheriting_its_layers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    let source = |layers: &str, alternate: &str| {
        format!(
        "style Shadow\n  box-shadow=\"0px 1px 2px red\"\ncomponent App\n  state on = false\n  action toggle\n    on = not on\n  view\n    button class=Shadow box-shadow=(on ? \"{alternate}\" : \"{layers}\") press=toggle testId=\"shadow\"\n      text \"caption\" testId=\"caption\"\n"
    )
    };
    let plan = |s| {
        std::fs::write(&path, s).unwrap();
        contract::compile_path(&path).unwrap()
    };
    let a = "inset 2px -3px 4px 1px light-dark(#aa2244, #4499aa)";
    let b = "-1px 0px 2px blue";
    let pair = format!("{a}, {b}");
    let reference = plan(source(&pair, "none"));
    let targets = ["shadow", "caption"];
    use exact_core_plan::paint::{ShadowColour, ShadowList};
    const fn shadow<const EDGE: usize>() -> exact_core_plan::StyleUnit {
        app_style_rows::rule(|p, b, v| {
            use exact_core_plan::Declaration;
            let parsed = exact_core_link::parse_style(p, b, v)?;
            if EDGE == 5 && parsed == Declaration::EmptyShadow {
                return exact_core_link::parse_style(
                    p,
                    b,
                    &exact_plan::Value::str("0 1px 2px red"),
                );
            }
            let Declaration::Shadows(list) = &parsed else {
                return Some(parsed);
            };
            let mut layers = list.layers().to_vec();
            if layers.len() == 2 {
                match EDGE {
                    0 => layers.swap(0, 1),
                    1 => layers[0].inset = false,
                    2 => layers[0].geometry.swap(0, 1),
                    3 => layers[0].geometry[3] = 0,
                    4 => {
                        if let ShadowColour::Pair([l, _]) = layers[0].colour {
                            layers[0].colour = ShadowColour::Pair([l, l]);
                        }
                    }
                    _ => (),
                }
            }
            Some(Declaration::Shadows(ShadowList::new(layers.into())))
        })
    }
    let agree =
        |p, links| app_style_rows::edits_agree(p, links, &targets, StyleId::BoxShadow, false);
    assert!(agree(&reference, exact_core_link::DYNAMIC));
    const RULES: &[(&str, &exact_core_plan::StyleUnit)] = &[
        ("order", &shadow::<0>()),
        ("inset", &shadow::<1>()),
        ("offset axes", &shadow::<2>()),
        ("spread", &shadow::<3>()),
        ("dark colour", &shadow::<4>()),
        ("removal", &shadow::<5>()),
    ];
    for &(edge, rule) in RULES {
        assert!(!agree(&reference, app_style_rows::links(rule)), "{edge}");
    }
    let eight = [a, b].repeat(4).join(", ");
    let wide = plan(source(&eight, b));
    assert!(agree(&wide, exact_core_link::DYNAMIC));
}

#[cfg(not(target_os = "ios"))]
#[test]
fn a_colour_role_survives_each_edit_in_its_own_paint_slot() {
    for (attr, edges) in [
        ("background-color", ""),
        (
            "border-top-color",
            "border-top-width=2 border-top-style=\"inset\"",
        ),
        (
            "border-right-color",
            "border-right-width=2 border-right-style=\"solid\"",
        ),
    ] {
        let row = changing(attr, "\"Canvas\"", "\"#234567\"")
            .replace("testId=\"box\"", &format!("{edges} testId=\"box\""));
        let p = contract::compile(&row).unwrap();
        const ROLE: exact_core_plan::StyleUnit = app_style_rows::rule(|p, b, v| {
            if v.as_str() == Some("Canvas") {
                exact_core_link::parse_style(p, b, &exact_plan::Value::str("CanvasText"))
            } else {
                exact_core_link::parse_style(p, b, v)
            }
        });
        let field = match attr {
            "background-color" => StyleId::BackgroundColor,
            "border-top-color" => StyleId::BorderColorTop,
            _ => StyleId::BorderColorRight,
        };
        for (links, agrees) in [
            (exact_core_link::DYNAMIC, true),
            (app_style_rows::links(&ROLE), false),
        ] {
            assert_eq!(
                app_style_rows::edits_agree(&p, links, &["box"], field, true),
                agrees,
                "{attr} role"
            );
        }
        match generated::compiled(p, 3, &[]) {
            generated::Outcome::Ran(r) => assert!(r.class() < 2, "{attr}: {:?}", r.other),
            _ => panic!("{attr} was refused"),
        }
    }
}

#[test]
fn font_relative_edges_use_the_settled_size_on_the_same_box() {
    for (attr, factor) in [
        ("width", "0.875em"),
        ("height", "1.25em"),
        ("margin-left", "-0.5em"),
        ("padding-top", "0.4375em"),
        ("border-top-right-radius", "0.21875em"),
    ] {
        let src = format!("component App\n  state wide = false\n  action edit(v: string)\n    wide = v != \"1\"\n  view\n    column width=200 align-items=\"start\" font-size=31\n      view {attr}=\"{factor}\" font-size=(wide ? 13.5 : 16) testId=\"box\"\n        text \"sample\"\n      text \"edit\" testId=\"label\" input=edit\n");
        let p = contract::compile(&src).unwrap();
        const EM: exact_core_plan::StyleUnit = app_style_rows::rule(|p, b, v| {
            if let Some(by) = v
                .as_str()
                .and_then(|s| s.strip_suffix("em"))
                .and_then(|s| s.parse::<f64>().ok())
            {
                exact_core_link::parse_style(p, b, &exact_plan::Value::Number(16. * by))
            } else {
                exact_core_link::parse_style(p, b, v)
            }
        });
        let field = p
            .bindings
            .iter()
            .find_map(|b| {
                (b.kind == BindingKind::Style
                    && exact_core_plan::literal_value(&p, &b)
                        .as_ref()
                        .and_then(exact_plan::Value::as_str)
                        == Some(factor))
                .then(|| StyleId::from_bit(b.id.into()))
                .flatten()
            })
            .unwrap();
        for (links, frozen) in [
            (exact_core_link::DYNAMIC, false),
            (app_style_rows::links(&EM), true),
        ] {
            assert_eq!(
                app_style_rows::edits_agree(&p, links, &["box"], field, true),
                !frozen,
                "{attr}"
            );
            let mut core = Host::new(CoreEngine::selected(&p, 7, measured(), links).unwrap(), &p);
            let mut interim = reference_host(&p).unwrap();
            let mut run = Run::default();
            open(&mut run, &mut core, &mut interim);
            for value in ["0", "1"] {
                let a = generated::find(&mut core, "label").unwrap();
                let b = generated::find(&mut interim, "label").unwrap();
                let event = |node| Event::Text {
                    node,
                    text: value.into(),
                };
                run.compare(attr, "edit", core.send(event(a)), interim.send(event(b)));
                run.checkpoint(attr, &mut core, &mut interim);
            }
            assert_eq!(
                run.class() >= 2,
                frozen,
                "{attr}: {:?} {:?}",
                run.other,
                run.summed
            );
        }
    }
}

#[cfg(not(target_os = "ios"))]
#[test]
fn a_role_valued_ink_reaches_inherited_text_and_current_border_ink() {
    let src = "component App\n  state on = false\n  action edit(v: string)\n    on = v != \"1\"\n  view\n    column color=(on ? \"#234567\" : \"CanvasText\")\n      text \"sample\" border-style=\"solid\" border-width=1 testId=\"box\"\n      text \"own\" color=\"LinkText\"\n      text \"edit\" testId=\"label\" input=edit\n";
    let p = contract::compile(src).unwrap();
    const INK: exact_core_plan::StyleUnit = app_style_rows::rule(|p, b, v| {
        if b.id == StyleId::TextColor as u16 && v.as_str() == Some("CanvasText") {
            exact_core_link::parse_style(p, b, &exact_plan::Value::str("Canvas"))
        } else {
            exact_core_link::parse_style(p, b, v)
        }
    });
    for (links, agrees) in [
        (exact_core_link::DYNAMIC, true),
        (app_style_rows::links(&INK), false),
    ] {
        assert_eq!(
            app_style_rows::edits_agree(&p, links, &["box"], StyleId::TextColor, true),
            agrees
        );
    }
    match generated::compiled(p, 3, &[]) {
        generated::Outcome::Ran(r) => assert!(r.class() < 2, "{:?} {:?}", r.other, r.summed),
        _ => panic!("role-valued ink refused"),
    }
}

#[test]
fn closed_colours_read_the_fixed_theme_before_inheritance_and_after_edits() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.forma"),
        "forma palette\n\ntheme\n  paper = #aaccee  scheme=fixed\n  ink = #383838  scheme=fixed\n",
    )
    .unwrap();
    let entry = dir.path().join("app.contract");
    let src = "component App\n  state on = false\n  action edit(v: string)\n    on = v != \"1\"\n  view\n    column color=(on ? \"paper\" : \"ink\")\n      text \"sample\" testId=\"box\" background-color=(on ? \"ink\" : \"paper\")\n      text \"edit\" testId=\"label\" input=edit\n";
    std::fs::write(&entry, src).unwrap();
    let p = contract::compile_path(&entry).unwrap();
    for field in [StyleId::TextColor, StyleId::BackgroundColor] {
        assert!(app_style_rows::edits_agree(
            &p,
            exact_core_link::DYNAMIC,
            &["box"],
            field,
            true
        ));
    }
    match generated::compiled(p, 3, &[]) {
        generated::Outcome::Ran(r) => assert!(r.class() < 2, "{:?}", r.other),
        _ => panic!("fixed colour choices refused"),
    }
}

#[test]
fn inherited_ink_keeps_both_appearances_through_a_dark_only_edit() {
    let src = "component App\n  state on = false\n  action edit(v: string)\n    on = v != \"1\"\n  view\n    column color=(on ? \"light-dark(#123456, #aabbcc)\" : \"light-dark(#123456, #445566)\")\n      text \"sample\" border-left-style=\"solid\" border-left-width=2 testId=\"box\"\n      text \"own colour\" color=\"#665544\"\n      text \"edit\" input=edit testId=\"label\"\n";
    let p = contract::compile(src).unwrap();
    const INK: exact_core_plan::StyleUnit = app_style_rows::rule(|p, b, v| {
        if b.id == StyleId::TextColor as u16 && v.as_str() == Some("light-dark(#123456, #aabbcc)") {
            exact_core_link::parse_style(
                p,
                b,
                &exact_plan::Value::str("light-dark(#123456, #abcdee)"),
            )
        } else {
            exact_core_link::parse_style(p, b, v)
        }
    });
    for (links, holds) in [
        (exact_core_link::DYNAMIC, true),
        (app_style_rows::links(&INK), false),
    ] {
        assert_eq!(
            app_style_rows::edits_agree(&p, links, &["box"], StyleId::TextColor, true),
            holds
        );
    }
    match generated::compiled(p, 3, &[]) {
        generated::Outcome::Ran(r) => assert!(r.class() < 2, "{:?}", r.other),
        _ => panic!("paired text colour refused"),
    }
}

#[test]
fn changing_one_border_republishes_its_paint_when_the_frame_is_unchanged() {
    for (attribute, from, to, paired) in [
        (
            "border-right-width",
            "0",
            "2.5",
            "border-right-style=\"solid\"",
        ),
        (
            "border-left-style",
            "\"none\"",
            "\"dotted\"",
            "border-left-width=2",
        ),
    ] {
        let source = format!("component App\n  state v = {from}\n  action change(value: string)\n    v = {to}\n  view\n    column\n      view\n        view {attribute}=v {paired} testId=\"target\"\n          text \"inner\"\n        text \"after\"\n      text \"edit\" input=change testId=\"label\"\n");
        let repeated = source
            .replace("      view\n", "      for i in [1, 2] key=i\n")
            .replace(" testId=\"target\"", "")
            .replace("        text \"after\"\n", "");
        for source in [source, repeated] {
            let generated::Outcome::Ran(run) = generated::outcome(&source, 2) else {
                panic!("{source}")
            };
            assert!(run.class() <= 1, "{attribute}: {:?}", run.other);
            let p = contract::compile(&source).unwrap();
            let (mut core, mut interim) = hosts(&p, false).unwrap();
            let mut run = Run::default();
            open(&mut run, &mut core, &mut interim);
            let a = generated::find(&mut core, "label").unwrap();
            let b = generated::find(&mut interim, "label").unwrap();
            let input = |node| Event::Text {
                node,
                text: "edit".into(),
            };
            assert_eq!(core.send(input(a)), interim.send(input(b)));
            assert_eq!(interim.receive().unwrap(), Some(Verdict::Accepted));
            let mut change = core.engine.take_revision().unwrap().unwrap();
            let edge = if attribute == "border-right-width" {
                "right"
            } else {
                "left"
            };
            let width = |p: &exact_scene::Paint| if edge == "right" { p.right } else { p.left };
            let expected = if edge == "right" { 2.5 } else { 2. };
            let reference = interim.scene.tables().sides.paints;
            assert_eq!(
                reference
                    .values()
                    .filter(|(p, _)| width(p) == expected)
                    .count(),
                if source.contains("for i") { 2 } else { 1 }
            );
            let mut correct = core.scene.clone();
            correct.apply(&change).unwrap();
            let shown = |s: &Snapshot| scene::Scene::read(s, &mut Default::default());
            assert!(shown(&correct)
                .first_difference(&shown(&interim.scene))
                .is_none());
            // Seed a publisher that retains the old width of this physical edge.
            for row in &mut change.paints {
                if edge == "right" {
                    row.right = 0.;
                } else {
                    row.left = 0.;
                }
            }
            core.apply(&change).unwrap();
            let diff = shown(&core.scene)
                .first_difference(&shown(&interim.scene))
                .unwrap();
            assert!(diff.contains(&format!("Paint.{edge}:")), "{diff}");
        }
    }
}

#[test]
fn a_raster_tint_follows_its_current_ink_and_its_own_appearance_pair() {
    let tag = if cfg!(exact_canvas_images) {
        "image \"/cover.svg\" alt=\"Cover\""
    } else {
        "view"
    };
    let src = format!("component App\n  state on = false\n  action change(v: string)\n    on = v != \"1\"\n  view\n    column color=\"light-dark(#123456, #667788)\"\n      {tag} width=40 height=30 -exact-tint-color=(on ? \"light-dark(#123456, #eeddcc)\" : \"currentcolor\") testId=\"sample\"\n      text \"edit\" input=change testId=\"label\"\n");
    let plan = contract::compile(&src).unwrap();
    let generated::Outcome::Ran(run) = generated::compiled(plan, 3, &[]) else {
        panic!("tint admission")
    };
    assert!(run.class() <= 1, "{:?}", run.other);
}

#[path = "overlaps.rs"]
mod overlaps;
