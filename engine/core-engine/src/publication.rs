use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_core::scene_delta::{StringProperty, TextNode};
use exact_core::scene_names::{HostRow, NodeNumbers};
use exact_core::SlotId;
use exact_core_plan::vocab::{NodeType, PropId};
use exact_core_plan::Site;
use exact_scene::{ClipRect, Font, Item, Kind, Node, Tables, Text, TextColour, TextStyle};

mod structure;

pub(super) struct Sites<const SELECT: u32> {
    authored: Vec<(Kind, Site)>,
    clips: Option<exact_core_plan::ClipUnit>,
    columns: Option<&'static exact_core_plan::ColumnLink>,
    #[cfg(exact_native)]
    native: Option<&'static exact_core_plan::native_tables::NativeTables>,
    pub roots: Vec<SlotId>,
    pub stacking: bool,
    /// Development only: stacking inputs written into, or copied by a clone of, a
    /// retained map.
    pub(super) stacking_written: crate::stacking::Written,
    pub(super) plan: exact_core_plan::PlanRef,
    #[cfg(feature = "development")]
    unsupported_colours: Vec<(u32, &'static str, String)>,
    pub back_guards: bool,
    #[cfg(exact_canvas_images)]
    pub portable_symbols: bool,
    #[cfg(exact_native)]
    pub navigation: bool,
    #[cfg(exact_native)]
    pub dialogs: bool,
    #[cfg(exact_native)]
    pub submit: bool,
    #[cfg(exact_native)]
    pub field_policy: bool,
    #[cfg(exact_native)]
    pub hover: bool,
    #[cfg(exact_native)]
    pub snap: bool,
    #[cfg(exact_native)]
    pub reorder: bool,
    /// Seed: an update in place fails after its first rebuilt row.
    #[cfg(all(test, not(exact_native)))]
    pub refuse_after_row: bool,
    /// Seed: a structural revision rebuilds every child of each changed parent.
    #[cfg(test)]
    pub rebuild_siblings: bool,
    /// Seed: a turn that checks the retained stacking inputs copies the whole map and
    /// drops the copy, still publishing the map it held.
    #[cfg(test)]
    pub copy_stacking: bool,
    /// Seeds in the structural builder.
    #[cfg(test)]
    pub defects: Defects,
}

/// Defects a structural revision can be seeded with.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
pub(super) struct Defects {
    /// It leaves the kept place of each row a splice moved.
    pub unshifted: bool,
    /// It keeps a removed row's entry in the published-row index.
    pub stale_index: bool,
    /// It splices each changed parent's children as one run.
    pub one_splice: bool,
    /// It numbers a parent's created children, and a created node's children, last to
    /// first.
    pub misnumbered: bool,
    /// It leaves the created nodes' side rows out of its revision and the kept tables.
    pub drop_fresh_side: bool,
}

pub(super) fn side<R: exact_scene::Side>(sides: &mut exact_scene::Sides, row: R) {
    insert(sides, row, String::new())
}
pub(super) fn insert<R: exact_scene::Side>(sides: &mut exact_scene::Sides, row: R, text: String) {
    R::of_mut(sides).insert(row.key(), (row, text));
}

/// The kind of a control whose plan sets no property word, as the kernel answers it.
pub(super) const UNNAMED_CONTROL: exact_schema::ControlKind = exact_schema::ControlKind::Checkbox;

impl<const SELECT: u32> Sites<SELECT> {
    pub fn new(
        shared: exact_core_plan::PlanRef,
        _uses: &exact_core_plan::Counts,
        links: exact_core_plan::Links,
    ) -> Result<Self, String> {
        let plan = &*shared;
        let stacking =
            SELECT & exact_core_plan::PAINT_ORDER != 0 && exact_core_plan::needs_paint_order(_uses);
        #[cfg(exact_core_no_std)]
        if stacking {
            return Err("paint order needs the kernel's stacking rules, which a product built without the standard library does not link; build the product with the standard library".into());
        }
        let mut authored = Vec::new();
        let mut roots = Vec::new();
        for id in exact_core_plan::mount_order(plan, links.regions) {
            let s = Site::with_styles(plan, id, None, links.clips);
            if s.root {
                roots.push(SlotId::initial(authored.len() as u32));
            }
            authored.push(Self::kind(plan, s, None).map_err(fault)?);
        }
        #[cfg(exact_native)]
        let chrome = [
            "prop.navigationKey",
            "prop.navigationBar",
            "prop.navigationScroll",
        ];
        // A development build refuses links that leave the bar out; a release build, whose
        // links are its own plan's, pays for no check.
        #[cfg(exact_native)]
        debug_assert!(
            SELECT & exact_core_plan::NATIVE_BAR != 0
                || !chrome.iter().any(|key| _uses.contains_key(*key)),
            "prop.navigationKey: regenerate the product links with its bar"
        );
        Ok(Self {
            clips: links.clips,
            columns: links.columns,
            #[cfg(exact_native)]
            native: links.native,
            authored,
            roots,
            stacking,
            stacking_written: Default::default(),
            plan: shared.clone(),
            #[cfg(feature = "development")]
            unsupported_colours: crate::border::unsupported_colours(plan),
            back_guards: false,
            #[cfg(exact_canvas_images)]
            portable_symbols: false,
            #[cfg(exact_native)]
            navigation: chrome.iter().any(|key| _uses.contains_key(*key)),
            #[cfg(exact_native)]
            dialogs: SELECT & exact_core_plan::PROPERTY_WORDS != 0
                && crate::native::needs_dialogs(plan),
            #[cfg(exact_native)]
            submit: false,
            #[cfg(exact_native)]
            field_policy: [
                "handlers.event.submit",
                "handlers.event.focus",
                "handlers.event.blur",
            ]
            .iter()
            .any(|key| _uses.contains_key(*key)),
            #[cfg(exact_native)]
            hover: false,
            #[cfg(exact_native)]
            snap: links.native.is_some_and(|n| n.snap.is_some())
                && (_uses.contains_key("style.scroll_snap_type")
                    || _uses.contains_key("style.scroll_snap_align")),
            #[cfg(exact_native)]
            reorder: _uses.contains_key("handlers.event.reorderdrop")
                || _uses.contains_key("prop.reorderFor")
                || _uses.contains_key("prop.reorderGroup"),
            #[cfg(all(test, not(exact_native)))]
            refuse_after_row: false,
            #[cfg(test)]
            rebuild_siblings: false,
            #[cfg(test)]
            copy_stacking: false,
            #[cfg(test)]
            defects: Defects::default(),
        })
    }
    fn kind(
        plan: &Plan,
        s: Site,
        row: Option<&TextNode>,
    ) -> Result<(Kind, Site), exact_core::CoreFault> {
        use exact_core::scene_delta::StringProperty::{RoleTokens, Value};
        let missing = exact_core::CoreFault::InvalidPlan;
        let ty = NodeType::from_wire(s.node_type).ok_or(missing)?;
        // A plan that sets no property word authors no control type and no accessibility
        // role, so its nodes keep the implicit roles of their kinds and a product of one
        // links no table of control kinds. Admission refuses a bare `Control` on
        // `layout.control-metrics`; the native button it admits requires a `type` binding,
        // which is a property word.
        let kind = {
            let control = if ty != NodeType::Control {
                None
            } else if SELECT & exact_core_plan::PROPERTY_WORDS != 0 {
                let role = row
                    .map(|r| r.properties.owned(RoleTokens))
                    .transpose()?
                    .flatten();
                let has_value = row
                    .map(|r| r.properties.owned(Value))
                    .transpose()?
                    .flatten()
                    .is_some();
                exact_schema::ControlKind::from_parts(
                    ty,
                    s.control(plan),
                    role.as_deref(),
                    has_value,
                )
            } else {
                Some(UNNAMED_CONTROL)
            };
            exact_scene::kind_of_schema(ty, control)
                .or_else(|| matches!(ty, NodeType::Image | NodeType::Head).then_some(Kind::Box))
                .ok_or(missing)?
        };
        Ok((kind, s))
    }
    /// A site's literal control type, read from the plan these sites were made from.
    pub(super) fn control(&self, site: Site) -> Option<&str> {
        site.control(&self.plan)
    }
    /// Whether a row's site has a press handler, which an alert's close button reads.
    #[cfg(exact_native)]
    pub(super) fn pressed(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        host: &HostRow,
    ) -> bool {
        self.site(core, host.row.id)
            .is_some_and(|(_, site)| site.press)
    }
    pub(super) fn site(&self, core: &exact_core::CoreSession, id: SlotId) -> Option<(Kind, Site)> {
        self.authored.get(id.slot as usize).copied().or_else(|| {
            let declared = exact_plan::NodesId(core.declaration(id)?);
            if const { SELECT & exact_core_plan::WINDOWS != 0 }
                && declared.0 == exact_core_plan::lists::VIEW
            {
                return Some((
                    Kind::Box,
                    Site {
                        declaration: declared.0,
                        node_type: NodeType::View as u8,
                        ..Site::default()
                    },
                ));
            }
            Self::kind(
                &self.plan,
                Site::with_styles(&self.plan, declared, None, self.clips),
                None,
            )
            .ok()
        })
    }

