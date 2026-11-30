use exact_layout::*;

fn rows(family: &str) -> impl Iterator<Item = Vec<&'static str>> + '_ {
    include_str!("../../data/controls-paragraph-runs.tsv")
        .lines()
        .map(|row| row.split('\t').collect::<Vec<_>>())
        .filter(move |row| row[0] == family)
}

fn block() -> BoxStyle {
    BoxStyle {
        display: Display::Block,
        ..Default::default()
    }
}

fn indent(amount: f32) -> TextStyle {
    let mut style = TextStyle::default();
    style.properties_mut().indent.amount = LengthValue::Px(amount);
    style
}

fn layout(
    tree: SimpleTree,
    root: NodeKey,
    solver: Solver,
    width: i32,
    advance: f32,
) -> Result<(LayoutJob, FragmentId), LayoutRefusal> {
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_block::register_block(&mut registry);
    exact_layout_flex::register_flex(&mut registry);
    let mut job = LayoutJob::new(1, 1, tree, registry);
    let space = ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(width * 64)),
            Available::MaxContent,
        ],
        EnvRevision(1),
    );
    job.start(root, space, solver)?;
    loop {
        match job.step(&mut Budget::new(32)) {
            Poll::Done(answer) => return Ok((job, answer.root)),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper { em: advance }.shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
            Poll::Yielded => (),
            Poll::Refused(reason) => return Err(reason),
        }
    }
}

#[test]
fn intrinsic_widths_include_the_first_line_indent() {
    for row in rows("intrinsic") {
        let flex = row[1] == "flex";
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display: if flex { Display::Flex } else { Display::Block },
                ..Default::default()
            },
        );
        let child = tree.insert(
            Some(root),
            BoxStyle {
                float: if flex {
                    FloatSide::None
                } else {
                    FloatSide::Left
                },
                ..block()
            },
        );
        tree.set_text_style(child, indent(20.));
        tree.set_text(child, "abc de".into());
        let solver = if flex { Solver::Flex } else { Solver::Block };
        let (job, id) = layout(
            tree,
            root,
            solver,
            row[2].parse().unwrap(),
            row[3].parse().unwrap(),
        )
        .unwrap();
        let child = job
            .arena()
            .get(job.arena().get(id).children.iter().next().unwrap().fragment);
        let lines = job.arena().lines(child.lines.unwrap());
        assert_eq!(
            child.size.width.raw(),
            row[4].parse::<i32>().unwrap(),
            "{row:?}"
        );
        assert_eq!(
            lines[0].glyphs[0].position.x.raw(),
            row[5].parse::<i32>().unwrap()
        );
    }
}

#[test]
fn first_line_indent_survives_a_float_a_positioned_box_and_an_rtl_inline() {
    let mut observations = Vec::new();
    for row in rows("prefix") {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        tree.set_text_style(root, indent(20.));
        let rtl = row[1] == "rtl";
        if rtl {
            tree.set_text(root, "a ".into());
        } else {
            tree.insert(
                Some(root),
                BoxStyle {
                    float: if row[1] == "float" {
                        FloatSide::Left
                    } else {
                        FloatSide::None
                    },
                    position: if row[1] == "absolute" {
                        Position::Absolute
                    } else {
                        Position::Static
                    },
                    size: [LengthValue::Px(10.), LengthValue::Px(15.)],
                    ..block()
                },
            );
        }
        let mut span = BoxStyle::default();
        let mut style = indent(20.);
        if rtl {
            span.writing.direction = Direction::Rtl;
            style.unicode_bidi = UnicodeBidi::Isolate;
        }
        let child = tree.insert(Some(root), span);
        tree.set_text_style(child, style);
        tree.set_text(child, "b".into());
        let actual =
            layout(tree, root, Solver::Block, 240, row[2].parse().unwrap()).map(|(job, id)| {
                let lines = job.arena().lines(job.arena().get(id).lines.unwrap());
                lines
                    .iter()
                    .flat_map(|l| &l.glyphs)
                    .find(|g| g.glyph.id == u32::from('b'))
                    .unwrap()
                    .position
                    .x
                    .raw()
            });
        if actual != Ok(row[3].parse().unwrap()) {
            observations.push((row, actual));
        }
    }
    assert!(observations.is_empty(), "{observations:?}");
}

#[test]
fn each_tab_uses_its_own_interval_and_a_strict_half_space() {
    let mut differences = Vec::new();
    for row in rows("tab") {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let advance: f32 = row[2].parse().unwrap();
        let mut style = TextStyle {
            white_space: WhiteSpace::Pre,
            ..Default::default()
        };
        let near = row[1].ends_with("near");
        if near {
            style.properties_mut().indent.amount = LengthValue::Px(advance * 0.75);
        }
        tree.set_text_style(root, style.clone());
        let span = tree.insert(Some(root), BoxStyle::default());
        let count = match row[1] {
            "span" => Some(2.),
            "strict" => Some(1.5),
            "eight" | "eight-near" => Some(8.),
            _ => None,
        };
        style.properties_mut().tab_size = count.map(TabSize::Spaces);
        tree.set_text_style(span, style);
        let prefix = if near {
            "       "
        } else if row[1] == "strict" {
            "x"
        } else {
            ""
        };
        tree.set_text(span, format!("{prefix}\tx"));
        let (job, id) = layout(tree, root, Solver::Block, 240, advance).unwrap();
        let lines = job.arena().lines(job.arena().get(id).lines.unwrap());
        let actual = lines[0].glyphs.last().unwrap().position.x.raw();
        if actual != row[3].parse::<i32>().unwrap() {
            differences.push((row, actual));
        }
    }
    assert!(differences.is_empty(), "{differences:?}");
}

#[test]
fn vertical_alignment_names_the_refused_calculation_tree() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block());
    let child = tree.insert(Some(root), BoxStyle::default());
    let half = CalcExpression {
        fraction: 0.5,
        ..Default::default()
    };
    let product =
        CalcValue::binary(CalcOperator::Multiply, half.into(), CalcValue::Number(2.)).unwrap();
    let id = tree.calc.insert_length(product).unwrap();
    tree.set_text_style(
        child,
        TextStyle {
            vertical_align: VerticalAlign::Length(LengthValue::Calc(id)),
            ..Default::default()
        },
    );
    tree.set_text(child, "x".into());
    assert_eq!(
        layout(tree, root, Solver::Block, 240, 8.).err(),
        Some(LayoutRefusal::UnlinkedSolver(
            "vertical-align calculation tree"
        ))
    );
}
