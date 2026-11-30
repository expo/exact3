//! An edit to an earlier declaration can put the live cascade and a fresh boot
//! at different values. Such a plan needs a refusal before it can publish.
use super::*;
use exact_kernel::{ColorValue, RowValue};

fn top(session: &exact_core_plan::Session, plan: &Plan) -> u32 {
    let id = session.target("sample").unwrap();
    let reader = session.reader();
    let row = (0..reader.len())
        .filter_map(|i| reader.node_at(i))
        .find(|r| r.id == id)
        .unwrap();
    let decl =
        exact_core_plan::mount_order(plan, exact_core_link::DYNAMIC.regions)[id.slot as usize];
    session
        .style_reader()
        .paint(decl.0, &row, [40., 20.])
        .unwrap()
        .borders[0]
        .unwrap()[0]
}

// Current source lowering composes a shorthand with its longhand. Format 6 also
// accepts their expanded declarations in order, including plans made before composition.
fn expanded(source: &str) -> Plan {
    let mut p = contract::compile(source).unwrap();
    let mut bindings = Vec::new();
    let original = p.bindings.clone();
    for n in p.nodes.to_mut() {
        let start = bindings.len() as u32;
        let rows: Vec<_> = n
            .bindings
            .iter()
            .map(|id| original.get(id.0 as usize).unwrap())
            .collect();
        if let Some(top) = rows
            .iter()
            .position(|b| b.kind == BindingKind::Style && b.id == StyleId::BorderColorTop as u16)
        {
            let mut shorthand = rows
                .iter()
                .find(|b| b.kind == BindingKind::Style && b.id == StyleId::BorderColorRight as u16)
                .copied()
                .unwrap();
            shorthand.id = StyleId::BorderColorTop as u16;
            bindings.extend_from_slice(&rows[..top]);
            bindings.push(shorthand);
            bindings.extend_from_slice(&rows[top..]);
        } else {
            bindings.extend(rows);
        }
        n.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *p.bindings.to_mut() = bindings;
    Plan::decode(&p.encode()).unwrap()
}

#[test]
fn a_border_edit_compares_the_live_top_with_the_interim_and_a_fresh_boot() {
    let source = "component App\n  state a = false\n  state b = false\n  action flip\n    a = not a\n  view\n    column\n      view width=40 height=20 border-style=\"solid\" border-width=2 border-color=(a ? \"red\" : \"blue\") border-top-color=(b ? \"green\" : \"white\") testId=\"sample\"\n      button \"flip\" press=flip\n";
    let plan = expanded(source);
    let after = expanded(&source.replace("state a = false", "state a = true"));
    let boot = |p: &Plan| {
        exact_runner::Runner::boot(
            p.clone(),
            (),
            exact_kernel::Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .unwrap()
    };
    let mut interim = boot(&plan);
    let colour = |r: &exact_runner::Runner<()>| {
        let k = r.kernel();
        let node = k
            .node_by_key(k.find_first_by_test_id("sample").unwrap())
            .unwrap();
        let RowValue::ColorValue(ColorValue::Fixed(c)) = node.computed(StyleId::BorderColorTop)
        else {
            panic!("top colour")
        };
        c.0
    };
    assert_eq!(colour(&interim), 0xffffffff);
    let target = *interim.handlers().keys().next().unwrap();
    interim
        .dispatch(target, exact_runner::Event::Press)
        .unwrap();
    let live = colour(&interim);
    let fresh = colour(&boot(&after));
    assert_eq!((live, fresh), (0xff0000ff, 0xffffffff));
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    if !missing.is_empty() {
        assert_eq!(
            missing.into_keys().collect::<Vec<_>>(),
            ["style-binding.duplicate-computed"]
        );
        return;
    }
    let mut core = exact_core_link::boot(&plan, 7, Default::default()).unwrap();
    assert_eq!(top(&core, &plan), 0xffffffff);
    core.action(exact_plan::ActionsId(0), &[]).unwrap();
    let actual = top(&core, &plan);
    let reboot = exact_core_link::boot(&after, 8, Default::default()).unwrap();
    assert_eq!(
        (actual, actual),
        (live, top(&reboot, &after)),
        "live and fresh top border colours"
    );
}

fn subject(first: &str, second: &str, sheet: &str, separate: bool) -> String {
    let rows = if separate {
        format!("view {first}\n      view {second}")
    } else {
        format!("view {first} {second}")
    };
    format!("{sheet}component App\n  state a = false\n  state b = false\n  action flipA(value: string)\n    a = not a\n  action flipB(value: string)\n    b = not b\n  view\n    column\n      {rows} testId=\"sample\"\n      text \"A\" input=flipA testId=\"a\"\n      text \"B\" input=flipB testId=\"b\"\n")
}

// Keep the compiler's actual expression bodies when two independently expanded
// declarations occur together on the wire.
fn compose(mut p: Plan) -> Plan {
    let mut bindings = Vec::new();
    let mut first = Vec::new();
    for (i, n) in p.nodes.to_mut().iter_mut().enumerate() {
        let start = bindings.len() as u32;
        if i == 2 {
            bindings.append(&mut first);
        }
        for b in n
            .bindings
            .iter()
            .map(|id| p.bindings.get(id.0 as usize).unwrap())
        {
            if i == 1 && b.kind == BindingKind::Style {
                first.push(b)
            } else {
                bindings.push(b)
            }
        }
        n.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *p.bindings.to_mut() = bindings;
    Plan::decode(&p.encode()).unwrap()
}

fn rows_match(
    p: &Plan,
    core: &exact_core_plan::Session,
    interim: &exact_runner::Runner<()>,
    fields: &BTreeSet<StyleId>,
) -> bool {
    let id = core.target("sample").unwrap();
    let reader = core.reader();
    let row = (0..reader.len())
        .filter_map(|i| reader.node_at(i))
        .find(|r| r.id == id)
        .unwrap();
    let decl = exact_core_plan::mount_order(p, exact_core_link::DYNAMIC.regions)[id.slot as usize];
    let k = interim.kernel();
    let node = k
        .node_by_key(k.find_first_by_test_id("sample").unwrap())
        .unwrap();
    fields.iter().all(|&f| {
        app_style_rows::compare_row(f, &node, core.core().computed_style(id).unwrap(), |size| {
            core.style_reader().paint(decl.0, &row, size)
        }) == Some(true)
    })
}

fn matches_after_each_edit(p: &Plan, fields: &BTreeSet<StyleId>) -> bool {
    for (i, name) in ["a", "b"].into_iter().enumerate() {
        let mut core = exact_core_link::boot(p, 7, Default::default()).unwrap();
        let boot = |p: &Plan| {
            exact_runner::Runner::boot(
                p.clone(),
                (),
                exact_kernel::Kernel::with_monospace(),
                Default::default(),
                "/",
            )
            .unwrap()
        };
        let mut runner = boot(p);
        if !rows_match(p, &core, &runner, fields) {
            return false;
        }
        let k = runner.kernel();
        let view = k
            .node_by_key(k.find_first_by_test_id(name).unwrap())
            .unwrap()
            .id;
        runner
            .dispatch(view, exact_runner::Event::Input("edit".into()))
            .unwrap();
        core.action(
            exact_plan::ActionsId(i as u32),
            &[exact_plan::Value::str("edit")],
        )
        .unwrap();
        let mut fresh = p.clone();
        let init = fresh.slots.get(i).unwrap().init;
        let mut expr = exact_plan::asm::Asm::new();
        expr.bool(true);
        let bytes = expr.finish();
        let offset = fresh.code.len() as u32;
        assert_eq!(init.len, bytes.len() as u32);
        fresh.code.to_mut().extend(bytes);
        fresh.slots[i].init.offset = offset;
        let after = boot(&fresh);
        let reboot = exact_core_link::boot(&fresh, 8, Default::default()).unwrap();
        if !rows_match(p, &core, &runner, fields)
            || !rows_match(p, &core, &after, fields)
            || !rows_match(&fresh, &reboot, &after, fields)
        {
            return false;
        }
    }
    true
}

#[test]
fn independent_paint_bindings_keep_their_own_choices_after_either_edit() {
    let source = subject(
        "border-top-color=(a ? \"red\" : \"blue\")",
        "border-right-color=(b ? \"green\" : \"white\")",
        "",
        false,
    );
    let p = contract::compile(&source).unwrap();
    assert!(exact_core_link::admit(&p).unwrap().missing.is_empty());
    assert!(matches_after_each_edit(
        &p,
        &[StyleId::BorderColorTop, StyleId::BorderColorRight]
            .into_iter()
            .collect()
    ));
}

#[test]
fn every_overlapping_style_pair_is_compared_or_refused_before_boot() {
    let mut forms = generated::matrix::style_pairs();
    for (name, a, b) in [
        ("padding", "2", "4"),
        ("margin", "2", "4"),
        ("inset", "2", "4"),
        ("gap", "2", "4"),
        ("overflow", "\"visible\"", "\"hidden\""),
        ("border-width", "2", "4"),
        ("border-style", "\"solid\"", "\"inset\""),
        ("border-color", "\"red\"", "\"blue\""),
        ("border-radius", "2", "4"),
        ("flex", "\"1 1 0px\"", "\"2 2 10px\""),
        ("font", "\"-exact-body\"", "\"-exact-headline\""),
        ("font-family", "\"monospace\"", "\"system-ui\""),
        ("font-variant-numeric", "\"normal\"", "\"tabular-nums\""),
        ("border", "\"2px solid red\"", "\"4px inset blue\""),
    ] {
        forms.push((name.into(), a.into(), b.into()));
    }
    for side in ["top", "right", "bottom", "left"] {
        forms.push((
            format!("border-{side}"),
            "\"2px solid red\"".into(),
            "\"4px inset blue\"".into(),
        ));
    }
    let mut declarations = Vec::new();
    for (name, a, b) in forms {
        let src = format!("component App\n  view\n    view {name}={a}\n");
        let Ok(p) = contract::compile(&src) else {
            continue;
        };
        let fields: BTreeSet<_> = p
            .bindings
            .iter()
            .filter(|b| b.kind == BindingKind::Style && b.written)
            .filter_map(|b| StyleId::from_bit(b.id.into()))
            .collect();
        declarations.push((name, a, b, fields));
    }
    let mut refused = BTreeSet::new();
    let mut unexpected = BTreeSet::new();
    let mut compared = 0;
    for (one, a, b, fields) in &declarations {
        for (two, c, d, other) in &declarations {
            let shared: BTreeSet<_> = fields.intersection(other).copied().collect();
            if shared.is_empty() {
                continue;
            }
            for dynamic in 0..4 {
                let left = if dynamic & 1 == 1 {
                    format!("{one}=(a ? {b} : {a})")
                } else {
                    format!("{one}={b}")
                };
                let right = if dynamic & 2 == 2 {
                    format!("{two}=(b ? {d} : {c})")
                } else {
                    format!("{two}={c}")
                };
                for (class, separate, reverse) in [
                    (false, false, false),
                    (true, false, false),
                    (true, false, true),
                    (false, true, false),
                    (true, true, false),
                ] {
                    let (sheet, first) = match (class, dynamic & 1 != 0) {
                        (true, true) => (
                            format!("style First\n  {one}={a}\nstyle Next\n  {one}={b}\n"),
                            "class=(a ? Next : First)",
                        ),
                        (true, false) => (format!("style First\n  {left}\n"), "class=First"),
                        _ => (String::new(), left.as_str()),
                    };
                    let source = if reverse {
                        subject(&right, first, &sheet, separate)
                    } else {
                        subject(first, &right, &sheet, separate)
                    };
                    let Ok(plan) = contract::compile(&source) else {
                        continue;
                    };
                    let p = if separate { compose(plan) } else { plan };
                    let missing = exact_core_link::admit(&p).unwrap().missing;
                    if missing.contains_key("style-binding.duplicate-computed") {
                        refused.extend(shared.iter().copied());
                    } else if missing.is_empty() {
                        compared += 1;
                        if !matches_after_each_edit(&p, &shared) {
                            unexpected.insert(format!(
                                "{one}/{two} dynamic={dynamic} class={class} expanded={separate} reverse={reverse}"
                            ));
                        }
                    }
                }
            }
        }
    }
    println!(
        "compared {compared} pairs; duplicate refusal covered {} fields",
        refused.len()
    );
    assert!(compared >= 1811 && refused.len() >= 64);
    assert!(
        unexpected.is_empty(),
        "{} pairs: {unexpected:?}",
        unexpected.len()
    );
}
