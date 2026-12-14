//! Apple timings are resolved once per plan and gated per mounted row. Dynamic scale, opacity and
//! dimensions continue to come from the mounted row, including in keyed lists.
use crate::sites::{enclosing, literal_prop};
use exact_motion::{Easing, Property, TimingFunction, Transition, TransitionProperty, Transitions};
use exact_plan::{BindingKind, BindingsRow, EventKind, NodesId, NodesRow, Opcode, Plan, StrId};
use exact_scene::TransitionTiming;
use exact_schema::{PropId, StyleId};
use std::collections::BTreeMap;

/// Active policies, sorted by declaration, including drag handles and their targets.
pub type Policies = Box<[(u32, Presentation)]>;

#[derive(Debug, Default, Clone, Copy)]
pub struct Presentation {
    pub continuous: bool,
    /// A local selection boundary. Unspecified children inherit from their owner.
    pub selection: Option<bool>,
    pub rotation: Option<([f32; 3], f32)>,
    /// Low two bits select auto, none, pan-x or pan-y. Bits 2 and 3
    /// request incremental pan deltas and the matching release velocity.
    pub touch: u32,
    /// Bits 0..3 select scale, opacity, translate and height respectively.
    /// Bit 5 binds translation to a scale pivot instead of a separate transition.
    pub transitions: u32,
    pub timing: [TransitionTiming; 4],
    /// Bit 4 governs the box independently of CSS property transitions.
    pub layout: TransitionTiming,
    /// Bit 6 animates the native layer that paints the background.
    pub background: TransitionTiming,
    /// A handle carries the distance to its ancestor, never a global id.
    pub depth: u32,
    pub photo: bool,
    pub target: bool,
}

pub fn hears_pan(plan: &Plan) -> bool {
    plan.handlers.iter().any(|h| h.event == EventKind::Pan)
}

pub fn selects(b: &BindingsRow) -> bool {
    match b.kind {
        BindingKind::Prop => matches!(
            PropId::from_wire(b.id),
            Some(PropId::HeightDragFor | PropId::TransformDragFor)
        ),
        BindingKind::Style => matches!(
            StyleId::from_bit(b.id.into()),
            Some(
                StyleId::CornerShape
                    | StyleId::TouchAction
                    | StyleId::Transition
                    | StyleId::LayoutTransition
                    | StyleId::Rotate
                    | StyleId::RotateAxis
                    | StyleId::TransformOrigin
            )
        ),
    }
}

impl Presentation {
    /// The gesture presenter owns an affine transform and accepts rotation around z.
    pub fn planar_rotation(self) -> Option<f32> {
        let ([x, y, z], angle) = self.rotation?;
        if x != 0. || y != 0. {
            return None;
        }
        Some(if z < 0. { -angle } else { angle })
    }

    pub fn styled(self) -> bool {
        self.rotation.is_some_and(|(_, degrees)| degrees != 0.)
            || self.continuous
            || self.touch != 0
            || self.transitions != 0
            || self.target
    }

    fn timing(row: &Transition) -> Option<TransitionTiming> {
        let mut t = TransitionTiming {
            duration: row.duration as f32,
            delay: row.delay as f32,
            ..Default::default()
        };
        if !t.delay.is_finite() || !t.duration.is_finite() {
            return None;
        }
        t.curve = match row.timing {
            TimingFunction::Easing(Easing::Linear) => 0,
            TimingFunction::Easing(Easing::Ease) => 1,
            TimingFunction::Easing(Easing::EaseIn) => 2,
            TimingFunction::Easing(Easing::EaseOut) => 3,
            TimingFunction::Easing(Easing::EaseInOut) => 4,
            TimingFunction::Easing(Easing::CubicBezier { x1, y1, x2, y2 }) => {
                [t.x1, t.y1, t.x2, t.y2] = [x1, y1, x2, y2].map(|n| n as f32);
                if !t.y1.is_finite() || !t.y2.is_finite() {
                    return None;
                }
                6
            }
            TimingFunction::Spring(spring) => {
                t.stiffness = spring.stiffness as f32;
                t.damping = spring.damping as f32;
                t.mass = spring.mass as f32;
                if !t.stiffness.is_finite()
                    || t.stiffness <= 0.0
                    || !t.damping.is_finite()
                    || !t.mass.is_finite()
                    || t.mass <= 0.0
                {
                    return None;
                }
                t.duration = spring.settle_time(1., 0.) as f32;
                5
            }
            _ => return None,
        };
        Some(t)
    }

