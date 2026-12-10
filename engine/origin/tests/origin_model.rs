//! The queue and the fold against a model that stands apart from what it checks (LLP
//! 1172.026.006 §10 row 2). The model reads three sources, none of them the product:
//!
//! 1. The user's record ([`Admitted`] in [`Model::edits`]): what the session typed and
//!    pressed, each add's key from the model's own statement of the fixture's draw rule
//!    ([`Drawn`]). A released edit's payload equals that record point for point, and
//!    operation ids follow admission order, before the port double performs it
//!    ([`Session::take`]).
//! 2. The port double's record ([`Double`]): a sorted map and, for every window it reads,
//!    the operations it had committed at that moment. An edit is covered by a window
//!    exactly when its operation is in that window's set; the base is that window's rows
//!    ([`Model::covered`]). The interim port answers the engine and must agree with the
//!    double on every verdict and row.
//! 3. The presented rows, read from the list's slot and its mounted rows, equal the newest
//!    accepted window's rows with every admitted, unrefused, uncovered edit of the record
//!    applied in admission order, cut to the limit in force ([`Model::presented`]),
//!    compared after every step ([`Session::compare`]).
//!
//! Sessions are generated from a seed; a failure prints the seed and the command that
//! replays that session alone.
mod support;
use exact_collection_api::Value as Field;
use exact_collection_door::Write;
use exact_collection_door::*;
use exact_engine_api::*;
use exact_engine_origin::{field_number, CollectionCapability};
use exact_origin_state::Draws;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use support::*;

type Held = CollectionWork<CollectionCapability>;
type Op = (u64, u64);
type Forced = Rc<RefCell<VecDeque<[u8; 16]>>>;

const MUL: u64 = 6364136223846793005;
const INC: u64 = 1442695040888963407;
/// The viewport heights a session resizes between, and the limits they give: the
/// viewport's rows at the 48-pixel pitch and the lead of 128.
const HEIGHTS: [(f32, usize); 3] = [(48.0, 129), (384.0, 136), (768.0, 144)];

/// The session's generator, so a seed replays its session.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(MUL).wrapping_add(INC);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn bytes(&mut self, first: u8) -> [u8; 16] {
        let mut bytes = [first; 16];
        for b in &mut bytes[1..] {
            *b = self.next() as u8;
        }
        bytes
    }
}

/// The fixture's draws: the next key the session forced, or sixteen bytes of a seeded
/// linear congruential sequence.
fn fixture_draws(seed: u64, forced: Forced) -> Draws {
    let mut state = seed;
    Draws::Live(Box::new(move || {
        if let Some(bytes) = forced.borrow_mut().pop_front() {
            return bytes;
        }
        let mut bytes = [0u8; 16];
        for b in &mut bytes {
            state = state.wrapping_mul(MUL).wrapping_add(INC);
            *b = (state >> 33) as u8;
        }
        bytes
    }))
}

/// The model's own statement of the fixture's draw rule, kept apart from the world's.
struct Drawn {
    state: u64,
    forced: VecDeque<[u8; 16]>,
    count: usize,
}

impl Drawn {
    fn draw(&mut self) -> String {
        self.count += 1;
        let bytes = self.forced.pop_front().unwrap_or_else(|| {
            let mut bytes = [0u8; 16];
            for b in bytes.iter_mut() {
                self.state = self.state.wrapping_mul(MUL).wrapping_add(INC);
                *b = (self.state >> 33) as u8;
            }
            bytes
        });
        key(&bytes)
    }
}

fn bytes_of(key: &str) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&key[2 * i..2 * i + 2], 16).unwrap();
    }
    bytes
}

#[derive(Clone, Debug, PartialEq)]
enum P {
    Add(String, String),
    Put(String, String),
    /// A set of the title of the row of a typed key.
    Set(String, String),
    Remove(String),
}

/// One admitted edit of the user's record.
struct Admitted {
    points: Vec<P>,
    op: Option<Op>,
    committed: bool,
    refused: bool,
}

/// A window the double read: its rows, the limit its read asked for and the operations
/// the double had committed when it read them.
struct Logged {
    rows: Vec<(String, String)>,
    asked: usize,
    committed: BTreeSet<Op>,
}

/// The port double: a sorted map and a log of the windows it read.
#[derive(Default)]
struct Double {
    rows: BTreeMap<String, String>,
    committed: BTreeSet<Op>,
    windows: Vec<Logged>,
}

