//! Native scene readers consume the same published properties as the other hosts.
use super::publication::{insert, side};
use exact_core::{
    scene_delta::{columns::Value, Properties, ReaderProjection, StringProperty, Text},
    scene_names::{HostRow, NodeNumbers},
    style_ir::Display,
};
use exact_core_plan::Site;
use exact_kernel::{
    bars::{fact, header_bar, Bar, Tree},
    NodeFacts, NodeType, PropId, StyleProps,
};
use exact_scene::{FieldHints, Kind, Sides};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
struct NavNode {
    facts: u32,
    children: Vec<u32>,
    name: Option<String>,
    scrolls: bool,
}

#[derive(Clone)]
struct NavRoute {
    node: u32,
    key: Option<u64>,
    back: Option<String>,
    mode: u32,
    scroll_selector: Option<String>,
}

#[derive(Clone)]
pub(super) struct NavUpdate {
    facts: u32,
    children: Option<Vec<u32>>,
    name: Option<String>,
    scrolls: bool,
    route: Option<NavRoute>,
}

#[derive(Clone, Default)]
pub(super) struct Navigation {
    nodes: BTreeMap<u32, NavNode>,
    routes: BTreeMap<u32, NavRoute>,
    names: BTreeMap<String, BTreeSet<u32>>,
}

struct RouteTree<'a>(&'a BTreeMap<u32, NavNode>, Option<&'a str>);
impl Tree for RouteTree<'_> {
    type Node = u32;
    fn facts(&self, id: u32) -> u32 {
        let node = &self.0[&id];
        node.facts
            | if self.1.is_some() && self.1 == node.name.as_deref() {
                fact::BACK
            } else {
                0
            }
    }
    fn children(&self, id: u32) -> Vec<u32> {
        self.0[&id].children.clone()
    }
}

impl Navigation {
    pub fn extract(
        host: &HostRow,
        site: Site,
        control: &str,
        children: Option<Vec<u32>>,
    ) -> Result<NavUpdate, String> {
        let props_read = &host.row.properties;
        let mut props = super::publication::properties(
            Some(control),
            Some(&host.row),
            &[
                (PropId::Href, StringProperty::Href),
                (PropId::SemanticTag, StringProperty::SemanticTag),
                (PropId::NavigationBar, StringProperty::NavigationBar),
                (PropId::AccessibilityRole, StringProperty::RoleTokens),
            ],
        )
        .map_err(|e| format!("{e:?}"))?;
        if let Some(level) = props_read.heading_level() {
            props.set(PropId::AccessibilityHeadingLevel, i64::from(level).into());
        }
        let mut style = StyleProps::default();
        if host.row.layout.is_some_and(|l| l.display == Display::None) {
            style.display = exact_kernel::Display::None;
        }
        if host.row.layout.is_some_and(|l| l.appearance & 0x0b == 10) {
            style.appearance = exact_kernel::Appearance::None;
            style.written.set(exact_kernel::StyleId::Appearance);
        }
        let node = NodeFacts {
            id: host.node,
            node_type: NodeType::from_wire(site.node_type).expect("admitted node kind"),
            style: &style,
            props: &props,
            has_looks: false,
            is_root: false,
            inline_run: false,
            symbol_color: false,
        };
        let facts = fact::of(&node, site.press, false, None);
        let name = props_read
            .owned(StringProperty::Id)
            .map_err(|e| format!("{e:?}"))?;
        let key = props_read
            .owned(StringProperty::NavigationKey)
            .map_err(|e| format!("{e:?}"))?;
        let bar = props_read
            .owned(StringProperty::NavigationBar)
            .map_err(|e| format!("{e:?}"))?;
        let scroll_selector = props_read
            .owned(StringProperty::NavigationScroll)
            .map_err(|e| format!("{e:?}"))?;
        let route = if key.is_some() || bar.is_some() || scroll_selector.is_some() {
            let mode =
                Properties::navigation_mode(bar.as_deref().unwrap_or("auto")).map_err(|e| {
                    match props.str(PropId::NavigationBar) {
                        Some(mode) if Properties::navigation_mode(mode).is_err() => {
                            format!(
                                "navigationBar `{mode}` is unknown; use auto, none or transparent"
                            )
                        }
                        _ => format!("{e:?}"),
                    }
                })?;
            let back = props_read
                .owned(StringProperty::NavigationBack)
                .map_err(|e| format!("{e:?}"))?;
            Some(NavRoute {
                node: host.node,
                key: key.and_then(|s| s.parse().ok()),
                back,
                mode,
                scroll_selector,
            })
        } else {
            None
        };
        Ok(NavUpdate {
            facts,
            children,
            name,
            scrolls: matches!(node.node_type, NodeType::ScrollView | NodeType::List),
            route,
        })
    }

