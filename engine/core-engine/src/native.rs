//! Native scene readers consume the same published properties as the other hosts.
use super::publication::{insert, side};
use exact_core::scene_names::navigation::Navigation as Nodes;
use exact_core::{scene_delta::StringProperty, scene_names::HostRow, style_ir::Display};
use exact_core_plan::Site;
use exact_kernel::{
    bars::{fact, header_bar, Bar, Tree},
    NodeFacts, NodeType, PropId, StyleProps,
};
use exact_scene::{FieldHints, Kind, Sides};
use std::collections::BTreeSet;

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
    pub fn node(&mut self, host: &HostRow, site: Site<'_>, control: &str) -> Result<(), String> {
        let props_read = &host.row.properties;
        let mut props = super::publication::properties(
            Some(control),
            Some(&host.row),
            &[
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
            .map_err(|e| format!("{e:?}"))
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
                    exact_textflow::collapse(&[s], exact_textflow::WhiteSpace::Normal)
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
pub(super) fn field(sides: &mut Sides, node: u32, kind: Kind, control: &str) -> Result<(), String> {
    use exact_scene::{field_capitalization, field_content, field_keyboard, field_returnkey};
    if kind == Kind::Field {
        let ty = control.to_ascii_lowercase();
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
            ..FieldHints::default()
        };
        side(sides, row);
    }
    Ok(())
}
