//! `ReactEngine`: implements `exact_engine_api::Engine` by running a React TSX app
//! inside a persistent `ibex3` VM realm and driving `exact-core-layout` + `exact-scene`.

use crate::commit_seam::CommitDecoder;
use crate::compiler::CompiledReactApp;
#[cfg(feature = "host-compilers")]
use crate::compiler::{compile_esm_bundle, compile_tsx_app};
use crate::tree::{HostOp, SceneTree};
use exact_core::layout_seam::DriverStats;
#[cfg(feature = "host-compilers")]
use exact_engine_api::DEFAULT_VIEWPORT;
use exact_engine_api::{
    Acknowledgement, Answered, CapabilityInfo, Cause, Engine, Event, Question, Refusal, Reply,
    Revision, Ticket, Turn, Verdict, Viewport, Work,
};
use exact_location::Reason;
#[cfg(feature = "host-compilers")]
use exact_scene::Snapshot;
use ibex_heap::HeapStats;
use ibex_value::Value as JsValue;
use ibex_vm::cap_table::CapSlot;
use ibex_vm::object::get_prop_result;
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::{Vm, VmConfig};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

/// Metrics reported by the JS `exact-react` reconciler inside `ibex3`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReactMetrics {
    pub renders: u64,
    pub commits: u64,
    pub host_ops: u64,
    pub last_batch_ops: u64,
    pub skipped_memos: u64,
    pub mounted_nodes: u64,
}

/// Placeholder capability type for this UI-engine prototype (no HTTP work emitted yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactCapability {
    pub info: CapabilityInfo,
}

struct SharedBridge {
    pending_batches: Vec<Vec<HostOp>>,
    logs: Vec<String>,
    pending_native_cmds: Vec<String>,
    last_error: Option<String>,
}

impl SharedBridge {
    fn new() -> Self {
        Self {
            pending_batches: Vec::new(),
            logs: Vec::new(),
            pending_native_cmds: Vec::new(),
            last_error: None,
        }
    }
}

/// Persistent `ibex3` + `exact-core-layout` + `exact-scene` engine implementing `Engine`.
pub struct ReactEngine {
    session_id: u64,
    vm: Vm,
    exports_root: usize,
    bridge: Rc<RefCell<SharedBridge>>,
    tree: SceneTree,
    url: String,
    mounted: bool,
    queue: VecDeque<Event>,
    turns: Vec<Turn>,
    turn_index: u64,
    last_commit_ops: usize,
    last_js_us: f64,
    last_rust_us: f64,
}

impl ReactEngine {
    /// Compiles a `.tsx` source string with `ibex-compile` and boots a fresh `ReactEngine`.
    #[cfg(feature = "host-compilers")]
    pub fn from_tsx(
        entry_name: &str,
        tsx_source: &str,
        viewport: Viewport,
    ) -> Result<(Self, CompiledReactApp), String> {
        let compiled = compile_tsx_app(entry_name, tsx_source)?;
        let engine = Self::from_compiled(&compiled, 1, viewport)?;
        Ok((engine, compiled))
    }

    /// Compiles a pre-bundled ESM file (e.g. real React 19 + react-reconciler Mutation Mode)
    /// into `.ibc` bytecode and boots a fresh `ReactEngine`.
    #[cfg(feature = "host-compilers")]
    pub fn from_esm_bundle(
        entry_name: &str,
        esm_source: &str,
        viewport: Viewport,
    ) -> Result<(Self, CompiledReactApp), String> {
        let compiled = compile_esm_bundle(entry_name, esm_source)?;
        let engine = Self::from_compiled(&compiled, 1, viewport)?;
        Ok((engine, compiled))
    }

    /// Reads the optional `reactVersion` string export from the loaded module (e.g. `"19.0.0"`).
    pub fn react_version(&mut self) -> Option<String> {
        let atom = self.vm.roots.atoms.intern("reactVersion");
        let exports = self.vm.root_at(self.exports_root);
        let val = get_prop_result(&mut self.vm, exports, atom, None).ok()?;
        let ptr = val.as_ptr().filter(|_| val.is_string())?;
        Some(unsafe { heap_string_to_rust(&self.vm.heap, ptr) })
    }