impl Double {
    /// Perform an edit whole, or refuse it at an add of a present key or a set of an
    /// absent one: a set changes only the field it names, of a row that is there.
    fn edit(&mut self, op: Op, points: &[P]) -> bool {
        let mut rows = self.rows.clone();
        for point in points {
            match point {
                P::Add(k, _) if rows.contains_key(k) => return false,
                P::Set(k, _) if !rows.contains_key(k) => return false,
                P::Add(k, t) | P::Put(k, t) | P::Set(k, t) => {
                    rows.insert(k.clone(), t.clone());
                }
                P::Remove(k) => {
                    rows.remove(k);
                }
            }
        }
        self.rows = rows;
        self.committed.insert(op);
        true
    }

    fn read(&mut self, asked: usize) -> usize {
        let rows = (self.rows.iter().take(asked))
            .map(|(k, t)| (k.clone(), t.clone()))
            .collect();
        let committed = self.committed.clone();
        self.windows.push(Logged {
            rows,
            asked,
            committed,
        });
        self.windows.len() - 1
    }
}

/// The model: the user's record, the double, the newest accepted window, the operations
/// whose commits the session was told, and the limit in force.
struct Model {
    drawn: Drawn,
    edits: Vec<Admitted>,
    double: Double,
    window: Option<usize>,
    settled: BTreeSet<Op>,
    limit: usize,
    last_op: Option<Op>,
}

impl Model {
    fn base(&self) -> &Logged {
        &self.double.windows[self.window.expect("a window was accepted")]
    }

    fn covered(&self, edit: &Admitted) -> bool {
        edit.op
            .is_some_and(|op| self.base().committed.contains(&op))
    }

    fn waiting(&self) -> usize {
        (self.edits.iter())
            .filter(|e| !e.committed && !e.refused)
            .count()
    }

    fn committed_in_fold(&self) -> usize {
        (self.edits.iter())
            .filter(|e| e.committed && !self.covered(e))
            .count()
    }

    /// Rows past the window's last key are known only when its read came back short.
    fn known(&self, key: &str) -> bool {
        let base = self.base();
        base.rows.len() < base.asked
            || base
                .rows
                .last()
                .is_some_and(|(last, _)| key <= last.as_str())
    }

    /// The window's rows with every admitted, unrefused, uncovered edit applied in
    /// admission order, points in statement order, cut to the limit in force.
    fn presented(&self) -> Vec<(String, String)> {
        let mut rows: BTreeMap<String, String> = self.base().rows.iter().cloned().collect();
        let folded = (self.edits.iter()).filter(|e| !e.refused && !self.covered(e));
        for point in folded.flat_map(|e| &e.points) {
            match point {
                P::Add(k, t) => {
                    if !rows.contains_key(k) && self.known(k) {
                        rows.insert(k.clone(), t.clone());
                    }
                }
                P::Put(k, t) | P::Set(k, t) => {
                    if let Some(title) = rows.get_mut(k) {
                        *title = t.clone();
                    }
                }
                P::Remove(k) => {
                    rows.remove(k);
                }
            }
        }
        rows.into_iter().take(self.limit).collect()
    }
}

fn text(row: &exact_collection_api::Row) -> (String, String) {
    let s = |i: usize| match &row.fields[i] {
        Field::Text(s) => s.clone(),
        other => panic!("{other:?}"),
    };
    (s(0), s(1))
}

fn payload(writes: &[Write]) -> Vec<P> {
    (writes.iter())
        .map(|write| match write {
            Write::Add(row) => {
                let (k, t) = text(row);
                P::Add(k, t)
            }
            Write::Put(row) => {
                let (k, t) = text(row);
                P::Put(k, t)
            }
            Write::Remove(key) => match &key[..] {
                [Field::Text(k)] => P::Remove(k.clone()),
                other => panic!("a text key, not {other:?}"),
            },
            Write::Set { key, fields } => match (&key[..], &fields[..]) {
                ([Field::Text(k)], [(n, Field::Text(t))]) if *n == field_number(1) => {
                    P::Set(k.clone(), t.clone())
                }
                other => panic!("a set of the title by a text key, not {other:?}"),
            },
        })
        .collect()
}

