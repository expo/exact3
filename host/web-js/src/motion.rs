//! The kernel's motion seam, as the compiler writes it (rt.js `mo`): which
//! nodes the motion engine follows, and what it is told about each.

use super::{value_js, Em};
use crate::code::Scope;
use crate::style;
use exact_kernel::{PropId, StyleId};
use exact_plan::{BindingKind, EventKind, NodesId, Opcode, StrId, Value};
use std::fmt::Write as _;

impl Em<'_> {
    /// The runtime function that registers node `i` with presence, if any. A bound
    /// exit takes `px`, which keeps its value from the start of each commit and
    /// loads presence even when the first value is `none`; another node with a
    /// declaration that `rows::presence_decls` moves inline (`declares`) takes `pr`.
    pub(super) fn presence_registration(&self, i: u32, declares: bool) -> Option<&'static str> {
        let bound_exit = self
            .plan
            .node(NodesId(i))
            .bindings
            .iter()
            .map(|b| self.plan.binding(b))
            .any(|b| {
                b.kind == BindingKind::Style
                    && b.id == StyleId::ExitAnimation as u16
                    && style::literal(self.plan, self.plan.code(b.expr)).is_none()
                    && crate::presence::exit_animations(self.plan, self.plan.code(b.expr), false)
                        .held
                        .values()
                        .any(Option::is_some)
            });
        if bound_exit {
            Some("px")
        } else {
            declares.then_some("pr")
        }
    }

    /// Hands the runtime the probes through which each commit reads bound exits
    /// and layout transitions (presence-bindings.js), before the first commit
    /// builds the view: only a plan that binds one links them.
    pub(super) fn presence_bindings(&mut self, body: &mut String) {
        if ["px", "lt"]
            .iter()
            .any(|name| self.uses.names.contains(*name))
        {
            let install = self.uses.rt("usePresenceBindings");
            let probes = self.uses.rt("presenceUse");
            let _ = write!(body, "{install}({probes}());");
        }
    }

    /// Whether the motion engine follows node `i`: one a swipe holds, a
    /// swipe's indicator, one whose `transition` can be a spring (css.rs
    /// leaves springs to the engine), a transform drag's target, or a drag
    /// timeline's source.
    pub(crate) fn is_motion_node(&self, i: u32) -> bool {
        let plan = self.plan;
        let row = &plan.node(NodesId(i));
        let binding = |id: u16, kind: BindingKind| {
            row.bindings
                .iter()
                .map(|b| plan.binding(b))
                .find(|b| b.kind == kind && b.id == id)
        };
        let swiped = row.handlers.iter().any(|h| {
            matches!(
                plan.handler(h).event,
                EventKind::Swiperight | EventKind::Swipeleft
            )
        });
        let indicator =
            binding(PropId::SwipeIndicator as u16, BindingKind::Prop).is_some_and(|b| {
                !matches!(
                    style::literal(plan, plan.code(b.expr)),
                    Some(Value::Bool(false))
                )
            });
        let spring = binding(StyleId::Transition as u16, BindingKind::Style).is_some_and(|b| {
            match style::literal(plan, plan.code(b.expr)) {
                Some(v) => v.as_str().is_some_and(|t| t.contains("spring")),
                None => style::can_be(plan, plan.code(b.expr), &|v| v.contains("spring")),
            }
        });
        let target = self.transforms.contains(&i);
        // A drag timeline's source: the motion piece resolves the plan's
        // timeline names (motion-glue.js `followTimelines`, LLP 1057.003 D5).
        let source = binding(StyleId::DragTimeline as u16, BindingKind::Style).is_some();
        let gesture = self.gesture_dsl(i).is_some();
        swiped || indicator || spring || target || source || gesture
    }

    /// Extracts the compile-time validated `gesture="..."` DSL string from a
    /// node's `PropId::Dataset` binding (`"exact-gesture"`, `LLP 1215.002` D1/D3).
    pub(crate) fn gesture_dsl(&self, i: u32) -> Option<String> {
        let plan = self.plan;
        let row = &plan.node(NodesId(i));
        let b = row
            .bindings
            .iter()
            .map(|b| plan.binding(b))
            .find(|b| b.kind == BindingKind::Prop && b.id == PropId::Dataset as u16)?;
        let code = plan.read_code(plan.code(b.expr)).0;
        let ins: Vec<_> = exact_plan::bytecode::instructions(code)
            .collect::<Result<_, _>>()
            .ok()?;
        if ins.len() < 4 || ins.last()?.op != Opcode::Return {
            return None;
        }
        let np = &ins[ins.len() - 2];
        if np.op != Opcode::NativeProps {
            return None;
        }
        let pairs = np.args[0] as usize;
        let all_literal = ins.len() == pairs * 2 + 2;
        let body = &ins[..ins.len() - 2];
        for k in 0..body.len().saturating_sub(1) {
            if body[k].op != Opcode::Str || body[k + 1].op != Opcode::Str {
                continue;
            }
            let key = plan.str(StrId(body[k].args[0] as u32));
            if key != "exact-gesture" {
                continue;
            }
            let is_key_pos = if all_literal {
                k % 2 == 0
            } else {
                k == 0 || body[k - 1].op != Opcode::Str || (k >= 2 && body[k - 2].op == Opcode::Str)
            };
            if is_key_pos {
                return Some(plan.str(StrId(body[k + 1].args[0] as u32)).to_string());
            }
        }
        None
    }

    /// A node the motion engine follows (rt.js `mo`, the kernel's motion
    /// seam): one a swipe holds, a swipe's indicator, or one whose
    /// `transition` can be a spring (css.rs leaves springs to the engine).
    pub(crate) fn motion_node(&mut self, i: u32, e: &str, scope: &Scope) -> Result<(), String> {
        if !self.is_motion_node(i) {
            return Ok(());
        }
        let plan = self.plan;
        let row = &plan.node(NodesId(i));
        let binding = |id: u16, kind: BindingKind| {
            row.bindings
                .iter()
                .map(|b| plan.binding(b))
                .find(|b| b.kind == kind && b.id == id)
        };
        self.motion = true;
        let mut values = Vec::new();
        for (id, initial) in [
            (StyleId::Translate, "0"),
            (StyleId::Scale, "1"),
            (StyleId::Rotate, "0"),
            (StyleId::Opacity, "1"),
            (StyleId::Transition, "\"\""),
            (StyleId::TranslateVelocity, "null"),
        ] {
            values.push(match binding(id as u16, BindingKind::Style) {
                None => initial.to_string(),
                Some(b) => match style::literal(plan, plan.code(b.expr)) {
                    Some(v) => value_js(&v),
                    None => format!("(({})()??{initial})", self.bound(i, e, &b, scope)?),
                },
            });
        }
        let mo = self.uses.rt("mo");
        let _ = write!(self.out, "{mo}({e},()=>[{}]);", values.join(","));
        if let Some(dsl) = self.gesture_dsl(i) {
            let on_gesture = self.uses.rt("onGesture");
            let spec = serde_json::to_string(&dsl).unwrap();
            let _ = write!(self.out, "{on_gesture}({e},{spec});");
        }
        Ok(())
    }

    /// Possible owners need their authored motion values registered before a
    /// drag starts. The live binding is resolved from the DOM after each commit;
    /// only a literal mismatch can rule an ancestor out here.
    pub(super) fn drag_targets(&self, prop: PropId) -> std::collections::BTreeSet<u32> {
        let plan = self.plan;
        let binding = |i: u32, prop: PropId| {
            plan.node(NodesId(i))
                .bindings
                .iter()
                .map(|b| plan.binding(b))
                .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
        };
        let mut out = std::collections::BTreeSet::new();
        for i in 0..plan.nodes.len() as u32 {
            let Some(b) = binding(i, prop) else {
                continue;
            };
            let name = style::literal(plan, plan.code(b.expr));
            if name
                .as_ref()
                .is_some_and(|v| v.as_str().is_none_or(str::is_empty))
            {
                continue;
            }
            let mut at = self.parent_of(i);
            while let Some(p) = at {
                if let Some(id) = binding(p, PropId::Id) {
                    let id = style::literal(plan, plan.code(id.expr));
                    let possible = match (&name, &id) {
                        (_, Some(id)) if id.as_str().is_none_or(str::is_empty) => false,
                        (Some(name), Some(id)) => name.as_str() == id.as_str(),
                        _ => true,
                    };
                    if possible {
                        out.insert(p);
                    }
                }
                at = self.parent_of(p);
            }
        }
        out
    }

    pub(super) fn reorder_handle(&self, i: u32) -> bool {
        let plan = self.plan;
        plan.node(NodesId(i))
            .bindings
            .iter()
            .map(|b| plan.binding(b))
            .any(|b| b.kind == BindingKind::Prop && b.id == PropId::ReorderFor as u16)
    }

    /// Whether node `i` declares a `gesture="..."` DSL program that binds `Property::Height`
    /// (`height-drag(...)` or `detents(height, ...)`), requiring `mh(...)` observation.
    fn gesture_binds_height(&self, i: u32) -> bool {
        let Some(dsl) = self.gesture_dsl(i) else {
            return false;
        };
        exact_motion::gesture::parse_gesture_dsl(&dsl).is_ok_and(|spec| {
            spec.clauses.iter().any(|c| {
                matches!(
                    c,
                    exact_motion::gesture::GestureClause::Program(
                        exact_motion::gesture::GestureProgram::Single(s)
                    ) if s.property == exact_motion::Property::Height
                )
            })
        })
    }

    /// A height drag's owner (rt.js `mh`): its numeric height and its
    /// `transition`, which a released drag springs by.
    pub(crate) fn height_owner(&mut self, i: u32, e: &str, scope: &Scope) -> Result<(), String> {
        if !self.heights.contains(&i) && !self.gesture_binds_height(i) {
            return Ok(());
        }
        self.motion = true;
        let plan = self.plan;
        let mut values = Vec::new();
        for (id, initial) in [(StyleId::Height, "null"), (StyleId::Transition, "\"\"")] {
            let b = plan
                .node(NodesId(i))
                .bindings
                .iter()
                .map(|b| plan.binding(b))
                .find(|b| b.kind == BindingKind::Style && b.id == id as u16);
            values.push(match b {
                None => initial.to_string(),
                Some(b) => match style::literal(plan, plan.code(b.expr)) {
                    Some(v) => value_js(&v),
                    None => format!("(({})()??{initial})", self.bound(i, e, &b, scope)?),
                },
            });
        }
        let mh = self.uses.rt("mh");
        let _ = write!(self.out, "{mh}({e},()=>[{}]);", values.join(","));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn gesture_attribute_auto_wires_on_gesture_and_motion_observation() {
        let with_gesture = "component App\n  view\n    column gesture=\"detents(translate, 0, 300, 600, scroll=yield)\"\n      text \"sheet\"\n";
        let js = crate::emit::emit(&contract::compile(with_gesture).unwrap(), false, false)
            .unwrap()
            .js;
        assert!(js.contains("onGesture("), "expected onGesture call: {js}");
        assert!(
            js.contains("detents(translate, 0, 300, 600, scroll=yield)"),
            "expected gesture DSL literal: {js}"
        );
        assert!(js.contains("mo("), "expected mo() observation: {js}");

        // Zero-cost P9: plain page without gesture emits neither onGesture nor mo.
        let plain = "component App\n  view\n    text \"hello\"\n";
        let plain_js = crate::emit::emit(&contract::compile(plain).unwrap(), false, false)
            .unwrap()
            .js;
        assert!(!plain_js.contains("onGesture"), "{plain_js}");
        assert!(!plain_js.contains("mo("), "{plain_js}");

        // Negative case: a user `data-*` value literally equal to `"exact-gesture"`
        // must NOT trigger false-positive gesture wiring.
        let decoy = "component App\n  view\n    column data-a=\"exact-gesture\" data-b=\"other\"\n      text \"ok\"\n";
        let decoy_js = crate::emit::emit(&contract::compile(decoy).unwrap(), false, false)
            .unwrap()
            .js;
        assert!(!decoy_js.contains("onGesture"), "{decoy_js}");
    }

    #[test]
    fn gesture_commit_handlers_and_height_binding_emit_cleanly() {
        let sheet = "component App\n  state d = 0\n  state h = 320\n  action snap(target, velocity)\n    d = target\n  action onH(height, velocity)\n    h = height\n  view\n    column\n      column gesture=\"detents(translate, 0, 300, 600)\" detentrelease=snap\n        text \"translate sheet\"\n      column gesture=\"detents(height, 120, 320, 520)\" heightrelease=onH height=320\n        text \"height sheet\"\n";
        let js = crate::emit::emit(&contract::compile(sheet).unwrap(), false, false)
            .unwrap()
            .js;
        assert!(js.contains("onGesture("), "expected onGesture: {js}");
        assert!(
            js.contains("onDetentRelease("),
            "expected onDetentRelease: {js}"
        );
        assert!(js.contains("onHeight("), "expected onHeight: {js}");
        assert!(
            js.contains("mh("),
            "expected mh() height observation for detents(height, ...): {js}"
        );
    }
}
