//! A host that answers one call's requests and hands back completions between microtask
//! drains (LLP 1208 D5 Bar 1).
//!
//! An engine opened with [`crate::IbexEngine::with_turn_host`] installs one frozen global,
//! `__exact_turn_host(op, text)`, in every realm it makes, before lockdown and before the
//! module evaluates. It is a prelude capability: a module whose top level calls it is
//! evaluated fresh on every call instead of being kept as a template. The capability answers
//! through the engine's [`HostBinding`], which holds the [`TurnHost`] of a call made with
//! [`crate::IbexEngine::call_with_turn_host`] for that call only; on any other call, and
//! between calls, it is empty and the capability throws `TypeError`.
//!
//! Cost law of one call: the carrier calls the module's pump export once after each
//! microtask drain that leaves the call's promise pending, and stops at the first pump that
//! returns anything but `true`, so a call whose host queues `k` completions makes at most
//! `k + 1` pumps. Each pump is charged [`PUMP_FUEL`] units and checks the deadline before it
//! runs, so a pump that always returns `true` ends the turn with `TurnTimeout` within the
//! turn's fuel or deadline. Each host request is one capability call and one reply string.

use crate::is_callable;
use ibex_heap::{CellHeader, CellKind, PromiseCell};
use ibex_value::Value as JsValue;
use ibex_vm::cap_table::{CapCallback, CapSlot};
use ibex_vm::object::get_prop_result;
use ibex_vm::promise::PROMISE_PENDING;
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::{Vm, VmError};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The global the turn host's capability is installed as.
pub const TURN_HOST_GLOBAL: &str = "__exact_turn_host";

/// Fuel charged for each pump, as one host crossing: the default 50,000,000-unit turn
/// budget bounds a call at 50,000 pumps.
pub const PUMP_FUEL: u64 = 1_000;

/// Answers the requests one call's guest makes through `__exact_turn_host(op, text)`.
pub trait TurnHost {
    /// Maximum time in host requests excluded from one call's wall-clock deadline.
    /// Each request must enforce its own timeout while the VM cannot preempt it.
    fn wait_budget(&self) -> Duration {
        Duration::ZERO
    }

    /// The reply text for request `op` with payload `text`, or the message of the
    /// `TypeError` the guest sees.
    fn request(&mut self, op: &str, text: &str) -> Result<String, String>;
}

/// One call answered through a [`TurnHost`].
pub struct TurnCall {
    /// The host that answers the call's requests. The engine holds it only while the call
    /// runs; a request made while the caller holds a borrow of it throws `TypeError`.
    pub host: Rc<RefCell<dyn TurnHost>>,
    /// The export called after each microtask drain while the call's promise is pending; it
    /// returns `true` when it delivered a completion and anything else when none is left.
    pub pump: String,
    /// The call's entropy. `None` draws from the engine's session stream, as any other call
    /// does; `Some(seed)` gives the call its own stream, `AgentStream::new(seed, "")` from its
    /// start, so each such call sees the same draws (a deterministic replay).
    pub entropy_seed: Option<u64>,
}

type BoundHost = Option<Rc<RefCell<dyn TurnHost>>>;

/// The host of the call in progress, shared by every realm's capability; empty between
/// calls, so an idle engine holds no host.
#[derive(Clone, Default)]
pub(crate) struct HostBinding(Rc<Cell<BoundHost>>, Rc<Cell<Duration>>);

/// Empties its [`HostBinding`] when dropped, on every exit from the call that bound it.
pub(crate) struct BoundCall(Rc<Cell<BoundHost>>);

impl Drop for BoundCall {
    fn drop(&mut self) {
        drop(self.0.take());
    }
}

impl HostBinding {
    /// Bind `host` until the returned guard drops.
    pub(crate) fn bind(&self, host: Rc<RefCell<dyn TurnHost>>) -> BoundCall {
        self.1.set(
            host.try_borrow()
                .map_or(Duration::ZERO, |service| service.wait_budget()),
        );
        self.0.set(Some(host));
        BoundCall(self.0.clone())
    }

