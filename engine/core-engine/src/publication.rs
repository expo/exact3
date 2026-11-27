use super::*;
use exact_core::scene_delta::{StringProperty, TextNode};
use exact_core::scene_names::{HostRow, NodeNumbers};
use exact_core::SlotId;
use exact_core_plan::Site;
use exact_kernel::{ControlKind, NodeType, PropId, PropList};
use exact_scene::{ClipRect, Font, Item, Kind, Node, Tables, Text, TextColour, TextStyle};

pub(super) struct Sites<'p> {
    authored: Vec<(Kind, Site<'p>)>,
    pub roots: Vec<SlotId>,
    plan: &'p Plan,
    #[cfg(exact_native)]
    navigation: bool,
}

pub(super) fn side<R: exact_scene::Side>(sides: &mut exact_scene::Sides, row: R) {
    insert(sides, row, String::new())
}
pub(super) fn insert<R: exact_scene::Side>(sides: &mut exact_scene::Sides, row: R, text: String) {
    R::of_mut(sides).insert(row.key(), (row, text));
}

pub(super) fn properties(
    control: Option<&str>,
    row: Option<&TextNode>,
    fields: &[(PropId, StringProperty)],
) -> Result<PropList, exact_core::CoreFault> {
    let mut props = PropList::new();
    if let Some(control) = control {
        props.set(PropId::Type, control.into());
    }
    if let Some(row) = row {
        for &(id, field) in fields {
            if let Some(value) = row.properties.owned(field)? {
                props.set(id, value.into());
            }
        }
    }
    Ok(props)
}

impl<'p> Sites<'p> {
    pub fn new(plan: &'p Plan, _uses: &exact_core_plan::Counts) -> Result<Self, String> {
        let mut authored = Vec::new();
        let mut roots = Vec::new();
        for s in exact_core_plan::sites(plan) {
            if s.root {
                roots.push(SlotId::initial(authored.len() as u32));
            }
            authored.push(Self::kind(s, None).map_err(fault)?);
        }
        #[cfg(exact_native)]
        let chrome = [
            "prop.navigationKey",
            "prop.navigationBar",
            "prop.navigationScroll",
        ];
        Ok(Self {
            authored,
            roots,
            plan,
            #[cfg(exact_native)]
            navigation: chrome.iter().any(|key| _uses.contains_key(*key)),
        })
    }
    fn kind(
        s: Site<'p>,
        row: Option<&TextNode>,
    ) -> Result<(Kind, Site<'p>), exact_core::CoreFault> {
        use exact_core::scene_delta::StringProperty::{RoleTokens, Value};
        let missing = exact_core::CoreFault::InvalidPlan;
        let ty = NodeType::from_wire(s.node_type).ok_or(missing)?;
        let props = properties(
            s.control,
            row.filter(|_| ty == NodeType::Control),
            &[
                (PropId::AccessibilityRole, RoleTokens),
                (PropId::Value, Value),
            ],
        )?;
        Ok((
            exact_scene::kind_of(ty, ControlKind::of(ty, &props)).ok_or(missing)?,
            s,
        ))
    }
    pub(super) fn site(
        &self,
        core: &exact_core::CoreSession,
        id: SlotId,
    ) -> Option<(Kind, Site<'p>)> {
        self.authored.get(id.slot as usize).copied().or_else(|| {
            let declared = exact_plan::NodesId(core.declaration(id)?);
            Self::kind(Site::of(self.plan, declared), None).ok()
        })
    }

    pub(super) fn project(
        &self,
        core: &exact_core::CoreSession,
        entries: &routing::Entries,
        numbers: &mut NodeNumbers,
    ) -> Result<Projection, String> {
        let reader = core.reader();
        let mut tables = Tables {
            roots: numbers.numbers(self.roots.iter().copied()).map_err(fault)?,
            ..Tables::default()
        };
        let mut rows = exact_core::scene_names::PublishedRows::default();
        tables.sides.entries.clone_from(&entries.rows);
        #[cfg(exact_native)]
        let mut navigation = self.navigation.then(crate::native::Navigation::default);
        for record in numbers.walk(&reader, &self.roots, !entries.rows.is_empty()) {
            let host = record.map_err(fault)?;
            rows.insert(&host.row, tables.items.len(), core.host_frame(&host.row));
            if let Some((outlet, (entry, _))) = host
                .outlet
                .zip(host.key.and_then(|key| tables.sides.entries.get_mut(&key)))
            {
                if entry.node == 0 {
                    entry.node = host.node;
                    entry.outlet = outlet;
                }
            }
            #[cfg(exact_native)]
            if let Some(tree) = &mut navigation {
                let (_, site) = self.site(core, host.row.id).ok_or("missing mounted site")?;
                tree.node(&host, site, site.control.unwrap_or("text"))?;
            }
            tables.items.push(self.row(core, host, &mut tables.sides)?);
        }
        #[cfg(exact_native)]
        if let Some(tree) = navigation {
            tree.publish(&mut tables.sides, &entries.pushed)?;
        }
        if tables.items.len() != reader.len() as usize {
            return Err("publish every core node in a rooted scene tree".into());
        }
        Ok(Projection { tables, rows })
    }

    /// Whether a revision can be built from the pending delta alone: no route, entry or
    /// native navigation fact depends on rows the delta leaves out.
    pub(super) fn delta_only(&self, entries: &routing::Entries) -> bool {
        #[cfg(exact_native)]
        if self.navigation {
            return false;
        }
        entries.rows.is_empty()
    }

