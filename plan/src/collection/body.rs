use super::*;

// Inspect only the Format-7 rows needed to resolve declaration references. The
// ordinary decoder still reads and validates the entire normalized body.
pub(super) struct Body<'a> {
    tables: [&'a [u8]; ALL_ROW_WIDTHS.len()],
    header_slots: [u32; HEADER_SLOT_BITS.len()],
    code_len: usize,
    regions_at: usize,
}

impl<'a> Body<'a> {
    pub(super) fn read(bytes: &'a [u8]) -> Result<Self, PlanError> {
        let mut reader = Reader::new(bytes);
        if reader.bytes(4)? != crate::MAGIC {
            return Err(PlanError::BadMagic);
        }
        let version = reader.u32()?;
        if version != FORMAT_VERSION {
            return Err(PlanError::UnsupportedVersion(version));
        }
        let digest = reader.u64()?;
        if digest != FORMAT_DIGEST {
            return Err(PlanError::FormatDigestMismatch {
                expected: FORMAT_DIGEST,
                actual: digest,
            });
        }
        reader.bytes(8)?; // Kernel schema digest.
        let app_id_len = reader.count()?;
        reader.bytes(app_id_len)?;
        let header_mask = reader.u8()?;
        if (header_mask & !(HEADER_MASK_ALLOWED | crate::HEADER_EXT_FEATURES)) != 0 {
            return Err(PlanError::BadReference {
                table: "header",
                row: 0,
                field: "header_mask",
            });
        }
        let mut header_slots = [u32::MAX; HEADER_SLOT_BITS.len()];
        for (bit, &is_string) in HEADER_OPT_STRINGS.iter().enumerate() {
            if (header_mask & (1u8 << bit)) == 0 {
                continue;
            }
            if is_string {
                let len = reader.count()?;
                reader.bytes(len)?;
            } else {
                let field = reader.bytes(4)?;
                if let Ok(slot) = HEADER_SLOT_BITS.binary_search(&bit) {
                    header_slots[slot] = word(field, 0);
                }
            }
        }
        if (header_mask & crate::HEADER_EXT_FEATURES) != 0 {
            // Skip EXT_FEATURES block (full validation happens in `Plan::decode`):
            // req_tables (u128), 3 word-counted bitsets (<= 4 u64 words each),
            // and opt_count * (tid: u8 + digest: u64).
            reader.bytes(16)?;
            for _ in 0..3 {
                let words = reader.u8()? as usize;
                if words > 4 {
                    return Err(PlanError::BadReference {
                        table: "header",
                        row: 0,
                        field: "ext_features",
                    });
                }
                reader.bytes(words * 8)?;
            }
            let opt_count = reader.u8()? as usize;
            if opt_count > 128 {
                return Err(PlanError::BadCount(opt_count as u32));
            }
            reader.bytes(opt_count * 9)?;
        }
        let pool_mask = reader.u8()?;
        if (pool_mask & !0x07) != 0 {
            return Err(PlanError::BadReference {
                table: "header",
                row: 0,
                field: "pool_mask",
            });
        }
        if (pool_mask & 1) != 0 {
            let n = reader.count()?;
            if n == 0 {
                return Err(PlanError::BadCount(0));
            }
            for _ in 0..n {
                let len = reader.count()?;
                reader.bytes(len)?;
            }
        }
        let code_len = if (pool_mask & 2) != 0 {
            let n = reader.count()?;
            if n == 0 {
                return Err(PlanError::BadCount(0));
            }
            reader.bytes(n)?;
            n
        } else {
            0
        };
        if (pool_mask & 4) != 0 {
            let n = reader.count()?;
            if n == 0 {
                return Err(PlanError::BadCount(0));
            }
            reader.bytes(n)?;
        }

        let table_count = reader.u8()? as usize;
        if table_count > 128 {
            return Err(PlanError::BadCount(table_count as u32));
        }
        let mut dir = [(0u8, 0u32); 128];
        let mut prev_id: Option<u8> = None;
        for slot in &mut dir[..table_count] {
            let entry = reader.u32()?;
            let id = (entry >> 24) as u8;
            let count = entry & MAX_TABLE_ROWS;
            if id >= 128 || (id as usize) >= ALL_ROW_WIDTHS.len() {
                return Err(PlanError::UnsupportedTable {
                    id,
                    table: "unknown",
                });
            }
            if count == 0 {
                return Err(PlanError::BadCount(0));
            }
            if let Some(prev) = prev_id {
                if id <= prev {
                    return Err(PlanError::BadReference {
                        table: "directory",
                        row: id as u32,
                        field: "table_id",
                    });
                }
            }
            prev_id = Some(id);
            *slot = (id, count);
        }

        let mut tables = [&[][..]; ALL_ROW_WIDTHS.len()];
        let mut regions_at = 0;
        for &(id, count) in &dir[..table_count] {
            let idx = id as usize;
            if idx > VIEW {
                break;
            }
            let width = ALL_ROW_WIDTHS[idx];
            if idx == REGIONS {
                regions_at = reader.position();
            }
            let len = (count as usize)
                .checked_mul(width)
                .ok_or(PlanError::BadCount(count))?;
            tables[idx] = reader.bytes(len)?;
        }
        Ok(Self {
            tables,
            header_slots,
            code_len,
            regions_at,
        })
    }

