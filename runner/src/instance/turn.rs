//! The turn record (LLP 1177.012): what a commit changed in the retained
//! tree, kept until the commit stands and undone, newest first, when it is
//! refused. A struct is addressed by identity: a node by its view, a region
//! by its site among its siblings, a row by its key and repeat. Undoing the
//! later entries first puts every earlier address back where it was.

use super::*;

/// One step from the roots to a retained struct; the first is the roots.
/// A node visited for an update carries its fields as they were.
#[derive(Debug)]
pub(super) enum Step {
    Root,
    Node(ViewId, Option<Saved>),
    Region(RegionsId),
    Row(Option<usize>, Value, u32),
    Arm,
}

/// What one commit changed, by address.
#[derive(Debug)]
pub struct Turn {
    /// Each step taken, after its parent's index, and each entry, after
    /// its address's: one log, so one allocation.
    log: Vec<(usize, Entry)>,
    /// The step being visited.
    at: usize,
    /// The tree's own fields, saved at their first change and restored last.
    work: Option<InstanceWork>,
    roots: Option<Vec<ViewId>>,
    seen: Option<Seen>,
    /// The allocator's last view when the commit began: a later one is its own.
    next: Option<ViewId>,
    /// The tab state before the commit opened a panel.
    tabs: Option<Box<tabs::Tabs>>,
    /// It saved a list, whose index records until the commit ends.
    lists: bool,
    /// How many runtime font lists the session had interned when the turn opened.
    fonts: usize,
}

impl Default for Turn {
    fn default() -> Self {
        let mut log = Vec::with_capacity(16);
        log.push((0, Entry::Step(Step::Root)));
        Turn {
            log,
            at: 0,
            work: None,
            roots: None,
            seen: None,
            next: None,
            tabs: None,
            lists: false,
            fonts: 0,
        }
    }
}

impl Turn {
    /// The turn opened with `fonts` runtime font lists interned.
    pub(crate) fn opened(mut self, fonts: usize) -> Self {
        self.fonts = fonts;
        self
    }

    /// How many runtime font lists were interned when the turn opened.
    pub(crate) fn fonts(&self) -> usize {
        self.fonts
    }
}

/// A struct's fields before the commit changed them.
#[derive(Debug)]
enum Entry {
    Step(Step),
    Slot(RowSlots, u32, Option<Value>),
    Node(Saved),
    Last(usize, Option<Value>),
    Children(Box<[ViewId]>),
    Subject(Option<Value>),
    RowLookup(Option<Rc<find::RowLookup>>),
    Frame(Box<Frame>),
    Bound(Option<Value>),
    Arm(Box<(Option<usize>, ArmFrame, Vec<Child>)>),
    /// A waiting tab panel the commit opened.
    Opened,
    List(Box<collection::Collection>),
    /// The old position of each present row (none: made by the commit),
    /// and the rows it removed with theirs.
    Rows(Vec<Option<usize>>, Vec<(usize, Row)>),
    /// The end of the kept prefix and the previous tail.
    Tail(usize, Vec<Row>),
}

/// The fields of a node a commit can change in place, saved when it is
/// visited. Its emitted values and child list are recorded where they
/// change, its children and list engine as their own structs.
#[derive(Debug)]
pub(super) struct Saved {
    #[allow(clippy::type_complexity)]
    rare: Option<Box<(Option<Vec<Value>>, Option<[Option<Value>; 8]>, Vec<u32>)>>,
    tuple: u32,
    themed: theme::Themed,
    colour_moved: bool,
    around: u32,
}

impl Turn {
    /// A row slot the commit wrote, with what it held.
    pub(crate) fn slot(&mut self, rows: RowSlots, slot: u32, old: Option<Value>) {
        self.log.push((0, Entry::Slot(rows, slot, old)));
    }
}

impl NodeInst {
    fn saved(&self) -> Saved {
        let NodeInst {
            node: _,
            view: _,
            last: _,
            children: _,
            last_children: _,
            rare,
            tuple,
            themed,
            colour_moved,
            around,
        } = self;
        let rare = rare.as_deref().map(
            |rare::Rare {
                 collection: _,
                 last_surface,
                 implied,
                 trapped,
             }| Box::new((last_surface.clone(), implied.clone(), trapped.clone())),
        );
        Saved {
            rare,
            tuple: *tuple,
            themed: themed.clone(),
            colour_moved: *colour_moved,
            around: *around,
        }
    }