/// Notes with test identities, a remove of the typed key, a set of the typed key's title
/// to the draft, a turn of two adds, and a list whose start edge adds a row and whose end
/// edge traps, both reached on every scroll.
fn source() -> String {
    let mut source = once(
        &notes(false),
        "  state draft = \"\"\n",
        "  state draft = \"\"\n  state typed = \"\"\n  state zero = 0\n  state count = 0\n",
    );
    source = once(
        &source,
        "  action remove(k: string):\n",
        concat!(
            "  action removeTyped:\n",
            "    write notes.remove(draft)\n",
            "  action typeKey(v: string):\n",
            "    typed = v\n",
            "  action setTyped:\n",
            "    write notes.set(typed, title=draft)\n",
            "  action pair:\n",
            "    write notes.add(Note(title=draft))\n",
            "    write notes.add(Note(title=`${draft}+`))\n",
            "  action edgeAdd:\n",
            "    write notes.add(Note(title=\"edge\"))\n",
            "  action edgeTrap:\n",
            "    count = range(1 / zero).length\n",
            "  action remove(k: string):\n",
        ),
    );
    source = once(
        &source,
        "      button \"Add note\" press=add testId=\"add\"\n",
        concat!(
            "      button \"Add note\" press=add testId=\"add\"\n",
            "      button \"Remove typed\" press=removeTyped testId=\"remove-typed\"\n",
            "      input value=typed input=typeKey aria-label=\"Key\" testId=\"typed\"\n",
            "      button \"Set typed\" press=setTyped testId=\"set-typed\"\n",
            "      button \"Pair\" press=pair testId=\"pair\"\n",
        ),
    );
    once(
        &source,
        "estimated-item-height=48:\n",
        "estimated-item-height=48 reach-margin=\"100000px\" reachstart=edgeAdd reachend=edgeTrap testId=\"list\":\n",
    )
}

/// How often each case the generator must reach was reached.
#[derive(Default, Debug, Clone, Copy)]
struct Reach {
    sessions: usize,
    steps: usize,
    at_limit: [usize; 3],
    full_window_push: usize,
    remove_of_pushed: usize,
    remove_last_then_add: usize,
    put_base: usize,
    put_fold_only: usize,
    remove_typed_unmounted: usize,
    add_in_base: usize,
    add_past_open_end: usize,
    ninth_refused: usize,
    committed_bound: usize,
    held_reply: usize,
    held_window: usize,
    reply_before_window: usize,
    window_before_reply: usize,
    superseded_window: usize,
    port_refused_with_waiting: usize,
    resize_between: usize,
    refused_turn: usize,
    set_committed: usize,
    set_missing: usize,
    set_unchanged: usize,
}

impl Reach {
    fn add(&mut self, o: &Reach) {
        macro_rules! sum {
            ($($f:ident),*) => { $(self.$f += o.$f;)* };
        }
        sum!(
            sessions,
            steps,
            full_window_push,
            remove_of_pushed,
            remove_last_then_add,
            put_base,
            put_fold_only,
            remove_typed_unmounted,
            add_in_base,
            add_past_open_end,
            ninth_refused,
            committed_bound,
            held_reply,
            held_window,
            reply_before_window,
            window_before_reply,
            superseded_window,
            port_refused_with_waiting,
            resize_between,
            refused_turn,
            set_committed,
            set_missing,
            set_unchanged
        );
        for i in 0..3 {
            self.at_limit[i] += o.at_limit[i];
        }
    }

    /// Each case and its floor.
    fn floors(&self) -> Vec<(&'static str, usize, usize)> {
        vec![
            ("limit 129", self.at_limit[0], 100),
            ("limit 136", self.at_limit[1], 100),
            ("limit 144", self.at_limit[2], 100),
            (
                "add before the first row at a full window",
                self.full_window_push,
                20,
            ),
            ("remove of that add", self.remove_of_pushed, 5),
            (
                "remove of the base's last row, then its add",
                self.remove_last_then_add,
                5,
            ),
            ("put over a base row", self.put_base, 20),
            ("put over a fold-only row", self.put_fold_only, 5),
            (
                "remove by typed key of an unmounted row",
                self.remove_typed_unmounted,
                20,
            ),
            ("add of a key in the base", self.add_in_base, 10),
            ("add past an open end", self.add_past_open_end, 20),
            ("eight waiting and a ninth refused", self.ninth_refused, 10),
            ("64 committed and the next refused", self.committed_bound, 1),
            ("held reply", self.held_reply, 20),
            ("held window", self.held_window, 20),
            ("reply before window", self.reply_before_window, 5),
            ("window before reply", self.window_before_reply, 5),
            ("superseded window", self.superseded_window, 5),
            (
                "port refusal with others waiting",
                self.port_refused_with_waiting,
                5,
            ),
            ("resize between admissions", self.resize_between, 20),
            ("refused public turn", self.refused_turn, 10),
            ("set committed", self.set_committed, 20),
            ("set refused as missing", self.set_missing, 10),
            ("set of the title a row holds", self.set_unchanged, 5),
        ]
    }
}

