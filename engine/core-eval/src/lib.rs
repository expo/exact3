//! Selected Contract instructions. Evaluation only visits function pointers in the body.
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;
mod bounds;
mod callback;
pub mod calls;
mod expressions;
mod native_props;
mod record;
pub use record::untyped;
/// The `en-US` formatters, one source with the current engine's linked `format` module.
#[allow(dead_code)]
#[path = "../../../runner/src/format/mod.rs"]
mod format;
#[path = "../../../runner/src/lists.rs"]
mod lists;
pub use exact_core_route as routes;
#[path = "../../../runner/src/strings.rs"]
mod strings;
use exact_plan::{bytes::Reader, Opcode, Operand, Plan, SlotsId, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionSite {
    Gate,
    Argument(usize),
    List,
    Key,
}

/// The plan expression whose evaluation refused settlement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadSite {
    Derive(exact_plan::DerivesId),
    Binding(exact_plan::BindingsId),
    Resource(usize),
    Region(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Trap {
    Question {
        site: QuestionSite,
        cause: Box<Trap>,
    },
    Reader {
        site: ReadSite,
        cause: Box<Trap>,
    },
    NonFiniteSourceArgument {
        /// The send instruction, absent for a resource question.
        pc: Option<usize>,
        argument: usize,
    },
    Malformed {
        pc: usize,
    },
    StackUnderflow {
        pc: usize,
    },
    UnwrapNone {
        pc: usize,
    },
    TypeMismatch {
        pc: usize,
        op: Opcode,
    },
    WriteNotDeclared {
        pc: usize,
        slot: u32,
    },
    BadParam {
        pc: usize,
        index: u16,
    },
    BadScope {
        pc: usize,
        depth: u16,
    },
    BadField {
        pc: usize,
        index: u16,
    },
    BadJump {
        pc: usize,
        target: u32,
    },
    StringTooLong {
        pc: usize,
    },
    ValueTooLarge {
        pc: usize,
    },
    ValueTooDeep {
        pc: usize,
    },
    RangeCount {
        pc: usize,
        non_finite: bool,
    },
    PathParameter {
        pc: usize,
    },
    IterationLimit {
        pc: usize,
    },
    Arity {
        pc: usize,
        expected: usize,
    },
    CallDepth {
        pc: usize,
    },
    CallLimit {
        pc: usize,
    },
    /// A row key evaluated to a number that is not finite.
    NonFiniteKey {
        pc: usize,
    },
    NoResult,
    /// A selected region's refusal key, followed by a sentence with the repair.
    Constraint(&'static str),
    /// A row's initializer left its slot a value the slot does not hold: a number that
    /// is not finite when the value is otherwise of the slot's type, else another kind.
    SlotValue {
        slot: usize,
        typed: bool,
    },
    /// A marked action write site refused capture (e.g. draw mismatch, row/set shape, bound).
    MissingCapability {
        pc: usize,
        capability: &'static str,
    },
    /// Durable origin collection edit refused (`LLP 1228.001` D2).
    CollectionRefused {
        reason: String,
    },
    /// Turn aborted cleanly by a runtime guard (`Opcode::AbortTurn`, `LLP 1228.001` D1).
    TurnAborted {
        pc: usize,
    },
    /// Checked Slate numeric fault (`i53` overflow, division/remainder by zero, non-finite float, or out-of-range `FloatToInt`; `LLP 1229.001` D3.2).
    NumericFault {
        pc: usize,
    },
    /// Synchronous `Opcode::Emit` chain exceeded `MAX_EMIT_DEPTH` (`LLP 1229.003` D3.2).
    EmitDepthExceeded {
        pc: usize,
    },
    /// Live or dirty component frames exceeded `MAX_LIVE_FRAMES` (`LLP 1229.003` D4.2).
    FrameLimitExceeded,
    /// Non-interactive Slate send exceeded declared queue/parallel capacity (`LLP 1229.002` D1.4).
    QueueFull {
        pc: usize,
    },
}

/// Staged origin collection write emitted by [`Opcode::CollectionWrite`] (`LLP 1228.001` D2).
#[derive(Debug, Clone, PartialEq)]
pub struct CollectionWriteIntent {
    /// Row index in `Plan::collection_writes`.
    pub write_site: u16,
    /// Row index in `Plan::collections`.
    pub collection: u32,
    /// Authored write-site group identity (`site_group`).
    pub site_group: u16,
    /// Write operation verb (`Add | Put | Set | Remove`).
    pub verb: exact_plan::CollectionWriteVerb,
    /// Evaluated write payload record or string key.
    pub payload: Value,
    /// Deterministic 32-hex generated key for `Add` (`None` for `Put`/`Set`/`Remove`).
    pub drawn_key: Option<String>,
}

impl Trap {
    /// An enclosing region preserves the inner binding or region that raised the trap.
    pub fn at(self, site: ReadSite) -> Self {
        match self {
            Self::Reader { .. } | Self::SlotValue { .. } => self,
            cause => Self::Reader {
                site,
                cause: Box::new(cause),
            },
        }
    }

    pub fn asking(self, site: QuestionSite) -> Self {
        Self::Question {
            site,
            cause: Box::new(self),
        }
    }

    fn bound(&self) -> &'static str {
        match self {
            Self::StringTooLong { .. } => ": past the 64 MiB a string may hold",
            Self::ValueTooLarge { .. } => ": past the 16,777,216 nodes or 64 MiB a value may hold",
            Self::ValueTooDeep { .. } => ": past 64 levels",
            Self::IterationLimit { .. } => ": past the 65,536 list steps one evaluation may take",
            Self::CallLimit { .. } => ": past the 65,536 derive calls one evaluation may take",
            Self::CallDepth { .. } => ": past 64 derive call levels",
            _ => "",
        }
    }

    /// The evaluation recorded in a failed request's public message.
    pub fn request_message(&self, plan: &Plan) -> String {
        match self {
            Self::Reader {
                site: ReadSite::Derive(id),
                cause,
            } => {
                format!(
                    "Trap({cause:?}) in derive {:?}{}",
                    plan.str(plan.derive(*id).name),
                    cause.bound()
                )
            }
            Self::Reader {
                site: ReadSite::Resource(index),
                cause,
            } => {
                let name = plan.str(plan.resources[*index].name);
                match &**cause {
                    Self::Question { site, cause } => {
                        let place = match site {
                            QuestionSite::Gate => "gate".into(),
                            QuestionSite::Argument(n) => format!("argument {}", n + 1),
                            QuestionSite::List => "each subject".into(),
                            QuestionSite::Key => "each key".into(),
                        };
                        format!(
                            "Trap({cause:?}) in resource {name:?} {place}{}",
                            cause.bound()
                        )
                    }
                    Self::NonFiniteKey { .. } => format!("ResourceKey {{ resource: {name:?} }}"),
                    _ => self.message(plan),
                }
            }
            Self::Reader {
                site: ReadSite::Region(region),
                cause,
            } if matches!(**cause, Self::NonFiniteKey { .. }) => {
                format!("Instance(KeyKind {{ region: RegionsId({region}) }})")
            }
            _ => self.message(plan),
        }
    }

    pub fn constraint(&self) -> Option<&'static str> {
        match self {
            Self::Constraint(message) => {
                Some(message.split_once(". ").map_or(*message, |(key, _)| key))
            }
            Self::Reader { cause, .. } | Self::Question { cause, .. } => cause.constraint(),
            _ => None,
        }
    }

    /// Format a trap against the plan that supplied its expression and instruction offset.
    pub fn message(&self, plan: &Plan) -> String {
        match self {
            Self::Question { cause, .. } => cause.message(plan),
            Self::Constraint(message) => (*message).to_owned(),
            Self::Reader { site, cause } => {
                let place = match *site {
                    ReadSite::Derive(id) => format!("derive `{}`", plan.str(plan.derive(id).name)),
                    ReadSite::Resource(i) => {
                        format!("resource `{}`", plan.str(plan.resources[i].name))
                    }
                    ReadSite::Binding(id) => format!("binding {}", id.0),
                    ReadSite::Region(i) => format!("region {i}"),
                };
                format!("{place} refused because {}", cause.message(plan))
            }
            Self::NonFiniteSourceArgument { pc, argument } => {
                let detail = format!(
                    "source argument {} contains a non-finite number",
                    argument + 1
                );
                match pc {
                    Some(pc) => format!("{detail} at byte {pc}"),
                    None => detail,
                }
            }
            Self::RangeCount { pc, .. } => {
                format!("range requires a finite, nonnegative whole count at byte {pc}")
            }
            Self::NonFiniteKey { pc } => {
                format!("the row key contains a non-finite number at byte {pc}")
            }
            Self::PathParameter { pc } => {
                format!("the path parameter is empty or a dot segment at byte {pc}")
            }
            Self::SlotValue { slot, typed } => {
                let name = plan.str(plan.slots[*slot].name);
                let held = if *typed {
                    "a number that is not finite"
                } else {
                    "a value of the wrong type"
                };
                format!("slot `{name}` initialized with {held}")
            }
            Self::MissingCapability { pc, capability } => {
                format!("{capability} at byte {pc}")
            }
            Self::CollectionRefused { reason } => reason.clone(),
            Self::TurnAborted { pc } => format!("turn aborted by guard at byte {pc}"),
            Self::QueueFull { pc } => format!("send queue full at byte {pc}"),
            Self::NumericFault { pc } => format!("numeric fault at byte {pc}"),
            Self::EmitDepthExceeded { pc } => {
                format!("synchronous emit depth exceeded at byte {pc}")
            }
            Self::FrameLimitExceeded => "component frame limit exceeded".to_owned(),
            e => format!("{e:?}"),
        }
    }

    /// A refusal under the reference's rules, which a text or test-id binding
    /// turns into an unset value instead of failing its turn.
    pub fn refused(&self) -> bool {
        matches!(
            self,
            Self::PathParameter { .. }
                | Self::StringTooLong { .. }
                | Self::ValueTooLarge { .. }
                | Self::ValueTooDeep { .. }
                | Self::RangeCount { .. }
                | Self::IterationLimit { .. }
        )
    }
}

pub use exact_core::vm::action::{held_bits, ValueError, ONE_NAN};

/// Values crossing a state or authored argument boundary must be finite.
/// A compiler capture keeps the expression's ordinary type.
pub fn check_value(
    p: &Plan,
    ty: exact_plan::TypesId,
    v: &Value,
    capture: bool,
) -> Result<(), ValueError> {
    if capture {
        return v.typed(p, ty).then_some(()).ok_or(ValueError::Type);
    }
    if !v.conforms(p, ty) {
        return Err(if v.typed(p, ty) {
            ValueError::NonFinite
        } else {
            ValueError::Type
        });
    }
    if v.text_len() > exact_plan::strings::MAX_STRING {
        return Err(ValueError::StringTooLong);
    }
    Ok(())
}

/// A body reads its caller's snapshot. Only an action has a write set.
pub trait Scope {
    fn routes(&self) -> Option<&routes::Routes> {
        None
    }
    fn note_route_reset(&mut self) {}
    fn clock(&mut self) -> Option<f64> {
        None
    }
    fn geometry(
        &mut self,
        _op: exact_plan::Stdlib,
        _args: &[Value],
        pc: usize,
    ) -> Result<Value, Trap> {
        Err(Trap::MissingCapability {
            pc,
            capability: "geometry",
        })
    }
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap>;
    fn derive(&mut self, _index: u32, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    fn resource(&mut self, _index: u32, _part: ResourcePart, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    /// A derive's lowered body, which the scope that owns the plan's derives holds.
    fn executable(&self, id: u32) -> Option<alloc::rc::Rc<[Step]>>;
    /// The frame depth a region's owner sits at; `None` region names the root.
    fn cut(&self, region: Option<u32>) -> Option<u16>;
    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadParam { pc, index })
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadScope { pc, depth })
    }
    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadScope { pc, depth })
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadScope { pc, depth })
    }
    fn store(&mut self, slot: SlotsId, _: Value, pc: usize) -> Result<(), Trap> {
        Err(Trap::WriteNotDeclared { pc, slot: slot.0 })
    }
    fn refresh(&mut self, _resource: usize, pc: usize) -> Result<(), Trap> {
        Err(Trap::Malformed { pc })
    }
    fn mutation(&mut self, _index: usize, _failed: bool, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    fn resource_failure(&mut self, _index: usize, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    fn mutation_failure(&mut self, _index: usize, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    fn send(
        &mut self,
        _index: usize,
        _source: exact_plan::StrId,
        _args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap> {
        Err(Trap::Malformed { pc })
    }
    fn command(
        &mut self,
        _name: exact_plan::StrId,
        _args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap> {
        Err(Trap::Malformed { pc })
    }
    /// Stage a typed origin collection write (`LLP 1228.001` D2).
    fn collection_write(&mut self, _site: u16, _payload: Value, pc: usize) -> Result<Value, Trap> {
        Err(Trap::MissingCapability {
            pc,
            capability: "collection.write",
        })
    }
    /// Read a packed collection or named write-site status facet (`LLP 1228.001` D2).
    fn collection_status(&mut self, _packed: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::MissingCapability {
            pc,
            capability: "collection.status",
        })
    }
    /// Read a fixed-enum host environment value (`Opcode::LoadEnv`, `LLP 1228.002` D1.1).
    fn load_env(&self, _key: exact_plan::EnvKey, pc: usize) -> Result<Value, Trap> {
        Err(Trap::MissingCapability {
            pc,
            capability: "env.load",
        })
    }
    /// Whether this scope evaluates a PIC `ComponentDef` (`def_id >= 1`) whose operands index
    /// def-local slices and `def_imports` rather than global root tables (`LLP 1229.003` D4.1).
    fn is_pic_def(&self) -> bool {
        false
    }
    /// Whether string `<`/`<=`/`>`/`>=` uses Unicode scalar order (`U+E000 < U+10000`, `LLP 1229.001` D3.1).
    fn unicode_scalar_order(&self) -> bool {
        false
    }
    /// Resolve a string operand (`Opcode::Str`, `Send`, `Command`) against root or PIC `def_imports`.
    fn resolve_str<'a>(&'a self, plan: &'a Plan, index: u32, pc: usize) -> Result<&'a str, Trap> {
        plan.strings
            .get(index as usize)
            .ok_or(Trap::Malformed { pc })
    }
    /// Resolve `Opcode::Record(type_idx)` field arity against root or PIC `def_imports(Type)`.
    fn resolve_record_arity(&self, plan: &Plan, index: u32, pc: usize) -> Result<usize, Trap> {
        plan.types
            .get(index as usize)
            .map(|t| t.fields.len as usize)
            .ok_or(Trap::Malformed { pc })
    }
    /// Upper bound for `slots` indices in the current def.
    fn resolve_slot_len(&self, plan: &Plan) -> usize {
        plan.slots.len()
    }
    /// Upper bound for `derives` indices in the current def.
    fn resolve_derive_len(&self, plan: &Plan) -> usize {
        plan.derives.len()
    }
    /// Upper bound for `resources` indices in the current def.
    fn resolve_resource_len(&self, plan: &Plan) -> usize {
        plan.resources.len()
    }
    /// Upper bound for `mutations` indices in the current def.
    fn resolve_mutation_len(&self, plan: &Plan) -> usize {
        plan.mutations.len()
    }
    /// Upper bound for `Str` operand indices in the current def.
    fn resolve_str_len(&self, plan: &Plan) -> usize {
        plan.strings.len()
    }
    /// Evaluate a derive threading shared [`Fuel`] and recursion `depth` across nested PIC/root derives.
    fn eval_derive_with_fuel(
        &mut self,
        index: u32,
        _fuel: &mut Fuel,
        _depth: usize,
        pc: usize,
    ) -> Result<Value, Trap> {
        self.derive(index, pc)
    }
    /// Read `Opcode::CurrentResource(index)`.
    fn current_resource(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        self.resource(index, ResourcePart::Current, pc)
    }
    /// Read `Opcode::ResourcePhase(index, kind)` (`LLP 1229.005` D2.4).
    fn resource_phase(&mut self, _index: u32, _kind: u8, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    /// Read `Opcode::LoadResourceCurrent(index)` (`option<T>`, `LLP 1229.005` D2.4).
    fn load_resource_current(&mut self, _index: u32, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    /// Read `Opcode::MutationPhase(index, kind)` (`LLP 1229.005` D2.4).
    fn mutation_phase(&mut self, _index: u32, _kind: u8, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    /// Read `Opcode::MutationPhaseKeyed(index, kind)` with popped `key` (`LLP 1229.005` D2.4).
    fn mutation_phase_keyed(
        &mut self,
        _index: u32,
        _kind: u8,
        _key: Value,
        pc: usize,
    ) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    /// Read a shared session cell (`Opcode::LoadSessionSlot`, `LLP 1229.003` D3.3).
    fn load_session_slot(&mut self, _index: u32, pc: usize) -> Result<Value, Trap> {
        Err(Trap::MissingCapability {
            pc,
            capability: "session.slot",
        })
    }
    /// Stage a write to a shared session cell (`Opcode::StoreSessionSlot`, `LLP 1229.003` D3.3).
    fn store_session_slot(&mut self, _index: u32, _value: Value, pc: usize) -> Result<(), Trap> {
        Err(Trap::MissingCapability {
            pc,
            capability: "session.slot",
        })
    }
    /// Synchronous `Opcode::Emit(event_idx, arity)` parent re-entry (`LLP 1229.003` D3.2).
    fn emit_event(
        &mut self,
        _event_idx: u16,
        _args: Vec<Value>,
        _fuel: &mut Fuel,
        pc: usize,
    ) -> Result<exact_core_frames_api::EmitOutcome, Trap> {
        Err(Trap::MissingCapability {
            pc,
            capability: "component.emit",
        })
    }
    /// Journal a refused intent; the caller keeps it only when its turn commits.
    fn refuse(&mut self, _intent: &str, _message: &str) {}
    /// The cells this scope's reads are recorded in, for a scope that records them; a
    /// nested scope answers with its outer scope's.
    fn reads(&mut self) -> Option<&mut alloc::collections::BTreeSet<usize>> {
        None
    }
}

#[derive(Clone, Copy)]
pub enum ResourcePart {
    Value,
    Pending,
    Failed,
    Current,
}

#[derive(Clone)]
pub struct Step {
    pub run: fn(&mut Frame<'_>, &Step) -> Result<(), Trap>,
    pub pc: usize,
    pub operand: u64,
}
impl Step {
    fn mismatch(&self, op: Opcode) -> Trap {
        Trap::TypeMismatch { pc: self.pc, op }
    }
}
pub struct Frame<'a> {
    steps: &'a [Step],
    callbacks: Vec<callback::Callback>,
    locals: Vec<Value>,
    pub plan: &'a Plan,
    pub scope: &'a mut dyn Scope,
    stack: Vec<Value>,
    next: usize,
    fuel: &'a mut Fuel,
    depth: usize,
    cut: u16,
    result: Option<Value>,
}
impl Frame<'_> {
    fn wire(&self, index: usize) -> u32 {
        self.steps.get(index).map_or_else(
            || self.steps.last().map_or(0, |s| s.pc as u32 + 1),
            |s| s.pc as u32,
        )
    }
    /// A table operand of a plan that may not be the one the body came from.
    fn index(&self, s: &Step, len: usize) -> Result<u32, Trap> {
        (s.operand < len as u64)
            .then_some(s.operand as u32)
            .ok_or(Trap::Malformed { pc: s.pc })
    }
    fn pop(&mut self, pc: usize) -> Result<Value, Trap> {
        self.stack.pop().ok_or(Trap::StackUnderflow { pc })
    }
}

pub fn run(steps: &[Step], plan: &Plan, scope: &mut dyn Scope) -> Result<Value, Trap> {
    evaluate(steps, plan, scope, &mut Fuel::default(), 0, 0)
}

/// Evaluate `steps` threading caller-owned [`Fuel`] and call `depth` (shared across
/// nested PIC derives and synchronous `emit` re-entry, `LLP 1229.003` D4.1).
pub fn run_with_fuel(
    steps: &[Step],
    plan: &Plan,
    scope: &mut dyn Scope,
    fuel: &mut Fuel,
    depth: usize,
    cut: u16,
) -> Result<Value, Trap> {
    evaluate(steps, plan, scope, fuel, depth, cut)
}

/// Evaluate an expression unit with pre-populated outer locals (used for marked write arguments).
pub fn run_with_locals(
    steps: &[Step],
    plan: &Plan,
    scope: &mut dyn Scope,
    locals: &[Value],
) -> Result<Value, Trap> {
    let mut fuel = Fuel::default();
    let mut f = Frame {
        steps,
        callbacks: Vec::new(),
        locals: locals.to_vec(),
        plan,
        scope,
        stack: Vec::new(),
        next: 0,
        fuel: &mut fuel,
        depth: 0,
        cut: 0,
        result: None,
    };
    loop {
        if let Some(c) = f.callbacks.last() {
            if f.next == c.end {
                let pc = f.wire(c.end) as usize;
                (c.resume)(&mut f, pc)?;
                continue;
            }
        }
        let Some(step) = steps.get(f.next) else {
            return Err(Trap::NoResult);
        };
        f.next += 1;
        (step.run)(&mut f, step)?;
        if let Some(result) = f.result.take() {
            return Ok(result);
        }
    }
}

/// Run `steps` while observing marked bytecode offsets (`markers`, ascending) in the outer frame.
/// When a marker binds a local (`code[pc + 1] == BindLocal`), `at` returns the bound key which
/// is pushed in place of the marker's `None` step.
pub fn run_marked<F>(
    steps: &[Step],
    code: &[u8],
    plan: &Plan,
    scope: &mut dyn Scope,
    markers: &[u32],
    mut at: F,
) -> Result<Value, Trap>
where
    F: FnMut(usize, &mut dyn Scope, &[Value], bool) -> Result<Option<Value>, Trap>,
{
    let mut fuel = Fuel::default();
    let mut f = Frame {
        steps,
        callbacks: Vec::new(),
        locals: Vec::new(),
        plan,
        scope,
        stack: Vec::new(),
        next: 0,
        fuel: &mut fuel,
        depth: 0,
        cut: 0,
        result: None,
    };
    loop {
        if let Some(c) = f.callbacks.last() {
            if f.next == c.end {
                let pc = f.wire(c.end) as usize;
                (c.resume)(&mut f, pc)?;
                continue;
            }
        }
        let Some(step) = steps.get(f.next) else {
            return Err(Trap::NoResult);
        };
        if f.callbacks.is_empty() {
            if let Ok(index) = markers.binary_search(&(step.pc as u32)) {
                let binds_id = code.get(step.pc + 1) == Some(&(Opcode::BindLocal as u8));
                let made = at(index, f.scope, &f.locals, binds_id)?;
                if binds_id {
                    let key = made.ok_or(Trap::Malformed { pc: step.pc })?;
                    f.stack.push(key);
                    f.next += 1;
                    continue;
                }
            }
        }
        f.next += 1;
        (step.run)(&mut f, step)?;
        if let Some(result) = f.result.take() {
            return Ok(result);
        }
    }
}

/// Shared execution budget threaded across nested derives and `emit` re-entry.
#[derive(Default)]
pub struct Fuel {
    pub lists: usize,
    pub calls: usize,
}
fn evaluate(
    steps: &[Step],
    plan: &Plan,
    scope: &mut dyn Scope,
    fuel: &mut Fuel,
    depth: usize,
    cut: u16,
) -> Result<Value, Trap> {
    let mut f = Frame {
        steps,
        callbacks: Vec::new(),
        locals: Vec::new(),
        plan,
        scope,
        stack: Vec::new(),
        next: 0,
        fuel,
        depth,
        cut,
        result: None,
    };
    loop {
        if let Some(c) = f.callbacks.last() {
            if f.next == c.end {
                let pc = f.wire(c.end) as usize;
                (c.resume)(&mut f, pc)?;
                continue;
            }
        }
        let Some(step) = steps.get(f.next) else {
            return Err(Trap::NoResult);
        };
        f.next += 1;
        (step.run)(&mut f, step)?;
        if let Some(result) = f.result.take() {
            return Ok(result);
        }
    }
}

pub mod op {
    use super::*;
    pub use crate::callback::{bind, drop_local, filter, local, map};
    pub use crate::expressions::equal;
    pub use crate::expressions::*;
    pub fn number(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        f.stack.push(Value::Number(f64::from_bits(s.operand)));
        Ok(())
    }
    /// Pure kernel leaf for `Opcode::StoreLocal(idx)` (`LLP 1228.001` D1); stripped when unused.
    #[inline]
    pub fn exec_store_local(
        in_callback: bool,
        locals: &mut [Value],
        idx: u16,
        value: Value,
        pc: usize,
    ) -> Result<(), Trap> {
        if in_callback {
            return Err(Trap::Malformed { pc });
        }
        let slot = locals
            .get_mut(idx as usize)
            .ok_or(Trap::BadScope { pc, depth: idx })?;
        *slot = value;
        Ok(())
    }
    /// Pure kernel leaf for `Opcode::AbortTurn` (`LLP 1228.001` D1); stripped when unused.
    #[inline]
    pub fn exec_abort_turn(in_callback: bool, pc: usize) -> Result<(), Trap> {
        if in_callback {
            return Err(Trap::Malformed { pc });
        }
        Err(Trap::TurnAborted { pc })
    }
    /// Pop 1 value and overwrite frame-base-relative local `idx` (`Turn`-only, `LLP 1228.001` D1).
    pub fn store_local(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let value = f.pop(s.pc)?;
        exec_store_local(
            !f.callbacks.is_empty(),
            &mut f.locals,
            s.operand as u16,
            value,
            s.pc,
        )
    }
    /// Immediately abort the current turn and roll back all staged L1 effects (`LLP 1228.001` D1).
    pub fn abort_turn(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        exec_abort_turn(!f.callbacks.is_empty(), s.pc)
    }
    /// Stage a typed origin collection write (`LLP 1228.001` D2); stripped when unused.
    pub fn collection_write(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        if !f.callbacks.is_empty() {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let payload = f.pop(s.pc)?;
        let out = f.scope.collection_write(s.operand as u16, payload, s.pc)?;
        f.stack.push(out);
        Ok(())
    }
    /// Read a packed collection or named write-site status facet (`LLP 1228.001` D2); stripped when unused.
    pub fn collection_status(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let out = f.scope.collection_status(s.operand as u16, s.pc)?;
        f.stack.push(out);
        Ok(())
    }
    /// Read a fixed-enum host environment value (`Opcode::LoadEnv`, `LLP 1228.002` D1.1); stripped when unused.
    pub fn load_env(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let key =
            exact_plan::EnvKey::from_wire(s.operand as u8).ok_or(Trap::Malformed { pc: s.pc })?;
        let out = f.scope.load_env(key, s.pc)?;
        f.stack.push(out);
        Ok(())
    }
    pub fn string(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let text = f.scope.resolve_str(f.plan, s.operand as u32, s.pc)?;
        f.stack.push(Value::str(text));
        Ok(())
    }
    pub fn load_slot(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let slot = f.index(s, f.scope.resolve_slot_len(f.plan))?;
        if f.depth != 0 && !f.scope.is_pic_def() {
            if let Some(owner) = f.plan.slot(SlotsId(slot)).owner {
                let region = f.plan.arm(owner).region.0;
                if !f.scope.cut(Some(region)).is_some_and(|cut| cut >= f.cut) {
                    return Err(Trap::BadScope { pc: s.pc, depth: 0 });
                }
            }
        }
        f.stack.push(f.scope.slot(SlotsId(slot), s.pc)?);
        Ok(())
    }
    pub fn load_derive(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let derive = f.index(s, f.scope.resolve_derive_len(f.plan))?;
        let value = if f.scope.is_pic_def() {
            if f.depth >= 64 {
                return Err(Trap::CallDepth { pc: s.pc });
            }
            f.fuel.calls += 1;
            if f.fuel.calls > 65_536 {
                return Err(Trap::CallLimit { pc: s.pc });
            }
            f.scope
                .eval_derive_with_fuel(derive, f.fuel, f.depth + 1, s.pc)?
        } else if let Some(row) = f.plan.unsettled_body(derive) {
            let region = row.owner.map(|id| f.plan.arm(id).region.0);
            let cut = f
                .scope
                .cut(region)
                .filter(|cut| *cut >= f.cut)
                .ok_or(Trap::BadScope { pc: s.pc, depth: 0 })?;
            if f.depth >= 64 {
                return Err(Trap::CallDepth { pc: s.pc });
            }
            f.fuel.calls += 1;
            if f.fuel.calls > 65_536 {
                return Err(Trap::CallLimit { pc: s.pc });
            }
            let body = f
                .scope
                .executable(derive)
                .ok_or(Trap::Malformed { pc: s.pc })?;
            evaluate(&body, f.plan, f.scope, f.fuel, f.depth + 1, cut)?
        } else {
            f.scope.derive(derive, s.pc)?
        };
        f.stack.push(value);
        Ok(())
    }
    fn resource(f: &mut Frame<'_>, s: &Step, part: ResourcePart) -> Result<(), Trap> {
        let index = f.index(s, f.scope.resolve_resource_len(f.plan))?;
        f.stack.push(f.scope.resource(index, part, s.pc)?);
        Ok(())
    }
    pub fn load_resource(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        resource(f, s, ResourcePart::Value)
    }
    pub fn pending_resource(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        resource(f, s, ResourcePart::Pending)
    }
    pub fn failure_resource(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = f.index(s, f.scope.resolve_resource_len(f.plan))?;
        f.stack
            .push(f.scope.resource_failure(index as usize, s.pc)?);
        Ok(())
    }
    pub fn failed_resource(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        resource(f, s, ResourcePart::Failed)
    }
    pub fn current_resource(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = f.index(s, f.scope.resolve_resource_len(f.plan))?;
        f.stack.push(f.scope.current_resource(index, s.pc)?);
        Ok(())
    }
    pub fn resource_phase(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = (s.operand >> 8) as u32;
        let kind = (s.operand & 0xff) as u8;
        if (index as usize) >= f.scope.resolve_resource_len(f.plan) || kind > 7 {
            return Err(Trap::Malformed { pc: s.pc });
        }
        f.stack.push(f.scope.resource_phase(index, kind, s.pc)?);
        Ok(())
    }
    pub fn load_resource_current(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = f.index(s, f.scope.resolve_resource_len(f.plan))?;
        f.stack.push(f.scope.load_resource_current(index, s.pc)?);
        Ok(())
    }
    pub fn mutation_phase(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = (s.operand >> 8) as u32;
        let kind = (s.operand & 0xff) as u8;
        if (index as usize) >= f.scope.resolve_mutation_len(f.plan) || kind > 5 {
            return Err(Trap::Malformed { pc: s.pc });
        }
        f.stack.push(f.scope.mutation_phase(index, kind, s.pc)?);
        Ok(())
    }
    pub fn mutation_phase_keyed(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = (s.operand >> 8) as u32;
        let kind = (s.operand & 0xff) as u8;
        if (index as usize) >= f.scope.resolve_mutation_len(f.plan) || kind > 2 {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let key = f.pop(s.pc)?;
        f.stack
            .push(f.scope.mutation_phase_keyed(index, kind, key, s.pc)?);
        Ok(())
    }
    pub fn string_scalar_compare(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let kind = s.operand as u8;
        if kind > 3 {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let rhs = f.pop(s.pc)?;
        let lhs = f.pop(s.pc)?;
        let (Some(a), Some(b)) = (lhs.as_str(), rhs.as_str()) else {
            return Err(s.mismatch(Opcode::StringScalarCompare));
        };
        let ord = a.cmp(b);
        let out = match kind {
            0 => ord.is_lt(),
            1 => ord.is_le(),
            2 => ord.is_gt(),
            _ => ord.is_ge(),
        };
        f.stack.push(Value::Bool(out));
        Ok(())
    }
    pub fn refresh(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = f.index(s, f.scope.resolve_resource_len(f.plan))?;
        if f.depth != 0 || !f.callbacks.is_empty() {
            return Err(Trap::Malformed { pc: s.pc });
        }
        f.scope.refresh(index as usize, s.pc)
    }
    pub fn pending_mutation(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        mutation(f, s, false)
    }
    pub fn failed_mutation(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        mutation(f, s, true)
    }
    pub fn failure_mutation(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = f.index(s, f.scope.resolve_mutation_len(f.plan))?;
        f.stack
            .push(f.scope.mutation_failure(index as usize, s.pc)?);
        Ok(())
    }
    fn mutation(f: &mut Frame<'_>, s: &Step, failed: bool) -> Result<(), Trap> {
        let index = f.index(s, f.scope.resolve_mutation_len(f.plan))?;
        f.stack
            .push(f.scope.mutation(index as usize, failed, s.pc)?);
        Ok(())
    }
    pub fn send(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let index = (s.operand >> 40) as usize;
        let source = exact_plan::StrId(((s.operand >> 16) & 0xff_ffff) as u32);
        let arity = (s.operand as u16) as usize;
        if f.depth != 0
            || !f.callbacks.is_empty()
            || index >= f.scope.resolve_mutation_len(f.plan)
            || source.0 as usize >= f.scope.resolve_str_len(f.plan)
        {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let start = f
            .stack
            .len()
            .checked_sub(arity)
            .ok_or(Trap::StackUnderflow { pc: s.pc })?;
        let args = f.stack.split_off(start);
        f.scope.send(index, source, args, s.pc)
    }
    pub fn command(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let name = exact_plan::StrId((s.operand >> 16) as u32);
        let arity = (s.operand & 0xffff) as usize;
        if f.depth != 0
            || !f.callbacks.is_empty()
            || name.0 as usize >= f.scope.resolve_str_len(f.plan)
        {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let start = f
            .stack
            .len()
            .checked_sub(arity)
            .ok_or(Trap::StackUnderflow { pc: s.pc })?;
        let args = f.stack.split_off(start);
        f.scope.command(name, args, s.pc)
    }
    pub fn store_slot(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let slot = f.index(s, f.scope.resolve_slot_len(f.plan))?;
        if !f.callbacks.is_empty() {
            return Err(Trap::Malformed { pc: s.pc });
        }
        if f.depth != 0 {
            return Err(Trap::WriteNotDeclared { pc: s.pc, slot });
        }
        let value = f.pop(s.pc)?;
        f.scope.store(SlotsId(slot), value, s.pc)
    }
    pub fn load_session_slot(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let out = f.scope.load_session_slot(s.operand as u32, s.pc)?;
        f.stack.push(out);
        Ok(())
    }
    pub fn store_session_slot(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        if !f.callbacks.is_empty() || f.depth != 0 {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let value = f.pop(s.pc)?;
        f.scope.store_session_slot(s.operand as u32, value, s.pc)
    }
    /// Synchronous `Opcode::Emit(event_idx, arity)` parent re-entry (`LLP 1229.003` D3.2).
    pub fn emit(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        if !f.callbacks.is_empty() || f.depth != 0 {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let event_idx = ((s.operand >> 8) & 0xffff) as u16;
        let arity = (s.operand & 0xff) as usize;
        let start = f
            .stack
            .len()
            .checked_sub(arity)
            .ok_or(Trap::StackUnderflow { pc: s.pc })?;
        if start != 0 {
            return Err(Trap::Malformed { pc: s.pc });
        }
        let args = f.stack.split_off(start);
        if f.scope.emit_event(event_idx, args, f.fuel, s.pc)?
            == exact_core_frames_api::EmitOutcome::PendingRetired
        {
            f.result = Some(Value::Unit);
        }
        Ok(())
    }
    pub fn native_props(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let count = (s.operand as usize)
            .checked_mul(2)
            .ok_or(Trap::StackUnderflow { pc: s.pc })?;
        let start = f
            .stack
            .len()
            .checked_sub(count)
            .ok_or(Trap::StackUnderflow { pc: s.pc })?;
        let pairs = f.stack.split_off(start);
        let json = native_props::serialize(&pairs).ok_or(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::NativeProps,
        })?;
        if json.len() > exact_plan::strings::MAX_STRING {
            return Err(Trap::StringTooLong { pc: s.pc });
        }
        f.stack.push(Value::str(&json));
        Ok(())
    }
    pub fn finish(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        if !f.callbacks.is_empty() {
            return Err(Trap::Malformed { pc: s.pc });
        }
        f.result = Some(f.stack.pop().unwrap_or(Value::Unit));
        Ok(())
    }
}

type Handler = fn(&mut Frame<'_>, &Step) -> Result<(), Trap>;
/// The compiler's selection table. The runtime receives only the selected steps.
macro_rules! handlers {
    ($($op:ident => $run:ident),+ $(,)?) => {
        fn select(op: Opcode) -> Option<(Handler, &'static str)> {
            match op { $(Opcode::$op => Some((op::$run, concat!("op::", stringify!($run)))),)+ _ => None }
        }
        pub fn supported_opcode(op:Opcode)->bool{matches!(op,Opcode::Call|$(Opcode::$op)|+)}
        pub fn handler(op: Opcode) -> Option<Handler> {
            select(op).map(|(run, _)| run)
        }
        #[inline(never)]
        pub fn supports(name: &str) -> bool {
            matches!(name, "Call" | $(stringify!($op))|+)
        }
    };
}
handlers! {
    Number => number, Int => int_lit, Str => string, LoadSlot => load_slot,
    LoadDerive => load_derive, StoreSlot => store_slot, Return => finish,
    LoadResource => load_resource, PendingResource => pending_resource, FailedResource => failed_resource, FailureResource => failure_resource, CurrentResource => current_resource,
    ResourcePhase => resource_phase, LoadResourceCurrent => load_resource_current,
    Refresh => refresh,
    Command => command,
    Send => send, PendingMutation => pending_mutation, FailedMutation => failed_mutation, FailureMutation => failure_mutation,
    MutationPhase => mutation_phase, MutationPhaseKeyed => mutation_phase_keyed,
    StringScalarCompare => string_scalar_compare,
    Unit => unit, Bool => boolean, Add => add, Sub => sub, Mul => mul, Div => div, Rem => rem, Neg => neg, Field => field, Concat => concat, Eq => equal, Ne => equal,
    I53Add => i53_add, I53Sub => i53_sub, I53Mul => i53_mul, I53Div => i53_div, I53Rem => i53_rem, I53Neg => i53_neg,
    IntToFloat => int_to_float, FloatToInt => float_to_int,
    Lt => less, Le => at_most, Gt => greater, Ge => at_least, Not => not, JumpIfNone => if_none, Pop => pop, Unwrap => unwrap,
    Jump => jump, JumpIfFalse => conditional, LoadItem => item, LoadBound => bound, LoadIndex => index, LoadParam => param,
    BindLocal => bind, LoadLocal => local, DropLocal => drop_local, Map => map, Filter => filter,
    Record => record, List => list, NativeProps => native_props, Some => some, None => none,
    CollectionWrite => collection_write, CollectionStatus => collection_status,
    StoreLocal => store_local, AbortTurn => abort_turn, LoadEnv => load_env,
    LoadSessionSlot => load_session_slot, StoreSessionSlot => store_session_slot, Emit => emit,
}

/// Decode one validated wire instruction using the format's operand table.
pub fn instruction(r: &mut Reader<'_>) -> Result<(Opcode, [u64; 3]), Trap> {
    let pc = r.position();
    let malformed = |_| Trap::Malformed { pc };
    let op = Opcode::from_wire(r.u8().map_err(malformed)?).ok_or(Trap::Malformed { pc })?;
    let mut args = [0; 3];
    for (arg, operand) in args.iter_mut().zip(op.operands()) {
        *arg = match operand {
            Operand::U8 | Operand::Enum(_) => u64::from(r.u8().map_err(malformed)?),
            Operand::U16 => u64::from(r.u16().map_err(malformed)?),
            Operand::U32 | Operand::Idx(_) | Operand::Str => u64::from(r.u32().map_err(malformed)?),
            Operand::F64 => r.f64().map_err(malformed)?.to_bits(),
        };
    }
    Ok((op, args))
}

fn resolve(bytes: &[u8]) -> Result<Vec<(Step, &'static str)>, String> {
    let mut r = Reader::new(bytes);
    let mut steps = Vec::new();
    let mut jumps = Vec::new();
    while !r.is_empty() {
        let pc = r.position();
        let (op, args) = instruction(&mut r).map_err(|e| format!("{e:?}"))?;
        let ((run, name), operand) = if op == Opcode::Call {
            let roster =
                exact_plan::Stdlib::from_wire(args[0] as u8).ok_or("invalid roster operand")?;
            (
                calls::resolve_call(roster).ok_or_else(|| format!("stdlib.{}", roster.name()))?,
                roster.arity() as u64,
            )
        } else {
            (select(op).ok_or_else(|| format!("opcode.{op:?}"))?, args[0])
        };
        if matches!(
            op,
            Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone | Opcode::Map | Opcode::Filter
        ) {
            jumps.push(steps.len());
        }
        let operand = match op {
            Opcode::Ne => 1,
            Opcode::Send if args[0] < 1 << 24 && args[1] < 1 << 24 => {
                (args[0] << 40) | (args[1] << 16) | args[2]
            }
            Opcode::Send => return Err("send.operand-range".into()),
            Opcode::Command => (args[0] << 16) | (args[1] & 0xffff),
            Opcode::Emit => ((args[0] & 0xffff) << 8) | (args[1] & 0xff),
            Opcode::ResourcePhase | Opcode::MutationPhase | Opcode::MutationPhaseKeyed => {
                (args[0] << 8) | (args[1] & 0xff)
            }
            _ => operand,
        };
        steps.push((Step { run, pc, operand }, name));
    }
    for index in jumps {
        let target = steps[index].0.operand as usize;
        if target <= steps[index].0.pc {
            return Err(format!("backward jump at {}", steps[index].0.pc));
        }
        let next = if target == bytes.len() {
            steps.len()
        } else {
            steps
                .binary_search_by_key(&target, |(s, _)| s.pc)
                .map_err(|_| format!("invalid jump target {target}"))?
        };
        steps[index].0.operand = next as u64;
    }
    Ok(steps)
}

/// Dynamic loading for the hostless plan adapter.
pub fn lower(bytes: &[u8]) -> Result<Vec<Step>, String> {
    Ok(resolve(bytes)?.into_iter().map(|(step, _)| step).collect())
}

/// A compiler emits the selected roots as a Rust expression. A product
/// evaluates the resulting slice directly, without linking the resolver.
pub fn linked_body(bytes: &[u8]) -> Result<String, String> {
    linked_body_with_display_relocs(bytes, &[])
}

/// Emit a product-linked body whose display-only `Opcode::Str` instructions at
/// `reloc_pcs` splice their `StrId` operand dynamically from the OTA wire bytes
/// (`LLP 1229.003` D2.4).
pub fn linked_body_with_display_relocs(
    bytes: &[u8],
    reloc_pcs: &[usize],
) -> Result<String, String> {
    use core::fmt::Write;
    let mut source = String::from("&[\n");
    for (step, name) in resolve(bytes)? {
        if let Some(slot) = reloc_pcs.iter().position(|&pc| pc == step.pc) {
            writeln!(
                source,
                "    exact_core_eval::Step {{ run: exact_core_eval::{name}, pc: {}, operand: u32::from_le_bytes([d{slot}_0, d{slot}_1, d{slot}_2, d{slot}_3]) as u64 }},",
                step.pc
            )
            .unwrap();
        } else {
            writeln!(
                source,
                "    exact_core_eval::Step {{ run: exact_core_eval::{name}, pc: {}, operand: {} }},",
                step.pc, step.operand
            )
            .unwrap();
        }
    }
    source.push_str("]\n");
    Ok(source)
}

/// Canonical `Opcode::Eq` value equality (`LLP 1223.002` D1): IEEE-754 numbers
/// (`NaN === NaN` is `false`, `-0.0 === 0.0` is `true`), structural lists/records/options,
/// and exact UTF-16/UTF-8 strings. Returns `None` on mismatched value kinds.
pub fn equal(a: &Value, b: &Value) -> Option<bool> {
    expressions::compare(a, b, false)
}

/// Substitution preserves the sign of zero, including within records and lists.
pub fn equivalent(a: &Value, b: &Value) -> bool {
    expressions::compare(a, b, true) == Some(true)
}

/// A value as the core retains it: every NaN in it is the one NaN (LLP 1190 C10). A
/// value that holds no other NaN is returned as it is, without a copy, after one scan.
/// One that does is made again along the way to each such NaN alone: the number, and
/// each list, record and option that holds it. Every value beside that way is the
/// allocation it was, so an item of a list is the kept item still when another item of
/// the list holds a NaN.
pub fn one_nan(value: Value) -> Value {
    fn other(value: &Value) -> bool {
        match value {
            Value::Number(n) => n.is_nan() && n.to_bits() != ONE_NAN,
            Value::List(items) | Value::Record(items) => items.iter().any(other),
            Value::Option(Some(inner)) => other(inner),
            _ => false,
        }
    }
    /// `value`, which holds another NaN, with each made the one NaN.
    fn held(value: &Value) -> Value {
        let beside = |item: &Value| match other(item) {
            true => held(item),
            false => item.clone(),
        };
        match value {
            Value::Number(n) => Value::Number(f64::from_bits(held_bits(*n))),
            Value::List(items) => Value::list(items.iter().map(beside).collect()),
            Value::Record(items) => Value::record(items.iter().map(beside).collect()),
            Value::Option(Some(inner)) => Value::some(held(inner)),
            other => other.clone(),
        }
    }
    if other(&value) {
        held(&value)
    } else {
        value
    }
}
