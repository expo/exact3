//! Full origin & served collection engine (`Collecting`) directly over [`CoreEngine`]
//! and [`exact_collection_door::Collections`] (LLP 1172.026.006 §9, LLP 1210.003 D1).

use crate::catalog::{field_number, shape_id};
use crate::door::{CollectionCapability, Draws, Origin};
use crate::links::{CollectionLinks, SelectedCollection};
use exact_collection_api::{Cut, Key, Row, Value as RecordValue};
use exact_collection_door::{
    collection_id, CollectionKind, CollectionOp, CollectionReply, CollectionWork, Collections,
    Edit, EditDelivery, EditReply, OperationId, OriginHead, Write,
};
use exact_core_engine::{
    plain_host, Capability as CoreCapability, CoreEngine, DataPath, HostInputs,
};
use exact_engine_api::host_seams::held::Held;
use exact_engine_api::host_seams::vm::{self, Column};
use exact_engine_api::reply_authority::{ReplyEpoch, ReplyStamp};
use exact_engine_api::{
    Acknowledgement, Answered, ArmedDeadline, Arrival, Call, Calls, CapabilityInfo, ClockFiring,
    Deadline, Deadlines, Engine, Event, Kind, Platform, Question, Refusal, Reply, Revision,
    ShownIdentity, ShownInput, ShownInputs, StyledPlatform, Ticket, Turn, Verdict, Viewport, Work,
};
use exact_plan::collection::{
    Admission, CollectionPlan, Declaration, Operation, WriteSite, SERVED,
};
use exact_plan::{
    ActionsId, ActionsRow, Code, EventKind, Plan, SlotsId, SlotsRow, TypeKind, TypesId, TypesRow,
    Value, WritesRange, WritesRow,
};
use exact_style_api::metrics::Column as StyleColumn;
use std::collections::{BTreeMap, VecDeque};

const FIRST_TICKET: Ticket = 1 << 48;
const SOURCE_FIRST_TICKET: Ticket = 1 << 49;
const OWNER: u64 = 1;
const DEFAULT_WINDOW_LIMIT: usize = 64;

/// A recorded 16-byte key draw during an origin turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedDraw {
    pub turn: u64,
    pub bytes: [u8; 16],
}

/// Refusal returned when replay draws do not match live collection turns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrawRefusal {
    Exhausted,
    Unconsumed(usize),
}

/// Counts of served collection source requests and replace operations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServedCounts {
    pub requests: usize,
    pub replaces: usize,
    pub refused: usize,
}

/// Development counts of collection window reads and rows read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OriginCounts {
    pub reads: usize,
    pub read_rows: usize,
}

/// Capability minted for a served collection's HTTP fetch request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCapability {
    pub ticket: Ticket,
    pub session: u64,
    pub generation: u64,
    pub owner: u64,
    pub stamp: ReplyStamp,
}

/// Capability of [`Collecting`]'s one-shot work: inner [`CoreEngine`] or served source.
#[derive(Clone, Debug)]
pub enum Capability {
    Engine(CoreCapability),
    Source(SourceCapability),
}

#[derive(Clone, Copy)]
struct IssuedCollection {
    kind: CollectionKind,
    op: Option<OperationId>,
    read: u64,
    spent: bool,
}

struct DoorState {
    stamp: ReplyStamp,
    generation: u64,
    next_ticket: Ticket,
    issued: BTreeMap<Ticket, IssuedCollection>,
}

impl DoorState {
    fn new(session: u64) -> Result<Self, String> {
        let mut epoch = ReplyEpoch::default();
        let c = epoch.construction(session);
        let gen = u64::from(c.stamp.scene_generation()?);
        Ok(Self {
            stamp: c.stamp,
            generation: gen,
            next_ticket: FIRST_TICKET,
            issued: BTreeMap::new(),
        })
    }

    fn mint(
        &mut self,
        session: u64,
        kind: CollectionKind,
        op: Option<OperationId>,
        read: u64,
    ) -> CollectionCapability {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.issued.insert(
            ticket,
            IssuedCollection {
                kind,
                op,
                read,
                spent: false,
            },
        );
        CollectionCapability::from_parts(
            ticket,
            session,
            self.generation,
            OWNER,
            kind,
            op,
            self.stamp,
        )
    }
}

struct RowField {
    name: String,
    number: u32,
}

struct ServedState {
    url: String,
    method: String,
    key_index: usize,
    second_key: Option<usize>,
    field_pointers: Vec<String>,
    pending_ticket: Option<Ticket>,
    pending_replace: Option<Vec<Row>>,
    closed: bool,
    counts: ServedCounts,
}

