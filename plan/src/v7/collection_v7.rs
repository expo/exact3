//! First-class Format-7 collection tables, packed `CollectionStatus` operands,
//! durable schema digests, verification, and lossless lifting from legacy
//! `EXCL` [`CollectionPlan`](crate::collection::CollectionPlan) envelopes
//! (`LLP 1228.001` D2).

use crate::bytes::{Reader, Writer};
use crate::collection::{CollectionPlan, Operation, ORIGIN, SERVED};
use crate::pic::{build_imports_index, DefImportsTable, DefSlices};
use crate::verify::VerifyError;
use crate::{
    Code, CollectionAccountPolicy, CollectionAuthority, CollectionEntitiesRange,
    CollectionEntitiesRow, CollectionFieldPointersRange, CollectionFieldPointersRow,
    CollectionOrderKind, CollectionPagingKind, CollectionSetFieldsRange, CollectionSetFieldsRow,
    CollectionWriteVerb, CollectionWritesRow, CollectionsRow, FieldsId, ImportKind, Opcode,
    Operand, Plan, RegionKind, SlotsId, StrId, TypeKind, TypesId,
};
use alloc::{borrow::Cow, collections::BTreeMap, collections::BTreeSet, string::String, vec::Vec};

/// Maximum `CollectionWrite` intents allowed in one turn (`store/collection` origin-edit cap).
pub const MAX_COLLECTION_WRITES_PER_TURN: usize = 8;

/// Collection-level status facets packed into [`Opcode::CollectionStatus`] when `is_write_site == 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CollectionFacet {
    /// True while the collection is opening / loading initial rows.
    Opening = 0,
    /// True when the presented window is usable for the current demand.
    Usable = 1,
    /// Optional `Failure` record for the collection.
    Failure = 2,
}

impl CollectionFacet {
    /// Decode a 3-bit facet ordinal.
    #[inline]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::Opening),
            1 => Some(Self::Usable),
            2 => Some(Self::Failure),
            _ => None,
        }
    }
}

/// Named write-site (`site_group`) status facets packed into [`Opcode::CollectionStatus`] when `is_write_site == 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CollectionWriteFacet {
    /// True while any admitted edit for `site_group` is still awaiting outcome.
    Pending = 0,
    /// True when the latest settled attempt for `site_group` failed.
    Failed = 1,
    /// Optional `Failure` record for the latest settled attempt of `site_group`.
    Failure = 2,
}

impl CollectionWriteFacet {
    /// Decode a 3-bit write-site facet ordinal.
    #[inline]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::Pending),
            1 => Some(Self::Failed),
            2 => Some(Self::Failure),
            _ => None,
        }
    }
}

/// Unpacked target of a single-operand [`Opcode::CollectionStatus`] instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CollectionStatusTarget {
    /// Collection-level status read for `collections[collection_id]`.
    Collection {
        /// Row index in `Plan::collections` (`0..4096`).
        collection_id: u16,
        /// Facet to read.
        facet: CollectionFacet,
    },
    /// Named write-site status read for `collection_writes` sharing `site_group`.
    WriteSite {
        /// Write-site group identifier (`0..4096`).
        site_group: u16,
        /// Facet to read.
        facet: CollectionWriteFacet,
    },
}

/// Pack a collection-level [`Opcode::CollectionStatus`] operand (`is_write_site = 0`).
#[inline]
pub fn pack_collection_status(collection_id: u16, facet: CollectionFacet) -> Option<u16> {
    if collection_id >= 4096 {
        return None;
    }
    Some(((facet as u16) << 12) | collection_id)
}

/// Pack a named write-site [`Opcode::CollectionStatus`] operand (`is_write_site = 1`).
#[inline]
pub fn pack_write_site_status(site_group: u16, facet: CollectionWriteFacet) -> Option<u16> {
    if site_group >= 4096 {
        return None;
    }
    Some(0x8000 | ((facet as u16) << 12) | site_group)
}

/// Unpack a [`Opcode::CollectionStatus`] `u16` operand into `(is_write_site:1, facet:3, target_id:12)`.
#[inline]
pub const fn unpack_collection_status(packed: u16) -> Option<CollectionStatusTarget> {
    let is_write_site = (packed & 0x8000) != 0;
    let facet_bits = ((packed >> 12) & 0x7) as u8;
    let target_id = packed & 0x0fff;
    if is_write_site {
        match CollectionWriteFacet::from_bits(facet_bits) {
            Some(facet) => Some(CollectionStatusTarget::WriteSite {
                site_group: target_id,
                facet,
            }),
            None => None,
        }
    } else {
        match CollectionFacet::from_bits(facet_bits) {
            Some(facet) => Some(CollectionStatusTarget::Collection {
                collection_id: target_id,
                facet,
            }),
            None => None,
        }
    }
}

