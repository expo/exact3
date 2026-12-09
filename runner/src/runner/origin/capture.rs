//! Capture: an action's reached write markers, checked and staged against the pre-turn
//! snapshot (LLP 1172.026.006 §3, §4).
use super::*;
use crate::vm::{Env, Outcome, Trap};
use exact_plan::collection::Operation;
use exact_plan::TypeKind;

impl OriginState {
    #[inline]
    fn draw(&self, capture: &mut Capture, site: usize, pc: usize) -> Result<[u8; 16], Trap> {
        let turn = capture.evaluations;
        let site = site as u32;
        let bytes = match &mut capture.draws {
            Draws::Live(source) => source().to_vec(),
            Draws::Replay(left) => {
                let refusal = match left.front() {
                    None => Some(DrawRefusal::Missing { turn, site }),
                    Some(next) if next.turn != turn => Some(DrawRefusal::Missing { turn, site }),
                    Some(next) if next.site != site => Some(DrawRefusal::Order {
                        turn,
                        site,
                        recorded: next.site,
                    }),
                    Some(next) if next.bytes.len() != 16 => Some(DrawRefusal::Truncated {
                        turn,
                        site,
                        len: next.bytes.len(),
                    }),
                    Some(_) => None,
                };
                if let Some(refusal) = refusal {
                    capture.refusal = Some(refusal);
                    return Err(refusal.trap(pc));
                }
                left.pop_front().expect("checked").bytes
            }
        };
        capture.record.push(RecordedDraw {
            turn,
            site,
            bytes: bytes.clone(),
        });
        Ok(bytes.try_into().expect("a live draw is 16 bytes"))
    }
}

/// A captured point as the fold applies it: its row as the window holds rows.
#[inline]
fn step(point: &Point) -> Step {
    let record = |fields: &[Field]| {
        Value::record(
            (fields.iter())
                .map(|field| match field {
                    Field::Text(s) => Value::str(s),
                    Field::Number(n) => Value::Number(*n),
                    Field::Int(n) => Value::Int(*n),
                    Field::Float(n) => Value::Float(*n),
                    Field::Bool(b) => Value::Bool(*b),
                })
                .collect(),
        )
    };
    match point {
        Point::Add(fields) => Step::Add(record(fields)),
        Point::Put(fields) => Step::Put(record(fields)),
        Point::Set { key, fields } => Step::Set(
            key.clone(),
            (fields.iter())
                .map(|(place, f)| (*place, f.value()))
                .collect(),
            Default::default(),
        ),
        Point::Remove(key) => Step::Remove(key.clone()),
    }
}

#[inline]
fn hex(bytes: [u8; 16]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}

#[inline]
fn refused(pc: usize, capability: &'static str) -> Trap {
    Trap::MissingCapability { pc, capability }
}

const NOT_A_ROW: &str = "a write argument that returns a row of the declared fields";
const NOT_A_SET: &str = "a set argument that returns the key, then each field it names";

/// A field as the port takes it: of its declared kind, every number finite.
#[inline]
fn field(value: &Value, kind: TypeKind, fix: &'static str) -> Result<Field, &'static str> {
    match (value, kind) {
        (Value::Number(n), TypeKind::Number) if n.is_finite() => Ok(Field::Number(*n)),
        (Value::Number(_), TypeKind::Number) => {
            Err("a finite number in each number field of a written row")
        }
        (Value::Int(n), TypeKind::Int) if exact_plan::numeric::is_i53(*n) => Ok(Field::Int(*n)),
        (Value::Int(_), TypeKind::Int) => Err("an i53 integer in each int field of a written row"),
        (Value::Float(n), TypeKind::Float) if n.is_finite() => {
            Ok(Field::Float(if *n == 0.0 { 0.0 } else { *n }))
        }
        (Value::Float(_), TypeKind::Float) => {
            Err("a finite number in each float field of a written row")
        }
        (Value::Bool(b), TypeKind::Bool) => Ok(Field::Bool(*b)),
        (value, TypeKind::String) => (value.as_str())
            .map(|s| Field::Text(s.to_owned()))
            .ok_or(fix),
        _ => Err(fix),
    }
}

/// A row argument as the port takes it: a record of the declared fields' kinds, with the
/// made key inserted at its field for an add, every number finite. Otherwise the fix.
#[inline]
fn row(
    kinds: &[TypeKind],
    value: &Value,
    key: Option<(usize, String)>,
) -> Result<Vec<Field>, &'static str> {
    let Value::Record(given) = value else {
        return Err(NOT_A_ROW);
    };
    let mut values: Vec<Value> = given.iter().cloned().collect();
    if let Some((at, key)) = key {
        if at > values.len() {
            return Err(NOT_A_ROW);
        }
        values.insert(at, Value::str(&key));
    }
    if values.len() != kinds.len() {
        return Err(NOT_A_ROW);
    }
    (values.iter().zip(kinds))
        .map(|(value, kind)| field(value, *kind, NOT_A_ROW))
        .collect()
}

