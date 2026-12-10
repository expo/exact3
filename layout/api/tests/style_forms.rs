use exact_layout::*;

fn pending(_: NodeKey, _: &QuestionKind) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Err(LayoutRefusal::UnsupportedSpace)
}

#[test]
fn size_keywords_are_refused_before_any_parent_reads_or_caches_a_child_size() {
    for keyword in [SizeKeyword::Content] {
        for axis in 0..2 {
            for field in 0..4 {
                if keyword == SizeKeyword::Content && field != 3 {
                    continue;
                }
                let mut tree = SimpleTree::default();
                let root = tree.insert(None, BoxStyle::default());
                let mut style = BoxStyle::default();
                let value = match field {
                    0 => &mut style.size[axis],
                    1 => &mut style.min_size[axis],
                    2 => &mut style.max_size[axis],
                    _ => &mut style.flex_basis,
                };
                *value = LengthValue::Keyword(keyword);
                let child = tree.insert(Some(root), style);
                let releases = LayoutReleases::default();
                let mut job = releases.job(0, 0, tree, SolverRegistry::new(pending));
                for solver in [Solver::Block, Solver::Flex, Solver::Grid, Solver::Columns] {
                    assert_eq!(
                        job.start(root, ConstraintSpace::default(), solver),
                        Err(LayoutRefusal::UnlinkedSolver(keyword.name()))
                    );
                }
                // The default substitution reaches the factory; it cannot satisfy the keyword check.
                assert_eq!(
                    job.write(move |t| t.set_style(child, BoxStyle::default())),
                    WriteDisposition::Applied
                );
                assert_eq!(
                    job.start(root, ConstraintSpace::default(), Solver::Block),
                    Err(LayoutRefusal::UnsupportedSpace)
                );
            }
        }
    }
}

#[test]
fn arithmetic_keeps_dimensions_operands_and_the_percentage_basis() {
    let length = |v| {
        CalcValue::from(CalcExpression {
            px: v,
            ..Default::default()
        })
    };
    let pct = || {
        CalcValue::from(CalcExpression {
            percent: "50".parse().unwrap(),
            ..Default::default()
        })
    };
    let bin = |op, a, b| CalcValue::binary(op, a, b).unwrap();
    let calc = |seed| {
        let choice = CalcValue::compare(CalcFunction::Max, vec![length(15.), pct()]).unwrap();
        let delta = bin(
            if seed {
                CalcOperator::Add
            } else {
                CalcOperator::Subtract
            },
            choice,
            length(5.),
        );
        let quotient = bin(CalcOperator::Divide, delta, length(2.));
        bin(
            CalcOperator::Add,
            length(1.),
            bin(CalcOperator::Multiply, quotient, length(3.)),
        )
    };
    let mut table = CalcTable::default();
    let good = LengthValue::Calc(table.insert_length(calc(false)).unwrap());
    let wrong = LengthValue::Calc(table.insert_length(calc(true)).unwrap());
    for (width, answer) in [(20, 16), (80, 53), (140, 98)] {
        let at = |v| {
            resolve_length(v, Some(LayoutUnit::from_raw(width * 64)), &table)
                .unwrap()
                .unwrap()
                .raw()
        };
        assert_eq!(at(good), answer * 64 + if width == 20 { 0 } else { 32 });
        assert_ne!(at(wrong), at(good));
    }
    assert_eq!(resolve_length(good, None, &table), Ok(None));
    assert!(CalcValue::binary(CalcOperator::Add, length(2.), CalcValue::Number(4.)).is_err());
    assert!(table
        .insert_length(bin(CalcOperator::Multiply, length(3.), length(4.)))
        .is_err());
    let divided = bin(CalcOperator::Divide, length(16.), CalcValue::Number(4.));
    let divided = LengthValue::Calc(table.insert_length(divided).unwrap());
    assert_eq!(
        resolve_length(divided, None, &table)
            .unwrap()
            .unwrap()
            .raw(),
        4 * 64
    );
}

