use super::common;
use common::*;
use exact_layout::*;

fn width(tree: &mut SimpleTree, pixels: f64) -> LengthValue {
    let floor = CalcExpression {
        px: 20.,
        ..Default::default()
    };
    let preferred = CalcExpression {
        px: pixels,
        percent: "60".parse().unwrap(),
        ..Default::default()
    };
    let value =
        CalcValue::compare(CalcFunction::Max, vec![floor.into(), preferred.into()]).unwrap();
    LengthValue::Calc(tree.calc.insert_value(value))
}

fn tree(display: Display) -> (SimpleTree, NodeKey, NodeKey) {
    let mut tree = SimpleTree::default();
    let mut parent = sized(223., 130.);
    parent.display = display;
    let root = tree.insert(None, parent);
    let original = width(&mut tree, 7.);
    let mut child = sized(0., 15.);
    child.size[0] = original;
    let item = tree.insert(Some(root), child);
    (tree, root, item)
}

fn edit(tree: &mut SimpleTree, item: NodeKey, pixels: f64) {
    let mut style = tree.style(item).clone();
    style.size[0] = width(tree, pixels);
    tree.set_style(item, style);
}

#[test]
fn comparison_length_edits_equal_fresh_in_block_flex_and_grid() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for pixels in [-141., -62., 0., 7.5, 13., 80.] {
            let (input, root, item) = tree(display);
            let mut retained = session(input);
            retained.start(root, space(500), solver).unwrap();
            finish(&mut retained, 16);
            assert_eq!(
                retained.write(move |t| edit(t, item, pixels)),
                WriteDisposition::Applied
            );
            retained.start(root, space(500), solver).unwrap();
            let edited = finish(&mut retained, 16).root;

            let (mut input, root, item) = tree(display);
            input.begin_turn();
            edit(&mut input, item, pixels);
            let mut fresh = session(input);
            fresh.start(root, space(500), solver).unwrap();
            let expected = finish(&mut fresh, 128).root;
            assert_eq!(
                canonicalize_fragment_tree(retained.arena(), edited),
                canonicalize_fragment_tree(fresh.arena(), expected),
                "{display:?} at {pixels}px"
            );
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum MathEdit {
    /// The pixel term of the sum.
    Pixels(f64),
    /// The floor, `max()`'s first argument.
    Floor(f64),
    /// The parent's width: the percentage basis.
    Basis(f32),
}

fn comparison(tree: &mut SimpleTree, floor: f64, pixels: f64) -> LengthValue {
    let floor = CalcExpression {
        px: floor,
        ..Default::default()
    };
    let preferred = CalcExpression {
        px: pixels,
        percent: "60".parse().unwrap(),
        ..Default::default()
    };
    let value =
        CalcValue::compare(CalcFunction::Max, vec![floor.into(), preferred.into()]).unwrap();
    LengthValue::Calc(tree.calc.insert_value(value))
}

/// Applies an edit; `terms` holds the current floor and pixel term.
fn apply_math(
    tree: &mut SimpleTree,
    root: NodeKey,
    item: NodeKey,
    terms: &mut [f64; 2],
    edit: MathEdit,
) {
    match edit {
        MathEdit::Pixels(v) => terms[1] = v,
        MathEdit::Floor(v) => terms[0] = v,
        MathEdit::Basis(width) => {
            let mut style = tree.style(root).clone();
            style.size[0] = LengthValue::Px(width);
            tree.set_style(root, style);
            return;
        }
    }
    let mut style = tree.style(item).clone();
    style.size[0] = comparison(tree, terms[0], terms[1]);
    tree.set_style(item, style);
}

/// Generated edits to a comparison width in block, flex and grid: its pixel
/// term, its floor and the percentage basis, each crossing the point where
/// the other argument wins, and cancelled layouts between them. After each,
/// the edited layout is byte for byte the fresh one, and both arguments won
/// along the way.
#[test]
fn generated_comparison_edits_equal_fresh_and_cross_the_bound() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        let (input, root, item) = tree(display);
        let mut retained = session(input);
        let mut log = Vec::new();
        let mut state = 0x2545_f491_u32;
        let mut next = |below: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) % below
        };
        let mut terms = [20., 7.];
        let mut wins = [0usize; 2];
        for _ in 0..40 {
            let edit = match next(4) {
                0 => MathEdit::Pixels(f64::from(next(200)) - 150.),
                1 => MathEdit::Floor(f64::from(next(120))),
                2 => MathEdit::Basis(40. + next(300) as f32),
                _ => {
                    retained.start(root, space(500), solver).unwrap();
                    let mut budget = Budget::new(3);
                    let _ = retained.step(&mut budget);
                    retained.cancel();
                    continue;
                }
            };
            log.push(edit);
            let mut applied = terms;
            assert_eq!(
                retained.write(move |t| apply_math(t, root, item, &mut applied, edit)),
                WriteDisposition::Applied
            );
            if let MathEdit::Pixels(v) = edit {
                terms[1] = v;
            }
            if let MathEdit::Floor(v) = edit {
                terms[0] = v;
            }
            retained.start(root, space(500), solver).unwrap();
            let edited = finish(&mut retained, 16).root;
            let (mut input, root, item) = tree(display);
            let mut replay = [20., 7.];
            for &edit in &log {
                input.begin_turn();
                apply_math(&mut input, root, item, &mut replay, edit);
            }
            let basis = match input.style(root).size[0] {
                LengthValue::Px(width) => f64::from(width),
                _ => unreachable!(),
            };
            wins[usize::from(0.6 * basis + replay[1] > replay[0])] += 1;
            let mut fresh = session(input);
            fresh.start(root, space(500), solver).unwrap();
            let expected = finish(&mut fresh, 128).root;
            assert_eq!(
                canonicalize_fragment_tree(retained.arena(), edited),
                canonicalize_fragment_tree(fresh.arena(), expected),
                "{display:?} after {edit:?}"
            );
        }
        assert!(
            wins.iter().all(|&n| n > 0),
            "{display:?}: each argument won: {wins:?}"
        );
    }
}
