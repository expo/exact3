//! Full ECMAScript mode for the pinned suite. Product admission and the
//! compiler-free runtime are independent of these harness globals.
#![allow(unsafe_code)]

use crate::{ffi::Engine, snapshots};
use exact_js_test262::{Engine as SuiteEngine, Kind, Phase, Profile, Program, Refused};
use exact_js_vm_api::*;
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::{Component, Path, PathBuf},
};

type Read = unsafe extern "C" fn(*mut c_void, *const c_char, *mut usize) -> *const c_char;
unsafe extern "C" {
    fn eq_test_compile(
        e: *mut c_void,
        text: *const c_char,
        len: usize,
        path: *const c_char,
        module: c_int,
        read: Read,
        opaque: *mut c_void,
    ) -> c_int;
    fn eq_test_reader(e: *mut c_void, opaque: *mut c_void);
    fn eq_test_error_field(e: *mut c_void, field: c_int) -> c_int;
    fn eq_test_run(e: *mut c_void) -> c_int;
    fn eq_test_step(e: *mut c_void) -> c_int;
    fn eq_test_log(e: *mut c_void, len: *mut usize) -> *const u8;
}

struct Loader<'a> {
    program: Option<&'a Program<'a>>,
    root: Option<PathBuf>,
    text: CString,
}

impl Loader<'_> {
    fn read(&self, name: &str) -> Option<CString> {
        if let Some(p) = self.program {
            let dir = p.path.rsplit_once('/')?.0;
            if let Some(relative) = name.strip_prefix(dir).and_then(|s| s.strip_prefix('/')) {
                if let Some(text) = (p.fixture)(&format!("./{relative}")) {
                    return CString::new(text).ok();
                }
            }
        }
        let relative = Path::new(name);
        if !relative.starts_with("test")
            || !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return None;
        }
        CString::new(std::fs::read(self.root.as_ref()?.join(relative)).ok()?).ok()
    }
}

unsafe extern "C" fn read_fixture(
    opaque: *mut c_void,
    name: *const c_char,
    len: *mut usize,
) -> *const c_char {
    // SAFETY: the runner owns this loader and the native loader reads the string before
    // the next callback. No JavaScript can access this pointer.
    let loader = unsafe { &mut *opaque.cast::<Loader<'_>>() };
    let name = unsafe { CStr::from_ptr(name) };
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        loader.read(name.to_str().ok()?)
    }));
    let Ok(Some(text)) = found else {
        return std::ptr::null();
    };
    loader.text = text;
    unsafe { *len = loader.text.as_bytes().len() };
    loader.text.as_ptr()
}

pub struct QuickJs;

pub struct SuiteRealm {
    engine: Option<Engine>,
    _loader: Box<Loader<'static>>,
    retired_fuel: Option<u64>,
    limits: Limits,
    ran: bool,
}

impl SuiteRealm {
    fn fields(engine: &mut Engine) -> (String, String, String) {
        let field = |i| {
            // SAFETY: three readouts of the test-owned exception value.
            if unsafe { eq_test_error_field(engine.0.as_ptr(), i) } < 0 {
                String::new()
            } else {
                engine.result()
            }
        };
        (field(0), field(1), field(2))
    }
    fn take_failure(&mut self, status: c_int) -> Failure {
        match status {
            -1 | -2 => {
                self.retired_fuel = Some(self.fuel_spent());
                self.engine = None;
                Failure::Limit(if status == -1 {
                    LimitKind::Fuel
                } else {
                    LimitKind::Heap
                })
            }
            -3 => {
                let (name, text, _) = Self::fields(self.engine.as_mut().unwrap());
                Failure::Thrown(format!("{name}\n{text}"))
            }
            -5 => Failure::Thrown("\nmodule evaluation remained pending".into()),
            _ => unreachable!("unexpected test runner status {status}"),
        }
    }
}

