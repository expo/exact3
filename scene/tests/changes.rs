//! A change equals a fresh walk. After every turn a consumer applies the change published to
//! what it held, and the result must be the fresh walk byte for byte. Each seed mutates one
//! behaviour of the published change and must be refused here.
use exact_core_engine::{Capability, CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_scene::*;
use exact_scene::{Kind, Node};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seed {
    Unseeded,
    /// A node that moved is left out of the change.
    OmitsMovedNode,
    /// The change names a base other than the revision it was made against.
    WrongBase,
    /// A node is published with an older generation than the one the consumer holds.
    StaleGeneration,
    /// The same, in a whole snapshot that replaces what the consumer holds.
    StaleGenerationWhole,
    /// A row keeps its old frame, and so its old hit region, when its box moved or grew.
    StaleHitRegion,
    /// The entry a push added is missing.
    MissingEntry,
    /// The pushed entry is published unrealised, so the list it covers stays on top.
    CoveredEntryOnTop,
}

/// A producer and a consumer, and what the run published.
pub struct Check {
    pub producer: Producer,
    consumer: Snapshot,
    seed: Seed,
    /// Changes, records and bytes they published, and nodes their walks visited.
    pub published: (usize, usize, usize, usize),
    pub refused: Option<String>,
    /// What the consumer held after each revision.
    pub applied: Vec<Tables>,
}

/// Records in a revision: rows of every table, and removals.
pub fn records(r: &Revision) -> usize {
    struct Count<'a>(&'a Revision, usize);
    impl Visit for Count<'_> {
        fn side<R: Side>(&mut self) {
            self.1 += R::rows(self.0).len();
        }
    }
    let mut count = Count(r, r.nodes.len() + r.removals.len());
    each_side(&mut count);
    count.1
}

impl Check {
    pub fn new(seed: Seed) -> Self {
        let (consumer, published, refused, applied) =
            (Snapshot::default(), (0, 0, 0, 0), None, vec![]);
        let producer = Producer::new(1, 1).unwrap();
        Self { producer, consumer, seed, published, refused, applied }
    }

    /// Publish this fresh walk from the check's own producer, apply it and acknowledge it.
    pub fn turn(&mut self, fresh: Tables) {
        let published = self.producer.next(fresh.clone()).expect("the producer publishes");
        if let Some(change) = published.filter(|_| self.refused.is_none()) {
            let revision = change.header.revision;
            self.receive(change, fresh);
            let ack = Acknowledgement { session: 1, generation: 1, revision };
            self.producer.acknowledge(&ack).expect("published");
        }
    }

    /// Apply a published revision and compare it with the fresh walk; a refusal is kept.
    pub fn receive(&mut self, mut change: Revision, fresh: Tables) {
        if self.refused.is_some() {
            return;
        }
        if let Err(refusal) = self.apply(&mut change, &fresh) {
            self.refused = Some(refusal);
        }
    }

    fn apply(&mut self, change: &mut Revision, fresh: &Tables) -> Result<(), String> {
        if change.header.whole == 0 {
            mutate(self.seed, &self.consumer, change);
            let p = &mut self.published;
            *p = (p.0 + 1, p.1 + records(change), p.2 + change.size(), p.3 + fresh.items.len());
        }
        self.consumer.apply(change)?;
        self.applied.push(self.consumer.tables());
        match self.consumer.tables() == *fresh {
            true => Ok(()),
            false => {
                Err(format!("revision {} applied is not the fresh walk", change.header.revision))
            }
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.consumer
    }
}

/// The first node record the predicate picks among those the consumer holds.
fn held<'a>(
    held: &'a Snapshot,
    change: &Revision,
    pick: impl Fn(&Item, &Node) -> bool,
) -> Option<(usize, &'a Item)> {
    change.nodes.iter().enumerate().find_map(|(i, n)| {
        let item = held.item(n.node)?;
        pick(item, n).then_some((i, item))
    })
}

