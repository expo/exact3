//! Optional native scene readers selected from property and style declarations.
#[cfg(exact_native)]
use exact_plan::BindingKind;
use exact_plan::Plan;

#[cfg(exact_native)]
const FIELD: u8 = 1;
#[cfg(exact_native)]
const VIEWPORT: u8 = 2;
#[cfg(all(exact_native, exact_scene_admission))]
const TITLE: u8 = 4;
#[cfg(exact_native)]
const EFFECT: u8 = 8;
#[cfg(exact_native)]
const DIALOG: u8 = 16;
#[cfg(exact_native)]
const DIALOG_PART: u8 = 32;
#[cfg(exact_native)]
const SNAP: u8 = 64;

pub fn selection(plan: &Plan) -> u8 {
    #[cfg(exact_native)]
    return plan.bindings.iter().fold(0, |mask, b| mask | binding(&b));
    #[cfg(not(exact_native))]
    {
        let _ = plan;
        0
    }
}

#[cfg(exact_native)]
pub(crate) fn binding(b: &exact_plan::BindingsRow) -> u8 {
    use exact_kernel::StyleId;
    match b.kind {
        BindingKind::Prop => crate::support::native_reader(b.id),
        BindingKind::Style
            if b.id == StyleId::Opacity as u16 || b.id == StyleId::PointerEvents as u16 =>
        {
            EFFECT
        }
        BindingKind::Style
            if b.id == StyleId::ScrollSnapType as u16
                || b.id == StyleId::ScrollSnapAlign as u16 =>
        {
            SNAP
        }
        _ => 0,
    }
}

#[derive(Clone, Copy)]
pub struct NativeTables {
    mask: u8,
    #[cfg(exact_native)]
    check: Option<fn(&Plan, &mut crate::Admission)>,
    #[cfg(exact_native)]
    pub field: Option<rows::Field>,
    #[cfg(exact_native)]
    pub viewport: Option<rows::Reader>,
    #[cfg(all(exact_native, exact_scene_admission))]
    pub title: Option<rows::Reader>,
    #[cfg(exact_native)]
    pub effect: Option<rows::Effect>,
    #[cfg(exact_native)]
    pub dialog: Option<rows::Dialog>,
    #[cfg(exact_native)]
    pub dialog_part: Option<rows::Part>,
    #[cfg(exact_native)]
    pub snap: Option<rows::Snap>,
}

impl NativeTables {
    pub const fn select<const MASK: u8>() -> Self {
        Self {
            mask: MASK,
            #[cfg(exact_native)]
            check: if MASK & (FIELD | VIEWPORT | DIALOG | DIALOG_PART) != 0 {
                Some(rows::check::<MASK>)
            } else {
                None
            },
            #[cfg(exact_native)]
            field: if MASK & FIELD != 0 {
                Some(rows::field)
            } else {
                None
            },
            #[cfg(exact_native)]
            viewport: if MASK & VIEWPORT != 0 {
                Some(rows::viewport)
            } else {
                None
            },
            #[cfg(all(exact_native, exact_scene_admission))]
            title: if MASK & TITLE != 0 {
                Some(rows::title)
            } else {
                None
            },
            #[cfg(exact_native)]
            effect: if MASK & EFFECT != 0 {
                Some(rows::effect)
            } else {
                None
            },
            #[cfg(exact_native)]
            dialog: if MASK & DIALOG != 0 {
                Some(rows::closedby)
            } else {
                None
            },
            #[cfg(exact_native)]
            dialog_part: if MASK & DIALOG_PART != 0 {
                Some(rows::part)
            } else {
                None
            },
            #[cfg(exact_native)]
            snap: if MASK & SNAP != 0 {
                Some(rows::snap)
            } else {
                None
            },
        }
    }

    pub const fn mask(self) -> u8 {
        self.mask
    }

    #[cfg(exact_native)]
    pub(crate) fn admit(self, plan: &Plan, admission: &mut crate::Admission) {
        if let Some(check) = self.check {
            check(plan, admission);
        }
    }
}