    pub fn node(&mut self, host: &HostRow, site: Site, control: &str) -> Result<(), String> {
        let update = Self::extract(host, site, control, Some(host.children.clone()))?;
        self.apply(host.node, update);
        Ok(())
    }

    pub fn apply(&mut self, node: u32, update: NavUpdate) {
        let old_name = self.nodes.get(&node).and_then(|n| n.name.clone());
        if old_name != update.name {
            if let Some(old) = old_name {
                if let Some(set) = self.names.get_mut(&old) {
                    set.remove(&node);
                    if set.is_empty() {
                        self.names.remove(&old);
                    }
                }
            }
            if let Some(name) = &update.name {
                self.names.entry(name.clone()).or_default().insert(node);
            }
        }
        let children = match update.children {
            Some(children) => children,
            None => self
                .nodes
                .get(&node)
                .map_or_else(Vec::new, |n| n.children.clone()),
        };
        self.nodes.insert(
            node,
            NavNode {
                facts: update.facts,
                children,
                name: update.name,
                scrolls: update.scrolls,
            },
        );
        match update.route {
            Some(route) => {
                self.routes.insert(node, route);
            }
            None => {
                self.routes.remove(&node);
            }
        }
    }

    pub fn remove(&mut self, node: u32) {
        self.routes.remove(&node);
        if let Some(old) = self.nodes.remove(&node) {
            if let Some(name) = old.name {
                if let Some(set) = self.names.get_mut(&name) {
                    set.remove(&node);
                    if set.is_empty() {
                        self.names.remove(&name);
                    }
                }
            }
        }
    }

    pub fn publish(
        &self,
        reader: &ReaderProjection,
        numbers: &NodeNumbers,
        sides: &mut Sides,
        pushed: &BTreeSet<u64>,
    ) -> Result<(), String> {
        sides.chrome.clear();
        sides.covered.clear();
        for r in self.routes.values() {
            let mut scroll = 0;
            if let Some(name) = &r.scroll_selector {
                if let Some(candidates) = self.names.get(name) {
                    let target = numbers.resolve(reader, r.node);
                    let mut found = candidates.iter().copied().filter(|&cand| {
                        let mut cur = numbers.resolve(reader, cand);
                        while let Some(id) = cur {
                            if Some(id) == target {
                                return true;
                            }
                            cur = reader
                                .get(id)
                                .and_then(|row| row.layout)
                                .and_then(|l| l.parent);
                        }
                        false
                    });
                    if let Some(id) = found.next() {
                        if found.next().is_some() {
                            return Err(format!(
                                "navigationScroll `{name}` names multiple nodes in its route; give exactly one scroll node that id"
                            ));
                        }
                        if !self.nodes[&id].scrolls {
                            return Err(format!(
                                "navigationScroll `{name}` is not a scroll node; name a scroll"
                            ));
                        }
                        scroll = id;
                    }
                }
            }
            let tree = RouteTree(&self.nodes, r.back.as_deref());
            let shape = header_bar(&tree, r.node, true);
            let pushed = r.key.is_some_and(|k| pushed.contains(&k));
            let bar = Bar::of(r.mode == 1, shape.is_some(), pushed, true) as u32;
            let header = shape.as_ref().map_or(0, |s| s.header);
            let large = shape.as_ref().is_some_and(|s| s.level == 1);
            let title = shape
                .and_then(|s| s.heading)
                .and_then(|h| sides.texts.get(&u64::from(h)))
                .filter(|(_, text)| !text.trim().is_empty())
                .map_or_else(String::new, |(_, s)| {
                    exact_textflow::collapse(&[s], exact_textflow::WhiteSpace::Normal)
                        .map_or_else(|| s.clone(), |c| c.runs.concat())
                });
            if header != 0 && bar != Bar::Hidden as u32 {
                side(sides, exact_scene::Covered::new(header, 1));
            }
            insert(
                sides,
                exact_scene::Chrome::new(r.node, bar, r.mode, large.into(), scroll, header),
                title,
            );
        }
        Ok(())
    }
}
/// Native dialog rows depend on the whole subtree, including text changed by an edit.
pub(super) fn needs_dialogs(plan: &exact_plan::Plan) -> bool {
    plan.bindings
        .iter()
        .filter(|b| b.kind == exact_plan::BindingKind::Prop)
        .any(|b| {
            if b.id == PropId::Commandfor as u16
                || b.id == PropId::Popover as u16
                || b.id == PropId::Popovertarget as u16
            {
                return true;
            }
            let word = if b.id == PropId::AccessibilityRole as u16 {
                "alertdialog"
            } else if b.id == PropId::SemanticTag as u16 {
                "dialog"
            } else {
                return false;
            };
            let mut possible = false;
            let closed = exact_core_plan::closed_words(plan, &b, |value| possible |= value == word);
            possible || !closed
        })
}

