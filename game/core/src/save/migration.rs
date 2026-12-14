use super::*;
use crate::data::{LoadReport, Migration};

type PrepareLoad = fn(
    &[u8],
    Calls,
    Rc<Schema>,
    Option<Fault>,
    Option<crate::HierFault>,
    Option<&crate::Content>,
) -> Result<Sim, LoadError>;
#[allow(clippy::too_many_arguments)]
fn migrated_load(
    bytes: &[u8],
    calls: Calls,
    schema: Rc<Schema>,
    fault: Option<Fault>,
    hier: Option<crate::HierFault>,
    source: Option<&crate::Content>,
    report: Option<(Prepare, &mut LoadReport)>,
) -> Result<Sim, LoadError> {
    let identity = Sim::identity_of(bytes)?;
    let definition = schema
        .registration
        .load_hook
        .as_ref()
        .map(|m| m.definition());
    let steps = definition.and_then(|m| m.paths.iter().find(|p| p.0 == identity));
    let mut unreported = LoadReport::default();
    let migrated = if steps.is_some() || report.is_some() {
        let (run, report) = report.unwrap_or((prepare::<false>, &mut unreported));
        Some(run(
            bytes,
            &schema,
            calls,
            steps.map_or(&[], |p| &p.1),
            report,
            definition.map_or(0, |m| m.fault),
        )?)
    } else {
        None
    };
    let continued = steps.is_some();
    Sim::load_ready(
        migrated.as_deref().unwrap_or(bytes),
        calls,
        schema,
        fault,
        hier,
        source,
        continued,
    )
}
macro_rules! refusals {
    ($( $name:ident ($($arg:ident : $ty:ty),*) = $code:literal : $message:literal; )*) => {
        $(pub(crate) fn $name($($arg: $ty),*) -> crate::data::refusal::Fragment {
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            { crate::data::refusal::Fragment::new(format!($message), $code, vec![$($arg.into()),*]) }
            #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
            { crate::data::refusal::Fragment::delivery($code, vec![$($arg.into()),*]) }
        })*
    };
}
refusals! {
    invalid_continuation(old_logic: u64, old_content: u64, current_logic: u64, current_content: u64, expected_logic: u64, expected_content: u64) = "E0138": "identity ({old_logic:#018x}, {old_content:#018x}) continues into ({current_logic:#018x}, {current_content:#018x}), conflicting with ({expected_logic:#018x}, {expected_content:#018x}); list each earlier identity once, directly under the build identity, with every step needed to reach it";
    invalid_chain(logic: u64, content: u64, target_logic: u64, target_content: u64) = "E0139": "chained migration from ({logic:#018x}, {content:#018x}) toward ({target_logic:#018x}, {target_content:#018x}) is invalid (cycle, fork, unreachable target, duplicate source, or incompatible typed hop); provide a single acyclic chain converging to the build identity";
}
type Prepare =
    fn(&[u8], &Schema, Calls, &[Migration], &mut LoadReport, u8) -> Result<Vec<u8>, LoadError>;
#[derive(Clone)]
pub(crate) struct Migrations {
    current: Identity,
    paths: Vec<(Identity, Vec<Migration>)>,
    fault: u8,
    invalid: Option<(Identity, Identity)>,
    invalid_chain: Option<(Identity, Identity)>,
}
#[derive(Clone)]
pub(crate) struct LoadHook {
    pub(crate) definition: Rc<dyn std::any::Any>,
    pub(crate) check: fn(&dyn std::any::Any) -> Result<(), SimError>,
    pub(super) load: PrepareLoad,
    accepts: fn(&Sim, Identity, Identity) -> bool,
}
impl LoadHook {
    fn definition(&self) -> &Migrations {
        self.definition
            .downcast_ref()
            .expect("migration definition")
    }
}
impl Registration {
    /// Continues `old` directly into `current`. Each old identity is listed once;
    /// steps run in declaration order even when the saved shape already evolves.
    /// Lists never chain: if A to B changes a unit and B to C changes it again,
    /// the list for A must contain both steps with C as its destination.
    /// Registration refuses duplicate sources, self-continuations, and lists
    /// targeting different identities, including a destination listed as a source.
    pub fn continues(self, current: Identity, old: Identity, steps: Vec<Migration>) -> Self {
        let mut migrations = self
            .load_hook
            .as_ref()
            .map(|m| m.definition().clone())
            .unwrap_or(Migrations {
                current,
                paths: Vec::new(),
                fault: 0,
                invalid: None,
                invalid_chain: None,
            });
        if !(current == migrations.current
            && old != current
            && !migrations.paths.iter().any(|p| p.0 == old))
            && migrations.invalid.is_none()
        {
            migrations.invalid = Some((old, current));
        }
        migrations.paths.push((old, steps));
        self.install_migrations(migrations)
    }

