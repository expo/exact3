//! Mounted static sites, in publication order, and their format-6 event targets.
use crate::prelude::*;
use alloc::collections::BTreeMap;
use exact_core::SlotId;
use exact_core_eval::{Scope, Step, Trap};
use exact_plan::{ActionsId, EventKind, NodesId, Plan, StrId, Value};

#[derive(Default)]
pub struct Sites {
    pub names: exact_core::scene_names::Names,
    nodes: BTreeMap<SlotId, (NodesId, Option<StrId>)>,
    arguments: Vec<Vec<Step>>,
}

#[derive(Debug, PartialEq)]
pub enum EventError {
    UnknownTarget(SlotId),
    MissingHandler(EventKind),
    ControlPayload(String),
    Argument(Trap),
}

impl Sites {
    pub fn new(p: &Plan, lower: fn(&[u8]) -> Result<Vec<Step>, String>) -> Result<Self, String> {
        Ok(Self {
            arguments: p
                .args
                .iter()
                .map(|a| lower(p.code(a.expr)))
                .collect::<Result<_, _>>()?,
            ..Self::default()
        })
    }
    pub fn mount(
        &mut self,
        plan: &Plan,
        id: SlotId,
        row: NodesId,
        control: Option<StrId>,
    ) -> Result<(), exact_core::CoreFault> {
        self.names.show(id, false)?;
        let control = control.filter(|id| {
            "select checkbox radio file range date time datetime-local"
                .split_ascii_whitespace()
                .any(|t| plan.str(*id).eq_ignore_ascii_case(t))
        });
        self.nodes.insert(id, (row, control));
        Ok(())
    }
    pub fn handler(
        &self,
        p: &Plan,
        target: SlotId,
        occurrence: Option<NodesId>,
        kind: EventKind,
    ) -> Result<exact_plan::HandlersRow, EventError> {
        let row = occurrence
            .or_else(|| self.nodes.get(&target).map(|n| n.0))
            .ok_or(EventError::UnknownTarget(target))?;
        p.node(row)
            .handlers
            .iter()
            .map(|id| p.handler(id))
            .find(|h| h.event == kind)
            .cloned()
            .ok_or(EventError::MissingHandler(kind))
    }
    pub fn invocation(
        &self,
        p: &Plan,
        target: SlotId,
        occurrence: Option<NodesId>,
        kind: EventKind,
        payload: Option<Value>,
        scope: &mut dyn Scope,
        run: Option<fn(&[Step], &Plan, &mut dyn Scope) -> Result<Value, Trap>>,
    ) -> Result<(ActionsId, Vec<Value>), EventError> {
        let handler = self.handler(p, target, occurrence, kind)?;
        if let Some(control) = self
            .nodes
            .get(&target)
            .and_then(|n| n.1)
            .filter(|_| payload.is_some())
        {
            return Err(EventError::ControlPayload(p.str(control).into()));
        }
        let run = run.ok_or(EventError::Argument(Trap::Malformed { pc: 0 }))?;
        let mut params = handler
            .args
            .iter()
            .map(|id| run(&self.arguments[id.0 as usize], p, scope))
            .collect::<Result<Vec<_>, _>>()
            .map_err(EventError::Argument)?;
        // A navigate handler passes the location only when its action takes one.
        // A scroll handler receives `[x, y, ScrollEvent]` truncated to its action arity.
        let takes = p
            .actions
            .get(handler.action.0 as usize)
            .map_or(0, |a| a.params.len);
        if kind == EventKind::Scroll {
            if let Some(Value::List(items)) = payload {
                let want = (takes as usize).saturating_sub(params.len());
                params.extend(items.iter().take(want).cloned());
            }
        } else if kind != EventKind::Navigate || params.len() < takes as usize {
            params.extend(payload);
        }
        Ok((handler.action, params))
    }
}