type NativeTables = exact_core_plan::native_tables::NativeTables;

/// The dialog facts a node contributes: whether it is a dialog's root, its id where an
/// authored close command can name it, and its authored part columns.
#[derive(Clone)]
pub(super) struct DialogEntry {
    root: Option<DialogRoot>,
    id: Option<String>,
    part: Option<(Properties, bool)>,
}

/// The dialogs a projection holds, kept by node so a revision updates the rows it changes.
#[derive(Clone, Default)]
pub(super) struct Dialogs {
    roots: BTreeMap<u32, DialogRoot>,
    ids: BTreeMap<u32, String>,
    /// Each authored id's nodes; a close command resolves to the first.
    targets: BTreeMap<String, BTreeSet<u32>>,
    parts: BTreeMap<u32, (Properties, bool)>,
}

#[derive(Clone)]
struct DialogRoot {
    id: Option<Text>,
    label: Option<String>,
    kind: u32,
    commanded: bool,
    closes: u32,
    popover: bool,
}

impl Dialogs {
    pub fn entry(
        host: &HostRow,
        pressed: bool,
        links: Option<NativeTables>,
    ) -> Result<DialogEntry, String> {
        let props = &host.row.properties;
        let alert = props
            .string(StringProperty::RoleTokens)
            .is_some_and(|s| s == "alertdialog");
        let has_popover = props
            .carried()
            .is_some_and(|c| c.get(PropId::Popover as u16).is_some());
        let commanded = props
            .string(StringProperty::SemanticTag)
            .is_some_and(|s| s == "dialog")
            || has_popover;
        let mut entry = DialogEntry {
            root: None,
            id: None,
            part: None,
        };
        if alert || commanded {
            let label = props
                .owned(StringProperty::Label)
                .map_err(|e| format!("{e:?}"))?;
            let closes = links
                .and_then(|l| l.dialog)
                .map_or(Ok(1), |read| read(props))?;
            let kind = if alert {
                if closes == 2 {
                    2
                } else {
                    0
                }
            } else if has_popover {
                3
            } else {
                1
            };
            entry.root = Some(DialogRoot {
                id: props.string(StringProperty::Id),
                label,
                kind,
                commanded,
                closes,
                popover: has_popover,
            });
        }
        if links.is_some_and(|l| l.dialog_part.is_some()) {
            entry.id = props
                .owned(StringProperty::Id)
                .map_err(|e| format!("{e:?}"))?;
            if props.carried().is_some() {
                entry.part = Some((props.clone(), pressed));
            }
        }
        Ok(entry)
    }

