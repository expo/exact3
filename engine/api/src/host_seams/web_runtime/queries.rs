//! Query, I/O, fulfillment, and checkpoint methods on [`super::WebRunner`].

use super::dom::WebDom;
use super::eval::{Carried, Checkpoint, PendingReq, WebCollection, WebCollectionRow, WebRunner};
use super::events::{WebCommand, WebError};
use crate::host_seams::bridge;
use crate::host_seams::conform;
use crate::host_seams::failure::Failure;
use crate::host_seams::fetches::decode_reply_of;
use crate::host_seams::head::Head;
use crate::host_seams::held::Held;
use crate::host_seams::plan_helpers::{key_text, InstanceStep};
use crate::host_seams::request::{Answer, Outcome, RequestOut};
use crate::host_seams::router::RouterChange;
use crate::host_seams::source::{DataError, DataSource, Target};
use crate::host_seams::store::StoreWrite;
use crate::host_seams::viewport::Viewport;
use exact_plan::{NodesId, Plan, Value};
use exact_scene_schema::dom::ViewId;
use exact_scene_schema::NodeType;
use exact_style_api::StyleId;

impl<D: DataSource> WebRunner<D> {
    // --- Public query and I/O API matching web/ and host/web* ---

    /// Plan being evaluated.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Borrow the layout-free DOM tree.
    pub fn kernel(&self) -> &WebDom {
        &self.dom
    }

    /// Mutably borrow the layout-free DOM tree.
    pub fn kernel_mut(&mut self) -> &mut WebDom {
        &mut self.dom
    }

    /// Borrow the data source.
    pub fn data(&self) -> &D {
        &self.data
    }

    /// Mutably borrow the data source.
    pub fn data_mut(&mut self) -> &mut D {
        &mut self.data
    }

    /// Root view ids.
    pub fn roots(&self) -> Vec<ViewId> {
        self.dom.roots()
    }

    /// Current viewport.
    pub fn viewport(&self) -> Viewport {
        self.viewport.clone()
    }

    /// Active document head.
    pub fn head(&self) -> Head {
        self.dom.head()
    }

    /// Whether `id` lies under an unselected route.
    pub fn inactive(&self, id: ViewId) -> bool {
        self.dom.inactive(id)
    }

    /// Plan site and instance path for `view`.
    pub fn site_of(&self, view: ViewId) -> Option<(NodesId, Vec<InstanceStep>)> {
        let meta = self.views.get(&view)?;
        Some((meta.site, meta.path.clone()))
    }

    /// Every realized view with its plan site and instance path.
    pub fn sites_all(&self) -> Vec<(ViewId, NodesId, Vec<InstanceStep>)> {
        self.view_order
            .iter()
            .filter_map(|&id| {
                let meta = self.views.get(&id)?;
                Some((id, meta.site, meta.path.clone()))
            })
            .collect()
    }

    /// Mode tuple active at `view`.
    pub fn tuple_at(&self, view: ViewId) -> u32 {
        self.views.get(&view).map_or(self.window_tuple, |m| m.tuple)
    }

    /// Current window modes as `(axis, value)` pairs.
    pub fn modes(&self) -> Vec<(String, String)> {
        self.modes_of(self.window_tuple)
    }

    fn modes_of(&self, tuple: u32) -> Vec<(String, String)> {
        let mut rest = tuple;
        let mut out = Vec::new();
        for axis in self.plan.axes.iter().rev() {
            let values: Vec<&str> = self.plan.str(axis.values).split('|').collect();
            let idx = (rest as usize) % values.len().max(1);
            rest /= values.len().max(1) as u32;
            out.push((
                self.plan.str(axis.name).to_owned(),
                values.get(idx).copied().unwrap_or_default().to_owned(),
            ));
        }
        out.reverse();
        out
    }

