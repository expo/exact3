//! Semantic and security validators shared across root-only and PIC Format-7 plans
//! (`LLP 1229.003` D2.3).

use crate::pic::{DefImportsTable, DefSlices};
use crate::{
    is_portable_asset_path, table_id, ImportKind, LooksRow, MutationsId, MutationsRow, NodesId,
    Plan, PlanError, RegionsId, SlotsId, SlotsRow, StackMemberKind, StackMembersRange,
    StackMembersRow, StacksRow, SurfaceArgsMode, TimersRow, TypeKind, TypesId, Value,
    ACTIVITY_PLACEMENTS,
};
use alloc::{vec, vec::Vec};

/// Builtin CSS generic font stack kinds at `stacks[0..8]`.
pub const BUILTIN_STACK_KINDS: [StackMemberKind; 8] = [
    StackMemberKind::SystemUi,
    StackMemberKind::UiSansSerif,
    StackMemberKind::SansSerif,
    StackMemberKind::UiSerif,
    StackMemberKind::Serif,
    StackMemberKind::UiMonospace,
    StackMemberKind::Monospace,
    StackMemberKind::UiRounded,
];

impl Plan {
    /// Seed the 8 mandatory generic font stacks (`stacks[0..8]`) when empty.
    pub fn seed_generic_stacks(&mut self) {
        if !self.stacks.is_empty() {
            return;
        }
        for (i, kind) in BUILTIN_STACK_KINDS.into_iter().enumerate() {
            self.stack_members
                .push(StackMembersRow { kind, family: None });
            self.stacks.push(StacksRow {
                members: StackMembersRange {
                    start: i as u32,
                    len: 1,
                },
            });
        }
    }

    /// The declared list maximum, when the type has one.
    pub fn list_maximum(&self, ty: TypesId) -> Option<core::num::NonZeroU32> {
        let idx = self
            .list_maxima
            .binary_search_by_key(&ty.0, |row| row.ty.0)
            .ok()?;
        core::num::NonZeroU32::new(self.list_maxima[idx].maximum)
    }

    /// The declared maximum exceeded by a list with this length.
    pub fn list_length_violation(
        &self,
        ty: TypesId,
        length: usize,
    ) -> Option<core::num::NonZeroU32> {
        self.list_maximum(ty)
            .filter(|maximum| length > maximum.get() as usize)
    }

    pub(crate) fn validate_list_maxima(&self) -> Result<(), PlanError> {
        let rows = &self.list_maxima;
        let bad = |row, field| PlanError::BadReference {
            table: "list_maxima",
            row,
            field,
        };
        let mut prev: Option<u32> = None;
        for (i, row) in rows.iter().enumerate() {
            if let Some(p) = prev {
                if row.ty.0 <= p {
                    return Err(bad(i as u32, "ty"));
                }
            }
            prev = Some(row.ty.0);
            if row.maximum == 0 {
                return Err(bad(i as u32, "maximum"));
            }
            let ty = &self.types[row.ty.0 as usize];
            if ty.kind != TypeKind::List || ty.elem.is_none() {
                return Err(bad(i as u32, "maximum"));
            }
        }
        Ok(())
    }

    /// The rules the row codecs cannot express: region topology and timer
    /// progress. Called by the generated `validate`, so every loaded or built
    /// plan has passed it.
    pub fn validate_semantics(&self) -> Result<(), PlanError> {
        self.validate_base_semantics()?;
        self.validate_components()
    }

    pub(crate) fn validate_base_semantics(&self) -> Result<(), PlanError> {
        self.validate_base_semantics_admitted::<{ table_id::ALL_MASK }>()
    }