    fn restore(&mut self, s: Saved) {
        match s.rare.map(|r| *r) {
            None => self.rare = None,
            Some((last_surface, implied, trapped)) => {
                let rare = self.rare();
                (rare.last_surface, rare.implied, rare.trapped) = (last_surface, implied, trapped);
            }
        }
        (self.tuple, self.themed) = (s.tuple, s.themed);
        (self.colour_moved, self.around) = (s.colour_moved, s.around);
    }
}

impl Update<'_> {
    /// Whether a commit is being recorded: what an address costs to take.
    pub(super) fn recording(&self) -> bool {
        self.turn.is_some()
    }

    pub(super) fn row_step(&self, row: &Row) -> Option<Step> {
        self.recording().then(|| {
            let position = row.frame.index;
            #[cfg(test)]
            let position = position.filter(|_| self.refusal_point("scan journal rows").is_ok());
            Step::Row(position, row.key.clone(), row.dup)
        })
    }

    /// Visit a child struct under its address, `step` when recording.
    pub(super) fn within<R>(
        &mut self,
        step: Option<Step>,
        visit: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let parent = (self.turn.as_mut().zip(step)).map(|(t, step)| {
            t.log.push((t.at, Entry::Step(step)));
            std::mem::replace(&mut t.at, t.log.len() - 1)
        });
        let result = visit(self);
        if let (Some(t), Some(parent)) = (self.turn.as_mut(), parent) {
            t.at = parent;
        }
        result
    }

    fn record(&mut self, entry: impl FnOnce() -> Entry) {
        if let Some(t) = self.turn.as_mut() {
            t.log.push((t.at, entry()));
        }
    }

    /// A list the node being visited holds, before the commit changes it.
    pub(super) fn record_list(&mut self, list: &mut collection::Collection) {
        if let Some(t) = self.turn.as_mut() {
            t.lists = true;
            t.log.push((t.at, Entry::List(list.saved())));
        }
    }

    /// Before the update opens a tab panel.
    pub(super) fn record_tabs(&mut self) {
        if let Some(t) = self.turn.as_mut() {
            t.tabs
                .get_or_insert_with(|| Box::new(self.ids.tabs.clone()));
        }
    }

    /// The waiting panel `n`, about to open: its fields, then what it opens.
    pub(super) fn record_opened(&mut self, n: &NodeInst) {
        self.record(|| Entry::Node(n.saved()));
        self.record(|| Entry::Opened);
    }

    /// Visit node `view`'s fields and lists under its address.
    pub(super) fn in_node<R>(&mut self, view: ViewId, visit: impl FnOnce(&mut Self) -> R) -> R {
        self.within(self.recording().then(|| Step::Node(view, None)), visit)
    }

    /// Each arm or row of region `r` under its address, with its frame, until
    /// `visit` finds something.
    pub(super) fn scopes<R>(
        &mut self,
        r: &mut RegionInst,
        mut visit: impl FnMut(&mut Self, &mut [Child], Frame) -> Result<Option<R>, InstanceError>,
    ) -> Result<Option<R>, InstanceError> {
        let step = self.recording().then(|| Step::Region(r.region));
        self.within(step, |u| match &mut r.active {
            Active::Arm { roots, frame, .. } => {
                let frame = frame.scope();
                u.within(u.recording().then_some(Step::Arm), |u| {
                    visit(u, roots, frame)
                })
            }
            Active::Rows { rows, .. } => {
                for row in rows {
                    let step = u.row_step(row);
                    let frame = row.frame.clone();
                    if let Some(found) = u.within(step, |u| visit(u, &mut row.roots, frame))? {
                        return Ok(Some(found));
                    }
                }
                Ok(None)
            }
        })
    }

    /// Visit node `n` under its address, recording its fields first.
    pub(super) fn visit_node(
        &mut self,
        n: &mut NodeInst,
        frames: &[Frame],
    ) -> Result<(), InstanceError> {
        let step = self
            .recording()
            .then(|| Step::Node(n.view, Some(n.saved())));
        self.within(step, |u| n.update(u, frames))
    }

    /// Make new instances, which no address names until they are placed:
    /// undoing what holds them drops them.
    pub(super) fn unrecorded<R>(&mut self, make: impl FnOnce(&mut Self) -> R) -> R {
        let turn = self.turn.take();
        let made = make(self);
        self.turn = turn;
        made
    }

    pub(super) fn record_work(&mut self, work: InstanceWork) {
        if let Some(t) = self.turn.as_mut() {
            t.work.get_or_insert(work);
        }
    }

    pub(super) fn record_roots(&mut self, roots: &mut Vec<ViewId>, new: Vec<ViewId>) {
        let old = std::mem::replace(roots, new);
        if let Some(t) = self.turn.as_mut() {
            t.roots.get_or_insert(old);
        }
    }

    pub(super) fn record_seen(&mut self, seen: &mut Seen, new: Seen) {
        let old = std::mem::replace(seen, new);
        if let Some(t) = self.turn.as_mut() {
            t.seen.get_or_insert(old);
        }
    }

    /// Emitted value `slot` of the node being visited.
    pub(super) fn record_last(
        &mut self,
        last: &mut [Option<Value>],
        slot: usize,
        new: Option<Value>,
    ) {
        let old = std::mem::replace(&mut last[slot], new);
        #[cfg(test)]
        if self.refusal_point("skip binding undo").is_err() {
            return;
        }
        self.record(|| Entry::Last(slot, old));
    }

    pub(super) fn record_children(&mut self, last: &mut Box<[ViewId]>, new: Box<[ViewId]>) {
        let old = std::mem::replace(last, new);
        self.record(|| Entry::Children(old));
    }

    pub(super) fn record_subject(&mut self, subject: &mut Option<Value>, new: Value) {
        let old = subject.replace(new);
        self.record(|| Entry::Subject(old));
    }

    pub(super) fn rebuild_lookup(&mut self, index: &mut Option<Rc<find::RowLookup>>, rows: &[Row]) {
        let new = find::RowLookup::new(
            rows,
            self.ids.next,
            #[cfg(test)]
            Some(&mut self.work),
        );
        let old = std::mem::replace(index, new);
        if old.is_some() || index.is_some() {
            self.record(|| Entry::RowLookup(old));
        }
    }

    pub(super) fn record_frame(&mut self, row: &mut Row, frame: Frame, item_taken: bool) {
        let mut old = std::mem::replace(&mut row.frame, frame);
        if item_taken && old.index == row.frame.index && old.key == row.frame.key {
            return;
        }
        if item_taken {
            old.item = row.frame.item.clone();
        }
        let step = self.row_step(row);
        self.within(step, |u| u.record(|| Entry::Frame(Box::new(old))));
    }

    pub(super) fn record_bound(&mut self, bound: &mut Option<Value>, new: Option<Value>) {
        let old = std::mem::replace(bound, new);
        self.record(|| Entry::Bound(old));
    }

    pub(super) fn record_arm(&mut self, arm: Option<usize>, frame: ArmFrame, roots: Vec<Child>) {
        self.record(|| Entry::Arm(Box::new((arm, frame, roots))));
    }

    pub(super) fn record_tail(&mut self, kept: usize, removed: Vec<Row>) {
        self.record(|| Entry::Tail(kept, removed));
    }

    pub(super) fn record_rows(&mut self, from: Vec<Option<usize>>, removed: Vec<(usize, Row)>) {
        self.record(|| Entry::Rows(from, removed));
    }
}

