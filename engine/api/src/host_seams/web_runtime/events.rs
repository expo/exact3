//! Events, commands, errors, and action dispatch for [`super::WebRunner`].

use super::eval::{PendingReq, WebRunner};
use crate::host_seams::fetches::request_of;
use crate::host_seams::picker::Picked;
use crate::host_seams::request::{Answer, RequestClass, RequestOut};
use crate::host_seams::source::{DataError, DataSource, Target};
use crate::host_seams::vm;
use exact_plan::{ActionsId, EventKind, MutationMode, Value};
use exact_scene_schema::dom::ViewId;
use exact_scene_schema::{NodeType, PropId};

pub(crate) fn check_finite(name: &str, v: &Value) -> Result<(), WebError> {
    match v {
        Value::Number(n) if !n.is_finite() => Err(WebError::NonFiniteValue {
            name: name.to_owned(),
        }),
        Value::Option(Some(inner)) => check_finite(name, inner),
        Value::List(items) => {
            for item in items.iter() {
                check_finite(name, item)?;
            }
            Ok(())
        }
        Value::Record(fields) => {
            for field in fields.iter() {
                check_finite(name, field)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Maximum timer/continuation fires before reporting `TimerFireLimit`.
pub const TIMER_FIRE_LIMIT: usize = 4096;

/// Error returned by [`WebRunner`] operations.
pub enum WebError {
    /// Plan decoding or structural error.
    Plan(String),
    /// Expression VM trap.
    Trap(vm::Trap),
    /// Data source error on a resource or mutation.
    Data {
        /// Resource or mutation name.
        resource: String,
        /// Underlying data error.
        error: DataError,
    },
    /// Resource value did not match its declared shape.
    Shape {
        /// Resource name.
        resource: String,
        /// Mismatch description.
        why: String,
    },
    /// Router table/launch/value error.
    Router(String),
    /// Unknown view id.
    UnknownView(ViewId),
    /// Control value outside its valid domain (e.g. disabled or unknown select option).
    InvalidValue {
        /// Event name (`"input"` / `"change"`).
        event: &'static str,
        /// Reason.
        reason: String,
    },
    /// View does not handle the requested event.
    NoHandler {
        /// Target view id.
        view: ViewId,
        /// Event name.
        event: &'static str,
    },
    /// Action called with wrong arity.
    Arity {
        /// Action name.
        action: String,
        /// Expected parameter count.
        expected: usize,
        /// Actual argument count.
        actual: usize,
    },
    /// Action or resource cycle.
    Cycle,
    /// Invalid viewport dimensions.
    InvalidViewport,
    /// Unknown action name.
    UnknownAction(String),
    /// Non-finite clock value.
    NonFiniteClock,
    /// String write exceeded `MAX_STRING`.
    StringTooLong {
        /// Slot or parameter name.
        name: String,
    },
    /// Non-finite number written to a slot or parameter.
    NonFiniteValue {
        /// Slot or parameter name.
        name: String,
    },
    /// Error while evaluating handler arguments.
    HandlerArguments {
        /// Action name.
        action: String,
        /// Underlying error.
        error: Box<WebError>,
    },
    /// Error while evaluating a named derive or resource.
    Evaluation {
        /// Underlying error.
        error: Box<WebError>,
        /// Evaluation label (e.g. `derive "x"`).
        evaluation: String,
    },
    /// Slot write did not conform to declared type.
    SlotType {
        /// Slot name.
        slot: String,
    },
    /// Derive value did not conform to declared type.
    DeriveType {
        /// Derive name.
        derive: String,
    },
    /// Queue mutation exceeded `QUEUE_BOUND`.
    QueueFull {
        /// Mutation name.
        mutation: String,
    },
    /// Due timer/continuation firings exceeded `TIMER_FIRE_LIMIT`.
    TimerFireLimit {
        /// Fire limit reached.
        limit: usize,
    },
}

impl std::fmt::Debug for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Evaluation { error, evaluation } => {
                write!(f, "{error:?} in {evaluation}")?;
                if let Self::Trap(trap) = &**error {
                    let note = match trap {
                        vm::Trap::StringTooLong { .. } => ": past the 64 MiB a string may hold",
                        vm::Trap::IterationLimit { .. } => ": past the iteration bound",
                        vm::Trap::ValueTooLarge { .. } => ": past the value byte bound",
                        vm::Trap::ValueTooDeep { .. } => ": past the value depth bound",
                        _ => "",
                    };
                    f.write_str(note)?;
                }
                Ok(())
            }
            Self::Plan(v) => f.debug_tuple("Plan").field(v).finish(),
            Self::Trap(v) => f.debug_tuple("Trap").field(v).finish(),
            Self::Data { resource, error } => f
                .debug_struct("Data")
                .field("resource", resource)
                .field("error", error)
                .finish(),
            Self::Shape { resource, why } => f
                .debug_struct("Shape")
                .field("resource", resource)
                .field("why", why)
                .finish(),
            Self::Router(v) => f.debug_tuple("Router").field(v).finish(),
            Self::UnknownView(v) => f.debug_tuple("UnknownView").field(v).finish(),
            Self::InvalidValue { event, reason } => f
                .debug_struct("InvalidValue")
                .field("event", event)
                .field("reason", reason)
                .finish(),
            Self::NoHandler { view, event } => f
                .debug_struct("NoHandler")
                .field("view", view)
                .field("event", event)
                .finish(),
            Self::Arity {
                action,
                expected,
                actual,
            } => f
                .debug_struct("Arity")
                .field("action", action)
                .field("expected", expected)
                .field("actual", actual)
                .finish(),
            Self::Cycle => f.write_str("Cycle"),
            Self::InvalidViewport => f.write_str("InvalidViewport"),
            Self::UnknownAction(v) => f.debug_tuple("UnknownAction").field(v).finish(),
            Self::NonFiniteClock => f.write_str("NonFiniteClock"),
            Self::StringTooLong { name } => {
                f.debug_struct("StringTooLong").field("name", name).finish()
            }
            Self::NonFiniteValue { name } => f
                .debug_struct("NonFiniteValue")
                .field("name", name)
                .finish(),
            Self::HandlerArguments { action, error } => f
                .debug_struct("HandlerArguments")
                .field("action", action)
                .field("error", error)
                .finish(),
            Self::SlotType { slot } => f.debug_struct("SlotType").field("slot", slot).finish(),
            Self::DeriveType { derive } => f
                .debug_struct("DeriveType")
                .field("derive", derive)
                .finish(),
            Self::QueueFull { mutation } => f
                .debug_struct("QueueFull")
                .field("mutation", mutation)
                .finish(),
            Self::TimerFireLimit { limit } => f
                .debug_struct("TimerFireLimit")
                .field("limit", limit)
                .finish(),
        }
    }
}

impl From<vm::Trap> for WebError {
    fn from(t: vm::Trap) -> Self {
        Self::Trap(t)
    }
}

/// A host command emitted by an action (`setMode`, `focus`, `scrollTo`, etc.).
#[derive(Debug, Clone, PartialEq)]
pub struct WebCommand {
    /// Command name.
    pub name: String,
    /// Positional arguments.
    pub args: Vec<Value>,
}

/// Result of [`WebRunner::land_then`] / [`WebRunner::advance`] / [`WebRunner::advance_timed`].
#[derive(Debug, Default)]
pub struct Advanced {
    /// Number of commits performed.
    pub commits: usize,
    /// Commit receipts recorded during this advance.
    pub receipts: Vec<usize>,
    /// Whether a change task or single-step advance yielded for receipt application.
    pub needs_apply: bool,
    /// First error encountered, if any.
    pub error: Option<WebError>,
}

/// Control payload carried by `Input` and `Change` events.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlValue {
    /// Text field or select value.
    Text(String),
    /// Checkbox or switch state.
    Checked(bool),
    /// Picked files.
    Files(Vec<Picked>),
}