/// Prints the seed of a session that panics, and the command that replays it.
struct Replay(u64);

impl Drop for Replay {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "replay: ORIGIN_MODEL_SEED={} cargo test -p exact-engine-origin --test origin_model one_seeded_session -- --ignored",
                self.0
            );
        }
    }
}

struct Session {
    world: World,
    model: Model,
    forced: Forced,
    rng: Lcg,
    /// The sets' own choices, apart from `rng`'s.
    sets: Lcg,
    seed: u64,
    step: usize,
    height: f32,
    /// The released edit, not yet performed, at its record index.
    posted: Option<(usize, Held)>,
    /// The posted edit performed at the port: record index, work, reply, committed.
    reply: Option<(usize, Held, CollectionReply, bool)>,
    /// The newest released read, unperformed: its number, the limit it asked, the work.
    read: Option<(u64, usize, Held)>,
    /// A performed read held: its number, the work, the reply, the double's log index.
    window: Option<(u64, Held, CollectionReply, usize)>,
    reads: u64,
    pushed: BTreeSet<String>,
    reach: Reach,
}

impl Session {
    fn new(seed: u64) -> Self {
        let forced: Forced = Rc::default();
        let draws = fixture_draws(seed ^ 0x5eed, forced.clone());
        let mut world = World::new(&source(), draws);
        let mut rng = Lcg(seed);
        let mut double = Double::default();
        for i in 0..150 + rng.below(51) {
            let first = 0x10 + rng.below(0xe0) as u8;
            double.rows.insert(key(&rng.bytes(first)), format!("p{i}"));
        }
        let id = collection_id(APP, "notes").unwrap();
        let mut head = world.port.open(APP, "notes").unwrap();
        let seeded: Vec<_> = double.rows.iter().collect();
        for (counter, chunk) in seeded.chunks(8).enumerate() {
            let writes = (chunk.iter())
                .map(|(k, t)| Write::Put(text_row(world.shape, &[k, t])))
                .collect();
            let op = OperationId {
                epoch: 1,
                counter: counter as u64 + 1,
            };
            let delivery = world.port.edit(Edit {
                collection: id,
                op,
                expected_head: head,
                writes,
            });
            let EditDelivery::Answer(EditReply::Committed { head: next, .. }) = delivery else {
                panic!("seeding rows: {delivery:?}");
            };
            head = next;
        }
        let model = Model {
            drawn: Drawn {
                state: seed ^ 0x5eed,
                forced: VecDeque::new(),
                count: 0,
            },
            edits: Vec::new(),
            double,
            window: None,
            settled: BTreeSet::new(),
            limit: 136,
            last_op: None,
        };
        let mut session = Session {
            world,
            model,
            forced,
            rng,
            sets: Lcg(seed ^ 0x5e75),
            seed,
            step: 0,
            height: 384.0,
            posted: None,
            reply: None,
            read: None,
            window: None,
            reads: 0,
            pushed: BTreeSet::new(),
            reach: Reach::default(),
        };
        session.world.open();
        session.world.take();
        assert_eq!(session.world.answer_one(), Verdict::Accepted, "the open");
        session.take();
        assert!(session.perform_read(false), "the first window");
        session.compare();
        session
    }

    fn at(&self) -> String {
        format!("seed {} step {}", self.seed, self.step)
    }

    fn force(&mut self, bytes: [u8; 16]) {
        self.forced.borrow_mut().push_back(bytes);
        self.model.drawn.forced.push_back(bytes);
    }

