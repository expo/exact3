//! A paged served collection's window between pages (LLP 1172.026 §1.2). Every function
//! here is reached through [`PageLinks`], which only a product with a paged collection
//! selects, so a product without one links none of it.
use super::answers::KeyPart;
use super::*;
use std::collections::HashMap;

/// Entries for a paged served collection: whether a page's answer fits, its application
/// to the window shown, the shown rows' index, and whether the window shown is the
/// store's at the settled head.
pub struct PageLinks {
    fits: fn(&OriginState, Head) -> Result<(), &'static str>,
    answer: PageAnswer,
    index: fn(&mut OriginState, Head, usize),
    exact: fn(&OriginState) -> bool,
}

type PageAnswer =
    fn(&mut OriginState, Head, bool, &[Value], bool, &mut Writes) -> (bool, &'static str);
type Writes = Vec<(SlotsId, Value)>;

impl PageLinks {
    /// The product entry for a paged served collection.
    pub const PAGED: Self = Self {
        fits: OriginState::page_fits,
        answer: OriginState::answer_page,
        index: OriginState::index_window,
        exact: OriginState::window_exact,
    };

    pub(super) fn fits(&self, state: &OriginState, head: Head) -> Result<(), &'static str> {
        (self.fits)(state, head)
    }

    /// Apply a committed page's answer: its writes, and whether a read is owed and the
    /// journal word.
    pub(super) fn answer(
        &self,
        state: &mut OriginState,
        (head, more, rows): (Head, bool, &[Value]),
        shown_current: bool,
        writes: &mut Writes,
    ) -> (bool, &'static str) {
        (self.answer)(state, head, more, rows, shown_current, writes)
    }

    pub(super) fn index(&self, state: &mut OriginState, head: Head, asked: usize) {
        (self.index)(state, head, asked)
    }

    pub(super) fn exact(&self, state: &OriginState) -> bool {
        (self.exact)(state)
    }
}

/// What a committed page did to the window shown: nothing it shows, an edit of rows it
/// shows in place, or a change only a read of the window can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageWindow {
    /// The page changed no row shown: nothing is read or published for it.
    Unchanged,
    /// The page edited or added rows shown, in place.
    Delta,
    /// A read of the window at the page's head shows it.
    Reset,
}

/// The defect a paging check is seeded with (tests only).
#[cfg(debug_assertions)]
#[doc(hidden)]
#[allow(missing_docs)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum PageSeed {
    #[default]
    None,
    /// A page that edits the window shows it by folding the whole window again.
    Refold,
    /// A page that changes nothing shown is published all the same.
    Publishes,
    /// A page's answer at the head shown is refused.
    StrictHead,
    /// An exact page with more to come leaves `current` as it was, unrestored.
    Strands,
    /// A paged load's final answer by head leaves `current` set while its read is out.
    KeepsCurrent,
}

/// One part of a shown row's identity, owned: text, an exact integer of a served key, or
/// the bits of a number key.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Part {
    Text(Box<str>),
    Number(i64),
    Bits(u64),
}

/// A shown row's identity: its key's one or two parts.
pub(super) type Identity = (Part, Option<Part>);

/// A paged collection's window, as its entries keep it between pages: made by the first
/// window they index.
#[derive(Default)]
pub(super) struct Paged {
    /// The head and the read limit at which the base is the store's window, if it is.
    exact: Option<(u64, usize)>,
    /// In served order, each shown row's slot in the base, by its identity. A window in
    /// key order is searched by key instead.
    slots: HashMap<Identity, usize>,
}

/// Where a row of a page goes in a window ordered by its keys.
enum Place {
    At(usize),
    Before(usize),
}

