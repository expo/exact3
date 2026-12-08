use super::PlanBuilder;
use crate::generated::*;
use crate::value::Value;
use crate::view::SitePlacement;
use crate::Code;

impl PlanBuilder {
    /// A derive.
    pub fn derive(&mut self, name: &str, ty: TypesId, body: Code) -> DerivesId {
        let name = self.str(name);
        self.plan.derives.push(DerivesRow {
            name,
            ty,
            body,
            owner: None,
            unsettled: false,
            kind: crate::DeriveKind::Ordinary,
        });
        DerivesId(self.plan.derives.len() as u32 - 1)
    }

    /// Mark an executable derive row that evaluates at each read in its owner's frame.
    pub fn set_derive_unsettled(&mut self, id: DerivesId, owner: Option<ArmsId>) {
        let row = &mut self.plan.derives[id.0 as usize];
        row.unsettled = true;
        row.owner = owner;
    }

    /// Tag a derive row's explicit semantic kind (`LLP 1228.002` D1).
    pub fn set_derive_kind(&mut self, id: DerivesId, kind: crate::DeriveKind) {
        self.plan.derives[id.0 as usize].kind = kind;
    }

    /// A resource: a data source name, argument expressions, its shape, and
    /// an optional compiled initial value. With non-empty arguments, also call
    /// `set_resource_initial_args` before `finish` (LLP 1038 D5).
    pub fn resource(
        &mut self,
        name: &str,
        source: &str,
        args: &[Code],
        ty: TypesId,
        initial: Option<&Value>,
    ) -> ResourcesId {
        let args = self.args(args);
        let initial = match initial {
            Some(v) => self.data(v),
            None => self.no_data(),
        };
        let initial_args = if initial.len > 0 && args.len == 0 {
            self.data(&Value::list(Vec::new()))
        } else {
            self.no_data()
        };
        let name = self.str(name);
        let source = self.str(source);
        self.plan.resources.push(ResourcesRow {
            name,
            source,
            args,
            context: 0,
            ty,
            initial,
            initial_args,
            reader: false,
            placeholder: None,
            placeholder_value: self.no_data(),
            each: ArgsRange { start: 0, len: 0 },
            transient: false,
            keep: false,
            gate: ArgsRange { start: 0, len: 0 },
        });
        ResourcesId(self.plan.resources.len() as u32 - 1)
    }

    /// A mutation (LLP 1016): the `option<T>` slot its reply fills, and `T`;
    /// the source is named at each `send`.
    pub fn mutation(&mut self, name: &str, slot: SlotsId, ty: TypesId) -> MutationsId {
        let name = self.str(name);
        self.plan.mutations.push(MutationsRow {
            name,
            slot,
            ty,
            refreshes: MutationRefreshesRange { start: 0, len: 0 },
            then: None,
            mode: MutationMode::Newest,
        });
        MutationsId(self.plan.mutations.len() as u32 - 1)
    }

    /// The action run after each of `mutation`'s answers lands.
    pub fn set_mutation_then(&mut self, mutation: MutationsId, action: ActionsId) {
        self.plan.mutations[mutation.0 as usize].then = Some(action);
    }

    /// `mutation … queue` (LLP 1092 D1), whose sends wait their turn, or
    /// `mutation … parallel` (LLP 1161.000 D1), whose sends run together.
    pub fn set_mutation_mode(&mut self, mutation: MutationsId, mode: MutationMode) {
        self.plan.mutations[mutation.0 as usize].mode = mode;
    }

    /// The resources a send to `mutation` refreshes (LLP 1054.000.000 D1),
    /// once its resources exist.
    pub fn mutation_refreshes(&mut self, mutation: MutationsId, resources: &[ResourcesId]) {
        let start = self.plan.mutation_refreshes.len() as u32;
        for r in resources {
            self.plan
                .mutation_refreshes
                .push(MutationRefreshesRow { resource: *r });
        }
        self.plan.mutations[mutation.0 as usize].refreshes = MutationRefreshesRange {
            start,
            len: resources.len() as u32,
        };
    }