    /// Take released work. A released edit's payload equals the user's record of the
    /// oldest admitted edit not yet posted, and its operation follows the last one.
    fn take(&mut self) {
        self.world.take();
        let held: Vec<Held> = self.world.held.drain(..).collect();
        for work in held {
            match &work.op {
                CollectionOp::Edit(e) => {
                    let at = self.at();
                    assert!(
                        self.posted.is_none() && self.reply.is_none(),
                        "{at}: one posted edit at a time"
                    );
                    let index = (self.model.edits.iter())
                        .position(|e| e.op.is_none())
                        .unwrap_or_else(|| panic!("{at}: an edit the user did not admit"));
                    let op = (e.op.epoch, e.op.counter);
                    assert!(
                        self.model.last_op.is_none_or(|last| op > last),
                        "{at}: operation ids in admission order"
                    );
                    self.model.last_op = Some(op);
                    assert_eq!(
                        payload(&e.writes),
                        self.model.edits[index].points,
                        "{at}: the posted payload is what the user typed and pressed"
                    );
                    self.model.edits[index].op = Some(op);
                    self.posted = Some((index, work));
                }
                CollectionOp::Read { limit, .. } => {
                    assert_eq!(*limit, self.model.limit, "{}: read at the limit", self.at());
                    self.reads += 1;
                    self.read = Some((self.reads, *limit, work));
                }
                CollectionOp::Open { .. } => panic!("{}: no second open", self.at()),
                CollectionOp::Replace { .. } | CollectionOp::CommitPage(_) => {
                    panic!("{}: an origin replaces nothing", self.at())
                }
            }
        }
        if self.posted.is_none() && self.reply.is_none() {
            assert!(
                self.model.edits.iter().all(|e| e.op.is_some()),
                "{}: an admitted edit waits unposted while none is outstanding",
                self.at()
            );
        }
    }

    /// The presented rows, from the list's slot and its mounted rows, equal the model's.
    fn compare(&mut self) {
        self.take();
        let expected = self.model.presented();
        let at = self.at();
        assert_eq!(self.world.window(), expected, "{at}: presented rows");
        let titles = self.world.shown_titles();
        assert!(
            !titles.is_empty() || expected.is_empty(),
            "{at}: a row is mounted"
        );
        let first: Vec<String> = (expected.iter().take(titles.len()))
            .map(|(_, t)| t.clone())
            .collect();
        assert_eq!(titles, first, "{at}: the mounted rows' titles");
        assert_eq!(
            self.world.draws().len(),
            self.model.drawn.count,
            "{at}: draws"
        );
        let limit = HEIGHTS.iter().position(|(_, l)| *l == self.model.limit);
        self.reach.at_limit[limit.unwrap()] += 1;
        self.reach.steps += 1;
    }

    fn admit(&mut self, points: Vec<P>) {
        self.model.edits.push(Admitted {
            points,
            op: None,
            committed: false,
            refused: false,
        });
    }

    /// Whether a write is refused at admission, counting why.
    fn busy(&mut self) -> bool {
        let waiting = self.model.waiting() == 8;
        let bound = self.model.committed_in_fold() >= 64;
        self.reach.ninth_refused += usize::from(waiting);
        self.reach.committed_bound += usize::from(bound && !waiting);
        waiting || bound
    }

    fn press(&mut self, id: &str) {
        let verdict = self.world.press(id);
        assert_eq!(verdict, Verdict::Accepted, "{}: press {id}", self.at());
    }

    /// Type a title and press add; `forced` is the key the draw makes.
    fn press_add(&mut self, forced: Option<[u8; 16]>) {
        if let Some(bytes) = forced {
            self.force(bytes);
        }
        let title = format!("t{}", self.step);
        self.world.type_draft(&title);
        let before = self.model.presented();
        let busy = self.busy();
        self.press("add");
        let k = self.model.drawn.draw();
        if busy {
            return;
        }
        let base = self.model.base();
        let in_base = base.rows.iter().any(|(b, _)| *b == k);
        let known = self.model.known(&k);
        self.reach.add_in_base += usize::from(in_base);
        self.reach.add_past_open_end += usize::from(!known);
        if known && before.len() == self.model.limit && before.first().is_some_and(|(f, _)| k < *f)
        {
            self.reach.full_window_push += 1;
            self.pushed.insert(k.clone());
        }
        self.admit(vec![P::Add(k, title)]);
    }

    /// A turn of two adds, the second of a key the double holds when `duplicate`.
    fn press_pair(&mut self, duplicate: bool) {
        let first = self.rng.next() as u8;
        let fresh = self.rng.bytes(first);
        self.force(fresh);
        if duplicate {
            let rows = &self.model.double.rows;
            let k = rows.keys().nth(self.rng.below(rows.len())).unwrap().clone();
            self.force(bytes_of(&k));
        }
        let title = format!("t{}", self.step);
        self.world.type_draft(&title);
        let busy = self.busy();
        self.press("pair");
        let (k1, k2) = (self.model.drawn.draw(), self.model.drawn.draw());
        if !busy {
            self.admit(vec![
                P::Add(k1, title.clone()),
                P::Add(k2, format!("{title}+")),
            ]);
        }
    }

