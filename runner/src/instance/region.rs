use super::*;

impl RegionInst {
    #[inline(never)]
    pub(super) fn create(
        u: &mut Update<'_>,
        region: RegionsId,
        frames: &[Frame],
    ) -> Result<Child, InstanceError> {
        let mut inst = RegionInst {
            region,
            subject: None,
            active: match u.env.plan.region(region).kind {
                RegionKind::Each => Active::Rows {
                    rows: Vec::new(),
                    lookup: None,
                },
                _ => Active::Arm {
                    arm: None,
                    frame: ArmFrame::default(),
                    roots: Vec::new(),
                },
            },
        };
        inst.update(u, frames, true)?;
        Ok(Child::Region(inst))
    }

    /// Bring the region up to date; whether its roots changed. `fresh`: its
    /// first realization, where nothing has been evaluated yet.
    pub(super) fn update(
        &mut self,
        u: &mut Update<'_>,
        frames: &[Frame],
        fresh: bool,
    ) -> Result<bool, InstanceError> {
        self.update_subject(u, frames, fresh).inspect_err(|_| {
            u.projection_body(u.env.plan.region(self.region).subject, frames);
        })
    }

    fn update_subject(
        &mut self,
        u: &mut Update<'_>,
        frames: &[Frame],
        fresh: bool,
    ) -> Result<bool, InstanceError> {
        let plan = u.env.plan;
        let deps = &u.sites.data.deps;
        let index = self.region.0 as usize;
        let row = plan.region(self.region);
        let subject_stale = fresh || u.stale(&deps.subjects[index]);
        match (&row.kind, &mut self.active) {
            (RegionKind::When, Active::Arm { arm, frame, roots }) => {
                let want = if !subject_stale {
                    *arm
                } else {
                    match u.eval_named(row.subject, frames, || "when subject".into())? {
                        Value::Bool(true) => Some(0),
                        Value::Bool(false) => Some(1),
                        _ => {
                            return Err(InstanceError::SubjectKind {
                                region: self.region,
                            })
                        }
                    }
                };
                Self::switch(
                    u,
                    self.region,
                    arm,
                    frame,
                    roots,
                    want,
                    ArmFrame::default(),
                    frames,
                )
            }
            (RegionKind::Match, Active::Arm { arm, frame, roots }) => {
                let (want, new_frame) = if !subject_stale {
                    (*arm, frame.clone())
                } else {
                    match u.eval_named(row.subject, frames, || "match subject".into())? {
                        Value::Option(Some(v)) => (
                            Some(0),
                            ArmFrame {
                                bound: Some((*v).clone()),
                                ..Default::default()
                            },
                        ),
                        Value::Option(None) => (Some(1), ArmFrame::default()),
                        _ => {
                            return Err(InstanceError::SubjectKind {
                                region: self.region,
                            })
                        }
                    }
                };
                Self::switch(u, self.region, arm, frame, roots, want, new_frame, frames)
            }
            (RegionKind::Each, Active::Rows { rows, lookup }) => {
                let body = &deps.bodies[index];
                let keys_stale = fresh || u.stale_outside(&deps.keys[index], 1);
                let subject = if subject_stale || keys_stale {
                    Some(u.eval_named(row.subject, frames, || "each subject".into())?)
                } else {
                    None
                };
                // The same list object keyed by unchanged inputs is the same keys.
                let rekey = match (&subject, &self.subject) {
                    (None, _) => false,
                    (Some(new), Some(old)) => keys_stale || !crate::compare::same(new, old),
                    (Some(_), None) => true,
                };
                if !rekey {
                    let roots = update_kept(u, self.region, rows, lookup.as_deref(), frames, body)?;
                    if roots {
                        u.rebuild_lookup(lookup, rows);
                    }
                    return Ok(roots);
                }
                let subject = subject.expect("rekeyed");
                let Value::List(items) = &subject else {
                    return Err(InstanceError::SubjectKind {
                        region: self.region,
                    });
                };
                // A virtualized list's rows are the collection's, never here:
                // every row of this `for` is built (LLP 1144 D4).
                if items.len() >= crate::perf::LONG_LIST
                    && !u.ids.work.sites.is_empty()
                    && u.ids.work.long_lists.insert(self.region.0)
                {
                    let site = u
                        .sites
                        .view()
                        .region_parent(self.region)
                        .map_or_else(|| "an arm's root".into(), |p| format!("site {}", p.0));
                    u.notes.push(format!(
                        "long-list: a `for` under {site} repeats {} rows and builds every one; `list virtualized=true` builds the rows that show (`perf` names the site's source)",
                        items.len()
                    ));
                }
                let arm = u.sites.view().region_arms(self.region).first().copied();
                let mut slots_needed = None;
                // An index key gives each position its identity, regardless
                // of which item occupies it. No key evaluation or lookup is
                // needed, including when the list grows or shrinks. Stay on
                // the general path if indices could cease to be unique f64s.
                if deps.index_keys[index] && items.len() as u64 <= 1 << 53 {
                    let kept = rows.len();
                    let mut roots_changed = false;
                    let result = (|| {
                        for (position, item) in items.iter().enumerate() {
                            let mut frame = Frame {
                                item: Some(item.clone()),
                                index: Some(position),
                                key: u
                                    .env
                                    .demand
                                    .map(|_| Box::new(Value::Number(position as f64))),
                                bound: None,
                                ..Default::default()
                            };
                            if let Some(r) = rows.get_mut(position) {
                                roots_changed |= Self::update_item(u, r, frames, frame, body)?;
                            } else {
                                let slots = new_row_slots(plan, arm, body, &mut slots_needed);
                                frame.region = Some(self.region.0);
                                frame.row = slots.clone();
                                let inner = with_frame(frames, frame.clone());
                                if let (Some(arm), Some(slots)) = (arm, slots.as_ref()) {
                                    init_owned(u, arm, slots, &inner)?;
                                }
                                let first = u.ids.next + 1;
                                let roots = realize(u, None, arm, &inner)?;
                                rows.push(Row {
                                    allocated: [first, u.ids.next],
                                    key: Value::Number(position as f64),
                                    dup: 0,
                                    frame,
                                    roots,
                                    slots,
                                });
                            }
                        }
                        Ok(())
                    })();
                    if let Err(e) = result {
                        rows.truncate(kept);
                        return Err(e);
                    }
                    let size_changed = items.len() != kept;
                    if size_changed {
                        let removed = rows.split_off(items.len());
                        for gone in &removed {
                            destroy_all(u, &gone.roots);
                        }
                        u.record_tail(kept.min(items.len()), removed);
                    }
                    let changed = roots_changed || size_changed;
                    // New rows' allocation ranges extend their order. Removed
                    // positions cease to resolve. Only a root changed in a kept row
                    // can break the allocation order and need an exact index.
                    #[cfg(test)]
                    let roots_changed = roots_changed
                        || (changed && u.refusal_point("rebuild the tail index").is_err());
                    if roots_changed || (rows.is_empty() && lookup.is_some()) {
                        u.rebuild_lookup(lookup, rows);
                    }
                    u.record_subject(&mut self.subject, subject);
                    return Ok(changed);
                }
                // Key every item. A repeated key is the data's error, not the
                // plan's: its later rows get their own identity, in order.
                let mut keyed: Vec<(String, Value, u32, Frame)> = Vec::with_capacity(items.len());
                let mut same_order = items.len() == rows.len();
                let mut inner = with_frame(frames, Frame::default());
                for (index, item) in items.iter().enumerate() {
                    u.work.rows_keyed += 1;
                    let mut frame = Frame {
                        item: Some(item.clone()),
                        index: Some(index),
                        bound: None,
                        ..Default::default()
                    };
                    *inner.last_mut().unwrap() = frame.clone();
                    let key = u.eval_named(row.key, &inner, || "each key".into())?;
                    // The demand record names this mounted row by its key; ordinary frames keep none.
                    frame.key = u.env.demand.map(|_| Box::new(key.clone()));
                    // Equal scalar keys have the same canonical spelling,
                    // including +0/-0. An old key is already validated. Delay
                    // spelling and sorting until the key sequence changes.
                    let same = rows
                        .get(index)
                        .is_some_and(|r| crate::compare::equal(&r.key, &key) == Some(true));
                    same_order &= same;
                    let key_text = if same {
                        String::new()
                    } else {
                        key_text(&key).ok_or_else(|| {
                            u.projection_body(row.key, &inner);
                            InstanceError::KeyKind {
                                region: self.region,
                            }
                        })?
                    };
                    keyed.push((key_text, key, 0, frame));
                }
                if same_order {
                    // The duplicate ordinal is also unchanged: it is the
                    // count of equal keys earlier in this same sequence.
                    let mut roots = false;
                    for (r, (_, _, _, frame)) in rows.iter_mut().zip(keyed) {
                        roots |= Self::update_item(u, r, frames, frame, body)?;
                    }
                    if roots {
                        u.rebuild_lookup(lookup, rows);
                    }
                    u.record_subject(&mut self.subject, subject);
                    return Ok(roots);
                }
                for (text, key, _, _) in &mut keyed {
                    if text.is_empty() {
                        *text = key_text(key).expect("validated key");
                    }
                }
                // A key's rows after its first are numbered in item order.
                let order = stable_order(keyed.len(), &|i, j| keyed[i].0 < keyed[j].0);
                for pair in order.windows(2) {
                    if keyed[pair[0]].0 == keyed[pair[1]].0 {
                        keyed[pair[1]].2 = keyed[pair[0]].2 + 1;
                    }
                }
                for k in &mut keyed {
                    if k.2 > 0 {
                        k.0 = disambiguate(std::mem::take(&mut k.0), k.2);
                    }
                }
                // Reuse rows by key, create the new, destroy the gone; order follows the items.
                // A linear search per row made an unchanged 10,000-row list
                // quadratic. Reuse the same canonical keys as duplicate checking.
                // Keep old order for destruction, which is observable in receipts.
                let mut old: Vec<Option<Row>> =
                    std::mem::take(rows).into_iter().map(Some).collect();
                // Old rows by identity, sorted; of rows with one identity the
                // last is found, as a map built from them would keep it.
                let idents: Vec<String> = old
                    .iter()
                    .map(|r| {
                        let r = r.as_ref().unwrap();
                        ident(&r.key, r.dup).expect("validated key")
                    })
                    .collect();
                let mut by_key = stable_order(idents.len(), &|i, j| idents[i] < idents[j]);
                by_key.dedup_by(|later, earlier| {
                    let same = idents[*later] == idents[*earlier];
                    if same {
                        *earlier = *later;
                    }
                    same
                });
                let mut roots = keyed.len() != old.len();
                let mut next = Vec::with_capacity(keyed.len());
                let result = (|| {
                    #[cfg(test)]
                    u.refusal_point("each_move")?;
                    for (position, (key_text, key, dup, mut frame)) in keyed.into_iter().enumerate()
                    {
                        let found = by_key
                            .binary_search_by(|&i| idents[i].as_str().cmp(&key_text))
                            .ok()
                            .map(|at| by_key[at]);
                        let existing = found.and_then(|i| old[i].take());
                        frame.region = Some(self.region.0);
                        match existing {
                            Some(mut r) => {
                                roots |= found != Some(position);
                                let updated = Self::update_item(u, &mut r, frames, frame, body);
                                next.push((found, r));
                                roots |= updated?;
                            }
                            None => {
                                roots = true;
                                // A new row: its slots start from their initializers,
                                // evaluated here so an initializer may read the item.
                                let slots = new_row_slots(plan, arm, body, &mut slots_needed);
                                frame.row = slots.clone();
                                let inner = with_frame(frames, frame.clone());
                                if let (Some(arm), Some(slots)) = (arm, slots.as_ref()) {
                                    init_owned(u, arm, slots, &inner)?;
                                }
                                let roots = realize(u, None, arm, &inner)?;
                                if dup > 0 {
                                    u.notes.push(repeated(self.region, &key, &key_text));
                                }
                                next.push((
                                    None,
                                    Row {
                                        allocated: [0; 2],
                                        key,
                                        dup,
                                        frame,
                                        roots,
                                        slots,
                                    },
                                ));
                            }
                        }
                    }
                    Ok(())
                })();
                // A refusal puts every old row back in its place; new rows go.
                if let Err(e) = result {
                    for (from, row) in next {
                        if let Some(i) = from {
                            old[i] = Some(row);
                        }
                    }
                    *rows = old.into_iter().flatten().collect();
                    return Err(e);
                }
                let removed: Vec<_> = (0..).zip(old).filter_map(|(i, r)| Some((i, r?))).collect();
                for (_, gone) in &removed {
                    destroy_all(u, &gone.roots);
                }
                let from = next.iter().map(|(from, _)| *from).collect();
                *rows = next.into_iter().map(|(_, row)| row).collect();
                u.record_rows(from, removed);
                if roots {
                    u.rebuild_lookup(lookup, rows);
                }
                u.record_subject(&mut self.subject, subject);
                Ok(roots)
            }
            _ => Ok(false),
        }
    }