    /// A data-source signature (LLP 1027 D2): the parameter types and the
    /// result type every `resource` and `send` naming `name` agree on.
    pub fn source(&mut self, name: &str, params: &[TypesId], ty: TypesId) -> SourcesId {
        let start = self.plan.source_params.len() as u32;
        for p in params {
            self.plan.source_params.push(SourceParamsRow { ty: *p });
        }
        let name = self.str(name);
        self.plan.sources.push(SourcesRow {
            name,
            params: SourceParamsRange {
                start,
                len: params.len() as u32,
            },
            ty,
        });
        SourcesId(self.plan.sources.len() as u32 - 1)
    }

    /// A native module's name (LLP 1133.002 D13): `source` is answered by
    /// the module through the native slot, not by the app's data.
    #[allow(clippy::too_many_arguments)]
    pub fn module(
        &mut self,
        source: SourcesId,
        interface: (&str, &str),
        declared: &str,
        send: bool,
        live: bool,
        request: &str,
        sync: &str,
        substitute: &str,
    ) {
        let row = ModulesRow {
            source,
            extension: self.str(interface.0),
            package: self.str(interface.1),
            declared: self.str(declared),
            send,
            live,
            request: self.str(request),
            sync: self.str(sync),
            substitute: self.str(substitute),
        };
        self.plan.modules.push(row);
    }

    /// A source declared in Contract (LLP 1162.001): the runner answers
    /// `source` with one HTTP request. `params` are its parameters' names, in
    /// order; `headers` its request headers as written; `body` is empty,
    /// `json` or `graphql`.
    #[allow(clippy::too_many_arguments)]
    pub fn fetch(
        &mut self,
        source: SourcesId,
        method: &str,
        url: &str,
        origin: &str,
        params: &[&str],
        headers: &[(&str, &str)],
        body: &str,
        document: &str,
        pointer: &str,
    ) {
        let range = |b: &mut Self, parts: &mut dyn Iterator<Item = (&str, &str)>| {
            let start = b.plan.fetch_parts.len() as u32;
            for (name, value) in parts {
                let row = FetchPartsRow {
                    name: b.str(name),
                    value: b.str(value),
                };
                b.plan.fetch_parts.push(row);
            }
            FetchPartsRange {
                start,
                len: b.plan.fetch_parts.len() as u32 - start,
            }
        };
        let params = range(self, &mut params.iter().map(|p| (*p, "")));
        let headers = range(self, &mut headers.iter().copied());
        let row = FetchesRow {
            source,
            method: self.str(method),
            url: self.str(url),
            origin: self.str(origin),
            params,
            headers,
            body: self.str(body),
            document: self.str(document),
            pointer: self.str(pointer),
        };
        self.plan.fetches.push(row);
    }

    /// A native module's event the root hears (LLP 1133.004 D6): `action`
    /// runs with its arguments.
    pub fn module_event(
        &mut self,
        interface: (&str, &str),
        declared: &str,
        action: ActionsId,
        raised: &str,
        hold: u32,
        budget: u32,
    ) {
        let row = ModuleEventsRow {
            extension: self.str(interface.0),
            package: self.str(interface.1),
            declared: self.str(declared),
            action,
            raised: self.str(raised),
            hold,
            budget,
        };
        self.plan.module_events.push(row);
    }

    /// A `tool` line (LLP 1111 D2): `[additive, idempotent, closed]`, and
    /// the derives of `[returns, fails, available]`. Its face is the
    /// app pass's (`Plan::set_tool_face`).
    pub fn tool(
        &mut self,
        name: &str,
        consequence: &str,
        [additive, idempotent, closed]: [bool; 3],
        description: &str,
        action: ActionsId,
        [returns, fails, available]: [Option<DerivesId>; 3],
    ) {
        let row = ToolsRow {
            name: self.str(name),
            consequence: self.str(consequence),
            additive,
            idempotent,
            closed,
            description: self.str(description),
            action,
            returns,
            fails,
            available,
            face: self.str(""),
        };
        self.plan.tools.push(row);
    }