    pub(crate) fn validate_base_semantics_admitted<const ADMITTED: u128>(
        &self,
    ) -> Result<(), PlanError> {
        const fn has<const ADMITTED: u128>(id: u8) -> bool {
            (ADMITTED & (1u128 << id)) != 0
        }
        if has::<ADMITTED>(table_id::DERIVES) {
            self.validate_unsettled()?;
        }
        if has::<ADMITTED>(table_id::LIST_MAXIMA) {
            self.validate_list_maxima()?;
        }
        self.validate_activity_slots_admitted::<ADMITTED>()?;
        if has::<ADMITTED>(table_id::ROUTES) {
            self.validate_routes()?;
        }
        if has::<ADMITTED>(table_id::SLOTS) {
            self.validate_root_router_slot()?;
            for (i, slot) in self.slots.iter().enumerate() {
                self.validate_slot_row_in_def(0, i, i, slot, slot.ty)?;
            }
        }
        if has::<ADMITTED>(table_id::RESOURCES) {
            let s = DefSlices::of(self, 0).expect("root slice");
            let empty_imp = DefImportsTable::default();
            self.validate_resources_in_def(0, &s, &empty_imp)?;
        }
        if has::<ADMITTED>(table_id::SURFACES) {
            self.validate_surfaces()?;
        }
        if has::<ADMITTED>(table_id::VIEW)
            || has::<ADMITTED>(table_id::NODES)
            || has::<ADMITTED>(table_id::REGIONS)
            || has::<ADMITTED>(table_id::ARMS)
            || has::<ADMITTED>(table_id::COMPONENT_USES)
        {
            crate::view::validate_view(self)?;
        }
        if has::<ADMITTED>(table_id::TIMERS) {
            for (i, t) in self.timers.iter().enumerate() {
                validate_timer_row(t, i as u32)?;
            }
        }
        if has::<ADMITTED>(table_id::MUTATIONS) {
            for i in 0..self.mutations.len() {
                self.validate_mutation_slot(MutationsId(i as u32))?;
            }
        }
        if has::<ADMITTED>(table_id::FACES) {
            self.validate_faces()?;
        }
        if has::<ADMITTED>(table_id::FAMILIES) {
            self.validate_families()?;
        }
        self.validate_stacks()?;
        if has::<ADMITTED>(table_id::LOOKS) {
            validate_looks_sorted_in_slice(&self.looks, 0)?;
        }
        if has::<ADMITTED>(table_id::LOCALES)
            || has::<ADMITTED>(table_id::TEXTS)
            || has::<ADMITTED>(table_id::SLOTS)
        {
            self.validate_texts()?;
        }
        if has::<ADMITTED>(table_id::TYPES) {
            self.validate_acyclic_types()?;
        }
        self.validate_slate_side_tables_admitted::<ADMITTED>()?;
        Ok(())
    }

    /// Global-table security and semantic checks run identically on PIC plans
    /// (`!self.pic_defs.is_empty()`, `LLP 1229.003` D2.3).
    pub(crate) fn validate_base_globals_for_pic<const ADMITTED: u128>(
        &self,
    ) -> Result<(), PlanError> {
        const fn has<const ADMITTED: u128>(id: u8) -> bool {
            (ADMITTED & (1u128 << id)) != 0
        }
        if has::<ADMITTED>(table_id::LIST_MAXIMA) {
            self.validate_list_maxima()?;
        }
        self.validate_activity_slots_admitted::<ADMITTED>()?;
        if has::<ADMITTED>(table_id::ROUTES) {
            self.validate_routes()?;
        }
        if has::<ADMITTED>(table_id::SLOTS) {
            self.validate_root_router_slot()?;
        }
        if has::<ADMITTED>(table_id::SURFACES) {
            self.validate_surfaces()?;
        }
        if has::<ADMITTED>(table_id::FACES) {
            self.validate_faces()?;
        }
        if has::<ADMITTED>(table_id::FAMILIES) {
            self.validate_families()?;
        }
        if has::<ADMITTED>(table_id::STACKS) || has::<ADMITTED>(table_id::STACK_MEMBERS) {
            self.validate_stacks()?;
        }
        if has::<ADMITTED>(table_id::LOCALES)
            || has::<ADMITTED>(table_id::TEXTS)
            || has::<ADMITTED>(table_id::SLOTS)
        {
            self.validate_texts()?;
        }
        if has::<ADMITTED>(table_id::TYPES) {
            self.validate_acyclic_types()?;
        }
        self.validate_slate_side_tables_admitted::<ADMITTED>()?;
        Ok(())
    }