    /// Compiles an acyclic multi-hop migration graph converging to `current`
    /// eagerly into `Migrations.paths` (LLP 1183.017 S3).
    ///
    /// Each edge `(from, to, steps)` defines one release-to-release hop.
    /// Refuses self-loops, duplicate sources (forks), cycles, disconnected
    /// edges that never reach `current`, conflicting `current` identities, and
    /// consecutive typed hops whose output shape does not evolve into the next
    /// step's input shape (`E0139`).
    pub fn continues_chain(
        self,
        current: Identity,
        edges: Vec<(Identity, Identity, Vec<Migration>)>,
    ) -> Self {
        let mut migrations = self
            .load_hook
            .as_ref()
            .map(|m| m.definition().clone())
            .unwrap_or(Migrations {
                current,
                paths: Vec::new(),
                fault: 0,
                invalid: None,
                invalid_chain: None,
            });
        let mut err = migrations.invalid_chain;
        if current != migrations.current {
            err.get_or_insert((current, migrations.current));
        }
        // Validate unique outgoing edges and no self-loops or conflicts with existing paths.
        for (i, (from, to, _)) in edges.iter().enumerate() {
            if from == to
                || *from == current
                || migrations.paths.iter().any(|p| p.0 == *from)
                || edges[..i].iter().any(|(other, _, _)| other == from)
            {
                err.get_or_insert((*from, *to));
            }
        }
        if err.is_none() {
            for (start_from, _, _) in &edges {
                let mut visited = Vec::new();
                let mut cur = *start_from;
                let mut flattened: Vec<Migration> = Vec::new();
                while cur != current {
                    if visited.contains(&cur) {
                        err.get_or_insert((*start_from, cur));
                        break;
                    }
                    visited.push(cur);
                    let Some((_, next, hop_steps)) = edges.iter().find(|(f, _, _)| *f == cur)
                    else {
                        err.get_or_insert((*start_from, current));
                        break;
                    };
                    flattened.extend(hop_steps.iter().cloned());
                    cur = *next;
                }
                if err.is_some() {
                    break;
                }
                // Verify consecutive typed steps along the flattened path evolve cleanly.
                let mut live_shapes: Vec<(u64, Shape)> = Vec::new();
                for step in &flattened {
                    let src = step.source();
                    if let Some((in_shape, out_shape)) = step.shapes() {
                        if let Some(pos) = live_shapes.iter().position(|(id, _)| *id == src) {
                            let prev_shape = &live_shapes[pos].1;
                            if prev_shape
                                .evolved(in_shape, src, &mut Wire::default())
                                .is_err()
                            {
                                err.get_or_insert((*start_from, current));
                                break;
                            }
                            live_shapes.remove(pos);
                        }
                        if let Some(dst) = step.destination() {
                            if let Some(pos) = live_shapes.iter().position(|(id, _)| *id == dst) {
                                live_shapes[pos].1 = out_shape.clone();
                            } else {
                                live_shapes.push((dst, out_shape.clone()));
                            }
                        }
                    } else if let Some(pos) = live_shapes.iter().position(|(id, _)| *id == src) {
                        let (_, mut shape) = live_shapes.remove(pos);
                        if let Some(dst) = step.destination() {
                            match &mut shape {
                                Shape::Record(r) => r.id = dst,
                                Shape::Enum(e) => e.id = dst,
                                _ => {}
                            }
                            live_shapes.push((dst, shape));
                        }
                    }
                }
                if err.is_some() {
                    break;
                }
                migrations.paths.push((*start_from, flattened));
            }
        }
        migrations.invalid_chain = err;
        self.install_migrations(migrations)
    }