    fn transition(&mut self, text: &str, layout: bool) -> Option<()> {
        let rows = Transitions::parse(text).ok()?;
        if layout {
            self.transitions &= !16;
            if let Some(row) = rows.matching(Property::Layout) {
                self.layout = Self::timing(row)?;
                self.transitions |= 16;
            }
            return Some(());
        }
        self.transitions &= 16;
        for row in &rows.0 {
            let slot = match row.property {
                TransitionProperty::Property(Property::Scale) => 0,
                TransitionProperty::Property(Property::Opacity) => 1,
                TransitionProperty::Property(Property::Translate) => 2,
                TransitionProperty::Property(Property::Height) => 3,
                TransitionProperty::Property(Property::BackgroundColor) => {
                    self.background = Self::timing(row)?;
                    self.transitions |= 64;
                    continue;
                }
                _ => return None,
            };
            // As in Transitions::matching, the last declaration for a property wins.
            self.timing[slot] = Self::timing(row)?;
            self.transitions |= 1 << slot;
        }
        Some(())
    }

    fn style(&mut self, plan: &Plan, b: &BindingsRow) -> Option<()> {
        let id = StyleId::from_bit(b.id.into())?;
        if matches!(id, StyleId::Rotate | StyleId::RotateAxis) {
            let rotation = match crate::code::Scan::default()
                .literal(plan.code(b.expr))
                .ok()?
            {
                crate::code::Value::Str(id) => exact_schema::rotation::parse(plan.str(id))?,
                crate::code::Value::Number(n) if (n as f32).is_finite() => ([0., 0., 1.], n as f32),
                _ => return None,
            };
            self.rotation = Some(rotation);
            return Some(());
        }
        if matches!(id, StyleId::Transition | StyleId::LayoutTransition)
            && crate::direct(plan.code(b.expr), Opcode::Str).is_none()
        {
            // Compile one timing list per declaration. Each mounted instance
            // chooses between the list and none without parsing on a drag.
            let mut list = None;
            crate::code::guarded_values::<{ u32::MAX }>(plan, b, |value| {
                let text = value.as_str()?.trim();
                if text != "none" {
                    if list.as_deref().is_some_and(|old| old != text) {
                        return None;
                    }
                    list = Some(text.to_owned());
                }
                Some(())
            })?;
            return self.transition(
                list.as_deref().unwrap_or("none"),
                id == StyleId::LayoutTransition,
            );
        }
        let text = plan.str(StrId(crate::direct(plan.code(b.expr), Opcode::Str)?));
        match id {
            StyleId::TouchAction => {
                self.touch = match text {
                    "auto" => 0,
                    "none" => 1,
                    "pan-x" => 2,
                    "pan-y" => 3,
                    _ => return None,
                }
            }
            StyleId::CornerShape => {
                self.continuous = match text {
                    "squircle" | "-exact-continuous" => true,
                    "round" => false,
                    _ => return None,
                }
            }
            StyleId::Transition | StyleId::LayoutTransition => {
                return self.transition(text, id == StyleId::LayoutTransition)
            }
            _ => return None,
        }
        Some(())
    }
}

pub fn carries(plan: &Plan, binding: &BindingsRow) -> bool {
    binding.kind == BindingKind::Style
        && (binding.id == StyleId::Scale as u16
            || (selects(binding) && Presentation::default().style(plan, binding).is_some()))
}

fn layout_policy(plan: &Plan, binding: &BindingsRow) -> Option<Presentation> {
    if binding.kind != BindingKind::Style || binding.id != StyleId::LayoutTransition as u16 {
        return None;
    }
    let mut policy = Presentation::default();
    policy.style(plan, binding)?;
    Some(policy)
}

/// A layout declaration that can move a box selects the Android presenter.
pub fn uses_layout_motion(plan: &Plan) -> bool {
    plan.bindings
        .iter()
        .any(|b| layout_policy(plan, &b).is_some_and(|p| p.transitions & 16 != 0))
}

