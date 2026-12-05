//! `1190/bounded-turns` (LLP 1190 C4): the calls a core layout turn makes that nothing
//! interrupts, publication included, and what a host waits for.
//!
//! Every poll of the core's layout driver, alone and inside a product's resumable turns,
//! and every host poll of `CoreSession::turn_async`, `Turn::remove_async` and layout
//! retirement is one run and is judged against the 1,000,000-instruction bound.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "../../../layout/block/tests/bounded_runs/calibration.rs"]
mod calibration;
#[allow(dead_code)]
#[path = "../../cost/src/counter.rs"]
mod counter;
#[path = "bounded_runs/held.rs"]
mod held;
#[path = "bounded_runs/product.rs"]
mod product;
#[path = "../../../layout/block/tests/bounded_runs/trees.rs"]
mod trees;

use exact_core::{
    layout_seam::{Constraints, LayoutDriver, LayoutKind, TextSource},
    style_ir::{self, ComputedStyle, StyleValue},
    SlotId,
};
use exact_layout::{
    BoxStyle, Budget, Display, FlexDirection, LayoutCheckpoints, LayoutTree, LengthValue,
};
use trees::{build, Tree};

fn computed(style: &BoxStyle, mut s: ComputedStyle) -> ComputedStyle {
    let value = |l: LengthValue| match l {
        LengthValue::Px(px) => StyleValue::Length((px * 64.).round() as i32),
        LengthValue::Auto => StyleValue::Auto,
        _ => panic!("unexpected property tree length {l:?}"),
    };
    s.display = match style.display {
        Display::Flex => style_ir::Display::Flex,
        Display::Grid => style_ir::Display::Grid,
        _ => style_ir::Display::Block,
    };
    s.flex_direction = match style.flex_direction {
        FlexDirection::Column => style_ir::FlexDirection::Column,
        _ => style_ir::FlexDirection::Row,
    };
    s.width = value(style.size[0]);
    s.height = value(style.size[1]);
    s.padding = style.padding.map(value);
    s.gap = style.gap.map(value);
    s
}

type Driver = exact_core_layout::CoreLayoutDriver;
const BOUND: u64 = 1_000_000;

/// Use the core's style computation for declarations held in private fields.
fn template(property: style_ir::StylePropId, value: StyleValue) -> ComputedStyle {
    let mut session = exact_core::CoreSession::new(1);
    session.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
    let id = session
        .turn(|turn| {
            let id = turn.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(6400, 6400),
                Default::default(),
            )?;
            turn.set_style_value(id, property, Some(style_ir::StyleOperand::Value(value)))?;
            Ok(id)
        })
        .unwrap();
    let style = session.computed_style(id).unwrap().clone();
    style
}

#[derive(Default)]
struct Pass {
    samples: Vec<(u64, u64)>,
    sites: Vec<(&'static str, usize)>,
}
impl Pass {
    fn site(&mut self, name: &'static str) {
        self.sites.push((name, self.samples.len()));
    }
    fn read<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let (v, cost, system) = counter::marked(f);
        self.samples.push((cost.instructions, system));
        v
    }
}

fn flush(driver: &mut Driver, pass: &mut Pass, cancel: bool) {
    let text = TextSource::default();
    let mut emit = |_| Ok(());
    let slices = LayoutCheckpoints::default();
    let mut work = pass.read(|| Box::pin(driver.flush_at(&text, &mut emit, &slices)));
    for step in 1.. {
        if let std::task::Poll::Ready(result) =
            pass.read(|| slices.poll(work.as_mut(), &mut Budget::new(1)))
        {
            result.unwrap();
            assert!(!cancel);
            break;
        }
        if cancel && step == 10_000 {
            break;
        }
    }
    pass.read(|| drop(work));
}

fn turn_end(driver: &mut Driver, pass: &mut Pass, undo: bool) {
    pass.site(if undo { "rollback" } else { "commit" });
    while !pass.read(|| {
        if undo {
            driver.rollback_step(&mut Budget::new(1)).is_some()
        } else {
            driver.commit_step(&mut Budget::new(1))
        }
    }) {}
}