    pub(crate) fn token_names(
        &self,
        read: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for entry in read {
            let entry = entry.as_ref();
            let token = self.plan.theme.iter().find(|t| {
                self.plan.str(t.name) == entry || self.plan.str(t.role).eq_ignore_ascii_case(entry)
            });
            let name = token.map_or_else(|| entry.to_owned(), |t| self.plan.str(t.name).to_owned());
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Themed token info for `(view, style)` (used by `web/src/projection.rs`).
    pub fn row_token(
        &self,
        view: ViewId,
        style: StyleId,
    ) -> Option<(Vec<String>, String, String, bool)> {
        let info = self.themed_rows.get(&(view, style as u16))?;
        let text = match &info.text {
            t @ exact_plan::str_value!() => t.text().to_owned(),
            other => {
                let mut s = String::new();
                crate::host_seams::untyped_json(other, &mut s);
                s
            }
        };
        let modes = self
            .modes_of(info.tuple)
            .into_iter()
            .map(|(a, v)| format!("{a}={v}"))
            .collect::<Vec<_>>()
            .join(",");
        Some((info.names.clone(), text, modes, info.implied))
    }

    /// Read a root slot by name.
    pub fn slot(&self, name: &str) -> Option<&Value> {
        let idx = self
            .plan
            .slots
            .iter()
            .position(|s| s.owner.is_none() && self.plan.str(s.name) == name)?;
        self.slots.get(idx)
    }

    /// Read a root derive by name.
    pub fn derive(&self, name: &str) -> Option<&Value> {
        let idx = self
            .plan
            .derives
            .iter()
            .position(|d| d.owner.is_none() && self.plan.str(d.name) == name)?;
        self.derives.get(idx)?.as_ref()
    }

    /// Read a root resource's settled value by name.
    pub fn resource(&self, name: &str) -> Option<&Value> {
        let idx = self
            .plan
            .resources
            .iter()
            .position(|r| r.owner.is_none() && self.plan.str(r.name) == name)?;
        self.resources.get(idx)?.as_ref().map(|h| h.get(&self.plan))
    }

    /// Whether named resource currently holds a placeholder value.
    pub fn resource_is_placeholder(&self, name: &str) -> bool {
        self.plan
            .resources
            .iter()
            .position(|r| r.owner.is_none() && self.plan.str(r.name) == name)
            .is_some_and(|i| self.resource_is_placeholder[i])
    }

    /// Names and failure messages of currently failed resources.
    pub fn failed_resources(&self) -> Vec<(&str, &str)> {
        self.plan
            .resources
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                self.failed_resources[i].as_ref()?;
                let msg = self.failed_why[i]
                    .as_ref()
                    .map_or("it failed", |f| f.message.as_str());
                Some((self.plan.str(r.name), msg))
            })
            .collect()
    }

    /// Whether any resource or mutation request is in flight.
    pub fn has_pending(&self) -> bool {
        !self.in_flight.is_empty()
            || self.pending_resources.iter().any(|&p| p)
            || self.pending_mut.iter().any(|&p| p)
    }

    /// Drain queued outbound requests.
    pub fn take_requests(&mut self) -> Vec<RequestOut> {
        std::mem::take(&mut self.requests)
    }