/// Validate a packed [`Opcode::CollectionStatus`] operand against `plan`'s tables.
pub fn check_status_operand(plan: &Plan, packed: u16) -> bool {
    let Some(s) = DefSlices::of(plan, 0) else {
        return false;
    };
    let empty_imp = DefImportsTable::default();
    check_status_operand_in_def(plan, 0, &s, &empty_imp, packed)
}

/// Validate a packed [`Opcode::CollectionStatus`] operand inside `def_id` (`LLP 1229.003` D2.2).
pub fn check_status_operand_in_def(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imp: &DefImportsTable,
    packed: u16,
) -> bool {
    match unpack_collection_status(packed) {
        Some(CollectionStatusTarget::Collection { collection_id, .. }) => {
            let cap = if def_id == 0 {
                plan.collections.len()
            } else {
                imp.count(ImportKind::Collection)
            };
            (collection_id as usize) < cap
        }
        Some(CollectionStatusTarget::WriteSite { site_group, .. }) => plan.collection_writes
            [DefSlices::range(s.collection_writes)]
        .iter()
        .any(|w| w.site_group == site_group),
        None => false,
    }
}

/// Compute the durable storage identity digest for a collection (`LLP 1228.001` D2.1, `LLP 1229.003` D2.3).
///
/// Covers strictly durable storage identity: app ID, collection name, full
/// recursive row shape field names + types, key field ordinal, and entity brands.
/// NEVER depends on sort order, pitch, or paging configuration.
pub fn collection_schema_digest(
    app_id: &str,
    name: &str,
    plan: &Plan,
    row_type: TypesId,
    key_field: FieldsId,
    entities: &[(u16, &str)],
) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    fn feed(h: &mut u64, bytes: &[u8]) {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(PRIME);
        }
    }
    fn feed_str(h: &mut u64, s: &str) {
        feed(h, &(s.len() as u32).to_le_bytes());
        feed(h, s.as_bytes());
    }
    fn feed_type_recursive(plan: &Plan, ty_id: TypesId, h: &mut u64, depth: usize) {
        if depth > 64 {
            feed(h, &[0xff]);
            return;
        }
        let Some(ty) = plan.types.get(ty_id.0 as usize) else {
            feed(h, &[0xfe]);
            return;
        };
        feed(h, &[ty.kind as u8]);
        if let Some(elem) = ty.elem {
            feed(h, &[1]);
            feed_type_recursive(plan, elem, h, depth + 1);
        } else {
            feed(h, &[0]);
        }
        feed(h, &ty.fields.len.to_le_bytes());
        for fid in ty.fields.iter() {
            if let Some(field) = plan.fields.get(fid.0 as usize) {
                feed_str(h, plan.str(field.name));
                feed_type_recursive(plan, field.ty, h, depth + 1);
            }
        }
    }

    let mut h = OFFSET;
    feed(&mut h, b"EXACT.COLLECTION.SCHEMA.V7\0");
    feed_str(&mut h, app_id);
    feed_str(&mut h, name);
    let ty = plan.type_(row_type);
    let key_ord = key_field.0.saturating_sub(ty.fields.start);
    feed(&mut h, &key_ord.to_le_bytes());
    feed_type_recursive(plan, row_type, &mut h, 0);
    feed(&mut h, &(entities.len() as u32).to_le_bytes());
    for &(ord, brand) in entities {
        feed(&mut h, &ord.to_le_bytes());
        feed_str(&mut h, brand);
    }
    h
}

