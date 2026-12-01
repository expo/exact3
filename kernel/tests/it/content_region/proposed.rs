//! The tree a batch proposes answers each block refusal as the tree does once the batch is
//! written: a root, an inline run or image, and, while a content region is registered, a box
//! not in the top layer (a popover whose author made it `sticky` is not).
#![cfg(exact_native)]
use super::support::*;
use exact_kernel::*;

fn create(id: u32, node_type: NodeType) -> Op {
    Op::CreateView { id, node_type }
}

/// A box made in the content branch (7) and the rest of `ops` after it.
fn made(rest: Vec<Op>) -> Vec<Op> {
    let mut ops = vec![
        create(7, NodeType::View),
        Op::SetChildren {
            id: 3,
            children: vec![4, 7],
        },
    ];
    ops.extend(rest);
    ops
}

fn popover(id: u32) -> Op {
    Op::SetProp {
        id,
        prop: PropId::Popover,
        value: "auto".into(),
    }
}

/// `position: sticky`, authored where `written`.
fn sticky(id: u32, written: bool) -> Op {
    let mut s = StyleProps::default();
    s.mask = mask(&[StyleId::PositionType]);
    s.position_type = PositionType::Sticky;
    if written {
        s.written = mask(&[StyleId::PositionType]);
    }
    Op::SetStyle {
        id,
        patch: Box::new(s),
    }
}

/// Each batch, whether a content region is registered, the refusal it gives node 7 once
/// written, and whether its last op decides that.
type Batch = (&'static str, bool, Vec<Op>, Option<&'static str>, bool);

fn batches() -> Vec<Batch> {
    let run = vec![
        create(7, NodeType::Text),
        Op::SetChildren {
            id: 4,
            children: vec![7],
        },
    ];
    let image = vec![
        create(7, NodeType::Image),
        Op::SetChildren {
            id: 4,
            children: vec![7],
        },
    ];
    let image_in_run = vec![
        create(8, NodeType::Text),
        create(7, NodeType::Image),
        Op::SetChildren {
            id: 8,
            children: vec![7],
        },
        Op::SetChildren {
            id: 4,
            children: vec![8],
        },
    ];
    let cleared = vec![
        popover(7),
        Op::ClearProp {
            id: 7,
            prop: PropId::Popover,
        },
    ];
    vec![
        ("a box", false, made(vec![]), None, false),
        (
            "a root",
            false,
            vec![create(7, NodeType::View), Op::AttachRoot { id: 7 }],
            Some("root"),
            true,
        ),
        ("an inline run", false, run, Some("inline"), true),
        ("an inline image", false, image, Some("inline"), true),
        // Its paragraph is the run's, so the image is no paragraph's own inline image.
        ("an image in a run", false, image_in_run, None, true),
        (
            "a box in a region",
            true,
            made(vec![]),
            Some("top-layer"),
            false,
        ),
        (
            "a popover in a region",
            true,
            made(vec![popover(7)]),
            None,
            true,
        ),
        (
            "a cleared popover",
            true,
            made(cleared),
            Some("top-layer"),
            true,
        ),
        (
            "a sticky popover",
            true,
            made(vec![popover(7), sticky(7, true)]),
            Some("top-layer"),
            true,
        ),
        (
            "an unwritten sticky popover",
            true,
            made(vec![popover(7), sticky(7, false)]),
            None,
            false,
        ),
    ]
}

fn answer(r: Result<(), KernelError>) -> Result<(), String> {
    r.map_err(|e| e.to_string())
}

/// Each batch's tree, read before it is written, answers each node's refusal as the written
/// tree does. The seed reads the batch without its last op, and where that op decides, the
/// answer differs.
#[test]
fn a_proposed_tree_refuses_a_block_as_the_written_tree_does() {
    for (name, region, ops, refusal, decides) in batches() {
        let mut k = fixture();
        if region {
            register(&mut k);
        }
        let ids = 1..=8;
        let read = |k: &Kernel, ops: &[Op]| {
            (ids.clone())
                .map(|id| {
                    k.proposed(ops, |t| answer(t.host_block_refusal(id)))
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let (proposed, seeded) = (read(&k, &ops), read(&k, &ops[..ops.len() - 1]));
        k.apply(1, 1, &ops).unwrap();
        let written: Vec<_> = (ids.clone())
            .map(|id| answer(k.host_block_refusal(id)))
            .collect();
        assert_eq!(proposed, written, "{name}");
        match (refusal, &written[6]) {
            (None, Ok(())) => {}
            (Some(why), Err(e)) => assert!(e.contains(why), "{name}: {e}"),
            (want, got) => panic!("{name}: node 7 answers {got:?}, not {want:?}"),
        }
        assert_eq!(seeded[6] != written[6], decides, "{name}: the seed");
    }
}

/// A `dialog` text in the fixture's paragraph (4), written with no check: a refused target
/// under root 1. Node 8, a paragraph under no root, holds another (9). Node 10 is a `dialog`
/// view under no root.
fn refused_targets() -> Kernel {
    let mut k = fixture();
    let dialog = |id| Op::SetProp {
        id,
        prop: PropId::SemanticTag,
        value: "dialog".into(),
    };
    let ops = vec![
        create(7, NodeType::Text),
        dialog(7),
        Op::SetChildren {
            id: 4,
            children: vec![7],
        },
        create(8, NodeType::Text),
        create(9, NodeType::Text),
        dialog(9),
        Op::SetChildren {
            id: 8,
            children: vec![9],
        },
        create(10, NodeType::View),
        dialog(10),
    ];
    k.apply(1, 1, &ops).unwrap();
    k
}

/// A root attached again changes nothing: the check is not asked of it, and asked, it walks
/// nothing, so the refused target the root already holds is not its refusal. Attaching the
/// paragraph that is no root is asked, and its target refused: the walk the root attached
/// again does not take. The `dialog` view under no root made a root is asked and refused. Each
/// answers alike in one phase, the check read before the write, and staged as a runner with a
/// list asks it, read after the write with nothing pending.
#[test]
fn a_root_attached_again_asks_and_walks_nothing() {
    let mut k = refused_targets();
    let mut read = |ops: &[Op]| {
        let asked = k.asks_targets(ops);
        let one_phase = k.proposed(ops, |t| answer(t.target_refusal(ops))).unwrap();
        k.begin_document_commit(0, 2, ops, None).unwrap();
        let staged = k.proposed(&[], |t| answer(t.target_refusal(ops))).unwrap();
        assert!(k.abort_document_commit());
        assert_eq!(one_phase, staged, "{ops:?}: one phase, then staged");
        (asked, one_phase)
    };
    assert_eq!(read(&[Op::AttachRoot { id: 1 }]), (false, Ok(())));
    let (asked, refusal) = read(&[Op::AttachRoot { id: 8 }]);
    assert!(asked);
    assert!(
        refusal.is_err_and(|e| e.contains("inline")),
        "the walk refuses"
    );
    let (asked, refusal) = read(&[Op::AttachRoot { id: 10 }]);
    assert!(asked);
    assert!(
        refusal.is_err_and(|e| e.contains("a root is laid out")),
        "the new root refuses"
    );
}