    pub fn visit(
        &mut self,
        host: &HostRow,
        pressed: bool,
        links: Option<NativeTables>,
    ) -> Result<(), String> {
        let entry = Self::entry(host, pressed, links)?;
        self.apply(host.node, entry);
        Ok(())
    }

    /// The node's held facts replaced by its entry.
    pub fn apply(&mut self, node: u32, entry: DialogEntry) {
        self.remove(node);
        if let Some(root) = entry.root {
            self.roots.insert(node, root);
        }
        if let Some(id) = entry.id {
            self.targets.entry(id.clone()).or_default().insert(node);
            self.ids.insert(node, id);
        }
        if let Some(part) = entry.part {
            self.parts.insert(node, part);
        }
    }

    pub fn remove(&mut self, node: u32) {
        self.roots.remove(&node);
        self.parts.remove(&node);
        if let Some(id) = self.ids.remove(&node) {
            if let Some(nodes) = self.targets.get_mut(&id) {
                nodes.remove(&node);
                if nodes.is_empty() {
                    self.targets.remove(&id);
                }
            }
        }
    }

    /// The dialog, part and command invocation rows, replacing those the tables held.
    pub fn publish(
        &self,
        tables: &mut exact_scene::Tables,
        links: Option<NativeTables>,
    ) -> Result<(), String> {
        use exact_scene::{Dialog, DialogPart, Invocation};
        tables.sides.dialogs.clear();
        tables.sides.dialogparts.clear();
        tables.sides.invocations.clear();
        const POPOVER_ERR: &str =
            "popover commands are not presented by UIKit; use a dialog with show-modal or close";
        for root in self.roots.values() {
            if root.popover && root.kind == 3 {
                return Err(POPOVER_ERR.into());
            }
        }
        let popover_close_of = |props: &Properties| -> Option<u32> {
            let columns = props.carried()?;
            if columns.get(PropId::Commandfor as u16).is_some() {
                return None;
            }
            let Value::Str(action) = columns.get(PropId::Popovertargetaction as u16)? else {
                return None;
            };
            if !action.with_str(|s| s.eq_ignore_ascii_case("hide")) {
                return None;
            }
            let Value::Str(target_name) = columns.get(PropId::Popovertarget as u16)? else {
                return None;
            };
            let target = target_name.with_str(|id| {
                self.targets
                    .get(id)
                    .and_then(|nodes| nodes.first().copied())
            })?;
            self.roots
                .get(&target)
                .is_some_and(|r| r.popover && r.kind != 3)
                .then_some(target)
        };
        for (&node, (props, _)) in &self.parts {
            let has_popovertarget = props
                .carried()
                .is_some_and(|c| c.get(PropId::Popovertarget as u16).is_some());
            let popover_close = popover_close_of(props);
            if has_popovertarget && popover_close.is_none() {
                return Err(POPOVER_ERR.into());
            }
            if let Some(columns) = props.carried() {
                if let Some(Value::Str(cmd)) = columns.get(PropId::Command as u16) {
                    if cmd.with_str(|s| s.to_ascii_lowercase().ends_with("-popover")) {
                        return Err(POPOVER_ERR.into());
                    }
                }
            }
            if let Some(target) = popover_close {
                side(
                    &mut tables.sides,
                    Invocation::new(node, target, exact_scene::native_command("close")?),
                );
            } else if let Some((cmd, id)) = command_of(props) {
                let command = match cmd {
                    Some(text) => text.with_str(|s| {
                        if s.to_ascii_lowercase().ends_with("-popover") {
                            Err(POPOVER_ERR.into())
                        } else {
                            exact_scene::native_command(s)
                        }
                    })?,
                    None => exact_scene::native_command("")?,
                };
                let target = id.with_str(|id| {
                    self.targets
                        .get(id)
                        .and_then(|nodes| nodes.first().copied())
                        .ok_or_else(|| {
                            format!(
                                "commandfor `{id}` has no target; give the dialog or popover that id"
                            )
                        })
                })?;
                side(&mut tables.sides, Invocation::new(node, target, command));
            }
        }
        if self.roots.is_empty() {
            return Ok(());
        }
        let items: BTreeMap<_, _> = tables.items.iter().map(|i| (i.node.node, i)).collect();
        for (&node, root) in &self.roots {
            let mut lines = Vec::new();
            let mut stack: Vec<_> = items[&node].children.iter().copied().rev().collect();
            while let Some(child) = stack.pop() {
                if self.roots.contains_key(&child) {
                    continue;
                }
                let item = items[&child];
                let authored = self.parts.get(&child);
                let (part, destructive) = authored
                    .zip(links.and_then(|l| l.dialog_part))
                    .map_or(Ok((None, false)), |((props, _), read)| read(props))?;
                if item.node.kind == Kind::Button as u32 {
                    let closes = if root.popover {
                        authored.and_then(|(props, _)| popover_close_of(props)) == Some(node)
                    } else {
                        authored
                            .and_then(|(props, _)| close_id(props))
                            .is_some_and(|id| root.id.as_ref() == Some(&id))
                    };
                    let style = if destructive {
                        2
                    } else {
                        u32::from(closes && !authored.is_some_and(|(_, pressed)| *pressed))
                    };
                    side(&mut tables.sides, DialogPart::new(child, node, 4, style));
                    continue;
                }
                let mut fallback = None;
                if item.node.kind == Kind::Text as u32 {
                    if let Some((_, text)) = tables
                        .sides
                        .texts
                        .get(&u64::from(child))
                        .filter(|(_, s)| !s.is_empty())
                    {
                        fallback = Some(if root.label.is_none() && lines.is_empty() {
                            1
                        } else {
                            2
                        });
                        lines.push(text.clone());
                    }
                }
                if let Some(part) = part.or(fallback) {
                    side(&mut tables.sides, DialogPart::new(child, node, part, 0));
                }
                stack.extend(item.children.iter().copied().rev());
            }
            let (title, _) = exact_kernel::confirmation::alert_text(root.label.as_deref(), &lines);
            insert(
                &mut tables.sides,
                Dialog::new(node, root.kind, u32::from(root.commanded), root.closes),
                title.unwrap_or_default(),
            );
        }
        Ok(())
    }
}

