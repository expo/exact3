//! The judge of the proposed tree: batches drawn over the kernel's whole operation alphabet,
//! from drawn starting trees, each read three ways: before it is written
//! (`Kernel::proposed`), inside a staged commit that wrote it, and once the one-phase write
//! has published it. Every fact the native check reads (each node's type, tag, role and
//! popover, and its block refusal) must read alike, a batch one refuses the others refuse,
//! and the check must be asked of every batch that leaves a modal target the native pass
//! visits refused where it was not. A twin of each drawn tree takes every batch in one phase,
//! with no staged commit begun and aborted first: after each abort, what a later write reads
//! (whether the content region can be registered, which an accepted presented height refuses,
//! and the write itself) must read alike on both. Each distinct disagreement is printed with
//! the shortest batch that shows it. `EXACT_JUDGE_BATCHES` and `EXACT_JUDGE_SEED` override the
//! defaults.
#![cfg(exact_native)]
use super::support::*;
use exact_kernel::*;
use std::collections::{BTreeMap, BTreeSet};

/// Ids 1 to 10 are drawn live; 11 is never made before a batch.
const LAST: u32 = 11;
/// Batches drawn from one starting tree, each on the tree the last one left.
const CHAIN: usize = 24;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u32) -> u32 {
        (self.next() % n as u64) as u32
    }

    fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Clone>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len() as u32) as usize].clone()
    }

    fn id(&mut self) -> u32 {
        match self.below(4) {
            0 => 1 + self.below(6),
            _ => 5 + self.below(LAST - 4),
        }
    }
}

const TYPES: [NodeType; 3] = [NodeType::View, NodeType::Text, NodeType::Image];
const POSITIONS: [PositionType; 4] = [
    PositionType::Static,
    PositionType::Relative,
    PositionType::Absolute,
    PositionType::Sticky,
];

/// A prop the check or the block refusal reads, with a value.
fn prop(rng: &mut Rng) -> (PropId, PropValue) {
    match rng.below(3) {
        0 => (PropId::SemanticTag, rng.pick(&["dialog", "div"]).into()),
        1 => (
            PropId::AccessibilityRole,
            rng.pick(&["alertdialog", "dialog", "button"]).into(),
        ),
        _ => (PropId::Popover, rng.pick(&["auto", "manual"]).into()),
    }
}

/// A patch of the position row and one other, with every combination of its `written` and
/// value masks, and each unused field holding a value that is not the default.
fn patch(rng: &mut Rng) -> StyleProps {
    let mut s = StyleProps::default();
    for row in [StyleId::PositionType, StyleId::Width] {
        match rng.below(4) {
            0 => {}
            1 => s.mask.set(row),
            2 => s.written.set(row),
            _ => {
                s.mask.set(row);
                s.written.set(row);
            }
        }
    }
    s.position_type = rng.pick(&POSITIONS);
    s.width = Dimension::Points(10.0);
    s
}

/// An op of the alphabet, on an id the batch has named before half the time.
fn op(rng: &mut Rng, ops: &[Op]) -> Op {
    let id = match ops.is_empty() || rng.one_in(2) {
        true => rng.id(),
        false => id_of(&ops[rng.below(ops.len() as u32) as usize]),
    };
    match rng.below(16) {
        0..=2 => Op::CreateView {
            id,
            node_type: rng.pick(&TYPES),
        },
        3 => Op::DestroyView { id },
        4..=6 => {
            let (prop, value) = prop(rng);
            Op::SetProp { id, prop, value }
        }
        7 => Op::ClearProp {
            id,
            prop: prop(rng).0,
        },
        8 | 9 => Op::SetStyle {
            id,
            patch: Box::new(patch(rng)),
        },
        10 => {
            let mut mask = StyleMask::default();
            mask.set(rng.pick(&[StyleId::PositionType, StyleId::Width]));
            Op::ClearStyle {
                id,
                mask,
                written: rng.one_in(2),
            }
        }
        11..=13 => {
            let mut children = Vec::new();
            for _ in 0..rng.below(4) {
                let c = 2 + rng.below(LAST - 1);
                if c != id && !children.contains(&c) {
                    children.push(c);
                }
            }
            Op::SetChildren { id, children }
        }
        14 => Op::AttachRoot { id },
        _ => Op::SetLooks { id, looks: vec![] },
    }
}

fn id_of(op: &Op) -> u32 {
    match op {
        Op::CreateView { id, .. }
        | Op::DestroyView { id }
        | Op::SetProp { id, .. }
        | Op::ClearProp { id, .. }
        | Op::SetStyle { id, .. }
        | Op::ClearStyle { id, .. }
        | Op::SetChildren { id, .. }
        | Op::AttachRoot { id }
        | Op::SetLooks { id, .. } => *id,
    }
}