impl ControlValue {
    /// Value delivered to the handler action.
    pub fn value(&self) -> Value {
        match self {
            Self::Text(s) => Value::str(s),
            Self::Checked(b) => Value::Bool(*b),
            Self::Files(files) => Value::list(files.iter().map(Picked::value).collect()),
        }
    }
}

impl From<&str> for ControlValue {
    fn from(s: &str) -> Self {
        Self::Text(s.to_owned())
    }
}

impl From<String> for ControlValue {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl From<bool> for ControlValue {
    fn from(b: bool) -> Self {
        Self::Checked(b)
    }
}

/// Host event dispatched to a [`WebRunner`] view.
#[derive(Debug, Clone, PartialEq)]
pub enum WebEvent {
    /// Press / activation.
    Press,
    /// Live control value edit.
    Input(ControlValue),
    /// Committed control value edit.
    Change(ControlValue),
    /// Form submit.
    Submit,
    /// Focus gained.
    Focus,
    /// Focus lost.
    Blur,
    /// Navigation to location.
    Navigate(String),
    /// File picker cancelled.
    Cancel,
    /// Dialog closed.
    Close,
    /// Popover toggled.
    Toggle {
        /// Prior open state.
        old_open: bool,
        /// New open state.
        new_open: bool,
    },
}

impl WebEvent {
    /// Plan [`EventKind`] for this event.
    pub fn kind(&self) -> EventKind {
        match self {
            Self::Press => EventKind::Press,
            Self::Input(_) => EventKind::Input,
            Self::Change(_) => EventKind::Change,
            Self::Submit => EventKind::Submit,
            Self::Focus => EventKind::Focus,
            Self::Blur => EventKind::Blur,
            Self::Navigate(_) => EventKind::Navigate,
            Self::Cancel => EventKind::Cancel,
            Self::Close => EventKind::Close,
            Self::Toggle { .. } => EventKind::Toggle,
        }
    }

