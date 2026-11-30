//! Additional cut families for restatement and synced witnesses.
use super::*;

#[test]
#[ignore = "runs the full and reduced durability matrices"]
fn durable_view_rules_r4_r5_matrix() {
    let full = model_trace(3);
    let short = model_trace(1);
    for rule in [Rule::R1, Rule::R3].into_iter().chain(NEW_RULES) {
        let mut counts = Vec::new();
        for (i, (name, family)) in FAMILIES.into_iter().enumerate() {
            let cell = family(&full, rule, Search::Full);
            cell.print(rule, name);
            counts.push(cell.counts());
            if cell.sampled != 0 {
                let reduced = family(&short, rule, Search::Short);
                reduced.print(rule, &format!("{name} (short)"));
                assert_eq!(reduced.sampled, 0, "{rule:?} {name}");
                if matches!(rule, Rule::R1 | Rule::R3) {
                    let expected = match i {
                        0 => (0, 138, 2688, 0),
                        1 => (0, 0, 198, 0),
                        3 => (0, 46, 394, 0),
                        _ => unreachable!(),
                    };
                    assert_eq!(reduced.counts(), expected, "{rule:?} {name} short control");
                }
            }
        }
        if rule == Rule::R1 || rule == Rule::R3 {
            let two_cuts = usize::from(rule == Rule::R1) * 690;
            assert_eq!(
                counts,
                [
                    (0, 3018, 32376, 1176),
                    (0, 0, 4119, 111),
                    (two_cuts, two_cuts, 3905, 0),
                    (0, 374, 1973, 84),
                    (0, 0, 0, 0),
                ],
                "{rule:?} full control"
            );
        }
    }
}

const NEW_RULES: [Rule; 3] = [Rule::R4, Rule::R4Newer, Rule::R5];

const OPEN_STOPS: [Stop; 5] = [
    Stop::BeforeHead,
    Stop::BeforeSync,
    Stop::BeforeWitness,
    Stop::AfterWitness,
    Stop::Dropped,
];

fn first_close<'a>(trace: &'a Trace, rule: Rule, search: Search, stop: Stop) -> Run<'a> {
    let mut run = search.start(trace, rule);
    let (head, prefix) = trace.before_sync.split_last().unwrap();
    run.close(prefix, head, 2, stop);
    run
}

fn finish_close(run: &mut Run<'_>, rows: u8, stop: Stop) {
    let (_, closing) = run.trace.last_close.split_last().unwrap();
    let (head, prefix) = closing.split_last().unwrap();
    run.close(prefix, head, rows, stop);
}

/// Visit every image at the cut, and continue from each distinct byte image.
fn reboot_images(run: &Run<'_>, cell: &mut Cell, place: &str) -> BTreeSet<Image> {
    let mut next = BTreeSet::new();
    let before = run.medium.sampled();
    run.medium.images(&run.trace.base.root, |image| {
        cell.image(run, image.clone(), place);
        next.insert(image);
    });
    cell.sampled += run.medium.sampled() - before;
    next
}

fn lost_witness(run: &Run<'_>, image: &Image) -> bool {
    !run.on_image(image, run.latest()) && run.on_image(image, run.durable)
}

fn describe_open(run: &Run<'_>, label: &str) {
    let heads: Vec<_> = run
        .cache
        .iter()
        .enumerate()
        .filter_map(|(i, head)| {
            head.map(|h| (i, h.slot.generation, h.slot.synced, h.names, h.rows))
        })
        .collect();
    println!(
        "{:?} {label}, slots (index, generation, flagged, names, rows) {heads:?}, durable {:?}, evidence {:?}",
        run.rule, run.durable, run.evidence
    );
}

