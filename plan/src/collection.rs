//! The selected collection envelope (LLP 1172.026.006 §8).
//!
//! A target with the collection port opens the declaration and normalized
//! v6 plan together. A target without the port reads through the declaration
//! and refuses by name, even when the body is absent. The envelope magic and
//! the declared region's guard protect ordinary readers.
//!
//! # Executing a selected action
//!
//! The declaration gives one origin row type, its string key field, ascending
//! order, and the window's region and estimated row height. Derive the stable
//! collection ID from the app ID and collection name (LLP 1172.026.006 §3).
//!
//! Each write placement is an action ID and a byte offset within its body.
//! The offset points to `Unit; Pop` for an unnamed write or `None; Pop` for a
//! named write. Capture the point when execution reaches the first instruction.
//! Calls are expanded at their sites. Branches that jump past a marker capture
//! nothing. The compiler limits each path to eight writes.
//!
//! Run the argument expression with an empty operand stack, the enclosing
//! action's parameters and a copy of the locals at the marker. Slot, derive
//! and status loads see the pre-turn snapshot. Arguments return a keyless
//! record for add, the full row for put, or a string key for remove. Fields
//! follow the declaration's order. For add, the runner takes a recorded
//! 16-byte draw in execution order and inserts its lowercase hexadecimal key
//! before folding the edit. Check and stage the points in execution order.
//! Admit them as one edit at the accepted turn's commit point.
//!
//! # Presenting status and rows
//!
//! All placements of one named write share its boolean pending slot and
//! optional failure slot. Multiple reached placements of the same authored
//! write participate in the edit with one result. Pending starts false and
//! failure starts none. Pending projects whether any admitted edit from the
//! site awaits outcome. Admission clears failure and adds to the pending
//! set. Reply or reconciliation settles a pending edit. Only the latest
//! attempt sets failure. A covering receipt leaves the pending set alone.
//!
//! The declaration names the collection's opening, usable-current-demand,
//! and optional failure slots. They start true, false and none respectively.
//! Publish their projections after acceptance. Status reads use `LoadSlot`,
//! followed by `None; Ne` for `failed`. Status slots are root session slots.
//!
//! The repeat's subject returns an empty list. Supply the presented window to
//! the repeat identified by the declaration, using its ordinary row and key
//! code. Row handlers see the same projected values as the presented rows.

use crate::bytes::{Reader, Writer, MAX_COUNT};
use crate::{
    ActionsId, BindingKind, Code, FieldsId, Opcode, Operand, Plan, PlanError, RegionKind,
    RegionsId, SlotsId, TypeKind, TypesId, EXTENDED_FORMAT_DIGEST, FORMAT_DIGEST, FORMAT_VERSION,
};
use std::collections::HashMap;

include!(concat!(env!("OUT_DIR"), "/collection.rs"));

/// A collection write and the expression that supplies its argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteSite {
    /// Action containing the site.
    pub action: ActionsId,
    /// Byte offset of the marker from the start of the action body.
    pub statement_offset: u32,
    /// Operation issued at the site.
    pub operation: Operation,
    /// Whole, independently assembled argument expression in the code pool.
    pub argument: Code,
    /// Arm-independent `option<Failure>` slot shared by placements of the authored write.
    pub result: Option<SlotsId>,
    /// Dedicated pending boolean, paired with `result` on a named write.
    pub pending: Option<SlotsId>,
}

/// An origin collection and its one list region.
#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    /// Collection name used in refusals.
    pub name: String,
    /// Record type of a row.
    pub shape: TypesId,
    /// Key field of that record.
    pub key: FieldsId,
    /// Authority ordinal. The slice admits [`ORIGIN`].
    pub authority: u8,
    /// Order ordinals. The slice admits one [`KEY_ASCENDING`] entry.
    pub order: Vec<u8>,
    /// Repeated region under the collection list node.
    pub region: RegionsId,
    /// Estimated row height.
    pub pitch: f64,
    /// Opening status, initialized true.
    pub pending: SlotsId,
    /// Usable window for current demand, initialized false.
    pub current: SlotsId,
    /// Collection failure, initialized to `none`.
    pub failure: SlotsId,
    /// Write placements in compiler order.
    pub sites: Vec<WriteSite>,
}

/// The purpose for which the caller reads an envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Open the plan with a collection port.
    Open,
    /// The target has no collection port.
    NoPort,
    /// Attempt an in-place structural edit, update validation or rollback.
    InPlace,
}