/// A starting tree: the content-region fixture's nodes and 7 to 10, each drawn a type, a
/// place (a child, a root, or nowhere), props and position rows, the region registered or
/// not (where it may be), and where it is not, the owner presented at 120 points or not, as
/// a host's accepted presentation leaves it. Ops the kernel refuses one at a time are left
/// out. Whether the region is registered, and whether a presented height was accepted.
fn start(rng: &mut Rng) -> (Kernel, bool, bool) {
    let mut k = fixture();
    let mut children: BTreeMap<u32, Vec<u32>> = [(1, vec![2, 6]), (2, vec![3, 5]), (3, vec![4])]
        .into_iter()
        .collect();
    let mut drawn = Vec::new();
    for id in 7..=10 {
        let node_type = rng.pick(&TYPES);
        drawn.push(vec![Op::CreateView { id, node_type }]);
        match rng.below(5) {
            0 => drawn.push(vec![Op::AttachRoot { id }]),
            1 => {}
            _ => {
                let parent = rng.pick(&[1, 2, 3, 4, 6, 7, 8, 9]);
                let list = children.entry(parent).or_default();
                list.push(id);
                drawn.push(vec![Op::SetChildren {
                    id: parent,
                    children: list.clone(),
                }]);
            }
        }
    }
    for id in 2..=10 {
        for _ in 0..rng.below(3) {
            let (prop, value) = prop(rng);
            drawn.push(vec![Op::SetProp { id, prop, value }]);
        }
        if rng.one_in(3) {
            drawn.push(vec![Op::SetStyle {
                id,
                patch: Box::new(patch(rng)),
            }]);
        }
    }
    let mut batch = 1;
    for ops in drawn {
        if k.apply(0, batch, &ops).is_ok() {
            batch += 1;
        }
    }
    let region = rng.one_in(2) && k.set_content_region(Some(binding(&k))).is_ok();
    let presented = !region && rng.one_in(2) && {
        let sample = PresentedHeight {
            node: key(&k, 2),
            epoch: k.epoch(),
            px: 120.,
        };
        (k.compute_layout_presented(1, Offer::definite(400., 300.), &[sample])).is_ok()
    };
    (k, region, presented)
}

/// What a later write reads of `k` that the tree's facts do not say: whether the content
/// region can be registered now. A registration it accepts is undone.
fn later(k: &mut Kernel) -> Result<bool, String> {
    let [owner, content, pending] = [2, 3, 5].map(|id| k.node(id).map(|n| n.key));
    let (Some(owner), Some(content), Some(pending)) = (owner, content, pending) else {
        return Err("no region's nodes".into());
    };
    let region = ContentRegion {
        owner,
        content,
        pending,
    };
    let registered = k
        .set_content_region(Some(region))
        .map_err(|e| e.to_string());
    if registered == Ok(true) {
        k.set_content_region(None).unwrap();
    }
    registered
}

#[derive(Clone, Debug, PartialEq)]
struct Fact {
    node_type: NodeType,
    tag: Option<String>,
    role: Option<String>,
    popover: bool,
    refusal: Result<(), String>,
}

type Facts = Vec<Option<Fact>>;

fn short(e: KernelError) -> String {
    let e = e.to_string();
    let named = [
        ("root", "root"),
        ("inline", "inline"),
        ("top-layer", "top-layer"),
    ];
    named
        .iter()
        .find(|(k, _)| e.contains(k))
        .map_or(e.clone(), |(_, s)| s.to_string())
}

fn read_proposed(t: &Proposed<'_>) -> Facts {
    (0..=LAST)
        .map(|id| {
            let text = |p| t.prop(id, p).and_then(|v| v.as_str()).map(String::from);
            Some(Fact {
                node_type: t.node_type(id)?,
                tag: text(PropId::SemanticTag),
                role: text(PropId::AccessibilityRole),
                popover: t.prop(id, PropId::Popover).is_some(),
                refusal: t.host_block_refusal(id).map_err(short),
            })
        })
        .collect()
}

fn read_written(k: &Kernel) -> Facts {
    (0..=LAST)
        .map(|id| {
            let n = k.node(id)?;
            let text = |p| n.props.str(p).map(String::from);
            Some(Fact {
                node_type: n.node_type,
                tag: text(PropId::SemanticTag),
                role: text(PropId::AccessibilityRole),
                popover: n.props.contains(PropId::Popover),
                refusal: k.host_block_refusal(id).map_err(short),
            })
        })
        .collect()
}