    fn validate_activity_slots_admitted<const ADMITTED: u128>(&self) -> Result<(), PlanError> {
        let activity = (ADMITTED & (1u128 << table_id::ACTIVITY_SLOTS)) != 0
            && !self.activity_slots.is_empty();
        if self.snapshot_entry.is_empty() {
            if self.snapshot_refresh.is_some() || activity {
                return Err(PlanError::WrongEntry);
            }
        } else if self.snapshot_refresh.is_some() == activity {
            return Err(PlanError::WrongEntry);
        }
        if (ADMITTED & (1u128 << table_id::ACTIVITY_SLOTS)) != 0 && activity {
            if self.activity_slots.len() != ACTIVITY_PLACEMENTS.len() {
                return Err(PlanError::WrongEntry);
            }
            let roots = crate::view::direct_root_node_children(self, NodesId(0));
            for (i, slot) in self.activity_slots.iter().enumerate() {
                if self.str(slot.name) != ACTIVITY_PLACEMENTS[i]
                    || roots.get(i) != Some(&slot.root.0)
                {
                    return Err(PlanError::WrongEntry);
                }
            }
            let root_slots_end = self
                .pic_defs
                .first()
                .map_or(self.slots.len(), |d| d.slots_end as usize);
            if roots.len() != ACTIVITY_PLACEMENTS.len()
                || !self.slots[..root_slots_end].iter().any(|s| {
                    self.str(s.name) == "snapshot_state"
                        && s.owner.is_none()
                        && self.type_(s.ty).kind == TypeKind::Record
                })
            {
                return Err(PlanError::WrongEntry);
            }
        }
        Ok(())
    }

    fn validate_routes(&self) -> Result<(), PlanError> {
        let mut notfound = false;
        for (i, route) in self.routes.iter().enumerate() {
            let bad = |field| PlanError::BadReference {
                table: "routes",
                row: i as u32,
                field,
            };
            if route.parent.is_some_and(|parent| parent.0 as usize >= i) {
                return Err(bad("parent"));
            }
            if route.notfound && notfound {
                return Err(bad("notfound"));
            }
            notfound |= route.notfound;
            // @ref LLP 1048.000 D2 — a pages source's arguments are a list.
            let listed = matches!(
                Value::from_bytes(self.bytes(route.pages_args)),
                Ok(Value::List(_))
            );
            if self.str(route.pages).is_empty() != (route.pages_args.len == 0)
                || (route.pages_args.len > 0 && !listed)
            {
                return Err(bad("pages_args"));
            }
        }
        Ok(())
    }

    fn validate_root_router_slot(&self) -> Result<(), PlanError> {
        if let Some(id) = self.router {
            let slot = self.slot(id);
            if self.type_(slot.ty).kind != TypeKind::Record || slot.owner.is_some() || slot.late {
                return Err(PlanError::BadReference {
                    table: "header",
                    row: 0,
                    field: "router",
                });
            }
        }
        Ok(())
    }

    pub(crate) fn validate_slot_row_in_def(
        &self,
        def_id: u32,
        local_idx: usize,
        abs_row: usize,
        slot: &SlotsRow,
        resolved_ty: TypesId,
    ) -> Result<(), PlanError> {
        let here = (def_id == 0).then_some(SlotsId(local_idx as u32));
        if slot.late && (def_id != 0 || slot.owner.is_some() || self.locale == here) {
            return Err(PlanError::BadReference {
                table: "slots",
                row: abs_row as u32,
                field: "late",
            });
        }
        if slot.persist
            && (def_id != 0
                || slot.owner.is_some()
                || slot.late
                || self.locale == here
                || self.router == here
                || !self.persistable(resolved_ty))
        {
            return Err(PlanError::BadReference {
                table: "slots",
                row: abs_row as u32,
                field: "persist",
            });
        }
        Ok(())
    }