    fn update_item(
        u: &mut Update<'_>,
        r: &mut Row,
        frames: &[Frame],
        mut frame: Frame,
        body: &Reads,
    ) -> Result<bool, InstanceError> {
        // Items may distinguish signed zero even though keys do not. A moved
        // row whose body reads its position (LLP 1062 D8) has all fields
        // dirty; one that reads none only its item's changed fields.
        let dirty = if r.frame.index != frame.index && body.reads_position() {
            !0
        } else {
            crate::compare::changed_fields(&r.frame.item, &frame.item)
        };
        if dirty == 0 {
            frame.item = r.frame.item.take();
        }
        frame.region = r.frame.region;
        frame.row = r.slots.clone();
        u.record_frame(r, frame, dirty == 0);
        update_row(u, r, frames, dirty, body)
    }

    /// Show arm `want`; whether the roots changed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn switch(
        u: &mut Update<'_>,
        region: RegionsId,
        arm: &mut Option<usize>,
        frame: &mut ArmFrame,
        roots: &mut Vec<Child>,
        want: Option<usize>,
        new_frame: ArmFrame,
        frames: &[Frame],
    ) -> Result<bool, InstanceError> {
        let plan = u.env.plan;
        if *arm == want {
            // An equivalent binding keeps its object for nested memos; the
            // arm instance, and the slots it owns, stay.
            let dirty = crate::compare::changed_fields(&frame.bound, &new_frame.bound);
            if dirty != 0 {
                u.record_bound(&mut frame.bound, new_frame.bound);
            }
            let saved = u.enter(dirty, frame.row.as_ref());
            let inner = with_frame(frames, frame.scope());
            let result = u.within(u.recording().then_some(Step::Arm), |u| {
                update_all(u, roots, &inner)
            });
            u.leave(saved);
            return result;
        }
        // The shown arm's instance ends, and with it the slots it owned; a
        // newly shown arm's start from their initializers, evaluated in its
        // frames, after settlement (LLP 1017 P4c).
        destroy_all(u, roots);
        let old = (
            std::mem::replace(arm, want),
            std::mem::replace(frame, new_frame),
        );
        u.record_arm(old.0, old.1, std::mem::take(roots));
        #[cfg(test)]
        u.refusal_point("switch")?;
        if let Some(i) = want {
            frame.region = Some(region.0);
            if let Some(arm_id) = u.sites.view().region_arms(region).get(i).copied() {
                if owns_slots(plan, arm_id) {
                    let slots: RowSlots = Rc::new(RefCell::new(BTreeMap::new()));
                    frame.region = Some(region.0);
                    frame.row = Some(slots.clone());
                    init_owned(u, arm_id, &slots, &with_frame(frames, frame.scope()))?;
                }
                *roots = realize(u, None, Some(arm_id), &with_frame(frames, frame.scope()))?;
            }
        }
        Ok(true)
    }

    pub(super) fn first_root(&self) -> Option<ViewId> {
        match &self.active {
            Active::Arm { roots, .. } => first_root(roots),
            Active::Rows { rows, .. } => rows.iter().find_map(|r| first_root(&r.roots)),
        }
    }

    pub(super) fn collect_roots(&self, out: &mut Vec<ViewId>) {
        match &self.active {
            Active::Arm { roots, .. } => push_roots(roots, out),
            Active::Rows { rows, .. } => {
                for r in rows {
                    push_roots(&r.roots, out);
                }
            }
        }
    }

    pub(super) fn destroy(&self, u: &mut Update<'_>) {
        match &self.active {
            Active::Arm { roots, .. } => destroy_all(u, roots),
            Active::Rows { rows, .. } => {
                for r in rows {
                    destroy_all(u, &r.roots);
                }
            }
        }
    }
}