fn modal(f: &Fact) -> bool {
    invocation::is_modal_target(f.tag.as_deref(), f.role.as_deref(), f.popover)
}

/// The modal targets the native pass visits (every node under a root) that it cannot give
/// a block.
fn refused_targets(k: &Kernel, facts: &Facts) -> BTreeSet<u32> {
    let (mut out, mut stack) = (BTreeSet::new(), k.roots());
    while let Some(id) = stack.pop() {
        let Some(n) = k.node(id) else { continue };
        stack.extend(n.children());
        if let Some(Some(f)) = facts.get(id as usize) {
            if modal(f) && f.refusal.is_err() {
                out.insert(id);
            }
        }
    }
    out
}

/// A repair undone, which the judge must refuse.
#[derive(Clone, Copy, PartialEq)]
enum Seed {
    None,
    /// The check asked only of the nodes whose tag, role or popover a batch writes and the
    /// roots it makes, as it was before it read what a batch places.
    Named,
    /// The batch read as the tree before it, not the tree it proposes.
    Before,
    /// A staged commit's abort forgets the presented heights, as it did before it kept them
    /// (a layout of the staged path's tree, which clears them, after each abort).
    Forget,
    /// The staged check knows no root the staged commit added, as it did before the commit
    /// kept them: it reads the batch without its attachments.
    Unkept,
}

/// The native host's check of a batch (`engine/interim`'s `TREE_CHECK`), read before the
/// batch is written: `None` where it is not asked.
fn check(k: &Kernel, ops: &[Op], seed: Seed) -> Option<Result<(), String>> {
    let named = |op: &&Op| match op {
        Op::SetProp { prop, .. } | Op::ClearProp { prop, .. } => matches!(
            prop,
            PropId::SemanticTag | PropId::AccessibilityRole | PropId::Popover
        ),
        Op::AttachRoot { .. } => true,
        _ => false,
    };
    let (asked, ops) = match seed {
        Seed::Named => {
            let named: Vec<Op> = ops.iter().filter(named).cloned().collect();
            (!named.is_empty(), named)
        }
        _ => (k.asks_targets(ops), ops.to_vec()),
    };
    let read = k.proposed(&ops, |t| t.target_refusal(&ops).map_err(short));
    asked.then(|| read.unwrap_or_else(|e| Err(e.to_string())))
}

/// The native host's check of a batch as a runner with a list makes it: asked of the tree
/// before the batch, then read after the staged commit has written all of it, with nothing
/// pending. `None` where it is not asked; `Some(None)` where the batch is not staged.
fn staged_check(k: &mut Kernel, batch: u64, ops: &[Op], seed: Seed) -> Option<Option<bool>> {
    let asked = k.asks_targets(ops);
    let read: Vec<Op> = match seed {
        Seed::Unkept => (ops.iter())
            .filter(|op| !matches!(op, Op::AttachRoot { .. }))
            .cloned()
            .collect(),
        _ => ops.to_vec(),
    };
    if k.begin_document_commit(0, batch, ops, None).is_err() {
        return asked.then_some(None);
    }
    let refusal = k.proposed(&[], |t| t.target_refusal(&read).is_ok());
    assert!(k.abort_document_commit());
    asked.then(|| Some(refusal.unwrap_or(false)))
}

/// What two readings of one batch disagree on, named by kind, and the node it is of.
fn differ(pair: &str, a: &Result<Facts, ()>, w: &Result<Facts, ()>) -> Option<(String, u32)> {
    let (a, w) = match (a, w) {
        (Err(()), Err(())) => return None,
        (Ok(_), Err(())) => return Some((format!("{pair} accepts a batch the write refuses"), 0)),
        (Err(()), Ok(_)) => return Some((format!("{pair} refuses a batch the write accepts"), 0)),
        (Ok(a), Ok(w)) => (a, w),
    };
    let at = a.iter().zip(w).position(|(a, w)| a != w)?;
    let field = match (&a[at], &w[at]) {
        (Some(_), None) => "keeps a node the write does not".into(),
        (None, Some(_)) => "lacks a node the write keeps".into(),
        (Some(a), Some(w)) if a.node_type != w.node_type => "node type".into(),
        (Some(a), Some(w)) if a.tag != w.tag => "tag".into(),
        (Some(a), Some(w)) if a.role != w.role => "role".into(),
        (Some(a), Some(w)) if a.popover != w.popover => "popover".into(),
        (Some(a), Some(w)) => format!("refusal {:?}, written {:?}", a.refusal, w.refusal),
        (None, None) => unreachable!(),
    };
    Some((format!("{pair} {field}"), at as u32))
}