/// Command IDs resolve across mounted views by lowest node number. Inline runs
/// cannot be command targets and are outside the core's admitted tree.
#[cfg(exact_native)]
#[doc(hidden)]
#[derive(Default)]
pub struct CommandTargets(std::collections::BTreeMap<String, u32>);

#[cfg(exact_native)]
impl CommandTargets {
    pub fn record(&mut self, id: String, node: u32) {
        self.0
            .entry(id)
            .and_modify(|first| *first = (*first).min(node))
            .or_insert(node);
    }

    pub fn resolve(&self, id: &str) -> Option<u32> {
        self.0.get(id).copied()
    }
}

#[cfg(exact_native)]
mod rows {
    use exact_core::scene_delta::{columns::Value, Properties};
    use exact_kernel::{NodeType, PropId};
    use exact_scene::{FieldHints, Side, Sides};

    pub(super) fn check<const MASK: u8>(plan: &super::Plan, admission: &mut crate::Admission) {
        let mut targets = None;
        for node in plan.nodes.iter() {
            let mut close_button = None;
            for binding in node
                .bindings
                .iter()
                .map(|id| plan.binding(id))
                .filter(|b| b.kind == super::BindingKind::Prop)
            {
                let validate: fn(&str) -> bool = match PropId::from_wire(binding.id) {
                    Some(PropId::Command | PropId::Commandfor)
                        if MASK & super::DIALOG_PART != 0 =>
                    {
                        if !*close_button
                            .get_or_insert_with(|| closes_inline_alert(plan, &node, &mut targets))
                        {
                            *admission
                                .missing
                                .entry(crate::binding_name(&binding))
                                .or_default() += 1;
                        }
                        continue;
                    }
                    Some(PropId::ViewportFit) if MASK & super::VIEWPORT != 0 => {
                        |s| viewport_cover(s).is_ok()
                    }
                    Some(PropId::Closedby) if MASK & super::DIALOG != 0 => {
                        |s| closedby_value(s).is_ok()
                    }
                    Some(PropId::AlertPart) if MASK & super::DIALOG_PART != 0 => {
                        |s| part_value(s).is_ok()
                    }
                    _ if MASK & super::FIELD == 0
                        || node.node_type != NodeType::TextInput as u8 =>
                    {
                        continue;
                    }
                    Some(PropId::InputMode) => {
                        |s| exact_scene::field_keyboard(&s.to_ascii_lowercase()).is_ok()
                    }
                    Some(PropId::EnterKeyHint) => {
                        |s| exact_scene::field_returnkey(&s.to_ascii_lowercase()).is_ok()
                    }
                    Some(PropId::Autocapitalize)
                        if crate::sites::literal_prop(plan, &node, PropId::Type).is_some_and(
                            |id| {
                                matches!(
                                    plan.str(id).to_ascii_lowercase().as_str(),
                                    "email" | "url" | "password"
                                )
                            },
                        ) =>
                    {
                        // Special fields ignore the spelling, but numbers are not keywords.
                        |_| true
                    }
                    Some(PropId::Autocapitalize) => {
                        |s| exact_scene::field_capitalization(&s.to_ascii_lowercase()).is_ok()
                    }
                    Some(PropId::Autocomplete) => |s| autocomplete(s).is_ok(),
                    _ => continue,
                };
                if !crate::code::word_domain::<true>(plan, &binding, validate) {
                    admission.count(format!("value.{}", crate::binding_name(&binding)), 1, false);
                }
            }
        }
    }

    #[derive(Default)]
    struct DeclaredTargets {
        literal: super::CommandTargets,
        mount_rank: Option<Vec<u32>>,
        uncertain: Vec<(u32, exact_plan::BindingsRow)>,
    }