    /// A run of argument expressions.
    pub fn args(&mut self, exprs: &[Code]) -> ArgsRange {
        let start = self.plan.args.len() as u32;
        for expr in exprs {
            self.plan.args.push(ArgsRow { expr: *expr });
        }
        ArgsRange {
            start,
            len: exprs.len() as u32,
        }
    }

    /// An action: parameters, the slots it writes, and its body.
    pub fn action(
        &mut self,
        name: &str,
        params: &[(&str, TypesId)],
        writes: &[SlotsId],
        body: Code,
    ) -> ActionsId {
        let pstart = self.plan.params.len() as u32;
        for (pname, ty) in params {
            let name = self.str(pname);
            self.plan.params.push(ParamsRow { name, ty: *ty });
        }
        let wstart = self.plan.writes.len() as u32;
        for slot in writes {
            self.plan.writes.push(WritesRow { slot: *slot });
        }
        let name = self.str(name);
        self.plan.actions.push(ActionsRow {
            name,
            params: ParamsRange {
                start: pstart,
                len: params.len() as u32,
            },
            writes: WritesRange {
                start: wstart,
                len: writes.len() as u32,
            },
            body,
        });
        ActionsId(self.plan.actions.len() as u32 - 1)
    }

    /// A timer that dispatches `action` at boot+`interval_ms`, then every
    /// `interval_ms` — or, when `once`, never again.
    pub fn timer(&mut self, interval_ms: u32, action: ActionsId, once: bool) -> TimersId {
        self.timer_row(interval_ms, action, once, false)
    }

    /// A frame task (LLP 1073): dispatches `action` once per presented
    /// frame, or per virtual frame on a seek.
    pub fn frame_timer(&mut self, action: ActionsId) -> TimersId {
        self.timer_row(0, action, false, true)
    }

    /// A keyed action queued after a committed change, without a time delay.
    pub fn change_task(&mut self, action: ActionsId) -> TimersId {
        let id = self.timer_row(0, action, true, false);
        self.plan.timers[id.0 as usize].change = true;
        id
    }

    fn timer_row(
        &mut self,
        interval_ms: u32,
        action: ActionsId,
        once: bool,
        frame: bool,
    ) -> TimersId {
        let always = self.constant(&Value::Bool(true));
        let name = self.str("");
        self.plan.timers.push(TimersRow {
            change: false,
            interval_ms,
            wait: 0,
            max_ms: 0,
            tolerance_ms: 0,
            action,
            once,
            frame,
            name,
            gated: false,
            gate: always,
            keyed: false,
            key: always,
        });
        TimersId(self.plan.timers.len() as u32 - 1)
    }

    /// Set the admission kind and optional waiting bound (LLP 1147).
    pub fn set_timer_wait(&mut self, timer: TimersId, wait: u8, max_ms: u32) {
        let row = &mut self.plan.timers[timer.0 as usize];
        row.wait = wait;
        row.max_ms = max_ms;
    }

    /// Allow the host to coalesce the wake within this many milliseconds.
    pub fn set_timer_tolerance(&mut self, timer: TimersId, tolerance_ms: u32) {
        self.plan.timers[timer.0 as usize].tolerance_ms = tolerance_ms;
    }

    /// A task's name, for the agent (LLP 1092 D10).
    pub fn set_timer_name(&mut self, timer: TimersId, name: &str) {
        self.plan.timers[timer.0 as usize].name = self.str(name);
    }

    /// `task … when gate key=key` (LLP 1092 D7, D9): the gate and the key as
    /// plan code; `None` keeps the task ungated or unkeyed.
    pub fn set_timer_gate(&mut self, timer: TimersId, gate: Option<Code>, key: Option<Code>) {
        let row = &mut self.plan.timers[timer.0 as usize];
        if let Some(gate) = gate {
            row.gated = true;
            row.gate = gate;
        }
        if let Some(key) = key {
            row.keyed = true;
            row.key = key;
        }
    }

