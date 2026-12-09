//! Drive the public frame protocol without consulting or constructing a node cache.
use exact_layout::*;
use std::rc::Rc;

pub fn solve(
    tree: &SimpleTree,
    root: NodeKey,
    space: ConstraintSpace,
    registry: &SolverRegistry,
) -> CanonicalTree {
    let arena = FragmentArena::default();
    let answer = question(
        tree,
        &arena,
        registry,
        Question {
            node: root,
            solver: Solver::Block,
            kind: QuestionKind::Layout(space),
        },
    );
    let FrameAnswer::Layout(id) = answer else {
        unreachable!()
    };
    let result = canonicalize_fragment_tree(&arena, id);
    arena.release(id);
    result
}
pub fn question(
    tree: &SimpleTree,
    arena: &FragmentArena,
    registry: &SolverRegistry,
    q: Question,
) -> FrameAnswer {
    ask(tree, arena, registry, q, true)
}

fn ask(
    tree: &SimpleTree,
    arena: &FragmentArena,
    registry: &SolverRegistry,
    mut q: Question,
    root: bool,
) -> FrameAnswer {
    let key = match &mut q.kind {
        QuestionKind::Measure(sp) | QuestionKind::Layout(sp) => {
            sp.layout_root = root;
            let id = arena.intern_space(sp, tree.deps(q.node));
            *sp = arena.space(id);
            Some((id, tree.epoch(q.node)))
        }
        _ => None,
    };
    let mut f = (registry.factory(q.solver))(q.node, &q.kind).unwrap();
    let mut child = None;
    let mut shaping = Vec::new();
    let release = |ans| {
        if let Some(FrameAnswer::Layout(id)) = ans {
            arena.release(id)
        }
    };
    loop {
        let proof = match child {
            Some(FrameAnswer::Layout(id)) => Some(arena.get(id).proof),
            _ => None,
        };
        let mut ctx = StepContext {
            prior: None,
            tree,
            arena,
            node: q.node,
            key,
            child: child.map(Ok),
            child_proof: proof,
            provisional: None,
            shaping: &shaping,
            inline_cache: None,
        };
        match f.step(&mut ctx, &mut Budget::new(64)) {
            FrameStep::Continue => (),
            FrameStep::Refuse(error) => panic!("uncached solver refused the layout: {error:?}"),
            FrameStep::Ask(q) => {
                release(child.take());
                child = Some(ask(tree, arena, registry, q, false));
            }
            FrameStep::Shape(inputs) => {
                shaping = inputs
                    .into_iter()
                    .map(|(_, i)| Ok(Rc::new(DeterministicShaper::default().shape(&i.request()))))
                    .collect();
            }
            FrameStep::Finish(a) => {
                release(child);
                if let Some((id, _)) = key {
                    arena.release_space(id)
                }
                return a;
            }
        }
    }
}