/// A set's argument as the port takes it: a record of the key, a string, then one value
/// for each of `places` (read at open), each of its field's declared kind. The places are
/// fields of the row, ascending, never `key`'s: the fold indexes the row by them unchecked,
/// so each is refused by name here, before a point is made, whatever the plan admitted.
#[inline]
fn set(
    kinds: &[TypeKind],
    key: usize,
    places: &[u32],
    value: &Value,
) -> Result<Point, &'static str> {
    let Value::Record(given) = value else {
        return Err(NOT_A_SET);
    };
    let (named, values) = given.split_first().ok_or(NOT_A_SET)?;
    let named = named.as_str().ok_or("a set whose key is a string")?;
    if values.len() != places.len() {
        return Err(NOT_A_SET);
    }
    if places.iter().any(|&place| place as usize >= kinds.len()) {
        return Err("a set whose places are fields of the row");
    }
    if places.iter().any(|&place| place as usize == key) {
        return Err("a set that names no place of the key");
    }
    if places.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("a set whose places ascend, each named once");
    }
    let fields = (places.iter().zip(values))
        .map(|(&place, value)| {
            let fix = "a set value of its field's declared kind";
            Ok((place, field(value, kinds[place as usize], fix)?))
        })
        .collect::<Result<_, &'static str>>()?;
    Ok(Point::Set {
        key: named.to_owned(),
        fields,
    })
}