    /// Boots a `ReactEngine` from precompiled `.ibc` bytecode (zero Oxc/compiler at runtime!).
    pub fn from_compiled(
        compiled: &CompiledReactApp,
        session_id: u64,
        viewport: Viewport,
    ) -> Result<Self, String> {
        let cfg = VmConfig {
            max_heap_bytes: 128 * 1024 * 1024,
            fuel_budget: u64::MAX,
            lockdown: false,
            allow_eval: false,
            ..VmConfig::default()
        };
        let mut vm = Vm::new(cfg).map_err(|e| format!("ibex3 Vm::new failed: {e:?}"))?;
        let bridge = Rc::new(RefCell::new(SharedBridge::new()));

        // Install `__exact_commit(ops)` host capability into the VM realm.
        // Fast path: flat JS op array decoded directly via ShapeId-cached slot reads (zero JSON!).
        // Fallback: legacy JSON string payload for older precompiled `.ibc` artifacts.
        {
            let bridge_commit = bridge.clone();
            let decoder = RefCell::new(CommitDecoder::default());
            let cb = Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                let Some(val) = args.first().copied() else {
                    return Err(
                        vm.make_type_error("__exact_commit expects an ops array or JSON string")
                    );
                };
                let parsed = if let Some(ptr) = val.as_ptr().filter(|_| val.is_object()) {
                    decoder.borrow_mut().decode_flat_array(vm, ptr)
                } else if let Some(ptr) = val.as_ptr().filter(|_| val.is_string()) {
                    // SAFETY: `ptr` is verified as a live string cell inside `vm.heap`.
                    let json = unsafe { heap_string_to_rust(&vm.heap, ptr) };
                    serde_json::from_str::<Vec<HostOp>>(&json).map_err(|e| e.to_string())
                } else {
                    return Err(
                        vm.make_type_error("__exact_commit payload must be an array or string")
                    );
                };
                match parsed {
                    Ok(ops) => {
                        bridge_commit.borrow_mut().pending_batches.push(ops);
                        Ok(JsValue::TRUE)
                    }
                    Err(err) => {
                        let msg = format!("invalid host commit batch: {err}");
                        bridge_commit.borrow_mut().last_error = Some(msg.clone());
                        Err(vm.make_type_error(&msg))
                    }
                }
            });
            let (cap_val, _slot) = vm
                .mint_host_cap("__exact_commit", cb)
                .map_err(|e| format!("mint __exact_commit failed: {e:?}"))?;
            let root = vm.push_root(cap_val);
            let live = vm.root_at(root);
            vm.set_global("__exact_commit", live)
                .map_err(|e| format!("set_global __exact_commit failed: {e:?}"))?;
            vm.pop_roots(root);
        }

        // Install `__exact_log(msg)` host capability.
        {
            let bridge_log = bridge.clone();
            let cb = Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                if let Some(val) = args.first().copied() {
                    if let Some(ptr) = val.as_ptr().filter(|_| val.is_string()) {
                        let msg = unsafe { heap_string_to_rust(&vm.heap, ptr) };
                        bridge_log.borrow_mut().logs.push(msg);
                    }
                }
                Ok(JsValue::UNDEFINED)
            });
            let (cap_val, _slot) = vm
                .mint_host_cap("__exact_log", cb)
                .map_err(|e| format!("mint __exact_log failed: {e:?}"))?;
            let root = vm.push_root(cap_val);
            let live = vm.root_at(root);
            vm.set_global("__exact_log", live)
                .map_err(|e| format!("set_global __exact_log failed: {e:?}"))?;
            vm.pop_roots(root);
        }

        // Install `__exact_native_cmd(json)` host capability for native iOS dialogs, fetch, share, etc.
        {
            let bridge_cmd = bridge.clone();
            let cb = Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                if let Some(val) = args.first().copied() {
                    if let Some(ptr) = val.as_ptr().filter(|_| val.is_string()) {
                        let json = unsafe { heap_string_to_rust(&vm.heap, ptr) };
                        bridge_cmd.borrow_mut().pending_native_cmds.push(json);
                    }
                }
                Ok(JsValue::TRUE)
            });
            let (cap_val, _slot) = vm
                .mint_host_cap("__exact_native_cmd", cb)
                .map_err(|e| format!("mint __exact_native_cmd failed: {e:?}"))?;
            let root = vm.push_root(cap_val);
            let live = vm.root_at(root);
            vm.set_global("__exact_native_cmd", live)
                .map_err(|e| format!("set_global __exact_native_cmd failed: {e:?}"))?;
            vm.pop_roots(root);
        }

        // Evaluate the verified .ibc module (binding linked selective-AOT native functions
        // when `selective-aot` is enabled and content hash matches) and keep exports rooted.
        let run_res = {
            #[cfg(feature = "selective-aot")]
            {
                if let Some(aot) = crate::aot_registry::lookup(&compiled.ibc_bytes) {
                    vm.run_aot_module(
                        compiled.ibc_bytes.clone(),
                        aot.hash,
                        aot.abi_version,
                        aot.fns,
                    )
                } else {
                    vm.run_module(compiled.ibc_bytes.clone())
                }
            }
            #[cfg(not(feature = "selective-aot"))]
            {
                vm.run_module(compiled.ibc_bytes.clone())
            }
        };
        let exports = run_res.map_err(|e| {
            let exc = vm.roots.pending_exception;
            let stack = if exc.is_object() {
                let atom = vm.roots.atoms.intern("stack");
                get_prop_result(&mut vm, exc, atom, None)
                    .ok()
                    .and_then(|v| v.as_ptr().filter(|_| v.is_string()))
                    .map(|p| unsafe { heap_string_to_rust(&vm.heap, p) })
                    .unwrap_or_default()
            } else {
                String::new()
            };
            format!("ibex3 run_module failed: {e:?}\n{stack}")
        })?;
        let exports_root = vm.push_root(exports);
        vm.drain_microtasks()
            .map_err(|e| format!("initial drain_microtasks failed: {e:?}"))?;

        let tree = SceneTree::new(session_id, viewport)?;

        Ok(Self {
            session_id,
            vm,
            exports_root,
            bridge,
            tree,
            url: "/".to_string(),
            mounted: false,
            queue: VecDeque::new(),
            turns: Vec::new(),
            turn_index: 0,
            last_commit_ops: 0,
            last_js_us: 0.0,
            last_rust_us: 0.0,
        })
    }

    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    pub fn viewport(&self) -> Viewport {
        self.tree.viewport()
    }

    pub fn node_count(&self) -> usize {
        self.tree.node_count()
    }

    pub fn last_commit_ops(&self) -> usize {
        self.last_commit_ops
    }

    /// Time spent inside `ibex3` VM (JS reconciliation + Mutation Mode batching) in the last turn.
    pub fn last_js_us(&self) -> f64 {
        self.last_js_us
    }

    /// Time spent in Rust (`SceneTree` + `CoreLayoutDriver` + `exact_scene::Producer`) in the last turn.
    pub fn last_rust_us(&self) -> f64 {
        self.last_rust_us
    }

    pub fn last_layout_stats(&self) -> DriverStats {
        self.tree.last_layout_stats()
    }

    pub fn last_layout_deltas(&self) -> usize {
        self.tree.last_layout_deltas()
    }

    pub fn heap_stats(&self) -> HeapStats {
        self.vm.heap_stats()
    }

    pub fn logs(&self) -> Vec<String> {
        self.bridge.borrow().logs.clone()
    }

    pub fn all_test_ids(&self) -> Vec<String> {
        self.tree.all_test_ids()
    }

    pub fn image_uri(&self, id: u32) -> Option<&str> {
        self.tree.image_uri(id)
    }

    pub fn is_scroll(&self, id: u32) -> bool {
        self.tree.is_scroll(id)
    }

    pub fn field_display_text(&self, id: u32) -> Option<(String, bool)> {
        self.tree.field_display_text(id)
    }

    pub fn node_paint(&self, id: u32) -> Option<crate::style::PaintFacts> {
        self.tree.node_paint(id)
    }

    pub fn node_meta(&self, id: u32) -> Option<&crate::tree::HostMeta> {
        self.tree.node_meta(id)
    }

    pub fn drain_native_cmds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.bridge.borrow_mut().pending_native_cmds)
    }

    pub fn has_pending_timers(&mut self) -> bool {
        self.call_export("hasPendingTimers", &[])
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    pub fn tick(&mut self, now_ms: f64) -> bool {
        let Ok(res) = self.call_export("tick", &[JsValue::from_f64(now_ms)]) else {
            return false;
        };
        let committed = self.drain_host_commits_logged();
        committed || res.as_bool().unwrap_or(false)
    }

    pub fn fire_callback(&mut self, cb_id: u32, payload_json: &str) -> bool {
        let Ok(kind_ptr) = self.vm.alloc_str("callback") else {
            return false;
        };
        let kind_root = self.vm.push_root(JsValue::from_string(kind_ptr));
        let Ok(payload_ptr) = self.vm.alloc_str(payload_json) else {
            self.vm.pop_roots(kind_root);
            return false;
        };
        let payload_root = self.vm.push_root(JsValue::from_string(payload_ptr));
        let args = [
            JsValue::from_f64(f64::from(cb_id)),
            self.vm.root_at(kind_root),
            self.vm.root_at(payload_root),
        ];
        let ok = self.call_export("dispatch", &args).is_ok();
        self.vm.pop_roots(kind_root);
        let _ = payload_root;
        if ok {
            let _ = self.drain_host_commits_logged();
        }
        ok
    }

    pub fn dispatch_layout(&mut self, node_id: u32, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Ok(kind_ptr) = self.vm.alloc_str("layout") else {
            return false;
        };
        let kind_root = self.vm.push_root(JsValue::from_string(kind_ptr));
        let json = format!("{{\"x\":{x:.2},\"y\":{y:.2},\"width\":{w:.2},\"height\":{h:.2}}}");
        let Ok(payload_ptr) = self.vm.alloc_str(&json) else {
            self.vm.pop_roots(kind_root);
            return false;
        };
        let payload_root = self.vm.push_root(JsValue::from_string(payload_ptr));
        let args = [
            JsValue::from_f64(f64::from(node_id)),
            self.vm.root_at(kind_root),
            self.vm.root_at(payload_root),
        ];
        let ok = self.call_export("dispatch", &args).is_ok();
        self.vm.pop_roots(kind_root);
        let _ = payload_root;
        if ok {
            let _ = self.drain_host_commits_logged();
        }
        ok
    }

    pub fn layout_callbacks_due(&self) -> Vec<(u32, f32, f32, f32, f32)> {
        self.tree.layout_callbacks_due()
    }

    pub fn set_color_scheme(&mut self, scheme: &str) -> bool {
        let Ok(ptr) = self.vm.alloc_str(scheme) else {
            return false;
        };
        let root = self.vm.push_root(JsValue::from_string(ptr));
        let val = self.vm.root_at(root);
        let ok = self.call_export("setColorScheme", &[val]).is_ok();
        self.vm.pop_roots(root);
        if ok {
            let _ = self.drain_host_commits_logged();
        }
        ok
    }

    pub fn open_url(&mut self, url: &str) -> bool {
        let Ok(ptr) = self.vm.alloc_str(url) else {
            return false;
        };
        let root = self.vm.push_root(JsValue::from_string(ptr));
        let val = self.vm.root_at(root);
        let ok = self.call_export("openURL", &[val]).is_ok();
        self.vm.pop_roots(root);
        if ok {
            let _ = self.drain_host_commits_logged();
        }
        ok
    }

    pub fn react_metrics(&mut self) -> Result<ReactMetrics, String> {
        let val = self.call_export("getMetrics", &[])?;
        let ptr = val
            .as_ptr()
            .filter(|_| val.is_string())
            .ok_or_else(|| "getMetrics did not return a JSON string".to_string())?;
        let json = unsafe { heap_string_to_rust(&self.vm.heap, ptr) };
        serde_json::from_str(&json).map_err(|e| format!("bad getMetrics JSON: {e}"))
    }

    /// Convenience helper: drains the latest pending revision into a consumer `Snapshot`
    /// and immediately acknowledges it, returning the revision (if any) and its painted read.
    #[cfg(feature = "host-compilers")]
    pub fn flush_to_snapshot(
        &mut self,
        snapshot: &mut Snapshot,
    ) -> Result<Option<(Revision, exact_painted::Read)>, String> {
        let Some(rev) = self.take_revision()? else {
            return Ok(None);
        };
        snapshot.apply(&rev)?;
        let ack = Acknowledgement {
            session: rev.header.session,
            generation: rev.header.generation,
            revision: rev.header.revision,
        };
        let verdict = self.acknowledge(ack);
        if verdict != Verdict::Accepted {
            return Err(format!("acknowledge failed with {verdict:?}"));
        }
        let read = exact_painted::read(snapshot)?;
        Ok(Some((rev, read)))
    }

    fn call_export(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue, String> {
        // Root incoming args before `get_prop_result` in case an export getter triggers GC.
        let arg_base = if args.is_empty() {
            None
        } else {
            let base = self.vm.push_root(args[0]);
            for &a in &args[1..] {
                self.vm.push_root(a);
            }
            Some(base)
        };
        let atom = self.vm.roots.atoms.intern(name);
        let exports = self.vm.root_at(self.exports_root);
        let callee = match get_prop_result(&mut self.vm, exports, atom, None) {
            Ok(c) => c,
            Err(exc) => {
                if let Some(base) = arg_base {
                    self.vm.pop_roots(base);
                }
                return Err(format!("failed to look up export `{name}`: {exc:?}"));
            }
        };
        let callee_root = self.vm.push_root(callee);
        let live_callee = self.vm.root_at(callee_root);
        let live_args: Vec<JsValue> = match arg_base {
            Some(base) => (0..args.len()).map(|i| self.vm.root_at(base + i)).collect(),
            None => Vec::new(),
        };
        let result = self
            .vm
            .call_value(live_callee, JsValue::UNDEFINED, &live_args)
            .map_err(|exc| format!("export `{name}` threw: {exc:?}"));
        self.vm.pop_roots(arg_base.unwrap_or(callee_root));
        let result = result?;
        self.vm
            .drain_microtasks()
            .map_err(|e| format!("drain_microtasks after `{name}` failed: {e:?}"))?;
        Ok(result)
    }

    fn drain_host_commits_logged(&mut self) -> bool {
        match self.drain_host_commits() {
            Ok(committed) => committed,
            Err(err) => {
                self.bridge
                    .borrow_mut()
                    .logs
                    .push(format!("commit error: {err}"));
                false
            }
        }
    }

    fn drain_host_commits(&mut self) -> Result<bool, String> {
        let t_rust = Instant::now();
        let batches: Vec<Vec<HostOp>> = {
            let mut b = self.bridge.borrow_mut();
            if let Some(err) = b.last_error.take() {
                return Err(err);
            }
            std::mem::take(&mut b.pending_batches)
        };
        if batches.is_empty() {
            self.last_commit_ops = 0;
            self.last_rust_us = 0.0;
            return Ok(false);
        }
        let mut flat = Vec::new();
        for batch in batches {
            flat.extend(batch);
        }
        self.last_commit_ops = flat.len();
        self.tree.apply_batch(flat)?;
        self.last_rust_us = t_rust.elapsed().as_secs_f64() * 1e6;
        Ok(true)
    }

    fn record_turn(&mut self, cause: Cause, verdict: Verdict) {
        let index = self.turn_index;
        self.turn_index += 1;
        self.turns.push(Turn {
            index,
            cause,
            reads: Vec::new(),
            writes: Vec::new(),
            verdict,
            released: Vec::new(),
            cancelled: Vec::new(),
            url: self.url.clone(),
            arrival: None,
        });
    }

    fn dispatch_event(&mut self, event: Event) -> Verdict {
        if !self.mounted {
            self.record_turn(Cause::Event(event), Verdict::AppRefused);
            return Verdict::AppRefused;
        }
        let t_js = Instant::now();
        let res = match &event {
            Event::Press { node } => {
                let kind_ptr = match self.vm.alloc_str("press") {
                    Ok(p) => p,
                    Err(_) => return Verdict::AppRefused,
                };
                let kind_root = self.vm.push_root(JsValue::from_string(kind_ptr));
                let empty_ptr = match self.vm.alloc_str("") {
                    Ok(p) => p,
                    Err(_) => {
                        self.vm.pop_roots(kind_root);
                        return Verdict::AppRefused;
                    }
                };
                let empty_root = self.vm.push_root(JsValue::from_string(empty_ptr));
                let args = [
                    JsValue::from_f64(f64::from(*node)),
                    self.vm.root_at(kind_root),
                    self.vm.root_at(empty_root),
                ];
                let out = self.call_export("dispatch", &args);
                self.vm.pop_roots(kind_root);
                let _ = empty_root;
                out
            }
            Event::Text { node, text } => {
                let kind_ptr = match self.vm.alloc_str("text") {
                    Ok(p) => p,
                    Err(_) => return Verdict::AppRefused,
                };
                let kind_root = self.vm.push_root(JsValue::from_string(kind_ptr));
                let payload_ptr = match self.vm.alloc_str(text) {
                    Ok(p) => p,
                    Err(_) => {
                        self.vm.pop_roots(kind_root);
                        return Verdict::AppRefused;
                    }
                };
                let payload_root = self.vm.push_root(JsValue::from_string(payload_ptr));
                let args = [
                    JsValue::from_f64(f64::from(*node)),
                    self.vm.root_at(kind_root),
                    self.vm.root_at(payload_root),
                ];
                let out = self.call_export("dispatch", &args);
                self.vm.pop_roots(kind_root);
                let _ = payload_root;
                out
            }
            Event::Back => {
                if self.url == "/" {
                    Ok(JsValue::FALSE)
                } else {
                    self.url = "/".to_string();
                    let url_ptr = match self.vm.alloc_str("/") {
                        Ok(p) => p,
                        Err(_) => return Verdict::AppRefused,
                    };
                    let root = self.vm.push_root(JsValue::from_string(url_ptr));
                    let out = self.call_export("navigate", &[self.vm.root_at(root)]);
                    self.vm.pop_roots(root);
                    out
                }
            }
            _ => Ok(JsValue::FALSE),
        };
        self.last_js_us = t_js.elapsed().as_secs_f64() * 1e6;

        let verdict = match res {
            Ok(_) => match self.drain_host_commits() {
                Ok(_) => Verdict::Accepted,
                Err(err) => {
                    self.bridge
                        .borrow_mut()
                        .logs
                        .push(format!("commit error: {err}"));
                    Verdict::AppRefused
                }
            },
            Err(err) => {
                self.bridge
                    .borrow_mut()
                    .logs
                    .push(format!("js error: {err}"));
                Verdict::AppRefused
            }
        };
        self.record_turn(Cause::Event(event), verdict);
        verdict
    }
}

impl Engine for ReactEngine {
    type Capability = ReactCapability;

    fn info(capability: &Self::Capability) -> CapabilityInfo {
        capability.info.clone()
    }

    fn post(&mut self, event: Event) -> Verdict {
        self.queue.push_back(event);
        Verdict::Accepted
    }

    fn run(&mut self) -> Verdict {
        let Some(event) = self.queue.pop_front() else {
            return Verdict::Idle;
        };
        self.dispatch_event(event)
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        // P2 / E4: synchronous questions drain earlier posted input in order first.
        while let Some(ev) = self.queue.pop_front() {
            let _ = self.dispatch_event(ev);
        }
        match question {
            Question::Find { test_id } => Ok(Answered::Node(self.tree.find_by_test_id(&test_id))),
            Question::Text { node } => Ok(Answered::Texts(
                self.tree.node_text(node).into_iter().collect(),
            )),
            _ => Err(Verdict::AppRefused),
        }
    }

    fn deliver(&mut self, _capability: &Self::Capability, _reply: Reply) -> Verdict {
        Verdict::UnknownCapability
    }

    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        Vec::new()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        Vec::new()
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        if !(viewport.width.is_finite()
            && viewport.height.is_finite()
            && viewport.font.is_finite()
            && viewport.width > 0.0
            && viewport.height > 0.0
            && viewport.font > 0.0)
        {
            return Verdict::AppRefused;
        }
        while let Some(ev) = self.queue.pop_front() {
            let _ = self.dispatch_event(ev);
        }
        // Notify RN `Dimensions` listeners if the bundle exports `onResize(w, h)`.
        let atom = self.vm.roots.atoms.intern("onResize");
        let exports = self.vm.root_at(self.exports_root);
        if let Ok(callee) = get_prop_result(&mut self.vm, exports, atom, None) {
            if !callee.is_undefined() && !callee.is_null() {
                let _ = self.vm.call_value(
                    callee,
                    JsValue::UNDEFINED,
                    &[
                        JsValue::from_f64(f64::from(viewport.width)),
                        JsValue::from_f64(f64::from(viewport.height)),
                    ],
                );
                let _ = self.vm.drain_microtasks();
                let _ = self.drain_host_commits_logged();
            }
        }
        match self.tree.resize(viewport) {
            Ok(_) => Verdict::Accepted,
            Err(_) => Verdict::AppRefused,
        }
    }

    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        if shown.session != self.session_id {
            return Verdict::WrongSession;
        }
        match self.tree.acknowledge(&shown) {
            Ok(()) => Verdict::Accepted,
            Err(_) => Verdict::OutOfOrder,
        }
    }

    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        if shown.session != self.session_id {
            return Verdict::WrongSession;
        }
        self.tree.refused();
        Verdict::Accepted
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        Ok(self.tree.take_revision())
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let canonical = if url.is_empty() {
            "/".to_string()
        } else if url.starts_with('/') {
            url.to_string()
        } else {
            format!("/{url}")
        };
        self.url = canonical.clone();

        let url_ptr = self.vm.alloc_str(&canonical).map_err(|_| Refusal {
            reason: Reason::Limit,
            detail: "ibex3 out of memory".to_string(),
            fix: "reduce initial state size or increase heap budget",
        })?;
        let url_root = self.vm.push_root(JsValue::from_string(url_ptr));
        let arg = self.vm.root_at(url_root);
        let export = if self.mounted { "navigate" } else { "mount" };
        let call_res = self.call_export(export, &[arg]);
        self.vm.pop_roots(url_root);

        if let Err(err) = call_res {
            self.record_turn(Cause::Open(canonical), Verdict::AppRefused);
            return Err(Refusal {
                reason: Reason::UnknownRoute,
                detail: err,
                fix: "check React mount/navigate export for runtime exceptions",
            });
        }
        self.mounted = true;
        if let Err(err) = self.drain_host_commits() {
            self.record_turn(Cause::Open(canonical), Verdict::AppRefused);
            return Err(Refusal {
                reason: Reason::Placement,
                detail: err,
                fix: "repair invalid host mutation batch or layout constraint",
            });
        }
        self.record_turn(Cause::Open(canonical.clone()), Verdict::Accepted);
        Ok(canonical)
    }

    fn url(&self) -> String {
        self.url.clone()
    }

    fn turns(&self, from: u64) -> Vec<Turn> {
        self.turns
            .iter()
            .filter(|t| t.index >= from)
            .cloned()
            .collect()
    }
}

/// Convenience constructor using `DEFAULT_VIEWPORT` (390×844 phone viewport).
#[cfg(feature = "host-compilers")]
pub fn boot_default(entry: &str, tsx: &str) -> Result<(ReactEngine, CompiledReactApp), String> {
    ReactEngine::from_tsx(entry, tsx, DEFAULT_VIEWPORT)
}