fn command_of(props: &Properties) -> Option<(Option<Text>, Text)> {
    let columns = props.carried()?;
    let Value::Str(id) = columns.get(PropId::Commandfor as u16)? else {
        return None;
    };
    let cmd = match columns.get(PropId::Command as u16) {
        Some(Value::Str(command)) => Some(command.clone()),
        _ => None,
    };
    Some((cmd, id.clone()))
}

fn close_id(props: &Properties) -> Option<Text> {
    let columns = props.carried()?;
    match (
        columns.get(PropId::Command as u16)?,
        columns.get(PropId::Commandfor as u16)?,
    ) {
        (Value::Str(command), Value::Str(id)) if *command == "close" => Some(id.clone()),
        _ => None,
    }
}

pub(super) fn field(
    sides: &mut Sides,
    node: u32,
    kind: Kind,
    site: Site,
    control: Option<&str>,
    source: &exact_core::scene_delta::TextNode,
    linked: Option<exact_core_plan::native_tables::NativeTables>,
) -> Result<(), String> {
    use exact_scene::{field_capitalization, field_content, field_keyboard, field_returnkey};
    if kind == Kind::Field {
        let ty = control.unwrap_or("text").to_ascii_lowercase();
        let special = matches!(ty.as_str(), "email" | "url" | "password");
        let keyboard = if ty == "password" { "text" } else { &ty };
        let content = match ty.as_str() {
            "email" => "email",
            "password" => "current-password",
            _ => "on",
        };
        let mut row = FieldHints {
            node,
            capitalization: field_capitalization(if special { "none" } else { "sentences" })?,
            keyboard: field_keyboard(keyboard)?,
            returnkey: field_returnkey(if ty == "search" { "search" } else { "done" })?,
            content: field_content(content)?,
            correction_off: special.into(),
            secure: u32::from(ty == "password"),
            coloured: site.placeholder_colour.is_some().into(),
            light: site.placeholder_colour.unwrap_or_default()[0],
            dark: site.placeholder_colour.unwrap_or_default()[1],
            ..FieldHints::default()
        };
        if let Some(read) = linked.and_then(|rows| rows.field) {
            read(&source.properties, &ty, &mut row)?;
        }
        let placeholder = source
            .properties
            .owned(StringProperty::Placeholder)
            .map_err(|e| format!("{e:?}"))?
            .unwrap_or_default();
        insert(sides, row, placeholder);
    }
    Ok(())
}