    /// The whole projection; with `KEYED`, the index of keyed rows a structural revision
    /// reads is kept beside it.
    pub(super) fn project<const KEYED: bool>(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        entries: &routing::Entries,
        numbers: &mut NodeNumbers,
    ) -> Result<Projection, String> {
        let reader = core.reader();
        let mut tables = Tables {
            roots: numbers
                .numbers(&reader, self.roots.iter().copied())
                .map_err(fault)?,
            ..Tables::default()
        };
        let mut rows = exact_core::scene_names::PublishedRows::default();
        let mut keyed = Keyed::default();
        let mut stacking = (const { SELECT & exact_core_plan::PAINT_ORDER != 0 } && self.stacking)
            .then(crate::stacking::Stacking::default);
        let mut stacking_inputs = crate::stacking::Retained::new(&self.stacking_written);
        tables.sides.entries.clone_from(&entries.rows);
        #[cfg(exact_native)]
        let mut navigation = self.navigation.then(crate::native::Navigation::default);
        #[cfg(exact_native)]
        let mut dialogs = crate::native::Dialogs::default();
        #[cfg(exact_native)]
        let native_links = self.native.copied();
        #[cfg(exact_native)]
        let mut snap_nodes: Vec<(SlotId, u32, u8, [f32; 4], Option<SlotId>)> = Vec::new();
        for record in numbers.walk(&reader, &self.roots, !entries.rows.is_empty()) {
            let host = record.map_err(fault)?;
            let row_key = host.key.or_else(|| {
                is_split_placeholder(&host.row).then_some(exact_route::PLACEHOLDER_VISIT_BIT)
            });
            if KEYED {
                keyed.walked_with_key(&host, row_key);
            }
            rows.insert(&host.row, tables.items.len(), core.host_frame(&host.row));
            if let Some((outlet, key)) = host.outlet.zip(row_key) {
                if key == exact_route::PLACEHOLDER_VISIT_BIT {
                    for (&visit, (entry, _)) in tables.sides.entries.iter_mut() {
                        if visit & exact_route::PLACEHOLDER_VISIT_BIT != 0 && entry.node == 0 {
                            entry.node = host.node;
                            entry.outlet = outlet;
                        }
                    }
                } else if let Some((entry, _)) = tables.sides.entries.get_mut(&key) {
                    if entry.node == 0 {
                        entry.node = host.node;
                        entry.outlet = outlet;
                    }
                }
            }
            #[cfg(exact_native)]
            if let Some(tree) = &mut navigation {
                let (_, site) = self.site(core, host.row.id).ok_or("missing mounted site")?;
                tree.node(&host, site, site.control(&self.plan).unwrap_or("text"))?;
            }
            #[cfg(exact_native)]
            if SELECT & exact_core_plan::PROPERTY_WORDS != 0 && self.dialogs {
                dialogs.visit(&host, self.pressed(core, &host), native_links)?;
            }
            if SELECT & exact_core_plan::PAINT_ORDER != 0 {
                if let Some(stacking) = &mut stacking {
                    let (kind, site) =
                        self.site(core, host.row.id).ok_or("missing mounted site")?;
                    let inputs = Self::stacking_inputs(core, &host.row, kind, site);
                    if crate::stacking::can_change(&self.plan, site) {
                        stacking_inputs.insert(host.row.id, inputs);
                    }
                    stacking.visit(host.node, inputs);
                }
            }
            #[cfg(exact_native)]
            if self.snap && native_links.and_then(|t| t.snap).is_some() {
                let snap = core.reader_extended(host.row.id).map_or(0, |e| e.snap);
                if snap != 0 {
                    snap_nodes.push((
                        host.row.id,
                        host.node,
                        snap,
                        core.host_frame(&host.row),
                        host.row.layout.and_then(|l| l.parent),
                    ));
                }
            }
            tables.items.push(self.row(core, host, &mut tables.sides)?);
            core.table_work().count(|c| c.sites_projected += 1);
        }
        if self.back_guards && !tables.sides.entries.is_empty() {
            apply_back_guards(&reader, |n| numbers.id(n), &mut tables.sides.entries);
        }
        #[cfg(exact_native)]
        if let Some(emit) = native_links.and_then(|t| t.snap) {
            for (_slot, node, snap, frame, parent) in snap_nodes {
                let port = (snap >> 4 != 0)
                    .then(|| {
                        let (mut dx, mut dy) = (frame[0], frame[1]);
                        let mut at = parent;
                        while let Some(parent_id) = at {
                            let Some(parent_row) = reader.get(parent_id) else {
                                break;
                            };
                            let parent_frame = core.host_frame(&parent_row);
                            let scrolls = self
                                .site(core, parent_id)
                                .is_some_and(|(k, _)| k.flags() & exact_scene::flag::SCROLLS != 0);
                            if scrolls {
                                let owner = numbers.held(parent_id)?;
                                let owner_type =
                                    core.reader_extended(parent_id).map_or(0, |e| e.snap & 0x0f);
                                return Some((
                                    owner,
                                    owner_type,
                                    [dx, dy],
                                    [parent_frame[2], parent_frame[3]],
                                ));
                            }
                            dx += parent_frame[0];
                            dy += parent_frame[1];
                            at = parent_row.layout.and_then(|l| l.parent);
                        }
                        None
                    })
                    .flatten();
                emit(node, snap, frame, port, &mut tables.sides);
            }
        }
        #[cfg(exact_native)]
        if let Some(tree) = &navigation {
            tree.publish(&reader, numbers, &mut tables.sides, &entries.pushed)?;
            #[cfg(exact_canvas_images)]
            let emit_covered = !self.portable_symbols;
            #[cfg(not(exact_canvas_images))]
            let emit_covered = true;
            crate::tab_bar::publish_tab_bars(
                &self.plan,
                &reader,
                numbers,
                &mut tables,
                emit_covered,
            );
        }
        #[cfg(exact_native)]
        if SELECT & exact_core_plan::PROPERTY_WORDS != 0 && self.dialogs {
            dialogs.publish(&mut tables, native_links)?;
        }
        #[cfg(exact_native)]
        if self.reorder {
            crate::reorder::publish_reorder(
                core,
                &reader,
                numbers,
                |slot| self.site(core, slot),
                &mut tables.sides,
            );
        }
        if SELECT & exact_core_plan::PAINT_ORDER != 0 {
            if let Some(stacking) = stacking {
                stacking.publish(&mut tables, core);
            }
        }
        if tables.items.len() != reader.len() as usize {
            return Err("publish every core node in a rooted scene tree".into());
        }
        Ok(Projection {
            tables,
            rows,
            keyed,
            stacking_inputs: (!stacking_inputs.is_empty())
                .then(|| alloc::rc::Rc::new(stacking_inputs)),
            #[cfg(exact_native)]
            nav: navigation,
            #[cfg(exact_native)]
            dialogs,
        })
    }