/// Validate structural invariants of `plan.collections` and `plan.collection_writes`
/// (`LLP 1228.001` D2.1).
pub fn validate_collections(plan: &Plan) -> Result<(), VerifyError> {
    for (ci, col) in plan.collections.iter().enumerate() {
        let bad = |reason: &'static str| VerifyError::BadCollection {
            index: ci as u32,
            reason,
        };
        if plan.str(col.name).is_empty() {
            return Err(bad("empty collection name"));
        }
        if !col.pitch.is_finite() || col.pitch <= 0.0 {
            return Err(bad("pitch must be finite and positive"));
        }
        let region = plan.region(col.region);
        if region.kind != RegionKind::CollectionEach {
            return Err(bad("collection region must use RegionKind::CollectionEach"));
        }
        let row_ty = plan.type_(col.row_type);
        if row_ty.kind != TypeKind::Record || row_ty.fields.len == 0 {
            return Err(bad("row_type must be a non-empty record"));
        }
        let fields_start = row_ty.fields.start;
        let fields_end = fields_start + row_ty.fields.len;
        if col.key_field.0 < fields_start || col.key_field.0 >= fields_end {
            return Err(bad("key_field does not belong to row_type"));
        }
        match (col.order_kind, col.order_field) {
            (CollectionOrderKind::KeyAsc, None) => {}
            (CollectionOrderKind::FieldAsc | CollectionOrderKind::FieldDesc, Some(f)) => {
                if f.0 < fields_start || f.0 >= fields_end {
                    return Err(bad("order_field does not belong to row_type"));
                }
            }
            (CollectionOrderKind::ServedOrder, None)
                if col.authority == CollectionAuthority::Served => {}
            _ => return Err(bad("order_kind disagrees with order_field or authority")),
        }
        let mut last_ent: Option<u16> = None;
        for eid in col.entities.iter() {
            let e = &plan.collection_entities[eid.0 as usize];
            if u32::from(e.field_ordinal) >= row_ty.fields.len
                || last_ent.is_some_and(|prev| e.field_ordinal <= prev)
            {
                return Err(bad("collection_entities ordinal out of range or unsorted"));
            }
            last_ent = Some(e.field_ordinal);
        }
        match col.authority {
            CollectionAuthority::Origin => {
                if col.served_fetch.is_some()
                    || col.second_key.is_some()
                    || col.field_pointers.len != 0
                    || col.paging_kind != CollectionPagingKind::None
                    || col.paging_cursor_pointer.is_some()
                    || col.paging_query_param.is_some()
                    || col.paging_max_pages != 0
                {
                    return Err(bad("origin collection carries served or paging metadata"));
                }
            }
            CollectionAuthority::Served => {
                if col.served_fetch.is_none() || col.account_policy != CollectionAccountPolicy::None
                {
                    return Err(bad(
                        "served collection missing fetch or invalid account policy",
                    ));
                }
                if let Some(sk) = col.second_key {
                    if sk.0 < fields_start || sk.0 >= fields_end || sk == col.key_field {
                        return Err(bad("second_key invalid for row_type"));
                    }
                }
                if col.field_pointers.len != 0 && col.field_pointers.len != row_ty.fields.len {
                    return Err(bad("field_pointers length must match row_type fields"));
                }
                match col.paging_kind {
                    CollectionPagingKind::None => {
                        if col.paging_cursor_pointer.is_some()
                            || col.paging_query_param.is_some()
                            || col.paging_max_pages != 0
                        {
                            return Err(bad("unpaged collection carries paging parameters"));
                        }
                    }
                    CollectionPagingKind::Link => {
                        if col.paging_cursor_pointer.is_some()
                            || col.paging_query_param.is_some()
                            || !(1..=1000).contains(&col.paging_max_pages)
                        {
                            return Err(bad("link paging parameters out of range"));
                        }
                    }
                    CollectionPagingKind::BodyCursor => {
                        if col.paging_cursor_pointer.is_none()
                            || col.paging_query_param.is_none()
                            || !(1..=1000).contains(&col.paging_max_pages)
                        {
                            return Err(bad("body-cursor paging parameters incomplete"));
                        }
                    }
                }
            }
        }
    }

    let imports = if plan.pic_defs.is_empty() {
        alloc::vec![DefImportsTable::default()]
    } else {
        build_imports_index(plan).map_err(VerifyError::Pic)?
    };
    for def_id in 0..plan.def_count() {
        let Some(s) = DefSlices::of(plan, def_id) else {
            continue;
        };
        let imp = &imports[def_id as usize];
        let set_fields_slice =
            &plan.collection_set_fields[DefSlices::range(s.collection_set_fields)];
        for (li, w) in plan.collection_writes[DefSlices::range(s.collection_writes)]
            .iter()
            .enumerate()
        {
            let abs_w = (s.collection_writes.0 + li) as u32;
            let bad = |reason: &'static str| VerifyError::BadCollection {
                index: abs_w,
                reason,
            };
            let col_idx = if def_id == 0 {
                w.collection.0 as usize
            } else {
                imp.resolve(plan, ImportKind::Collection, w.collection.0)
                    .ok_or_else(|| bad("invalid collection import"))? as usize
            };
            let Some(col) = plan.collections.get(col_idx) else {
                return Err(bad("collection index out of bounds"));
            };
            if col.authority != CollectionAuthority::Origin {
                return Err(bad("collection_writes cannot target a Served collection"));
            }
            let arg_ty_id = if def_id == 0 {
                w.arg_type
            } else {
                TypesId(
                    imp.resolve(plan, ImportKind::Type, w.arg_type.0)
                        .ok_or_else(|| bad("invalid arg_type import"))?,
                )
            };
            let row_ty = plan.type_(col.row_type);
            let key_ord = col.key_field.0.saturating_sub(row_ty.fields.start);
            match w.verb {
                CollectionWriteVerb::Set => {
                    if w.set_fields.len == 0 {
                        return Err(bad("Set write must declare at least one set_field"));
                    }
                    let arg_ty = plan.type_(arg_ty_id);
                    if arg_ty.kind != TypeKind::Record || arg_ty.fields.len != 1 + w.set_fields.len
                    {
                        return Err(bad("Set arg_type must be a record with key + set_fields"));
                    }
                    // Row field names must be distinct when matching partial drafts (`collection.rs:1055`).
                    let mut row_names = BTreeSet::new();
                    for fid in row_ty.fields.iter() {
                        if !row_names.insert(plan.str(plan.field(fid).name)) {
                            return Err(bad("Set target row has duplicate field names"));
                        }
                    }
                    let same_field = |a: FieldsId, b: FieldsId| {
                        let fa = plan.field(a);
                        let fb = plan.field(b);
                        fa.ty == fb.ty && plan.str(fa.name) == plan.str(fb.name)
                    };
                    let mut arg_fields = arg_ty.fields.iter();
                    if !arg_fields
                        .next()
                        .is_some_and(|first| same_field(first, col.key_field))
                    {
                        return Err(bad("Set draft first field must match primary key"));
                    }
                    let mut prev: Option<u16> = None;
                    for (sf, draft_field) in w.set_fields.iter().zip(arg_fields) {
                        let ord = set_fields_slice
                            .get(sf.0 as usize)
                            .ok_or_else(|| bad("set_field index out of bounds"))?
                            .field_ordinal;
                        if u32::from(ord) >= row_ty.fields.len || prev.is_some_and(|p| ord <= p) {
                            return Err(bad("set_fields ordinal out of range or unsorted"));
                        }
                        if u32::from(ord) == key_ord {
                            return Err(bad("Set cannot update primary key field"));
                        }
                        let target_field = FieldsId(row_ty.fields.start + u32::from(ord));
                        if !same_field(draft_field, target_field) {
                            return Err(bad("Set draft field name or type mismatches row field"));
                        }
                        prev = Some(ord);
                    }
                }
                CollectionWriteVerb::Add | CollectionWriteVerb::Put => {
                    if w.set_fields.len != 0 {
                        return Err(bad("non-Set write must not declare set_fields"));
                    }
                    let arg_ty = plan.type_(arg_ty_id);
                    if arg_ty.kind != TypeKind::Record {
                        return Err(bad("Add/Put arg_type must be a record"));
                    }
                    let matches_all = arg_ty.fields.len == row_ty.fields.len
                        && arg_ty
                            .fields
                            .iter()
                            .zip(row_ty.fields.iter())
                            .all(|(af, rf)| {
                                let fa = plan.field(af);
                                let fr = plan.field(rf);
                                fa.ty == fr.ty && plan.str(fa.name) == plan.str(fr.name)
                            });
                    let matches_without_key = w.verb == CollectionWriteVerb::Add
                        && arg_ty.fields.len + 1 == row_ty.fields.len
                        && arg_ty
                            .fields
                            .iter()
                            .zip(row_ty.fields.iter().filter(|&rf| rf != col.key_field))
                            .all(|(af, rf)| {
                                let fa = plan.field(af);
                                let fr = plan.field(rf);
                                fa.ty == fr.ty && plan.str(fa.name) == plan.str(fr.name)
                            });
                    if !matches_all && !matches_without_key {
                        return Err(bad("Add/Put arg_type must match row record shape"));
                    }
                }
                CollectionWriteVerb::Remove => {
                    if w.set_fields.len != 0 {
                        return Err(bad("non-Set write must not declare set_fields"));
                    }
                    if arg_ty_id != plan.field(col.key_field).ty {
                        return Err(bad("Remove arg_type must match primary key type"));
                    }
                }
            }
        }
    }
    Ok(())
}