/// Why a collection declaration was refused.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Count,
    Name,
    Authority,
    Order,
    Pitch,
    Shape,
    Key,
    Region,
    Action,
    Statement,
    Argument,
    ResultSlot,
    StatusSlot,
    BodyGuard,
    TooLarge,
    NoPort,
    ReplaceWhole,
    Declaration(PlanError),
}

/// A malformed wire record or a refusal that identifies the collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Bad framing or invalid v6 body.
    Format(PlanError),
    /// Refusal for a named collection.
    Collection {
        /// The declared name.
        name: String,
        /// The invalid field or unavailable operation.
        reason: Refusal,
    },
}

impl From<PlanError> for Error {
    fn from(error: PlanError) -> Self {
        Self::Format(error)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, reason) = match self {
            Self::Format(error) => return error.fmt(f),
            Self::Collection { name, reason } => (name, reason),
        };
        let fix = match reason {
            Refusal::Count => "declare exactly one collection",
            Refusal::Name => "supply a nonempty collection name within the wire limit",
            Refusal::Authority => "use origin authority",
            Refusal::Order => "use one ascending order by the key",
            Refusal::Pitch => "use the list's finite positive literal estimated item height",
            Refusal::Shape => "reference a record type in the plan",
            Refusal::Key => "reference an unrestricted string field of the collection record",
            Refusal::Region => {
                "reference a repeated region in the same arm as its parent list with virtualized=true"
            }
            Refusal::Action => "reference an action in the plan",
            Refusal::Statement => "supply a distinct write marker within the action body",
            Refusal::Argument => "reference a whole argument expression in the code pool",
            Refusal::ResultSlot => "bind a named write to a dedicated root pending and option<Failure> pair",
            Refusal::StatusSlot => "bind collection status to dedicated root opening, current and option<Failure> slots",
            Refusal::BodyGuard => "re-encode the collection operation with its declaration",
            Refusal::TooLarge => "reduce the declaration or inner plan to fit the envelope",
            Refusal::NoPort => "select a target with a collection port",
            Refusal::ReplaceWhole => "replace the whole collection plan",
            Refusal::Declaration(error) => {
                return write!(
                    f,
                    "collection {name:?}: re-encode the declaration ({error})"
                );
            }
        };
        write!(f, "collection {name:?}: {fix}")
    }
}

impl std::error::Error for Error {}

fn named(name: &str, reason: Refusal) -> Error {
    Error::Collection {
        name: name.to_owned(),
        reason,
    }
}

/// A validated collection declaration and its inner plan.
#[derive(Debug, PartialEq)]
pub struct CollectionPlan {
    plan: Plan,
    declaration: Declaration,
}

impl CollectionPlan {
    /// Validate and encode a plan, retaining the normalized plan and declaration.
    pub fn from_plan(plan: Plan, declaration: Declaration) -> Result<(Self, Vec<u8>), Error> {
        let bytes = Self::encode(&plan, std::slice::from_ref(&declaration))?;
        Ok((Self { plan, declaration }, bytes))
    }

    /// Encode one collection around a running GUI plan.
    pub fn encode(plan: &Plan, declarations: &[Declaration]) -> Result<Vec<u8>, Error> {
        let first = declarations.first().ok_or(PlanError::BadCount(0))?;
        if declarations.len() != 1 {
            return Err(named(&first.name, Refusal::Count));
        }
        first.validate()?;
        if !plan.snapshot_entry.is_empty() {
            return Err(PlanError::WrongEntry.into());
        }
        if plan.surface == "terminal" {
            return Err(PlanError::WrongSurface {
                plan: "terminal".into(),
                host: "gui",
            }
            .into());
        }
        let mut body = plan.encode();
        let at = Body::read(&body)?.check(first, RegionKind::Each as u8)?;
        plan.validate()?;
        first.check_decoded(plan)?;
        body[at] = COLLECTION_EACH;

        let mut block = Writer::default();
        block.u8(1);
        block.string(&first.name);
        first.write_fields(&mut block);
        let mut envelope = Writer::default();
        envelope.bytes(MAGIC);
        envelope.u64(DIGEST);
        for part in [block.into_vec(), body] {
            envelope
                .u32(u32::try_from(part.len()).map_err(|_| named(&first.name, Refusal::TooLarge))?);
            envelope.bytes(&part);
        }
        Ok(envelope.into_vec())
    }