/// A property's name and the edit that makes it unrealisable.
type Unrealisable = (&'static str, fn(&mut TextProperties));

#[test]
fn unrealisable_text_styles_refuse_their_property_even_below_contents() {
    let inputs: &[Unrealisable] = &[
        ("text-transform", |p| p.transform.case = TextCase::Uppercase),
        ("text-transform", |p| p.transform.case = TextCase::Lowercase),
        ("text-transform", |p| {
            p.transform.case = TextCase::Capitalize
        }),
        ("text-transform", |p| p.transform.case = TextCase::MathAuto),
        ("text-transform", |p| p.transform.full_width = true),
        ("text-transform", |p| p.transform.full_size_kana = true),
        ("text-indent", |p| {
            p.indent = TextIndent {
                amount: LengthValue::Px(13.),
                hanging: true,
                each_line: false,
            }
        }),
        ("text-indent", |p| p.indent.each_line = true),
        ("text-indent", |p| p.indent.amount = LengthValue::Auto),
        ("tab-size", |p| p.tab_size = Some(TabSize::Spaces(-1.))),
        ("tab-size", |p| {
            p.tab_size = Some(TabSize::Length(LayoutUnit::from_raw(-1)))
        }),
        ("tab-size", |p| p.tab_size = Some(TabSize::Spaces(f32::NAN))),
        ("line-height", |p| p.line_height_number = Some(f32::NAN)),
    ];
    for &(name, apply) in inputs {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let wrapper = tree.insert(
            Some(root),
            BoxStyle {
                display: Display::Contents,
                ..Default::default()
            },
        );
        let child = tree.insert(Some(wrapper), BoxStyle::default());
        let mut style = TextStyle::default();
        apply(style.properties_mut());
        tree.set_text_style(child, style);
        let releases = LayoutReleases::default();
        let mut job = releases.job(1, 1, tree, SolverRegistry::new(pending));
        for solver in [Solver::Block, Solver::Flex, Solver::Grid, Solver::Columns] {
            assert_eq!(
                job.start(root, ConstraintSpace::default(), solver),
                Err(LayoutRefusal::UnlinkedSolver(name))
            );
        }
        assert_eq!(
            job.start(
                child.anonymous_text(),
                ConstraintSpace::default(),
                Solver::Block
            ),
            Err(LayoutRefusal::UnlinkedSolver(name))
        );
        assert_eq!(
            job.write(move |t| t.set_text_style(child, TextStyle::default())),
            WriteDisposition::Applied
        );
        assert_eq!(
            job.start(root, ConstraintSpace::default(), Solver::Block),
            Err(LayoutRefusal::UnsupportedSpace)
        );
    }
    let mut tree = SimpleTree::default();
    let node = tree.insert(None, BoxStyle::default());
    let mut style = TextStyle::default();
    style.properties_mut().indent.amount = LengthValue::Calc(CalcId(0));
    tree.set_text_style(node, style);
    assert_eq!(
        tree.check_subtree(node),
        Err(LayoutRefusal::InvalidLength(UnitDiagnostic::NanInput))
    );
}

#[test]
fn inherited_line_height_preserves_a_number_and_resolves_a_percentage_once() {
    fn shareable<T: Send + Sync>() {}
    shareable::<TextStyle>();
    let table = CalcTable::default();
    let mut numbered = TextStyle::default();
    numbered.font.size = 20.;
    numbered
        .set_line_height(LineHeightValue::Number(1.5), &table)
        .unwrap();
    assert_eq!(
        numbered.set_line_height(
            LineHeightValue::Length(LengthValue::Calc(CalcId(0))),
            &table
        ),
        Err(LayoutRefusal::UnlinkedSolver("line-height"))
    );
    let mut percent = numbered.clone();
    percent
        .set_line_height(
            LineHeightValue::Length(LengthValue::AuthoredPercent("150".parse().unwrap())),
            &table,
        )
        .unwrap();
    assert_eq!(percent.used_line_height(), numbered.used_line_height());
    for font in [8., 40.] {
        numbered.font.size = font;
        percent.font.size = font;
        assert_eq!(
            numbered.used_line_height().unwrap().raw(),
            (font * 1.5 * 64.) as i32
        );
        assert_eq!(percent.used_line_height().unwrap().raw(), 30 * 64);
        assert_ne!(
            percent.used_line_height(),
            numbered.used_line_height(),
            "disallowed substitution of a number for an inherited length"
        );
    }
}

#[test]
fn measured_text_refuses_paragraph_options_absent_from_its_offer() {
    for (name, set) in [
        (
            "text-indent",
            (|p: &mut TextProperties| p.indent.amount = LengthValue::Px(6.))
                as fn(&mut TextProperties),
        ),
        ("tab-size", |p| p.tab_size = Some(TabSize::Spaces(3.))),
        ("line-height", |p| p.line_height_number = Some(2.)),
    ] {
        let mut tree = SimpleTree::default();
        let node = tree.insert(
            None,
            BoxStyle {
                leaf_sizing: LeafSizing::BlockText,
                ..Default::default()
            },
        );
        let mut style = TextStyle::default();
        set(style.properties_mut());
        tree.set_text_style(node, style);
        tree.set_measured_leaf(
            node,
            tree.epoch(node),
            Some(std::rc::Rc::new(LeafMetrics::fixed([LayoutUnit::ZERO; 2]))),
        )
        .unwrap();
        let mut registry = SolverRegistry::new(pending);
        registry.register_measured_leaves();
        let releases = LayoutReleases::default();
        let mut job = releases.job(0, 0, tree, registry);
        job.start(node, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        assert!(
            matches!(job.step(&mut Budget::new(16)), Poll::Refused(LayoutRefusal::UnlinkedSolver(property)) if property == name)
        );
        assert_eq!(
            job.write(move |tree| {
                tree.set_text_style(node, TextStyle::default());
                tree.set_measured_leaf(
                    node,
                    tree.epoch(node),
                    Some(std::rc::Rc::new(LeafMetrics::fixed([LayoutUnit::ZERO; 2]))),
                )
                .unwrap();
            }),
            WriteDisposition::Applied
        );
        job.start(node, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        assert!(matches!(job.step(&mut Budget::new(64)), Poll::Done(_)));
    }
}

#[test]
fn contents_boxes_refuse_their_own_size_keywords() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    let child = tree.insert(
        Some(root),
        BoxStyle {
            display: Display::Contents,
            size: [
                LengthValue::Keyword(SizeKeyword::MaxContent),
                LengthValue::Auto,
            ],
            ..Default::default()
        },
    );
    tree.insert(Some(child), BoxStyle::default());
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, tree, SolverRegistry::new(pending));
    assert_eq!(
        job.start(root, ConstraintSpace::default(), Solver::Block),
        Err(LayoutRefusal::UnlinkedSolver("max-content"))
    );
}

#[test]
fn calculation_results_censor_nan_only_at_the_top_and_clamp_infinity() {
    let px = |px| {
        CalcValue::from(CalcExpression {
            px,
            ..Default::default()
        })
    };
    let binary = |op, a, b| CalcValue::binary(op, a, b).unwrap();
    let divided = |a| binary(CalcOperator::Divide, a, CalcValue::Number(0.));
    let half = CalcExpression {
        fraction: 0.5,
        ..Default::default()
    };
    for (value, expected) in [
        (divided(px(0.)), LayoutUnit::ZERO),
        (divided(px(10.)), LayoutUnit::MAX),
        (divided(px(-10.)), LayoutUnit::MIN),
        (
            binary(CalcOperator::Add, divided(px(0.)), px(10.)),
            LayoutUnit::ZERO,
        ),
        (
            binary(
                CalcOperator::Multiply,
                divided(half.into()),
                CalcValue::Number(0.),
            ),
            LayoutUnit::ZERO,
        ),
        (
            binary(CalcOperator::Multiply, px(1.), CalcValue::Number(f64::NAN)),
            LayoutUnit::ZERO,
        ),
    ] {
        let mut table = CalcTable::default();
        let id = table.insert_length(value).unwrap();
        let basis = LayoutUnit::from_raw(240 * 64);
        assert_eq!(
            resolve_length(LengthValue::Calc(id), Some(basis), &table),
            Ok(Some(expected))
        );
        assert_eq!(table.resolve(id, basis, Rounding::Trunc), Ok(expected));
    }
}