pub(crate) fn android_motion_refusal(
    plan: &Plan,
    b: &BindingsRow,
    painted_leaf: bool,
) -> Option<&'static str> {
    if b.kind != BindingKind::Style {
        return None;
    }
    let style = StyleId::from_bit(b.id.into())?;
    match style {
        StyleId::LayoutTransition => layout_policy(plan, b)
            .is_none_or(|p| !painted_leaf && p.transitions & 16 != 0)
            .then_some("value.style.layout_transition"),
        StyleId::Rotate | StyleId::RotateAxis => {
            if planar_rotation(plan, b).is_some_and(|angle| angle % 360. == 0. || painted_leaf) {
                return None;
            }
            Some(if style == StyleId::Rotate {
                "value.style.rotate"
            } else {
                "value.style.rotate_axis"
            })
        }
        _ => None,
    }
}

/// AppKit plays layout, scale, opacity, translation and background color on native layers.
pub(crate) fn appkit_transition(plan: &Plan, binding: &BindingsRow) -> bool {
    let mut policy = Presentation::default();
    policy.style(plan, binding).is_some() && policy.transitions & !(64 | 16 | 0b111) == 0
}

/// Signed degrees that an affine presenter can apply around the z axis.
pub fn planar_rotation(plan: &Plan, binding: &BindingsRow) -> Option<f32> {
    if binding.kind != BindingKind::Style
        || !matches!(
            StyleId::from_bit(binding.id.into()),
            Some(StyleId::Rotate | StyleId::RotateAxis)
        )
    {
        return None;
    }
    let mut policy = Presentation::default();
    policy.style(plan, binding)?;
    policy.planar_rotation()
}

fn drag(plan: &Plan, handle: NodesId, photo: bool) -> Option<(NodesId, u32)> {
    let node = plan.node(handle);
    let prop = if photo {
        PropId::TransformDragFor
    } else {
        PropId::HeightDragFor
    };
    let name = literal_prop(plan, &node, prop)?;
    let hears = |kind| node.handlers.iter().any(|h| plan.handler(h).event == kind);
    if !(if photo {
        hears(EventKind::Transformrelease) && hears(EventKind::Transformgeometry)
    } else {
        hears(EventKind::Heightrelease)
    }) {
        return None;
    }
    let mut parent = handle;
    let mut found = None;
    for depth in 1..=plan.nodes.len() as u32 {
        let Some(id) = enclosing(plan, parent) else {
            break;
        };
        parent = id;
        if literal_prop(plan, &plan.node(id), PropId::Id) == Some(name) {
            if found.is_some() || (photo && enclosing(plan, id).is_none()) {
                return None;
            }
            found = Some((id, depth));
        }
    }
    found
}