/// Collection-enabled [`CoreEngine`] wrapper speaking [`Engine`], [`Calls`],
/// [`Collections`], [`ShownInputs`], and [`Deadlines`] (LLP 1210.003 D1).
pub struct Collecting {
    engine: CoreEngine,
    session: u64,
    app_id: String,
    declaration: Declaration,
    collection: exact_collection_api::CollectionId,
    shape: u32,
    key_index: usize,
    fields: Vec<RowField>,
    set_window_action: ActionsId,
    set_places: BTreeMap<usize, Vec<u32>>,
    door: DoorState,
    draws: Draws,
    recorded_draws: Vec<RecordedDraw>,
    draw_refusal: Option<DrawRefusal>,
    writer_epoch: u64,
    next_op_counter: u64,
    opened: bool,
    open_taken: bool,
    head: Option<OriginHead>,
    rows: Vec<Row>,
    pending_work: VecDeque<CollectionOp>,
    in_flight_edits: BTreeMap<(u64, u64), Vec<Write>>,
    unconfirmed_count: usize,
    rollbacks_owed_count: usize,
    unstored_replies_count: usize,
    unshown_refusals_count: usize,
    next_read_id: u64,
    latest_read_id: u64,
    counts: OriginCounts,
    served: Option<ServedState>,
    next_source_ticket: Ticket,
    cancelled_source_tickets: Vec<Ticket>,
    pending_source_work: Vec<Work<Capability>>,
    last_event_node: Option<u32>,
}

fn row_fields(plan: &Plan, declaration: &Declaration) -> Result<Vec<RowField>, String> {
    let shape = plan.type_(declaration.shape);
    if shape.kind != TypeKind::Record {
        return Err("collection shape is not a record".into());
    }
    let mut out = Vec::new();
    for (idx, fid) in shape.fields.iter().enumerate() {
        let name = plan.str(plan.field(fid).name).to_string();
        out.push(RowField {
            name,
            number: field_number(idx as u32),
        });
    }
    Ok(out)
}

fn set_places(
    sites: &[WriteSite],
    mut read: impl FnMut(&WriteSite) -> Option<Vec<u32>>,
) -> BTreeMap<usize, Vec<u32>> {
    let mut places = BTreeMap::new();
    for (at, site) in sites
        .iter()
        .enumerate()
        .filter(|(_, s)| s.operation == Operation::Set)
    {
        if let Some(fields) = read(site) {
            places.insert(at, fields);
        }
    }
    places
}

/// Inject the collection window root slot and a synthetic `set_window` action into `plan`.
fn wire_window(plan: &mut Plan, declaration: &Declaration) -> Result<(SlotsId, ActionsId), String> {
    let list_ty = match plan
        .types
        .iter()
        .position(|t| t.kind == TypeKind::List && t.elem == Some(declaration.shape))
    {
        Some(at) => TypesId(at as u32),
        None => {
            let name = plan.types[declaration.shape.0 as usize].name;
            plan.types.push(TypesRow {
                kind: TypeKind::List,
                elem: Some(declaration.shape),
                fields: Default::default(),
                name,
            });
            TypesId(plan.types.len() as u32 - 1)
        }
    };
    let region = declaration.region.0 as usize;
    // Collection windows are already bounded by `Collecting`; strip `virtualized` from the
    // enclosing list node so `CoreEngine` admits collection plans with sibling status regions.
    if let Some(list_node) = plan.regions[region].parent {
        let range = plan.node(list_node).bindings;
        let kept: Vec<_> = range
            .iter()
            .map(|id| plan.binding(id).clone())
            .filter(|b| {
                !(b.kind == exact_plan::BindingKind::Prop
                    && b.id == exact_scene_schema::PropId::Virtualized as u16)
            })
            .collect();
        if kept.len() != range.len as usize {
            let start = plan.bindings.len() as u32;
            plan.bindings.to_mut().extend(kept);
            let len = plan.bindings.len() as u32 - start;
            plan.nodes.to_mut()[list_node.0 as usize].bindings =
                exact_plan::BindingsRange { start, len };
        }
    }
    let init = plan.regions[region].subject;
    let slot_name = exact_plan::StrId(plan.strings.len() as u32);
    plan.strings.push(declaration.name.clone());
    let slot = SlotsId(plan.slots.len() as u32);
    plan.slots.push(SlotsRow {
        name: slot_name,
        ty: list_ty,
        init,
        owner: None,
        late: false,
        persist: false,
    });
    let mut subj_asm = exact_plan::asm::Asm::new();
    subj_asm.load_slot(slot);
    let subj_bytes = subj_asm.finish();
    let code = plan.code.to_mut();
    let subj_offset = code.len() as u32;
    code.extend_from_slice(&subj_bytes);
    plan.regions[region].subject = Code {
        offset: subj_offset,
        len: subj_bytes.len() as u32,
    };
    let mut act_asm = exact_plan::asm::Asm::new();
    act_asm.load_param(0).store_slot(slot);
    let act_bytes = act_asm.finish();
    let act_offset = code.len() as u32;
    code.extend_from_slice(&act_bytes);
    let act_code = Code {
        offset: act_offset,
        len: act_bytes.len() as u32,
    };
    let param_name = exact_plan::StrId(plan.strings.len() as u32);
    plan.strings.push("rows".to_string());
    let param_start = plan.params.len() as u32;
    plan.params.push(exact_plan::ParamsRow {
        name: param_name,
        ty: list_ty,
    });
    let write_start = plan.writes.len() as u32;
    plan.writes.push(WritesRow { slot });
    let act_name = exact_plan::StrId(plan.strings.len() as u32);
    plan.strings
        .push(format!("__exact_window_{}", declaration.name));
    let action_id = ActionsId(plan.actions.len() as u32);
    plan.actions.push(ActionsRow {
        name: act_name,
        params: exact_plan::ParamsRange {
            start: param_start,
            len: 1,
        },
        writes: WritesRange {
            start: write_start,
            len: 1,
        },
        body: act_code,
    });
    Ok((slot, action_id))
}