    /// Fulfill an outbound request ticket with `outcome` and re-settle.
    pub fn fulfill(&mut self, ticket: u64, outcome: Outcome) -> Result<(), WebError> {
        let Some(pending) = self.in_flight.remove(&ticket) else {
            return Ok(());
        };
        match pending {
            PendingReq::Resource {
                index,
                source,
                args,
            } => {
                let row = self.plan.resources[index].clone();
                let decoded = if let Some(fetch) = self.plan.fetch_named(&source) {
                    decode_reply_of(&self.plan, fetch, row.ty, &source, outcome)
                } else {
                    self.data
                        .parse_for(
                            Target::Resource(index),
                            &mut self.store,
                            &source,
                            &args,
                            outcome,
                        )
                        .and_then(|a| match a {
                            Answer::Now(v) => Ok(v),
                            Answer::Later(_) => {
                                Err(DataError::Unavailable("chained async not supported".into()))
                            }
                        })
                };
                match decoded {
                    Ok(v) => {
                        if !v.conforms(&self.plan, row.ty) {
                            let why = conform::mismatch(&self.plan, &v, row.ty);
                            return Err(WebError::Shape {
                                resource: self.plan.str(row.name).to_owned(),
                                why,
                            });
                        }
                        self.resources[index] = Some(Held::new(v));
                        self.resource_is_placeholder[index] = false;
                        self.pending_resources[index] = false;
                        self.current_resources[index] = true;
                        self.failed_resources[index] = None;
                        self.failed_why[index] = None;
                    }
                    Err(e) => {
                        self.pending_resources[index] = false;
                        self.current_resources[index] = false;
                        self.failed_resources[index] = Some(args);
                        self.failed_why[index] = Some(Failure::of_data_error(&e));
                    }
                }
            }
            PendingReq::Mutation {
                mutation,
                source,
                args,
            } => {
                let row = self.plan.mutations[mutation].clone();
                let decoded = if let Some(fetch) = self.plan.fetch_named(&source) {
                    decode_reply_of(&self.plan, fetch, row.ty, &source, outcome)
                } else {
                    self.data
                        .parse_for(
                            Target::Mutation(mutation),
                            &mut self.store,
                            &source,
                            &args,
                            outcome,
                        )
                        .and_then(|a| match a {
                            Answer::Now(v) => Ok(v),
                            Answer::Later(_) => {
                                Err(DataError::Unavailable("chained async not supported".into()))
                            }
                        })
                };
                self.pending_mut[mutation] = false;
                match decoded {
                    Ok(v) => {
                        self.failed_mut[mutation] = None;
                        let slot_idx = row.slot.0 as usize;
                        if slot_idx < self.slots.len() {
                            let is_opt = self.plan.type_(self.plan.slots[slot_idx].ty).kind
                                == exact_plan::TypeKind::Option;
                            self.slots[slot_idx] = if is_opt {
                                Value::Option(Some(std::rc::Rc::new(v.clone())))
                            } else {
                                v.clone()
                            };
                        }
                        if let Some(then_action) = row.then {
                            let then_args = if self.plan.action(then_action).params.len == 0 {
                                Vec::new()
                            } else {
                                vec![v]
                            };
                            self.pending_then.push_back(super::timed::PendingThen {
                                mutation: (row.mode == exact_plan::MutationMode::Queue)
                                    .then_some(mutation),
                                action: then_action,
                                args: then_args,
                                due_ms: self.now_ms,
                            });
                        } else if row.mode == exact_plan::MutationMode::Queue {
                            self.finish_queue_mutation(mutation);
                        }
                    }
                    Err(e) => {
                        self.failed_mut[mutation] = Some(Failure::of_data_error(&e));
                    }
                }
                let start = row.refreshes.start as usize;
                let len = row.refreshes.len as usize;
                for refresh in &self.plan.mutation_refreshes[start..start + len] {
                    let r_idx = refresh.resource.0 as usize;
                    if r_idx < self.resource_args.len() {
                        self.resource_args[r_idx] = None;
                        self.failed_resources[r_idx] = None;
                        self.failed_why[r_idx] = None;
                    }
                }
            }
        }
        self.settle_and_build()
    }

    /// Drain emitted commands.
    pub fn take_commands(&mut self) -> Vec<WebCommand> {
        std::mem::take(&mut self.commands)
    }

    /// Drain durable store writes.
    pub fn take_store_writes(&mut self) -> Vec<StoreWrite> {
        std::mem::take(&mut self.store_writes)
    }

    /// Set the host root font size (`rem`) on the underlying DOM.
    pub fn set_root_font_size(&mut self, px: f64) -> Result<(), WebError> {
        if !(px.is_finite() && px > 0.0) {
            return Err(WebError::Plan(
                "root font size must be finite and positive".into(),
            ));
        }
        self.dom.set_root_font_size(px as f32);
        Ok(())
    }

    /// Take the latest pending router change.
    pub fn take_router_change(&mut self) -> Option<RouterChange> {
        self.router.as_mut()?.take_change()
    }