    fn install_migrations(mut self, migrations: Migrations) -> Self {
        self.load_hook = Some(LoadHook {
            definition: Rc::new(migrations),
            check: |value| {
                let m: &Migrations = value.downcast_ref().expect("migration definition");
                if let Some((old, current)) = m.invalid {
                    return Err(SimError::InitialContent(invalid_continuation(
                        old.logic,
                        old.content,
                        current.logic,
                        current.content,
                        m.current.logic,
                        m.current.content,
                    )));
                }
                if let Some((from, to)) = m.invalid_chain {
                    return Err(SimError::InitialContent(invalid_chain(
                        from.logic,
                        from.content,
                        to.logic,
                        to.content,
                    )));
                }
                Ok(())
            },
            load: |bytes, calls, schema, fault, hier, source| {
                migrated_load(bytes, calls, schema, fault, hier, source, None)
            },
            accepts: |sim, saved, current| {
                sim.world
                    .schema
                    .registration
                    .accepts_identity(saved, current)
            },
        });
        self
    }
    /// Whether a host may load this save under its build identity.
    pub fn accepts_identity(&self, saved: Identity, current: Identity) -> bool {
        saved == current
            || self.load_hook.as_ref().is_some_and(|m| {
                let m = m.definition();
                m.invalid.is_none()
                    && m.invalid_chain.is_none()
                    && current == m.current
                    && m.paths.iter().any(|p| p.0 == saved)
            })
    }
    /// The earlier identities this build accepts, for a host or a kept-save check.
    pub fn continued_identities(&self) -> impl Iterator<Item = Identity> + '_ {
        self.load_hook
            .iter()
            .flat_map(|m| &m.definition().paths)
            .map(|p| p.0)
    }
    /// The build identity a listed save must carry after loading and resaving.
    /// Returns none when this registration has no direct route for `saved`.
    pub fn continuation_target(&self, saved: Identity) -> Option<Identity> {
        self.load_hook
            .as_ref()
            .map(|m| m.definition())
            .filter(|m| {
                m.invalid.is_none()
                    && m.invalid_chain.is_none()
                    && m.paths.iter().any(|p| p.0 == saved)
            })
            .map(|m| m.current)
    }
    /// Breaks migration preparation for its acceptance check.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn migration_seeded(mut self, fault: crate::data::MigrationFault) -> Self {
        let mut m = self
            .load_hook
            .as_ref()
            .expect("register a continuation")
            .definition()
            .clone();
        m.fault = fault as u8 + 1;
        self.load_hook.as_mut().unwrap().definition = Rc::new(m);
        self
    }
}
impl Sim {
    /// The host's identity check, present only when a continuation is registered.
    pub fn identity_acceptance(&self) -> Option<fn(&Sim, Identity, Identity) -> bool> {
        self.world
            .schema
            .registration
            .load_hook
            .as_ref()
            .map(|h| h.accepts)
    }
    /// Whether the current world lists the saved identity under this build.
    pub fn accepts_identity(&self, saved: Identity, current: Identity) -> bool {
        self.world
            .schema
            .registration
            .accepts_identity(saved, current)
    }
    /// Counts ordinary migration row work without collecting field changes.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn load_migration_work<G: Game>(bytes: &[u8]) -> Result<(Sim, LoadReport), LoadError> {
        let mut work = LoadReport::default();
        let calls = Calls::of::<G>();
        let schema = Rc::new(Schema::new((calls.registration)()).map_err(LoadError::Registration)?);
        #[cfg(debug_assertions)]
        schema
            .check_layouts((calls.args_shape)())
            .map_err(LoadError::Registration)?;
        migrated_load(
            bytes,
            calls,
            schema,
            None,
            None,
            None,
            Some((prepare::<false>, &mut work)),
        )
        .map(|sim| (sim, work))
    }
    /// Loads and reports changed, defaulted and removed records and field tags.
    pub fn load_reported<G: Game>(bytes: &[u8]) -> Result<(Sim, LoadReport), LoadError> {
        Self::load_reported_with::<G>(bytes, None)
    }
    /// A reported load with the source for any supplied content the save names.
    pub fn load_reported_with<G: Game>(
        bytes: &[u8],
        source: Option<&crate::Content>,
    ) -> Result<(Sim, LoadReport), LoadError> {
        let mut report = LoadReport::default();
        let calls = Calls::of::<G>();
        let schema = Rc::new(Schema::new((calls.registration)()).map_err(LoadError::Registration)?);
        #[cfg(debug_assertions)]
        schema
            .check_layouts((calls.args_shape)())
            .map_err(LoadError::Registration)?;
        migrated_load(
            bytes,
            calls,
            schema,
            None,
            None,
            source,
            Some((prepare::<true>, &mut report)),
        )
        .map(|sim| (sim, report))
    }
}
struct Plan<'a> {
    id: u64,
    old: &'a Shape,
    now: Shape,
    steps: Vec<(&'a Migration, Wire)>,
    removed: bool,
    convert: Option<Shape>,
    #[cfg(all(test, debug_assertions))]
    work: &'a super::LoadWork,
}
impl<'a> Plan<'a> {
    fn new(
        id: u64,
        old: &'a Shape,
        steps: &'a [Migration],
        _schema: &'a Schema,
    ) -> Result<Self, LoadError> {
        let mut p = Self {
            id,
            old,
            now: old.clone(),
            steps: Vec::new(),
            removed: false,
            convert: None,
            #[cfg(all(test, debug_assertions))]
            work: &_schema.registration.load_work,
        };
        for step in steps {
            if step.source() != p.id {
                continue;
            }
            let mut wire = Wire::default();
            if let Some((shape, _)) = step.shapes() {
                p.now.evolved(shape, p.id, &mut wire)?;
            }
            p.steps.push((step, wire));
            let Some(id) = step.destination() else {
                p.removed = true;
                break;
            };
            p.id = id;
            if let Some((_, shape)) = step.shapes() {
                p.now = shape.clone();
            }
            match &mut p.now {
                Shape::Record(r) => r.id = id,
                Shape::Enum(e) => e.id = id,
                _ => {}
            }
        }
        Ok(p)
    }
    fn finish<const REPORT: bool>(&mut self, now: Shape) -> Result<Wire, DecodeError> {
        let mut wire = Wire::default();
        self.now.evolved(&now, self.id, &mut wire)?;
        if REPORT {
            self.convert = Some(std::mem::replace(&mut self.now, now));
        }
        Ok(wire)
    }
    fn row<const REPORT: bool>(
        &self,
        r: &mut Reader,
        out: &mut Writer,
        report: &mut LoadReport,
    ) -> Result<bool, DecodeError> {
        let before = r.rest();
        self.old.skip(r)?;
        let before = &before[..before.len() - r.rest().len()];
        let mut value = Some(before.to_vec());
        for (step, wire) in &self.steps {
            let Some(bytes) = value else {
                break;
            };
            let (mut r, mut w) = (Reader::evolving(&bytes, wire), Writer::new());
            let kept = step.rewrite(&mut r, &mut w)?;
            r.finish()?;
            value = kept.then(|| w.into_bytes());
        }
        if REPORT {
            if let (Some(bytes), Some(shape)) = (&value, &self.convert) {
                let mut w = Writer::new();
                shape.convert(
                    &self.now,
                    &mut Reader::new(bytes),
                    &[],
                    &mut crate::data::Bytes::Write(&mut w),
                    &mut Vec::new(),
                )?;
                value = Some(w.into_bytes());
            }
            self.changes(report, before, value.as_deref())?;
        }
        #[cfg(debug_assertions)]
        if !REPORT {
            report.record(
                crate::data::record_id(self.old),
                !self.steps.is_empty(),
                false,
                value.is_none(),
            );
        }
        out.raw(value.as_deref().unwrap_or_default());
        Ok(value.is_some())
    }
    fn changes(
        &self,
        report: &mut LoadReport,
        before: &[u8],
        after: Option<&[u8]>,
    ) -> Result<(), DecodeError> {
        let (old, now) = (self.old, &self.now);
        let id = crate::data::record_id(old);
        let migrated = !self.steps.is_empty();
        let removed = after.is_none();
        let changed = !removed
            && (before != after.unwrap() || old.evolved(now, id, &mut Wire::default()).is_err());
        let at = report.record(id, migrated, changed, removed);
        if let (Shape::Record(a), Shape::Record(b)) = (old, now) {
            if removed {
                #[cfg(all(test, debug_assertions))]
                if self.work.scan_removed {
                    let count: u64 = a
                        .fields
                        .iter()
                        .map(|f| report.field_counted(id, f.tag, false, false, true))
                        .sum();
                    self.work.removed.set(self.work.removed.get() + count);
                    return Ok(());
                }
                let _count = report.removed_fields(id, &a.fields);
                #[cfg(all(test, debug_assertions))]
                self.work.removed.set(self.work.removed.get() + _count);
                return Ok(());
            }
            let left = LoadReport::field_bytes(a, before)?;
            let right = after
                .map(|bytes| LoadReport::field_bytes(b, bytes))
                .transpose()?;
            for (i, f) in a.fields.iter().enumerate() {
                let other = b.fields.iter().position(|n| n.tag == f.tag);
                let gone = removed || other.is_none();
                let changed = !gone
                    && (f
                        .shape
                        .evolved(&b.fields[other.unwrap()].shape, id, &mut Wire::default())
                        .is_err()
                        || left[i] != right.as_ref().unwrap()[other.unwrap()]);
                report.field(id, f.tag, changed, false, gone);
            }
            if !removed {
                let supplied = match self.convert.as_ref().unwrap_or(now) {
                    Shape::Record(record) => record,
                    _ => b,
                };
                report.records[at].defaulted += u64::from(report.defaults(id, a, supplied, b));
                report_nested_record_fields(
                    report,
                    a,
                    b,
                    supplied,
                    &left,
                    right.as_ref().unwrap(),
                )?;
            }
        } else if let (Shape::Enum(a), Shape::Enum(b)) = (old, now) {
            if let Some(after_bytes) = after {
                if before.len() >= 4 && after_bytes.len() >= 4 {
                    let old_tag = u32::from_le_bytes(before[..4].try_into().unwrap());
                    let new_tag = u32::from_le_bytes(after_bytes[..4].try_into().unwrap());
                    if old_tag == new_tag {
                        if let (Some(va), Some(vb)) = (
                            a.variants.iter().find(|v| v.tag == old_tag),
                            b.variants.iter().find(|v| v.tag == new_tag),
                        ) {
                            let vid = crate::data::variant_id(a.id, old_tag);
                            let vsupplied = match self.convert.as_ref().unwrap_or(now) {
                                Shape::Enum(e) => e
                                    .variants
                                    .iter()
                                    .find(|v| v.tag == new_tag)
                                    .map_or(&vb.fields[..], |v| &v.fields[..]),
                                _ => &vb.fields[..],
                            };
                            let defaulted = report_record_fields_nested(
                                report,
                                vid,
                                &va.fields,
                                &vb.fields,
                                vsupplied,
                                &before[4..],
                                &after_bytes[4..],
                            )?;
                            report.records[at].defaulted += u64::from(defaulted);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn fields_bytes(fields: &[crate::data::Field], bytes: &[u8]) -> Result<Vec<Vec<u8>>, DecodeError> {
    let mut r = Reader::new(bytes);
    fields
        .iter()
        .map(|f| {
            let start = r.rest();
            f.shape.skip(&mut r)?;
            Ok(start[..start.len() - r.rest().len()].to_vec())
        })
        .collect()
}

fn report_record_fields_nested(
    report: &mut LoadReport,
    id: u64,
    old_fields: &[crate::data::Field],
    now_fields: &[crate::data::Field],
    supplied_fields: &[crate::data::Field],
    before: &[u8],
    after: &[u8],
) -> Result<bool, DecodeError> {
    let left = fields_bytes(old_fields, before)?;
    let right = fields_bytes(now_fields, after)?;
    for (i, f) in old_fields.iter().enumerate() {
        let other = now_fields.iter().position(|n| n.tag == f.tag);
        let gone = other.is_none();
        let changed = !gone
            && (f
                .shape
                .evolved(&now_fields[other.unwrap()].shape, id, &mut Wire::default())
                .is_err()
                || left[i] != right[other.unwrap()]);
        report.field(id, f.tag, changed, false, gone);
    }
    let mut defaulted = false;
    for f in now_fields {
        if !old_fields.iter().any(|o| o.tag == f.tag) {
            let changed = supplied_fields.iter().any(|s| s.tag == f.tag);
            report.field(id, f.tag, changed, !changed, false);
            defaulted |= !changed;
        }
    }
    let a_rec = crate::data::Record {
        id,
        name: "",
        fields: old_fields.to_vec(),
        retired: crate::data::Retired::default(),
    };
    let b_rec = crate::data::Record {
        id,
        name: "",
        fields: now_fields.to_vec(),
        retired: crate::data::Retired::default(),
    };
    let s_rec = crate::data::Record {
        id,
        name: "",
        fields: supplied_fields.to_vec(),
        retired: crate::data::Retired::default(),
    };
    report_nested_record_fields(report, &a_rec, &b_rec, &s_rec, &left, &right)?;
    Ok(defaulted)
}

fn report_nested_record_fields(
    report: &mut LoadReport,
    a: &crate::data::Record,
    b: &crate::data::Record,
    supplied: &crate::data::Record,
    left: &[Vec<u8>],
    right: &[Vec<u8>],
) -> Result<(), DecodeError> {
    for (i, f_old) in a.fields.iter().enumerate() {
        let Some(j) = b.fields.iter().position(|n| n.tag == f_old.tag) else {
            continue;
        };
        let f_new = &b.fields[j];
        let f_sup = supplied
            .fields
            .iter()
            .find(|s| s.tag == f_old.tag)
            .map(|s| &s.shape);
        match (&f_old.shape, &f_new.shape) {
            (Shape::Record(na), Shape::Record(nb)) if na.id == nb.id => {
                let ns = match f_sup {
                    Some(Shape::Record(r)) => &r.fields[..],
                    _ => &nb.fields[..],
                };
                report_record_fields_nested(
                    report, na.id, &na.fields, &nb.fields, ns, &left[i], &right[j],
                )?;
            }
            (Shape::Option(oa), Shape::Option(ob)) => {
                if let (Shape::Record(na), Shape::Record(nb)) = (oa.as_ref(), ob.as_ref()) {
                    if na.id == nb.id && !left[i].is_empty() && !right[j].is_empty() {
                        match (left[i][0] != 0, right[j][0] != 0) {
                            (true, true) => {
                                let ns = match f_sup {
                                    Some(Shape::Option(os)) => match os.as_ref() {
                                        Shape::Record(r) => &r.fields[..],
                                        _ => &nb.fields[..],
                                    },
                                    _ => &nb.fields[..],
                                };
                                report_record_fields_nested(
                                    report,
                                    na.id,
                                    &na.fields,
                                    &nb.fields,
                                    ns,
                                    &left[i][1..],
                                    &right[j][1..],
                                )?;
                            }
                            (true, false) => {
                                for f in &na.fields {
                                    report.field(na.id, f.tag, false, false, true);
                                }
                            }
                            (false, true) => {
                                for f in &nb.fields {
                                    report.field(nb.id, f.tag, true, false, false);
                                }
                            }
                            (false, false) => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn prepare<const REPORT: bool>(
    bytes: &[u8],
    schema: &Schema,
    calls: Calls,
    steps: &[Migration],
    report: &mut LoadReport,
    fault: u8,
) -> Result<Vec<u8>, LoadError> {
    let fault = if cfg!(debug_assertions) { fault } else { 0 };
    let steps = if !REPORT && fault == 10 {
        &[][..]
    } else {
        steps
    };
    let p = Parsed::read_registered(bytes, schema)?;
    let store = Store::new(64, vec![]);
    let allocator = store.decode_allocator(&mut Reader::new(p.allocator))?;
    let mut args = Plan::new(
        crate::data::record_id(&p.args_shape),
        &p.args_shape,
        steps,
        schema,
    )?;
    let queued_wire = args.finish::<REPORT>((calls.args_shape)())?;
    let mut argument = |bytes: &[u8]| -> Result<Vec<u8>, LoadError> {
        let (mut r, mut w) = (Reader::new(bytes), Writer::new());
        if !args.row::<REPORT>(&mut r, &mut w, report)? {
            return Err(DecodeError::Reshaped { ty: args.id }.into());
        }
        r.finish()?;
        Ok(w.into_bytes())
    };
    let arguments = argument(p.args)?;
    let sealed = if !p.resources.iter().any(|r| r.digest.is_some()) {
        arguments.clone()
    } else if fault == 6 {
        p.content_args.to_vec()
    } else {
        argument(p.content_args)?
    };
    let (mut pending, moves, anchors) = Pending::read(p.input, p.version)?;
    pending.validate(crate::Tick(p.tick), &moves, &anchors.primary)?;
    for bytes in pending.arguments() {
        if fault != 7 {
            *bytes = argument(bytes)?;
            if REPORT && fault != 12 {
                settle_queued(calls, bytes, &Wire::default(), !queued_wire.is_empty())?;
            }
        }
    }
    pending.migrate_content(steps);
    let mut columns = Vec::new();
    let mut resources = Vec::new();
    for (entries, values, to, column) in [
        (&p.columns, &p.column_rows, &mut columns, true),
        (&p.resources, &p.resource_values, &mut resources, false),
    ] {
        for (entry, bytes) in entries.iter().zip(values) {
            let Some(shape) = &entry.shape else {
                let mut id = Some(entry.id);
                for step in steps {
                    if id == Some(step.source()) && !step.is_typed() {
                        id = step.destination();
                    }
                }
                if let Some(id) = id {
                    to.push((id, None, entry.digest, bytes.to_vec()));
                }
                continue;
            };
            let mut plan = Plan::new(entry.id, shape, steps, schema)?;
            if fault == 8 && plan.removed {
                plan.removed = false;
                plan.steps.clear();
            }
            if fault == 9 && plan.id != entry.id {
                plan.id = entry.id;
                plan.now = shape.clone();
            }
            let selected = !plan.steps.is_empty();
            if !REPORT && fault != 1 && plan.steps.iter().all(|(step, _)| !step.is_typed()) {
                if !plan.removed {
                    to.push((plan.id, Some(plan.now), None, bytes.to_vec()));
                }
                continue;
            }
            let target = if column {
                schema.registration.saved_column(plan.id).map(|(_, s)| s)
            } else {
                schema
                    .resources
                    .iter()
                    .find(|r| r.id == plan.id)
                    .map(|r| (r.shape)())
            };
            if !plan.removed && (REPORT || fault != 0) {
                let target = target.ok_or(if column {
                    LoadError::UnknownComponent { id: plan.id }
                } else {
                    LoadError::UnknownResource { id: plan.id }
                })?;
                let mut wire = Wire::default();
                if !selected
                    && fault != 1
                    && shape.evolved(&target, entry.id, &mut wire).is_ok()
                    && wire.is_empty()
                {
                    to.push((entry.id, Some(shape.clone()), None, bytes.to_vec()));
                    continue;
                }
                if fault == 2 {
                    shape.evolved(&target, entry.id, &mut Wire::default())?;
                }
                if fault == 3
                    && shape
                        .evolved(&target, entry.id, &mut Wire::default())
                        .is_ok()
                {
                    plan.steps.clear();
                    plan.now = shape.clone();
                }
                plan.finish::<REPORT>(target)?;
            }
            let mut value = if column {
                exact_game_store::Column::rewrite_saved(bytes, &allocator, |r, w| {
                    plan.row::<REPORT>(r, w, report)
                })?
            } else {
                let (mut r, mut w, mut value) = (Reader::new(bytes), Writer::new(), Writer::new());
                let present = r.bool()? && plan.row::<REPORT>(&mut r, &mut value, report)?;
                r.finish()?;
                w.bool(present);
                w.raw(value.as_bytes());
                w.into_bytes()
            };
            if fault == 4 && column {
                let prefix = |bytes: &[u8]| {
                    4 + u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize * 8
                };
                value = [&bytes[..prefix(bytes)], &value[prefix(&value)..]].concat();
            }
            if !plan.removed {
                to.push((plan.id, Some(plan.now), None, value));
            }
        }
    }
    for entries in [&mut columns, &mut resources] {
        crate::data::shared_sort_by_key(entries, |e| e.0);
    }
    let mut w = Writer::new();
    w.raw(MAGIC);
    w.u32(VERSION);
    let identity = schema
        .registration
        .load_hook
        .as_ref()
        .map(|m| m.definition())
        .filter(|m| m.paths.iter().any(|path| path.0 == p.identity))
        .map_or(p.identity, |m| m.current);
    let identity = if fault == 11 { p.identity } else { identity };
    identity.encode(&mut w);
    w.u32(p.hz);
    w.u64(CHANCE_ID);
    args.now.encode(&mut w);
    for entries in [&columns, &resources] {
        w.len(entries.len());
        for (id, shape, digest, _) in entries {
            w.u64(*id);
            if let Some(shape) = shape {
                w.u8(PACKED);
                shape.encode(&mut w);
            } else {
                w.u8(CONTENT);
                w.u64(digest.unwrap());
            }
        }
    }
    w.u64(p.tick);
    w.u64(p.seed);
    w.bytes(&arguments);
    if resources.iter().any(|r| r.2.is_some()) {
        w.bytes(&sealed);
    }
    w.bytes(p.allocator);
    for (_, _, _, bytes) in columns.iter().chain(&resources) {
        w.bytes(bytes);
    }
    w.section(|w| {
        pending.write(&moves, &anchors, w);
    });
    w.bytes(p.messages);
    w.bytes(p.cues);
    w.u64(p.digest);
    w.len(p.capabilities.len());
    for (name, bytes) in &p.capabilities {
        w.str(name);
        w.bytes(bytes);
    }
    Ok(w.into_bytes())
}