fn plan_value_to_record(v: &Value) -> Result<RecordValue, String> {
    match v {
        Value::Unit => Ok(RecordValue::Null),
        Value::Bool(b) => Ok(RecordValue::Boolean(*b)),
        Value::Number(n) => Ok(RecordValue::Number(*n)),
        other if other.as_str().is_some() => {
            Ok(RecordValue::Text(other.as_str().unwrap().to_string()))
        }
        Value::Option(None) => Ok(RecordValue::Null),
        Value::Option(Some(inner)) => plan_value_to_record(inner),
        other => Err(format!("unsupported collection field value: {other:?}")),
    }
}

fn record_to_plan_value(v: &RecordValue) -> Value {
    match v {
        RecordValue::Null => Value::Option(None),
        RecordValue::Boolean(b) => Value::Bool(*b),
        RecordValue::Unsigned(u) => Value::Number(*u as f64),
        RecordValue::Signed(i) => Value::Number(*i as f64),
        RecordValue::Number(n) => Value::Number(*n),
        RecordValue::Text(s) => Value::str(s),
        RecordValue::Bytes(b) => Value::str(&String::from_utf8_lossy(b)),
    }
}

fn row_to_plan_record(row: &Row, field_count: usize) -> Value {
    let mut vals = Vec::with_capacity(field_count);
    for idx in 0..field_count {
        if let Some(val) = row.fields.get(idx) {
            vals.push(record_to_plan_value(val));
        } else {
            vals.push(Value::str(""));
        }
    }
    Value::record(vals)
}