fn read(tree: Tree, concrete: bool) -> Pass {
    if !concrete {
        return product::read(tree);
    }
    use style_ir::StylePropId as P;
    let grow = template(P::FLEX_GROW, StyleValue::Factor(1f32.to_bits()));
    let bold = template(P::WEIGHT, StyleValue::Keyword(700));
    let (data, root, _) = build(tree);
    let mut pass = Pass::default();
    pass.site("new");
    let mut driver = pass.read(exact_core_layout::inspectable_driver);
    let id = |node: exact_layout::NodeKey| SlotId::initial(node.index);
    let viewport = |width| Constraints::new(width * 64, 844 * 64);
    pass.site("begin");
    pass.read(|| driver.begin());
    let mut stack = vec![root];
    pass.site("mount");
    while let Some(node) = stack.pop() {
        let parent = data.parent(node).map(id);
        let text = data.text(node);
        let kind = if text.is_empty() {
            LayoutKind::Container
        } else {
            LayoutKind::Text
        };
        let style = data.style(node);
        let base = if style.flex_grow == 1. {
            grow.clone()
        } else if data.text_style(node).font.weight == 700 {
            bold.clone()
        } else {
            Default::default()
        };
        let style = computed(style, base);
        pass.read(|| {
            driver.mount(
                id(node),
                parent,
                kind,
                &style,
                text,
                parent.is_none().then(|| viewport(390)),
            )
        })
        .unwrap();
        stack.extend(data.children(node).iter().rev().copied());
    }
    for width in [390, 430] {
        if width == 430 {
            pass.site("begin");
            pass.read(|| driver.begin());
            pass.site("constrain");
            pass.read(|| driver.constrain_root(id(root), viewport(width)))
                .unwrap();
            if tree == Tree::Removal {
                pass.site("unmount");
                let first = id(data.children(root)[0]);
                while !pass.read(|| driver.unmount(first)).unwrap() {}
            }
        }
        pass.site(if width == 390 { "layout" } else { "resize" });
        flush(&mut driver, &mut pass, false);
        turn_end(&mut driver, &mut pass, false);
    }
    pass.site("begin");
    pass.read(|| driver.begin());
    pass.site("constrain");
    pass.read(|| driver.constrain_root(id(root), viewport(390)))
        .unwrap();
    pass.site("revalidate");
    flush(&mut driver, &mut pass, false);
    turn_end(&mut driver, &mut pass, true);
    if tree == Tree::Release {
        pass.site("begin");
        pass.read(|| driver.begin());
        pass.site("constrain");
        pass.read(|| driver.constrain_root(id(root), viewport(410)))
            .unwrap();
        pass.site("cancel");
        flush(&mut driver, &mut pass, true);
        turn_end(&mut driver, &mut pass, true);
    }
    pass.site("end");
    let owner = pass.read(|| driver.retire());
    pass.site("reclamation");
    while !pass.read(|| owner.step(&mut Budget::new(1))) {}
    pass.site("owner-drop");
    pass.read(|| drop(owner));
    pass
}

const COLD: &str = "EXACT_LAYOUT_CORE_COLD";

#[test]
#[ignore = "cold product pass, invoked by its warm reader"]
fn cold_driver_reading() {
    use std::io::Write;
    let Some(file) = std::env::var_os(COLD) else {
        return;
    };
    let tree: usize = std::env::var("EXACT_LAYOUT_CORE_TREE")
        .unwrap()
        .parse()
        .unwrap();
    let concrete = std::env::var("EXACT_LAYOUT_CORE_CONCRETE").unwrap() == "1";
    let pass = read(Tree::ALL[tree], concrete);
    let mut output = std::io::BufWriter::new(std::fs::File::create(file).unwrap());
    for (_, at) in pass.sites {
        output.write_all(&(at as u64).to_le_bytes()).unwrap();
    }
    for (instructions, system) in pass.samples {
        output.write_all(&instructions.to_le_bytes()).unwrap();
        output.write_all(&system.to_le_bytes()).unwrap();
    }
    output.flush().unwrap();
}