/// The first of what the batch did to `id`, in this order, or did to the region: a kind's
/// cause.
fn context(ops: &[Op], id: u32, dropped: bool) -> &'static str {
    let did = |f: &dyn Fn(&Op) -> bool| ops.iter().any(f);
    let position = |m: &StyleMask| m.has(StyleId::PositionType);
    if dropped {
        "its region's owner destroyed"
    } else if did(&|op| matches!(op, Op::CreateView { id: at, .. } if *at == id)) {
        "made in the batch"
    } else if did(&|op| match op {
        Op::SetStyle { id: at, patch } => *at == id && position(&patch.mask.union(patch.written)),
        Op::ClearStyle { id: at, mask, .. } => *at == id && position(mask),
        _ => false,
    }) {
        "its position written"
    } else if did(&|op| matches!(op, Op::SetChildren { children, .. } if children.contains(&id))) {
        "moved"
    } else if did(&|op| matches!(op, Op::SetChildren { id: at, .. } if *at == id)) {
        "its children set"
    } else if did(&|op| matches!(op, Op::AttachRoot { id: at } if *at == id)) {
        "made a root"
    } else {
        "untouched"
    }
}

/// One op, briefly.
fn show(op: &Op) -> String {
    let row = |s: &StyleProps, r| (s.mask.has(r), s.written.has(r));
    match op {
        Op::SetStyle { id, patch } => format!(
            "SetStyle {id}: position (set, written) {:?} value {:?}, width {:?}",
            row(patch, StyleId::PositionType),
            patch.position_type,
            row(patch, StyleId::Width)
        ),
        Op::ClearStyle { id, mask, written } => format!(
            "ClearStyle {id}: position {}, width {}, written {written}",
            mask.has(StyleId::PositionType),
            mask.has(StyleId::Width)
        ),
        Op::SetLooks { id, looks } => format!("SetLooks {id}: {} looks", looks.len()),
        op => format!("{op:?}"),
    }
}

