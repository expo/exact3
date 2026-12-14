//! Typed source receipts. One first-write journal entry retains the directory
//! roots for source rows, the hash index and order blocks until settlement.
mod children;
pub mod instances;
mod replace;
pub mod schedule;
pub mod text;
pub mod tree;
use crate::{
    codec::{KeyedIndex, TypeDesc, WireKind},
    directory::Directory,
    layout_seam::{Constraints, LayoutKind},
    order_tree::{CountedOrderTree, OrderCursor},
    scene_delta::SpliceBatch,
    splices::{SceneBase, SpliceEdit},
    style_ir::StyleSite,
    CoreFault, CoreSession, SlotId, Turn,
};
use alloc::{borrow::Cow, rc::Rc, string::String, vec, vec::Vec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scalar {
    Bool(bool),
    U32(u32),
    I64(i64),
    Bytes(Vec<u8>),
    Utf8(String),
    Null,
}
impl Scalar {
    pub fn with_bytes<T>(&self, f: impl FnOnce(&[u8]) -> T) -> T {
        match self {
            Self::U32(v) => f(&v.to_le_bytes()),
            Self::I64(v) => f(&v.to_le_bytes()),
            Self::Bool(v) => f(&[u8::from(*v)]),
            Self::Null => f(&[]),
            Self::Bytes(b) => f(b),
            Self::Utf8(s) => f(s.as_bytes()),
        }
    }
    pub fn kind(&self) -> WireKind {
        match self {
            Self::Bool(_) => WireKind::Bool,
            Self::U32(_) => WireKind::U32,
            Self::I64(_) => WireKind::I64,
            Self::Bytes(_) => WireKind::Bytes,
            Self::Utf8(_) => WireKind::Utf8,
            Self::Null => WireKind::Null,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiptBase {
    pub session: u64,
    pub parent: SlotId,
    pub version: u64,
    pub tag: u16,
    pub schema_version: u16,
}
#[derive(Clone, Debug)]
pub enum KeyedEdit {
    Insert { at: u32, fields: Vec<Scalar> },
    Update { id: SlotId, fields: Vec<Scalar> },
    Delete(SlotId),
    Move { id: SlotId, dest_after_removal: u32 },
    MoveBefore { id: SlotId, anchor: Option<SlotId> },
}
#[derive(Clone, Debug)]
pub struct KeyedReceipt {
    pub base: ReceiptBase,
    pub edits: Vec<KeyedEdit>,
}
#[derive(Clone, Copy, Debug)]
pub struct RowSchema {
    pub desc: TypeDesc,
    pub key_field: usize,
}
type RowText = fn(&str, i64, u32) -> Result<String, CoreFault>;

#[derive(Clone, Copy, Debug)]
pub struct RowBinding {
    text_field: u32,
    named_text: bool,
    declared_kind: Option<u8>,
    render_with_position: Option<RowText>,
}
impl RowBinding {
    // A schema's unique u16 field ids bound its width. Preserve an invalid
    // constructor argument as an out-of-range index for admission to refuse.
    const fn field_index(index: usize) -> u32 {
        if index > u16::MAX as usize {
            u32::MAX
        } else {
            index as u32
        }
    }
    pub const fn text(text_field: usize) -> Self {
        Self {
            text_field: Self::field_index(text_field),
            named_text: false,
            declared_kind: None,
            render_with_position: None,
        }
    }

    pub const fn positioned(text_field: usize, render: RowText) -> Self {
        Self {
            text_field: Self::field_index(text_field),
            named_text: false,
            declared_kind: None,
            render_with_position: Some(render),
        }
    }
}
#[derive(Clone)]
pub struct KeyedRow {
    fields: Rc<[Scalar]>,
    pub local_count: i64,
    position: u32,
}
impl KeyedRow {
    pub fn fields(&self) -> &[Scalar] {
        &self.fields
    }
}
#[derive(Clone)]
pub struct KeyedCollection {
    base: ReceiptBase,
    schema: RowSchema,
    binding: RowBinding,
    order: CountedOrderTree,
    keys: KeyedIndex,
    rows: Directory<KeyedRow>,
    #[cfg(debug_assertions)]
    visits: u64,
    #[cfg(debug_assertions)]
    reads: Rc<core::cell::Cell<u64>>,
}
impl KeyedCollection {
    /// An empty typed source is also the base for decoding its first HTTP receipt.
    pub fn empty(
        session: u64,
        parent: SlotId,
        schema: RowSchema,
        binding: RowBinding,
    ) -> Result<Self, CoreFault> {
        if schema.desc.fields.windows(2).any(|w| w[0].id >= w[1].id)
            || schema.key_field >= schema.desc.fields.len()
            || schema
                .desc
                .fields
                .get(binding.text_field as usize)
                .is_none_or(|f| f.wire_kind != WireKind::Utf8)
        {
            return Err(CoreFault::InvalidPlan);
        }
        let base = ReceiptBase {
            session,
            parent,
            version: 0,
            tag: schema.desc.tag,
            schema_version: schema.desc.version,
        };
        Ok(Self {
            base,
            schema,
            binding,
            order: Default::default(),
            keys: KeyedIndex::new(base.session ^ parent.bits()),
            rows: Directory::default(),
            #[cfg(debug_assertions)]
            visits: 0,
            #[cfg(debug_assertions)]
            reads: Rc::default(),
        })
    }
    pub fn base(&self) -> ReceiptBase {
        self.base
    }
    pub fn schema(&self) -> RowSchema {
        self.schema
    }
    pub fn order(&self) -> &CountedOrderTree {
        &self.order
    }
    pub fn iter(&self) -> OrderCursor<'_> {
        self.order.iter()
    }
    pub fn row(&self, id: SlotId) -> Option<&KeyedRow> {
        #[cfg(debug_assertions)]
        self.reads.set(self.reads.get() + 1);
        self.rows.get(id.bits())
    }
    pub fn row_reads(&self) -> u64 {
        #[cfg(debug_assertions)]
        {
            self.reads.get()
        }
        #[cfg(not(debug_assertions))]
        {
            0
        }
    }
    pub fn key_operations(&self) -> u64 {
        self.keys.operations()
    }
    pub fn has_key(&self, key: &Scalar) -> bool {
        if self.unindexed() {
            let at = self.schema.key_field;
            return self.rows.iter().any(|(_, row)| row.fields[at] == *key);
        }
        key.with_bytes(|b| self.keys.lookup(b).is_some())
    }
    /// A declared tree's parent keeps no index of its keys: its rows are reconciled whole,
    /// each wanted key against the keys held, and only a receipt's matcher asks whether a
    /// key is held, of a source's rows. A question of this parent reads its rows.
    fn unindexed(&self) -> bool {
        self.binding.declared_kind.is_some()
    }
    pub fn visits(&self) -> u64 {
        #[cfg(debug_assertions)]
        {
            self.visits
        }
        #[cfg(not(debug_assertions))]
        {
            0
        }
    }
    fn check(&self, fields: &[Scalar]) -> Result<(), CoreFault> {
        if fields.len() != self.schema.desc.fields.len()
            || fields.iter().zip(self.schema.desc.fields).any(|(v, f)| {
                v.kind() != f.wire_kind || v.with_bytes(|b| b.len() > f.max_len as usize)
            })
        {
            Err(CoreFault::TypeMismatch)
        } else {
            Ok(())
        }
    }
    fn check_update<'a>(
        &self,
        fields: &[Scalar],
        live: impl FnOnce() -> Result<&'a KeyedRow, CoreFault>,
    ) -> Result<(), CoreFault> {
        self.check(fields)?;
        if live()?.fields[self.schema.key_field] != fields[self.schema.key_field] {
            return Err(CoreFault::StaleBase);
        }
        Ok(())
    }
    fn validate(&self, edits: &[KeyedEdit]) -> Result<(), CoreFault> {
        // Each row the receipt deletes, with the edit that deletes it, in one list whose
        // room is asked for: a refused allocation is the turn's verdict.
        let deletes = |edit: &&KeyedEdit| matches!(edit, KeyedEdit::Delete(_));
        let mut deleted = Vec::new();
        deleted.try_reserve_exact(edits.iter().filter(deletes).count())?;
        for (at, edit) in edits.iter().enumerate() {
            if let KeyedEdit::Delete(id) = edit {
                deleted.push((*id, at));
            }
        }
        deleted.sort_unstable();
        let mut len = self.order.len();
        for (at, edit) in edits.iter().enumerate() {
            // A row is live to an edit until an earlier edit deletes it.
            let live = |id: &SlotId| {
                let first = deleted.partition_point(|(row, _)| row < id);
                if (deleted.get(first)).is_some_and(|(row, by)| row == id && *by < at) {
                    return Err(CoreFault::StaleBase);
                }
                self.row(*id).ok_or(CoreFault::StaleBase)
            };
            match edit {
                KeyedEdit::Insert { at, fields } => {
                    self.check(fields)?;
                    if *at > len {
                        return Err(CoreFault::StaleBase);
                    }
                    len = len.checked_add(1).ok_or(CoreFault::IntegerOverflow)?;
                }
                KeyedEdit::Update { id, fields } => {
                    self.check_update(fields, || live(id))?;
                }
                KeyedEdit::Delete(id) => {
                    live(id)?;
                    len -= 1;
                }
                KeyedEdit::Move {
                    id,
                    dest_after_removal,
                } => {
                    live(id)?;
                    if *dest_after_removal >= len {
                        return Err(CoreFault::StaleBase);
                    }
                }
                KeyedEdit::MoveBefore { id, anchor } => {
                    live(id)?;
                    if let Some(a) = anchor {
                        if a == id {
                            return Err(CoreFault::StaleBase);
                        }
                        live(a)?;
                    }
                }
            }
        }
        Ok(())
    }
    // Inserts and updates keep the receipt alive until the text is staged.
    fn label<'a>(
        &self,
        fields: &'a [Scalar],
        position: u32,
        count: i64,
    ) -> Result<Cow<'a, str>, CoreFault> {
        let Scalar::Utf8(title) = &fields[self.binding.text_field as usize] else {
            return Err(CoreFault::TypeMismatch);
        };
        match self.binding.render_with_position {
            Some(render) => render(title, count, position).map(Cow::Owned),
            None => Ok(Cow::Borrowed(title)),
        }
    }
    // A label read from a held row must survive the following collection edit.
    fn held_label(&self, row: &KeyedRow, position: u32, count: i64) -> Result<String, CoreFault> {
        match self.label(row.fields(), position, count)? {
            Cow::Owned(text) => Ok(text),
            Cow::Borrowed(text) => crate::scene_delta::owned_text(text),
        }
    }
    fn add_key(&mut self, key: &Scalar) -> Result<(), CoreFault> {
        if self.unindexed() {
            return Ok(());
        }
        key.with_bytes(|b| {
            if let Some(n) = self.keys.value_mut(b) {
                *n += 1;
                Ok(())
            } else {
                self.keys.insert(b, 1)
            }
        })
    }
    fn drop_key(&mut self, key: &Scalar) {
        if self.unindexed() {
            return;
        }
        key.with_bytes(|b| {
            let n = self.keys.value_mut(b).expect("live source key");
            *n -= 1;
            if *n == 0 {
                self.keys.erase(b);
            }
        });
    }
}
#[derive(Clone)]
pub(crate) struct Collections {
    session: u64,
    pub(crate) window_owners: Directory<SlotId>,
    pub(crate) windows: Directory<crate::window::Window>,
    parents: Directory<CountedOrderTree>,
    items: Directory<KeyedCollection>,
    /// The style program every row of a declared tree starts from, compiled once.
    row_site: Option<StyleSite>,
}
impl Collections {
    pub(crate) async fn drop_async(self) {
        self.parents
            .drop_with_async(async |tree| tree.drop_async().await)
            .await;
        self.items.drop_async().await;
        self.windows.drop_async().await;
        self.window_owners.drop_async().await;
    }
    pub fn new(session: u64) -> Self {
        Self {
            session,
            window_owners: Default::default(),
            windows: Default::default(),
            parents: Default::default(),
            items: Directory::default(),
            row_site: None,
        }
    }
    pub fn get(&self, parent: SlotId) -> Option<&KeyedCollection> {
        self.items.get(parent.bits())
    }
    fn edit(&mut self, parent: SlotId) -> &mut KeyedCollection {
        self.items.get_mut(parent.bits()).expect("validated source")
    }
}
impl CoreSession {
    pub fn collection(&self, parent: SlotId) -> Option<&KeyedCollection> {
        self.keyed.get(parent)
    }
    /// Count both orders a repeated site edits: the collection and its parent's mixed children.
    pub fn order_counters(&self, parent: SlotId) -> crate::order_tree::OrderCounters {
        let mut work = self
            .collection(parent)
            .map(|c| c.order.counters())
            .unwrap_or_default();
        if let Some(order) = self.keyed.parents.get(parent.bits()) {
            let children = order.counters();
            work.tree_steps += children.tree_steps;
            work.nodes_split_or_merged += children.nodes_split_or_merged;
            work.node_copies += children.node_copies;
            work.copy_bytes += children.copy_bytes;
        }
        work
    }
    pub fn scene_base(&self) -> SceneBase {
        self.scene.splice_base()
    }
}
impl Turn<'_> {
    pub fn collection(&self, parent: SlotId) -> Option<&KeyedCollection> {
        if self.fault.is_some() {
            if let Some(original) = self.session.scratch.journal.original_keyed() {
                return original.get(parent);
            }
        }
        self.session.collection(parent)
    }
    pub fn mount_collection(
        &mut self,
        parent: SlotId,
        schema: RowSchema,
        binding: RowBinding,
    ) -> Result<(), CoreFault> {
        self.stage(|s| {
            if !s.arena.contains(parent) || s.keyed.get(parent).is_some() {
                return Err(CoreFault::StaleBase);
            }
            // Keyed tree regions (`declared_kind.is_some()`, e.g. `if`/`for` branches containing
            // multi-run `text:` paragraphs) may attach child text runs onto a `Text`/`AbsentText`
            // paragraph parent; ordinary keyed collections still require a container (`1190/mount-container`).
            let is_text_run_parent =
                binding.declared_kind.is_some() && s.layout.is_text_paragraph(parent);
            if !is_text_run_parent {
                s.require_region_parent(parent)?;
            }
            let collection = KeyedCollection::empty(s.keyed.session, parent, schema, binding)?;
            s.scratch.journal.before_keyed(&s.keyed)?;
            let order = s.keyed.children(parent);
            order.insert_in_turn(order.len(), parent, 0)?;
            s.keyed.items.put(parent.bits(), collection);
            Ok(())
        })
    }
    pub fn set_local_count(
        &mut self,
        parent: SlotId,
        id: SlotId,
        count: i64,
    ) -> Result<(), CoreFault> {
        let text = self.stage(|s| {
            let c = s.keyed.get(parent).ok_or(CoreFault::StaleBase)?;
            let row = c.row(id).ok_or(CoreFault::StaleBase)?;
            let text = c.held_label(row, row.position, count)?;
            s.scratch.journal.before_keyed(&s.keyed)?;
            s.keyed
                .edit(parent)
                .rows
                .get_mut(id.bits())
                .unwrap()
                .local_count = count;
            Ok(text)
        })?;
        self.set_text(id, &text)
    }
    /// Apply a receipt against the scene base it was read with: a base the session has
    /// moved past, or a receipt whose collection has changed since, is refused.
    pub fn apply_keyed_against(
        &mut self,
        expected: SceneBase,
        receipt: KeyedReceipt,
    ) -> Result<(), CoreFault> {
        self.stage(|s| {
            if s.scene_base() == expected {
                Ok(())
            } else {
                Err(CoreFault::StaleBase)
            }
        })?;
        self.apply_keyed(receipt)
    }
    pub fn apply_keyed(&mut self, receipt: KeyedReceipt) -> Result<(), CoreFault> {
        self.apply_receipt(
            receipt.base,
            receipt.edits,
            KeyedCollection::validate,
            Self::apply_edits,
        )
    }

    fn apply_receipt<E>(
        &mut self,
        base: ReceiptBase,
        edits: Vec<E>,
        validate: impl FnOnce(&KeyedCollection, &[E]) -> Result<(), CoreFault>,
        apply: impl FnOnce(&mut Self, SlotId, Vec<E>) -> Result<(), CoreFault>,
    ) -> Result<(), CoreFault> {
        let p = base.parent;
        self.stage(|s| {
            if !s.arena.contains(p) {
                return Err(CoreFault::StaleBase);
            }
            let c = s.keyed.get(p).ok_or(CoreFault::StaleBase)?;
            if c.base != base {
                return Err(CoreFault::StaleBase);
            }
            validate(c, &edits)?;
            s.scratch.journal.before_keyed(&s.keyed)?;
            s.keyed.edit(p).base.version = base
                .version
                .checked_add(1)
                .ok_or(CoreFault::IntegerOverflow)?;
            Ok(())
        })?;
        let result = apply(self, p, edits);
        if let Err(e) = result {
            self.fault = Some(e)
        }
        result
    }

    fn update_leaves(
        &mut self,
        base: ReceiptBase,
        updates: Vec<(SlotId, Rc<[Scalar]>)>,
    ) -> Result<(), CoreFault> {
        self.apply_receipt(
            base,
            updates,
            |c, updates| {
                for (id, fields) in updates {
                    c.check_update(fields, || c.row(*id).ok_or(CoreFault::StaleBase))?;
                }
                Ok(())
            },
            |turn, parent, updates| {
                for (id, fields) in updates {
                    if let Some(old) = turn.update_row(parent, id, fields)? {
                        turn.session.scratch.leaf_rows.keep(old);
                    }
                }
                Ok(())
            },
        )
    }
    fn retire_row(&mut self, id: SlotId, handled_parent: Option<SlotId>) -> Result<(), CoreFault> {
        self.session.scratch.writes.try_reserve(1)?;
        self.session
            .scratch
            .writes
            .push(crate::journal::Write::Remove(id));
        if let Some(children) = self.collection(id) {
            if children.binding.declared_kind.is_some() {
                // Detaching the parent drops the declared collection. Share its order
                // while retiring descendants without rebuilding or editing that order.
                let order = children.order.clone();
                for child in order.iter() {
                    self.retire_row(child, Some(id))?;
                }
            } else {
                self.replace_keyed(id, Vec::new())?;
            }
        }
        self.session.unmount_node(id, handled_parent)
    }

    fn update_row(
        &mut self,
        p: SlotId,
        id: SlotId,
        fields: impl core::ops::Deref<Target = [Scalar]> + Into<Rc<[Scalar]>>,
    ) -> Result<Option<Rc<[Scalar]>>, CoreFault> {
        let c = self.session.keyed.get(p).unwrap();
        let row = c.row(id).ok_or(CoreFault::StaleBase)?;
        if row.fields.as_ref() == &*fields {
            return Ok(None);
        }
        let renamed = c.binding.named_text && row.fields[2..] != fields[2..];
        if row.fields[c.binding.text_field as usize] != fields[c.binding.text_field as usize] {
            let pos = row.position;
            let text = c.label(&fields, pos, row.local_count)?;
            self.set_text(id, &text)?;
        }
        if renamed {
            self.stage_row_name(id, &fields)?;
        }
        let c = self.session.keyed.edit(p);
        let row = c.rows.get_mut(id.bits()).unwrap();
        let old = core::mem::replace(&mut row.fields, fields.into());
        #[cfg(debug_assertions)]
        {
            c.visits += 1;
        }
        Ok(Some(old))
    }

    fn apply_edits(&mut self, p: SlotId, edits: Vec<KeyedEdit>) -> Result<(), CoreFault> {
        let detached = self.session.detach_leading_rows(p, &edits)?;
        for (i, edit) in edits.into_iter().enumerate() {
            let c = self.session.keyed.get(p).unwrap();
            let n = c.order.len();
            let mut positions = 0..0;
            match edit {
                KeyedEdit::Insert { at, fields } => {
                    let text = c.label(&fields, at, 0)?;
                    let named = c.binding.named_text;
                    let anchor = c.order.select_logical(at).ok();
                    let (kind, site) = if let Some(index) = c.binding.declared_kind {
                        let Some(Scalar::U32(tag)) = fields.get(usize::from(index)) else {
                            return Err(CoreFault::TypeMismatch);
                        };
                        let kind = LayoutKind::wire(*tag).ok_or(CoreFault::InvalidPlan)?;
                        (kind, None)
                    } else {
                        (LayoutKind::Text, Some(StyleSite::default()))
                    };
                    // Every declared row shares one program, where each compiled its own.
                    let site = match site.or_else(|| self.session.keyed.row_site.clone()) {
                        Some(site) => site,
                        None => {
                            let rule = crate::style_ir::StyleRule::initial_content_box();
                            let site = StyleSite::new(crate::style_ir::StyleIr::compile(&[rule])?);
                            self.session.keyed.row_site = Some(site.clone());
                            site
                        }
                    };
                    let id = self.layout_node_before(
                        &text,
                        Some(p),
                        kind,
                        Constraints::default(),
                        site,
                        Some(anchor.unwrap_or(p)),
                    )?;
                    if named {
                        self.stage_row_name(id, &fields)?;
                    }
                    let c = self.session.keyed.edit(p);
                    c.add_key(&fields[c.schema.key_field])?;
                    c.order.insert_in_turn(at, id, 1)?;
                    c.rows.put(
                        id.bits(),
                        KeyedRow {
                            fields: fields.into(),
                            local_count: 0,
                            position: at,
                        },
                    );
                    #[cfg(debug_assertions)]
                    {
                        c.visits += 1;
                    }
                    positions = at + 1..n + 1;
                }
                KeyedEdit::Update { id, fields } => {
                    self.update_row(p, id, fields)?;
                }
                KeyedEdit::Delete(id) => {
                    let key =
                        c.row(id).ok_or(CoreFault::StaleBase)?.fields[c.schema.key_field].clone();
                    let c = self.session.keyed.edit(p);
                    // Each collection entry contributes one row. Only the parent's
                    // mixed child order can include zero-width markers.
                    let (at, _) = c.order.remove_in_turn(id)?;
                    c.drop_key(&key);
                    c.rows.remove(id.bits());
                    #[cfg(debug_assertions)]
                    {
                        c.visits += 1;
                    }
                    self.retire_row(id, (i < detached).then_some(p))?;
                    positions = at..n - 1;
                }
                KeyedEdit::Move { id, .. } | KeyedEdit::MoveBefore { id, .. } => {
                    let old = c.order.rank_logical(id)?;
                    let to = match edit {
                        KeyedEdit::Move {
                            dest_after_removal, ..
                        } => dest_after_removal,
                        KeyedEdit::MoveBefore { anchor, .. } => {
                            let rank = anchor.map_or(Ok(n), |a| c.order.rank_logical(a))?;
                            rank - u32::from(rank > old)
                        }
                        _ => unreachable!(),
                    };
                    if old == to {
                        continue;
                    }
                    let c = self.session.keyed.edit(p);
                    c.order.move_in_turn(id, to)?;
                    let anchor = c.order.select_logical(to + 1).ok();
                    self.session
                        .place_child(p, id, anchor.unwrap_or(p), Some(to > old))?;
                    positions = old.min(to)..old.max(to) + 1;
                }
            }
            if self
                .session
                .keyed
                .get(p)
                .unwrap()
                .binding
                .render_with_position
                .is_some()
            {
                for pos in positions {
                    let c = self.session.keyed.edit(p);
                    let id = c.order.select_logical(pos)?;
                    let row = c.row(id).unwrap();
                    let text = c.held_label(row, pos, row.local_count)?;
                    c.rows.get_mut(id.bits()).unwrap().position = pos;
                    #[cfg(debug_assertions)]
                    {
                        c.visits += 1;
                    }
                    self.set_text(id, &text)?;
                }
            }
        }
        Ok(())
    }
}