    pub(crate) fn validate_resources_in_def(
        &self,
        def_id: u32,
        s: &DefSlices,
        imp: &DefImportsTable,
    ) -> Result<(), PlanError> {
        let slice = &self.resources[DefSlices::range(s.resources)];
        let resolve_ty = |ty: TypesId| -> Option<TypesId> {
            if def_id == 0 {
                Some(ty)
            } else {
                imp.resolve(self, ImportKind::Type, ty.0).map(TypesId)
            }
        };
        let resolve_data = |b: crate::Bytes| -> Option<&[u8]> {
            if b.len == 0 {
                return Some(&[]);
            }
            let offset = if def_id == 0 {
                b.offset as usize
            } else {
                imp.resolve(self, ImportKind::Data, b.offset)? as usize
            };
            let end = offset.checked_add(b.len as usize)?;
            self.data.get(offset..end)
        };
        for (li, resource) in slice.iter().enumerate() {
            let abs = (s.resources.0 + li) as u32;
            if let Some(p) = resource.placeholder {
                let row = &slice[p.0 as usize];
                if p.0 as usize == li || row.ty != resource.ty || row.placeholder.is_some() {
                    return Err(PlanError::BadReference {
                        table: "resources",
                        row: abs,
                        field: "placeholder",
                    });
                }
            }
            if u32::from(resource.context) > resource.args.len {
                return Err(PlanError::BadReference {
                    table: "resources",
                    row: abs,
                    field: "context",
                });
            }
            let valid = if resource.initial.len == 0 {
                resource.initial_args.len == 0
            } else {
                resolve_data(resource.initial_args).is_some_and(|raw| {
                    matches!(Value::from_bytes(raw), Ok(Value::List(args)) if args.len() == resource.args.len as usize)
                })
            };
            if !valid {
                return Err(PlanError::BadReference {
                    table: "resources",
                    row: abs,
                    field: "initial_args",
                });
            }
            let list = resolve_ty(resource.ty).and_then(|t| self.types.get(t.0 as usize));
            if resource.each.len != 0
                && (resource.each.len != 2
                    || !list.is_some_and(|t| t.kind == TypeKind::List && t.elem.is_some())
                    || resource.initial.len != 0
                    || resource.placeholder.is_some()
                    || resource.context != 0)
            {
                return Err(PlanError::BadReference {
                    table: "resources",
                    row: abs,
                    field: "each",
                });
            }
        }
        Ok(())
    }