#[test]
#[ignore = "replays the two histories from the prior comparison"]
fn durable_view_rules_two_unwitnessed_replays() {
    let trace = model_trace(1);
    for rule in NEW_RULES {
        let first = first_close(&trace, rule, Search::Short, Stop::AfterWitness);
        let mut first_cut = Cell::default();
        let first_images = reboot_images(&first, &mut first_cut, "whole close 1, cut");
        first_cut.print(rule, "6 whole close 1, cut");
        assert_eq!(first_cut.sampled, 0);
        assert_eq!(
            first_images.iter().any(|image| lost_witness(&first, image)),
            rule.restates()
        );
        let first = if rule == Rule::R5 {
            // The requested prefix stops here. Continue from the nearest
            // reachable variant, before the witness sync returned.
            first_close(&trace, rule, Search::Short, Stop::BeforeWitnessSync)
        } else {
            first
        };
        let image = without_witness(&first);
        let mut opener = first.reboot(&image);
        describe_open(&opener, "6 first opener before work");
        opener.open(Stop::AfterWitness);
        describe_open(&opener, "6 first opener after work");

        for second_stop in [Stop::Dropped, Stop::AfterWitness] {
            let mut second = second_close(&trace, &first, &image, second_stop);
            let history = match (rule, second_stop) {
                (Rule::R5, Stop::Dropped) =>
                    "close 1 stops before witness sync, cut loses witness, close 2 head sync drops H2",
                (Rule::R5, _) =>
                    "closes 1 and 2 stop before witness sync, each cut loses its witness",
                (_, Stop::Dropped) =>
                    "close 1 returns, cut loses witness, close 2 head sync drops H2",
                _ => "closes 1 and 2 return, each cut loses its witness",
            };
            if second_stop == Stop::AfterWitness {
                let mut second_cut = Cell::default();
                let images = reboot_images(&second, &mut second_cut, history);
                second_cut.print(rule, "6 close 2 cut");
                assert_eq!(second_cut.sampled, 0);
                assert_eq!(
                    images.iter().any(|image| lost_witness(&second, image)),
                    rule.restates()
                );
                if rule == Rule::R5 {
                    let stopped = second_close(&trace, &first, &image, Stop::BeforeWitnessSync);
                    second = stopped.reboot(&without_witness(&stopped));
                } else {
                    second = second.reboot(&without_witness(&second));
                }
            }
            describe_open(&second, "6 second opener before work");
            second.open(Stop::AfterWitness);
            describe_open(&second, "6 second opener after work");
            let cell = reply_after_last_close(&mut second, false, history);
            cell.print(rule, "6 post-open strict reply");
            assert_eq!(cell.close.failures + cell.sampled, 0);
        }
    }
}

#[derive(Default)]
struct OpenFrontiers {
    stopped: BTreeSet<Vec<Stop>>,
    continued: BTreeSet<Vec<Stop>>,
}

fn open_attempts<'a>(
    start: &dyn Fn() -> Run<'a>,
    initial: &str,
    search: Search,
    stops: &mut Vec<Stop>,
    cell: &mut Cell,
    frontiers: &mut OpenFrontiers,
) {
    let mut run = start();
    let trace = run.trace;
    let mut effects = Vec::new();
    for &stop in stops.iter() {
        if run.open(stop) && stop != Stop::BeforeHead {
            effects.push(stop);
        }
    }
    let history = format!("{initial}, opens {stops:?}");
    // From the same starting image, a before-write stop and a no-work
    // open leave identical bytes and promises at the cut.
    if frontiers.stopped.insert(effects.clone()) {
        cell.cuts(&run, &history);
    }
    if stops.len() > 1 && run.open(Stop::AfterWitness) {
        effects.push(Stop::AfterWitness);
    }
    if stops.len() > 1 && frontiers.continued.insert(effects) {
        cell.cuts(&run, &format!("{history}, open returns"));
        if search == Search::Short {
            // Continue from the persistence choice in which the opener's
            // witness reached the medium before the reply starts.
            run.medium.step(&trace.sync);
        }
        for (i, op) in trace.replies[0].iter().enumerate() {
            let head_write = run.recorded_head(op).is_some();
            if search == Search::Short && head_write {
                cell.cuts(&run, &format!("{history}, strict before head"));
            }
            run.reply(op, 3, false);
            if search == Search::Full || head_write {
                cell.cuts(
                    &run,
                    &format!("{history}, strict after operation {}", i + 1),
                );
            }
        }

        let (_, closing) = trace.last_close.split_last().unwrap();
        let (head, prefix) = closing.split_last().unwrap();
        for (i, op) in prefix.iter().enumerate() {
            run.step(op);
            if search == Search::Full {
                cell.cuts(
                    &run,
                    &format!("{history}, close after prefix operation {}", i + 1),
                );
            }
        }
        if search == Search::Short {
            cell.cuts(&run, &format!("{history}, close before H"));
        }
        run.close(&[], head, 3, Stop::BeforeSync);
        cell.cuts(&run, &format!("{history}, close writes H"));
        run.sync();
        cell.cuts(&run, &format!("{history}, close sync returns"));
        run.witness(true);
        cell.cuts(&run, &format!("{history}, close returns"));
    }
    if stops.len() == 4 {
        return;
    }
    for stop in OPEN_STOPS {
        // One or two substantive retries exercise the same frontiers at a lower
        // pending-write bound. Other attempts still visit the before-write stop.
        if search == Search::Short && stop != Stop::BeforeHead {
            let repeated_write = stop == Stop::BeforeSync && stops[0] == Stop::BeforeSync;
            let already_retried = stops[1..].iter().any(|s| *s != Stop::BeforeHead);
            if repeated_write || already_retried {
                continue;
            }
        }
        stops.push(stop);
        open_attempts(start, initial, search, stops, cell, frontiers);
        stops.pop();
    }
}