    /// A `sequence` (LLP 1125 D2): its gate, key and `play` arguments as
    /// plan code, and its `ended=` action.
    pub fn sequence(&mut self, row: SequencesRow) -> SequencesId {
        self.plan.sequences.push(row);
        SequencesId(self.plan.sequences.len() as u32 - 1)
    }

    /// A region under `parent` (or an arm root when `parent` is `None`),
    /// with `arm_count` arms allocated. Returns the region and its arms.
    #[allow(clippy::too_many_arguments)] // mirrors the row: kind, site (parent, arm, order), two codes, arms
    pub fn region(
        &mut self,
        kind: RegionKind,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        subject: Code,
        key: Code,
        arm_count: u32,
    ) -> (RegionsId, Vec<ArmsId>) {
        let region = RegionsId(self.plan.regions.len() as u32);
        let mut arms = Vec::with_capacity(arm_count as usize);
        for _ in 0..arm_count {
            self.plan.arms.push(ArmsRow { region });
            arms.push(ArmsId(self.plan.arms.len() as u32 - 1));
        }
        self.plan.regions.push(RegionsRow { kind, subject, key });
        self.region_sites
            .push((SitePlacement { parent, arm, order }, arms.clone()));
        (region, arms)
    }

    /// A canvas node's surface binding: the surface's name in the app's GPU
    /// module and its argument expressions (LLP 1009 D3).
    pub fn surface(&mut self, name: &str, args: &[(&str, Code)]) -> SurfacesId {
        let start = self.plan.surface_args.len() as u32;
        for (name, expr) in args {
            let name = self.str(name);
            self.plan
                .surface_args
                .push(SurfaceArgsRow { name, expr: *expr });
        }
        let args = SurfaceArgsRange {
            start,
            len: args.len() as u32,
        };
        let name = self.str(name);
        let mode = if args.len != 0
            && self
                .plan
                .str(self.plan.surface_args[args.start as usize].name)
                .is_empty()
        {
            SurfaceArgsMode::Positional
        } else {
            SurfaceArgsMode::Named
        };
        self.plan.surfaces.push(SurfacesRow { name, args, mode });
        SurfacesId(self.plan.surfaces.len() as u32 - 1)
    }

    /// A node with its bindings, handlers, and (for a canvas) its surface.
    #[allow(clippy::too_many_arguments)]
    pub fn node(
        &mut self,
        node_type: u8,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        bindings: &[BindingsRow],
        handlers: &[(EventKind, ActionsId, &[Code])],
        surface: Option<SurfacesId>,
    ) -> NodesId {
        let bstart = self.plan.bindings.len() as u32;
        self.plan.bindings.to_mut().extend_from_slice(bindings);
        let hstart = self.plan.handlers.len() as u32;
        for (event, action, args) in handlers {
            let args = self.args(args);
            self.plan.handlers.push(HandlersRow {
                event: *event,
                action: *action,
                args,
            });
        }
        self.plan.nodes.to_mut().push(NodesRow {
            node_type,
            bindings: BindingsRange {
                start: bstart,
                len: bindings.len() as u32,
            },
            handlers: HandlersRange {
                start: hstart,
                len: handlers.len() as u32,
            },
            surface,
        });
        self.node_sites.push(SitePlacement { parent, arm, order });
        NodesId(self.plan.nodes.len() as u32 - 1)
    }

    /// Node `id`'s host-known state looks (LLP 1121 D8): each `(state,
    /// bindings)`, its rows after every binding so far, in node order (the
    /// node is the last made) and state order, whatever order they came in.
    pub fn set_looks(&mut self, id: NodesId, looks: &[(u8, Vec<BindingsRow>)]) {
        let mut looks: Vec<_> = looks.iter().collect();
        looks.sort_by_key(|(state, _)| *state);
        for (state, bindings) in looks {
            let bstart = self.plan.bindings.len() as u32;
            self.plan.bindings.to_mut().extend_from_slice(bindings);
            self.plan.looks.push(LooksRow {
                node: id,
                state: *state,
                bindings: BindingsRange {
                    start: bstart,
                    len: bindings.len() as u32,
                },
            });
        }
    }