fn mutate(seed: Seed, consumer: &Snapshot, change: &mut Revision) {
    let gone = |n: &Node| change.removals.iter().any(|r| r.table == 0 && r.key as u32 == n.node);
    let frame = |n: &Node| (n.x, n.y, n.width, n.height);
    match seed {
        Seed::Unseeded | Seed::StaleGenerationWhole => {}
        Seed::OmitsMovedNode => {
            if let Some((at, _)) =
                held(consumer, change, |i, n| frame(&i.node) != frame(n) && !gone(n))
            {
                change.nodes.remove(at);
            }
        }
        Seed::WrongBase => change.header.base = change.header.base.saturating_sub(1),
        Seed::StaleGeneration => stale(consumer, change),
        Seed::StaleHitRegion => {
            if let Some((at, item)) =
                held(consumer, change, |i, n| frame(&i.node) != frame(n) && !gone(n))
            {
                let n = &mut change.nodes[at];
                (n.x, n.y, n.width, n.height) = frame(&item.node);
            }
        }
        Seed::MissingEntry => {
            let held = |e: &Entry| consumer.entries().iter().any(|(h, _)| h.visit == e.visit);
            change.entries.retain(held);
        }
        Seed::CoveredEntryOnTop => {
            for e in change.entries.iter_mut().filter(|e| e.order > 0) {
                (e.node, e.outlet) = (0, 0);
            }
        }
    }
}

/// A held node's record published one generation back.
pub fn stale(consumer: &Snapshot, change: &mut Revision) {
    let replaced =
        |n: &Node| change.removals.iter().any(|r| r.table == 0 && r.key as u32 == n.node);
    let pick = |i: &Item, n: &Node| i.node.generation == n.generation && !replaced(n);
    if let Some((at, item)) = held(consumer, change, pick) {
        change.nodes[at].generation = item.node.generation - 1;
    }
}