    fn row(&self, table: usize, id: u32) -> Option<&[u8]> {
        let width = ALL_ROW_WIDTHS[table];
        let index = id as usize;
        (index < self.tables[table].len() / width)
            .then(|| &self.tables[table][index * width..][..width])
    }

    fn region_parent_node(&self, region_id: u32) -> Option<u32> {
        let width = ALL_ROW_WIDTHS[VIEW];
        let count = self.tables[VIEW].len() / width;
        let mut stack: Vec<(u8, u32, u32)> = Vec::new();
        for i in 0..count {
            while stack.last().is_some_and(|&(_, _, end)| end <= i as u32) {
                stack.pop();
            }
            let row = &self.tables[VIEW][i * width..][..width];
            let kind = row[VIEW_KIND];
            let payload = word(row, VIEW_PAYLOAD);
            let subtree_end = word(row, VIEW_SUBTREE_END);
            if kind == crate::ViewKind::Region as u8 && payload == region_id {
                return stack
                    .last()
                    .filter(|&&(k, _, _)| k == crate::ViewKind::Node as u8)
                    .map(|&(_, p, _)| p);
            }
            stack.push((kind, payload, subtree_end));
        }
        None
    }

    pub(super) fn check<const EXTENDED: bool, const PROJECTED: bool>(
        &self,
        decl: &Declaration,
        expected_kind: u8,
    ) -> Result<usize, Error> {
        let bad = |reason| named(&decl.name, reason);
        let shape = self
            .row(TYPES, decl.shape.0)
            .ok_or_else(|| bad(Refusal::Shape))?;
        if shape[TYPES_KIND] != TypeKind::Record as u8 {
            return Err(bad(Refusal::Shape));
        }
        let first_field = word(shape, TYPES_FIELDS);
        let field_count = word(shape, TYPES_FIELDS + 4);
        let key_ok = |id: FieldsId| {
            id.0.checked_sub(first_field)
                .is_some_and(|i| i < field_count)
                && self
                    .row(FIELDS, id.0)
                    .and_then(|k| self.row(TYPES, word(k, FIELDS_TY)))
                    .is_some_and(|ty| {
                        let num = decl.served.is_some()
                            && (ty[TYPES_KIND] == TypeKind::Number as u8
                                || ty[TYPES_KIND] == TypeKind::Int as u8);
                        (ty[TYPES_KIND] == TypeKind::String as u8 || num)
                            && word(ty, TYPES_FIELDS + 4) == 0
                    })
        };
        if !key_ok(decl.key)
            || EXTENDED
                && decl
                    .served
                    .as_ref()
                    .and_then(|s| s.second_key)
                    .is_some_and(|s| s == decl.key || !key_ok(s))
        {
            return Err(bad(Refusal::Key));
        }
        let projected = if PROJECTED {
            decl.projected_order()
        } else {
            None
        };
        if let Some((field, _)) = projected {
            let ty = self
                .row(FIELDS, field.0)
                .and_then(|row| self.row(TYPES, word(row, FIELDS_TY)));
            if !field.0.checked_sub(first_field).is_some_and(|i| {
                i < field_count && decl.entities.get(i as usize).is_some_and(String::is_empty)
            }) || !ty.is_some_and(|ty| {
                [
                    TypeKind::String as u8,
                    TypeKind::Number as u8,
                    TypeKind::Int as u8,
                    TypeKind::Float as u8,
                ]
                .contains(&ty[TYPES_KIND])
                    && word(ty, TYPES_FIELDS + 4) == 0
            }) {
                return Err(bad(Refusal::Order));
            }
        }
        let region = self
            .row(REGIONS, decl.region.0)
            .ok_or_else(|| bad(Refusal::Region))?;
        let parent = self
            .region_parent_node(decl.region.0)
            .ok_or_else(|| bad(Refusal::Region))?;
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
                        .chunks_exact(ALL_ROW_WIDTHS[table])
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
        Ok(self.regions_at + decl.region.0 as usize * ALL_ROW_WIDTHS[REGIONS] + REGIONS_KIND)
    }
}

pub(super) fn word(row: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(row[offset..offset + 4].try_into().unwrap())
}