    /// Read the declaration before admitting or decoding the body.
    pub fn decode(bytes: &[u8], admission: Admission) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes);
        if reader.bytes(4)? != MAGIC {
            return Err(PlanError::BadMagic.into());
        }
        let digest = reader.u64()?;
        if digest != DIGEST {
            return Err(PlanError::FormatDigestMismatch {
                expected: DIGEST,
                actual: digest,
            }
            .into());
        }
        let len = reader.u32()? as usize;
        let declaration = Declaration::read_block(reader.bytes(len)?)?;
        match admission {
            Admission::Open => {}
            Admission::NoPort => return Err(named(&declaration.name, Refusal::NoPort)),
            Admission::InPlace => return Err(named(&declaration.name, Refusal::ReplaceWhole)),
        }
        let len = reader.u32()? as usize;
        let body = reader.bytes(len)?;
        if !reader.is_empty() {
            return Err(PlanError::TrailingBytes(reader.remaining()).into());
        }
        let at = Body::read(body)?.check(&declaration, COLLECTION_EACH)?;
        let mut ordinary = body.to_vec();
        ordinary[at] = RegionKind::Each as u8;
        let plan = Plan::decode(&ordinary)?;
        declaration.check_decoded(&plan)?;
        Ok(Self { plan, declaration })
    }

    /// Borrow the validated inner plan. The collection region has the
    /// ordinary `Each` kind here. Route it by the declaration's region ID.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Borrow the validated declaration.
    pub fn declaration(&self) -> &Declaration {
        &self.declaration
    }
}

impl Declaration {
    fn read_block(bytes: &[u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes);
        let count = reader.u8()?;
        if count == 0 {
            return Err(PlanError::BadCount(0).into());
        }
        let name = reader.str()?;
        if count != 1 {
            return Err(named(name, Refusal::Count));
        }
        let declaration = Self::read_fields(&mut reader, name)
            .map_err(|error| named(name, Refusal::Declaration(error)))?;
        if !reader.is_empty() {
            return Err(named(
                name,
                Refusal::Declaration(PlanError::TrailingBytes(reader.remaining())),
            ));
        }
        declaration.validate()?;
        Ok(declaration)
    }

    fn validate(&self) -> Result<(), Error> {
        let bad = |reason| named(&self.name, reason);
        if self.name.is_empty() || self.name.len() > MAX_COUNT {
            return Err(bad(Refusal::Name));
        }
        if self.authority != ORIGIN {
            return Err(bad(Refusal::Authority));
        }
        if self.order != [KEY_ASCENDING] {
            return Err(bad(Refusal::Order));
        }
        if !self.pitch.is_finite() || self.pitch <= 0.0 {
            return Err(bad(Refusal::Pitch));
        }
        if self.sites.len() > MAX_COUNT {
            return Err(bad(Refusal::TooLarge));
        }
        Ok(())
    }