    /// A presented row with a mounted control, from the first eight.
    fn mounted(&mut self) -> Option<(String, String)> {
        let presented = self.model.presented();
        let first = presented.len().min(8);
        if first == 0 {
            return None;
        }
        let start = self.rng.below(first);
        (0..first)
            .map(|i| presented[(start + i) % first].clone())
            .find(|(_, t)| self.world.node(&format!("save-{t}")).is_some())
    }

    fn press_put(&mut self) {
        let Some((k, old)) = self.mounted() else {
            return;
        };
        let title = format!("t{}", self.step);
        self.world.type_draft(&title);
        let busy = self.busy();
        self.press(&format!("save-{old}"));
        if busy {
            return;
        }
        let in_base = self.model.base().rows.iter().any(|(b, _)| *b == k);
        self.reach.put_base += usize::from(in_base);
        self.reach.put_fold_only += usize::from(!in_base);
        self.admit(vec![P::Put(k, title)]);
    }

    fn press_remove(&mut self) {
        let presented = self.model.presented();
        let pushed = (presented.iter().take(8))
            .find(|(k, t)| {
                self.pushed.contains(k) && self.world.node(&format!("remove-{t}")).is_some()
            })
            .cloned();
        let Some((k, title)) = pushed.or_else(|| self.mounted()) else {
            return;
        };
        let busy = self.busy();
        self.press(&format!("remove-{title}"));
        if !busy {
            self.reach.remove_of_pushed += usize::from(self.pushed.remove(&k));
            self.admit(vec![P::Remove(k)]);
        }
    }

    fn remove_typed(&mut self, k: String) -> bool {
        self.world.type_draft(&k);
        let busy = self.busy();
        let unmounted = self.world.node(&format!("row-{k}")).is_none();
        self.press("remove-typed");
        if !busy {
            self.reach.remove_typed_unmounted += usize::from(unmounted);
            self.admit(vec![P::Remove(k)]);
        }
        !busy
    }

    /// Remove by typed key a presented row past the mounted ones, or a row the double
    /// holds past the window.
    fn press_remove_typed(&mut self) {
        let presented = self.model.presented();
        let k = if presented.len() > 24 && self.rng.below(2) == 0 {
            presented[24 + self.rng.below(presented.len() - 24)]
                .0
                .clone()
        } else {
            let rows = &self.model.double.rows;
            rows.keys().nth(self.rng.below(rows.len())).unwrap().clone()
        };
        self.remove_typed(k);
    }

    /// Remove the base's last row by its typed key, then add a row of that key.
    fn remove_last_then_add(&mut self) {
        let Some((k, _)) = self.model.base().rows.last().cloned() else {
            return;
        };
        let removed = self.remove_typed(k.clone());
        self.compare();
        let title = format!("t{}", self.step);
        self.press_add(Some(bytes_of(&k)));
        let shown = self.model.presented().contains(&(k, title));
        self.reach.remove_last_then_add += usize::from(removed && shown);
    }

    /// Type a key and a title and press set. The key is a presented row's, a row's the
    /// double holds (perhaps past the window), or one no row holds; the title is fresh or,
    /// now and then, the one the row presents.
    fn press_set(&mut self) {
        let presented = self.model.presented();
        let (k, shown) = match self.sets.below(4) {
            0 | 1 if !presented.is_empty() => presented[self.sets.below(presented.len())].clone(),
            0..=2 => {
                let rows = &self.model.double.rows;
                let (k, t) = rows.iter().nth(self.sets.below(rows.len())).unwrap();
                (k.clone(), t.clone())
            }
            _ => (key(&self.sets.bytes(0x00)), String::new()),
        };
        let held = !shown.is_empty() && self.sets.below(4) == 0;
        let title = if held {
            shown
        } else {
            format!("s{}", self.step)
        };
        let node = self.world.node("typed").expect("the typed key's field");
        let event = Event::Text {
            node,
            text: k.clone(),
        };
        assert_eq!(self.world.engine.post(event), Verdict::Queued);
        assert_eq!(self.world.engine.run(), Verdict::Accepted);
        self.world.present();
        self.world.type_draft(&title);
        let busy = self.busy();
        self.press("set-typed");
        if !busy {
            self.reach.set_unchanged +=
                usize::from(held && presented.contains(&(k.clone(), title.clone())));
            self.admit(vec![P::Set(k, title)]);
        }
    }

