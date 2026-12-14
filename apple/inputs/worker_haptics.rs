use super::{WorkerCore, WorkerSession};
use std::ffi::c_void;

impl WorkerCore {
    pub(super) fn publish_haptics(&mut self) -> bool {
        let mut cues = Vec::new();
        self.loaded.engine.take_haptics(|code| cues.push(code));
        if cues.is_empty() {
            return false;
        }
        let mut m = self.meta.0.lock().unwrap();
        if m.closed {
            return false;
        }
        if m.haptics.is_empty() {
            m.haptics = cues;
            true
        } else {
            m.haptics.extend(cues);
            false
        }
    }
}

/// # Safety
/// The worker session is live. The receiver may write to its context and
/// must not reenter the session.
#[no_mangle]
pub unsafe extern "C" fn exact_worker_take_haptics(
    raw: *mut c_void,
    context: *mut c_void,
    emit: exact_apple_session::HapticEmit,
) {
    let (Some(session), Some(emit)) = (raw.cast::<WorkerSession>().as_ref(), emit) else {
        return;
    };
    let cues = std::mem::take(&mut session.meta.0.lock().unwrap().haptics);
    for code in cues {
        emit(context, code);
    }
}