    fn check_decoded(&self, plan: &Plan) -> Result<(), Error> {
        let region = || named(&self.name, Refusal::Region);
        let repeat = plan.region(self.region);
        let list = plan.node(repeat.parent.ok_or_else(region)?);
        let mut virtualized = false;
        let mut matching_pitch = false;
        for binding in list.bindings.iter().map(|id| plan.binding(id)) {
            if binding.kind != BindingKind::Prop {
                continue;
            }
            let code = plan.code(binding.expr);
            match binding.id {
                VIRTUALIZED_PROP => {
                    virtualized = code == [Opcode::Bool as u8, 1, Opcode::Return as u8];
                }
                ESTIMATED_ITEM_HEIGHT_PROP => {
                    matching_pitch = matches!(code, [op, bytes @ .., ret]
                        if *op == Opcode::Number as u8 && *ret == Opcode::Return as u8
                            && bytes == self.pitch.to_le_bytes());
                }
                _ => {}
            }
        }
        if !virtualized || repeat.arm != list.arm {
            return Err(region());
        }
        if !matching_pitch {
            return Err(named(&self.name, Refusal::Pitch));
        }

        let key_index = self.key.0 - plan.type_(self.shape).fields.start;
        let mut key = crate::asm::Asm::new();
        key.load_item(0)
            .field(u16::try_from(key_index).map_err(|_| region())?);
        let mut subject = crate::asm::Asm::new();
        subject.list(0);
        if plan.code(repeat.subject) != subject.finish() || plan.code(repeat.key) != key.finish() {
            return Err(region());
        }

        let statement = || named(&self.name, Refusal::Statement);
        let mut previous = None;
        for action_sites in self.sites.chunk_by(|a, b| a.action == b.action) {
            let action = action_sites[0].action;
            if previous.is_some_and(|id| action.0 <= id) {
                return Err(statement());
            }
            previous = Some(action.0);
            let mut code = Reader::new(plan.code(plan.action(action).body));
            // A marker inside an inline callback body would run with the callback in
            // progress; one at the body's end runs after it.
            let mut callback_end = 0;
            for site in action_sites {
                let offset = site.statement_offset as usize;
                while code.position() < offset {
                    let (op, target) = instruction(&mut code).ok_or_else(statement)?;
                    if matches!(op, Opcode::Map | Opcode::Filter) {
                        callback_end = callback_end.max(target.unwrap_or(0) as usize);
                    }
                }
                if code.position() != offset || offset < callback_end {
                    return Err(statement());
                }
                let has_result = match instruction(&mut code).map(|(op, _)| op) {
                    Some(Opcode::Unit) => false,
                    Some(Opcode::None) => true,
                    _ => return Err(statement()),
                };
                if instruction(&mut code).map(|(op, _)| op) != Some(Opcode::Pop) {
                    return Err(statement());
                }
                if has_result != site.result.is_some() {
                    return Err(named(&self.name, Refusal::ResultSlot));
                }
            }
        }

        let argument = || named(&self.name, Refusal::Argument);
        let mut args = HashMap::new();
        let mut last = 0;
        for site in &self.sites {
            let code = site.argument;
            if args
                .insert(code.offset, code)
                .is_some_and(|old| old != code)
            {
                return Err(argument());
            }
            last = last.max(code.offset);
        }
        let mut pool = Reader::new(&plan.code);
        while !args.is_empty() && pool.position() <= last as usize {
            let expected = args.remove(&(pool.position() as u32));
            let (len, scalar) = read_unit(&mut pool).ok_or_else(argument)?;
            if let Some(code) = expected {
                // An empty action can be just Return. An argument leaves a value.
                if code.len == 1 || len != code.len as usize {
                    return Err(argument());
                }
                plan.check_code(code).map_err(|_| argument())?;
                // A row argument whose value is decided as a scalar can never be a row.
                let row = |s: &WriteSite| s.argument == code && s.operation != Operation::Remove;
                if scalar && self.sites.iter().any(row) {
                    return Err(argument());
                }
            }
        }
        if !args.is_empty() {
            return Err(argument());
        }

        if !is_bool_slot(plan, self.pending, true)
            || !is_bool_slot(plan, self.current, false)
            || !is_outcome_slot(plan, self.failure)
        {
            return Err(named(&self.name, Refusal::StatusSlot));
        }
        for site in &self.sites {
            if let (Some(result), Some(pending)) = (site.result, site.pending) {
                if !is_outcome_slot(plan, result) || !is_bool_slot(plan, pending, false) {
                    return Err(named(&self.name, Refusal::ResultSlot));
                }
            }
        }
        Ok(())
    }
}

// Use the ordinary validator's generated opcode layouts to find boundaries.
fn instruction(reader: &mut Reader<'_>) -> Option<(Opcode, Option<u32>)> {
    let op = Opcode::from_wire(reader.u8().ok()?)?;
    let mut target = None;
    for operand in op.operands() {
        let width = match operand {
            Operand::U8 | Operand::Enum(_) => 1,
            Operand::U16 => 2,
            Operand::U32
                if matches!(
                    op,
                    Opcode::Jump
                        | Opcode::JumpIfFalse
                        | Opcode::JumpIfNone
                        | Opcode::Map
                        | Opcode::Filter
                ) =>
            {
                target = Some(reader.u32().ok()?);
                continue;
            }
            Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
            Operand::F64 => 8,
        };
        reader.bytes(width).ok()?;
    }
    Some((op, target))
}