    pub(super) fn keeps_stacking(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        last: &Projection,
        updates: &[TextNode],
    ) -> bool {
        #[cfg(test)]
        if self.copy_stacking {
            drop(last.stacking_inputs.as_deref().cloned());
        }
        !(const { SELECT & exact_core_plan::PAINT_ORDER != 0 } && self.stacking)
            || last.stacking_inputs.as_ref().is_none_or(|inputs| {
                updates.iter().all(|row| {
                    inputs.get(&row.id).is_none_or(|held| {
                        self.site(core, row.id).is_some_and(|(kind, site)| {
                            Self::stacking_inputs(core, row, kind, site) == *held
                        })
                    })
                })
            })
    }

    /// Whether a structural delta changes no node's paint-order contribution: none of the
    /// removed nodes carried an effective stacking input or paint-order row, every updated
    /// node keeps its stacking inputs, and every created node has neutral stacking inputs.
    /// Returns any created dynamic stacking-capable sites to record in `stacking_inputs`.
    pub(super) fn structure_keeps_stacking(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        last: &Projection,
        change: &exact_core::scene_delta::PendingChange,
        numbers: &NodeNumbers,
    ) -> Option<Vec<(SlotId, crate::stacking::Inputs)>> {
        if !(const { SELECT & exact_core_plan::PAINT_ORDER != 0 } && self.stacking) {
            return Some(Vec::new());
        }
        if !self.keeps_stacking(core, last, &change.updated) {
            return None;
        }
        for &id in &change.removed {
            if last
                .stacking_inputs
                .as_ref()
                .and_then(|inputs| inputs.get(&id))
                .is_some_and(|inputs| inputs.has_effect())
            {
                return None;
            }
            if numbers
                .held(id)
                .is_some_and(|n| last.tables.sides.stacking.contains_key(&u64::from(n)))
            {
                return None;
            }
        }
        let reader = core.reader();
        let mut fresh = Vec::new();
        for &id in &change.created {
            let row = reader.get(id)?;
            let (kind, site) = self.site(core, id)?;
            let inputs = Self::stacking_inputs(core, &row, kind, site);
            if inputs.has_effect() {
                return None;
            }
            if crate::stacking::can_change(&self.plan, site) {
                fresh.push((id, inputs));
            }
        }
        Some(fresh)
    }

    pub(super) fn update_stacking_inputs(
        &self,
        projection: &mut Projection,
        removed: &[SlotId],
        created: Vec<(SlotId, crate::stacking::Inputs)>,
    ) {
        if removed.is_empty() && created.is_empty() {
            return;
        }
        if let Some(rc) = &mut projection.stacking_inputs {
            let map = alloc::rc::Rc::make_mut(rc);
            for id in removed {
                map.remove(id);
            }
            for (id, inputs) in created {
                map.insert(id, inputs);
            }
            if map.is_empty() {
                projection.stacking_inputs = None;
            }
        } else if !created.is_empty() {
            let mut map = crate::stacking::Retained::new(&self.stacking_written);
            for (id, inputs) in created {
                map.insert(id, inputs);
            }
            projection.stacking_inputs = Some(alloc::rc::Rc::new(map));
        }
    }

    fn stacking_inputs(
        core: &exact_core_plan::paint::Reader<'_>,
        row: &TextNode,
        kind: Kind,
        site: Site,
    ) -> crate::stacking::Inputs {
        let button = SELECT & exact_core_plan::CARRIED != 0
            && kind == Kind::Button
            && site.node_type == NodeType::Control as u8
            && crate::carried::button_policy(&row.properties);
        crate::stacking::Inputs::read(core, row, site, button)
    }

    fn keep_paint_order(&self, node: u32, held: &exact_scene::Sides, new: &mut exact_scene::Sides) {
        if const { SELECT & exact_core_plan::PAINT_ORDER != 0 } && self.stacking {
            let key = u64::from(node);
            match held.stacking.get(&key) {
                Some(row) => {
                    new.stacking.insert(key, row.clone());
                }
                None => {
                    new.stacking.remove(&key);
                }
            }
        }
    }