impl<D: DataSource> Runner<D> {
    /// Capture an action's write points. `STAMPED` also prepares each added or put row's
    /// write stamp; the plain capture compiles none of it.
    pub(super) fn capture<const STAMPED: bool>(
        &self,
        action: ActionsId,
        body: &[u8],
        env: &Env<'_>,
        allowed: &[u32],
    ) -> Result<Outcome, Trap> {
        let Some(state) = self.origin() else {
            return vm::eval(body, env, allowed);
        };
        let Some((offsets, sites)) = state.markers.get(&action.0) else {
            return vm::eval(body, env, allowed);
        };
        let mut capture = state.capture.borrow_mut();
        capture.evaluations += 1;
        // The bound is over the public turn: what its earlier commits kept and staged.
        let before = capture.staged.points.len() + capture.kept.points.len();
        let decl = &state.declaration;
        let shape = self.plan.type_(decl.shape);
        let kinds: Vec<TypeKind> = (shape.fields.iter())
            .map(|id| self.plan.type_(self.plan.field(id).ty).kind)
            .collect();
        let mut points = Vec::new();
        let mut named = Vec::new();
        let mut unnamed: Option<Vec<(ActionsId, u32)>> = None;
        let stamps = match STAMPED {
            true => state.projected.map(|(order, _)| order.index),
            false => None,
        };
        // A status load in an argument sees the pre-turn snapshot: a named write's slots that
        // an earlier commit of this public turn wrote read as they were before the turn.
        let snapshot = (!capture.kept.named.is_empty()).then(|| {
            let mut slots = env.slots.to_vec();
            for n in &capture.kept.named {
                slots[n.pending.0 as usize] = n.before.0.clone();
                slots[n.result.0 as usize] = n.before.1.clone();
            }
            slots
        });
        let arguments = match &snapshot {
            Some(slots) => Env { slots, ..*env },
            None => *env,
        };
        let at_write = |at: usize, locals: &[Value], binds_id: bool| {
            let index = sites[at];
            let site = &decl.sites[index];
            let pc = site.statement_offset as usize;
            // A reached add takes its draw at the marker, before its argument runs (§3).
            let made = match site.operation {
                Operation::Add => Some(hex(state.draw(&mut capture, index, pc)?)),
                Operation::Put | Operation::Set | Operation::Remove => None,
            };
            if before + points.len() == MAX_POINTS {
                let fix = "at most eight collection points in one turn: split the action";
                return Err(refused(pc, fix));
            }
            // A set's places are looked up before its argument runs.
            let places = match site.operation {
                Operation::Set => match state.sets.get(&index) {
                    Some(places) => places.as_slice(),
                    None => {
                        return Err(refused(
                            pc,
                            "a set site whose field places were read at open",
                        ))
                    }
                },
                Operation::Add | Operation::Put | Operation::Remove => &[],
            };
            let code = self.plan.code(site.argument);
            let value = vm::marked::eval_argument(code, &arguments, locals)?;
            let made_value = made.as_deref().filter(|_| binds_id).map(|key| {
                #[cfg(debug_assertions)]
                state.count(|c| c.add_result_values += 1);
                Value::str(key)
            });
            let point = match site.operation {
                Operation::Add => {
                    let key = made.map(|k| (state.key_index, k));
                    row(&kinds, &value, key).map(Point::Add)
                }
                Operation::Put => row(&kinds, &value, None).map(Point::Put),
                Operation::Set => set(&kinds, state.key_index, places, &value),
                Operation::Remove => (value.as_str())
                    .map(|key| Point::Remove(key.into()))
                    .ok_or("a remove argument that returns the key string"),
            };
            let point = point.map_err(|fix| refused(pc, fix))?;
            if let (Some(pending), Some(result)) = (site.pending, site.result) {
                if !named.iter().any(|n: &Named| n.result == result) {
                    let slot = |s: SlotsId| self.slots[s.0 as usize].clone();
                    named.push(Named {
                        pending,
                        result,
                        before: (slot(pending), slot(result)),
                    });
                }
            } else if STAMPED && stamps.is_some() {
                unnamed
                    .get_or_insert_with(Default::default)
                    .push((action, site.statement_offset));
            }
            points.push(point);
            Ok(made_value)
        };
        let mut outcome = vm::marked::eval_marked(body, env, allowed, offsets, at_write)?;
        if let Draws::Replay(left) = &capture.draws {
            if let Some(next) = left.front().filter(|d| d.turn == capture.evaluations) {
                let refusal = DrawRefusal::Extra {
                    turn: next.turn,
                    site: next.site,
                };
                capture.refusal = Some(refusal);
                return Err(refusal.trap(body.len()));
            }
        }
        state.count(|c| c.captures += points.len());
        if points.is_empty() {
            return Ok(outcome);
        }
        // Admission is prepared here, so its status writes publish with this turn.
        let mut busy = match state.phase {
            Phase::Open if state.waiting() >= MAX_WAITING => Some((
                "collection-busy",
                "eight edits wait for their outcome: wait for one, then submit again",
            )),
            Phase::Open if state.committed_in_fold() >= MAX_COMMITTED => Some((
                "collection-busy",
                "64 committed edits wait for a window to hold them: wait for it, then submit again",
            )),
            Phase::Open if state.counter == u64::MAX => Some((
                "collection-exhausted",
                "reopen the collection under a new writer epoch",
            )),
            Phase::Open => None,
            Phase::Opening | Phase::Reading => Some((
                "collection-opening",
                "wait for the collection to open, then submit again",
            )),
            Phase::Failed => Some((
                "collection-unavailable",
                "reopen the collection; its rows are kept",
            )),
            Phase::Reconciling => Some((
                "collection-recovery",
                "reopen and reconcile the pending operation",
            )),
        };
        let latest = capture
            .staged
            .run
            .as_ref()
            .or(capture.kept.run.as_ref())
            .unwrap_or(&state.presented);
        if let Some(field) = stamps.filter(|_| STAMPED && busy.is_none()) {
            busy = (capture.kept.journal.stamp_refusal())
                .or(capture.staged.journal.stamp_refusal())
                .or_else(|| {
                    state.prepare_stamps(
                        &mut points,
                        latest,
                        field,
                        &capture,
                        &named,
                        &mut outcome.writes,
                    )
                });
        }
        for &Named {
            pending, result, ..
        } in &named
        {
            match busy {
                None => {
                    outcome.writes.push((pending.0, Value::Bool(true)));
                    outcome.writes.push((result.0, Value::Option(None)));
                }
                Some((code, message)) => {
                    let reason = "admission";
                    outcome
                        .writes
                        .push((result.0, failure_value(code, message, reason)));
                }
            }
        }
        let journal = match (unnamed, busy) {
            // A stamped refusal is recorded for the turn's later commits even with no site.
            (Some(sites), refusal) => {
                AdmissionJournal::Unnamed(Box::new(Unnamed { sites, refusal }))
            }
            (None, Some(refusal)) if STAMPED && stamps.is_some() => {
                AdmissionJournal::Unnamed(Box::new(Unnamed {
                    sites: Vec::new(),
                    refusal: Some(refusal),
                }))
            }
            (None, Some((code, message))) if named.is_empty() => AdmissionJournal::Line(
                format!(
                    "write to {} refused at admission ({code}): {message}",
                    decl.name
                )
                .into_boxed_str(),
            ),
            (None, _) => AdmissionJournal::None,
        };
        // An admitted edit's rows are in the list in the turn that admits it: its points
        // apply to a copy of the run this public turn presents so far (one copy of the
        // run's row references), and the slot takes the rows the list presents (a second).
        let (mut steps, mut run) = (Vec::new(), None);
        if busy.is_none() {
            let mut latest = latest.clone();
            steps = points.iter().map(step).collect();
            let copied = latest.row_references();
            let moved = state.shape().apply(&mut latest, &steps);
            let shown = latest.shown(state.limit);
            state.count(|c| {
                c.updates += 1;
                c.probes += moved.probes;
                c.shifts += moved.shifts;
                c.copied += copied + moved.copied + shown.len();
                c.entering += moved.entering;
                c.changed += moved.changed;
                c.leaving += moved.leaving;
            });
            outcome
                .writes
                .push((state.window.0, Value::list(shown.to_vec())));
            run = Some(latest);
        }
        capture.staged.join(Staged {
            points,
            named,
            admit: busy.is_none(),
            journal,
            steps,
            run,
        });
        Ok(outcome)
    }
}