/// A unit's length, and whether its value is a scalar constant decided from its last
/// instructions: the one before its final `Return` pushes a constant, no `Return` comes
/// earlier, and no branch lands on the final one.
fn read_unit(reader: &mut Reader<'_>) -> Option<(usize, bool)> {
    let start = reader.position();
    let mut furthest_target = 0;
    let (mut last, mut returned) = (None, false);
    loop {
        let pc = reader.position() - start;
        let (op, target) = instruction(reader)?;
        if let Some(target) = target {
            furthest_target = furthest_target.max(target as usize);
        }
        // A branch or inline body can carry the unit past an earlier Return.
        if op == Opcode::Return && pc >= furthest_target {
            let constant = matches!(
                last,
                Some(Opcode::Number | Opcode::Bool | Opcode::Str | Opcode::Unit)
            );
            let scalar = constant && !returned && furthest_target < pc;
            return Some((reader.position() - start, scalar));
        }
        returned |= op == Opcode::Return;
        last = Some(op);
    }
}

fn is_bool_slot(plan: &Plan, id: SlotsId, initial: bool) -> bool {
    let slot = plan.slot(id);
    !slot.persist
        && !slot.late
        && plan.type_(slot.ty).kind == TypeKind::Bool
        && plan.code(slot.init) == [Opcode::Bool as u8, u8::from(initial), Opcode::Return as u8]
}

fn is_outcome_slot(plan: &Plan, id: SlotsId) -> bool {
    let slot = plan.slot(id);
    if slot.persist
        || slot.late
        || plan.code(slot.init) != [Opcode::None as u8, Opcode::Return as u8]
    {
        return false;
    }
    let option = plan.type_(slot.ty);
    let Some(failure) = option.elem.map(|id| plan.type_(id)) else {
        return false;
    };
    option.kind == TypeKind::Option
        && failure.kind == TypeKind::Record
        && plan.str(failure.name) == "Failure"
        && failure.fields.len == 3
        && failure
            .fields
            .iter()
            .zip(["code", "message", "reason"])
            .all(|(id, name)| {
                let field = plan.field(id);
                let ty = plan.type_(field.ty);
                plan.str(field.name) == name && ty.kind == TypeKind::String && ty.fields.len == 0
            })
}

fn read_sites(reader: &mut Reader<'_>) -> Result<Vec<WriteSite>, PlanError> {
    let count = reader.count()?;
    if count > reader.remaining() / SITE_WIDTH {
        return Err(PlanError::BadCount(count as u32));
    }
    let mut sites = Vec::with_capacity(count);
    for _ in 0..count {
        sites.push(WriteSite::read_fields(reader)?);
    }
    Ok(sites)
}

// Inspect only the v6 rows needed to resolve declaration references. The
// ordinary decoder still reads and validates the entire normalized body.
struct Body<'a> {
    tables: [&'a [u8]; ROW_WIDTHS.len()],
    header_slots: [u32; HEADER_SLOT_FIELDS.len()],
    code_len: usize,
    regions_at: usize,
}