    /// The capability every realm of the engine installs.
    pub(crate) fn cap(&self) -> CapCallback {
        let binding = self.0.clone();
        let remaining = self.1.clone();
        Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
            let bound = binding.take();
            binding.set(bound.clone());
            let Some(host) = bound else {
                return Err(vm.make_type_error(
                    "this call has no turn host; make it with call_with_turn_host",
                ));
            };
            let (Some(op), Some(text)) = (string_arg(vm, args, 0), string_arg(vm, args, 1)) else {
                return Err(vm.make_type_error("__exact_turn_host takes an operation and a text"));
            };
            let timed = vm
                .deadline()
                .filter(|_| !remaining.get().is_zero())
                .map(|deadline| (deadline, Instant::now()));
            let reply = match host.try_borrow_mut() {
                Ok(mut host) => host.request(&op, &text),
                Err(_) => {
                    return Err(vm.make_type_error(
                        "the turn host is borrowed by its caller; release it before the call",
                    ))
                }
            };
            if let Some((deadline, start)) = timed {
                let credit = remaining.get().min(start.elapsed());
                remaining.set(remaining.get() - credit);
                if let Some(adjusted) = deadline.checked_add(credit) {
                    vm.set_deadline(Some(adjusted));
                }
            }
            match reply {
                // A reply lives across pumps, so it is a collected string, not a host-arena one.
                Ok(reply) => vm
                    .alloc_str(&reply)
                    .map(JsValue::from_string)
                    .map_err(|_| vm.make_range_error("out of memory")),
                Err(message) => Err(vm.make_type_error(&message)),
            }
        })
    }
}

fn string_arg(vm: &Vm, args: &[JsValue], index: usize) -> Option<String> {
    let value = *args.get(index)?;
    let ptr = value.as_ptr().filter(|_| value.is_string())?;
    Some(unsafe { heap_string_to_rust(&vm.heap, ptr) })
}

/// Install `callback` as the frozen `__exact_turn_host` global and return its slot.
pub(crate) fn install(vm: &mut Vm, callback: CapCallback) -> Result<CapSlot, VmError> {
    let (value, slot) = vm.mint_host_cap(TURN_HOST_GLOBAL, callback)?;
    let root = vm.push_root(value);
    let live = vm.root_at(root);
    let set = vm.set_global(TURN_HOST_GLOBAL, live);
    vm.pop_roots(root);
    set.map(|()| slot)
}

/// Why a turn-host call stopped before its promise settled.
pub(crate) enum PumpStop {
    /// The guest threw this value from the call or a pump.
    Thrown(JsValue),
    /// A microtask drain or a pump's charge failed: a throwing microtask, fuel, the deadline
    /// or memory. The engine's fault classifier reads it with the VM's flags.
    Vm(VmError),
}

/// Drain microtasks, then call the module's `pump` export while the promise rooted at `r_ret`
/// is pending, draining after each pump, until a pump returns anything but `true`. Returns the
/// promise, or why the call stopped, and the number of pumps made.
pub(crate) fn pump_turns(
    vm: &mut Vm,
    r_exp: usize,
    r_ret: usize,
    pump: &str,
) -> (Result<JsValue, PumpStop>, u64) {
    let mut pumps = 0;
    let atom = vm.roots.atoms.intern(pump);
    loop {
        if let Err(err) = vm.drain_microtasks() {
            return (Err(PumpStop::Vm(err)), pumps);
        }
        // A drain that returns normally may still have spent the budget or memory; the
        // caller's settling drain classifies that.
        if vm.budget_exhausted() || vm.memory_exhausted() || !promise_pending(vm, vm.root_at(r_ret))
        {
            return (Ok(vm.root_at(r_ret)), pumps);
        }
        // Checks the deadline and spends fuel even when the pump runs no bytecode (a bound
        // native function), so the loop always ends.
        if let Err(err) = vm.charge_runtime_fuel(PUMP_FUEL) {
            return (Err(PumpStop::Vm(err)), pumps);
        }
        let exports = vm.root_at(r_exp);
        let callee = match get_prop_result(vm, exports, atom, None) {
            Ok(callee) if is_callable(vm, callee) => callee,
            Ok(_) => {
                let message = format!("the module exports no pump function `{pump}`");
                return (Err(PumpStop::Thrown(vm.make_type_error(&message))), pumps);
            }
            Err(exc) => return (Err(PumpStop::Thrown(exc)), pumps),
        };
        pumps += 1;
        match vm.call_value(callee, JsValue::UNDEFINED, &[]) {
            Ok(more) if more == JsValue::TRUE => {}
            // The caller's drain settles what the last pump queued.
            Ok(_) => return (Ok(vm.root_at(r_ret)), pumps),
            Err(exc) => return (Err(PumpStop::Thrown(exc)), pumps),
        }
    }
}

fn promise_pending(vm: &Vm, val: JsValue) -> bool {
    let Some(ptr) = val.as_ptr() else {
        return false;
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    hdr.kind() == Some(CellKind::Promise)
        && unsafe {
            (*(vm.heap.ptr_to_raw(ptr) as *const PromiseCell))
                .header
                .aux()
        } == PROMISE_PENDING
}