/// Resolve a written scope in the current row order. A detached event may
/// still hold the frame from before the row moved.
#[inline(never)]
fn update_kept(
    u: &mut Update<'_>,
    region: RegionsId,
    rows: &mut [Row],
    lookup: Option<&find::RowLookup>,
    frames: &[Frame],
    body: &Reads,
) -> Result<bool, InstanceError> {
    // Full, fresh and rethemed updates already take the rekey path.
    let all = body.opaque
        || u.changed
            .as_ref()
            .is_some_and(|dirty| body.bits.intersects(dirty))
        || body.frames_outside(1) & u.dirty_frames != 0
        || reads_written_outer_slot(u, body, frames);
    #[cfg(test)]
    let all = all || u.refusal_point("visit every row").is_err();
    let mut roots = false;
    if all {
        for row in rows {
            roots |= update_row(u, row, frames, 0, body)?;
        }
    } else if u.on_path {
        #[cfg(test)]
        if u.refusal_point("skip written row").is_err() {
            return Ok(false);
        }
        let enclosing = frames
            .iter()
            .rev()
            .find_map(|frame| frame.row.as_ref())
            .map_or(0, RowWrites::id);
        #[cfg(test)]
        let search_siblings = u.refusal_point("search sibling list").is_err();
        #[cfg(not(test))]
        let search_siblings = false;
        for i in 0..u.rows.path.scopes.len() {
            let scope = u.rows.path.scopes[i];
            if scope.region != region.0 || (scope.enclosing != enclosing && !search_siblings) {
                continue;
            }
            let same = |row: &Row| {
                row.slots
                    .as_ref()
                    .is_some_and(|slots| RowWrites::id(slots) == scope.id)
            };
            let position = if rows.first().is_some_and(|row| row.allocated[0] != 0) {
                rows.get(scope.position)
                    .filter(|row| same(row))
                    .map(|_| scope.position)
            } else if let Some(index) = lookup {
                index.slot_position(scope.id)
            } else {
                rows.first().filter(|row| same(row)).map(|_| 0)
            };
            #[cfg(test)]
            let position = if u.refusal_point("scan moved rows").is_err() {
                rows.iter().position(|row| {
                    u.work.rows_scanned += 1;
                    same(row)
                })
            } else {
                position
            };
            let row = position.and_then(|at| rows.get_mut(at));
            if let Some(row) = row {
                roots |= update_row(u, row, frames, 0, body)?;
            } else {
                #[cfg(test)]
                {
                    u.work.row_scope_misses += 1;
                }
            }
        }
    }
    Ok(roots)
}