/// The tree as the kernel holds it, for a failure's report.
fn describe(k: &Kernel, region: bool) -> String {
    let mut out = format!("region registered: {region}; roots {:?}\n", k.roots());
    for id in 1..=LAST {
        let Some(n) = k.node(id) else { continue };
        let pos = |m: StyleMask| m.has(StyleId::PositionType);
        out += &format!(
            "  {id}: {:?} parent {:?} children {:?} tag {:?} role {:?} popover {:?} position (set {}, written {}, {:?})\n",
            n.node_type,
            n.parent,
            n.children(),
            n.props.str(PropId::SemanticTag),
            n.props.str(PropId::AccessibilityRole),
            n.props.str(PropId::Popover),
            pos(n.style.mask),
            pos(n.style.written),
            n.style.position_type,
        );
    }
    out
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Each distinct disagreement in `batches` drawn from `seed`, with `undone` armed: its
/// shortest batch's length and report.
fn judge(batches: u64, seed: u64, undone: Seed) -> BTreeMap<String, (usize, String)> {
    let mut rng = Rng(seed);
    let mut kinds: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut drawn, mut accepted, mut asked, mut presented) = (0u64, 0u64, 0u64, 0u64);
    while drawn < batches {
        let at = rng.0;
        let (mut k, region, height) = start(&mut rng);
        // The one-phase path's kernel: each batch written as on `k`, no staged commit first.
        let (mut twin, ..) = start(&mut Rng(at));
        presented += height as u64;
        let owner = k.node(2).map(|n| n.key);
        for _ in 0..CHAIN {
            drawn += 1;
            let mut ops = Vec::new();
            for _ in 0..1 + rng.below(8) {
                ops.push(op(&mut rng, &ops));
            }
            let before = read_written(&k);
            let held = region && k.node(2).map(|n| n.key) == owner;
            let tree = describe(&k, held);
            let pending: &[Op] = if undone == Seed::Before { &[] } else { &ops };
            let proposed = k.proposed(pending, read_proposed).map_err(|_| ());
            let staged = match k.begin_document_commit(0, drawn, &ops, None) {
                Err(_) => Err(()),
                Ok(()) => {
                    let read = k.proposed(&[], read_proposed).map_err(|_| ());
                    assert!(k.abort_document_commit());
                    read
                }
            };
            let check = check(&k, &ops, undone);
            asked += check.is_some() as u64;
            // The check as the staged path asks it answers as the one-phase check does.
            let staged_check = staged_check(&mut k, drawn, &ops, undone);
            let one_phase = check.as_ref().map(|c| c.is_ok());
            let staged_answer = staged_check.map(|c| c.unwrap_or(false));
            let staged_differs =
                staged_check.is_none_or(|c| c.is_some()) && staged_answer != one_phase;
            if undone == Seed::Forget {
                let _ = k.compute_layout(1, Offer::definite(400., 300.));
            }
            // A staged commit aborted is a one-phase refusal: nothing a later write reads.
            let registration = match region {
                true => None,
                false => Some((later(&mut k), later(&mut twin))),
            };
            let refused_before = refused_targets(&k, &before);
            let written = k
                .apply(0, drawn, &ops)
                .map(|_| read_written(&k))
                .map_err(|_| ());
            accepted += written.is_ok() as u64;
            let twin_written = twin.apply(0, drawn, &ops).map(|_| read_written(&twin));
            let dropped = held && k.node(2).map(|n| n.key) != owner;
            let mut found: Vec<String> = [
                differ("proposed", &proposed, &written),
                differ("staged", &staged, &written),
            ]
            .into_iter()
            .flatten()
            .map(|(kind, id)| format!("{kind}: {}", context(&ops, id, dropped)))
            .collect();
            if staged_differs {
                found.push(format!(
                    "the staged check answers {staged_answer:?}, the one-phase check {one_phase:?}"
                ));
            }
            let height = ["", " (a presented height)"][height as usize];
            if let Some((staged, one_phase)) = registration.filter(|(a, b)| a != b) {
                found.push(format!(
                    "a staged abort is not a refusal: region registration {staged:?}, after a \
                     one-phase refusal {one_phase:?}{height}"
                ));
            }
            if written != twin_written.map_err(|_| ()) {
                found.push(format!(
                    "a staged abort is not a refusal: the next write reads otherwise{height}"
                ));
            }
            if let Ok(facts) = &written {
                let after = refused_targets(&k, facts);
                let new = after.difference(&refused_before).next();
                match (&check, new) {
                    (None | Some(Ok(())), Some(&id)) => found.push(format!(
                        "the check, {}, accepts a batch leaving a target refused ({}, {}): {}",
                        ["not asked", "asked"][check.is_some() as usize],
                        facts[id as usize]
                            .as_ref()
                            .unwrap()
                            .refusal
                            .as_ref()
                            .unwrap_err(),
                        match before[id as usize]
                            .as_ref()
                            .is_some_and(|f| f.refusal.is_err() && modal(f))
                        {
                            true => "newly under a root",
                            false => "newly refused",
                        },
                        context(&ops, id, dropped)
                    )),
                    (Some(Err(why)), _) if after.is_empty() => {
                        let unattached = (1..=LAST).any(|id| {
                            facts[id as usize]
                                .as_ref()
                                .is_some_and(|f| modal(f) && f.refusal.is_err())
                        });
                        found.push(format!(
                            "the check refuses ({why}) a batch leaving none refused{}",
                            [" (and no target)", " (a target under no root)"][unattached as usize]
                        ))
                    }
                    _ => {}
                }
            }
            for kind in found {
                let shorter = kinds.get(&kind).is_none_or(|(n, _)| ops.len() < *n);
                if shorter {
                    let ops: Vec<_> = ops.iter().map(show).collect();
                    let report = format!("{tree}  batch:\n    {}", ops.join("\n    "));
                    kinds.insert(kind, (ops.len(), report));
                }
            }
        }
    }
    eprintln!(
        "{drawn} batches (seed {seed}): {accepted} written, {asked} asked of the check, \
         {presented} trees with a presented height, {} kinds",
        kinds.len()
    );
    for (kind, (len, report)) in &kinds {
        eprintln!("== {kind} ({len} ops)\n{report}");
    }
    kinds
}

#[test]
fn the_proposed_tree_is_the_written_tree() {
    let (batches, seed) = (
        env("EXACT_JUDGE_BATCHES", 200_000),
        env("EXACT_JUDGE_SEED", 1),
    );
    let kinds = judge(batches, seed, Seed::None);
    assert!(kinds.is_empty(), "{} kinds of disagreement", kinds.len());
}

/// The judge refuses a check asked only of the nodes a batch names, a batch read as the tree
/// before it, a staged abort that forgets the presented heights, and a staged check that
/// knows no root its commit added.
#[test]
fn the_judge_refuses_each_repair_undone() {
    for (undone, kind) in [
        (Seed::Named, "the check, not asked, accepts"),
        (Seed::Before, "proposed "),
        (
            Seed::Forget,
            "a staged abort is not a refusal: region registration",
        ),
        (Seed::Unkept, "the staged check answers Some(true)"),
    ] {
        let kinds = judge(20_000, 1, undone);
        assert!(kinds.keys().any(|k| k.starts_with(kind)), "{kind}");
    }
}
