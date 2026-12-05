//! Native scene readers consume the same published properties as the other hosts.
use super::publication::{insert, side};
use crate::prelude::*;
use alloc::collections::BTreeSet;
use exact_core::scene_names::navigation::Navigation as Nodes;
use exact_core::{scene_delta::StringProperty, scene_names::HostRow, style_ir::Display};
use exact_core_plan::Site;
use exact_kernel::{
    bars::{fact, header_bar, Bar, Tree},
    NodeFacts, NodeType, PropId, StyleProps,
};
use exact_scene::{FieldHints, Kind, Sides};

#[derive(Default)]
pub(super) struct Navigation(Nodes);
struct RouteTree<'a>(&'a Nodes, Option<&'a str>);
impl Tree for RouteTree<'_> {
    type Node = u32;
    fn facts(&self, id: u32) -> u32 {
        self.0.facts(id, self.1, fact::BACK)
    }
    fn children(&self, id: u32) -> Vec<u32> {
        self.0.children(id).to_vec()
    }
}
impl Navigation {
    pub fn node(&mut self, host: &HostRow, site: Site, control: &str) -> Result<(), String> {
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
        self.0
            .visit(host, facts, node.node_type == NodeType::ScrollView)
            .map_err(|e| match props.str(PropId::NavigationBar) {
                Some(mode)
                    if exact_core::scene_delta::Properties::navigation_mode(mode).is_err() =>
                {
                    format!("navigationBar `{mode}` is unknown; use auto, none or transparent")
                }
                _ => format!("{e:?}"),
            })
    }
    pub fn publish(self, sides: &mut Sides, pushed: &BTreeSet<u64>) -> Result<(), String> {
        let nodes = self.0.resolve()?;
        for r in nodes.routes() {
            let tree = RouteTree(&nodes, r.back.as_deref());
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
                    exact_text::collapse(&[s], exact_text::WhiteSpace::Normal)
                        .map_or_else(|| s.clone(), |c| c.runs.concat())
                });
            if header != 0 && bar != Bar::Hidden as u32 {
                side(sides, exact_scene::Covered::new(header, 1));
            }
            insert(
                sides,
                exact_scene::Chrome::new(r.node, bar, r.mode, large.into(), r.scroll, header),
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

type Dialogs = alloc::collections::BTreeMap<u32, Option<String>>;

pub(super) fn dialog(host: &HostRow, dialogs: &mut Dialogs) -> Result<(), String> {
    let properties = &host.row.properties;
    let alert = properties
        .string(StringProperty::RoleTokens)
        .is_some_and(|s| s == "alertdialog");
    if alert {
        let label = properties
            .owned(StringProperty::Label)
            .map_err(|e| format!("{e:?}"))?;
        dialogs.insert(host.node, label);
    }
    Ok(())
}

pub(super) fn dialog_parts(tables: &mut exact_scene::Tables, dialogs: &Dialogs) {
    use exact_scene::{Dialog, DialogPart};
    let items: alloc::collections::BTreeMap<_, _> =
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
