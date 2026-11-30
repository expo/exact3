use exact_layout::*;
use std::num::NonZeroU16;

fn fixture(columns: bool, linked: bool) -> (LayoutJob, NodeKey) {
    let mut tree = SimpleTree::default();
    let mut style = BoxStyle {
        display: Display::Block,
        size: [LengthValue::Px(63.), LengthValue::Px(15.)],
        ..BoxStyle::default()
    };
    if columns {
        style.column_style_mut().count = NonZeroU16::new(2);
        style.column_style_mut().fill = ColumnFill::Auto;
    }
    let root = tree.insert(None, style);
    for _ in 0..2 {
        tree.insert(
            Some(root),
            BoxStyle {
                display: Display::Block,
                size: [LengthValue::Auto, LengthValue::Px(15.)],
                ..BoxStyle::default()
            },
        );
    }
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    if linked {
        exact_layout_columns::register_columns(&mut registry);
    }
    (LayoutJob::new(1, 1, tree, registry), root)
}

fn run(job: &mut LayoutJob, root: NodeKey) -> Result<AcceptedLayout, LayoutRefusal> {
    let space = ConstraintSpace::root([Available::MaxContent; 2], EnvRevision(0));
    job.start(root, space, Solver::Block)?;
    for _ in 0..1024 {
        match job.step(&mut Budget::new(1)) {
            Poll::Done(layout) => return Ok(layout),
            Poll::Refused(reason) => return Err(reason),
            Poll::Yielded => (),
            other => panic!("{other:?}"),
        }
    }
    panic!("layout did not finish");
}

#[test]
fn only_a_multicol_container_selects_the_optional_factory() {
    let make = |columns, linked| {
        let (mut job, root) = fixture(columns, linked);
        let layout = run(&mut job, root)?;
        let fragment = job.arena().get(layout.root);
        let second = fragment.children.get(1).unwrap();
        Ok(second.offset)
    };
    assert_eq!(make(false, false), make(false, true));
    assert_eq!(
        make(true, false),
        Err(LayoutRefusal::UnlinkedSolver("columns"))
    );
    let second = make(true, true).unwrap();
    assert!(second.x > LayoutUnit::ZERO);
    assert_eq!(second.y, LayoutUnit::ZERO);
}

/// A decimal percentage gap resolves as its `calc()` spelling does (LLP 1186 §1.1), and
/// the gaps are summed before the one division. 9% of 60 px is 345.6 units a gap, so five
/// gaps are 1,728 units; 25 gaps of 3.5% of 58 px are 3,248, which puts the last column
/// at 3,688. A gap rounded before it is multiplied gives 1,727 and 3,247.
#[test]
fn an_authored_percentage_gap_equals_its_calc_spelling() {
    let offsets = |width: f32, columns: u16, percent: &str, calc: bool| {
        let mut tree = SimpleTree::default();
        let percent: AuthoredPercentage = percent.parse().unwrap();
        let gap = if calc {
            LengthValue::Calc(tree.calc.insert(CalcExpression {
                percent,
                ..Default::default()
            }))
        } else {
            LengthValue::AuthoredPercent(percent)
        };
        let mut style = BoxStyle {
            display: Display::Block,
            size: [LengthValue::Px(width), LengthValue::Px(15.)],
            ..BoxStyle::default()
        };
        style.column_style_mut().count = NonZeroU16::new(columns);
        style.column_style_mut().fill = ColumnFill::Auto;
        style.column_style_mut().gap = gap;
        let root = tree.insert(None, style);
        for _ in 0..columns {
            tree.insert(
                Some(root),
                BoxStyle {
                    display: Display::Block,
                    size: [LengthValue::Auto, LengthValue::Px(15.)],
                    ..BoxStyle::default()
                },
            );
        }
        let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
        exact_layout_columns::register_columns(&mut registry);
        let mut job = LayoutJob::new(1, 1, tree, registry);
        let layout = run(&mut job, root).unwrap();
        let fragment = job.arena().get(layout.root);
        let column = |i| fragment.children.get(i).unwrap().offset.x.raw();
        (0..usize::from(columns)).map(column).collect::<Vec<_>>()
    };
    for calc in [false, true] {
        assert_eq!(offsets(60., 5, "9", calc), [0, 837, 1674, 2512, 3349]);
        assert_eq!(offsets(58., 25, "3.5", calc)[24], 3688);
    }
}