    impl DeclaredTargets {
        fn new(plan: &super::Plan) -> Self {
            let mount_rank = (plan.regions.is_empty() && plan.router.is_none()).then(|| {
                let mut rank = vec![0; plan.nodes.len()];
                for (number, id) in crate::mount_order(plan, None).into_iter().enumerate() {
                    rank[id.0 as usize] = number as u32;
                }
                rank
            });
            let mut targets = Self {
                mount_rank,
                ..Self::default()
            };
            for (index, node) in plan.nodes.iter().enumerate() {
                let binding = node
                    .bindings
                    .iter()
                    .map(|id| plan.binding(id))
                    .filter(|b| b.kind == super::BindingKind::Prop && b.id == PropId::Id as u16)
                    .last();
                let Some(binding) = binding else { continue };
                let index = targets.rank(index as u32);
                if let Some(id) = crate::direct(plan.code(binding.expr), exact_plan::Opcode::Str) {
                    targets
                        .literal
                        .record(plan.str(exact_plan::StrId(id)).to_owned(), index);
                    if targets.mount_rank.is_some() {
                        continue;
                    }
                }
                targets.uncertain.push((index, binding));
            }
            targets
        }

        fn rank(&self, node: u32) -> u32 {
            self.mount_rank
                .as_ref()
                .map_or(node, |rank| rank[node as usize])
        }

        fn resolves_to(&self, plan: &super::Plan, target: &str, owner: u32) -> bool {
            let owner = self.rank(owner);
            self.literal.resolve(target) == Some(owner)
                && self.uncertain.iter().all(|(node, binding)| {
                    if *node == owner {
                        return true;
                    }
                    if self.mount_rank.is_some() && *node > owner {
                        return true;
                    }
                    // A dynamic ID must prove that it cannot shadow this fixed target.
                    crate::code::word_domain::<true>(plan, binding, |id| id != target)
                })
        }
    }

    fn closes_inline_alert(
        plan: &super::Plan,
        node: &exact_plan::NodesRow,
        targets: &mut Option<DeclaredTargets>,
    ) -> bool {
        let word = |node: &exact_plan::NodesRow, prop| {
            crate::sites::literal_prop(plan, node, prop).map(|id| plan.str(id))
        };
        if !crate::sites::button(plan, node) || word(node, PropId::Command) != Some("close") {
            return false;
        }
        let Some(target) = word(node, PropId::Commandfor).filter(|target| !target.is_empty())
        else {
            return false;
        };
        let mut parent = exact_core_regions::template::layout_parent(plan, node);
        for _ in 0..=exact_core::layout_seam::MAX_LAYOUT_DEPTH {
            let Some(id) = parent else { break };
            let node = plan.node(id);
            if word(&node, PropId::SemanticTag) == Some("dialog") {
                return false;
            }
            if word(&node, PropId::AccessibilityRole) == Some("alertdialog")
                && word(&node, PropId::Id) == Some(target)
                && single_instance(plan, id)
                && targets
                    .get_or_insert_with(|| DeclaredTargets::new(plan))
                    .resolves_to(plan, target, id.0)
            {
                return true;
            }
            parent = exact_core_regions::template::layout_parent(plan, &node);
        }
        false
    }

    /// Whether the plan mounts at most one live instance of `node`: no `for` region encloses
    /// it, and each component body that does is used once. A close command resolves its
    /// target to the first mounted view with that ID, so a repeated alert would let one
    /// instance's button close a sibling.
    fn single_instance(plan: &super::Plan, node: exact_plan::NodesId) -> bool {
        let (mut parent, mut arm) = (Some(node), None);
        for _ in 0..2 * (exact_plan::MAX_SITE_DEPTH + 1) {
            if let Some(id) = parent {
                let node = plan.node(id);
                (parent, arm) = (node.parent, node.arm);
            } else if let Some(id) = arm {
                let region = plan.arm(id).region;
                let row = plan.region(region);
                if row.kind == exact_plan::RegionKind::Each {
                    return false;
                }
                if plan.is_component_region(region) {
                    let mut uses = plan
                        .component_uses
                        .iter()
                        .filter(|u| plan.arm(plan.component_def(u.def).arm).region == region);
                    let (Some(only), None) = (uses.next(), uses.next()) else {
                        return false;
                    };
                    (parent, arm) = (only.parent, only.arm);
                } else {
                    (parent, arm) = (row.parent, row.arm);
                }
            } else {
                return true;
            }
        }
        false
    }

