use exact_layout::*;

#[test]
fn seeded_calculated_width_operand_must_match_the_capture() {
    for row in include_str!("../../data/controls-calculated-width.tsv")
        .lines()
        .skip(1)
    {
        let (basis, expected) = row.split_once('\t').unwrap();
        let expected: i32 = expected.parse().unwrap();
        let Ok(basis) = basis.parse::<f32>() else {
            assert_eq!(special_offset(basis).raw(), expected, "{row}");
            continue;
        };
        for seeded in [false, true] {
            let px = |px| {
                CalcValue::from(CalcExpression {
                    px,
                    ..Default::default()
                })
            };
            let binary = |op, a, b| CalcValue::binary(op, a, b).unwrap();
            let half = CalcExpression {
                percent: "50".parse().unwrap(),
                ..Default::default()
            };
            let max = CalcValue::compare(CalcFunction::Max, vec![px(15.), half.into()]).unwrap();
            let difference = binary(
                CalcOperator::Subtract,
                max,
                px(if seeded { 4. } else { 5. }),
            );
            let number = binary(CalcOperator::Divide, difference, px(2.));
            let expression = binary(
                CalcOperator::Add,
                px(1.),
                binary(CalcOperator::Multiply, number, px(3.)),
            );
            let mut tree = SimpleTree::default();
            let id = tree.calc.insert_length(expression).unwrap();
            let block = |width| BoxStyle {
                display: Display::Block,
                size: [width, LengthValue::Auto],
                ..Default::default()
            };
            let root = tree.insert(None, block(LengthValue::Px(basis)));
            tree.insert(Some(root), block(LengthValue::Calc(id)));
            let mut job = LayoutJob::new(
                0,
                0,
                tree,
                SolverRegistry::new(exact_layout_block::block_factory),
            );
            job.start(root, ConstraintSpace::default(), Solver::Block)
                .unwrap();
            loop {
                match job.step(&mut Budget::new(32)) {
                    Poll::Yielded => (),
                    Poll::Done(a) => {
                        let root = job.arena().get(a.root);
                        let child = job.arena().get(root.children.get(0).unwrap().fragment);
                        assert_eq!(child.size.width.raw() == expected, !seeded, "{row}");
                        break;
                    }
                    other => panic!("{other:?}"),
                }
            }
        }
    }
}

fn special_offset(name: &str) -> LayoutUnit {
    let px = |px| {
        CalcValue::from(CalcExpression {
            px,
            ..Default::default()
        })
    };
    let binary = |op, a, b| CalcValue::binary(op, a, b).unwrap();
    let divide = |length| binary(CalcOperator::Divide, length, CalcValue::Number(0.));
    let value = match name {
        "zero-over-zero" => binary(CalcOperator::Add, px(7.), divide(px(0.))),
        "positive-over-zero" | "negative-over-zero" => {
            let numerator = if name == "positive-over-zero" {
                10.
            } else {
                -10.
            };
            CalcValue::compare(
                CalcFunction::Clamp,
                vec![px(-100.), divide(px(numerator)), px(100.)],
            )
            .unwrap()
        }
        "percentage-indeterminate" | "negative-zero-divisor" => {
            let tenth = CalcExpression {
                percent: "10".parse().unwrap(),
                ..Default::default()
            };
            if name == "percentage-indeterminate" {
                binary(
                    CalcOperator::Multiply,
                    divide(tenth.into()),
                    CalcValue::Number(0.),
                )
            } else {
                let quotient = binary(CalcOperator::Divide, tenth.into(), CalcValue::Number(-0.));
                CalcValue::compare(CalcFunction::Clamp, vec![px(-100.), quotient, px(100.)])
                    .unwrap()
            }
        }
        _ => panic!("unknown displacement {name}"),
    };
    let mut table = CalcTable::default();
    let id = table.insert_length(value).unwrap();
    table
        .resolve(id, LayoutUnit::from_raw(140 * 64), Rounding::Trunc)
        .unwrap()
}
