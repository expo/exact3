//! Session-level accessors and lifecycle synchronization for compiled-once
//! `component_defs`/`component_uses` & `resources[].owner` (LLP 1210.002 D1/D2).
use super::*;
use crate::components::{
    ComponentRuntime, DeliveryVerdict, InstanceKey, OwnedRequest, ProvenanceChain,
};
use exact_plan::ComponentUsesId;

impl<const DATA: bool, const SELECT: u16> Session<DATA, SELECT> {
    /// Inspect the frame-scoped component runtime, if this plan has `component_defs`.
    pub fn components(&self) -> Option<&ComponentRuntime> {
        self.state.as_ref()?.components.as_ref()
    }

    /// Mutably access the frame-scoped component runtime.
    pub fn components_mut(&mut self) -> Option<&mut ComponentRuntime> {
        self.state.as_mut()?.components.as_mut()
    }

    /// Per-use P19 provenance chain (`call_site_span` + `def_span`) for a mounted use.
    pub fn component_provenance(&self, use_id: ComponentUsesId) -> Option<&ProvenanceChain> {
        self.components()?.provenance_for_use(use_id)
    }

    /// Tickets cancelled by the most recent route/component retirement sync.
    pub fn last_cancelled_tickets(&self) -> &[u64] {
        self.state
            .as_ref()
            .map_or(&[], |s| s.last_cancelled_tickets.as_slice())
    }

    /// Dispatch a component-local action on `key`, updating ONLY that instance.
    pub fn dispatch_component(
        &mut self,
        key: &InstanceKey,
        action: ActionsId,
        params: &[Value],
    ) -> Result<(), Trap> {
        let state = self.state.as_mut().ok_or(Trap::NoResult)?;
        let mut runtime = state.components.take().ok_or(Trap::NoResult)?;
        let changes = BTreeMap::new();
        let res = {
            let mut outer = Image::<DATA>::new(state, &changes);
            runtime.dispatch(&self.plan, key, action, params, &mut outer)
        };
        state.components = Some(runtime);
        res
    }

    /// Dispatch a component-local UI event on `key` (optionally scoped by `test_id`).
    pub fn dispatch_component_event(
        &mut self,
        key: &InstanceKey,
        test_id: Option<&str>,
        event: EventKind,
        payload: Option<Value>,
    ) -> Result<bool, Trap> {
        let state = self.state.as_mut().ok_or(Trap::NoResult)?;
        let mut runtime = state.components.take().ok_or(Trap::NoResult)?;
        let changes = BTreeMap::new();
        let res = {
            let mut outer = Image::<DATA>::new(state, &changes);
            runtime.dispatch_event(&self.plan, key, test_id, event, payload, &mut outer)
        };
        state.components = Some(runtime);
        res
    }

    /// Drain newly issued requests from component-owned resources (`resources[].owner`).
    pub fn take_owned_requests(&mut self) -> Vec<OwnedRequest> {
        self.state
            .as_mut()
            .and_then(|s| s.components.as_mut())
            .map_or_else(Vec::new, ComponentRuntime::take_requests)
    }

    /// Deliver a reply for an owned component resource ticket.
    /// Returns `DeliveryVerdict::OwnerGone` if the owning component/visit was retired.
    pub fn deliver_owned_reply(
        &mut self,
        ticket: u64,
        outcome: Result<Value, String>,
    ) -> Result<DeliveryVerdict, Trap> {
        let state = self.state.as_mut().ok_or(Trap::NoResult)?;
        let mut runtime = state.components.take().ok_or(Trap::NoResult)?;
        let changes = BTreeMap::new();
        let res = {
            let mut outer = Image::<DATA>::new(state, &changes);
            runtime.deliver_reply(&self.plan, ticket, outcome, &mut outer)
        };
        state.components = Some(runtime);
        res
    }

    /// Reconcile route-gated component instances against the settled router slot.
    pub(super) fn sync_route_components_after_commit(&mut self) {
        let Some(router_slot) = self.plan.router else {
            return;
        };
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let Some(mut runtime) = state.components.take() else {
            return;
        };
        let router = state.routes.as_ref().and_then(|routes| {
            let val = &state.graph.slots.get(router_slot.0 as usize)?.value;
            routes.router(val)
        });
        let cancelled = if let Some(router) = router {
            let changes = BTreeMap::new();
            let mut outer = Image::<DATA>::new(state, &changes);
            runtime
                .sync_route_uses(&self.plan, &router, &mut outer)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        state.last_cancelled_tickets = cancelled;
        state.components = Some(runtime);
    }
}
