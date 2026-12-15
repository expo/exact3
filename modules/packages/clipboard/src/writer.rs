//! One mounted session's serial Contract clipboard writes (LLP 1172.008 E2).
use crate::{schema, MAX_CLIPBOARD_BYTES, PACKAGE_ID};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{Binding, CallOrigin, ModuleDoor, PermissionState, SessionGrants};
pub use exact_module_schema::Target;
use serde_json::Value;

pub struct ClipboardWriter {
    door: ModuleDoor,
    coordinators: HostCoordinatorRegistry,
    owner: u64,
}

impl ClipboardWriter {
    pub fn open(session: u64, generation: u64, target: Target, granted: bool) -> Option<Self> {
        let mut grants = SessionGrants::default();
        if granted {
            grants.allow_capability("clipboard.write");
        }
        let mut door =
            ModuleDoor::new(session, generation, target, vec![schema()], grants, false).ok()?;
        door.bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            ["core".into()].into(),
            true,
            PermissionState::Granted,
        )
        .ok()?;
        Some(Self {
            door,
            coordinators: Default::default(),
            owner: session,
        })
    }

    pub fn begin(&mut self, text: &str, foreground: bool) -> Option<u64> {
        if text.len() > MAX_CLIPBOARD_BYTES || self.door.pending_call_count() != 0 {
            return None;
        }
        let args = [("text".to_owned(), Value::String(text.into()))].into();
        let (ctx, Admission::Acquired(_)) = self
            .door
            .admit_call(
                &mut self.coordinators,
                PACKAGE_ID,
                crate::WRITE_TEXT,
                &args,
                self.owner,
                CallOrigin::App,
                false,
                foreground,
                false,
                None,
                None,
            )
            .ok()?
        else {
            return None;
        };
        Some(ctx.request_id)
    }

    pub fn finish(&mut self, request: u64, succeeded: bool) -> bool {
        let reply = if succeeded {
            Ok(Value::Null)
        } else {
            Err("PASTEBOARD_WRITE_FAILED".into())
        };
        self.door
            .deliver_reply(&mut self.coordinators, request, &reply)
            .is_ok()
    }
}

impl Drop for ClipboardWriter {
    fn drop(&mut self) {
        self.door.destroy(&mut self.coordinators);
    }
}