    /// The last projection with only the rows the pending delta updates in place rebuilt.
    #[cfg(any(exact_native, test))]
    pub(super) fn update(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        numbers: &mut NodeNumbers,
        last: &Projection,
        updates: Vec<exact_core::scene_delta::TextNode>,
        frame: impl Fn(&exact_core::scene_delta::TextNode) -> [f32; 4],
        entries: &routing::Entries,
    ) -> Result<Projection, String> {
        let _ = entries;
        let mut next = last.clone();
        core.table_work()
            .count(|c| c.bytes_copied += extent(&last.tables).1);
        let reader = core.reader();
        #[cfg(exact_tier2_text)]
        let updates = {
            let mut updates = updates;
            let mut extras = Vec::new();
            for row in &updates {
                let mut cur = row.layout.and_then(|l| l.parent);
                while let Some(pid) = cur {
                    if self.site(core, pid).is_some_and(|(k, _)| k == Kind::Text) {
                        if !updates.iter().any(|u| u.id == pid)
                            && !extras
                                .iter()
                                .any(|u: &exact_core::scene_delta::TextNode| u.id == pid)
                        {
                            if let Some(prow) = reader.get(pid) {
                                extras.push(prow);
                            }
                        }
                        cur = reader.get(pid).and_then(|r| r.layout?.parent);
                    } else {
                        break;
                    }
                }
            }
            updates.extend(extras);
            updates
        };
        let changes = next.rows.changes(&reader, updates, frame);
        for (at, row) in changes.map_err(fault)? {
            let node = numbers.number(&reader, row.id).map_err(fault)?;
            let children = core::mem::take(&mut next.tables.items[at].children);
            remove_rows(&mut next.tables.sides, node);
            let host = HostRow::update(node, row, children).map_err(fault)?;
            #[cfg(exact_native)]
            if let Some(nav) = &mut next.nav {
                let (_, site) = self.site(core, host.row.id).ok_or("missing mounted site")?;
                let update = crate::native::Navigation::extract(
                    &host,
                    site,
                    site.control(&self.plan).unwrap_or("text"),
                    None,
                )?;
                nav.apply(node, update);
            }
            #[cfg(exact_native)]
            if SELECT & exact_core_plan::PROPERTY_WORDS != 0 && self.dialogs {
                let pressed = self.pressed(core, &host);
                next.dialogs.visit(&host, pressed, self.native.copied())?;
            }
            next.tables.items[at] = self.row(core, host, &mut next.tables.sides)?;
            self.keep_paint_order(node, &last.tables.sides, &mut next.tables.sides);
            core.table_work().count(|c| c.sites_projected += 1);
        }
        #[cfg(exact_native)]
        if let Some(nav) = &next.nav {
            nav.publish(&reader, numbers, &mut next.tables.sides, &entries.pushed)?;
            #[cfg(exact_canvas_images)]
            let emit_covered = !self.portable_symbols;
            #[cfg(not(exact_canvas_images))]
            let emit_covered = true;
            crate::tab_bar::publish_tab_bars(
                &self.plan,
                &reader,
                numbers,
                &mut next.tables,
                emit_covered,
            );
        }
        #[cfg(exact_native)]
        if SELECT & exact_core_plan::PROPERTY_WORDS != 0 && self.dialogs {
            next.dialogs
                .publish(&mut next.tables, self.native.copied())?;
        }
        Ok(next)
    }

    /// The rows the pending delta updates, rebuilt beside the last projection without
    /// changing it: each node's record and side rows that differ, ordered as the comparison
    /// of whole projections orders them. `None` for a row that decides or decided a visit's
    /// node or outlet: an entry's node or outlet, and where the product can edit nodes or
    /// change its route (`navigation`), a row with or held as having a key or back action.
    /// A product that can do neither has no visit a row can decide.
    pub(super) fn update_in_place(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        numbers: &mut NodeNumbers,
        last: &Projection,
        updates: Vec<exact_core::scene_delta::TextNode>,
        frame: impl Fn(&exact_core::scene_delta::TextNode) -> [f32; 4],
        navigation: bool,
    ) -> Result<Option<Staged>, String> {
        if !self.keeps_stacking(core, last, &updates) {
            return Ok(None);
        }
        let reader = core.reader();
        let (changes, origins) = last
            .rows
            .staged(&reader, updates, frame, |_| false)
            .map_err(fault)?;
        let mut staged = Staged {
            origins,
            records: Vec::new(),
            items: Vec::new(),
            rows: exact_scene::Sides::default(),
            removals: Vec::new(),
        };
        let mut fresh = exact_scene::Sides::default();
        for (at, row) in changes {
            let node = numbers.number(&reader, row.id).map_err(fault)?;
            // A keyed row, a back action or an entry's node is the structural builder's.
            let entries = &last.tables.sides.entries;
            if navigation && (navigates(&row) || last.keyed.holds(node))
                || entries
                    .values()
                    .any(|(e, _)| e.node == node || e.outlet == node)
            {
                return Ok(None);
            }
            let held = &last.tables.items[at];
            // The record reads only whether the node has children; its children stay.
            let stand_in = held.children.first().map_or(Vec::new(), |&c| vec![c]);
            let host = HostRow::update(node, row, stand_in).map_err(fault)?;
            let record = self.row(core, host, &mut fresh)?.node;
            self.keep_paint_order(node, &last.tables.sides, &mut fresh);
            core.table_work().count(|c| {
                c.sites_projected += 1;
                c.entries_compared += 1;
            });
            if record != held.node {
                // A changed record is published with its children, as the wire carries it.
                let children = held.children.clone();
                core.table_work()
                    .count(|c| c.bytes_copied += 4 * children.len() as u64);
                staged.items.push((
                    at,
                    Item {
                        node: record,
                        children,
                    },
                ));
            }
            let compared = crate::carried::diff_node_sides(
                u64::from(node),
                &last.tables.sides,
                &fresh,
                &mut staged.rows,
                &mut staged.removals,
            );
            remove_rows(&mut fresh, node);
            core.table_work().count(|c| c.entries_compared += compared);
            if record != held.node {
                staged.records.push((at, record));
            }
            #[cfg(test)]
            if self.refuse_after_row {
                return Err("seeded: refused after the first rebuilt row".into());
            }
        }
        // The comparison's order: items in preorder, removals by table, then key.
        staged.items.sort_by_key(|(at, _)| *at);
        let mut order = Order(Vec::new());
        exact_scene::each_side(&mut order);
        let rank = |table: u32| order.0.iter().position(|&t| t == table);
        staged.removals.sort_by_key(|r| (rank(r.table), r.key));
        Ok(Some(staged))
    }