/// A missing, ambiguous or computed target must not leave an inert handle.
pub fn invalid_handles(plan: &Plan) -> impl Iterator<Item = (u32, &'static str)> + '_ {
    plan.nodes.iter().enumerate().filter_map(|(i, node)| {
        let prop = |id: PropId| {
            node.bindings
                .iter()
                .map(|b| plan.binding(b))
                .any(|b| b.kind == BindingKind::Prop && b.id == id as u16)
        };
        let photo = prop(PropId::TransformDragFor);
        let sheet = prop(PropId::HeightDragFor);
        let geometry = node
            .handlers
            .iter()
            .any(|h| plan.handler(h).event == EventKind::Transformgeometry);
        if !photo && !sheet && !geometry {
            return None;
        }
        let handle = NodesId(i as u32);
        if photo == sheet || photo != geometry || drag(plan, handle, photo).is_none() {
            return Some((
                handle.0,
                if photo || geometry {
                    "transformDragFor"
                } else {
                    "heightDragFor"
                },
            ));
        }
        None
    })
}

pub fn resolve(plan: &Plan) -> Policies {
    let mut rows = BTreeMap::<u32, Presentation>::new();
    let selection = crate::uses_selection_group(plan);
    for (i, node) in plan.nodes.iter().enumerate() {
        let mut row = Presentation::default();
        for b in node
            .bindings
            .iter()
            .map(|id| plan.binding(id))
            .filter(selects)
        {
            if b.kind == BindingKind::Style {
                row.style(plan, &b);
            } else {
                let photo = b.id == PropId::TransformDragFor as u16;
                if let Some((target, depth)) = drag(plan, NodesId(i as u32), photo) {
                    rows.entry(target.0).or_default().target = true;
                    row.depth = depth;
                    row.photo = photo;
                }
            }
        }
        let hears = |event| {
            node.handlers
                .iter()
                .any(|id| plan.handler(id).event == event)
        };
        if hears(EventKind::Pan) {
            row.touch |= 4;
            if hears(EventKind::Panrelease) {
                row.touch |= 8;
            }
            if hears(EventKind::Pancancel) {
                row.touch |= 16;
            }
        }
        if selection {
            row.selection = crate::style_selection::selection_boundary(plan, &node);
        }
        if row.styled() || row.depth != 0 || row.selection.is_some() {
            let entry = rows.entry(i as u32).or_default();
            row.target = entry.target;
            *entry = row;
        }
    }
    rows.into_iter().collect()
}

/// A scale uses the translation channel to keep its pivot still. A separately
/// authored translation or gesture must retain its own timing and position.
pub fn scale_origin(plan: &Plan, node: &NodesRow, b: &BindingsRow) -> bool {
    b.kind == BindingKind::Style
        && b.id == StyleId::TransformOrigin as u16
        && crate::direct(plan.code(b.expr), Opcode::Str).is_some()
        && !has_gesture(plan, node)
        && !node
            .bindings
            .iter()
            .map(|id| plan.binding(id))
            .any(|binding| {
                binding.kind == BindingKind::Style
                    && matches!(
                        StyleId::from_bit(binding.id.into()),
                        Some(
                            StyleId::Translate
                                | StyleId::TranslatePercent
                                | StyleId::TranslateZ
                                | StyleId::Rotate
                                | StyleId::RotateAxis
                                | StyleId::LayoutTransition
                        )
                    )
            })
}

pub fn has_gesture(plan: &Plan, node: &NodesRow) -> bool {
    node.bindings.iter().map(|id| plan.binding(id)).any(|b| {
        b.kind == BindingKind::Prop
            && b.id == exact_schema::PropId::Dataset as u16
            && gesture_dataset(plan, b.expr)
    })
}

// Dataset keys are unconditional literals. Follow one path through each value
// expression and track which stack entries still hold the reserved literal.
fn gesture_dataset(plan: &Plan, code: exact_plan::Code) -> bool {
    use exact_plan::{bytecode::instructions, Opcode as Op, Stdlib, TypesId};
    let mut stack = Vec::new();
    let mut next = 0;
    for instruction in instructions(plan.code(code)) {
        let Ok(op) = instruction else { return false };
        if op.pc < next {
            continue;
        }
        let id = op.args[0] as usize;
        let pop = match op.op {
            Op::NativeProps => {
                return stack.len() == 2 * id && stack.iter().step_by(2).any(|&key| key)
            }
            Op::Jump | Op::Map | Op::Filter => {
                next = id;
                continue;
            }
            Op::JumpIfNone
            | Op::DropLocal
            | Op::Some
            | Op::Unwrap
            | Op::Field
            | Op::Neg
            | Op::Not => continue,
            Op::JumpIfFalse | Op::Pop | Op::BindLocal => {
                stack.pop();
                continue;
            }
            Op::Call => {
                let Some(f) = Stdlib::from_wire(id as u8) else {
                    return false;
                };
                f.arity()
            }
            Op::List => id,
            Op::Record => plan.type_(TypesId(id as u32)).fields.len as usize,
            Op::Add
            | Op::Sub
            | Op::Mul
            | Op::Div
            | Op::Rem
            | Op::Eq
            | Op::Ne
            | Op::Lt
            | Op::Le
            | Op::Gt
            | Op::Ge
            | Op::Concat => 2,
            Op::Return
            | Op::Send
            | Op::Command
            | Op::StoreSlot
            | Op::Refresh
            | Op::MoreResource
            | Op::RetryResource => return false,
            Op::Number
            | Op::Bool
            | Op::Str
            | Op::None
            | Op::Unit
            | Op::LoadSlot
            | Op::LoadDerive
            | Op::LoadResource
            | Op::LoadParam
            | Op::LoadItem
            | Op::LoadIndex
            | Op::LoadBound
            | Op::LoadLocal
            | Op::PendingResource
            | Op::FailedResource
            | Op::CurrentResource
            | Op::FailureResource
            | Op::HasMoreResource
            | Op::CappedResource
            | Op::PendingMoreResource
            | Op::FailedMoreResource
            | Op::FailureMoreResource
            | Op::PendingMutation
            | Op::FailedMutation
            | Op::FailureMutation => 0,
        };
        let Some(start) = stack.len().checked_sub(pop) else {
            return false;
        };
        stack.truncate(start);
        stack.push(op.op == Op::Str && plan.str(StrId(id as u32)) == "exact-gesture");
    }
    false
}