fn program_offset(path: &str, text: &str, stack: &str) -> Option<usize> {
    let frame = stack.lines().next()?.trim_start().strip_prefix("at ")?;
    let (file, rest) = frame.split_once(':')?;
    if file != path {
        return None;
    }
    let (line, column) = rest.split_once(':')?;
    let line = line.parse::<usize>().ok()?.checked_sub(1)?;
    let column = column.parse::<usize>().ok()?.saturating_sub(1);
    let mut lines = text.split_inclusive('\n');
    let prefix = (&mut lines).take(line).map(str::len).sum::<usize>();
    let line = lines
        .next()
        .or_else(|| (prefix == text.len()).then_some(""))?;
    let mut units = 0;
    for (offset, ch) in line.char_indices() {
        if units >= column {
            return Some(prefix + offset);
        }
        units += ch.len_utf16();
    }
    Some(prefix + line.len())
}

impl SuiteEngine for QuickJs {
    type Realm = SuiteRealm;
    type Unit = SuiteRealm;

    fn name(&self) -> &'static str {
        "quickjs"
    }
    fn profile(&self) -> Profile {
        Profile {
            sloppy: true,
            can_block: false,
            unsupported: &["Temporal", "ShadowRealm"],
        }
    }
    fn compile(&self, program: &Program<'_>) -> Result<SuiteRealm, Refused> {
        let refusals = |code: &str, detail: &str| Refused::Unsupported {
            code: code.into(),
            detail: detail.into(),
            at: None,
        };
        let limits = exact_js_test262::run::LIMITS;
        let mut realm = SuiteRealm::new(limits, SessionInputs::default());
        // A JavaScript source file may contain NUL. The parser takes the
        // length explicitly and only requires a terminator beyond that span.
        let mut text = program.text.as_bytes().to_vec();
        text.push(0);
        let path = CString::new(program.path).map_err(|_| refusals("Path", "NUL in path"))?;
        let mut loader = Loader {
            program: Some(program),
            root: realm._loader.root.clone(),
            text: CString::default(),
        };
        let e = realm
            .engine
            .as_mut()
            .ok_or_else(|| refusals("Heap", "cannot initialize suite realm"))?;
        e.begin(limits.call_fuel);
        // SAFETY: the synchronous compiler may read through the scoped
        // loader. Replace it with the owned loader before returning.
        let status = unsafe {
            let status = eq_test_compile(
                e.0.as_ptr(),
                text.as_ptr().cast(),
                program.text.len(),
                path.as_ptr(),
                i32::from(program.kind == Kind::Module),
                read_fixture,
                (&mut loader as *mut Loader<'_>).cast(),
            );
            if status == 0 {
                eq_test_reader(
                    e.0.as_ptr(),
                    (&mut *realm._loader as *mut Loader<'static>).cast(),
                );
            }
            status
        };
        match status {
            0 => Ok(realm),
            -1 => Err(refusals("Fuel", "compilation exceeded interrupt budget")),
            -2 => Err(refusals("Heap", "compilation exceeded heap budget")),
            _ => {
                let (name, detail, stack) = SuiteRealm::fields(e);
                Err(Refused::Error {
                    phase: if status == -4 {
                        Phase::Resolution
                    } else {
                        Phase::Parse
                    },
                    name,
                    detail,
                    at: program_offset(program.path, program.text, &stack),
                })
            }
        }
    }
    fn instantiate(&self, unit: SuiteRealm, limits: Limits) -> Result<SuiteRealm, Failure> {
        // Compile and link in the same context as execution. The suite
        // provides this budget at both stages.
        assert_eq!(unit.limits.heap_bytes, limits.heap_bytes);
        assert_eq!(unit.limits.call_fuel, limits.call_fuel);
        assert_eq!(unit.limits.task_fuel, limits.task_fuel);
        Ok(unit)
    }
    fn thrown(&self, text: &str) -> (Option<String>, String) {
        let (name, detail) = text.split_once('\n').unwrap_or(("", text));
        ((!name.is_empty()).then(|| name.into()), detail.into())
    }
}

fn harness_only() -> Refusal {
    Refusal::new("Harness", "use the full product realm for this operation")
}

impl JsRealm for SuiteRealm {
    type VerifiedBytecode = Self;
    type Snapshot = std::convert::Infallible;

    fn new(limits: Limits, _: SessionInputs) -> Self {
        Self {
            engine: Engine::new(limits.heap_bytes, 512 << 10).ok(),
            _loader: Box::new(Loader {
                program: None,
                root: exact_js_test262::suite::root().ok(),
                text: CString::default(),
            }),
            retired_fuel: None,
            limits,
            ran: false,
        }
    }
    fn verify_bytecode(_: &[u8]) -> Result<Self, Refusal> {
        Err(harness_only())
    }
    fn load(&mut self, _: Self) -> Result<(), Failure> {
        Err(harness_only().into())
    }
    fn start_call(
        &mut self,
        export: &str,
        args: &[Value],
        shapes: &[Shape],
        answer: &Shape,
        _: &mut dyn Host,
    ) -> CallOutcome {
        let result = (|| {
            let e = self.engine.as_mut().ok_or_else(harness_only)?;
            if !args.is_empty() || !shapes.is_empty() {
                return Err(harness_only().into());
            }
            match (export, answer) {
                ("run", Shape::Unit) if !self.ran => {
                    self.ran = true;
                    e.begin(self.limits.call_fuel);
                    // SAFETY: the compiled program is consumed exactly once.
                    let status = unsafe { eq_test_run(e.0.as_ptr()) };
                    if status == 0 {
                        Ok(Value::Unit)
                    } else {
                        Err(self.take_failure(status))
                    }
                }
                ("printed", Shape::String) if self.ran => {
                    let mut len = 0;
                    // SAFETY: the print buffer remains valid through the copy.
                    let bytes = unsafe {
                        let buf = eq_test_log(e.0.as_ptr(), &mut len);
                        std::slice::from_raw_parts(buf, len)
                    };
                    Ok(Value::str(&String::from_utf8_lossy(bytes)))
                }
                _ => Err(harness_only().into()),
            }
        })();
        CallOutcome::Settled(result)
    }
    fn step_task(&mut self, _: &mut dyn Host) -> TurnOutcome {
        let failed = if let Some(e) = self.engine.as_mut().filter(|_| self.ran) {
            e.begin(self.limits.task_fuel);
            // SAFETY: the runtime has a compiled, started test.
            let status = unsafe { eq_test_step(e.0.as_ptr()) };
            (status != 0).then(|| self.take_failure(status))
        } else {
            Some(harness_only().into())
        };
        TurnOutcome {
            failed,
            ..Default::default()
        }
    }
    fn deliver(
        &mut self,
        _: Generation,
        _: RequestId,
        _: Completion,
        _: &mut dyn Host,
    ) -> TurnOutcome {
        TurnOutcome {
            failed: Some(harness_only().into()),
            ..Default::default()
        }
    }
    fn share_buffer(&mut self, _: HostBuffer) -> Result<BufferHandle, Failure> {
        Err(harness_only().into())
    }
    fn detach(&mut self, _: BufferHandle) -> Result<(), Failure> {
        Err(harness_only().into())
    }
    fn snapshot(&self) -> Result<Self::Snapshot, Refusal> {
        Err(snapshots())
    }
    fn fork(s: &Self::Snapshot) -> Result<Self, Refusal> {
        match *s {}
    }
    fn encode_snapshot(s: &Self::Snapshot) -> EncodedSnapshot {
        match *s {}
    }
    fn restore_in_session(
        &self,
        _: &EncodedSnapshot,
        _: Limits,
        _: Option<SessionInputs>,
    ) -> Result<Self, Refusal> {
        Err(snapshots())
    }
    fn from_checkpoint(_: &EncodedSnapshot, _: Limits) -> Result<Self, Refusal> {
        Err(snapshots())
    }
    fn from_launch_snapshot(
        _: &EncodedSnapshot,
        _: Limits,
        _: SessionInputs,
    ) -> Result<Self, Refusal> {
        Err(snapshots())
    }
    fn charged_bytes(&self) -> usize {
        self.engine.as_ref().map_or(0, Engine::charge)
    }
    fn generation(&self) -> Generation {
        Generation(if self.is_retired() { 2 } else { 1 })
    }
    fn is_retired(&self) -> bool {
        self.engine.is_none()
    }
    fn fuel_spent(&self) -> u64 {
        self.engine
            .as_ref()
            .map_or(self.retired_fuel.unwrap_or(0), Engine::spent)
    }
}
