//! Answers: whether a port answer fits the outstanding work, and its application and
//! projection (LLP 1172.026.006 §4–6).
use super::*;
use std::collections::{HashMap, HashSet};

impl OriginState {
    /// Whether `answer` answers the work outstanding, checked before the door spends its
    /// capability: an open's head names an operation exactly when its sequence is past
    /// zero; an edit's answer names the posted operation and a commit's head follows the
    /// settled head, and a refusal names no edit a window already holds; a window answers
    /// the live read with at most the rows it asked for in the declared order, at
    /// the settled head or, while the posted edit's reply is held, at its successor (one
    /// writer holds the directory, so that head holds the posted edit and nothing else).
    /// After a reconciliation every answer is refused. The door checks this once, before
    /// it spends the capability; [`Runner::origin_answer`] takes the answer as checked.
    #[inline]
    pub fn fits(&self, answer: &OriginAnswer) -> Result<(), &'static str> {
        if self.phase == Phase::Reconciling {
            return Err("the collection needs reconciliation: reopen it");
        }
        let posted = self.posted_edit();
        let successor = |head: &Head| {
            posted.is_some_and(|edit| {
                self.head.and_then(|h| h.seq.checked_add(1)) == Some(head.seq)
                    && head.last_op == Some(edit.op)
            })
        };
        // One pass over the keys, allocating nothing.
        let ascending = |rows: &[Value]| {
            let mut last: Option<RowKey<'_>> = None;
            let mut visited = 0;
            let ascending = rows.iter().all(|row| {
                visited += 1;
                let key = self.row_key(row);
                let fits = key.is_some() && (last.is_none() || last < key);
                last = key;
                fits
            });
            self.count(|c| c.validated += visited);
            ascending
        };
        let limit = self.reading.map_or(0, |(_, limit)| limit);
        let served = self.declaration.authority == SERVED;
        match answer {
            OriginAnswer::Sourced | OriginAnswer::Served(Err(_))
                if !matches!(self.ask, Ask::Out | Ask::Replacing) =>
            {
                Err("no source request is out")
            }
            OriginAnswer::Sourced if self.ask != Ask::Out => Err("the source already answered"),
            OriginAnswer::Served(Ok(_)) if self.ask != Ask::Replacing => {
                Err("no replace of the source's rows is out")
            }
            OriginAnswer::Served(Ok(head)) if head.last_op.is_some() => {
                Err("a source's head names no operation")
            }
            // One writer holds the directory: a head a window read while the replace was out
            // is that replace's commit, so its confirmation at that head fits.
            OriginAnswer::Served(Ok(head)) if self.head.is_none_or(|h| head.seq < h.seq) => {
                Err("a source's commit follows the head the collection opened at")
            }
            OriginAnswer::Paged { head, .. } => match self.page_links {
                Some(links) => links.fits(self, *head),
                None => Err("the collection is not paged"),
            },
            OriginAnswer::Opened(_) if self.phase != Phase::Opening => {
                Err("the collection is already open")
            }
            OriginAnswer::Opened(Ok(head)) if served && head.last_op.is_some() => {
                Err("a source's head names no operation")
            }
            OriginAnswer::Opened(Ok(head))
                if !served && (head.seq == 0) != head.last_op.is_none() =>
            {
                Err("an open head names an operation exactly when its sequence is past zero")
            }
            OriginAnswer::Committed { op, .. }
            | OriginAnswer::Refused { op, .. }
            | OriginAnswer::Reconcile { op }
                if posted.map(|edit| edit.op) != Some(*op) =>
            {
                Err("the answer names no posted edit")
            }
            OriginAnswer::Committed { op, head }
                if self.head.and_then(|h| h.seq.checked_add(1)) != Some(head.seq)
                    || head.last_op != Some(*op) =>
            {
                Err("the committed head does not follow the settled head")
            }
            OriginAnswer::Refused { .. } if posted.is_some_and(|edit| edit.covered) => {
                Err("a window past the edit's stamped head holds it: the port committed it")
            }
            OriginAnswer::Window { read, .. }
                if self.reading.map(|(live, _)| live) != Some(*read) =>
            {
                Err("the window answers no live read")
            }
            OriginAnswer::Window {
                rows: Ok((head, rows)),
                ..
            } => {
                // A served head names no operation: a window past the settled one shows a
                // replace this session could not confirm, and is the store's.
                let later = served && self.head.is_some_and(|h| head.seq > h.seq);
                if self.head != Some(*head) && !successor(head) && !later {
                    Err("the window is neither at the settled head nor at the posted edit's successor")
                } else if rows.len() > limit {
                    Err("the window holds more rows than its read asked for")
                } else if let Some((order, links)) = self.projected {
                    (links.validate)(self, rows, order)
                } else if let Some(links) = self.window_links {
                    (links.validate)(self, rows)
                } else if !ascending(rows) {
                    Err("the window's keys are not strictly ascending")
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }

    #[inline(never)]
    pub(super) fn projected_window_fits(
        &self,
        rows: &[Value],
        order: Order,
    ) -> Result<(), &'static str> {
        let mut keys = std::collections::BTreeSet::new();
        let mut last = None;
        let mut visited = 0;
        let fits = rows.iter().all(|row| {
            visited += 1;
            let Some(position) = order.position(row, self.key_index) else {
                return false;
            };
            let fits = keys.insert(position.1)
                && last.is_none_or(|last| order.compare(last, position).is_lt());
            last = Some(position);
            fits
        });
        self.count(|c| c.validated += visited);
        fits.then_some(())
            .ok_or("the window repeats a key or misorders the declared projection")
    }

    /// The window's rows as the base. A row whose key and contents equal the row the list
    /// holds for that key, in the base or in an edit this window holds, keeps that row's
    /// object, so the keyed region keys and binds only the rows that entered or changed.
    /// Rows past its last may exist when it filled the limit its read asked for.
    #[inline]
    pub(super) fn based(&self, head: Head, incoming: &[Value]) -> Run {
        if let Some(links) = self.window_links {
            return (links.base)(self, incoming);
        }
        // Each row the projection traverses is counted where it is visited.
        let visited = std::cell::Cell::new(0);
        // A served number key is held by its bits: one collection's keys share a kind.
        let key_of = |row: &Value| {
            visited.set(visited.get() + 1);
            self.row_key(row).map(|key| match key {
                RowKey::Text(text) => text.to_owned(),
                RowKey::Number(n) => n.to_bits().to_string(),
            })
        };
        let copied = std::cell::Cell::new(self.base.rows.len());
        let mut old: BTreeMap<String, Value> = (self.base.rows.iter())
            .filter_map(|row| key_of(row).map(|key| (key, row.clone())))
            .collect();
        let held = (self.admitted.iter())
            .filter(|e| !e.covered && e.posted.is_some_and(|stamped| head.seq > stamped.seq));
        for step in held.flat_map(|e| &e.steps) {
            match step {
                Step::Add(row) | Step::Put(row) => {
                    if let Some(key) = key_of(row) {
                        copied.set(copied.get() + 1);
                        old.insert(key, row.clone());
                    }
                }
                Step::Set(key, fields, made) => {
                    if let Some(row) = old.get_mut(key) {
                        copied.set(copied.get() + 1);
                        // The fold applied this step to this same row object and kept
                        // the row it made: the one shown, or the one a later pending
                        // step was folded over, so that step keeps the row it made too.
                        *row = made.merged(row, fields);
                    }
                }
                Step::Remove(key) => {
                    old.remove(key);
                }
            }
        }
        let (mut entering, mut changed) = (0, 0);
        let rows: Vec<Value> = incoming
            .iter()
            .map(|row| match key_of(row).and_then(|key| old.remove(&key)) {
                Some(kept) if crate::compare::equivalent(&kept, row) => kept,
                Some(_) => {
                    changed += 1;
                    row.clone()
                }
                None => {
                    entering += 1;
                    row.clone()
                }
            })
            .collect();
        let leaving = old.len();
        let asked = self.reading.map_or(self.limit, |(_, asked)| asked);
        let cutoff =
            usize::from(self.projected.is_some() && !rows.is_empty() && rows.len() >= asked);
        self.count(|c| {
            c.diffed += visited.get();
            c.copied += copied.get() + rows.len() + cutoff;
            c.read_rows += incoming.len();
            c.entering += entering;
            c.changed += changed;
            c.leaving += leaving;
        });
        if let Some((_, links)) = self.projected {
            (links.repair)(self, head, rows, asked, old)
        } else {
            self.shape().base(rows, asked)
        }
    }

    #[inline(never)]
    pub(super) fn projected_base(
        &self,
        head: Head,
        rows: Vec<Value>,
        asked: usize,
        mut outside: BTreeMap<String, Value>,
    ) -> Run {
        let keep_tail = rows.len() >= asked && !outside.is_empty();
        let mut base = Shape::projected_base(rows, asked);
        if keep_tail {
            let shape = self.shape();
            let uncovered = self.admitted.iter().filter(|edit| {
                !edit.covered && edit.posted.is_none_or(|stamp| head.seq <= stamp.seq)
            });
            for step in uncovered.flat_map(|edit| &edit.steps) {
                let key = match step {
                    Step::Add(row) => shape.key_of(row),
                    Step::Set(key, ..) => key,
                    Step::Put(_) | Step::Remove(_) => continue,
                };
                self.count(|c| c.diffed += 1);
                base.rows.extend(outside.remove(key));
            }
        }
        base
    }

    /// Whether an admitted edit without an outcome names the write whose result is `result`.
    #[inline]
    fn names_waiting(&self, result: SlotsId) -> bool {
        (self.admitted.iter())
            .filter(|e| !e.committed)
            .any(|e| e.named.iter().any(|&(_, r, _)| r == result))
    }

    /// The index of the posted edit, which has no outcome yet.
    #[inline]
    fn posted_at(&self) -> Option<usize> {
        (self.admitted.iter()).position(|e| e.posted.is_some() && !e.committed)
    }
}

// A served key has one or two text or exact integer fields. Using the integer
// value also gives negative zero the identity of zero.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum KeyPart<'a> {
    Text(&'a str),
    Number(i64),
}

impl WindowLinks {
    /// The registry entry for a collection with composite keys or served positions.
    pub const EXTENDED: Self = Self {
        validate: OriginState::validate_extended,
        base: OriginState::base_extended,
    };
}

impl OriginState {
    pub(super) fn window_key(
        &self,
    ) -> impl for<'a> Fn(&'a Value) -> Option<(KeyPart<'a>, Option<KeyPart<'a>>)> {
        let first = self.key_index;
        let start = self.declaration.key.0 as usize - first;
        let second = self
            .declaration
            .served
            .as_ref()
            .and_then(|part| part.second_key)
            .map(|field| field.0 as usize - start);
        move |row| {
            let Value::Record(fields) = row else {
                return None;
            };
            let part = |slot| match fields.get(slot)? {
                Value::Number(n) if n.fract() == 0.0 && n.abs() < (1u64 << 53) as f64 => {
                    Some(KeyPart::Number(*n as i64))
                }
                Value::Int(n) if exact_plan::numeric::is_i53(*n) => Some(KeyPart::Number(*n)),
                field => field.as_str().map(KeyPart::Text),
            };
            let second = match second {
                Some(slot) => Some(part(slot)?),
                None => None,
            };
            Some((part(first)?, second))
        }
    }