fn json_to_record(v: &serde_json::Value) -> RecordValue {
    match v {
        serde_json::Value::Null => RecordValue::Null,
        serde_json::Value::Bool(b) => RecordValue::Boolean(*b),
        serde_json::Value::Number(n) => RecordValue::Number(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => RecordValue::Text(s.clone()),
        other => RecordValue::Text(other.to_string()),
    }
}

fn hex_key(bytes: [u8; 16]) -> String {
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

impl Collecting {
    /// Decode the running inner [`Plan`] (with injected window slot) from an envelope.
    pub fn running_plan(envelope: &[u8]) -> Result<Plan, String> {
        let opened = CollectionPlan::decode_extended(envelope, Admission::Open)
            .map_err(|e| e.to_string())?;
        let mut plan = opened.plan().clone();
        wire_window(&mut plan, opened.declaration())?;
        Ok(plan)
    }

    /// Construct from a collection envelope with plain [`Platform`] measurement.
    pub fn new(
        envelope: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        origin: Origin,
    ) -> Result<Self, String> {
        let opened = CollectionPlan::decode_extended(envelope, Admission::Open)
            .map_err(|e| e.to_string())?;
        let selection = CollectionLinks::for_plan(opened.declaration()).select(opened)?;
        Self::new_selected(selection, session, host, viewport, origin)
    }

    /// Construct from an already-selected collection plan with plain [`Platform`].
    pub fn new_selected(
        selection: SelectedCollection,
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        origin: Origin,
    ) -> Result<Self, String> {
        Self::opened_selected(selection, session, viewport, origin, |plan, _| {
            CoreEngine::new(plan, session, plain_host(viewport, host, StyleColumn::Web))
        })
    }

    /// Construct from an already-selected collection plan with styled [`StyledPlatform`].
    pub fn from_styled_selection<const SHOWN: bool>(
        selection: SelectedCollection,
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        origin: Origin,
    ) -> Result<Self, String> {
        Self::opened_selected(selection, session, viewport, origin, |plan, _| {
            CoreEngine::new(
                plan,
                session,
                HostInputs {
                    viewport,
                    platform,
                    column: StyleColumn::Web,
                },
            )
        })
    }

    /// Construct with a custom [`CoreEngine`] builder (used by development hosts).
    pub fn opened_selected(
        selection: SelectedCollection,
        session: u64,
        _viewport: Viewport,
        origin: Origin,
        inner: impl FnOnce(Plan, &CollectionPlan) -> Result<CoreEngine, String>,
    ) -> Result<Self, String> {
        let opened = selection.plan();
        let declaration = opened.declaration().clone();
        let mut plan = opened.plan().clone();
        let fields = row_fields(&plan, &declaration)?;
        let shape = shape_id(opened)?;
        let field_start = plan.type_(declaration.shape).fields.start;
        let key_index = (declaration.key.0 - field_start) as usize;
        let places = set_places(&declaration.sites, |site| opened.set_fields(site));
        let (_window_slot, set_window_action) = wire_window(&mut plan, &declaration)?;
        let collection = collection_id(&origin.app_id, &declaration.name)
            .map_err(|e| format!("collection {:?}: {e:?}", declaration.name))?;
        let served = if declaration.authority == SERVED {
            let part = declaration
                .served
                .as_ref()
                .ok_or("served collection missing source declaration")?;
            let fetch = plan
                .fetches
                .get(part.source.0 as usize)
                .ok_or("served collection fetch out of range")?;
            let second_key = part.second_key.map(|fid| (fid.0 - field_start) as usize);
            Some(ServedState {
                url: plan.str(fetch.url).to_string(),
                method: plan.str(fetch.method).to_string(),
                key_index,
                second_key,
                field_pointers: part.field_pointers.clone(),
                pending_ticket: None,
                pending_replace: None,
                closed: false,
                counts: ServedCounts::default(),
            })
        } else {
            None
        };
        let engine = inner(plan, opened)?;
        if engine.session_id() != session {
            let built = engine.session_id();
            return Err(format!(
                "the inner engine runs session {built}, not {session}"
            ));
        }
        Ok(Self {
            engine,
            session,
            app_id: origin.app_id,
            declaration,
            collection,
            shape,
            key_index,
            fields,
            set_window_action,
            set_places: places,
            door: DoorState::new(session)?,
            draws: origin.draws,
            recorded_draws: Vec::new(),
            draw_refusal: None,
            writer_epoch: origin.epoch,
            next_op_counter: 1,
            opened: false,
            open_taken: false,
            head: None,
            rows: Vec::new(),
            pending_work: VecDeque::new(),
            in_flight_edits: BTreeMap::new(),
            unconfirmed_count: 0,
            rollbacks_owed_count: 0,
            unstored_replies_count: 0,
            unshown_refusals_count: 0,
            next_read_id: 1,
            latest_read_id: 0,
            counts: OriginCounts::default(),
            served,
            next_source_ticket: SOURCE_FIRST_TICKET,
            cancelled_source_tickets: Vec::new(),
            pending_source_work: Vec::new(),
            last_event_node: None,
        })
    }

    pub fn core(&self) -> &CoreEngine {
        &self.engine
    }

    pub fn core_mut(&mut self) -> &mut CoreEngine {
        &mut self.engine
    }

    /// Read a root slot value by authored name (including the collection window slot).
    pub fn slot(&self, name: &str) -> Option<&Value> {
        self.engine.slot_value(name).ok()
    }

    pub fn opening(&mut self) -> Option<CollectionWork<CollectionCapability>> {
        if self.opened || self.open_taken {
            return None;
        }
        self.open_taken = true;
        let op = CollectionOp::Open {
            app_id: self.app_id.clone(),
            name: self.declaration.name.clone(),
        };
        let capability = self.door.mint(self.session, CollectionKind::Open, None, 0);
        Some(CollectionWork { capability, op })
    }

    pub fn head(&self) -> Option<OriginHead> {
        self.head
    }

    pub fn draws(&self) -> Vec<RecordedDraw> {
        self.recorded_draws.clone()
    }

    pub fn draw_refusal(&self) -> Option<DrawRefusal> {
        self.draw_refusal.clone()
    }

    pub fn finish_replay(&self) -> Result<(), DrawRefusal> {
        if let Draws::Replay(ref rem) = self.draws {
            if !rem.is_empty() {
                return Err(DrawRefusal::Unconsumed(rem.len()));
            }
        }
        Ok(())
    }

    pub fn unsaved(&self) -> usize {
        self.in_flight_edits.len()
            + self
                .pending_work
                .iter()
                .filter(|op| matches!(op, CollectionOp::Edit(_)))
                .count()
    }

    pub fn unconfirmed(&self) -> usize {
        self.unconfirmed_count
    }

    pub fn rollbacks_owed(&self) -> usize {
        self.rollbacks_owed_count
    }

    pub fn unstored_replies(&self) -> usize {
        self.unstored_replies_count
    }

    pub fn unshown_refusals(&self) -> usize {
        self.unshown_refusals_count
    }

    pub fn served_counts(&self) -> Option<ServedCounts> {
        self.served.as_ref().map(|s| s.counts)
    }

    pub fn counts(&self) -> OriginCounts {
        self.counts
    }

    pub fn window_limit(&self) -> Option<usize> {
        self.opened.then_some(DEFAULT_WINDOW_LIMIT)
    }

    pub fn close_served(&mut self) {
        if let Some(served) = &mut self.served {
            served.closed = true;
            if let Some(ticket) = served.pending_ticket.take() {
                self.cancelled_source_tickets.push(ticket);
            }
            self.pending_source_work.clear();
        }
    }

    fn sync_window_into_core(&mut self) -> Result<(), String> {
        let field_count = self.fields.len();
        let values: Vec<Value> = self
            .rows
            .iter()
            .map(|r| row_to_plan_record(r, field_count))
            .collect();
        self.engine
            .run_action(self.set_window_action, &[Value::list(values)])
    }

    fn enqueue_read(&mut self) {
        self.pending_work.push_back(CollectionOp::Read {
            from: Cut::Low,
            limit: DEFAULT_WINDOW_LIMIT,
        });
    }

    fn maybe_stage_action_write(&mut self, action: ActionsId, params: &[Value]) {
        let matching: Vec<(usize, WriteSite)> = self
            .declaration
            .sites
            .iter()
            .enumerate()
            .filter(|(_, s)| s.action == action)
            .map(|(i, s)| (i, s.clone()))
            .collect();
        if matching.is_empty() {
            return;
        }
        let Some(session) = self.engine.session() else {
            return;
        };
        let plan = self.engine.plan();
        let slots: Vec<Value> = (0..plan.slots.len())
            .map(|i| {
                session
                    .slot(SlotsId(i as u32))
                    .cloned()
                    .unwrap_or(Value::Unit)
            })
            .collect();
        let derives: Vec<Option<Value>> = (0..plan.derives.len())
            .map(|i| session.derive(exact_plan::DerivesId(i as u32)).cloned())
            .collect();
        let resources: Vec<Option<Held>> = (0..plan.resources.len())
            .map(|i| {
                DataPath::resource_value(&self.engine, i)
                    .cloned()
                    .map(Held::new)
            })
            .collect();
        let strings = vm::Strings::new(plan);
        let env = vm::Env {
            demand: None,
            plan,
            strings: &strings,
            router: None,
            format: None,
            geometry: None,
            slots: &slots,
            derives: &derives,
            resources: Column::from(&resources),
            params,
            frames: &[],
            now_ms: session.now(),
            pending_resources: Column::from(&[][..]),
            current_resources: Column::from(&[][..]),
            failed_resources: Column::from(&[][..]),
            failed_why: Column::from(&[][..]),
            pending_mutations: &[],
            failed_mutations: &[],
            store_dependent_derives: &[],
            store_dependent_resources: Column::from(&[][..]),
        };
        let mut writes = Vec::new();
        for (site_idx, site) in matching {
            let Ok(eval_out) = vm::eval(plan.code(site.argument), &env, &[]) else {
                continue;
            };
            match site.operation {
                Operation::Add => {
                    let Some(draw) = self.draws.next() else {
                        self.draw_refusal = Some(DrawRefusal::Exhausted);
                        return;
                    };
                    self.recorded_draws.push(RecordedDraw {
                        turn: self.engine.next_turn_index(),
                        bytes: draw,
                    });
                    let key_str = hex_key(draw);
                    if let Value::Record(vals) = eval_out.value {
                        let mut fields = Vec::with_capacity(self.fields.len());
                        for idx in 0..self.fields.len() {
                            if idx == self.key_index {
                                fields.push(RecordValue::Text(key_str.clone()));
                            } else if let Some(val) = vals.get(idx) {
                                fields.push(plan_value_to_record(val).unwrap_or(RecordValue::Null));
                            } else {
                                fields.push(RecordValue::Null);
                            }
                        }
                        writes.push(Write::Add(Row {
                            shape: self.shape,
                            version: 1,
                            fields,
                        }));
                    }
                }
                Operation::Put => {
                    if let Value::Record(vals) = eval_out.value {
                        let mut fields = Vec::with_capacity(self.fields.len());
                        for idx in 0..self.fields.len() {
                            if let Some(val) = vals.get(idx) {
                                fields.push(plan_value_to_record(val).unwrap_or(RecordValue::Null));
                            } else {
                                fields.push(RecordValue::Null);
                            }
                        }
                        writes.push(Write::Put(Row {
                            shape: self.shape,
                            version: 1,
                            fields,
                        }));
                    }
                }
                Operation::Set => {
                    if let Value::Record(vals) = eval_out.value {
                        let places = self.set_places.get(&site_idx);
                        let mut key: Key = Vec::new();
                        let mut fields = Vec::new();
                        for (idx, field) in self.fields.iter().enumerate() {
                            if let Some(val) = vals.get(idx) {
                                if let Ok(rv) = plan_value_to_record(val) {
                                    if idx == self.key_index {
                                        key.push(rv);
                                    } else if places.is_none_or(|p| p.contains(&field.number)) {
                                        fields.push((field.number, rv));
                                    }
                                }
                            }
                        }
                        writes.push(Write::Set { key, fields });
                    }
                }
                Operation::Remove => {
                    if let Ok(rv) = plan_value_to_record(&eval_out.value) {
                        writes.push(Write::Remove(vec![rv]));
                    }
                }
            }
        }
        if !writes.is_empty() {
            let op = OperationId {
                epoch: self.writer_epoch,
                counter: self.next_op_counter,
            };
            self.next_op_counter += 1;
            self.pending_work.push_back(CollectionOp::Edit(Edit {
                collection: self.collection,
                op,
                expected_head: self.head.unwrap_or_default(),
                writes,
            }));
        }
    }

    fn decode_served_body(&self, body: &[u8]) -> Result<Vec<Row>, String> {
        let served = self.served.as_ref().ok_or("not a served collection")?;
        let parsed: serde_json::Value =
            serde_json::from_slice(body).map_err(|e| format!("invalid served JSON: {e}"))?;
        let arr = parsed
            .as_array()
            .ok_or("served collection reply must be a JSON array")?;
        let mut rows = Vec::with_capacity(arr.len());
        let _ = (served.key_index, served.second_key);
        for item in arr {
            let obj = item
                .as_object()
                .ok_or("served collection row must be an object")?;
            let mut fields = Vec::with_capacity(self.fields.len());
            for (idx, field) in self.fields.iter().enumerate() {
                let raw = served
                    .field_pointers
                    .get(idx)
                    .filter(|p| !p.is_empty())
                    .and_then(|ptr| item.pointer(ptr))
                    .or_else(|| obj.get(&field.name));
                fields.push(raw.map(json_to_record).unwrap_or(RecordValue::Null));
            }
            rows.push(Row {
                shape: self.shape,
                version: 1,
                fields,
            });
        }
        Ok(rows)
    }

    pub fn take_calls(&mut self) -> Vec<Call<Capability>> {
        self.engine
            .take_calls()
            .into_iter()
            .map(|c| Call {
                capability: Capability::Engine(c.capability),
                target: c.target,
                source: c.source,
                args: c.args,
            })
            .collect()
    }

    pub fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        self.engine.located(kind, id)
    }

    pub fn type_from_host(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
        self.engine.type_from_host(test_id, text)
    }

    pub fn replay_journal_event(
        &mut self,
        event: Event,
        arrival: Option<Arrival>,
        admitted_observation: bool,
    ) -> Verdict {
        self.engine
            .replay_journal_event(event, arrival, admitted_observation)
    }

    pub fn replay_clock_step(&mut self, firing: &ClockFiring) -> Verdict {
        self.engine.replay_clock_step(firing)
    }

    pub fn finish_journal_replay(&mut self) -> bool {
        self.engine.finish_journal_replay()
    }

    pub fn deliver_recorded(
        &mut self,
        capability: &Capability,
        reply: Reply,
        admitted: impl FnOnce(&Reply),
    ) -> Result<Verdict, Verdict> {
        admitted(&reply);
        let verdict = self.deliver(capability, reply);
        if matches!(
            verdict,
            Verdict::WrongSession
                | Verdict::StaleGeneration
                | Verdict::Consumed
                | Verdict::Cancelled
                | Verdict::Ended
        ) {
            Err(verdict)
        } else {
            Ok(verdict)
        }
    }
}

impl Engine for Collecting {
    type Capability = Capability;

    fn info(capability: &Capability) -> CapabilityInfo {
        match capability {
            Capability::Engine(c) => <CoreEngine>::info(c),
            Capability::Source(c) => CapabilityInfo {
                ticket: c.ticket,
                session: c.session,
                generation: c.generation,
                owner: c.owner,
                kind: Kind::OneShot,
            },
        }
    }

    fn post(&mut self, event: Event) -> Verdict {
        if let Event::Press { node } = &event {
            self.last_event_node = Some(*node);
        }
        self.engine.post(event)
    }

    fn run(&mut self) -> Verdict {
        let node = self.last_event_node.take();
        let handler = node.and_then(|n| self.engine.node_handler(n, EventKind::Press));
        let verdict = self.engine.run();
        if verdict == Verdict::Accepted {
            if let Some(action) = handler {
                self.maybe_stage_action_write(action, &[]);
            }
        }
        verdict
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.engine.sync(question)
    }

    fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        match capability {
            Capability::Engine(c) => self.engine.deliver(c, reply),
            Capability::Source(c) => {
                if c.session != self.session {
                    return Verdict::WrongSession;
                }
                let Some(served) = &mut self.served else {
                    return Verdict::UnknownCapability;
                };
                if served.closed {
                    return Verdict::Cancelled;
                }
                if served.pending_ticket != Some(c.ticket) {
                    return Verdict::Consumed;
                }
                served.pending_ticket = None;
                match reply {
                    Reply::Response { status, body, .. } if (200..300).contains(&status) => {
                        match self.decode_served_body(&body) {
                            Ok(rows) => {
                                if let Some(served) = &mut self.served {
                                    served.counts.replaces += 1;
                                    served.pending_replace = Some(rows.clone());
                                }
                                self.unstored_replies_count += 1;
                                self.pending_work.push_back(CollectionOp::Replace { rows });
                                Verdict::Accepted
                            }
                            Err(_) => {
                                if let Some(served) = &mut self.served {
                                    served.counts.refused += 1;
                                }
                                Verdict::ReplyRefused
                            }
                        }
                    }
                    Reply::Response { .. } | Reply::Failed { .. } => {
                        if let Some(served) = &mut self.served {
                            served.counts.refused += 1;
                        }
                        Verdict::Accepted
                    }
                    _ => Verdict::ReplyRefused,
                }
            }
        }
    }

    fn take_work(&mut self) -> Vec<Work<Capability>> {
        let mut out: Vec<Work<Capability>> = self
            .engine
            .take_work()
            .into_iter()
            .map(|w| Work {
                capability: Capability::Engine(w.capability),
                target: w.target,
                method: w.method,
                url: w.url,
                headers: w.headers,
                body: w.body,
                forced: w.forced,
            })
            .collect();
        out.extend(self.pending_source_work.drain(..));
        out
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        let mut out = self.engine.take_cancelled();
        out.extend(self.cancelled_source_tickets.drain(..));
        out
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.engine.resize(viewport)
    }

    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }

    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.engine.take_revision()
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let canonical = self.engine.open(url)?;
        if !self.opened && !self.open_taken {
            self.open_taken = true;
            self.pending_work.push_back(CollectionOp::Open {
                app_id: self.app_id.clone(),
                name: self.declaration.name.clone(),
            });
        }
        if let Some(served) = &mut self.served {
            if !served.closed && served.pending_ticket.is_none() {
                let ticket = self.next_source_ticket;
                self.next_source_ticket += 1;
                served.pending_ticket = Some(ticket);
                served.counts.requests += 1;
                let cap = SourceCapability {
                    ticket,
                    session: self.session,
                    generation: self.door.generation,
                    owner: OWNER,
                    stamp: self.door.stamp,
                };
                self.pending_source_work.push(Work {
                    capability: Capability::Source(cap),
                    target: self.declaration.name.clone(),
                    method: served.method.clone(),
                    url: served.url.clone(),
                    headers: Vec::new(),
                    body: Vec::new(),
                    forced: false,
                });
            }
        }
        Ok(canonical)
    }

    fn url(&self) -> String {
        self.engine.url()
    }

    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }

    fn next_turn_index(&self) -> u64 {
        self.engine.next_turn_index()
    }

    fn forget_turns(&mut self, before: u64) {
        self.engine.forget_turns(before)
    }
}