impl OriginState {
    /// A page's answer fits only while a page is out, at or past the head shown: one
    /// writer holds the directory, so a head at the one shown is a page the store already
    /// held (a retry's answer, after a relaunch) or one a window read while it was out.
    fn page_fits(&self, head: Head) -> Result<(), &'static str> {
        #[cfg(debug_assertions)]
        let strict = self.page_seed == PageSeed::StrictHead;
        #[cfg(not(debug_assertions))]
        let strict = false;
        if self.ask != Ask::Replacing {
            Err("no page of the source's rows is out")
        } else if head.last_op.is_some() {
            Err("a source's head names no operation")
        } else if self
            .head
            .is_none_or(|h| head.seq < h.seq || strict && head.seq == h.seq)
        {
            Err("a page's commit follows the head the collection stands at")
        } else {
            Ok(())
        }
    }

    /// Whether the base is the store's window at the settled head, read with the limit
    /// shown, and no read is live.
    fn window_exact(&self) -> bool {
        let paged = self
            .paged
            .as_deref()
            .and_then(|p| p.downcast_ref::<Paged>());
        let shown = self.head.map(|head| (head.seq, self.limit));
        paged.is_some_and(|paged| paged.exact.is_some() && paged.exact == shown)
            && self.reading.is_none()
    }

    /// A committed page applied to the window shown. A page over an exact window keeps
    /// `current`, whether or not more pages come; one that needs a read clears it until
    /// the read shows the store's window.
    fn answer_page(
        &mut self,
        head: Head,
        more: bool,
        rows: &[Value],
        shown_current: bool,
        writes: &mut Writes,
    ) -> (bool, &'static str) {
        let decl = &self.declaration;
        let (pending, current, failure) = (decl.pending, decl.current, decl.failure);
        let window = self.apply_page_window(head, rows);
        self.head = Some(head);
        let exact = window != PageWindow::Reset;
        match window {
            PageWindow::Reset if shown_current => writes.push((current, Value::Bool(false))),
            PageWindow::Delta => writes.push(self.page_list()),
            _ => {}
        }
        #[cfg(debug_assertions)]
        let strands = self.page_seed == PageSeed::Strands;
        #[cfg(not(debug_assertions))]
        let strands = false;
        if more {
            // The next page is asked only now: `pending` stays set.
            self.ask = Ask::Out;
            self.fence = self.reads;
            if exact && !shown_current && !self.read_failed && !strands {
                writes.push((current, Value::Bool(true)));
            }
            return (!exact, "collection page committed");
        }
        if !exact {
            self.ask = Ask::Landed(head.seq);
            self.fence = self.reads;
            return (true, "collection served");
        }
        // The window shown is the store's at the load's last head: the load settles here,
        // with no read.
        writes.push((pending, Value::Bool(false)));
        writes.push((failure, Value::Option(None)));
        if !shown_current {
            writes.push((current, Value::Bool(true)));
        }
        self.ask = Ask::None;
        self.retake = Retake::None;
        self.read_failed = false;
        (false, "collection served")
    }

    /// The window slot's list after a page edited the window in place. A list value is
    /// one shared slice that no publication changes in place, so the list holds a new
    /// reference to each row shown, counted as copied, as every window publication is.
    fn page_list(&mut self) -> (SlotsId, Value) {
        #[cfg(debug_assertions)]
        if self.page_seed == PageSeed::Refold {
            return self.refold();
        }
        self.count(|c| c.updates += 1);
        (self.window, self.presented_value())
    }

    /// The identity of `row` as the window keys it.
    fn identity(&self, row: &Value) -> Option<Identity> {
        if self.window_links.is_some() {
            let part = |part: KeyPart<'_>| match part {
                KeyPart::Text(text) => Part::Text(text.into()),
                KeyPart::Number(n) => Part::Number(n),
            };
            let (first, second) = self.window_key()(row)?;
            return Some((part(first), second.map(part)));
        }
        Some(match self.row_key(row)? {
            RowKey::Text(text) => (Part::Text(text.into()), None),
            RowKey::Number(n) => (Part::Bits(n.to_bits()), None),
        })
    }

    /// Where `row` goes in the base, ordered by its keys: at a shown row with its key, or
    /// before the first shown row past it. A search of the shown rows, counted as probes.
    fn place(&self, row: &Value) -> Option<Place> {
        let rows = &self.base.rows;
        let mut probes = 0;
        let found = if self.window_links.is_some() {
            let key = self.window_key();
            let wanted = key(row)?;
            let at = rows.partition_point(|shown| {
                probes += 1;
                key(shown).is_some_and(|shown| shown < wanted)
            });
            let same = rows.get(at).and_then(&key) == Some(wanted);
            (at, same)
        } else {
            let wanted = self.row_key(row)?;
            let at = rows.partition_point(|shown| {
                probes += 1;
                self.row_key(shown).is_some_and(|shown| shown < wanted)
            });
            let same = rows.get(at).and_then(|shown| self.row_key(shown)) == Some(wanted);
            (at, same)
        };
        self.count(|c| c.probes += probes);
        Some(match found {
            (at, true) => Place::At(at),
            (at, false) => Place::Before(at),
        })
    }

    /// Apply a committed page's `rows` to the window shown (LLP 1172.026 §1.2), where the
    /// base is the store's window at the head before this page. A shown row is edited in
    /// place. In served order a new key ranks after every row the store holds: it fills a
    /// window that is not full and is off a full one. In key order a new key is inserted
    /// at its place, and the last row leaves a window that was full; a key past a full
    /// window is off it. A page at the head shown is one the store already held: nothing
    /// changes. Anything else is shown by a read. Work is one lookup a row, and two copies
    /// (base and presented run) a row edited or added; a row inserted in key order moves
    /// the rows after it by one slot, counted as shifts.
    #[inline(never)]
    fn apply_page_window(&mut self, head: Head, rows: &[Value]) -> PageWindow {
        let prior = self.head.map(|head| head.seq);
        let exact = self.window_exact()
            && self.projected.is_none()
            && self.presented.rows.len() == self.base.rows.len()
            && self.admitted.iter().all(|edit| edit.covered);
        let reset = |state: &mut Self| {
            let paged = state.paged.as_deref_mut();
            if let Some(paged) = paged.and_then(|paged| paged.downcast_mut::<Paged>()) {
                paged.exact = None;
            }
            PageWindow::Reset
        };
        if !exact {
            return reset(self);
        }
        if prior == Some(head.seq) {
            return PageWindow::Unchanged;
        }
        // A row with no key is shown by a read of the store's window.
        let keyed = |state: &Self, row: &Value| match state.window_links {
            Some(_) => state.window_key()(row).is_some(),
            None => state.row_key(row).is_some(),
        };
        if prior.and_then(|prior| prior.checked_add(1)) != Some(head.seq)
            || !rows.iter().all(|row| keyed(self, row))
        {
            return reset(self);
        }
        let served = self.declaration.is_in_served_order();
        let mut paged = (self.paged.take())
            .and_then(|paged| paged.downcast::<Paged>().ok())
            .expect("an exact window is indexed");
        let (mut changed, mut entering, mut shifted) = (0, 0, 0);
        for row in rows {
            self.count(|c| c.diffed += 1);
            let at = match served {
                true => {
                    let identity = self.identity(row).expect("keyed");
                    match paged.slots.get(&identity) {
                        Some(&slot) => Place::At(slot),
                        None if self.base.rows.len() < self.limit => {
                            paged.slots.insert(identity, self.base.rows.len());
                            Place::Before(self.base.rows.len())
                        }
                        None => continue,
                    }
                }
                false => self.place(row).expect("keyed"),
            };
            match at {
                Place::At(slot) => {
                    if !exact_core_eval::equivalent(&self.base.rows[slot], row) {
                        self.base.rows[slot] = row.clone();
                        self.presented.rows[slot] = row.clone();
                        changed += 1;
                    }
                }
                Place::Before(at) if at >= self.limit => {}
                Place::Before(at) => {
                    shifted += self.base.rows.len() - at;
                    self.base.rows.insert(at, row.clone());
                    self.presented.rows.insert(at, row.clone());
                    entering += 1;
                    if self.base.rows.len() > self.limit {
                        self.base.rows.pop();
                        self.presented.rows.pop();
                        self.count(|c| c.leaving += 1);
                    }
                }
            }
        }
        if !served {
            let shape = self.shape();
            shape.reframe(&mut self.base, self.limit);
            shape.reframe(&mut self.presented, self.limit);
        }
        paged.exact = Some((head.seq, self.limit));
        self.paged = Some(paged);
        self.count(|c| {
            c.changed += changed;
            c.entering += entering;
            c.copied += 2 * (changed + entering);
            c.shifts += 2 * shifted;
        });
        if changed + entering == 0 {
            PageWindow::Unchanged
        } else {
            PageWindow::Delta
        }
    }

    /// Index the rows of a window read at `head` with limit `asked`, which the base now
    /// holds as the store's window there. Only a window in served order keeps slots.
    #[inline(never)]
    fn index_window(&mut self, head: Head, asked: usize) {
        let paged = self
            .paged
            .take()
            .and_then(|paged| paged.downcast::<Paged>().ok());
        let mut paged = paged.unwrap_or_default();
        paged.slots.clear();
        if self.declaration.is_in_served_order() {
            for (slot, row) in self.base.rows.iter().enumerate() {
                if let Some(identity) = self.identity(row) {
                    paged.slots.insert(identity, slot);
                }
            }
        }
        paged.exact = Some((head.seq, asked));
        self.paged = Some(paged);
    }
}