impl<'a> Body<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, PlanError> {
        let mut reader = Reader::new(bytes);
        if reader.bytes(4)? != crate::MAGIC {
            return Err(PlanError::BadMagic);
        }
        let version = reader.u32()?;
        if version != FORMAT_VERSION {
            return Err(PlanError::UnsupportedVersion(version));
        }
        let digest = reader.u64()?;
        if digest != FORMAT_DIGEST && digest != EXTENDED_FORMAT_DIGEST {
            return Err(PlanError::FormatDigestMismatch {
                expected: FORMAT_DIGEST,
                actual: digest,
            });
        }
        reader.bytes(16)?; // Kernel schema and compiler identity.
        let mut header_slots = [u32::MAX; HEADER_SLOT_FIELDS.len()];
        for (index, &string) in HEADER_STRINGS.iter().enumerate() {
            let len = if string { reader.count()? } else { 4 };
            let field = reader.bytes(len)?;
            if let Ok(slot) = HEADER_SLOT_FIELDS.binary_search(&index) {
                header_slots[slot] = word(field, 0);
            }
        }
        for _ in 0..reader.count()? {
            let len = reader.count()?;
            reader.bytes(len)?;
        }
        let code_len = reader.count()?;
        reader.bytes(code_len)?;
        let data_len = reader.count()?;
        reader.bytes(data_len)?;

        let mut tables = [&[][..]; ROW_WIDTHS.len()];
        let mut regions_at = 0;
        for (index, (rows, width)) in tables.iter_mut().zip(ROW_WIDTHS).enumerate() {
            let count = reader.count()?;
            if index == REGIONS {
                regions_at = reader.position();
            }
            let len = count
                .checked_mul(width)
                .ok_or(PlanError::BadCount(count as u32))?;
            *rows = reader.bytes(len)?;
        }
        Ok(Self {
            tables,
            header_slots,
            code_len,
            regions_at,
        })
    }

    fn row(&self, table: usize, id: u32) -> Option<&[u8]> {
        let width = ROW_WIDTHS[table];
        let index = id as usize;
        (index < self.tables[table].len() / width)
            .then(|| &self.tables[table][index * width..][..width])
    }

    fn check(&self, decl: &Declaration, expected_kind: u8) -> Result<usize, Error> {
        let bad = |reason| named(&decl.name, reason);
        let shape = self
            .row(TYPES, decl.shape.0)
            .ok_or_else(|| bad(Refusal::Shape))?;
        if shape[TYPES_KIND] != TypeKind::Record as u8 {
            return Err(bad(Refusal::Shape));
        }
        let first_field = word(shape, TYPES_FIELDS);
        let field_count = word(shape, TYPES_FIELDS + 4);
        let key = self
            .row(FIELDS, decl.key.0)
            .ok_or_else(|| bad(Refusal::Key))?;
        if !decl
            .key
            .0
            .checked_sub(first_field)
            .is_some_and(|i| i < field_count)
            || !self.row(TYPES, word(key, FIELDS_TY)).is_some_and(|ty| {
                ty[TYPES_KIND] == TypeKind::String as u8 && word(ty, TYPES_FIELDS + 4) == 0
            })
        {
            return Err(bad(Refusal::Key));
        }
        let region = self
            .row(REGIONS, decl.region.0)
            .ok_or_else(|| bad(Refusal::Region))?;
        let parent = word(region, REGIONS_PARENT);
        let kind = region[REGIONS_KIND];
        if (kind != RegionKind::Each as u8 && kind != COLLECTION_EACH)
            || !self
                .row(NODES, parent)
                .is_some_and(|node| node[NODES_NODE_TYPE] == LIST_NODE)
        {
            return Err(bad(Refusal::Region));
        }
        if kind != expected_kind {
            return Err(bad(Refusal::BodyGuard));
        }
        let root_slot = |id: SlotsId| {
            self.row(SLOTS, id.0)
                .is_some_and(|row| word(row, SLOTS_OWNER) == u32::MAX)
        };
        let mut statuses = HashMap::new();
        for id in [decl.pending, decl.current, decl.failure] {
            if !root_slot(id) || statuses.insert(id, None).is_some() {
                return Err(bad(Refusal::StatusSlot));
            }
        }
        for site in &decl.sites {
            let action = self
                .row(ACTIONS, site.action.0)
                .ok_or_else(|| bad(Refusal::Action))?;
            if site.statement_offset >= word(action, ACTIONS_BODY + 4) {
                return Err(bad(Refusal::Statement));
            }
            if site.argument.len == 0
                || u64::from(site.argument.offset) + u64::from(site.argument.len)
                    > self.code_len as u64
            {
                return Err(bad(Refusal::Argument));
            }
            match (site.result, site.pending) {
                (None, None) => {}
                (Some(result), Some(pending)) if result != pending => {
                    let pair = Some((result, pending, site.operation));
                    for id in [result, pending] {
                        if !root_slot(id)
                            || statuses.insert(id, pair).is_some_and(|old| old != pair)
                        {
                            return Err(bad(Refusal::ResultSlot));
                        }
                    }
                }
                _ => return Err(bad(Refusal::ResultSlot)),
            }
        }
        if statuses.len() > 3 {
            let slot_rows = [(MUTATIONS, MUTATIONS_SLOT), (WRITES, WRITES_SLOT)]
                .into_iter()
                .flat_map(|(table, field)| {
                    self.tables[table]
                        .chunks_exact(ROW_WIDTHS[table])
                        .map(move |row| word(row, field))
                });
            if self
                .header_slots
                .into_iter()
                .chain(slot_rows)
                .any(|id| statuses.get(&SlotsId(id)).is_some_and(Option::is_some))
            {
                return Err(bad(Refusal::ResultSlot));
            }
        }
        Ok(self.regions_at + decl.region.0 as usize * ROW_WIDTHS[REGIONS] + REGIONS_KIND)
    }
}

fn word(row: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(row[offset..offset + 4].try_into().unwrap())
}
