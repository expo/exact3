//! Cores with one defect each. A defect is seeded at the engine boundary, in a double that
//! forwards every call to the core it wraps and changes one answer, so the core itself
//! carries no seed.
use super::*;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Defect {
    /// A change names the revision before the one its host holds.
    StaleBase,
    /// One released request never reaches the carrier.
    DroppedEffect,
    /// Two requests released together leave in the other order.
    ReorderedRequests,
    /// A refused revision is settled as if it had been presented.
    SkippedRollback,
    /// The first revision shows one text wrong; what is sent in its place when the host
    /// refuses it shows the text right.
    WrongFirstText,
    /// A refused navigation names the root as the location it refused.
    RefusalDetail,
    /// A test identifier that nothing answers to is refused where it should be missed.
    RefusedFind,
    /// In every whole scene two measured texts under the first root are one unit shorter,
    /// and the root two.
    ShortColumn,
    /// In every whole scene after the first each measured text under the first root is
    /// one unit shorter, and the root as many.
    ShortRows,
    /// An input aimed at a node as a revision showed it is run as a bare input: nothing
    /// asks whether the node still stands as it was shown.
    BareShown,
    /// The first revision names a schema no host reads; what is sent in its place when
    /// the host refuses it is sound.
    UnreadFirst,
    /// In every whole scene the last child of the first root stands two units higher,
    /// and every text as it was.
    RaisedLast,
    /// In every whole scene the first root is as tall as the whole point nearest its
    /// height, and every text as it was: one step of binary32 where a column of ten
    /// 19.2-point texts sums to just under 192 points.
    WholeColumn,
    /// One revision breaks a law of a handle, as `scene::Break` says.
    Handle(scene::Break),
    /// Two siblings are mounted in the other order: the first revision that makes two
    /// fields under one parent lists them exchanged, each standing where the other stood.
    Exchanged,
    /// The engine states the place of no node from its second revision on: each node it
    /// placed and keeps is then one it stops placing.
    Forgets,
    /// The engine states no place for the nodes of these two sites.
    Unplaced([u32; 2]),
    /// The engine states a row that repeats a key at the place of the row it repeats.
    Unnumbered,
    /// The engine states one live node at two places: the node in the row of the first
    /// key at the place of its site's node in the row of the second as well, the claim
    /// that conflicts stated before the node's own place or, where the flag is set, after
    /// it.
    Twice([&'static str; 2], bool),
    /// The engine states a place for each node it would place nowhere: this site, in a
    /// row named by the node's own number, which is the place of no other node. On a
    /// windowed list's site each holder of a row, and each gap, is then stated as a node
    /// of the list's rows.
    Holders(u32),
    /// The engine states three places one node down a windowed list of one row: the list
    /// at the place of the row's view, the row's holder at the list's place, and the view
    /// at none. The sites are the list's and the view's.
    Shifted([u32; 2]),
    /// Asked for the nodes of these two test identifiers while it has published neither,
    /// the engine answers one node for both: the first identifier's. Where the flag is
    /// set it answers each with the other's node instead.
    Unseen([&'static str; 2], bool),
    /// A node the engine keeps is published as made again: the first change that carries
    /// a kept node's record states it at the next generation beside the removal of the
    /// node held, as a change may, and the node stands at that generation from then on.
    Remade,
    /// A scroll is answered or recorded otherwise than the engine does.
    Scrolled(Scrolled),
    /// In the first revision that shows a node of more than 32 children, a node on its way
    /// moves.
    Moved(Moved),
}

/// What a seeded engine says of a scroll.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Scrolled {
    /// One it takes is answered as dropped.
    Refused,
    /// One it drops is answered as taken.
    Taken,
    /// One it takes settles a unit past its end.
    Past,
    /// One it takes settles at another layout's end.
    Later(f64),
    /// One it takes is recorded at another node.
    Another,
    /// One it takes is recorded as another motion.
    Unasked,
    /// One it drops is recorded at a position.
    Placed,
    /// The URL after it is another.
    Elsewhere,
}

/// A node moved or resized, and by how much.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moved {
    /// The nth child of the node of most children, or that node's nth earlier sibling.
    pub row: bool,
    pub nth: usize,
    pub field: char,
    pub by: By,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Units(i32),
    /// The next value binary32 holds.
    Step,
}

impl Moved {
    /// Move the node, where the revision holds it.
    fn act(self, revision: &mut Revision) -> bool {
        let of = |node: &exact_scene::Node| {
            let from = node.children_offset as usize;
            revision.children[from..from + node.children_count as usize].to_vec()
        };
        let most = (revision.nodes.iter()).max_by_key(|node| node.children_count);
        let Some(list) = most.filter(|node| node.children_count > 32) else {
            return false;
        };
        let holds = |node: &&exact_scene::Node| of(node).contains(&list.node);
        let siblings = match self.row {
            true => of(list),
            false => revision
                .nodes
                .iter()
                .find(holds)
                .map(of)
                .unwrap_or_default(),
        };
        let Some(&moved) = siblings.get(self.nth) else {
            return false;
        };
        let row = revision.nodes.iter_mut().find(|node| node.node == moved);
        let Some(row) = row else { return false };
        let value = match self.field {
            'x' => &mut row.x,
            'y' => &mut row.y,
            _ => &mut row.height,
        };
        *value = match self.by {
            By::Units(units) => *value + units as f32 * UNIT,
            By::Step => f32::from_bits(value.to_bits() + 1),
        };
        true
    }
}

/// The solvers' unit, which the texts of a seeded scene are shortened by.
const UNIT: f32 = 1. / 64.;

/// Shorten by one unit each as many as `limit` of the measured nodes nearest the node at
/// `at` under it, in order, and move what a column stacks on them: each later sibling up
/// and each ancestor shorter by the units before and under it. The units taken off.
fn shorten(
    revision: &mut Revision,
    rows: &BTreeMap<u32, usize>,
    at: usize,
    root: bool,
    limit: &mut usize,
) -> f32 {
    let node = revision.nodes[at];
    if !root && node.kind != 0 {
        let shorter = if *limit == 0 { 0. } else { UNIT };
        *limit = limit.saturating_sub(1);
        revision.nodes[at].height -= shorter;
        return shorter;
    }
    let from = node.children_offset as usize;
    let children: Vec<_> = (revision.children[from..from + node.children_count as usize].iter())
        .filter_map(|child| rows.get(child).copied())
        .collect();
    let mut shorter = 0.;
    for child in children {
        revision.nodes[child].y -= shorter;
        shorter += shorten(revision, rows, child, false, limit);
    }
    revision.nodes[at].height -= shorter;
    shorter
}

pub(crate) struct Seeded<E: Engine> {
    engine: E,
    defect: Defect,
    /// The defect has acted in this engine; it acts once in each.
    done: bool,
    /// How many times the defect acted, in every engine that shares the count.
    fired: Rc<Cell<usize>>,
    /// The revisions this engine gave its host, in order.
    taken: Vec<u64>,
    /// The two tickets whose order the defect exchanged.
    exchanged: Option<(Ticket, Ticket)>,
    /// The handles this engine has published, which a broken law is made against.
    laws: scene::Laws,
    /// The node published as made again, and the generation its host holds it at.
    remade: Option<(u32, u32)>,
    /// Every node a revision this engine gave its host has carried.
    shown: BTreeSet<u32>,
    /// A scroll was posted, and was the last event posted.
    scrolled: [bool; 2],
}

impl<E: Engine> Seeded<E> {
    pub(crate) fn new(engine: E, defect: Defect, fired: Rc<Cell<usize>>) -> Self {
        Self {
            engine,
            defect,
            done: false,
            fired,
            taken: Vec::new(),
            exchanged: None,
            laws: scene::Laws::default(),
            remade: None,
            shown: BTreeSet::new(),
            scrolled: [false; 2],
        }
    }

    fn armed(&self, defect: Defect) -> bool {
        self.defect == defect && !self.done
    }

    fn fire(&mut self) {
        self.done = true;
        self.fired.set(self.fired.get() + 1);
    }
}

/// A seeded engine states its nodes' places as the engine it wraps does, but for the
/// places a defect of the reader leaves out.
impl<E: Engine + Placed> Placed for Seeded<E> {
    fn visits(&self) -> Option<scrolled::Visits> {
        self.engine.visits()
    }
    fn places(&self, nodes: &[u32]) -> Vec<(u32, scene::Place)> {
        let mut stated = self.engine.places(nodes);
        let all = stated.len();
        match self.defect {
            Defect::Forgets if self.taken.len() > 1 => stated.clear(),
            Defect::Unplaced(sites) => stated.retain(|(_, place)| !sites.contains(&place.site)),
            _ => {}
        }
        let mut acted = stated.len() < all;
        if let Defect::Twice([own, other], after) = self.defect {
            let in_row = |row: &str| {
                let last = |place: &scene::Place| place.keys.last().is_some_and(|key| key == row);
                stated.iter().position(|(_, place)| last(place))
            };
            if let (Some(node), Some(at)) = (in_row(own), in_row(other)) {
                assert_eq!(
                    stated[node].1.site, stated[at].1.site,
                    "two rows of one site"
                );
                let claim = (stated[node].0, stated[at].1.clone());
                stated.insert(node + usize::from(after), claim);
                acted = true;
            }
        }
        if let Defect::Holders(site) = self.defect {
            let placed: BTreeSet<u32> = stated.iter().map(|(node, _)| *node).collect();
            for node in nodes.iter().filter(|node| !placed.contains(node)) {
                let keys = vec![format!("n:{node}")];
                stated.push((*node, scene::Place { site, keys }));
                acted = true;
            }
        }
        if let Defect::Shifted([list, view]) = self.defect {
            let at = |site: u32| stated.iter().position(|(_, place)| place.site == site);
            let placed: BTreeSet<u32> = stated.iter().map(|(node, _)| *node).collect();
            let mut unplaced = nodes.iter().filter(|node| !placed.contains(node));
            let holder = unplaced.next().filter(|_| unplaced.next().is_none());
            if let (Some(list), Some(view), Some(&holder)) = (at(list), at(view), holder) {
                let row = stated[view].1.clone();
                let stood = std::mem::replace(&mut stated[list].1, row);
                stated[view] = (holder, stood);
                acted = true;
            }
        }
        let rows = stated.iter_mut().flat_map(|(_, place)| &mut place.keys);
        for row in rows.filter(|row| self.defect == Defect::Unnumbered && scene::repeats(row)) {
            *row = row.split_once(':').expect("a numbered row").1.to_owned();
            acted = true;
        }
        self.fired.set(self.fired.get() + usize::from(acted));
        stated
    }

    fn owned(&self, nodes: &[u32]) -> Vec<(u32, scene::Owned)> {
        self.engine.owned(nodes)
    }
}

impl<E: Engine> Engine for Seeded<E> {
    type Capability = E::Capability;

    fn info(capability: &Self::Capability) -> CapabilityInfo {
        E::info(capability)
    }
    fn post(&mut self, event: Event) -> Verdict {
        if let (Defect::BareShown, Event::Shown { input, .. }) = (self.defect, &event) {
            self.fire();
            return self.engine.post((**input).clone());
        }
        self.scrolled[1] = matches!(event, Event::Scroll { .. });
        self.scrolled[0] |= self.scrolled[1];
        let mut event = event;
        if let (
            Some((id, held)),
            Event::Shown {
                generation, input, ..
            },
        ) = (self.remade, &mut event)
        {
            // The engine knows the node at the generation before the one its host holds.
            let aimed =
                matches!(&**input, Event::Press { node } | Event::Text { node, .. } if *node == id);
            if aimed && *generation == held {
                *generation -= 1;
            }
        }
        self.engine.post(event)
    }
    fn post_worker(&mut self, event: Event, arrival: Option<Arrival>) -> Result<Verdict, Event> {
        self.engine.post_worker(event, arrival)
    }
    fn run(&mut self) -> Verdict {
        let verdict = self.engine.run();
        let said = match (self.defect, verdict) {
            (Defect::Scrolled(Scrolled::Refused), Verdict::Accepted) => Verdict::Dropped,
            (Defect::Scrolled(Scrolled::Taken), Verdict::Dropped) => Verdict::Accepted,
            _ => return verdict,
        };
        if !self.scrolled[1] {
            return verdict;
        }
        self.fire();
        said
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        let asked = match &question {
            Question::Find { test_id } => Some(test_id.clone()),
            _ => None,
        };
        let find = asked.is_some();
        let answer = self.engine.sync(question);
        if self.defect == Defect::RefusedFind && find && answer == Ok(Answered::Node(None)) {
            self.fire();
            return Err(Verdict::AppRefused);
        }
        if let (Defect::Unseen([one, two], exchanged), Some(asked)) = (self.defect, asked) {
            let other = match &*asked {
                asked if asked == one => two,
                asked if asked == two => one,
                _ => return answer,
            };
            let beside = self.engine.sync(Question::Find {
                test_id: other.into(),
            });
            let found = (answer.clone().ok()).zip(beside.ok());
            if let Some((Answered::Node(Some(node)), Answered::Node(Some(beside)))) = found {
                let unseen = !self.shown.contains(&node) && !self.shown.contains(&beside);
                let stated = if exchanged || asked == two {
                    beside
                } else {
                    node
                };
                if unseen && stated != node {
                    self.fired.set(self.fired.get() + 1);
                    return Ok(Answered::Node(Some(stated)));
                }
            }
        }
        answer
    }
    fn completions_held(&self) -> bool {
        self.engine.completions_held()
    }
    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        self.engine.deliver(capability, reply)
    }
    fn replay_delivery(
        &mut self,
        capability: &Self::Capability,
        reply: Reply,
        arrival: Option<Arrival>,
    ) -> Verdict {
        self.engine.replay_delivery(capability, reply, arrival)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        let mut work = self.engine.take_work();
        if self.armed(Defect::DroppedEffect) && !work.is_empty() {
            work.pop();
            self.fire();
        }
        if self.armed(Defect::ReorderedRequests) && work.len() >= 2 {
            let ticket = |work: &Work<Self::Capability>| E::info(&work.capability).ticket;
            self.exchanged = Some((ticket(&work[0]), ticket(&work[1])));
            work.swap(0, 1);
            self.fire();
        }
        work
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.engine.resize(viewport)
    }
    fn resize_recorded(
        &mut self,
        viewport: Viewport,
        recorded: Option<Arrival>,
    ) -> (Verdict, Option<Arrival>) {
        self.engine.resize_recorded(viewport, recorded)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        if self.defect == Defect::SkippedRollback {
            self.fire();
            return self.engine.acknowledge(shown);
        }
        self.engine.refuse(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        let mut revision = self.engine.take_revision()?;
        if let Some(revision) = &mut revision {
            if self.armed(Defect::StaleBase) && revision.header.whole == 0 && self.taken.len() >= 2
            {
                revision.header.base = self.taken[self.taken.len() - 2];
                self.fire();
            }
            if self.armed(Defect::WrongFirstText) && self.taken.is_empty() {
                let plain = |text: &&exact_scene::Text| {
                    text.text_count > 0 && revision.utf8[text.text_offset as usize].is_ascii()
                };
                if let Some(text) = revision.texts.iter().find(plain) {
                    revision.utf8[text.text_offset as usize] = b'?';
                    self.fire();
                }
            }
            if self.armed(Defect::UnreadFirst) && self.taken.is_empty() {
                revision.header.schema = !revision.header.schema;
                self.fire();
            }
            if let Defect::Handle(seed) = self.defect {
                if !self.done && self.laws.seed(seed, revision) {
                    self.fire();
                }
                self.laws.apply(revision);
            }
            if self.defect == Defect::Exchanged {
                let laws = &self.laws;
                let made = |id: u32| {
                    let field = |n: &&exact_scene::Node| {
                        let fresh = n.node == id && !laws.holds(n.node, n.generation);
                        fresh && n.flags & exact_scene::flag::EDITABLE != 0
                    };
                    revision.nodes.iter().position(|n| field(&n))
                };
                let pair = revision.nodes.iter().find_map(|parent| {
                    let from = parent.children_offset as usize;
                    let listed = from..from + parent.children_count as usize;
                    let mut fields =
                        listed.filter_map(|at| Some((at, made(revision.children[at])?)));
                    Some((fields.next()?, fields.next()?))
                });
                if let Some(((at, row), (other, beside))) = pair.filter(|_| !self.done) {
                    revision.children.swap(at, other);
                    let frame = |n: &exact_scene::Node| (n.x, n.y, n.width, n.height);
                    let (one, two) = (frame(&revision.nodes[row]), frame(&revision.nodes[beside]));
                    let stand = |n: &mut exact_scene::Node, (x, y, width, height)| {
                        (n.x, n.y, n.width, n.height) = (x, y, width, height);
                    };
                    stand(&mut revision.nodes[row], two);
                    stand(&mut revision.nodes[beside], one);
                    self.fire();
                }
                self.laws.apply(revision);
            }
            if self.defect == Defect::Remade {
                let node = exact_scene::Table::Node as u32;
                let key = |id: u32, generation: u32| u64::from(generation) << 32 | u64::from(id);
                if let Some((id, held)) = self.remade {
                    for record in revision.nodes.iter_mut().filter(|n| n.node == id) {
                        record.generation = held;
                    }
                    for removal in &mut revision.removals {
                        if removal.table == node && removal.key as u32 == id {
                            removal.key = key(id, held);
                        }
                    }
                } else if revision.header.whole == 0 {
                    let laws = &self.laws;
                    let kept = |n: &&mut exact_scene::Node| laws.holds(n.node, n.generation);
                    if let Some(record) = revision.nodes.iter_mut().find(kept) {
                        let (id, generation) = (record.node, record.generation);
                        record.generation += 1;
                        let removal = exact_scene::Removal::new(key(id, generation), node);
                        revision.removals.push(removal);
                        self.remade = Some((id, generation + 1));
                        self.fire();
                    }
                }
                self.laws.apply(revision);
            }
            if let (Defect::Moved(moved), false) = (self.defect, self.done) {
                if moved.act(revision) {
                    self.fire();
                }
            }
            let whole = revision.header.whole != 0;
            if self.defect == Defect::RaisedLast && whole {
                let row = |id: &u32| revision.nodes.iter().position(|node| node.node == *id);
                let root = revision.children.first().and_then(row);
                let last = root.and_then(|root| {
                    let node = revision.nodes[root];
                    let end = (node.children_offset + node.children_count) as usize;
                    row(revision.children.get(end.checked_sub(1)?)?)
                });
                if let Some(last) =
                    last.filter(|_| root.is_some_and(|r| revision.nodes[r].children_count > 0))
                {
                    revision.nodes[last].y -= 2. * UNIT;
                    self.fire();
                }
            }
            if self.defect == Defect::WholeColumn && whole {
                let row = |id: &u32| revision.nodes.iter().position(|node| node.node == *id);
                if let Some(root) = revision.children.first().and_then(row) {
                    let height = revision.nodes[root].height;
                    if height != height.round() {
                        revision.nodes[root].height = height.round();
                        self.fire();
                    }
                }
            }
            let short = match self.defect {
                Defect::ShortColumn if whole => Some(2),
                Defect::ShortRows if whole && !self.taken.is_empty() => Some(usize::MAX),
                _ => None,
            };
            if let Some(mut limit) = short {
                let rows: BTreeMap<u32, usize> = (revision.nodes.iter().enumerate())
                    .map(|(at, node)| (node.node, at))
                    .collect();
                let root = revision.children.first().and_then(|root| rows.get(root));
                if let Some(&root) = root {
                    shorten(revision, &rows, root, true, &mut limit);
                    self.fire();
                }
            }
            self.taken.push(revision.header.revision);
            self.shown
                .extend(revision.nodes.iter().map(|node| node.node));
        }
        Ok(revision)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let mut opened = self.engine.open(url);
        if let (Defect::RefusalDetail, Err(refusal)) = (self.defect, &mut opened) {
            refusal.detail = "/".into();
            self.fire();
        }
        opened
    }
    fn url(&self) -> String {
        if self.defect == Defect::Scrolled(Scrolled::Elsewhere) && self.scrolled[0] {
            self.fired.set(self.fired.get() + 1);
            return "/elsewhere".into();
        }
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        let mut turns = self.engine.turns(from);
        for turn in &mut turns {
            let Cause::Event(Event::Scroll {
                node,
                motion,
                position,
            }) = &mut turn.cause
            else {
                continue;
            };
            let (defect, unit) = (self.defect, f64::from(UNIT));
            match defect {
                Defect::Scrolled(Scrolled::Another) if *node != 1 => *node = 1,
                Defect::Scrolled(Scrolled::Unasked) => *motion = ScrollMotion::Start,
                _ => {}
            }
            *position = match (defect, *position) {
                (Defect::Scrolled(Scrolled::Past), Some(at)) => Some(ScrollPosition {
                    offset: at.offset + unit,
                    maximum: at.maximum + unit,
                }),
                (Defect::Scrolled(Scrolled::Later(end)), Some(_)) => Some(ScrollPosition {
                    offset: end,
                    maximum: end,
                }),
                (Defect::Scrolled(Scrolled::Another | Scrolled::Unasked), at) => at,
                (Defect::Scrolled(Scrolled::Placed), None) => Some(ScrollPosition {
                    offset: 0.,
                    maximum: 0.,
                }),
                _ => continue,
            };
            self.fired.set(self.fired.get() + 1);
        }
        if let Some((first, second)) = self.exchanged {
            for turn in &mut turns {
                let at = |ticket| turn.released.iter().position(|t| *t == ticket);
                if let (Some(a), Some(b)) = (at(first), at(second)) {
                    turn.released.swap(a, b);
                }
            }
        }
        turns
    }
    fn next_turn_index(&self) -> u64 {
        self.engine.next_turn_index()
    }
    fn forget_turns(&mut self, before: u64) {
        self.engine.forget_turns(before)
    }
}

impl<E: Deadlines> Deadlines for Seeded<E> {
    fn live_clock(&mut self, now_ms: Box<dyn FnMut() -> f64>) -> Verdict {
        self.engine.live_clock(now_ms)
    }
    fn deadline(&self) -> Option<Deadline> {
        self.engine.deadline()
    }
    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        self.engine.armed_deadline()
    }
    fn post_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        self.engine.post_deadline(arm, now_ms)
    }
}

impl<E: Calls> Calls for Seeded<E> {
    fn take_calls(&mut self) -> Vec<Call<Self::Capability>> {
        self.engine.take_calls()
    }
}