fn reads_written_outer_slot(u: &Update<'_>, body: &Reads, frames: &[Frame]) -> bool {
    if body.row_slots && u.in_written {
        for &(id, slot) in &u.rows.writes {
            if body.bits.get(slot as usize) {
                for frame in frames {
                    if frame
                        .row
                        .as_ref()
                        .is_some_and(|scope| RowWrites::id(scope) == id)
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

// A row needs an identity table if it owns state, or if nested state reads
// use its identity to limit traversal to the written instance's scope chain.
// Decide once, only when this update actually creates a row.
fn new_row_slots(
    plan: &Plan,
    arm: Option<ArmsId>,
    body: &Reads,
    needed: &mut Option<bool>,
) -> Option<RowSlots> {
    let needed = *needed.get_or_insert_with(|| {
        body.opaque || body.row_slots || arm.is_some_and(|arm| owns_slots(plan, arm))
    });
    needed.then(|| Rc::new(RefCell::new(BTreeMap::new())))
}

/// Whether arm `arm`'s instance owns any slot.
fn owns_slots(plan: &exact_plan::Plan, arm: ArmsId) -> bool {
    plan.slots.iter().any(|s| s.owner == Some(arm))
}

/// Start the slots arm `arm`'s new instance owns from their initializers,
/// in plan order, evaluated in the instance's frames (`frames`, which end
/// with its own), so one may read the row's item or the arm's binding and
/// every earlier slot.
pub(super) fn init_owned(
    u: &mut Update<'_>,
    arm: ArmsId,
    slots: &RowSlots,
    frames: &[Frame],
) -> Result<(), InstanceError> {
    let plan = u.env.plan;
    for (i, s) in plan.slots.iter().enumerate() {
        if s.owner == Some(arm) {
            let v = u.eval_named(s.init, frames, || {
                format!("state {:?} initializer", plan.str(s.name))
            })?;
            if !v.conforms(plan, s.ty) {
                u.projection_body(s.init, frames);
                return Err(InstanceError::slot_type(plan, &v, s.ty, plan.str(s.name)));
            }
            slots.borrow_mut().insert(i as u32, v);
            #[cfg(test)]
            u.refusal_point("owned_state")?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "row_tests.rs"]
mod row_tests;