    /// One node's item and side rows.
    fn row(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        host: HostRow,
        sides: &mut exact_scene::Sides,
    ) -> Result<Item, String> {
        let (kind, site) = self.site(core, host.row.id).ok_or("missing mounted site")?;
        let kind = if site.node_type == NodeType::Control as u8 {
            Self::kind(&self.plan, site, Some(&host.row))
                .map_err(fault)?
                .0
        } else {
            kind
        };
        let (row, node) = (&host.row, host.node);
        #[cfg(all(exact_native, exact_scene_admission))]
        if kind == Kind::Head {
            if !host.children.is_empty() {
                return Err("a Head holds no children; move them out of the Head".into());
            }
            if let Some(title) = self.native.and_then(|rows| rows.title) {
                title(&row.properties, node, sides)?;
            }
            return Ok(Item {
                node: Node::new(node, host.generation, kind as u32, 0, 0., 0., 0., 0.),
                children: Vec::new(),
            });
        }
        if SELECT & exact_core_plan::PROPERTY_WORDS != 0 && row.properties.role().is_none() {
            if let Some(tokens) = row
                .properties
                .owned(StringProperty::RoleTokens)
                .map_err(fault)?
            {
                let img_without_images = !cfg!(any(exact_canvas_images, exact_vectors))
                    && tokens
                        .split_ascii_whitespace()
                        .any(|t| t.eq_ignore_ascii_case("img") || t.eq_ignore_ascii_case("image"));
                if !img_without_images {
                    return Err(format!(
                        "role `{tokens}` is not in scene/tables/scene.json; add it there"
                    ));
                }
            }
        }
        let frame = core.host_frame(row);
        let [x, y, width, height] = frame;
        let extended = core.reader_extended(row.id);
        let paint = if SELECT & exact_core_plan::MOUNTED_STYLE != 0 {
            core.paint(site.declaration, row, [width, height])
        } else {
            None
        };
        #[cfg(exact_native)]
        {
            let mut site = site;
            site.placeholder_colour = paint.as_ref().and_then(|p| p.placeholder);
            let linked = self.native.copied();
            let dynamic_type = row.properties.carried().and_then(|set| {
                match set.get(exact_core_plan::vocab::PropId::Type as u16) {
                    Some(exact_core::scene_delta::columns::Value::Str(text)) => {
                        text.try_string().ok()
                    }
                    _ => None,
                }
            });
            let control = dynamic_type.as_deref().or_else(|| site.control(&self.plan));
            crate::native::field(sides, node, kind, site, control, row, linked)?;
            if let Some(tables) = linked {
                if let Some(viewport) = tables.viewport {
                    viewport(&row.properties, node, sides)?;
                }
                if let Some(effect) = tables.effect {
                    let disabled = SELECT & exact_core_plan::CARRIED != 0
                        && row.properties.flag(PropId::DisabledStyled as u16) == Some(true);
                    effect(
                        node,
                        paint.as_ref().and_then(|p| p.opacity),
                        extended.and_then(|e| e.interactive),
                        disabled,
                        sides,
                    );
                }
            }
        }
        let computed_style = (SELECT & exact_core_plan::STYLED != 0)
            .then(|| core.computed_style(row.id))
            .flatten();
        #[cfg(feature = "development")]
        if !self.unsupported_colours.is_empty() {
            if let Some((_, prop, raw)) = self
                .unsupported_colours
                .iter()
                .find(|(decl, _, _)| *decl == site.declaration)
            {
                return Err(format!(
                    "node {node} has an unsupported colour for {prop} ({raw:?}); add its colour record to the scene"
                ));
            }
        }
        if let Some(style) = computed_style.as_ref() {
            let symbol = cfg!(exact_canvas_images)
                && row
                    .properties
                    .string(StringProperty::ImageSource)
                    .is_some_and(|s| s.starts_with("symbol:"));
            let project = if SELECT & exact_core_plan::BORDERS != 0 {
                crate::border::paint::<true>
            } else {
                crate::border::paint::<false>
            };
            if let Some(paint) = project(
                sides,
                node,
                extended.map_or_else(Default::default, |e| e.border),
                style,
                paint.as_ref(),
                matches!(kind, Kind::Text | Kind::Field),
                symbol,
            )? {
                side(sides, paint);
            }
        }
        #[cfg(exact_native)]
        if SELECT & exact_core_plan::CARRIED != 0 {
            crate::native::record_gesture(
                sides,
                node,
                row,
                computed_style.as_deref(),
                paint.as_ref(),
            );
        }
        #[cfg(all(exact_native, exact_scene_admission))]
        crate::native::record_colour_scope(sides, node, paint.as_ref());
        #[cfg(exact_canvas_images)]
        let tinted = kind == Kind::Image && paint.as_ref().is_some_and(|p| p.tint.is_some());
        #[cfg(not(exact_canvas_images))]
        let tinted = false;
        #[cfg(exact_native)]
        if let Some(shadow) = crate::carried::box_shadow_row(node, paint.as_ref()) {
            side(sides, shadow);
        }
        #[cfg(exact_native)]
        if !sides.gestures.contains_key(&u64::from(node)) {
            if let Some(tr) = crate::carried::transform_row(node, paint.as_ref()) {
                side(sides, tr);
            }
        }
        #[cfg(exact_native)]
        let has_material = SELECT & exact_core_plan::CARRIED != 0
            && if let Some(mat) = crate::carried::material_row(
                node,
                kind,
                &row.properties,
                computed_style.as_deref(),
                paint.as_ref().and_then(|p| p.glass_tint),
            ) {
                let isolates = mat.material != 0;
                side(sides, mat);
                isolates
            } else {
                false
            };
        #[cfg(not(exact_native))]
        let has_material = SELECT & exact_core_plan::CARRIED != 0
            && row.properties.carried().is_some_and(|c| {
                matches!(
                    c.get(exact_schema::PropId::BackgroundMaterial as u16),
                    Some(exact_core::scene_delta::columns::Value::Str(s))
                        if s.with_str(|w| exact_schema::MATERIALS.contains(&w))
                )
            });
        let button = SELECT & exact_core_plan::CARRIED != 0
            && kind == Kind::Button
            && site.node_type == NodeType::Control as u8
            && crate::carried::button_policy(&row.properties);
        if let Some((positioned, policy)) = row.paint_position_for(
            tinted || button || has_material || kind == Kind::Canvas,
            SELECT & exact_core_plan::PROPERTY_WORDS != 0,
        ) {
            let rank = i64::from(positioned || policy);
            side(
                sides,
                exact_scene::PaintOrder::new(node, rank, 0, policy.into()),
            );
        }
        // A text whose paragraph resolves to right-to-left under a direction its author
        // wrote is flagged, as the current engine's walk flags it; a direction the compiler
        // implied authors nothing.
        let rtl = matches!(kind, Kind::Text | Kind::Field)
            && row.layout.is_some_and(|l| {
                l.text.directed() && l.direction == exact_core_plan::Direction::Rtl
            });
        let multiline = kind == Kind::Field
            && row
                .properties
                .string(StringProperty::SemanticTag)
                .is_some_and(|tag| tag == "textarea");
        let flags = kind.flags()
            | if rtl { exact_scene::flag::LAYOUTRTL } else { 0 }
            | if multiline {
                exact_scene::flag::FIELDMULTILINE
            } else {
                0
            };
        #[cfg(exact_native)]
        let flags = crate::submit::native_flags(self, site, &row.properties, flags);
        #[cfg(exact_native)]
        let (flags, link_role) = match row
            .properties
            .owned(StringProperty::Href)
            .map_err(fault)?
            .filter(|s| !s.is_empty())
        {
            Some(href) => {
                let external = !href.starts_with('/') || href.starts_with("//");
                if external
                    && !href.split_once(':').is_some_and(|(scheme, _)| {
                        !scheme.is_empty()
                            && scheme.chars().enumerate().all(|(i, c)| {
                                c.is_ascii_alphabetic()
                                    || (i > 0 && (c.is_ascii_digit() || "+-.".contains(c)))
                            })
                    })
                {
                    return Err(format!(
                        "href `{href}` needs an absolute app path or URL; write a path starting / or include the URL scheme"
                    ));
                }
                insert(
                    sides,
                    exact_scene::Href::new(node, u32::from(external)),
                    href,
                );
                (
                    flags | exact_scene::flag::PRESSABLE | exact_scene::flag::FOCUSABLE,
                    Some(exact_scene::Role::Link as u32),
                )
            }
            None => (flags, None),
        };
        // A carried `focusable` or `disabled` is the node's flag, as the current engine's
        // walk reads the property, and a carried accessibility state is a bit of its
        // authored row; a product without carried columns reads none of them.
        let (flags, mut state) = match (SELECT & exact_core_plan::CARRIED != 0, self.columns) {
            (true, Some(columns)) => {
                let bits = [exact_scene::flag::FOCUSABLE, exact_scene::flag::DISABLED];
                let mut flags = (columns.flags)(&row.properties, flags, bits);
                if row.properties.flag(PropId::Inert as u16) == Some(true) {
                    flags |= exact_scene::flag::AUTHOREDINERT;
                }
                (flags, (columns.state)(&row.properties))
            }
            _ => (flags, (0, 0)),
        };
        if kind == Kind::Progress && SELECT & exact_core_plan::PROPERTY_WORDS != 0 {
            state.0 &= !exact_scene::state::VALUED;
            state.1 = 0;
            if let Some(value) = row.properties.owned(StringProperty::Value).map_err(fault)? {
                let value = value.trim().parse::<f32>().ok().filter(|v| v.is_finite());
                let max = row
                    .properties
                    .carried()
                    .and_then(
                        |set| match set.get(exact_core_plan::vocab::PropId::Max as u16) {
                            Some(exact_core::scene_delta::columns::Value::Str(text)) => {
                                text.try_string().ok().and_then(|t| {
                                    t.trim().parse::<f32>().ok().filter(|v| v.is_finite())
                                })
                            }
                            _ => None,
                        },
                    )
                    .filter(|m| *m > 0.)
                    .unwrap_or(1.);
                let fraction = value.unwrap_or(0.).clamp(0., max) / max;
                state.0 |= exact_scene::state::VALUED;
                state.1 = (f64::from(fraction * 1e6) + 0.5) as u32;
            }
        }
        if flags & exact_scene::flag::SCROLLS != 0 && site.clips && !host.children.is_empty() {
            let layout = row.layout.ok_or("missing scrollport layout")?;
            let p = layout.scroll_port(extended);
            side(sides, ClipRect::new(node, p.left, p.top, p.width, p.height));
        }
        let item = Node::new(
            node,
            if const { SELECT & exact_core_plan::WINDOWS != 0 } {
                core.list_generation(row.id).unwrap_or(host.generation)
            } else {
                host.generation
            },
            kind as u32,
            flags,
            x,
            y,
            width,
            height,
        );
        let mut fields = row
            .display_fields(
                kind == Kind::Text,
                matches!(kind, Kind::Field | Kind::Select),
            )
            .map_err(fault)?;
        if kind == Kind::Text
            && fields.label.is_none()
            && row
                .properties
                .string(StringProperty::SemanticTag)
                .is_some_and(|tag| tag == "option")
        {
            fields.label = row.properties.owned(StringProperty::Value).map_err(fault)?;
        }
        #[cfg(exact_canvas_images)]
        if kind == Kind::Image {
            let resolve: fn(&str) -> &str = if self.portable_symbols {
                |s| s
            } else {
                exact_schema::apple_symbol_name
            };
            if let Some(image) = row.image(resolve).map_err(fault)? {
                insert(
                    sides,
                    exact_scene::ImageSource::new(node, image.kind),
                    image.source,
                );
                let fit = paint.as_ref().map_or(0, |p| p.object_fit);
                let tint = if image.kind == 2 {
                    image.tint
                } else {
                    paint
                        .as_ref()
                        .and_then(|p| p.tint)
                        .map(|t| crate::border::raster_tint(sides, node, row, t))
                        .transpose()?
                };
                if fit != 0 || tint.is_some() {
                    let said = tint.is_some();
                    let tint = tint.unwrap_or_default();
                    side(
                        sides,
                        exact_scene::ImageStyle::new(node, fit, said.into(), tint[0], tint[1]),
                    );
                }
            }
        }
        #[cfg(exact_native)]
        if kind == Kind::Video {
            if let Some(video) = crate::carried::video_props(&row.properties) {
                let fit = paint.as_ref().map_or(0, |p| p.object_fit);
                insert(
                    sides,
                    exact_scene::VideoMedia::new(node, video.flags, fit),
                    video.src,
                );
            }
        }
        #[cfg(exact_vectors)]
        if matches!(kind, Kind::Svg | Kind::SvgPart) {
            crate::border::project_vector_paint(
                sides,
                node,
                kind,
                site,
                row,
                paint.as_ref(),
                core,
                |id| self.site(core, id).map(|(_, s)| s),
            )?;
        }
        #[cfg(exact_native)]
        let fields = {
            let mut fields = fields;
            fields.role = fields.role.or(link_role);
            fields
        };
        let role = fields.authored_role(
            kind.role() as u32,
            kind.decorative_when_unnamed(),
            exact_scene::Role::None as u32,
        );
        // A node with a state and no authored role has its kind's role in the row.
        if role.is_some() || state.0 != 0 {
            let role = role.unwrap_or(kind.role() as u32);
            side(
                sides,
                exact_scene::Authored::new(node, role, state.0, state.1),
            );
        }
        if let Some(label) = fields.label {
            insert(sides, exact_scene::Label::new(node), label);
        }
        #[cfg(exact_native)]
        if let Some(carried) = row.properties.carried() {
            let menu_placement = match carried.get(exact_schema::PropId::MenuPlacement as u16) {
                Some(exact_core::scene_delta::columns::Value::Str(s)) => s.try_string().ok(),
                _ => None,
            }
            .unwrap_or_default();
            let key_shortcuts =
                match carried.get(exact_schema::PropId::AccessibilityKeyShortcuts as u16) {
                    Some(exact_core::scene_delta::columns::Value::Str(s)) => s.try_string().ok(),
                    _ => None,
                }
                .unwrap_or_default();
            if !menu_placement.is_empty() || !key_shortcuts.is_empty() {
                let title = sides
                    .labels
                    .get(&u64::from(node))
                    .map(|(_, s)| s.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| fields.text.as_deref().filter(|s| !s.is_empty()))
                    .unwrap_or("");
                let disabled = (item.flags & exact_scene::flag::DISABLED) != 0;
                let checked = (state.0 & (1 << 1)) != 0;
                let flags = u32::from(disabled) | (u32::from(checked) << 1);
                let spec = format!(
                    "{}:{}{}:{}{}:{}",
                    menu_placement.len(),
                    menu_placement,
                    key_shortcuts.len(),
                    key_shortcuts,
                    title.len(),
                    title
                );
                insert(sides, exact_scene::MenuCommand::new(node, flags), spec);
            }
        }
        if let Some((level, size, weight)) = fields.heading {
            side(sides, exact_scene::Heading::new(node, level, size, weight));
        }
        let is_markdown = kind == Kind::Text
            && row
                .properties
                .carried()
                .and_then(|set| match set.get(exact_schema::PropId::Markup as u16)? {
                    exact_core::scene_delta::columns::Value::Str(s) => s.try_string().ok(),
                    _ => None,
                })
                .is_some_and(|m| m.eq_ignore_ascii_case("markdown"));
        if let Some(text) = fields.text {
            let transform = (kind == Kind::Text)
                .then(|| computed_style.as_deref().map_or(0, |s| s.text_transform()))
                .unwrap_or(0);
            let text = if transform != 0 {
                exact_core::style_ir::apply_text_transform(&text, transform).into_owned()
            } else {
                text
            };
            #[cfg(not(exact_core_no_std))]
            let text = if is_markdown {
                exact_markdown::pieces(&text)
                    .into_iter()
                    .map(|p| p.text)
                    .collect::<String>()
            } else {
                text
            };
            insert(sides, Text::new(node), text);
        }
        #[cfg(exact_tier2_text)]
        if kind == Kind::Text {
            if let Some(wire) = core.glyph_lines(row.id) {
                insert(sides, exact_scene::GlyphLines::new(node, 0), wire);
            }
        }
        if let Some(text) = fields.typography {
            if let Some(font) = text.font {
                side(sides, Font::new(node, font));
            }
            if let Some(color) = text.color {
                side(sides, TextColour::new(node, color[0], color[1]));
            }
            if text.weight != 0 || text.alignment != 0 || is_markdown || cfg!(exact_typography) {
                let style = TextStyle {
                    node,
                    alignment: text.alignment,
                    weight: text.weight,
                    own_weight: text.own_weight,
                    ..Default::default()
                };
                #[cfg(exact_typography)]
                let style = {
                    let typography = extended.map_or_else(Default::default, |row| row.typography);
                    let whitespace = exact_schema::WhiteSpace::from_wire(typography.whitespace)
                        .ok_or("publish a valid white-space operand")?;
                    let whitespace =
                        if is_markdown && whitespace == exact_schema::WhiteSpace::Normal {
                            exact_schema::WhiteSpace::PreWrap
                        } else {
                            whitespace
                        };
                    TextStyle {
                        direction: text.direction,
                        clamp: typography.clamp,
                        overflow: typography.overflow.into(),
                        spacing: f32::from_bits(typography.spacing),
                        decoration: extended.map_or(0, |row| row.decoration.into()),
                        slant: text.face.slant.into(),
                        numeric: text.face.numeric.into(),
                        family: text.face.family.into(),
                        whitespace: crate::viewport::field_white_space(
                            site.node_type == NodeType::TextInput as u8,
                            whitespace,
                        ) as u32,
                        baseline: text.baseline,
                        line_height_set: text.has_line_height.into(),
                        line_height: text.line_height,
                        ..style
                    }
                };
                side(sides, style);
            }
        }
        Ok(Item {
            node: item,
            children: host.children,
        })
    }
}

/// The rows the pending delta rebuilds, held beside the last projection until the revision
/// they make is published.
pub(super) struct Staged {
    origins: exact_core::scene_names::StagedOrigins,
    /// Changed node records (`(at, record)`).
    records: Vec<(usize, Node)>,
    /// The records that changed, in preorder, with their children.
    pub items: Vec<(usize, Item)>,
    pub rows: exact_scene::Sides,
    pub removals: Vec<exact_scene::Removal>,
}
impl Staged {
    /// Seed: leave out the last changed side row, from the revision and the projection.
    #[cfg(test)]
    pub(super) fn drop_last_row(&mut self) {
        struct Last<'a>(&'a mut exact_scene::Sides, bool);
        impl exact_scene::Visit for Last<'_> {
            fn side<R: exact_scene::Side>(&mut self) {
                if !self.1 {
                    self.1 = R::of_mut(self.0).pop_last().is_some();
                }
            }
        }
        exact_scene::each_side(&mut Last(&mut self.rows, false));
    }
    /// Install only the changed records, upserts, and removals into `last`.
    pub(super) fn install(
        self,
        last: &mut Projection,
        rows: exact_scene::Sides,
        removals: &[exact_scene::Removal],
    ) {
        last.rows.install(self.origins);
        for (at, record) in self.records {
            last.tables.items[at].node = record;
        }
        for r in removals {
            crate::carried::remove_table_key(&mut last.tables.sides, r.table, r.key);
        }
        crate::carried::merge_sides(&mut last.tables.sides, rows);
    }
    #[cfg(exact_native)]
    pub(super) fn install_both(
        self,
        last: &mut Projection,
        producer_tables: &mut exact_scene::Tables,
        rows: &exact_scene::Sides,
        removals: &[exact_scene::Removal],
    ) {
        last.rows.install(self.origins);
        for (at, record) in self.records {
            last.tables.items[at].node = record;
            if at < producer_tables.items.len() {
                producer_tables.items[at].node = record;
            }
        }
        for r in removals {
            crate::carried::remove_table_key(&mut last.tables.sides, r.table, r.key);
            crate::carried::remove_table_key(&mut producer_tables.sides, r.table, r.key);
        }
        crate::carried::merge_sides_both(&mut last.tables.sides, &mut producer_tables.sides, rows);
    }
}
/// The side tables in the order every revision builder visits them.
struct Order(Vec<u32>);
impl exact_scene::Visit for Order {
    fn side<R: exact_scene::Side>(&mut self) {
        self.0.push(R::TABLE as u32);
    }
}