/// The struct an address names.
enum Place<'a> {
    Node(&'a mut NodeInst),
    Region(&'a mut RegionInst),
    Row(&'a mut Row),
}

fn locate<'a>(
    mut here: &'a mut [Child],
    path: &[&Step],
    #[cfg(test)] rows_compared: &mut usize,
) -> Place<'a> {
    let mut i = 0;
    loop {
        let child = here.iter_mut().find(|c| match (c, path[i]) {
            (Child::Node(n), Step::Node(v, _)) => n.view == *v,
            (Child::Region(r), Step::Region(id)) => r.region == *id,
            _ => false,
        });
        i += 1;
        match (
            child.expect("a recorded address names a retained struct"),
            path.get(i),
        ) {
            (Child::Node(n), None) => return Place::Node(n),
            (Child::Node(n), Some(_)) => here = &mut n.children,
            (Child::Region(r), None) => return Place::Region(r),
            (Child::Region(r), Some(step)) => {
                i += 1;
                here = match (&mut r.active, step) {
                    (Active::Arm { roots, .. }, Step::Arm) => roots,
                    (Active::Rows { rows, .. }, Step::Row(position, key, dup)) => {
                        let mut matches = |r: &Row| {
                            #[cfg(test)]
                            {
                                *rows_compared += 1;
                            }
                            r.dup == *dup && crate::compare::equal(&r.key, key) == Some(true)
                        };
                        // Undo can encounter the address after the old row order is restored.
                        let position = position
                            .filter(|&at| rows.get(at).is_some_and(&mut matches))
                            .or_else(|| rows.iter().position(matches))
                            .expect("a recorded row is retained");
                        let row = &mut rows[position];
                        if i == path.len() {
                            return Place::Row(row);
                        }
                        &mut row.roots
                    }
                    _ => unreachable!("a region's address steps into its arm or a row"),
                };
            }
        }
    }
}