    /// The port performs the posted edit; its reply is held or delivered.
    fn perform_edit(&mut self, hold: bool) -> bool {
        let Some((index, work)) = self.posted.take() else {
            return false;
        };
        let op = self.model.edits[index].op.unwrap();
        let points = self.model.edits[index].points.clone();
        let committed = self.model.double.edit(op, &points);
        let reply = self.world.perform(&work.op);
        if let [P::Set(..)] = &points[..] {
            let missing = CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
                op: OperationId {
                    epoch: op.0,
                    counter: op.1,
                },
                why: OriginRefusal::KeyMissing { index: 0 },
            }));
            if !committed {
                assert_eq!(reply, missing, "{}: a set of an absent key", self.at());
            }
            self.reach.set_committed += usize::from(committed);
            self.reach.set_missing += usize::from(!committed);
        }
        let port = matches!(
            reply,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { .. }))
        );
        assert_eq!(
            port,
            committed,
            "{}: the double and the port agree",
            self.at()
        );
        if hold {
            self.reach.held_reply += 1;
            self.reply = Some((index, work, reply, committed));
        } else {
            self.deliver_reply(index, work, reply, committed);
        }
        true
    }

    fn deliver_reply(&mut self, index: usize, work: Held, reply: CollectionReply, committed: bool) {
        let others = self.model.waiting() - 1;
        let verdict = self
            .world
            .engine
            .deliver_collection(&work.capability, reply);
        self.world.present();
        assert_eq!(verdict, Verdict::Accepted, "{}: the reply", self.at());
        let edit = &mut self.model.edits[index];
        if committed {
            edit.committed = true;
            self.model.settled.insert(edit.op.unwrap());
        } else {
            edit.refused = true;
            self.reach.port_refused_with_waiting += usize::from(others > 0);
        }
        self.reach.reply_before_window += usize::from(self.window.is_some());
    }

    /// The port reads the newest released read; its window is held or delivered.
    fn perform_read(&mut self, hold: bool) -> bool {
        let Some((n, asked, work)) = self.read.take() else {
            return false;
        };
        let index = self.model.double.read(asked);
        let reply = self.world.perform(&work.op);
        let CollectionReply::Read(Ok(window)) = &reply else {
            panic!("{}: a window, not {reply:?}", self.at());
        };
        let rows: Vec<_> = window.rows.iter().map(|p| text(&p.row)).collect();
        assert_eq!(
            rows,
            self.model.double.windows[index].rows,
            "{}: the double and the port read the same rows",
            self.at()
        );
        if hold {
            self.reach.held_window += 1;
            self.window = Some((n, work, reply, index));
        } else {
            self.deliver_window(n, work, reply, index);
        }
        true
    }

    /// Deliver a window. It is accepted when it answers the newest read and the double
    /// had committed exactly what the session was told, or that and the posted edit whose
    /// reply is held.
    fn deliver_window(&mut self, n: u64, work: Held, reply: CollectionReply, index: usize) {
        let logged = &self.model.double.windows[index].committed;
        let settled = &self.model.settled;
        let held = (self.reply.as_ref())
            .and_then(|(i, _, _, c)| c.then(|| self.model.edits[*i].op.unwrap()));
        let live = n == self.reads;
        let fits = live
            && (logged == settled
                || held.is_some_and(|op| {
                    let mut with = settled.clone();
                    with.insert(op);
                    *logged == with
                }));
        let verdict = self
            .world
            .engine
            .deliver_collection(&work.capability, reply);
        self.world.present();
        if fits {
            assert_eq!(verdict, Verdict::Accepted, "{}: the window", self.at());
            self.model.window = Some(index);
        }
        self.reach.superseded_window += usize::from(!live);
        self.reach.window_before_reply += usize::from(self.reply.is_some());
    }

    fn resize(&mut self) {
        let choices: Vec<_> = HEIGHTS.iter().filter(|(h, _)| *h != self.height).collect();
        let (height, limit) = *choices[self.rng.below(choices.len())];
        let viewport = Viewport {
            width: 390.,
            height,
            font: 16.,
        };
        assert_eq!(self.world.engine.resize(viewport), Verdict::Accepted);
        self.world.present();
        self.height = height;
        self.model.limit = limit;
        self.reach.resize_between += usize::from(self.model.waiting() > 0);
    }

    /// A scroll whose start edge adds a row in a commit that stands and whose end edge
    /// traps: the public turn is refused and its row never stays.
    fn refused_turn(&mut self) {
        let list = self.world.node("list").expect("the list");
        let scroll = Event::Scroll {
            node: list,
            motion: ScrollMotion::By(0.0),
            position: None,
        };
        let posted = self.world.engine.post(scroll);
        let verdict = if posted == Verdict::Queued {
            self.world.engine.run()
        } else {
            posted
        };
        self.world.present();
        assert_eq!(
            verdict,
            Verdict::CommitRefused,
            "{}: the end edge traps",
            self.at()
        );
        // The edge's draws are recorded; the model draws as many in its own sequence.
        while self.model.drawn.count < self.world.draws().len() {
            self.model.drawn.draw();
        }
        self.reach.refused_turn += 1;
    }

    fn step(&mut self, starve: bool) {
        let choice = self.rng.below(22);
        let starving = starve && self.step < 280;
        match choice {
            11..=18 if starving => {
                if let Some((index, work, reply, committed)) = self.reply.take() {
                    self.deliver_reply(index, work, reply, committed);
                } else {
                    self.perform_edit(false);
                }
            }
            0..=2 => self.press_add(None),
            3 => {
                let bytes = self.rng.bytes(0x00);
                self.press_add(Some(bytes));
            }
            4 => {
                let base = &self.model.base().rows;
                let (k, _) = &base[self.rng.below(base.len().min(self.model.limit))];
                let bytes = bytes_of(k);
                self.press_add(Some(bytes));
            }
            5 => {
                let duplicate = self.rng.below(2) == 0;
                self.press_pair(duplicate);
            }
            6 | 7 => self.press_put(),
            8 => self.press_remove(),
            9 => self.press_remove_typed(),
            10 => self.remove_last_then_add(),
            11 | 12 => {
                self.perform_edit(true);
            }
            13 | 14 => {
                if let Some((index, work, reply, committed)) = self.reply.take() {
                    self.deliver_reply(index, work, reply, committed);
                } else {
                    self.perform_edit(false);
                }
            }
            15 => {
                self.perform_edit(false);
            }
            16 => {
                self.perform_read(true);
            }
            17 => {
                if let Some((n, work, reply, index)) = self.window.take() {
                    self.deliver_window(n, work, reply, index);
                } else {
                    self.perform_read(false);
                }
            }
            18 if !starving => {
                self.perform_read(false);
            }
            19 => self.resize(),
            20 if self.rng.below(3) == 0 => self.refused_turn(),
            21 => self.press_set(),
            _ => {}
        }
        self.compare();
    }
}

