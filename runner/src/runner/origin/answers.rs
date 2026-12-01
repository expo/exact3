//! Answers: whether a port answer fits the outstanding work, and its application and
//! projection (LLP 1172.026.006 §4–6).
use super::*;

impl OriginState {
    /// Whether `answer` answers the work outstanding, checked before the door spends its
    /// capability: an open's head names an operation exactly when its sequence is past
    /// zero; an edit's answer names the posted operation and a commit's head follows the
    /// settled head, and a refusal names no edit a window already holds; a window answers
    /// the live read with at most the rows it asked for in strictly ascending key order, at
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
            let mut last: Option<&str> = None;
            let mut visited = 0;
            let ascending = rows.iter().all(|row| {
                visited += 1;
                let key = self.key_of(row);
                let fits = key.is_some() && (last.is_none() || last < key);
                last = key;
                fits
            });
            self.count(|c| c.validated += visited);
            ascending
        };
        let limit = self.reading.map_or(0, |(_, limit)| limit);
        match answer {
            OriginAnswer::Opened(_) if self.phase != Phase::Opening => {
                Err("the collection is already open")
            }
            OriginAnswer::Opened(Ok(head)) if (head.seq == 0) != head.last_op.is_none() => {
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
                if self.head != Some(*head) && !successor(head) {
                    Err("the window is neither at the settled head nor at the posted edit's successor")
                } else if rows.len() > limit {
                    Err("the window holds more rows than its read asked for")
                } else if !ascending(rows) {
                    Err("the window's keys are not strictly ascending")
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }

    /// The window's rows as the base. A row whose key and contents equal the row the list
    /// holds for that key, in the base or in an edit this window holds, keeps that row's
    /// object, so the keyed region keys and binds only the rows that entered or changed.
    /// Rows past its last may exist when it filled the limit its read asked for.
    #[inline]
    pub(super) fn based(&self, head: Head, incoming: &[Value]) -> Run {
        // Each row the projection traverses is counted where it is visited.
        let visited = std::cell::Cell::new(0);
        let key_of = |row: &Value| {
            visited.set(visited.get() + 1);
            self.key_of(row).map(str::to_owned)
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
                Step::Set(key, fields, _) => {
                    if let Some(row) = old.get_mut(key) {
                        copied.set(copied.get() + 1);
                        let set = merged(row, fields);
                        // The fold made its own merged row: the one shown, kept if equal.
                        let shown = &self.presented.rows;
                        let at = shown.binary_search_by(|r| {
                            visited.set(visited.get() + 1);
                            self.key_of(r).cmp(&Some(key.as_str()))
                        });
                        *row = match at {
                            Ok(at) if crate::compare::equivalent(&shown[at], &set) => {
                                shown[at].clone()
                            }
                            _ => set,
                        };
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
        self.count(|c| {
            c.diffed += visited.get();
            c.copied += copied.get() + rows.len();
            c.read_rows += incoming.len();
            c.entering += entering;
            c.changed += changed;
            c.leaving += leaving;
        });
        let asked = self.reading.map_or(self.limit, |(_, asked)| asked);
        self.shape().base(rows, asked)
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
        let decl = &state.declaration;
        let (pending, current, failure) = (decl.pending, decl.current, decl.failure);
        let mut writes: Vec<(SlotsId, Value)> = Vec::new();
        let mut read = false;
        let mut journal = None;
        let based = match &answer {
            OriginAnswer::Window {
                rows: Ok((head, rows)),
                ..
            } => Some(state.based(*head, rows)),
            _ => None,
        };
        let state = self.origin_mut().expect("present");
        let what = match answer {
            OriginAnswer::Opened(Ok(head)) => {
                state.head = Some(head);
                state.phase = Phase::Reading;
                read = true;
                "collection opened"
            }
            OriginAnswer::Opened(Err(why)) => {
                writes.push((pending, Value::Bool(false)));
                writes.push((failure, refusal_value(&why)));
                state.phase = Phase::Failed;
                "collection open refused"
            }
            OriginAnswer::Committed { head, .. } => {
                // The edit has its outcome and frees its slot; it stays in the fold until a
                // window holds it, so its rows never leave the list in between.
                let at = state.posted_at().expect("fits");
                let edit = &mut state.admitted[at];
                edit.committed = true;
                let named = edit.named.clone();
                if edit.covered {
                    state.admitted.remove(at);
                } else {
                    read = true;
                }
                for (pending, result, _) in named {
                    if !state.names_waiting(result) {
                        writes.push((pending, Value::Bool(false)));
                    }
                }
                state.head = Some(head);
                state.post_next();
                "collection edit committed"
            }
            OriginAnswer::Refused { why, .. } => {
                // The edit leaves the fold at once; the run is folded again from what
                // survives, so an earlier queued value shows again.
                let at = state.posted_at().expect("fits");
                let named = state.admitted.remove(at).named;
                writes.push(state.refold());
                state.post_next();
                if named.is_empty() {
                    journal = Some(format!(
                        "write to {} refused ({}): {}",
                        state.declaration.name, why.reason, why.message
                    ));
                }
                // Only the latest attempt sets failure; a site stays pending while a newer
                // admission naming it waits.
                for (pending, result, attempt) in named {
                    if !state.names_waiting(result) {
                        writes.push((pending, Value::Bool(false)));
                    }
                    if state.attempts.get(&result.0) == Some(&attempt) {
                        writes.push((result, refusal_value(&why)));
                    }
                }
                "collection edit refused"
            }
            OriginAnswer::Reconcile { .. } => {
                // Final in this slice: every later answer is refused (`Phase::Reconciling`).
                writes.push((
                    failure,
                    failure_value(
                        "collection-recovery",
                        "reopen and reconcile the pending operation",
                        "RecoveryRequired",
                    ),
                ));
                state.phase = Phase::Reconciling;
                "collection edit needs reconciliation"
            }
            OriginAnswer::Window { rows: Err(why), .. } => {
                state.reading = None;
                writes.push((pending, Value::Bool(false)));
                writes.push((current, Value::Bool(false)));
                writes.push((failure, refusal_value(&why)));
                state.phase = Phase::Failed;
                "collection window refused"
            }
            OriginAnswer::Window {
                rows: Ok((head, _)),
                ..
            } => {
                // Every edit whose stamped head the window is past is in its base: it
                // leaves the fold, and one that has its reply leaves the queue. A site
                // stays pending until its own reply.
                state.reading = None;
                for edit in &mut state.admitted {
                    edit.covered |= edit.posted.is_some_and(|stamped| head.seq > stamped.seq);
                }
                state
                    .admitted
                    .retain(|edit| !(edit.covered && edit.committed));
                state.base = based.expect("a window");
                writes.push(state.refold());
                if state.first_window {
                    writes.push((pending, Value::Bool(false)));
                    writes.push((current, Value::Bool(true)));
                    state.owed_opens = true;
                }
                "collection window presented"
            }
        };
        debug_assert!(state.fold_holds(), "an answer keeps fold(base, edits)");
        state.owe(writes);
        if read {
            state.demand_read();
        }
        let result = self.publish_owed(what, journal);
        // A publication committed before a later step failed stands as an accepted one does.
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
        let state = self.origin_mut().expect("present");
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
        let state = self.origin_mut().expect("present");
        if !stood {
            let newer = std::mem::replace(&mut state.owed, owed);
            state.owe(newer);
        } else if std::mem::take(&mut state.owed_opens) {
            state.first_window = false;
            state.phase = Phase::Open;
        }
        result
    }
}