impl CollectionPlan {
    /// Losslessly lift this legacy `EXCL` [`CollectionPlan`] into a native
    /// Format-7 [`Plan`] carrying first-class `collections`, `collection_writes`,
    /// `RegionKind::CollectionEach`, `CollectionWrite`, and `CollectionStatus`
    /// (`LLP 1228.001` D2).
    pub fn to_format7_plan(&self) -> Result<Plan, crate::collection::Error> {
        let mut plan = self.plan().clone();
        let decl = self.declaration();

        let intern = |plan: &mut Plan, s: &str| -> StrId {
            if let Some(i) = plan.strings.iter().position(|x| x == s) {
                return StrId(i as u32);
            }
            let id = plan.strings.len() as u32;
            plan.strings.push(String::from(s));
            StrId(id)
        };

        // 1. Flip collection region kind to `RegionKind::CollectionEach`.
        plan.regions[decl.region.0 as usize].kind = RegionKind::CollectionEach;

        // 2. Encode non-empty entity brands.
        let ent_start = plan.collection_entities.len() as u32;
        let mut digest_entities: Vec<(u16, String)> = Vec::new();
        for (ord, brand) in decl.entities.iter().enumerate() {
            if !brand.is_empty() {
                let brand_id = intern(&mut plan, brand);
                plan.collection_entities.push(CollectionEntitiesRow {
                    field_ordinal: ord as u16,
                    brand: brand_id,
                });
                digest_entities.push((ord as u16, brand.clone()));
            }
        }
        let ent_range = CollectionEntitiesRange {
            start: ent_start,
            len: plan.collection_entities.len() as u32 - ent_start,
        };

        // 3. Encode served field pointers.
        let fp_start = plan.collection_field_pointers.len() as u32;
        if let Some(served) = &decl.served {
            for ptr in &served.field_pointers {
                let pid = intern(&mut plan, ptr);
                plan.collection_field_pointers
                    .push(CollectionFieldPointersRow { pointer: pid });
            }
        }
        let fp_range = CollectionFieldPointersRange {
            start: fp_start,
            len: plan.collection_field_pointers.len() as u32 - fp_start,
        };

        // 4. Determine authority, order, paging, account policy, and durable schema digest.
        let authority = match decl.authority {
            ORIGIN => CollectionAuthority::Origin,
            SERVED => CollectionAuthority::Served,
            _ => CollectionAuthority::Origin,
        };
        let (order_kind, order_field) = if decl.is_in_served_order() {
            (CollectionOrderKind::ServedOrder, None)
        } else if let Some((field, desc)) = decl.projected_order() {
            (
                if desc {
                    CollectionOrderKind::FieldDesc
                } else {
                    CollectionOrderKind::FieldAsc
                },
                Some(field),
            )
        } else {
            (CollectionOrderKind::KeyAsc, None)
        };
        let (paging_kind, paging_cursor_pointer, paging_query_param, paging_max_pages) =
            match self.paging() {
                None => (CollectionPagingKind::None, None, None, 0),
                Some(p) => match p.body_cursor() {
                    Some((cursor, param)) => (
                        CollectionPagingKind::BodyCursor,
                        Some(intern(&mut plan, cursor)),
                        Some(intern(&mut plan, param)),
                        p.max_pages,
                    ),
                    None => (CollectionPagingKind::Link, None, None, p.max_pages),
                },
            };
        let account_policy = if self.account_partition().is_some() {
            CollectionAccountPolicy::AccountPartition
        } else {
            CollectionAccountPolicy::None
        };
        let borrowed_ents: Vec<(u16, &str)> = digest_entities
            .iter()
            .map(|(o, s)| (*o, s.as_str()))
            .collect();
        let digest = collection_schema_digest(
            &plan.app_id,
            &decl.name,
            &plan,
            decl.shape,
            decl.key,
            &borrowed_ents,
        );
        let name_id = intern(&mut plan, &decl.name);
        let collection_id = crate::CollectionsId(plan.collections.len() as u32);
        plan.collections.push(CollectionsRow {
            name: name_id,
            authority,
            row_type: decl.shape,
            key_field: decl.key,
            order_kind,
            order_field,
            region: decl.region,
            pitch: decl.pitch,
            entities: ent_range,
            schema_digest: digest,
            served_fetch: decl.served.as_ref().map(|s| s.source),
            second_key: decl.served.as_ref().and_then(|s| s.second_key),
            field_pointers: fp_range,
            account_policy,
            paging_kind,
            paging_cursor_pointer,
            paging_query_param,
            paging_max_pages,
        });

        // 5. Assign deterministic `site_group` IDs (preserving distinct authored write names)
        //    and build `collection_writes` rows.
        let mut group_by_slots: BTreeMap<(Option<SlotsId>, Option<SlotsId>), u16> = BTreeMap::new();
        let mut next_group: u16 = 0;
        let mut status_slot_map: BTreeMap<u32, u16> = BTreeMap::new();
        status_slot_map.insert(
            decl.pending.0,
            pack_collection_status(collection_id.0 as u16, CollectionFacet::Opening)
                .expect("collection id < 4096"),
        );
        status_slot_map.insert(
            decl.current.0,
            pack_collection_status(collection_id.0 as u16, CollectionFacet::Usable)
                .expect("collection id < 4096"),
        );
        status_slot_map.insert(
            decl.failure.0,
            pack_collection_status(collection_id.0 as u16, CollectionFacet::Failure)
                .expect("collection id < 4096"),
        );

        let mut writes_by_action: BTreeMap<u32, Vec<(u32, u16, Code)>> = BTreeMap::new();
        for site in decl.sites.iter() {
            let group = if site.pending.is_some() || site.result.is_some() {
                *group_by_slots
                    .entry((site.pending, site.result))
                    .or_insert_with(|| {
                        let g = next_group;
                        next_group += 1;
                        g
                    })
            } else {
                let g = next_group;
                next_group += 1;
                g
            };
            if let Some(p) = site.pending {
                status_slot_map.insert(
                    p.0,
                    pack_write_site_status(group, CollectionWriteFacet::Pending)
                        .expect("site_group < 4096"),
                );
            }
            if let Some(r) = site.result {
                status_slot_map.insert(
                    r.0,
                    pack_write_site_status(group, CollectionWriteFacet::Failure)
                        .expect("site_group < 4096"),
                );
            }

            let verb = match site.operation {
                Operation::Add => CollectionWriteVerb::Add,
                Operation::Put => CollectionWriteVerb::Put,
                Operation::Set => CollectionWriteVerb::Set,
                Operation::Remove => CollectionWriteVerb::Remove,
            };
            let sf_start = plan.collection_set_fields.len() as u32;
            if let Some(fields) = self.set_fields(site) {
                for ord in fields {
                    plan.collection_set_fields.push(CollectionSetFieldsRow {
                        field_ordinal: ord as u16,
                    });
                }
            }
            let sf_range = CollectionSetFieldsRange {
                start: sf_start,
                len: plan.collection_set_fields.len() as u32 - sf_start,
            };
            let arg_type = match verb {
                CollectionWriteVerb::Remove => plan.field(decl.key).ty,
                _ => trailing_record_type(plan.code(site.argument)).unwrap_or(decl.shape),
            };
            let write_idx = plan.collection_writes.len() as u16;
            plan.collection_writes.push(CollectionWritesRow {
                collection: collection_id,
                site_group: group,
                verb,
                arg_type,
                set_fields: sf_range,
            });
            writes_by_action.entry(site.action.0).or_default().push((
                site.statement_offset,
                write_idx,
                site.argument,
            ));
        }

        // 6. Rewrite action markers into inline `<arg>; CollectionWrite(site); Pop|BindLocal`,
        //    rewrite synthetic `#collection:*` `LoadSlot`s into `CollectionStatus(packed)` across
        //    ALL 11 code tables via generated `each_code_mut`, and compact dead code ranges
        //    (`LLP 1229.003` D4.3).
        let mut code_pool = plan.code.into_owned();
        let old_code = code_pool.clone();
        let mut rewrite_unit = |code: Code, markers: &[(u32, u16, Code)]| -> Code {
            let bytes = &old_code[code.offset as usize..(code.offset + code.len) as usize];
            let Some(rewritten) = rewrite_body(bytes, &old_code, &status_slot_map, markers) else {
                return code;
            };
            let offset = code_pool.len() as u32;
            code_pool.extend_from_slice(&rewritten);
            Code {
                offset,
                len: rewritten.len() as u32,
            }
        };

        for (ai, action) in plan.actions.iter_mut().enumerate() {
            let markers = writes_by_action
                .get(&(ai as u32))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            action.body = rewrite_unit(action.body, markers);
        }
        plan.code = Cow::Owned(code_pool);
        // Rewrite status slot reads across all remaining code columns via generated `each_code_mut` (`P15`).
        let snapshot = plan.code.to_vec();
        let mut extra_pool = snapshot.clone();
        plan.each_code_mut(&mut |code: &mut Code| {
            let st = code.offset as usize;
            let en = st + code.len as usize;
            if en > snapshot.len() {
                return;
            }
            let bytes = &snapshot[st..en];
            if let Some(rewritten) = rewrite_body(bytes, &snapshot, &status_slot_map, &[]) {
                let offset = extra_pool.len() as u32;
                extra_pool.extend_from_slice(&rewritten);
                *code = Code {
                    offset,
                    len: rewritten.len() as u32,
                };
            }
        });
        // Compact dead code ranges so removed original action/arg code leaves zero dead bytes.
        let mut compacted = Vec::new();
        let mut dedup: BTreeMap<Vec<u8>, Code> = BTreeMap::new();
        plan.each_code_mut(&mut |code: &mut Code| {
            let st = code.offset as usize;
            let en = st + code.len as usize;
            if code.len == 0 || en > extra_pool.len() {
                return;
            }
            let slice = &extra_pool[st..en];
            if let Some(&existing) = dedup.get(slice) {
                *code = existing;
            } else {
                let fresh = Code {
                    offset: compacted.len() as u32,
                    len: slice.len() as u32,
                };
                compacted.extend_from_slice(slice);
                dedup.insert(slice.to_vec(), fresh);
                *code = fresh;
            }
        });
        plan.code = Cow::Owned(compacted);
        Ok(plan)
    }
}

