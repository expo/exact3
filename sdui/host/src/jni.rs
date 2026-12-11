//! Android JNI trampolines connecting `dev.exact.sdui.ExactSduiBridge` to `ExactSduiHost`
//! (`LLP 1210.000`, `LLP 1219.002`, `LLP 1220.000`, `LLP 1222.000`, `LLP 1222.001`, `P9`, `P12`).
//!
//! Exported only into opt-in SDUI Android shared libraries via [`crate::android_sdui_jni!`];
//! `hello_android.so` links zero bytes of this module (`P9`).

use crate::ffi::{
    exact_sdui_copy_arena_leaf_scene, exact_sdui_copy_arena_projected_scene_bin,
    exact_sdui_copy_arena_projected_scene_json, exact_sdui_copy_last_texts_json,
    exact_sdui_copy_projected_scene_json, exact_sdui_deliver_x3rs_frame,
    exact_sdui_deliver_x3rs_stream, exact_sdui_dismiss_artifact_sheet, exact_sdui_host_create,
    exact_sdui_host_destroy, exact_sdui_mount_x3wd_widget, exact_sdui_open_artifact_sheet,
    exact_sdui_register_action, exact_sdui_register_component, exact_sdui_remote_get_island_number,
    exact_sdui_remote_invoke_server_action, exact_sdui_remote_push_begin,
    exact_sdui_remote_push_feed, exact_sdui_remote_resume_cursor,
    exact_sdui_remote_set_island_number, exact_sdui_set_quarantine_path, exact_sdui_unmount_arena,
    exact_sdui_widget_lower_chart, exact_sdui_widget_press_node, exact_sdui_widget_set_bool_cell,
    exact_sdui_widget_set_number_cell, exact_sdui_widget_set_string_cell,
    exact_sdui_widget_take_event, ExactSduiHost, SDUI_ERR_BUFFER_TOO_SMALL, SDUI_ERR_INVALID_ARG,
    SDUI_OK,
};
pub use jni::errors::{Result, ThrowRuntimeExAndDefault};
pub use jni::objects::{JByteArray, JClass, JIntArray, JLongArray, JString};
pub use jni::sys::{jboolean, jbyteArray, jdouble, jfloat, jint, jlong};
pub use jni::{Env, EnvUnowned};
use std::ptr;

/// Convert a non-zero, properly aligned `jlong` handle back to a live `ExactSduiHost` pointer.
/// ARM64 Android heap pointers carry a non-zero top-byte tag (TBI/MTE, e.g. `0xb4...`), which
/// sets bit 63 in signed `jlong`, so only `0` and unaligned values are rejected.
pub fn handle_from_jlong(raw: jlong) -> Option<*mut ExactSduiHost> {
    if raw == 0 {
        return None;
    }
    let addr = raw as u64 as usize;
    if addr % std::mem::align_of::<ExactSduiHost>() != 0 {
        return None;
    }
    Some(addr as *mut ExactSduiHost)
}

pub fn create_host(session_id: jlong, envelope_digest: jlong, viewport_height_px: jfloat) -> jlong {
    let ptr = exact_sdui_host_create(
        session_id as u64,
        envelope_digest as u64,
        viewport_height_px,
    );
    ptr as usize as jlong
}