fn extract_json_string(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let after_key = raw.split_once(&needle)?.1;
    let after_colon = after_key.trim_start().strip_prefix(':')?.trim_start();
    let rest = after_colon.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

pub(super) fn record_gesture(
    sides: &mut Sides,
    node: u32,
    row: &exact_core::scene_delta::TextNode,
    style: Option<&exact_core::style_ir::ComputedStyle>,
    paint: Option<&exact_core_plan::paint::PaintInputs<'_>>,
) {
    let Some(columns) = row.properties.carried() else {
        return;
    };
    let Some(Value::Str(raw)) = columns.get(PropId::Dataset as u16) else {
        return;
    };
    let Ok(raw) = raw.try_string() else {
        return;
    };
    if !raw.contains("\"exact-gesture\"") {
        return;
    }
    let Some(spec) = extract_json_string(&raw, "exact-gesture") else {
        return;
    };
    let mut mask = 0u32;
    let (tx, ty) = match paint.and_then(|p| p.translate) {
        Some([x, y]) => {
            mask |= 1 << 0;
            (x, y)
        }
        None => (0.0, 0.0),
    };
    let scale = match paint.and_then(|p| p.scale) {
        Some(s) => {
            mask |= 1 << 1;
            s
        }
        None => 1.0,
    };
    let opacity = match paint.and_then(|p| p.opacity) {
        Some(o) => {
            mask |= 1 << 3;
            o
        }
        None => 1.0,
    };
    let height = match style.map(|s| s.height) {
        Some(exact_core::style_ir::StyleValue::Length(raw)) => {
            mask |= 1 << 4;
            raw as f32 / 64.0
        }
        Some(exact_core::style_ir::StyleValue::Points(bits)) => {
            mask |= 1 << 4;
            f32::from_bits(bits)
        }
        _ => 0.0,
    };
    insert(
        sides,
        exact_scene::Gesture::new(node, mask, tx, ty, scale, 0.0, opacity, height),
        spec,
    );
}

#[cfg(exact_scene_admission)]
pub(super) fn record_colour_scope(
    sides: &mut Sides,
    node: u32,
    paint: Option<&exact_core_plan::paint::PaintInputs<'_>>,
) {
    use exact_core_plan::paint::AccentColor;
    use exact_scene::{ColourScope, ScopeAccent, ScopeScheme};
    let Some(paint) = paint else {
        return;
    };
    let scheme = match paint.color_scheme {
        Some(1) => ScopeScheme::Light,
        Some(2) => ScopeScheme::Dark,
        _ => ScopeScheme::Inherit,
    };
    let (accent, light, dark) = match paint.accent_color {
        Some(AccentColor::Auto) => (ScopeAccent::Auto, 0, 0),
        Some(AccentColor::Pair([l, d])) => (ScopeAccent::Rgba, l, d),
        Some(AccentColor::Inherit) | None => (ScopeAccent::Inherit, 0, 0),
    };
    if scheme != ScopeScheme::Inherit || accent != ScopeAccent::Inherit {
        side(
            sides,
            ColourScope::new(node, scheme as u32, accent as u32, light, dark),
        );
    }
}