impl OriginState {
    /// Runner-independent marked action capture for `CoreEngine`'s `ActionHook`.
    /// Evaluates the action body via `eval_body` and each write site's argument via `eval_arg`,
    /// staging points and returning extra root-slot writes `(window, pending, result)`.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn capture_with<const STAMPED: bool, E>(
        &self,
        plan: &Plan,
        action: ActionsId,
        body_len: usize,
        slots: &[Value],
        eval_body: impl FnOnce(
            &[u32],
            &mut dyn FnMut(usize, &[Value], bool) -> Result<Option<Value>, E>,
        ) -> Result<(), E>,
        mut eval_arg: impl FnMut(exact_plan::Code, &[(SlotsId, Value)], &[Value]) -> Result<Value, E>,
        on_refusal: impl Fn(usize, &'static str) -> E,
    ) -> Result<Vec<(SlotsId, Value)>, E> {
        let Some((offsets, sites)) = self.markers.get(&action.0) else {
            return Ok(Vec::new());
        };
        let mut capture = self.capture.borrow_mut();
        capture.evaluations += 1;
        let before = capture.staged.points.len() + capture.kept.points.len();
        let decl = &self.declaration;
        let shape = plan.type_(decl.shape);
        let kinds: Vec<TypeKind> = (shape.fields.iter())
            .map(|id| plan.type_(plan.field(id).ty).kind)
            .collect();
        let mut points = Vec::new();
        let mut named = Vec::new();
        let mut unnamed: Option<Vec<(ActionsId, u32)>> = None;
        let stamps = match STAMPED {
            true => self.projected.map(|(order, _)| order.index),
            false => None,
        };
        let mut overrides = Vec::new();
        for n in &capture.kept.named {
            overrides.push((n.pending, n.before.0.clone()));
            overrides.push((n.result, n.before.1.clone()));
        }
        let mut at_write =
            |at: usize, locals: &[Value], binds_id: bool| -> Result<Option<Value>, E> {
                let index = sites[at];
                let site = &decl.sites[index];
                let pc = site.statement_offset as usize;
                let made = match site.operation {
                    Operation::Add => {
                        let bytes =
                            self.draw(&mut capture, index, pc)
                                .map_err(|trap| match trap {
                                    Trap::MissingCapability { pc, capability } => {
                                        on_refusal(pc, capability)
                                    }
                                    _ => on_refusal(pc, "draw refusal"),
                                })?;
                        Some(hex(bytes))
                    }
                    Operation::Put | Operation::Set | Operation::Remove => None,
                };
                if before + points.len() == MAX_POINTS {
                    let fix = "at most eight collection points in one turn: split the action";
                    return Err(on_refusal(pc, fix));
                }
                let places = match site.operation {
                    Operation::Set => match self.sets.get(&index) {
                        Some(places) => places.as_slice(),
                        None => {
                            return Err(on_refusal(
                                pc,
                                "a set site whose field places were read at open",
                            ));
                        }
                    },
                    Operation::Add | Operation::Put | Operation::Remove => &[],
                };
                let value = eval_arg(site.argument, &overrides, locals)?;
                let made_value = made.as_deref().filter(|_| binds_id).map(|key| {
                    #[cfg(debug_assertions)]
                    self.count(|c| c.add_result_values += 1);
                    Value::str(key)
                });
                let point = match site.operation {
                    Operation::Add => {
                        let key = made.map(|k| (self.key_index, k));
                        row(&kinds, &value, key).map(Point::Add)
                    }
                    Operation::Put => row(&kinds, &value, None).map(Point::Put),
                    Operation::Set => set(&kinds, self.key_index, places, &value),
                    Operation::Remove => (value.as_str())
                        .map(|key| Point::Remove(key.into()))
                        .ok_or("a remove argument that returns the key string"),
                };
                let point = point.map_err(|fix| on_refusal(pc, fix))?;
                if let (Some(pending), Some(result)) = (site.pending, site.result) {
                    if !named.iter().any(|n: &Named| n.result == result) {
                        let slot = |s: SlotsId| slots[s.0 as usize].clone();
                        named.push(Named {
                            pending,
                            result,
                            before: (slot(pending), slot(result)),
                        });
                    }
                } else if STAMPED && stamps.is_some() {
                    unnamed
                        .get_or_insert_with(Default::default)
                        .push((action, site.statement_offset));
                }
                points.push(point);
                Ok(made_value)
            };
        eval_body(offsets, &mut at_write)?;
        if let Draws::Replay(left) = &capture.draws {
            if let Some(next) = left.front().filter(|d| d.turn == capture.evaluations) {
                let refusal = DrawRefusal::Extra {
                    turn: next.turn,
                    site: next.site,
                };
                capture.refusal = Some(refusal);
                let Trap::MissingCapability { pc, capability } = refusal.trap(body_len) else {
                    return Err(on_refusal(body_len, "extra replay draw"));
                };
                return Err(on_refusal(pc, capability));
            }
        }
        self.count(|c| c.captures += points.len());
        if points.is_empty() {
            return Ok(Vec::new());
        }
        let mut busy = match self.phase {
            Phase::Open if self.waiting() >= MAX_WAITING => Some((
                "collection-busy",
                "eight edits wait for their outcome: wait for one, then submit again",
            )),
            Phase::Open if self.committed_in_fold() >= MAX_COMMITTED => Some((
                "collection-busy",
                "64 committed edits wait for a window to hold them: wait for it, then submit again",
            )),
            Phase::Open if self.counter == u64::MAX => Some((
                "collection-exhausted",
                "reopen the collection under a new writer epoch",
            )),
            Phase::Open => None,
            Phase::Opening | Phase::Reading => Some((
                "collection-opening",
                "wait for the collection to open, then submit again",
            )),
            Phase::Failed => Some((
                "collection-unavailable",
                "reopen the collection; its rows are kept",
            )),
            Phase::Reconciling => Some((
                "collection-recovery",
                "reopen and reconcile the pending operation",
            )),
        };
        let latest = capture
            .staged
            .run
            .as_ref()
            .or(capture.kept.run.as_ref())
            .unwrap_or(&self.presented);
        let mut extra = Vec::new();
        if let Some(field) = stamps.filter(|_| STAMPED && busy.is_none()) {
            busy = (capture.kept.journal.stamp_refusal())
                .or(capture.staged.journal.stamp_refusal())
                .or_else(|| {
                    self.prepare_stamps(&mut points, latest, field, &capture, &named, &mut extra)
                });
        }
        for &Named {
            pending, result, ..
        } in &named
        {
            match busy {
                None => {
                    extra.push((pending.0, Value::Bool(true)));
                    extra.push((result.0, Value::Option(None)));
                }
                Some((code, message)) => {
                    let reason = "admission";
                    extra.push((result.0, failure_value(code, message, reason)));
                }
            }
        }
        let journal = match (unnamed, busy) {
            (Some(sites), refusal) => {
                AdmissionJournal::Unnamed(Box::new(Unnamed { sites, refusal }))
            }
            (None, Some(refusal)) if STAMPED && stamps.is_some() => {
                AdmissionJournal::Unnamed(Box::new(Unnamed {
                    sites: Vec::new(),
                    refusal: Some(refusal),
                }))
            }
            (None, Some((code, message))) if named.is_empty() => AdmissionJournal::Line(
                format!(
                    "write to {} refused at admission ({code}): {message}",
                    decl.name
                )
                .into_boxed_str(),
            ),
            (None, _) => AdmissionJournal::None,
        };
        let (mut steps, mut run) = (Vec::new(), None);
        if busy.is_none() {
            let mut latest = latest.clone();
            steps = points.iter().map(step).collect();
            let copied = latest.row_references();
            let moved = self.shape().apply(&mut latest, &steps);
            let shown = latest.shown(self.limit);
            self.count(|c| {
                c.updates += 1;
                c.probes += moved.probes;
                c.shifts += moved.shifts;
                c.copied += copied + moved.copied + shown.len();
                c.entering += moved.entering;
                c.changed += moved.changed;
                c.leaving += moved.leaving;
            });
            extra.push((self.window.0, Value::list(shown.to_vec())));
            run = Some(latest);
        }
        capture.staged.join(Staged {
            points,
            named,
            admit: busy.is_none(),
            journal,
            steps,
            run,
        });
        Ok(extra
            .into_iter()
            .map(|(slot, value)| (SlotsId(slot), value))
            .collect())
    }