/// The last projection: its tables, each host node's place among their items, and the
/// rows that decide its navigation entries.
#[derive(Clone)]
pub(super) struct Projection {
    pub(super) rows: exact_core::scene_names::PublishedRows,
    pub tables: Tables,
    pub keyed: Keyed,
    pub(super) stacking_inputs: Option<alloc::rc::Rc<crate::stacking::Retained>>,
    #[cfg(exact_native)]
    pub nav: Option<crate::native::Navigation>,
    #[cfg(exact_native)]
    pub dialogs: crate::native::Dialogs,
}

/// The rows a navigation entry is read from: each node with a back action, and each node
/// with a navigation key below one, with its key and outlet, by node and by key. A visit's
/// entry names the first such node in preorder whose key is the visit's, and its outlet.
#[derive(Clone, Default)]
pub(super) struct Keyed {
    pub backs: alloc::collections::BTreeSet<u32>,
    pub nodes: alloc::collections::BTreeMap<u32, (u64, u32)>,
    pub by_key: alloc::collections::BTreeMap<u64, alloc::collections::BTreeSet<u32>>,
}
impl Keyed {
    /// Whether the node is held as keyed below an outlet or as having a back action.
    pub fn holds(&self, node: u32) -> bool {
        self.nodes.contains_key(&node) || self.backs.contains(&node)
    }
    fn walked_with_key(&mut self, host: &HostRow, key: Option<u64>) {
        if host
            .row
            .properties
            .string(StringProperty::NavigationBack)
            .is_some()
        {
            self.backs.insert(host.node);
        }
        if let (Some(key), Some(outlet)) = (key, host.outlet) {
            self.put(host.node, Some((key, outlet)));
        }
    }
    /// Make `node` a keyed node below an outlet, or no longer one.
    pub fn put(&mut self, node: u32, keyed: Option<(u64, u32)>) {
        if let Some((key, _)) = self.nodes.remove(&node) {
            let set = self
                .by_key
                .get_mut(&key)
                .expect("a keyed node is listed by key");
            set.remove(&node);
            if set.is_empty() {
                self.by_key.remove(&key);
            }
        }
        if let Some((key, outlet)) = keyed {
            self.nodes.insert(node, (key, outlet));
            self.by_key.entry(key).or_default().insert(node);
        }
    }
}