    /// Human-readable event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Press => "press",
            Self::Input(_) => "input",
            Self::Change(_) => "change",
            Self::Submit => "submit",
            Self::Focus => "focus",
            Self::Blur => "blur",
            Self::Navigate(_) => "navigate",
            Self::Cancel => "cancel",
            Self::Close => "close",
            Self::Toggle { .. } => "toggle",
        }
    }

    fn payload(&self) -> Option<Value> {
        match self {
            Self::Input(v) | Self::Change(v) => Some(v.value()),
            Self::Navigate(loc) => Some(Value::str(loc)),
            Self::Toggle { new_open, .. } => Some(Value::Bool(*new_open)),
            _ => None,
        }
    }
}

impl<D: DataSource> WebRunner<D> {
    /// Dispatch a host event to `view`.
    pub fn dispatch(&mut self, view: ViewId, event: WebEvent) -> Result<(), WebError> {
        let Some(node) = self.dom.node(view) else {
            return Err(WebError::UnknownView(view));
        };
        if let WebEvent::Input(ControlValue::Text(ref val))
        | WebEvent::Change(ControlValue::Text(ref val)) = event
        {
            if node.node_type == NodeType::Control && node.props.str(PropId::Type) == Some("select")
            {
                let mut valid = false;
                let mut stack: Vec<ViewId> = node.child_ids().iter().rev().copied().collect();
                while let Some(cid) = stack.pop() {
                    let Some(cn) = self.dom.node(cid) else {
                        continue;
                    };
                    if exact_scene_schema::dom::is_option_node(cn.node_type, cn.props) {
                        let disabled = cn.props.bool(PropId::Disabled) == Some(true);
                        let opt_val = cn
                            .props
                            .str(PropId::Value)
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                let mut t = String::new();
                                for &gc in cn.child_ids() {
                                    if let Some(g) = self.dom.node(gc) {
                                        if let Some(s) = g.props.str(PropId::Text) {
                                            t.push_str(s);
                                        }
                                    }
                                }
                                t
                            });
                        if !disabled && opt_val == *val {
                            valid = true;
                            break;
                        }
                    } else {
                        for &grand in cn.child_ids().iter().rev() {
                            stack.push(grand);
                        }
                    }
                }
                if !valid {
                    return Err(WebError::InvalidValue {
                        event: event.name(),
                        reason: format!("select has no enabled option with value `{val}`"),
                    });
                }
            }
        }
        let Some((site, frames)) = self.view_site_and_frames(view) else {
            return Err(WebError::UnknownView(view));
        };
        let kind = event.kind();
        let handler = self
            .plan
            .node(site)
            .handlers
            .iter()
            .map(|h| self.plan.handler(h))
            .find(|h| h.event == kind)
            .cloned();
        let Some(handler) = handler else {
            if matches!(event, WebEvent::Cancel | WebEvent::Close) {
                return Ok(());
            }
            return Err(WebError::NoHandler {
                view,
                event: event.name(),
            });
        };
        let action = self.plan.action(handler.action);
        let action_name = self.plan.str(action.name).to_owned();
        let expected = action.params.len as usize;
        let mut args = Vec::new();
        for arg_id in handler.args.iter() {
            let arg = self.plan.arg(arg_id);
            let v =
                self.eval_expr(arg.expr, &[], &frames)
                    .map_err(|e| WebError::HandlerArguments {
                        action: action_name.clone(),
                        error: Box::new(e),
                    })?;
            args.push(v);
        }
        if let Some(payload) = event.payload() {
            if args.len() < expected {
                args.push(payload);
            }
        }
        self.run_action(handler.action, &args, &frames)
    }

    /// Invoke a named plan action directly.
    pub fn act(&mut self, name: &str, args: impl AsRef<[Value]>) -> Result<(), WebError> {
        let args = args.as_ref();
        let Some(idx) = self
            .plan
            .actions
            .iter()
            .position(|a| self.plan.str(a.name) == name)
        else {
            return Err(WebError::UnknownAction(name.to_owned()));
        };
        self.run_action(ActionsId(idx as u32), args, &[])
    }

    /// Whether request `ticket` is currently in flight.
    pub fn holds(&self, ticket: u64) -> bool {
        self.in_flight.contains_key(&ticket)
    }

    /// Fulfill request `ticket`, reporting whether the reply was refused.
    pub fn fulfill_reporting_refusal(
        &mut self,
        ticket: u64,
        outcome: crate::host_seams::request::Outcome,
        refused: &mut Option<String>,
    ) -> Result<(), WebError> {
        *refused = None;
        let res = self.fulfill(ticket, outcome);
        if let Err(ref e) = res {
            *refused = Some(format!("{e:?}"));
        }
        res
    }

    /// Set a live clock callback (records current clock reading immediately).
    pub fn set_live_clock(&mut self, clock: Option<Box<dyn Fn() -> f64>>) {
        if let Some(f) = clock {
            let ms = f();
            if ms.is_finite() && ms >= 0.0 {
                self.now_ms = ms;
            }
        }
    }

    /// Navigate router to `location` (host-driven navigation).
    pub fn host_go(&mut self, location: &str) -> Result<bool, WebError> {
        let Some(router) = self.router.as_mut() else {
            return Ok(false);
        };
        let slot = router.slot().0 as usize;
        let current = self.slots[slot].clone();
        let Some(next) = router.call(
            &self.plan,
            exact_plan::Stdlib::Go,
            &[current, Value::str(location)],
        ) else {
            return Ok(false);
        };
        self.slots[slot] = next;
        self.commit_router()?;
        self.settle_and_build()?;
        Ok(true)
    }

    /// Navigate back in the selected stack to visit `id`.
    pub fn host_back(&mut self, id: u64) -> Result<bool, WebError> {
        let Some(router) = self.router.as_mut() else {
            return Ok(false);
        };
        let slot = router.slot().0 as usize;
        let current = self.slots[slot].clone();
        let Some(r) = router.read(&current) else {
            return Ok(false);
        };
        let Some(top) = r
            .tabs
            .iter()
            .find(|t| t.name == r.tab)
            .and_then(|t| t.stack.last())
            .map(|e| e.id)
        else {
            return Ok(false);
        };
        let Some(next) = router.back_to(&current, top, id) else {
            return Ok(false);
        };
        self.slots[slot] = next;
        self.commit_router()?;
        self.settle_and_build()?;
        Ok(true)
    }

    /// Navigate back from `from` to `target` on the host.
    pub fn host_back_to(&mut self, from: u64, target: u64) -> Result<bool, WebError> {
        let Some(router) = self.router.as_ref() else {
            return Ok(false);
        };
        let slot = router.slot().0 as usize;
        let current = self.slots[slot].clone();
        let Some(next) = router.back_to(&current, from, target) else {
            return Ok(false);
        };
        self.slots[slot] = next;
        self.commit_router()?;
        self.settle_and_build()?;
        Ok(true)
    }

    /// Navigate forward on the host if a forward target exists.
    pub fn host_forward(&mut self, root: ViewId) -> Result<bool, WebError> {
        let ahead = self
            .router
            .as_ref()
            .and_then(|r| r.ahead().map(str::to_owned));
        let Some(location) = ahead else {
            return Ok(false);
        };
        if let Some(router) = self.router.as_mut() {
            router.set_forward(true);
        }
        let has_nav = self.view_site_and_frames(root).is_some_and(|(site, _)| {
            self.plan
                .node(site)
                .handlers
                .iter()
                .any(|h| self.plan.handler(h).event == EventKind::Navigate)
        });
        let res = if has_nav {
            self.dispatch(root, WebEvent::Navigate(location))
                .map(|()| true)
        } else {
            self.host_go(&location)
        };
        if let Some(router) = self.router.as_mut() {
            router.set_forward(false);
        }
        res
    }

    /// Advance the runner clock to `now_ms`, firing any due timers.
    pub fn advance(&mut self, now_ms: f64) -> Advanced {
        self.advance_timed(now_ms)
    }

    /// Run pending `then` continuations on fulfilled requests.
    pub fn land_then(&mut self) -> Advanced {
        self.land_then_steps()
    }

    /// Earliest active timer or held-input due time in ms, if any.
    pub fn timer_due_ms(&self) -> Option<f64> {
        self.next_due_ms()
    }

    pub(crate) fn run_action(
        &mut self,
        id: ActionsId,
        args: &[Value],
        frames: &[vm::Frame],
    ) -> Result<(), WebError> {
        let action = self.plan.action(id);
        let expected = action.params.len as usize;
        if args.len() != expected {
            return Err(WebError::Arity {
                action: self.plan.str(action.name).to_owned(),
                expected,
                actual: args.len(),
            });
        }
        for (p_id, arg) in action.params.iter().zip(args.iter()) {
            let p_name = self.plan.str(self.plan.param(p_id).name);
            check_finite(p_name, arg)?;
        }
        let allowed: Vec<u32> = action
            .writes
            .iter()
            .map(|w| self.plan.write(w).slot.0)
            .collect();
        let action_name = self.plan.str(action.name).to_owned();
        let outcome = self
            .eval_action(action.body, args, frames, &allowed)
            .map_err(|e| WebError::Evaluation {
                error: Box::new(e),
                evaluation: format!("action {action_name:?}"),
            })?;

        let saved_slots = self.slots.clone();
        let saved_commands = self.commands.len();
        let saved_writes = self.store_writes.len();
        let saved_window = self.window_tuple;
        let mut saved_rows: Vec<(vm::RowSlots, u32, Option<Value>)> = Vec::new();
        for (slot, value) in &outcome.writes {
            let row = &self.plan.slots[*slot as usize];
            let slot_name = self.plan.str(row.name);
            if let Err(e) = check_finite(slot_name, value) {
                self.slots = saved_slots;
                return Err(e);
            }
            if !value.conforms(&self.plan, row.ty) {
                self.slots = saved_slots;
                return Err(WebError::SlotType {
                    slot: slot_name.to_owned(),
                });
            }
            if value.as_str().is_some_and(|s| s.len() > vm::MAX_STRING) {
                self.slots = saved_slots;
                return Err(WebError::StringTooLong {
                    name: slot_name.to_owned(),
                });
            }
            self.slots[*slot as usize] = value.clone();
        }
        for (slot, value, row_slots) in &outcome.row_writes {
            let slot_name = self.plan.str(self.plan.slots[*slot as usize].name);
            if let Err(e) = check_finite(slot_name, value) {
                self.slots = saved_slots;
                for (rs, slot, prev) in saved_rows.into_iter().rev() {
                    if let Some(v) = prev {
                        rs.borrow_mut().insert(slot, v);
                    } else {
                        rs.borrow_mut().remove(&slot);
                    }
                }
                return Err(e);
            }
            let prev = row_slots.borrow().get(slot).cloned();
            saved_rows.push((row_slots.clone(), *slot, prev));
            row_slots.borrow_mut().insert(*slot, value.clone());
        }
        for (name, cargs) in outcome.commands {
            if name == "setMode" && cargs.len() == 2 {
                if let (Some(axis), Some(val)) = (cargs[0].as_str(), cargs[1].as_str()) {
                    if let Some(next) = crate::host_seams::window_with(
                        &self.plan,
                        self.window_tuple,
                        &[(axis, val)],
                    ) {
                        self.window_tuple = next;
                    }
                }
            }
            self.commands.push(WebCommand { name, args: cargs });
        }
        for (mut_idx, source, sargs) in outcome.sends {
            let m = mut_idx as usize;
            let mode = self.plan.mutations[m].mode;
            if mode == MutationMode::Queue {
                let waiting = self.queued_mutations[m].len()
                    + self
                        .pending_queue_steps
                        .iter()
                        .filter(|s| s.mutation == m)
                        .count();
                if waiting >= crate::host_seams::QUEUE_BOUND {
                    self.slots = saved_slots;
                    for (rs, slot, prev) in saved_rows.into_iter().rev() {
                        if let Some(v) = prev {
                            rs.borrow_mut().insert(slot, v);
                        } else {
                            rs.borrow_mut().remove(&slot);
                        }
                    }
                    return Err(WebError::QueueFull {
                        mutation: self.plan.str(self.plan.mutations[m].name).to_owned(),
                    });
                }
                if self.pending_mut[m] {
                    self.queued_mutations[m].push_back((source, sargs));
                    continue;
                }
            }
            self.mutation_requests += 1;
            let target = Target::Mutation(m);
            let answer = if let Some(fetch) = self.plan.fetch_named(&source) {
                match request_of(&self.plan, fetch, &source, &sargs, |_| None) {
                    Ok(req) => Ok(Answer::Later(req)),
                    Err(e) => Err(e),
                }
            } else {
                self.data
                    .answer_for(target, &mut self.store, &source, &sargs)
            };
            match answer {
                Ok(Answer::Now(v)) => {
                    self.failed_mut[m] = None;
                    if let Some(then_action) = self.plan.mutations[m].then {
                        let then_args = if self.plan.action(then_action).params.len == 0 {
                            Vec::new()
                        } else {
                            vec![v]
                        };
                        self.pending_mut[m] = mode == MutationMode::Queue;
                        self.pending_then.push_back(super::timed::PendingThen {
                            mutation: (mode == MutationMode::Queue).then_some(m),
                            action: then_action,
                            args: then_args,
                            due_ms: self.now_ms,
                        });
                    } else {
                        self.pending_mut[m] = false;
                    }
                }
                Ok(Answer::Later(req)) => {
                    self.pending_mut[m] = true;
                    let ticket = self.alloc_ticket();
                    self.in_flight.insert(
                        ticket,
                        PendingReq::Mutation {
                            mutation: m,
                            source: source.clone(),
                            args: sargs.clone(),
                        },
                    );
                    self.requests.push(RequestOut {
                        ticket,
                        target: self.plan.str(self.plan.mutations[m].name).to_owned(),
                        request: req,
                        class: RequestClass::Ordered,
                        forced: false,
                    });
                }
                Err(e) => {
                    self.pending_mut[m] = false;
                    self.failed_mut[m] = Some(crate::host_seams::Failure::of_data_error(&e));
                }
            }
        }
        for r in outcome.refreshes {
            let idx = r as usize;
            if idx < self.resource_args.len() {
                self.resource_args[idx] = None;
            }
        }
        if let Err(e) = self.commit_router().and_then(|()| self.settle_and_build()) {
            self.slots = saved_slots;
            self.commands.truncate(saved_commands);
            self.store_writes.truncate(saved_writes);
            self.window_tuple = saved_window;
            for (rs, slot, prev) in saved_rows.into_iter().rev() {
                if let Some(v) = prev {
                    rs.borrow_mut().insert(slot, v);
                } else {
                    rs.borrow_mut().remove(&slot);
                }
            }
            return Err(e);
        }
        self.persist_slots();
        self.sync_timers();
        Ok(())
    }
}
