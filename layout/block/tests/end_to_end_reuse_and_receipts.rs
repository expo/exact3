#![forbid(unsafe_code)]
mod common;
#[path = "common/policies.rs"]
mod policies;
#[path = "common/uncached.rs"]
mod uncached;
use common::*;
use exact_layout::*;
use std::collections::{HashMap, HashSet};
use std::{fs, path::Path};

fn all_solvers() -> SolverRegistry {
    let mut r = registry();
    policies::register(&mut r);
    r
}
fn mixed(seed: u32) -> (SimpleTree, NodeKey, NodeKey) {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let mut state = seed;
    let mut random = |limit: u32| {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 8) % limit
    };
    let mut parents = vec![root];
    let mut target = root;
    for i in 1..32 {
        let parent = parents[random(parents.len() as u32) as usize];
        let branch = i <= 5 || i % 5 == 0;
        let mut style = block();
        if branch {
            if !(i + seed).is_multiple_of(3) {
                style.display = Display::Flex;
            }
            if random(2) == 1 {
                style.flex_direction = FlexDirection::Column
            }
            if random(2) == 1 {
                style.align_items = AlignItems::Baseline;
            }
        } else if i % 3 == 0 {
            style.size[0] = LengthValue::Px((random(60) + 2) as f32);
            style.aspect_ratio = Some(AspectRatio::new(1.5, 1.));
        } else if i % 3 == 1 {
            style.size = [
                LengthValue::Px((random(70) + 2) as f32),
                LengthValue::Px((random(18) + 2) as f32),
            ];
        }
        let n = t.insert(Some(parent), style);
        if branch {
            parents.push(n);
            if i == 2 && seed.is_multiple_of(2) {
                target = n;
            }
        } else if i % 3 == 2 {
            t.set_text(n, "ab cd ".repeat((random(4) + 1) as usize));
        }
    }
    (t, root, target)
}
fn insertion(t: &mut SimpleTree, p: NodeKey) {
    let n = t.insert(Some(p), sized(11., 13.));
    t.reparent(n, p, 0);
}
fn identities(arena: &FragmentArena, root: FragmentId) -> HashSet<FragmentId> {
    let mut result = HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if result.insert(id) {
            stack.extend(arena.get(id).children.iter().map(|e| e.fragment));
        }
    }
    result
}
/// Recreate this corpus's live input records in key order, then restore child order and epochs.
fn rehydrate(input: &SimpleTree, root: NodeKey) -> SimpleTree {
    let mut nodes = vec![root];
    let mut i = 0;
    while i < nodes.len() {
        nodes.extend_from_slice(input.children(nodes[i]));
        i += 1;
    }
    nodes.sort_unstable();
    let mut t = SimpleTree::default();
    for &n in &nodes {
        assert_eq!(t.insert(None, input.style(n).clone()), n);
        t.set_text(n, input.text(n).to_owned());
        t.set_text_style(n, input.text_style(n).clone());
    }
    for &p in &nodes {
        for (i, &n) in input.children(p).iter().enumerate() {
            t.reparent(n, p, i);
        }
    }
    for epoch in 1..=input.epoch(root).0 {
        t.begin_turn();
        for &n in &nodes {
            if input.epoch(n) == Epoch(epoch) {
                t.touch(n)
            }
        }
    }
    t
}
#[test]
#[ignore = "hourly: compares 128 generated mixed trees"]
fn insertion_reuse_without_origin_and_incremental_equals_fresh() {
    let (mut reused, mut total, mut moved) = (0, 0, 0);
    for seed in 1..=128 {
        let (t, root, target) = mixed(seed);
        let w = 220 + (seed % 41) as i32;
        let mut job = LayoutJob::new(1, 1, t, all_solvers());
        let old = run(&mut job, root, w, 64).root;
        let before = identities(job.arena(), old);
        let prev = fresh_walk(job.arena(), old);
        assert_eq!(
            job.write(move |t| insertion(t, target)),
            WriteDisposition::Applied
        );
        let id = run(&mut job, root, w, 64).root;
        let after = identities(job.arena(), id);
        let scene = fresh_walk(job.arena(), id);
        for &id in before.intersection(&after) {
            let f = job.arena().get(id);
            let k = (f.node, f.index);
            moved += usize::from(
                scene.records[&k].placement.offset != prev.records[&k].placement.offset,
            );
            reused += 1;
        }
        total += after.len();
        let canonical = canonicalize_fragment_tree(job.arena(), id);
        let (mut t, r, p) = mixed(seed);
        t.begin_turn();
        insertion(&mut t, p);
        let mut fresh = LayoutJob::new(2, 1, t, all_solvers());
        let id = run(&mut fresh, r, w, u32::MAX).root;
        assert_eq!(
            canonical,
            canonicalize_fragment_tree(fresh.arena(), id),
            "fresh seed {seed}"
        );
        assert_eq!(
            canonical,
            uncached::solve(job.tree(), root, space(w), &all_solvers()),
            "uncached seed {seed}"
        );
        let mut restored = LayoutJob::new(3, 1, rehydrate(job.tree(), root), all_solvers());
        let id = run(&mut restored, root, w, 13).root;
        assert_eq!(
            canonical,
            canonicalize_fragment_tree(restored.arena(), id),
            "rehydrated seed {seed}"
        );
    }
    println!(
        "insertion reused {reused}/{total} ({:.3}%), including {moved} with changed parent-relative offsets",
        100. * reused as f64 / total as f64
    );
    assert!(100 * reused >= 60 * total);
    assert!(moved > 0);
}
fn apply_checked(job: &LayoutJob, a: &AcceptedLayout, scene: &mut SceneModel) -> LayoutReceipt {
    let mut diff = ReceiptDiffJob::new(job.arena(), scene.root, a.root);
    let receipt = loop {
        if let Some(r) = diff.step(&mut Budget::new(1)) {
            break r;
        }
    };
    assert_eq!(receipt, a.receipt);
    apply_receipt(scene, &receipt).unwrap();
    assert_eq!(*scene, fresh_walk(job.arena(), a.root));
    receipt
}
fn refused(
    before: SceneModel,
    expected: &SceneModel,
    mut bad: LayoutReceipt,
    drop: impl Fn(&ReceiptOp) -> bool,
) {
    let count = bad.ops.len();
    bad.ops.retain(|op| !drop(op));
    assert!(count > bad.ops.len());
    let mut scene = before;
    apply_receipt(&mut scene, &bad).unwrap();
    assert_ne!(&scene, expected);
}
#[test]
fn receipt_edits_moves_removals_and_cached_return() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let group = t.insert(Some(root), block());
    let text = t.insert(Some(group), block());
    t.set_text(text, "alpha".into());
    let empty1 = t.insert(Some(root), block());
    let empty2 = t.insert(Some(root), block());
    let mut job = session(t);
    let mut scene = SceneModel::default();
    let a = run(&mut job, root, 140, 64);
    apply_checked(&job, &a, &mut scene);
    assert_eq!(
        job.write(move |t| t.set_text(text, "changed words".into())),
        WriteDisposition::Applied
    );
    let old = scene.clone();
    let a = run(&mut job, root, 140, 64);
    let r = apply_checked(&job, &a, &mut scene);
    refused(
        old,
        &scene,
        r,
        |op| matches!(op,ReceiptOp::Update{key,..}if key.0==text),
    );
    assert_eq!(
        job.write(move |t| insertion(t, root)),
        WriteDisposition::Applied
    );
    let a = run(&mut job, root, 140, 64);
    apply_checked(&job, &a, &mut scene);
    let inserted = job.tree().children(root)[0];
    let b = run(&mut job, root, 80, 64);
    apply_checked(&job, &b, &mut scene);
    let old = scene.clone();
    let back = run(&mut job, root, 140, 64);
    assert_eq!(a.root, back.root);
    let r = apply_checked(&job, &back, &mut scene);
    refused(old, &scene, r, |_| true);
    assert_eq!(
        job.write(move |t| t.remove(inserted)),
        WriteDisposition::Applied
    );
    let old = scene.clone();
    let a = run(&mut job, root, 140, 64);
    let r = apply_checked(&job, &a, &mut scene);
    refused(
        old,
        &scene,
        r,
        |op| matches!(op,ReceiptOp::Remove{key}if key.0==inserted),
    );
    assert_eq!(
        job.write(move |t| t.reparent(text, root, 0)),
        WriteDisposition::Applied
    );
    let a = run(&mut job, root, 140, 64);
    apply_checked(&job, &a, &mut scene);
    let before = [empty1, empty2].map(|n| scene.records[&(n, 0)].placement);
    assert_eq!(before[0].offset, before[1].offset);
    assert_eq!(
        job.write(move |t| {
            let i = t.children(root).iter().position(|&n| n == empty1).unwrap();
            t.reparent(empty2, root, i)
        }),
        WriteDisposition::Applied
    );
    let a = run(&mut job, root, 140, 64);
    let r = apply_checked(&job, &a, &mut scene);
    assert!(r
        .ops
        .iter()
        .any(|o| matches!(o,ReceiptOp::Reorder{key,..}if key.0==empty2)));
}
#[test]
fn linked_shape_and_balance_policies_run_in_registry() {
    for solver in [Solver::Shapes, Solver::Balance] {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        if solver == Solver::Shapes {
            t.insert(
                Some(root),
                BoxStyle {
                    float: FloatSide::Left,
                    ..sized(40., 30.)
                },
            );
        } else {
            t.set_text_style(
                root,
                TextStyle {
                    text_wrap: TextWrap::Balance,
                    ..Default::default()
                },
            );
        }
        let inline = t.insert(Some(root), BoxStyle::default());
        t.set_text(inline, "a b c d e".into());
        let mut job = LayoutJob::new(1, 1, t, all_solvers());
        job.start(root, space(85), solver).unwrap();
        let a = finish(&mut job, 1);
        let f = job.arena().get(a.root);
        let actual = line_summaries(job.arena(), &f);
        if solver == Solver::Shapes {
            assert_eq!(actual[0].1, px(40));
        } else {
            use exact_text::{
                items::Items,
                lines::{BalancePolicy, Prepared, Settings},
            };
            let mut host = DeterministicShaper::default();
            let p = Prepared::new(
                &Items::plain("a b c d e"),
                &[job.tree().text_style(root).clone()],
                Settings {
                    width: px(85),
                    ..Default::default()
                },
                &mut host,
            )
            .unwrap();
            let expected: Vec<_> = p
                .balanced(
                    &mut host,
                    BalancePolicy {
                        select: exact_text_balance::select,
                        max_lines: 6,
                    },
                )
                .into_iter()
                .map(|l| (l.bytes.end, l.origin, l.block, l.used))
                .collect();
            assert_eq!(actual, expected);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Workload {
    List,
    Paragraph,
    Grid,
    Word,
    Removal,
}
impl Workload {
    fn tree(self) -> (SimpleTree, NodeKey) {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        match self {
            Self::List => {
                for _ in 0..2000 {
                    let row = t.insert(Some(root), block());
                    for _ in 0..4 {
                        t.insert(Some(row), sized(30., 4.));
                    }
                }
            }
            Self::Paragraph => t.set_text(root, "aa ".repeat(20_000)),
            Self::Word => t.set_text(root, "x".repeat(50_000)),
            Self::Grid => {
                let s = BoxStyle {
                    display: Display::Grid,
                    grid: GridStyle {
                        columns: vec![GridTrackSize::Length(LengthValue::Px(5.)); 100],
                        rows: vec![GridTrackSize::Length(LengthValue::Px(5.)); 20],
                    },
                    ..block()
                };
                let grid = t.insert(Some(root), s);
                for _ in 0..2000 {
                    t.insert(Some(grid), sized(2., 2.));
                }
            }
            Self::Removal => {
                for _ in 0..10000 {
                    t.insert(Some(root), sized(3., 4.));
                }
            }
        }
        (t, root)
    }
    fn start(self, limit: u32) -> (LayoutJob, NodeKey) {
        let (t, root) = self.tree();
        let mut job = session(t);
        if matches!(self, Self::Removal) {
            run(&mut job, root, 512, limit);
            assert_eq!(
                job.write(move |t| t.remove(t.children(root)[0])),
                WriteDisposition::Applied
            );
        } else {
            run(&mut job, root, 390, limit);
        }
        job.start(root, space(512), Solver::Block).unwrap();
        (job, root)
    }
}
fn slice(job: &mut LayoutJob, limit: u32) -> (Option<FragmentId>, u32) {
    let mut b = Budget::new(limit);
    let result = match job.step(&mut b) {
        Poll::Done(a) => Some(a.root),
        Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
        Poll::Yielded => {
            assert_eq!(b.remaining, 0);
            None
        }
        Poll::NeedsShaping(batch) => {
            assert!(!batch.requests.is_empty());
            for (ticket, i) in batch.requests {
                job.deliver_shaping(
                    ticket,
                    Ok(DeterministicShaper::default().shape(&i.request())),
                )
                .unwrap();
            }
            None
        }
    };
    assert!(b.spent <= limit);
    (result, b.spent)
}
#[test]
#[ignore = "hourly: slices, cancels and restarts large block, grid and text inputs"]
fn bounded_runs_and_cancelled_restart() {
    for (case, min_polls) in [
        (Workload::List, 157),
        (Workload::Paragraph, 20),
        (Workload::Word, 7),
        (Workload::Grid, 32),
        (Workload::Removal, 156),
    ] {
        let (mut job, root) = case.start(64);
        let (mut calls, mut peak) = (0, 0);
        let id = loop {
            let (result, spent) = slice(&mut job, 64);
            calls += 1;
            peak = peak.max(spent);
            if let Some(id) = result {
                break id;
            }
        };
        assert!(calls >= min_polls, "{case:?} finished in {calls} slices");
        let expected = canonicalize_fragment_tree(job.arena(), id);
        let (mut unlimited, _) = case.start(u32::MAX);
        let other = finish(&mut unlimited, u32::MAX).root;
        assert_eq!(
            canonicalize_fragment_tree(unlimited.arena(), other),
            expected
        );
        let (mut restarted, _) = case.start(64);
        let old = restarted.accepted_root();
        for _ in 0..(calls / 2).max(1) {
            assert!(slice(&mut restarted, 64).0.is_none())
        }
        restarted.cancel();
        assert_eq!(restarted.accepted_root(), old);
        let id = run(&mut restarted, root, 512, 64).root;
        assert_eq!(
            canonicalize_fragment_tree(restarted.arena(), id),
            expected,
            "restart {case:?}"
        );
        println!("{case:?}: {calls} polls, peak {peak} charged units");
    }
}
fn sources(path: &Path, in_src: bool, out: &mut Vec<std::path::PathBuf>) {
    for d in fs::read_dir(path).unwrap() {
        let entry = d.unwrap();
        let p = entry.path();
        if entry.file_type().unwrap().is_dir() {
            sources(&p, in_src || entry.file_name() == "src", out);
        } else if in_src && p.extension().is_some_and(|v| v == "rs") {
            out.push(p);
        }
    }
}
fn process_state(src: &str) -> bool {
    let mut tokens = Vec::new();
    let mut start = 0;
    for (index, ch) in src.char_indices() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '\'') {
            continue;
        }
        if start < index {
            tokens.push(&src[start..index]);
        }
        start = index + ch.len_utf8();
        if matches!(ch, '!' | ';' | '(' | ')' | '[' | ']' | '{' | '}') {
            tokens.push(&src[index..start]);
        }
    }
    if start < src.len() {
        tokens.push(&src[start..]);
    }
    if tokens.windows(2).any(|w| w == ["thread_local", "!"]) {
        return true;
    }
    for (i, _) in tokens.iter().enumerate().filter(|(_, t)| **t == "static") {
        if tokens.get(i + 1) == Some(&"mut") {
            return true;
        }
        let mut depth = 0usize;
        for &t in &tokens[i + 1..] {
            if matches!(
                t,
                "OnceLock"
                    | "LazyLock"
                    | "RwLock"
                    | "Mutex"
                    | "AtomicBool"
                    | "AtomicPtr"
                    | "AtomicIsize"
                    | "AtomicUsize"
                    | "AtomicI8"
                    | "AtomicI16"
                    | "AtomicI32"
                    | "AtomicI64"
                    | "AtomicI128"
                    | "AtomicU8"
                    | "AtomicU16"
                    | "AtomicU32"
                    | "AtomicU64"
                    | "AtomicU128"
            ) {
                return true;
            }
            match t {
                ";" if depth == 0 => break,
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => (),
            }
        }
    }
    false
}
#[test]
fn no_process_state_and_interleaved_sessions() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let mut files = vec![];
    for dir in ["layout", "text"] {
        sources(&base.join(dir), false, &mut files);
    }
    assert!(files.len() > 25);
    println!("scanned {} layout and text source files", files.len());
    for file in &files {
        assert!(
            !process_state(&fs::read_to_string(file).unwrap()),
            "{file:?}"
        );
    }
    assert!(!process_state(
        "static BYTES: [u8; 1] = [0]; fn f(_: AtomicU64) {}"
    ));
    for bad in [
        "thread_local! { static X: Cell<u32> = Cell::new(0) }",
        "static mut X:u32=1;",
        "std::thread_local! {static X: Cell<u32> = make();}",
        "static X: std::sync::Mutex<u32> = make();",
        "static X: OnceLock<u8> = make();",
        "static X: LazyLock<u8> = make();",
        "static X: RwLock<u8> = make();",
        "static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);",
        "static STATE: ([u8; 1], AtomicU64) = make();",
        "static POINTER:AtomicPtr<u8>=make();",
    ] {
        assert!(process_state(bad), "{bad}");
    }
    let start = |seed: u32| {
        let (t, root, _) = mixed(seed);
        let mut j = LayoutJob::new(seed.into(), 1, t, all_solvers());
        j.start(root, space(100 + seed as i32), Solver::Block)
            .unwrap();
        j
    };
    let seeds = [2, 51];
    let mut jobs = seeds.map(start);
    let mut results = HashMap::new();
    let mut turns = 0;
    while results.len() != 2 {
        for (i, j) in jobs.iter_mut().enumerate() {
            if let std::collections::hash_map::Entry::Vacant(e) = results.entry(i) {
                if let (Some(id), _) = slice(j, 1) {
                    e.insert(canonicalize_fragment_tree(j.arena(), id));
                }
            }
        }
        turns += 1;
    }
    assert!(turns > 32);
    for (i, seed) in seeds.into_iter().enumerate() {
        let mut j = start(seed);
        let a = finish(&mut j, u32::MAX);
        assert_eq!(results[&i], canonicalize_fragment_tree(j.arena(), a.root));
    }
}