impl Calls for Collecting {
    fn take_calls(&mut self) -> Vec<Call<Capability>> {
        Collecting::take_calls(self)
    }
}

impl Deadlines for Collecting {
    fn live_clock(&mut self, clock: Box<dyn FnMut() -> f64>) -> Verdict {
        self.engine.live_clock(clock)
    }

    fn deadline(&self) -> Option<Deadline> {
        self.engine.deadline()
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        self.engine.armed_deadline()
    }

    fn post_deadline(&mut self, deadline: ArmedDeadline, now_ms: f64) -> Verdict {
        self.engine.post_deadline(deadline, now_ms)
    }
}

impl ShownInputs for Collecting {
    fn shown_identity(&mut self) -> ShownIdentity {
        self.engine.shown_identity()
    }

    fn post_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
    ) -> Verdict {
        self.engine
            .post_shown(identity, revision, generation, input)
    }
}

impl Collections for Collecting {
    type CollectionCapability = CollectionCapability;

    fn collection_info(capability: &Self::CollectionCapability) -> CapabilityInfo {
        capability.info()
    }

    fn take_collection_work(&mut self) -> Vec<CollectionWork<Self::CollectionCapability>> {
        let mut out = Vec::new();
        while let Some(op) = self.pending_work.pop_front() {
            let kind = op.kind();
            let id = match &op {
                CollectionOp::Edit(edit) => {
                    self.in_flight_edits
                        .insert((edit.op.epoch, edit.op.counter), edit.writes.clone());
                    Some(edit.op)
                }
                _ => None,
            };
            let read = if kind == CollectionKind::Read {
                let r = self.next_read_id;
                self.next_read_id += 1;
                self.latest_read_id = r;
                r
            } else {
                0
            };
            let capability = self.door.mint(self.session, kind, id, read);
            out.push(CollectionWork { capability, op });
        }
        out
    }

