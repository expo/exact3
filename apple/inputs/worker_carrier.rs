//! Worker transport and clock C FFI entries (`LLP 1250.001`).
use super::*;

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_poll(
    raw: *mut c_void,
    context: *mut c_void,
    start: extern "C" fn(*mut c_void, *mut c_void),
    abort: extern "C" fn(*mut c_void, u64),
) {
    let s = &mut *raw.cast::<WorkerSession>();
    if let Some(ref worker) = s.worker {
        for w in worker.take_work() {
            s.work_queue.push_back(w);
        }
        for c in worker.take_cancelled() {
            s.cancelled_queue.push_back(c);
        }
    }
    while let Some(ticket) = s.cancelled_queue.pop_front() {
        abort(context, ticket);
    }
    while let Some(request) = s.work_queue.pop_front() {
        start(context, Box::into_raw(Box::new(request)).cast());
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_release(raw: *mut c_void) {
    if !raw.is_null() {
        drop(Box::from_raw(raw.cast::<Work<WorkerCapability>>()));
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_ticket(raw: *const c_void) -> u64 {
    (*raw.cast::<Work<WorkerCapability>>()).capability.ticket
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_url(
    raw: *const c_void,
    len: *mut usize,
) -> *const u8 {
    let v = &(*raw.cast::<Work<WorkerCapability>>()).url;
    *len = v.len();
    v.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_method(
    raw: *const c_void,
    len: *mut usize,
) -> *const u8 {
    let v = &(*raw.cast::<Work<WorkerCapability>>()).method;
    *len = v.len();
    v.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_request_body(
    raw: *const c_void,
    len: *mut usize,
) -> *const u8 {
    let v = &(*raw.cast::<Work<WorkerCapability>>()).body;
    *len = v.len();
    v.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_header_count(raw: *const c_void) -> usize {
    (*raw.cast::<Work<WorkerCapability>>()).headers.len()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_header_name(
    raw: *const c_void,
    index: usize,
    len: *mut usize,
) -> *const u8 {
    let v = &(&(*raw.cast::<Work<WorkerCapability>>()).headers)[index].0;
    *len = v.len();
    v.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_header_value(
    raw: *const c_void,
    index: usize,
    len: *mut usize,
) -> *const u8 {
    let v = &(&(*raw.cast::<Work<WorkerCapability>>()).headers)[index].1;
    *len = v.len();
    v.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_request_debug(
    raw: *const c_void,
    len: *mut usize,
) -> *const u8 {
    let w = &*raw.cast::<Work<WorkerCapability>>();
    let value = serde_json::json!({
        "capability": w.capability.info,
        "target": w.target,
        "method": w.method,
        "url": w.url,
        "headers": w.headers,
        "body": w.body,
        "forced": w.forced
    })
    .to_string();
    let bytes = value.into_bytes().into_boxed_slice();
    *len = bytes.len();
    Box::into_raw(bytes).cast()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_deliver(
    raw: *mut c_void,
    request: *const c_void,
    reply: *mut c_void,
    len: *mut usize,
) -> *const u8 {
    let s = &mut *raw.cast::<WorkerSession>();
    let reply = *Box::from_raw(reply.cast::<Reply>());
    let req = &*request.cast::<Work<WorkerCapability>>();
    let value = match &s.worker {
        Some(w) => match w.deliver(req.capability.clone(), reply) {
            Ok(_) => "Accepted".into(),
            Err(v) => format!("{v:?}"),
        },
        None => "Ended".into(),
    };
    s.output = value;
    *len = s.output.len();
    s.output.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_open_kept(
    raw: *mut c_void,
    url: *const u8,
    url_len: usize,
    kept: *const u8,
    kept_len: usize,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    if !kept.is_null() && kept_len > 0 {
        let bytes = slice::from_raw_parts(kept, kept_len).to_vec();
        *s.pending_kept_seed.lock().unwrap() = Some(bytes);
    }
    exact_worker_open(raw, url, url_len)
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_carrier_take_kept(
    raw: *mut c_void,
    len: *mut usize,
) -> *const u8 {
    let s = &mut *raw.cast::<WorkerSession>();
    let Some(bytes) = s.meta.0.lock().unwrap().kept_bytes.take() else {
        *len = 0;
        return ptr::null();
    };
    let mut boxed = bytes.into_boxed_slice();
    *len = boxed.len();
    let out = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    out
}

#[cfg(not(any(exact_host_appkit, test)))]
#[no_mangle]
pub unsafe extern "C" fn exact_worker_identifiers(
    _raw: *mut c_void,
    _cursor: *mut c_void,
    _ctx: *mut c_void,
    _receive: extern "C" fn(*mut c_void, u32, u32, *const u8, usize),
) -> *mut c_void {
    ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_live_clock(
    raw: *mut c_void,
    now: unsafe extern "C" fn() -> f64,
) -> bool {
    if raw.is_null() {
        return false;
    }
    let s = &mut *raw.cast::<WorkerSession>();
    s.clock.lock().unwrap().set_host(now);
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_deadline(
    raw: *mut c_void,
    now: f64,
    when: *mut f64,
    leeway: *mut f64,
    out_arm: *mut *mut ArmedDeadline,
) -> bool {
    let s = &*raw.cast::<WorkerSession>();
    let m = s.meta.0.lock().unwrap();
    let Some(arm) = m.armed_deadline else {
        return false;
    };
    let clock = s.clock.lock().unwrap();
    let engine_now = clock.to_engine_ms(now);
    let Some((engine_at, tol)) = crate::entries::arm(Some(arm.time), engine_now) else {
        return false;
    };
    let host_at = clock.to_host_ms(engine_at);
    drop(clock);
    if !when.is_null() {
        *when = host_at;
    }
    if !leeway.is_null() {
        *leeway = tol;
    }
    if !out_arm.is_null() {
        *out_arm = Box::into_raw(Box::new(arm));
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn exact_worker_wake(
    raw: *mut c_void,
    arm: *const ArmedDeadline,
    now: f64,
    ran: *mut bool,
) -> bool {
    let s = &mut *raw.cast::<WorkerSession>();
    if !ran.is_null() {
        *ran = false;
    }
    if arm.is_null() {
        return true;
    }
    let Some(ref worker) = s.worker else {
        return false;
    };
    let engine_now = s.clock.lock().unwrap().to_engine_ms(now);
    let mut wakes = s.pending_wakes.lock().unwrap();
    wakes.push_back((*arm, engine_now));
    match worker.post_reserving_slot(Event::Clock { by_ms: None }) {
        Ok(_) => {
            drop(wakes);
            if !ran.is_null() {
                *ran = true;
            }
            true
        }
        Err(_) => {
            wakes.pop_back();
            false
        }
    }
}

#[cfg(exact_canvas_images)]
#[no_mangle]
pub unsafe extern "C" fn exact_worker_image_sizes(
    raw: *mut c_void,
    records: *const exact_scene::NaturalImageSize,
    n: usize,
    arena: *const u8,
    len: usize,
) -> bool {
    if n == 0 {
        return true;
    }
    if raw.is_null() {
        return false;
    }
    let s = &mut *raw.cast::<WorkerSession>();
    if records.is_null() || (arena.is_null() && len != 0) {
        s.error =
            "image size records and source arena must be present; report the shown source".into();
        return false;
    }
    let Some(ref worker) = s.worker else {
        return false;
    };
    let recs = slice::from_raw_parts(records, n);
    let bytes = if len == 0 {
        &[]
    } else {
        slice::from_raw_parts(arena, len)
    };
    let mut decoded = Vec::with_capacity(n);
    for r in recs {
        let Some(source) = bytes
            .get(r.source_offset as usize..)
            .and_then(|b| b.get(..r.source_count as usize))
            .and_then(|b| core::str::from_utf8(b).ok())
        else {
            s.error =
                "image size source is outside its UTF-8 arena; report the shown source".into();
            return false;
        };
        decoded.push(exact_apple_session::ImageSize {
            session: r.session,
            revision: r.revision,
            node: r.node,
            generation: r.generation,
            width: r.width,
            height: r.height,
            source: source.into(),
        });
    }
    let mut queue = s.pending_image_sizes.lock().unwrap();
    queue.push_back(decoded);
    drop(queue);
    let _ = worker.post_reserving_slot(Event::Clock { by_ms: None });
    true
}
