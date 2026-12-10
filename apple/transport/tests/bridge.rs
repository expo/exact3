use super::*;
/// # Safety
/// Request is live; output is owned and must be released with exact_carrier_debug_free.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_request_debug(
    raw: *const c_void,
    len: *mut usize,
) -> *const u8 {
    let w = &*raw.cast::<Request>();
    let Work {
        capability,
        target,
        method,
        url,
        headers,
        body,
        forced,
        cacheable: _,
    } = w;
    let value=serde_json::json!({"capability":capability.info(),"target":target,"method":method,"url":url,"headers":headers,"body":body,"forced":forced}).to_string();
    let bytes = value.into_bytes().into_boxed_slice();
    *len = bytes.len();
    Box::into_raw(bytes).cast()
}
/// # Safety
/// Bytes and len came from request_debug and are freed once.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_debug_free(bytes: *mut u8, len: usize) {
    drop(Box::from_raw(ptr::slice_from_raw_parts_mut(bytes, len)));
}
/// # Safety
/// Session is exclusive, len writable. Debug output is borrowed until the next output.
#[cfg(not(feature = "captured-carrier"))]
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_state(raw: *mut c_void, len: *mut usize) -> *const u8 {
    let s = &mut *raw.cast::<Session>();
    let e = s.engine().unwrap();
    let mut texts = BTreeMap::new();
    for id in ["list", "row-1", "row-2", "title", "save", "error"] {
        if let Ok(Answered::Node(Some(node))) = e.sync(Question::Find { test_id: id.into() }) {
            if let Ok(Answered::Texts(t)) = e.sync(Question::Text { node }) {
                texts.insert(id, t);
            }
        }
    }
    let value = serde_json::json!({"url":e.url(),"turns":e.turns(0),"texts":texts}).to_string();
    let bytes = s.output(value);
    *len = bytes.len();
    bytes.as_ptr()
}
