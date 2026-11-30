use exact_layout::*;

fn paragraph(
    mut tree: SimpleTree,
    text: &str,
    style: TextStyle,
    advance: f32,
) -> (LayoutSize, std::rc::Rc<Vec<LineRecord>>) {
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            size: [LengthValue::Px(200.), LengthValue::Auto],
            ..Default::default()
        },
    );
    tree.set_text_style(root, style);
    tree.set_text(root, text.into());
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
                return (root.size, job.arena().lines(root.lines.unwrap()));
            }
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper { em: advance }.shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn seeded_paragraph_properties_must_match_the_pinned_origins_stops_and_heights() {
    for row in include_str!("../../data/controls-text-properties.tsv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = row.split('\t').collect();
        let read = |s: &str| s.parse::<i32>().unwrap();
        let mut tree = SimpleTree::default();
        let mut style = TextStyle {
            white_space: WhiteSpace::Pre,
            ..Default::default()
        };
        match fields.as_slice() {
            ["indent", value, first, second] => {
                let amount = match *value {
                    "13px" => LengthValue::Px(13.),
                    "-7px" => LengthValue::Px(-7.),
                    "12.5%" => LengthValue::AuthoredPercent("12.5".parse().unwrap()),
                    "calc(5% + 2px)" => LengthValue::Calc(tree.calc.insert(CalcExpression {
                        percent: "5".parse().unwrap(),
                        px: 2.,
                        ..Default::default()
                    })),
                    _ => panic!("{row}"),
                };
                style.properties_mut().indent.amount = amount;
                let (_, lines) = paragraph(tree, "x\nx", style, 8.);
                let starts: Vec<_> = lines.iter().map(|l| l.glyphs[0].position.x.raw()).collect();
                assert_eq!(starts, [read(first), read(second)], "{row}");
                assert_ne!(starts, [0, 0], "dropping the indent must disagree");
            }
            ["tab", value, space, first, second, after_text] => {
                let advance: f32 = space.parse().unwrap();
                style.properties_mut().tab_size =
                    Some(if let Some(px) = value.strip_suffix("px") {
                        TabSize::Length(
                            LayoutUnit::from_f64(px.parse().unwrap(), Rounding::Trunc).unwrap(),
                        )
                    } else {
                        TabSize::Spaces(value.parse().unwrap())
                    });
                for (text, expected) in [("\tx", first), ("\t\tx", second), ("xxx\tx", after_text)]
                {
                    let (_, lines) = paragraph(SimpleTree::default(), text, style.clone(), advance);
                    assert_eq!(
                        lines[0].glyphs.last().unwrap().position.x.raw(),
                        read(expected),
                        "{row}, {text:?}"
                    );
                }
                let wrong = if read(first) == 0 { 8. } else { 0. };
                style.properties_mut().tab_size = Some(TabSize::Spaces(wrong));
                let (_, seeded) = paragraph(SimpleTree::default(), "\tx", style, advance);
                assert_ne!(
                    seeded[0].glyphs.last().unwrap().position.x.raw(),
                    read(first),
                    "{row}"
                );
            }
            ["height", value, font, expected] => {
                style.font.size = 20.;
                let value = match *value {
                    "1.5" => LineHeightValue::Number(1.5),
                    "150%" => LineHeightValue::Length(LengthValue::AuthoredPercent(
                        "150".parse().unwrap(),
                    )),
                    "calc(50% + 5px)" => LineHeightValue::Length(LengthValue::Calc(
                        tree.calc.insert(CalcExpression {
                            percent: "50".parse().unwrap(),
                            px: 5.,
                            ..Default::default()
                        }),
                    )),
                    "13px" => LineHeightValue::Length(LengthValue::Px(13.)),
                    _ => panic!("{row}"),
                };
                style.set_line_height(value, &tree.calc).unwrap();
                style.font.size = font.parse().unwrap();
                let (size, _) = paragraph(tree, "x\nx", style, 8.);
                assert_eq!(size.height.raw(), read(expected), "{row}");
            }
            _ => panic!("{row}"),
        }
    }
}