/// Whether a row carries `navigationSplit="placeholder"` (`LLP 1212.003` D1).
pub(super) fn is_split_placeholder(row: &exact_core::scene_delta::TextNode) -> bool {
    row.properties.carried().is_some_and(|set| {
        matches!(
            set.get(exact_core_plan::vocab::PropId::NavigationSplit as u16),
            Some(exact_core::scene_delta::columns::Value::Str(text)) if *text == "placeholder"
        )
    })
}

/// Whether a row carries a navigation key, a back action, or a split placeholder.
pub(super) fn navigates(row: &exact_core::scene_delta::TextNode) -> bool {
    [
        StringProperty::NavigationKey,
        StringProperty::NavigationBack,
    ]
    .iter()
    .any(|&p| row.properties.string(p).is_some())
        || is_split_placeholder(row)
}

/// A scene's node items and side rows, and the bytes they hold: what comparing or copying
/// it visits. Development builds read it for the table-work counters.
#[cfg(debug_assertions)]
pub(super) fn extent(t: &Tables) -> (u64, u64) {
    struct Rows<'a>(&'a exact_scene::Sides, u64, u64);
    impl exact_scene::Visit for Rows<'_> {
        fn side<R: exact_scene::Side>(&mut self) {
            for (_, text) in R::of(self.0).values() {
                self.1 += 1;
                self.2 += (core::mem::size_of::<(u64, R, String)>() + text.len()) as u64;
            }
        }
    }
    let mut rows = Rows(&t.sides, 0, 0);
    exact_scene::each_side(&mut rows);
    let items = t.items.len() as u64;
    let children: usize = t.items.iter().map(|i| i.children.len()).sum();
    let bytes = items * core::mem::size_of::<Item>() as u64 + 4 * children as u64;
    (items + rows.1, bytes + rows.2)
}
#[cfg(not(debug_assertions))]
pub(super) fn extent(_: &Tables) -> (u64, u64) {
    (0, 0)
}