    pub type Reader = fn(&Properties, u32, &mut Sides) -> Result<(), String>;
    pub type Field = fn(&Properties, &str, &mut FieldHints) -> Result<(), String>;
    pub type Effect = fn(u32, Option<f32>, Option<bool>, bool, &mut Sides);

    pub type Dialog = fn(&Properties) -> Result<u32, String>;
    pub type Part = fn(&Properties) -> Result<(Option<u32>, bool), String>;
    pub type Snap = fn(u32, u8, [f32; 4], Option<(u32, u8, [f32; 2], [f32; 2])>, &mut Sides);

    pub(super) fn closedby(props: &Properties) -> Result<u32, String> {
        closedby_value(
            word(props, PropId::Closedby)?
                .as_deref()
                .unwrap_or("closerequest"),
        )
    }

    fn closedby_value(value: &str) -> Result<u32, String> {
        match value {
            "none" => Ok(0),
            "closerequest" => Ok(1),
            "any" => Ok(2),
            other => Err(format!(
                "closedby `{other}` has no UIKit meaning; use none, closerequest or any"
            )),
        }
    }

    pub(super) fn part(props: &Properties) -> Result<(Option<u32>, bool), String> {
        let part = word(props, PropId::AlertPart)?
            .as_deref()
            .map(part_value)
            .transpose()?;
        Ok((part, props.flag(PropId::Destructive as u16) == Some(true)))
    }

    fn part_value(value: &str) -> Result<u32, String> {
        match value {
            "title" => Ok(1),
            "message" => Ok(2),
            "actions" => Ok(3),
            other => Err(format!(
                "alertPart `{other}` is unknown; use the compiler's alert parts"
            )),
        }
    }

    fn word(props: &Properties, key: PropId) -> Result<Option<String>, String> {
        match props.carried().and_then(|set| set.get(key as u16).cloned()) {
            Some(Value::Str(word)) => word.try_string().map(Some).map_err(|e| format!("{e:?}")),
            _ => Ok(None),
        }
    }

    pub(super) fn field(props: &Properties, ty: &str, row: &mut FieldHints) -> Result<(), String> {
        let special = matches!(ty, "email" | "url" | "password");
        if !special {
            if let Some(cap) = word(props, PropId::Autocapitalize)? {
                row.capitalization = exact_scene::field_capitalization(&cap.to_ascii_lowercase())?;
            }
        }
        if let Some(mode) = word(props, PropId::InputMode)? {
            row.keyboard = exact_scene::field_keyboard(&mode.to_ascii_lowercase())?;
        }
        if let Some(hint) = word(props, PropId::EnterKeyHint)? {
            row.returnkey = exact_scene::field_returnkey(&hint.to_ascii_lowercase())?;
        }
        if let Some(value) = word(props, PropId::Autocomplete)? {
            let (content, off) = autocomplete(&value)?;
            if let Some(content) = content {
                row.content = content;
            }
            row.spelling_off = off.into();
            row.correction_off |= u32::from(off);
        }
        row.correction_off |=
            u32::from(word(props, PropId::Autocorrect)?.as_deref() == Some("off"));
        Ok(())
    }

    fn autocomplete(value: &str) -> Result<(Option<u32>, bool), String> {
        let lower = value.to_ascii_lowercase();
        let mut tokens: Vec<_> = lower.split_ascii_whitespace().collect();
        let off = tokens == ["off"];
        if tokens.last() == Some(&"webauthn") {
            tokens.pop();
        }
        let content = tokens.pop().unwrap_or("on");
        if (matches!(content, "tel" | "email" | "impp") || content.starts_with("tel-"))
            && tokens
                .last()
                .is_some_and(|t| matches!(*t, "home" | "work" | "mobile" | "fax" | "pager"))
        {
            tokens.pop();
        }
        if tokens
            .last()
            .is_some_and(|t| matches!(*t, "shipping" | "billing"))
        {
            tokens.pop();
        }
        if tokens
            .last()
            .is_some_and(|t| t.starts_with("section-") && t.len() > 8)
        {
            tokens.pop();
        }
        if !tokens.is_empty() {
            return Err(format!(
                "autocomplete `{value}` has invalid HTML autofill tokens; use one field token after its section and address/contact qualifiers"
            ));
        }
        let content = (content != "on")
            .then(|| exact_scene::field_content(content))
            .transpose()?;
        Ok((content, off))
    }