    fn deliver_collection(
        &mut self,
        capability: &Self::CollectionCapability,
        reply: CollectionReply,
    ) -> Verdict {
        if capability.session() != self.session {
            return Verdict::WrongSession;
        }
        if capability.stamp() != self.door.stamp {
            return Verdict::StaleGeneration;
        }
        let Some(&issued) = self.door.issued.get(&capability.ticket()) else {
            return Verdict::UnknownCapability;
        };
        if issued.spent {
            return Verdict::Consumed;
        }
        let answered_op = match &reply {
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { op, .. }))
            | CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { op, .. }))
            | CollectionReply::Edited(EditDelivery::Reconcile { op }) => Some(*op),
            _ => None,
        };
        if issued.kind != capability.kind()
            || reply.kind() != issued.kind
            || answered_op != issued.op
        {
            return Verdict::ReplyRefused;
        }
        if issued.kind == CollectionKind::Read && issued.read < self.latest_read_id {
            if let Some(slot) = self.door.issued.get_mut(&capability.ticket()) {
                slot.spent = true;
            }
            return Verdict::Cancelled;
        }
        if let Some(slot) = self.door.issued.get_mut(&capability.ticket()) {
            slot.spent = true;
        }
        match reply {
            CollectionReply::Opened(Ok(head)) => {
                self.opened = true;
                self.head = Some(head);
                self.enqueue_read();
            }
            CollectionReply::Opened(Err(_)) => {}
            CollectionReply::Read(Ok(window)) => {
                self.head = Some(window.head);
                self.counts.reads += 1;
                self.counts.read_rows += window.rows.len();
                self.rows = window.rows.into_iter().map(|p| p.row).collect();
                let _ = self.sync_window_into_core();
            }
            CollectionReply::Read(Err(_)) => {}
            CollectionReply::Edited(delivery) => {
                if let Some(op) = issued.op {
                    self.in_flight_edits.remove(&(op.epoch, op.counter));
                }
                match delivery {
                    EditDelivery::Answer(EditReply::Committed { head, .. }) => {
                        self.head = Some(head);
                        self.enqueue_read();
                    }
                    EditDelivery::Answer(EditReply::Refused { .. }) => {
                        self.rollbacks_owed_count = self.rollbacks_owed_count.saturating_add(1);
                        self.enqueue_read();
                    }
                    EditDelivery::Reconcile { .. } => {
                        self.unconfirmed_count = self.unconfirmed_count.saturating_add(1);
                        self.enqueue_read();
                    }
                }
            }
            CollectionReply::Replaced(Ok(head)) => {
                self.unstored_replies_count = self.unstored_replies_count.saturating_sub(1);
                if let Some(served) = &mut self.served {
                    if let Some(rows) = served.pending_replace.take() {
                        self.rows = rows;
                    }
                }
                self.head = Some(head);
                self.enqueue_read();
            }
            CollectionReply::Replaced(Err(_)) => {
                self.unstored_replies_count = self.unstored_replies_count.saturating_sub(1);
            }
        }
        Verdict::Accepted
    }
}