fn trailing_record_type(bytes: &[u8]) -> Option<TypesId> {
    let mut r = Reader::new(bytes);
    let mut last_record = None;
    while !r.is_empty() {
        let op = Opcode::from_wire(r.u8().ok()?)?;
        if op == Opcode::Record {
            last_record = Some(TypesId(r.u32().ok()?));
        } else {
            for operand in op.operands() {
                skip_operand(&mut r, *operand)?;
            }
        }
    }
    last_record
}

fn skip_operand(r: &mut Reader<'_>, operand: Operand) -> Option<()> {
    match operand {
        Operand::U8 | Operand::Enum(_) => {
            r.u8().ok()?;
        }
        Operand::U16 => {
            r.u16().ok()?;
        }
        Operand::U32 | Operand::Str | Operand::Idx(_) => {
            r.u32().ok()?;
        }
        Operand::F64 => {
            r.f64().ok()?;
        }
    }
    Some(())
}

/// Rewrite one bytecode body: replace `LoadSlot` of collection status slots with
/// `CollectionStatus(packed)` and replace legacy 2-byte write markers with inline
/// argument evaluation + `CollectionWrite(site)` + (`BindLocal` | `Pop`), updating
/// all jump/callback byte targets cleanly. Returns `None` if nothing changed.
fn rewrite_body(
    bytes: &[u8],
    full_code_pool: &[u8],
    status_slots: &BTreeMap<u32, u16>,
    markers: &[(u32, u16, Code)],
) -> Option<Vec<u8>> {
    // Fast check: skip untouched bodies.
    let mut changed = !markers.is_empty();
    if !changed {
        let mut scan = Reader::new(bytes);
        while !scan.is_empty() {
            let op = Opcode::from_wire(scan.u8().ok()?)?;
            if op == Opcode::LoadSlot {
                let slot = scan.u32().ok()?;
                if status_slots.contains_key(&slot) {
                    changed = true;
                    break;
                }
            } else {
                for operand in op.operands() {
                    skip_operand(&mut scan, *operand)?;
                }
            }
        }
    }
    if !changed {
        return None;
    }

    let marker_map: BTreeMap<usize, (u16, Code)> = markers
        .iter()
        .map(|&(off, site, arg)| (off as usize, (site, arg)))
        .collect();

    // Compute live local depth at every instruction PC so inlined arg code rebases
    // `LoadLocal` / `StoreLocal` past the enclosing action's active locals (`LLP 1229.003` D4.3).
    let local_depth_at = compute_local_depths(bytes)?;

    let mut out = Writer::default();
    let mut old_to_new: BTreeMap<usize, usize> = BTreeMap::new();
    let mut patches: Vec<(usize, usize)> = Vec::new();
    let mut r = Reader::new(bytes);

    while !r.is_empty() {
        let pc = r.position();
        old_to_new.insert(pc, out.len());

        if let Some(&(site_idx, arg_code)) = marker_map.get(&pc) {
            // Skip 2-byte legacy marker (`Unit|None` followed by `Pop|BindLocal`).
            let _marker_head = r.u8().ok()?;
            let marker_tail = r.u8().ok()?;
            let arg_bytes = &full_code_pool
                [arg_code.offset as usize..(arg_code.offset + arg_code.len) as usize];
            let enclosing_locals = local_depth_at.get(&pc).copied().unwrap_or(0);
            inline_arg_without_return(arg_bytes, status_slots, enclosing_locals, &mut out)?;
            out.u8(Opcode::CollectionWrite as u8);
            out.u16(site_idx);
            out.u8(marker_tail);
            continue;
        }

        let op_byte = r.u8().ok()?;
        let op = Opcode::from_wire(op_byte)?;
        if op == Opcode::LoadSlot {
            let slot = r.u32().ok()?;
            if let Some(&packed) = status_slots.get(&slot) {
                out.u8(Opcode::CollectionStatus as u8);
                out.u16(packed);
            } else {
                out.u8(op_byte);
                out.u32(slot);
            }
            continue;
        }

        out.u8(op_byte);
        match op {
            Opcode::Jump
            | Opcode::JumpIfFalse
            | Opcode::JumpIfNone
            | Opcode::Map
            | Opcode::Filter => {
                let target = r.u32().ok()? as usize;
                patches.push((out.len(), target));
                out.u32(0);
            }
            _ => {
                let start = r.position();
                for operand in op.operands() {
                    skip_operand(&mut r, *operand)?;
                }
                let end = r.position();
                out.bytes(&bytes[start..end]);
            }
        }
    }
    old_to_new.insert(bytes.len(), out.len());

    let mut buf = out.into_vec();
    for (patch_at, old_target) in patches {
        let new_target = *old_to_new.get(&old_target)?;
        buf[patch_at..patch_at + 4].copy_from_slice(&(new_target as u32).to_le_bytes());
    }
    Some(buf)
}