    /// Snapshot state to carry across a probe or reload boot.
    pub fn carry(&self) -> Carried {
        let router = self.router.as_ref().and_then(|r| {
            let slot = r.slot().0 as usize;
            r.read(self.slots.get(slot)?)
        });
        let slots = self
            .plan
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.owner.is_none())
            .map(|(i, s)| (self.plan.str(s.name).to_owned(), self.slots[i].clone()))
            .collect();
        Carried {
            router,
            slots,
            window_tuple: self.window_tuple,
        }
    }

    /// Retained router visits `(visit_id, canonical_url)` in stack order.
    pub fn router_visits(&self) -> Vec<(u64, String)> {
        let Some(router) = self.router.as_ref() else {
            return Vec::new();
        };
        let Some(val) = self.slots.get(router.slot().0 as usize) else {
            return Vec::new();
        };
        let Some(r) = router.read(val) else {
            return Vec::new();
        };
        r.tabs
            .iter()
            .flat_map(|t| &t.stack)
            .map(|e| (e.id, e.url.clone()))
            .collect()
    }

    /// Retained router route indices `(visit_id, route_index_plus_one)`.
    pub fn router_routes(&self) -> Vec<(u64, u32)> {
        let Some(router) = self.router.as_ref() else {
            return Vec::new();
        };
        let Some(val) = self.slots.get(router.slot().0 as usize) else {
            return Vec::new();
        };
        let Some(r) = router.read(val) else {
            return Vec::new();
        };
        r.tabs
            .iter()
            .flat_map(|t| &t.stack)
            .map(|e| {
                let idx = self
                    .plan
                    .routes
                    .iter()
                    .position(|rt| self.plan.str(rt.name) == e.name)
                    .map_or(0, |i| i as u32 + 1);
                (e.id, idx)
            })
            .collect()
    }

    /// Canonical location for visit `id`.
    pub fn visit_location(&self, id: u64) -> Option<String> {
        let router = self.router.as_ref()?;
        let val = self.slots.get(router.slot().0 as usize)?;
        let r = router.read(val)?;
        r.tabs
            .iter()
            .flat_map(|t| &t.stack)
            .find(|e| e.id == id)
            .map(|e| e.url.clone())
    }

    /// Location of the visit immediately beneath `id` in its stack.
    pub fn location_beneath(&self, id: u64) -> Option<String> {
        let router = self.router.as_ref()?;
        let val = self.slots.get(router.slot().0 as usize)?;
        let r = router.read(val)?;
        r.tabs.iter().find_map(|tab| {
            let at = tab.stack.iter().position(|e| e.id == id)?;
            at.checked_sub(1).map(|below| tab.stack[below].url.clone())
        })
    }

    /// Forward target location, if any.
    pub fn location_ahead(&self) -> Option<String> {
        self.router.as_ref()?.ahead().map(str::to_owned)
    }

    /// Back target location beneath current top, if any.
    pub fn location_behind(&self) -> Option<String> {
        let router = self.router.as_ref()?;
        let val = self.slots.get(router.slot().0 as usize)?;
        let r = router.read(val)?;
        let tab = r.tabs.iter().find(|t| t.name == r.tab)?;
        let top = tab.stack.last()?.id;
        self.location_beneath(top)
    }

    /// Whether `location` matches a declared route pattern.
    pub fn route_matches(&self, location: &str) -> bool {
        self.router
            .as_ref()
            .is_some_and(|r| r.matches_pattern(location))
    }

    /// Helper: canonical row key text for a value.
    pub fn key_text(v: &Value) -> Option<String> {
        key_text(v)
    }

    /// Event kinds handled by a single view `view`.
    pub fn handlers_of(&self, view: ViewId) -> Vec<exact_plan::EventKind> {
        let Some(meta) = self.views.get(&view) else {
            return Vec::new();
        };
        self.plan
            .node(meta.site)
            .handlers
            .iter()
            .map(|h| self.plan.handler(h).event)
            .collect()
    }

    /// Event kinds handled by every live view.
    pub fn handlers(
        &self,
    ) -> exact_scene_schema::dom::SortedMap<ViewId, Vec<exact_plan::EventKind>> {
        let mut out = exact_scene_schema::dom::SortedMap::new();
        for (&view, meta) in &self.views {
            let kinds: Vec<exact_plan::EventKind> = self
                .plan
                .node(meta.site)
                .handlers
                .iter()
                .map(|h| self.plan.handler(h).event)
                .collect();
            if !kinds.is_empty() {
                out.insert(view, kinds);
            }
        }
        out
    }

    /// Whether pressing `view` writes to the plan's router slot.
    pub fn press_writes_router(&self, view: ViewId) -> Option<bool> {
        let meta = self.views.get(&view)?;
        crate::host_seams::press_writes_router(&self.plan, meta.site)
    }

    /// Runtime diagnostic journal lines recorded during settlement and realization.
    pub fn journal(&self) -> impl Iterator<Item = &str> {
        self.journal.iter().map(String::as_str)
    }

    /// Runtime font stack names interned during this session.
    pub fn runtime_font_stacks(&self) -> &[String] {
        self.runtime_fonts.stacks()
    }

    /// Resolved locale tag.
    pub fn resolved_locale(&self) -> &str {
        self.place.locale.as_str()
    }

    /// Document base writing direction (`"ltr"` or `"rtl"`).
    pub fn direction(&self) -> &str {
        "ltr"
    }

    /// Install plan theme role overrides on the current thread.
    pub fn bind_roles(&self) -> std::rc::Rc<exact_style_api::css::roles::Roles> {
        bridge::set_role_overrides(&self.plan)
    }

    /// Declared timers and their next due time in milliseconds, if active.
    pub fn tasks(&self) -> Vec<(String, Option<f64>)> {
        self.plan
            .timers
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let name = self.plan.str(t.name).to_owned();
                let due = self
                    .timers
                    .get(i)
                    .and_then(|st| st.active.then_some(st.next_ms));
                (name, due)
            })
            .collect()
    }

    /// In-flight requests as `(resource_or_mutation_name, ticket)`.
    pub fn in_flight(&self) -> Vec<(String, u64)> {
        self.in_flight
            .iter()
            .map(|(&ticket, req)| {
                let name = match req {
                    PendingReq::Resource { index, .. } => self
                        .plan
                        .resources
                        .get(*index)
                        .map(|r| self.plan.str(r.name).to_owned())
                        .unwrap_or_default(),
                    PendingReq::Mutation { source, .. } => source.clone(),
                };
                (name, ticket)
            })
            .collect()
    }

    /// Snapshot of a list/collection view's realized child rows.
    pub fn collection(&self, view: ViewId) -> Option<WebCollection> {
        let node = self.dom.node(view)?;
        if node.node_type != NodeType::List {
            return None;
        }
        let rows: Vec<WebCollectionRow> = node
            .child_ids()
            .iter()
            .enumerate()
            .map(|(index, &root)| WebCollectionRow { index, root })
            .collect();
        let count = rows.len();
        Some(WebCollection { count, rows })
    }

    /// Document checkpoint for SSR hydration (LLP 1048.000 D6).
    pub fn document_checkpoint(&self, location: &str) -> Checkpoint {
        let location = location.to_owned();
        let logic = None;
        let mut answers = Vec::new();
        let mut pending = Vec::new();
        for (i, r) in self.plan.resources.iter().enumerate() {
            if r.owner.is_some() {
                continue;
            }
            let name = self.plan.str(r.name).to_owned();
            if self.pending_resources[i] {
                pending.push(name);
            } else if let (Some(args), Some(held)) = (&self.resource_args[i], &self.resources[i]) {
                if !self.resource_is_placeholder[i] {
                    answers.push((
                        name,
                        self.plan.str(r.source).to_owned(),
                        args.clone(),
                        held.get(&self.plan).clone(),
                    ));
                }
            }
        }
        Checkpoint {
            location,
            now_ms: self.now_ms,
            logic,
            answers,
            pending,
            open: Vec::new(),
            readers: Vec::new(),
        }
    }
}

