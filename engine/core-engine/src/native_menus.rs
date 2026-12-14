//! Resolve menu ownership in the mounted navigation entry. Authored ids
//! can repeat across visits, including the ids of submenu actions.
use super::*;

pub(super) const POPOVER_ERR: &str =
    "UIKit requires an alert dialog, navigation bar menu or link menu for this popover";

#[derive(Default)]
pub(super) struct Menus {
    pub openers: BTreeMap<u32, u32>,
    pub actions: BTreeSet<u32>,
    contexts: BTreeMap<u32, u32>,
}

fn route(reader: &ReaderProjection, node: u32) -> Option<u32> {
    let mut id = reader.resolve(node)?;
    loop {
        let row = reader.get(id)?;
        if row
            .properties
            .string(StringProperty::NavigationKey)
            .is_some()
        {
            return Some(row.number);
        }
        id = row.layout?.parent?;
    }
}

pub(super) fn context_id(props: &Properties) -> Option<Text> {
    let columns = props.carried()?;
    let Value::Str(name) = columns.get(PropId::ContextPopover as u16)? else {
        return None;
    };
    (!name.with_str(str::is_empty)).then(|| name.clone())
}

fn points_to(props: &Properties, name: &Text) -> bool {
    props.carried().is_some_and(|c| {
        c.get(PropId::Commandfor as u16).is_none()
            && matches!(c.get(PropId::Popovertarget as u16), Some(Value::Str(id)) if id == name)
    })
}

impl Dialogs {
    pub(super) fn menus<'a>(
        &self,
        reader: &ReaderProjection,
        sides: &Sides,
        item_at: impl Fn(u32) -> Result<&'a exact_scene::Item, String>,
    ) -> Result<Menus, String> {
        let mut result = Menus::default();
        let mut nested = BTreeSet::new();
        let mut flat = BTreeSet::new();
        for (&node, root) in &self.roots {
            if !exact_core_plan::native_tables::uikit_refuses_popover_root(
                root.popover,
                root.kind != 3,
            ) {
                continue;
            }
            let name = root.id.as_ref().ok_or(POPOVER_ERR)?;
            let props = &self.parts.get(&node).ok_or(POPOVER_ERR)?.0;
            if !UIKIT_BAR_MENUS
                || name.with_str(str::is_empty)
                || !props
                    .string(StringProperty::RoleTokens)
                    .is_some_and(|r| r == "menu")
                || !matches!(props.carried().as_ref().and_then(|c|c.get(PropId::Popover as u16)),Some(Value::Str(mode)) if *mode=="auto")
            {
                return Err(POPOVER_ERR.into());
            }
            let children = &item_at(node)?.children;
            let mut submenus = children
                .iter()
                .copied()
                .filter(|c| self.roots.contains_key(c));
            let submenu = submenus.next();
            if let Some(inner) = submenu {
                let owner = route(reader, node).ok_or(POPOVER_ERR)?;
                if submenus.next().is_some()
                    || self.roots[&inner].kind != 3
                    || self.roots[&inner].id.as_ref() == Some(name)
                    || result.contexts.insert(owner, node).is_some()
                {
                    return Err(POPOVER_ERR.into());
                }
                nested.insert(inner);
            } else {
                flat.insert(node);
            }
            let mut opened = false;
            for &child in children {
                if Some(child) == submenu {
                    continue;
                }
                let (p, pressed) = self.parts.get(&child).ok_or(POPOVER_ERR)?;
                if item_at(child)?.node.kind != Kind::Button as u32 {
                    return Err(POPOVER_ERR.into());
                }
                let columns = p.carried().ok_or(POPOVER_ERR)?;
                let action = columns.get(PropId::Popovertargetaction as u16);
                if *pressed
                    && points_to(p, name)
                    && matches!(action, Some(Value::Str(a)) if a.with_str(exact_core_plan::native_tables::is_popover_hide_action))
                {
                    result.actions.insert(child);
                } else if let Some(inner) =
                    submenu.filter(|_| !opened && !pressed && action.is_none())
                {
                    if !points_to(p, self.roots[&inner].id.as_ref().ok_or(POPOVER_ERR)?) {
                        return Err(POPOVER_ERR.into());
                    }
                    result.openers.insert(child, inner);
                    opened = true;
                } else {
                    return Err(POPOVER_ERR.into());
                }
            }
            if opened != submenu.is_some() {
                return Err(POPOVER_ERR.into());
            }
        }
        if !nested.is_subset(&flat) {
            return Err(POPOVER_ERR.into());
        }
        for &node in flat.difference(&nested) {
            let name = self.roots[&node].id.as_ref().ok_or(POPOVER_ERR)?;
            let mut found = false;
            for (item, _) in sides.chrome_items.values() {
                if self.parts.get(&item.node).is_some_and(|(p, press)| {
                    !press
                        && points_to(p, name)
                        && p.carried()
                            .is_some_and(|c| c.get(PropId::Popovertargetaction as u16).is_none())
                }) && item_at(item.route)?.children.contains(&node)
                {
                    if result.openers.insert(item.node, node).is_some() {
                        return Err(POPOVER_ERR.into());
                    }
                    found = true;
                }
            }
            if !found {
                return Err(POPOVER_ERR.into());
            }
        }
        Ok(result)
    }
}

impl Menus {
    pub(super) fn resolve(
        &self,
        reader: &ReaderProjection,
        dialogs: &Dialogs,
        node: u32,
        props: &Properties,
    ) -> Result<Option<exact_scene::ContextMenu>, String> {
        let Some(id) = context_id(props) else {
            return Ok(None);
        };
        let root = route(reader, node)
            .and_then(|r| self.contexts.get(&r))
            .ok_or(POPOVER_ERR)?;
        if dialogs.roots[root].id.as_ref() != Some(&id)
            || props.string(StringProperty::Href).is_none()
        {
            return Err(POPOVER_ERR.into());
        }
        Ok(Some(exact_scene::ContextMenu::new(node, *root)))
    }
}