fn compute_local_depths(bytes: &[u8]) -> Option<BTreeMap<usize, u16>> {
    let mut depths: BTreeMap<usize, u16> = BTreeMap::new();
    let mut cb_ends: Vec<(usize, u16)> = Vec::new();
    let mut current: Option<u16> = Some(0);
    let mut r = Reader::new(bytes);
    while !r.is_empty() {
        let pc = r.position();
        while cb_ends.last().is_some_and(|&(end_pc, _)| end_pc == pc) {
            let (_, outer_depth) = cb_ends.pop().unwrap();
            current = Some(outer_depth);
        }
        let d = match (current, depths.get(&pc).copied()) {
            (Some(c), _) => c,
            (None, Some(j)) => j,
            (None, None) => 0,
        };
        depths.insert(pc, d);
        let op = Opcode::from_wire(r.u8().ok()?)?;
        let mut arg0 = 0u32;
        for (i, operand) in op.operands().iter().enumerate() {
            let v = match operand {
                Operand::U8 | Operand::Enum(_) => u32::from(r.u8().ok()?),
                Operand::U16 => u32::from(r.u16().ok()?),
                Operand::U32 | Operand::Str | Operand::Idx(_) => r.u32().ok()?,
                Operand::F64 => {
                    let _ = r.f64().ok()?;
                    0
                }
            };
            if i == 0 {
                arg0 = v;
            }
        }
        match op {
            Opcode::BindLocal => current = Some(d.checked_add(1)?),
            Opcode::DropLocal => current = Some(d.saturating_sub(1)),
            Opcode::Jump => {
                depths.entry(arg0 as usize).or_insert(d);
                current = None;
            }
            Opcode::JumpIfFalse | Opcode::JumpIfNone => {
                depths.entry(arg0 as usize).or_insert(d);
                current = Some(d);
            }
            Opcode::Map | Opcode::Filter => {
                depths.entry(arg0 as usize).or_insert(d);
                cb_ends.push((arg0 as usize, d));
                current = Some(d.checked_add(2)?);
            }
            Opcode::Return | Opcode::AbortTurn => {
                current = None;
            }
            _ => current = Some(d),
        }
    }
    Some(depths)
}