fn fault(e: exact_core::CoreFault) -> String {
    format!("published scene: {e:?}")
}

/// Whether `entry`'s mounted subtree contains an element matching its outlet's `navigationBack` id.
pub(super) fn entry_back_guarded(
    reader: &exact_core::scene_delta::ReaderProjection,
    slot_of: &impl Fn(u32) -> Option<SlotId>,
    node: u32,
    outlet: u32,
) -> bool {
    if node == 0 || outlet == 0 {
        return false;
    }
    let Some(outlet_slot) = slot_of(outlet) else {
        return false;
    };
    let Some(outlet_row) = reader.get(outlet_slot) else {
        return false;
    };
    let Ok(Some(back_id)) = outlet_row.properties.owned(StringProperty::NavigationBack) else {
        return false;
    };
    if back_id.is_empty() {
        return false;
    }
    let Some(entry_slot) = slot_of(node) else {
        return false;
    };
    let mut stack = alloc::vec![entry_slot];
    while let Some(slot) = stack.pop() {
        let Some(row) = reader.get(slot) else {
            continue;
        };
        if row
            .properties
            .string(StringProperty::Id)
            .is_some_and(|id| id == back_id.as_str())
        {
            return true;
        }
        let order = reader.child_order(slot);
        for i in 0..order.len() {
            if let Some(child) = order.get(i) {
                stack.push(child);
            }
        }
    }
    false
}

/// Update `Entry::back_guarded` on every entry when `back_guards` is enabled.
pub(super) fn apply_back_guards(
    reader: &exact_core::scene_delta::ReaderProjection,
    slot_of: impl Fn(u32) -> Option<SlotId>,
    entries: &mut exact_scene::Rows<exact_scene::Entry>,
) {
    for (&visit, (entry, _)) in entries.iter_mut() {
        if visit & exact_route::PLACEHOLDER_VISIT_BIT != 0 {
            continue;
        }
        let guarded = entry_back_guarded(reader, &slot_of, entry.node, entry.outlet);
        *entry = entry.with_back_guarded(guarded);
    }
}

/// Remove every side row keyed by `node`, in each table the scene declares for this target.
fn remove_rows(sides: &mut exact_scene::Sides, node: u32) {
    struct Remove<'s>(&'s mut exact_scene::Sides, u64);
    impl exact_scene::Visit for Remove<'_> {
        fn side<R: exact_scene::Side>(&mut self) {
            if R::BY_NODE {
                R::of_mut(self.0).remove(&self.1);
            }
        }
    }
    exact_scene::each_side(&mut Remove(sides, u64::from(node)));
}