fn interrupted_opens<'a>(trace: &'a Trace, rule: Rule, search: Search) -> Cell {
    let mut cell = Cell::memoize_reads();
    let mut visit = |start: &dyn Fn() -> Run<'a>, initial: &str| {
        let mut frontiers = OpenFrontiers::default();
        for stop in OPEN_STOPS {
            open_attempts(
                start,
                initial,
                search,
                &mut vec![stop],
                &mut cell,
                &mut frontiers,
            );
        }
    };
    for stop in [Stop::BeforeSync, Stop::BeforeWitness, Stop::Dropped] {
        visit(
            &|| first_close(trace, rule, search, stop),
            &format!("close {stop:?}"),
        );
    }
    let whole = first_close(trace, rule, search, Stop::AfterWitness);
    let image = without_witness(&whole);
    visit(
        &|| whole.reboot(&image),
        "close returns, cut keeps H and D and loses the witness",
    );
    cell
}

fn repeated_cuts(trace: &Trace, rule: Rule, search: Search) -> Cell {
    let mut cell = Cell::memoize_reads();
    let first = first_close(trace, rule, search, Stop::AfterWitness);
    let first_images = reboot_images(&first, &mut cell, "whole close 1, cut 1");
    let first_images: Vec<_> = first_images
        .iter()
        .filter(|image| lost_witness(&first, image))
        .collect();
    assert_eq!(!first_images.is_empty(), rule.restates());

    for image in first_images {
        for stop in OPEN_STOPS {
            let mut opener = first.reboot(image);
            opener.open(stop);
            let history = format!("close 1 returns, witness lost, open {stop:?}");
            let after_open = reboot_images(&opener, &mut cell, &format!("{history}, cut 2"));
            for image in after_open {
                let mut again = opener.reboot(&image);
                again.open(Stop::AfterWitness);
                for op in &trace.replies[0] {
                    again.reply(op, 3, false);
                }
                finish_close(&mut again, 3, Stop::AfterWitness);
                let after_close = reboot_images(
                    &again,
                    &mut cell,
                    &format!("{history}, open, close 2 returns, cut 3"),
                );
                for image in after_close
                    .iter()
                    .filter(|image| lost_witness(&again, image))
                {
                    for last in OPEN_STOPS {
                        let mut last_open = again.reboot(image);
                        last_open.open(last);
                        cell.cuts(
                            &last_open,
                            &format!("{history}, cut 2, open, close 2 returns, witness lost, open {last:?}, cut"),
                        );
                    }
                }
            }
        }
    }
    cell
}