struct Mono;
impl exact_scene::text::StyledPlatform for Mono {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        use exact_kernel::{
            AxisOffer, FromStyleRows as _, TextMeasureRequest, TextMeasurer, TextRun, TextStyle,
        };
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => AxisOffer::Definite(w),
            exact_scene::text::AxisOffer::MinContent => AxisOffer::MinContent,
            exact_scene::text::AxisOffer::MaxContent => AxisOffer::MaxContent,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        let runs = [TextRun::new(
            &text,
            TextStyle { font_size: size, ..TextStyle::from_style(&Default::default()) },
        )];
        let m = exact_kernel::MonospaceMeasurer::default().measure(&TextMeasureRequest {
            runs: &runs,
            paragraph: exact_kernel::text::Paragraph::from_style(&Default::default()),
            width,
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        Metrics::new(m.width, m.height, m.first_baseline.unwrap_or(0.))
    }
}

/// The core engine, with each revision it publishes applied and checked.
struct Walked {
    engine: CoreEngine,
    check: Check,
    reference: Snapshot,
    seeded_producer: bool,
    last: Option<Revision>,
}

impl Walked {
    fn walk(&mut self) {
        let Some(published) = self.engine.take_revision().expect("the engine publishes") else {
            return;
        };
        if !self.seeded_producer {
            self.check.producer =
                Producer::new(published.header.session, published.header.generation).unwrap();
            self.seeded_producer = true;
        }
        self.reference.apply(&published).expect("reference applies published revision");
        let fresh = self.reference.tables();
        let expected = self.check.producer.next(fresh.clone()).expect("the reference publishes");
        assert_eq!(
            serde_json::to_vec(&Some(&published)).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        if let Some(r) = &expected {
            self.check
                .producer
                .acknowledge(&Acknowledgement::new(
                    r.header.session,
                    r.header.revision,
                    r.header.generation,
                ))
                .unwrap();
        }
        if self.check.seed == Seed::StaleGenerationWhole && published.header.whole == 0 {
            // As if the consumer refused: the producer answers with a whole snapshot.
            let mut whole = Producer::new(published.header.session, published.header.generation)
                .unwrap()
                .next(fresh.clone())
                .unwrap()
                .unwrap();
            whole.header.revision = self.check.consumer.header.revision + 1;
            stale(&self.check.consumer, &mut whole);
            self.check.receive(whole, fresh);
        } else {
            self.check.receive(published.clone(), fresh);
        }
        // This consumer presents every turn, so it acknowledges what it applied.
        let h = published.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(self.engine.acknowledge(shown), Verdict::Accepted);
        self.last = Some(published);
    }
}

impl Engine for Walked {
    type Capability = Capability;
    fn info(c: &Capability) -> CapabilityInfo {
        c.info()
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.engine.post(event)
    }
    fn run(&mut self) -> Verdict {
        let verdict = self.engine.run();
        self.walk();
        verdict
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        let answer = self.engine.sync(question);
        self.walk();
        answer
    }
    fn deliver(&mut self, c: &Capability, reply: Reply) -> Verdict {
        let verdict = self.engine.deliver(c, reply);
        self.walk();
        verdict
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        let verdict = self.engine.resize(viewport);
        self.walk();
        verdict
    }
    /// Already acknowledged when it was applied.
    fn acknowledge(&mut self, _: Acknowledgement) -> Verdict {
        Verdict::Accepted
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.engine.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }
    /// What the turns since the last take published, as the slice asks for it.
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.walk();
        // The slice's own presenter did not see the turns between its takes, so it is
        // handed what this consumer holds, whole.
        Ok(self.last.take().map(|change| {
            let (h, held) = (change.header, self.check.consumer.tables().clone());
            let mut whole =
                Producer::new(h.session, h.generation).unwrap().next(held).unwrap().unwrap();
            whole.header.revision = h.revision;
            whole
        }))
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let opened = self.engine.open(url);
        self.walk();
        opened
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
}

/// A copy of the notes app for this test thread: the slice edits its design in place.
fn app() -> std::path::PathBuf {
    let thread = std::thread::current().name().unwrap_or("slice").replace("::", "-");
    let app =
        std::env::temp_dir().join(format!("exact-scene-notes-{}-{thread}", std::process::id()));
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    std::fs::create_dir_all(app.join("data")).unwrap();
    for name in ["app.contract", "app.forma", "slice.toml"] {
        std::fs::copy(source.join(name), app.join(name)).unwrap();
    }
    // The steps from here on are about a presenter that withholds its acknowledgement
    // or aims input; this consumer presents every turn, and the interim's own tests run them.
    let slice = std::fs::read_to_string(app.join("slice.toml")).unwrap();
    let host = slice.find("[[step]]\nname = \"present the detail before host input\"");
    let kept = &slice[..host.expect("the slice's presenter steps begin where they did")];
    std::fs::write(app.join("slice.toml"), kept).unwrap();
    for file in std::fs::read_dir(source.join("data")).unwrap().map(Result::unwrap) {
        std::fs::copy(file.path(), app.join("data").join(file.file_name())).unwrap();
    }
    app
}

/// The notes slice through the core engine, checked after every turn.
pub fn notes(seed: Seed) -> Check {
    let app = app();
    let plan = contract::compile_path(&app.join("app.contract")).expect("the notes app compiles");
    let engine = CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: Viewport { width: 390., height: 844., font: 17. },
            platform: Box::new(Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .expect("core engine boots");
    let mut walked = Walked {
        engine,
        check: Check::new(seed),
        reference: Snapshot::default(),
        seeded_producer: false,
        last: None,
    };
    let report = exact_engine_slice::run_delivered(&mut walked, &app).expect("slice.toml reads");
    std::fs::remove_dir_all(&app).unwrap();
    let failures = report.failures();
    assert!(failures.is_empty(), "{failures:#?}");
    walked.check
}

#[path = "changes/clip.rs"]
mod clip;

#[path = "changes/laid_out.rs"]
mod laid_out;

#[path = "changes/order.rs"]
mod order;

#[test]
fn changes_equal_a_fresh_walk() {
    for check in [notes(Seed::Unseeded), laid_out::run(Seed::Unseeded)] {
        assert_eq!(check.refused, None);
        let (changes, records, bytes, walked) = check.published;
        println!("{changes} changes: {records} records and {bytes} bytes published, {walked} nodes walked");
        assert!(changes > 0 && records < walked);
    }
}

#[test]
fn the_notes_slice_publishes_entries_names_and_roles() {
    let held = snapshots(&notes(Seed::Unseeded));
    let named = |s: &Snapshot, name: &str| {
        s.reading_order().into_iter().find(|&n| s.name(n).as_deref() == Some(name))
    };
    let list = held.iter().find(|s| named(s, "Groceries").is_some()).expect("the list was applied");
    let row = named(list, "Groceries").expect("the first row is named by its title");
    let node = list.item(row).unwrap().node;
    assert_eq!((Kind::of(node.kind), list.role(row)), (Some(Kind::Pressable), Some(Role::Button)));
    assert!(node.flags & flag::PRESSABLE != 0 && node.height > 0.);
    let entries = list.entries();
    assert_eq!(entries.len(), 1, "the list alone");
    // Notes declares its routes in the order notes, note: each entry names its own.
    assert_eq!((entries[0].0.node != 0, entries[0].1.as_str(), entries[0].0.route), (true, "/", 1));
    let detail = held.iter().find(|s| named(s, "Title").is_some()).expect("the detail was applied");
    let field = named(detail, "Title").unwrap();
    assert_eq!(
        (detail.role(field), detail.tier(field, Host::Uikit)),
        (Some(Role::Textbox), Some(Tier::View))
    );
    let entries: Vec<_> = detail
        .entries()
        .into_iter()
        .map(|(e, url)| (e.outlet, e.order, url.clone(), e.presentation, e.route))
        .collect();
    assert_eq!(entries.len(), 2, "the list and its pushed detail");
    assert!(entries[0].0 == entries[1].0 && entries[1].1 == 1);
    assert!(entries[1].2.starts_with("/notes/") && entries[1].3 == Presentation::Push as u32);
    assert_eq!((entries[0].4, entries[1].4), (1, 2), "each entry names its route");
}

fn refused(check: Check, by: &str) {
    let refusal = check.refused.expect("the seed is refused");
    println!("refused: {refusal}");
    assert!(refusal.contains(by), "{refusal}");
}

#[test]
fn seeded_a_change_that_omits_a_moved_node() {
    refused(laid_out::run(Seed::OmitsMovedNode), "is not the fresh walk");
}

#[test]
fn seeded_a_revision_that_names_the_wrong_base() {
    refused(notes(Seed::WrongBase), "does not follow");
}

#[test]
fn seeded_a_node_published_with_a_stale_generation() {
    refused(notes(Seed::StaleGeneration), "is stale against the held");
    refused(notes(Seed::StaleGenerationWhole), "is stale against the held");
}

#[test]
fn seeded_a_rows_hit_region_left_at_its_old_frame() {
    refused(laid_out::run(Seed::StaleHitRegion), "is not the fresh walk");
}

#[test]
fn seeded_a_navigation_entry_missing_after_a_push() {
    refused(notes(Seed::MissingEntry), "is not the fresh walk");
}

#[test]
fn seeded_a_covered_entry_left_on_top() {
    refused(notes(Seed::CoveredEntryOnTop), "is not the fresh walk");
}

/// The node's frame in the screen's space, with no scroll offset.
fn absolute(s: &Snapshot, node: u32) -> (f32, f32, f32, f32) {
    let n = s.item(node).unwrap().node;
    let (mut x, mut y, mut at) = (n.x, n.y, node);
    while let Some(p) = s.parent(at) {
        let p_node = s.item(p).unwrap().node;
        (x, y, at) = (x + p_node.x, y + p_node.y, p);
    }
    (x, y, n.width, n.height)
}

/// Each revision the consumer held, as a snapshot.
fn snapshots(check: &Check) -> Vec<Snapshot> {
    let snapshot = |t: &Tables| {
        let mut s = Snapshot::default();
        s.apply(&Producer::new(1, 1).unwrap().next(t.clone()).unwrap().unwrap()).unwrap();
        s
    };
    check.applied.iter().map(snapshot).collect()
}

/// Whether every list row is covered in `detail`: at a point outside the detail's own
/// inputs it takes input on the list and not in the detail, where it is shown, inert, unread
/// and refused as a target. The number of rows tried.
fn covered(list: &Snapshot, detail: &Snapshot) -> Result<usize, String> {
    let still = |_| (0., 0.);
    let takes =
        |n: u32| detail.item(n).unwrap().node.flags & (flag::PRESSABLE | flag::EDITABLE) != 0;
    let ids = detail.tables().items.into_iter().map(|i| i.node.node);
    let own: Vec<_> = ids.filter(|&n| list.item(n).is_none() && takes(n)).collect();
    assert_eq!(own.len(), 2, "the detail's field and button");
    let taken: Vec<_> = own.iter().map(|&n| absolute(detail, n)).collect();
    let outside = |(x, y): (f32, f32)| {
        taken.iter().all(|f| !(x >= f.0 && x < f.0 + f.2 && y >= f.1 && y < f.1 + f.3))
    };
    let (read, mut tried) = (detail.reading_order(), 0);
    for row in list.reading_order().into_iter().filter(|&n| list.role(n) == Some(Role::Button)) {
        let f = absolute(list, row);
        let ys = (0..f.3 as u32).map(|dy| (f.0 + 1., f.1 + dy as f32 + 0.5));
        let Some((x, y)) = ys.into_iter().find(|&p| outside(p)) else {
            continue;
        };
        tried += 1;
        assert_eq!(list.hit(x, y, &still), Some(row), "the row takes input while it is on top");
        let generation = detail.item(row).ok_or("the covered row is still shown")?.node.generation;
        let target = Target::new(detail.header.revision, row, generation);
        let refused = detail.resolve(&target).is_err_and(|e| e.contains("covered"));
        if !detail.inert(row) || read.contains(&row) || !refused {
            return Err(format!("row {row} under the detail is not inert"));
        }
        if let Some(hit) = detail.hit(x, y, &still) {
            return Err(format!("the covered list takes input at ({x}, {y}): node {hit}"));
        }
    }
    assert!(tried > 0, "some row lies outside the detail's field and button");
    assert!(read.iter().all(|&n| !detail.inert(n)) && read.len() < detail.tables().items.len());
    Ok(tried)
}

/// The index of the first revision applied with the detail pushed.
fn pushed(check: &Check) -> usize {
    let realised = |t: &Tables| t.sides.entries.values().filter(|(e, _)| e.node != 0).count();
    check.applied.iter().position(|t| realised(t) == 2).expect("the detail was pushed")
}

#[test]
fn only_the_top_entry_takes_input() {
    let check = notes(Seed::Unseeded);
    let (at, held) = (pushed(&check), snapshots(&check));
    assert_eq!(covered(&held[at - 1], &held[at]).map(|n| n > 0), Ok(true));
}

/// The detail pushed with its content not realised yet: its entry still covers the list.
/// Seeded, the pushed entry is left out of the stack, as a rule that skipped unrealised
/// entries would see it.
fn under_an_unrealised_push(seeded: bool) -> Result<usize, String> {
    let check = notes(Seed::Unseeded);
    let at = pushed(&check);
    let mut detail = check.applied[at].clone();
    let entries = &mut detail.sides.entries;
    let visit = *entries.iter().find(|(_, (e, _))| e.order == 1).expect("the pushed entry").0;
    match seeded {
        true => _ = entries.remove(&visit),
        false => entries.get_mut(&visit).map(|(e, _)| e.node = 0).unwrap(),
    }
    let mut held = snapshots(&check);
    let mut unrealised = Snapshot::default();
    unrealised.apply(&Producer::new(1, 1)?.next(detail)?.ok_or("whole")?)?;
    covered(&held.swap_remove(at - 1), &unrealised)
}

#[test]
fn a_top_entry_not_yet_realised_covers_the_screen_beneath() {
    assert_eq!(under_an_unrealised_push(false).map(|n| n > 0), Ok(true));
}

#[test]
fn seeded_a_top_entry_not_yet_realised_left_out_of_its_stack() {
    let refusal = under_an_unrealised_push(true).unwrap_err();
    assert!(refusal.contains("is not inert"), "{refusal}");
}

#[cfg(exact_apple_canvas)]
#[test]
fn drawing_only_advance_keeps_the_scene_and_refuses_invalid_headers() {
    let walk = notes(Seed::Unseeded);
    let tables = walk.applied.first().unwrap();
    let mut producer = Producer::new(7, 1).unwrap();
    let whole = producer.next(tables.clone()).unwrap().unwrap();
    let mut held = Snapshot::default();
    held.apply(&whole).unwrap();
    let before = held.header;
    let change = Revision {
        header: Header {
            revision: before.revision + 1,
            base: before.revision,
            tables: 0,
            whole: 0,
            ..before
        },
        children: tables.roots.clone(),
        ..Revision::default()
    };
    for mutation in [0, 1, 2, 3, 4, 5, 6, 7] {
        let mut invalid = change.clone();
        match mutation {
            0 => invalid.header.session += 1,
            1 => invalid.header.generation += 1,
            2 => invalid.header.base += 1,
            3 => invalid.header.schema += 1,
            4 => invalid.header.revision = before.revision,
            5 => invalid.header.whole = 1,
            6 => invalid.header.roots += 1,
            7 => invalid.utf8.push(b'x'),
            _ => unreachable!(),
        }
        assert!(held.advance_drawing(&invalid).is_err(), "mutation {mutation}");
        assert_eq!(held.header, before);
        assert_eq!(&held.tables(), tables);
    }
    let mut general = held.clone();
    general.apply(&change).unwrap();
    held.advance_drawing(&change).unwrap();
    assert_eq!(held.header, general.header);
    assert_eq!(held.tables(), general.tables());
    assert_eq!(&held.tables(), tables);
}