    fn validate_surfaces(&self) -> Result<(), PlanError> {
        for (i, surface) in self.surfaces.iter().enumerate() {
            let expected = if surface.args.len != 0
                && self
                    .str(self.surface_arg(surface.args.iter().next().unwrap()).name)
                    .is_empty()
            {
                SurfaceArgsMode::Positional
            } else {
                SurfaceArgsMode::Named
            };
            if surface.mode != expected {
                return Err(PlanError::BadReference {
                    table: "surfaces",
                    row: i as u32,
                    field: "mode",
                });
            }
            let mut names: Vec<&str> = Vec::new();
            let mut positional = false;
            for id in surface.args.iter() {
                let name = self.str(self.surface_arg(id).name);
                positional |= name.is_empty();
                let repeated = !name.is_empty() && names.contains(&name);
                if !name.is_empty() && !repeated {
                    names.push(name);
                }
                if repeated || (positional && !names.is_empty()) {
                    return Err(PlanError::BadReference {
                        table: "surfaces",
                        row: i as u32,
                        field: "args",
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_faces(&self) -> Result<(), PlanError> {
        for (i, face) in self.faces.iter().enumerate() {
            if !is_portable_asset_path(self.str(face.source)) {
                return Err(PlanError::FaceSource { face: i as u32 });
            }
            if !(1..=1000).contains(&face.weight)
                || !(face.weight..=1000).contains(&face.weight_max)
            {
                return Err(PlanError::FaceWeight {
                    face: i as u32,
                    weight: face.weight,
                });
            }
            if face.stretch_min == 0 || face.stretch_max < face.stretch_min {
                return Err(PlanError::FaceStretch { face: i as u32 });
            }
        }
        Ok(())
    }

    fn validate_families(&self) -> Result<(), PlanError> {
        for (i, family) in self.families.iter().enumerate() {
            let mut coordinates = Vec::new();
            for face_id in family.faces.iter() {
                let face = self.face(face_id);
                let coordinate = (
                    face.weight,
                    face.weight_max,
                    face.stretch_min,
                    face.stretch_max,
                    face.italic,
                );
                if coordinates.contains(&coordinate) {
                    return Err(PlanError::DuplicateFace {
                        family: i as u32,
                        face: face_id.0,
                        weight: face.weight,
                        italic: face.italic,
                    });
                }
                coordinates.push(coordinate);
            }
        }
        Ok(())
    }

    fn validate_stacks(&self) -> Result<(), PlanError> {
        if self.stacks.len() > u16::MAX as usize + 1 {
            return Err(PlanError::TooManyStacks(self.stacks.len()));
        }
        for (i, stack) in self.stacks.iter().enumerate() {
            if !(1..=64).contains(&stack.members.len) {
                return Err(PlanError::StackMembers {
                    stack: i as u32,
                    members: stack.members.len,
                });
            }
        }
        for (i, member) in self.stack_members.iter().enumerate() {
            let valid = match member.kind {
                StackMemberKind::Family => member.family.is_some(),
                _ => member.family.is_none(),
            };
            if !valid {
                return Err(PlanError::StackMember { member: i as u32 });
            }
        }
        if self.stacks.len() < BUILTIN_STACK_KINDS.len()
            || BUILTIN_STACK_KINDS.iter().enumerate().any(|(i, kind)| {
                let stack = &self.stacks[i];
                let member = &self.stack_members[stack.members.start as usize];
                member.kind != *kind || member.family.is_some()
            })
        {
            return Err(PlanError::GenericStacks);
        }
        Ok(())
    }

    /// Whether `region` is a synthetic arm carrier for a component def.
    pub fn is_component_region(&self, region: crate::RegionsId) -> bool {
        self.component_defs
            .iter()
            .any(|d| self.arm(d.arm).region == region)
    }

    /// If `derive` is a value-prop placeholder of a compiled component def, return `(def, index)`.
    pub fn component_prop(&self, derive: u32) -> Option<(crate::ComponentDefsId, u32)> {
        self.component_defs.iter().enumerate().find_map(|(i, d)| {
            let k = derive.checked_sub(d.props.start)?;
            (k < d.props.len).then_some((crate::ComponentDefsId(i as u32), k))
        })
    }

    pub(crate) fn validate_components(&self) -> Result<(), PlanError> {
        let bad = |table, row, field| PlanError::BadReference {
            table,
            row: row as u32,
            field,
        };
        for (i, d) in self.component_defs.iter().enumerate() {
            if d.props
                .iter()
                .any(|p| !self.derive(p).unsettled || self.derive(p).owner != Some(d.arm))
            {
                return Err(bad("component_defs", i, "props"));
            }
        }
        for (i, u) in self.component_uses.iter().enumerate() {
            if u.args.len != self.component_def(u.def).props.len {
                return Err(bad("component_uses", i, "args"));
            }
        }
        Ok(())
    }

    /// No type reaches itself through an element or a field.
    pub(crate) fn validate_acyclic_types(&self) -> Result<(), PlanError> {
        let mut state = vec![0u8; self.types.len()];
        for start in 0..self.types.len() {
            if state[start] != 0 {
                continue;
            }
            let mut stack = vec![(start, 0usize)];
            state[start] = 1;
            while let Some((ty, edge)) = stack.last_mut() {
                let row = &self.types[*ty];
                let edges = row.elem.map_or(0, |_| 1) + row.fields.len as usize;
                if *edge == edges {
                    state[*ty] = 2;
                    stack.pop();
                    continue;
                }
                let next = match (row.elem, *edge) {
                    (Some(elem), 0) => elem.0 as usize,
                    (elem, e) => {
                        let field = row.fields.start as usize + e - usize::from(elem.is_some());
                        self.fields[field].ty.0 as usize
                    }
                };
                *edge += 1;
                match state[next] {
                    0 => {
                        state[next] = 1;
                        stack.push((next, 0));
                    }
                    1 => return Err(PlanError::TypeCycle { ty: next as u32 }),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Whether a slot of type `ty` may be persisted (LLP 1116 D5): a number,
    /// int, float, string or bool, or an option or list of one.
    pub fn persistable(&self, ty: TypesId) -> bool {
        let scalar = |t: TypesId| {
            matches!(
                self.type_(t).kind,
                TypeKind::Number
                    | TypeKind::Int
                    | TypeKind::Float
                    | TypeKind::String
                    | TypeKind::Bool
            )
        };
        let t = self.type_(ty);
        scalar(ty)
            || (matches!(t.kind, TypeKind::Option | TypeKind::List) && t.elem.is_some_and(scalar))
    }

    /// The region whose instance frame holds an owned slot's value: its
    /// owning arm's region. `None` for a root slot.
    pub fn owner_region(&self, slot: &SlotsRow) -> Option<RegionsId> {
        slot.owner.map(|arm| self.arm(arm).region)
    }

    /// Validate the slot relation a mutation assignment relies on at runtime.
    pub fn validate_mutation_slot(&self, mutation: MutationsId) -> Result<(), PlanError> {
        let row = self.mutation(mutation);
        let slot = self.slot(row.slot);
        self.validate_mutation_slot_resolved(mutation.0, row, slot, slot.ty, row.ty)
    }

    pub(crate) fn validate_mutation_slot_resolved(
        &self,
        abs_mutation: u32,
        row: &MutationsRow,
        slot: &SlotsRow,
        slot_ty: TypesId,
        mut_ty: TypesId,
    ) -> Result<(), PlanError> {
        if slot.owner.is_some() {
            return Err(PlanError::MutationSlotOwned {
                mutation: abs_mutation,
                slot: row.slot.0,
            });
        }
        let resolved_slot_ty = self.type_(slot_ty);
        if resolved_slot_ty.kind != TypeKind::Option || resolved_slot_ty.elem != Some(mut_ty) {
            return Err(PlanError::MutationSlotType {
                mutation: abs_mutation,
                slot: row.slot.0,
            });
        }
        Ok(())
    }
}

/// Validate one timer row's progress, frame, wait, and change invariants (`LLP 1147`, `LLP 1073`).
pub(crate) fn validate_timer_row(t: &TimersRow, abs_row: u32) -> Result<(), PlanError> {
    if t.change
        && (!t.keyed
            || !t.once
            || t.frame
            || t.interval_ms != 0
            || t.wait != 0
            || t.max_ms != 0
            || t.tolerance_ms != 0)
    {
        return Err(PlanError::TimerWait { timer: abs_row });
    }
    if (t.tolerance_ms != 0 && (t.wait != 0 || t.frame))
        || t.wait > 4
        || (t.wait != 0 && t.frame)
        || (t.max_ms != 0 && t.wait < 3)
    {
        return Err(PlanError::TimerWait { timer: abs_row });
    }
    if t.frame && (t.interval_ms != 0 || t.once) {
        return Err(PlanError::FrameTimer { timer: abs_row });
    }
    if !t.frame && !t.change && t.interval_ms == 0 {
        return Err(PlanError::ZeroInterval { timer: abs_row });
    }
    Ok(())
}

/// Validate a slice of `looks` rows: sorted strictly ascending by `(node, state)` and `state in 1..=2`.
pub(crate) fn validate_looks_sorted_in_slice(
    looks: &[LooksRow],
    base_row: usize,
) -> Result<(), PlanError> {
    if let Some(i) = looks
        .windows(2)
        .position(|pair| (pair[0].node.0, pair[0].state) >= (pair[1].node.0, pair[1].state))
    {
        return Err(PlanError::BadReference {
            table: "looks",
            row: (base_row + i + 1) as u32,
            field: "node",
        });
    }
    if let Some(i) = looks.iter().position(|l| !(1..=2).contains(&l.state)) {
        return Err(PlanError::BadReference {
            table: "looks",
            row: (base_row + i) as u32,
            field: "state",
        });
    }
    Ok(())
}