    pub(super) fn viewport(props: &Properties, node: u32, sides: &mut Sides) -> Result<(), String> {
        if let Some(value) = word(props, PropId::ViewportFit)? {
            let cover = viewport_cover(&value)?;
            let row = exact_scene::ViewportFit::new(node, cover);
            exact_scene::ViewportFit::of_mut(sides).insert(row.key(), (row, String::new()));
        }
        Ok(())
    }

    fn viewport_cover(value: &str) -> Result<u32, String> {
        match value {
            "cover" => Ok(1),
            "auto" | "contain" => Ok(0),
            _ => Err(format!(
                "viewport-fit `{value}` is unknown; use auto, contain or cover"
            )),
        }
    }

    #[cfg(exact_scene_admission)]
    pub(super) fn title(props: &Properties, node: u32, sides: &mut Sides) -> Result<(), String> {
        if let Some(title) = word(props, PropId::HeadTitle)? {
            let row = exact_scene::DocumentTitle::new(node);
            exact_scene::DocumentTitle::of_mut(sides).insert(row.key(), (row, title));
        }
        Ok(())
    }

    pub(super) fn effect(
        node: u32,
        opacity: Option<f32>,
        interactive: Option<bool>,
        styled: bool,
        sides: &mut Sides,
    ) {
        if opacity.is_some() || interactive.is_some() || styled {
            let row = exact_scene::Effect::new(
                node,
                opacity.unwrap_or(1.),
                interactive.unwrap_or(true).into(),
                styled.into(),
            );
            exact_scene::Effect::of_mut(sides).insert(row.key(), (row, String::new()));
        }
    }

    pub(super) fn snap(
        node: u32,
        snap: u8,
        frame: [f32; 4],
        port: Option<(u32, u8, [f32; 2], [f32; 2])>,
        sides: &mut Sides,
    ) {
        let (x, y, mandatory) = exact_core::style_ir::literal::scroll_snap_type_axes(snap & 0x0f);
        if x || y {
            let row = exact_scene::SnapPort::new(
                node,
                u32::from(x) | u32::from(y) << 1,
                u32::from(mandatory),
                frame[2],
                frame[3],
            );
            exact_scene::SnapPort::of_mut(sides).insert(row.key(), (row, String::new()));
        }
        let align = snap >> 4;
        if align == 0 {
            return;
        }
        let Some((owner, owner_type, [dx, dy], [port_w, port_h])) = port else {
            return;
        };
        let (px, py, _) = exact_core::style_ir::literal::scroll_snap_type_axes(owner_type);
        let axis = |vertical: bool| -> (f32, f32, u32) {
            let mode = exact_core::style_ir::literal::scroll_snap_align_along(align, vertical);
            if mode == 0 {
                return (0., 0., 0);
            }
            let (lo, size, port) = if vertical {
                (dy, frame[3], port_h)
            } else {
                (dx, frame[2], port_w)
            };
            let hi = lo + size;
            let position = if size > port {
                lo
            } else {
                match mode {
                    1 => lo,
                    3 => (lo + hi - port) / 2.,
                    2 => hi - port,
                    _ => lo,
                }
            };
            (position, if size > port { hi - port } else { position }, 1)
        };
        let (x1, x2, xon) = axis(false);
        let (y1, y2, yon) = axis(true);
        let axes = u32::from(px) * xon | u32::from(py) * yon << 1;
        if axes != 0 {
            let row = exact_scene::SnapArea::new(node, owner, axes, x1, x2, y1, y2);
            exact_scene::SnapArea::of_mut(sides).insert(row.key(), (row, String::new()));
        }
    }
}
