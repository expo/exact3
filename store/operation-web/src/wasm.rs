use super::wire::{Wire, WORD_BYTES};
use core::alloc::{GlobalAlloc, Layout};
use core::arch::wasm32::unreachable;
use core::cell::{Cell, UnsafeCell};
use core::convert::Infallible;
use core::slice;
use core::sync::atomic::{AtomicBool, Ordering};
use exact_operation::form::{Form, MAX_KEY_ARITY, MAX_PARAMS};
use exact_operation::{evaluate, Evaluation, Held, Reads, Value, Verdict};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unreachable()
}

// The linked crate includes the native Builder. Any allocation in this module traps.
struct NoHeap;

#[global_allocator]
static NO_HEAP: NoHeap = NoHeap;

unsafe impl GlobalAlloc for NoHeap {
    unsafe fn alloc(&self, _: Layout) -> *mut u8 {
        unreachable()
    }

    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {
        unreachable()
    }
}

const FRAME_CAPACITY: usize = 65_536;
const INVALID_FORM: u64 = 6;
const FRAME_FULL: u64 = 8;

struct Frame {
    busy: AtomicBool,
    bytes: UnsafeCell<[u8; FRAME_CAPACITY]>,
}

// SAFETY: Each module instance lends its frame to one decision at a time.
unsafe impl Sync for Frame {}

static FRAME: Frame = Frame {
    busy: AtomicBool::new(false),
    bytes: UnsafeCell::new([0; FRAME_CAPACITY]),
};

struct Decision;

impl Decision {
    fn enter() -> Option<Self> {
        if FRAME.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        Some(Self)
    }

    fn pointer(&self) -> *mut u8 {
        FRAME.bytes.get().cast()
    }
}

impl Drop for Decision {
    fn drop(&mut self) {
        FRAME.busy.store(false, Ordering::Release);
    }
}

fn wire_key(key: &[Value<'_>]) -> [Wire; MAX_KEY_ARITY] {
    let mut wire = [Wire::INVALID; MAX_KEY_ARITY];
    for (wire, &value) in wire.iter_mut().zip(key) {
        *wire = Wire::from_value(value);
    }
    wire
}

#[link(wasm_import_module = "operation")]
unsafe extern "C" {
    fn input(session: u32, pointer: *mut u8, size: usize);
    fn key(session: u32, collection: u32, values: *const Wire, count: usize) -> u32;
    fn field(
        session: u32,
        collection: u32,
        row: u32,
        field: u32,
        result: *mut Wire,
        free: *mut u8,
        capacity: usize,
    );
    fn record_read(session: u32, collection: u32, values: *const Wire, count: usize, token: u32);
    fn record_change(session: u32, collection: u32, row: u32, field: u32, value: *const Wire);
}

struct Host<'a> {
    session: u32,
    frame: &'a Decision,
    used: Cell<Option<usize>>,
}

impl<'a> Reads<'a> for Host<'a> {
    type Row = (u16, u32);
    type Error = Infallible;

    fn key(
        &self,
        collection: u16,
        values: &[Value<'a>],
    ) -> Result<Held<Option<Self::Row>>, Infallible> {
        let wire = wire_key(values);
        let token = unsafe {
            key(
                self.session,
                u32::from(collection),
                wire.as_ptr(),
                values.len(),
            )
        };
        Ok(match token {
            u32::MAX => Held::NotHeld,
            0 => Held::Yes(None),
            token => Held::Yes(Some((collection, token))),
        })
    }

    fn field(&self, (collection, row): Self::Row, field_id: u32) -> Option<Value<'a>> {
        let used = self.used.get()?;
        let available = FRAME_CAPACITY - used;
        let free = self.frame.pointer().wrapping_add(used);
        let mut wire = Wire::INVALID;
        // The import writes only the result and the offered unused bytes.
        unsafe {
            field(
                self.session,
                u32::from(collection),
                row,
                field_id,
                &mut wire,
                free,
                available,
            )
        };
        let text_len = wire.field_text_len().unwrap_or(0);
        if text_len > available {
            self.used.set(None);
            return None;
        }
        // Earlier ranges remain borrowed, and later requests start after this text.
        let text = unsafe { slice::from_raw_parts(free, text_len) };
        let value = wire.value(text)?;
        self.used.set(Some(used + text_len));
        Some(value)
    }
}

fn answer(verdict: Verdict) -> u64 {
    match verdict {
        Verdict::Changed => 0,
        Verdict::Unchanged => 1,
        Verdict::Refused(code) => 2 | (u64::from(code) << 32),
        Verdict::NotHeld => 3,
        Verdict::Arguments => 4,
        Verdict::Stored { slot, field } => 5 | (u64::from(slot) << 8) | (u64::from(field) << 32),
        Verdict::Fault => 7,
    }
}

#[no_mangle]
pub extern "C" fn operation_decide(
    session: u32,
    form_len: usize,
    arg_count: usize,
    text_len: usize,
) -> u64 {
    let Some(frame) = Decision::enter() else {
        return INVALID_FORM;
    };
    decide(&frame, session, form_len, arg_count, text_len)
}

fn decide(
    frame: &Decision,
    session: u32,
    form_len: usize,
    arg_count: usize,
    text_len: usize,
) -> u64 {
    if arg_count > MAX_PARAMS {
        return answer(Verdict::Arguments);
    }
    if form_len > FRAME_CAPACITY || text_len > FRAME_CAPACITY {
        return INVALID_FORM;
    }
    let arg_start = form_len.next_multiple_of(8);
    let pool_start = arg_start + arg_count * WORD_BYTES;
    let length = pool_start + text_len;
    if length > FRAME_CAPACITY {
        return INVALID_FORM;
    }
    let pointer = frame.pointer();
    // The import fills the input prefix. Subsequent imports leave it intact.
    let input_bytes = unsafe {
        input(session, pointer, length);
        slice::from_raw_parts(pointer, length)
    };
    let Ok(form) = Form::decode(&input_bytes[..form_len]) else {
        return INVALID_FORM;
    };

    let pool = &input_bytes[pool_start..];
    let mut args = [Value::Bool(false); MAX_PARAMS];
    let (wires, _) = input_bytes[arg_start..pool_start].as_chunks::<WORD_BYTES>();
    for (arg, wire) in args.iter_mut().zip(wires) {
        let Some(value) = Wire::from_bytes(wire).value(pool) else {
            return answer(Verdict::Arguments);
        };
        *arg = value;
    }
    let host = Host {
        session,
        frame,
        used: Cell::new(Some(length)),
    };
    let mut out = Evaluation::new();
    let verdict = match evaluate(&form, &args[..arg_count], &host, &mut out) {
        Ok(verdict) => verdict,
        Err(never) => match never {},
    };
    for read in out.reads() {
        let token = match read.found {
            Held::Yes(Some((_, token))) => token,
            Held::Yes(None) => 0,
            Held::NotHeld => u32::MAX,
        };
        let wire = wire_key(read.key);
        unsafe {
            record_read(
                session,
                u32::from(read.collection),
                wire.as_ptr(),
                read.key.len(),
                token,
            )
        };
    }
    if host.used.get().is_none() {
        return FRAME_FULL;
    }
    for change in out.changes() {
        for (field, value) in change.fields() {
            let wire = Wire::from_value(value);
            unsafe {
                record_change(
                    session,
                    u32::from(change.collection),
                    change.row.1,
                    field,
                    &wire,
                )
            };
        }
    }
    answer(verdict)
}