    /// Prepare above the window's leading row and the last point already prepared
    /// this turn. A colliding add may leave the leading row unchanged.
    #[inline(never)]
    pub(super) fn prepare_stamps(
        &self,
        points: &mut [Point],
        run: &Run,
        field: usize,
        capture: &Capture,
        named: &[Named],
        writes: &mut Vec<(u32, Value)>,
    ) -> Option<(&'static str, &'static str)> {
        let prior = capture.staged.points.last().or(capture.kept.points.last());
        let (floor, leading) = match prior {
            Some(Point::Add(fields) | Point::Put(fields)) => {
                #[cfg(debug_assertions)]
                self.count(|c| c.stamp_floor_reads += 1);
                let value = match fields[field] {
                    Field::Number(v) | Field::Float(v) => v,
                    Field::Int(v) => v as f64,
                    _ => unreachable!("the selected order field is numeric"),
                };
                (value, &[][..])
            }
            None => (f64::NEG_INFINITY, run.shown(1)),
            _ => unreachable!("the selected writes add or put rows"),
        };
        let fix = self.stamp_rows(points, leading, field, floor).err()?;
        let code = "collection-exhausted";
        if prior.is_some() {
            writes.push((self.window.0, self.presented_value()));
            // Kept names come first so a repeated site restores its oldest status.
            let mut restored = Vec::new();
            for name in capture.kept.named.iter().chain(&capture.staged.named) {
                if restored.contains(&name.result) {
                    continue;
                }
                restored.push(name.result);
                writes.push((name.pending.0, name.before.0.clone()));
                if !named.iter().any(|current| current.result == name.result) {
                    writes.push((name.result.0, failure_value(code, fix, "admission")));
                }
            }
        }
        Some((code, fix))
    }