    fn validate_extended(&self, rows: &[Value]) -> Result<(), &'static str> {
        let key = self.window_key();
        let served = self.declaration.is_in_served_order();
        let mut last = None;
        let mut seen = HashSet::new();
        let mut visited = 0;
        let valid = rows.iter().all(|row| {
            visited += 1;
            key(row).is_some_and(|key| {
                if served {
                    seen.insert(key)
                } else {
                    last.replace(key).is_none_or(|prior| prior < key)
                }
            })
        });
        if cfg!(any(test, debug_assertions)) {
            self.count(|c| c.validated += visited);
        }
        if valid {
            Ok(())
        } else if served {
            Err("the served window must hold distinct row keys")
        } else {
            Err("the window's keys are not strictly ascending")
        }
    }

    fn base_extended(&self, incoming: &[Value]) -> Run {
        // Served collections admit no edits. Match by identity and keep incoming
        // order, which the port checked before dropping the served positions.
        let key = self.window_key();
        let mut visited = 0;
        let mut old: HashMap<_, _> = self
            .base
            .rows
            .iter()
            .map(|row| {
                visited += 1;
                (key(row), row)
            })
            .collect();
        let (mut entering, mut changed) = (0, 0);
        let rows = incoming
            .iter()
            .map(|row| {
                visited += 1;
                match old.remove(&key(row)) {
                    Some(kept) if crate::compare::equivalent(kept, row) => kept.clone(),
                    Some(_) => {
                        changed += 1;
                        row.clone()
                    }
                    None => {
                        entering += 1;
                        row.clone()
                    }
                }
            })
            .collect();
        if cfg!(any(test, debug_assertions)) {
            self.count(|c| {
                c.diffed += visited;
                c.copied += incoming.len();
                c.read_rows += incoming.len();
                c.entering += entering;
                c.changed += changed;
                c.leaving += old.len();
            });
        }
        // Only origin edits need a frontier for deciding where a point can be folded.
        Run::whole(rows)
    }

    /// Runner-independent port answer transition: updates phase, head, base/fold, work, and
    /// owed slot writes. Returns `(should_publish, journal_line, what)`.
    #[inline]
    pub fn apply_answer_pure(
        &mut self,
        answer: OriginAnswer,
        shown_current: bool,
    ) -> (bool, Option<String>, &'static str) {
        let decl = &self.declaration;
        let (pending, current, failure) = (decl.pending, decl.current, decl.failure);
        let mut writes: Vec<(SlotsId, Value)> = Vec::new();
        let mut read = false;
        let mut journal = None;
        let based = match &answer {
            OriginAnswer::Window {
                rows: Ok((head, rows)),
                ..
            } => Some(self.based(*head, rows)),
            _ => None,
        };
        #[cfg(test)]
        let kept = self.kept_current;
        #[cfg(not(test))]
        let kept = false;
        let asked = !matches!(self.ask, Ask::None);
        let served = self.declaration.authority == SERVED;
        #[cfg(test)]
        let retakes = served && !self.no_retake;
        #[cfg(not(test))]
        let retakes = served;
        let paged = matches!(answer, OriginAnswer::Paged { .. })
            || matches!(answer, OriginAnswer::Sourced) && self.page_links.is_some();
        let succeeded = matches!(
            answer,
            OriginAnswer::Opened(Ok(_))
                | OriginAnswer::Committed { .. }
                | OriginAnswer::Served(Ok(_))
                | OriginAnswer::Paged { .. }
        );
        let what = match answer {
            OriginAnswer::Opened(Ok(head)) => {
                self.head = Some(head);
                self.phase = Phase::Reading;
                read = true;
                "collection opened"
            }
            OriginAnswer::Opened(Err(why)) => {
                writes.push((pending, Value::Bool(false)));
                writes.push((failure, refusal_value(&why)));
                self.phase = Phase::Failed;
                "collection open refused"
            }
            OriginAnswer::Committed { head, .. } => {
                let at = self.posted_at().expect("fits");
                let edit = &mut self.admitted[at];
                edit.committed = true;
                let named = edit.named.clone();
                if edit.covered {
                    self.admitted.remove(at);
                } else {
                    read = true;
                }
                for (pending, result, _) in named {
                    if !self.names_waiting(result) {
                        writes.push((pending, Value::Bool(false)));
                    }
                }
                self.head = Some(head);
                self.post_next();
                "collection edit committed"
            }
            OriginAnswer::Refused { why, .. } => {
                let at = self.posted_at().expect("fits");
                let named = self.admitted.remove(at).named;
                self.rollbacks_owed += 1;
                writes.push(self.refold());
                self.post_next();
                if named.is_empty() {
                    journal = Some(format!(
                        "write to {} refused ({}): {}",
                        self.declaration.name, why.reason, why.message
                    ));
                }
                for (pending, result, attempt) in named {
                    if !self.names_waiting(result) {
                        writes.push((pending, Value::Bool(false)));
                    }
                    if self.attempts.get(&result.0) == Some(&attempt) {
                        writes.push((result, refusal_value(&why)));
                    }
                }
                "collection edit refused"
            }
            OriginAnswer::Reconcile { .. } => {
                writes.push((
                    failure,
                    failure_value(
                        RECOVERY,
                        "reopen and reconcile the pending operation",
                        "RecoveryRequired",
                    ),
                ));
                self.phase = Phase::Reconciling;
                "collection edit needs reconciliation"
            }
            OriginAnswer::Window { rows: Err(why), .. } => {
                self.reading = None;
                if !matches!(self.ask, Ask::Out | Ask::Replacing) {
                    writes.push((pending, Value::Bool(false)));
                    self.ask = Ask::None;
                }
                writes.push((current, Value::Bool(false)));
                writes.push((failure, refusal_value(&why)));
                self.read_failed = true;
                self.phase = Phase::Failed;
                if retakes {
                    self.retake = Retake::Owed;
                }
                "collection window refused"
            }
            OriginAnswer::Sourced => {
                self.ask = Ask::Replacing;
                self.fence = self.reads;
                let exact = self.page_links.is_some_and(|links| links.exact(self));
                let kept = kept || exact;
                if !kept {
                    writes.push((current, Value::Bool(false)));
                }
                "collection source answered"
            }
            OriginAnswer::Served(Ok(head)) => {
                #[cfg(test)]
                let keeps = self.page_seed == super::PageSeed::KeepsCurrent;
                #[cfg(not(test))]
                let keeps = false;
                if self.page_links.is_some() && !keeps {
                    writes.push((current, Value::Bool(false)));
                }
                self.head = Some(head);
                self.ask = Ask::Landed(head.seq);
                self.fence = self.reads;
                read = true;
                "collection served"
            }
            OriginAnswer::Paged { head, more, rows } => {
                let links = self.page_links.expect("fits");
                let page = (head, more, &rows[..]);
                let (owed, what) = links.answer(self, page, shown_current, &mut writes);
                read = owed;
                what
            }
            OriginAnswer::Served(Err(why)) => {
                let released = self.ask == Ask::Replacing;
                let unstored = released && why.code != RECOVERY;
                read = unstored;
                self.unshown_refusal = unstored;
                if released && self.page_links.is_some() {
                    writes.push((current, Value::Bool(false)));
                }
                self.ask = Ask::None;
                if released {
                    self.fence = self.reads;
                }
                writes.push((pending, Value::Bool(false)));
                if why.code == RECOVERY && retakes {
                    self.retake = Retake::Owed;
                }
                writes.push((failure, refusal_value(&why)));
                self.read_failed = false;
                "collection source refused"
            }
            OriginAnswer::Window {
                rows: Ok((head, _)),
                read,
            } => {
                let asked = self.reading.map_or(self.limit, |(_, asked)| asked);
                self.reading = None;
                if served && self.head.is_none_or(|h| head.seq > h.seq) {
                    self.head = Some(head);
                }
                for edit in &mut self.admitted {
                    edit.covered |= edit.posted.is_some_and(|stamped| head.seq > stamped.seq);
                }
                self.admitted
                    .retain(|edit| !(edit.covered && edit.committed));
                self.base = based.expect("a window");
                if let Some(links) = self.page_links {
                    links.index(self, head, asked);
                }
                writes.push(self.refold());
                let (settles, shows) = match self.ask {
                    Ask::None => (self.first_window, true),
                    Ask::Out => (false, true),
                    Ask::Replacing => (false, false),
                    Ask::Landed(seq) => (head.seq >= seq, head.seq >= seq),
                };
                if settles {
                    writes.push((pending, Value::Bool(false)));
                    if matches!(self.ask, Ask::Landed(_)) {
                        writes.push((failure, Value::Option(None)));
                    }
                    self.ask = Ask::None;
                }
                #[cfg(test)]
                let fenced = read <= self.fence && !self.unfenced;
                #[cfg(not(test))]
                let fenced = read <= self.fence;
                if shows && !fenced && !shown_current {
                    writes.push((current, Value::Bool(true)));
                }
                if shows && !fenced && self.retake != Retake::None {
                    if std::mem::take(&mut self.read_failed) {
                        writes.push((failure, Value::Option(None)));
                    }
                    self.retake = Retake::None;
                }
                if self.first_window {
                    self.owed_opens = true;
                }
                "collection window presented"
            }
        };
        debug_assert!(self.fold_holds(), "an answer keeps fold(base, edits)");
        let retaken = succeeded && self.retake == Retake::Owed;
        #[cfg(test)]
        let paged = paged && self.page_seed != super::PageSeed::Publishes;
        if paged && writes.is_empty() && self.owed.is_empty() && !read && !retaken {
            return (false, None, what);
        }
        self.settled |= asked && self.ask == Ask::None;
        self.owe(writes);
        if read || retaken {
            self.demand_read();
        }
        if retaken {
            self.retake = Retake::Taken(self.reads);
        }
        (true, journal, what)
    }

    /// Take owed slot writes for one publication attempt, incrementing the publication count.
    #[inline]
    pub fn begin_publish(&mut self) -> Vec<(SlotsId, Value)> {
        self.count(|c| c.publications += 1);
        std::mem::take(&mut self.owed)
    }

    /// Conclude a publication attempt. On refusal (`stood == false`), restores remaining owed
    /// slots and returns any port-fact slot writes that must stand through rollback.
    #[inline]
    pub fn conclude_publish(
        &mut self,
        owed: Vec<(SlotsId, Value)>,
        stood: bool,
        mark_refused: bool,
    ) -> Vec<(SlotsId, Value)> {
        if mark_refused {
            self.refused_publication = !stood;
        }
        if !stood {
            let decl = &self.declaration;
            #[cfg(test)]
            let kept = self.kept_current;
            #[cfg(not(test))]
            let kept = false;
            let settled = std::mem::take(&mut self.settled);
            let fact = |(slot, value): &(SlotsId, Value)| {
                let cleared =
                    (*slot == decl.pending && settled) || (*slot == decl.current && !kept);
                (cleared && matches!(value, Value::Bool(false)))
                    || (*slot == decl.failure && settled)
            };
            let (facts, remaining): (Vec<_>, Vec<_>) = owed.into_iter().partition(fact);
            let newer = std::mem::replace(&mut self.owed, remaining);
            self.owe(newer);
            facts
        } else {
            self.settled = false;
            self.unshown_refusal = false;
            if std::mem::take(&mut self.owed_opens) {
                self.first_window = false;
                self.phase = Phase::Open;
            }
            if self.owed.is_empty() {
                self.rollbacks_owed = 0;
            }
            Vec::new()
        }
    }
}