    /// Replace a slot's initializer (declared first, filled once every id exists).
    pub fn set_slot_init(&mut self, id: SlotsId, init: Code) {
        self.plan.slots[id.0 as usize].init = init;
    }

    /// Make a slot owned by an arm's instance — a `for` row, an `if` or
    /// `match` arm: one value per instance, created with it, read and
    /// written through its frame (LLP 1017 P4c).
    pub fn set_slot_owner(&mut self, id: SlotsId, arm: ArmsId) {
        self.plan.slots[id.0 as usize].owner = Some(arm);
    }

    /// Make a root slot initialized at the boot render, after boot
    /// settlement: a child's state used outside every region.
    pub fn set_slot_late(&mut self, id: SlotsId) {
        self.plan.slots[id.0 as usize].late = true;
    }

    /// Mark a root slot persisted (LLP 1116 D5), or not.
    pub fn set_slot_persist(&mut self, id: SlotsId, persist: bool) {
        self.plan.slots[id.0 as usize].persist = persist;
    }

    /// Replace a derive's body.
    pub fn set_derive_body(&mut self, id: DerivesId, body: Code) {
        self.plan.derives[id.0 as usize].body = body;
    }

    /// Replace a resource's arguments.
    pub fn set_resource_args(&mut self, id: ResourcesId, args: ArgsRange) {
        self.plan.resources[id.0 as usize].args = args;
    }

    /// Over a list (LLP 1017.000 P4c): the list and the
    /// key that reads the element, `[list, key]`.
    pub fn set_resource_each(&mut self, id: ResourcesId, list: Code, key: Code) {
        let each = self.args(&[list, key]);
        self.plan.resources[id.0 as usize].each = each;
    }

    /// Set the trailing request-context count, after installing arguments.
    /// @ref LLP 1027.005 D6 — zero by default; validated against `args.len`.
    pub fn set_resource_context(&mut self, id: ResourcesId, context: u16) {
        self.plan.resources[id.0 as usize].context = context;
    }

    /// A declared `else empty(…)`'s constant (LLP 1054.000.002 D3).
    pub fn set_resource_placeholder_value(&mut self, id: ResourcesId, v: &Value) {
        let bytes = self.data(v);
        self.plan.resources[id.0 as usize].placeholder_value = bytes;
    }

    /// Replace a resource's compiled initial value.
    pub fn set_resource_initial(&mut self, id: ResourcesId, v: &Value) {
        let bytes = self.data(v);
        self.plan.resources[id.0 as usize].initial = bytes;
    }

    /// The evaluated arguments beside a compiled value, encoded as a list.
    /// @ref LLP 1038 D5 — bake's cache key, including an empty argument list.
    pub fn set_resource_initial_args(&mut self, id: ResourcesId, args: &[Value]) {
        let bytes = self.data(&Value::list(args.to_vec()));
        self.plan.resources[id.0 as usize].initial_args = bytes;
    }

    /// The row whose value shows while `id`'s source hasn't answered (LLP
    /// 1048.003 D6).
    pub fn set_resource_placeholder(&mut self, id: ResourcesId, placeholder: ResourcesId) {
        self.plan.resources[id.0 as usize].placeholder = Some(placeholder);
    }

    /// Mark a resource as one the bake found consulting the store (LLP 1027
    /// D4): its compiled value is the empty-store placeholder.
    pub fn set_resource_reader(&mut self, id: ResourcesId, reader: bool) {
        self.plan.resources[id.0 as usize].reader = reader;
    }

    /// Mark a resource whose answer is never kept across launches (LLP
    /// 1156.005 D4).
    pub fn set_resource_transient(&mut self, id: ResourcesId) {
        self.plan.resources[id.0 as usize].transient = true;
    }