/// The steps from the roots to the address at `at`.
fn path(log: &[(usize, Entry)], mut at: usize) -> Vec<&Step> {
    let mut path = Vec::new();
    while at != 0 {
        let Entry::Step(step) = &log[at].1 else {
            unreachable!("an address is a step")
        };
        path.push(step);
        at = log[at].0;
    }
    path.reverse();
    path
}

impl Turn {
    /// Empty, keeping its buffer for the next commit.
    fn clear(&mut self) {
        self.log.truncate(1);
        self.at = 0;
        (self.work, self.roots, self.seen, self.next) = (None, None, None, None);
        (self.tabs, self.lists) = (None, false);
    }
}

impl Ids {
    /// Before an update in the commit `turn` records.
    pub(crate) fn mark(&self, turn: &mut Turn) {
        turn.next.get_or_insert(self.next);
    }

    /// Forget the views the refused commit `turn` made, their sites and the
    /// panels among them, and put back the tab state it changed.
    pub(crate) fn undo(&mut self, turn: &mut Turn) {
        if let Some(next) = turn.next {
            for view in next + 1..=self.next {
                self.sites.remove(&view);
            }
            self.next = next;
            self.tabs.made.retain(|view| *view <= next);
        }
        if let Some(tabs) = turn.tabs.take() {
            self.tabs = *tabs;
        }
    }
}

impl Tree {
    /// A commit stood: the lists it touched record no more, and `turn` is
    /// empty for the next.
    pub fn commit(&mut self, turn: &mut Turn) {
        for (at, entry) in turn.log.iter().filter(|_| turn.lists) {
            if let Entry::List(_) = entry {
                if let Place::Node(n) = locate(
                    &mut self.children,
                    &path(&turn.log, *at),
                    #[cfg(test)]
                    &mut self.last_work.journal_rows_compared,
                ) {
                    n.collection_mut().expect("a list").stood();
                }
            }
        }
        turn.clear();
    }

    /// Undo a refused commit's record, newest first, leaving `turn` empty.
    pub fn undo(&mut self, turn: &mut Turn) {
        let (work, roots, seen) = (turn.work.take(), turn.roots.take(), turn.seen.take());
        let log = &mut turn.log;
        for k in (1..log.len()).rev() {
            let (at, entry) = match &mut log[k].1 {
                Entry::Step(Step::Node(_, saved @ Some(_))) => {
                    (k, Entry::Node(saved.take().unwrap()))
                }
                Entry::Step(_) => continue,
                _ => std::mem::replace(&mut log[k], (0, Entry::Step(Step::Root))),
            };
            let path = path(log, at);
            match entry {
                Entry::Slot(rows, slot, old) => {
                    let mut rows = rows.borrow_mut();
                    match old {
                        Some(v) => rows.insert(slot, v),
                        None => rows.remove(&slot),
                    };
                }
                entry => restore(
                    locate(
                        &mut self.children,
                        &path,
                        #[cfg(test)]
                        &mut 0,
                    ),
                    entry,
                ),
            }
        }
        self.last_work = work.unwrap_or(self.last_work);
        if let Some(roots) = roots {
            self.last_roots = roots;
        }
        if let Some(seen) = seen {
            self.seen = seen;
        }
        turn.clear();
    }

