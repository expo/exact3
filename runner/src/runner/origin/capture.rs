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
                .map(|(place, f)| {
                    (
                        *place,
                        match f {
                            Field::Text(s) => Value::str(s),
                            Field::Number(n) => Value::Number(*n),
                            Field::Bool(b) => Value::Bool(*b),
                        },
                    )
                })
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
    pub(super) fn capture(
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
        let busy = match state.phase {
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
        let journal = busy.filter(|_| named.is_empty()).map(|(code, message)| {
            format!(
                "write to {} refused at admission ({code}): {message}",
                decl.name
            )
        });
        // An admitted edit's rows are in the list in the turn that admits it: its points
        // apply to a copy of the run this public turn presents so far (one copy of the
        // run's row references), and the slot takes the rows the list presents (a second).
        let (mut steps, mut run) = (Vec::new(), None);
        if busy.is_none() {
            steps = points.iter().map(step).collect();
            let mut latest = (capture.staged.run.clone())
                .or_else(|| capture.kept.run.clone())
                .unwrap_or_else(|| state.presented.clone());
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