    /// Keep only successful live publications of this surface reader.
    pub fn set_resource_keep(&mut self, id: ResourcesId) {
        self.plan.resources[id.0 as usize].keep = true;
    }

    /// A resource's `when` (LLP 1161.002 D1): the condition under which it is asked.
    pub fn set_resource_gate(&mut self, id: ResourcesId, gate: Code) {
        let range = self.args(&[gate]);
        self.plan.resources[id.0 as usize].gate = range;
    }

    /// A component-owned resource's gate and what mounts its instance (LLP
    /// 1191 S4b): while `mounts` is false the instance is unmounted, and
    /// the resource drops its value and every request in flight.
    pub fn set_resource_mount(&mut self, id: ResourcesId, gate: Code, mounts: Code) {
        let range = self.args(&[gate, mounts]);
        self.plan.resources[id.0 as usize].gate = range;
    }

    /// Replace an action's body.
    pub fn set_action_body(&mut self, id: ActionsId, body: Code) {
        self.plan.actions[id.0 as usize].body = body;
    }

    /// A compiled-once component declaration (LLP 1191 S4a).
    pub fn component_def(
        &mut self,
        name: &str,
        arm: ArmsId,
        props: DerivesRange,
    ) -> ComponentDefsId {
        let name = self.str(name);
        self.plan
            .component_defs
            .push(ComponentDefsRow { name, arm, props });
        ComponentDefsId(self.plan.component_defs.len() as u32 - 1)
    }

    /// One use site of a compiled component declaration.
    pub fn component_use(
        &mut self,
        def: ComponentDefsId,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        args: &[Code],
    ) -> ComponentUsesId {
        let args = self.args(args);
        self.plan.component_uses.push(ComponentUsesRow {
            def,
            args,
            anchor_id: 0,
            capture_layout: crate::ArgsRange::default(),
            event_bindings: crate::ComponentEventBindingsRange::default(),
            slot_fills: crate::SlotFillsRange::default(),
        });
        self.use_sites.push(SitePlacement { parent, arm, order });
        ComponentUsesId(self.plan.component_uses.len() as u32 - 1)
    }

    /// Record a Slate send concurrency policy and settlement actions (`LLP 1229.005` D2.4).
    #[allow(clippy::too_many_arguments)]
    pub fn mutation_policy(
        &mut self,
        owner_def: u32,
        mutation: MutationsId,
        policy: u8,
        cap: u8,
        key: Option<Code>,
        on_ok: Option<ActionsId>,
        on_err: Option<ActionsId>,
        on_settled: Option<ActionsId>,
        captures_sent: bool,
    ) {
        self.plan.mutation_policies.push(MutationPoliciesRow {
            owner_def,
            mutation,
            policy,
            cap,
            key: key.unwrap_or_default(),
            on_ok,
            on_err,
            on_settled,
            captures_sent,
        });
    }

    /// Record Slate load keep-cache flag and settlement actions (`LLP 1229.005` D2.4).
    pub fn load_settlement(
        &mut self,
        owner_def: u32,
        resource: ResourcesId,
        keep: bool,
        on_ok: Option<ActionsId>,
        on_err: Option<ActionsId>,
        on_settled: Option<ActionsId>,
    ) {
        self.plan.load_settlements.push(LoadSettlementsRow {
            owner_def,
            resource,
            keep,
            on_ok,
            on_err,
            on_settled,
        });
    }

    /// Record an explicit persistence key for a root persistent slot (`LLP 1229.005` D2.4).
    pub fn persist_key(&mut self, slot: SlotsId, key: &str) {
        let key = self.str(key);
        self.plan.persist_keys.push(PersistKeysRow {
            owner_def: 0,
            slot,
            key,
        });
    }

    /// Record an `on mount:` lifecycle hook (`LLP 1229.005` D2.4).
    pub fn mount_hook(&mut self, owner_def: u32, owner: Option<ArmsId>, action: ActionsId) {
        self.plan.mount_hooks.push(MountHooksRow {
            owner_def,
            owner,
            action,
        });
    }
}