    /// Record the collection owning `target` (either directly or as an ancestor
    /// of an inner collection) in `turn` before mutating it outside `Update`.
    pub(crate) fn record_collection_in_turn(&mut self, turn: &mut Turn, target: ViewId) -> bool {
        if self.scroll_collection(target, None).is_none() {
            return false;
        }
        fn walk(children: &mut [Child], turn: &mut Turn, target: ViewId) -> bool {
            for child in children {
                match child {
                    Child::Node(node) => {
                        let parent = turn.at;
                        let mark = turn.log.len();
                        turn.log
                            .push((parent, Entry::Step(Step::Node(node.view, None))));
                        turn.at = mark;
                        let found = if let Some(collection) =
                            crate::instance::rare::list_mut(&mut node.rare)
                        {
                            if collection.owns_view(target) {
                                turn.lists = true;
                                turn.log.push((turn.at, Entry::List(collection.saved())));
                                true
                            } else {
                                walk(&mut node.children, turn, target)
                            }
                        } else {
                            walk(&mut node.children, turn, target)
                        };
                        turn.at = parent;
                        if found {
                            return true;
                        }
                        turn.log.truncate(mark);
                    }
                    Child::Region(region) => {
                        let parent = turn.at;
                        let mark = turn.log.len();
                        turn.log
                            .push((parent, Entry::Step(Step::Region(region.region))));
                        turn.at = mark;
                        let found = match &mut region.active {
                            Active::Arm { roots, .. } => {
                                let arm_parent = turn.at;
                                let arm_mark = turn.log.len();
                                turn.log.push((arm_parent, Entry::Step(Step::Arm)));
                                turn.at = arm_mark;
                                let hit = walk(roots, turn, target);
                                turn.at = arm_parent;
                                if !hit {
                                    turn.log.truncate(arm_mark);
                                }
                                hit
                            }
                            Active::Rows { rows, .. } => {
                                let mut hit = false;
                                for row in rows {
                                    let row_parent = turn.at;
                                    let row_mark = turn.log.len();
                                    let step = Step::Row(row.frame.index, row.key.clone(), row.dup);
                                    turn.log.push((row_parent, Entry::Step(step)));
                                    turn.at = row_mark;
                                    if walk(&mut row.roots, turn, target) {
                                        turn.at = row_parent;
                                        hit = true;
                                        break;
                                    }
                                    turn.at = row_parent;
                                    turn.log.truncate(row_mark);
                                }
                                hit
                            }
                        };
                        turn.at = parent;
                        if found {
                            return true;
                        }
                        turn.log.truncate(mark);
                    }
                }
            }
            false
        }
        walk(&mut self.children, turn, target)
    }
}

fn restore(place: Place<'_>, entry: Entry) {
    match (place, entry) {
        (Place::Node(n), Entry::Node(s)) => n.restore(s),
        (Place::Node(n), Entry::Last(slot, old)) => n.last[slot] = old,
        (Place::Node(n), Entry::Children(old)) => n.last_children = old,
        (Place::Node(n), Entry::Opened) => {
            n.children.clear();
            n.set_collection(None);
        }
        (Place::Node(n), Entry::List(saved)) => n.collection_mut().expect("a list").put_back(saved),
        (Place::Row(row), Entry::Frame(f)) => row.frame = *f,
        (Place::Region(r), Entry::Subject(s)) => r.subject = s,
        (Place::Region(r), entry) => match (&mut r.active, entry) {
            (Active::Arm { frame, .. }, Entry::Bound(b)) => frame.bound = b,
            (Active::Arm { arm, frame, roots }, Entry::Arm(saved)) => {
                (*arm, *frame, *roots) = *saved;
            }
            (Active::Rows { lookup, .. }, Entry::RowLookup(old)) => *lookup = old,
            (Active::Rows { rows, .. }, Entry::Tail(kept, mut removed)) => {
                rows.truncate(kept);
                rows.append(&mut removed);
            }
            (Active::Rows { rows, .. }, Entry::Rows(from, removed)) => {
                let mut old: Vec<Option<Row>> = Vec::new();
                old.resize_with(from.iter().flatten().count() + removed.len(), || None);
                for (row, from) in std::mem::take(rows).into_iter().zip(from) {
                    if let Some(i) = from {
                        old[i] = Some(row);
                    }
                }
                for (i, row) in removed {
                    old[i] = Some(row);
                }
                *rows = old.into_iter().map(|r| r.expect("every old row")).collect();
            }
            _ => unreachable!("a region's entry matches its kind"),
        },
        _ => unreachable!("an entry matches the struct its address names"),
    }
}