/// # Safety
/// `raw` must be `0` or an active handle returned by [`create_host`] not yet destroyed.
pub unsafe fn destroy_host(raw: jlong) {
    if let Some(ptr) = handle_from_jlong(raw) {
        unsafe { exact_sdui_host_destroy(ptr) };
    }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn set_quarantine_path(raw: jlong, path: &str) -> jint {
    let Some(ptr) = handle_from_jlong(raw) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_set_quarantine_path(ptr, path.as_ptr(), path.len()) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn register_component(raw: jlong, name: &str) -> jint {
    let Some(ptr) = handle_from_jlong(raw) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_register_component(ptr, name.as_ptr(), name.len()) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn register_action(raw: jlong, name: &str) -> jint {
    let Some(ptr) = handle_from_jlong(raw) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_register_action(ptr, name.as_ptr(), name.len()) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn mount_x3wd_widget(
    raw: jlong,
    arena_id: jint,
    message_id: jlong,
    widget_hash: jlong,
    frame: &[u8],
    fallback: &str,
) -> jint {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe {
        exact_sdui_mount_x3wd_widget(
            ptr,
            arena,
            message_id as u64,
            widget_hash as u64,
            frame.as_ptr(),
            frame.len(),
            fallback.as_ptr(),
            fallback.len(),
        )
    }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn unmount_arena(raw: jlong, arena_id: jint) -> jint {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_unmount_arena(ptr, arena) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn set_number_cell(raw: jlong, arena_id: jint, cell_idx: jint, value: jdouble) -> jint {
    let (Some(ptr), Ok(arena), Ok(cell)) = (
        handle_from_jlong(raw),
        u32::try_from(arena_id),
        u16::try_from(cell_idx),
    ) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_widget_set_number_cell(ptr, arena, cell, value) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn set_bool_cell(raw: jlong, arena_id: jint, cell_idx: jint, value: jboolean) -> jint {
    let (Some(ptr), Ok(arena), Ok(cell)) = (
        handle_from_jlong(raw),
        u32::try_from(arena_id),
        u16::try_from(cell_idx),
    ) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_widget_set_bool_cell(ptr, arena, cell, value) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn set_string_cell(raw: jlong, arena_id: jint, cell_idx: jint, value: &str) -> jint {
    let (Some(ptr), Ok(arena), Ok(cell)) = (
        handle_from_jlong(raw),
        u32::try_from(arena_id),
        u16::try_from(cell_idx),
    ) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_widget_set_string_cell(ptr, arena, cell, value.as_ptr(), value.len()) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn press_node(
    raw: jlong,
    arena_id: jint,
    node_idx: jint,
    user_gesture: jboolean,
) -> jint {
    let (Some(ptr), Ok(arena), Ok(node)) = (
        handle_from_jlong(raw),
        u32::try_from(arena_id),
        u32::try_from(node_idx),
    ) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_widget_press_node(ptr, arena, node, user_gesture) }
}

/// Status-framed single-shot `WidgetEvent` bytes: `[i32_le status][event_frame_bytes...]`.
/// Status `0` with 4 bytes means no event pending; status `0` with `> 4` bytes carries
/// `[u16_le action_len][action_utf8][u32_le payload_len][payload_utf8]`.
///
/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn take_widget_event_framed(raw: jlong, arena_id: jint) -> Vec<u8> {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return SDUI_ERR_INVALID_ARG.to_le_bytes().to_vec();
    };
    let mut len = 0usize;
    let probe = unsafe { exact_sdui_widget_take_event(ptr, arena, ptr::null_mut(), 0, &mut len) };
    if probe == SDUI_OK && len == 0 {
        return SDUI_OK.to_le_bytes().to_vec();
    }
    if probe != SDUI_ERR_BUFFER_TOO_SMALL && probe != SDUI_OK {
        return probe.to_le_bytes().to_vec();
    }
    let mut out = Vec::with_capacity(4 + len);
    out.extend_from_slice(&SDUI_OK.to_le_bytes());
    out.resize(4 + len, 0u8);
    let mut written = 0usize;
    let rc = unsafe {
        exact_sdui_widget_take_event(ptr, arena, out[4..].as_mut_ptr(), len, &mut written)
    };
    if rc != SDUI_OK {
        return rc.to_le_bytes().to_vec();
    }
    out.truncate(4 + written);
    out
}

/// Status-framed server action authorization result:
/// - On `0`: `[i32_le 0][u64_le digest][u16_le name_len][name_utf8]`
/// - On refusal: `[i32_le err_code]` (preserves `-2` ProfileMismatch vs `-4` InvalidData vs `-1`).
///
/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn invoke_server_action_framed(raw: jlong, arena_id: jint, node_idx: jint) -> Vec<u8> {
    let (Some(ptr), Ok(arena), Ok(node)) = (
        handle_from_jlong(raw),
        u32::try_from(arena_id),
        u32::try_from(node_idx),
    ) else {
        return SDUI_ERR_INVALID_ARG.to_le_bytes().to_vec();
    };
    let mut len = 0usize;
    let mut digest = 0u64;
    let probe = unsafe {
        exact_sdui_remote_invoke_server_action(
            ptr,
            arena,
            node,
            ptr::null_mut(),
            0,
            &mut len,
            &mut digest,
        )
    };
    if probe != SDUI_ERR_BUFFER_TOO_SMALL && probe != SDUI_OK {
        return probe.to_le_bytes().to_vec();
    }
    let mut name_buf = vec![0u8; len];
    let mut written = 0usize;
    let rc = unsafe {
        exact_sdui_remote_invoke_server_action(
            ptr,
            arena,
            node,
            name_buf.as_mut_ptr(),
            name_buf.len(),
            &mut written,
            &mut digest,
        )
    };
    if rc != SDUI_OK {
        return rc.to_le_bytes().to_vec();
    }
    name_buf.truncate(written);
    let name_len_u16 = u16::try_from(name_buf.len()).unwrap_or(u16::MAX);
    let mut out = Vec::with_capacity(4 + 8 + 2 + name_buf.len());
    out.extend_from_slice(&SDUI_OK.to_le_bytes());
    out.extend_from_slice(&digest.to_le_bytes());
    out.extend_from_slice(&name_len_u16.to_le_bytes());
    out.extend_from_slice(&name_buf[..usize::from(name_len_u16)]);
    out
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn deliver_x3rs_frame(
    raw: jlong,
    arena_id: jint,
    stream_id: jlong,
    frame: &[u8],
) -> jint {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe {
        exact_sdui_deliver_x3rs_frame(ptr, arena, stream_id as u64, frame.as_ptr(), frame.len())
    }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn deliver_x3rs_stream(
    raw: jlong,
    arena_id: jint,
    stream_id: jlong,
    stream: &[u8],
) -> jint {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe {
        exact_sdui_deliver_x3rs_stream(ptr, arena, stream_id as u64, stream.as_ptr(), stream.len())
    }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn remote_push_begin(
    raw: jlong,
    arena_id: jint,
    stream_id: jlong,
    epoch: jlong,
) -> jint {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_remote_push_begin(ptr, arena, stream_id as u64, epoch as u64) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn remote_push_feed(
    raw: jlong,
    arena_id: jint,
    stream_id: jlong,
    chunk: &[u8],
) -> (jint, jint, jint) {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return (SDUI_ERR_INVALID_ARG, 0, 0);
    };
    let mut applied = 0u32;
    let mut keepalives = 0u32;
    let rc = unsafe {
        exact_sdui_remote_push_feed(
            ptr,
            arena,
            stream_id as u64,
            chunk.as_ptr(),
            chunk.len(),
            &mut applied,
            &mut keepalives,
        )
    };
    (rc, applied as jint, keepalives as jint)
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn remote_resume_cursor(raw: jlong, arena_id: jint) -> (jint, [jlong; 4]) {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return (SDUI_ERR_INVALID_ARG, [0; 4]);
    };
    let mut has_skel = 0u8;
    let mut epoch = 0u64;
    let mut skel_id = 0u64;
    let mut last_seq = 0u64;
    let rc = unsafe {
        exact_sdui_remote_resume_cursor(
            ptr.cast_const(),
            arena,
            &mut has_skel,
            &mut epoch,
            &mut skel_id,
            &mut last_seq,
        )
    };
    (
        rc,
        [
            jlong::from(has_skel),
            epoch as jlong,
            skel_id as jlong,
            last_seq as jlong,
        ],
    )
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn set_remote_island_number(
    raw: jlong,
    arena_id: jint,
    component: &str,
    slot: &str,
    key: &str,
    value: jdouble,
) -> jint {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe {
        exact_sdui_remote_set_island_number(
            ptr,
            arena,
            component.as_ptr(),
            component.len(),
            slot.as_ptr(),
            slot.len(),
            key.as_ptr(),
            key.len(),
            value,
        )
    }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn get_remote_island_number(
    raw: jlong,
    arena_id: jint,
    component: &str,
    slot: &str,
    key: &str,
) -> jdouble {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return f64::NAN;
    };
    let mut out = 0.0_f64;
    let rc = unsafe {
        exact_sdui_remote_get_island_number(
            ptr.cast_const(),
            arena,
            component.as_ptr(),
            component.len(),
            slot.as_ptr(),
            slot.len(),
            key.as_ptr(),
            key.len(),
            &mut out,
        )
    };
    if rc == SDUI_OK {
        out
    } else {
        f64::NAN
    }
}

fn copy_sized(mut call: impl FnMut(*mut u8, usize, *mut usize) -> i32) -> Option<Vec<u8>> {
    let mut len = 0usize;
    let probe = call(ptr::null_mut(), 0, &mut len);
    if probe == SDUI_OK && len == 0 {
        return Some(Vec::new());
    }
    if probe != SDUI_ERR_BUFFER_TOO_SMALL && probe != SDUI_OK {
        return None;
    }
    let mut buf = vec![0u8; len];
    let mut written = 0usize;
    let rc = call(buf.as_mut_ptr(), buf.len(), &mut written);
    if rc != SDUI_OK {
        return None;
    }
    buf.truncate(written);
    Some(buf)
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn lower_chart_bytes(
    raw: jlong,
    arena_id: jint,
    chart_idx: jint,
    width: jfloat,
    height: jfloat,
) -> Option<Vec<u8>> {
    let (Some(ptr), Ok(arena), Ok(chart)) = (
        handle_from_jlong(raw),
        u32::try_from(arena_id),
        u32::try_from(chart_idx),
    ) else {
        return None;
    };
    copy_sized(|out_ptr, out_cap, out_len| unsafe {
        exact_sdui_widget_lower_chart(ptr, arena, chart, width, height, out_ptr, out_cap, out_len)
    })
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn open_artifact_sheet(raw: jlong, artifact_id: &str, large_detent: jboolean) -> jint {
    let Some(ptr) = handle_from_jlong(raw) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe {
        exact_sdui_open_artifact_sheet(ptr, artifact_id.as_ptr(), artifact_id.len(), large_detent)
    }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn dismiss_artifact_sheet(raw: jlong) -> jint {
    let Some(ptr) = handle_from_jlong(raw) else {
        return SDUI_ERR_INVALID_ARG;
    };
    unsafe { exact_sdui_dismiss_artifact_sheet(ptr) }
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn copy_last_texts_bytes(raw: jlong) -> Option<Vec<u8>> {
    let ptr = handle_from_jlong(raw)?.cast_const();
    copy_sized(|out_ptr, out_cap, out_len| unsafe {
        exact_sdui_copy_last_texts_json(ptr, out_ptr, out_cap, out_len)
    })
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn copy_projected_scene_bytes(raw: jlong) -> Option<Vec<u8>> {
    let ptr = handle_from_jlong(raw)?.cast_const();
    copy_sized(|out_ptr, out_cap, out_len| unsafe {
        exact_sdui_copy_projected_scene_json(ptr, out_ptr, out_cap, out_len)
    })
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn copy_arena_projected_scene_bytes(raw: jlong, arena_id: jint) -> Option<Vec<u8>> {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return None;
    };
    copy_sized(|out_ptr, out_cap, out_len| unsafe {
        exact_sdui_copy_arena_projected_scene_json(
            ptr.cast_const(),
            arena,
            out_ptr,
            out_cap,
            out_len,
        )
    })
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn copy_arena_projected_scene_bin_bytes(
    raw: jlong,
    arena_id: jint,
    since_revision: jint,
) -> Option<Vec<u8>> {
    let (Some(ptr), Ok(arena)) = (handle_from_jlong(raw), u32::try_from(arena_id)) else {
        return None;
    };
    // Preserve full unsigned 32-bit revision bits across JNI (`LLP 1222.000` D3).
    let since_rev = since_revision as u32;
    copy_sized(|out_ptr, out_cap, out_len| unsafe {
        exact_sdui_copy_arena_projected_scene_bin(
            ptr.cast_const(),
            arena,
            since_rev,
            out_ptr,
            out_cap,
            out_len,
        )
    })
}

/// # Safety
/// `raw` must be an active handle returned by [`create_host`].
pub unsafe fn copy_arena_leaf_scene_bytes(
    raw: jlong,
    arena_id: jint,
    node_idx: jint,
    font_size_pt: jfloat,
) -> Option<Vec<u8>> {
    let (Some(ptr), Ok(arena), Ok(idx)) = (
        handle_from_jlong(raw),
        u32::try_from(arena_id),
        u32::try_from(node_idx),
    ) else {
        return None;
    };
    copy_sized(|out_ptr, out_cap, out_len| unsafe {
        exact_sdui_copy_arena_leaf_scene(
            ptr.cast_const(),
            arena,
            idx,
            font_size_pt,
            out_ptr,
            out_cap,
            out_len,
        )
    })
}

pub fn optional_byte_array(env: &mut Env<'_>, bytes: Option<Vec<u8>>) -> Result<jbyteArray> {
    match bytes {
        Some(buf) => Ok(env.byte_array_from_slice(&buf)?.into_raw()),
        None => Ok(ptr::null_mut()),
    }
}

/// Export all 28 `Java_dev_exact_sdui_ExactSduiBridge_native*` JNI entry points from an opt-in
/// Android `cdylib` (`LLP 1210.000`, `LLP 1219.002`, `LLP 1220.000`, `LLP 1222.000`, `LLP 1222.001`, `P9`).
#[macro_export]
macro_rules! android_sdui_jni {
    () => {
        mod exact_sdui_android_exports {
            use $crate::jni::*;

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeCreateHost(
                _env, session_id: jlong, envelope_digest: jlong, viewport_height_px: jfloat
            ) -> jlong {
                Ok(create_host(session_id, envelope_digest, viewport_height_px))
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeSetQuarantinePath(
                env, handle: jlong, path: JString<'frame>
            ) -> jint {
                let path = path.try_to_string(env)?;
                Ok(unsafe { set_quarantine_path(handle, &path) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeDestroyHost(
                _env, handle: jlong
            ) -> () {
                unsafe { destroy_host(handle) };
                Ok(())
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeRegisterComponent(
                env, handle: jlong, name: JString<'frame>
            ) -> jint {
                let name = name.try_to_string(env)?;
                Ok(unsafe { register_component(handle, &name) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeRegisterAction(
                env, handle: jlong, name: JString<'frame>
            ) -> jint {
                let name = name.try_to_string(env)?;
                Ok(unsafe { register_action(handle, &name) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeMountX3wdWidget(
                env,
                handle: jlong,
                arena_id: jint,
                message_id: jlong,
                widget_hash: jlong,
                frame: JByteArray<'frame>,
                fallback: JString<'frame>
            ) -> jint {
                let frame = env.convert_byte_array(&frame)?;
                let fallback = fallback.try_to_string(env)?;
                Ok(unsafe {
                    mount_x3wd_widget(handle, arena_id, message_id, widget_hash, &frame, &fallback)
                })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeUnmountArena(
                _env, handle: jlong, arena_id: jint
            ) -> jint {
                Ok(unsafe { unmount_arena(handle, arena_id) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeSetNumberCell(
                _env, handle: jlong, arena_id: jint, cell_idx: jint, value: jdouble
            ) -> jint {
                Ok(unsafe { set_number_cell(handle, arena_id, cell_idx, value) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeSetBoolCell(
                _env, handle: jlong, arena_id: jint, cell_idx: jint, value: jboolean
            ) -> jint {
                Ok(unsafe { set_bool_cell(handle, arena_id, cell_idx, value) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeSetStringCell(
                env, handle: jlong, arena_id: jint, cell_idx: jint, value: JString<'frame>
            ) -> jint {
                let value = value.try_to_string(env)?;
                Ok(unsafe { set_string_cell(handle, arena_id, cell_idx, &value) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativePressNode(
                _env, handle: jlong, arena_id: jint, node_idx: jint, user_gesture: jboolean
            ) -> jint {
                Ok(unsafe { press_node(handle, arena_id, node_idx, user_gesture) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeTakeWidgetEvent(
                env, handle: jlong, arena_id: jint
            ) -> jbyteArray {
                let framed = unsafe { take_widget_event_framed(handle, arena_id) };
                Ok(env.byte_array_from_slice(&framed)?.into_raw())
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeDeliverX3rsFrame(
                env, handle: jlong, arena_id: jint, stream_id: jlong, frame: JByteArray<'frame>
            ) -> jint {
                let frame = env.convert_byte_array(&frame)?;
                Ok(unsafe { deliver_x3rs_frame(handle, arena_id, stream_id, &frame) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeDeliverX3rsStream(
                env, handle: jlong, arena_id: jint, stream_id: jlong, stream: JByteArray<'frame>
            ) -> jint {
                let stream = env.convert_byte_array(&stream)?;
                Ok(unsafe { deliver_x3rs_stream(handle, arena_id, stream_id, &stream) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeRemotePushBegin(
                _env, handle: jlong, arena_id: jint, stream_id: jlong, epoch: jlong
            ) -> jint {
                Ok(unsafe { remote_push_begin(handle, arena_id, stream_id, epoch) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeRemotePushFeed(
                env,
                handle: jlong,
                arena_id: jint,
                stream_id: jlong,
                chunk: JByteArray<'frame>,
                out_counts: JIntArray<'frame>
            ) -> jint {
                let chunk = env.convert_byte_array(&chunk)?;
                let (rc, applied, keepalives) =
                    unsafe { remote_push_feed(handle, arena_id, stream_id, &chunk) };
                if !out_counts.is_null() && out_counts.len(env)? >= 2 {
                    out_counts.set_region(env, 0, &[applied, keepalives])?;
                }
                Ok(rc)
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeRemoteResumeCursor(
                env, handle: jlong, arena_id: jint, out_cursor: JLongArray<'frame>
            ) -> jint {
                let (rc, cursor) = unsafe { remote_resume_cursor(handle, arena_id) };
                if !out_cursor.is_null() && out_cursor.len(env)? >= 4 {
                    out_cursor.set_region(env, 0, &cursor)?;
                }
                Ok(rc)
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeInvokeServerAction(
                env, handle: jlong, arena_id: jint, node_idx: jint
            ) -> jbyteArray {
                let framed = unsafe { invoke_server_action_framed(handle, arena_id, node_idx) };
                Ok(env.byte_array_from_slice(&framed)?.into_raw())
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeSetRemoteIslandNumber(
                env,
                handle: jlong,
                arena_id: jint,
                component: JString<'frame>,
                slot: JString<'frame>,
                key: JString<'frame>,
                value: jdouble
            ) -> jint {
                let component = component.try_to_string(env)?;
                let slot = slot.try_to_string(env)?;
                let key = key.try_to_string(env)?;
                Ok(unsafe {
                    set_remote_island_number(handle, arena_id, &component, &slot, &key, value)
                })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeGetRemoteIslandNumber(
                env,
                handle: jlong,
                arena_id: jint,
                component: JString<'frame>,
                slot: JString<'frame>,
                key: JString<'frame>
            ) -> jdouble {
                let component = component.try_to_string(env)?;
                let slot = slot.try_to_string(env)?;
                let key = key.try_to_string(env)?;
                Ok(unsafe { get_remote_island_number(handle, arena_id, &component, &slot, &key) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeLowerChart(
                env,
                handle: jlong,
                arena_id: jint,
                chart_idx: jint,
                width: jfloat,
                height: jfloat
            ) -> jbyteArray {
                let bytes = unsafe { lower_chart_bytes(handle, arena_id, chart_idx, width, height) };
                optional_byte_array(env, bytes)
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeOpenArtifactSheet(
                env, handle: jlong, artifact_id: JString<'frame>, large_detent: jboolean
            ) -> jint {
                let artifact_id = artifact_id.try_to_string(env)?;
                Ok(unsafe { open_artifact_sheet(handle, &artifact_id, large_detent) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeDismissArtifactSheet(
                _env, handle: jlong
            ) -> jint {
                Ok(unsafe { dismiss_artifact_sheet(handle) })
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeCopyLastTextsJson(
                env, handle: jlong
            ) -> jbyteArray {
                let bytes = unsafe { copy_last_texts_bytes(handle) };
                optional_byte_array(env, bytes)
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeCopyProjectedSceneJson(
                env, handle: jlong
            ) -> jbyteArray {
                let bytes = unsafe { copy_projected_scene_bytes(handle) };
                optional_byte_array(env, bytes)
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeCopyArenaProjectedSceneJson(
                env, handle: jlong, arena_id: jint
            ) -> jbyteArray {
                let bytes = unsafe { copy_arena_projected_scene_bytes(handle, arena_id) };
                optional_byte_array(env, bytes)
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeCopyArenaProjectedSceneBin(
                env, handle: jlong, arena_id: jint, since_revision: jint
            ) -> jbyteArray {
                let bytes = unsafe { copy_arena_projected_scene_bin_bytes(handle, arena_id, since_revision) };
                optional_byte_array(env, bytes)
            });

            $crate::android_sdui_jni!(@entry Java_dev_exact_sdui_ExactSduiBridge_nativeCopyArenaLeafScene(
                env, handle: jlong, arena_id: jint, node_idx: jint, font_size_pt: jfloat
            ) -> jbyteArray {
                let bytes = unsafe { copy_arena_leaf_scene_bytes(handle, arena_id, node_idx, font_size_pt) };
                optional_byte_array(env, bytes)
            });
        }
    };
    (@entry $name:ident($env:ident $(, $arg:ident: $ty:ty)*) -> $out:ty $body:block) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name<'frame>(
            mut env: EnvUnowned<'frame>,
            _class: JClass<'frame>,
            $($arg: $ty),*
        ) -> $out {
            env.with_env(|$env| -> Result<_> { $body }).resolve::<ThrowRuntimeExAndDefault>()
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expand all 28 JNI entry points under Linux tests so every signature typechecks against jni 0.22.4.
    crate::android_sdui_jni!();

    #[test]
    fn jni_helpers_lifecycle_and_projected_scene_roundtrip() {
        let handle = create_host(99, 0xABCD_1234, 844.0);
        assert_ne!(handle, 0);
        assert_eq!(
            unsafe { set_quarantine_path(handle, "/tmp/exact-sdui-jni-test-ledger.bin") },
            SDUI_OK
        );
        assert_eq!(
            unsafe { set_quarantine_path(handle, "") },
            SDUI_ERR_INVALID_ARG
        );
        assert_eq!(
            unsafe { set_quarantine_path(0, "/tmp/exact-sdui-jni-test-ledger.bin") },
            SDUI_ERR_INVALID_ARG
        );
        assert_eq!(
            unsafe { register_component(handle, "NoteInspector") },
            SDUI_OK
        );
        assert_eq!(unsafe { register_action(handle, "open_note") }, SDUI_OK);
        assert_eq!(
            unsafe { open_artifact_sheet(handle, "sim-1", true) },
            SDUI_OK
        );
        assert_eq!(unsafe { dismiss_artifact_sheet(handle) }, SDUI_OK);
        let texts = unsafe { copy_last_texts_bytes(handle) }.expect("texts json");
        assert_eq!(texts, b"[]");
        let scene = unsafe { copy_projected_scene_bytes(handle) }.expect("scene json");
        assert_eq!(scene, b"{}");
        let missing = unsafe { get_remote_island_number(handle, 1, "NoteInspector", "slot", "k") };
        assert!(missing.is_nan());
        let (cur_rc, cur) = unsafe { remote_resume_cursor(handle, 1) };
        assert_eq!(cur_rc, SDUI_OK);
        assert_eq!(cur, [0, 0, 0, 0]);
        assert_eq!(unsafe { unmount_arena(handle, 1) }, SDUI_OK);
        unsafe { destroy_host(handle) };
    }

    #[test]
    fn seeded_jni_rejects_zero_negative_and_unaligned_handles() {
        assert!(handle_from_jlong(0).is_none());
        assert!(handle_from_jlong(-1).is_none());
        assert!(handle_from_jlong(3).is_none());
        let tbi_tagged = (0xb400_0070_0000_0010_u64) as jlong;
        assert!(handle_from_jlong(tbi_tagged).is_some());
        assert_eq!(
            unsafe { register_component(0, "Island") },
            SDUI_ERR_INVALID_ARG
        );
        assert_eq!(
            unsafe { set_number_cell(0, 1, 0, 1.0) },
            SDUI_ERR_INVALID_ARG
        );
        assert_eq!(
            unsafe { set_number_cell(0, -1, 0, 1.0) },
            SDUI_ERR_INVALID_ARG
        );
        assert_eq!(unsafe { press_node(0, 1, -1, true) }, SDUI_ERR_INVALID_ARG);
        assert_eq!(unsafe { unmount_arena(0, 1) }, SDUI_ERR_INVALID_ARG);
        assert_eq!(
            unsafe { remote_push_begin(0, 1, 1, 1) },
            SDUI_ERR_INVALID_ARG
        );
        assert!(unsafe { lower_chart_bytes(0, 1, 0, 320.0, 200.0) }.is_none());
        assert!(unsafe { copy_projected_scene_bytes(0) }.is_none());
        assert!(unsafe { get_remote_island_number(0, 1, "C", "s", "k") }.is_nan());
        unsafe { destroy_host(0) };
    }
}