/// One generated session: 48 steps, or 320 with no window delivered in its first 280
/// when `seed` is a multiple of 20, so 64 committed edits wait for a window.
fn session(seed: u64) -> Reach {
    let _replay = Replay(seed);
    let mut session = Session::new(seed);
    let starve = seed % 20 == 0;
    let steps = if starve { 320 } else { 48 };
    for step in 1..=steps {
        session.step = step;
        session.step(starve);
    }
    session.reach.sessions = 1;
    session.reach
}

/// The sessions of `seeds`, their reach summed and checked: every compared step, at
/// least 40 steps a session, and each case at its floor divided by `share`.
fn run(seeds: &[u64], share: usize) -> Reach {
    let mut reach = Reach::default();
    for &seed in seeds {
        reach.add(&session(seed));
    }
    println!("{reach:?}");
    assert!(
        reach.sessions == seeds.len() && reach.steps >= seeds.len() * 40,
        "{reach:?}"
    );
    let missed: Vec<_> = (reach.floors().into_iter())
        .filter(|(_, n, floor)| *n < floor.div_ceil(share))
        .collect();
    assert!(missed.is_empty(), "cases under their floors: {missed:?}");
    reach
}

/// The gate's share: eight sessions of 48 steps and one of 320 that holds 64 committed
/// edits, each case reached at least once.
#[test]
fn generated_sessions_present_what_the_independent_model_presents() {
    run(&[1, 2, 3, 4, 5, 6, 7, 8, 20], usize::MAX);
}

/// The whole generation: 200 sessions, each case at its floor. Hourly:
/// `cargo test -p exact-engine-origin --test origin_model -- --ignored two_hundred`.
#[test]
#[ignore = "200 sessions take about 20 s of debug test time; the gate runs nine"]
fn two_hundred_generated_sessions_reach_every_case_at_its_floor() {
    let seeds: Vec<u64> = (1..=200).collect();
    run(&seeds, 1);
}

/// Replays one session: `ORIGIN_MODEL_SEED=<seed>`.
#[test]
#[ignore = "replays the session whose seed a failure printed"]
fn one_seeded_session() {
    let seed = std::env::var("ORIGIN_MODEL_SEED")
        .expect("ORIGIN_MODEL_SEED names the session")
        .parse()
        .expect("a number");
    println!("{:?}", session(seed));
}