fn cold(tree: usize, concrete: bool, sites: &[(&'static str, usize)]) -> Pass {
    let file = std::env::temp_dir().join(format!(
        "exact-layout-core-{}-{tree}-{concrete}",
        std::process::id()
    ));
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "cold_driver_reading",
            "--ignored",
            "--test-threads=1",
        ])
        .env(COLD, &file)
        .env("EXACT_LAYOUT_CORE_TREE", tree.to_string())
        .env(
            "EXACT_LAYOUT_CORE_CONCRETE",
            if concrete { "1" } else { "0" },
        )
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(file).unwrap();
    let mut words = bytes
        .chunks_exact(8)
        .map(|word| u64::from_le_bytes(word.try_into().unwrap()));
    for &(name, at) in sites {
        assert_eq!(
            words.next(),
            Some(at as u64),
            "{name} changed its start on the cold pass"
        );
    }
    let samples = std::iter::from_fn(|| Some((words.next()?, words.next().unwrap()))).collect();
    Pass {
        samples,
        sites: sites.to_vec(),
    }
}

/// Every poll of every tree, each judged by its lower bound, and with the product's
/// driver every host poll of `CoreSession::turn_async` and retirement, bracketed with no
/// inner bracket.
fn check(concrete: bool) {
    assert!(!cfg!(debug_assertions));
    let mut failures = vec![];
    // The readings past the bound raw of calls judged under it, the calls they are
    // readings of, and the calls among them with no reading under the bound raw.
    let (mut crossings, mut crossed, mut unresolved) = (0, 0, 0);
    let mut longest_host = (0, String::new());
    // The core's driver is read on the thirteen trees it was qualified on; the
    // paragraphs of 400,000 and 1,000,000 characters are the standalone solver's.
    for (index, tree) in Tree::ALL.into_iter().enumerate().take(Tree::SEAM) {
        let mut passes: Vec<_> = (0..4).map(|_| read(tree, concrete)).collect();
        passes.push(cold(index, concrete, &passes[0].sites));
        loop {
            let first = &passes[0];
            for p in &passes[1..] {
                assert_eq!(p.sites, first.sites, "{tree:?} checkpoint boundaries");
                assert_eq!(p.samples.len(), first.samples.len(), "{tree:?} checkpoints");
            }
            let mut quiet = true;
            let mut reports = vec![];
            let mut over = vec![];
            for (site, &(name, start)) in first.sites.iter().enumerate() {
                let end = first
                    .sites
                    .get(site + 1)
                    .map_or(first.samples.len(), |s| s.1);
                let mut peak = (0, 0, 0);
                let mut raw = 0;
                for i in start..end {
                    let own = passes.iter().map(|p| p.samples[i].1).min().unwrap();
                    let mut whole = vec![];
                    for p in &passes {
                        let (instructions, system) = p.samples[i];
                        raw = raw.max(instructions);
                        let cost = calibration::own_instructions(instructions, system, own);
                        if cost > peak.0 {
                            peak = (cost, i - start, system);
                        }
                        if !calibration::disturbed(instructions, system, own) {
                            whole.push(instructions);
                        }
                        if instructions > BOUND {
                            over.push((name, i - start, i));
                        }
                    }
                    if whole.len() < 2 && passes.len() == 9 {
                        let samples: Vec<_> = passes.iter().map(|p| p.samples[i]).collect();
                        println!(
                            "UNQUIET {} {name} step {} {samples:?}",
                            tree.name(),
                            i - start
                        );
                    }
                    quiet &= whole.len() >= 2;
                }
                reports.push((name, peak, raw));
            }
            if !quiet && passes.len() < 9 {
                passes.push(read(tree, concrete));
                continue;
            }
            if !quiet {
                failures.push(format!("{tree:?} unquiet"));
            }
            // Every reading past the bound raw is named, with its pass, its allowance
            // and the adjusted figure, beside the readings of the same step under the
            // bound raw: a step with none of those is unresolved, and fails.
            over.dedup();
            for (name, step, i) in over {
                let readings: Vec<(u64, u64)> = passes.iter().map(|p| p.samples[i]).collect();
                let call = format!("{} {name} step {step}", tree.name());
                crossings += calibration::report(&call, &readings, BOUND, Some(4));
                crossed += 1;
                if !calibration::crossings(&readings, BOUND).1 {
                    unresolved += 1;
                    failures.push(format!("{call} is unresolved"));
                }
            }
            for (name, (cost, ordinal, _), raw) in reports {
                println!(
                    "POLL {} {name} {cost} raw {raw} step {ordinal} passes {}",
                    tree.name(),
                    passes.len()
                );
                if cost > BOUND {
                    failures.push(format!("{tree:?} {name} step {ordinal} {cost}"));
                }
            }
            break;
        }
        if concrete {
            continue;
        }
        let mut host_passes: Vec<_> = (0..4).map(|_| product::turns(tree)).collect();
        loop {
            let first = &host_passes[0];
            for p in &host_passes[1..] {
                assert_eq!(p.sites, first.sites, "{tree:?} host checkpoint boundaries");
                assert_eq!(
                    p.samples.len(),
                    first.samples.len(),
                    "{tree:?} host checkpoints"
                );
            }
            let mut quiet = true;
            let mut reports = vec![];
            let mut over = vec![];
            for (site, &(name, start)) in first.sites.iter().enumerate() {
                let end = first
                    .sites
                    .get(site + 1)
                    .map_or(first.samples.len(), |s| s.1);
                let mut peak = (0, 0, 0);
                let mut raw = 0;
                for i in start..end {
                    let own = host_passes.iter().map(|p| p.samples[i].1).min().unwrap();
                    let mut whole = vec![];
                    for p in &host_passes {
                        let (instructions, system) = p.samples[i];
                        raw = raw.max(instructions);
                        let cost = calibration::own_instructions(instructions, system, own);
                        if cost > peak.0 {
                            peak = (cost, i - start, system);
                        }
                        if !calibration::disturbed(instructions, system, own) {
                            whole.push(instructions);
                        }
                        if instructions > BOUND {
                            over.push((name, i - start, i));
                        }
                    }
                    quiet &= whole.len() >= 2;
                }
                reports.push((name, peak, raw));
            }
            if !quiet && host_passes.len() < 9 {
                host_passes.push(product::turns(tree));
                continue;
            }
            if !quiet {
                failures.push(format!("{tree:?} host unquiet"));
            }
            over.dedup();
            for (name, step, i) in over {
                let readings: Vec<(u64, u64)> = host_passes.iter().map(|p| p.samples[i]).collect();
                let call = format!("host {} {name} step {step}", tree.name());
                crossings += calibration::report(&call, &readings, BOUND, None);
                crossed += 1;
                if !calibration::crossings(&readings, BOUND).1 {
                    unresolved += 1;
                    failures.push(format!("{call} is unresolved"));
                }
            }
            for (name, (cost, ordinal, _), raw) in reports {
                println!(
                    "HOST {} {name} {cost} raw {raw} step {ordinal} passes {}",
                    tree.name(),
                    host_passes.len()
                );
                if cost > longest_host.0 {
                    longest_host = (cost, format!("{} {name} step {ordinal}", tree.name()));
                }
                if cost > BOUND {
                    failures.push(format!("host {tree:?} {name} step {ordinal} {cost}"));
                }
            }
            break;
        }
    }
    println!(
        "VERDICT {} trees: {crossings} readings past the bound raw on {crossed} calls judged \
         under it, {unresolved} of those calls unresolved",
        Tree::SEAM
    );
    if !concrete {
        println!("HOST longest {} {}", longest_host.1, longest_host.0);
        assert!(!held::stands(), "cost.turn-checkpoints is closed");
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn each_poll_of_a_core_turn_and_the_whole_turn() {
    check(false);
}

#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn each_driver_checkpoint() {
    check(true);
}

/// The dearest step of the same calls read in several passes, each reading judged by
/// the least it can hold of the step's own instructions (LLP 1186 §3.3): that figure,
/// the dearest raw reading, and the readings past the bound raw of steps judged under
/// it, each printed with its pass, its allowance and the adjusted figure. A step judged
/// under the bound with no reading under it raw is unresolved, and fails here.
fn judged(call: &str, passes: &[Vec<(u64, u64)>]) -> (u64, u64, usize) {
    let (mut peak, mut raw, mut crossings) = (0, 0, 0);
    for step in 0..passes[0].len() {
        let readings: Vec<(u64, u64)> = passes.iter().map(|pass| pass[step]).collect();
        let own = readings.iter().map(|r| r.1).min().unwrap();
        let cost = readings
            .iter()
            .map(|&(n, s)| calibration::own_instructions(n, s, own));
        let cost = cost.max().unwrap();
        let dearest = readings.iter().map(|r| r.0).max().unwrap();
        (peak, raw) = (peak.max(cost), raw.max(dearest));
        if cost <= BOUND && dearest > BOUND {
            let call = format!("{call} step {step}");
            crossings += calibration::report(&call, &readings, BOUND, None);
            let resolved = calibration::crossings(&readings, BOUND).1;
            assert!(resolved, "{call} is unresolved: {readings:?}");
        }
    }
    (peak, raw, crossings)
}

/// One removal, of a box whose children stay as roots: the list's root, whose accepted
/// layout is the whole tree and whose 2,000 rows each become a root, or a box in the
/// middle of a tree over 10,000 boxes. Every call of the turn is one run: the unmount,
/// each poll of the flush that lays the new roots out, and each step of the commit.
fn removal(list: bool) -> Vec<(u64, u64)> {
    use exact_layout::SimpleTree;
    let (data, root, removed) = if list {
        let (data, root, _) = build(Tree::List);
        (data, root, root)
    } else {
        let mut data = SimpleTree::default();
        let root = data.insert(None, trees::block());
        let middle = data.insert(Some(root), trees::block());
        for _ in 0..10_000 {
            let child = BoxStyle {
                size: [LengthValue::Px(3.), LengthValue::Px(4.)],
                ..trees::block()
            };
            data.insert(Some(middle), child);
        }
        (data, root, middle)
    };
    let grow = template(
        style_ir::StylePropId::FLEX_GROW,
        StyleValue::Factor(1f32.to_bits()),
    );
    let id = |node: exact_layout::NodeKey| SlotId::initial(node.index);
    let mut driver = exact_core_layout::inspectable_driver();
    driver.begin();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let (parent, text) = (data.parent(node).map(id), data.text(node));
        let kind = if text.is_empty() {
            LayoutKind::Container
        } else {
            LayoutKind::Text
        };
        let base = if data.style(node).flex_grow == 1. {
            grow.clone()
        } else {
            Default::default()
        };
        let style = computed(data.style(node), base);
        let offer = parent
            .is_none()
            .then(|| Constraints::new(390 * 64, 844 * 64));
        driver
            .mount(id(node), parent, kind, &style, text, offer)
            .unwrap();
        stack.extend(data.children(node).iter().rev().copied());
    }
    let mut pass = Pass::default();
    flush(&mut driver, &mut pass, false);
    turn_end(&mut driver, &mut pass, false);
    driver.begin();
    let mut pass = Pass::default();
    while !pass.read(|| driver.unmount(id(removed))).unwrap() {}
    flush(&mut driver, &mut pass, false);
    turn_end(&mut driver, &mut pass, false);
    pass.samples
}

#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_box_with_many_children_is_unmounted_a_step_at_a_time() {
    assert!(!cfg!(debug_assertions));
    let mut failures = vec![];
    for (name, list) in [("list-root", true), ("mid-tree", false)] {
        let passes: Vec<_> = (0..4).map(|_| removal(list)).collect();
        let (peak, raw, crossings) = judged(&format!("unmount {name}"), &passes);
        println!(
            "END driver unmount {name} {peak} raw {raw}, {crossings} readings past the bound raw in {} calls",
            passes[0].len()
        );
        if peak > BOUND {
            failures.push(format!("driver {name} {peak}"));
        }
        let core_passes: Vec<_> = (0..4).map(|_| product::core_removal(list)).collect();
        let (core_peak, core_raw, core_crossings) =
            judged(&format!("core unmount {name}"), &core_passes);
        println!(
            "END core unmount {name} {core_peak} raw {core_raw}, {core_crossings} readings past the bound raw in {} polls",
            core_passes[0].len()
        );
        if core_peak > BOUND {
            failures.push(format!("core {name} {core_peak}"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
#[ignore = "release arm64 macOS allocator readings; run alone"]
fn a_displaced_queue_holds_what_its_driver_laid_out() {
    product::displaced_queue();
}