fn after_failure(
    trace: &Trace,
    cell: &mut Cell,
    rule: Rule,
    search: Search,
    close_stop: Stop,
    open_drops: usize,
    second_close_stop: Option<Stop>,
) {
    for opens in 1..=3 {
        let mut run = first_close(trace, rule, search, close_stop);
        let (head, _) = trace.before_sync.split_last().unwrap();
        let history = format!(
            "close {close_stop:?}, {open_drops} open drops, retry close {second_close_stop:?}"
        );
        cell.cuts(&run, &history);
        for i in 1..=open_drops {
            assert!(run.open(Stop::Dropped));
            cell.cuts(&run, &format!("{history}, open sync {i} drops R"));
        }
        if let Some(stop) = second_close_stop {
            run.open(Stop::AfterWitness);
            run.close(&[], head, 2, stop);
            cell.cuts(&run, &format!("{history}, retry close {stop:?}"));
        }
        for i in 1..=opens {
            run.open(Stop::AfterWitness);
            cell.cuts(&run, &format!("{history}, successful open {i}"));
        }
        search.strict(&mut run, cell, &history);
    }
}

fn every_sync_drop(trace: &Trace, rule: Rule, search: Search) -> Cell {
    let mut cell = Cell::default();
    if rule.restates() {
        for initial in [Stop::BeforeSync, Stop::BeforeWitness, Stop::Dropped] {
            for open_drops in 1..=2 {
                after_failure(trace, &mut cell, rule, search, initial, open_drops, None);
            }
        }
        // A second close is a new attempt with the same already synced log.
        after_failure(
            trace,
            &mut cell,
            rule,
            search,
            Stop::Dropped,
            0,
            Some(Stop::Dropped),
        );
    } else {
        for first in [Stop::Dropped, Stop::WitnessDropped] {
            after_failure(trace, &mut cell, rule, search, first, 0, None);
            for second in [Stop::Dropped, Stop::WitnessDropped] {
                after_failure(trace, &mut cell, rule, search, first, 0, Some(second));
            }
        }
    }
    cell
}

fn measure_extension(rule: Rule, (name, family): Family, full_trace: &Trace, short_trace: &Trace) {
    let started = std::time::Instant::now();
    let full = family(full_trace, rule, Search::Full);
    full.print(rule, name);
    if full.sampled != 0 {
        let short = family(short_trace, rule, Search::Short);
        short.print(rule, &format!("{name} (short)"));
        assert_eq!(short.sampled, 0, "{rule:?} {name}");
    }
    println!("{rule:?} {name} took {:?}", started.elapsed());
}

#[test]
fn durable_view_rules_restatement_can_lose_a_returned_sync() {
    let trace = model_trace(1);
    for rule in [Rule::R4, Rule::R4Newer] {
        let mut run = first_close(&trace, rule, Search::Short, Stop::Dropped);
        assert!(run.open(Stop::BeforeWitness));
        let synced = run.latest();
        assert!(run.open(Stop::BeforeSync));
        assert_eq!(run.latest().slot, synced.slot);
        assert_eq!((run.close_floor, run.sync_floor), (1, 2));
        let mut cell = Cell::default();
        cell.cuts(
            &run,
            "H drops, restatement sync returns, retry tears its slot",
        );
        cell.print(rule, "7 smallest restatement counterexample");
        assert_eq!(cell.counts(), (0, 46, 62, 0));
    }
}

#[test]
#[ignore = "enumerates all interruption sequences and subsequent frontiers"]
fn durable_view_rules_r4_open_interruptions() {
    let trace = model_trace(1);
    for rule in [Rule::R4, Rule::R4Newer] {
        let short = interrupted_opens(&trace, rule, Search::Short);
        short.print(rule, "7 interrupted opens (short)");
        assert_eq!(short.sampled, 0);
    }
    for rule in [Rule::R4, Rule::R4Newer] {
        let started = std::time::Instant::now();
        let full = interrupted_opens(&trace, rule, Search::Full);
        full.print(rule, "7 interrupted opens");
        println!("{rule:?} 7 interrupted opens took {:?}", started.elapsed());
    }
}

#[test]
#[ignore = "branches over the distinct images of each cut"]
fn durable_view_rules_r4_r5_repeated_cuts() {
    let trace = model_trace(1);
    for rule in NEW_RULES {
        measure_extension(rule, ("8 repeated cuts", repeated_cuts), &trace, &trace);
    }
}

