use super::WorkerCore;
#[cfg(feature = "clipboard-writer")]
use super::WorkerSession;

use std::ffi::c_void;

/// C wake callback (`ctx`, `wake_fn`, `drop_fn`), invoked off-main when the worker publishes.
pub(super) struct HostWake {
    pub(super) ctx: usize,
    pub(super) wake: Option<unsafe extern "C" fn(*mut c_void)>,
    pub(super) drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
}

impl HostWake {
    pub(super) fn call(&self) {
        if let Some(f) = self.wake {
            unsafe { f(self.ctx as *mut c_void) };
        }
    }
}

impl Drop for HostWake {
    fn drop(&mut self) {
        if let Some(d) = self.drop_fn {
            unsafe { d(self.ctx as *mut c_void) };
        }
    }
}

impl WorkerCore {
    pub(super) fn publish_host_commands(&mut self) -> bool {
        #[allow(unused_mut)]
        let mut wake = false;
        #[cfg(exact_mac_modules)]
        {
            wake |= self.publish_modules();
        }
        #[cfg(any(test, feature = "worker-haptics"))]
        {
            wake |= self.publish_haptics();
        }
        #[cfg(all(exact_host_appkit, exact_core_product))]
        {
            wake |= self.publish_window_intents();
        }
        #[cfg(feature = "clipboard-writer")]
        {
            let mut writes = Vec::new();
            self.loaded
                .engine
                .take_clipboard_writes(|s| writes.push(s.to_owned()));
            if !writes.is_empty() {
                let mut meta = self.meta.0.lock().unwrap();
                if !meta.closed {
                    wake |= meta.clipboard.is_empty();
                    meta.clipboard.append(&mut writes);
                }
            }
        }
        wake
    }
}

/// # Safety
/// The session is live; the receiver copies each borrowed UTF-8 argument.
#[cfg(feature = "clipboard-writer")]
#[no_mangle]
pub unsafe extern "C" fn exact_worker_take_clipboard(
    raw: *mut std::ffi::c_void,
    context: *mut std::ffi::c_void,
    emit: exact_apple_session::ClipboardEmit,
) {
    if let (Some(s), Some(emit)) = (raw.cast::<WorkerSession>().as_ref(), emit) {
        let writes = std::mem::take(&mut s.meta.0.lock().unwrap().clipboard);
        for text in writes {
            emit(context, text.as_ptr(), text.len());
        }
    }
}