    /// The last projection with only the rows the pending delta updates in place rebuilt.
    pub(super) fn update(
        &self,
        core: &exact_core::CoreSession,
        numbers: &mut NodeNumbers,
        last: &Projection,
        updates: Vec<exact_core::scene_delta::TextNode>,
        frame: impl Fn(&exact_core::scene_delta::TextNode) -> [f32; 4],
    ) -> Result<Projection, String> {
        let mut next = last.clone();
        let changes = next.rows.changes(&core.reader(), updates, frame);
        for (at, row) in changes.map_err(fault)? {
            let node = numbers.number(row.id).map_err(fault)?;
            let children = std::mem::take(&mut next.tables.items[at].children);
            remove_rows(&mut next.tables.sides, node);
            let host = HostRow::update(node, row, children).map_err(fault)?;
            next.tables.items[at] = self.row(core, host, &mut next.tables.sides)?;
        }
        Ok(next)
    }

    /// One node's item and side rows.
    fn row(
        &self,
        core: &exact_core::CoreSession,
        host: HostRow,
        sides: &mut exact_scene::Sides,
    ) -> Result<Item, String> {
        let (kind, site) = self.site(core, host.row.id).ok_or("missing mounted site")?;
        let kind = if site.node_type == NodeType::Control as u8 {
            Self::kind(site, Some(&host.row)).map_err(fault)?.0
        } else {
            kind
        };
        let (row, node) = (&host.row, host.node);
        #[cfg(exact_native)]
        crate::native::field(sides, node, kind, site.control.unwrap_or("text"))?;
        let [x, y, width, height] = core.host_frame(row);
        if let Some((positioned, policy)) = row.paint_position() {
            use exact_kernel::paint_order::{rank, Own};
            let own = Own {
                positioned,
                stacks: policy,
                policy,
                ..Default::default()
            };
            side(
                sides,
                exact_scene::PaintOrder::new(node, rank(&own, false), 0, policy.into()),
            );
        }
        let flags = kind.flags();
        if flags & exact_scene::flag::SCROLLS != 0 && !host.children.is_empty() {
            let p = core
                .scroll_port(row.id)
                .ok_or("missing scrollport layout")?;
            side(
                sides,
                ClipRect::new(node, p.border, p.border, p.width, p.height),
            );
        }
        let item = Node::new(
            node,
            host.generation,
            kind as u32,
            flags,
            x,
            y,
            width,
            height,
        );
        let fields = row
            .display_fields(kind == Kind::Text, kind == Kind::Field)
            .map_err(fault)?;
        #[cfg(exact_canvas_images)]
        if kind == Kind::Image {
            if let Some(image) = row.image(exact_kernel::apple_symbol_name).map_err(fault)? {
                insert(
                    sides,
                    exact_scene::ImageSource::new(node, image.kind),
                    image.source,
                );
                if let Some(tint) = image.tint {
                    side(sides, exact_scene::ImageStyle::new(node, 0, 1, tint, tint));
                }
            }
        }
        if let Some(role) = fields.authored_role(
            kind.role() as u32,
            kind.decorative_when_unnamed(),
            exact_scene::Role::None as u32,
        ) {
            side(sides, exact_scene::Authored::new(node, role, 0, 0));
        }
        if let Some(label) = fields.label {
            insert(sides, exact_scene::Label::new(node), label);
        }
        if let Some((level, size, weight)) = fields.heading {
            side(sides, exact_scene::Heading::new(node, level, size, weight));
        }
        if let Some(text) = fields.text {
            insert(sides, Text::new(node), text);
        }
        if let Some(text) = fields.typography {
            if let Some(font) = text.font {
                side(sides, Font::new(node, font));
            }
            if let Some(color) = text.color {
                side(sides, TextColour::new(node, color, color));
            }
            if text.weight != 0 || text.alignment != 0 || cfg!(exact_typography) {
                let style = TextStyle {
                    node,
                    alignment: text.alignment,
                    weight: text.weight,
                    own_weight: text.own_weight,
                    ..Default::default()
                };
                #[cfg(exact_typography)]
                let style = TextStyle {
                    direction: text.direction,
                    whitespace: if site.node_type == NodeType::TextInput as u8 {
                        exact_kernel::WhiteSpace::PreWrap as u32
                    } else {
                        0
                    },
                    baseline: text.baseline,
                    line_height_set: text.has_line_height.into(),
                    line_height: text.line_height,
                    ..style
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

/// The last projection: its tables and each host node's place among their items.
#[derive(Clone)]
pub(super) struct Projection {
    pub(super) rows: exact_core::scene_names::PublishedRows,
    pub tables: Tables,
}

fn fault(e: exact_core::CoreFault) -> String {
    format!("published scene: {e:?}")
}

/// Remove every side row keyed by `node`, in each table the selected catalogue declares.
fn remove_rows(sides: &mut exact_scene::Sides, node: u32) {
    let node = u64::from(node);
    include!(concat!(env!("OUT_DIR"), "/sides_remove.rs"));
}

impl CoreEngine<'_> {
    pub(super) fn settle(&mut self, shown: Acknowledgement, present: bool) -> Verdict {
        if shown.session != self.scene.session() {
            return Verdict::WrongSession;
        }
        if shown.generation != self.generation {
            return Verdict::StaleGeneration;
        }
        let Some(session) = &mut self.session else {
            return Verdict::OutOfOrder;
        };
        let result = session.settle_receipt(&mut self.publication, shown.revision, present);
        if result.is_err() {
            return Verdict::OutOfOrder;
        }
        if !present {
            self.scene.refused();
        } else if self.scene.acknowledge(&shown).is_err() {
            return Verdict::OutOfOrder;
        }
        Verdict::Accepted
    }
}