#[test]
#[ignore = "tries each modeled file-0 sync failure and its continuations"]
fn durable_view_rules_r4_r5_sync_failures() {
    let full = model_trace(3);
    let short = model_trace(1);
    for rule in NEW_RULES {
        measure_extension(
            rule,
            ("9 failure at each sync", every_sync_drop),
            &full,
            &short,
        );
    }
}

const EVIDENCE: [Evidence; 3] = [
    Evidence::NamedByLaterHead,
    Evidence::PredecessorGone,
    Evidence::ObservedSync,
];

#[derive(Default)]
struct EvidenceSearch {
    cuts: Cell,
    checked: [usize; 3],
    absent: [Law; 3],
    lost_witness: usize,
    lost_head_with_witness: usize,
    resolves_at_anchor: usize,
}

impl EvidenceSearch {
    fn probe(&mut self, run: &Run<'_>, history: &str) {
        let (proof, head) = run
            .evidence
            .expect("the rule chose a durable head or synced one");
        assert!(run.head(head).is_some());
        let index = EVIDENCE.iter().position(|p| *p == proof).unwrap();
        let witness = (0..run.cache.len())
            .filter(|&i| run.cache[i].is_some_and(|h| h.witness && h.names == head))
            .map(|i| run.at(i))
            .max_by_key(|p| p.generation);
        let before = run.medium.sampled();
        run.medium.images(&run.trace.base.root, |image| {
            self.checked[index] += 1;
            let head_absent = !run.on_image(&image, head);
            if witness.is_some_and(|w| !run.on_image(&image, w)) {
                self.lost_witness += 1;
                self.lost_head_with_witness += usize::from(head_absent);
            }
            if head_absent {
                let absent = &mut self.absent[index];
                absent.failures += 1;
                if absent
                    .smallest
                    .as_ref()
                    .is_none_or(|(steps, _)| run.steps < *steps)
                {
                    let slots = cache_generations(&image[run.slots_path()], run.trace.store);
                    absent.smallest = Some((
                        run.steps,
                        format!("{history}; {proof:?} for {head:?}; medium slots {slots:?}"),
                    ));
                }
            }
            self.cuts.image(run, image, history);
        });
        self.cuts.sampled += run.medium.sampled() - before;
    }

    fn print(&self, rule: Rule) {
        self.cuts.print(rule, "10 durable evidence");
        println!(
            "{rule:?} opens resolving a class that names F: {}",
            self.resolves_at_anchor
        );
        println!(
            "{rule:?} head missing when its cached witness is lost: {}/{}",
            self.lost_head_with_witness, self.lost_witness
        );
        for (i, proof) in EVIDENCE.into_iter().enumerate() {
            println!(
                "{rule:?} evidence {proof:?}: durable head missing from medium {}/{}",
                self.absent[i].failures, self.checked[i]
            );
            if let Some((steps, history)) = &self.absent[i].smallest {
                println!("  after {steps} operations: {history}");
            }
        }
    }
}