fn inline_arg_without_return(
    arg_bytes: &[u8],
    status_slots: &BTreeMap<u32, u16>,
    enclosing_locals: u16,
    out: &mut Writer,
) -> Option<()> {
    let base = out.len();
    let mut old_to_new: BTreeMap<usize, usize> = BTreeMap::new();
    let mut patches: Vec<(usize, usize)> = Vec::new();
    let mut tmp = Writer::default();
    let mut r = Reader::new(arg_bytes);
    while !r.is_empty() {
        let pc = r.position();
        old_to_new.insert(pc, base + tmp.len());
        let op_byte = r.u8().ok()?;
        let op = Opcode::from_wire(op_byte)?;
        if op == Opcode::Return && r.is_empty() {
            break;
        }
        if op == Opcode::LoadSlot {
            let slot = r.u32().ok()?;
            if let Some(&packed) = status_slots.get(&slot) {
                tmp.u8(Opcode::CollectionStatus as u8);
                tmp.u16(packed);
            } else {
                tmp.u8(op_byte);
                tmp.u32(slot);
            }
            continue;
        }
        if op == Opcode::LoadLocal || op == Opcode::StoreLocal {
            let local_idx = r.u16().ok()?;
            let rebased = local_idx.checked_add(enclosing_locals)?;
            tmp.u8(op_byte);
            tmp.u16(rebased);
            continue;
        }
        tmp.u8(op_byte);
        match op {
            Opcode::Jump
            | Opcode::JumpIfFalse
            | Opcode::JumpIfNone
            | Opcode::Map
            | Opcode::Filter => {
                let target = r.u32().ok()? as usize;
                patches.push((tmp.len(), target));
                tmp.u32(0);
            }
            _ => {
                let start = r.position();
                for operand in op.operands() {
                    skip_operand(&mut r, *operand)?;
                }
                let end = r.position();
                tmp.bytes(&arg_bytes[start..end]);
            }
        }
    }
    old_to_new.insert(arg_bytes.len(), base + tmp.len());
    let mut buf = tmp.into_vec();
    for (patch_at, old_target) in patches {
        let new_target = *old_to_new.get(&old_target)?;
        buf[patch_at..patch_at + 4].copy_from_slice(&(new_target as u32).to_le_bytes());
    }
    out.bytes(&buf);
    Some(())
}