impl<D: DataSource> Runner<D> {
    /// Apply a port answer (LLP 1172.026.006 §4–6): the port's facts at once, its
    /// projection in its own turn, owed until a turn that carries it stands. The door
    /// checked it with [`OriginState::fits`] before spending its capability; an answer that
    /// does not fit is refused there and changes nothing.
    #[doc(hidden)]
    pub fn origin_answer(&mut self, answer: OriginAnswer) -> Result<CommitReceipt, RunnerError> {
        let refuse = |why: &str| RunnerError::Data {
            resource: "collection".into(),
            error: DataError::Unavailable(why.into()),
        };
        let Some(state) = self.origin() else {
            return Err(refuse("this runner has no collection"));
        };
        let current = state.declaration.current;
        let shown_current = matches!(self.slots[current.0 as usize], Value::Bool(true));
        let state = self.origin_mut().expect("present");
        let (should_publish, journal, what) = state.apply_answer_pure(answer, shown_current);
        if !should_publish {
            return Ok(CommitReceipt::default());
        }
        let result = self.publish_owed(what, journal);
        let stood = result
            .as_ref()
            .map_or_else(RunnerError::committed, |_| true);
        self.arm_next(stood);
        result
    }

    /// One turn that publishes everything owed; if it is refused, all of it stays owed.
    /// A publication whose document advanced stands, whatever failed after it.
    pub(super) fn publish_owed(
        &mut self,
        what: &str,
        journal: Option<String>,
    ) -> Result<CommitReceipt, RunnerError> {
        let reads = self.begin_projection_reads();
        let state = self.origin_mut().expect("present");
        state.projection_reads = reads;
        state.count(|c| c.publications += 1);
        let owed = std::mem::take(&mut state.owed);
        let checkpoint = self.checkpoint();
        for (slot, value) in &owed {
            self.slots[slot.0 as usize] = value.clone();
        }
        if let Some(line) = journal {
            self.log(line);
        }
        let result = self
            .settle(false)
            .and_then(|_| self.gate_step())
            .and_then(|_| self.update());
        let stood = self.conclude(checkpoint, &result);
        self.log_outcome(what, &result);
        let reads = self.origin_mut().expect("present").projection_reads.take();
        let status = reads
            .filter(|_| !stood)
            .and_then(|reads| self.kept_reply_status(*reads))
            .map(Box::new);
        let state = self.origin_mut().expect("present");
        state.reply_status = status;
        if !stood {
            // What the port settled is a fact of the request, not of the view, as a one-shot
            // reply whose commit is refused is let go (`Runner::fulfill`): `pending` and
            // `current` cleared, and the settled request's failure, stand through the
            // rollback of the turn that failed to show them, and a later turn shows them.
            // The rest stays owed.
            let decl = &state.declaration;
            #[cfg(test)]
            let kept = state.kept_current;
            #[cfg(not(test))]
            let kept = false;
            let settled = std::mem::take(&mut state.settled);
            let fact = |(slot, value): &(SlotsId, Value)| {
                let cleared =
                    (*slot == decl.pending && settled) || (*slot == decl.current && !kept);
                (cleared && matches!(value, Value::Bool(false)))
                    || (*slot == decl.failure && settled)
            };
            let (facts, owed): (Vec<_>, Vec<_>) = owed.into_iter().partition(fact);
            let newer = std::mem::replace(&mut state.owed, owed);
            state.owe(newer);
            for (slot, value) in facts {
                self.slots[slot.0 as usize] = value;
            }
        } else {
            state.settled = false;
            state.unshown_refusal = false;
            if std::mem::take(&mut state.owed_opens) {
                state.first_window = false;
                state.phase = Phase::Open;
            }
        }
        result
    }
}

#[cfg(test)]
#[path = "answers_tests.rs"]
mod tests;
