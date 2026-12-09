//! A virtualized list's options on the JS target, list.js's `vl`'s `o`.

use super::{style, value_js, Em};
use crate::code::{self, Scope};
use exact_kernel::{PropId, StyleId};
use exact_plan::{BindingKind, NodesId};
use exact_plan_analysis::row_deps::Input;
use std::fmt::Write as _;

impl Em<'_> {
    /// Whether node `i` is a virtualized list: a literal, as the JS target takes no dynamic one.
    pub(super) fn virtualized(&self, i: u32) -> Result<bool, String> {
        let plan = self.plan;
        let mut virtualized = false;
        for b in plan
            .node(NodesId(i))
            .bindings
            .iter()
            .map(|b| plan.binding(b))
        {
            if b.kind == BindingKind::Prop && b.id == PropId::Virtualized as u16 {
                match super::style::literal(plan, plan.code(b.expr)) {
                    Some(exact_plan::Value::Bool(v)) => virtualized = v,
                    _ => {
                        return Err(format!(
                            "node {i}: a dynamic `virtualized` is not in the JS target"
                        ))
                    }
                }
            }
        }
        Ok(virtualized)
    }

    /// Node `i`'s `scrollFollowEnd` on an ordinary scroller, `constant` or
    /// bound: follow.js's (LLP 1070.000 §15). A virtualized list's is list.js's.
    pub(super) fn end_follow(&mut self, i: u32, e: &str, constant: Option<&String>) {
        let bound = (self.plan.node(NodesId(i)).bindings.iter())
            .map(|b| self.plan.binding(b))
            .any(|b| b.kind == BindingKind::Prop && b.id == PropId::ScrollFollowEnd as u16);
        if !bound && constant.is_none() {
            return;
        }
        self.follow = true;
        if let Some(v) = constant {
            let p = self.uses.rt("P");
            let v = serde_json::to_string(v).unwrap();
            let _ = write!(self.out, "{p}({e},\"scrollFollowEnd\",()=>{v});");
        }
    }
    /// Read the same body inputs that invalidate native row measurements, outside the row.
    pub(super) fn row_inputs(&mut self, region: u32, scope: &Scope) -> Result<String, String> {
        let reads = self.answers.row_dependencies(region);
        let mut values = Vec::new();
        for input in reads.inputs {
            let value = match input {
                Input::Slot(i) if self.plan.slots[i].owner.is_none() => format!("s_{i}()"),
                Input::Slot(i) if scope.row_slots.contains(&i) => {
                    format!(
                        "{}[{i}]()",
                        scope.rows.as_ref().ok_or("missing outer row slots")?
                    )
                }
                Input::Slot(_) => continue,
                Input::Derive(i) => format!("d_{i}()"),
                Input::Resource(i) => format!("r_{i}()"),
                Input::PendingResource(i) => format!("r_{i}.p()"),
                Input::PendingMutation(i) => format!("[m_{i}.p(),m_{i}.e()]"),
                Input::FailedResource(i) => format!("r_{i}.e()"),
                Input::Clock => format!("{}()", self.uses.rt("x_performanceNow")),
            };
            values.push(value);
        }
        for (depth, frame) in scope.frames.iter().rev().enumerate() {
            if reads.outer_frames & (1 << depth.min(63)) != 0 {
                for getter in [&frame.item, &frame.index, &frame.bound]
                    .into_iter()
                    .flatten()
                {
                    values.push(format!("{getter}()"));
                }
            }
        }
        Ok(format!(
            "inputs:()=>[{}],opaque:{}",
            values.join(","),
            reads.opaque
        ))
    }

    /// What the runner reads when a virtualized list is created
    /// (`Collection::create`), evaluated there: its axis, its literal sizes,
    /// `scrollFollowEnd` (read again at each update),
    /// `scroll-start`, `scroll-restoration`, `reach-margin`, `keep-mounted`
    /// (read again at each update), its estimate and `column-gap` (both read
    /// again as they change), its edges' handlers, and its plan site.
    pub(super) fn list_options(
        &mut self,
        i: u32,
        scope: &Scope,
        edges: &[String; 2],
    ) -> Result<String, String> {
        let plan = self.plan;
        let (mut ph, mut pw) = (Vec::new(), Vec::new());
        let (mut x, mut est, mut follow, mut manual) = (
            "!1".to_string(),
            "void 0".to_string(),
            "0".to_string(),
            "!1".to_string(),
        );
        let mut init = "void 0".to_string();
        let mut at_end = "!1".to_string();
        let mut reach = "void 0".to_string();
        let mut keep = "void 0".to_string();
        let mut gap = "void 0".to_string();
        let bindings = plan.node(NodesId(i)).bindings;
        for b in bindings.iter().map(|b| plan.binding(b)) {
            let value = match style::literal(plan, plan.code(b.expr)) {
                Some(v) => value_js(&v),
                None => code::expression(
                    plan,
                    plan.code(b.expr),
                    &code::evaluation(
                        scope,
                        format!(
                            "site {i} list option {}",
                            match b.kind {
                                BindingKind::Prop => PropId::from_wire(b.id).map_or_else(
                                    || format!("prop {}", b.id),
                                    |p| p.name().to_string()
                                ),
                                BindingKind::Style => StyleId::from_bit(b.id as u32).map_or_else(
                                    || format!("style {}", b.id),
                                    |s| s.name().replace('_', "-")
                                ),
                            }
                        ),
                        true,
                    ),
                    &mut self.uses,
                )
                .map_err(|x| format!("node {i}: {x}"))?,
            };
            match b.kind {
                BindingKind::Style
                    if b.id == StyleId::Height as u16 || b.id == StyleId::MaxHeight as u16 =>
                {
                    ph.push(value)
                }
                BindingKind::Style
                    if b.id == StyleId::Width as u16 || b.id == StyleId::MaxWidth as u16 =>
                {
                    pw.push(value)
                }
                BindingKind::Style if b.id == StyleId::Display as u16 => {
                    x = format!("({value})===\"flex\"")
                }
                BindingKind::Prop
                    if b.id == PropId::EstimatedItemHeight as u16
                        || b.id == PropId::EstimatedItemWidth as u16 =>
                {
                    est = format!("()=>{value}")
                }
                BindingKind::Style if b.id == StyleId::ColumnGap as u16 => {
                    gap = format!("()=>{value}")
                }
                BindingKind::Prop if b.id == PropId::ScrollFollowEnd as u16 => {
                    follow = format!("()=>{value}")
                }
                BindingKind::Prop if b.id == PropId::InitialItemCount as u16 => init = value,
                BindingKind::Prop if b.id == PropId::ScrollStart as u16 => {
                    at_end = format!("({value})===\"end\"")
                }
                // @ref LLP 1145 D4 — a literal; list.js reads it as the runner does.
                BindingKind::Prop if b.id == PropId::ReachMargin as u16 => reach = value,
                // @ref LLP 1010 §6.11 — the keys of the rows it keeps mounted.
                BindingKind::Prop if b.id == PropId::KeepMounted as u16 => {
                    keep = format!("()=>{value}")
                }
                BindingKind::Prop if b.id == PropId::ScrollRestoration as u16 => {
                    manual = format!("({value})===\"manual\"")
                }
                _ => {}
            }
        }
        Ok(format!(
            "{{x:{x},ph:[{}],pw:[{}],est:{est},gap:{gap},init:{init},atEnd:{at_end},follow:{follow},manual:{manual},reach:{reach},keep:{keep},start:{},end:{},site:\"{i}\",animations:{}}}",
            ph.join(","),
            pw.join(","),
            edges[0],
            edges[1],
            !plan.keyframes.is_empty()
        ))
    }
}