    pub(super) fn stamp_rows(
        &self,
        points: &mut [Point],
        rows: &[Value],
        field: usize,
        mut floor: f64,
    ) -> Result<(), &'static str> {
        for row in rows {
            #[cfg(debug_assertions)]
            self.count(|c| c.stamp_floor_reads += 1);
            let Value::Record(fields) = row else {
                unreachable!("the ordered window holds rows");
            };
            let value = match fields[field] {
                Value::Number(v) | Value::Float(v) => v,
                Value::Int(v) => v as f64,
                _ => unreachable!("the selected order field is numeric"),
            };
            floor = floor.max(value);
        }
        for point in points {
            #[cfg(debug_assertions)]
            self.count(|c| c.stamped_points += 1);
            let (Point::Add(fields) | Point::Put(fields)) = point else {
                unreachable!("the selected writes add or put rows");
            };
            match &mut fields[field] {
                Field::Number(value) | Field::Float(value) => {
                    *value = value.max(floor.next_up());
                    if !value.is_finite() {
                        return Err("a collection with room above its highest write stamp");
                    }
                    floor = *value;
                }
                Field::Int(value) => {
                    let next = if floor.is_finite() {
                        (floor as i64).saturating_add(1)
                    } else {
                        exact_plan::numeric::I53_MIN
                    };
                    let bumped = (*value).max(next);
                    if !exact_plan::numeric::is_i53(bumped) {
                        return Err("a collection with room above its highest write stamp");
                    }
                    *value = bumped;
                    floor = bumped as f64;
                }
                _ => unreachable!("the selected order field is numeric"),
            }
        }
        Ok(())
    }
}