impl<D: DataSource> WebRunner<D> {
    pub(crate) fn viewport_record(&self, ty_id: exact_plan::TypesId) -> Result<Value, DataError> {
        let ty = self.plan.type_(ty_id);
        let mut fields = Vec::with_capacity(ty.fields.len as usize);
        for f in ty.fields.iter() {
            let name = self.plan.str(self.plan.field(f).name);
            let value = match name {
                "gpuTier" => Some(Value::str("mid")),
                "accessibilityTextSize" => Some(Value::Bool(false)),
                "safeAreaTop" | "safeAreaRight" | "safeAreaBottom" | "safeAreaLeft" => {
                    Some(Value::Number(0.0))
                }
                _ => self.viewport.field(name),
            };
            fields.push(value.unwrap_or(Value::Unit));
        }
        Ok(Value::record(fields))
    }

    pub(crate) fn delivery_record(&self, ty_id: exact_plan::TypesId) -> Result<Value, DataError> {
        let ty = self.plan.type_(ty_id);
        let mut fields = Vec::with_capacity(ty.fields.len as usize);
        for f in ty.fields.iter() {
            let name = self.plan.str(self.plan.field(f).name);
            fields.push(self.delivery.field(name).unwrap_or(Value::Unit));
        }
        Ok(Value::record(fields))
    }

    pub(crate) fn time_record(&self, ty_id: exact_plan::TypesId) -> Result<Value, DataError> {
        let ty = self.plan.type_(ty_id);
        let mut fields = Vec::with_capacity(ty.fields.len as usize);
        let format_locale = if self.place.format_locale.is_empty() {
            self.place.locale.as_str()
        } else {
            self.place.format_locale.as_str()
        };
        for f in ty.fields.iter() {
            let name = self.plan.str(self.plan.field(f).name);
            let value = match name {
                "epochAtZero" => Value::Number(self.wall_time.epoch_at_zero),
                "utcOffset" => Value::Number(self.wall_time.utc_offset),
                "now" => Value::Number(self.wall_time.epoch_at_zero + self.now_ms),
                "offsetMinutes" => Value::Number(self.wall_time.utc_offset),
                "locale" => Value::str(&self.place.locale),
                "formatLocale" => Value::str(format_locale),
                "resolvedLocale" => Value::str(self.resolved_locale()),
                "timeZone" => Value::str(&self.place.time_zone),
                "seed" => Value::Number(self.place.seed),
                _ => Value::Unit,
            };
            fields.push(value);
        }
        Ok(Value::record(fields))
    }
}
