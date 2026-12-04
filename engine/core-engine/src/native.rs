//! Native scene readers consume the same published properties as the other hosts.
use super::publication::{insert, side};
use exact_core::{
    scene_delta::{Properties, ReaderProjection, StringProperty},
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
        if host.row.layout.is_some_and(|l| l.appearance == 10) {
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
            scrolls: node.node_type == NodeType::ScrollView,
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
            b.id == PropId::AccessibilityRole as u16 && {
                let mut alert = false;
                let closed =
                    exact_core_plan::closed_words(plan, &b, |word| alert |= word == "alertdialog");
                alert || !closed
            }
        })
}

type Dialogs = std::collections::BTreeMap<u32, Option<String>>;

pub(super) fn dialog_entry(host: &HostRow) -> Result<Option<Option<String>>, String> {
    let properties = &host.row.properties;
    let alert = properties
        .string(StringProperty::RoleTokens)
        .is_some_and(|s| s == "alertdialog");
    if alert {
        let label = properties
            .owned(StringProperty::Label)
            .map_err(|e| format!("{e:?}"))?;
        Ok(Some(label))
    } else {
        Ok(None)
    }
}

pub(super) fn dialog(host: &HostRow, dialogs: &mut Dialogs) -> Result<(), String> {
    if let Some(label) = dialog_entry(host)? {
        dialogs.insert(host.node, label);
    }
    Ok(())
}

pub(super) fn dialog_parts(tables: &mut exact_scene::Tables, dialogs: &Dialogs) {
    use exact_scene::{Dialog, DialogPart};
    tables.sides.dialogs.clear();
    tables.sides.dialogparts.clear();
    if dialogs.is_empty() {
        return;
    }
    let items: std::collections::BTreeMap<_, _> =
        tables.items.iter().map(|i| (i.node.node, i)).collect();
    for (&node, label) in dialogs {
        let mut lines = Vec::new();
        let mut stack: Vec<_> = items[&node].children.iter().copied().rev().collect();
        while let Some(child) = stack.pop() {
            if dialogs.contains_key(&child) {
                continue;
            }
            let item = items[&child];
            if item.node.kind == Kind::Button as u32 {
                side(&mut tables.sides, DialogPart::new(child, node, 4, 0));
                continue;
            }
            if item.node.kind == Kind::Text as u32 {
                if let Some((_, text)) = tables
                    .sides
                    .texts
                    .get(&u64::from(child))
                    .filter(|(_, s)| !s.is_empty())
                {
                    let part = if label.is_none() && lines.is_empty() {
                        1
                    } else {
                        2
                    };
                    lines.push(text.clone());
                    side(&mut tables.sides, DialogPart::new(child, node, part, 0));
                }
            }
            stack.extend(item.children.iter().copied().rev());
        }
        let (title, _) = exact_kernel::confirmation::alert_text(label.as_deref(), &lines);
        insert(
            &mut tables.sides,
            Dialog::new(node, 0, 0, 1),
            title.unwrap_or_default(),
        );
    }
}

pub(super) fn field(
    sides: &mut Sides,
    node: u32,
    kind: Kind,
    site: Site,
    control: Option<&str>,
    source: &exact_core::scene_delta::TextNode,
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
        let row = FieldHints {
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
        let placeholder = source
            .properties
            .owned(StringProperty::Placeholder)
            .map_err(|e| format!("{e:?}"))?
            .unwrap_or_default();
        insert(sides, row, placeholder);
    }
    Ok(())
}