#[test]
#[ignore = "checks durability evidence across the modeled close and open frontiers"]
fn durable_view_rules_durable_evidence() {
    let trace = model_trace(1);
    for rule in NEW_RULES {
        let mut audit = EvidenceSearch::default();
        let mut stops = rule.close_stops().to_vec();
        stops.push(Stop::Dropped);
        if rule == Rule::R5 {
            stops.push(Stop::WitnessDropped);
        }
        for close in stops {
            let open_stops = if rule.restates() {
                OPEN_STOPS.as_slice()
            } else {
                &[Stop::AfterWitness]
            };
            for &stop in open_stops {
                let mut run = first_close(&trace, rule, Search::Short, close);
                run.open(stop);
                let history = format!("close {close:?}, open {stop:?}");
                audit.probe(&run, &history);
                if stop != Stop::AfterWitness {
                    run.open(Stop::AfterWitness);
                    audit.probe(&run, &format!("{history}, next open returns"));
                }
            }
            let run = first_close(&trace, rule, Search::Short, close);
            if matches!(
                close,
                Stop::BeforeWitness
                    | Stop::BeforeWitnessSync
                    | Stop::WitnessDropped
                    | Stop::AfterWitness
            ) {
                assert_eq!(run.evidence.unwrap().0, Evidence::ObservedSync);
                audit.probe(&run, &format!("close {close:?}, observed head sync"));
            }
            let mut first = Cell::default();
            for image in reboot_images(&run, &mut first, "close, cut before open") {
                let heads = cache_generations(&image[run.slots_path()], trace.store);
                for &stop in open_stops {
                    let mut opener = run.reboot(&image);
                    if rule.restates()
                        && !opener.class().is_empty()
                        && opener.head(opener.latest()).unwrap().names.slot == trace.anchor
                    {
                        audit.resolves_at_anchor += 1;
                    }
                    opener.open(stop);
                    audit.probe(
                        &opener,
                        &format!("close {close:?}, cut leaves slots {heads:?}, open {stop:?}"),
                    );
                }
            }
            assert_eq!(first.sampled, 0);
        }
        audit.print(rule);
        assert!(audit.checked.iter().all(|count| *count > 0));
        assert!(audit.lost_witness > 0);
        assert_eq!(audit.lost_head_with_witness, 0);
        assert_eq!(audit.cuts.sampled, 0);
        assert!(audit.absent.iter().all(|law| law.failures == 0));
    }
}

#[test]
fn durable_view_rules_evidence_probe_refuses_unbacked_promotion() {
    let trace = model_trace(1);
    let mut run = first_close(&trace, Rule::R4, Search::Short, Stop::Dropped);
    run.open(Stop::Dropped);
    let restatement = run.latest();
    // A returning retry barrier without a new write cannot carry this R.
    run.step(&trace.sync);
    run.select_durable(restatement, Evidence::ObservedSync);
    let mut audit = EvidenceSearch::default();
    audit.probe(
        &run,
        "close drops H, open drops R, retry syncs without a fresh R",
    );
    audit.print(Rule::R4);
    assert_eq!(audit.checked, [0, 0, 1]);
    assert_eq!(audit.absent[2].failures, 1);
    assert_eq!(audit.cuts.sampled, 0);
}

#[test]
#[should_panic(expected = "unequal R4 class")]
fn durable_view_rules_rejects_different_closes_in_an_unresolved_class() {
    let trace = model_trace(1);
    let mut run = first_close(&trace, Rule::R4, Search::Short, Stop::BeforeSync);
    let newest = run.latest();
    let h = run.head(newest).unwrap();
    let spare = run
        .cache
        .iter()
        .enumerate()
        .find_map(|(i, _)| {
            (i != newest.slot && i != run.durable.slot && i != trace.anchor).then_some(i)
        })
        .unwrap();
    let mut other = h.slot;
    other.ends[0] += 1;
    // Seed a second close that wrote through the guard against unresolved classes.
    run.put(other, h.rows + 1, spare, HeadWrite::Flagged);
    run.open(Stop::AfterWitness);
}

#[test]
fn durable_view_rules_failed_sync_stops_the_open_or_close() {
    let trace = model_trace(1);
    for rule in [Rule::R4, Rule::R4Newer] {
        let mut run = first_close(&trace, rule, Search::Short, Stop::BeforeSync);
        let old = run.durable;
        let before = (run.writes, run.barriers);
        assert!(run.open(Stop::Dropped));
        assert_eq!((run.writes, run.barriers), (before.0 + 1, before.1));
        assert_eq!(run.durable, old);
        assert_eq!(run.class().len(), 2);
        assert_eq!(run.close_floor, 1);
    }
    let stopped = first_close(&trace, Rule::R5, Search::Short, Stop::WitnessDropped);
    let whole = first_close(&trace, Rule::R5, Search::Short, Stop::AfterWitness);
    assert_eq!(stopped.writes, whole.writes);
    assert_eq!(stopped.barriers + 1, whole.barriers);
    assert_eq!((stopped.close_floor, stopped.sync_floor), (1, 2));
    assert_eq!((whole.close_floor, whole.sync_floor), (2, 2));
}
